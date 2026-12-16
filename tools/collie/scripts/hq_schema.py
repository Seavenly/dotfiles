"""Apply HQ schema statements within the caller's migration transaction."""

import sqlite3


# Increment when adding a table, index, column or data migration.
VERSION = 11


def checked_version(db):
    version = db.execute("PRAGMA user_version").fetchone()[0]
    if version > VERSION:
        raise ValueError(
            f"HQ database version {version} is newer than supported version {VERSION}. "
            "Update Collie HQ and its modules before using this database."
        )
    return version


def apply(db, script):
    pending = ""
    for line in script.splitlines(keepends=True):
        pending += line
        if sqlite3.complete_statement(pending):
            db.execute(pending)
            pending = ""
    if pending.strip():
        raise ValueError("Incomplete HQ schema statement.")
