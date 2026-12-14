"""Archive paging, visibility and recorded Rex tab placement."""
import json
import re

import hq_task_attention

RETENTION_SECONDS = 7 * 24 * 60 * 60
MAX_BATCH = 100
PAGE_SIZE = 256
# Fewer round trips on a phone. Bound decoded JSON, even on a gzip connection.
STABLE_PAGE_SIZE = 512
PAGE_BYTES = 3 * 1024 * 1024


def migrate(db):
    if db.execute("PRAGMA user_version").fetchone()[0] >= 5:
        return
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    if db.execute("PRAGMA user_version").fetchone()[0] >= 5:
        return
    db.execute("""
        CREATE TABLE archive_revision (
            id INTEGER PRIMARY KEY CHECK (id = 1), epoch TEXT NOT NULL, revision INTEGER NOT NULL
        )
    """)
    db.execute("INSERT INTO archive_revision VALUES (1, lower(hex(randomblob(8))), 0)")
    db.execute("""
        CREATE INDEX agent_sessions_live ON agent_sessions (archived_at) WHERE archived_at IS NULL
    """)
    db.execute("""
        CREATE INDEX agent_sessions_archive_age ON agent_sessions (archived_at) WHERE archived_at IS NOT NULL
    """)
    db.execute("""
        CREATE INDEX agent_sessions_archive_ticket ON agent_sessions (ticket_at)
        WHERE archived_at IS NOT NULL AND ticket_at IS NOT NULL
    """)
    db.execute("CREATE INDEX review_links_by_agent ON review_links (agent, pr)")

    # Live typing and activity never invalidate archived pages. Include all writes
    # to the archived rows and the tables used to project their current cards.
    tables = ("agent_sessions", "agent_archive_hidden", "agent_activity", "agent_standing",
              "agent_last_reply", "waits", "task_cleanups", "task_cleanup_history", "review_links",
              "review_tasks")
    for table in tables:
        for action, rows in (("INSERT", ("NEW",)), ("UPDATE", ("OLD", "NEW")), ("DELETE", ("OLD",))):
            if table == "agent_sessions":
                condition = " OR ".join(f"{row}.archived_at IS NOT NULL" for row in rows)
            else:
                agents = ", ".join(f"{row}.agent" for row in rows)
                condition = (f"EXISTS (SELECT 1 FROM agent_sessions WHERE id IN ({agents}) "
                             "AND archived_at IS NOT NULL)")
            db.execute(f"""
                CREATE TRIGGER archive_revision_{table}_{action.lower()} AFTER {action} ON {table}
                WHEN {condition}
                BEGIN
                    UPDATE archive_revision SET revision = revision + 1 WHERE id = 1;
                END
            """)
    db.execute("PRAGMA user_version = 5")


def revision(db, now):
    row = db.execute("""
        SELECT epoch, revision,
            (SELECT max(archived_at) FROM agent_sessions
             WHERE archived_at BETWEEN 0 AND ? AND typeof(archived_at) = 'integer') AS old,
            (SELECT count(*) FROM agent_sessions
             WHERE archived_at IS NOT NULL AND ticket_at > ?) AS starting
        FROM archive_revision WHERE id = 1
    """, (cutoff(now), now - 30)).fetchone()
    old = "" if row["old"] is None else str(row["old"])
    return f"{row['epoch']}:{row['revision']}:{old}:{row['starting']}"


def page_query(query):
    versions, cursors = query.get("version", []), query.get("before", [])
    if (len(versions) != 1 or len(cursors) > 1
            or not re.fullmatch(r"[0-9a-f]{16}:[0-9]{1,19}:[0-9]{0,19}:[0-9]{1,19}", versions[0])):
        raise ValueError("Choose a specific archive version.")
    before = None
    if cursors:
        if not re.fullmatch(r"-?[0-9]{1,19}", cursors[0]):
            raise ValueError("Choose a valid archive position.")
        before = int(cursors[0])
        if not -(2 ** 63) <= before < 2 ** 63:
            raise ValueError("Choose a valid archive position.")
    return versions[0], before


# Only omit defaults understood by a pages-v1 Agent reader. In particular,
# starting is required even when false. Optional fields default to null.
_PAGE_DEFAULTS = {
    "archive_hidden": False, "archive_has_cleanup": False, "archive_can_cleanup": False,
    "archive_old": False, "archive_cleaning": False, "background_viewer": False,
    "outdated": False, "phase": "idle", "phase_revision": 0,
    "recent_notes": [], "closed_requests": [],
}


