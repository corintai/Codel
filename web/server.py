"""Codel Playground. The browser selects inventory IDs, never paths or CLI options."""
import argparse
from contextlib import closing, ExitStack
import json
import mimetypes
import sqlite3
import subprocess
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import BoundedSemaphore

from web import fixtures, project
from web.sessions import Sessions, session_id
from examples.quickstart.engine import build
from examples.test.contracts import equal, verify
from examples.test.inventory import DOMAINS, ROOT, groups
from examples.test.mock import Mock, seed
from examples.test.resources import handle_termination
from examples.test.run import check_bindings, policy_command, providers
from examples.test.scenario_databases import DRIVERS, required
from examples.test.scenario_report import declaration

DIST = Path(__file__).parent / "dist"
MAX_BODY = 256 * 1024


def routes(domain):
    config = ROOT / "config" / domain / "bindings.yaml"
    content = {"bindings": config.read_text(), "files": sources(domain)}
    return json.loads(subprocess.check_output(["node", DIST.parent / "routes.mjs"],
                                              input=json.dumps(content).encode(), timeout=10))


def catalog(cli):
    domains = []
    for domain, title in DOMAINS.items():
        check_bindings(cli, domain)
        delivery = routes(domain)
        policy = ROOT / "policies" / domain
        available = []
        for group in groups(domain):
            node = declaration(cli, policy, group["pipeline"])
            kinds = {dep.split(".", 1)[0] for dep in node["dependencies"]}
            available.append({
                **group, "source": node["source"], "resources": sorted(kinds - {"facts"}),
                "containers": [DRIVERS[key] for key in required([group])],
                "kafka": group["pipeline"] in delivery,
                "stateful": any(case.get("writes") for case in group["examples"]),
            })
        domains.append({"id": domain, "title": title, "groups": available})
    version = subprocess.check_output([cli, "--version"], text=True).strip()
    return {"version": version, "domains": domains, "fields": fixtures.FIELDS}


def sources(domain):
    root = ROOT / "policies" / domain
    return {path.relative_to(root).as_posix(): path.read_text(encoding="utf-8")
            for path in sorted(root.rglob("*.yaml"))
            if path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(root.resolve())}


def policy_files(cli, domain):
    files = sources(domain)
    path = ROOT / "config" / domain / "bindings.yaml"
    if path.is_symlink() or not path.resolve().is_relative_to((ROOT / "config").resolve()):
        raise ValueError("Expected local example bindings")
    source = path.read_bytes()
    projected = subprocess.run([cli, "catalog", "project", "--offline"], input=source,
                               capture_output=True, timeout=10, check=True)
    preview = subprocess.run(["node", DIST.parent / "bindings.mjs"],
                             input=json.dumps({"source": source.decode(), "catalog": json.loads(projected.stdout)}).encode(),
                             capture_output=True, timeout=10, check=True)
    return {**files, **json.loads(preview.stdout)}


def sample_tables():
    # Only the synthetic database we create here. No names or SQL come from the client.
    with TemporaryDirectory(prefix="codel-samples-") as tmp:
        seed(Path(tmp))
        with closing(sqlite3.connect(Path(tmp) / "scenario.sqlite")) as db:
            db.row_factory = sqlite3.Row
            tables = db.execute("SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT GLOB 'sqlite_*'")
            return {name: [dict(row) for row in db.execute(f'SELECT * FROM "{name}" LIMIT 20')]
                    for (name,) in tables if name.isidentifier()}


def select(data, payload):
    if not isinstance(payload, dict) or not isinstance(payload.get("source"), str):
        raise ValueError("Invalid request")
    mode = payload.get("mode", "local")
    if mode not in ("local", "docker"):
        raise ValueError("Invalid mode")
    for domain in data["domains"]:
        if domain["id"] != payload.get("domain"):
            continue
        for group in domain["groups"]:
            if group["pipeline"] != payload.get("pipeline"):
                continue
            if mode == "local" and group["containers"]:
                raise ValueError("Requires Docker")
            for index, case in enumerate(group["examples"]):
                if case["id"] == payload.get("case"):
                    steps = group["examples"][:index] if group["stateful"] else []
                    return domain["id"], group, [*steps, case]
    raise ValueError("Unknown example")


