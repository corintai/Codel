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
    binding = folder / "bindings.json"
    os.environ["SNAPSHOT_TEST_DB"] = "sqlite://" + str(folder / "data.sqlite")
    (folder / "input-schema.yaml").write_text("name: purchase\nfields: {user_id: {type: STRING, required: true}}\n")
    (folder / "registry.yaml").write_text("""codel: "0.1"
registry: [{when: "true", pipeline: risk}]
features:
  - name: payments
    type: AGGREGATION
    method: COUNT
    datasource: data
    entity: events
    dimension: user_id
    dimension_value: ${facts.user_id}
    window: 5m
  - name: age
    type: TEMPORAL
    method: TIME_SINCE
    datasource: data
    entity: events
    dimension: user_id
    dimension_value: ${facts.user_id}
    unit: MINUTES
    fallback: -1
lists:
  - {id: watch, datasource: data, match_type: PREFIX, cache_ttl: 60}
pipeline:
  id: risk
  name: Assess recent payments
  decision:
    - when: facts.user_id in list.watch
      results: {outcome: REVIEW}
    - when: feature.payments > 10
      results: {outcome: DECLINE, set: {count: "${feature.payments}", minutes: "${feature.age}"}}
    - default: true
      results: {outcome: PASS, set: {minutes: "${feature.age}"}}
""")
    rows = dict(table="events", field="records", keys=["user_id"], json=True,
                visible_at="at", watermark="wm", source_revision="rev")
    rule = dict(max_lag_seconds=5, source_revision="v1")
    cfg = dict(driver="sqlite", url_env="SNAPSHOT_TEST_DB", default_schema="main",
               resources=dict(payments=rows, age=rows, watch=dict(table="lists", field="members",
                                                                   json=True, visible_at="at")))
    binding.write_text(json.dumps(dict(datasources={"data": cfg}, freshness=dict(age=rule, payments=rule))))
    facts = {"user_id": "alice"}
    with sqlite3.connect(folder / "data.sqlite") as db, Policy(folder, bindings=binding) as policy:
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
        assert policy.execute(facts, 120) == {"outcome": "PASS", "set": {"minutes": -1}}
        for dim in ({}, {"user_id": "other"}, facts):
            payload = [dict(dim, event_timestamp="1970-01-01T00:00:10Z")] * 12
            db.execute("UPDATE events SET records=?", (json.dumps(payload),))
            db.commit()
            if dim == facts:
                assert policy.execute(facts, 120) == {"outcome": "DECLINE", "set": {"count": 12, "minutes": 1}}
            else:
                fails(policy, facts, "E_BINDING")
        # The previous List answer must not be reused at another cutoff.
        try:
            policy.execute({"user_id": "test-7"}, 121)
            raise AssertionError("cache leaked between cutoffs")
        except CodelError as e:
            assert e.diagnostic["code"] == "E_AS_OF_UNAVAILABLE"
print("SQL aggregation, temporal, list and dimension checks passed")
