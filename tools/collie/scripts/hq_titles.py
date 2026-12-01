"""The names Claude and Codex give a conversation, which HQ carries to its session.

Two kinds, treated differently:

- A name someone chose: /rename in Claude (`custom-title` in its transcript), or a rename
  in Collie or with `collie-hq rename`. The latest choice wins; a choice made in Claude
  before HQ saw it doesn't undo one made in Collie since.
- A suggested name: Claude's `ai-title`, which it refines as the conversation goes, and
  Codex's `thread_name` in its session index, which holds both /rename and Codex's own
  titles without saying which. A suggestion names a session only while nobody has chosen a
  name: while it still has the default name, or one it took from an earlier suggestion.
  A name its launch gave ("Review owner/repo#7") stays too.
"""
import json
import os
from pathlib import Path

TAIL_BYTES = 512 * 1024
INDEX_BYTES = 4 * 1024 * 1024
LIMIT = 128


def clean(value):
    if not isinstance(value, str):
        return None
    title = " ".join(value.split())[:LIMIT]
    if not title or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in title):
        return None
    return title


def from_transcript(text):
    """The latest chosen and suggested names in Claude transcript text, each or None."""
    chosen = suggested = None
    for line in text.splitlines():
        if '-title"' not in line:
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if not isinstance(record, dict):
            continue
        if record.get("type") == "custom-title":
            chosen = clean(record.get("customTitle")) or chosen
        elif record.get("type") == "ai-title":
            suggested = clean(record.get("aiTitle")) or suggested
    return chosen, suggested


def claude_names(path):
    """The chosen and suggested names in the tail of a Claude transcript."""
    try:
        with open(path, "rb") as handle:
            handle.seek(0, os.SEEK_END)
            size = handle.tell()
            handle.seek(max(0, size - TAIL_BYTES))
            return from_transcript(handle.read().decode("utf-8", "replace"))
    except OSError:
        return None, None


def codex_name(home, conversation):
    """A Codex conversation's latest thread name, from its session index."""
    path = Path(home) / "session_index.jsonl"
    try:
        with open(path, "rb") as handle:
            handle.seek(0, os.SEEK_END)
            size = handle.tell()
            handle.seek(max(0, size - INDEX_BYTES))
            text = handle.read().decode("utf-8", "replace")
    except OSError:
        return None
    name = None
    for line in text.splitlines():
        if conversation not in line:
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict) and record.get("id") == conversation:
            name = clean(record.get("thread_name")) or name
    return name


def default_title(provider, cwd):
    """The name a session gets when nothing names it: "Claude · ffs-app"."""
    name = provider.capitalize()
    folder = Path(cwd).name
    return (f"{name} · {folder}" if folder else name)[:LIMIT]


def follow(db, provider, conversation, *, chosen=None, suggested=None):
    """Carry the conversation's names to its live session. Returns whether it was renamed."""
    row = db.execute("""
        SELECT id, title, cwd, title_user_set, title_auto, title_chosen FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND archived_at IS NULL
    """, (provider, conversation)).fetchone()
    if row is None:
        return False
    if chosen and chosen != row["title_chosen"]:
        if row["title_user_set"] and row["title_chosen"] is None:
            # Chosen before HQ saw it, and the session was named in Collie since: keep that.
            db.execute("UPDATE agent_sessions SET title_chosen = ? WHERE id = ?", (chosen, row["id"]))
            return False
        db.execute("""
            UPDATE agent_sessions SET title = ?, title_user_set = 1, title_auto = 0, title_chosen = ?
            WHERE id = ?
        """, (chosen, chosen, row["id"]))
        return row["title"] != chosen
    if (not suggested or row["title_user_set"] or row["title"] == suggested
            or not (row["title_auto"] or row["title"] == default_title(provider, row["cwd"]))):
        return False
    db.execute("UPDATE agent_sessions SET title = ?, title_auto = 1 WHERE id = ?", (suggested, row["id"]))
    return True
