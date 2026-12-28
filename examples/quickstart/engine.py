"""Run the example policies in a private Codel home, without dispatching Actions."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from examples.test.fixtures import fixture_directory, reset_tables
from examples.test.run import ROOT, policy_command, providers
from examples.test.scenario_databases import DOCKER_ONLY, databases
from examples.test import scenario_graph


def invoke(cmd, env):
    response = subprocess.run(cmd, env=env, capture_output=True, text=True)
    if response.returncode:
        raise RuntimeError(response.stderr.strip() or response.stdout.strip() or "Codel execution failed.")
    return json.loads(response.stdout)


def source(cli, domain, env, group):
    root = ROOT / "policies" / domain
    symbol = "pipeline." + group["pipeline"]
    metadata = invoke([cli, "inspect", "--policy", root, "--offline", symbol], env)
    return root / metadata["node"]["source"]


def build(external=False):
    print("Preparing the Codel CLI. The first build may take a few minutes...", flush=True)
    build = subprocess.run(["cargo", "build", "--locked", "--quiet", "-p", "codel-cli",
                            *(["--features", "all-connectors"] if external else []),
                            "--message-format=json-render-diagnostics"],
                           check=True, stdout=subprocess.PIPE, text=True)
    for line in build.stdout.splitlines():
        artifact = json.loads(line)
        if artifact.get("executable") and artifact["target"]["name"] == "codel":
            return Path(artifact["executable"])
    raise RuntimeError("Cargo did not return a path for the Codel CLI.")


@contextmanager
def session(keys, configured, domain, group, graph=None):
    with TemporaryDirectory(prefix="codel-tour-") as tmp, fixture_directory() as directory, providers(directory) as env:
        for key in list(env):
            if key.startswith(("CODEL_", "CORINT_SCENARIO_")) and key not in (
                "CORINT_SCENARIO_DB", "CORINT_SCENARIO_QUOTA", "CORINT_SCENARIO_CHECKS"
            ):
                del env[key]
        env.update(CODEL_HOME=tmp, CODEL_NO_DAEMON="1")
        databases_needed = [key for key in keys if key != scenario_graph.URL]
        if databases_needed:
            docker = configured is None or DOCKER_ONLY.issuperset(databases_needed)
            target = "Docker containers" if docker else "isolated test databases"
            print(f"Preparing synthetic data in {target}...", flush=True)
        with databases(databases_needed, configured) as urls:
            if scenario_graph.URL in keys:
                if graph is None:
                    raise ValueError("Neo4j requires a disposable fixture.")
                graph.seed(domain, group["fixtures"]["neo4j"])
                env.update(graph.env)
            yield {**env, **urls}
        if databases_needed:
            print("Removed temporary databases.")


def explain(cli, domain, env, requests):
    # Reset the fixture-owned State tables before replay, including on edits.
    with TemporaryDirectory(dir=env["CODEL_HOME"]) as work:
        facts = Path(work) / "request.json"
        cmd = policy_command(cli, "explain", domain) + ["--facts", str(facts), "--no-daemon"]
        reset_tables(Path(env["CORINT_SCENARIO_QUOTA"]))
        return [evaluate(cmd, facts, env, request) for request in requests]


def evaluate(cmd, facts, env, request):
    facts.write_text(json.dumps(request, allow_nan=False), encoding="utf-8")
    record = invoke(cmd, env)
    if "Ok" not in record["result"]:
        raise RuntimeError(json.dumps(record["result"]))
    return record
