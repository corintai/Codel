"""Crash after the receiver accepts a delivery and before the CLI records its acknowledgment."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from case_contracts import CONTRACTS
import os
import re
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Thread

from corint_codel import Policy


class Receiver(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        key = self.headers["Idempotency-Key"]
        assert key == body["delivery_id"]
        calls.append((self.path, key))
        effects.setdefault(key, body)
        if len(calls) == 2:
            accepted.set()
            resume.wait(timeout=20)
            return
        self.send_response(204)
        self.end_headers()


calls, effects = [], {}
accepted, resume = Event(), Event()
cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug/codel"
policy = "tests/policies/case-review"
facts = json.loads(Path("tests/bindings/request.json").read_text())
with TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), Receiver) as server:
    Thread(target=server.serve_forever, daemon=True).start()
    path = Path(temp)
    journal = path / "delivery.db"
    resources = path / "resources.json"
    resources.write_text(json.dumps({
        "destinations": {
            "QUEUE_REVIEW": dict(CONTRACTS["QUEUE_REVIEW"], providers=["cases", "audit"]),
            "NOTIFY_SUPERVISOR": dict(CONTRACTS["NOTIFY_SUPERVISOR"], providers=["alerts"]),
        },
        "provider": [
            {"type": "sql", "driver": "sqlite",
             "id": "case_store", "state_stores": {"case_state": CONTRACTS["case_state"]}, "path": "state.db"},
            *[{"type": "http", "id": name,
               "url": f"http://127.0.0.1:{server.server_port}", "path": endpoint}
              for name, endpoint in [("cases", "/cases"), ("audit", "/audit"), ("alerts", "/alert")]],
        ],
    }))
    common = ["--request-id", "request-1", "--journal", journal]
    dispatch = [cli, "execute", "--policy", policy, "--facts",
                Path("tests/bindings/request.json").resolve(), "--as-of", "7",
                "--action-mode", "DISPATCH", "--resources", resources, *common]
    with subprocess.Popen(dispatch) as child:
        try:
            assert accepted.wait(timeout=15), "receiver never got the audit event"
            child.kill()
            child.wait()
        finally:
            resume.set()
    report = json.loads(subprocess.check_output([cli, "action-status", *common]))
    assert report["request_id"] == "request-1"
    assert re.fullmatch(r"ex_[0-9A-Za-z]{6}_[0-9A-Za-z]{11}", report["execution_id"])
    assert all(re.fullmatch(r"dl_[A-Za-z0-9]{6}_[A-Za-z0-9]{11}", r["delivery_id"])
               for r in report["dispatch_receipts"])
    assert all(body["request_id"] == "request-1" for body in effects.values())
    assert all(body["execution_id"] == report["execution_id"] for body in effects.values())
    # Recreate the previous on-disk key after a crash. Recovery must preserve
    # the transaction, saved request ID and both delivery keys.
    with sqlite3.connect(journal) as db:
        db.execute("ALTER TABLE codel_dispatch RENAME COLUMN request_id TO id")
        db.execute("UPDATE codel_dispatch SET data=json_set(json_remove(data,'$.request_id'),'$.id',id)")
    original = report
    assert [r["status"] for r in report["dispatch_receipts"]] == ["SUCCEEDED", "IN_FLIGHT"]
    report = json.loads(subprocess.check_output([cli, "recover-actions", "--resources", resources, *common]))
    assert report["complete"] and report["state_committed"]
    assert report["request_id"] == original["request_id"]
    assert report["execution_id"] == original["execution_id"]
    assert [r["delivery_id"] for r in report["dispatch_receipts"]] == [
        r["delivery_id"] for r in original["dispatch_receipts"]]
    with sqlite3.connect(journal) as db:
        assert db.execute("SELECT request_id, json_extract(data,'$.request_id') FROM codel_dispatch").fetchall() == [
            ("request-1", "request-1")]
    assert [r["attempts"] for r in report["dispatch_receipts"]] == [1, 2]
    with Policy(policy, resources=resources) as sdk:
        assert sdk.dispatch(facts, 7, request_id="request-1", journal=journal) == report
        assert sdk.recover_actions(request_id="request-1", journal=journal) == report
        assert sdk.action_status(journal, request_id="request-1") == report
        assert sdk.action_status(journal) == {"pending": []}
    assert [p for p, _ in calls] == ["/cases", "/audit", "/audit"]
    assert len(effects) == 2 and calls[1] == calls[2]
    with sqlite3.connect(path / "state.db") as state:
        entry, = state.execute("select entry from codel_state where name='attempts'").fetchone()
        assert json.loads(entry)["value"] == 1
    # A standalone invocation has no host key. Status and recovery use the
    # original execution ID, even after the CLI exits.
    standalone = json.loads(subprocess.check_output([*dispatch[:-len(common)], "--journal", journal]))
    key = standalone["execution_id"]
    assert "request_id" not in standalone and key != original["execution_id"]
    assert standalone["complete"] and standalone["dispatch_receipts"]
    for receipt in standalone["dispatch_receipts"]:
        message = effects[receipt["delivery_id"]]
        assert message["execution_id"] == key and "request_id" not in message
    lookup = ["--execution-id", key, "--journal", journal]
    assert json.loads(subprocess.check_output([cli, "action-status", *lookup])) == standalone
    assert json.loads(subprocess.check_output([cli, "recover-actions", "--resources", resources, *lookup])) == standalone
    with Policy(policy, resources=resources) as sdk:
        assert sdk.action_status(journal, execution_id=key) == standalone
        assert sdk.recover_actions(journal=journal, execution_id=key) == standalone
        fresh = sdk.dispatch(facts, 7, journal=journal)
        assert fresh["execution_id"] != key and "request_id" not in fresh
    server.shutdown()
print("CLI crash recovery preserved State and redelivered only the unconfirmed target")
