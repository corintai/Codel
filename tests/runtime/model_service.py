"""End-to-end check against a disposable Decision model-service, with real models."""
import json
from pathlib import Path
import secrets
import os
import tempfile
import threading

from corint_codel import Policy
from corint_inference.publish_server import PublicationServer
from corint_inference.tenants import TenantRegistry
from make_fixtures import generate

REGISTRY = """codel: "0.1"
registry: [{when: "true", pipeline: score}]
model:
  id: risk
  provider: predictor
  revision: fixture-v1
  params: {age: facts.age, amount: facts.amount, count: facts.count}
  fields: {risk: NUMBER}
pipeline:
  id: score
  name: Score risk
  decision:
    - default: true
      results:
        outcome: PASS
        set: {p: "${model.risk.risk}"}
"""


def run(root, host=None):
    policy = root / "policy"
    policy.mkdir()
    (policy / "registry.yaml").write_text(REGISTRY)
    (policy / "input-schema.yaml").write_text("name: transaction\nfields:\n" + "".join(
        f"  {k}: {{type: NUMBER, required: true}}\n" for k in ("age", "amount", "count")))
    generate(root)
    store = TenantRegistry(root / "tenant-store")
    server = PublicationServer(("127.0.0.1", 0), store, secrets.token_hex(32))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        for driver in ("xgboost", "lightgbm"):
            config = json.loads((root / f"{driver}-http.json").read_text())
            artifact = Path(config.pop("artifact_path"))
            config.pop("max_artifact_bytes")
            config["model"]["identity"]["model_id"] = driver
            store.context("local", create=True).publish_file(config, artifact)
            endpoint = f"http://127.0.0.1:{server.server_port}"
            binding = dict(driver="http", endpoint=endpoint, tenant="local", model=config["model"])
            bindings = {"models": {"predictor": binding}}
            path = root / "bindings.json"
            path.write_text(json.dumps(bindings))
            cases = config["activation_cases"][1:5]
            rows = [{f["name"]: f["value"]["value"] for f in case["inputs"]} for case in cases]
            with Policy(policy, bindings=path) as sdk:
                scores = sdk.execute_batch(rows, 120)
                for case, row, score in zip(cases, rows, scores):
                    assert abs(score["set"]["p"] - case["expected_outputs"]["risk"]) < 1e-6
                    assert sdk.execute(row, 120) == score
                tape = sdk.record(rows[0], 120)
            with Policy(policy) as offline:
                assert offline.replay(tape) == scores[0]
            if host:
                invalid = {"models": {"predictor": dict(binding, tenant="other")}}
                try:
                    with host(root, bindings=invalid):
                        raise AssertionError("activated with the wrong tenant")
                except RuntimeError as error:
                    assert "model tenant mismatch" in str(error), error
                with host(root, bindings=bindings) as client:
                    assert client.decide(rows[0])["decision"]["set"]["p"] == scores[0]["set"]["p"]
            print(driver, "model-service single, batch and replay passed")
    finally:
        server.shutdown()
        server.server_close()
        thread.join()
        store.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        if os.environ.get("CODEL_TEST_DECISION") == "1":
            from test_http_02 import running
            run(Path(temp), running)
        else:
            run(Path(temp))
