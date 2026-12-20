"""Negative controls for the host-submission path."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


class SubmissionTests(unittest.TestCase):
    def test_shared_feature_and_threshold_scope_are_enforced(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "work"
            runner = [sys.executable, HERE / "benchmark.py"]
            subprocess.run([*runner, "--prepare", root], check=True)
            fraud = root / "fraud-edit" / "registry.yaml"
            inline = fraud.read_text().replace("feature.total", "(facts.amount + facts.fee)")
            (root / "fraud-generate" / "registry.yaml").write_text(inline)
            (root / "fraud-repair" / "registry.yaml").write_text(inline)
            fraud.write_text(inline.replace(">= 1000", ">= 1200"))
            # Even a syntactic dependency can be dead.
            risk = (root / "risk-edit" / "registry.yaml").read_text()
            (root / "risk-generate" / "registry.yaml").write_text(risk.replace(
                "feature.remaining < 100",
                '"(facts.limit_cents - facts.balance_cents) < 100 || (false && feature.remaining < 100)"'))
            security = root / "security-edit" / "registry.yaml"
            security.write_text(security.read_text().replace("> 500", "> 400")
                                .replace("  decision:", "  name: Extra change\n  decision:"))
            result = subprocess.run([*runner, "--submissions", root], capture_output=True)
            rows = {r["id"]: r for r in json.loads(result.stdout)["results"]}
            for name in ("fraud-generate", "fraud-edit", "fraud-repair", "risk-generate", "security-edit"):
                self.assertFalse(rows[name]["semantic_pass"], rows[name])
            self.assertIn("shared Feature", rows["fraud-generate"]["error"])
            self.assertIn("shared Feature", rows["fraud-repair"]["error"])
            self.assertIn("shared Feature", rows["risk-generate"]["error"])
            self.assertIn("pipeline.data_export", rows["security-edit"]["unexpected"])

    def test_boundary_miss_and_collateral_are_scored_separately(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "work"
            runner = [sys.executable, HERE / "benchmark.py"]
            subprocess.run([*runner, "--prepare", root], check=True)
            self.assertEqual(len(list(root.iterdir())), 24)
            self.assertFalse(list(root.rglob("expected.json")))
            # Keep an unedited threshold in one task. Apply the requested edit
            # in another and intentionally break the shared file as well.
            task = root / "fraud-edit"
            policy = task / "registry.yaml"
            policy.write_text(policy.read_text().replace(">= 1000", ">= 1200"))
            (task / "shared.yaml").write_text("invalid")
            result = subprocess.run([*runner, "--submissions", root], capture_output=True)
            self.assertEqual(result.returncode, 1)
            report = json.loads(result.stdout)
            self.assertEqual(report["source"], "host")
            rows = {r["id"]: r for r in report["results"]}
            self.assertTrue(rows["fraud-edit"]["semantic_pass"])
            self.assertEqual(rows["fraud-edit"]["unexpected"], ["shared.yaml"])
            self.assertFalse(rows["risk-edit"]["semantic_pass"])
            self.assertEqual(rows["risk-edit"]["unexpected"], [])
            self.assertFalse(rows["risk-generate"]["semantic_pass"])


if __name__ == "__main__":
    unittest.main()
