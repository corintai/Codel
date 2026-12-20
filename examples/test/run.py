"""Run a policy with Codel. External cases need their server environment variables."""
import argparse
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Thread

from mock import Mock, seed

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
            yield dict(os.environ, CORINT_SCENARIO_DB="sqlite://" + str(directory / "scenario.sqlite"),
                       CORINT_SCENARIO_QUOTA=str(directory / "quota.sqlite"),
                       CORINT_SCENARIO_CHECKS=url)
        finally:
            server.shutdown()
            thread.join()


def run(args, policy, tmp, env):
    cmd = [args.codel, "execute" if args.command == "test" else args.command, "--policy", str(policy)]
    data = ROOT / "test" / policy.name
    bindings = str(ROOT / "config" / policy.name / "bindings.yaml")
    cmd += ["--bindings", bindings]
    if args.facts:
        return subprocess.call(cmd + ["--facts", str(args.facts.resolve())], env=env)
    suite = json.loads((data / "cases.json").read_text(encoding="utf-8"))
    if args.command != "test":
        return subprocess.call(cmd + ["--facts", str(data / "request.json")], env=env)
    # Validate every SQLite mapping, including aliases unused by the selected requests.
    subprocess.run([args.codel, "catalog", "check", "--bindings", bindings,
                    "--provider", "scenario_sqlite"], env=env, check=True, stdout=subprocess.DEVNULL)
    cases = []
    skipped = 0
    for group in suite["groups"]:
        required = group.get("requires_env")
        if required and required not in env:
            print(f'Skip {group["title"]} ({required} is unset)')
            skipped += len(group["examples"])
            continue
        cases.extend((group["title"], case) for case in group["examples"])
    if not cases:
        raise SystemExit(f"{policy}: cases.json has no examples")
    facts = Path(tmp) / "request.json"
    cmd += ["--facts", str(facts)]
    # Keep one store for the suite so successive authorizations share the same counters.
    for group, case in cases:
        name = f'{group} / {case["name"]}'
        facts.write_text(json.dumps(case["request"]))
        response = subprocess.run(cmd, env=env, stdout=subprocess.PIPE)
        if response.returncode:
            raise SystemExit(f"{name}: Codel exited with {response.returncode}")
        result = json.loads(response.stdout)
        expected = case["expected"]
        if not expected.get("outcome"):
            raise SystemExit(f"{name}: expected.outcome is required")
        for key, value in expected.items():
            if key == "set":
                matches = value.items() <= result.get("set", {}).items()
            elif key in ("actions", "reasons"):
                matches = result.get(key, []) == value
            else:
                matches = key in result and result[key] == value
            if not matches:
                raise SystemExit(f"{name}: expected {expected}, received {result}")
        print(name, result["outcome"])
    print(f"{policy.name}: {len(cases)} cases passed, {skipped} skipped")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    local = ROOT.parent / "target/debug/codel"
    parser.add_argument("command", nargs="?", default="test", choices=["execute", "explain", "test"])
    parser.add_argument("--codel", default=os.environ.get("CODEL_BIN") or (str(local) if local.is_file() else "codel"))
    parser.add_argument("-p", "--policy", choices=DOMAINS, help="Business domain under examples/policies/")
    parser.add_argument("-f", "--facts", type=Path, help="Request JSON relative to the current directory")
    parser.add_argument("--external", action="store_true", help="Enable optional test databases from the environment")
    args = parser.parse_args()
    if args.command == "test" and args.facts:
        parser.error("test uses its own inputs")
    if args.command != "test" and not args.policy:
        parser.error("select a domain with --policy")
    with tempfile.TemporaryDirectory(prefix="codel-examples-") as tmp, providers(Path(tmp)) as env:
        if not args.external:
            for driver in ("POSTGRES", "MYSQL", "RISINGWAVE"):
                env.pop(f"CORINT_SCENARIO_{driver}_URL", None)
        for name in ([args.policy] if args.policy else DOMAINS):
            status = run(args, ROOT / "policies" / name, tmp, env)
            if status:
                return status
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
