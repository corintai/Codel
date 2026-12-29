import json
from pathlib import Path
from corint_codel import Policy

record = Path("record.json").read_text(encoding="utf-8")
catalog = json.loads(Path("scenario.json").read_text(encoding="utf-8"))["resource_contracts"]

with Policy("policy") as policy:
    print(json.dumps(policy.replay(record, catalog=catalog), ensure_ascii=False))
