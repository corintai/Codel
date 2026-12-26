import json
from pathlib import Path
from corint_codel import Policy

record = Path("record.json").read_text(encoding="utf-8")
catalog = json.loads(Path("catalog.json").read_text(encoding="utf-8"))

with Policy("policy") as policy:
    print(json.dumps(policy.replay(record, catalog=catalog), ensure_ascii=False))
