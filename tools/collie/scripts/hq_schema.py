"""Apply HQ schema statements within the caller's migration transaction."""

import sqlite3


# Increment when adding a table, index, column or data migration.
VERSION = 10


def apply(db, script):
    pending = ""
    for line in script.splitlines(keepends=True):
        pending += line
        if sqlite3.complete_statement(pending):
            db.execute(pending)
            pending = ""
    if pending.strip():
        raise ValueError("Incomplete HQ schema statement.")
