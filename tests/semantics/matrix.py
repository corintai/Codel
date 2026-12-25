"""Check traceability of selected Codel contracts to Rust tests, with optional run evidence."""
import argparse
from functools import cache
import subprocess
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "docs/runbooks/semantic-coverage.md"
KINDS = ("positive", "negative", "boundary")
RULE = re.compile(r"\| `(R\d+)` \| \[([^]]+)]\(([^)]+)\) \| .* \| `([EW]_\w+)` \|")
TEST = re.compile(r"^([ \t]*)((?:#\[[^\n]+\]\s*)+)fn (\w+)\(\)", re.M)
BLOCK = re.compile(r"^ *(?:```|~~~).*?^ *(?:```|~~~)[ \t]*$|^(#+) ([^\n]+)", re.M | re.S)


def unique(items):
    out = {}
    for key, value in items:
        if key in out:
            raise ValueError(f"duplicate key {key}")
        out[key] = value
    return out


def rules(index):
    found = {}
    for line in index.splitlines():
        if not re.match(r"^\s*\|\s*`?R\d", line):
            continue
        match = RULE.fullmatch(line)
        if not match or match[1] in found:
            raise ValueError(f"invalid or duplicate rule {line}")
        found[match[1]] = match.groups()[1:]
    if not found:
        raise ValueError("no indexed rules")
    return found


def section(target):
    filename, _, anchor = target.partition("#")
    path = (ROOT / filename).resolve()
    if path.suffix != ".md" or not path.is_relative_to(ROOT):
        raise ValueError(f"invalid topic {target}")
    body = path.read_text()
    # Include nested sections and examples. A YAML comment cannot end a section.
    headings = [m for m in BLOCK.finditer(body) if m[1]]
    for i, heading in enumerate(headings):
        if re.sub(r"[^\w -]", "", heading[2].lower()).replace(" ", "-") == anchor:
            end = next((m.start() for m in headings[i + 1:] if len(m[1]) <= len(heading[1])), len(body))
            return heading[2], sha256(body[heading.start():end].strip().encode()).hexdigest()
    raise ValueError(f"unknown heading {target}")


@cache
def cargo_targets():
    data = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version=1"], cwd=ROOT))
    return {Path(t["src_path"]).resolve(): (pkg["name"], t["name"])
            for pkg in data["packages"] for t in pkg["targets"]
            if t["test"] and set(t["kind"]) & {"test", "lib", "rlib"}}


def target_for(path, name):
    parts = name.split("::")[:-1]
    if path.parent == ROOT / "tests":
        root = ROOT / "tests/scenarios.rs"
        if parts != [path.stem] or f"mod {path.stem};" not in root.read_text().splitlines():
            raise ValueError(f"wrong scenario module {name}")
    elif path.parent.name == "tests" and path.parent.parent.name != "src":
        root = path
        if parts:
            raise ValueError(f"wrong integration target {name}")
    else:
        src = next(parent for parent in path.parents if parent.name == "src")
        root = src / "lib.rs"
        modules = list(path.relative_to(src).with_suffix("").parts)
        if parts not in (modules, modules + ["tests"]):
            raise ValueError(f"wrong library module {name}")
    if root not in cargo_targets():
        raise ValueError(f"missing Cargo target {root}")
    return cargo_targets()[root]


def schema_digests(version):
    folder = ROOT / "spec" / version / "schema"
    return {p.name: sha256(p.read_bytes()).hexdigest() for p in sorted(folder.glob("*.json"))}


