"""Schedule and track Today briefs produced by Rex agents."""

from dataclasses import dataclass
from datetime import datetime, time, timedelta
import logging
import os
from pathlib import Path
import re
import sqlite3
import stat
import threading
import time as system_time
from uuid import uuid4

import hq_schema
import hq_today
from hq_brief_document import checked, write_document

START = time(7, 30)
END = time(16)
RETRY_SECONDS = 60
TIMEOUT_SECONDS = 45 * 60
# Each note a run ingests before it writes the brief gives it this much longer.
INGEST_SECONDS = 5 * 60
# Raw notes older than this are left to a hand ingest: one nobody ingested for
# a month was most likely skipped on purpose.
INGEST_DAYS = 30
TOKEN = re.compile(r"[0-9a-f]{32}")


@dataclass(frozen=True)
class Producer:
    root: Path
    skill: Path
    provider: str
    automatic: bool


def producer():
    options = hq_today.today_settings()
    if "brief_provider" not in options and "brief_skill" not in options and not options.get("brief_automatic"):
        return None
    provider = options.get("brief_provider")
    if provider not in ("claude", "codex"):
        raise ValueError("Set brief_provider to claude or codex in Today settings.")
    automatic = options.get("brief_automatic", False)
    if type(automatic) is not bool:
        raise ValueError("Set brief_automatic to true or false in Today settings.")
    root = hq_today.notes_root(options)
    raw = options.get("brief_skill")
    if root is None or not isinstance(raw, str) or "\x00" in raw:
        raise ValueError("Set the notes root and its relative brief_skill path in Today settings.")
    path = Path(raw)
    if path.is_absolute() or ".." in path.parts or path.name != "SKILL.md":
        raise ValueError("brief_skill must point to a SKILL.md within the notes directory.")
    with hq_today.notes_folder(root, *path.parent.parts) as folder:
        info = os.stat(path.name, dir_fd=folder, follow_symlinks=False)
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("The configured brief skill must be a regular file.")
    return Producer(root, root / path, provider, automatic)


def migrate(db):
    hq_schema.apply(db, """
        CREATE TABLE IF NOT EXISTS brief_runs (
            id TEXT PRIMARY KEY, scope TEXT NOT NULL, day TEXT NOT NULL,
            started INTEGER NOT NULL, session TEXT, block TEXT, baseline TEXT,
            ready INTEGER, error TEXT, ingest INTEGER, UNIQUE(scope, day)
        );
        CREATE TABLE IF NOT EXISTS brief_events (
            id TEXT PRIMARY KEY, session TEXT, block TEXT, title TEXT NOT NULL,
            body TEXT NOT NULL, level TEXT NOT NULL, at INTEGER NOT NULL, dismissed INTEGER, day TEXT
        );
    """)
    if "publication" not in {row["name"] for row in db.execute("PRAGMA table_info(brief_events)")}:
        db.execute("ALTER TABLE brief_events ADD COLUMN publication TEXT NOT NULL DEFAULT 'today'")
    if "ingest" not in {row["name"] for row in db.execute("PRAGMA table_info(brief_runs)")}:
        db.execute("ALTER TABLE brief_runs ADD COLUMN ingest INTEGER")


def run(db, scope, day):
    return db.execute("SELECT * FROM brief_runs WHERE scope = ? AND day = ?", (scope, day)).fetchone()


def address(row):
    return {"session": row["session"], "block": row["block"]} if row["session"] and row["block"] else None


def active(row):
    return row and not (row["ready"] or row["error"])


def timeout(row):
    """How long a run has to save its brief: longer for each note it ingests first."""
    return TIMEOUT_SECONDS + INGEST_SECONDS * (row["ingest"] or 0)


def not_ingested(candidates, sources):
    """The candidate paths that no source page's text names, in the candidates' order."""
    return [path for path in candidates if not any(path in text for text in sources)]


def pending_ingest(root, now=None):
    """The raw notes a run ingests before it writes the brief, relative to the notes root.

    Every raw/**/*.md changed in the last INGEST_DAYS that no wiki/sources page
    cites (its raw_path), oldest first: mostly yesterday's meeting transcripts.
    An unreadable folder means none, so the brief goes ahead without an ingest.
    """
    cutoff = (now or datetime.now()).timestamp() - INGEST_DAYS * 86400
    found = []
    try:
        for folder, _, names in os.walk(root / "raw"):
            for name in names:
                path = Path(folder, name)
                info = path.lstat()
                if name.endswith(".md") and stat.S_ISREG(info.st_mode) and info.st_mtime >= cutoff:
                    found.append((info.st_mtime, path.relative_to(root).as_posix()))
        if not found:
            return []
        sources = [page.read_text(errors="replace") for page in sorted((root / "wiki" / "sources").glob("*.md"))
                   if page.is_file() and not page.is_symlink()]
    except OSError:
        return []
    return not_ingested([path for _, path in sorted(found)], sources)


