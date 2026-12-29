"""Run a policy with Codel. Database tests use isolated synthetic fixtures."""
import argparse
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Thread

if __package__:
    from . import scenario_report
    from .contracts import SEQUENCES, equal, matches, verify, verify_sequence
    from .inventory import ROOT, DOMAINS, groups, plan, titles
    from .fixtures import fixture_directory, reset_tables
    from .mock import Mock, seed
    from . import scenario_databases as db, scenario_graph
else:
    import scenario_report
    from contracts import SEQUENCES, equal, matches, verify, verify_sequence
    from inventory import ROOT, DOMAINS, groups, plan, titles
    from fixtures import fixture_directory, reset_tables
    from mock import Mock, seed
    import scenario_databases as db
    import scenario_graph


@contextmanager
def providers(directory, handler=Mock):
    seed(directory)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        url = f"http://127.0.0.1:{server.server_port}"
        thread = Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True)
        thread.start()
        try:
            local = {key: value for key, value in os.environ.items() if key not in db.PROVIDERS
                     and key not in (scenario_graph.USER, scenario_graph.PASSWORD)}
            bypass = [entry.strip() for name in ("NO_PROXY", "no_proxy")
                      for entry in local.get(name, "").split(",") if entry.strip()]
            bypass = ",".join(dict.fromkeys([*bypass, "127.0.0.1", "localhost"]))
            yield dict(local, NO_PROXY=bypass, no_proxy=bypass, CORINT_SCENARIO_DB="sqlite://" + str(directory / "scenario.sqlite"),
                       CORINT_SCENARIO_QUOTA=str(directory / "quota.sqlite"),
                       CORINT_SCENARIO_CHECKS=url)
        finally:
            server.shutdown()
            thread.join()


def select_groups(suite, names, case=None):
    """Select scenarios before provisioning. Stateful cases need their preceding requests."""
    available = {key for group in suite for key in titles(group) | {group["pipeline"]}}
    missing = set(names) - available
    if missing:
        raise ValueError(f"Unknown scenario groups: {sorted(missing)}")
    selected = [g for g in suite if g["pipeline"] in names or not titles(g).isdisjoint(names)]
    if case is None:
        return selected
    if len(selected) != 1:
        raise ValueError("Ambiguous scenario group")
    steps = selected[0]["examples"]
    positions = [i for i, item in enumerate(steps) if case == item["id"]]
    if not positions:
        positions = [i for i, item in enumerate(steps) if case in (item["name"], item["name_en"], item.get("coverage_name"))]
    if len(positions) != 1:
        raise ValueError("Unknown or ambiguous case in this group")
    return [dict(selected[0], examples=steps[:positions[0] + 1])]


def check_resources(cli, domain):
    """Validate fixture declarations using Codel's own decoder before creating resources."""
    path = resources_path(domain)
    plan = json.loads(subprocess.check_output(
        [cli, "catalog", "check", "--plan", "--resources", path, "--no-daemon"]))
    suite = groups(domain)
    found = {g["pipeline"]: set() for g in suite}
    for endpoint in plan["endpoints"]:
        if endpoint["delivery_only"]:
            continue
        name = endpoint["id"]
        driver = endpoint["driver"]
        if endpoint["type"] == "http":
            expected = "CORINT_SCENARIO_CHECKS"
        elif driver == "sqlite":
            expected = "CORINT_SCENARIO_DB" if endpoint["field"] == "url" else "CORINT_SCENARIO_QUOTA"
        else:
            expected = next((key for key, provider in db.PROVIDERS.items() if name == provider), None)
            if not expected or driver != db.DRIVERS[expected]:
                raise ValueError(f"{path}: unsupported fixture provider {name} ({driver}).")
            for asset in endpoint["sources"]:
                impact = json.loads(subprocess.check_output(
                    [cli, "impact", "--offline", "--no-daemon", "-p", ROOT / "policies" / domain, "asset." + asset]))
                for pipeline, keys in found.items():
                    if "pipeline." + pipeline in impact["impact"]:
                        keys.add(expected)
                        if driver == "neo4j":
                            group = next(g for g in suite if g["pipeline"] == pipeline)
                            if group.get("fixtures", {}).get("neo4j") != asset:
                                raise ValueError(f"{domain}/{pipeline}: expected the {asset} graph fixture.")
        actual = endpoint["variable"]
        if actual != expected:
            raise ValueError(f"{path}: {name} expects {expected}, found {actual or 'a literal endpoint'}.")
    for group in suite:
        pipeline = group["pipeline"]
        mismatch = found[pipeline] ^ set(db.required([group]))
        if mismatch:
            raise ValueError(f"{domain}/{pipeline}: cases.json and resources.yaml disagree on {sorted(mismatch)}.")


