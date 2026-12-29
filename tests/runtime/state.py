"""Exercise typed State through the SDK with disposable PostgreSQL and Redis databases."""
import json
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from corint_codel import Policy
from case_contracts import STORE

facts = json.loads(Path("tests/bindings/request.json").read_text())
with TemporaryDirectory() as directory:
    config = Path(directory) / "resources.json"
    for driver in ("sqlite", "postgres", "redis"):
        if driver == "sqlite":
            store = {"path": "state.db"}
        else:
            key = f"TEST_{driver.upper()}"
            if not os.environ.get(key):
                print(f"Skipping {driver}, set {key} to a disposable database")
                continue
            store = dict(url="${" + key + "}", namespace=uuid4().hex)
        typed = dict(store, type="kv" if driver == "redis" else "sql", driver=driver)
        config.write_text(json.dumps({"provider": [{"id": "case_store", "state_stores": {"case_state": STORE}, **typed}]}))
        with Policy("tests/policies/case-review", resources=config) as policy:
            tape = policy.record(facts, 120)
            assert policy.replay(tape)["outcome"] == "APPROVE"
            assert policy.execute(facts, 120)["outcome"] == "APPROVE"
        with Policy("tests/policies/case-review", resources=config) as policy:
            assert policy.execute(facts, 120)["outcome"] == "REVIEW"
            # Count only confirmed commits. Conflicting writers must leave
            # both keys untouched and replay must never submit a second write.
            with ThreadPoolExecutor(max_workers=4) as pool:
                records = list(pool.map(lambda _: policy.record(facts, 120), range(16)))
            commits = 0
            for record in records:
                result = record["result"]
                if "Ok" in result:
                    assert policy.replay(record) == result["Ok"]
                    commits += 1
                else:
                    assert result["Err"]["code"] == "E_STATE_CONFLICT", result
            assert commits > 0
            final = policy.record(facts, 120)
            assert "Ok" in final["result"], final["result"]
            baseline = next(item["response"]["Ok"] for item in final["observations"]
                            if item["call"]["id"] == "attempts")
            assert baseline["value"] == 3 + commits, (driver, baseline, commits)
        print(driver, "State writes, replay and reopen passed")
