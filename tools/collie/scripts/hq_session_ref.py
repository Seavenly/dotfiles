"""A shareable reference to an agent session, and what `collie-hq session` says about one:
enough for another agent to investigate it (its conversation and transcript, folder,
terminal, pull requests, links, wait, epic, and where it stands) without hunting."""
from datetime import datetime
import json
import re

import hq_activity
import hq_conversations
import hq_reports
import hq_task_links

ID = re.compile(r"[0-9a-f]{32}")
PREFIX = re.compile(r"[0-9a-f]{6,31}")


def resolve(db, reference):
    """The agent session a reference names: its HQ ID, a unique prefix of it (six or more
    characters), or its Claude or Codex conversation ID. Raises ValueError otherwise."""
    value = (reference or "").strip().lower()
    if ID.fullmatch(value):
        rows = db.execute("SELECT * FROM agent_sessions WHERE id = ?", (value,)).fetchall()
    elif PREFIX.fullmatch(value):
        rows = db.execute("SELECT * FROM agent_sessions WHERE substr(id, 1, ?) = ?",
                          (len(value), value)).fetchall()
    else:
        rows = db.execute("SELECT * FROM agent_sessions WHERE lower(agent_id) = ?", (value,)).fetchall()
    if not rows:
        raise ValueError(f"No Collie agent session matches {reference!r}.")
    if len(rows) > 1:
        raise ValueError(f"{reference!r} matches {len(rows)} sessions. Use the full session ID.")
    return rows[0]


def when(stamp):
    return datetime.fromtimestamp(stamp).astimezone().strftime("%Y-%m-%d %H:%M %Z") if stamp else None


def describe(root, db, reference, epics=None):
    """What HQ knows about a session, as a JSON-ready dict. `epics` lists the epic records
    the session holds, when the caller can read them."""
    row = resolve(db, reference)
    agent = row["id"]
    standing = json.loads(db.execute(f"""
        SELECT {hq_activity.STANDING} FROM agent_sessions a {hq_activity.STANDING_JOINS}
        WHERE a.id = ?
    """, (agent,)).fetchone()[0])
    reply = db.execute("SELECT summary, updated FROM agent_last_reply WHERE agent = ?", (agent,)).fetchone()
    report = next(hq_reports.ready(root, db, agent=agent), None)
    wait = db.execute("""
        SELECT note, until, pr, condition, link, result, watch_error FROM waits WHERE agent = ?
    """, (agent,)).fetchone()
    questions = db.execute("""
        SELECT kind, body, created FROM active_questions
        WHERE agent = ? AND resolved IS NULL ORDER BY created
    """, (agent,)).fetchall()
    notes = db.execute("""
        SELECT kind, body, created FROM task_notes WHERE agent = ? ORDER BY created DESC LIMIT 6
    """, (agent,)).fetchall()
    try:
        transcript = hq_conversations.find(row["agent_id"])
    except ValueError:
        transcript = None
    return {
        "reference": f"collie-hq session {agent}",
        "id": agent,
        "title": row["title"],
        "provider": row["provider"],
        "conversation": row["agent_id"],
        "state": "archived" if row["archived_at"] else "live",
        "archived": when(row["archived_at"]),
        "cwd": row["cwd"],
        "checkout": row["checkout_root"] or row["main_checkout"],
        "terminal": {"session": row["session"], "block": row["block"]},
        "transcripts": [str(path) for path in transcript.files] if transcript else [],
        "pull_requests": [pr for (pr,) in db.execute(
            "SELECT pr FROM review_links WHERE agent = ? ORDER BY pr", (agent,))],
        "reviewing": row["review_pr"],
        "links": [{"title": link["title"], "url": link["url"]} for link in hq_task_links.of_agent(db, agent)],
        "report": dict(report, url=hq_reports.terminal_url(report["id"])) if report else None,
        "wait": dict(wait, until=when(wait["until"])) if wait else None,
        "epics": epics or [],
        "where_it_stands": dict(standing, updated=when(standing["updated"])) if standing else None,
        "last_reply": dict(reply, updated=when(reply["updated"])) if reply else None,
        "open_requests": [dict(question, created=when(question["created"])) for question in questions],
        "recent_notes": [dict(note, created=when(note["created"])) for note in notes],
    }


def markdown(info):
    """`describe`'s answer as text for a person or an agent to read."""
    lines = [f"# {info['title']}", "",
             f"- Session: {info['id']} ({info['state']}{', archived ' + info['archived'] if info['archived'] else ''})",
             f"- {info['provider'].capitalize()} conversation: {info['conversation']}",
             f"- Folder: {info['cwd']}"]
    if info["checkout"] and info["checkout"] != info["cwd"]:
        lines.append(f"- Checkout: {info['checkout']}")
    lines.append(f"- Rex terminal: {info['terminal']['block']} in {info['terminal']['session']}")
    lines.extend(f"- Transcript: {path}" for path in info["transcripts"])
    if info["pull_requests"]:
        lines.append("- Pull requests: " + ", ".join(info["pull_requests"])
                     + (f" (reviewing {info['reviewing']})" if info["reviewing"] else ""))
    lines.extend(f"- Link: {link['title']} · {link['url']}" for link in info["links"])
    if report := info["report"]:
        lines.append(f"- Task report: {report['url']}")
    lines.extend(f"- Epic: {epic['key']} · {epic['title']}" for epic in info["epics"])
    if wait := info["wait"]:
        if wait["result"]:
            status = f"- Wait complete: {wait['result']}"
        else:
            until = wait["until"] or (f"PR {wait['pr']} ({wait['condition']})" if wait["pr"] else "cleared")
            status = f"- Waiting on: {wait['note']} · until {until}"
        lines.append(status + (f" · {wait['link']}" if wait["link"] else ""))
        if wait["watch_error"]:
            lines.append(f"- Wait monitor: {wait['watch_error']}")
    if standing := info["where_it_stands"]:
        heading = "Last reply" if standing.get("source") == "reply" else "Where it stands"
        lines += ["", f"## {heading} ({standing['updated']})", "", standing["summary"]]
        lines.extend(f"- Decided: {decision}" for decision in standing["decisions"])
    elif reply := info["last_reply"]:
        lines += ["", f"## Last reply ({reply['updated']})", "", reply["summary"]]
    if info["open_requests"]:
        lines += ["", "## Waiting on you", ""]
        lines.extend(f"- {item['kind']}: {item['body']}" for item in info["open_requests"])
    if info["recent_notes"]:
        lines += ["", "## Recent notes", ""]
        lines.extend(f"- {item['kind']} ({item['created']}): {item['body']}" for item in info["recent_notes"])
    return "\n".join(lines)
