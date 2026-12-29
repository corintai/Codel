"""Import and export the two complementary Purchase rules in the DRL example."""
import json
from pathlib import Path
import re
import sys


HEADER = re.compile(
    r"\s*package\s+demo\s*;\s*declare\s+Purchase\s+"
    r"amount\s*:\s*int\s+outcome\s*:\s*String\s+end\s+"
)
RULE = re.compile(
    r'rule\s+"(?P<name>[A-Za-z][A-Za-z0-9 ]*)"\s+when\s+'
    r'\$p\s*:\s*Purchase\s*\(\s*amount\s*(?P<operator>>=|<)\s*(?P<threshold>0|[1-9][0-9]{0,9})\s*\)\s+'
    r'then\s+\$p\.setOutcome\(\s*"(?P<outcome>APPROVE|REVIEW|DECLINE)"\s*\)\s*;\s*end\b\s*'
)


SCHEMA = "name: purchase\nfields: {amount: {type: INTEGER, required: true}}\n"


def parse_rules(text):
    header = HEADER.match(text)
    if not header:
        raise ValueError("Expected the demo.Purchase declaration from purchase.drl.")
    # Consume the whole source. Skipping an unknown clause could change the decision.
    pos = header.end()
    rules = {}
    for _ in range(2):
        rule = RULE.match(text, pos)
        if not rule:
            raise ValueError("Expected a Purchase amount test and a single setOutcome call.")
        rules[rule['operator']] = rule
        pos = rule.end()
    if pos != len(text) or len(rules) != 2:
        raise ValueError("Expected exactly one >= rule and one < rule.")
    high, low = rules[">="], rules["<"]
    if (high["name"] == low["name"] or high["threshold"] != low["threshold"]
            or int(high["threshold"]) > 2147483647):
        raise ValueError("Use distinct rule names and the same nonnegative Java int threshold.")

    return high, low


def translate(text):
    high, low = parse_rules(text)
    # Only complementary guards make it safe to express the '<' rule as the default.
    policy = f"""codel: "0.1"
registry:
  - pipeline: purchase
    when: "true"
---
pipeline:
  id: purchase
  name: Purchase decision
  decision:
    - when: facts.amount >= {high['threshold']}
      results: {{outcome: {high['outcome']}}}
    - default: true
      results: {{outcome: {low['outcome']}}}
"""
    mapping = {f"pipeline.purchase.decision[{i}]": {"file": "snapshot/purchase.drl", "rule": rule['name']}
               for i, rule in enumerate((high, low))}
    return policy, mapping


def import_policy(request):
    source = Path(request["inputs"]["scope"]).read_bytes()
    policy, mapping = translate(source.decode("utf-8"))
    root = Path(request["output"])
    part = root / "purchase"
    part.mkdir()
    (part / "resources.json").write_text(json.dumps({
        "input-schema.yaml": SCHEMA, "registry.yaml": policy,
    }))
    (part / "snapshot").mkdir()
    (part / "snapshot/purchase.drl").write_bytes(source)
    (part / "source-map.json").write_text(json.dumps(mapping, indent=2))
    (root / "policies.json").write_text(json.dumps([{"id": "purchase", "read_only": False}]))
    return {"policies": "policies.json"}


def export_policy(request):
    source = Path(request["inputs"]["source"])
    candidate = Path(request["inputs"]["codel"])
    if ({p.name for p in candidate.iterdir()} != {"registry.yaml", "input-schema.yaml"}
            or (candidate / "input-schema.yaml").read_bytes() != SCHEMA.encode()):
        raise ValueError("Keep the generated file set and input schema unchanged.")

    # Read only the editable literals. Re-translation below checks the whole candidate.
    policy = (candidate / "registry.yaml").read_bytes().decode("utf-8")
    limits = re.findall(r"^    - when: facts[.]amount >= (0|[1-9][0-9]{0,9})$", policy, re.M)
    outcomes = re.findall(r"^      results: [{]outcome: (APPROVE|REVIEW|DECLINE)[}]$", policy, re.M)
    if len(limits) != 1 or len(outcomes) != 2 or int(limits[0]) > 2147483647:
        raise ValueError("Only the integer threshold and two outcome values can change.")

    text = (source / "snapshot/purchase.drl").read_bytes().decode("utf-8")
    edits, changes = [], []
    for rule, outcome in zip(parse_rules(text), outcomes):
        for field, value in (("threshold", limits[0]), ("outcome", outcome)):
            if rule[field] != value:
                edits.append((*rule.span(field), value))
                changes.append(dict(rule=rule['name'], field=field, before=rule[field], after=value))

    # Replace right to left so different literal lengths never shift another span.
    for start, end, value in sorted(edits, reverse=True):
        text = text[:start] + value + text[end:]
    if translate(text)[0] != policy:
        raise ValueError("The exported DRL cannot reproduce this registry. Keep its generated structure and formatting.")

    root = Path(request["output"])
    (root / "native").mkdir()
    (root / "native/purchase.drl").write_bytes(text.encode("utf-8"))
    (root / "changes.json").write_text(json.dumps(changes, indent=2) + "\n")
    return dict(native="native", changes="changes.json")


def reply(**message):
    print(json.dumps(message), flush=True)


def main():
    hello = json.loads(sys.stdin.readline())
    if hello.get("op") != "describe" or 1 not in hello.get("supported_protocols", []):
        raise SystemExit(1)
    reply(op="describe", protocol=1, adapter_id="drools", adapter_version="1.2.0",
          operations=["import", "export"], source_formats=["drools-drl/purchase-v1"])
    line = sys.stdin.readline()
    if not line:  # Installation or inspection only.
        return
    request = json.loads(line)
    op = request["op"]
    operations = {"import": import_policy, "export": export_policy}
    if op not in operations or request["protocol"] != 1:
        raise SystemExit(1)
    try:
        artifacts = operations[op](request)
    except ValueError as error:
        reply(op=op, protocol=1, ok=False, artifacts={}, diagnostics=[{
            "code": "E_DROOLS_UNSUPPORTED", "message": str(error)
        }])
        return
    reply(op=op, protocol=1, ok=True, artifacts=artifacts, diagnostics=[])


if __name__ == "__main__":
    main()
