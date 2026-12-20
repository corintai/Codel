"""Exercise a private Codel daemon with policy changes, concurrent readers and restarts."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, nullcontext
import errno
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from examples.test.resources import defer_interrupts, handle_termination


def resources(pid):
    def read(*args):
        return subprocess.check_output(args, text=True, timeout=10, env={**os.environ, "LC_ALL": "C"})

    rss, cpu = read("ps", "-p", str(pid), "-o", "rss=,pcpu=").split()
    if sys.platform == "darwin":
        files = read("lsof", "-nP", "-a", "-p", str(pid), "-Ff")
        fds = sum(s.startswith("f") and s[1:].isdigit() for s in files.splitlines())
        threads = len(read("ps", "-M", "-p", str(pid)).splitlines()) - 1
    else:
        proc = Path("/proc") / str(pid)
        fds, threads = (len(os.listdir(proc / name)) for name in ("fd", "task"))
    if min(fds, threads, int(rss)) <= 0:
        raise RuntimeError(f"incomplete daemon sample for pid {pid}")
    return dict(rss_kib=int(rss), cpu_pct=float(cpu), fds=fds, threads=threads)


def check_growth(report, current, restarted, limits):
    # The first idle snapshot follows a completed request. Reset the baseline
    # and consecutive-increase counters at each daemon handoff.
    streak = report.setdefault("rising_samples", {})
    issues = report.setdefault("violations", [])
    report["limits"] = limits
    for key, limit in limits.items():
        if key not in current:
            continue
        if restarted or "last" not in report:
            streak[key] = 0
            continue
        streak[key] = streak[key] + 1 if current[key] > report["last"][key] else 0
        delta = current[key] - report["first"][key]
        if (delta > limit or streak[key] >= 3) and not any(i["resource"] == key for i in issues):
            issues.append(dict(resource=key, growth=delta, consecutive_increases=streak[key],
                               sample=report["samples"] + 1, pid=report["pid"]))


def sample(report, status, expected, restarted=False, limits=None):
    failures = ("active", "queued", "errors", "expired", "reply_failures", "rejected")
    if status["completed"] != expected or any(status[k] for k in failures):
        raise RuntimeError(f"unexpected daemon counters: {status}")
    pid = status["pid"]
    if report and (report["pid"] != pid) != restarted:
        raise RuntimeError("unexpected daemon process change or failed handoff")
    current = resources(pid)
    if not report or restarted:
        report.update(pid=pid, first=current)
    check_growth(report, current, restarted, limits or {"fds": 8, "threads": 4})
    report.update(last=current, samples=report.get("samples", 0) + 1)
    peak = report.setdefault("peak", {})
    growth = report.setdefault("max_growth_in_one_process", {})
    for key in current:
        peak[key] = max(peak.get(key, 0), current[key])
        growth[key] = max(growth.get(key, 0), current[key] - report["first"][key])


@contextmanager
def draining(root, run, pool, expected):
    # Hold a request already accepted by the old daemon while its listener
    # closes. The next wave must wait for the worker to release ownership.
    fifo = root / "pending.json"
    if not fifo.exists():
        os.mkfifo(fifo)
    pending = pool.submit(run, "execute", "--fixture", fifo.name)
    deadline = time.monotonic() + 5
    while True:
        try:
            writer = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
            break
        except OSError as error:
            if pending.done():
                pending.result()
                raise RuntimeError("fixture request never reached the daemon") from error
            if error.errno != errno.ENXIO or time.monotonic() > deadline:
                raise
            time.sleep(0.01)
    with os.fdopen(writer, "wb") as stream:
        stop = pool.submit(run, "daemon", "stop")
        while time.monotonic() < deadline:
            try:
                if not run("daemon", "status")["running"]:
                    break
            except subprocess.CalledProcessError:
                pass  # status may race the listener closing
            time.sleep(0.01)
        else:
            raise TimeoutError("old daemon still listening")
        yield
        time.sleep(0.15)
        stream.write(b'{"as_of":120,"calls":[],"responses":{}}')
    if pending.result() != expected or stop.result()["running"]:
        raise RuntimeError("old daemon failed to drain")


def exercise(root, args):
    cli = args.cli.resolve()
    env = {**os.environ, "CODEL_HOME": str(root / "home")}
    env.pop("CODEL_NO_DAEMON", None)

    def run(*command):
        result = subprocess.run([cli, *command], cwd=root, env=env, check=True,
                                capture_output=True, timeout=65)
        return json.loads(result.stdout)

    def execute():
        start = time.monotonic()
        result = run("execute")
        return result, round(1000 * (time.monotonic() - start))

    def publish(generation):
        outcome = "PASS" if generation % 2 else "REVIEW"
        expected = {"outcome": outcome, "set": {"generation": generation}}
        edit = root / "flow.tmp"
        edit.write_text("pipeline:\n  id: p\n  decision:\n    - default: true\n"
                        "      results: " + json.dumps(expected) + "\n")
        edit.replace(root / "flow.yaml")
        if run("execute") != expected:
            raise RuntimeError(f"stale hot reload in round {generation}")
        return expected

    (root / "input-schema.yaml").write_text("name: demo\nfields: {}\n")
    (root / "request.json").write_text("{}")
    (root / "registry.yaml").write_text('codel: "0.1"\nimport: {pipelines: [flow.yaml]}\n'
                                        'registry: [{when: "true", pipeline: p}]\n')
    report = {}
    limits = dict(fds=args.max_fd_growth, threads=args.max_thread_growth)
    latencies = Counter()
    rounds = restarts = 0
    completed = 1
    start = time.monotonic()
    pool = ThreadPoolExecutor(args.concurrency + 2)
    try:
        # Sample after a successful decision so daemon initialization isn't
        # counted as resource growth during the run.
        publish(0)
        sample(report, run("daemon", "status"), completed, limits=limits)
        while (rounds < args.rounds if args.seconds is None
               else rounds == 0 or time.monotonic() - start < args.seconds):
            rounds += 1
            expected = publish(rounds)
            completed += 1
            restart = bool(args.restart_every and rounds % args.restart_every == 0)
            with draining(root, run, pool, expected) if restart else nullcontext():
                jobs = [pool.submit(execute) for _ in range(args.concurrency)]
            if restart:
                restarts += 1
                completed = 0
            for job in jobs:
                result, ms = job.result()
                if result != expected:
                    raise RuntimeError(f"round {rounds}: expected {expected}, received {result}")
                latencies[ms] += 1
                completed += 1
            sample(report, run("daemon", "status"), completed, restart, limits)
    finally:
        # Even on failure, a late client must not auto-start a daemon after cleanup.
        with defer_interrupts():
            pool.shutdown(wait=True, cancel_futures=True)
            run("daemon", "stop")
    count = sum(latencies.values())
    elapsed = time.monotonic() - start

    def percentile(p):
        seen = 0
        for ms, n in sorted(latencies.items()):
            seen += n
            if seen * 100 >= count * p:
                return ms

    return dict(rounds=rounds, handoffs=restarts, concurrency=args.concurrency,
                elapsed_seconds=round(elapsed, 3), concurrent_requests=count,
                decisions=1 + count + rounds + restarts, resources=report,
                client_ms={f"p{p}": percentile(p) for p in (50, 95, 99)})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/debug/codel"))
    length = parser.add_mutually_exclusive_group()
    length.add_argument("--rounds", type=int, default=6)
    length.add_argument("--seconds", type=int, help="run for at least this many seconds")
    parser.add_argument("--concurrency", type=int, default=8)
    parser.add_argument("--restart-every", type=int, default=2, help="0 to keep one daemon")
    parser.add_argument("--max-fd-growth", type=int, default=8)
    parser.add_argument("--max-thread-growth", type=int, default=4)
    args = parser.parse_args()
    if min(args.max_fd_growth, args.max_thread_growth) < 0:
        parser.error("resource growth limits must be nonnegative")
    if args.concurrency < 1 or args.rounds < 1 or (args.seconds is not None and args.seconds < 1):
        parser.error("rounds, seconds and concurrency must be positive")
    if args.restart_every < 0:
        parser.error("restart interval must be nonnegative")
    with TemporaryDirectory() as temp:
        try:
            report = exercise(Path(temp), args)
            print(json.dumps(report, indent=2))
            if report["resources"]["violations"]:
                parser.exit(1, "daemon resources exceeded growth limits or grew for three consecutive samples\n")
        except subprocess.CalledProcessError as error:
            parser.exit(1, f"{error}\n{(error.stderr or b'').decode(errors='replace')}\n")


if __name__ == "__main__":
    with handle_termination():
        main()
