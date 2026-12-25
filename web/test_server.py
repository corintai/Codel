"""Integration checks against the same Codel binary used by the simulator."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
import os
from threading import Thread
import unittest
from unittest.mock import patch

from examples.test.inventory import inventory
from web.docker_run import engine
from web.server import Server, build, catalog, policy_files, sample_tables, select, simulate, sources


class SimulatorTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cli = build()
        cls.data = catalog(cls.cli)
        cls.cases = {
            (d["id"], g["pipeline"], c["id"]): c
            for d in cls.data["domains"] for g in d["groups"] if not g["containers"] for c in g["examples"]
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

    def test_modes(self):
        count = 0
        for d in self.data["domains"]:
            for g in d["groups"]:
                for case in g["examples"]:
                    count += 1
                    payload = dict(domain=d["id"], pipeline=g["pipeline"], case=case["id"], source="{}")
                    self.assertEqual(select(self.data, dict(payload, mode="docker"))[2][-1], case)
                    if g["containers"]:
                        with self.assertRaises(ValueError):
                            select(self.data, payload)
        self.assertEqual(count, inventory(external=True)[1])
        with self.assertRaises(ValueError):
            select(self.data, dict(payload, mode="remote"))

    def test_colima_autostart(self):
        with patch("web.docker_run.sys.platform", "darwin"), patch("web.docker_run.shutil.which"), \
                patch("web.docker_run.subprocess.run") as run, \
                patch.dict(os.environ, {"DOCKER_CONTEXT": "other", "COLIMA_HOME": "/test/colima"}):
            run.return_value.returncode = 1
            engine()
            self.assertEqual([entry.args[0] for entry in run.call_args_list],
                             [["colima", "status"], ["colima", "start", "--activate=false"], ["docker", "info"]])
            self.assertNotIn("DOCKER_CONTEXT", os.environ)
            self.assertEqual(os.environ["DOCKER_HOST"], "unix:///test/colima/default/docker.sock")
            run.reset_mock()
            run.return_value.returncode = 0
            engine()
            self.assertEqual([entry.args[0] for entry in run.call_args_list],
                             [["colima", "status"], ["docker", "info"]])

    def docker_job(self, domain, pipeline, case, source):
        with Server(0, self.cli, self.data) as server:
            worker = Thread(target=server.handle_request)
            worker.start()
            conn = HTTPConnection(*server.server_address, timeout=600)
            try:
                payload = dict(mode="docker", domain=domain, pipeline=pipeline, case=case, source=source)
                conn.request("POST", "/api/run", json.dumps(payload), {"Content-Type": "application/json"})
                response = conn.getresponse()
                self.assertEqual(response.status, 200)
                self.assertEqual(response.headers.get_content_type(), "application/x-ndjson")
                events = [json.loads(line) for line in response]
                return events[:-1], events[-1]["result"]
            finally:
                conn.close()
                worker.join()

    def test_no_container_for_unmatched_route(self):
        key = ("fraud", "transfer_verification", "approve-verified-transfer")
        events, result = self.docker_job(*key, json.dumps(self.cases[key]["request"]))
        self.assertEqual(events, [{"phase": "evaluating"}])
        self.assertEqual(result["deliveries"], [])
        self.assertTrue(result["checks"][-1]["passed"])

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_inventory(self):
        for domain in self.data["domains"]:
            for group in domain["groups"]:
                for case in group["examples"]:
                    with self.subTest(case=case["id"]):
                        events, result = self.docker_job(domain["id"], group["pipeline"], case["id"],
                                                         json.dumps(case["request"]))
                        self.assertIn("record", result)
                        self.assertTrue(all(c["passed"] for c in result["checks"]))
                        services = list(group["containers"])
                        if group["kafka"] and case["expected"].get("actions"):
                            services.append("kafka")
                            self.assertTrue(result["deliveries"])
                        self.assertEqual([e["service"] for e in events if e.get("state") == "ready"], services)
                        for name in services:
                            self.assertEqual([e["state"] for e in events if e.get("service") == name],
                                             ["starting", "ready", "cleaning", "removed"])

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_lookup_and_aggregate(self):
        for driver, pipeline, binding, field, value in [
            ("redis", "device_score", "device_scores", "risk_score", 80),
            ("clickhouse", "refund_velocity", "refund_requests", "requests_1h", 3),
        ]:
            with self.subTest(driver=driver):
                group = next(g for d in self.data["domains"] if d["id"] == "fraud"
                             for g in d["groups"] if g["pipeline"] == pipeline)
                first, second = group["examples"][:2]
                events, result = self.docker_job("fraud", pipeline, first["id"], json.dumps(second["request"]))
                self.assertEqual([e["service"] for e in events if e.get("state") == "ready"], [driver])
                self.assertEqual(events[-1]["state"], "removed")
                self.assertIsNone(result["checks"][-1]["passed"])
                record = result["record"]
                self.assertIn(binding, [obs["call"].get("binding") for obs in record["observations"]])
                self.assertEqual(record["result"]["Ok"]["set"][field], value)

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_failure_and_edited_delivery(self):
        events, result = self.docker_job("fraud", "card_velocity", "occasional-failure", "{}")
        self.assertIn("error", result)
        self.assertEqual((events[-1]["service"], events[-1]["state"]), ("postgres", "removed"))
        key = ("fraud", "transfer_verification", "approve-verified-transfer")
        facts = dict(self.cases[key]["request"], transfer_id="other")
        events, result = self.docker_job(*key, json.dumps(facts))
        self.assertEqual(result["deliveries"][0]["topic"], "risk.verify")
        self.assertEqual(result["deliveries"][0]["message"]["params"]["transfer_id"], "other")
        self.assertEqual((events[-1]["service"], events[-1]["state"]), ("kafka", "removed"))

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
