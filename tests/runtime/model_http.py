"""Independent wire checks using only the standard library and the built SDK."""
from contextlib import contextmanager
import hashlib
import os
import subprocess
import sqlite3
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
from threading import Thread
import time

from corint_codel import CodelError, Policy


def digest(data):
    return hashlib.sha256(data).hexdigest()


def fingerprint(domain, value):
    # This fixture uses only ASCII keys and integral JSON numbers in hashed objects.
    data = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return digest((domain + "\0" + data).encode())


io = dict(inputs=[dict(name=k, kind=t, allow_missing=False) for k, t in
                  (("x", "number"), ("label", "string"), ("enabled", "boolean"))],
          outputs=[dict(name=k, meaning=k, min=0, max=1) for k in ("risk", "aux")])
profile = dict(backend="http", adapter_version="corint-inference-1", runtime_build="test",
               preprocessing="identity", preprocessing_sha256=digest(b"corint-preprocessing-identity-v1"),
               io=io, prediction=dict(mode="normal", iteration_begin=0, iteration_end=None, threads=1),
               timeout_ms=5000)
identity = dict(model_id="fraud", revision="r1", descriptor_sha256=digest(b"d"),
                artifact_sha256=digest(b"a"), preprocessing_sha256=profile["preprocessing_sha256"],
                execution_sha256=fingerprint("corint-model-execution-v1", profile),
                io_schema_sha256=fingerprint("corint-model-io-v1", io))
model = dict(identity=identity, profile=profile)
events, ids = [], set()


def predict(row):
    assert row["expected"] == identity and row["invocation_id"] not in ids
    ids.add(row["invocation_id"])
    assert 0 < row["timeout_ms"] <= 2000
    x = row["inputs"][0]["value"]["value"]
    assert row["inputs"] == [{"name": f["name"], "value": {"type": f["kind"], "value": value}}
                             for f, value in zip(io["inputs"], (x, "设备😀", False))]
    encoded = [["x", "number", struct.pack(">d", x).hex()], ["label", "string", "设备😀"],
               ["enabled", "boolean", False]]
    assert row["input_sha256"] == fingerprint("corint-model-input-v1", encoded)
    reply = dict(executed=identity, invocation_id=row["invocation_id"], input_sha256=row["input_sha256"],
                 outputs=[dict(name="aux", value=0), dict(name="risk", value=x)])
    if mode == "identity":
        reply["executed"] = dict(identity, artifact_sha256="0" * 64)
    if mode in ("invocation_id", "input_sha256"):
        reply[mode] = "0" * 64
    if mode == "duplicate":
        reply["outputs"][0]["name"] = "risk"
    if mode == "range":
        reply["outputs"][0]["value"] = 2
    return reply


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path.startswith("/base/"):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert self.headers.get("X-Model-Revision") is None
            assert set(body) == {"enabled", "label", "x"}
            events.append((self.path, body["x"]))
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps({"risk": body["x"] + 1, "aux": 0}).encode())
            return
        assert not any(key.lower().startswith("x-corint-") for key in self.headers)
        assert "Authorization" not in self.headers
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        events.append((self.path, len(body.get("requests", []))))
        if self.path == "/v1/describe":
            assert body == {"expected": identity}
            value = dict(loaded=identity, runtime_build="test", ready=mode != "offline",
                         max_request_bytes=1024 * 1024)
        elif self.path == "/v1/predict":
            if mode == "slow":
                time.sleep(0.5)
                return
            if mode in ("busy", "redirect"):
                self.send_response(429 if mode == "busy" else 307)
                self.send_header("Location", "/must-not-follow")
                self.end_headers()
                return
            value = predict(body)
        else:
            assert self.path == "/v1/predict-batch" and 0 < body["timeout_ms"] <= 2000
            results = [{"Ok": predict(row)} for row in body["requests"]]
            if mode == "reorder":
                results.reverse()
            if mode == "short":
                results.pop()
            if mode == "partial":
                results[1] = {"Err": {"code": "E_MODEL_TIMEOUT"}}
            value = dict(results=results)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(json.dumps(value).encode())


@contextmanager
def fails(code, message=""):
    try:
        yield
    except CodelError as error:
        assert error.diagnostic["code"] == code and message in str(error), error
    else:
        raise AssertionError("expected " + code)


