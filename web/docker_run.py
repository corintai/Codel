"""One simulator job. Stdin is a server-selected case, stdout is an NDJSON stream."""
from contextlib import closing, ExitStack
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time
from urllib.parse import urlsplit
from uuid import uuid4

from examples.test import scenario_databases as db, scenario_graph
from examples.test.mock import Mock
from examples.test.resources import handle_termination
from examples.test.run import policy_command
from examples.test.scenario_kafka import kafka_broker
from web.server import evaluate, routes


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
        home = Path(os.environ.get("COLIMA_HOME", Path.home() / ".colima"))
        os.environ["DOCKER_HOST"] = "unix://" + str(home / "default/docker.sock")
    else:
        os.environ["DOCKER_HOST"] = "unix:///var/run/docker.sock"
    subprocess.run(["docker", "info"], capture_output=True, check=True, timeout=20)


def emit(**data):
    print(json.dumps(data), flush=True)


class Runtime:
    handler = Receiver

    def __init__(self):
        self.started = False
        self.routing = {}
        self.stage = "prepare"

    def provision(self, stack, service, start):
        begin = time.monotonic()

        def status(state, **extra):
            emit(service=service, state=state, elapsed=round(time.monotonic() - begin, 2), **extra)

        self.stage = "startup"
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

        stack.callback(cleanup)
        if not self.started:
            engine()
            self.started = True
        host, result = start(resources)
        ready = True
        status("ready", host=host)
        return result

    def prepare(self, stack, domain, group, env):
        keys = db.required([group])
        db.check_tools(keys, False)
        for key in keys:
            def start(resources):
                if key == db.NEO4J:
                    graph = resources.enter_context(scenario_graph.database(True))
                    graph.seed(domain, group["fixtures"]["neo4j"])
                    settings = graph.env
                else:
                    settings = resources.enter_context(db.databases([key]))
                url = urlsplit(settings[key])
                return f"{url.hostname}:{url.port}", settings
            env.update(self.provision(stack, db.DRIVERS[key], start))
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

    def dispatch(self, stack, cli, domain, env, request, record):
        decision = record["result"]["Ok"]
        pipelines = {e["path"][0] for e in record["trace"] if e["event"] == "row" and e["path"]}
        targets = {action: route for p in pipelines for action, route in self.routing.get(p, {}).items()}
        messages = [(a, targets[a["action"]]) for a in decision.get("actions", []) if a["action"] in targets]
        if not messages:
            return []
        topics = list(dict.fromkeys(r["topic"] for _, r in messages))

        def start(resources):
            broker, kafka = kafka_broker(resources, topics[0])
            for topic in topics[1:]:
                kafka("topics", "--create", "--topic", topic, "--partitions", "1", "--replication-factor", "1")
            return broker, (broker, kafka)

        broker, kafka = self.provision(stack, "kafka", start)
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
        if not report["complete"] or report["decision"] != decision:
            raise RuntimeError("Dispatch did not complete with the expected decision.")
        self.stage = "verifying"
        emit(phase="verifying")
        receipts = {(r["action"], r["provider"]): r for r in report["dispatch_receipts"]}
        deliveries = []
        for topic in topics:
            batch = [(a, route) for a, route in messages if route["topic"] == topic]
            lines = kafka("console-consumer", "--topic", topic, "--from-beginning", "--max-messages",
                          str(len(batch)), "--timeout-ms", "15000", "--property", "print.key=true")
            consumed = dict(line.split("\t", 1) for line in lines.splitlines())
            for action, route in batch:
                receipt = receipts[action["action"], route["provider"]]
                key = receipt["delivery_id"]
                params = action.get("params", {})
                expected = {k: params[k] for k in route.get("fields", params)}
                body = json.loads(consumed.get(key, "null"))
                if receipt["status"] != "SUCCEEDED" or body != {
                    "action": action["action"], "request_id": request_id, "delivery_id": key, "params": expected,
                }:
                    raise RuntimeError("Kafka read-back did not match the dispatch receipt.")
                deliveries.append({"provider": route["provider"], "topic": topic, "message": body})
        return deliveries


def main():
    domain, group, steps, request = json.load(sys.stdin)
    runtime = Runtime()
    try:
        result = evaluate(Path(sys.argv[1]), domain, group, steps, request, runtime)
    except (TimeoutError, subprocess.TimeoutExpired):
        result = {"problem": runtime.stage, "status": 504}
    except RuntimeError as exc:
        result = {"problem": runtime.stage, "error": str(exc)}
    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
        result = {"problem": runtime.stage}
    emit(result=result)


if __name__ == "__main__":
    with handle_termination():
        try:
            main()
        except (KeyboardInterrupt, BrokenPipeError):
            pass