def holds_slice(db, scope, now):
    """Whether today's triage slice waits to be picked, so what a brief run ingests ranks into it.

    It waits while today's run ingests notes and has neither saved its brief,
    failed nor run out of time; and, with automatic briefs, on a weekday before
    16:00 when notes are waiting to be ingested and no run has started yet.
    """
    try:
        config = producer()
    except (ValueError, OSError):
        return False
    if config is None or scope != hq_today.scope_for(config.root):
        return False
    day = now.date().isoformat()
    entry = run(db, scope, day)
    if entry:
        return bool(active(entry) and entry["ingest"]) and int(now.timestamp()) - entry["started"] < timeout(entry)
    return (config.automatic and now.weekday() < 5 and now.time() < END
            and file_signature(config.root, day) is None and bool(pending_ingest(config.root, now)))


def state(db, scope, day):
    entry = run(db, scope, day) if scope else None
    try:
        config = producer()
        enabled = config is not None and scope == hq_today.scope_for(config.root)
        issue = None
    except (ValueError, OSError) as error:
        enabled, issue = False, str(error)
    result = {"enabled": enabled, "status": "later" if enabled else "disabled", "issue": issue}
    if not entry:
        if enabled:
            now = datetime.now()
            if now.weekday() >= 5:
                result["issue"] = "Automatic briefs run on weekdays." if config.automatic else None
            elif config.automatic:
                if now.time() < START:
                    result["issue"] = "Automatic briefs start at 07:30 on the Rex host."
                elif now.time() >= END:
                    result["issue"] = "No brief was written during today's scheduled window."
        return result
    blocked = active(entry) and address(entry) and db.execute("""
        SELECT 1 FROM active_questions WHERE session = ? AND block = ? AND resolved IS NULL
    """, (entry["session"], entry["block"])).fetchone()
    result.update(target=address(entry), ingest=entry["ingest"] or 0, status=(
        "ready" if entry["ready"] else "failed" if entry["error"] else "blocked" if blocked else "writing"),
        issue=entry["error"] or issue)
    return result


def file_signature(root, day):
    try:
        with hq_today.notes_folder(root, "briefs") as folder:
            for suffix in (".json", ".md"):
                try:
                    info = os.stat(day + suffix, dir_fd=folder, follow_symlinks=False)
                except FileNotFoundError:
                    continue
                return f"{suffix}:{info.st_dev}:{info.st_ino}:{info.st_size}:{info.st_mtime_ns}"
    except FileNotFoundError:
        pass
    return None


def ingest_task(paths):
    """The first step when notes came in since the last ingest.

    What they raise goes into wiki/inbox.md, where triage shows it, so the
    brief's items leave it out like any other open inbox line.
    """
    one = len(paths) == 1
    listing = "\n".join(f"- {path}" for path in paths)
    return f"""First, before the brief: {"a note has" if one else f"{len(paths)} notes have"} come in that no source page cites yet. Ingest {"it" if one else "them, oldest first,"} with the auto-ingest workflow in CLAUDE.md (read CLAUDE.md first), committing as it says, so the wiki and wiki/inbox.md are current when you gather the brief:
{listing}
This run is unattended. Where CLAUDE.md would have you stop and ask me (a source you are unsure is in scope), leave that source out, carry on with the rest and name it in sources_note; give the workflow's report in chat without waiting for me. Then write the brief. Its did rows cover these meetings too, through their source pages.

"""


def prompt(config, day, identifier, ingest=()):
    brief = config.root / "briefs" / (day + ".json")
    extra = " Use a 72-hour look-back on Monday." if hq_today.make_date(day).weekday() == 0 else ""
    first = ingest_task(ingest) if ingest else ""
    beyond = " beyond the ingest above" if ingest else ""
    return f"""{first}Write my standup brief for {day} in the Rex host's local timezone.{extra}
Follow the instructions in {config.skill} for gathering and synthesis. Its chat-only output rule is overridden for this one brief.

Write version 1 JSON. Run `collie-hq brief-example --date {day}` for a valid example and the required fields. The window and generated_at need timezone offsets.
Use did for work themes, one row per theme with a two-to-six-word title and concise plain sentences. Put calendar events with offset times in outlook.meetings and other next steps in outlook.next. Put action items in items with a mine, waiting or fyi tag and a source, excluding items already in wiki/inbox.md and PRs only awaiting my review. Use sources_note to mention unavailable sources.
Rows and items have a refs array, empty when no evidence link is available. A session ref has kind, label, full lowercase session_id and optional session_name. A PR ref has kind pr, label, repo, number and optional url. A Jira ref has kind jira, label, key and url. Use kind slack, meeting, doc or url with a label and HTTP(S) URL. A meeting has title, at and optional note and url.
Write a private temporary file outside the notes repository. Run `collie-hq check-brief --date {day} FILE` and fix any errors. Then run `collie-hq publish-brief --run {identifier} FILE` once to save it atomically to {brief}. Do not change any other notes files{beyond}, commit the brief, or send it anywhere. After publication, say it is saved."""


