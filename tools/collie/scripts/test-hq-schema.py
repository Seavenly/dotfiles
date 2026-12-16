#!/usr/bin/env python3
"""Check the HQ connection's schema fast path and concurrent first use."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import runpy
import sqlite3
import tempfile
from unittest.mock import patch

host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")


def verify_warm(root):
    with host["open_db"](root):
        pass
    with closing(sqlite3.connect(root / "attention.sqlite3")) as db:
        db.row_factory = sqlite3.Row
        statements = []
        db.set_trace_callback(statements.append)
        host["initialize_db"](db)
        assert statements == ["PRAGMA user_version"], statements
    print("PASS a warm HQ connection checks the schema version once")


def verify_newer(root):
    root.mkdir()
    path = root / "attention.sqlite3"
    newer = host["hq_schema"].VERSION + 1
    with closing(sqlite3.connect(path)) as db:
        db.execute(f"PRAGMA user_version = {newer}")
        db.execute("CREATE TABLE future (id INTEGER PRIMARY KEY)")
    original = path.read_bytes()
    try:
        with host["open_db"](root):
            raise AssertionError("An older host opened a newer database for writes")
    except ValueError as error:
        assert str(newer) in str(error) and "Update Collie HQ" in str(error)
    assert original == path.read_bytes()
    print("PASS older HQ refuses newer state without changing the database")


def verify_concurrent(root):
    def record(number):
        with host["open_db"](root) as db:
            db.execute("INSERT INTO task_links VALUES (?, 'fixture', ?, '', 0)",
                       (str(number), f"https://example.test/{number}"))

    with ThreadPoolExecutor(max_workers=12) as pool:
        list(pool.map(record, range(24)))
    with host["open_db"](root) as db:
        assert db.execute("SELECT count(*) FROM task_links").fetchone()[0] == 24
        assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    print("PASS concurrent first HQ connections share one complete schema")


def verify_rollback(root):
    # Simulate an interrupted late migration and retry on a new connection.
    with patch.object(host["hq_archive"], "migrate", side_effect=RuntimeError("fixture interruption")):
        try:
            with host["open_db"](root):
                raise AssertionError("The whole schema must be ready before the connection is handed over")
        except RuntimeError as error:
            assert str(error) == "fixture interruption"
    with closing(sqlite3.connect(root / "attention.sqlite3")) as db:
        assert db.execute("PRAGMA user_version").fetchone()[0] == 0
        assert not db.execute("SELECT name FROM sqlite_master WHERE type = 'table'").fetchall()
    with host["open_db"](root) as db:
        assert db.execute("SELECT count(*) FROM active_questions").fetchone()[0] == 0
    print("PASS an interrupted migration rolls back and can be retried")


def verify_copy(source):
    """Exercise a real upgrade without writing state or exposing any user records."""
    def table_counts(db):
        names = db.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        return {name: db.execute('SELECT count(*) FROM "' + name.replace('"', '""') + '"').fetchone()[0]
                for (name,) in names}

    with closing(sqlite3.connect(":memory:")) as copy:
        copy.row_factory = sqlite3.Row
        with closing(sqlite3.connect(source.resolve().as_uri() + "?mode=ro", uri=True)) as live:
            live.backup(copy)
        version = host["hq_schema"].checked_version(copy)
        before = table_counts(copy)
        host["initialize_db"](copy)
        host["initialize_db"](copy)
        updated = copy.execute("PRAGMA user_version").fetchone()[0]
        if updated != host["hq_schema"].VERSION:
            raise RuntimeError("Schema upgrade did not reach the expected version.")
        if copy.execute("PRAGMA integrity_check").fetchone()[0] != "ok" or copy.execute(
                "PRAGMA foreign_key_check").fetchone():
            raise RuntimeError("The upgraded copy failed database integrity checks.")
        after = table_counts(copy)
        if any(after.get(name, -1) < count for name, count in before.items()):
            raise RuntimeError("An existing table lost rows in the copy. Review migrations before upgrading.")
        print(f"PASS in-memory HQ upgrade from {version} to {updated} with {len(before)} existing tables")


def verify_read_only(root):
    source = root / "fixture.sqlite3"
    with closing(sqlite3.connect(source)) as db:
        db.execute("CREATE TABLE fixture (id INTEGER PRIMARY KEY)")
        db.execute("INSERT INTO fixture DEFAULT VALUES")
        db.commit()
    original = source.read_bytes()
    verify_copy(source)
    assert source.read_bytes() == original
    missing = root / "absent.sqlite3"
    try:
        verify_copy(missing)
    except sqlite3.OperationalError:
        assert not missing.exists()
    else:
        raise AssertionError("A missing source should fail the check")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-copy", type=Path, help="Also test migration on an in-memory copy of an HQ database")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        verify_warm(root / "warm")
        verify_newer(root / "newer")
        verify_concurrent(root / "concurrent")
        verify_rollback(root / "interruption")
        verify_read_only(root)
    if args.check_copy:
        verify_copy(args.check_copy)