def rust_test(case):
    label, source, name = case
    path = (ROOT / source).resolve()
    if (not label or "|" in label or not path.is_relative_to(ROOT) or path.suffix != ".rs"
            or not re.fullmatch(r"\w+(?:::\w+)*", name)):
        raise ValueError(f"invalid test {case}")
    body = path.read_text()
    leaf = name.split("::")[-1]
    hits = [m for m in TEST.finditer(body) if m[3] == leaf and "#[test]" in m[2]]
    if len(hits) != 1:
        raise ValueError(f"expected one #[test] for {name} in {source}")
    hit = hits[0]
    if re.search(r"\bignore\b", hit[2]):
        raise ValueError(f"ignored test {name}")
    # Track the complete function, including assertion changes with unchanged line counts.
    end = re.search(r"^" + hit[1] + r"}\s*$", body[hit.end():], re.M)
    if not end:
        raise ValueError(f"missing test body for {name}")
    code = body[hit.start():hit.end() + end.end()].strip()
    if not re.search(r"\b(?:assert\w*!|unwrap\b|expect\b|suite\(|exercise\()", code):
        raise ValueError(f"test has no checks {name}")
    line = body.count("\n", 0, hit.start(3)) + 1
    package, target = target_for(path, name)
    return dict(label=label, file=source, test=name, line=line, package=package, target=target,
                test_sha256=sha256(code.encode()).hexdigest(),
                diagnostics=sorted(set(re.findall(r'"([EW]_[A-Z0-9_]+|deprecated_expression_feature)"', code))))


def mapping(data, index):
    version = data["version"]
    manifest = json.loads((ROOT / "spec/versions.json").read_text())
    if version != manifest["latest_supported"]:
        raise ValueError("update the matrix for the current language version")
    catalog = rules(index)
    topics = data["topics"]
    missing = catalog.keys() - topics.keys()
    if missing:
        raise ValueError(f"unmapped rules {sorted(missing)}")
    rows = []
    sources = {}
    for key, cases in topics.items():
        diagnostic = None
        if key in catalog:
            title, link, diagnostic = catalog[key]
            title = f"{key} {title}"
            scope = "Indexed rules"
        elif ".md#" in key:
            link = key
            scope = "Tool contracts" if key.startswith("docs/") else "Additional language clauses"
        else:
            raise ValueError(f"unknown rule {key}")
        target = link if link.startswith("docs/") else f"spec/{version}/{link}"
        heading, digest = section(target)
        if key not in catalog:
            title = heading if link.startswith("docs/") else f"{Path(link).stem.title()} · {heading}"
        if set(cases) != set(KINDS):
            raise ValueError(f"{key} needs positive, negative and boundary entries")
        evidence = dict.fromkeys(KINDS)
        used = set()
        for kind, case in cases.items():
            if case is None:
                continue
            item = rust_test(case)
            if item["test"] in used:
                raise ValueError(f"{key} reuses a test across case kinds")
            used.add(item["test"])
            if kind == "negative" and diagnostic and diagnostic not in item["diagnostics"]:
                raise ValueError(f"{key} missing expected diagnostic {diagnostic}")
            if sources.setdefault(item["test"], item["file"]) != item["file"]:
                raise ValueError(f"ambiguous test name {item['test']}")
            evidence[kind] = item
        rows.append(dict(topic=key, scope=scope, target=target, section_sha256=digest,
                         diagnostic=diagnostic, title=title, cases=evidence))
    pages = {p.name for p in (ROOT / "spec" / version).glob("*.md")} - {"rules.md"}
    pages -= {Path(r["target"].split("#")[0]).name for r in rows if r["target"].startswith("spec/")}
    if pages:
        raise ValueError(f"unmapped language pages {sorted(pages)}")
    return rows


def results(log):
    # Cargo may build multiple tests/contracts.rs binaries. Associate libtest
    # output with the executable in Cargo's artifact manifest, never its basename alone.
    found, binaries = {}, {}
    current = None
    for line in log.splitlines():
        if line.startswith('{"reason":"compiler-artifact"'):
            obj = json.loads(line)
            if obj["executable"] and obj["profile"]["test"]:
                target = obj["target"]
                path = Path(target["src_path"]).resolve()
                identity = cargo_targets().get(path)
                if identity and path.is_relative_to(Path(obj["manifest_path"]).parent) and target["name"] == identity[1]:
                    binaries[Path(obj["executable"]).resolve()] = identity
        elif line.lstrip().startswith("Running "):
            binary = re.search(r" \((.*)\)$", line)
            current = binaries.get(Path(binary[1]).resolve()) if binary else None
        elif line.lstrip().startswith("Doc-tests ") or line.startswith("test result:"):
            current = None
        match = re.fullmatch(r"test ([\w:]+) \.\.\. (ok|FAILED|ignored)(?:, .*)?", line)
        if match:
            name, status = match.groups()
            key = (current, name)
            found[key] = "ambiguous" if key in found else status
    return found


