"""Require positive evidence of completed workloads, even on a zero exit code."""
import csv
import json
import re

from suite import inventory, scenario_groups
from examples.test.contracts import SEQUENCES

_, LOCAL, EXTERNAL = inventory()

# Each line is emitted after the final assertion in the corresponding script.
MARKERS = {
    "quickstart": [f"{LOCAL} passed, 0 failed, {EXTERNAL} skipped", "Quickstart editing, trace and State isolation passed"],
    "models": [f"{driver} predictions and artifact pin passed" for driver in ("lightgbm", "xgboost")],
    "model_http": ["HTTP model identity, typed inputs, batching, deadline and failure checks passed"],
    "snapshots": ["SQL aggregation, temporal, list and dimension checks passed"],
    "actions": ["CLI crash recovery preserved State and redelivered only the unconfirmed target"],
    "action_brokers": ["Kafka and RabbitMQ each received exactly one confirmed delivery"],
    "agent_actions": ["Recovered only the SMS provider. One Kafka event, one webhook and one simulated SMS.",
                      "Repeated request ID: no duplicate quota increment or Kafka message."],
    "state_databases": [f"{db} State writes, replay and reopen passed" for db in ("sqlite", "postgres", "redis")],
    "databases": ["Redis scalar, Hash, JSON, missing values and invalid components passed",
                  *[f"{db} direct lookup, typed parameters, history and freshness passed"
                    for db in ("mysql", "clickhouse")]],
    "files": ["Local, S3, GCS and OSS snapshots, caching and integrity passed"],
    "packages": ["CLI, SDK installers and Rust consumer passed"],
}
MIN_TESTS = {"neo4j": 2, "unit-release": 28, "unit-runtime": 23, "unit-acceptance": 29, "unit-semantics": 8,
             "unit-benches": 7, "negative-controls": 2, "workspace": 507, "core": 119,
             "preserve-order": 23}
LANGUAGE = ("generated_expressions_match_reference_and_replay",
            "mutated_documents_never_panic_or_change_between_runs",
            "integer_arithmetic_matches_wide_oracle_and_replay",
            "fuzz_expression_and_json_inputs_are_deterministic")
TIMINGS = {"host": {"rust_sync", "rust_resume", "replay", "historical_diff"},
           "bench-node": {"node_execute", "node_executeAsync"},
           "bench-python": {"python_sync", "python_async", "ctypes_preencoded"}}


def validate(check, log):
    name = check.name
    lines = log.splitlines()
    if check.command[:2] == ["cargo", "test"] or name.startswith("sql-"):
        totals = re.findall(r"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored;", log, re.M)
        passed = sum(int(n) for n, _ in totals)
        ignored = sum(int(n) for _, n in totals)
        if passed < MIN_TESTS.get(name, 1) or "test result: FAILED" in log:
            raise ValueError(f"incomplete Rust tests ({passed} passed)")
        if name in ("scenarios", "workspace"):
            expected = [f"test language::{case} ... ok" for case in LANGUAGE]
            minimum = 11 if "language::" in check.command else 44
            if passed < minimum or any(lines.count(test) != 1 for test in expected):
                raise ValueError("language fuzz, mutation or arithmetic tests missing or duplicated")
        if name in ("workspace", "sqlite") and "test tests::queries::sqlite_prepared_aggregates ... ok" not in lines:
            raise ValueError("SQLite aggregate test missing")
        if name.startswith("sql-"):
            if ("Testing " + name[4:] not in lines or passed != 1 or
                    lines.count("test tests::queries::external_prepared_aggregates ... ok") != 1):
                raise ValueError("external aggregate test or expected backend missing")
        if ignored and (name != "workspace" or ignored != 1 or
                        "tests::queries::external_prepared_aggregates ... ignored" not in log):
            raise ValueError(f"{ignored} unexpected ignored tests")
        return f"{passed} passed" + (" (external SQL is separate)" if ignored else "")
    if "unittest" in check.command:
        count = re.search(r"^Ran ([1-9]\d*) tests? in ", log, re.M)
        if not count or int(count[1]) < MIN_TESTS.get(name, 1) or "OK" not in lines:
            raise ValueError("empty, incomplete or skipped unit tests")
        return f"{count[1]} passed"
    if name in ("examples", "example_databases"):
        rows = re.findall(r"^(\S+): (\d+) cases passed, (\d+) skipped$", log, re.M)
        counts = {domain: int(n) for domain, n, _ in rows}
        if (not rows or len(rows) != len(counts) or counts != check.expected_cases
                or any(int(skipped) for _, _, skipped in rows)):
            raise ValueError("incomplete business cases")
        return f"{sum(counts.values())} cases"
    if name in MARKERS:
        missing = [line for line in MARKERS[name] if lines.count(line) != 1]
        if missing:
            raise ValueError("missing or duplicate completion evidence: " + ", ".join(missing))
        return f"{len(MARKERS[name])} verified milestones"
    if name == "runtime-home":
        home = json.loads(log)
        if home["resources_revision"] != 3 or not home["policy_revision"] or not home["catalog"]["lists"]:
            raise ValueError("incomplete runtime reload")
    if name == "bindings" and not re.search(
            r"^Python, Node, Java and Go passed shared contracts and 16 numeric replay checks for [a-f0-9]{64}$",
            log, re.M):
        raise ValueError("missing multi-language replay checks")
    if name == "docs" and "Checked documentation, offline bundle and risk Catalog" not in log:
        raise ValueError("documentation checks missing")
    return ""


