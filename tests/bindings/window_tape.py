"""Record once in Shanghai. Each native binding reads the same tape in New York."""
import json
import os
from datetime import datetime
from pathlib import Path

from corint_codel import Policy


def instant(value):
    return int(datetime.fromisoformat("2026-" + value + "+08:00").timestamp())


facts = {"user_id": "a"}
at = instant("05-15T14:00:00")
events = [
    "01-31T23:59:59", "02-01T00:00:00", "02-15T14:00:00", "03-01T00:00:00",
    "04-30T23:59:59", "05-01T00:00:00", "05-15T13:50:00", "05-15T14:00:00",
]
rows = [dict(facts, at=instant(event)) for event in events]
expected = {"outcome": "PASS", "set": {"rolling": 5, "current": 4, "completed": 4, "recent": 1}}
resources = {"provider": [{
    "id": "source", "type": "sql", "driver": "sqlite", "url": "sqlite::memory:",
    "default_schema": "main", "feature_sources": {"events": {
        "description": "Payment events", "fields": {"user_id": "STRING", "at": "INTEGER"},
        "timestamp": "at", "aggregate": {"dimensions": ["user_id"], "methods": ["COUNT"]},
    }},
}]}

root = "tests/bindings/calendar"
with Policy(root, lambda _: {"timestamp": "at", "rows": rows}) as policy:
    tape = policy.record(facts, at)
    assert tape["result"]["Ok"] == expected, tape["result"]
    with Policy(root, resources=resources) as bound:
        catalog = bound.catalog()
    assert policy.replay(tape, catalog=catalog) == policy.simulate(tape, catalog=catalog) == expected
    assert len(tape["observations"]) == 4
    (Path(os.environ["CODEL_TAPES"]) / "calendar.json").write_text(json.dumps(tape))
