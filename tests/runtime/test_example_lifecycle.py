"""Fault injection for the public menu, subprocesses and resource cleanup."""
from contextlib import ExitStack, closing, redirect_stderr, redirect_stdout
import io
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from examples.quickstart import main as tour
from examples.test import fixtures, run, resources, scenario_databases as db


class ScenarioControls(unittest.TestCase):
    def test_invalid_group_and_legacy_flags_cannot_provision_or_connect(self):
        for args in (["test", "-p", "fraud", "--group", "card_velocity", "--group", "typo", "--configured"],
                     ["test", "-p", "fraud", "--case", "unknown"],
                     ["test", "-p", "fraud", "--group", "city_payment", "--case", "unknown"],
                     ["test", "--external"], ["execute", "-p", "risk", "--configured"],
                     ["explain", "-p", "risk", "--external"], ["execute", "-p", "risk", "--docker"]):
            with patch("sys.argv", ["run.py", *args]), patch.object(db, "configuration") as config, \
                    patch.object(db, "databases") as manager, patch("subprocess.run") as cli, \
                    redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
                run.main()
            self.assertEqual(error.exception.code, 2)
            config.assert_not_called()
            manager.assert_not_called()
            cli.assert_not_called()

    def test_local_environment_excludes_ambient_servers_and_bypasses_loopback(self):
        with tempfile.TemporaryDirectory() as temp, \
                patch.dict(os.environ, {db.MYSQL: "unused", "NO_PROXY": "example.test", "no_proxy": "other.test"}), \
                run.providers(Path(temp)) as env:
            self.assertNotIn(db.MYSQL, env)
            self.assertEqual(env["NO_PROXY"], env["no_proxy"])
            self.assertEqual(set(env["NO_PROXY"].split(",")), {"example.test", "other.test", "localhost", "127.0.0.1"})

    def test_plan_detects_moved_or_missing_dependency_and_renamed_local_variable(self):
        endpoint = dict(id="scenario_sqlite", type="sql", driver="sqlite", field="url",
                        variable="MY_NEW_URL", delivery_only=False)
        with patch("subprocess.check_output", return_value=json.dumps({"endpoints": [endpoint]})), \
                self.assertRaisesRegex(ValueError, "MY_NEW_URL"):
            run.check_resources("cli", "risk")
        endpoint.update(id="bureau_mysql", driver="mysql", variable=db.MYSQL, sources=["reports"])
        with patch("subprocess.check_output", side_effect=[json.dumps({"endpoints": [endpoint]}),
                                                           '{"impact":["pipeline.underwrite"]}']), \
                self.assertRaisesRegex(ValueError, "underwrite"):
            run.check_resources("cli", "risk")
        self.assertEqual(db.required([{"requires_env": [db.MYSQL, db.POSTGRES]}, {"requires_env": db.MYSQL}]),
                         [db.MYSQL, db.POSTGRES])

    def test_nested_booleans_and_numeric_fields(self):
        for name, value in (("set", {"n": 1}), ("actions", [{"params": {"n": 1}}]), ("reasons", [1])):
            expected = {"outcome": "OK", name: value}
            actual = json.loads(json.dumps(expected).replace("1", "true"))
            self.assertFalse(run.matches(actual, expected))
            self.assertFalse(run.matches(expected, actual))
        expected = {"outcome": "OK", "set": {"n": 30}}
        self.assertTrue(run.matches({"outcome": "OK", "set": {"n": 30.0}}, expected))
        self.assertFalse(run.matches({"outcome": "OK", "set": {"n": 30.0, "extra": 2}}, expected))

    def test_mismatch_survives_quit_eof_and_back(self):
        results = [{"result": {"Ok": {"outcome": "WRONG"}}}] * len(run.groups("risk")[0]["examples"])
        for end in (["q"], [EOFError()], ["0", "0", "0"]):
            with patch("builtins.input", side_effect=["1", "1", *end]), redirect_stdout(io.StringIO()), \
                    patch("sys.argv", ["quickstart.sh", "--cli", "/fake"]), patch.object(tour, "check_resources"), \
                    patch.object(tour, "source", return_value=run.ROOT / "policy"), \
                    patch.object(tour, "explain", return_value=results):
                self.assertEqual(tour.main(), 1)

    def test_dependency_and_timeout_messages(self):
        with patch("shutil.which", return_value=None), self.assertRaisesRegex(RuntimeError, "psql"):
            db.check_tools([db.POSTGRES], False)
        with patch.dict(os.environ, {"PGSSLMODE": "verify-full"}), patch("shutil.which", return_value="psql"), \
                self.assertRaisesRegex(ValueError, "TLS"):
            db.check_tools([db.POSTGRES], True)
        with patch("sys.argv", ["quickstart.sh", "--cli", "/fake", "--all"]), \
                patch.object(tour, "check_resources", side_effect=subprocess.TimeoutExpired(["psql"], 30)), \
                redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()) as errors:
            self.assertEqual(tour.main(), 1)
            self.assertIn("timed out", errors.getvalue())
            self.assertNotIn("Traceback", errors.getvalue())

    def test_ci_values(self):
        with patch("sys.stdin.isatty", return_value=True), redirect_stdout(io.StringIO()), \
                patch("getpass.getpass", return_value="postgres://test@127.0.0.1/db") as prompt:
            for token in ("false", "0", "no"):
                with patch.dict(os.environ, {"CI": token}, clear=True):
                    self.assertTrue(db.configuration([db.POSTGRES], True))
            with patch.dict(os.environ, {"CI": "true"}, clear=True), self.assertRaises(ValueError):
                db.configuration([db.POSTGRES], True)
            self.assertEqual(prompt.call_count, 3)


