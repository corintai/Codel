"""External example runners own this database. The CLI only reads the bound resources."""
from contextlib import closing, contextmanager
import fcntl
from pathlib import Path
import sqlite3


def reset_tables(path):
    """Only drop objects in a database created and marked by this fixture runner."""
    if path.is_symlink() or (path.exists() and (not path.is_file() or path.stat().st_nlink != 1)):
        raise RuntimeError("Expected a dedicated, regular test database")
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("BEGIN IMMEDIATE")
        objects = db.execute("""
            SELECT type, name FROM sqlite_master
            WHERE type IN ('view', 'table') AND name NOT GLOB 'sqlite_*'
            ORDER BY type DESC
        """).fetchall()
        owner = db.execute("PRAGMA application_id").fetchone()[0]
        if owner != 0x43545354:
            if owner or objects:
                raise RuntimeError("Refusing to clear an unrecognized database")
            db.execute("PRAGMA application_id=0x43545354")
        for kind, name in objects:
            quoted = name.replace('"', '""')
            db.execute(f'DROP {kind} "{quoted}"')


@contextmanager
def fixture_directory():
    directory = Path(__file__).resolve().parents[2] / "target/example-tests"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    if directory.is_symlink():
        raise RuntimeError("Expected a dedicated test directory")
    with (directory / "run.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        database = directory / "scenario.sqlite"
        state = directory / "quota.sqlite"
        reset_tables(database)
        reset_tables(state)
        try:
            yield directory
        finally:
            try:
                reset_tables(database)
            finally:
                reset_tables(state)