def event(db, now, title, body, *, target=None, level="info", day=None, publication="today"):
    db.execute("""
        INSERT INTO brief_events (id, session, block, title, body, level, at, day, publication)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
    """, (uuid4().hex, target and target["session"], target and target["block"], title, body, level, now, day, publication))
    db.execute("""
        DELETE FROM brief_events WHERE id IN (
            SELECT id FROM brief_events ORDER BY at DESC, rowid DESC LIMIT -1 OFFSET 100
        )
    """)


def mark_ready(db, identifier, day, now):
    updated = db.execute("UPDATE brief_runs SET ready = ?, error = NULL WHERE id = ? AND ready IS NULL",
                         (now, identifier))
    if updated.rowcount:
        event(db, now, "Morning brief ready", "Open Today to read it.", level="success", day=day)


def publish(db, config, identifier, sender, file):
    if config is None or not TOKEN.fullmatch(identifier):
        raise ValueError("A run from the configured Today brief producer is required.")
    entry = db.execute("SELECT * FROM brief_runs WHERE id = ?", (identifier,)).fetchone()
    if entry is None or entry["scope"] != hq_today.scope_for(config.root):
        raise ValueError("The brief run is no longer current.")
    document = checked(file, entry["day"])
    deadline = system_time.monotonic() + 5
    while entry is not None and active(entry) and not address(entry) and system_time.monotonic() < deadline:
        system_time.sleep(0.05)
        entry = db.execute("SELECT * FROM brief_runs WHERE id = ?", (identifier,)).fetchone()
    db.execute("BEGIN IMMEDIATE")
    entry = db.execute("SELECT * FROM brief_runs WHERE id = ?", (identifier,)).fetchone()
    if (entry is None or address(entry) != sender or not active(entry)
            or int(datetime.now().timestamp()) - entry["started"] >= timeout(entry)):
        raise ValueError("The brief run is no longer active in this terminal.")
    write_document(config.root, entry["day"], document)
    mark_ready(db, identifier, entry["day"], int(datetime.now().timestamp()))
    return config.root / "briefs" / (entry["day"] + ".json")


