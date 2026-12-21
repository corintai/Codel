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
    from .fixtures import fixture_directory, reset_tables
    from .mock import Mock, seed
    from . import scenario_databases as db, scenario_graph
else:
    from fixtures import fixture_directory, reset_tables
    from mock import Mock, seed
    import scenario_databases as db
    import scenario_graph

ROOT = Path(__file__).resolve().parent.parent
DOMAINS = ("risk", "fraud", "security", "agent-governance")


@contextmanager
def providers(directory):
    seed(directory)
    with ThreadingHTTPServer(("127.0.0.1", 0), Mock) as server:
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


def groups(domain):
    data = ROOT / "test" / domain / "cases.json"
    return json.loads(data.read_text(encoding="utf-8"))["groups"]


def select_groups(suite, names, case=None):
    """Select scenarios before provisioning. Stateful cases need their preceding requests."""
    available = {key for group in suite for key in (group["pipeline"], group["title"])}
    missing = set(names) - available
    if missing:
        raise ValueError(f"Unknown scenario groups: {sorted(missing)}")
    selected = [g for g in suite if g["pipeline"] in names or g["title"] in names]
    if case is None:
        return selected
    if len(selected) != 1:
        raise ValueError("Ambiguous scenario group")
    steps = selected[0]["examples"]
    positions = [i for i, item in enumerate(steps) if case in (item["name"], item["name_en"])]
    if len(positions) != 1:
        raise ValueError("Unknown or ambiguous case in this group")
    return [dict(selected[0], examples=steps[:positions[0] + 1])]


def equal(actual, expected):
    if isinstance(expected, dict):
        return (isinstance(actual, dict) and actual.keys() == expected.keys()
                and all(equal(actual[k], v) for k, v in expected.items()))
    if isinstance(expected, list):
        return isinstance(actual, list) and len(actual) == len(expected) and all(
            equal(x, y) for x, y in zip(actual, expected))
    return isinstance(actual, bool) == isinstance(expected, bool) and actual == expected


def matches(result, expected):
    if not expected.get("outcome"):
        raise ValueError("expected.outcome is required")
    for key, value in expected.items():
        if key == "set":
            fields = result.get("set", {})
            if not isinstance(fields, dict) or any(k not in fields or not equal(fields[k], v) for k, v in value.items()):
                return False
        elif key in ("actions", "reasons"):
            if not equal(result.get(key, []), value):
                return False
        elif key not in result or not equal(result[key], value):
            return False
    return True


def check_bindings(cli, domain):
    """Validate fixture declarations using Codel's own decoder before creating resources."""
    path = bindings(domain)
    plan = json.loads(subprocess.check_output(
        [cli, "catalog", "check", "--plan", "--bindings", path, "--no-daemon"]))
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
            raise ValueError(f"{domain}/{pipeline}: cases.json and bindings.yaml disagree on {sorted(mismatch)}.")


def bindings(domain):
    return str(ROOT / "config" / domain / "bindings.yaml")


def policy_command(cli, command, domain):
    return [cli, command, "--policy", str(ROOT / "policies" / domain),
            "--bindings", bindings(domain)]


def run(args, policy, tmp, env, suite, graph=None):
    cmd = policy_command(args.codel, "execute" if args.command == "test" else args.command, policy.name)
    data = ROOT / "test" / policy.name
    if args.facts:
        return subprocess.call(cmd + ["--facts", str(args.facts.resolve())], env=env)
    if args.command != "test":
        return subprocess.call(cmd + ["--facts", str(data / "request.json")], env=env)
    # Verify the actual providers in use, including aliases not read by a request.
    sql = [key for key in db.required(suite) if key != db.NEO4J]
    checks = ["scenario_sqlite"] + [db.PROVIDERS[key] for key in sql if key in env]
    catalog = [args.codel, "catalog", "check", "--bindings", bindings(policy.name)]
    if not args.group and len(checks) == 1 + len(sql):
        checked = json.loads(subprocess.check_output(catalog, env=env))["checked"]
    else:
        checked = []
        for provider in checks:
            checked.extend(json.loads(subprocess.check_output(catalog + ["--provider", provider], env=env))["checked"])
    if sorted(checked) != sorted(checks):
        raise SystemExit(f"Expected providers {checks}, checked {checked}")
    cases = []
    skipped = 0
    for group in suite:
        missing = [key for key in db.required([group]) if key not in env]
        if missing:
            required = ", ".join(missing)
            if args.group:
                raise SystemExit(f'{group["title_en"]} requires {required}')
            print(f'Skip {group["title_en"]} ({required} is unset)')
            skipped += len(group["examples"])
            continue
        cases.extend((group["pipeline"], case) for case in group["examples"])
    if not cases:
        raise SystemExit(f"{policy}: cases.json has no examples")
    facts = Path(tmp) / "request.json"
    cmd += ["--facts", str(facts)]
    # Keep successive requests in one group together, but never reuse another group's counters.
    previous = None
    fixtures = {g["pipeline"]: g.get("fixtures", {}) for g in suite}
    for group, case in cases:
        name = f'{group} / {case["name_en"]}'
        facts.write_text(json.dumps(case["request"]))
        if group != previous:
            reset_tables(Path(env["CORINT_SCENARIO_QUOTA"]))
            if "neo4j" in fixtures[group]:
                graph.seed(policy.name, fixtures[group]["neo4j"])
            previous = group
        response = subprocess.run(cmd, env=env, stdout=subprocess.PIPE)
        if response.returncode:
            raise SystemExit(f"{name}: Codel exited with {response.returncode}")
        result = json.loads(response.stdout)
        expected = case["expected"]
        if not matches(result, expected):
            raise SystemExit(f"{name}: expected {expected}, received {result}")
        print(name, result["outcome"])
    print(f"{policy.name}: {len(cases)} cases passed, {skipped} skipped")
    return 0


def main(docker=False):
    parser = argparse.ArgumentParser(description=__doc__)
    local = ROOT.parent / "target/debug/codel"
    parser.add_argument("command", nargs="?", default="test", choices=["execute", "explain", "test"])
    parser.add_argument("--codel", default=os.environ.get("CODEL_BIN") or (str(local) if local.is_file() else "codel"))
    parser.add_argument("-p", "--policy", choices=DOMAINS, help="Business domain under examples/policies/")
    parser.add_argument("--group", action="append", help="Pipeline ID in this policy (repeatable)")
    parser.add_argument("--case", help="Run a named case and its preceding steps in one selected group")
    parser.add_argument("-f", "--facts", type=Path, help="Request JSON relative to the current directory")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--configured", action="store_true", help="Create and remove temporary databases on test servers")
    mode.add_argument("--docker", action="store_true", help="Create disposable Docker containers")
    mode.add_argument("--external", action="store_true", help="Retired. Select --docker or --configured")
    args = parser.parse_args()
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
        needs_graph = args.command == "test" and db.NEO4J in selected
        keys = [key for key in selected if key != db.NEO4J] if (docker or args.docker or args.configured or args.group) else []
        for domain in domains:
            check_bindings(args.codel, domain)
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
    except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(f"Scenario setup or execution failed: {error}") from None
    except (EOFError, KeyboardInterrupt):
        return 130
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
