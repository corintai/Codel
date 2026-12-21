"""One private Bolt endpoint for an examples run. Only its container ID may receive data."""
from contextlib import ExitStack, contextmanager
from pathlib import Path
import os
import re
import secrets
import subprocess

if __package__:
    from .resources import container, wait_for_service
else:
    from resources import container, wait_for_service

URL = "CORINT_SCENARIO_NEO4J_URL"
USER = "CORINT_SCENARIO_NEO4J_USERNAME"
PASSWORD = "CORINT_SCENARIO_NEO4J_PASSWORD"
IMAGE = "neo4j:5.26-community@sha256:1d8d184679210c332c1ce719bc6b4d17dbed03ee80c419d0c10296fe6ecf3fd5"


class GraphFixture:
    def __init__(self, cid, host, password):
        self.cid = cid
        self.env = {URL: "bolt://" + host, USER: "neo4j", PASSWORD: password}
        self.command = ["docker", "exec", "-i", "-e", "NEO4J_PASSWORD", cid, "cypher-shell",
                        "-a", "bolt://127.0.0.1:7687", "-u", "neo4j", "-d", "neo4j", "--fail-fast"]
        self.shell_env = {**os.environ, "NEO4J_PASSWORD": password}

    def seed(self, domain, graph):
        if domain not in ("fraud", "risk", "security", "agent-governance") or not isinstance(graph, str) \
                or not re.fullmatch("[a-z][a-z0-9_]*", graph):
            raise ValueError("Unknown Neo4j fixture.")
        path = Path(__file__).resolve().parent / domain / "neo4j" / (graph + ".cypher")
        if path.resolve() != path or not path.is_file():
            raise ValueError("Missing or unsafe Neo4j fixture.")
        # Only run against the container we created. Never accept a host URL for writes.
        script = "MATCH (n) DETACH DELETE n;\n" + path.read_text(encoding="utf-8")
        result = subprocess.run(self.command, input=script, env=self.shell_env, text=True,
                                capture_output=True, timeout=45)
        if result.returncode:
            raise RuntimeError(f"Neo4j fixture import failed for {domain}/{graph}.")


@contextmanager
def database(enabled, *, host_port="", password=None):
    if not enabled:
        yield None
        return
    password = password or secrets.token_hex(16)
    with ExitStack() as stack:
        cid, host = container(stack, IMAGE, 7687, {
            "NEO4J_AUTH": "neo4j/" + password,
            "NEO4J_server_memory_heap_initial__size": "256m",
            "NEO4J_server_memory_heap_max__size": "512m",
            "NEO4J_server_memory_pagecache_size": "128m",
            "NEO4J_server_http_enabled": "false",
            "NEO4J_db_transaction_timeout": "15s",
        }, host_port)
        fixture = GraphFixture(cid, host, password)
        wait_for_service("Neo4j Bolt startup timed out", [*fixture.command, "RETURN 1;"], 120,
                         env=fixture.shell_env, stdin=subprocess.DEVNULL)
        yield fixture