def resources_path(domain):
    return str(ROOT / "config" / domain / "resources.yaml")


def policy_command(cli, command, domain):
    return [cli, command, "--policy", str(ROOT / "policies" / domain),
            "--resources", resources_path(domain)]


def run(args, policy, tmp, env, suite, graph=None):
    cmd = policy_command(args.codel, "explain" if args.command == "test" else args.command, policy.name)
    data = ROOT / "test" / policy.name
    if args.facts:
        return subprocess.call(cmd + ["--facts", str(args.facts.resolve())], env=env)
    if args.command != "test":
        return subprocess.call(cmd + ["--facts", str(data / "request.json")], env=env)
    # Verify the actual providers in use, including aliases not read by a request.
    sql = [key for key in db.required(suite) if key not in (db.NEO4J, db.REDIS)]
    checks = ["scenario_sqlite"] + [db.PROVIDERS[key] for key in sql if key in env]
    catalog = [args.codel, "catalog", "check", "--resources", resources_path(policy.name)]
    if not args.group and len(checks) == 1 + len(sql):
        checked = json.loads(subprocess.check_output(catalog, env=env))["checked"]
    else:
        checked = []
        for provider in checks:
            checked.extend(json.loads(subprocess.check_output(catalog + ["--provider", provider], env=env))["checked"])
    if sorted(checked) != sorted(checks):
        raise SystemExit(f"Expected providers {checks}, checked {checked}")
    passed = skipped = 0
    facts = Path(tmp) / "request.json"
    cmd += ["--facts", str(facts), "--no-daemon"]

    def evaluate(request):
        facts.write_text(json.dumps(request, allow_nan=False), encoding="utf-8")
        return json.loads(subprocess.check_output(cmd, env=env))

    for group in suite:
        pipeline = group["pipeline"]
        label = f"{policy.name}/{pipeline}"
        cases = group["examples"]
        row = scenario_report.declaration(args.codel, policy, pipeline) if args.coverage else None
        if row is not None:
            args.report[label] = row
        missing = [key for key in db.required([group]) if key not in env]
        if missing:
            if args.group:
                raise ValueError(f"{label} requires {missing}")
            print(f"Skip {label} ({', '.join(missing)} unset)")
            skipped += len(cases)
            if row is not None:
                row["missing"] = missing
                scenario_report.finish(row)
            continue
        state = Path(env["CORINT_SCENARIO_QUOTA"])
        reset_tables(state)
        if "neo4j" in group.get("fixtures", {}):
            graph.seed(policy.name, group["fixtures"]["neo4j"])
        for case in cases:
            name = f'{pipeline} / {case["name_en"]}'
            record = evaluate(case["request"])
            try:
                verify(record, case)
            except ValueError as error:
                raise ValueError(f"{name}: {error}") from error
            if row is not None:
                scenario_report.record_case(row, pipeline, case, record)
            print(name, record["result"]["Ok"]["outcome"])
            passed += 1
        if args.case is None and pipeline in SEQUENCES:
            reset_tables(state)
            probes = verify_sequence(pipeline, cases, evaluate)
            if row is not None:
                row["state_probes"] = [scenario_report.observation(pipeline, rec, fields)
                                       for rec, fields in probes]
            print(f"{label} State sequence passed")
        if row is not None:
            scenario_report.finish(row)
    if not passed:
        raise ValueError(f"{policy}: no runnable examples")
    print(f"{policy.name}: {passed} cases passed, {skipped} skipped")
    return 0


