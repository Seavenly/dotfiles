"""HTML pages a task's agent wrote or pointed to, such as an overview of a review or a design,
kept with its conversation so Collie can list them instead of leaving them in the scrollback.

A page joins the task two ways. The harness reports each file the agent writes: Claude Code's
Write, Edit and MultiEdit, and Codex's apply_patch. And the agent's reply at the end of a turn
names pages it made some other way, as a `file://` link or an absolute path. Only an existing
`.html` or `.htm` file counts, and a page whose file is gone drops out of the list."""
import os
import re
import time
from pathlib import Path
from urllib.parse import unquote

LIMIT = 30
MAX_PATH = 4096
SUFFIXES = (".html", ".htm")
FILE_URL = re.compile(r"file://(?:localhost)?(/[^\s<>\"'`)\]]+)", re.IGNORECASE)
# An absolute or home path in a reply, written bare or quoted in backticks, which may hold spaces.
QUOTED = re.compile(r"`([~/][^`\n]+?\.html?)`", re.IGNORECASE)
BARE = re.compile(r"(?<![\w/:.~`])([~/][^\s<>\"'`()\[\]]*\.html?)(?![\w/])", re.IGNORECASE)
PATCHED = re.compile(r"^\*\*\* (?:Add File|Update File|Move to): (.+?)\s*$", re.MULTILINE)
WRITES = ("Write", "Edit", "MultiEdit")


def migrate(db):
    db.execute("""
        CREATE TABLE IF NOT EXISTS task_pages (
            agent TEXT NOT NULL, path TEXT NOT NULL, created INTEGER NOT NULL, seen INTEGER NOT NULL,
            -- created and seen are Unix milliseconds
            PRIMARY KEY (agent, path)
        )
    """)


def guard(command):
    """Run `command` only for a write that may name an HTML file, so the many other files an
    agent writes start no Python process."""
    return (
        '[ -n "${REX_BLOCK:-}" ] || exit 0; payload="$(cat)"; '
        f'case "$payload" in *.htm*|*.HTM*) printf "%s" "$payload" | {command};; esac'
    )


def page(path, cwd=None):
    """`path` as a page worth keeping: an existing HTML file, resolved so one file has one
    entry however the agent spelled it."""
    if not isinstance(path, str) or not path or len(path) > MAX_PATH or "\x00" in path:
        return None
    candidate = Path(path).expanduser()
    if not candidate.is_absolute():
        if not isinstance(cwd, str) or not Path(cwd).is_absolute():
            return None
        candidate = Path(cwd) / candidate
    if candidate.suffix.casefold() not in SUFFIXES:
        return None
    try:
        resolved = candidate.resolve(strict=True)
    except (OSError, RuntimeError):
        return None
    return str(resolved) if resolved.is_file() else None


def texts(value):
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for item in value.values():
            yield from texts(item)
    elif isinstance(value, list):
        for item in value:
            yield from texts(item)


def written(payload):
    """The pages a reported tool call wrote."""
    tool = payload.get("tool_name")
    arguments = payload.get("tool_input")
    cwd = payload.get("cwd")
    if tool in WRITES and isinstance(arguments, dict):
        found = [page(arguments.get("file_path"), cwd)]
    elif tool == "apply_patch":
        found = [page(name, cwd) for text in texts(arguments) for name in PATCHED.findall(text)]
    else:
        return []
    return list(dict.fromkeys(path for path in found if path))


def mentioned(reply):
    """The existing pages a reply names, in the order it names them."""
    if not isinstance(reply, str) or not reply:
        return []
    names = [unquote(match.rstrip(".,;:")) for match in FILE_URL.findall(reply)]
    names += QUOTED.findall(reply)
    names += [match.rstrip(".,;:") for match in BARE.findall(reply)]
    return list(dict.fromkeys(path for path in map(page, names) if path))[:LIMIT]


def agent_id(db, provider, conversation, address):
    row = db.execute("""
        SELECT id FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL
    """, (provider, conversation, *address)).fetchone()
    return row["id"] if row is not None else None


def keep(db, agent, paths):
    if agent is None or not paths:
        return
    # Milliseconds, so the page named last in a turn lists first.
    now = time.time_ns() // 1_000_000
    db.executemany("""
        INSERT INTO task_pages (agent, path, created, seen) VALUES (?, ?, ?, ?)
        ON CONFLICT (agent, path) DO UPDATE SET seen = excluded.seen
    """, [(agent, path, now, now) for path in paths])
    db.execute("""
        DELETE FROM task_pages WHERE agent = ? AND path NOT IN (
            SELECT path FROM task_pages WHERE agent = ? ORDER BY seen DESC, created DESC LIMIT ?)
    """, (agent, agent, LIMIT))


def from_tool(db, provider, conversation, address, payload):
    keep(db, agent_id(db, provider, conversation, address), written(payload))


def from_reply(db, provider, conversation, address, reply):
    keep(db, agent_id(db, provider, conversation, address), mentioned(reply))


def listed(db, *, live=False):
    """Each kept page whose file is still there, newest first within its task."""
    rows = db.execute(
        "SELECT p.agent, p.path, p.seen FROM task_pages p JOIN agent_sessions a ON a.id = p.agent "
        + ("WHERE a.archived_at IS NULL " if live else "")
        + "ORDER BY p.agent, p.seen DESC, p.created DESC, p.path"
    )
    pages = []
    for row in rows:
        try:
            status = os.stat(row["path"])
        except OSError:
            continue
        pages.append(dict(agent=row["agent"], path=row["path"], seen=row["seen"],
                          modified=max(0, status.st_mtime_ns // 1_000_000)))
    return pages
