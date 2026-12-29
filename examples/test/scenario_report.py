"""Report top-level step coverage separately from calls and asserted effects."""
import json
import subprocess


def declaration(cli, policy, pipeline):
    output = subprocess.check_output([cli, "inspect", "--offline", "--no-daemon", "-p", policy, "pipeline." + pipeline])
    node = json.loads(output)["node"]
    steps = [item["id"] for item in node["definition"].get("step", [])]
    return dict(source=node["source"], dependencies=sorted(node["dependencies"]), declared=steps,
                decision_count=len(node["definition"]["decision"]), cases=[])


def observation(pipeline, record, asserted):
    trace = record["trace"]

    def top(event):
        return [t["data"] for t in trace if t["event"] == event and t["path"] == [pipeline]]

    if not top("row"):
        raise ValueError(f"No decision trace for {pipeline}")
    calls = [o["call"] for o in record.get("observations", [])]
    nested = [dict(path=t["path"], row=t["data"]) for t in trace if t["event"] == "row" and len(t["path"]) > 1]
    return dict(executed=top("step"), skipped=top("skipped"), decision_rows=top("row"), nested_rows=nested,
                calls=[c["kind"] + ("." + c["id"] if c["id"] else "") for c in calls], asserted=asserted,
                outcome=record["result"]["Ok"]["outcome"])


def record_case(row, pipeline, case, record):
    expected = case["expected"]
    asserted = ["outcome", "actions", "reasons", "models", "writes"]
    asserted.extend("set." + k for k in expected.get("set", {}))
    result = observation(pipeline, record, asserted)
    # Keep the existing coverage labels for consumers migrating to stable IDs.
    result.update(id=case["id"], name=case.get("coverage_name", case["name_en"]),
                  actions=[a["action"] for a in expected.get("actions", [])],
                  reasons=[r["code"] for r in expected.get("reasons", [])])
    row["cases"].append(result)


def finish(row):
    records = row["cases"] + row.get("state_probes", [])
    executed = {s for case in records for s in case["executed"]}
    row["unreached"] = sorted(set(row["declared"]) - executed)
    hit = {i for case in records for i in case["decision_rows"]}
    row["unreached_decisions"] = sorted(set(range(row["decision_count"])) - hit)
    row["executed"] = sorted(executed)
    row["skipped"] = sorted({s for case in records for s in case["skipped"]})