def simulate(cli, data, payload):
    domain, group, steps = select(data, payload)
    if payload.get("mode") == "docker":
        raise ValueError("Docker jobs require a worker")
    return evaluate(cli, domain, group, steps, payload["source"], values=fixtures.validated(payload),
                    preview=payload.get("preview") is True)


def evaluate(cli, domain, group, steps, request, runtime=None, values=None, preview=False):
    # Send the editor's exact bytes so duplicate keys and numeric literals reach Codel.
    cmd = policy_command(cli, "explain", domain) + ["--no-daemon", "--profile", "--facts", "/dev/stdin"]
    checks = []
    used = set()
    with TemporaryDirectory(prefix="codel-web-") as tmp, ExitStack() as stack:
        local = stack.enter_context(providers(Path(tmp), runtime.handler if runtime else Mock))
        env = {k: local[k] for k in ("CORINT_SCENARIO_DB", "CORINT_SCENARIO_QUOTA",
                                     "CORINT_SCENARIO_CHECKS", "NO_PROXY", "no_proxy")}
        env["CODEL_HOME"] = tmp
        if values:
            fixtures.local_data(Path(tmp) / "scenario.sqlite", values)
        if runtime:
            runtime.prepare(domain, group, env)
        for case in steps:
            source = request if case is steps[-1] else json.dumps(case["request"])
            if runtime and not preview and case is steps[-1]:
                runtime.snapshot(env)
            include_response = case is steps[-1] and not preview
            proc = subprocess.run(cmd + (["--response"] if include_response else []),
                                  input=source.encode(), capture_output=True, env=env, timeout=35)
            if proc.returncode:
                return {"error": proc.stderr.decode(errors="replace").strip() or "CLI error",
                        "failed": case["id"], "checks": checks}
            output = json.loads(proc.stdout)
            record = output.pop("record") if include_response else output
            passed = None
            # Earlier steps can affect the current decision through State.
            if values:
                used.update(fixtures.consumed(record, values, group))
            if not used and equal(json.loads(source), case["request"]):
                try:
                    verify(record, case)
                    passed = True
                except ValueError:
                    passed = False
            checks.append({"id": case["id"], "passed": passed, "outcome": record["result"]["Ok"]["outcome"]})
        result = {"checks": checks, "record": record, "usedFixtures": sorted(used)}
        if not preview:
            # Keep both payloads out of JavaScript's lossy integer conversion.
            result["recordJson"] = json.dumps(record, ensure_ascii=False, separators=(",", ":"))
            result["responseJson"] = json.dumps(output, ensure_ascii=False, separators=(",", ":"))
        if runtime and not preview:
            result["deliveries"] = runtime.dispatch(cli, domain, env, request, record)
    return result


class Server(ThreadingHTTPServer):
    # Wait for cleanup in active workers when the server closes.
    daemon_threads = False

    def __init__(self, port, cli, data):
        super().__init__(("127.0.0.1", port), Handler)
        self.cli = cli
        self.data = data
        self.slots = BoundedSemaphore(4)
        self.sessions = Sessions(cli)
        self.docker_slot = BoundedSemaphore(1)

    def server_close(self):
        self.sessions.stop()
        super().server_close()


