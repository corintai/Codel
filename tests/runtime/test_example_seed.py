"""Regression checks for the persistent SQLite database used by Decision demos."""
from pathlib import Path
import runpy
from contextlib import closing
import sqlite3
import tempfile
import unittest


class ExampleSeedTest(unittest.TestCase):
    def test_purchase_balance_counts_only_pending_holds_for_that_budget(self):
        seed = runpy.run_path(str(Path(__file__).resolve().parents[2] / "examples/test/mock.py"))["seed"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            seed(root)
            with closing(sqlite3.connect(root / "scenario.sqlite")) as db, db:
                def balance(budget_id):
                    return db.execute(
                        "SELECT available_cents FROM purchase_balances WHERE budget_id = ?",
                        (budget_id,),
                    ).fetchone()

                self.assertEqual(balance("project_8"), (500000 - 320000 - 30000,))
                self.assertEqual(balance("project_new"), (150000,))
                self.assertIsNone(balance("unknown"))

    def test_restart_refreshes_transfer_view_and_keeps_events(self):
        seed = runpy.run_path(str(Path(__file__).resolve().parents[2] / "examples/test/mock.py"))["seed"]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            seed(root)
            with closing(sqlite3.connect(root / "scenario.sqlite")) as db, db:
                db.executescript("""
                    DROP VIEW transfers;
                    CREATE VIEW transfers AS SELECT subject FROM transfer_events;
                    INSERT INTO transfer_events VALUES ('extra', 240, 50, 'x', 'settled');
                """)
                seed(root)
                self.assertEqual(db.execute("""
                    SELECT amount, recorded_at - occurred_at
                    FROM transfers WHERE subject = 'extra'
                """).fetchall(), [(50, 60)])


if __name__ == "__main__":
    unittest.main()
