"""Ordered, non-overlapping test groups. Cargo commands always run in series."""
from dataclasses import dataclass
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from examples.test.scenario_databases import required


@dataclass(frozen=True)
class Check:
    name: str
    command: list
    needs: tuple = ()
    artifact: str = ""
    optional_env: str = ""
    expected_cases: dict | None = None
    required_bindings: tuple = ()


MODES = {
    "fast": "Quick checks, SQLite scenarios and static mappings",
    "scenario": "Choose a business domain and scenario groups",
    "full": "Workspace tests, linting, docs and semantic coverage",
    "integration": "SDKs, databases, models and messaging (Docker required)",
    "consistency": "Compare aggregates across five SQL backends (Docker required)",
    "agent": "Reference tasks without model calls",
    "stress": "Daemon stress test (6 rounds, 8 clients, restart every 2 rounds)",
    "bench": "Engine, host, Python and Node benchmarks",
    "release": "Build and install packages locally without publishing",
    "fuzz": "Arithmetic, input mutations and replay",
    "matrix": "Check static Spec mappings only",
    "all": "All suites, including benchmarks and packaging (long run, Docker required)",
}
DOMAINS = {"risk": "Credit risk", "fraud": "Fraud prevention", "security": "Data security",
           "agent-governance": "Agent governance"}


def groups(domain):
    path = Path("examples/test") / domain / "cases.json"
    rows = json.loads(path.read_text(encoding="utf-8"))["groups"]
    result = {row["pipeline"]: row for row in rows}
    if not result or len(result) != len(rows) or any(not row["examples"] for row in rows):
        raise ValueError(f"{path}: empty or duplicate scenario group")
    return result


def business_cases(args):
    filters = ["--policy", args.domain] if args.domain else []
    for key in args.group:
        filters.extend(["--group", key])
    counts = {}
    keys = []
    for domain in [args.domain] if args.domain else DOMAINS:
        available = groups(domain)
        selected = [available[key] for key in args.group] if args.group else available.values()
        counts[domain] = sum(len(g["examples"]) for g in selected)
        keys.extend(required(selected))
    if not args.group:
        minimum = {"risk": 37, "fraud": 40, "security": 14, "agent-governance": 21}
        if any(n < minimum[domain] for domain, n in counts.items()):
            raise ValueError("business case inventory shrank, review the domain minimums")
    external = bool(keys)
    script = "tests/runtime/example_databases.py" if external else "examples/test/run.py"
    if external and args.configured:
        filters.insert(0, "--configured")
    return Check("example_databases" if external else "examples",
                 [sys.executable, "-B", script, *filters], ("build",), expected_cases=counts, required_bindings=tuple(dict.fromkeys(keys)))


