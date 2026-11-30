"""Observe Claude permission prompts while leaving the decision in its terminal."""

from hashlib import sha256
import json
import os
import re
import time
from uuid import UUID, uuid4

from hq_activity import permission_hook_guard
from hq_task_attention import lock

PREFIX = "claude-permission:"
DIRECTORY = "claude-permissions"
TOOL_NAME = re.compile(r"[A-Za-z0-9_.: -]{1,96}")


def guarded(command, root):
    return permission_hook_guard(command, root, DIRECTORY)


def marker(root, address):
    return root / DIRECTORY / "_".join(address)


def conversation(payload):
    raw = payload.get("session_id")
    try:
        return str(UUID(raw)) if isinstance(raw, str) else None
    except ValueError:
        return None


def signature(payload):
    tool = payload.get("tool_name")
    arguments = payload.get("tool_input")
    if not isinstance(tool, str) or tool == "AskUserQuestion" or not isinstance(arguments, dict):
        return None
    data = json.dumps([tool, arguments], sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return sha256(data.encode()).hexdigest()


def pending(db, address, prefix):
    return db.execute("""
        SELECT id FROM hook_questions WHERE session = ? AND block = ? AND resolved IS NULL
        AND substr(event_key, 1, ?) = ?
    """, (*address, len(prefix), prefix)).fetchone()


def clear(db, root, address, identity=None, digest=None):
    lock(db)
    prefix = PREFIX + (f"{identity}:" if identity else "") + (f"{digest}:" if digest else "")
    db.execute("""
        UPDATE questions SET resolved = ?
        WHERE id IN (SELECT id FROM hook_questions WHERE session = ? AND block = ?
            AND resolved IS NULL AND substr(event_key, 1, ?) = ?)
    """, (int(time.time()), *address, len(prefix), prefix))
    if not pending(db, address, PREFIX):
        marker(root, address).unlink(missing_ok=True)


def request(db, root, address, payload, ask):
    identity, digest = conversation(payload), signature(payload)
    if not identity or not digest:
        return
    key = f"{PREFIX}{identity}:{digest}:"
    lock(db)
    tracked = db.execute("""
        SELECT session, block, archived_at FROM agent_sessions WHERE provider = 'claude' AND agent_id = ?
    """, (identity,)).fetchone()
    if tracked and (tracked["archived_at"] is not None
                    or (tracked["session"], tracked["block"]) != tuple(address)):
        return
    path = marker(root, address)
    path.parent.mkdir(mode=0o700, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    os.close(fd)
    if pending(db, address, key):
        return
    tool = payload["tool_name"]
    label = tool if TOOL_NAME.fullmatch(tool) else "this tool"
    ask(f"Approve {label} in the Claude terminal.", key + uuid4().hex)


def complete(db, root, address, payload):
    path = marker(root, address)
    if not path.is_file():
        return
    identity, digest = conversation(payload), signature(payload)
    if identity and digest:
        clear(db, root, address, identity, digest)