class Service:
    def __init__(self, open_db, launch_agent, rex):
        self.open_db = open_db
        self.launch_agent = launch_agent
        self.rex = rex

    def start(self):
        threading.Thread(target=self.monitor, name="today-briefs", daemon=True).start()

    def monitor(self):
        previous = None
        tick = threading.Event()
        while True:
            try:
                with self.open_db() as db:
                    hq_today.refresh_counts(db)
                self.tick()
                previous = None
            except (OSError, ValueError, sqlite3.Error) as error:
                issue = str(error)
                if issue != previous:
                    logging.warning("Today brief service: %s", issue)
                previous = issue
            tick.wait(60)

    def request(self, scope, now=None):
        config = producer()
        if config is None or scope != hq_today.scope_for(config.root):
            raise ValueError("Configure the Today brief producer on the Rex host and refresh Today.")
        return self.launch(config, now or datetime.now())

    def launch(self, config, now, automatic=False):
        day, started = now.date().isoformat(), int(now.timestamp())
        scope = hq_today.scope_for(config.root)
        baseline = file_signature(config.root, day)
        if automatic and baseline is not None:
            return None
        with self.open_db() as db:
            prior = run(db, scope, day)
            if prior and automatic:
                return None
            if active(prior):
                return address(prior)
        # A launch should never provision an unconfigured notes folder.
        hq_today.read_inbox(config.root)
        ingest = pending_ingest(config.root, now)
        identifier = uuid4().hex
        with self.open_db() as db:
            db.execute("BEGIN IMMEDIATE")
            prior = run(db, scope, day)
            if automatic and (prior or file_signature(config.root, day) is not None):
                return None
            if active(prior):
                return address(prior)
            if prior and started - prior["started"] < RETRY_SECONDS:
                raise ValueError("Wait one minute before writing the brief again.")
            previous = db.execute("""
                SELECT session FROM brief_runs WHERE scope = ? AND session IS NOT NULL
                ORDER BY started DESC LIMIT 1
            """, (scope,)).fetchone()
            db.execute("""
                INSERT INTO brief_runs (id, scope, day, started, baseline, ingest) VALUES (?, ?, ?, ?, ?, ?)
                ON CONFLICT (scope, day) DO UPDATE SET id = excluded.id, started = excluded.started,
                    baseline = excluded.baseline, ingest = excluded.ingest,
                    session = NULL, block = NULL, ready = NULL, error = NULL
            """, (identifier, scope, day, started, baseline, len(ingest)))
            db.execute("DELETE FROM brief_runs WHERE scope = ? AND day < ?",
                       (scope, (now.date() - timedelta(days=60)).isoformat()))
        try:
            session = previous["session"] if previous else None
            if session and not any(row["session_id"] == session
                                   for row in self.rex("session.list", {})["sessions"]):
                session = None
            target = self.launch_agent({
                "provider": config.provider, "title": "standup", "cwd": str(config.root),
                "session": session, "workspace_label": "notes", "prompt": prompt(config, day, identifier, ingest),
            })
        except (OSError, ValueError) as error:
            with self.open_db() as db:
                db.execute("UPDATE brief_runs SET error = ? WHERE id = ?",
                           (f"Could not start the standup agent. {error}", identifier))
            raise
        with self.open_db() as db:
            db.execute("UPDATE brief_runs SET session = ?, block = ? WHERE id = ?",
                       (target["session"], target["block"], identifier))
            event(db, started, "Morning brief is being written", "Open the standup terminal.", target=target)
        return target

    def tick(self, now=None):
        config = producer()
        if config is None:
            return
        now = now or datetime.now()
        day, stamp = now.date().isoformat(), int(now.timestamp())
        scope = hq_today.scope_for(config.root)
        with self.open_db() as db:
            active_runs = db.execute("""
                SELECT * FROM brief_runs WHERE scope = ? AND ready IS NULL AND error IS NULL
                AND day <= ? ORDER BY day DESC
            """, (scope, day)).fetchall()
            started_today = run(db, scope, day) is not None
        for entry in active_runs:
            self.observe(entry, config, stamp)
        if not started_today and config.automatic and now.weekday() < 5 and START <= now.time() < END:
            self.launch(config, now, automatic=True)

    def observe(self, entry, config, now):
        day = entry["day"]
        signature = file_signature(config.root, day)
        if signature is not None and signature != entry["baseline"]:
            document = hq_today.read_brief(config.root, day, {})
            if document["format"] != "missing" and document.get("issue") is None:
                with self.open_db() as db:
                    mark_ready(db, entry["id"], day, now)
                return
        elapsed = now - entry["started"]
        target = address(entry)
        failure = None
        if elapsed >= timeout(entry):
            failure = f"The standup agent did not save a brief within {timeout(entry) // 60} minutes."
        elif not target and elapsed >= RETRY_SECONDS:
            failure = "Rex did not report the standup terminal after launch."
        elif target and elapsed >= RETRY_SECONDS:
            failure = self.terminal_failure(target)
        if failure:
            with self.open_db() as db:
                db.execute("UPDATE brief_runs SET error = ? WHERE id = ? AND ready IS NULL", (failure, entry["id"]))

    def terminal_failure(self, target):
        session, block = target["session"], target["block"]
        with self.open_db() as db:
            question = db.execute("""
                SELECT 1 FROM active_questions WHERE session = ? AND block = ? AND resolved IS NULL
            """, (session, block)).fetchone()
            agent = db.execute("""
                SELECT a.archived_at, p.phase FROM agent_sessions a
                LEFT JOIN agent_activity p ON a.id = p.agent
                WHERE a.session = ? AND a.block = ? ORDER BY a.rowid DESC LIMIT 1
            """, (session, block)).fetchone()
        if agent and agent["archived_at"] is not None:
            return "The standup terminal closed before saving a brief."
        if not any(row["session_id"] == session for row in self.rex("session.list", {})["sessions"]):
            return "The standup terminal closed before saving a brief."
        blocks = self.rex("session.list_blocks", {"session_id": session})["blocks"] or []
        if not any(row["block_id"] == block for row in blocks):
            return "The standup terminal closed before saving a brief."
        process = self.rex("com.superlogical.terminal.process", {
            "session_id": session, "block_id": block, "args": {},
        })
        if process.get("last_exit") is not None or (not question and agent and agent["phase"] in ("done", "idle")):
            return "The standup agent finished without saving a brief."
        return None
