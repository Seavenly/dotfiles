#!/usr/bin/env python3
"""Check the HQ connection's schema fast path and concurrent first use."""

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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        verify_warm(root / "warm")
        verify_concurrent(root / "concurrent")
        verify_rollback(root / "interruption")