def report(rows, log=None):
    observed = results(log) if log is not None else None
    statuses = {}
    missing = []
    for row in rows:
        for kind, item in row["cases"].items():
            if item is None:
                missing.append(f"{row['topic']} {kind}")
                continue
            name = item["test"]
            identity = (item["package"], item["target"]) if "package" in item else None
            status = "mapped" if observed is None else observed.get((identity, name), "not_run")
            item["status"] = statuses[name] = status
    counts = Counter(statuses.values())
    issues = [f"{name} {status}" for name, status in statuses.items()
              if status not in ("ok", "mapped")]
    return dict(topics=len(rows), tests=len(statuses), counts=counts,
                unmapped=missing, issues=issues, rows=rows)


def render(rows, index, version):
    inputs = [index, schema_digests(version), rows]
    fingerprint = sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()
    lines = [
        "# Semantic coverage", "",
        f"<!-- Generated by tests/semantics/matrix.py. Index, schemas, sections and tests {fingerprint} -->",
        "",
        f"The [Codel {version} rule index](../../spec/{version}/rules.md) defines the stable IDs.",
        "The other rows sample additional language clauses and tool contracts. Each",
        "cell links to a representative test. A mapping alone gives no pass rate.",
        "",
        "Update [the mappings](../../tests/semantics/matrix.json) after reviewing a rule or test",
        "change. Use `null` for a gap. Regenerate with `python3 tests/semantics/matrix.py --write`.",
        "Run without `--write` to check the index, mapped sections and test locations.",
        "To verify execution, run `scripts/test.sh full` or pass one fresh",
        "workspace log generated with `--message-format=json-render-diagnostics` to",
        "`--cargo-log LOG --json REPORT`. Missing, ignored, ambiguous",
        "and failed mapped tests fail that check. Repeated test names across cells count once.",
    ]
    group = None
    for row in rows:
        if row["scope"] != group:
            group = row["scope"]
            lines += ["", f"## {group}", "", "| Contract | Positive | Negative | Boundary |", "|---|---|---|---|"]
        cells = [f"[{row['title']}](../../{row['target']})"]
        if row["diagnostic"]:
            cells[0] += f" `{row['diagnostic']}`"
        for item in row["cases"].values():
            cells.append(f"[{item['label']}](../../{item['file']}#L{item['line']})" if item else "Unmapped")
        lines.append("| " + " | ".join(cells) + " |")
    lines += ["", "## Revision History", "", "| Date | Changes |", "| --- | --- |",
              "| 2026-12-20 | Link language clauses and tool contracts to Rust tests. |", ""]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh the Markdown matrix")
    parser.add_argument("--cargo-log", type=Path, help="workspace Cargo log including --message-format=json-render-diagnostics")
    parser.add_argument("--json", type=Path, help="write per-test results to this file")
    args = parser.parse_args()
    data = json.loads(Path(__file__).with_name("matrix.json").read_text(), object_pairs_hook=unique)
    index = (ROOT / "spec" / data["version"] / "rules.md").read_text()
    rows = mapping(data, index)
    page = render(rows, index, data["version"])
    if args.write:
        OUTPUT.write_text(page)
    stale = not OUTPUT.exists() or page != OUTPUT.read_text()
    summary = report(rows, args.cargo_log.read_text(errors="replace") if args.cargo_log and args.cargo_log.exists() else ("" if args.cargo_log else None))
    summary["language_version"] = data["version"]
    summary["schema_sha256"] = schema_digests(data["version"])
    if stale:
        summary["issues"].append(f"stale {OUTPUT.name}, review changes then run with --write")
    if args.json:
        args.json.write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps({k: v for k, v in summary.items() if k != "rows"}))
    return int(bool(summary["unmapped"] or summary["issues"]))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (KeyError, TypeError, ValueError, OSError) as error:
        sys.exit(str(error))
