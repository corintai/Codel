"""One isolated simulator session. Stdin is a server-selected case, stdout is an NDJSON stream."""
from contextlib import closing, ExitStack
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
from urllib.parse import urlsplit
from uuid import uuid4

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
    def do_POST(self):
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
        self.routing = routes(domain)
        self.stage = "evaluating"
        emit(phase="evaluating")

    def snapshot(self, env):
        # Explain commits State. Dispatch starts at the same point as the
        # selected step, including any earlier replayed quota reservations.
        self.state = Path(env["CODEL_HOME"]) / "dispatch.sqlite"
        quota = Path(env["CORINT_SCENARIO_QUOTA"])
        if self.routing and quota.exists():
            with closing(sqlite3.connect(quota)) as src, closing(sqlite3.connect(self.state)) as dest:
                src.backup(dest)

    def dispatch(self, cli, domain, env, request, record):
        decision = record["result"]["Ok"]
        pipelines = {e["path"][0] for e in record["trace"] if e["event"] == "row" and e["path"]}
        targets = {action: route for p in pipelines for action, route in self.routing.get(p, {}).items()}
        messages = [(a, targets[a["action"]]) for a in decision.get("actions", []) if a["action"] in targets]
        if not messages:
            return []
        topics = list(dict.fromkeys(r["topic"] for _, r in messages))

        def start(resources):
            broker, kafka = kafka_broker(resources, topics[0])
            self.offsets = {topics[0]: 0}
            return broker, (broker, kafka)

        broker, kafka = self.provision("kafka", start)
        for topic in topics:
            if topic not in self.offsets:
                kafka("topics", "--create", "--topic", topic, "--partitions", "1", "--replication-factor", "1")
                self.offsets[topic] = 0
        self.stage = "dispatching"
        emit(phase="dispatching")
        url = env["CORINT_SCENARIO_CHECKS"]
        settings = dict(env, CORINT_SCENARIO_QUOTA=str(self.state), CODEL_AGENT_KAFKA=broker,
                        CODEL_TRANSFER_KAFKA=broker, CODEL_AGENT_WEBHOOK=url,
                        CODEL_AGENT_SMS=url, CODEL_TRANSFER_AUDIT=url)
        request_id = "web-" + uuid4().hex
        command = policy_command(cli, "execute", domain) + [
            "--no-daemon", "--facts", "/dev/stdin", "--as-of", str(record["as_of"]),
            "--action-mode", "DISPATCH", "--request-id", request_id,
            "--journal", str(self.state.parent / "outbox.sqlite")]
        report = json.loads(subprocess.check_output(command, env=settings, input=request.encode(),
                                                    stderr=subprocess.PIPE, timeout=60))
        if report["complete"] is not True or not equal(report["decision"], decision):
            raise RuntimeError("Dispatch did not complete with the expected decision.")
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
                    "action": action["action"], "request_id": request_id, "delivery_id": key, "params": expected,
                }):
                    raise RuntimeError("Kafka read-back did not match the dispatch receipt.")
                deliveries.append({"provider": route["provider"], "topic": topic, "message": body})
            self.offsets[topic] += len(consumed)
        return deliveries


def main():
    runtime = Runtime()
    try:
        for line in sys.stdin:
            domain, group, steps, request, values, preview, keep = json.loads(line)
            runtime.values = values
            runtime.stage = "prepare"
            try:
                result = evaluate(Path(sys.argv[1]), domain, group, steps, request,
                                  runtime, values, preview)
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
                    result = {"problem": "cleanup", "error": message}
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
