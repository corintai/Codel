"""Negative controls for the daemon stress and engine baseline tools."""
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

if __package__:
    from . import performance, stability
else:
    import performance
    import stability


class DaemonSamples(unittest.TestCase):
    def test_unexpected_restart_errors_and_unaccounted_work_fail(self):
        status = dict(pid=1, completed=8, active=0, queued=0, errors=0, expired=0,
                      rejected=0, reply_failures=0)
        report = {}
        with patch.object(stability, "resources", side_effect=[dict(fds=5), dict(fds=8), dict(fds=6)]):
            stability.sample(report, status, 8)
            stability.sample(report, status, 8)
            for k in status:
                with self.subTest(key=k), self.assertRaises(RuntimeError):
                    stability.sample(report, {**status, k: status[k] + 1}, 8)
            with self.assertRaises(RuntimeError):
                stability.sample(report, status, 8, restarted=True)
            stability.sample(report, {**status, "pid": 2}, 8, restarted=True)
        self.assertEqual(report["max_growth_in_one_process"]["fds"], 3)
        self.assertEqual(report["first"]["fds"], 6)


class EngineBaseline(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "engine.csv"
        self.data = ",".join(performance.COLUMNS) + "\n" + "".join(
            f"{rules},{roots},123,{trace},{count},10,20,30,4,100\n"
            for rules, roots, count in ((1, 1, 10000), (100, 1, 1000), (1000, 1, 100), (10000, 4, 100))
            for trace in ("true", "false"))
        self.path.write_text(self.data)
        with patch.object(performance, "environment", return_value={"cpu": "host"}):
            self.baseline = performance.summarize([self.path])

    def test_partial_duplicate_and_wrong_workloads_fail(self):
        for invalid in (self.data.rsplit("\n", 2)[0],
                        self.data + self.data.splitlines()[1],
                        self.data.replace("10000,4,", "10000,1,"),
                        self.data.replace(",4,100\n", ",4,0\n")):
            self.path.write_text(invalid)
            with self.assertRaises(ValueError):
                performance.read_run(self.path)

    def test_changed_environment_and_malformed_baseline_fail(self):
        for k, value in (("environment", {"cpu": "other"}), ("runs", 2), ("measurements", {})):
            with self.assertRaises(ValueError):
                performance.compare(self.baseline, {**self.baseline, k: value}, 5)

    def test_compare_latency_and_throughput_in_opposite_directions(self):
        current = deepcopy(self.baseline)
        current["measurements"]["1/trace=false"].update(p50_ns=11, p95_ns=25, qps=89)
        current["measurements"]["1000/trace=true"].update(p50_ns=5, qps=200)
        result = performance.compare(current, self.baseline, 10)
        self.assertEqual(result["regressions"], ["1/trace=false/p95_ns", "1/trace=false/qps"])
        self.assertEqual(performance.compare(current, self.baseline, None)["regressions"], [])

    def test_median_reduces_an_outlier(self):
        second = self.path.with_name("second.csv")
        third = self.path.with_name("third.csv")
        second.write_text(self.data.replace(",4,100\n", ",4,200\n"))
        third.write_text(self.data.replace(",4,100\n", ",4,5000\n"))
        with patch.object(performance, "environment", return_value={}):
            result = performance.summarize([self.path, second, third])
        self.assertEqual(result["measurements"]["1/trace=true"]["qps"], 200)


class StabilityChecks(unittest.TestCase):
    def test_growth_is_checked_per_process(self):
        def violations(series, threshold):
            report = {}
            status = dict(pid=1, completed=1, active=0, queued=0, errors=0, expired=0, rejected=0, reply_failures=0)
            for n in series:
                with patch.object(stability, "resources", return_value={"threads": n}):
                    stability.sample(report, status, 1, limits={"threads": threshold})
            return report["violations"]
        self.assertTrue(violations([10, 11, 12, 13], 8))
        self.assertTrue(violations([10, 14], 3))
        self.assertFalse(violations([10, 11, 10, 11], 2))

    def test_build_parallelism_does_not_change_benchmark_identity(self):
        import os
        with patch.dict(os.environ, CARGO_BUILD_JOBS="1"):
            a = performance.environment()
        with patch.dict(os.environ, CARGO_BUILD_JOBS="8"):
            self.assertEqual(a, performance.environment())


if __name__ == "__main__":
    unittest.main()
