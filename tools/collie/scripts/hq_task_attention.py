"""Bind terminal attention to a conversation when the terminal has one."""

from time import time
from uuid import UUID

TABLES = {
    "questions": (
        "id, session, block, event_key, body, created, resolved, kind",
        """id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
           event_key TEXT NOT NULL, body TEXT NOT NULL, created INTEGER NOT NULL,
           resolved INTEGER, kind TEXT NOT NULL DEFAULT 'question'""",
        ", event_key",
    ),
    # hq_wait.migrate adds these columns before this rebuild runs, so each is copied across.
    "waits": (
        "session, block, note, until, id, pr, condition, baseline, result, watch_error, calendar, link",
        """session TEXT NOT NULL, block TEXT NOT NULL, note TEXT NOT NULL,
           until INTEGER NOT NULL, id TEXT PRIMARY KEY NOT NULL, pr TEXT, condition TEXT,
           baseline TEXT, result TEXT, watch_error TEXT, calendar INTEGER NOT NULL DEFAULT 0,
           link TEXT""",
        "",
    ),
    "reports": (
        "id, session, block",
        "id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL",
        "",
    ),
}


def lock(db):
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")


def active_view(db, table, extra=""):
    db.execute(f"""
        CREATE VIEW active_{table} AS
            SELECT entry.* FROM {table} entry
            LEFT JOIN agent_sessions a ON a.id = entry.agent
                AND a.archived_at IS NULL AND (a.session, a.block) = (entry.session, entry.block)
            WHERE (a.id IS NOT NULL OR (entry.agent IS NULL AND NOT EXISTS (
                SELECT 1 FROM agent_sessions occupied WHERE occupied.archived_at IS NULL
                  AND (occupied.session, occupied.block) = (entry.session, entry.block)
            ))) {extra}
    """)


def migrate_conversation_attention(db):
    if db.execute("PRAGMA user_version").fetchone()[0] >= 2:
        return
    lock(db)
    if db.execute("PRAGMA user_version").fetchone()[0] >= 2:
        return
    db.execute("CREATE INDEX IF NOT EXISTS agent_sessions_address ON agent_sessions (session, block, archived_at)")
    for table, (columns, schema, key) in TABLES.items():
        db.execute(f"ALTER TABLE {table} RENAME TO {table}_v1")
        db.execute(f"CREATE TABLE {table} ({schema}, agent TEXT)")
        # Older versions only recorded a physical address. Park ambiguous
        # rows under a legacy key that cannot match a conversation ID.
        db.execute(f"""
            INSERT INTO {table} ({columns}, agent)
            SELECT {columns}, (SELECT CASE count(*)
                    WHEN 0 THEN NULL
                    WHEN 1 THEN min(a.id)
                    ELSE 'legacy:' || old.session || '/' || old.block END
                FROM agent_sessions a WHERE (a.session, a.block) = (old.session, old.block))
            FROM {table}_v1 old
        """)
        db.execute(f"DROP TABLE {table}_v1")
        db.execute(f"CREATE UNIQUE INDEX {table}_agent ON {table} (agent{key}) WHERE agent IS NOT NULL")
        db.execute(f"CREATE UNIQUE INDEX {table}_terminal ON {table} (session, block{key}) WHERE agent IS NULL")
        active_view(db, table)
    db.execute("""
        UPDATE question_notices SET agent = (SELECT a.id FROM questions q
            JOIN agent_sessions a ON a.id = q.agent WHERE q.id = question_notices.question)
        WHERE agent IS NULL
    """)
    db.execute("PRAGMA user_version = 2")


def hook_identity(provider, conversation):
    return f"{provider}:{conversation}"


def earlier_hook_owner(key):
    parts = key.split(":", 3)
    if len(parts) < 3:
        return None
    prefix, identity = parts[:2]
    if prefix == "reply":
        provider, identity = parts[1:3]
        if provider not in ("claude", "codex") or len(parts) < 4:
            return None
    elif prefix in ("claude", "claude-permission", "codex", "codex-permission", "codex-async"):
        provider = prefix.split("-", 1)[0]
    else:
        return None
    try:
        return hook_identity(provider, UUID(identity))
    except ValueError:
        return None