def plan(args, out):
    mode = args.mode
    full = mode in ("full", "all")
    integration = mode in ("integration", "all")
    py = [sys.executable, "-B"]
    tests = ["cargo", "test", "--locked"]
    target = Path(os.getenv("CARGO_TARGET_DIR", "target")).resolve()
    cli = str(target / "debug/codel")
    if mode == "fast" or full:
        for folder in ["scripts/release", "scripts/acceptance", "tests/runtime",
                       "tests/semantics", "tests/benches"]:
            yield Check("unit-" + Path(folder).name, py + ["-m", "unittest", "discover", "-s", folder])
        yield Check("version", py + ["scripts/release/version.py"])
    if mode in ("fast", "fuzz"):
        filters = [] if mode == "fast" else ["--test", "scenarios", "language::"]
        yield Check("scenarios", tests + ["-p", "codel-tests", *filters])
    if full:
        yield Check("fmt", ["cargo", "fmt", "--all", "--check"])
        yield Check("clippy", ["cargo", "clippy", "--workspace", "--all-targets",
                               "--locked", "--", "-D", "warnings"])
        yield Check("core", tests + ["-p", "codel", "--no-default-features"])
        yield Check("workspace", tests + ["--workspace", "--all-features", "--no-fail-fast", "--message-format=json-render-diagnostics"])
        yield Check("preserve-order", tests + ["-p", "codel", "--features",
                    "serde_json/preserve_order", "--test", "conformance"])
    if full or mode in ("matrix", "fast"):
        log = ["--cargo-log", out / "workspace.log"] if full else []
        yield Check("matrix", py + ["tests/semantics/matrix.py", *log, "--json", out / "matrix.json"])
    if full or integration or mode in ("agent", "stress", "scenario"):
        native = ["-p", "codel-ffi", "--features", "remote-files"] if integration else []
        yield Check("build", ["cargo", "build", "--locked", "-p", "codel-cli", *native])
    if full:
        yield Check("quickstart", py + ["tests/runtime/quickstart.py", cli], ("build",))
        yield Check("docs", py + ["scripts/check_docs.py", "--cli", cli], ("build",))
    if full or mode == "agent":
        yield Check("reference", py + ["tests/agent/benchmark.py", "--cli", cli],
                    ("build",), "reference.json")
        yield Check("negative-controls", py + ["-m", "unittest", "discover", "-s", "tests/agent"],
                    ("build",))
    if integration:
        yield Check("bindings", ["bash", "tests/bindings/run.sh", "--contracts-only"], ("build",))
        yield Check("runtime-home", py + ["packages/codel-sdk-python/examples/runtime-home/decision.py"],
                    ("build",))
        for name in ("snapshots", "model_http", "models", "actions", "action_brokers",
                     "agent_actions", "state_databases", "databases", "files"):
            python = [os.getenv("CODEL_MODEL_PYTHON", sys.executable), "-B"] if name == "models" else py
            yield Check(name, python + [f"tests/runtime/{name}.py"], ("build",))
        for backend in ("SFTP", "HDFS"):
            # files.py runs these only for configured backends. Require proof in its log.
            yield Check(backend.lower(), [], ("files",), optional_env=f"CODEL_TEST_{backend}_URI")
    if integration or mode == "scenario":
        yield business_cases(args)
    if integration or mode == "consistency":
        if not full:
            yield Check("sqlite", tests + ["-p", "codel-runtime", "--lib", "sqlite_"])
        for driver in ("postgres", "mysql", "clickhouse", "risingwave"):
            yield Check("sql-" + driver, py + ["tests/runtime/events.py", driver])
    if mode in ("stress", "all"):
        duration = ["--seconds", str(args.seconds)] if args.seconds else ["--rounds", str(args.rounds)]
        yield Check("stress", py + ["tests/benches/stability.py", "--cli", cli, *duration,
                    "--concurrency", str(args.concurrency), "--restart-every", str(args.restart_every),
                    "--max-fd-growth", str(args.max_fd_growth), "--max-thread-growth", str(args.max_thread_growth)],
                    ("build",), "stress.json")
    if mode in ("bench", "all"):
        engines = ("engine", "engine-2", "engine-3")
        for name in (*engines, "host"):
            yield Check(name, ["cargo", "bench", "--locked", "-p", "codel-tests", "--bench", name.split("-")[0]],
                        artifact=name + ".csv")
        compare = ["--baseline", args.baseline] if args.baseline else []
        if args.tolerance_percent is not None:
            compare += ["--tolerance-percent", str(args.tolerance_percent)]
        yield Check("performance", py + ["tests/benches/performance.py", *(out / (n + ".csv") for n in engines), *compare],
                    engines, "performance.json")
        yield Check("release-ffi", ["cargo", "build", "--locked", "-p", "codel-ffi", "--release"])
        for name, cmd in (("python", py + ["tests/benches/bindings.py"]),
                          ("node", ["node", "tests/benches/bindings.js"])):
            yield Check("bench-" + name, cmd, ("release-ffi",), name + ".csv")
    if mode in ("release", "all"):
        yield Check("packages", ["bash", "scripts/release/check-local.sh"])
