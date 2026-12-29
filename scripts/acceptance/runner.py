"""Run selected checks and keep logs separate from shareable summaries."""
import argparse
from collections import Counter
from contextlib import ExitStack
import datetime
import json
import math
import os
from pathlib import Path
import platform
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

from evidence import TIMINGS, artifact_summary, timing_summary, validate
from reporting import duration, shareable_log, snapshot
from suite import DOMAINS, MODES, groups, plan

from examples.test.inventory import titles
from examples.test.scenario_databases import PROVIDERS, check_tools, configuration
from examples.test.resources import run_job


def options(argv):
    p = argparse.ArgumentParser(prog="./scripts/test.sh", description=__doc__,
                                epilog="Run without arguments in a terminal for the interactive menu.")
    p.add_argument("mode", choices=MODES)
    database = p.add_mutually_exclusive_group()
    database.add_argument("--docker", action="store_true", help="use disposable SQL and Neo4j containers in scenario mode (default)")
    database.add_argument("--configured", action="store_true", help="use configured test servers in scenario mode")
    p.add_argument("--domain", choices=DOMAINS, help="Business domain for scenario mode")
    p.add_argument("--group", action="append", default=[], help="Pipeline ID within --domain (repeatable)")
    p.add_argument("--list", action="store_true", help="show commands without running anything")
    p.add_argument("--output", type=Path, help="new or empty report directory (default dist/acceptance/<run>)")
    p.add_argument("--require-live-files", action="store_true", help="require both SFTP and HDFS fixtures")
    duration = p.add_mutually_exclusive_group()
    duration.add_argument("--seconds", type=int)
    duration.add_argument("--rounds", type=int, default=6)
    p.add_argument("--concurrency", type=int, default=8)
    p.add_argument("--restart-every", type=int, default=2)
    p.add_argument("--max-fd-growth", type=int, default=8)
    p.add_argument("--max-thread-growth", type=int, default=4)
    p.add_argument("--baseline", type=Path)
    p.add_argument("--tolerance-percent", type=float)
    args = p.parse_args(argv)
    if (args.configured or args.docker) and args.mode != "scenario":
        p.error("--configured and --docker require scenario mode")
    if (args.domain or args.group) and args.mode != "scenario":
        p.error("--domain and --group require scenario mode")
    if args.group:
        if not args.domain:
            p.error("--group requires --domain")
        available = groups(args.domain)
        aliases = {label: key for key, row in available.items() for label in titles(row)}
        args.group = [aliases.get(name, name) for name in args.group]
        if any(name not in available for name in args.group):
            p.error(f"Available scenario groups: {', '.join(available)}")
        args.group = list(dict.fromkeys(args.group))
    if args.mode not in ("stress", "all") and any(x.split("=")[0] in
            ("--seconds", "--rounds", "--concurrency", "--restart-every", "--max-fd-growth", "--max-thread-growth") for x in argv):
        p.error("stress controls require stress or all")
    if min(args.rounds, args.concurrency, args.seconds if args.seconds is not None else 1) <= 0 or args.restart_every < 0:
        p.error("rounds, seconds and concurrency must be positive, restart interval nonnegative")
    if min(args.max_fd_growth, args.max_thread_growth) < 0:
        p.error("resource growth limits must be nonnegative")
    n = args.tolerance_percent
    if n is not None and (not args.baseline or not math.isfinite(n) or n < 0):
        p.error("--tolerance-percent requires --baseline and a finite, nonnegative limit")
    if args.baseline and args.mode not in ("bench", "all"):
        p.error("--baseline requires bench or all")
    if args.require_live_files and args.mode not in ("integration", "all"):
        p.error("--require-live-files requires integration or all")
    return args


def environment(home, name):
    env = dict(os.environ, CODEL_HOME=str(home), PYTHONDONTWRITEBYTECODE="1",
               CARGO_TERM_COLOR="never", PYTHONPATH=str(Path("packages/codel-sdk-python").resolve()))
    for key in (*PROVIDERS, "CODEL_NO_DAEMON", "CODEL_TEST_RESOURCES", "CODEL_VERIFY_TAPES", "PYTHONOPTIMIZE"):
        env.pop(key, None)
    env["CODEL_TEST_NEO4J"] = "1" if name == "neo4j" else "0"
    target = Path(env.get("CARGO_TARGET_DIR", "target")).resolve()
    suffix = "dylib" if sys.platform == "darwin" else "so"
    profile = "release" if name.startswith("bench-") else "debug"
    env["CODEL_LIBRARY"] = str(target / profile / f"libcodel_ffi.{suffix}")
    env["CODEL_TEST_CLI"] = env["CODEL_BIN"] = str(target / "debug/codel")
    if name != "stress" and name not in ("workspace", "core"):
        env["CODEL_NO_DAEMON"] = "1"
    return env


