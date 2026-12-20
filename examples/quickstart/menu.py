"""English terminal controls and decision inspection."""
import json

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
    detail = ", ".join(codes) or ", ".join(a["action"] for a in result.get("actions", []))
    suffix = f"  ·  {detail}" if detail else ""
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
