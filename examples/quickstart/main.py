"""Explore Codel decisions using the repository's synthetic examples."""
import argparse
import os
import shutil
from pathlib import Path
import subprocess
import sys

from examples.test import scenario_graph
from examples.test.inventory import ROOT, DOMAINS, START, groups, plan
from examples.test.contracts import verify
from examples.test.run import check_resources, select_groups
from examples.test.scenario_databases import (DOCKER_ONLY, NEO4J, check_tools, configuration, fixture_label,
                                              handle_termination, prerequisites, required)
from .engine import build, explain, session, source
from .menu import choose, comparison_text, explore, numbered, request_line, summary


def select(suites):
    domains = numbered(suites)
    while True:
        print("\nWelcome to Codel\nExplore a decision, inspect the policy or change the input.\n")
        for key, domain in domains.items():
            print(f"  {key}. {DOMAINS[domain]} ({len(suites[domain])} scenarios)  ·  Start with {START[domain]}")
        print("  5. Run All Scenarios\n  0. Exit")
        key = choose("Choose a domain", [*domains, "5", "0"], "1")
        if key == "0":
            return
        if key == "5":
            yield suites, False
            continue
        domain = domains[key]
        options = numbered(suites[domain])
        while True:
            print(f"\n{DOMAINS[domain]}")
            default = next(k for k, g in options.items() if g["pipeline"] == START[domain])
            for number, group in options.items():
                label = fixture_label(group)
                suffix = f" [{label}]" if label else ""
                if number == default:
                    suffix += " [Recommended]"
                print(f'  {number:>2}. {group["title_en"]}{suffix}')
            key = choose("Scenario  ·  A Run domain  ·  0 Back  ·  Q Quit", [*options, "a", "0"], default)
            if key == "0":
                break
            if key == "a":
                yield {domain: suites[domain]}, False
            else:
                yield {domain: [options[key]]}, True


def setup(selection, args):
    keys = required(g for items in selection.values() for g in items)
    if not keys:
        return False, None
    if args.docker or (args.group and not args.configured):
        check_tools(keys, False)
        return True, None
    if args.configured:
        check_tools(keys, True)
        return True, configuration(keys, interactive=not (args.all or args.group))
    if not args.all and sys.stdin.isatty():
        print("External resources for this selection: " + ", ".join(keys))
        if DOCKER_ONLY.intersection(keys):
            print("Neo4j, Redis and ClickHouse always use disposable Docker containers.")
            if DOCKER_ONLY.issuperset(keys):
                if choose("D Disposable Docker  ·  S Skip", ["d", "s"], "s") == "s":
                    return False, None
                check_tools(keys, False)
                return True, None
        print("Test data will be generated and removed automatically.")
        if "psql" in prerequisites(keys, False):
            print("PostgreSQL and RisingWave scenarios require psql, including in Docker mode.")
        mode = choose("D Disposable Docker  ·  C Configure SQL servers  ·  S Skip external", ["d", "c", "s"], "s")
        if mode != "s":
            check_tools(keys, mode == "c")
        if mode == "c":
            return True, configuration(keys, interactive=True)
        return mode == "d", None
    return False, None


def run(cli, selection, external, configured, interactive):
    needed = required(g for items in selection.values() for g in items)
    with scenario_graph.database(external and NEO4J in needed) as graph:
        return run_groups(cli, selection, external, configured, interactive, graph)


def run_groups(cli, selection, external, configured, interactive, graph):
    passed = failed = skipped = 0
    quit_requested = False
    for domain, items in selection.items():
        active = []
        for group in items:
            if required([group]) and not external:
                count = len(group["examples"])
                print(f'Skipping {group["title_en"]} ({count} cases). Run ./quickstart.sh --docker or --configured to include it.')
                skipped += count
            else:
                active.append(group)
        for group in active:
            with session(required([group]), configured, domain, group, graph) as env:
                path = source(cli, domain, env, group)
                print(f'\n{DOMAINS[domain]} / {group["title_en"]}\n{group["hint_en"]}')
                print(f"Policy: {path.relative_to(ROOT.parent)}", flush=True)
                cases = group["examples"]
                print("Operation: " + cases[0]["request"]["operation"])
                if group["pipeline"] == "prepare_payment":
                    print("Host mapping: copy set into payment.decide evidence, omit explanation_present, "
                          "add provider_required=true.")
                records = explain(cli, domain, env, [case["request"] for case in cases])
                for index, (case, record) in enumerate(zip(cases, records, strict=True), 1):
                    print(f"  {index}. {summary(case, record)}")
                    previous = cases[index - 2]["request"] if index > 1 else {}
                    print("     " + request_line(case["request"], previous))
                    try:
                        verify(record, case)
                        passed += 1
                    except ValueError as error:
                        failed += 1
                        print(f"Mismatch. {error}")
                contrast = comparison_text(domain, group)
                if contrast:
                    print(contrast)
                if interactive:
                    try:
                        explore(cli, domain, env, group, records, path)
                    except EOFError:
                        quit_requested = True
                        break
        if quit_requested:
            break
    print(f"\n{passed} passed, {failed} failed, {skipped} skipped")
    return failed, quit_requested


