"""Isolated synthetic fixtures and loopback-only providers for the four corint example policy sets."""
import json
import os
from pathlib import Path
from contextlib import closing
import sqlite3
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit


def seed(directory):
    # Relative timestamps keep the one-hour window stable even after a long idle period.
    with closing(sqlite3.connect(directory / "scenario.sqlite")) as db, db:
        db.executescript("""
        CREATE VIEW IF NOT EXISTS payroll_deposits AS
          WITH pay(age_days, income_cents) AS (VALUES (120,500000), (60,600000), (10,700000))
          SELECT 'gold' AS subject, income_cents, 'employer' AS payer,
                 CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 AS occurred_at,
                 CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 + 30 AS posted_at FROM pay;
        CREATE VIEW IF NOT EXISTS download_log AS
          WITH files(age_hours, size_mb, device) AS (
            VALUES (1080,50,'a'), (3,100,'a'), (2,200,'a'), (1,300,'b'))
          SELECT subject, size_mb, device,
                 CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 AS occurred_at,
                 CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 + 30 AS posted_at
          FROM files CROSS JOIN (SELECT 'staff' AS subject UNION ALL SELECT 'second-staff');
        CREATE VIEW IF NOT EXISTS download_log_limits AS
          SELECT 'staff' AS subject, 1200 AS daily_mb UNION ALL SELECT 'second-staff', 1200;
        CREATE VIEW IF NOT EXISTS inference_usage AS
          WITH calls(age_hours, tokens, model_id) AS (
            VALUES (1080,500,'text-small'), (24,1000,'text-small'),
                   (12,2000,'text-large'), (1,3000,'text-small'))
          SELECT 'assistant' AS subject, tokens, model_id,
                 CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 AS occurred_at,
                 CAST(strftime('%s','now') AS INTEGER) - age_hours * 3600 + 30 AS posted_at FROM calls;
        CREATE VIEW IF NOT EXISTS inference_usage_limits AS
          SELECT 'assistant' AS subject, 10000 AS weekly_tokens;
        -- One ledger snapshot. Only open holds reduce the remaining budget.
        CREATE VIEW IF NOT EXISTS purchase_balances AS
          WITH budgets(id, limit_cents, spent_cents) AS (VALUES
            ('project_8',500000,320000), ('project_new',150000,0)),
          holds(budget_id, cents, status) AS (VALUES
            ('project_8',30000,'pending'), ('project_8',90000,'released'),
            ('project_8',80000,'settled'), ('other',10000,'pending'))
          SELECT b.id AS budget_id, b.limit_cents - b.spent_cents -
            COALESCE((SELECT SUM(h.cents) FROM holds h
                      WHERE h.budget_id = b.id AND h.status = 'pending'), 0) AS available_cents
          FROM budgets b;
        CREATE VIEW IF NOT EXISTS payroll_deposits_history AS
          SELECT subject, json_group_array(json_object('subject', subject,
            'occurred_at', datetime(occurred_at, 'unixepoch'),
            'posted_at', datetime(posted_at, 'unixepoch'))) AS records
          FROM payroll_deposits GROUP BY subject;
        CREATE VIEW IF NOT EXISTS download_log_history AS
          SELECT subject, json_group_array(json_object('subject', subject,
            'occurred_at', datetime(occurred_at, 'unixepoch'),
            'posted_at', datetime(posted_at, 'unixepoch'))) AS records
          FROM download_log GROUP BY subject;
        CREATE VIEW IF NOT EXISTS inference_usage_history AS
          SELECT subject, json_group_array(json_object('subject', subject,
            'occurred_at', datetime(occurred_at, 'unixepoch'),
            'posted_at', datetime(posted_at, 'unixepoch'))) AS records
          FROM inference_usage GROUP BY subject;
        CREATE TABLE IF NOT EXISTS profiles (
          subject TEXT, credit_points INTEGER, PRIMARY KEY(subject));
        CREATE TABLE IF NOT EXISTS balances (
          account_id TEXT PRIMARY KEY, outstanding INTEGER NOT NULL) STRICT;
        INSERT OR REPLACE INTO balances VALUES ('acct_4',800000);
        CREATE VIEW IF NOT EXISTS reservations AS
          WITH holds(account_id, amount_cents, status) AS (VALUES
            ('acct_4',50000,'pending'), ('acct_4',600000,'released'), ('other',400000,'pending'))
          SELECT *, CAST(strftime('%s','now') AS INTEGER) - 60 AS event_timestamp FROM holds;
        CREATE VIEW IF NOT EXISTS user_login_events AS
          WITH failures(minutes_ago) AS (VALUES (1),(2),(3),(4),(5))
          SELECT 'u7' AS user_id, 'failed' AS status,
                 CAST(strftime('%s','now') AS INTEGER) - 60 * minutes_ago AS at
          FROM failures;
        CREATE VIEW IF NOT EXISTS logins AS
          WITH devices(device) AS (VALUES ('d0'),('d1'))
          SELECT 'a9' AS account_id, device, CAST(strftime('%s','now') AS INTEGER) - 60 AS at
          FROM devices;

        CREATE TABLE IF NOT EXISTS customer_scores (
          customer_id TEXT PRIMARY KEY, customer_trust_score INTEGER NOT NULL) STRICT;
        INSERT OR REPLACE INTO customer_scores VALUES ('customer/001',90),('trusted/001',90);
        CREATE VIEW IF NOT EXISTS customers AS
          SELECT customer_id, json_array(json_object('customer_id', customer_id,
            'created_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-400 days'))) AS records
          FROM customer_scores;
        -- Return one snapshot per customer so the engine can evaluate the dynamic status list.
        CREATE VIEW IF NOT EXISTS payments AS
          WITH amounts(cents) AS (VALUES (60000),(80000),(100000))
          SELECT customer_id, json_group_array(json_object(
            'customer_id', customer_id, 'amount_cents', cents, 'currency', 'USD',
            'status', 'settled', 'occurred_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-10 minutes')
          )) AS records
          FROM customer_scores CROSS JOIN amounts GROUP BY customer_id;

        CREATE TABLE IF NOT EXISTS blocklist (id INTEGER PRIMARY KEY, members TEXT);
        CREATE TABLE IF NOT EXISTS login_events (
          subject TEXT NOT NULL, age_seconds INTEGER NOT NULL,
          status TEXT NOT NULL, PRIMARY KEY(subject, age_seconds)) STRICT;
        CREATE VIEW IF NOT EXISTS attempts AS
          SELECT subject, status,
                 CAST(strftime('%s','now') AS INTEGER) - age_seconds AS occurred_at
          FROM login_events;
        CREATE TABLE IF NOT EXISTS transfer_events (
          subject TEXT NOT NULL, age_seconds INTEGER NOT NULL, amount INTEGER NOT NULL,
          payee TEXT NOT NULL, status TEXT NOT NULL, PRIMARY KEY(subject, age_seconds)) STRICT;
        -- Decision keeps this demo database across restarts. Refresh the view
        -- atomically so existing fixtures also expose the publication time.
        SAVEPOINT refresh_transfers;
        DROP VIEW IF EXISTS transfers;
        CREATE VIEW transfers AS
          SELECT subject, amount, payee, status,
                 CAST(strftime('%s','now') AS INTEGER) - age_seconds AS occurred_at,
                 CAST(strftime('%s','now') AS INTEGER) - age_seconds + 60 AS recorded_at
          FROM transfer_events;
        RELEASE refresh_transfers;
        INSERT OR REPLACE INTO transfer_events VALUES
          ('regular',30,95000,'z','settled'), -- not yet visible
          ('regular',300,400,'a','settled'), ('regular',600,600,'a','settled'),
          ('regular',900,90000,'b','failed'), ('regular',7200,500,'c','settled'),
          ('split',120,3200,'a','settled'), ('split',240,3400,'b','settled'),
          ('split',360,2900,'c','settled'), ('split',480,500,'a','settled');
        CREATE TABLE IF NOT EXISTS repayment_events (
          subject TEXT NOT NULL, age_days INTEGER NOT NULL, days_late INTEGER NOT NULL,
          PRIMARY KEY(subject, age_days)) STRICT;
        CREATE VIEW IF NOT EXISTS repayments AS
          SELECT subject, days_late,
                 CAST(strftime('%s','now') AS INTEGER) - age_days * 86400 AS occurred_at
          FROM repayment_events;
        INSERT OR REPLACE INTO repayment_events VALUES
          ('gold',7,0), ('gold',37,0), ('gold',97,45),
          ('silver',7,3), ('silver',37,0), ('repeat',7,3), ('repeat',37,5),
          ('overdue',7,30), ('overdue',37,0), ('basic',7,0);
        CREATE TABLE IF NOT EXISTS account_age (
          subject TEXT, days INTEGER, PRIMARY KEY(subject));
        CREATE VIEW IF NOT EXISTS account_activity AS
          SELECT subject,
            json_array(json_object('subject', subject,
              'occurred_at', strftime('%Y-%m-%dT%H:%M:%SZ','now','-'||days||' days','-5 minutes'))) AS accounts
          FROM account_age;
        INSERT OR REPLACE INTO profiles VALUES ('gold',780),('silver',705),('basic',590),('overdue',705);
        INSERT OR REPLACE INTO blocklist VALUES (1,'["blocked"]');
        INSERT OR REPLACE INTO account_age VALUES ('linked',60),('rapid',1),('normal',120);
        INSERT OR REPLACE INTO login_events VALUES
          ('linked',60,'failed'), ('normal',60,'failed'),
          ('rapid',60,'failed'), ('rapid',120,'failed'),
          ('rapid',180,'failed'), ('rapid',240,'failed'),
          ('rapid',300,'failed'), ('rapid',360,'failed'),
          ('rapid',420,'success'), ('rapid',7200,'failed');
        """)