def execute(check, args, out, home, prior):
    start = time.monotonic()
    result = {"name": check.name, "status": "failed"}
    missing = [key for key in check.needs if prior[key]["status"] != "passed"]
    if missing:
        return dict(result, status="not_covered", detail="blocked by " + ", ".join(missing))
    if check.optional_env:
        if not os.getenv(check.optional_env):
            return dict(result, status="not_covered" if args.require_live_files else "skipped",
                        detail=f"set {check.optional_env}")
        ok = check.name.upper() + " snapshot and membership passed" in (out / "files.log").read_text()
        return dict(result, status="passed" if ok else "not_covered", log="files.log")
    log = out / (check.name + ".log")
    result["log"] = log.name
    try:
        with ExitStack() as stack:
            errors = stack.enter_context(log.open("w"))
            output = errors
            if check.artifact:
                output = stack.enter_context((out / check.artifact).open("w"))
                result["artifact"] = check.artifact
            env = environment(home, check.name)
            if check.name == "example_databases":
                env.update(getattr(args, "test_urls", {}))
            proc = run_job(check.command, env=env, stdout=output, stderr=errors)
        if check.name == "matrix" and (out / "matrix.json").is_file():
            result["artifact"] = "matrix.json"
        if check.name in ("examples", "example_databases") and (out / "scenarios.json").is_file():
            result["artifact"] = "scenarios.json"
        result["exit_code"] = proc.returncode
        if proc.returncode:
            result["detail"] = f"exit {proc.returncode}"
        else:
            result["detail"] = validate(check, log.read_text(errors="replace"))
            if check.name in TIMINGS:
                result["detail"] = timing_summary(check, out / check.artifact)
            elif check.name in ("matrix", "reference", "stress", "performance", "examples", "example_databases"):
                result["detail"] = artifact_summary(check, json.loads((out / result["artifact"]).read_text()))
            result["status"] = "passed"
    except (OSError, ValueError, KeyError, TypeError, IndexError, RuntimeError) as error:
        result["detail"] = type(error).__name__ if os.getenv("GITHUB_ACTIONS") == "true" else str(error)
    result["seconds"] = round(time.monotonic() - start, 3)
    return result


def report(out, metadata, rows):
    counts = Counter(row["status"] for row in rows)
    ok = not (counts["failed"] or counts["not_covered"] or metadata.get("snapshot_changed"))
    data = dict(metadata, passed=ok, counts=counts, checks=rows)
    (out / "report.json").write_text(json.dumps(data, indent=2) + "\n")
    lines = [f"# Codel {metadata['mode']}", ""]
    if "snapshot_sha256" in metadata:
        lines.extend([f"Source snapshot `{metadata['snapshot_sha256']}`", "",
                      f"Arguments `{shlex.join(metadata['arguments'])}`", "",
                      f"Fuzz seed {metadata['fuzz']['seed']}, cases {metadata['fuzz']['cases']}", ""])
        if metadata.get("snapshot_changed"):
            lines += ["**Failed. The source changed during this run.**", ""]
    if "elapsed_seconds" in metadata:
        lines.extend([f"Elapsed time {duration(metadata['elapsed_seconds'])}", ""])
    if metadata.get("retries"):
        lines.extend([f"[Previous attempt](attempt-{metadata['retries']}/report.md)", ""])
    if metadata.get("domain"):
        lines.extend([metadata["domain"] + " · " + (", ".join(metadata["groups"]) or "all groups"), ""])
    lines += [f"Commit `{metadata['commit']}`"
              + (" with local changes" if metadata["dirty"] else ""), "",
              "| Check | Status | Seconds | Details |", "|---|---|---:|---|"]
    for row in rows:
        name = row["name"]
        detail = row.get("detail", "").replace("|", "\\|").replace("\n", " ")
        if "log" in row:
            name = f"[{name}]({row['log']})"
        if "artifact" in row:
            detail += f" [data]({row['artifact']})"
        lines.append(f"| {name} | {row['status']} | {row.get('seconds', '')} | {detail} |")
    (out / "report.md").write_text("\n".join(lines) + "\n")
    return ok


def interactive_args():
    from menu import ask, choose
    from preflight import problems

    while True:
        argv = choose()
        if not argv or "--list" in argv:
            return argv
        jobs = list(plan(options(argv), Path("REPORT")))
        while True:
            print("Checking prerequisites...", flush=True)
            errors = problems(jobs)
            if not errors:
                return argv
            print("Cannot start this suite.")
            for error in errors:
                print("  -", error)
            if ask("Press r to recheck, Enter for the menu, or q to quit > ").lower() != "r":
                break


def retry_jobs(jobs, results):
    names = {name for name, row in results.items() if row["status"] in ("failed", "not_covered")}
    # These checks consume logs even when the producer failed.
    if "workspace" in names:
        names.add("matrix")
    if names.intersection(("sftp", "hdfs")):
        names.add("files")
    for job in jobs:
        if names.intersection(job.needs):
            names.add(job.name)
    return [job for job in jobs if job.name in names]


