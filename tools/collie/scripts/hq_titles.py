"""A Claude conversation's own name for itself, which HQ follows while nobody has named the
session: Claude Code writes `ai-title` records to its transcript as the conversation
develops, and `custom-title` when renamed with /rename."""
import json
import os
from pathlib import Path

TAIL_BYTES = 512 * 1024
LIMIT = 128


def from_transcript(text):
    """The latest title in transcript text: a /rename over Claude's own, else None."""
    custom = ai = None
    for line in text.splitlines():
        if '-title"' not in line:
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if not isinstance(record, dict):
            continue
        if record.get("type") == "custom-title" and isinstance(record.get("customTitle"), str):
            custom = record["customTitle"]
        elif record.get("type") == "ai-title" and isinstance(record.get("aiTitle"), str):
            ai = record["aiTitle"]
    title = " ".join((custom or ai or "").split())[:LIMIT]
    if not title or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in title):
        return None
    return title


def read(path):
    """The title in the tail of the transcript at `path`, or None."""
    try:
        with open(path, "rb") as handle:
            handle.seek(0, os.SEEK_END)
            size = handle.tell()
            handle.seek(max(0, size - TAIL_BYTES))
            return from_transcript(handle.read().decode("utf-8", "replace"))
    except OSError:
        return None


def default_title(provider, cwd):
    """The name a session gets when nothing names it: "Claude · ffs-app"."""
    return f"{provider.capitalize()} · {Path(cwd).name}"[:LIMIT]


def follow(db, provider, conversation, title):
    """Name the live session after `title` unless someone named it: the user (in Collie or
    with collie-hq rename) or its launch. Returns whether the name changed."""
    if not title:
        return False
    row = db.execute("""
        SELECT id, title, cwd, title_user_set, title_auto FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND archived_at IS NULL
    """, (provider, conversation)).fetchone()
    if row is None or row["title_user_set"] or row["title"] == title:
        return False
    if not row["title_auto"] and row["title"] != default_title(provider, row["cwd"]):
        return False
    db.execute("UPDATE agent_sessions SET title = ?, title_auto = 1 WHERE id = ?", (title, row["id"]))
    return True
