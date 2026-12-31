"""Black-box checks for the single authenticated Playground HTTP service."""
from concurrent.futures import ThreadPoolExecutor
from io import BytesIO
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from uuid import uuid4
from zipfile import ZipFile
import unittest
from unittest.mock import patch

from examples.test.inventory import inventory
from scripts.check_playground import serve


def local_socket():
    if sys.platform == "darwin":
        root = Path(os.environ.get("COLIMA_HOME", Path.home() / ".colima"))
        socket = root / "default/docker.sock"
        if socket.exists():
            return "unix://" + str(socket)
    return "unix:///var/run/docker.sock"


class SimulatorTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if cli := os.getenv("CODEL_PLAYGROUND_TEST_CLI"):
            cls.cli = Path(cli).resolve()
        else:
            args = ["cargo", "build", "--locked", "-p", "codel-cli"]
            if os.getenv("CODEL_WEB_DOCKER_TEST") == "1":
                args += ["--features", "all-connectors"]
            subprocess.run(args, check=True)
            cls.cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug/codel"
        tmp = TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        server = serve(cls.cli, Path(tmp.name), "--examples", simulator=True)
        # The installed binary gets no language runtimes or host database clients.
        tools = Path(tmp.name) / "bin"
        tools.mkdir()
        if os.getenv("CODEL_WEB_DOCKER_TEST") == "1":
            for name in ("docker", "colima"):
                if path := shutil.which(name):
                    (tools / name).symlink_to(path)
        with patch.dict(os.environ, PATH=str(tools)):
            cls.data, api = server.__enter__()
        cls.addClassCleanup(server.__exit__, None, None, None)
        cls.api = staticmethod(api)
        cls.cases = {
            (d["id"], g["pipeline"], c["id"]): c
            for d in cls.data["domains"] for g in d["groups"] if not g["containers"] for c in g["examples"]
        }

    def docker_job(self, domain, pipeline, case, source, **options):
        events = self.api("run", dict(mode="docker", domain=domain, pipeline=pipeline,
                                      case=case, source=source, **options))
        return events[:-1], events[-1]["result"]

    def evaluate(self, domain, pipeline, case, **changes):
        facts = dict(self.cases[domain, pipeline, case]["request"], **changes)
        payload = dict(domain=domain, pipeline=pipeline, case=case, source=json.dumps(facts))
        return self.api("run", payload)

    def test_image_download_progress(self):
        group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == "bureau_check")
        if group["missingConnectors"]:
            self.skipTest("requires the MySQL connector")
        example = group["examples"][0]
        args = dict(mode="docker", domain="risk", pipeline=group["pipeline"], case=example["id"],
                    source=example["source"])
        # Stop before container creation. Exercise the CLI stream without a real engine or network.
        with TemporaryDirectory() as tmp:
            home = Path(tmp)
            socket = home / ".docker/run/docker.sock"
            socket.parent.mkdir(parents=True)
            socket.touch()
            docker = home / "docker"
            docker.write_text("""#!/bin/sh
case "$1" in
  info) exit 0 ;;
  image) test -e "$HOME/cached" ;;
  pull) test "$2" = mysql:8.4 && test ! -e "$HOME/fail" ;;
  *) exit 1 ;;
esac
""")
            docker.chmod(0o755)
            with patch.dict(os.environ, PATH=tmp, HOME=tmp), serve(
                self.cli, home, "--examples", simulator=True
            ) as (_, api):
                cold = api("run", args)
                self.assertEqual([e.get("state") for e in cold[:3]], ["checking", "pulling", "starting"])
                self.assertEqual(cold[1]["image"], "mysql:8.4")
                (home / "fail").touch()
                failed = api("run", args)
                self.assertEqual(failed[-1]["result"]["problem"], "pull")
                self.assertFalse(any(e.get("state") == "starting" for e in failed))
                (home / "cached").touch()
                warm = api("run", args)
                self.assertTrue(any(e.get("state") == "starting" for e in warm))
                self.assertFalse(any(e.get("state") == "pulling" for e in warm))

    def test_trusted_repository_live_and_delivery_opt_in(self):
        from examples.test.run import providers
        from examples.test.mock import Mock

        class TestReceiver(Mock):
            received = {}

            def reply(self, status, data):
                if key := self.headers.get("Idempotency-Key"):
                    self.received[key] = {"status": status}
                super().reply(status, data)

        key = ("fraud", "beneficiary_transfer", "beneficiary-verification-offline")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2],
                       source=self.cases[key]["source"], live=True)
        args = ["--repo", str(Path("examples").resolve()), "--live"]
        with TemporaryDirectory() as directory, providers(Path(directory), TestReceiver) as env:
            with patch.dict(os.environ, env, clear=True):
                with serve(self.cli, Path(directory), *args) as (project, api):
                    self.assertFalse(project["capabilities"]["delivery"])
                    api("project", status=403, **{"X-Codel-Simulator": "1"})
                    result = api("run", payload)
                    self.assertEqual(result["evidence"], "live")
                    self.assertTrue(result["checks"][0]["passed"])
                    self.assertTrue(result["plan"])
                    self.assertIn("delivery not enabled", api("run", dict(payload, deliver=True))["error"])
                    self.assertIn("baseline", api("run", dict(payload, preview=True))["error"])
                    self.assertFalse(TestReceiver.received)
                with serve(self.cli, Path(directory), *args, "--allow-delivery") as (_, api):
                    result = api("run", dict(payload, deliver=True))
                    receipt, = result["receipts"]
                    self.assertEqual(TestReceiver.received[receipt["delivery_id"]]["status"], 202)

    def test_recordings_and_missing_connectors(self):
        disabled = set(json.loads(subprocess.check_output([self.cli, "capabilities"]))["connectors"]["disabled"])
        for domain in self.data["domains"]:
            for group in domain["groups"]:
                missing = disabled.intersection(group["containers"])
                self.assertEqual(set(group["missingConnectors"]), missing)
                for case in group["examples"]:
                    with self.subTest(case=case["id"]):
                        args = dict(domain=domain["id"], pipeline=group["pipeline"],
                                    case=case["id"], source=case["source"])
                        replay = self.api("run", dict(args, mode="replay", preview=True))
                        self.assertEqual(replay["evidence"], "replay")
                        self.assertTrue(replay["checks"][-1]["passed"])
                        if missing:
                            events = self.api("run", dict(args, mode="docker"))
                            self.assertEqual(len(events), 1)
                            self.assertIn("E_BINDING", events[0]["result"]["error"])
                            self.assertIn(group["missingConnectors"][0], events[0]["result"]["error"])

    def test_modes(self):
        count = 0
        for domain in self.data["domains"]:
            for group in domain["groups"]:
                count += len(group["examples"])
                if not group["containers"]:
                    continue
                case = group["examples"][0]
                payload = dict(domain=domain["id"], pipeline=group["pipeline"],
                               case=case["id"], source=case["source"])
                self.assertIn("Docker required", self.api("run", payload)["error"])
        self.assertEqual(count, inventory(external=True)[1])
        self.assertIn("invalid mode", self.api("run", dict(payload, mode="remote"))["error"])
        self.api("session", dict(action="status", session="not-an-id"), status=400)

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_session_limit(self):
        ids = [str(uuid4()) for _ in range(3)]
        group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == "device_score")
        case = group["examples"][0]

        def start(session):
            return self.docker_job("fraud", group["pipeline"], case["id"], case["source"], session=session)[1]

        try:
            for session in ids[:2]:
                self.assertTrue(start(session)["checks"][0]["passed"])
            self.assertIn("session limit", start(ids[2])["error"])
            self.api("session", dict(session=ids[0], action="end"))
            self.assertTrue(start(ids[2])["checks"][0]["passed"])
        finally:
            for session in ids:
                self.assertEqual(self.api("session", dict(session=session, action="end"))["services"], [])

    def test_synthetic_changes_are_validated_and_isolated(self):
        key = ("risk", "underwrite", "low-debt-burden")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2],
                       source=json.dumps(self.cases[key]["request"]))
        field = "sqlite.profiles.credit_points.gold"
        for invalid in (None, [], {"x": 1}, {field: -1}, {field: 1001}, {field: True}, {field: "1"}):
            self.assertIn("error", self.api("run", dict(payload, fixtures=invalid)))
        result = self.api("run", dict(payload, fixtures={field: 650}))
        self.assertIsNone(result["checks"][-1]["passed"])
        self.assertEqual(result["checks"][-1]["outcome"], "REVIEW")
        self.assertEqual(result["usedFixtures"], [field])
        for other in ({}, {"redis.device_risk.DEV-92B7F1": 90}, {"sqlite.profiles.credit_points.silver": 550}):
            untouched = self.api("run", dict(payload, fixtures=other))
            self.assertTrue(untouched["checks"][-1]["passed"])
            self.assertEqual(untouched["usedFixtures"], [])

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_session(self):
        session = str(uuid4())

        def post(path="run", **fields):
            data = self.api(path, {"session": session, **fields})
            return [data] if path == "session" else data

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
            ready = next(event for event in first if event.get("state") == "ready")
            self.assertEqual(again[0]["host"], ready["host"])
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
            self.assertEqual(len(post("session", action="status")[0]["services"]), 2)
            self.assertNotEqual(sent[-1]["result"]["deliveries"], resent[-1]["result"]["deliveries"])
        finally:
            self.assertEqual(post("session", action="end")[0]["services"], [])

    def test_export_identifies_the_executed_pipeline_after_an_edit(self):
        key = ("fraud", "payment", "review-payment")
        result = self.evaluate(*key, type="refund")
        blob = self.api("export", {"runId": result["runId"]})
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
            files = self.api("sets/" + domain["id"])["files"]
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
        base = self.api("run", payload)
        for installment, outcome in [(2000, "APPROVE"), (2001, "REVIEW"), (4000, "DECLINE")]:
            req = dict(payload, runId=base["runId"], preview=True, source=json.dumps(dict(sample["request"], installment=installment)))
            item = self.api("run", req)["record"]
            self.assertEqual(item["as_of"], base["record"]["as_of"])
            self.assertEqual(item["profile"]["pipeline"]["decision"]["outcome"], outcome)
        file = "pipelines/underwrite.yaml"
        original = self.api("sets/risk")["files"][file]
        draft = {file: original.replace("facts.income * 40", "facts.income * 45")}
        changed = self.api("run", dict(payload, draft=draft, preview=True, verify=True))
        self.assertEqual(changed["checks"][-1], {"id": key[2], "passed": False, "outcome": "APPROVE"})
        self.assertEqual(self.api("sets/risk")["files"][file], original)
        for invalid in ("../registry.yaml", "resources.yaml", "catalog.yaml", "pipelines/missing.yaml"):
            self.assertIn("error", self.api("run", dict(payload, draft={invalid: original})))

    def test_provider_failure_has_trace_without_a_successful_decision(self):
        key = ("fraud", "transfer_verification", "approve-verified-transfer")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]),
                       fixtures={"http.fault.mode": 3})
        result = self.api("run", payload)
        self.assertNotIn("record", result)
        self.assertIn("E_PROVIDER", result["error"])
        self.assertTrue(result["partial"]["observations"])
        self.assertEqual(result["partial"]["profile"]["pipeline"]["status"], "FAILED")

    def test_outbound_classifier_fault_exercises_the_actual_model(self):
        key = ("agent-governance", "agent_tool", "routine-summary")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]),
                       fixtures={"http.fault.mode": 3})
        result = self.api("run", payload)
        self.assertIn("E_PROVIDER", result["error"])
        self.assertEqual(result["partial"]["observations"][-1]["call"]["id"], "disclosure_risk")

    def test_http_delivery_preserves_one_decision_even_on_failure(self):
        key = ("fraud", "beneficiary_transfer", "beneficiary-verification-offline")
        payload = dict(domain=key[0], pipeline=key[1], case=key[2], source=json.dumps(self.cases[key]["request"]))
        local = self.api("run", payload)
        self.assertTrue(local["plan"])
        self.assertNotIn("requestId", local)
        self.assertNotIn("receipts", local)
        for values in ({}, {"http.fault.mode": 4}):
            result = self.api("run", dict(payload, mode="docker", fixtures=values))[-1]["result"]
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
        group = next(g for d in self.data["domains"] for g in d["groups"] if g["pipeline"] == key[1])
        if group["kafkaDisabled"]:
            changed = dict(self.cases[key]["request"], transfer_id="other")
            local = self.evaluate(*key, transfer_id="other")
            self.assertTrue(local["plan"])
            events, blocked = self.docker_job(*key, json.dumps(changed))
            self.assertEqual(events, [{"phase": "evaluating"}])
            self.assertEqual(blocked["record"]["result"], local["record"]["result"])
            self.assertEqual(blocked["plan"], local["plan"])
            self.assertIn("E_BINDING: missing connector kafka", blocked["error"])

    @unittest.skipUnless(os.getenv("CODEL_WEB_DOCKER_TEST") == "1", "Requires local Docker")
    def test_docker_inventory(self):
        session = str(uuid4())
        count = 0
        try:
            for domain in self.data["domains"]:
                for group in domain["groups"]:
                    for case in group["examples"]:
                        count += 1
                        with self.subTest(case=case["id"]):
                            events, result = self.docker_job(domain["id"], group["pipeline"], case["id"],
                                                             case["source"], session=session)
                            self.assertNotIn("problem", result)
                            self.assertTrue(result["checks"] and all(c["passed"] for c in result["checks"]))
                            services = list(group["containers"])
                            if group["kafka"] and case["expected"].get("actions"):
                                services.append("kafka")
                                self.assertTrue(result["deliveries"])
                            self.assertEqual([e["service"] for e in events if e.get("state") == "ready"], services)
            self.assertEqual(count, inventory(external=True)[1])
        finally:
            self.api("session", dict(session=session, action="end"))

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

    def test_resource_source_preserves_local_yaml(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "custom.yaml"
            original = Path("examples/config/risk/resources.yaml").read_bytes()
            source.write_bytes(b"# Local resources\r\n" + original.replace(b"\n", b"\r\n"))
            args = ["--policy", str(Path("examples/policies/risk").resolve()), "--resources", str(source)]
            with patch.dict(os.environ, CORINT_SCENARIO_DB="should-not-appear"):
                with serve(self.cli, root, *args) as (_, api):
                    self.assertEqual(api("sets/policy")["files"]["resources.yaml"].encode(), source.read_bytes())

    def test_policy_preview(self):
        for domain in self.data["domains"]:
            files = self.api("sets/" + domain["id"])["files"]
            self.assertIn("registry.yaml", files)
            self.assertIn("input-schema.yaml", files)
            self.assertIn("schema_version", self.api("sets/" + domain["id"])["catalog"])
            source = Path(__file__).resolve().parents[1] / "examples/config" / domain["id"] / "resources.yaml"
            self.assertEqual(files["resources.yaml"].encode(), source.read_bytes())
        tables = self.api("samples")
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

    def test_boundary(self):
        self.api("session", {"session": "../", "action": "end"}, status=400)
        self.api("export", {"runId": "unknown"}, status=409)
        self.api("samples", status=401, Authorization="invalid")
        self.api("sets/risk", status=403, Origin="https://untrusted.invalid")
        self.api("run", {}, status=409, **{"X-Codel-Snapshot": "stale"})
        run = self.evaluate("risk", "underwrite", "above-40-percent")
        blob = self.api("export", {"runId": run["runId"]})
        with ZipFile(BytesIO(blob)) as archive, TemporaryDirectory() as tmp:
            self.assertFalse(any(name.endswith(("resources.yaml", "catalog.json")) for name in archive.namelist()))
            archive.extractall(tmp)
            result = subprocess.check_output([self.cli, "replay", "--offline", "-p", "policy",
                "--record", "record.json"], cwd=tmp)
            self.assertEqual(json.loads(result), run["record"]["result"]["Ok"])