def archive_attempt(out, metadata, pending, results):
    attempt = metadata.get("retries", 0) + 1
    archive = out / f"attempt-{attempt}"
    archive.mkdir()
    for path in out.iterdir():
        if path.is_file():
            shutil.copy2(path, archive / path.name)
    if attempt > 1:
        page = archive / "report.md"
        page.write_text(page.read_text().replace("[Previous attempt](attempt-", "[Previous attempt](../attempt-"))
    for job in pending:
        results.pop(job.name)
    metadata["retries"] = attempt
    metadata.pop("finished", None)
    print("Previous report", archive / "report.md")


def run_checks(jobs, args, out, metadata, interactive):
    results = {}
    pending = jobs
    elapsed = 0
    if interactive:
        from menu import summary
    with tempfile.TemporaryDirectory() as home:
        while True:
            start = time.monotonic()
            for index, job in enumerate(pending, 1):
                prefix = f"[{index}/{len(pending)}] " if interactive else ""
                print(f"{prefix}Running {job.name}", flush=True)
                row = execute(job, args, out, home, results)
                row["command"] = list(map(str, job.command))
                results[job.name] = row
                if os.getenv("GITHUB_ACTIONS") == "true":
                    shareable_log(out, row)
                total = elapsed + time.monotonic() - start
                if interactive:
                    print(f"  {row['status']}  {duration(row.get('seconds', 0))}  "
                          f"({index}/{len(pending)} complete, {duration(total)} elapsed)", row.get("detail", ""))
                else:
                    print(row["status"], row.get("detail", ""), flush=True)
                if row["status"] == "failed" and "log" in row:
                    print((out / row["log"]).read_text(errors="replace")[-1600:], file=sys.stderr)
                metadata["elapsed_seconds"] = round(total, 3)
                if index == len(pending):
                    metadata["finished"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
                    final_snapshot = snapshot(out)
                    metadata["snapshot_changed"] = metadata["snapshot_sha256"] != final_snapshot
                    if metadata["snapshot_changed"]:
                        metadata["final_snapshot_sha256"] = final_snapshot
                        print("Failed. The source changed during acceptance.", file=sys.stderr)
                rows = [results.get(j.name, dict(name=j.name, status="not_covered", detail="pending")) for j in jobs]
                ok = report(out, metadata, rows)
            elapsed = total
            if not interactive:
                return int(not ok)
            summary(rows, elapsed, out, ok)
            if ok or metadata["snapshot_changed"]:
                return int(not ok)
            pending = retry_jobs(jobs, results)
            print("Retry checks:", ", ".join(job.name for job in pending))
            try:
                if input("Press r to retry or Enter to finish > ").strip().lower() != "r":
                    return 1
            except (KeyboardInterrupt, EOFError):
                return 1
            if snapshot(out) != metadata["snapshot_sha256"]:
                print("Source changed. Start a new run to test the updated checkout.", file=sys.stderr)
                return 1
            archive_attempt(out, metadata, pending, results)


def main(argv):
    interactive = not argv and sys.stdin.isatty()
    if interactive:
        try:
            argv = interactive_args()
        except (EOFError, KeyboardInterrupt) as error:
            print("\nCancelled.")
            return 130 if isinstance(error, KeyboardInterrupt) else 0
        if not argv:
            return 0
    args = options(argv)
    if args.list:
        for job in plan(args, args.output or Path("REPORT")):
            print(job.name, shlex.join(map(str, job.command)) if job.command else job.optional_env)
        return 0
    if args.configured:
        job = next(j for j in plan(args, Path("REPORT")) if j.name in ("examples", "example_databases"))
        try:
            check_tools(job.required_database_urls, True)
            args.test_urls = configuration(job.required_database_urls, interactive)
        except (ValueError, RuntimeError) as error:
            print(error, file=sys.stderr)
            return 2
        except (EOFError, KeyboardInterrupt):
            return 130
    base = Path("dist/acceptance")
    if args.output:
        out = args.output.resolve()
        out.mkdir(parents=True, exist_ok=True)
        if any(out.iterdir()):
            raise SystemExit("Choose a new or empty --output directory")
    else:
        base.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(dir=base, prefix=args.mode + "-")).resolve()
    print("Results", out, flush=True)

    def git(*cmd):
        return subprocess.check_output(["git", *cmd], text=True).strip()

    now = datetime.datetime.now(datetime.timezone.utc)
    metadata = dict(schema_version=2, mode=args.mode, started=now.isoformat(), platform=platform.platform(),
                    snapshot_sha256=snapshot(out), arguments=argv,
                    fuzz={"seed": int(os.getenv("CODEL_FUZZ_SEED", "12345")),
                          "cases": int(os.getenv("CODEL_FUZZ_CASES", "256"))},
                    commit=git("rev-parse", "HEAD"), dirty=bool(git("status", "--porcelain")))
    if args.mode == "scenario":
        metadata.update(domain=args.domain, groups=args.group)
    return run_checks(list(plan(args, out)), args, out, metadata, interactive)


if __name__ == "__main__":
    try:
        raise SystemExit(main(sys.argv[1:]))
    except KeyboardInterrupt:
        raise SystemExit(130)
