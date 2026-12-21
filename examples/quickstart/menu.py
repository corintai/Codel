"""English terminal controls and decision inspection."""
import json

from examples.test.inventory import ROOT, comparison
from .engine import explain


def choose(prompt, choices, default):
    while True:
        key = input(f"{prompt} [{default}] > ").strip().lower() or default
        if key == "q":
            raise EOFError
        if key in choices:
            return key
        print("Choose one of " + ", ".join(choices) + " or q to quit.")


def numbered(items):
    return {str(i): item for i, item in enumerate(items, 1)}


def show(label, value):
    print(label, json.dumps(value, ensure_ascii=False, indent=2))


def summary(case, record):
    result = record["result"]["Ok"]
    codes = [r["code"] for r in result.get("reasons", [])]
    actions = [a["action"] for a in result.get("actions", [])]
    suffix = ("  ·  " + ", ".join(codes) if codes else "") + "  ·  Next: " + (", ".join(actions) or "No action")
    if "reserved" in result.get("set", {}):
        suffix += f'  ·  Reserved: {result["set"]["reserved"]}'
    return f'{case["name_en"]}  →  {result["outcome"]}  (expected {case["expected"]["outcome"]}){suffix}'


def edit(request):
    fields = numbered(k for k in request if k != "operation")
    for number, field in fields.items():
        print(f"  {number}. {field} = {json.dumps(request[field], ensure_ascii=False)}")
    key = choose("Field number  ·  0 Cancel", [*fields, "0"], "0")
    if key == "0":
        return None
    while True:
        raw = input('New JSON value, e.g. 4000, "gold" or true (Enter cancels) > ').strip()
        if raw.lower() == "q":
            raise EOFError
        if not raw:
            return None
        try:
            value = json.loads(raw)
            json.dumps(value, allow_nan=False)
            return {**request, fields[key]: value}
        except (ValueError, RecursionError):
            print("Enter a valid JSON value. Put strings in double quotes.")


def inspect_case(cli, domain, env, group, index, baseline, path):
    cases = group["examples"]
    case = cases[index]
    request = case["request"]
    record = baseline
    print(f'\n{case["name_en"]}')
    while True:
        show("Input", request)
        show("Expected for the original input", case["expected"])
        show("Decision", record["result"]["Ok"])
        calls = [o["call"] for o in record.get("observations", [])]
        resources = [c["kind"] + "." + c["id"] for c in calls if c["id"]]
        skipped = [t["data"] for t in record.get("trace", []) if t["event"] == "skipped"]
        if resources:
            print("Resources used: " + ", ".join(dict.fromkeys(resources)))
        if skipped:
            print("Skipped steps: " + ", ".join(skipped))
        if case.get("writes") and request == case["request"]:
            show("Expected State writes", case["writes"])
        key = choose("E Edit and rerun  ·  T Trace  ·  P Policy  ·  0 Back", ["e", "t", "p", "0"], "0")
        if key == "0":
            return
        if key == "p":
            print(path.read_text(encoding="utf-8"))
        elif key == "t":
            show("Trace", record["trace"])
            show("Observations", record.get("observations", []))
        else:
            changed = edit(request)
            if changed is None:
                continue
            prefix = [c["request"] for c in cases[:index]]
            try:
                record = explain(cli, domain, env, [*prefix, changed])[-1]
            except RuntimeError as error:
                print(f"Could not evaluate the edit. Keeping the previous input.\n{error}")
                continue
            request = changed
            before, after = baseline["result"]["Ok"], record["result"]["Ok"]
            print(f'Original → edited: {before["outcome"]} → {after["outcome"]}')
            for field in ("set", "reasons", "actions"):
                if before.get(field) != after.get(field):
                    show(f"Original {field}", before.get(field))


def explore(cli, domain, env, group, records, path):
    cases = numbered(group["examples"])
    while True:
        key = choose("Case number  ·  P Policy  ·  0 Back  ·  Q Quit", [*cases, "p", "0"], "1")
        if key == "0":
            return
        if key == "p":
            print(path.read_text(encoding="utf-8"))
        else:
            index = int(key) - 1
            inspect_case(cli, domain, env, group, index, records[index], path)
        for number, case in cases.items():
            print(f"  {number}. {summary(case, records[int(number) - 1])}")


def differences(before, after, prefix=""):
    for name, value in after.items():
        field = f"{prefix}{name}"
        if isinstance(value, dict) and isinstance(before.get(name), dict):
            yield from differences(before[name], value, field + ".")
        elif name not in before or before[name] != value:
            yield f"{field}={json.dumps(value, ensure_ascii=False)}"
    for name in sorted(before.keys() - after.keys()):
        yield f"{prefix}{name} removed"


def request_line(request, previous):
    changed = list(differences(previous or {}, request))
    if not changed:
        return "Same request, next State"
    preview = ", ".join(changed)
    return preview if len(preview) <= 110 else preview[:107] + "..."


def comparison_text(domain, group):
    pair = comparison(domain, group)
    if not pair:
        return ""
    path, variant, baseline_calls = pair
    changed = dict(variant.get("changes", variant.get("facts", {})))
    changed.update(variant.get("responses", {}))
    before = group["examples"][0]["expected"]["outcome"]
    after = variant["expected"]["outcome"]
    skipped = [k for k in baseline_calls if k not in variant.get("calls", [])]
    detail = f"  ·  Skips {', '.join(skipped)}" if skipped else ""
    if group["pipeline"] == "ingest_document":
        detail += "  ·  Offline State starts at two strikes"
    return (f"Offline comparison (expected)  ·  {variant['name']}  ·  {before} → {after}\n"
            f"  {request_line(changed, {})}{detail}\n  {path.relative_to(ROOT.parent)}")