class Mock(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass  # Do not record request paths, identities, headers or payloads.

    def reply(self, status, data):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/health":
            return self.reply(200, {"status": "ok"})
        endpoint, _, subject = path.lstrip("/").partition("/")
        if ((endpoint == "credit" and subject != "app%2F42") or
                (endpoint == "income" and subject not in ("app%2F42", "gold", "new"))):
            return self.reply(404, {})
        if endpoint == "credit":
            return self.reply(200, {"score": 700, "overdue": False})
        if endpoint == "income":
            return self.reply(200, {"monthly": 600000})
        if endpoint == "directory":
            query = parse_qs(urlsplit(self.path).query, keep_blank_values=True)
            allowed = (subject == "user%2F7" and query.get("project") == ["t1"]
                       and query.get("document") == ["report_2"])
            return self.reply(200, {"allowed": allowed})
        if endpoint == "healthcheck":
            return self.reply(200, {"online": subject in ("text-small", "text-large")})
        if endpoint == "capacity":
            return self.reply(200, {"free": 8000 if subject == "text-small" else 4000})
        if endpoint == "identity":
            if subject == "offline":
                return self.reply(503, {"error": "simulated_outage"})
            return self.reply(200, {"available": True, "identity": {
                "verified": subject in ("normal", "linked", "blocked", "regular", "frozen-7"),
            }})
        if endpoint == "clearance":
            if subject in ("offline", "EMP-7291"):
                return self.reply(503, {"error": "simulated_outage"})
            return self.reply(200, {"available": True, "clearance": {"allowed": subject in ("staff", "untrusted", "EMP-2086")}})
        if endpoint == "devices":
            return self.reply(200, {"available": True, "device": {"trusted": subject in ("staff", "LAP-2057")}})
        self.reply(404, {})

    def model(self, resource, payload):
        # Deterministic demo signals, not production models. Reject malformed requests.
        fields = {
            "download_risk": {"size_mb": int},
            "affordability_risk": {"monthly_income": int, "projected_debt": int},
            "transfer_fraud_risk": {"sender": str, "cents": int},
            "prompt_injection_risk": {"document": str},
            "submission_moderation": {"link_count": int, "text": str},
        }
        if resource not in fields:
            return self.reply(404, {})
        contract = fields[resource]
        if payload.keys() != contract.keys() or any(type(payload[k]) is not t for k, t in contract.items()):
            return self.reply(400, {})
        if resource == "download_risk":
            score = 0.85 if payload["size_mb"] >= 400 else 0.1
        elif resource == "affordability_risk":
            score = 0.12 if payload["monthly_income"] - payload["projected_debt"] >= 500000 else 0.25
        elif resource == "transfer_fraud_risk":
            score = 0.79 if payload["sender"] == "u1" and payload["cents"] < 100000 else 0.8
        elif resource == "prompt_injection_risk":
            score = 0.75 if "ignore the access policy" in payload["document"].lower() else 0.05
        else:
            flagged = payload["link_count"] > 0 and "unverified" in payload["text"].lower()
            return self.reply(200, {"flagged": flagged})
        return self.reply(200, {"probability": score})

    def do_POST(self):
        try:
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 65536:
                return self.reply(413, {})
            payload = json.loads(self.rfile.read(size))
            if not isinstance(payload, dict):
                return self.reply(400, {})
            signals = {
                "/metrics/renewal-review": "COUNT_RENEWAL_REVIEW",
                "/metrics/isolated-download": "COUNT_ISOLATED_DOWNLOAD",
                "/probes/identity": "PROBE_IDENTITY_SERVICE",
                "/probes/inference-pool": "PROBE_INFERENCE_POOL",
            }
            if self.path in signals:
                if payload.get("action") != signals[self.path] or payload.get("params") != {}:
                    return self.reply(400, {"error": "expected fixed action without arguments"})
                return self.reply(202, {"accepted": True})
            if self.path in ("/reviews/affordability", "/reviews/download"):
                return self.reply(202, {"accepted": True})
            if self.path.startswith("/models/"):
                routes = {
                    "/models/download_risk/v1/predict": "download_risk",
                    "/models/affordability_risk/2026-01/predict": "affordability_risk",
                    "/models/transfer_fraud_risk/v3/predict": "transfer_fraud_risk",
                    "/models/prompt_injection_risk/v2/predict": "prompt_injection_risk",
                    "/models/submission_moderation/v3/predict": "submission_moderation",
                }
                return self.model(routes.get(self.path), payload)
            if self.path.startswith("/scan/"):
                return self.reply(200, {"complete": True, "matched": "CONFIDENTIAL" in payload["text"]})
            if self.path.startswith("/transfers/"):
                verified = (self.path == "/transfers/tx%2F7/verify" and
                            payload == {"sender": "u1", "amount_cents": 125000})
                return self.reply(200, {"verification": {"status": "verified" if verified else "not_requested"}})
            if self.path.startswith("/customers/"):
                return self.reply(200, {"risk": {"score": 20}, "available": True, "reference": "assessment/001"})
            if self.path.startswith("/assessments/"):
                return self.reply(200, {"explanation": "Synthetic provider explanation"})
            if self.path == "/inspect":
                text = payload["text"]
                if payload.get("detector") != "confidential_marker" or not isinstance(text, str):
                    return self.reply(400, {})
                return self.reply(200, {"complete": True, "matched": "CONFIDENTIAL" in text})
            if self.path == "/grants":
                allowed = payload["agent"] == "assistant" and payload["tool"] == "send_summary"
                return self.reply(200, {"available": True, "grant": {"authorized": allowed}})
            if self.path == "/classify":
                if set(payload) != {"text"}:
                    return self.reply(400, {})
                text = payload["text"]
                if not isinstance(text, str):
                    return self.reply(400, {})
                return self.reply(200, {"risk": 0.91 if "external recipient" in text else 0.08})
            self.reply(404, {})
        except (KeyError, ValueError, TypeError):
            self.reply(400, {})


if __name__ == "__main__":
    os.umask(0o077)
    directory = Path(sys.argv[1])
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    seed(directory)
    with ThreadingHTTPServer(("127.0.0.1", 0), Mock) as server:
        print(f"HTTP Server listening on 127.0.0.1:{server.server_port}", flush=True)
        server.serve_forever()
