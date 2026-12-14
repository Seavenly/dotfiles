"""Track root and delegated Codex turns across host restarts."""

import json
from uuid import UUID

from hq_task_attention import lock


def migrate(db):
    if db.execute("PRAGMA user_version").fetchone()[0] >= 4:
        return
    lock(db)
    if db.execute("PRAGMA user_version").fetchone()[0] >= 4:
        return
    db.execute("""
        CREATE TABLE codex_turns (
            conversation TEXT NOT NULL, turn TEXT NOT NULL, retired INTEGER NOT NULL,
            PRIMARY KEY (conversation, turn)
        ) WITHOUT ROWID
    """)
    db.execute("""
        INSERT INTO codex_turns (conversation, turn, retired)
        SELECT sessions.agent_id, activity.turn, activity.phase != 'working'
        FROM agent_activity AS activity JOIN agent_sessions AS sessions ON sessions.id = activity.agent
        WHERE sessions.provider = 'codex' AND activity.turn IS NOT NULL
    """)
    db.execute("PRAGMA user_version = 4")


def returning_from_archived_fork(db, address, parent, config):
    """A discarded Codex fork can return to its parent without a resume hook.

    Called under the provider-event lock, only for a root prompt. Leave the
    actual switch to registration after the turn replay check succeeds.
    """
    fork = db.execute("""
        SELECT f.agent_id FROM agent_sessions f JOIN agent_sessions p
          ON f.session = p.session AND f.block = p.block AND f.provider = p.provider
        WHERE f.session = ? AND f.block = ? AND f.provider = 'codex'
          AND f.archived_at IS NULL AND p.archived_at IS NOT NULL AND p.agent_id = ?
          AND NOT f.background_viewer AND NOT p.background_viewer
    """, (*address, parent)).fetchone()
    if not fork:
        return False
    # Only read the metadata line. Never infer ownership from a missing file.
    try:
        child = str(UUID(fork[0]))
        paths = (config / "archived_sessions").glob(f"rollout-*-{child}.jsonl")
        path = next(paths, None)
        if not path or next(paths, None) or path.is_symlink() or not path.is_file():
            return False
        with path.open("rb") as stream:
            record = json.loads(stream.readline(1024 * 1024))
        meta = record["payload"]
        return (record["type"] == "session_meta" and meta["id"] == child
                and meta["forked_from_id"] == parent)
    except (OSError, ValueError, KeyError, TypeError, RecursionError):
        return False


def begin(db, conversation, turn):
    if turn is None:
        return True
    return db.execute("""
        INSERT INTO codex_turns VALUES (?, ?, 0) ON CONFLICT DO NOTHING
    """, (conversation, turn)).rowcount == 1


def retire(db, conversation, turn):
    db.execute("""
        INSERT INTO codex_turns VALUES (?, ?, 1)
        ON CONFLICT (conversation, turn) DO UPDATE SET retired = 1 WHERE retired = 0
    """, (conversation, turn))


def retired(db, conversation, turn):
    return db.execute("""
        SELECT 1 FROM codex_turns WHERE conversation = ? AND turn = ? AND retired = 1
    """, (conversation, turn)).fetchone() is not None


def migrate_delegation(db):
    db.execute("""
        CREATE TABLE IF NOT EXISTS codex_subagents (
            conversation TEXT NOT NULL, parent_turn TEXT NOT NULL, turn TEXT NOT NULL,
            child TEXT NOT NULL, returned INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (conversation, turn)
        ) WITHOUT ROWID
    """)
    db.execute("""
        CREATE INDEX IF NOT EXISTS codex_subagents_parent ON codex_subagents (conversation, parent_turn, child)
    """)


def delegate(db, conversation, child, turn):
    if retired(db, conversation, turn):
        return
    db.execute("""
        INSERT INTO codex_subagents (conversation, parent_turn, turn, child)
        SELECT a.agent_id, p.turn, ?, ? FROM agent_sessions a JOIN agent_activity p ON p.agent = a.id
        WHERE a.provider = 'codex' AND a.agent_id = ? AND a.archived_at IS NULL
          AND p.phase = 'working' AND p.turn IS NOT NULL
        ON CONFLICT (conversation, turn) DO NOTHING
    """, (turn, child, conversation))


def returned(db, conversation, child, turn):
    db.execute("UPDATE codex_subagents SET returned = 1 WHERE conversation = ? AND turn = ? AND child = ?",
               (conversation, turn, child))


def prune_delegation(db, conversation, current_turn):
    db.execute("DELETE FROM codex_subagents WHERE conversation = ? AND parent_turn IS NOT ?",
               (conversation, current_turn))


# A child can finish, receive another prompt, and return again in the same root
# turn. Count it once, and as returned only after every observed turn ended.
DELEGATION = """
    CASE WHEN a.provider = 'codex' AND a.archived_at IS NULL AND p.phase IN ('working', 'done') THEN (
        SELECT json_object('started', count(*), 'returned', sum(returned),
                           'children', json_group_array(json_object('id', child, 'returned', returned)))
        FROM (
            SELECT child, min(returned) AS returned FROM codex_subagents
            WHERE conversation = a.agent_id AND parent_turn = p.turn GROUP BY child ORDER BY child
        ) HAVING count(*) > 0
    ) END
"""