def migrate(db):
    migrate_conversation_attention(db)
    if db.execute("PRAGMA user_version").fetchone()[0] >= 3:
        return
    lock(db)
    if db.execute("PRAGMA user_version").fetchone()[0] >= 3:
        return
    db.execute("ALTER TABLE questions ADD COLUMN pending_owner TEXT")
    previous = db.execute("SELECT id, event_key FROM questions WHERE agent IS NULL").fetchall()
    for row in previous:
        if scope := earlier_hook_owner(row["event_key"]):
            db.execute("UPDATE questions SET pending_owner = ? WHERE id = ?", (scope, row["id"]))
    previous = db.execute("""
        SELECT q.id, q.event_key, a.provider, a.agent_id FROM questions q
        JOIN agent_sessions a ON a.id = q.agent
        WHERE q.kind IN ('approval', 'reply') AND q.resolved IS NULL
    """).fetchall()
    for row in previous:
        scope = earlier_hook_owner(row["event_key"])
        if scope and scope != hook_identity(row["provider"], row["agent_id"]):
            db.execute("UPDATE questions SET resolved = ?, pending_owner = ? WHERE id = ?",
                       (int(time()), scope, row["id"]))
    db.execute("DROP VIEW active_questions")
    active_view(db, "questions", "AND entry.pending_owner IS NULL")
    db.execute("DROP INDEX questions_terminal")
    db.execute("""
        CREATE UNIQUE INDEX questions_terminal ON questions (session, block, event_key)
        WHERE agent IS NULL AND pending_owner IS NULL
    """)
    db.execute("""
        CREATE UNIQUE INDEX questions_pending_owner ON questions (session, block, pending_owner, event_key)
        WHERE agent IS NULL AND pending_owner IS NOT NULL
    """)
    db.execute("""
        CREATE VIEW hook_questions AS SELECT * FROM active_questions
        UNION ALL SELECT * FROM questions WHERE pending_owner IS NOT NULL
    """)
    db.execute("PRAGMA user_version = 3")


def owner(db, address):
    return db.execute("""
        SELECT id, provider, agent_id, session, block, background_viewer FROM agent_sessions
        WHERE session = ? AND block = ? AND archived_at IS NULL ORDER BY rowid DESC LIMIT 1
    """, address).fetchone()


def owner_id(db, address):
    current = owner(db, address)
    return current["id"] if current else None


def provider_event(db, address, provider, conversation):
    """Check hooks after taking the write lock used by SessionStart."""
    lock(db)
    current = owner(db, address)
    if current:
        return (current["provider"], current["agent_id"]) == (provider, conversation)
    return db.execute("SELECT 1 FROM agent_sessions WHERE provider = ? AND agent_id = ?",
                      (provider, conversation)).fetchone() is None


def adopt(db, address, agent):
    for table in (*TABLES, "task_notes"):
        manual = "AND pending_owner IS NULL" if table == "questions" else ""
        db.execute(f"""
            UPDATE {table} SET agent = ? WHERE (session, block) = (?, ?) AND agent IS NULL
            {manual}
        """, (agent, *address))


def register_pending_questions(db, address, agent, provider, conversation):
    scope = hook_identity(provider, conversation)
    db.execute("""
        UPDATE questions SET resolved = ? WHERE (session, block) = (?, ?)
        AND pending_owner IS NOT NULL AND pending_owner != ? AND resolved IS NULL
    """, (int(time()), *address, scope))
    db.execute("""
        UPDATE OR IGNORE questions SET agent = ?, pending_owner = NULL WHERE (session, block) = (?, ?)
        AND pending_owner = ? AND resolved IS NULL
    """, (agent, *address, scope))


    db.execute("""
        UPDATE question_notices SET agent = ? WHERE agent IS NULL
        AND EXISTS (SELECT 1 FROM questions q WHERE q.id = question_notices.question AND q.agent = ?)
    """, (agent, agent))


def relocate(db, address, agent):
    for table in (*TABLES, "task_notes"):
        db.execute(f"UPDATE {table} SET session = ?, block = ? WHERE agent = ?", (*address, agent))


def inactive(db, table, identity):
    return db.execute(f"""
        SELECT id FROM {table} WHERE id = ? AND id NOT IN (SELECT id FROM active_{table} WHERE id = ?)
    """, (identity, identity)).fetchone() is not None