def resolve_cli(value):
    if not value:
        return None
    base = Path(os.environ.get("CODEL_CALLER_PWD", Path.cwd()))
    if os.sep in value:
        return (base / value).resolve()
    search = os.pathsep.join(str(base / path) for path in os.get_exec_path())
    binary = shutil.which(value, path=search)
    if not binary:
        raise ValueError(f"Cannot find {value} on PATH.")
    return Path(binary).resolve()


def main():
    parser = argparse.ArgumentParser(prog="./quickstart.sh", description=__doc__)
    parser.add_argument("--all", action="store_true", help="run local scenarios without prompts, skipping external databases unless requested")
    parser.add_argument("-p", "--policy", choices=DOMAINS, help="Run a scenario in this domain without the menu")
    parser.add_argument("--group", help="Select a Pipeline ID in the chosen domain")
    parser.add_argument("--case", help="Run through a case ID or display name in the selected group")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--configured", action="store_true", help="use temporary SQL databases on test servers and Docker for Neo4j, Redis and ClickHouse")
    mode.add_argument("--docker", "--external", action="store_true", help="include disposable databases (Docker and psql)")
    parser.add_argument("--cli", help="use a compatible Codel binary instead of building from source")
    args = parser.parse_args()
    if sys.version_info < (3, 11):
        parser.error("Python 3.11 or newer is required.")
    if bool(args.policy) != bool(args.group) or (args.case is not None and not args.group):
        parser.error("select a scenario with --policy and --group, optionally followed by --case")
    if args.all and args.group:
        parser.error("--all and --group cannot be combined")
    if args.group:
        try:
            suites = {args.policy: select_groups(groups(args.policy), [args.group], args.case)}
        except ValueError as error:
            parser.error(str(error))
    else:
        suites = {domain: groups(domain) for domain in DOMAINS}
    batch = args.all or args.group is not None
    print("Synthetic data only. Actions are displayed and never sent.")
    print("Amounts: _cents in cents, _bps in basis points. Grants and approvals come from the host.")
    print("Inspect a case to see provider calls and skipped steps.")
    if not args.group and not args.docker and not args.configured:
        print("[SQL] uses Docker or a test server. [Neo4j] and [Docker] require Docker. Batch runs skip both by default.")
    status = 0
    try:
        cli = resolve_cli(args.cli)
        built_for_local = False
        for selection, interactive in ([(suites, False)] if batch else select(suites)):
            try:
                external, configured = setup(selection, args)
            except (ValueError, RuntimeError) as error:
                if batch or not sys.stdin.isatty():
                    raise
                print(error)
                continue
            print(plan(selection, external, configured is not None), flush=True)
            with handle_termination():
                active = [domain for domain, items in selection.items()
                          if external or any(not required([g]) for g in items)]
                if active and (cli is None or (external and built_for_local)):
                    cli = build(external)
                    built_for_local = not external
                for domain in active:
                    check_resources(cli, domain)
                failed, quit_requested = run(cli, selection, external, configured, interactive)
                if failed:
                    status = 1
                if quit_requested:
                    break
    except EOFError:
        print("\nGoodbye.")
    except KeyboardInterrupt:
        print("\nCancelled.")
        return 130
    except subprocess.TimeoutExpired as error:
        print(f"{error.cmd[0]} timed out. Check the database or Docker service.", file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as error:
        print(f"{error.cmd[0]} failed (exit {error.returncode}). See docs/guides/quickstart.md.", file=sys.stderr)
        return 1
    except FileNotFoundError as error:
        print(f"Cannot find {error.filename}. Check the prerequisites in docs/guides/quickstart.md.", file=sys.stderr)
        return 1
    except (OSError, RuntimeError, ValueError) as error:
        print(f"Quickstart failed: {error}", file=sys.stderr)
        return 1
    return status


if __name__ == "__main__":
    raise SystemExit(main())
