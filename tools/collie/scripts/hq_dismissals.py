"""The requests you dismissed from Collie, kept as examples for tuning how agent replies are
read: what the card said, what it came from (the reply parser, a turn brief, a tool), and
the turn it was read from. They stay on this machine, in HQ's database.

A reply's cards are retired when the next prompt arrives, so a card you dismiss is still on
its own turn: the transcript's tail is what its parser or brief model read."""
import json
import time

import hq_turn_briefs

LIMIT = 300


def migrate(db):
    db.execute("""
        CREATE TABLE IF NOT EXISTS question_dismissals (
            question TEXT PRIMARY KEY, at INTEGER NOT NULL, agent TEXT, title TEXT,
            provider TEXT, conversation TEXT, kind TEXT NOT NULL, source TEXT NOT NULL,
            body TEXT NOT NULL, details TEXT, asked INTEGER NOT NULL, turn TEXT, brief TEXT
        )
    """)


def source(kind, event_key):
    """Where a request came from: a turn brief, the reply parser, an agent's question tool,
    an approval prompt, or someone's collie-hq ask."""
    key = event_key or ""
    if key.startswith("reply:"):
        return "brief" if ":brief:" in key else "reply"
    if kind == "approval":
        return "approval"
    if key.startswith("manual:") or ":" not in key:
        return "ask"
    return "tool"


def turn_excerpt(provider, conversation, transcript=None):
    """The turn a Claude reply's cards were read from, as the brief model reads it."""
    if provider != "claude" or not conversation:
        return None
    path = hq_turn_briefs.locate(transcript or "", conversation)
    if not path:
        return None
    try:
        _, recent = hq_turn_briefs.read_turn(hq_turn_briefs.transcript_tail(path))
    except (OSError, ValueError):
        return None
    return hq_turn_briefs.excerpt(recent) or None


def record(db, question, now=None):
    """Keep the request `question`, which the user just dismissed, as an example."""
    row = db.execute("""
        SELECT q.id, q.kind, q.body, q.event_key, q.created, q.agent, d.value AS details,
            a.title, a.provider, a.agent_id
        FROM questions q LEFT JOIN question_details d ON d.question = q.id
            LEFT JOIN agent_sessions a ON a.id = q.agent
        WHERE q.id = ?
    """, (question,)).fetchone()
    if row is None:
        return
    origin = source(row["kind"], row["event_key"])
    turn = brief = None
    if origin in ("reply", "brief"):
        job = db.execute("SELECT transcript FROM turn_brief_jobs WHERE agent = ?", (row["agent"],)).fetchone()
        turn = turn_excerpt(row["provider"], row["agent_id"], job["transcript"] if job else None)
    if origin == "brief":
        written = db.execute("SELECT standing, decisions, asks, written FROM turn_briefs WHERE agent = ?",
                             (row["agent"],)).fetchone()
        try:
            chosen = hq_turn_briefs.settings()
        except (OSError, ValueError):
            chosen = None
        writer = {"provider": chosen.provider, "model": chosen.model, "effort": chosen.effort} if chosen else None
        if written:
            brief = json.dumps({"settings": writer, "standing": written["standing"],
                                "decisions": json.loads(written["decisions"]), "asks": json.loads(written["asks"]),
                                "written": written["written"]}, ensure_ascii=False)
    db.execute("""
        INSERT OR REPLACE INTO question_dismissals
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    """, (row["id"], int(now or time.time()), row["agent"], row["title"], row["provider"], row["agent_id"],
          row["kind"], origin, row["body"], row["details"], row["created"], turn, brief))
    db.execute("""
        DELETE FROM question_dismissals WHERE question IN (
            SELECT question FROM question_dismissals ORDER BY at DESC LIMIT -1 OFFSET ?)
    """, (LIMIT,))


def listed(db, *, limit=50, origin=None):
    rows = db.execute(f"""
        SELECT * FROM question_dismissals {"WHERE source = ?" if origin else ""}
        ORDER BY at DESC LIMIT ?
    """, ((origin, limit) if origin else (limit,))).fetchall()
    return [dict(row, details=json.loads(row["details"]) if row["details"] else None,
                 brief=json.loads(row["brief"]) if row["brief"] else None) for row in rows]


def markdown(items):
    if not items:
        return "No dismissed requests yet."
    lines = ["# Dismissed requests", ""]
    for item in items:
        when = time.strftime("%Y-%m-%d %H:%M", time.localtime(item["at"]))
        lines += [f"## {item['body']}", "",
                  f"- {when} · {item['source']} · {item['title'] or 'a Rex terminal'}"]
        details = item["details"] or {}
        if details.get("context"):
            lines.append(f"- Context: {details['context']}")
        for group in details.get("groups") or []:
            options = ", ".join(option.get("label", "") for option in group.get("options") or [])
            if options:
                lines.append(f"- Options: {options}")
        if details.get("recommendation"):
            lines.append(f"- Recommended: {details['recommendation']}")
        if brief := item["brief"]:
            settings = brief.get("settings") or {}
            lines.append(f"- Brief by {settings.get('provider', '?')} {settings.get('model', '')}".rstrip())
        if item["turn"]:
            lines += ["", "<details><summary>The turn it was read from</summary>", "", "```text",
                      item["turn"], "```", "</details>"]
        lines.append("")
    return "\n".join(lines)
