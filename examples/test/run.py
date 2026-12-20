"""Run a policy with Codel. SQL tests use isolated synthetic fixtures."""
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
    from .mock import Mock, seed
    from . import scenario_databases as db
else:
    from mock import Mock, seed
    import scenario_databases as db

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
            local = {key: value for key, value in os.environ.items() if key not in db.PROVIDERS}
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


def run(args, policy, tmp, env, suite):
    cmd = policy_command(args.codel, "execute" if args.command == "test" else args.command, policy.name)
    data = ROOT / "test" / policy.name
    if args.facts:
        return subprocess.call(cmd + ["--facts", str(args.facts.resolve())], env=env)
    if args.command != "test":
        return subprocess.call(cmd + ["--facts", str(data / "request.json")], env=env)
    # Verify the actual providers in use, including aliases not read by a request.
    checks = ["scenario_sqlite"] + [db.PROVIDERS[key] for key in db.required(suite) if key in env]
    catalog = [args.codel, "catalog", "check", "--bindings", bindings(policy.name)]
    if not args.group and len(checks) == 1 + len(db.required(suite)):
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
    # Keep one store for the suite so successive authorizations share the same counters.
    for group, case in cases:
        name = f'{group} / {case["name_en"]}'
        facts.write_text(json.dumps(case["request"]))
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
    if args.command == "test" and args.facts:
        parser.error("test uses its own inputs")
    if args.command != "test" and not args.policy:
        parser.error("select a domain with --policy")
    domains = [args.policy] if args.policy else DOMAINS
    suites = {domain: groups(domain) for domain in domains}
    if args.group:
        suite = suites[args.policy]
        available = {key for group in suite for key in (group["pipeline"], group["title"])}
        missing = set(args.group) - available
        if missing:
            parser.error(f"Unknown scenario groups: {sorted(missing)}")
        suites[args.policy] = [g for g in suite if g["pipeline"] in args.group or g["title"] in args.group]
    try:
        selected = db.required(g for suite in suites.values() for g in suite)
        keys = selected if (docker or args.docker or args.configured) else []
        if selected and not keys and args.group:
            parser.error("Selected SQL scenarios require --docker or --configured.")
        for domain in domains:
            check_bindings(args.codel, domain)
        db.check_tools(keys, args.configured)
        configured = db.configuration(keys, interactive=True) if args.configured else None
        with db.handle_termination(), tempfile.TemporaryDirectory(prefix="codel-examples-") as tmp, \
                providers(Path(tmp)) as env, db.databases(keys, configured) as urls:
            env.update(urls, CODEL_NO_DAEMON="1", CODEL_HOME=tmp)
            for name in domains:
                status = run(args, ROOT / "policies" / name, tmp, env, suites[name])
                if status:
                    return status
    except (ValueError, OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(f"Scenario setup or execution failed: {error}") from None
    except (EOFError, KeyboardInterrupt):
        return 130
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
