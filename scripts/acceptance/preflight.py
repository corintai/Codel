"""Probe the tools needed by the selected interactive checks without installing anything."""
import shutil
import subprocess
import sys

from examples.test.scenario_databases import prerequisites


def requirements(jobs):
    names = {job.name for job in jobs}
    tools = {"git"}
    if any(job.command[:1] == ["cargo"] for job in jobs) or "packages" in names:
        tools.add("cargo")
    if "fmt" in names:
        tools.update(("rustfmt", "cargo-clippy"))
    for job in jobs:
        if job.name == "example_databases":
            tools.update(prerequisites(job.required_database_urls, "--configured" in job.command))
    if names.intersection({"neo4j", "databases", "state_databases", "action_brokers",
                           "agent_actions"}) or any(name.startswith("sql-") for name in names):
        tools.add("docker")
    if names.intersection({"sql-postgres", "sql-risingwave"}):
        tools.add("psql")
    if "bindings" in names:
        tools.update(("go", "java", "javac", "mvn", "node"))
    if "bench-node" in names:
        tools.add("node")
    if "packages" in names:
        tools.update(("node", "npm"))
        if sys.platform == "linux":
            tools.update(("auditwheel", "patchelf"))
    if "stress" in names:
        tools.add("ps")
        if sys.platform == "darwin":
            tools.add("lsof")
    return tools


def works(command):
    try:
        return subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, timeout=10).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def problems(jobs):
    tools = requirements(jobs)
    missing = sorted(tool for tool in tools if not shutil.which(tool))
    errors = ["Missing tools: " + ", ".join(missing)] if missing else []
    probes = {
        "docker": (["docker", "info"], "Start Docker and check access to the daemon."),
        "java": (["java", "-version"], "Check JAVA_HOME and the Java runtime."),
        "javac": (["javac", "-version"], "Install a JDK and check JAVA_HOME."),
        "go": (["go", "version"], "Check your Go installation."),
        "node": (["node", "--version"], "Check your Node.js installation."),
        "rustfmt": (["cargo", "fmt", "--version"], "Install rustfmt for the active toolchain."),
        "cargo-clippy": (["cargo", "clippy", "--version"], "Install Clippy for the active toolchain."),
    }
    for tool, (command, message) in probes.items():
        if tool in tools and tool not in missing and command[0] not in missing and not works(command):
            errors.append(message)
    if any(j.name in ("bindings", "bench-node") for j in jobs) and "node" not in missing:
        if not works(["node", "-e", "require(require.resolve('koffi', {paths:['./packages/codel-sdk-typescript']}))"]):
            errors.append("Run npm ci --prefix packages/codel-sdk-typescript.")
    for job in jobs:
        if job.name == "models" and not works([job.command[0], "-I", "-c", "import numpy, lightgbm, xgboost"]):
            errors.append("Set CODEL_MODEL_PYTHON to a Python environment with numpy, lightgbm and xgboost.")
    return errors
