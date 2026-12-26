"""Exercise the test gate without requiring Docker or invoking nested Cargo."""
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from runner import execute, options, report, validate
from suite import Check, MODES, plan


class AcceptanceTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.out = Path(tmp.name)
        self.args = options(["all"])

    def test_snapshot_excludes_aliased_output_but_hashes_tracking_links(self):
        from contextlib import chdir
        from reporting import snapshot
        with chdir(self.out):
            Path("reports").mkdir()
            Path("alias").symlink_to("reports", target_is_directory=True)
            Path("source").symlink_to("reports")
            with patch("reporting.subprocess.check_output", return_value=b"source\0reports/log\0"):
                before = snapshot(Path("alias"))
                Path("reports/log").write_text("new")
                self.assertEqual(snapshot(Path("alias")), before)
                Path("source").unlink()
                Path("source").symlink_to("elsewhere")
                self.assertNotEqual(snapshot(Path("alias")), before)

    def test_scenario_credentials_are_not_inherited_by_builds(self):
        from runner import environment
        key = "CORINT_SCENARIO_MYSQL_URL"
        with patch.dict(os.environ, {key: "private"}):
            self.assertNotIn(key, environment(self.out, "build"))

    def test_plans_have_unique_names_and_ordered_dependencies(self):
        for mode in MODES:
            seen = set()
            for job in plan(options([mode]), self.out):
                self.assertNotIn(job.name, seen)
                self.assertTrue(set(job.needs) <= seen)
                seen.add(job.name)
            self.assertTrue(seen)
        all_jobs = {j.name for j in plan(self.args, self.out)}
        self.assertTrue({"workspace", "core", "model_http", "models", "reference",
                         "state_databases", "stress", "packages", "matrix"} <= all_jobs)
        self.assertEqual(sum(j.startswith("sql-") for j in all_jobs), 4)

    def test_reject_incomplete_scenario_coverage(self):
        from evidence import artifact_summary
        from suite import groups

        job = list(plan(options(["scenario", "--domain", "risk", "--group", "credit_limit"]), self.out))[-1]
        self.assertIn("--coverage", job.command)
        case = groups("risk")["credit_limit"]["examples"][0]
        row = dict(id=case["id"], name=case.get("coverage_name", case["name_en"]), outcome="APPROVE", decision_rows=[3],
                   asserted=["actions", "reasons", "models", "outcome", "writes"])
        data = {"risk/credit_limit": {"cases": [row]}}
        self.assertIn("1 cases", artifact_summary(job, data))
        for broken in ({}, {"risk/credit_limit": {"cases": []}},
                       {"risk/credit_limit": {"cases": [dict(row, id="wrong-case")]}},
                       {"risk/credit_limit": {"cases": [dict(row, name="wrong label")]}},
                       {"risk/credit_limit": {"cases": [{k: v for k, v in row.items() if k != "name"}]}},
                       {"risk/credit_limit": {"cases": [dict(row, asserted=["outcome"])]}},
                       {"risk/credit_limit": {"cases": [dict(row, decision_rows=[])]}}):
            with self.assertRaises(ValueError):
                artifact_summary(job, broken)

        # A renamed case can retain a coverage label distinct from its display name.
        with patch("evidence.scenario_groups", return_value=[
            dict(pipeline="credit_limit", examples=[dict(case, coverage_name="legacy-limit")])
        ]):
            with self.assertRaises(ValueError):
                artifact_summary(job, data)
            row["name"] = "legacy-limit"
            self.assertIn("1 cases", artifact_summary(job, data))

    def test_quickstart_requires_batch_and_interactive_results(self):
        for mode in ("full", "all"):
            check = next(j for j in plan(options([mode]), self.out) if j.name == "quickstart")
            self.assertEqual(check.needs, ("build",))
            batch = "80 passed, 0 failed, 38 skipped"
            navigation = "Quickstart editing, trace and State isolation passed"
            validate(check, batch + "\n" + navigation)
            for partial in (batch, navigation, "79 passed, 1 failed, 38 skipped\n" + navigation):
                with self.assertRaises(ValueError):
                    validate(check, partial)

    def test_zero_tests_or_ignored_tests_cannot_pass(self):
        job = Check("sqlite", ["cargo", "test"])
        for log in ("", "test result: ok. 0 passed; 0 failed; 0 ignored;",
                    "test result: ok. 3 passed; 0 failed; 1 ignored;"):
            with self.assertRaises(ValueError):
                validate(job, log)
        with self.assertRaises(ValueError):
            validate(Check("unit", ["python", "-m", "unittest"]), "Ran 0 tests in 0s")
        with self.assertRaises(ValueError):
            validate(Check("sql-mysql", []), "test result: ok. 1 passed; 0 failed; 0 ignored;")
        with self.assertRaises(ValueError):
            validate(Check("example_databases", []), "risk: 1 cases passed, 0 skipped")

    def test_sql_coverage_requires_the_planned_query_and_backend(self):
        totals = "test result: ok. 1 passed; 0 failed; 0 ignored;"
        sqlite = Check("sqlite", ["cargo", "test"])
        mysql = Check("sql-mysql", [])
        external = "test tests::queries::external_prepared_aggregates ... ok\n" + totals
        with self.assertRaises(ValueError):
            validate(sqlite, "test tests::queries::sqlite_unrelated ... ok\n" + totals)
        with self.assertRaises(ValueError):
            validate(mysql, "Testing postgres\n" + external)
        self.assertEqual(validate(mysql, "Testing mysql\n" + external), "1 passed")
        self.assertEqual(validate(sqlite, "test tests::queries::sqlite_prepared_aggregates ... ok\n" + totals),
                         "1 passed")

    def test_failed_build_blocks_dependents_and_writes_both_reports(self):
        failed = Check("build", [sys.executable, "-c", "raise SystemExit(9)"])
        first = execute(failed, self.args, self.out, self.out, {})
        self.assertEqual(first["exit_code"], 9)
        blocked = Check("docs", ["never-execute"], ("build",))
        second = execute(blocked, self.args, self.out, self.out, {"build": first})
        self.assertFalse(report(self.out, dict(mode="all", commit="abc", dirty=False), [first, second]))
        data = json.loads((self.out / "report.json").read_text())
        self.assertEqual(data["counts"], {"failed": 1, "not_covered": 1})
        self.assertIn("blocked by build", (self.out / "report.md").read_text())

    def test_live_file_checks_need_evidence_when_configured(self):
        check = Check("sftp", [], ("files",), optional_env="CODEL_TEST_SFTP_URI")
        prior = {"files": dict(status="passed")}

        def status():
            return execute(check, self.args, self.out, self.out, prior)["status"]

        with patch.dict(os.environ, {"CODEL_TEST_SFTP_URI": ""}):
            self.assertEqual(status(), "skipped")
            self.args.require_live_files = True
            self.assertEqual(status(), "not_covered")
            os.environ["CODEL_TEST_SFTP_URI"] = "sftp://example"
            log = self.out / "files.log"
            log.write_text("local files passed")
            self.assertEqual(status(), "not_covered")
            log.write_text("SFTP snapshot and membership passed")
            self.assertEqual(status(), "passed")

    def test_zero_exit_without_completion_evidence_fails(self):
        for name in ("models", "state_databases", "snapshots", "bindings", "packages", "actions",
                     "model_http", "agent_actions", "databases", "files", "action_brokers"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                validate(Check(name, []), "skipped")
        with self.assertRaises(ValueError):
            validate(Check("models", []), "lightgbm predictions and artifact pin passed")
        with self.assertRaises(ValueError):
            validate(Check("scenarios", ["cargo", "test"]),
                     "test language::unrelated ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;")
        cases = list(plan(self.args, self.out))
        business = next(j for j in cases if j.name == "example_databases")
        with self.assertRaises(ValueError):
            validate(business, "\n".join(f"{k}: 1 cases passed, 0 skipped" for k in business.expected_cases))

    def test_stress_requires_positive_counts_and_matching_plan(self):
        from evidence import artifact_summary
        job = next(j for j in plan(self.args, self.out) if j.name == "stress")
        report = dict(rounds=6, handoffs=3, concurrent_requests=48, concurrency=8, decisions=58,
                      resources=dict(samples=7, violations=[]))
        self.assertIn("48 requests", artifact_summary(job, report))
        for k, value in (("concurrent_requests", 0), ("rounds", 1), ("handoffs", 0),
                         ("resources", dict(samples=7, violations=["threads"]))):
            with self.subTest(k=k), self.assertRaises(ValueError):
                artifact_summary(job, {**report, k: value})

    def test_workspace_failure_still_produces_a_matrix_report(self):
        job = next(j for j in plan(self.args, self.out) if j.name == "matrix")
        (self.out / "workspace.log").write_text("error: compile failed")
        result = execute(job, self.args, self.out, self.out, {"workspace": {"status": "failed"}})
        self.assertEqual(result["status"], "failed")
        matrix = json.loads((self.out / result["artifact"]).read_text())
        self.assertEqual(matrix["counts"], {"not_run": matrix["tests"]})

    def test_ci_diagnostics_drop_secrets_and_preserve_failed_names(self):
        from reporting import shareable_log
        row = dict(name="workspace", status="failed", log="workspace.log",
                   command=["python", "-c", "print('secret')"])
        (self.out / row["log"]).write_text(
            "test sample::bad ... FAILED\npostgres://name:secret@host\nValueError: secret\n"
            'cannot spawn upgrade fixture: Os { code: 26, kind: ExecutableFileBusy, message: "secret" }\n')
        shareable_log(self.out, row)
        log = (self.out / row["log"]).read_text()
        self.assertIn("sample::bad", log)
        self.assertIn("ExecutableFileBusy (OS error 26)", log)
        self.assertNotIn("secret", log)
        self.assertNotIn("secret", json.dumps(row))
        ok = dict(name="core", status="passed", log="core.log")
        shareable_log(self.out, ok)
        self.assertNotIn("log", ok)

    def test_changed_source_fails_an_otherwise_successful_run(self):
        meta = dict(mode="all", commit="abc", dirty=True, snapshot_changed=True)
        self.assertFalse(report(self.out, meta, [dict(name="core", status="passed")]))
