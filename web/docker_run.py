"""One isolated simulator session. Stdin is a server-selected case, stdout is an NDJSON stream."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import time
from urllib.parse import urlsplit

from examples.test import scenario_databases as db, scenario_graph
from examples.test.contracts import equal
from examples.test.mock import Mock
from examples.test.resources import handle_termination
from examples.test.run import policy_command
from examples.test.scenario_kafka import kafka_broker
from web.fixtures import seed_database, seed_graph
from web.server import evaluate, routes
from web.sessions import live_containers, local_socket


class Receiver(Mock):
    def reply(self, status, data):
        key = self.headers.get("Idempotency-Key")
        if key and hasattr(self, "received"):
            self.received[key] = {"path": self.path, "method": self.command, "status": status,
                                  "request": self.request_body, "response": data}
        super().reply(status, data)

    def do_POST(self):
        if self.headers.get("Idempotency-Key"):
            from io import BytesIO
            body = self.rfile.read(int(self.headers["Content-Length"]))
            self.request_body = json.loads(body)
            self.rfile = BytesIO(body)
        self.receive()


    def receive(self):
        if self.path not in ("/review", "/webhooks/review", "/v1/sms"):
            return super().do_POST()
        message = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        key = self.headers.get("Idempotency-Key")
        self.reply(200 if key and key == message.get("delivery_id") else 400, {})


def engine():
    """Use only a local daemon. Never change the developer's current Docker context."""
    for name in ("DOCKER_CONTEXT", "DOCKER_HOST", "DOCKER_TLS_VERIFY", "DOCKER_CERT_PATH"):
        os.environ.pop(name, None)
    if not shutil.which("docker"):
        raise RuntimeError("Docker CLI is missing.")
    if sys.platform == "darwin":
        if not shutil.which("colima"):
            raise RuntimeError("Colima is missing.")
        if subprocess.run(["colima", "status"], capture_output=True, timeout=15).returncode:
            subprocess.run(["colima", "start", "--activate=false"], capture_output=True,
                           check=True, timeout=300, stdin=subprocess.DEVNULL)
    os.environ["DOCKER_HOST"] = local_socket()
    subprocess.run(["docker", "info"], capture_output=True, check=True, timeout=20)


def emit(**data):
    print(json.dumps(data), flush=True)


def available(host, cid):
    if live_containers().get(host) != cid:
        return False
    # The endpoint comes from Docker's loopback mapping for this immutable ID.
    try:
        with socket.create_connection(("127.0.0.1", int(host.rsplit(":", 1)[1])), timeout=2):
            return True
    except OSError:
        return False


