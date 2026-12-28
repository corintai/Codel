#!/usr/bin/env python3
"""Offline Codel task runner. Only a trusted host supplies the CLI executable."""
import argparse
import json
import math
import os
import re
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
KINDS = ("generate", "understand", "edit", "repair", "verify", "migrate")
SOURCES = ("input-schema.yaml", "registry.yaml", "shared.yaml")
OUTPUT = dict(zip(KINDS, ("registry.yaml", "answer.json", "registry.yaml",
                          "registry.yaml", "suite.json", "shared.yaml")))


def read(path):
    def unique(pairs):
        result = dict(pairs)
        if len(pairs) != len(result):
            raise ValueError("duplicate JSON key")
        return result
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def save(root, files):
    root.mkdir()
    for name, data in files.items():
        (root / name).write_bytes(data)


def task(kind, spec):
    fields = spec["witness"].keys()
    feature = spec["feature"]
    subject = f"feature.{feature}"
    predicate = f"{subject} {spec['test']}"
    prompts = {
        "generate": f"Write registry.yaml using the supplied {subject} and pipeline ID {spec['pipeline']}.",
        "understand": f"Inspect {subject}. Write answer.json with source (filename), dependencies (sorted direct qualified IDs), and impact (sorted transitive consumer IDs including registry entries).",
        "edit": f"Change only the pipeline threshold to {subject} {spec['edit']}. Preserve comments.",
        "repair": "Fix the invalid condition in registry.yaml. Keep using the shared Feature and preserve comments.",
        "verify": "Write a v1 verify suite in suite.json. Catch the supplied boundary bug and pass the intended policy. Include at least three distinct cases and the specified witness with both fields in domains.",
        "migrate": "Convert shared.yaml to concise expression syntax. Preserve comments, resource IDs and behavior.",
    }
    schema = "name: request\nfields:\n" + "".join(
        f"  {k}: {{type: INTEGER, required: true}}\n" for k in fields)
    shared = f"""# Shared by the policy and its audit report.
feature:
  - id: {feature}
    expression: {spec['expression']}
"""
    registry = f"""codel: "0.1"
import:
  features: [shared.yaml]
registry: [{{when: "true", pipeline: {spec['pipeline']}}}]
pipeline:
  id: {spec['pipeline']}
  # Keep the default decision last.
  decision:
    - when: {predicate}
      results: {{outcome: {spec['outcome']}}}
    - default: true
      results: {{outcome: {spec['otherwise']}}}
"""
    reference = dict(zip(SOURCES, map(str.encode, (schema, registry, shared))))
    initial = reference.copy()
    initial["prompt.txt"] = (spec["goal"] + "\n" + prompts[kind] +
                             f"\nChange only {OUTPUT[kind]}.\n").encode()
    if kind == "generate":
        del initial["registry.yaml"]
    if kind in ("repair", "verify"):
        bad = spec["repair"] if kind == "repair" else f"{subject} {spec['fault']}"
        initial["registry.yaml"] = registry.replace(predicate, bad).encode()
    if kind == "migrate":
        legacy = "    type: EXPRESSION\n"
        if spec["test"].startswith(">"):
            legacy += "    method: EXPRESSION\n"
        initial["shared.yaml"] = shared.replace("    expression:", legacy + "    expression:").encode()
    return initial, reference


def run(cli, root, *args, rejected=False):
    cmd = [cli, "--no-daemon", "--home", root / "home", *args]
    result = subprocess.run(cmd, cwd=root, capture_output=True, timeout=30)
    if result.returncode != int(rejected):
        raise ValueError(f"{args[0]} returned {result.returncode}: {result.stderr[:240]!r}")
    return json.loads(result.stderr if rejected else result.stdout)


