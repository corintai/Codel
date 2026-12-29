"""Run with CODEL_TEST_NEO4J=1 and a built CLI. Never writes to a supplied database."""
import json
import os
from pathlib import Path
import signal
import subprocess
from tempfile import TemporaryDirectory
import unittest

from examples.test import scenario_graph
from examples.test.resources import handle_termination

ROOT = Path(__file__).resolve().parents[2]
CLI = os.environ.get("CODEL_BIN", str(ROOT / "target/debug/codel"))


def load_tests(loader, suite, pattern):
    # The integration job selects this file explicitly. Keep local discovery Docker-free.
    if pattern == "test*.py" and os.environ.get("CODEL_TEST_NEO4J") != "1":
        return unittest.TestSuite()
    return suite


@unittest.skipUnless(os.environ.get("CODEL_TEST_NEO4J") == "1", "requires Docker and a built CLI")
class Neo4jTests(unittest.TestCase):
    def test_interrupt_during_startup_removes_owned_container(self):
        from unittest.mock import patch

        def interrupt(*args, **kwargs):
            signal.raise_signal(signal.SIGTERM)

        created = []
        original = scenario_graph.container

        def launch(*args, **kwargs):
            result = original(*args, **kwargs)
            created.append(result[0])
            return result

        with patch.object(scenario_graph, "container", launch), \
                patch.object(scenario_graph, "wait_for_service", interrupt), \
                self.assertRaises(KeyboardInterrupt), handle_termination(), scenario_graph.database(True):
            self.fail("interrupted startup must not yield")
        self.assertEqual(len(created), 1)
        self.assertNotEqual(subprocess.run(["docker", "inspect", created[0]], capture_output=True).returncode, 0)

    def test_traversal_and_cleanup(self):
        with handle_termination(), TemporaryDirectory() as temp:
            folder = Path(temp)
            policy = folder / "policy"
            policy.mkdir()
            (policy / "input-schema.yaml").write_text(
                "name: demo\nfields: {node: {type: INTEGER, required: true}}\n")
            binding = folder / "resources.json"
            provider = {
                "id": "network", "type": "graph", "driver": "neo4j", "database": "neo4j",
                "url": "${CORINT_SCENARIO_NEO4J_URL}", "username": "${CORINT_SCENARIO_NEO4J_USERNAME}",
                "password": "${CORINT_SCENARIO_NEO4J_PASSWORD}",
                "mappings": {"links": {"start_label": "Account", "start_field": "id",
                                       "relationship": "LINK", "target_label": "Hit", "target_field": "id"}},
                "graphs": {"links": {"description": "test traversal", "relation": "linked",
                                     "target": "hit", "max_hops": 3,
                                     "start": {"type": "INTEGER", "description": "ID"}}},
            }

            def execute(node, hops, limit=20):
                provider["max_count"] = limit
                binding.write_text(json.dumps({"provider": [provider]}))
                (policy / "request.json").write_text(json.dumps({"node": node}))
                (policy / "registry.yaml").write_text("""codel: "0.1"
registry: [{pipeline: check, when: "true"}]
pipeline:
  id: check
  step:
    - {id: lookup, graph: links, start: facts.node, hops: HOPS, next: end}
  decision:
    - when:
        all:
          - results.lookup.status == "COMPLETED"
          - graph.lookup.complete
      results:
        outcome: PASS
        set:
          count: "${graph.lookup.count}"
    - default: true
      results: {outcome: REVIEW}
""".replace("HOPS", str(hops)))
                proc = subprocess.run([CLI, "execute", "-p", policy, "--resources", binding, "--no-daemon"],
                                      env=env, text=True, capture_output=True, timeout=15)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                return json.loads(proc.stdout)

            with scenario_graph.database(True) as db:
                env = dict(os.environ, **db.env, CODEL_HOME=temp, CODEL_NO_DAEMON="1")
                cid = db.cid
                subprocess.run(db.command, env=db.shell_env, check=True, capture_output=True,
                               timeout=30, text=True, input="""CREATE (a:Account:Hit {id:1}),
(b {id:2}), (c {id:3}), (d:Hit {id:4}), (e:Hit {id:5}), (f:Hit {id:6}),
(a)-[:LINK]->(b), (a)-[:LINK]->(c), (b)-[:LINK]->(d), (c)-[:LINK]->(d),
(b)-[:LINK]->(a), (d)-[:LINK]->(e), (f)-[:LINK]->(a);
""")
                for node, depth, count in [(1, 1, 0), (1, 2, 1), (1, 3, 2), (77, 2, 0)]:
                    self.assertEqual(execute(node, depth), {"outcome": "PASS", "set": {"count": count}})
                self.assertEqual(execute(1, 3, limit=1), {"outcome": "REVIEW"})
                db.seed("fraud", "restricted_account_links")
                self.assertEqual(execute(1, 3)["set"]["count"], 0)
            self.assertNotEqual(subprocess.run(["docker", "inspect", cid], capture_output=True).returncode, 0)


if __name__ == "__main__":
    unittest.main()
