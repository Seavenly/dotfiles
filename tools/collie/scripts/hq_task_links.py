"""Links kept with an agent conversation, such as the Slack threads a task waits on, so
they can be opened from Collie instead of hunted for. They belong to the conversation, as
its pull request links do, and so follow it through archive and resume."""
from datetime import datetime
import re
import time
from urllib.parse import parse_qs, urlsplit
from uuid import uuid4

MAX_LINKS = 50
MAX_URL = 2048
MAX_LABEL = 200
URL = re.compile(r"https?://[^\s<>\"'`]+")


def migrate(db):
    db.execute("""
        CREATE TABLE IF NOT EXISTS task_links (
            id TEXT PRIMARY KEY, agent TEXT NOT NULL, url TEXT NOT NULL,
            label TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL, UNIQUE (agent, url)
        )
    """)


def normalized(url):
    """Validate an explicit HTTP link and keep its path, query and fragment intact."""
    if not isinstance(url, str) or not url.strip() or len(url.strip()) > MAX_URL:
        raise ValueError("Enter an http or https link of up to 2,048 characters.")
    url = url.strip()
    address = urlsplit(url)
    if (address.scheme not in ("http", "https") or not address.hostname or "@" in address.netloc
            or any(character.isspace() or ord(character) < 32 for character in url)):
        raise ValueError("Enter an http or https link.")
    return url


def found_in(text):
    """The first http(s) link in `text`, such as a Slack thread pasted into a wait's note."""
    match = URL.search(text or "")
    if not match:
        return None
    url = match[0].rstrip(".,;")
    extra = {end: url.count(end) - url.count(start) for start, end in ("()", "[]", "{}")}
    while url and extra.get(url[-1], 0) > 0:
        extra[url[-1]] -= 1
        url = url[:-1].rstrip(".,;")
    try:
        return normalized(url)
    except ValueError:
        return None


def default_label(url):
    """What a link is called without a label of its own. A Slack message link carries no
    title, so it says when the thread started."""
    address = urlsplit(url)
    host = (address.hostname or "").lower()
    if host == "slack.com" or host.endswith(".slack.com"):
        parts = address.path.strip("/").split("/")
        stamp = parse_qs(address.query).get("thread_ts", [None])[0]
        if not stamp and len(parts) >= 3 and parts[0] == "archives" and re.fullmatch(r"p\d{16}", parts[2]):
            stamp = f"{parts[2][1:11]}.{parts[2][11:]}"
        try:
            started = datetime.fromtimestamp(float(stamp)) if stamp else None
        except (OverflowError, ValueError):
            started = None
        return f"Slack thread · {started:%b} {started.day}" if started else "Slack"
    name = host.removeprefix("www.")
    tail = next((part for part in reversed(address.path.split("/")) if part), "")
    return f"{name} · {tail}"[:MAX_LABEL] if tail else name


def owner(db, agent):
    row = db.execute("SELECT id FROM agent_sessions WHERE id = ?", (agent,)).fetchone()
    if row is None:
        raise ValueError("That Claude or Codex conversation is no longer tracked.")
    return row["id"]


def add(db, agent, url, label=""):
    """Keep `url` with the conversation, or rename it when it is already kept."""
    url = normalized(url)
    if not isinstance(label, str) or len(label.strip()) > MAX_LABEL:
        raise ValueError("Enter a label of up to 200 characters.")
    label = " ".join(label.split())
    agent = owner(db, agent)
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    existing = db.execute("SELECT id FROM task_links WHERE agent = ? AND url = ?", (agent, url)).fetchone()
    if existing:
        if label:
            db.execute("UPDATE task_links SET label = ? WHERE id = ?", (label, existing["id"]))
        return existing["id"]
    count = db.execute("SELECT count(*) FROM task_links WHERE agent = ?", (agent,)).fetchone()[0]
    if count >= MAX_LINKS:
        raise ValueError(f"A task can keep up to {MAX_LINKS} links. Remove one first.")
    link = uuid4().hex
    db.execute("INSERT INTO task_links VALUES (?, ?, ?, ?, ?)", (link, agent, url, label, int(time.time())))
    return link


def remove(db, agent, link=None, url=None):
    """Forget one of the conversation's links, by its ID or its URL."""
    agent = owner(db, agent)
    if link is not None:
        removed = db.execute("DELETE FROM task_links WHERE agent = ? AND id = ?", (agent, link)).rowcount
    else:
        removed = db.execute("DELETE FROM task_links WHERE agent = ? AND url = ?",
                             (agent, normalized(url))).rowcount
    if not removed:
        raise ValueError("That link is not kept with this task.")


def listed(db, *, live=False):
    """Every kept link with the name to show for it, oldest first per conversation."""
    scope = "JOIN agent_sessions a ON a.id = l.agent AND a.archived_at IS NULL" if live else ""
    return [dict(row, title=row["label"] or default_label(row["url"]))
            for row in db.execute(f"""
                SELECT l.id, l.agent, l.url, l.label, l.created FROM task_links l {scope}
                ORDER BY l.agent, l.created, l.id
            """)]


def of_agent(db, agent):
    return [link for link in listed(db) if link["agent"] == agent]
