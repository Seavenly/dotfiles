"""Read and record a Rex conversation's pin history."""

import re
import time
import unicodedata
from uuid import uuid4

import hq_task_attention

NOTES = ("decided", "fyi")


def line(value, limit):
    printable = "".join(" " if char.isspace() else char for char in value
                        if char.isspace() or unicodedata.category(char) != "Cc")
    normalized = " ".join(printable.split())
    return normalized if len(normalized) <= limit else normalized[:limit - 1].rstrip() + "…"


def record(db, address, kind, body, key):
    body = line(body, 1000)
    if not body:
        raise ValueError(f"{kind} needs a message.")
    if key is not None and (not key.strip() or len(key) > 512):
        raise ValueError("Supply a pin key of 1–512 characters.")
    stamp = int(time.time())
    hq_task_attention.lock(db)
    agent = hq_task_attention.owner_id(db, address)
    existing = db.execute("""
        SELECT id FROM task_notes
        WHERE agent IS ? AND (session, block) = (?, ?) AND kind = ?
          AND ((? IS NOT NULL AND event_key = ?) OR
            (? IS NULL AND event_key IS NULL AND body = ? AND created > ?))
        ORDER BY created DESC, rowid DESC LIMIT 1
    """, (agent, *address, kind, key, key, key, body, stamp - 600)).fetchone()
    if existing:
        return existing["id"]
    identity = uuid4().hex
    db.execute("""
        INSERT INTO task_notes (id, agent, session, block, kind, event_key, body, created)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    """, (identity, agent, *address, kind, key, body, stamp))
    return identity


def pending_manual(db, address, body):
    return db.execute("""
        SELECT id FROM questions WHERE id IN (SELECT id FROM active_questions WHERE (session, block) = (?, ?))
        AND kind = 'question' AND resolved IS NULL AND body = ?
        AND event_key GLOB 'manual:*' ORDER BY created DESC, rowid DESC LIMIT 1
    """, (*address, body)).fetchone()


def answer(db, address, identity, body):
    if identity != "last" and not re.fullmatch(r"[0-9a-f]{32}", identity):
        raise ValueError("Use a pin ID or last.")
    hq_task_attention.lock(db)
    if identity == "last":
        question = db.execute("""
            SELECT id, resolved, kind FROM questions
            WHERE id IN (SELECT id FROM active_questions WHERE (session, block) = (?, ?))
            AND kind IN ('question', 'reply') AND resolved IS NULL
            ORDER BY created DESC, rowid DESC LIMIT 1
        """, address).fetchone()
        if question is None:
            raise ValueError("This conversation has no open question.")
    else:
        question = db.execute("""
            SELECT id, resolved, kind FROM active_questions WHERE (session, block) = (?, ?) AND id = ?
        """, (*address, identity)).fetchone()
        if question is None:
            raise ValueError("No question with this ID belongs to the current conversation.")
    if question["kind"] == "approval":
        raise ValueError("Respond to approval requests in the agent terminal.")
    identifier = question["id"]
    text = line(body, 500) if body is not None else ""
    if question["resolved"] is not None:
        previous = db.execute("SELECT body FROM question_answers WHERE question = ?", (identifier,)).fetchone()
        if previous and previous["body"] == text:
            return identifier
        raise ValueError("This question is already resolved.")
    db.execute("UPDATE questions SET resolved = ? WHERE id = ?", (int(time.time()), identifier))
    db.execute("INSERT INTO question_answers (question, body) VALUES (?, ?)", (identifier, text))
    return identifier


def items(db, address, include_resolved, limit):
    if not 1 <= limit <= 1000:
        raise ValueError("Choose a pin limit from 1 to 1,000.")
    db.execute("BEGIN")
    agent = hq_task_attention.owner_id(db, address)
    rows = db.execute("""
        SELECT q.id,
            CASE WHEN q.kind IN ('question', 'reply') THEN 'ask' ELSE q.kind END AS kind,
            CASE WHEN q.resolved IS NULL THEN 'open'
                 WHEN a.question IS NOT NULL THEN 'answered'
                 ELSE 'resolved' END AS state,
            q.body, q.created, q.resolved, nullif(a.body, '') AS answer,
            q.rowid AS position, q.resolved IS NOT NULL AS history
        FROM questions q LEFT JOIN question_answers a ON a.question = q.id
        WHERE q.id IN (SELECT id FROM active_questions WHERE (session, block) = (?, ?)) AND (q.resolved IS NULL OR ?)
        UNION ALL
        SELECT id, kind, 'logged', body, created, NULL, NULL, rowid, 1
        FROM task_notes WHERE agent IS ? AND (session, block) = (?, ?)
        ORDER BY history, created DESC, position DESC, id LIMIT ?
    """, (*address, include_resolved, agent, *address, limit))
    return [{key: row[key] for key in row.keys() if key not in ("position", "history")} for row in rows]
