"""A Decision-style host. Only the policy is read from disk."""
from contextlib import ExitStack
import json
from pathlib import Path
import sqlite3

from corint_codel import CodelError, Policy

POLICY = Path(__file__).resolve().parent / "policy"


def publish(db, tenant, revision, entries):
    document = {
        "provider": [{
            "id": "device_screening_memory", "type": "memory", "entries": entries,
            "access": {"resources": ["flagged_devices"]},
            "lists": {"flagged_devices": {
                "description": "Devices flagged for manual review",
                "key": {"type": "STRING", "description": "Device identifier"},
                "match_type": "EXACT",
            }},
        }],
    }
    db.execute("INSERT INTO resources VALUES (?,?,?)", (tenant, revision, json.dumps(document)))


def load(db, handles, tenant):
    # Fetch an immutable revision and its document together. Only use trusted rows.
    revision, document = db.execute(
        "SELECT revision, document FROM resources WHERE tenant=? ORDER BY revision DESC LIMIT 1",
        (tenant,),
    ).fetchone()
    policy = handles.enter_context(Policy(POLICY, resources=json.loads(document)))
    return revision, policy, policy.catalog()


def main():
    with ExitStack() as handles:
        db = sqlite3.connect(":memory:")
        handles.callback(db.close)
        db.execute("CREATE TABLE resources(tenant TEXT, revision INTEGER, document TEXT,"
                   " PRIMARY KEY(tenant,revision))")
        publish(db, "north", 1, ["device-7"])
        publish(db, "south", 1, [])
        active = {tenant: load(db, handles, tenant) for tenant in ("north", "south")}
        facts = {"device": "device-7"}
        pinned = active["north"]
        assert pinned[1].execute(facts, 0)["outcome"] == "REVIEW"
        assert active["south"][1].execute(facts, 0)["outcome"] == "PASS"

        publish(db, "north", 2, "invalid list")
        try:
            active["north"] = load(db, handles, "north")
        except CodelError as exc:
            assert exc.diagnostic["code"] == "E_BINDING"
        else:
            raise AssertionError("invalid configuration was activated")
        assert active["north"] is pinned

        publish(db, "north", 3, [])
        active["north"] = load(db, handles, "north")
        revision, current, catalog = active["north"]
        assert current.execute(facts, 0)["outcome"] == "PASS"
        assert pinned[1].execute(facts, 0)["outcome"] == "REVIEW"
        # List contents are private. Changing only the data leaves the contract unchanged.
        assert catalog == pinned[2] and "device-7" not in json.dumps(catalog)
        print(json.dumps({"resources_revision": revision, "policy_revision": current.revision,
                          "catalog": catalog}, indent=2))


if __name__ == "__main__":
    main()