class Lifecycle(unittest.TestCase):
    def test_reusable_sqlite_fixture_files_preserve_identity_and_refuse_foreign_data(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "scenario.sqlite"
            fixtures.reset_tables(path)
            inode = path.stat().st_ino
            with closing(sqlite3.connect(path)) as db:
                db.executescript("CREATE TABLE example(n); CREATE VIEW examples AS SELECT n FROM example;")
                fixtures.reset_tables(path)
                self.assertEqual(path.stat().st_ino, inode)
                self.assertEqual(db.execute("SELECT count(*) FROM sqlite_master").fetchone()[0], 0)
                db.executescript("PRAGMA application_id=0; CREATE TABLE user_data(n); INSERT INTO user_data VALUES(5);")
                with self.assertRaisesRegex(RuntimeError, "unrecognized"):
                    fixtures.reset_tables(path)
                self.assertEqual(db.execute("SELECT n FROM user_data").fetchone()[0], 5)


    urls = {db.POSTGRES: "postgres://test:dummy@localhost/base", db.MYSQL: "mysql://test:dummy@localhost/base"}

    def test_retry_probe_but_never_repeat_unacknowledged_create(self):
        timeout = subprocess.TimeoutExpired(["psql"], 5)
        with patch.object(db, "container", return_value=("test", "localhost:5432")), patch("time.sleep"), \
                patch.object(db, "sql", side_effect=[timeout, True]) as sql:
            db.disposable(None, db.POSTGRES)
            self.assertEqual(sql.call_count, 2)
        with patch.object(db, "sql", side_effect=timeout) as sql, \
                self.assertRaisesRegex(RuntimeError, "uncertain.*codel_test_") as error, \
                db.databases([db.POSTGRES], self.urls):
            self.fail()
        self.assertNotIn("dummy", str(error.exception))
        self.assertEqual(sql.call_count, 1)

    def test_busy_retry_and_multiple_teardown_errors(self):
        with patch.object(db, "sql", side_effect=[True, True, db.DatabaseBusy(), True]) as sql, \
                patch("time.sleep"), db.databases([db.POSTGRES], self.urls):
            pass
        self.assertEqual(sql.call_args_list[-1], sql.call_args_list[-2])
        with patch.object(db, "sql", side_effect=[True] * 4 + [False, False]), \
                self.assertRaises(RuntimeError) as caught, db.databases(self.urls, self.urls):
            raise SystemExit("original test failed")
        message = str(caught.exception)
        for text in ("original test failed", db.MYSQL, db.POSTGRES):
            self.assertIn(text, message)
        self.assertNotIn("dummy", message)

    def test_first_interrupt_during_cleanup_preserves_earlier_failures(self):
        def interrupt():
            with resources.defer_interrupts():
                signal.raise_signal(signal.SIGINT)

        def fail():
            raise RuntimeError("temporary database codel_test_owned remains")

        with resources.handle_termination(), self.assertRaises(RuntimeError) as caught, db.fixture_stack() as stack:
            stack.callback(interrupt)
            stack.callback(fail)
            raise SystemExit("case failed")
        self.assertIn("case failed", str(caught.exception))
        self.assertIn("codel_test_owned", str(caught.exception))
        with resources.handle_termination(), self.assertRaises(KeyboardInterrupt), db.fixture_stack() as stack:
            stack.callback(interrupt)

    def test_service_probe_recovers_and_respects_deadline(self):
        timeout = subprocess.TimeoutExpired(["probe"], 10)
        with patch("time.sleep"), patch("subprocess.run", side_effect=[
                timeout, subprocess.CompletedProcess([], 0)]) as probe:
            resources.wait_for_service("state", ["probe"], 60)
            self.assertEqual(probe.call_count, 2)
        with patch("time.monotonic", side_effect=[0, 59, 60, 60]), patch("time.sleep"), \
                patch("subprocess.run", side_effect=timeout) as probe, self.assertRaisesRegex(TimeoutError, "state"):
            resources.wait_for_service("state", ["probe"], 60)
        self.assertEqual(probe.call_args.kwargs["timeout"], 1)

    def test_cancel_shell_runs_exit_trap_and_stops_its_process_group(self):
        with tempfile.TemporaryDirectory() as tmp:
            marker = Path(tmp) / "cleaned"
            script = """
trap 'touch "$MARKER"' EXIT
trap 'exit 143' TERM
sleep 20 &
kill -TERM "$PPID"
wait
"""
            with patch("os.killpg", wraps=os.killpg) as terminate, self.assertRaises(KeyboardInterrupt):
                resources.run_job(["bash", "-c", script], env=dict(os.environ, MARKER=str(marker)))
            self.assertTrue(marker.exists())
            self.assertEqual([call.args[1] for call in terminate.call_args_list], [signal.SIGTERM, signal.SIGKILL])

    def test_ambiguous_container_requires_id_and_ownership_label(self):
        for label, expected in [("owned", 1), ("foreign", 0)]:
            inspect = subprocess.CompletedProcess([], 0, "a" * 64 + " " + label)
            with patch("secrets.token_hex", return_value="owned"), patch("subprocess.run", return_value=inspect), \
                    patch("subprocess.check_output", side_effect=subprocess.TimeoutExpired(["docker"], 30)), \
                    patch.object(resources, "_remove") as remove, self.assertRaises(RuntimeError), ExitStack() as stack:
                resources.container(stack, "image", 1234, {})
            self.assertEqual(remove.call_count, expected)

    def test_signal_cleanup_and_repeated_interrupt(self):
        # Send TERM to the parent, then INT during each slow rm. No real Docker is used.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            docker = root / "docker"
            docker.write_text("""#!/bin/sh
echo "$1" >> "$LOG"
case "$1" in
 run) printf '%064d\\n' 1 ;;
 port) echo '127.0.0.1:1234' ;;
 exec) exit 1 ;;
 rm) kill -INT "$PPID"; /bin/sleep 0.35; echo removed >> "$LOG" ;;
esac
""")
            docker.chmod(0o700)
            log = root / "log"
            cmd = [sys.executable, "-B", "-c", """
import os,sys
from examples.test.resources import run_job
try:
    run_job([sys.executable, "-B", "tests/runtime/state_databases.py"])
except KeyboardInterrupt:
    sys.exit(130)
"""]
            with subprocess.Popen(cmd, env=dict(os.environ, PATH=tmp, LOG=str(log)),
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True) as proc:
                try:
                    for _ in range(250):
                        if log.exists() and "exec" in log.read_text():
                            break
                        time.sleep(.02)
                    else:
                        self.fail("State containers did not start")
                    proc.send_signal(signal.SIGTERM)
                    self.assertEqual(proc.wait(timeout=10), 130, proc.stderr.read())
                finally:
                    if proc.poll() is None:
                        proc.kill()
            self.assertEqual(log.read_text().splitlines().count("removed"), 2)
