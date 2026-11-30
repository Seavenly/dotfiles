"""Observe Codex approvals without participating in the decision."""

from hashlib import sha256
import json
import os
import re
import time
from uuid import uuid4

from hq_activity import permission_hook_guard
from hq_task_attention import lock

PREFIX = "codex-permission:"
DIRECTORY = "codex-permissions"
TOOL_NAME = re.compile(r"[A-Za-z0-9_.: -]{1,96}")


def marker(root, address):
    return root / DIRECTORY / "_".join(address)


def guarded(command, root):
    return permission_hook_guard(command, root, DIRECTORY)


def fingerprint(payload):
    tool = payload.get("tool_name")
    value = payload.get("tool_input")
    if not isinstance(tool, str):
        return None
    if tool in ("Bash", "apply_patch"):
        # The approval may include a human-readable justification that is
        # absent from the completion event. Compare the actual command.
        value = value.get("command") if isinstance(value, dict) else None
        if not isinstance(value, str) or not value:
            return None
    encoded = json.dumps([tool, value], sort_keys=True, separators=(",", ":"))
    return sha256(encoded.encode()).hexdigest()


def pending(db, address, prefix):
    return db.execute("""
        SELECT 1 FROM hook_questions WHERE session = ? AND block = ? AND resolved IS NULL
        AND substr(event_key, 1, ?) = ? LIMIT 1
    """, (*address, len(prefix), prefix)).fetchone()


def request(db, root, address, conversation, turn, payload, ask):
    signature = fingerprint(payload)
    if not signature:
        return
    lock(db)
    record = db.execute("""
        SELECT s.session, s.block, s.archived_at, a.phase, a.turn
        FROM agent_sessions s LEFT JOIN agent_activity a ON a.agent = s.id
        WHERE s.provider = 'codex' AND s.agent_id = ?
    """, (conversation,)).fetchone()
    if record and (record["archived_at"] is not None
                   or (record["session"], record["block"]) != tuple(address)
                   or (record["turn"] is not None and (record["turn"] != turn or record["phase"] != "working"))):
        return
    base = f"{PREFIX}{conversation}:{turn}:{signature}:"
    path = marker(root, address)
    path.parent.mkdir(mode=0o700, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    os.close(fd)
    if not pending(db, address, base):
        tool = payload["tool_name"]
        label = tool if TOOL_NAME.fullmatch(tool) else "this tool"
        ask(f"Approve {label} in the Codex terminal.", base + uuid4().hex)


def clear(db, root, address, conversation, turn=None, signature=None):
    path = marker(root, address)
    if not path.is_file():
        return
    lock(db)
    prefix = f"{PREFIX}{conversation}:"
    if turn:
        prefix += f"{turn}:"
    if signature:
        prefix += f"{signature}:"
    db.execute("""
        UPDATE questions SET resolved = ? WHERE id IN (SELECT id FROM hook_questions WHERE session = ? AND block = ?
            AND resolved IS NULL AND substr(event_key, 1, ?) = ?)
    """, (int(time.time()), *address, len(prefix), prefix))
    if not pending(db, address, PREFIX):
        path.unlink(missing_ok=True)


def complete(db, root, address, conversation, turn, payload):
    if signature := fingerprint(payload):
        clear(db, root, address, conversation, turn, signature)
