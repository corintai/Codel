"""Negative controls for the static matrix and its separate execution report."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import matrix


class MatrixTests(unittest.TestCase):
    def setUp(self):
        self.data = json.loads(Path(matrix.__file__).with_name("matrix.json").read_text())
        self.version = self.data["version"]
        self.index = (matrix.ROOT / "spec" / self.version / "rules.md").read_text()

    def test_matrix_tracks_each_indexed_rule_once(self):
        rows = matrix.mapping(self.data, self.index)
        self.assertEqual(matrix.render(rows, self.index, self.version), matrix.OUTPUT.read_text())
        duplicate = next(line for line in self.index.splitlines() if "R001" in line)
        with self.assertRaisesRegex(ValueError, "duplicate rule"):
            matrix.rules(self.index + "\n" + duplicate)
        with self.assertRaisesRegex(ValueError, "unmapped rules"):
            matrix.mapping(self.data, self.index + "\n" + duplicate.replace("R001", "R999"))

    def test_hash_covers_nested_examples_and_excludes_siblings(self):
        with TemporaryDirectory() as temp, patch.object(matrix, "ROOT", Path(temp).resolve()):
            topic = Path(temp) / "doc.md"

            def digest(value, sibling):
                topic.write_text(f"## Entry\n### Example\n~~~yaml\n# Note\nid: {value}\n~~~\n## Other\n{sibling}\n")
                return matrix.section("doc.md#entry")[1]

            self.assertNotEqual(digest("a", "x"), digest("b", "x"))
            self.assertEqual(digest("a", "x"), digest("a", "y"))
            with self.assertRaisesRegex(ValueError, "unknown heading"):
                matrix.section("doc.md#note")

    def test_helpers_and_missing_test_names_are_not_coverage(self):
        for name in ("suite", "removed_test"):
            with self.assertRaisesRegex(ValueError, "expected one"):
                matrix.rust_test(["Test", "tests/matrix.rs", "matrix::" + name])

    def test_static_mapping_deduplicates_references_and_exposes_gaps(self):
        self.data["topics"]["R004"]["negative"] = None
        rows = matrix.mapping(self.data, self.index)
        report = matrix.report(rows)
        self.assertEqual(report["unmapped"], ["R004 negative"])
        names = {case["test"] for row in rows for case in row["cases"].values() if case}
        self.assertEqual(report["counts"], {"mapped": len(names)})
        self.assertIn("Unmapped", matrix.render(rows, self.index, self.version))

    def test_only_one_unambiguous_pass_proves_execution(self):
        rows = [dict(topic="rule", cases={"positive": {"test": "cases::read"}})]
        good = "test cases::read ... ok\n"
        for log, expected in [
            (good, "ok"), (good * 2, "ambiguous"),
            ("test cases::read ... FAILED\n", "FAILED"),
            ("test cases::read ... ignored, requires db\n", "ignored"),
            ("test other::read ... ok\n", "not_run"), ("", "not_run"),
        ]:
            report = matrix.report(rows, log)
            self.assertEqual(report["counts"], {expected: 1})
            self.assertEqual(bool(report["issues"]), expected != "ok")

    def test_reused_test_and_missing_diagnostic_fail_closed(self):
        row = self.data["topics"]["R002"]
        row["positive"] = row["negative"]
        with self.assertRaisesRegex(ValueError, "reuses"):
            matrix.mapping(self.data, self.index)
        with self.assertRaisesRegex(ValueError, "diagnostic"):
            matrix.mapping(self.data, self.index.replace("E_INVALID_VERSION", "E_OTHER"))

    def test_ignored_or_weakened_test_is_not_equivalent(self):
        case = self.data["topics"]["R001"]["negative"]
        path = matrix.ROOT / case[1]
        body = path.read_text()
        changed = body.replace(f"fn {case[2]}()", f"#[ignore]\nfn {case[2]}()")
        with patch.object(Path, "read_text", return_value=changed), self.assertRaisesRegex(ValueError, "ignored"):
            matrix.rust_test(case)
        original = matrix.rust_test(case)
        with patch.object(Path, "read_text", return_value=body.replace("E_INVALID_VERSION", "E_OTHER")):
            self.assertNotEqual(matrix.rust_test(case)["test_sha256"], original["test_sha256"])

    def test_matching_name_from_another_cargo_target_is_not_evidence(self):
        item = matrix.rust_test(self.data["topics"]["R001"]["negative"])
        rows = [dict(topic="rule", cases={"negative": item})]
        def observed(target):
            source = matrix.ROOT / f"packages/codel-compiler/tests/{target}.rs"
            obj = dict(reason="compiler-artifact", executable="/tmp/test-binary", profile=dict(test=True),
                       manifest_path=str(source.parents[1] / "Cargo.toml"),
                       target=dict(src_path=str(source), name=target))
            log = json.dumps(obj, separators=(",", ":")) + "\n Running tests/test.rs (/tmp/test-binary)\n"
            return matrix.report(rows, log + f"test {item['test']} ... ok\n")["counts"]
        self.assertEqual(observed("releases"), {"ok": 1})
        self.assertEqual(observed("contracts"), {"not_run": 1})