class Handler(BaseHTTPRequestHandler):
    timeout = 10

    def docker_run(self, payload):
        domain, group, steps = select(self.server.data, payload)
        key = session_id(payload)
        arguments = [domain, group, steps, payload["source"], fixtures.validated(payload),
                     payload.get("preview") is True, bool(key)]
        if not self.server.docker_slot.acquire(blocking=False):
            return self.send({}, 429)
        try:
            with self.server.sessions.acquire(key) as worker:
                if worker is None:
                    return self.send({}, 429)
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", "application/x-ndjson")
                    self.send_header("Cache-Control", "no-store")
                    self.end_headers()
                    if not worker.stream(self, arguments):
                        worker.cancel.set()
                except (OSError, ValueError):
                    worker.cancel.set()
        finally:
            self.server.docker_slot.release()

    def allowed(self):
        host = self.headers.get("Host")
        return (host in (f"127.0.0.1:{self.server.server_port}", f"localhost:{self.server.server_port}")
                and self.headers.get("Origin") in (None, f"http://{host}"))

    def send(self, value, status=200, mime="application/json"):
        body = value if isinstance(value, bytes) else json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if not self.allowed():
            return self.send({}, 403)
        self.path = self.path.partition("?")[0]
        if self.path == "/api/catalog":
            return self.send(self.server.data)
        if self.path == "/api/samples":
            return self.send(sample_tables())
        for domain in self.server.data["domains"]:
            if self.path == "/api/policy/" + domain["id"]:
                if not self.server.slots.acquire(blocking=False):
                    return self.send({}, 429)
                try:
                    files = policy_files(self.server.cli, domain["id"])
                except (OSError, ValueError, subprocess.SubprocessError):
                    # Policies stay browsable even when the optional projection fails.
                    files = sources(domain["id"])
                finally:
                    self.server.slots.release()
                return self.send(files)
        path = DIST / ("index.html" if self.path == "/" else self.path.removeprefix("/"))
        if path.resolve().is_relative_to(DIST.resolve()) and path.is_file():
            return self.send(path.read_bytes(), mime=mimetypes.guess_type(path)[0] or "application/octet-stream")
        self.send({}, 404)

    def do_POST(self):
        if not self.allowed():
            return self.send({}, 403)
        if self.path not in ("/api/run", "/api/session", "/api/project"):
            return self.send({}, 404)
        if self.headers.get_content_type() != "application/json":
            return self.send({}, 415)
        if not self.server.slots.acquire(blocking=False):
            return self.send({}, 429)
        try:
            self.connection.settimeout(10)
            length = int(self.headers.get("Content-Length", 0))
            limit = 8 * 1024 * 1024 if self.path == "/api/project" else MAX_BODY
            if not 0 < length <= limit:
                return self.send({}, 413)
            payload = json.loads(self.rfile.read(length))
            if not isinstance(payload, dict):
                return self.send({}, 400)
            if self.path == "/api/project":
                domain, group, steps = select(self.server.data, payload)
                try:
                    blob = project.archive(self.server.cli, self.server.data, domain, group, steps[-1],
                                           payload["source"], payload.get("record"), sources(domain))
                except project.CatalogError:
                    return self.send({"error": "catalog"}, 500)
                except subprocess.CalledProcessError:
                    return self.send({}, 409)
                return self.send(blob, mime="application/zip")
            if self.path == "/api/session":
                key = session_id(payload)
                if not key or payload.get("action") not in ("status", "end"):
                    return self.send({}, 400)
                if payload["action"] == "end":
                    self.server.sessions.end(key)
                return self.send(self.server.sessions.status(key))
            if payload.get("mode") == "docker":
                return self.docker_run(payload)
            result = simulate(self.server.cli, self.server.data, payload)
        except (ValueError, RecursionError):
            return self.send({}, 400)
        except (subprocess.TimeoutExpired, TimeoutError):
            return self.send({}, 504)
        except OSError:
            return self.send({}, 500)
        finally:
            self.server.slots.release()
        self.send(result)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, help="Existing Codel executable (builds from source by default)")
    parser.add_argument("--port", type=int, default=4173)
    args = parser.parse_args()
    executable = args.cli.resolve() if args.cli else build()
    with handle_termination(), Server(args.port, executable, catalog(executable)) as server:
        print(f"Codel Playground: http://127.0.0.1:{server.server_port}", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
