"""Run-only policy overlays and loopback test failures. Bindings stay server owned."""
from pathlib import Path
import select

from examples.test.inventory import ROOT


def overlay(domain, payload):
    changes = payload.get("draft", {})
    if not isinstance(changes, dict) or len(changes) > 32:
        raise ValueError("Invalid draft")
    if changes:
        root = ROOT / "policies" / domain
        allowed = {p.relative_to(root).as_posix() for p in root.glob("*/*.yaml")
                   if p.is_file() and not p.is_symlink() and p.resolve().is_relative_to(root.resolve())}
        if any(k not in allowed or not isinstance(v, str) or len(v.encode()) > 131072 for k, v in changes.items()):
            raise ValueError("Only existing example policy definitions are editable")
    return changes


def write_policy(directory, files, changes):
    root = Path(directory) / "policy"
    for name, source in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(changes.get(name, source), encoding="utf-8")
    return root


def handler(base, values):
    fault = values.get("http.fault.mode", 0)

    class Scenario(base):
        used = set()

        def reply(self, status, data):
            is_action = self.headers.get("Idempotency-Key")
            if (fault == 1 and not is_action) or (fault == 4 and is_action):
                self.used.add("http.fault.mode")
                status, data = 503, {"error": "simulated_outage"}
            elif fault == 2 and not is_action:
                self.used.add("http.fault.mode")
                # Wait for the caller's actual timeout, including cancellation.
                select.select([self.connection], [], [], 31)
                self.close_connection = True
                return
            elif fault == 3 and (self.path.startswith("/models/") or self.path == "/classify"):
                self.used.add("http.fault.mode")
                data = {"invalid_prediction": True}
            elif self.path.startswith("/credit/") and status == 200:
                self.used.add("http.credit.score")
                data["score"] = values.get("http.credit.score", data["score"])
            elif self.path.startswith("/income/") and status == 200:
                self.used.add("http.income.monthly")
                data["monthly"] = values.get("http.income.monthly", data["monthly"])
            super().reply(status, data)
    return Scenario
