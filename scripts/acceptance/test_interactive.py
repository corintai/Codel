"""Exercise local prerequisites, estimates and retries with isolated reports."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import platform
import sys
import tempfile
import unittest
from unittest.mock import patch

from preflight import problems, requirements
from reporting import estimate
from runner import interactive_args, main, options, retry_jobs, run_checks
from suite import Check, MODES, plan


class InteractiveTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.out = Path(temp.name)

    def jobs(self, *args):
        return list(plan(options(list(args)), self.out))

    def test_all_explicit_modes_bypass_prompts_and_probes(self):
        with patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input") as prompt, \
                patch("preflight.problems") as probe, redirect_stdout(io.StringIO()):
            for mode in MODES:
                self.assertEqual(main([mode, "--list"]), 0)
            prompt.assert_not_called()
            probe.assert_not_called()

    def test_requirements_follow_selected_group(self):
        local = self.jobs("scenario", "--domain", "risk", "--group", "underwrite")
        mysql = self.jobs("scenario", "--domain", "risk", "--group", "bureau_check")
        self.assertEqual(requirements(local), {"git", "cargo"})
        self.assertEqual(requirements(mysql), {"git", "cargo", "docker"})
        self.assertIn("psql", requirements(self.jobs("scenario", "--domain", "fraud")))
        self.assertEqual(requirements(self.jobs("matrix")), {"git"})
        self.assertTrue({"node", "go", "javac", "java", "mvn", "docker", "psql"}
                        <= requirements(self.jobs("integration")))

    def test_configured_scenarios_request_only_selected_database_urls(self):
        with patch("builtins.input", side_effect=["2", "2", "5", "c"]), \
                patch("preflight.problems", return_value=[]), redirect_stdout(io.StringIO()):
            argv = interactive_args()
        self.assertEqual(argv, ["scenario", "--domain", "fraud", "--group", "card_velocity", "--configured"])
        jobs = self.jobs(*argv)
        self.assertEqual(requirements(jobs), {"git", "cargo", "psql"})
        self.assertEqual(jobs[-1].required_database_urls, ("CORINT_SCENARIO_POSTGRES_URL",))
        self.assertIn("--configured", jobs[-1].command)
        self.assertEqual(requirements(self.jobs("scenario", "--domain", "risk", "--configured")),
                         {"git", "cargo", "mysql", "docker"})

    def test_configured_checks_tools_and_tls_before_prompt(self):
        command = ["scenario", "--domain", "fraud", "--group", "city_payment", "--configured"]
        for tool, message in [(None, "psql"), ("psql", "TLS")]:
            with patch.dict("os.environ", {"PGSSLMODE": "verify-full"}, clear=True), \
                    patch("shutil.which", return_value=tool), patch("runner.configuration") as config, \
                    patch("runner.run_checks") as run, redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(main(command), 2)
            self.assertIn(message, errors.getvalue())
            config.assert_not_called()
            run.assert_not_called()

    def test_missing_configured_bindings_stop_before_build_without_prompting(self):
        with patch("runner.check_tools"), patch.dict("os.environ", {}, clear=True), patch("getpass.getpass") as prompt, \
                patch("runner.run_checks") as run, redirect_stderr(io.StringIO()) as errors:
            self.assertEqual(main(["scenario", "--domain", "fraud", "--group", "city_payment", "--configured"]), 2)
        prompt.assert_not_called()
        run.assert_not_called()
        self.assertIn("CORINT_SCENARIO_RISINGWAVE_URL", errors.getvalue())
        self.assertNotIn("CORINT_SCENARIO_POSTGRES_URL", errors.getvalue())

    def test_missing_tools_unavailable_docker_and_model_packages(self):
        with patch("preflight.shutil.which", side_effect=lambda name: None if name == "go" else name), \
                patch("preflight.works", return_value=False):
            errors = " ".join(problems(self.jobs("integration")))
        for part in ("go", "Docker", "JAVA_HOME", "npm ci", "CODEL_MODEL_PYTHON"):
            self.assertIn(part, errors)

    def test_recheck_and_back_before_start(self):
        with patch("preflight.problems", side_effect=[["Docker unavailable"], [], ["missing"]]), \
                patch("builtins.input", side_effect=["4", "", "r", "", "", "0"]), \
                redirect_stdout(io.StringIO()):
            self.assertEqual(interactive_args(), ["integration"])
            self.assertIsNone(interactive_args())

    def test_estimate_only_uses_matching_successful_runs(self):
        args = ["scenario", "--domain", "security"]
        self.assertIsNone(estimate(args, self.out))
        for i, extra in enumerate([{}, {"elapsed_seconds": 20}, {"passed": False}, {"retries": 1},
                                   {"platform": "other"}, {"arguments": ["scenario"]}]):
            data = dict(mode="scenario", platform=platform.platform(), arguments=args, passed=True, elapsed_seconds=10)
            path = self.out / str(i)
            path.mkdir()
            (path / "report.json").write_text(json.dumps({**data, **extra}))
        (self.out / "5/report.json").write_text("{")
        self.assertEqual(estimate(args, self.out), 15)
        self.assertIsNone(estimate(["scenario"], self.out))

    def test_retry_refreshes_derived_evidence(self):
        jobs = self.jobs("all")
        results = {j.name: dict(status="passed") for j in jobs}
        for key in ("engine-2", "workspace", "sftp"):
            results[key]["status"] = "failed"
        names = {j.name for j in retry_jobs(jobs, results)}
        self.assertEqual(names, {"engine-2", "performance", "workspace", "matrix", "files", "sftp", "hdfs"})

    def test_retry_keeps_passes_and_failed_evidence(self):
        jobs = [Check("first", [sys.executable, "-c", "print('first')"]),
                Check("build", [sys.executable, "-c",
                    "from pathlib import Path; import sys; p=Path(sys.argv[1]); "
                    "ready=p.exists(); p.touch(); print(ready); sys.exit(0 if ready else 1)",
                    str(self.out / "ready")]),
                Check("dependent", [sys.executable, "-c", "print('done')"], ("build",))]
        metadata = dict(mode="fast", commit="abc", dirty=False, snapshot_sha256="same",
                        arguments=["fast"], fuzz={"seed": 1, "cases": 1})
        from runner import execute
        with patch("runner.snapshot", return_value="same"), patch("builtins.input", return_value="r"), \
                patch("runner.execute", wraps=execute) as run, patch.dict("os.environ", GITHUB_ACTIONS="false"), \
                redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(run_checks(jobs, options(["fast"]), self.out, metadata, True), 0)
        self.assertEqual([call.args[0].name for call in run.call_args_list],
                         ["first", "build", "dependent", "build", "dependent"])
        self.assertIn("False", (self.out / "attempt-1/build.log").read_text())
        self.assertIn("True", (self.out / "build.log").read_text())
        self.assertFalse(json.loads((self.out / "attempt-1/report.json").read_text())["passed"])
        current = json.loads((self.out / "report.json").read_text())
        self.assertEqual(current["counts"], {"passed": 3})
        self.assertEqual(current["retries"], 1)

    def test_source_change_prevents_retry(self):
        jobs = [Check("failure", [sys.executable, "-c", "raise SystemExit(1)"])]
        meta = dict(mode="fast", commit="abc", dirty=False, snapshot_sha256="a",
                    arguments=["fast"], fuzz={"seed": 1, "cases": 1})
        with patch("runner.snapshot", side_effect=["a", "b"]), patch("builtins.input", return_value="r"), \
                redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(run_checks(jobs, options(["fast"]), self.out, meta, True), 1)
        self.assertFalse((self.out / "attempt-1").exists())
