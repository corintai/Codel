"""Run after cargo build -p codel-cli. Requires Docker and no external brokers."""
from base64 import b64encode
from contextlib import ExitStack
import json
from case_contracts import CONTRACTS
import os
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.request import Request, urlopen
from uuid import uuid4


def docker(*args, **options):
    return subprocess.check_output(["docker", *args], text=True, **options).strip()


def start(stack, image, port, env, host_port=""):
    # Only expose disposable test listeners on loopback.
    flags = [value for key in env for value in ("-e", key)]
    cid = docker("run", "--rm", "-d", "-p", f"127.0.0.1:{host_port}:{port}",
                 *flags, image, env={**os.environ, **env})
    stack.callback(docker, "rm", "-fv", cid)
    return cid


def kafka_broker(stack, topic="risk"):
    # Kafka needs the mapped port in its advertised listener at startup.
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        addr = f"127.0.0.1:{listener.getsockname()[1]}"
    cid = start(stack, "apache/kafka:4.0.2", 9092, {
        "KAFKA_NODE_ID": "1",
        "KAFKA_PROCESS_ROLES": "broker,controller",
        "KAFKA_LISTENERS": "PLAINTEXT://:9092,CONTROLLER://:9093,INTERNAL://:29092",
        "KAFKA_ADVERTISED_LISTENERS": f"PLAINTEXT://{addr},INTERNAL://localhost:29092",
        "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP": "PLAINTEXT:PLAINTEXT,CONTROLLER:PLAINTEXT,INTERNAL:PLAINTEXT",
        "KAFKA_CONTROLLER_QUORUM_VOTERS": "1@localhost:9093",
        "KAFKA_CONTROLLER_LISTENER_NAMES": "CONTROLLER",
        "KAFKA_INTER_BROKER_LISTENER_NAME": "INTERNAL",
        "KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": "1",
        "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": "0",
    }, addr.split(":")[1])

    def kafka(command, *args):
        return docker("exec", cid, f"/opt/kafka/bin/kafka-{command}.sh",
                      "--bootstrap-server", "localhost:29092", *args,
                      stderr=subprocess.PIPE, timeout=40)

    for _ in range(60):
        try:
            kafka("topics", "--list")
            break
        except subprocess.CalledProcessError:
            time.sleep(1)
    else:
        raise TimeoutError("Kafka startup")
    kafka("topics", "--create", "--topic", topic, "--partitions", "1", "--replication-factor", "1")
    return addr, kafka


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
        bindings = directory / "bindings.json"
        bindings.write_text(json.dumps({
            "provider": [
                {"id": "case_store", "state_stores": {"case_state": CONTRACTS["case_state"]}, "type": "sql",
                 "driver": "sqlite", "path": "state.db"},
                {"id": "cases", "destinations": {"QUEUE_REVIEW": CONTRACTS["QUEUE_REVIEW"]}, "type": "mq", "driver": "kafka", "brokers": [broker], "topic": "risk"},
                {"id": "alerts", "destinations": {"NOTIFY_SUPERVISOR": CONTRACTS["NOTIFY_SUPERVISOR"]}, "type": "mq", "driver": "kafka", "brokers": [broker], "topic": "alerts"},
                {"id": "audit", "destinations": {"QUEUE_REVIEW": {}}, "type": "mq", "driver": "rabbitmq", "routing_key": "cases",
                 "url": url, "authorization": "${CODEL_TEST_ACTION_AUTH}"},
            ],
        }))

        def run(*args):
            return json.loads(subprocess.check_output([
                cli, *args, "--bindings", bindings, "--request-id", "review-17",
                "--journal", directory / "delivery.db",
            ], env={**os.environ, "CODEL_TEST_ACTION_AUTH": auth}, timeout=45))

        dispatch = ["execute", "-p", "tests/policies/case-review", "--action-mode", "DISPATCH",
                    "--as-of", "7", "--facts", Path("tests/bindings/request.json").resolve()]
        report = run(*dispatch)
        assert report["complete"] and report["state_committed"], report
        assert report == run(*dispatch) == run("recover-actions")
        event, job = report["dispatch_receipts"]
        assert kafka("get-offsets", "--topic", "risk") == "risk:0:1"
        line = kafka("console-consumer", "--topic", "risk", "--from-beginning",
                     "--max-messages", "1", "--property", "print.key=true")
        key, body = line.split("\t", 1)
        assert report["request_id"] == json.loads(body)["request_id"] == "review-17"
        assert key == event["delivery_id"] == json.loads(body)["delivery_id"]
        message, = json.loads(queue("POST", "/get", {
            "count": 10, "ackmode": "ack_requeue_false", "encoding": "auto",
        }))
        assert message["properties"]["message_id"] == job["delivery_id"]
        assert json.loads(message["payload"]) == {**json.loads(body), "delivery_id": job["delivery_id"]}
        print("Kafka and RabbitMQ each received exactly one confirmed delivery")


if __name__ == "__main__":
    test_delivery()
