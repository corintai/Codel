"""Exercise the menu, selection and exit paths without launching Cargo."""
from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

from menu import ADVANCED, PRIMARY, choose
from runner import main, options, validate
from suite import DOMAINS, MODES, groups, plan


class MenuTests(unittest.TestCase):
    def select(self, *inputs):
        with patch("builtins.input", side_effect=inputs), redirect_stdout(io.StringIO()):
            return choose()

    def test_six_primary_options_and_seven_advanced_options(self):
        self.assertEqual(list(PRIMARY), ["fast", "scenario", "full", "integration", "advanced", "all"])
        self.assertEqual(len(ADVANCED), 7)
        self.assertEqual((set(PRIMARY) - {"advanced"}) | set(ADVANCED), set(MODES))
        self.assertEqual(self.select(""), ["fast"])
        self.assertIsNone(self.select("0"))
        self.assertEqual(self.select("2", "5", ""), ["scenario"])
        self.assertEqual(self.select("2", "*", ""), ["scenario"])
        self.assertEqual(self.select("3", ""), ["full"])
        self.assertEqual(self.select("4", "p"), ["integration", "--list"])
        self.assertEqual(self.select("5", "0", "1", "p"), ["fast", "--list"])
        for index, mode in enumerate(ADVANCED, 1):
            self.assertEqual(self.select("5", str(index), ""), [mode])
            self.assertEqual(self.select("advanced", mode, "p"), [mode, "--list"])
        self.assertEqual(self.select("6", "", "0", "1", ""), ["fast"])
        self.assertEqual(self.select("6", "yes"), ["all"])

    def test_english_menu_and_case_labels(self):
        for domain in DOMAINS:
            output = io.StringIO()
            with patch("builtins.input", side_effect=["scenario", domain, "1", "p"]), redirect_stdout(output):
                args = choose()
            self.assertIn("Codel Test Suite", output.getvalue())
            self.assertIn("42 scenarios, 112 cases", output.getvalue())
            self.assertIn("12 scenarios, 37 cases", output.getvalue())
            self.assertIn("Choose scenario groups", output.getvalue())
            self.assertTrue(output.getvalue().isascii())
            self.assertTrue(args[4].isascii())
            for key, group in groups(domain).items():
                self.assertIn(f"{group['title_en']} ({key})", output.getvalue())
                for case in group["examples"]:
                    self.assertTrue(case["name_en"] and case["name_en"].isascii())

    def test_title_and_id_select_the_same_group(self):
        args = ["scenario", "--domain", "risk", "--group", "underwrite"]
        self.assertEqual(self.select("scenario", "risk", "Loan underwriting", ""), args)
        self.assertEqual(options([*args, "--group", "Loan underwriting"]).group, ["underwrite"])

    def test_invalid_selection_back_and_group_order(self):
        args = self.select("?", "scenario", "risk", "0", "0", "all", "0",
                           "scenario", "agent-governance", "1,99", "2，6,2", "")
        self.assertEqual(args, ["scenario", "--domain", "agent-governance",
                                "--group", "quota", "--group", "prompt_injection"])
        check = list(plan(options(args), Path("out")))[-1]
        self.assertEqual(check.expected_cases, {"agent-governance": 4})
        self.assertIn("examples/test/run.py", check.command)
        self.assertEqual(validate(check, "agent-governance: 4 cases passed, 0 skipped"), "4 cases")
        for line in ["", "risk: 4 cases passed, 0 skipped", "agent-governance: 3 cases passed, 0 skipped",
                     "agent-governance: 4 cases passed, 1 skipped"]:
            with self.assertRaises(ValueError):
                validate(check, line)

    def test_external_provider_only_for_groups_that_need_it(self):
        for group, script in [("underwrite", "examples/test/run.py"),
                              ("bureau_check", "tests/runtime/example_databases.py")]:
            args = self.select("scenario", "risk", group, "")
            check = list(plan(options(args), Path("out")))[-1]
            self.assertIn(script, check.command)
            self.assertEqual(check.command[-4:], ["--policy", "risk", "--group", group])
        self.assertEqual(self.select("scenario", "security", "*", ""), ["scenario", "--domain", "security"])
        all_cases = list(plan(options(["scenario"]), Path("out")))[-1]
        self.assertEqual(all_cases.expected_cases, {"risk": 37, "fraud": 40, "security": 14, "agent-governance": 21})

    def test_no_run_on_cancel_preview_or_no_terminal(self):
        with patch("runner.execute") as execute, patch("runner.tempfile.mkdtemp") as create, \
                redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            with patch.object(sys.stdin, "isatty", return_value=True):
                for reply, expected in [("q", 0), (EOFError(), 0), (KeyboardInterrupt(), 130)]:
                    with patch("builtins.input", side_effect=[reply]):
                        self.assertEqual(main([]), expected)
                with patch("builtins.input", side_effect=["scenario", "risk", "1", "p"]):
                    self.assertEqual(main([]), 0)
            with patch.object(sys.stdin, "isatty", return_value=False), patch("builtins.input") as prompt:
                with self.assertRaises(SystemExit) as error:
                    main([])
                self.assertEqual(error.exception.code, 2)
                self.assertEqual(main(["full", "--list"]), 0)
                prompt.assert_not_called()
            execute.assert_not_called()
            create.assert_not_called()

    def test_invalid_filters_are_rejected_before_execution(self):
        for args in (["fast", "--domain", "risk"], ["scenario", "--group", "unknown"],
                     ["scenario", "--domain", "risk", "--group", "prompt_injection"]):
            with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                options(args)

    def test_selected_scope_is_in_both_reports(self):
        with tempfile.TemporaryDirectory() as folder:
            out = Path(folder)
            with patch("runner.execute", return_value=dict(name="examples", status="passed")), \
                    redirect_stdout(io.StringIO()):
                self.assertEqual(main(["scenario", "--domain", "risk", "--group", "underwrite",
                                       "--output", folder]), 0)
            result = json.loads((out / "report.json").read_text())
            self.assertEqual((result["domain"], result["groups"]), ("risk", ["underwrite"]))
            self.assertIn("underwrite", (out / "report.md").read_text())
