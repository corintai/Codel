"""Deliver the Agent review example locally. Requires Docker and a built CLI."""
from contextlib import ExitStack
from http.server import HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread

from action_brokers import kafka_broker
from example_databases import handle_termination

ROOT = Path(__file__).resolve().parents[2]
POLICY = ROOT / "examples/policies/agent-governance"
sys.path.insert(0, str(ROOT / "examples/test"))
from mock import Mock
from run import providers


class Receiver(Mock):
    """The SMS gateway accepts the first request but loses its acknowledgment."""

    def do_POST(self):
        if self.path not in ("/webhooks/review", "/v1/sms"):
            return self.reply(404, {})
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        key = self.headers.get("Idempotency-Key")
        if not key or key != body["delivery_id"]:
            return self.reply(400, {})
        self.server.requests.append((self.path, key))
        if key in self.server.accepted:
            return self.reply(200 if self.server.accepted[key] == body else 409, {})
        self.server.accepted[key] = body
        if self.path == "/v1/sms":
            # Simulate a proxy timeout after the gateway queued the template.
            return self.reply(504, {})
        self.reply(201, {})


def main():
    cli = os.environ.get("CODEL_BIN") or Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug/codel"
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(TemporaryDirectory()))
        topic = "agent.disclosure.review"
        broker, kafka = kafka_broker(stack, topic)
        env = stack.enter_context(providers(tmp))
        server = stack.enter_context(HTTPServer(("127.0.0.1", 0), Receiver))
        server.accepted, server.requests = {}, []
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        stack.callback(worker.join)
        stack.callback(server.shutdown)
        # Use the checked-in policy and resources unchanged. Only addresses vary by deployment.
        url = f"http://127.0.0.1:{server.server_port}"
        env.update(CODEL_AGENT_KAFKA=broker, CODEL_AGENT_WEBHOOK=url, CODEL_AGENT_SMS=url)
        resources = ROOT / "examples/config/agent-governance/resources.yaml"

        def run(*args, request_id="agent-review-17"):
            return json.loads(subprocess.check_output(
                [cli, *args, "--resources", resources, "--journal", tmp / "outbox.db",
                 "--request-id", request_id], env=env, timeout=45))

        dispatch = ["execute", "-p", POLICY, "-f", ROOT / "examples/test/agent-governance/actions/review.json",
                    "--as-of", "1767225600", "--action-mode", "DISPATCH"]
        first = run(*dispatch)
        assert first["decision"]["outcome"] == "REVIEW" and not first["complete"], first
        event, hook, sms = first["dispatch_receipts"]
        assert [r["status"] for r in (event, hook, sms)] == ["SUCCEEDED", "SUCCEEDED", "UNKNOWN"], first
        print("Before recovery:", [(r["provider"], r["status"]) for r in first["dispatch_receipts"]])
        final = run("recover-actions")
        assert final["complete"] and final == run(*dispatch), final
        assert [r["attempts"] for r in final["dispatch_receipts"]] == [1, 1, 2]
        assert kafka("get-offsets", "--topic", topic) == f"{topic}:0:1"
        line = kafka("console-consumer", "--topic", topic, "--from-beginning", "--max-messages", "1",
                     "--property", "print.key=true")
        key, body = line.split("\t", 1)
        assert key == event["delivery_id"]
        assert server.requests == [("/webhooks/review", hook["delivery_id"]), ("/v1/sms", sms["delivery_id"]),
                                   ("/v1/sms", sms["delivery_id"])]
        assert len(server.accepted) == 2
        for receipt, message, params in [
            (event, json.loads(body), {"agent_id": "assistant", "tool": "send_summary", "risk": 0.91}),
            (hook, server.accepted[hook["delivery_id"]],
             {"agent_id": "assistant", "tool": "send_summary", "queue": "outbound_review"}),
            (sms, server.accepted[sms["delivery_id"]],
             {"recipient_group": "disclosure_on_call", "template_id": "outbound_review_pending"}),
        ]:
            assert message == {"action": receipt["action"], "request_id": "agent-review-17",
                               "execution_id": first["execution_id"],
                               "delivery_id": receipt["delivery_id"], "params": params}
            print(receipt["provider"], json.dumps(message))
        print("Recovered only the SMS provider. One Kafka event, one webhook and one simulated SMS.")

        # The same resources cover a State write and a second Kafka topic.
        quota = "agent.quota.events"
        kafka("topics", "--create", "--topic", quota, "--partitions", "1", "--replication-factor", "1")
        reserve = ["execute", "-p", POLICY, "-f", ROOT / "examples/test/agent-governance/request.json",
                   "--as-of", "1767225600", "--action-mode", "DISPATCH"]
        first = run(*reserve, request_id="quota-1")
        assert first["complete"] and first["state_committed"], first
        assert first["decision"]["set"]["reserved"] == 1
        assert first == run(*reserve, request_id="quota-1") == run("recover-actions", request_id="quota-1")
        assert kafka("get-offsets", "--topic", quota) == f"{quota}:0:1"
        second = run(*reserve, request_id="quota-2")
        assert second["complete"] and second["decision"]["set"]["reserved"] == 2, second
        assert kafka("get-offsets", "--topic", quota) == f"{quota}:0:2"
        print("Repeated request ID: no duplicate quota increment or Kafka message.")


if __name__ == "__main__":
    with handle_termination():
        main()
