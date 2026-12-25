"""Integration checks against the same Codel binary used by the simulator."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
from threading import Thread
import unittest

from examples.test.inventory import inventory
from web.server import Server, build, catalog, policy_files, sample_tables, simulate, sources


class SimulatorTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cli = build()
        cls.data = catalog(cls.cli)
        cls.cases = {
            (d["id"], g["pipeline"], c["id"]): c
            for d in cls.data["domains"] for g in d["groups"] for c in g["examples"]
        }

    def evaluate(self, domain, pipeline, case, **changes):
        facts = dict(self.cases[domain, pipeline, case]["request"], **changes)
        payload = dict(domain=domain, pipeline=pipeline, case=case, source=json.dumps(facts))
        return simulate(self.cli, self.data, payload)

    def test_local_inventory(self):
        self.assertEqual(len(self.cases), inventory()[1])
        for domain in self.data["domains"]:
            files = sources(domain["id"])
            for group in domain["groups"]:
                self.assertIn(group["source"], files)
        for key in self.cases:
            with self.subTest(case=key):
                run = self.evaluate(*key)
                self.assertNotIn("error", run)
                self.assertTrue(run["checks"] and all(c["passed"] for c in run["checks"]))
                record = run["record"]
                self.assertTrue(record["profile"]["events"])
                self.assertTrue(record["trace"])
                self.assertIsInstance(record["observations"], list)

    def test_edited_input(self):
        run = self.evaluate("risk", "underwrite", "low-debt-burden", installment=4000)
        self.assertEqual(run["record"]["result"]["Ok"]["outcome"], "DECLINE")
        self.assertIsNone(run["checks"][-1]["passed"])

    def test_policy_preview(self):
        for domain in self.data["domains"]:
            files = policy_files(self.cli, domain["id"])
            self.assertIn("registry.yaml", files)
            self.assertIn("input-schema.yaml", files)
            self.assertIn("schema_version:", files["catalog.yaml"])
            bindings = files["bindings.yaml"]
            self.assertIn("scenario_sqlite", bindings)
            self.assertNotRegex(bindings, r"(?i)(password|headers|username|url|dsn|credentials|token):|\$\{")
        tables = sample_tables()
        self.assertIn("days_late", tables["repayments"][0])
        self.assertTrue(all(len(rows) <= 20 for rows in tables.values()))

    def test_independent_state(self):
        def quota(subject):
            return self.evaluate("agent-governance", "quota", "quota-exhausted", subject=subject)
        original = self.cases["agent-governance", "quota", "quota-exhausted"]["request"]["subject"]
        with ThreadPoolExecutor(2) as executor:
            first, edited = executor.map(quota, [original, "different-task"])
        self.assertEqual([c["outcome"] for c in first["checks"]], ["APPROVE", "APPROVE", "HOLD"])
        self.assertEqual([c["passed"] for c in edited["checks"]], [True, True, None])
        self.assertEqual(edited["record"]["result"]["Ok"]["set"]["reserved"], 1)

    def test_http_boundary(self):
        with Server(0, self.cli, self.data) as server:
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                def send(payload, **headers):
                    conn = HTTPConnection(*server.server_address, timeout=10)
                    try:
                        conn.request("POST", "/api/run", json.dumps(payload),
                                     {"Content-Type": "application/json", **headers})
                        response = conn.getresponse()
                        return response.status, json.load(response)
                    finally:
                        conn.close()

                payload = dict(domain="risk", pipeline="underwrite", case="low-debt-burden", source="{}")
                self.assertEqual(send(payload, Origin="https://example.org")[0], 403)
                self.assertEqual(send(dict(payload, domain="../"))[0], 400)
                self.assertEqual(send(dict(payload, case="missing"))[0], 400)
                self.assertIn("E_INPUT_SCHEMA", send(payload)[1]["error"])
                duplicate = '{"income":10000,"income":1}'
                self.assertIn("error", send(dict(payload, source=duplicate))[1])
            finally:
                server.shutdown()
                thread.join()
