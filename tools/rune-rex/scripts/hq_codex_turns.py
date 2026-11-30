"""Track accepted Codex prompts and retired turns across host restarts."""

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
