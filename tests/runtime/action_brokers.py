"""Run after cargo build -p codel-cli --features kafka,rabbitmq. Requires Docker and no external brokers."""
from base64 import b64encode
from contextlib import ExitStack
import json
from case_contracts import CONTRACTS
import os
import re
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.request import Request, urlopen
from uuid import uuid4


from example_databases import container, handle_termination
from scenario_kafka import kafka_broker


def docker(*args, **options):
    return subprocess.check_output(["docker", *args], text=True, **options).strip()


def start(stack, image, port, env, host_port=""):
    return container(stack, image, port, env, host_port)[0]


def rabbit_broker(stack):
    password = uuid4().hex
    cid = start(stack, "rabbitmq:4-management-alpine", 15672, {
        "RABBITMQ_DEFAULT_USER": "test", "RABBITMQ_DEFAULT_PASS": password,
    })
    root = "http://" + docker("port", cid, "15672/tcp") + "/api"
    auth = "Basic " + b64encode(f"test:{password}".encode()).decode()

    def queue(method, suffix, body):
        req = Request(root + "/queues/%2F/cases" + suffix, data=json.dumps(body).encode(),
                      headers={"Authorization": auth, "Content-Type": "application/json"}, method=method)
        with urlopen(req, timeout=4) as response:
            return response.read()

    for _ in range(60):
        try:
            queue("PUT", "", {"durable": True, "arguments": {}})
            break
        except OSError:
            time.sleep(1)
    else:
        raise TimeoutError("RabbitMQ startup")
    return root + "/exchanges/%2F/amq.default/publish", auth, queue


def test_delivery():
    cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/codel"
    with ExitStack() as stack:
        directory = Path(stack.enter_context(TemporaryDirectory()))
        broker, kafka = kafka_broker(stack)
        url, auth, queue = rabbit_broker(stack)
        resources = directory / "resources.json"
        resources.write_text(json.dumps({
            "destinations": {
                "QUEUE_REVIEW": dict(CONTRACTS["QUEUE_REVIEW"], providers=["cases", "audit"]),
                "NOTIFY_SUPERVISOR": dict(CONTRACTS["NOTIFY_SUPERVISOR"], providers=["alerts"]),
            },
            "provider": [
                {"id": "case_store", "state_stores": {"case_state": CONTRACTS["case_state"]}, "type": "sql",
                 "driver": "sqlite", "path": "state.db"},
                {"id": "cases", "type": "mq", "driver": "kafka", "brokers": [broker], "topic": "risk"},
                {"id": "alerts", "type": "mq", "driver": "kafka", "brokers": [broker], "topic": "alerts"},
                {"id": "audit", "type": "mq", "driver": "rabbitmq", "routing_key": "cases",
                 "url": url, "authorization": "${CODEL_TEST_ACTION_AUTH}"},
            ],
        }))

        def run(*args):
            return json.loads(subprocess.check_output([
                cli, *args, "--resources", resources, "--request-id", "review-17",
                "--journal", directory / "delivery.db",
            ], env={**os.environ, "CODEL_TEST_ACTION_AUTH": auth}, timeout=45))

        dispatch = ["execute", "-p", "tests/policies/case-review", "--action-mode", "DISPATCH",
                    "--as-of", "7", "--facts", Path("tests/bindings/request.json").resolve()]
        report = run(*dispatch)
        assert report["complete"] and report["state_committed"], report
        assert report == run(*dispatch) == run("recover-actions")
        event, job = report["dispatch_receipts"]
        assert event["delivery_id"] != job["delivery_id"]
        assert all(re.fullmatch(r"dl_[A-Za-z0-9]{6}_[A-Za-z0-9]{11}", r["delivery_id"])
                   for r in (event, job))
        assert kafka("get-offsets", "--topic", "risk") == "risk:0:1"
        line = kafka("console-consumer", "--topic", "risk", "--from-beginning",
                     "--max-messages", "1", "--property", "print.key=true")
        key, body = line.split("\t", 1)
        assert report["request_id"] == json.loads(body)["request_id"] == "review-17"
        assert report["execution_id"] == json.loads(body)["execution_id"]
        assert key == event["delivery_id"] == json.loads(body)["delivery_id"]
        message, = json.loads(queue("POST", "/get", {
            "count": 10, "ackmode": "ack_requeue_false", "encoding": "auto",
        }))
        assert message["properties"]["message_id"] == job["delivery_id"]
        assert json.loads(message["payload"]) == {**json.loads(body), "delivery_id": job["delivery_id"]}
        print("Kafka and RabbitMQ each received exactly one confirmed delivery")


if __name__ == "__main__":
    with handle_termination():
        test_delivery()
