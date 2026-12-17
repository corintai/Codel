"""Exercise typed State through the SDK with disposable PostgreSQL and Redis databases."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from corint_codel import Policy

facts = json.loads(Path("tests/bindings/request.json").read_text())
with TemporaryDirectory() as directory:
    config = Path(directory) / "bindings.json"
    for driver in ("sqlite", "postgres", "redis"):
        if driver == "sqlite":
            store = {"path": "state.db"}
        else:
            key = f"TEST_{driver.upper()}"
            if not os.environ.get(key):
                print(f"Skipping {driver}, set {key} to a disposable database")
                continue
            store = dict(url="${" + key + "}", namespace=uuid4().hex)
        typed = dict(store, type="kv" if driver == "redis" else "sql", driver=driver,
                     capabilities=["state.read", "state.write"])
        config.write_text(json.dumps({"provider": [{"id": "case_store", "stores": ["case_state"], **typed}]}))
        with Policy("tests/policies/case-review", bindings=config) as policy:
            tape = policy.record(facts, 120)
            assert policy.replay(tape)["outcome"] == "APPROVE"
            assert policy.execute(facts, 120)["outcome"] == "APPROVE"
        with Policy("tests/policies/case-review", bindings=config) as policy:
            assert policy.execute(facts, 120)["outcome"] == "REVIEW"
        print(driver, "State writes, replay and reopen passed")