def run(root, url):
    global mode
    (root / "input-schema.yaml").write_text("""name: score
fields:
  x: {type: NUMBER, required: true}
  label: {type: STRING, required: true}
  enabled: {type: BOOLEAN, required: true}
""")
    (root / "registry.yaml").write_text("""codel: "0.1"
registry: [{when: "true", pipeline: score}]
pipeline:
  id: score
  name: Score risk
  step:
    - id: fraud
      model: fraud
      params: {enabled: "${facts.enabled}", label: "${facts.label}", x: "${facts.x}"}
      when: facts.x >= 0
      next: end
  decision:
    - when: facts.x < 0
      results: {outcome: DECLINE}
    - when: results.fraud.status != "COMPLETED"
      results: {outcome: REVIEW}
    - default: true
      results:
        outcome: PASS
        set: {p: "${model.fraud.risk}", a: "${model.fraud.aux}"}
""")
    path = root / "resources.json"

    signature = {
        "path": "/", "description": "Fraud prediction",
        "inputs": {f["name"]: {"type": f["kind"].upper(), "description": f["name"]} for f in io["inputs"]},
        "outputs": {f["name"]: {"type": "NUMBER", "description": f["meaning"]} for f in io["outputs"]},
    }

    def load(**patch):
        binding = dict(type="http", url=url, model=model, timeout_ms=2000)
        binding.update(patch)
        path.write_text(json.dumps({"provider": [{"id": "predictor", "models": {"fraud": signature}, **binding}]}))
        return Policy(root, resources=path)

    mode = "normal"
    for patch in (dict(url="http://example.invalid"), dict(headers={"X-Override": "bad"}),
                  dict(model=dict(model, profile=dict(profile, timeout_ms=300))),
                  dict(model=dict(model, identity=dict(identity, execution_sha256=digest(b"wrong"))))):
        with fails("E_BINDING"):
            load(**patch)
    assert not events
    mode = "offline"
    with fails("E_BINDING"):
        load()
    mode = "normal"
    row = dict(x=0.5, enabled=False, label="设备😀")
    os.environ["CODEL_TEST_MODEL_ENDPOINT"] = url
    typed = dict(type="http", url="${CODEL_TEST_MODEL_ENDPOINT}",
                 model=model, timeout_ms=2000, capabilities=["model.predict"])
    events.clear()
    path.write_text(json.dumps({"provider": [dict(typed, id="predictor", models={"fraud": signature}, access=dict(resources=["other"]))]}))
    with fails("E_BINDING"):
        Policy(root, resources=path)
    assert not events
    path.write_text(json.dumps({"provider": [{"id": "predictor", "models": {"fraud": signature}, **typed}]}))
    with Policy(root, resources=path) as sdk:
        events.clear()
        assert sdk.execute_batch([row, row], 1)[1]["set"]["p"] == 0.5
        assert events == [("/v1/predict-batch", 2)]
    sample = dict(inputs=row, expected=dict(risk=0.50001, aux=0))
    with fails("E_BINDING"):
        load(activation_cases=[sample])
    with load(activation_cases=[dict(sample, atol=0.00002)]) as sdk:
        assert events[-1] == ("/v1/predict", 0)
        result = sdk.execute(row, 1)
        assert result["set"] == {"p": 0.5, "a": 0}
        assert events[-1] == ("/v1/predict", 0)
        events.clear()
        if binary := os.environ.get("CODEL_TEST_CLI"):
            (root / "request.json").write_text(json.dumps(row))
            record = root / "saved.json"
            args = ["--policy", str(root), "--resources", str(path), "--record", str(record)]
            trace = subprocess.run([binary, "explain", *args, "--as-of", "1", "--profile"],
                                   check=True, capture_output=True)
            assert json.loads(trace.stdout)["profile"]["metrics"]["counts"]["decisions"] == 1
            assert "profile" not in json.loads(record.read_text())
            check = [binary, "reverify", *args]
            verified = subprocess.run(check, check=True, capture_output=True)
            assert json.loads(verified.stdout)["verified"] == 1
            saved = json.loads(record.read_text())
            saved["evidence"][0]["binding_sha256"] = "0" * 64
            record.write_text(json.dumps(saved))
            events.clear()
            assert subprocess.run(check, capture_output=True).returncode != 0
            assert not events
        tape = sdk.record(row, 1)
        events.clear()
        with Policy(root) as offline:
            assert offline.replay(tape) == result
        assert not events
        batch = sdk.execute_batch([dict(row, x=-1), row, dict(row, x=-0.0)] + [row] * 126, 1)
        assert batch[0]["outcome"] == "DECLINE" and batch[2]["set"]["p"] == 0
        assert events == [("/v1/predict-batch", 127), ("/v1/predict-batch", 1)]
        for mode in ("identity", "input_sha256", "invocation_id", "duplicate", "range", "busy", "redirect"):
            events.clear()
            with fails("E_PROVIDER_BUSY" if mode == "busy" else "E_PROVIDER"):
                sdk.execute(row, 1)
            assert len(events) == 1
        for mode in ("reorder", "short"):
            with fails("E_PROVIDER", "batch[0]"):
                sdk.execute_batch([row, row], 1)
        mode = "partial"
        results = sdk.execute_batch([row, row], 1)
        assert [result["outcome"] for result in results] == ["PASS", "REVIEW"]
    mode = "normal"
    registry = root / "registry.yaml"
    original = registry.read_text()
    registry.write_text(original.replace("registry:", "import:\n  features: [first.yaml]\nregistry:")
                        .replace("    - id: fraud", """    - id: first
      model: first
      params: {enabled: "${facts.enabled}", label: "${facts.label}", x: "${feature.frequency}"}
      when: facts.x >= 0
      next: fraud
    - id: fraud""")
                        .replace('x: "${facts.x}"', 'x: "${model.first.risk}"')
                        .replace("      when: facts.x >= 0\n      next: end", '      when: results.first.status == "COMPLETED"\n      next: end'))
    (root / "first.yaml").write_text("""feature:
  - id: frequency
    from: events
    aggregate:
      method: COUNT
      where: label == facts.label
      available_at: received
      window: 5min
""")
    db_file = root / "source.sqlite"
    os.environ["CODEL_MODEL_CHAIN_TEST"] = "sqlite://" + str(db_file)
    with sqlite3.connect(db_file) as db:
        db.execute("CREATE TABLE events(label TEXT, records TEXT, at INT, wm INT, rev TEXT)")
        rows = [dict(label=row["label"], event_timestamp="1970-01-01T00:00:10Z",
                     received=at) for at in (115, 121)]
        db.execute("INSERT INTO events VALUES (?,?,118,115,'v1')", (row["label"], json.dumps(rows)))
    mapping = dict(field="records", fields=dict(label="STRING", event_timestamp="STRING", received="INTEGER"),
                   visible_at="at", watermark="wm", source_revision="rev")
    mapping["timestamp"] = "event_timestamp"
    mapping["aggregate"] = dict(dimensions=["label"], methods=["COUNT"])
    source = dict(type="sql", driver="sqlite", url="${CODEL_MODEL_CHAIN_TEST}", default_schema="main",
                  feature_sources=dict(events=mapping))
    rest = dict(id="scores_http", type="http", url=url + "/base/", models={
        "first": dict(signature, path="/first/v1"),
        "fraud": dict(signature, path="/second/v2"),
    })
    events.clear()
    with Policy(root, resources={"provider": [dict(source, id="data"), rest],
                                "freshness": {"events": {"max_lag_seconds": 5, "source_revision": "v1"}}}) as sdk:
        assert sdk.execute(row, 120)["set"]["p"] == 3
        assert events == [("/base/first/v1", 1), ("/base/second/v2", 2)]
    path.write_text(json.dumps(dict(
        provider=[dict(source, id="data"), dict(typed, id="predictor", models={"first": signature, "fraud": signature})],
        freshness=dict(events=dict(max_lag_seconds=5, source_revision="v1")))))
    with Policy(root, resources=path) as sdk:
        events.clear()
        assert sdk.execute(row, 120)["set"]["p"] == 1
        assert events == [("/v1/predict", 0)] * 2
    if binary := os.environ.get("CODEL_TEST_CLI"):
        subprocess.run([binary, "explain", *args, "--as-of", "120"], check=True, capture_output=True)
        with sqlite3.connect(db_file) as db:
            db.execute("DROP TABLE events")
        verified = subprocess.run(check, check=True, capture_output=True)
        assert json.loads(verified.stdout)["verified"] == 2
    registry.write_text(original)
    mode = "slow"
    with load(timeout_ms=100) as sdk:
        assert sdk.execute(row, 1)["outcome"] == "REVIEW"


with TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        run(Path(temp), f"http://127.0.0.1:{server.server_port}")
    finally:
        server.shutdown()
        thread.join()
print("HTTP model identity, typed inputs, batching, deadline and failure checks passed")