class Runtime:
    handler = Receiver

    def __init__(self):
        self.pool = {}
        self.offsets = {}
        self.graph_seed = None
        self.started = False
        self.handler = type("SessionReceiver", (Receiver,), {"received": {}})
        self.routing = {}
        self.stage = "prepare"

    def close(self):
        with ExitStack() as cleanup:
            while self.pool:
                cleanup.callback(self.pool.popitem()[1][-1])

    def provision(self, service, start, changes=None):
        # Only retry fixture setup. Dispatch can have side effects and must
        # never be repeated after a missing acknowledgement.
        try:
            return self._acquire(service, start, changes)
        except (OSError, RuntimeError, subprocess.SubprocessError):
            if self.stage == "cleanup":
                raise
            if service in self.pool:
                self.pool.pop(service)[-1]()
            self.started = False
            emit(service=service, state="retrying", elapsed=0)
            return self._acquire(service, start, changes)

    def _acquire(self, service, start, changes):
        begin = time.monotonic()

        def status(state, **extra):
            emit(service=service, state=state, elapsed=round(time.monotonic() - begin, 2), **extra)

        self.stage = "startup"
        if service in self.pool:
            previous, host, result, created, cid, release = self.pool[service]
            # ClickHouse stores timestamps, including a 30-minute-old event.
            # Refresh before any of the original events can leave its window.
            fresh = service != "clickhouse" or begin - created < 1500
            if previous == changes and fresh and available(host, cid):
                self.pool[service] = self.pool.pop(service)
                status("ready", host=host, container=cid, reused=True)
                return result
            self.pool.pop(service)
            release()
            if fresh and previous == changes:
                self.started = False
                status("retrying")
        # Bound the footprint even if a tab visits the entire inventory.
        if len(self.pool) >= 3:
            self.pool.pop(next(iter(self.pool)))[-1]()
        status("starting")
        resources = ExitStack()
        ready = False

        def cleanup():
            try:
                if ready:
                    status("cleaning")
            finally:
                try:
                    resources.close()
                except BaseException:
                    self.stage = "cleanup"
                    status("cleanupFailed")
                    raise
            status("removed" if ready else "failed")

        self.pool[service] = changes, None, None, begin, None, cleanup
        if not self.started:
            engine()
            self.started = True
        host, result = start(resources)
        cid = live_containers().get(host)
        if not cid:
            raise RuntimeError("Container stopped before startup completed.")
        self.pool[service] = changes, host, result, time.monotonic(), cid, cleanup
        ready = True
        status("ready", host=host, container=cid)
        return result

    def prepare(self, domain, group, env):
        keys = db.required([group])
        db.check_tools(keys, False)
        for key in keys:
            driver = db.DRIVERS[key]
            if key == db.NEO4J:
                def start(resources):
                    graph = resources.enter_context(scenario_graph.database(True))
                    self.graph_seed = None
                    url = urlsplit(graph.env[key])
                    return f"{url.hostname}:{url.port}", graph
                graph = self.provision(driver, start)
                name = group["fixtures"]["neo4j"]
                target = (domain, name, self.values.get("neo4j.links_enabled." + name))
                if target != self.graph_seed:
                    seed_graph(graph, domain, name, self.values)
                    self.graph_seed = target
                env.update(graph.env)
            else:
                changes = {k: v for k, v in self.values.items() if k.startswith(driver + ".")}

                def start(resources):
                    setting = seed_database(resources, key, changes)
                    url = urlsplit(setting)
                    return f"{url.hostname}:{url.port}", setting
                env[key] = self.provision(driver, start, changes)
        self.handler.received.clear()
        self.routing = routes(domain)
        self.stage = "evaluating"
        emit(phase="evaluating")

    def dispatch(self, cli, domain, env, output, result):
        plan = output["dispatch_plan"]
        if not plan:
            return []
        routes_by_provider = {r["provider"]: r for actions in self.routing.values() for r in actions.values()}
        messages = [(a, routes_by_provider[a["provider"]]) for a in plan if a["provider"] in routes_by_provider]
        topics = list(dict.fromkeys(r["topic"] for _, r in messages))

        def start(resources):
            broker, kafka = kafka_broker(resources, topics[0])
            self.offsets = {topics[0]: 0}
            return broker, (broker, kafka)

        broker = ""
        if topics:
            broker, kafka = self.provision("kafka", start)
        for topic in topics:
            if topic not in self.offsets:
                kafka("topics", "--create", "--topic", topic, "--partitions", "1", "--replication-factor", "1")
                self.offsets[topic] = 0
        self.stage = "dispatching"
        emit(phase="dispatching")
        url = env["CORINT_SCENARIO_CHECKS"]
        settings = dict(env, CODEL_AGENT_KAFKA=broker,
                        CODEL_TRANSFER_KAFKA=broker, CODEL_AGENT_WEBHOOK=url,
                        CODEL_AGENT_SMS=url, CODEL_TRANSFER_AUDIT=url)
        execution_id = output["execution_id"]
        if "request_id" in output:
            raise RuntimeError("Unexpected host request ID in standalone action plan.")
        command = policy_command(cli, "deliver-record", domain) + [
            "--no-daemon", "--record", "/dev/stdin", "--journal", str(Path(env["CODEL_HOME"]) / "outbox.sqlite")]
        overlay = Path(env["CODEL_HOME"]) / "policy"
        if overlay.is_dir():
            command[command.index("--policy") + 1] = overlay
        report = json.loads(subprocess.check_output(command, env=settings, input=json.dumps(output).encode(),
                                                    stderr=subprocess.PIPE, timeout=60))
        if report["execution_id"] != execution_id or "request_id" in report:
            raise RuntimeError("Dispatch identity mismatch.")
        result["receipts"] = report["dispatch_receipts"]
        result["http"] = dict(self.handler.received)
        for receipt in result["receipts"]:
            if receipt["provider"] in routes_by_provider or receipt["status"] != "SUCCEEDED":
                continue
            received = result["http"].get(receipt["delivery_id"])
            message = received["request"] if received else {}
            if (message.get("execution_id") != execution_id or "request_id" in message
                    or message.get("delivery_id") != receipt["delivery_id"]
                    or message.get("action") != receipt["action"]):
                raise RuntimeError("HTTP acknowledgement missing or mismatched.")
        if report["complete"] is not True:
            raise RuntimeError("Delivery incomplete.")
        if not topics:
            return []
        self.stage = "verifying"
        emit(phase="verifying")
        receipts = {(r["action"], r["provider"]): r for r in report["dispatch_receipts"]}
        deliveries = []
        for topic in topics:
            batch = [(a, route) for a, route in messages if route["topic"] == topic]
            lines = kafka("console-consumer", "--topic", topic, "--partition", "0",
                          "--offset", str(self.offsets[topic]), "--max-messages",
                          str(len(batch)), "--timeout-ms", "15000", "--property", "print.key=true")
            rows = lines.splitlines()
            if len(rows) != len(batch) or any("\t" not in line for line in rows):
                raise RuntimeError(f"Expected {len(batch)} keyed Kafka messages on {topic}, received {len(rows)} lines.")
            consumed = dict(line.split("\t", 1) for line in rows)
            if len(consumed) != len(batch):
                raise RuntimeError("Kafka returned duplicate delivery IDs.")
            for action, route in batch:
                receipt = receipts[action["action"], route["provider"]]
                key = receipt["delivery_id"]
                params = action.get("params", {})
                expected = {k: params[k] for k in route.get("fields", params)}
                try:
                    body = json.loads(consumed.get(key, "null"))
                except ValueError as exc:
                    raise RuntimeError("Kafka returned an invalid JSON message.") from exc
                if receipt["status"] != "SUCCEEDED" or not equal(body, {
                    "action": action["action"], "execution_id": execution_id, "delivery_id": key, "params": expected,
                }):
                    raise RuntimeError("Kafka read-back did not match the dispatch receipt.")
                deliveries.append({"provider": route["provider"], "topic": topic, "message": body})
            self.offsets[topic] += len(consumed)
        return deliveries


def main():
    runtime = Runtime()
    try:
        for line in sys.stdin:
            domain, group, steps, request, values, preview, keep, *options = json.loads(line)
            runtime.values = values
            runtime.stage = "prepare"
            try:
                result = evaluate(Path(sys.argv[1]), domain, group, steps, request,
                                  runtime, values, preview, *options)
            except (TimeoutError, subprocess.TimeoutExpired):
                result = {"problem": runtime.stage, "status": 504}
            except RuntimeError as exc:
                result = {"problem": runtime.stage, "error": str(exc)}
            except (OSError, ValueError, KeyError, subprocess.SubprocessError):
                result = {"problem": runtime.stage}
            if not keep or "problem" in result:
                try:
                    runtime.close()
                except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
                    # Always emit a terminal event, even when both stages fail.
                    stage = result.get("problem")
                    message = f"Cleanup failed ({type(exc).__name__})."
                    if stage:
                        message = f"{stage}: {result.get('error', 'failed')}. " + message
                    result.update(problem="cleanup", error=message)
            emit(result=result)
            if not keep:
                return
    finally:
        runtime.close()


if __name__ == "__main__":
    with handle_termination():
        try:
            main()
        except (KeyboardInterrupt, BrokenPipeError):
            pass
