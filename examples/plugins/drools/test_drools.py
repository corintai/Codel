"""Round-trip the example without a JVM, external system or CLI installation."""
import json
from pathlib import Path
import tempfile
import unittest

import drools


class RoundTrip(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.source = self.work / "original"
        self.candidate = self.work / "candidate"
        self.package = self.work / "exported"
        self.drl = Path(__file__).with_name("purchase.drl").read_bytes()

    def prepare(self, source):
        scope = self.work / "scope"
        scope.write_bytes(source)
        self.source.mkdir()
        result = drools.import_policy({"inputs": {"scope": scope}, "output": self.source})
        self.assertEqual(json.loads((self.source / result["policies"]).read_text()),
                         [{"id": "purchase", "read_only": False}])
        self.source = self.source / "purchase"
        self.candidate.mkdir()
        for name, data in json.loads((self.source / "resources.json").read_text()).items():
            (self.candidate / name).write_text(data)
        return self.candidate / "registry.yaml"

    def export(self):
        self.package.mkdir(exist_ok=True)
        drools.export_policy({"inputs": {"source": self.source, "codel": self.candidate},
                              "output": self.package})
        return (self.package / "native/purchase.drl").read_bytes()

    def test_unedited_is_byte_identical(self):
        self.prepare(self.drl)
        self.assertEqual(self.export(), self.drl)
        self.assertEqual(json.loads((self.package / "changes.json").read_text()), [])

    def test_both_guards_and_outcomes_in_reversed_rules(self):
        header, high, low = self.drl.split(b'rule "')
        original = (header + b'rule "' + low + b'rule "' + high).replace(b"\n", b"\r\n")
        registry = self.prepare(original)
        registry.write_text(registry.read_text().replace("100", "9")
                            .replace("REVIEW", "DECLINE").replace("APPROVE", "REVIEW"))
        expected = original.replace(b"100", b"9").replace(b"REVIEW", b"DECLINE").replace(b"APPROVE", b"REVIEW")
        self.assertEqual(self.export(), expected)
        self.assertEqual((self.source / "snapshot/purchase.drl").read_bytes(), original)
        self.assertEqual(len(json.loads((self.package / "changes.json").read_text())), 4)

    def test_unsupported_changes_never_produce_drl(self):
        registry = self.prepare(self.drl)
        policy = registry.read_text()
        for before, after in [(">=", ">"), ("100", "-1"), ("100", "2147483648"),
                              ("REVIEW", "OTHER"), ("Purchase decision", "Different")]:
            with self.subTest(edit=after):
                registry.write_text(policy.replace(before, after))
                with self.assertRaises(ValueError):
                    self.export()
                self.assertEqual(list(self.package.iterdir()), [])
        registry.write_text(policy)
        (self.candidate / "input-schema.yaml").write_text("name: other\n")
        with self.assertRaises(ValueError):
            self.export()

    def test_rejects_ambiguous_sources(self):
        for before, after in [("< 100", "< 90"), ("< 100", "< 110"),
                              ("then", "then update($p);"), ("100", "2147483648")]:
            with self.subTest(edit=after), self.assertRaises(ValueError):
                drools.translate(self.drl.decode().replace(before, after))


if __name__ == "__main__":
    unittest.main()