def main(docker=False):
    parser = argparse.ArgumentParser(description=__doc__)
    local = ROOT.parent / "target/debug/codel"
    parser.add_argument("command", nargs="?", default="test", choices=["execute", "explain", "test"],
                        help="test skips external databases unless you select a group, --docker or --configured")
    parser.add_argument("--codel", default=os.environ.get("CODEL_BIN") or (str(local) if local.is_file() else "codel"))
    parser.add_argument("-p", "--policy", choices=DOMAINS, help="Business domain under examples/policies/")
    parser.add_argument("--group", action="append", help="Pipeline ID in this policy (repeatable)")
    parser.add_argument("--case", help="Run through a case ID or display name in one selected group")
    parser.add_argument("-f", "--facts", type=Path, help="Request JSON relative to the current directory")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--configured", action="store_true", help="Use temporary SQL databases on test servers and Docker for Neo4j, Redis and ClickHouse")
    mode.add_argument("--docker", action="store_true", help="Create disposable Docker containers")
    mode.add_argument("--external", action="store_true", help="Retired. Select --docker or --configured")
    parser.add_argument("--coverage", type=Path, help="Write per-case step, call and assertion coverage for test")
    args = parser.parse_args()
    args.report = {}
    if args.coverage and args.command != "test":
        parser.error("--coverage requires test")
    if args.external:
        parser.error("--external was retired. Use test --docker or test --configured (creates and drops test databases).")
    if args.command != "test" and (args.configured or args.docker or docker):
        parser.error("Database options require test. Single requests use local fixtures only.")
    if args.group and (args.command != "test" or not args.policy):
        parser.error("--group requires test and --policy")
    if args.case is not None and len(args.group or []) != 1:
        parser.error("--case requires exactly one --group")
    if args.command == "test" and args.facts:
        parser.error("test uses its own inputs")
    if args.command != "test" and not args.policy:
        parser.error("select a domain with --policy")
    domains = [args.policy] if args.policy else DOMAINS
    suites = {domain: groups(domain) for domain in domains}
    if args.group:
        try:
            suites[args.policy] = select_groups(suites[args.policy], args.group, args.case)
        except ValueError as error:
            parser.error(str(error))
    try:
        selected = db.required(g for suite in suites.values() for g in suite)
        external = bool(docker or args.docker or args.configured or args.group)
        if args.command == "test":
            print(plan(suites, external, args.configured), flush=True)
        needs_graph = external and db.NEO4J in selected
        keys = [key for key in selected if key != db.NEO4J] if external else []
        for domain in domains:
            check_resources(args.codel, domain)
        db.check_tools(keys + ([db.NEO4J] if needs_graph else []), args.configured)
        configured = db.configuration(keys, interactive=True) if args.configured else None
        with db.handle_termination(), tempfile.TemporaryDirectory(prefix="codel-examples-") as tmp, \
                fixture_directory() as directory, providers(directory) as env, \
                db.databases(keys, configured) as urls, scenario_graph.database(needs_graph) as graph:
            if graph:
                env.update(graph.env)
            env.update(urls, CODEL_NO_DAEMON="1", CODEL_HOME=tmp)
            for name in domains:
                status = run(args, ROOT / "policies" / name, tmp, env, suites[name], graph)
                if status:
                    return status
        if args.coverage:
            args.coverage.write_text(json.dumps(args.report, indent=2) + "\n", encoding="utf-8")
    except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(f"Scenario setup or execution failed: {error}") from None
    except (EOFError, KeyboardInterrupt):
        return 130
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
