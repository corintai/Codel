"""One inventory for the tour, integration runner and acceptance checks."""
import json
import re
from pathlib import Path

if __package__:
    from .scenario_databases import DOCKER_ONLY, DRIVERS, NEO4J, REDIS, required
else:
    from scenario_databases import DOCKER_ONLY, DRIVERS, NEO4J, REDIS, required

ROOT = Path(__file__).resolve().parent.parent
DOMAINS = {"risk": "Credit Risk", "fraud": "Fraud Prevention", "security": "Data Security",
           "agent-governance": "Agent Governance"}
START = {"risk": "underwrite", "fraud": "refund", "security": "export_data", "agent-governance": "quota"}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def groups(domain):
    path = ROOT / "test" / domain / "cases.json"
    rows = read(path)["groups"]
    if not rows or len({row["pipeline"] for row in rows}) != len(rows) or any(not row["examples"] for row in rows):
        raise ValueError(f"{path}: empty or duplicate scenario group")
    for group in rows:
        ids = set()
        for case in group["examples"]:
            key = case.get("id")
            if not isinstance(key, str) or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", key) or key in ids:
                raise ValueError(f"{path}: {group['pipeline']}: invalid or duplicate case ID {key!r}")
            ids.add(key)
        # An ID must never redirect a script that selects another case by name.
        for case in group["examples"]:
            for name in (case["name"], case["name_en"], case.get("coverage_name")):
                if name in ids and name != case["id"]:
                    raise ValueError(f"{path}: {group['pipeline']}: {case['id']} uses another case ID as a name: {name!r}")
    return rows


def titles(group):
    """Keep old command-line selectors when display labels change."""
    return {group[k] for k in ("title", "title_en", "legacy_title") if k in group}


def dependencies(group):
    return ", ".join(DRIVERS[k] for k in required([group])) or "local"


def inventory(suites=None, external=False):
    if suites is None:
        suites = {domain: groups(domain) for domain in DOMAINS}
    rows = [g for items in suites.values() for g in items]
    active = [g for g in rows if external or not required([g])]
    total = sum(len(g["examples"]) for g in rows)
    count = sum(len(g["examples"]) for g in active)
    return len(active), count, total - count


def plan(suites, external, configured):
    _, count, skipped = inventory(suites, external)
    keys = required(g for items in suites.values() for g in items) if external else []
    providers = [f"{DRIVERS[k]} ({'test server' if configured and k not in DOCKER_ONLY else 'Docker'})" for k in keys]
    return f"Plan: {count} to run, {skipped} to skip. Providers: " + ", ".join(["local fixtures", *providers])


def comparison(domain, group):
    """Resolve one reviewed contrast by ID. Never infer a contrast from a shortened --case sequence."""
    if "comparison" not in group:
        return None
    ref = group["comparison"]
    folder = ROOT / "test" / domain / ref["scenario"]
    request = group["examples"][0]["request"]
    if read(folder / "request.json") != request:
        raise ValueError(f"{group['pipeline']}: offline baseline differs from the example")
    path = folder / "fixtures.json"
    if path.is_file():
        data = read(path)
        variants, calls = data["cases"], data["calls"]
    else:
        path = ROOT.parent / "tests" / "data" / f"{domain}.json"
        variants, calls = read(path)[folder.name], []
    cases = [row for row in variants if row["name"] == ref["case"]]
    if len(cases) != 1 or cases[0]["expected"]["outcome"] == group["examples"][0]["expected"]["outcome"]:
        raise ValueError(f"{group['pipeline']}: missing or ineffective comparison")
    return path, cases[0], calls


def coverage_table():
    """Generate the checked Markdown inventory for the business-case runbook."""
    lines = ["| Domain | Groups | Local | Neo4j | Redis | SQL | Baselines | Fact variants | Provider variants | Comparisons |",
             "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    totals = []
    for domain in DOMAINS:
        items = groups(domain)
        folder = ROOT / "test" / domain
        _, local, external = inventory({domain: items})
        graph = sum(len(g["examples"]) for g in items if NEO4J in required([g]))
        redis = sum(len(g["examples"]) for g in items if REDIS in required([g]))
        facts = read(ROOT.parent / "tests" / "data" / f"{domain}.json")
        counts = [len(items), local, graph, redis, external - graph - redis, len(list(folder.glob("*/request.json"))),
                  sum(len(rows) for rows in facts.values()),
                  sum(len(read(path)["cases"]) for path in folder.glob("*/fixtures.json")),
                  sum(bool(comparison(domain, g)) for g in items)]
        totals.append(counts)
        lines.append(f"| [{domain}](../../examples/test/{domain}/cases.json) | " + " | ".join(map(str, counts)) + " |")
    lines.append("| Total | " + " | ".join(str(sum(column)) for column in zip(*totals)) + " |")
    return "\n".join(lines)


if __name__ == "__main__":
    print(coverage_table())