def artifact_summary(check, data):
    if check.name in ("example_databases", "examples"):
        selected = {check.command[i + 1] for i, flag in enumerate(check.command) if flag == "--group"}
        groups = {f"{domain}/{g['pipeline']}": g for domain in check.expected_cases for g in scenario_groups(domain)
                  if not selected or g["pipeline"] in selected}
        if data.keys() != groups.keys():
            raise ValueError("incomplete scenario coverage")
        for label, group in groups.items():
            row = data[label]
            if row.get("missing") or len(row["cases"]) != len(group["examples"]):
                raise ValueError(f"{label}: skipped or missing cases")
            probes = row.get("state_probes", [])
            if (len(probes) != SEQUENCES.get(group["pipeline"], 0)
                    or any("writes" not in probe["asserted"] or not probe["decision_rows"] for probe in probes)):
                raise ValueError(f"{label}: incomplete State sequence")
            for case, example in zip(row["cases"], group["examples"], strict=True):
                legacy_name = example.get("coverage_name", example["name_en"])
                if (not case["decision_rows"] or case.get("id") != example["id"]
                        or not legacy_name or case.get("name") != legacy_name
                        or case["outcome"] != example["expected"]["outcome"]
                        or not {"outcome", "actions", "reasons", "writes", "models"}.issubset(case["asserted"])):
                    raise ValueError(f"{label}: incomplete decision evidence")
        return f"{sum(check.expected_cases.values())} cases, {len(groups)} pipelines"
    if check.name == "matrix":
        kind = "ok" if "--cargo-log" in check.command else "mapped"
        if (not data["tests"] or not data["topics"] or data["unmapped"] or data["issues"]
                or data["counts"] != {kind: data["tests"]}):
            raise ValueError("incomplete semantic matrix")
        return f"{data['topics']} topics, {data['tests']} tests ({kind})"
    if check.name == "reference":
        rows = data["results"]
        if (data["source"] != "reference" or data["semantic_pass"] != 24 or data["unexpected_changes"]
                or len(rows) != 24 or len({row["id"] for row in rows}) != 24
                or not all(row["semantic_pass"] and not row["unexpected"] for row in rows)):
            raise ValueError("incomplete reference submission")
        return "24 reference tasks"
    if check.name == "stress":
        cmd = check.command
        def arg(flag):
            return int(cmd[cmd.index(flag) + 1])
        rounds = data["rounds"]
        n = data["concurrent_requests"]
        interval = arg("--restart-every")
        if (rounds < 1 or n < 1 or data["concurrency"] != arg("--concurrency")
                or n != rounds * arg("--concurrency")
                or ("--rounds" in cmd and rounds != arg("--rounds"))
                or ("--seconds" in cmd and data["elapsed_seconds"] < arg("--seconds"))
                or data["handoffs"] != (rounds // interval if interval else 0)
                or data["decisions"] != n + rounds + data["handoffs"] + 1
                or data["resources"]["samples"] != rounds + 1
                or data["resources"]["violations"]):
            raise ValueError("incomplete stress run or resource growth")
        return f"{n} requests, {data['handoffs']} handoffs"
    if check.name == "performance":
        if data["runs"] != 3 or len(data["measurements"]) != 8 or data.get("regressions"):
            raise ValueError("incomplete median report or performance regression")
        return "3 samples per workload"
    raise ValueError(f"unknown evidence format for {check.name}")


def timing_summary(check, path):
    with path.open() as stream:
        rows = list(csv.reader(line for line in stream if not line.startswith("#")))
    if not rows or rows[0] != ["method", "p50_ns", "p95_ns", "p99_ns"]:
        raise ValueError("invalid timing header")
    expected = TIMINGS[check.name]
    if len(rows) != 1 + len(expected) or {r[0] for r in rows[1:] if r} != expected:
        raise ValueError("missing or duplicate benchmark workload")
    for _, p50, p95, p99 in rows[1:]:
        if not 0 < int(p50) <= int(p95) <= int(p99):
            raise ValueError("invalid latency percentiles")
    return f"{len(expected)} workloads"
