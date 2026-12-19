"""Negative controls for the host-submission path."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


class SubmissionTests(unittest.TestCase):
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