def reference_answer(kind, spec, reference, inspect):
    if kind == "understand":
        node = inspect["node"]
        return json.dumps(dict(source=node["source"], dependencies=sorted(node["dependencies"]),
                               impact=sorted(inspect["impact"]))).encode()
    if kind == "verify":
        witness = spec["witness"]
        k, v = next(iter(witness.items()))
        domains = {name: [val] for name, val in witness.items()}
        domains[k] = {"boundary": v}
        when = f"{spec['expression']} {spec['test']}"
        suite = {"schema_version": 1, "as_of": 1000, "facts": {}, "domains": domains,
                 "assertions": [
                     {"id": "trigger", "when": when, "outcome": spec["outcome"]},
                     {"id": "default", "when": {"not": [when]}, "outcome": spec["otherwise"]}]}
        return json.dumps(suite).encode()
    if kind == "edit":
        return reference["registry.yaml"].replace(spec["test"].encode(), spec["edit"].encode())
    return reference[OUTPUT[kind]]


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def score(cli, root, kind, spec, expected, initial, reference, submitted, unexpected):
    def invoke(*args, **options):
        return run(cli, root, *args, **options)

    save(root / "reference", reference)
    save(root / "start", initial)
    field = OUTPUT[kind]
    resource = "feature." + spec["feature"]
    info = invoke("inspect", "-p", "reference", resource)
    if submitted is None:
        files = initial.copy()
        files[field] = reference_answer(kind, spec, reference, info)
    else:
        require(submitted.is_dir() and not submitted.is_symlink(), "missing task directory")
        files = {}
        for path in submitted.iterdir():
            if not path.is_file() or path.is_symlink() or path.stat().st_size > 65536:
                unexpected.append(path.name)
                raise ValueError("expected regular answer files up to 64 KiB")
            files[path.name] = path.read_bytes()
    unexpected.extend(sorted(k for k in files.keys() | initial.keys()
                             if k != field and files.get(k) != initial.get(k)))
    require(field in files, f"missing {field}")
    # Score only the permitted edit so collateral changes cannot alter the oracle.
    candidate = {**initial, field: files[field]}
    save(root / "answer", candidate)
    if kind == "understand":
        answer = read(root / "answer" / field)
        require(answer == {"source": "shared.yaml", "impact": expected["impact"],
                           "dependencies": sorted("facts." + k for k in expected["fields"])},
                "incorrect dependency graph")
        return
    if kind == "verify":
        report = invoke("verify", "-p", "reference", "--candidate", "answer",
                        "--suite", "answer/suite.json", rejected=True)
        good, bad = report["reports"]
        domains = read(root / "answer" / field)["domains"]
        distinct = math.prod(3 if isinstance(v, dict) else len(set(v)) for v in domains.values())
        require(distinct >= 3 and good["status"] == "passed_declared_domain"
                and bad["status"] == "counterexample" and bad["failed_requests"] == 0
                and any(e["variation"] == expected["witness"] and e["field"] == "outcome"
                        for e in bad["counterexamples"]), "missing boundary counterexample")
        return
    if kind == "repair":
        diagnostic = invoke("inspect", "-p", "start", rejected=True)
        require(diagnostic["code"] == expected["error"] and
                diagnostic["field"] == "/pipeline/decision/0/when", "unexpected repair diagnostic")
    if kind == "migrate":
        before = invoke("migrate", "-p", "start", "--dry-run")
        require(any(d["code"] == "deprecated_expression_feature" for d in before["diagnostics"]),
                "missing migration warning")
        after = invoke("migrate", "-p", "answer", "--dry-run")
        require(after["status"] == "compatible", "migration warnings remain")
    if kind == "edit" and submitted is None:
        before = spec["test"]
        edits = {"revision": info["revision"], "edits": [
            {"file": field, "before": before, "after": spec["edit"]}]}
        (root / "patch.json").write_text(json.dumps(edits))
        preview = invoke("patch", "-p", "start", "--dry-run", "patch.json")
        require(preview["changed_files"] == [field] and
                (root / "start" / field).read_bytes() == initial[field], "invalid patch preview")
    if kind != "generate":
        for line in initial[field].splitlines():
            if line.strip().startswith(b"#") and line not in files[field].splitlines():
                unexpected.append(field + ":comment")
    report = invoke("verify-changes", "-p", "reference", "--against", "answer")
    pipeline = "pipeline." + spec["pipeline"]
    allowed = {pipeline} if kind in ("generate", "edit", "repair") else set()
    unexpected.extend(sorted(set(report["changed_resources"]) - allowed))
    if kind in ("generate", "edit", "repair"):
        usage = invoke("inspect", "-p", "answer", resource)
        require(usage["node"]["source"] == "shared.yaml" and pipeline in usage["impact"],
                "pipeline must use the shared Feature")
    if kind == "edit":
        # Accept spacing differences around the requested threshold, but no
        # other changes inside the otherwise permitted pipeline.
        baseline = invoke("inspect", "-p", "reference", pipeline)["node"]["definition"]
        actual = invoke("inspect", "-p", "answer", pipeline)["node"]["definition"]
        op, value = spec["edit"].split()
        condition = actual["decision"][0].get("when")
        if isinstance(condition, str) and re.fullmatch(
                rf"\s*{re.escape(resource)}\s*{re.escape(op)}\s*{value}\s*", condition):
            actual["decision"][0]["when"] = baseline["decision"][0]["when"]
        if actual != baseline:
            unexpected.append(pipeline)
            raise ValueError("only the requested threshold may change")
    rows = [{"schema_version": 1, "kind": "event", "id": str(i), "as_of": 1000,
             "facts": dict(zip(expected["fields"], case)), "observations": []}
            for i, case in enumerate(expected["cases"])]
    (root / "input.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
    def decisions(policy):
        output = policy + "-results"
        invoke("backtest", "-p", policy, "--dataset", "input.jsonl",
               "--output-format", "jsonl", "--output", output)
        data = (root / output / "decisions.jsonl").read_text().splitlines()
        require(len(data) == len(rows), "incomplete result")
        results = []
        for i, line in enumerate(data):
            row = json.loads(line)
            require(row["status"] == "ok" and row["id"] == str(i), f"invalid decision {i}")
            results.append(row["candidate"]["decision"])
        return results

    actual = decisions("answer")
    for i, decision in enumerate(actual):
        target = expected["cases"][i][3 if kind == "edit" else 2]
        require(decision == {"outcome": target}, f"incorrect decision {i}")
    if kind in ("generate", "repair"):
        # A reference in an unreachable condition is not evidence of use.
        shared = reference["shared.yaml"].replace(spec["expression"].encode(), b'"0"')
        save(root / "probe", {**candidate, "shared.yaml": shared})
        require(decisions("probe") != actual, "decisions ignore the shared Feature")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path(os.getenv("CARGO_TARGET_DIR", HERE.parents[1] / "target")) / "debug/codel")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--prepare", type=Path)
    mode.add_argument("--submissions", type=Path)
    args = parser.parse_args()
    if args.prepare:
        args.prepare.mkdir()
    tasks = read(HERE / "tasks.json")
    require(len(tasks) == 4, "invalid task set")
    if not args.prepare:
        expected = read(HERE / "expected.json")
        require(tasks.keys() == expected.keys(), "mismatched oracles")
    results = []
    for domain, spec in tasks.items():
        for kind in KINDS:
            key = f"{domain}-{kind}"
            initial, reference = task(kind, spec)
            if kind == "verify":
                initial["prompt.txt"] += ("Witness: " + json.dumps(spec["witness"]) + "\n").encode()
            if args.prepare:
                save(args.prepare / key, initial)
                continue
            unexpected = []
            row = dict(id=key, semantic_pass=False, unexpected=unexpected)
            try:
                with tempfile.TemporaryDirectory() as tmp:
                    score(args.cli.resolve(), Path(tmp), kind, spec, expected[domain], initial, reference,
                          args.submissions / key if args.submissions else None, unexpected)
                row["semantic_pass"] = True
            except (KeyError, IndexError, TypeError, OSError, ValueError, subprocess.TimeoutExpired) as e:
                row["error"] = str(e)
            results.append(row)
    if args.prepare:
        return 0
    passed = sum(r["semantic_pass"] for r in results)
    collateral = sum(bool(r["unexpected"]) for r in results)
    print(json.dumps(dict(schema_version=1, source="host" if args.submissions else "reference",
                          tasks=len(results), semantic_pass=passed, unexpected_changes=collateral,
                          results=results), indent=2))
    return int(passed != len(results) or collateral > 0)


if __name__ == "__main__":
    raise SystemExit(main())
