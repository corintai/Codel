"""Summarize fresh engine.csv runs from this machine. Compare with a saved JSON report."""
import argparse
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import platform
from statistics import median
import subprocess

COLUMNS = "rules roots compile_us trace iterations p50_ns p95_ns p99_ns workers qps".split()
METRICS = ("compile_us", "p50_ns", "p95_ns", "p99_ns", "qps")
# Each key identifies one workload in engine.rs.
CASES = {f"{n}/trace={flag}": (roots, iterations, 4)
         for n, roots, iterations in [(1, 1, 10000), (100, 1, 1000), (1000, 1, 100), (10000, 4, 100)]
         for flag in ("true", "false")}


def environment():
    if platform.system() == "Darwin":
        cpu = subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip()
    else:
        cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                    if line.startswith(("model name", "Hardware"))), platform.machine())
    config = sorted((k, v) for k, v in os.environ.items()
                    if k != "CARGO_BUILD_JOBS" and (k.startswith(("CARGO_PROFILE_", "CARGO_BUILD_")) or k.endswith("RUSTFLAGS")))
    return dict(system=platform.system(), release=platform.release(), arch=platform.machine(),
                cpu=cpu, logical_cpus=os.cpu_count(),
                rustc=subprocess.check_output(["rustc", "-Vv"], text=True).strip(),
                flags_sha256=hashlib.sha256(json.dumps(config).encode()).hexdigest(),
                benchmark_sha256=hashlib.sha256(Path(__file__).with_name("engine.rs").read_bytes()).hexdigest())


def validate(rows):
    if rows.keys() != CASES.keys():
        raise ValueError("expected all eight engine workloads")
    for case, values in rows.items():
        if values.keys() != set(METRICS) or not all(
                type(v) in (int, float) and math.isfinite(v) and v > 0 for v in values.values()):
            raise ValueError(f"invalid metrics for {case}")
        if not values["p50_ns"] <= values["p95_ns"] <= values["p99_ns"]:
            raise ValueError(f"inconsistent percentiles for {case}")


def read_run(path):
    rows = {}
    with path.open(newline="") as stream:
        reader = csv.DictReader(stream)
        if reader.fieldnames != COLUMNS:
            raise ValueError(f"unexpected engine header in {path}")
        for row in reader:
            case = f"{row['rules']}/trace={row['trace']}"
            shape = tuple(int(row[k]) for k in ("roots", "iterations", "workers"))
            if None in row or case in rows or CASES.get(case) != shape:
                raise ValueError(f"duplicate or unexpected workload {case} in {path}")
            rows[case] = {k: int(row[k]) for k in METRICS}
    validate(rows)
    return rows


def summarize(paths):
    runs = [read_run(path) for path in paths]
    rows = {case: {k: median(run[case][k] for run in runs) for k in METRICS} for case in CASES}
    return dict(schema_version=1, environment=environment(), runs=len(runs), measurements=rows)


def compare(current, baseline, tolerance):
    if any(current[k] != baseline[k] for k in ("schema_version", "environment", "runs")):
        raise ValueError("incompatible baseline environment, benchmark or run count")
    validate(baseline["measurements"])
    regressions = []
    changes = {}
    for case, values in current["measurements"].items():
        changes[case] = {}
        for k, value in values.items():
            before = baseline["measurements"][case][k]
            change = (value - before) * 100 / before
            changes[case][k] = round(change, 3)
            # A lower throughput or a higher latency/compile time is worse.
            if tolerance is not None and (change if k != "qps" else -change) > tolerance:
                regressions.append(f"{case}/{k}")
    return dict(tolerance_percent=tolerance, change_percent=changes, regressions=regressions)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path, nargs="+", help="one or more fresh runs, combined by median")
    parser.add_argument("--baseline", type=Path, help="a previous JSON report from this tool")
    parser.add_argument("--tolerance-percent", type=float, help="fail on larger regressions")
    args = parser.parse_args()
    limit = args.tolerance_percent
    if limit is not None and (not args.baseline or not math.isfinite(limit) or limit < 0):
        parser.error("provide --baseline and a finite, nonnegative tolerance")
    try:
        result = summarize(args.csv)
        if args.baseline:
            result.update(compare(result, json.loads(args.baseline.read_text()), limit))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))
    return int(bool(result.get("regressions")))


if __name__ == "__main__":
    raise SystemExit(main())
