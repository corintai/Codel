"""Integration checks against the same Codel binary used by the simulator."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
from io import BytesIO, StringIO
from contextlib import redirect_stdout
from pathlib import Path
import signal
import json
import os
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Thread
import time
from uuid import uuid4
from zipfile import ZipFile
import unittest
from unittest.mock import MagicMock, patch

from examples.test.inventory import inventory
from scripts import start
from web import docker_run, fixtures, server as playground
from web.docker_run import Runtime, engine
from web.sessions import Sessions, Worker, local_socket
from web.server import Server, build, catalog, policy_files, sample_tables, select, simulate, sources


class LauncherTests(unittest.TestCase):
    def test_compatible_cli_needs_no_cargo(self):
        with patch("scripts.start.shutil.which", return_value="/bin/codel") as which, \
                patch("scripts.start.compatible_cli", return_value=True), patch("scripts.start.build") as build_cli:
            self.assertEqual(start.select_cli(None), Path("/bin/codel"))
            which.assert_called_once_with("codel")
            build_cli.assert_not_called()

    def test_build_only_when_auto_detection_fails(self):
        for installed in (None, "/bin/old-codel"):
            with self.subTest(installed=installed), patch("scripts.start.shutil.which", side_effect=[installed, "/bin/cargo"]), \
                    patch("scripts.start.compatible_cli", return_value=False), patch("scripts.start.build") as build_cli:
                self.assertEqual(start.select_cli(None), build_cli.return_value)
                build_cli.assert_called_once_with()

    def test_incompatible_explicit_cli_is_not_replaced(self):
        with patch("scripts.start.compatible_cli", return_value=False), patch("scripts.start.build") as build_cli:
            with self.assertRaisesRegex(ValueError, "incompatible"):
                start.select_cli(os.path.realpath("/bin/sh"))
            build_cli.assert_not_called()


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

    def test_synthetic_changes_are_validated_and_isolated(self):
        key = ("risk", "underwrite", "low-debt-burden")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2],
                       source=json.dumps(self.cases[key]["request"]))
        field = "sqlite.profiles.credit_points.gold"
        for invalid in (None, [], {"x": 1}, {field: -1}, {field: 1001}, {field: True}, {field: "1"}):
            with self.assertRaises(ValueError):
                simulate(self.cli, self.data, dict(payload, fixtures=invalid))
        result = simulate(self.cli, self.data, dict(payload, fixtures={field: 650}))
        self.assertIsNone(result["checks"][-1]["passed"])
        self.assertEqual(result["checks"][-1]["outcome"], "REVIEW")
        self.assertEqual(result["usedFixtures"], [field])
        for other in ({}, {"redis.device_risk.DEV-92B7F1": 90}, {"sqlite.profiles.credit_points.silver": 550}):
            untouched = simulate(self.cli, self.data, dict(payload, fixtures=other))
            self.assertTrue(untouched["checks"][-1]["passed"])
            self.assertEqual(untouched["usedFixtures"], [])

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_session(self):
        with Server(0, self.cli, self.data) as server:
            thread = Thread(target=server.serve_forever)
            thread.start()
            session = str(uuid4())

            def post(path="run", **fields):
                conn = HTTPConnection(*server.server_address, timeout=300)
                try:
                    conn.request("POST", "/api/" + path, json.dumps({"session": session, **fields}),
                                 {"Content-Type": "application/json"})
                    response = conn.getresponse()
                    self.assertEqual(response.status, 200)
                    return [json.loads(line) for line in response]
                finally:
                    conn.close()

            try:
                group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == "device_score")
                example = group["examples"][0]
                args = dict(mode="docker", domain="fraud", pipeline="device_score", case=example["id"],
                            source=json.dumps(example["request"]), fixtures={"redis.device_risk.DEV-92B7F1": 89})
                first = post(**args)
                self.assertEqual(first[-1]["result"]["record"]["result"]["Ok"]["set"]["risk_score"], 89)
                self.assertEqual(first[-1]["result"]["usedFixtures"], ["redis.device_risk.DEV-92B7F1"])
                other = post("session", session=str(uuid4()), action="status")
                self.assertEqual(other[0]["services"], [])
                again = post(**args, preview=True)
                self.assertTrue(again[0]["reused"])
                self.assertEqual(again[0]["host"], first[1]["host"])
                # Stop only the immutable ID issued by this isolated test session.
                subprocess.run(["docker", "stop", "--time", "1", again[0]["container"]],
                               env={**{k: v for k, v in os.environ.items() if k != "DOCKER_CONTEXT"},
                                    "DOCKER_HOST": local_socket()}, capture_output=True, timeout=20, check=True)
                recovered = post(**args)
                self.assertTrue(any(e.get("state") == "retrying" for e in recovered))
                self.assertEqual(recovered[-1]["result"]["record"]["result"]["Ok"]["set"]["risk_score"], 89)
                self.assertTrue(post(**dict(args, fixtures={}))[-1]["result"]["checks"][-1]["passed"])

                key = ("fraud", "transfer_verification", "approve-verified-transfer")
                facts = dict(self.cases[key]["request"], transfer_id="other")
                message = dict(mode="docker", domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(facts))
                preview = post(**message, preview=True)
                self.assertNotIn("deliveries", preview[-1]["result"])
                self.assertFalse(any(e.get("service") == "kafka" for e in preview))
                sent = post(**message)
                resent = post(**message)
                self.assertTrue(any(e.get("service") == "kafka" and e.get("reused") for e in resent))
                self.assertNotEqual(sent[-1]["result"]["deliveries"], resent[-1]["result"]["deliveries"])
                self.assertEqual(len(post("session", action="status")[0]["services"]), 2)
                process = server.sessions.workers[session].process
                self.assertEqual(post("session", action="end")[0]["services"], [])
                self.assertEqual(process.poll(), 0)

                server.sessions.ttl = 1
                post(**args)
                process = server.sessions.workers[session].process
                deadline = time.monotonic() + 15
                while process.poll() is None and time.monotonic() < deadline:
                    post("session", action="status")
                    time.sleep(0.25)
                self.assertEqual(process.poll(), 0)
                self.assertEqual(post("session", action="status")[0]["services"], [])
            finally:
                server.shutdown()
                thread.join()

    def test_export_identifies_the_executed_pipeline_after_an_edit(self):
        key = ("fraud", "payment", "review-payment")
        result = self.evaluate(*key, type="refund")
        group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == key[1])
        source = json.dumps(result["record"]["facts"])
        blob = playground.project.archive(self.cli, self.data, key[0], group, self.cases[key], source,
                                          result["recordJson"], sources(key[0]))
        with ZipFile(BytesIO(blob)) as zipfile:
            meta = json.loads(zipfile.read("scenario.json"))
            self.assertEqual(meta["case"], key[2])
            self.assertEqual(meta["pipeline"], "unhandled_event")
            self.assertEqual(meta["file"], "policy/pipelines/unhandled.yaml")

    def test_document_grant_matches_the_project_and_document(self):
        key = ("security", "resource_access", "approve-document-access")
        for change in (dict(document="report_3"), dict(subject_project="t2", resource_project="t2")):
            with self.subTest(change=change):
                result = self.evaluate(*key, **change)["record"]["result"]["Ok"]
                self.assertEqual(result["outcome"], "DECLINE")
                self.assertEqual(result["actions"], [{"action": "BLOCK_READ"}])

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
                response = json.loads(run["responseJson"])
                self.assertEqual(set(response), {"execution_id", "decision", "trace"})
                self.assertRegex(response["execution_id"], r"^ex_[a-zA-Z0-9]{6}_[a-zA-Z0-9]{11}$")
                self.assertNotIn("execution_id", record)
                public = dict(record["result"]["Ok"])
                reasons = [r for r in public.pop("reasons", []) if r["visibility"] == "PUBLIC"]
                if reasons:
                    public["reasons"] = reasons
                self.assertEqual(response["decision"], public)
                trace = response["trace"]
                self.assertEqual(trace["revision"], record["revision"])
                self.assertEqual(trace["as_of"], record["as_of"])
                self.assertEqual(trace["pipeline"]["id"], key[1])
                self.assertIn("rules", trace["summary"])
                self.assertFalse(trace["truncated"])
                for call in trace.get("services", []):
                    self.assertLessEqual(set(call), {"id", "operation", "status", "error", "duration_us"})
                self.assertEqual(json.loads(run["recordJson"]), record)
                profile = record["profile"]
                self.assertTrue(profile["events"])
                self.assertFalse(profile["truncated"])
                self.assertEqual(profile["pipeline"]["id"], key[1])
                self.assertEqual(profile["pipeline"]["decision"]["outcome"], record["result"]["Ok"]["outcome"])
                self.assertTrue(record["trace"])
                self.assertIsInstance(record["observations"], list)

    def test_response_projects_bound_model_predictions(self):
        run = self.evaluate("agent-governance", "agent_tool", "routine-summary")
        trace = json.loads(run["responseJson"])["trace"]
        self.assertEqual(trace["models"][0]["prediction"], {"risk": 0.08})
        self.assertGreaterEqual(trace["models"][0]["duration_us"], 0)
        self.assertGreaterEqual(trace["services"][0].pop("duration_us"), 0)
        self.assertEqual(trace["services"][0], {"id": "tool_authorization", "operation": "grant", "status": 200})

    def test_decision_attempts_keep_source_rows_and_short_circuit(self):
        run = self.evaluate("risk", "underwrite", "above-40-percent")
        record = run["record"]
        trace = json.loads(run["responseJson"])["trace"]
        self.assertEqual(trace["features"]["debt_percent"], {"type": "expression", "value": 40.01})
        self.assertEqual(trace["features"]["monthly_total"]["value"], 4001)
        self.assertEqual(trace["actions"], [{"action": "VERIFY_INCOME"}])
        self.assertNotIn("events", trace["pipeline"]["decision"])
        self.assertNotIn("skips", trace["pipeline"]["decision"]["conditions"][-1])
        profile = record["profile"]
        decision = profile["pipeline"]["decision"]
        self.assertEqual(decision["row"], 3)
        guards = decision["conditions"]
        self.assertEqual([(c["row"], c["result"]) for c in guards],
                         [(0, False), (1, False), (2, False), (3, True)])
        matched = guards[-1]
        self.assertEqual(matched["operator"], "any")
        comparison, = matched["conditions"]
        self.assertEqual((comparison["left"], comparison["operator"], comparison["right"]), (400100, ">", 400000))
        skip, = matched["skips"]
        self.assertEqual(profile["events"][skip]["condition"], "feature.credit_points < 700")
        self.assertEqual(profile["events"][skip]["reason"], "short_circuit")
        self.assertEqual(record["result"]["Ok"]["set"]["debt_pct"], 40.01)
        self.assertEqual(record["result"]["Ok"]["actions"][0]["action"], "VERIFY_INCOME")

    def test_frozen_loan_and_isolated_draft(self):
        key = ("risk", "underwrite", "above-40-percent")
        sample = self.cases[key]
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(sample["request"]))
        base = simulate(self.cli, self.data, payload)
        for installment, outcome in [(2000, "APPROVE"), (2001, "REVIEW"), (4000, "DECLINE")]:
            req = dict(payload, baseline=base["recordJson"], source=json.dumps(dict(sample["request"], installment=installment)))
            item = playground.frozen_preview(self.cli, self.data, req)["record"]
            self.assertEqual(item["as_of"], base["record"]["as_of"])
            self.assertEqual(item["profile"]["pipeline"]["decision"]["outcome"], outcome)
        file = "pipelines/underwrite.yaml"
        original = sources("risk")[file]
        draft = {file: original.replace("facts.income * 40", "facts.income * 45")}
        changed = simulate(self.cli, self.data, dict(payload, draft=draft, preview=True, verify=True))
        self.assertEqual(changed["checks"][-1], {"id": key[2], "passed": False, "outcome": "APPROVE"})
        self.assertEqual(sources("risk")[file], original)
        for invalid in ("../registry.yaml", "bindings.yaml", "catalog.yaml", "pipelines/missing.yaml"):
            with self.assertRaises(ValueError):
                simulate(self.cli, self.data, dict(payload, draft={invalid: original}))

    def test_provider_failure_has_trace_without_a_successful_decision(self):
        key = ("fraud", "transfer_verification", "approve-verified-transfer")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]),
                       fixtures={"http.fault.mode": 3})
        result = simulate(self.cli, self.data, payload)
        self.assertNotIn("record", result)
        self.assertIn("E_PROVIDER", result["error"])
        self.assertTrue(result["partial"]["observations"])
        self.assertEqual(result["partial"]["profile"]["pipeline"]["status"], "FAILED")

    def test_outbound_classifier_fault_exercises_the_actual_model(self):
        key = ("agent-governance", "agent_tool", "routine-summary")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]),
                       fixtures={"http.fault.mode": 3})
        result = simulate(self.cli, self.data, payload)
        self.assertIn("E_PROVIDER", result["error"])
        self.assertEqual(result["partial"]["observations"][-1]["call"]["id"], "disclosure_risk")

    def test_http_delivery_preserves_one_decision_even_on_failure(self):
        key = ("fraud", "beneficiary_transfer", "beneficiary-verification-offline")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]))
        domain, group, steps = select(self.data, payload)
        local = simulate(self.cli, self.data, payload)
        self.assertTrue(local["plan"])
        self.assertNotIn("requestId", local)
        self.assertNotIn("receipts", local)
        for values in ({}, {"http.fault.mode": 4}):
            runtime = Runtime()
            runtime.values = values
            with patch("web.docker_run.emit"):
                result = playground.evaluate(self.cli, domain, group, steps, payload["source"], runtime, values)
            runtime.close()
            self.assertEqual(result["record"]["result"]["Ok"]["outcome"], "HOLD")
            self.assertTrue(result["record"]["trace"])
            receipt, = result["receipts"]
            http = result["http"][receipt["delivery_id"]]
            execution_id = json.loads(result["responseJson"])["execution_id"]
            self.assertRegex(execution_id, r"^ex_")
            self.assertEqual(http["request"]["execution_id"], execution_id)
            self.assertNotIn("request_id", http["request"])
            self.assertEqual(http["status"], 503 if values else 202)
            self.assertEqual(result.get("problem"), "dispatching" if values else None)
            self.assertNotIn("requestId", result)
            self.assertRegex(receipt["delivery_id"], r"^dl_")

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

    def test_end_waits_for_active_worker_cleanup(self):
        sessions = Sessions(self.cli)
        key = str(uuid4())
        started = Event()
        try:
            def active():
                with sessions.acquire(key) as job:
                    started.set()
                    self.assertTrue(job.cancel.wait(5))

            with patch("web.sessions.Worker") as worker, ThreadPoolExecutor(2) as executor:
                job = worker.return_value
                job.cancel, job.closed = Event(), Event()
                job.process.returncode = 0
                closing, release = Event(), Event()
                job.close.side_effect = lambda: (closing.set(), release.wait(5))
                run = executor.submit(active)
                self.assertTrue(started.wait(5))
                ending = executor.submit(sessions.end, key)
                self.assertTrue(closing.wait(5))
                self.assertFalse(ending.done())
                release.set()
                ending.result(timeout=5)
                run.result(timeout=5)
                job.close.assert_called_once()
                self.assertNotIn(key, sessions.workers)
        finally:
            sessions.stop()

    def test_cleanup_error_still_finishes_stream(self):
        line = json.dumps(["risk", {}, [], "{}", {}, False, True])
        output = StringIO()
        with patch("web.docker_run.sys.stdin", StringIO(line)), patch("web.docker_run.sys.argv", ["worker", "cli"]), \
                patch("web.docker_run.evaluate", side_effect=RuntimeError("setup failed")), \
                patch.object(Runtime, "close", side_effect=[OSError(), None]), redirect_stdout(output):
            docker_run.main()
        result = json.loads(output.getvalue())["result"]
        self.assertEqual(result["problem"], "cleanup")
        self.assertIn("setup failed", result["error"])

    def test_shutdown_timeout_releases_session(self):
        sessions = Sessions(self.cli)
        with patch("web.sessions.subprocess.Popen") as start, patch("web.sessions.os.killpg") as kill:
            try:
                job = Worker(self.cli)
                job.deadline = time.monotonic() + 600
                sessions.workers["first"] = job
                proc = start.return_value.__enter__.return_value = start.return_value
                proc.communicate.side_effect = subprocess.TimeoutExpired("worker", 75)
                proc.returncode = -signal.SIGKILL
                with self.assertRaises(OSError):
                    sessions.end("first")
                kill.assert_called_once_with(proc.pid, signal.SIGKILL)
                proc.wait.assert_called_once()
                self.assertTrue(job.closed.is_set())
                self.assertEqual(sessions.workers, {})
            finally:
                sessions.stop()

    def test_session_limit(self):
        sessions = Sessions(self.cli)
        try:
            with patch("web.sessions.subprocess.Popen") as start:
                start.side_effect = [MagicMock(returncode=0), MagicMock(returncode=0)]
                for key in ("first", "second"):
                    with sessions.acquire(key) as current:
                        self.assertIsNotNone(current)
                        current.services["redis"] = {}
                with sessions.acquire("third") as current:
                    self.assertIsNone(current)
        finally:
            sessions.stop()

    def test_unverified_kafka_messages_never_advance_offsets(self):
        runtime = Runtime()
        runtime.offsets = {"topic": 7}
        runtime.routing = {"p": {"A": {"topic": "topic", "provider": "broker"}}}
        record = {"dispatch_plan": [{"action": "A", "provider": "broker", "params": {"n": 1}}],
                  "execution_id": "ex_1"}
        report = {**record, "complete": True, "dispatch_receipts": [
            {"action": "A", "provider": "broker", "delivery_id": "d", "status": "SUCCEEDED"}]}
        message = {"action": "A", "params": {"n": True}, "delivery_id": "d", "execution_id": "ex_1"}
        wrong_execution = dict(message, params={"n": 1}, execution_id="ex_2")
        extra_request = dict(message, params={"n": 1}, request_id="rq_1")
        for lines in ("", "unkeyed", "d\tinvalid", "d\t" + json.dumps(message),
                      "d\t" + json.dumps(wrong_execution), "d\t" + json.dumps(extra_request)):
            with self.subTest(lines=lines), patch.object(runtime, "provision", return_value=("host", lambda *a: lines)), \
                    patch("web.docker_run.subprocess.check_output", return_value=json.dumps(report)), \
                    patch("web.docker_run.emit"):
                with self.assertRaisesRegex(RuntimeError, "Kafka"):
                    runtime.dispatch(self.cli, "fraud", {"CORINT_SCENARIO_CHECKS": "local", "CODEL_HOME": "."}, record, {})
                self.assertEqual(runtime.offsets["topic"], 7)

    def test_fixture_consumption_distinguishes_rows_and_graphs(self):
        values = {"clickhouse.refunds_1h.CUST-92816": 3, "neo4j.links_enabled.author_network": 0}
        group = {"fixtures": {"neo4j": "author_network"}}
        def used(call):
            return fixtures.consumed({"observations": [{"call": call}]}, values, group)
        self.assertEqual(used({"kind": "graph"}), {"neo4j.links_enabled.author_network"})
        for row in ("CUST-92816", "CUST-65297"):
            actual = used({"kind": "feature", "binding": "refund_requests", "args": {"dimension": row}})
            self.assertEqual(actual, {"clickhouse.refunds_1h.CUST-92816"} if row == "CUST-92816" else set())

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

    def docker_job(self, domain, pipeline, case, source, **options):
        with Server(0, self.cli, self.data) as server:
            worker = Thread(target=server.handle_request)
            worker.start()
            conn = HTTPConnection(*server.server_address, timeout=600)
            try:
                payload = dict(mode="docker", domain=domain, pipeline=pipeline, case=case, source=source, **options)
                conn.request("POST", "/api/run", json.dumps(payload), {"Content-Type": "application/json"})
                response = conn.getresponse()
                self.assertEqual(response.status, 200)
                self.assertEqual(response.headers.get_content_type(), "application/x-ndjson")
                events = [json.loads(line) for line in response]
                return events[:-1], events[-1]["result"]
            finally:
                conn.close()
                worker.join()

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_business_boundaries(self):
        for domain, pipeline, field, value, expected in [
            ("risk", "bureau_check", "mysql.inquiries_3m.2603180427", 5, "REVIEW"),
            ("fraud", "device_score", "redis.device_risk.DEV-92B7F1", 0, "PASS"),
            ("fraud", "device_score", "redis.device_risk.DEV-92B7F1", 80, "REVIEW"),
            ("fraud", "refund_velocity", "clickhouse.refunds_1h.CUST-70431", 3, "REVIEW"),
            ("fraud", "card_velocity", "postgres.declines_10m.CARD-6F412A", 3, "REVIEW"),
            ("fraud", "city_payment", "risingwave.successful_payments_7d.PAY-392810", 0, "REVIEW"),
        ]:
            with self.subTest(pipeline=pipeline, value=value):
                group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == pipeline)
                case = group["examples"][0]
                args = (domain, pipeline, case["id"])
                facts = case["request"]
                _, result = self.docker_job(*args, json.dumps(facts), fixtures={field: value})
                self.assertEqual(result["usedFixtures"], [field])
                decision = result["record"]["result"]["Ok"]
                self.assertEqual(decision["outcome"], expected)
                self.assertIsNone(result["checks"][-1]["passed"])
                if pipeline == "bureau_check":
                    self.assertEqual(decision["actions"][0]["params"]["application_id"], facts["application_id"])
                if pipeline in {"bureau_check", "city_payment"}:
                    column = "applicant_id" if pipeline == "bureau_check" else "city_code"
                    mismatch = dict(facts, **{column: group["examples"][1]["request"][column]})
                    _, other = self.docker_job(*args, json.dumps(mismatch), fixtures={field: value})
                    self.assertFalse(other.get("usedFixtures"))
                    held = other["record"]["result"]["Ok"]
                    self.assertEqual(held["outcome"], "HOLD")
                    self.assertEqual(held["actions"][0]["params"][column], mismatch[column])
                    self.assertNotIn("set", held)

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
        message = result["deliveries"][0]["message"]
        self.assertEqual(message["params"]["transfer_id"], "other")
        self.assertEqual(message["execution_id"], json.loads(result["responseJson"])["execution_id"])
        self.assertNotIn("request_id", message)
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

    def test_fixture_startup_retries_once_and_cleans_up(self):
        events = []
        releases = []
        runtime = Runtime()

        def start(stack):
            stack.callback(releases.append, "closed")
            if not releases:
                raise TimeoutError
            return "127.0.0.1:10000", "settings"

        with patch("web.docker_run.engine"), patch("web.docker_run.emit", side_effect=lambda **e: events.append(e)), \
                patch("web.docker_run.live_containers", return_value={"127.0.0.1:10000": "id"}):
            self.assertEqual(runtime.provision("redis", start), "settings")
            self.assertEqual([e["state"] for e in events],
                             ["starting", "failed", "retrying", "starting", "ready"])
            runtime.close()
        self.assertEqual(releases, ["closed", "closed"])

    def test_http_boundary(self):
        with Server(0, self.cli, self.data) as server:
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                def send(payload, path="/api/run", **headers):
                    conn = HTTPConnection(*server.server_address, timeout=10)
                    try:
                        conn.request("POST", path, json.dumps(payload),
                                     {"Content-Type": "application/json", **headers})
                        response = conn.getresponse()
                        if response.headers.get_content_type() == "application/zip":
                            return response.status, response.read()
                        return response.status, json.load(response)
                    finally:
                        conn.close()

                payload = dict(domain="risk", pipeline="underwrite", case="low-debt-burden", source="{}")
                self.assertEqual(send(payload, Origin="https://example.org")[0], 403)
                self.assertEqual(send(dict(payload, domain="../"))[0], 400)
                self.assertEqual(send(dict(payload, mode="docker", session="../"))[0], 400)
                self.assertEqual(send(dict(payload, mode="docker", fixtures={"redis.device_risk.DEV-92B7F1": -1}))[0], 400)
                self.assertEqual(send(dict(payload, case="missing"))[0], 400)
                self.assertIn("E_INPUT_SCHEMA", send(payload)[1]["error"])
                duplicate = '{"income":10000,"income":1}'
                self.assertIn("error", send(dict(payload, source=duplicate))[1])
                key = ("risk", "underwrite", "low-debt-burden")
                payload["source"] = json.dumps(self.cases[key]["request"])
                preview = send(dict(payload, preview=True))[1]
                self.assertNotIn("recordJson", preview)
                self.assertNotIn("responseJson", preview)
                run = send(payload)[1]
                payload["record"] = run["recordJson"]
                status, body = send(payload, "/api/project")
                self.assertEqual(status, 200)
                with ZipFile(BytesIO(body)) as archive:
                    self.assertEqual(json.loads(archive.read("expected.json")), run["record"]["result"]["Ok"])
                    self.assertEqual(json.loads(archive.read("record.json")),
                                     {k: v for k, v in run["record"].items() if k != "profile"})
                    self.assertTrue({"replay.py", "replay.ts", "replay.sh", "policy/registry.yaml", "catalog.json"}
                                    <= set(archive.namelist()))
                    self.assertFalse(any("bindings.yaml" in n for n in archive.namelist()))
                    with TemporaryDirectory() as tmp:
                        archive.extractall(tmp)
                        output = subprocess.check_output(["sh", "replay.sh"], cwd=tmp, timeout=15,
                                                         env={**os.environ, "PATH": str(self.cli.parent) + os.pathsep + os.environ["PATH"]})
                        self.assertEqual(json.loads(output), run["record"]["result"]["Ok"])
                self.assertEqual(send(dict(payload, domain="../"), "/api/project")[0], 400)
                self.assertEqual(send(dict(payload, source="{}"), "/api/project")[0], 400)
                duplicate = '{"income":1,' + payload["source"][1:]
                self.assertEqual(send(dict(payload, source=duplicate), "/api/project")[0], 400)
                for value, other in ((1, True), (True, 1)):
                    mixed = dict(run["record"], facts={"amount": value})
                    body = dict(payload, source=json.dumps({"amount": other}),
                                record=json.dumps(mixed))
                    self.assertEqual(send(body, "/api/project")[0], 400)
                with patch("web.project.subprocess.run", side_effect=subprocess.CalledProcessError(1, "catalog")):
                    self.assertEqual(send(payload, "/api/project"), (500, {"error": "catalog"}))
                changed = dict(run["record"], revision="0" * 64)
                self.assertEqual(send(dict(payload, record=json.dumps(changed)), "/api/project")[0], 409)
            finally:
                server.shutdown()
                thread.join()