def page_body(agents, waits, next_page):
    keys = [agent["page_key"] for agent in agents]
    rows = [{key: value for key, value in agent.items()
             if key != "page_key" and value != _PAGE_DEFAULTS.get(key)}
            for agent in agents]
    while True:
        body = json.dumps({"agents": rows, "waits": waits, "next": next_page}).encode("utf-8")
        if len(body) <= PAGE_BYTES:
            return body
        if len(rows) <= 1:
            raise ValueError("This archived task is too large to load.")
        # Long standing updates can exceed the client limit even with few
        # rows. Resume strictly below the last task actually included.
        rows = rows[:len(rows) // 2]
        next_page = keys[len(rows) - 1]
        waits = {row["id"]: waits[row["id"]] for row in rows if row["id"] in waits}


def waits(db, agents=None):
    sql = """
        SELECT w.agent, w.note, w.result IS NOT NULL AS ready FROM waits w
        JOIN agent_sessions a ON a.id = w.agent WHERE a.archived_at IS NOT NULL
    """
    params = ()
    if agents is not None:
        params = tuple(agents)
        if not params:
            return {}
        sql += f" AND a.id IN ({', '.join('?' for _ in params)})"
    return {row["agent"]: {"note": row["note"], "ready": bool(row["ready"])}
            for row in db.execute(sql, params)}


def _session_windows(rex, session):
    try:
        response = rex("session.view", {"session_id": session})
    except (OSError, ValueError):
        return ()
    return response.get("windows") or ()


def window_order(rex, session):
    return [window["window_id"] for window in _session_windows(rex, session)]


def locate_block(rex, session, block):
    for index, window in enumerate(_session_windows(rex, session)):
        for layer in window.get("layers") or ():
            for pane in layer.get("blocks") or ():
                if pane["block_id"] == block:
                    return index, pane
    return None


def restore_window(rex, session, window, position):
    if type(position) is not int or position < 0:
        return
    order = window_order(rex, session)
    if window not in order or order.index(window) == position:
        return
    peers = [identifier for identifier in order if identifier != window]
    if position >= len(peers):
        return  # New Rex windows already open at the end.
    try:
        rex("session.move_window", {"session_id": session, "window_id": window,
                                    "before_window_id": peers[position]})
    except (OSError, ValueError):
        pass  # The resumed conversation still opened if a neighboring tab moved.


def archived_at(value):
    if value is None:
        return None
    return value if type(value) is int and value >= 0 else 0


def cutoff(now):
    return max(0, now - RETENTION_SECONDS)


def hide_old(db, entries, now):
    if not isinstance(entries, list) or not 1 <= len(entries) <= MAX_BATCH:
        raise ValueError("Choose up to 100 older archived conversations.")
    reviewed = {}
    for entry in entries:
        identifier = entry.get("id") if isinstance(entry, dict) else None
        if (not isinstance(identifier, str) or not re.fullmatch(r"[0-9a-f]{32}", identifier)
                or identifier in reviewed or type(entry.get("archived_at")) is not int
                or not 0 <= entry["archived_at"] <= cutoff(now)):
            raise ValueError("Choose each older archived conversation once.")
        reviewed[identifier] = entry["archived_at"]

    hq_task_attention.lock(db)
    for identifier, expected in reviewed.items():
        row = db.execute("""
            SELECT a.archived_at, a.ticket_at, h.agent AS hidden,
                EXISTS (SELECT 1 FROM task_cleanups c WHERE c.agent = a.id
                    AND c.completed IS NULL) AS cleaning
            FROM agent_sessions a LEFT JOIN agent_archive_hidden h ON h.agent = a.id
            WHERE a.id = ?
        """, (identifier,)).fetchone()
        if (row is None or archived_at(row["archived_at"]) != expected or row["hidden"] is not None or row["cleaning"]
                or row["ticket_at"] is not None and row["ticket_at"] > now - 30):
            raise ValueError("An archived conversation changed. Refresh the older entries and try again.")
    db.executemany("INSERT INTO agent_archive_hidden (agent) VALUES (?)",
                   [(identifier,) for identifier in reviewed])
    return {"hidden": len(reviewed)}
