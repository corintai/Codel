"""Interactive selection. Explicit command-line modes bypass this module."""
from collections import Counter
import shlex

from reporting import duration, estimate
from suite import DOMAINS, MODES, groups
from examples.test.inventory import titles
from examples.test.scenario_databases import DOCKER_ONLY, fixture_label, prerequisites, required

PRIMARY = {
    "fast": "Quick Test",
    "scenario": "Business Scenarios",
    "full": "Core Validation",
    "integration": "Integration Tests",
    "advanced": "Advanced Tests",
    "all": "Run All Tests",
}
ADVANCED = {
    "consistency": "Database Consistency",
    "matrix": "Spec Semantic Coverage",
    "fuzz": "Language Fuzz Testing",
    "agent": "Agent Reference Tests",
    "stress": "Daemon Stability",
    "bench": "Performance Benchmarks",
    "release": "Release Verification",
}


def ask(prompt):
    value = input(prompt).strip()
    if value.lower() in ("q", "quit"):
        raise EOFError
    return value


def select(title, entries, *, multiple=False, top=False, aliases=None):
    print(f"\n{title}\n{'-' * 56}")
    choices = dict(aliases or {})
    for i, (key, label) in enumerate(entries.items(), 1):
        choices[str(i)] = key
        print(f"  {i:2}. {label}")
    if multiple:
        print("   *. All groups")
    print("   0. Exit" if top else "   0. Back")
    prompt = "Select groups (comma-separated)" if multiple else "Select an option"
    while True:
        value = ask(prompt + (" [1] > " if top else " > "))
        if value == "0":
            return None
        if top and not value:
            return []  # The default starts immediately.
        if multiple and value == "*":
            return []
        parts = value.replace("，", ",").split(",") if multiple else [value]
        selected = [choices.get(part.strip(), part.strip()) for part in parts]
        if all(key in entries for key in selected):
            return list(dict.fromkeys(selected))
        print("Invalid choice. Enter a listed number or ID, or q to quit.")


def inventory(rows):
    count = sum(len(row["examples"]) for row in rows)
    return (f"{len(rows)} {'scenario' if len(rows) == 1 else 'scenarios'}, "
            f"{count} {'case' if count == 1 else 'cases'}")


def scenarios():
    domains = {key: groups(key) for key in DOMAINS}
    labels = {key: f"{title:<22} {inventory(domains[key].values())}" for key, title in DOMAINS.items()}
    labels["all"] = f"Run All Scenarios      {inventory([g for rows in domains.values() for g in rows.values()])}"
    while True:
        domain = select("Business Scenarios", labels, aliases={"*": "all"})
        if domain is None:
            return None
        key = domain[0]
        if key == "all":
            print("SQL uses disposable Docker databases by default. Neo4j, Redis and ClickHouse always need Docker.")
            return ["scenario"], True
        rows = domains[key]
        choices = {}
        for name, row in rows.items():
            count = len(row["examples"])
            label = f"{row['title_en']} ({name}) - {count} {'case' if count == 1 else 'cases'}"
            fixture = fixture_label(row)
            choices[name] = f"{label} ({fixture})" if fixture else label
        selected = select(f"{DOMAINS[key]} - Choose scenario groups", choices, multiple=True,
                          aliases={label: name for name, row in rows.items() for label in titles(row)})
        if selected is None:
            continue
        chosen = [rows[name] for name in selected] if selected else rows.values()
        print(f"Selected {inventory(chosen)}.")
        keys = required(chosen)
        uses_sql = bool(set(keys) - DOCKER_ONLY)
        if DOCKER_ONLY.intersection(keys):
            print("Neo4j, Redis and ClickHouse always run in disposable Docker containers.")
        if uses_sql:
            print("Docker will start temporary databases by default." +
                  (" This also requires psql." if "psql" in prerequisites(keys, False) else ""))
        args = ["scenario", "--domain", key]
        for name in selected:
            args.extend(["--group", name])
        return args, uses_sql


def choose():
    entries = {key: f"{title}\n      {MODES.get(key, 'Specialized checks and benchmarks')}"
               for key, title in PRIMARY.items()}
    while True:
        selection = select("Codel Test Suite", entries, top=True)
        if selection is None:
            return None
        default = not selection
        if selection == ["advanced"]:
            selection = select("Advanced Tests", {key: f"{title} ({key})" for key, title in ADVANCED.items()})
            if not selection:
                continue
            print(MODES[selection[0]])
        configure = False
        args = selection or ["fast"]
        if selection == ["scenario"]:
            selected = scenarios()
            if selected is None:
                continue
            args, configure = selected
        print("\n" + shlex.join(["./scripts/test.sh", *args]))
        seconds = estimate(args)
        print(f"Estimated time: {duration(seconds)} based on local runs." if seconds is not None
              else "Estimated time unavailable. No matching local runs.")
        if default:
            return args
        confirm = args == ["all"]
        run = "Type yes to run all tests" if confirm else "Press Enter to run"
        if configure:
            run += ", c to configure test servers"
        while True:
            action = ask(f"{run}, p to preview only, 0 to start over, q to quit > ").lower()
            if configure and action == "c":
                return [*args, "--configured"]
            if action == "0":
                break
            if action == "p":
                return [*args, "--list"]
            if action in (("yes", "y") if confirm else ("", "yes", "y")):
                return args
            print("Invalid choice. " + run + ".")


def summary(rows, elapsed, out, ok):
    counts = Counter(row["status"] for row in rows)
    print(f"\n{'PASSED' if ok else 'FAILED'} in {duration(elapsed)}")
    print(f"{counts['passed']} passed, {counts['failed']} failed, "
          f"{counts['skipped']} skipped, {counts['not_covered']} not covered.")
    for row in rows:
        if row["status"] in ("failed", "not_covered"):
            print(f"  {row['name']} - {row.get('detail') or row['status']}")
    print("Report", out / "report.md")
