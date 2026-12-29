"""End-to-end SQL contracts through the embedded native runtime."""
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory

from corint_codel import CodelError, Policy


def fails(policy, facts, code):
    try:
        policy.execute(facts, 120)
    except CodelError as e:
        assert e.diagnostic["code"] == code, e
    else:
        raise AssertionError("unexpected success")


with TemporaryDirectory() as temp:
    folder = Path(temp)
    binding = folder / "resources.json"
    os.environ["SNAPSHOT_TEST_DB"] = "sqlite://" + str(folder / "data.sqlite")
    (folder / "input-schema.yaml").write_text("name: purchase\nfields: {user_id: {type: STRING, required: true}}\n")
    (folder / "registry.yaml").write_text("""codel: "0.1"
registry: [{when: "true", pipeline: risk}]
feature_group:
  - id: user_events
    from: events
    source:
      where:
        all:
          - status == "ok"
          - user_id == facts.user_id
    feature:
      - id: payments
        aggregate: {method: COUNT, window: 5min}
      - id: age
        temporal: {method: TIME_SINCE, unit: MINUTES}
pipeline:
  id: risk
  name: Assess recent payments
  decision:
    - when: facts.user_id in list.watch
      results: {outcome: REVIEW}
    - when: feature.age == null
      results: {outcome: HOLD}
    - when: feature.payments > 10
      results: {outcome: DECLINE, set: {count: "${feature.payments}", minutes: "${feature.age}"}}
    - default: true
      results: {outcome: PASS, set: {minutes: "${feature.age}"}}
""")
    time_fields = dict(dimensions=["user_id"])
    contracts = dict(
        events=dict(timestamp="occurred", aggregate=dict(**time_fields, methods=["COUNT"]), temporal=time_fields),
        watch=dict(description="Watched users", match_type="PREFIX",
                   key=dict(type="STRING", description="User ID")),
    )
    rows = dict(field="records", fields=dict(user_id="STRING", status="STRING", occurred="STRING", event_timestamp="INTEGER"),
                visible_at="at", watermark="wm", source_revision="rev")
    rule = dict(max_lag_seconds=5, source_revision="v1")
    cfg = dict(type="sql", driver="sqlite", url="${SNAPSHOT_TEST_DB}", default_schema="main",
               feature_sources=dict(events=dict(rows, **contracts["events"])), lists=dict(watch=dict(contracts["watch"], table="lists",
                   json=True, visible_at="at", cache_ttl=60)))
    binding.write_text(json.dumps(dict(provider=[dict(cfg, id="data")], freshness=dict(events=rule))))
    facts = {"user_id": "alice"}
    def check_inspection(policy, timestamp):
        for feature in ("payments", "age"):
            report = policy.inspect("feature." + feature)
            assert report["catalog_revision"] == policy.catalog()["revision"]
            assert report["node"]["timestamp"] == timestamp
            assert f"asset.events.fields.{timestamp}" in report["node"]["dependencies"]
            assert report["live_resources_verified"] is False

    with Policy(folder) as unbound:
        report = unbound.inspect("feature.payments")
        assert "timestamp" not in report["node"] and "catalog_revision" not in report
    with sqlite3.connect(folder / "data.sqlite") as db, Policy(folder, resources=binding) as policy:
        # Static inspection works before any SQL tables exist.
        check_inspection(policy, "occurred")
        db.executescript("""CREATE TABLE events(user_id TEXT, records TEXT, at INT, wm INT, rev TEXT);
        CREATE TABLE lists(members TEXT, at INT);
        INSERT INTO lists VALUES ('["test-"]',118);""")
        assert policy.execute({"user_id": "test-7"}, 120)["outcome"] == "REVIEW"
        db.execute("UPDATE lists SET members='[]'")
        db.commit()
        assert policy.execute({"user_id": "test-7"}, 120)["outcome"] == "REVIEW"
        fails(policy, facts, "E_AS_OF_UNAVAILABLE")
        db.execute("INSERT INTO events VALUES ('alice','[]',118,115,'v1')")
        db.commit()
        assert policy.execute(facts, 120) == {"outcome": "HOLD"}
        db.execute("UPDATE events SET records=?", (json.dumps([dict(facts, status="ok", occurred="invalid")]),))
        db.commit()
        fails(policy, facts, "E_PROVIDER")
        for dim in ({}, {"user_id": "other"}, facts):
            payload = [dict(dim, status="ok", event_timestamp=120, occurred="1970-01-01T00:00:10Z")] * 12
            payload.append(dict(dim, status="ignored", event_timestamp=120, occurred="1970-01-01T00:01:59Z"))
            db.execute("UPDATE events SET records=?", (json.dumps(payload),))
            db.commit()
            if dim == facts:
                assert policy.execute(facts, 120) == {"outcome": "DECLINE", "set": {"count": 12, "minutes": 1}}
            else:
                fails(policy, facts, "E_BINDING")
        # Only the binding changes. The other column is exactly at the exclusive cutoff.
        cfg["feature_sources"]["events"]["timestamp"] = "event_timestamp"
        binding.write_text(json.dumps(dict(provider=[dict(cfg, id="data")], freshness=dict(events=rule))))
        with Policy(folder, resources=binding) as switched:
            check_inspection(switched, "event_timestamp")
            check_inspection(policy, "occurred")
            assert switched.execute(facts, 120) == {"outcome": "PASS", "set": {"minutes": 0}}
        # The previous List answer must not be reused at another cutoff.
        try:
            policy.execute({"user_id": "test-7"}, 121)
            raise AssertionError("cache leaked between cutoffs")
        except CodelError as e:
            assert e.diagnostic["code"] == "E_AS_OF_UNAVAILABLE"
print("SQL aggregation, temporal, list and dimension checks passed")
