"""Guard against changes which leave the outcome intact but break the example."""
from copy import deepcopy
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from examples.quickstart.main import setup
from examples.quickstart.menu import comparison_text
from examples.test import scenario_databases as db, scenario_report
from examples.test.contracts import matches, verify
from examples.test.inventory import DOMAINS, ROOT, START, coverage_table, groups, inventory
from examples.test.run import select_groups


class ScenarioContracts(unittest.TestCase):
    def setUp(self):
        self.suites = {domain: groups(domain) for domain in DOMAINS}

    def test_inventory_and_documented_counts(self):
        self.assertEqual(inventory(), (33, 80, 38))
        self.assertEqual(inventory(external=True), (44, 118, 0))
        self.assertIn(coverage_table(), (ROOT.parent / "docs/runbooks/testing.md").read_text())
        for domain, rows in self.suites.items():
            self.assertFalse(db.required(select_groups(rows, [START[domain]])))
            for g in rows:
                with self.subTest(pipeline=g["pipeline"]):
                    self.assertTrue(g["hint"] and g["hint_en"])
                    self.assertEqual(bool(comparison_text(domain, g)), len(g["examples"]) == 1)
                    self.assertEqual(bool(g.get("fixtures", {}).get("neo4j")), db.NEO4J in db.required([g]))

    def test_renamed_scenarios_keep_cli_selectors(self):
        for suite in self.suites.values():
            for group in suite:
                for title in (group["title"], group["title_en"], group.get("legacy_title", group["title"])):
                    self.assertEqual(select_groups(suite, [title]), [group])
        group, = select_groups(self.suites["risk"], ["Credit bureau lookup on MySQL"], "Frequent inquiries")
        self.assertEqual(group["examples"][-1]["id"], "frequent-inquiries")

    def test_actions_and_reasons_are_exact(self):
        actions = reasons = 0
        for rows in self.suites.values():
            for g in rows:
                for case in g["examples"]:
                    expected = case["expected"]
                    result = deepcopy(expected)
                    self.assertTrue(matches(result, expected))
                    result["actions"].append({"action": "UNEXPECTED"})
                    self.assertFalse(matches(result, expected))
                    if expected["actions"]:
                        actions += 1
                        self.assertFalse(matches(dict(expected, actions=[]), expected))
                    if expected.get("reasons"):
                        reasons += 1
                        self.assertFalse(matches(dict(expected, reasons=[]), expected))
                        self.assertFalse(matches(dict(expected, reasons=[{"code": expected["reasons"][0]["code"]}]), expected))
                    extra = deepcopy(expected)
                    extra.setdefault("set", {})["unexpected"] = 1
                    self.assertFalse(matches(extra, expected))
                    for key in expected.get("set", {}):
                        result = deepcopy(expected)
                        del result["set"][key]
                        self.assertFalse(matches(result, expected))
        self.assertEqual((actions, reasons), (93, 43))
        self.assertFalse(matches({"outcome": "PASS", "actions": [{"action": "EXTRA"}]}, {"outcome": "PASS"}))

    def test_action_order_parameters_and_model_inputs(self):
        case = self.suites["agent-governance"][0]["examples"][1]
        result = deepcopy(case["expected"])
        result["actions"].reverse()
        self.assertFalse(matches(result, case["expected"]))
        result["actions"].reverse()
        result["actions"][0]["params"]["queue"] = "other"
        self.assertFalse(matches(result, case["expected"]))
        model = case["models"][0]
        record = {"result": {"Ok": case["expected"]}, "observations": [
            {"call": {"kind": "model", "id": model["id"], "args": {"text": "wrong"}},
             "response": {"Ok": model["output"]}}]}
        with self.assertRaisesRegex(ValueError, "model calls"):
            verify(record, case)

    def test_wrong_state_target_value_and_unexpected_write(self):
        cases = select_groups(self.suites["agent-governance"], ["quota"])[0]["examples"]
        write = deepcopy(cases[0]["writes"][0])
        record = {"result": {"Ok": cases[0]["expected"]}, "observations": [
            {"call": {"kind": "commit", "args": [write]}, "response": {"Ok": {"committed": True}}}]}
        verify(record, cases[0])
        for field, value in (("key", "other"), ("value", 0), ("value", True)):
            write.update(cases[0]["writes"][0])
            write[field] = value
            with self.assertRaisesRegex(ValueError, "State writes"):
                verify(record, cases[0])
        record["result"]["Ok"] = cases[-1]["expected"]
        with self.assertRaisesRegex(ValueError, "State writes"):
            verify(record, cases[-1])

    def test_no_database_probe_in_local_batch(self):
        args = SimpleNamespace(all=True, docker=False, configured=False, group=None)
        with patch("examples.quickstart.main.check_tools") as probe:
            self.assertEqual(setup(self.suites, args), (False, None))
            probe.assert_not_called()
        args.group = "download"
        with patch("shutil.which", return_value=None), self.assertRaisesRegex(RuntimeError, "docker"):
            setup({"security": select_groups(self.suites["security"], [args.group])}, args)

    def test_graph_only_does_not_prompt_for_credentials_or_require_postgres_tls(self):
        with patch.dict("os.environ", {"PGSSLMODE": "verify-full"}), patch("shutil.which", return_value="docker"):
            db.check_tools([db.NEO4J], True)
            self.assertEqual(db.configuration([db.NEO4J], False), {})

    def test_case_ids_survive_display_changes_and_keep_state_prefixes(self):
        for suite in self.suites.values():
            for group in suite:
                pipeline = [group["pipeline"]]
                for n, case in enumerate(group["examples"], 1):
                    for selector in (case["name"], case["name_en"], case["id"]):
                        selected = select_groups(suite, pipeline, selector)[0]
                        self.assertEqual(selected["examples"], group["examples"][:n])
                renamed = deepcopy(group)
                for case in renamed["examples"]:
                    case.update(name="Renamed", name_en="Renamed")
                selected = select_groups([renamed], pipeline, group["examples"][0]["id"])
                self.assertEqual(selected[0]["examples"], renamed["examples"][:1])
                if len(renamed["examples"]) > 1:
                    with self.assertRaisesRegex(ValueError, "ambiguous case"):
                        select_groups([renamed], pipeline, "Renamed")

    def test_case_ids_cannot_shadow_other_names_in_the_same_pipeline(self):
        for field in ("name", "name_en"):
            for owner, other in ((0, 1), (1, 0)):
                suite = deepcopy(self.suites["risk"])
                cases = suite[0]["examples"]
                key = cases[owner]["id"]
                cases[other][field] = key
                with self.subTest(field=field, owner=owner), \
                        patch("examples.test.inventory.read", return_value={"groups": suite}), \
                        self.assertRaisesRegex(ValueError, "another case ID"):
                    groups("risk")
                cases[other][field] = cases[other]["id"]
                suite[1]["examples"][0][field] = key
                with patch("examples.test.inventory.read", return_value={"groups": suite}):
                    self.assertEqual(groups("risk"), suite)

    def test_invalid_or_duplicate_case_ids_rejected_at_load(self):
        suite = self.suites["risk"]
        first, second = suite[0]["examples"][:2]
        for key in (None, "", "two words", "Bad", 42, first["id"]):
            second["id"] = key
            with patch("examples.test.inventory.read", return_value={"groups": suite}), \
                    self.assertRaisesRegex(ValueError, "case ID"):
                groups("risk")

    def test_renewal_selectors_and_state_prefix(self):
        for name, key, n, outcome in (("Missing payroll records", "missing-payroll", 6, "HOLD"),
                                      ("Missing authorization to check guarantor", "missing-guarantor-consent", 5, "DECLINE")):
            for selector in (name, key):
                steps = select_groups(self.suites["risk"], ["renewal"], selector)[0]["examples"]
                self.assertEqual(len(steps), n)
                self.assertEqual(steps[-1]["expected"]["outcome"], outcome)

    def test_skip_is_not_execution_and_nested_rows_do_not_cover_parent(self):
        row = dict(cases=[], declared=["check", "proof"], decision_count=2)
        case = dict(id="low-risk", name_en="Low risk", expected={"outcome": "APPROVE"})
        trace = [dict(path=["p"], event="step", data="check"), dict(path=["p"], event="skipped", data="proof"),
                 dict(path=["p", "child"], event="row", data=0), dict(path=["p"], event="row", data=1)]
        scenario_report.record_case(row, "p", case, {"trace": trace, "result": {"Ok": case["expected"]}})
        scenario_report.finish(row)
        self.assertEqual(row["cases"][0]["id"], "low-risk")
        self.assertEqual(row["cases"][0]["name"], "Low risk")
        self.assertEqual(row["executed"], ["check"])
        self.assertEqual(row["unreached"], ["proof"])
        self.assertEqual(row["skipped"], ["proof"])
        self.assertEqual(row["unreached_decisions"], [0])

    def test_additional_state_probe_covers_a_step_without_adding_a_story(self):
        row = dict(cases=[], declared=["clear_flags"], decision_count=2)
        trace = [dict(path=["p"], event="step", data="clear_flags"), dict(path=["p"], event="row", data=1)]
        record = {"trace": trace, "result": {"Ok": {"outcome": "APPROVE"}}}
        row["state_probes"] = [scenario_report.observation("p", record, ["outcome", "writes"])]
        scenario_report.finish(row)
        self.assertFalse(row["cases"])
        self.assertEqual(row["executed"], ["clear_flags"])
        self.assertEqual(row["unreached_decisions"], [0])
