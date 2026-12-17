"""Run against a built debug FFI library with numpy, lightgbm and xgboost installed."""
import hashlib
import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

import lightgbm as lgb
import numpy as np
import xgboost as xgb
from corint_codel import Policy, CodelError
from object_store import object_store

xs = np.arange(40).reshape(-1, 1).astype(np.float64)
ys = (xs[:, 0] >= 20).astype(np.float64)
with TemporaryDirectory() as temp:
    root = Path(temp)
    (root / "input-schema.yaml").write_text("name: model_test\nfields: {x: {type: NUMBER, required: true}}\n")
    (root / "registry.yaml").write_text("""codel: "0.1"
registry: [{when: "true", pipeline: score}]
model:
  - id: risk
    from: risk
    revision: v1
    params: {x: facts.x}
    fields: {probability: NUMBER}
pipeline:
  id: score
  name: Score risk
  decision:
    - default: true
      results:
        outcome: PASS
        set: {p: "${model.risk.probability}"}
""")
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
        model.save_model(str(artifact))
        config = dict(type="file", python=sys.executable, driver=driver, path=artifact.name,
                      capabilities=["model.predict"],
                      sha256=hashlib.sha256(artifact.read_bytes()).hexdigest(),
                      inputs=["x"], output="probability")
        bindings = root / "runtime.json"
        bindings.write_text(json.dumps({"provider": [{"id": "predictor", "models": ["risk"], **config}]}))
        with Policy(root, bindings=bindings) as policy:
            for i in (0, 39, 2):
                actual = policy.execute({"x": i}, 0)["set"]["p"]
                assert abs(actual - expected[i]) < 1e-6, (actual, expected[i])
        unpinned = {k: v for k, v in config.items() if k != "sha256"}
        with object_store(root) as requests:
            unpinned["path"] = f"s3://bucket/{artifact.name}"
            bindings.write_text(json.dumps({"provider": [{"id": "predictor", "models": ["risk"], **unpinned}]}))
            with Policy(root, bindings=bindings) as policy:
                assert abs(policy.execute({"x": 39}, 0)["set"]["p"] - expected[39]) < 1e-6
            assert requests == [(f"/bucket/{artifact.name}", "AWS4-HMAC-SHA256")], requests
        for patch in ({"revision": "v1"}, {"inputs": ["x", "extra"]}, {"python": str(root / "missing")}):
            bindings.write_text(json.dumps({"provider": [{"id": "predictor", "models": ["risk"], **config, **patch}]}))
            try:
                with Policy(root, bindings=bindings):
                    raise AssertionError("invalid worker accepted")
            except CodelError as failure:
                assert failure.diagnostic["code"] == "E_BINDING"
        bindings.write_text(json.dumps({"provider": [{"id": "predictor", "models": ["risk"], **config}]}))
        artifact.write_bytes(b"changed")
        try:
            with Policy(root, bindings=bindings):
                raise AssertionError("artifact changed")
        except CodelError as failure:
            assert failure.diagnostic["code"] == "E_BINDING"
        print(driver, "predictions and artifact pin passed")
