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
        db.executescript(Path(__file__).with_name("scenario.sql").read_text(encoding="utf-8"))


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
