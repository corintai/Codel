"""Local slow HTTP fixture for async cancellation and operator timeout tests."""
import asyncio
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sys
import threading
import time

from corint_codel import CodelError, Policy


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        time.sleep(0.45)
        self.send_response(200)
        self.end_headers()
        try:
            self.wfile.write(b'{"score":750,"monthly":7000}')
        except OSError:
            pass  # A client cancelled its request.

    def log_message(self, *args):
        pass


async def cancel(policy):
    try:
        await asyncio.wait_for(policy.execute_async({"amount": 10}, 120), .05)
        raise AssertionError("native call ignored cancellation")
    except asyncio.TimeoutError:
        pass


path = Path(sys.argv[1])
with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    endpoint = {"id": "signals", "type": "http", "url": f"http://127.0.0.1:{server.server_port}", "timeout_ms": 20}
    def operation(path, param, output):
        return {"description": output, "method": "GET", "path": path, "query_params": [param],
                "params": {param: {"type": "INTEGER", "description": param}},
                "response": {output: {"type": "NUMBER", "description": output}}}

    endpoint["services"] = {"signals": {
        "description": "Credit checks",
        "operations": {"credit": operation("/credit", "amount", "score"),
                       "income": operation("/income", "months", "monthly")},
    }}
    settings = {"provider": [endpoint]}
    config = path.with_suffix(".tmp")
    config.write_text(json.dumps(settings))
    with Policy("tests/policies/parallel-table", bindings=config) as policy:
        try:
            policy.execute({"amount": 10}, 120)
            raise AssertionError("binding timeout ignored")
        except CodelError as e:
            assert e.diagnostic["code"] == "E_TIMEOUT", e
    del endpoint["timeout_ms"]
    config.write_text(json.dumps(settings))
    with Policy("tests/policies/parallel-table", bindings=config) as policy:
        asyncio.run(cancel(policy))
    config.replace(path)
    threading.Event().wait()
