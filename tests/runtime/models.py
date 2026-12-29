"""Run against a built debug FFI library with numpy, lightgbm and xgboost installed."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

# The worker ignores user site packages and PYTHONPATH, even when this
# parent process can import the training libraries.
if subprocess.run([sys.executable, "-I", "-c", "import numpy, lightgbm, xgboost"]).returncode:
    sys.exit("Model workers need numpy, lightgbm and xgboost in the interpreter's "
             "isolated environment. Install them in a virtualenv and run this script with its Python.")

import lightgbm as lgb
import numpy as np
import xgboost as xgb
from corint_codel import Policy, CodelError
from object_store import object_store

# Only column zero carries signal. Alphabetical input order would always score zero.
xs = np.column_stack((np.arange(40), np.zeros(40)))
ys = (xs[:, 0] >= 20).astype(np.float64)
with TemporaryDirectory() as temp:
    root = Path(temp)
    (root / "input-schema.yaml").write_text("name: model_test\nfields: {x: {type: NUMBER, required: true}, a: {type: NUMBER, required: true}}\n")
    (root / "registry.yaml").write_text("""codel: "0.1"
registry: [{when: "true", pipeline: score}]
pipeline:
  id: score
  name: Score risk
  step:
    - id: risk
      model: risk
      params: {x: "${facts.x}", a: "${facts.a}"}
      next: end
  decision:
    - when: results.risk.status != "COMPLETED"
      results: {outcome: REVIEW}
    - default: true
      results:
        outcome: PASS
        set: {p: "${model.risk.probability}"}
""")
    signature = {
        "description": "Tree classifier",
        "inputs": {"x": {"type": "NUMBER", "description": "Input value"},
                   "a": {"type": "NUMBER", "description": "Constant"}},
        "outputs": {"probability": {"type": "NUMBER", "description": "Risk probability"}},
    }
    for driver in ("lightgbm", "xgboost"):
        artifact = root / ("trees.txt" if driver == "lightgbm" else "trees.ubj")
        if driver == "lightgbm":
            model = lgb.train({"objective": "binary", "min_data_in_leaf": 1, "num_threads": 1, "verbose": -1},
                              lgb.Dataset(xs, label=ys), num_boost_round=4)
            expected = model.predict(xs, num_threads=1)
        else:
            model = xgb.train({"objective": "binary:logistic", "nthread": 1},
                              xgb.DMatrix(xs, label=ys, nthread=1), num_boost_round=4)
            expected = model.inplace_predict(xs)
        assert expected[0] != expected[-1]
        model.save_model(str(artifact))
        config = dict(signature, path=artifact.name, input_order=["x", "a"],
                      sha256=hashlib.sha256(artifact.read_bytes()).hexdigest())
        resources = root / "runtime.json"

        def publish(settings, python=sys.executable):
            provider = dict(id="predictor", type="file", python=python, driver=driver,
                            models={"risk": settings})
            resources.write_text(json.dumps({"provider": [provider]}))

        publish(config)
        with Policy(root, resources=resources) as policy:
            for i in (0, 39, 2):
                actual = policy.execute({"x": i, "a": 0}, 0)["set"]["p"]
                assert abs(actual - expected[i]) < 1e-6, (actual, expected[i])
        unpinned = {k: v for k, v in config.items() if k != "sha256"}
        with object_store(root) as requests:
            unpinned["path"] = f"s3://bucket/{artifact.name}"
            publish(unpinned)
            with Policy(root, resources=resources) as policy:
                assert abs(policy.execute({"x": 39, "a": 0}, 0)["set"]["p"] - expected[39]) < 1e-6
            assert requests == [(f"/bucket/{artifact.name}", "AWS4-HMAC-SHA256")], requests
        for patch in ({"revision": "v1"}, {"input_order": ["x", "extra"]}, {"python": str(root / "missing")}):
            python = patch.pop("python", sys.executable)
            publish(dict(config, **patch), python)
            try:
                with Policy(root, resources=resources):
                    raise AssertionError("invalid worker accepted")
            except CodelError as failure:
                assert failure.diagnostic["code"] == "E_BINDING"
        publish(config)
        artifact.write_bytes(b"changed")
        try:
            with Policy(root, resources=resources):
                raise AssertionError("artifact changed")
        except CodelError as failure:
            assert failure.diagnostic["code"] == "E_BINDING"
        print(driver, "predictions and artifact pin passed")
