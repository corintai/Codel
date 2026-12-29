"""Contract for per-scenario configuration, setup and teardown without live servers."""
from contextlib import redirect_stdout
import io
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

from examples.test import scenario_databases as db
from examples.test.run import groups


class BindingTests(unittest.TestCase):
    url = "postgres://tester:secret@localhost:5432/keep"

    def test_redis_and_clickhouse_never_use_supplied_servers(self):
        keys = [db.REDIS, db.CLICKHOUSE]
        supplied = dict.fromkeys(keys, self.url)
        self.assertEqual(db.prerequisites(keys, True), {"docker"})
        with patch.dict(os.environ, supplied), patch.object(db, "isolated") as remote, \
                patch.object(db, "redis_fixture", return_value="local-redis") as redis, \
                patch.object(db, "disposable", return_value=("local-clickhouse", ([], {}))) as launch, \
                patch.object(db, "sql", return_value=True):
            self.assertEqual(db.configuration(keys, False), {})
            with db.databases(keys, supplied) as urls:
                self.assertEqual(urls, {db.REDIS: "local-redis", db.CLICKHOUSE: "local-clickhouse"})
            remote.assert_not_called()
            redis.assert_called_once()
            self.assertEqual(launch.call_args.args[1], db.CLICKHOUSE)

    def test_disposable_risingwave_uses_memory_in_both_suites(self):
        with patch.object(sys, "path", [str(Path(__file__).resolve().parent), *sys.path]):
            import events

        for module, start in [(db, lambda: db.disposable(None, db.RISINGWAVE)),
                              (events, lambda: events.run("risingwave"))]:
            with self.subTest(module=module.__name__), patch.object(
                module, "container", side_effect=RuntimeError("stop before Docker")
            ) as launch:
                with self.assertRaisesRegex(RuntimeError, "stop before Docker"):
                    start()
                self.assertEqual(launch.call_args.args[3]["RW_SINGLE_NODE_IN_MEMORY"], "true")

    def test_only_selected_keys_are_requested_and_not_saved(self):
        selected = [g for g in groups("fraud") if g["pipeline"] in ("card_velocity", "transfer")]
        keys = db.required(selected)
        self.assertEqual(keys, [db.POSTGRES])
        output = io.StringIO()
        with patch.dict(os.environ, {db.POSTGRES: " "}, clear=True), redirect_stdout(output), \
                patch.object(sys.stdin, "isatty", return_value=True), \
                patch("getpass.getpass", return_value=self.url) as prompt:
            self.assertEqual(db.configuration(keys, True), {db.POSTGRES: self.url})
            self.assertEqual(os.environ[db.POSTGRES], " ")
            prompt.assert_called_once()
        self.assertNotIn("secret", output.getvalue())

    def test_batch_never_prompts_or_falls_back_to_real_servers(self):
        with patch.dict(os.environ, {}, clear=True), patch("getpass.getpass") as prompt:
            with self.assertRaisesRegex(ValueError, db.POSTGRES):
                db.configuration([db.POSTGRES], False)
            with patch.object(sys.stdin, "isatty", return_value=False), self.assertRaises(ValueError):
                db.configuration([db.POSTGRES], True)
            prompt.assert_not_called()
        for url in [self.url + "?dbname=keep", "mysql://tester:secret@db/keep", "invalid"]:
            with self.assertRaises(ValueError) as error:
                db.connection(db.POSTGRES, url)
            self.assertNotIn("secret", str(error.exception))

    def test_seed_and_cleanup_even_on_interrupt(self):
        for interrupt in (False, True):
            with patch.object(db, "sql", return_value=True) as sql:
                try:
                    with db.databases([db.POSTGRES], {db.POSTGRES: self.url}) as urls:
                        name = urls[db.POSTGRES].split("/")[-1]
                        self.assertRegex(name, "^codel_test_[a-f0-9]{24}$")
                        if interrupt:
                            raise KeyboardInterrupt
                except KeyboardInterrupt:
                    self.assertTrue(interrupt)
                create, seed, drop = [call.args for call in sql.call_args_list]
                self.assertEqual(create[1], f"CREATE DATABASE {name};")
                self.assertEqual(seed[0][1]["PGDATABASE"], name)
                self.assertIn("CREATE VIEW", seed[1])
                self.assertEqual(drop[1], f"DROP DATABASE {name};")
                self.assertNotIn("secret", str(create[0][0]))

    def test_never_drop_on_collision_and_cleanup_after_bad_seed(self):
        with patch.object(db, "sql", return_value=False) as sql:
            with self.assertRaisesRegex(RuntimeError, "Cannot create"), db.databases(
                    [db.POSTGRES], {db.POSTGRES: self.url}):
                self.fail()
            self.assertEqual(sql.call_count, 1)
        with patch.object(db, "sql", side_effect=[True, False, True]) as sql:
            with self.assertRaisesRegex(RuntimeError, "generate test data"), db.databases(
                    [db.POSTGRES], {db.POSTGRES: self.url}):
                self.fail()
            self.assertTrue(sql.call_args.args[1].startswith("DROP DATABASE codel_test_"))

    def test_cleanup_failure_is_visible(self):
        with patch.object(db, "sql", side_effect=[True, True, False]), \
                self.assertRaisesRegex(RuntimeError, "Cleanup failed.*codel_test_"):
            with db.databases([db.POSTGRES], {db.POSTGRES: self.url}):
                pass

    def test_docker_ignores_ambient_urls_and_uses_one_server(self):
        with patch.dict(os.environ, {db.POSTGRES: self.url}), \
                patch.object(db, "disposable", return_value=("temporary", ([], {}))) as start, \
                patch.object(db, "sql", return_value=True):
            with db.databases([db.POSTGRES, db.POSTGRES]) as urls:
                self.assertEqual(urls, {db.POSTGRES: "temporary"})
            start.assert_called_once()
            self.assertEqual(start.call_args.args[1], db.POSTGRES)
