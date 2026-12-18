#!/usr/bin/env python3
"""Store agent attention and serve selected reports from the Rex machine."""
import argparse
import fcntl
import gzip
import hashlib
import hmac
import json
import logging
import mimetypes
import os
import pwd
from pathlib import Path
import re
import secrets
import shlex
import shutil
import sqlite3
import stat
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor, wait
from contextlib import closing, contextmanager
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit
from uuid import UUID, uuid4

# Collie was called Rune Rex. Honour settings under the old names, before the
# HQ modules below read the environment.
for _name in [name for name in os.environ if name.startswith(("RUNE_REX_", "RUNE_HQ_"))]:
    os.environ.setdefault(
        _name.replace("RUNE_REX_", "COLLIE_", 1) if _name.startswith("RUNE_REX_")
        else _name.replace("RUNE_HQ_", "COLLIE_HQ_", 1),
        os.environ[_name])

import hq_activity
import hq_archive
import hq_legacy
import hq_brief
import hq_engineering
import hq_brief_document
import hq_clipboard
import hq_claude_permissions
import hq_cleanup
import hq_cleanup_git
import hq_codex_permissions
import hq_codex_turns
import hq_diff_context
import hq_git
import hq_review
import hq_wait
import hq_notifications
import hq_repos
import hq_reports
import hq_schema
import hq_today
import hq_conversations
import hq_created_pulls
import hq_task_pages
import hq_dismissals
import hq_epic
import hq_epic_sources
import hq_pins
import hq_task_attention
import hq_session_ref
import hq_task_links
import hq_titles
import hq_turn_briefs
import hq_usage

REVIEW_DEPTHS = ("walkthrough", "quick", "detailed", "feedback")


def workspace():
    if "COLLIE_HQ_STATE" in os.environ:
        return Path(os.environ["COLLIE_HQ_STATE"])
    state = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state"))
    return hq_legacy.migrated(state / "rune-rex-hq", state / "collie-hq")


@contextmanager
def open_db(root):
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with closing(sqlite3.connect(root / "attention.sqlite3", timeout=10)) as connection:
        connection.row_factory = sqlite3.Row
        initialize_db(connection)
        with connection:
            yield connection


def initialize_db(connection):
    if hq_schema.checked_version(connection) == hq_schema.VERSION:
        return
    with connection:
        connection.execute("BEGIN IMMEDIATE")
        if hq_schema.checked_version(connection) == hq_schema.VERSION:
            return
        hq_schema.apply(connection, """
            CREATE TABLE IF NOT EXISTS questions (
                id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
                event_key TEXT NOT NULL, body TEXT NOT NULL, created INTEGER NOT NULL,
                resolved INTEGER, kind TEXT NOT NULL DEFAULT 'question', UNIQUE (session, block, event_key)
            );
            CREATE TABLE IF NOT EXISTS waits (
                session TEXT NOT NULL, block TEXT NOT NULL, note TEXT NOT NULL,
                until INTEGER NOT NULL, id TEXT NOT NULL, PRIMARY KEY (session, block)
            );
            CREATE TABLE IF NOT EXISTS reports (
                id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
                UNIQUE (session, block)
            );
            CREATE TABLE IF NOT EXISTS agent_sessions (
                id TEXT PRIMARY KEY, provider TEXT NOT NULL, agent_id TEXT NOT NULL,
                session TEXT NOT NULL, block TEXT NOT NULL, cwd TEXT NOT NULL,
                title TEXT NOT NULL, archived_at INTEGER, resume_ticket TEXT, ticket_at INTEGER,
                title_user_set INTEGER NOT NULL DEFAULT 0, main_checkout TEXT, checkout_root TEXT,
                review_pr TEXT, background_viewer INTEGER NOT NULL DEFAULT 0,
                UNIQUE(provider, agent_id)
            );
            CREATE TABLE IF NOT EXISTS review_links (
                pr TEXT NOT NULL, agent TEXT NOT NULL, PRIMARY KEY(pr, agent)
            );
            CREATE TABLE IF NOT EXISTS review_launches (
                pr TEXT NOT NULL, provider TEXT NOT NULL, session TEXT NOT NULL, block TEXT NOT NULL,
                PRIMARY KEY (session, block)
            );
            CREATE TABLE IF NOT EXISTS review_tasks (
                signature TEXT PRIMARY KEY, pr TEXT NOT NULL, provider TEXT NOT NULL,
                checkout TEXT NOT NULL, session TEXT NOT NULL, block TEXT NOT NULL,
                agent TEXT, repo_space INTEGER NOT NULL, opened INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS review_tasks_checkout ON review_tasks (checkout, repo_space);
            CREATE INDEX IF NOT EXISTS review_tasks_agent ON review_tasks (agent, opened);
            CREATE TABLE IF NOT EXISTS agent_activity (
                agent TEXT PRIMARY KEY, phase TEXT NOT NULL, turn TEXT, revision INTEGER NOT NULL,
                changed_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS agent_archive_hidden (
                agent TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS agent_archive_cleaned (
                agent TEXT PRIMARY KEY,
                archived_at INTEGER NOT NULL,
                result TEXT
            );
            CREATE TABLE IF NOT EXISTS task_cleanups (
                id TEXT PRIMARY KEY,
                agent TEXT,
                session TEXT NOT NULL,
                block TEXT NOT NULL,
                record TEXT NOT NULL,
                completed INTEGER
            );
            CREATE UNIQUE INDEX IF NOT EXISTS active_agent_cleanup
                ON task_cleanups (agent) WHERE completed IS NULL;
            CREATE TABLE IF NOT EXISTS conversation_opens (
                conversation TEXT PRIMARY KEY, ticket TEXT NOT NULL UNIQUE,
                provider TEXT NOT NULL, config TEXT NOT NULL, cwd TEXT NOT NULL,
                title TEXT NOT NULL, opened INTEGER NOT NULL, background_job TEXT
            );
            CREATE TABLE IF NOT EXISTS agent_standing (
                agent TEXT PRIMARY KEY, summary TEXT NOT NULL, decisions TEXT NOT NULL, updated INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS agent_last_reply (
                agent TEXT PRIMARY KEY, summary TEXT NOT NULL, updated INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS question_review (
                question TEXT PRIMARY KEY, pr TEXT NOT NULL, file TEXT NOT NULL, needle TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS question_details (
                question TEXT PRIMARY KEY, value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS question_notices (
                question TEXT PRIMARY KEY, agent TEXT, dismissed INTEGER
            );
            CREATE TABLE IF NOT EXISTS question_answers (
                question TEXT PRIMARY KEY, body TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS task_notes (
                id TEXT PRIMARY KEY, agent TEXT, session TEXT NOT NULL, block TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ('decided', 'fyi')), event_key TEXT,
                body TEXT NOT NULL, created INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS task_notes_scope ON task_notes (agent, session, block, kind, created);
            CREATE INDEX IF NOT EXISTS task_notes_recent ON task_notes (agent, session, block, created);
            CREATE TABLE IF NOT EXISTS review_terminals (
                slug TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS review_snoozes (
                pr TEXT PRIMARY KEY, asks TEXT NOT NULL, until INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS review_seen (
                pr TEXT PRIMARY KEY, cutoff TEXT NOT NULL, recorded INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wait_events (
                id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
                agent TEXT, pr TEXT, title TEXT NOT NULL, body TEXT NOT NULL,
                level TEXT NOT NULL, at INTEGER NOT NULL, dismissed INTEGER
            );
            CREATE TABLE IF NOT EXISTS review_events (
                id TEXT PRIMARY KEY, pr TEXT, title TEXT NOT NULL, body TEXT NOT NULL,
                level TEXT NOT NULL, at INTEGER NOT NULL, dismissed INTEGER
            );
            CREATE TABLE IF NOT EXISTS review_alert_state (
                id INTEGER PRIMARY KEY, config TEXT NOT NULL, viewer TEXT NOT NULL,
                failing INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS review_alert_baselines (
                repo TEXT PRIMARY KEY, pulls TEXT NOT NULL
            );
        """)
        hq_today.migrate(connection)
        hq_brief.migrate(connection)
        hq_engineering.migrate(connection)
        hq_turn_briefs.migrate(connection)
        hq_conversations.migrate(connection)
        hq_activity.migrate(connection)
        if "id" not in {row["name"] for row in connection.execute("PRAGMA table_info(waits)")}:
            if not connection.in_transaction:
                connection.execute("BEGIN IMMEDIATE")
            if "id" not in {row["name"] for row in connection.execute("PRAGMA table_info(waits)")}:
                connection.execute("ALTER TABLE waits ADD COLUMN id TEXT")
                connection.execute("UPDATE waits SET id = lower(hex(randomblob(16)))")
        if "kind" not in {row["name"] for row in connection.execute("PRAGMA table_info(questions)")}:
            if not connection.in_transaction:
                connection.execute("BEGIN IMMEDIATE")
            if "kind" not in {row["name"] for row in connection.execute("PRAGMA table_info(questions)")}:
                connection.execute("ALTER TABLE questions ADD COLUMN kind TEXT NOT NULL DEFAULT 'question'")
        agent_columns = {"title_user_set": "INTEGER NOT NULL DEFAULT 0", "main_checkout": "TEXT", "review_pr": "TEXT",
                         "background_viewer": "INTEGER NOT NULL DEFAULT 0", "checkout_root": "TEXT",
                         "checkout_identity": "TEXT", "window_position": "INTEGER", "worktree_stamp": "TEXT",
                         "last_archived_at": "INTEGER NOT NULL DEFAULT 0",
                         # The title came from the conversation itself (Claude's ai-title).
                         "title_auto": "INTEGER NOT NULL DEFAULT 0",
                         # The name last chosen in Claude or Codex itself (/rename), as HQ saw it.
                         "title_chosen": "TEXT",
                         # Which hooks the provider was launched with, as launch_stamp gives them.
                         "launch_stamp": "TEXT"}
        existing = {row["name"] for row in connection.execute("PRAGMA table_info(agent_sessions)")}
        if not agent_columns.keys() <= existing:
            if not connection.in_transaction:
                connection.execute("BEGIN IMMEDIATE")
            existing = {row["name"] for row in connection.execute("PRAGMA table_info(agent_sessions)")}
            for name in agent_columns.keys() - existing:
                connection.execute(f"ALTER TABLE agent_sessions ADD COLUMN {name} {agent_columns[name]}")
            if "last_archived_at" not in existing:
                connection.execute("""
                    UPDATE agent_sessions AS a SET last_archived_at = max(
                        coalesce(a.archived_at, 0),
                        coalesce((SELECT c.archived_at FROM agent_archive_cleaned c WHERE c.agent = a.id), 0)
                    )
                """)
        hq_wait.migrate(connection)
        hq_task_links.migrate(connection)
        hq_task_pages.migrate(connection)
        hq_dismissals.migrate(connection)
        if connection.execute("PRAGMA user_version").fetchone()[0] < 1:
            if not connection.in_transaction:
                connection.execute("BEGIN IMMEDIATE")
            if connection.execute("PRAGMA user_version").fetchone()[0] < 1:
                # Keep legacy PR waits associated with their live conversation.
                connection.execute("""
                    INSERT OR IGNORE INTO review_links (pr, agent)
                    SELECT waits.pr, (SELECT agent.id FROM agent_sessions AS agent
                        WHERE (agent.session, agent.block) = (waits.session, waits.block)
                          AND agent.archived_at IS NULL ORDER BY agent.rowid DESC LIMIT 1)
                    FROM waits WHERE waits.pr IS NOT NULL
                """)
                connection.execute("PRAGMA user_version = 1")
        hq_task_attention.migrate(connection)
        hq_codex_turns.migrate(connection)
        hq_cleanup.migrate_history(connection)
        hq_archive.migrate(connection)
        hq_codex_turns.migrate_delegation(connection)
        connection.execute("""
            CREATE INDEX IF NOT EXISTS questions_recent_closed
            ON questions (agent, session, block, resolved) WHERE resolved IS NOT NULL
        """)
        connection.execute(f"PRAGMA user_version = {hq_schema.VERSION}")


def target_id(kind, value):
    if not isinstance(value, str):
        raise ValueError("A Rex session and block are required.")
    prefix, _, raw = value.partition(":")
    try:
        if prefix != kind:
            raise ValueError
        return f"{kind}:{UUID(raw)}"
    except ValueError as error:
        raise ValueError("Invalid Rex session or block ID.") from error


def target_address(values):
    return [target_id(kind, values.get(kind)) for kind in ("session", "block")]


def resolve_block_sessions(blocks):
    sessions = {}
    for index in range(0, len(blocks), 32):
        queries = blocks[index:index + 32]
        reply = rex_call("target.resolve", {"kinds": ["session"], "queries": queries})
        results = reply.get("results") or []
        if [result.get("query") for result in results] != queries:
            raise ValueError("Rex could not verify terminal sessions.")
        for result in results:
            target = result.get("target") or {}
            if result.get("status") == "resolved" and target.get("kind") == "session":
                sessions[result["query"]] = target_id("session", target.get("session_id"))
            elif result.get("status") != "not_found":
                raise ValueError("Rex could not verify a unique terminal session.")
    return sessions


def address_from_block(session, block):
    block = target_id("block", block)
    if not session:
        session = resolve_block_sessions([block]).get(block)
        if not session:
            raise ValueError("Rex could not find the session for this terminal.")
    return [target_id("session", session), block]


def terminal_address():
    return address_from_block(os.environ.get("REX_SESSION"), os.environ.get("REX_BLOCK"))


def question(db, body, key, kind="question", review=None, details=None, notify=False, hook_owner=None,
             address=None):
    if not body.strip() or len(body) > 8192 or (key is not None and (not key.strip() or len(key) > 512)):
        raise ValueError("Supply a question of 1–8192 characters and an event key of 1–512 characters.")
    session, block = address or terminal_address()
    hq_task_attention.lock(db)
    agent = hq_task_attention.owner_id(db, (session, block))
    pending_owner = hq_task_attention.hook_identity(*hook_owner) if hook_owner and agent is None else None
    if key is None:
        if review is None and details is None:
            previous = hq_pins.pending_manual(db, (session, block), body)
            if previous:
                identifier = previous["id"]
                if notify:
                    hq_notifications.post_question(db, identifier, agent)
                return identifier
            key = f"manual:{uuid4().hex}"
        else:
            key = uuid4().hex
    inserted = db.execute("""
        INSERT INTO questions (id, session, block, event_key, body, created, kind, agent, pending_owner)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING
    """, (uuid4().hex, session, block, key, body, int(time.time()), kind, agent, pending_owner))
    identifier = db.execute("""
        SELECT id FROM questions WHERE session = ? AND block = ? AND event_key = ?
        AND agent IS ? AND pending_owner IS ?
    """, (session, block, key, agent, pending_owner)).fetchone()["id"]
    if review and inserted.rowcount:
        db.execute("INSERT INTO question_review VALUES (?, ?, ?, ?)",
                   (identifier, review["key"], review["file"], review["find"]))
    if details and inserted.rowcount:
        db.execute("INSERT INTO question_details VALUES (?, ?)",
                   (identifier, json.dumps(details, ensure_ascii=False)))
    if notify and inserted.rowcount:
        hq_notifications.post_question(db, identifier, agent)
    return identifier


def manual_question_details(context, values, recommended):
    context = context.strip()
    if len(context) > 2048:
        raise ValueError("Keep the question context to 2,048 characters.")
    if len(values) > 8:
        raise ValueError("Use at most eight question options.")
    labels = set()
    options = []
    for value in values:
        label, separator, text = value.partition("=")
        text = text.strip()
        if (not separator or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,11}", label)
                or not text or len(text) > 320 or label in labels):
            raise ValueError("Use unique KEY=TEXT options with keys of 1–12 and text of 1–320 characters.")
        labels.add(label)
        options.append({"label": label, "text": text, "recommended": label == recommended})
    if recommended is not None and recommended not in labels:
        raise ValueError("Recommend one of the supplied option keys.")
    groups = [{"heading": "", "options": options}] if options else []
    return {"context": context, "groups": groups} if context or groups else None


def provider_question(data, field):
    parts = data.get("questions") if isinstance(data, dict) else None
    if not isinstance(parts, list):
        return "", None
    prompts = [(item[field].strip(), item) for item in parts if isinstance(item, dict)
               and isinstance(item.get(field), str) and item[field].strip()]
    groups = []
    for heading, item in prompts[:8]:
        options = []
        raw_options = item.get("options")
        if isinstance(raw_options, list) and not item.get("isSecret"):
            for option in raw_options[:8]:
                if not isinstance(option, dict) or not isinstance(option.get("label"), str):
                    continue
                label = option["label"].strip()
                recommended = label.lower().endswith(" (recommended)")
                if recommended:
                    label = label[:-len(" (Recommended)")].rstrip()
                if label:
                    description = option.get("description")
                    options.append({
                        "label": label[:80],
                        "text": description.strip()[:320] if isinstance(description, str) else "",
                        "recommended": recommended,
                    })
        if options:
            groups.append({"heading": heading[:1024] if len(prompts) > 1 else "", "options": options})
    return "\n".join(body for body, _ in prompts)[:8192], {"context": "", "groups": groups} if groups else None


def conversation_address(db, conversation):
    """The terminal of the live HQ session that runs a Claude or Codex conversation ID."""
    row = db.execute("SELECT session, block FROM agent_sessions WHERE id = ?",
                     (tracked_agent(db, conversation),)).fetchone()
    return row["session"], row["block"]


def tracked_agent(db, conversation):
    """The live HQ session that runs a Claude or Codex conversation ID, such as one a tool just resumed."""
    row = db.execute("""
        SELECT id FROM agent_sessions WHERE agent_id = ? AND archived_at IS NULL
    """, (conversation,)).fetchone()
    if row is None:
        raise ValueError(f"No live Claude or Codex session runs conversation {conversation}.")
    return row["id"]


def link_review(db, key, *, address=None, agent=None, unlink=False, reviewing=False):
    repo, number = hq_review.linked_coordinate(key)
    if type(unlink) is not bool:
        raise ValueError("Choose whether to link or unlink the pull request.")
    pr = f"{repo}#{number}"
    db.execute("BEGIN IMMEDIATE")
    if address is not None:
        target = db.execute("""
            SELECT id FROM agent_sessions WHERE session = ? AND block = ? AND archived_at IS NULL
        """, address).fetchone()
    else:
        target = db.execute("""
            SELECT id FROM agent_sessions WHERE id = ? AND archived_at IS NULL
        """, (agent,)).fetchone()
    if target is None:
        raise ValueError("The selected terminal has no live Claude or Codex session.")
    if unlink:
        db.execute("DELETE FROM review_links WHERE pr = ? AND agent = ?", (pr, target["id"]))
        db.execute("UPDATE agent_sessions SET review_pr = NULL WHERE id = ? AND review_pr = ?", (target["id"], pr))
    else:
        db.execute("INSERT OR IGNORE INTO review_links VALUES (?, ?)", (pr, target["id"]))
        # The session reviews this PR, as a review Collie started or a "review #n" prompt
        # would say: its row shows the Review chip, which opens the PR in Review.
        if reviewing:
            db.execute("UPDATE agent_sessions SET review_pr = ? WHERE id = ?", (pr, target["id"]))


def held_epics(db, reference):
    """The epics the session holds, named by their cached Jira titles where HQ has them."""
    agent = hq_session_ref.resolve(db, reference)["id"]
    agents = [dict(row) for row in db.execute("""
        SELECT id, agent_id, session, block, title, provider FROM agent_sessions WHERE archived_at IS NULL
    """)]
    cached = hq_epic_sources.load_json(workspace() / "epic-titles.json")
    titles = next((row.get("evidence") for row in cached if isinstance(row, dict) and row.get("key") == "epics"),
                  None) if isinstance(cached, list) else None
    titles = titles if isinstance(titles, dict) else {}
    return [{"key": key, "title": titles.get(key) or summary["title"]}
            for key, (summary, _) in sorted(hq_epic.records(hq_epic.runs_root(), agents).items())
            if (summary.get("holder") or {}).get("agent") == agent]


def save_agent_wait(db, address, note, *, link=None, **options):
    # What the task waits on, such as a Slack thread: the link given, else one in the note.
    # It is kept with the wait and with the conversation, so it can still be opened from
    # Collie after the wait ends.
    if link is None:
        link = hq_task_links.found_in(note)
    elif isinstance(link, str) and not link.strip():
        link = None
    else:
        link = hq_task_links.normalized(link)
    hq_wait.save(db, address, note, link=link, **options)
    if link and (agent := hq_task_attention.owner_id(db, address)):
        hq_task_links.add(db, agent, link)
    if pr := options.get("pr"):
        db.execute("""
            INSERT OR IGNORE INTO review_links (pr, agent)
            SELECT ?, id FROM agent_sessions WHERE session = ? AND block = ? AND archived_at IS NULL
            ORDER BY rowid DESC LIMIT 1
        """, (pr, *address))


def decorate_review_state(db, feed):
    now = int(time.time())
    saved = {row["pr"]: row for row in db.execute("SELECT * FROM review_snoozes WHERE until > ?", (now,))}
    seen = {row["pr"]: row["cutoff"] for row in db.execute(
        "SELECT pr, cutoff FROM review_seen WHERE recorded > ?", (now - 30 * 86400,))}
    pulls = []
    for record in feed["pulls"]:
        pull = dict(record, updated_at=hq_review.pull_timestamp(record.get("updated")))
        state = saved.get(pull["key"])
        if state and pull["lane"] == "team":
            if set(pull["reasons"]).issubset(json.loads(state["asks"])):
                resumes = datetime.fromtimestamp(state["until"]).strftime("%a %b %d")
                pull["snoozed_until"] = resumes
            else:
                db.execute("""
                    DELETE FROM review_snoozes WHERE pr = ? AND asks = ? AND until = ?
                """, (pull["key"], state["asks"], state["until"]))
        if "feedback_times" in pull:
            cutoff = seen.get(pull["key"])
            times = pull.pop("feedback_times")
            pull["unanswered"] = sum(timestamp > (cutoff or "") for timestamp in times)
            pull["has_seen_mark"] = cutoff is not None
            if cutoff is not None:
                pull["feedback_seen_at"] = cutoff
        pulls.append(pull)
    open_diffs = []
    for row in db.execute("""
        SELECT slug, session, block FROM review_terminals
        WHERE slug GLOB '*/*/pr/[1-9]*' ORDER BY rowid DESC LIMIT 512
    """):
        match = hq_review.SLUG.fullmatch(row["slug"])
        if match:
            key = f"{match[1].lower()}#{int(match[2])}"
            open_diffs.append(dict(key=key, session=row["session"], block=row["block"]))
    review_terminals = [dict(row) for row in db.execute("""
        SELECT session, block FROM review_terminals
        WHERE slug NOT GLOB 'branch-review:*' ORDER BY rowid DESC LIMIT 512
    """)]
    return dict(feed, pulls=pulls, open_diffs=open_diffs, review_terminals=review_terminals)


def set_snooze(db, feed, key, duration):
    repo, number = hq_review.coordinate(key)
    key = f"{repo}#{number}"
    db.execute("DELETE FROM review_snoozes WHERE until <= ?", (int(time.time()),))
    if duration == "clear":
        db.execute("DELETE FROM review_snoozes WHERE pr = ?", (key,))
        return
    pull = next((pull for pull in feed["pulls"] if pull["key"] == key and pull["lane"] == "team"), None)
    if pull is None:
        raise ValueError("Select a current Team PR to snooze.")
    if pull.get("held_by_bot"):
        raise ValueError(f"{key} is held by the review bot.")
    until = hq_review.snooze_until(duration, datetime.now())
    db.execute("""
        INSERT INTO review_snoozes VALUES (?, ?, ?) ON CONFLICT(pr) DO UPDATE SET
            asks = excluded.asks, until = excluded.until
    """, (key, json.dumps(pull["reasons"]), until))


def mark_review_seen(db, feed, key, clear):
    repo, number = hq_review.coordinate(key)
    key = f"{repo}#{number}"
    if type(clear) is not bool:
        raise ValueError("Choose whether to mark or restore feedback.")
    db.execute("DELETE FROM review_seen WHERE recorded <= ?", (int(time.time()) - 30 * 86400,))
    if clear:
        db.execute("DELETE FROM review_seen WHERE pr = ?", (key,))
        return
    pull = next((row for row in feed["pulls"] if row["key"] == key and row["lane"] == "mine"), None)
    if pull is None or "feedback_times" not in pull:
        raise ValueError("Select one of your PRs with loaded feedback.")
    now = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    cutoff = max([now, *pull["feedback_times"]])
    db.execute("""
        INSERT INTO review_seen VALUES (?, ?, ?) ON CONFLICT(pr) DO UPDATE SET
            cutoff = excluded.cutoff, recorded = excluded.recorded
    """, (key, cutoff, int(time.time())))


def begin_agent_turn(db, provider, conversation, address, turn=None, prompt=None):
    started = hq_activity.began(db, provider, conversation, address, turn, prompt=prompt)
    if started:
        resolve_prompts(db, address, f"reply:{provider}:{conversation}:")
    return started


def reply_question_fingerprint(ref, text):
    key = f"#{ref}" if ref else " ".join(text.split())[:300].rstrip()
    return hashlib.sha256(key.casefold().encode()).hexdigest()


def finish_agent_turn(db, provider, conversation, address, *, interrupted, turn=None, reply=None,
                      transcript=None):
    # Pages the reply names, such as an overview the agent wrote with a script.
    hq_task_pages.from_reply(db, provider, conversation, address, reply)
    revision = hq_activity.finished(db, provider, conversation, address, interrupted=interrupted,
                                    turn=turn, reply=reply)
    if revision is not None:
        # Show questions from the reply immediately. A turn brief can enrich them later.
        hq_turn_briefs.request(db, provider, conversation, address, revision, transcript,
                               turn=hq_activity.turn_key(turn), reply=reply)
        prefix = f"reply:{provider}:{conversation}:{revision}:"
        for ask in hq_activity.reply_questions(reply):
            fingerprint = reply_question_fingerprint(ask.ref, ask.text)
            details = {"context": "", "groups": [], "recommendation": ask.recommendation} if ask.recommendation else None
            question(db, ask.body, prefix + fingerprint, kind="reply", details=details, notify=True,
                     hook_owner=(provider, conversation), address=address)


# A Stop hook Claude cancels (a stalled machine can outlast its timeout) never reports the end of
# its turn, and an interrupted turn runs none, so the session would show as working until its next
# prompt. Claude Code writes both ends into the transcript, so a turn still working once its
# transcript has been quiet this long is read there.
STALLED_TURN_SECONDS = 15


def recover_stalled_turns(db, now=None):
    now = time.time() if now is None else now
    rows = db.execute("""
        SELECT a.agent_id, a.session, a.block, p.changed_at FROM agent_sessions a
        JOIN agent_activity p ON p.agent = a.id
        WHERE a.archived_at IS NULL AND a.provider = 'claude' AND a.background_viewer = 0
          AND p.phase = 'working' AND p.changed_at < ?
    """, (now - STALLED_TURN_SECONDS,)).fetchall()
    for row in rows:
        transcript = hq_turn_briefs.locate("", row["agent_id"])
        try:
            # A transcript written since then belongs to a turn that may still be running.
            if transcript is None or os.stat(transcript).st_mtime > now - STALLED_TURN_SECONDS:
                continue
            ending = hq_turn_briefs.turn_end(hq_turn_briefs.transcript_tail(transcript))
        except OSError:
            continue
        # Only an end recorded after this turn began, and one its own hook has had time to report.
        if ending is None or not row["changed_at"] - 1 <= ending[2] <= now - STALLED_TURN_SECONDS:
            continue
        kind, reply, _ = ending
        address = (row["session"], row["block"])
        with db:
            if not hq_task_attention.provider_event(db, address, "claude", row["agent_id"]):
                continue
            finish_agent_turn(db, "claude", row["agent_id"], address, interrupted=kind == "interrupted",
                              reply=reply, transcript=transcript)
        logging.warning("Read the end of a Claude turn its hook didn't report from the transcript (%s)",
                        row["agent_id"])


def land_turn_brief(db, job, brief):
    """Enrich the turn's questions while preserving their IDs and dispositions."""
    hq_task_attention.lock(db)
    agent = db.execute("""
        SELECT session, block FROM agent_sessions
        WHERE id = ? AND provider = ? AND agent_id = ? AND archived_at IS NULL
    """, (job["agent"], job["provider"], job["conversation"])).fetchone()
    if agent is None:
        return
    address = (agent["session"], agent["block"])
    if hq_task_attention.owner_id(db, address) != job["agent"]:
        return
    prefix = f"reply:{job['provider']}:{job['conversation']}:{job['revision']}:"
    known = {row["event_key"][len(prefix):]: row["id"] for row in db.execute("""
        SELECT id, event_key FROM questions
        WHERE agent = ? AND substr(event_key, 1, ?) = ?
    """, (job["agent"], len(prefix), prefix))}
    for ask in brief["asks"]:
        body, details = hq_turn_briefs.card(ask)
        fingerprint = reply_question_fingerprint(ask["ref"], ask["question"])
        if identifier := known.get(fingerprint) or known.get(f"brief:{fingerprint}"):
            db.execute("UPDATE questions SET body = ? WHERE id = ?", (body, identifier))
            db.execute("""
                INSERT INTO question_details (question, value) VALUES (?, ?)
                ON CONFLICT(question) DO UPDATE SET value = excluded.value
            """, (identifier, json.dumps(details, ensure_ascii=False)))
        else:
            key = f"brief:{fingerprint}"
            known[key] = question(db, body, prefix + key, kind="reply", details=details,
                                  notify=True, address=address)


def claude_hook(db):
    if not os.environ.get("REX_BLOCK"):
        return
    payload = json.load(sys.stdin)
    event = payload.get("hook_event_name")
    if event == "SessionStart":
        register_agent(db, "claude", payload)
        return
    address = terminal_address()
    root = workspace()
    identity = hq_claude_permissions.conversation(payload)
    if identity is None or not hq_task_attention.provider_event(db, address, "claude", identity):
        return
    hook_owner = ("claude", identity)
    if event == "PermissionRequest":
        hq_claude_permissions.request(db, root, address, payload, lambda body, key:
                                      question(db, body, key, kind="approval", notify=True, hook_owner=hook_owner))
        return
    if event in ("PostToolUse", "PostToolUseFailure"):
        hq_claude_permissions.complete(db, root, address, payload)
        hq_created_pulls.link(db, "claude", identity, address, payload)
        if event == "PostToolUse":
            hq_task_pages.from_tool(db, "claude", identity, address, payload)
    if event in ("UserPromptSubmit", "Stop"):
        # Claude names the conversation as it goes; the session takes that name until
        # someone gives it one.
        if transcript := hq_turn_briefs.locate(payload.get("transcript_path") or "", identity):
            chosen, suggested = hq_titles.claude_names(transcript)
            hq_titles.follow(db, "claude", identity, chosen=chosen, suggested=suggested)
    if event in ("UserPromptSubmit", "Stop", "SessionEnd"):
        if hq_claude_permissions.marker(root, address).is_file():
            hq_claude_permissions.clear(db, root, address, identity)
        if event == "UserPromptSubmit":
            if begin_agent_turn(db, "claude", identity, address, prompt=payload.get("prompt")):
                hq_activity.link_review_request(db, root, "claude", identity, address, payload.get("prompt"))
        else:
            finish_agent_turn(db, "claude", identity, address, interrupted=event == "SessionEnd",
                              reply=payload.get("last_assistant_message"),
                              transcript=payload.get("transcript_path"))
            if event == "SessionEnd":
                resolve_prompts(db, address, f"claude:{identity}:")
        return
    if payload.get("tool_name") != "AskUserQuestion":
        return
    run_id = payload.get("session_id")
    call_id = payload.get("tool_use_id")
    if not run_id or not call_id:
        return
    key = f"claude:{run_id}:{call_id}"
    if event == "PreToolUse":
        body, details = provider_question(payload.get("tool_input"), "question")
        if body:
            question(db, body, key, details=details, notify=True, hook_owner=hook_owner)
    elif event in ("PostToolUse", "PostToolUseFailure"):
        db.execute("""
            UPDATE questions SET resolved = ?
            WHERE id IN (SELECT id FROM hook_questions
                WHERE session = ? AND block = ? AND event_key = ? AND resolved IS NULL)
        """, (int(time.time()), *address, key))


def claude_settings():
    command = hook_command("claude")
    hook = {"matcher": "AskUserQuestion", "hooks": [{"type": "command", "command": command}]}

    # An approval waits on the person, so its hook stays short. The others take about 0.1 s,
    # but one Claude cancels loses the turn's start or end, so they get room for a busy machine.
    def activity(seconds):
        return {"hooks": [{"type": "command", "command": command, "timeout": seconds}]}
    guarded = {"hooks": [{"type": "command", "command": hq_claude_permissions.guarded(command, workspace()),
                           "timeout": 2}]}
    pulls = {"matcher": "Bash", "hooks": [{"type": "command", "command": hq_created_pulls.guard(command),
                                           "timeout": 5}]}
    pages = {"matcher": "|".join(hq_task_pages.WRITES),
             "hooks": [{"type": "command", "command": hq_task_pages.guard(command), "timeout": 5}]}
    return {"hooks": {
        "SessionStart": [session_hook("claude")],
        "PreToolUse": [hook],
        "PermissionRequest": [activity(2)],
        "PostToolUse": [hook, guarded, pulls, pages],
        "PostToolUseFailure": [hook, guarded, pulls],
        "UserPromptSubmit": [activity(5)],
        "Stop": [activity(10)],
        "SessionEnd": [activity(10)],
    }}


def session_hook(provider):
    command = hook_command(provider)
    return {"matcher": "startup|resume|clear|fork", "hooks": [{"type": "command", "command": command}]}


def hook_command(provider):
    return shlex.join([sys.executable or executable("python3"), str(Path(__file__).resolve()), f"{provider}-hook"])


def codex_hooks():
    command = session_hook("codex")["hooks"][0]["command"]
    hooks = [{"type": "command", "command": command}]
    guarded = {"type": "command", "command": hq_codex_permissions.guarded(command, workspace())}
    return {
        "SessionStart": [session_hook("codex")],
        "UserPromptSubmit": [{"hooks": hooks}],
        "PreToolUse": [{"matcher": "^request_user_input(_async)?$", "hooks": hooks}],
        "PostToolUse": [{"matcher": "^request_user_input$", "hooks": hooks},
                        {"matcher": "^(Bash|apply_patch|mcp__.*)$", "hooks": [guarded]},
                        {"matcher": "^Bash$", "hooks": [{"type": "command",
                                                         "command": hq_created_pulls.guard(command)}]},
                        {"matcher": "^apply_patch$", "hooks": [{"type": "command",
                                                                "command": hq_task_pages.guard(command)}]}],
        "PermissionRequest": [{"hooks": hooks}],
        "Stop": [{"hooks": hooks}],
        "SubagentStart": [{"hooks": hooks}],
        "SubagentStop": [{"hooks": hooks}],
        "Interrupt": [{"hooks": hooks}],
    }


def codex_flags():
    def toml_group(group):
        fields = []
        if "matcher" in group:
            fields.append("matcher = " + json.dumps(group["matcher"]))
        command = json.dumps(group["hooks"][0]["command"], ensure_ascii=False)
        fields.append(f'hooks = [{{type = "command", command = {command}}}]')
        return "{" + ", ".join(fields) + "}"

    flags = []
    for event, groups in codex_hooks().items():
        flags.extend(("-c", f"hooks.{event}=[{', '.join(map(toml_group, groups))}]"))
    return flags


def codex_hook(db, payload):
    if not os.environ.get("REX_BLOCK"):
        return
    event = payload.get("hook_event_name")
    child = payload.get("agent_id")
    # Codex shares the root session ID with its children. Their lifecycle
    # events must leave the root turn and its outstanding questions intact.
    if child is not None and event in ("SessionStart", "Stop", "Interrupt"):
        return
    if event in ("SubagentStart", "SubagentStop") and child is None:
        return
    if event == "SessionStart":
        register_agent(db, "codex", payload)
        return
    raw_id = payload.get("session_id")
    if not isinstance(raw_id, str):
        return
    session_id = str(UUID(raw_id))
    if child is not None:
        if not isinstance(child, str):
            return
        try:
            child = str(UUID(child))
        except ValueError:
            return
        if child == session_id:
            return
    address = terminal_address()
    root = workspace()
    if not hq_task_attention.provider_event(db, address, "codex", session_id):
        if (event != "UserPromptSubmit" or child is not None or not hq_activity.turn_key(payload.get("turn_id"))
                or not hq_codex_turns.returning_from_archived_fork(
                    db, address, session_id, hq_conversations.config_dir("codex"))):
            return
    hook_owner = ("codex", session_id)
    turn_id = payload.get("turn_id")
    turn = hq_activity.turn_key(turn_id)
    if child is not None:
        if turn is None:
            return
        turn = hq_activity.turn_key(f"{child}:{turn}")
        if event in ("SubagentStart", "UserPromptSubmit"):
            hq_codex_turns.delegate(db, session_id, child, turn)
            return
    if event == "UserPromptSubmit":
        if not hq_codex_turns.begin(db, session_id, turn):
            return
        known = db.execute("""
            SELECT 1 FROM agent_sessions WHERE provider = 'codex' AND agent_id = ?
                AND session = ? AND block = ? AND archived_at IS NULL
        """, (session_id, *address)).fetchone()
        if known is None:
            register_agent(db, "codex", dict(payload, hook_event_name="SessionStart"))
        hq_titles.follow(db, "codex", session_id,
                         suggested=hq_titles.codex_name(hq_conversations.config_dir("codex"), session_id))
        if begin_agent_turn(db, "codex", session_id, address, turn_id, prompt=payload.get("prompt")):
            hq_codex_turns.prune_delegation(db, session_id, turn)
            resolve_prompts(db, address, f"codex-async:{session_id}:")
            hq_codex_permissions.clear(db, root, address, session_id)
            hq_activity.link_review_request(db, root, "codex", session_id, address, payload.get("prompt"))
        return
    if not turn:
        return
    scope = f"{session_id}:{turn}:"
    prefix = "codex:" + scope
    if event in ("Stop", "Interrupt", "SubagentStop"):
        hq_codex_turns.retire(db, session_id, turn)
        resolve_prompts(db, address, prefix)
        hq_codex_permissions.clear(db, root, address, session_id, turn)
        if event != "Stop":
            resolve_prompts(db, address, "codex-async:" + scope)
        if event == "SubagentStop":
            hq_codex_turns.returned(db, session_id, child, turn)
        else:
            # Codex's thread name, from /rename or its own titling (its index doesn't say which),
            # names a session nobody has named.
            hq_titles.follow(db, "codex", session_id,
                             suggested=hq_titles.codex_name(hq_conversations.config_dir("codex"), session_id))
            finish_agent_turn(db, "codex", session_id, address, interrupted=event == "Interrupt",
                              turn=turn_id, reply=payload.get("last_assistant_message"))
        return
    if event in ("PreToolUse", "PermissionRequest") and hq_codex_turns.retired(db, session_id, turn):
        return
    tool = payload.get("tool_name")
    data = payload.get("tool_input")
    if not isinstance(tool, str):
        return
    if event == "PostToolUse":
        hq_created_pulls.link(db, "codex", session_id, address, payload)
        hq_task_pages.from_tool(db, "codex", session_id, address, payload)
    if event == "PermissionRequest":
        hq_codex_permissions.request(db, root, address, session_id, turn, payload, lambda body, key:
                                     question(db, body, key, kind="approval", notify=True, hook_owner=hook_owner))
        return
    if event == "PostToolUse" and tool != "request_user_input":
        hq_codex_permissions.complete(db, root, address, session_id, turn, payload)
        return
    call = payload.get("tool_use_id")
    if tool not in ("request_user_input", "request_user_input_async") or not isinstance(call, str) or not call:
        return
    is_async = tool == "request_user_input_async"
    question_prefix = "codex-async:" + scope if is_async else prefix + "question:"
    key = question_prefix + hashlib.sha256(call.encode()).hexdigest()
    if event == "PreToolUse":
        body, details = provider_question(data, "title" if is_async else "question")
        if body:
            question(db, body, key, details=details, notify=True, hook_owner=hook_owner)
    elif event == "PostToolUse" and not is_async:
        db.execute("""
            UPDATE questions SET resolved = ?
            WHERE id IN (SELECT id FROM hook_questions
                WHERE session = ? AND block = ? AND event_key = ? AND resolved IS NULL)
        """, (int(time.time()), *address, key))


def resolve_prompts(db, address, prefix):
    db.execute("""
        UPDATE questions SET resolved = ?
        WHERE id IN (SELECT id FROM hook_questions WHERE session = ? AND block = ?
            AND substr(event_key, 1, ?) = ? AND resolved IS NULL)
    """, (int(time.time()), *address, len(prefix), prefix))


def register_agent(db, provider, payload, background_viewer=False):
    if payload.get("hook_event_name") != "SessionStart" or payload.get("source") == "compact":
        return
    if not os.environ.get("REX_BLOCK"):
        return
    raw_id = payload.get("session_id")
    if not isinstance(raw_id, str):
        raise ValueError("The agent hook omitted its session ID.")
    agent_id = str(UUID(raw_id))
    session, block = terminal_address()
    cwd = payload.get("cwd") or os.getcwd()
    if not isinstance(cwd, str) or not Path(cwd).is_absolute():
        raise ValueError("The agent's working directory must be an absolute path.")
    checkout = read_checkout(cwd)
    title = payload.get("session_title") or os.environ.get("COLLIE_HQ_TITLE")
    if not isinstance(title, str) or not title.strip():
        name = "Claude" if provider == "claude" else "Codex"
        title = f"{name} · {Path(cwd).name}" if Path(cwd).name else name
    stamp = os.environ.get("COLLIE_HQ_LAUNCH")
    stamp = stamp if isinstance(stamp, str) and re.fullmatch(r"[0-9a-f]{16}", stamp) else None
    review_pr = None
    if review := os.environ.get("COLLIE_HQ_REVIEW"):
        repo, number = hq_review.coordinate(review)
        review_pr = f"{repo}#{number}"
    hq_task_attention.lock(db)
    address = (session, block)
    can_adopt = db.execute("SELECT 1 FROM agent_sessions WHERE (session, block) = (?, ?)", address).fetchone() is None
    former = db.execute("""
        SELECT id, session, block, archived_at FROM agent_sessions WHERE provider = ? AND agent_id = ?
    """, (provider, agent_id)).fetchone()
    if former:
        hq_cleanup.require_idle(db, former["id"])
    outgoing = db.execute("""
        SELECT id FROM agent_sessions WHERE (session, block) = (?, ?) AND archived_at IS NULL
            AND (provider != ? OR agent_id != ?)
    """, (*address, provider, agent_id)).fetchall()
    for old_agent in outgoing:
        hq_cleanup.require_idle(db, old_agent["id"])
        record_agent_archive(workspace(), db, old_agent["id"], address)
    if former and former["archived_at"] is None:
        old_address = (former["session"], former["block"])
        if old_address != address:
            retire_terminal_approvals(db, workspace(), old_address, former["id"])
    agent = db.execute("""
        INSERT INTO agent_sessions (
            id, provider, agent_id, session, block, cwd, title, main_checkout, checkout_root, checkout_identity,
            worktree_stamp, review_pr, background_viewer, launch_stamp
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(provider, agent_id) DO UPDATE SET
            window_position = CASE WHEN (agent_sessions.session, agent_sessions.block)
                = (excluded.session, excluded.block) THEN agent_sessions.window_position END,
            session = excluded.session, block = excluded.block, cwd = excluded.cwd,
            main_checkout = CASE WHEN agent_sessions.cwd = excluded.cwd
                THEN coalesce(excluded.main_checkout, agent_sessions.main_checkout)
                ELSE excluded.main_checkout END,
            checkout_root = CASE WHEN agent_sessions.cwd = excluded.cwd
                THEN coalesce(excluded.checkout_root, agent_sessions.checkout_root)
                ELSE excluded.checkout_root END,
            checkout_identity = CASE WHEN agent_sessions.cwd = excluded.cwd
                THEN coalesce(excluded.checkout_identity, agent_sessions.checkout_identity)
                ELSE excluded.checkout_identity END,
            worktree_stamp = CASE WHEN excluded.checkout_root IS NULL AND agent_sessions.cwd = excluded.cwd
                THEN agent_sessions.worktree_stamp ELSE excluded.worktree_stamp END,
            title = CASE WHEN agent_sessions.title_user_set OR agent_sessions.title_auto
                THEN agent_sessions.title ELSE excluded.title END,
            review_pr = coalesce(excluded.review_pr, agent_sessions.review_pr),
            background_viewer = excluded.background_viewer, launch_stamp = excluded.launch_stamp,
            archived_at = NULL, resume_ticket = NULL, ticket_at = NULL
        RETURNING id
    """, (uuid4().hex, provider, agent_id, session, block, cwd, title.strip()[:128], checkout.main, checkout.root,
          checkout.identity, checkout.worktree_stamp, review_pr, background_viewer, stamp)
    ).fetchone()["id"]
    hq_cleanup.remember_assignment(db, agent, checkout)
    hq_task_attention.relocate(db, address, agent)
    db.execute("DELETE FROM agent_archive_hidden WHERE agent = ?", (agent,))
    if can_adopt and former is None:
        hq_task_attention.adopt(db, address, agent)
    hq_task_attention.register_pending_questions(db, address, agent, provider, agent_id)

    hq_activity.reset(db, provider, agent_id, keep_done=payload.get("source") == "resume")
    if review_pr is not None:
        db.execute("""
            INSERT OR IGNORE INTO review_links (pr, agent)
            SELECT ?, id FROM agent_sessions WHERE provider = ? AND agent_id = ?
        """, (review_pr, provider, agent_id))
        db.execute("""
            UPDATE review_tasks SET agent = (SELECT id FROM agent_sessions WHERE provider = ? AND agent_id = ?)
            WHERE session = ? AND block = ? AND provider = ? AND pr = ? AND agent IS NULL
        """, (provider, agent_id, session, block, provider, review_pr))
    db.execute("DELETE FROM review_launches WHERE session = ? AND block = ?", (session, block))
    # Claude can brief the last reply from its saved transcript when a session resumes.
    if provider == "claude" and payload.get("source") == "resume":
        current = db.execute("SELECT revision FROM agent_activity WHERE agent = ?", (agent,)).fetchone()
        hq_turn_briefs.request(db, provider, agent_id, address, current["revision"] if current else 0,
                               payload.get("transcript_path"))


# The agent harnesses come from mise. A standalone install (Claude's installer puts one in
# ~/.local/bin) must not take their place unnoticed, and HQ's PATH, fixed when it started,
# names the versioned install folders of that moment, so after an upgrade it would still
# find the old version. mise's shim runs the version mise selects now.
MISE_FIRST = frozenset(("claude", "codex"))


def mise_shims():
    data = os.environ.get("MISE_DATA_DIR") or Path(
        os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share") / "mise"
    return Path(data) / "shims"


def executable(name):
    prefix = Path.home()
    shim = mise_shims() / name
    candidates = (shutil.which(name), prefix / ".local/bin" / name, shim)
    if name in MISE_FIRST:
        candidates = (shim, *candidates[:2])
    for value in candidates:
        if value and Path(value).is_file() and os.access(value, os.X_OK):
            return str(value)
    raise ValueError(f"{name} is unavailable on the Rex host.")


def rex_call(method, payload, *, pass_fds=()):
    try:
        result = subprocess.run(
            [executable("rex"), "--autostart=false", "--timeout", "4s", "api", "call", method, "-"],
            input=json.dumps(payload), text=True, capture_output=True, timeout=5, check=True, pass_fds=pass_fds,
        )
        return json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise ValueError(f"Rex could not complete {method}.") from error


def rex_sessions():
    return {row["session_id"] for row in rex_call("session.list", {})["sessions"]}


def reconcile_agents(root, db):
    rows = db.execute("""
        SELECT id, session, block FROM agent_sessions WHERE archived_at IS NULL
    """).fetchall()
    pending = db.execute("SELECT session, block FROM review_launches").fetchall()
    if not rows and not pending:
        return
    live_sessions = rex_sessions()
    tracked_sessions = {row["session"] for row in rows}

    def describe(session):
        reply = rex_call("session.list_blocks", {"session_id": session})
        windows = hq_archive.window_order(rex_call, session) if session in tracked_sessions else ()
        positions = {identifier: index for index, identifier in enumerate(windows)}
        return session, {block["block_id"]: positions.get(block.get("window_id")) for block in reply["blocks"]}

    with ThreadPoolExecutor(max_workers=6) as pool:
        blocks = dict(pool.map(describe, {row["session"] for row in rows + pending} & live_sessions))
    def absent(row):
        return row["block"] not in blocks.get(row["session"], ())

    missing = [row for row in rows if absent(row)]
    pending_missing = [row for row in pending if absent(row)]
    destinations = resolve_block_sessions(sorted({row["block"] for row in missing + pending_missing}))
    recorded = [(position, row["id"], row["session"], row["block"], position)
                for row in rows if (position := blocks.get(row["session"], {}).get(row["block"])) is not None]
    with db:
        hq_task_attention.lock(db)
        db.executemany("""
            UPDATE agent_sessions SET window_position = ? WHERE (id, session, block) = (?, ?, ?)
                AND archived_at IS NULL AND window_position IS NOT ?
                AND NOT EXISTS (
                    SELECT 1 FROM task_cleanups c
                    WHERE c.agent = agent_sessions.id AND c.completed IS NULL
                )
        """, recorded)
        for row in pending_missing:
            if destination := destinations.get(row["block"]):
                db.execute("UPDATE OR IGNORE review_launches SET session = ? WHERE (session, block) = (?, ?)",
                           (destination, row["session"], row["block"]))
            else:
                db.execute("DELETE FROM review_launches WHERE (session, block) = (?, ?)",
                           (row["session"], row["block"]))
        for row in missing:
            source = (row["session"], row["block"])
            destination = destinations.get(row["block"])
            if destination is None:
                record_agent_archive(root, db, row["id"], source)
                continue
            if destination == row["session"]:
                continue
            moved = db.execute("""
                UPDATE agent_sessions SET session = ?, window_position = NULL
                WHERE (id, session, block) = (?, ?, ?) AND archived_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM task_cleanups c
                                 WHERE c.agent = agent_sessions.id AND c.completed IS NULL)
            """, (destination, row["id"], *source))
            if moved.rowcount:
                target = (destination, row["block"])
                hq_task_attention.relocate(db, target, row["id"])
                db.execute("UPDATE review_tasks SET session = ? WHERE (session, block) = (?, ?)",
                           (destination, *source))
                for permissions in (hq_claude_permissions, hq_codex_permissions):
                    try:
                        permissions.marker(root, source).replace(permissions.marker(root, target))
                    except FileNotFoundError:
                        pass


def record_agent_archive(root, db, agent, address):
    session, block = address
    # Archive actions carry a timestamp as their generation. Reserve a fresh
    # value even when a reopen and close happen in the same wall-clock second.
    archived = db.execute("""
        UPDATE agent_sessions SET archived_at = max(:now, last_archived_at + 1),
            last_archived_at = max(:now, last_archived_at + 1), resume_ticket = NULL, ticket_at = NULL
        WHERE id = :agent AND session = :session AND block = :block AND archived_at IS NULL
    """, {"now": int(time.time()), "agent": agent, "session": session, "block": block})
    if archived.rowcount:
        retire_terminal_approvals(db, root, address, agent)


def close_terminal(root, data):
    address = tuple(target_address(data))
    expected = data.get("agent", ...)
    viewer = data.get("background_viewer")
    verify_only = data.get("verify_only", False)
    if type(verify_only) is not bool or (verify_only and (expected is not None or viewer is not False)):
        raise ValueError("Only a plain terminal can be closed with Rex Undo Close.")
    if type(viewer) is not bool or (expected is not None and (
        not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{32}", expected)
    )):
        raise ValueError("Confirm the exact terminal before closing it.")
    with open_db(root) as db:
        # SessionStart and cleanup claims take the same lock. A close cannot
        # race a registered replacement or a cleanup of this terminal.
        hq_task_attention.lock(db)
        owner = hq_task_attention.owner(db, address)
        if expected != (owner["id"] if owner else None) or viewer != bool(owner and owner["background_viewer"]):
            raise ValueError("The conversation changed. Reopen the close confirmation.")
        if db.execute("""
            SELECT 1 FROM task_cleanups WHERE completed IS NULL
            AND (agent = ? OR (session, block) = (?, ?))
        """, (expected, *address)).fetchone():
            raise ValueError("Task cleanup is still running for this terminal.")
        block = hq_archive.locate_block(rex_call, *address)
        if block is None or block[1].get("creator_name") != hq_cleanup.TERMINAL:
            raise ValueError("Rex could not verify that terminal. Reopen the close confirmation.")
        if verify_only:
            return
        rex_call("block.close", {"session_id": address[0], "block_id": address[1]})
        if owner:
            db.execute("UPDATE agent_sessions SET window_position = ? WHERE id = ?", (block[0], expected))
            record_agent_archive(root, db, expected, address)


RESTART_EXIT_SECONDS = 10


def recovery_status(root, agent):
    """Check provider evidence on demand. Never transmit the ID, paths or transcript."""
    with open_db(root) as db:
        row = db.execute("SELECT provider, agent_id, cwd, background_viewer FROM agent_sessions WHERE id = ?",
                         (agent,)).fetchone()
    if not row or row["background_viewer"] or row["provider"] not in ("codex", "claude"):
        return "unknown"
    try:
        provider = row["provider"]
        conversation = hq_conversations.exact_uuid(row["agent_id"])
        match = hq_conversations.match_transcript(
            provider, hq_conversations.config_dir(provider), conversation,
            time.monotonic() + hq_conversations.SCAN_SECONDS)
        if not match:
            return "missing"
        if not Path(row["cwd"]).is_dir():
            return "folder_missing"
        return "verified"
    except (ValueError, OSError, RuntimeError):
        return "unknown"


def restart_agent(root, agent):
    """Close a live session's terminal and resume its conversation in a new one where it was, so
    the provider starts again with HQ's current hooks. The session keeps its record, and so its
    pull requests, epics, questions, notes, waits, links and pages, as an Archive resume does.
    Only a session between turns restarts: a turn, an open prompt or approval, or its background
    commands would end with the process."""
    if not isinstance(agent, str) or not re.fullmatch(r"[0-9a-f]{32}", agent):
        raise ValueError("Choose the session to restart.")
    with open_db(root) as db:
        row = db.execute("""
            SELECT a.*, coalesce(p.phase, 'idle') AS phase FROM agent_sessions a
            LEFT JOIN agent_activity p ON p.agent = a.id WHERE a.id = ?
        """, (agent,)).fetchone()
        if row is None or row["archived_at"] is not None:
            raise ValueError("This session isn't running.")
        if row["background_viewer"]:
            raise ValueError("This terminal views a Claude background job. Restart the job in Claude.")
        if row["phase"] == "working":
            raise ValueError("This session is working. Restart it when its turn ends.")
        address = (row["session"], row["block"])
        if db.execute("""
            SELECT 1 FROM questions WHERE agent = ? AND (session, block) = (?, ?) AND resolved IS NULL
            AND (kind = 'approval' OR substr(event_key, 1, ?) = ?)
        """, (agent, *address, len(row["provider"]) + 1, f"{row['provider']}:")).fetchone():
            raise ValueError("This session is asking something. Answer it before restarting.")
    process = terminal_process(*address)
    if process.get("last_exit") is not None:
        raise ValueError("This session's program has already exited.")
    # The provider may run under the terminal's login shell and HQ's launcher: wait for those and
    # the provider itself, not helpers such as MCP servers that may outlive it.
    roots = {value["pid"] for key in ("child", "foreground")
             if isinstance(value := process.get(key), dict) and type(value.get("pid")) is int}
    running = roots | {pid for pid, program in process_tree(roots).items() if program == row["provider"]}
    if (os.environ.get("REX_SESSION"), os.environ.get("REX_BLOCK")) == address:
        raise ValueError("A session can't restart itself. Restart it from Collie or another terminal.")
    close_terminal(root, {"session": address[0], "block": address[1], "agent": agent,
                          "background_viewer": False})
    deadline = time.monotonic() + RESTART_EXIT_SECONDS
    while running and time.monotonic() < deadline:
        running = {pid for pid in running if process_alive(pid)}
        if running:
            time.sleep(.1)
    if running:
        raise ValueError("The session is still closing. Resume it from Archive once it exits.")
    with open_db(root) as db:
        return resume_agent(root, db, agent)


def process_tree(roots):
    """Each process under `roots`, with the name its command line starts with."""
    try:
        listing = subprocess.run(["ps", "-axo", "pid=,ppid=,args="], capture_output=True, text=True,
                                 timeout=5, check=True).stdout
    except (OSError, subprocess.SubprocessError):
        return {}
    children, programs = {}, {}
    for line in listing.splitlines():
        fields = line.split(None, 2)
        if len(fields) == 3 and fields[0].isdigit() and fields[1].isdigit():
            pid = int(fields[0])
            children.setdefault(int(fields[1]), []).append(pid)
            programs[pid] = Path(fields[2].split(None, 1)[0]).name
    found, pending = {}, list(roots)
    while pending:
        pid = pending.pop()
        if pid not in found:
            found[pid] = programs.get(pid, "")
            pending.extend(children.get(pid, ()))
    return found


def process_alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def retire_terminal_approvals(db, root, address, agent):
    db.execute("""
        UPDATE questions SET resolved = ? WHERE agent = ? AND session = ? AND block = ?
        AND kind = 'approval' AND resolved IS NULL
    """, (int(time.time()), agent, *address))
    hq_claude_permissions.marker(root, address).unlink(missing_ok=True)
    hq_codex_permissions.marker(root, address).unlink(missing_ok=True)


def read_checkout(cwd):
    try:
        return hq_git.checkout_location(cwd, executable("git"))
    except (OSError, ValueError, subprocess.SubprocessError, RuntimeError):
        return hq_git.CheckoutLocation()


def resume_locations(db, agent):
    original = Path(agent["cwd"])
    recorded_root = agent["checkout_root"]
    recorded_main = agent["main_checkout"]
    recorded_identity = agent["checkout_identity"]
    recorded_worktree = agent["worktree_stamp"]
    if original.is_absolute() and original.is_dir():
        if not (recorded_root or recorded_main or recorded_identity or recorded_worktree):
            return str(original.resolve()), None
        checkout = read_checkout(original)
        assigned = hq_cleanup.assignment(db, recorded_worktree) if recorded_worktree else None
        if (checkout.root and (not recorded_root or checkout.root == recorded_root)
                and (not recorded_main or checkout.main == recorded_main)
                and (not recorded_identity or checkout.identity == recorded_identity)
                and (not recorded_worktree or checkout.worktree_stamp == recorded_worktree)
                and (assigned is None or (assigned["agent"], assigned["branch"]) == (agent["id"], checkout.branch))):
            return str(original.resolve()), checkout.main
    if recorded_main:
        candidate = Path(recorded_main)
        if candidate.is_absolute() and candidate.is_dir():
            checkout = read_checkout(candidate)
            if (checkout.root == checkout.main == recorded_main
                    and (not recorded_identity or checkout.identity == recorded_identity)):
                return checkout.main, checkout.main
    return str(Path.home()), None


def resume_space(db, original, cwd, main=None):
    sessions = rex_sessions()
    if original in sessions:
        return original
    home = Path.home().resolve()
    folders = list(dict.fromkeys(Path(path).resolve() for path in (cwd, main) if path))
    folders = [path for path in folders if path != home]
    if not folders:
        return None
    primary = str(folders[0])
    fallback = str(folders[-1])
    recorded = [row["session"] for row in db.execute("""
        SELECT session FROM agent_sessions WHERE cwd IN (?, ?) AND archived_at IS NULL
        ORDER BY rowid DESC
    """, (primary, fallback)) if row["session"] in sessions]
    candidates = list(dict.fromkeys([*recorded, *sorted(sessions, reverse=True)]))[:48]
    if not candidates:
        return None

    deadline = time.monotonic() + 1.5

    def matching_folder(session):
        closest = None
        try:
            for block in hq_cleanup.terminal_blocks(rex_call, session):
                if time.monotonic() >= deadline:
                    break
                try:
                    process = terminal_process(session, block["block_id"])
                    if process.get("last_exit") is not None:
                        continue
                    path = process_directory(process)
                    if path:
                        candidate = Path(path).resolve()
                        if candidate == folders[0]:
                            return 0
                        if candidate in folders:
                            closest = folders.index(candidate)
                except (OSError, ValueError, RuntimeError):
                    continue
        except (OSError, ValueError):
            pass
        return closest

    pool = ThreadPoolExecutor(max_workers=6)
    try:
        pending = [pool.submit(matching_folder, session) for session in candidates]
        complete, _ = wait(pending, timeout=max(0, deadline - time.monotonic()))
        matches = ((rank, index) for index, future in enumerate(pending)
                   if future in complete and (rank := future.result()) is not None)
        best = min(matches, default=None)
        return candidates[best[1]] if best else None
    finally:
        pool.shutdown(wait=False, cancel_futures=True)


def resume_agent(root, db, entry, archived_at=None):
    with db:
        hq_task_attention.lock(db)
        initial = db.execute("SELECT * FROM agent_sessions WHERE id = ?", (entry,)).fetchone()
        if initial is None:
            raise ValueError("Agent session is unavailable.")
        latest_archive = initial["archived_at"]
        if latest_archive is None:
            latest_archive = initial["last_archived_at"]
        if archived_at is not None and latest_archive != archived_at:
            raise ValueError("The archived conversation changed. Refresh Archive and try again.")
        hq_cleanup.require_idle(db, entry)
        if initial["archived_at"] is None:
            return {"session": initial["session"], "block": initial["block"]}
        now = int(time.time())
        if initial["ticket_at"] is not None and initial["ticket_at"] > now - 30:
            raise ValueError("This session is already starting.")
        ticket = uuid4().hex
        # Own this resume before inspecting live processes. Concurrent requests
        # must not mistake the first request's new provider process for an outsider.
        db.execute("UPDATE agent_sessions SET resume_ticket = ?, ticket_at = ? WHERE id = ?",
                   (ticket, now, entry))

    try:
        return resume_archived_agent(root, db, initial, ticket)
    except (ValueError, OSError, RuntimeError, sqlite3.Error):
        clear_resume_ticket(db, ticket)
        raise


def resume_archived_agent(root, db, initial, ticket):
    entry = initial["id"]
    provider = initial["provider"]
    executable(provider)
    config = hq_conversations.config_dir(provider)
    jobs = claude_jobs(config) if provider == "claude" else ()
    background = hq_conversations.background(jobs, initial["agent_id"])
    if initial["background_viewer"] and background is None:
        raise ValueError("Claude's active background job could not be verified. Check Claude's agent view.")
    if background is not None and not background.directory.is_dir():
        raise ValueError("Claude's background job folder is unavailable on this Rex host.")
    live = None if background else archived_live_conversation(db, initial, config, jobs)
    cwd = (terminal_directory(root, live["session"], live["block"], live_only=True) if live else None)
    checkout = read_checkout(cwd) if cwd else None

    with db:
        hq_task_attention.lock(db)
        row = db.execute("SELECT * FROM agent_sessions WHERE id = ?", (entry,)).fetchone()
        if row is None:
            raise ValueError("Agent session is unavailable.")
        hq_cleanup.require_idle(db, entry)
        if row["archived_at"] is None:
            return {"session": row["session"], "block": row["block"]}
        if row["resume_ticket"] != ticket:
            raise ValueError("The resume request changed. Check Archive and try again.")
        if live:
            address = (live["session"], live["block"])
            if hq_task_attention.owner(db, address):
                raise ValueError("This terminal already belongs to another conversation.")
            if cwd:
                save_checkout(db, entry, cwd, checkout)
            reclaim_archived_agent(db, address, entry, False)
            return live
        # Give the terminal the full claim window after the preflight checks.
        db.execute("UPDATE agent_sessions SET ticket_at = ? WHERE id = ?",
                   (int(time.time()), entry))

    arguments = ["resume-ticket", ticket, "--provider-config", str(config)]
    if background:
        arguments.extend(("--background-job", background.job))
        cwd = str(background.directory)
        main = read_checkout(cwd).main
    else:
        cwd, main = resume_locations(db, row)
    session = resume_space(db, row["session"], cwd, main)
    position = row["window_position"] if session == row["session"] else None
    return open_agent_terminal(root, session, row["title"], cwd, arguments, Path(cwd).name or None,
                               position=position)

def clear_resume_ticket(db, ticket):
    with db:
        db.execute("UPDATE agent_sessions SET resume_ticket = NULL, ticket_at = NULL WHERE resume_ticket = ?",
                   (ticket,))


def save_checkout(db, entry, cwd, checkout):
    hq_cleanup.remember_assignment(db, entry, checkout)
    db.execute("""
        UPDATE agent_sessions SET
            checkout_root = coalesce(?, CASE WHEN cwd = ? THEN checkout_root END),
            main_checkout = coalesce(?, CASE WHEN cwd = ? THEN main_checkout END),
            checkout_identity = coalesce(?, CASE WHEN cwd = ? THEN checkout_identity END),
            worktree_stamp = CASE WHEN ? IS NULL AND cwd = ? THEN worktree_stamp ELSE ? END,
            cwd = ? WHERE id = ?
    """, (checkout.root, cwd, checkout.main, cwd, checkout.identity, cwd,
          checkout.root, cwd, checkout.worktree_stamp, cwd, entry))


def reclaim_archived_agent(db, address, agent, background_viewer):
    db.execute("""
        UPDATE agent_sessions SET session = ?, block = ?, archived_at = NULL,
            resume_ticket = NULL, ticket_at = NULL, window_position = NULL, background_viewer = ? WHERE id = ?
    """, (*address, background_viewer, agent))
    hq_task_attention.relocate(db, address, agent)
    db.execute("DELETE FROM agent_archive_hidden WHERE agent = ?", (agent,))


def tracked_conversation(db, conversation):
    matches = db.execute("SELECT * FROM agent_sessions WHERE agent_id = ?", (conversation,)).fetchall()
    active = [row for row in matches if row["archived_at"] is None]
    if len(active) == 1:
        return active[0]
    if len(matches) > 1:
        raise ValueError("This conversation ID matches more than one provider. Use its exact Archive entry.")
    return matches[0] if matches else None


def open_tracked_conversation(root, db, registered):
    if registered["archived_at"] is None:
        session = registered["session"]
        exists = session in rex_sessions() and any(
            block["block_id"] == registered["block"]
            for block in rex_call("session.list_blocks", {"session_id": session})["blocks"]
        )
        if not exists:
            with db:
                record_agent_archive(root, db, registered["id"], (session, registered["block"]))
    return resume_agent(root, db, registered["id"])


def verified_process_address(process):
    try:
        session, block = address_from_block(process.session, process.block)
        details = rex_call("com.superlogical.terminal.process", {"session_id": session,
                                                               "block_id": block, "args": {}})
        pids = {(details.get(name) or {}).get("pid") for name in ("foreground", "child")}
        if details.get("last_exit") is None and (
            process.pid in pids or hq_conversations.foreground_descendant(process.pid, pids)
        ):
            return {"session": session, "block": block}
    except ValueError:
        pass
    return None


class PreviousTerminalExiting(ValueError):
    pass


def verified_live_conversation(transcript, jobs=(), known_others=(), *, previous=None, deadline=None):
    matches, unclear = hq_conversations.live(transcript, jobs, deadline=deadline)
    provider = transcript.provider.capitalize()
    if len(matches) > 1:
        raise ValueError(f"More than one {provider} process has this conversation open.")

    def same_terminal(process, address):
        return (address is not None and process.block == address[1]
                and process.session in (None, address[0]))

    if matches:
        process = matches[0]
        if address := verified_process_address(process):
            return address
        error_type = PreviousTerminalExiting if same_terminal(process, previous) else ValueError
        raise error_type(f"This {provider} conversation is running outside the verified Rex terminal (PID {process.pid}).")
    exiting = False
    unknown = f"A running {provider} process could not be identified. Open its existing terminal before resuming."
    for process in unclear:
        if any(same_terminal(process, address) for address in known_others):
            verified = verified_process_address(process)
            if verified and (verified["session"], verified["block"]) in known_others:
                continue
        if same_terminal(process, previous):
            exiting = True
            continue
        raise ValueError(unknown)
    if exiting:
        raise PreviousTerminalExiting(unknown)
    return None


def archived_live_conversation(db, agent, config, jobs):
    # The process verifier uses Linux procfs. Keep Archive available on
    # non-Linux Rex hosts with the existing registry-based routing.
    if sys.platform != "linux":
        return None
    transcript = hq_conversations.archived_transcript(agent["provider"], config, agent["agent_id"], agent["cwd"])
    known_others = {tuple(row) for row in db.execute("""
        SELECT session, block FROM agent_sessions
        WHERE provider = ? AND id != ? AND archived_at IS NULL
    """, (agent["provider"], agent["id"]))}
    if time.time() - agent["archived_at"] > 15:
        return verified_live_conversation(transcript, jobs, known_others)
    previous = (agent["session"], agent["block"])
    deadline = time.monotonic() + 3
    while True:
        try:
            return verified_live_conversation(transcript, jobs, known_others, previous=previous, deadline=deadline)
        except PreviousTerminalExiting:
            if time.monotonic() + .1 >= deadline:
                raise
            time.sleep(.1)


def read_claude_jobs(config):
    try:
        program = executable("claude")
    except ValueError:
        return None
    return hq_conversations.background_jobs(program, config)


def claude_jobs(config):
    return read_claude_jobs(config) or ()


def recheck_background(provider, config, conversation, expected_job):
    jobs = claude_jobs(config) if provider == "claude" else ()
    background = hq_conversations.background(jobs, conversation)
    if (background.job if background else None) != expected_job:
        raise ValueError("Claude's background job changed before the terminal opened. Try again.")
    if background and background.directory.resolve(strict=True) != Path.cwd():
        raise ValueError("Claude's background job changed folders before the viewer opened.")
    return background, jobs


def conversation_title(value, provider, directory):
    if not isinstance(value, str) or len(value) > 128 or any(ord(ch) < 32 or 127 <= ord(ch) <= 159 for ch in value):
        raise ValueError("Use a conversation label of up to 128 characters.")
    return value.strip() or f"{provider.capitalize()} · {directory.name}"[:128]


def conversation_destination(root, db, anchor, directory):
    if anchor is not None:
        session, block = target_address(anchor)
        try:
            if terminal_directory(root, session, block, live_only=True) == str(directory):
                return session
        except ValueError:
            pass  # The initiating terminal can close before HQ answers.
    sessions = rex_sessions()
    return next((row["session"] for row in db.execute("""
        SELECT session FROM agent_sessions WHERE cwd = ? AND archived_at IS NULL ORDER BY rowid DESC
    """, (str(directory),)) if row["session"] in sessions), None)


def open_conversation(root, db, data):
    conversation = hq_conversations.exact_uuid(data.get("conversation"))
    if registered := tracked_conversation(db, conversation):
        return open_tracked_conversation(root, db, registered)
    transcript = hq_conversations.find(conversation)
    claude_config = hq_conversations.config_dir("claude")
    jobs = claude_jobs(claude_config)
    background = hq_conversations.background(jobs, conversation)
    if background is not None:
        if transcript is not None:
            if transcript.provider != "claude":
                raise ValueError("Both providers have this conversation ID. Open it from the provider directly.")
            if transcript.directory.resolve() != background.directory.resolve():
                raise ValueError("Claude's background job and transcript disagree on the original folder.")
        provider, config, directory = "claude", claude_config, background.directory
    elif transcript is not None:
        if live := verified_live_conversation(transcript, jobs):
            return live
        provider, config, directory = transcript.provider, transcript.config, transcript.directory
    else:
        raise ValueError("No matching Claude or Codex transcript or active Claude background job was found on this Rex host.")
    if not directory.is_dir():
        raise ValueError("This conversation's original folder no longer exists on the Rex host.")
    executable(provider)
    title = conversation_title(data.get("label", ""), provider, directory)
    destination = conversation_destination(root, db, data.get("anchor"), directory)
    now = int(time.time())
    ticket = uuid4().hex
    with db:
        hq_task_attention.lock(db)
        registered = tracked_conversation(db, conversation)
        if registered is None:
            db.execute("DELETE FROM conversation_opens WHERE opened <= ?", (now - 30,))
            inserted = db.execute("""
                INSERT OR IGNORE INTO conversation_opens
                    (conversation, ticket, provider, config, cwd, title, opened, background_job)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            """, (conversation, ticket, provider, str(config), str(directory), title, now,
                  background.job if background else None))
            if not inserted.rowcount:
                raise ValueError("This conversation is already starting.")
    if registered is not None:
        return open_tracked_conversation(root, db, registered)
    try:
        return open_agent_terminal(root, destination, title, str(directory),
                                   ["conversation-ticket", ticket], directory.name or None)
    except (ValueError, OSError):
        with db:
            db.execute("DELETE FROM conversation_opens WHERE ticket = ?", (ticket,))
        raise


def rename_agent(db, entry, value):
    name = value.strip() if isinstance(value, str) else ""
    if not 1 <= len(name) <= 128 or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in name):
        raise ValueError("Enter a name of 1 to 128 characters.")
    if not db.execute("UPDATE agent_sessions SET title = ?, title_user_set = 1 WHERE id = ?",
                      (name, entry)).rowcount:
        raise ValueError("Agent session is unavailable.")


def set_archive_visibility(db, entry, hidden, archived_at):
    if type(hidden) is not bool or type(archived_at) is not int:
        raise ValueError("Choose an archived conversation and its visibility.")
    hq_task_attention.lock(db)
    hq_cleanup.require_idle(db, entry)
    row = db.execute("SELECT archived_at, ticket_at FROM agent_sessions WHERE id = ?", (entry,)).fetchone()
    if row is None or hq_archive.archived_at(row["archived_at"]) != archived_at:
        raise ValueError("This conversation changed. Refresh Archive and try again.")
    if row["ticket_at"] is not None and row["ticket_at"] > int(time.time()) - 30:
        raise ValueError("This conversation is starting.")
    if hidden:
        db.execute("INSERT OR IGNORE INTO agent_archive_hidden (agent) VALUES (?)", (entry,))
    else:
        db.execute("DELETE FROM agent_archive_hidden WHERE agent = ?", (entry,))


# Shells that run `-l -c 'exec "$@"' name args…` as a login shell, reading the user's profile.
LOGIN_SHELLS = ("zsh", "bash", "sh", "ksh", "dash")


def login_command(program):
    """`program`, started from the user's login shell. Rex runs a bare command with its own
    minimal PATH, and the user's PATH, such as Homebrew, ~/.local/bin and mise's shims, comes
    from their login profile. Without it the provider, and every command its terminal runs,
    can't find those tools."""
    try:
        shell = pwd.getpwuid(os.getuid()).pw_shell
    except KeyError:
        return program
    if not shell or Path(shell).name not in LOGIN_SHELLS or not os.access(shell, os.X_OK):
        return program
    return [shell, "-l", "-c", 'exec "$@"', Path(shell).name, *program]


def open_agent_terminal(root, session, title, cwd, arguments, workspace_label=None, *, position=None, split=None):
    program = [sys.executable or executable("python3"), str(Path(__file__).resolve()), *arguments,
               "--state", str(root.resolve())]
    if split is not None:
        return open_split_terminal(split, title, cwd, program)
    return open_terminal(session, title, cwd, program, workspace_label, position=position)


def terminal_layout(title, cwd, program):
    return {"block": {
        "flavor": "com.superlogical.terminal.shell",
        "label": title,
        "options": {"shell": "none", "cwd": cwd, "command": login_command(program)},
    }}


def open_terminal(session, title, cwd, program, workspace_label=None, *, position=None):
    window = {"window_label": title, "layout": terminal_layout(title, cwd, program)}
    if session is not None:
        new = rex_call("session.new_window", {"session_id": session, **window})
        hq_archive.restore_window(rex_call, session, new.get("window_id"), position)
    else:
        result = rex_call("session.create", {"label": workspace_label or title, "initial_windows": [window]})
        session, new = result["session_id"], result["initial_windows"][0]
    return {"session": session, "block": new["block_ids"][0]}


def open_split_terminal(anchor, title, cwd, program):
    session, block = anchor
    split = rex_call("session.new_split", {"session_id": session, "anchor_id": block,
                     "direction": "horizontal", "side": "after", "focus": False,
                     "layout": terminal_layout(title, cwd, program)})
    return {"session": session, "block": split["block_ids"][0]}


def terminal_process(session, block):
    return rex_call("com.superlogical.terminal.process", {"session_id": session, "block_id": block, "args": {}})


def process_directory(process):
    for key in ("foreground", "child"):
        value = (process.get(key) or {}).get("cwd")
        if isinstance(value, str) and Path(value).is_absolute() and Path(value).is_dir():
            return value
    return None


def terminal_directory(root, session, block, live_only=False):
    process = terminal_process(session, block)
    exited = process.get("last_exit") is not None
    if live_only and exited:
        return None
    if cwd := process_directory(process):
        return cwd
    if not exited:
        with open_db(root) as db:
            agent = db.execute("""
                SELECT cwd FROM agent_sessions WHERE session = ? AND block = ? AND archived_at IS NULL
                ORDER BY rowid DESC LIMIT 1
            """, (session, block)).fetchone()
            if agent and Path(agent["cwd"]).is_absolute() and Path(agent["cwd"]).is_dir():
                return agent["cwd"]
    return None


def open_lazygit(root, data):
    anchor = target_address(data)
    directory = terminal_directory(root, *anchor, live_only=True)
    if directory is None:
        raise ValueError("Choose a running terminal on the Rex host.")
    git = hq_git.git_command(executable("git"))
    try:
        checkout = hq_git.checkout(git, directory)
    except ValueError as error:
        raise ValueError("This terminal is not in a Git checkout.") from error
    if checkout is None:
        raise ValueError("This terminal is not in a Git checkout.")
    return open_split_terminal(anchor, "lazygit", str(checkout[0]), [executable("lazygit")])


def cleanup_pulls(db, owner):
    return tuple(row["pr"] for row in db.execute("""
        SELECT l.pr FROM review_links l JOIN agent_sessions a ON a.id = l.agent
        WHERE l.agent = ? ORDER BY l.pr IS a.review_pr DESC, l.pr LIMIT 4
    """, (owner,)))


def exact_archived_cleanup_task(db, address, owner, archived_at):
    if (type(archived_at) is not int or archived_at < 0
            or not isinstance(owner, str) or not re.fullmatch(r"[0-9a-f]{32}", owner)):
        raise ValueError("Choose an exact archived conversation.")
    row = db.execute("""
        SELECT * FROM agent_sessions WHERE (id, session, block, archived_at) = (?, ?, ?, ?)
    """, (owner, *address, archived_at)).fetchone()
    if (row is None or row["background_viewer"]
            or row["ticket_at"] is not None and row["ticket_at"] > int(time.time()) - 30):
        raise ValueError("The archived conversation changed. Refresh Archive and try again.")
    return row


def task_cleanup_preview(root, review, data):
    address = tuple(target_address(data))
    expected = data.get("agent", ...)
    if (archived_at := data.get("archived_at")) is not None:
        with open_db(root) as db:
            db.execute("BEGIN")
            owner = exact_archived_cleanup_task(db, address, expected, archived_at)
            hq_cleanup.require_idle(db, expected)
            pulls = cleanup_pulls(db, expected)
            assigned = hq_cleanup.assignment(db, owner["worktree_stamp"])
        return hq_cleanup.archived_preview(address, owner, assigned, pulls, review, rex_call, executable)
    with open_db(root) as db:
        db.execute("BEGIN")
        owners = {
            (row["session"], row["block"]): dict(row) for row in db.execute("""
                SELECT id, session, block, provider, title, background_viewer
                FROM agent_sessions WHERE archived_at IS NULL ORDER BY rowid
            """)
        }
        owner = owners.get(address)
        if owner:
            owner["pulls"] = cleanup_pulls(db, owner["id"])
        waits = {row["block"]: dict(row) for row in db.execute("""
            SELECT id, block, note FROM active_waits WHERE session = ?
        """, (address[0],))}
    if expected != (owner["id"] if owner else None):
        raise ValueError("The selected conversation changed. Reopen the cleanup preview.")
    if owner and owner["background_viewer"]:
        raise ValueError("Use Close viewer for a Claude job that runs in the background.")
    return hq_cleanup.preview(address, owner, owners, waits, review, rex_call, executable)


def check_cleanup_owners(db, plan):
    if plan.archived_at is not None:
        exact_archived_cleanup_task(db, plan.address, plan.owner, plan.archived_at)
        assigned = hq_cleanup.assignment(db, plan.worktree_stamp)
        if (assigned is None or assigned["agent"] != plan.owner
                or not any(checkout.branch == assigned["branch"] for checkout in plan.checkouts.values())):
            raise ValueError("The worktree assignment changed. Check the current plan.")
        return
    session, primary = plan.address
    for block in plan.body["panes"]:
        expected = plan.owner if block == primary else None
        if hq_task_attention.owner_id(db, (session, block)) != expected:
            raise ValueError("A terminal's conversation changed. Refresh the cleanup preview.")


def clear_cleanup_wait(root, plan, identifier):
    session = plan.address[0]
    with open_db(root) as db:
        hq_task_attention.lock(db)
        check_cleanup_owners(db, plan)
        wait = db.execute("SELECT block FROM active_waits WHERE id = ? AND session = ?",
                          (identifier, session)).fetchone()
        if wait is None:
            return "The waiting note was already cleared."
        if wait["block"] not in plan.body["panes"]:
            raise ValueError("The waiting note moved to another terminal.")
        db.execute("DELETE FROM waits WHERE id = ? AND session = ? AND block = ?",
                   (identifier, session, wait["block"]))
    return None


def stop_cleanup_terminals(root, plan, pass_fds):
    session, primary = plan.address
    failures = []
    if plan.owner:
        block = hq_archive.locate_block(rex_call, session, primary)
        if block is not None:
            # Save the last live ordering before the close RPC can outlive HQ.
            with open_db(root) as db:
                hq_task_attention.lock(db)
                check_cleanup_owners(db, plan)
                db.execute("UPDATE agent_sessions SET window_position = ? WHERE id = ?",
                           (block[0], plan.owner))
    with open_db(root) as db:
        hq_task_attention.lock(db)
        check_cleanup_owners(db, plan)
        if plan.owner and plan.checkouts:
            agent = db.execute("SELECT cwd, main_checkout FROM agent_sessions WHERE id = ?",
                               (plan.owner,)).fetchone()
            if agent and Path(agent["cwd"]).is_absolute():
                cwd = Path(agent["cwd"]).resolve()
                checkout = next((item for item in plan.checkouts.values()
                                 if item.main and cwd.is_relative_to(item.root)), None)
                if checkout and (not agent["main_checkout"] or agent["main_checkout"] == str(checkout.main)):
                    device, inode = checkout.identity[2]
                    db.execute("""
                        UPDATE agent_sessions SET
                            main_checkout = coalesce(main_checkout, ?),
                            checkout_root = coalesce(nullif(checkout_root, ''), ?),
                            checkout_identity = coalesce(checkout_identity, ?),
                            worktree_stamp = coalesce(worktree_stamp, ?)
                        WHERE id = ?
                    """, (str(checkout.main), str(checkout.root), f"{device}:{inode}",
                          hq_git.worktree_stamp(checkout.root, checkout.git_dir), plan.owner))
        # Close supporting panes first so finishing the primary conversation is the last Rex action.
        hq_cleanup.stop_detached(plan.pids, plan.detached)
        for block in [*(block for block in plan.body["panes"] if block != primary), primary]:
            try:
                rex_call("block.close", {"session_id": session, "block_id": block}, pass_fds=pass_fds)
            except ValueError:
                failures.append(block)
    if failures:
        count = len(failures)
        raise ValueError(f"Rex could not confirm closing {count} {'terminal' if count == 1 else 'terminals'}.")
    hq_cleanup.wait_for_exit(plan.pids | {process.pid: process.start for process in plan.detached})


def cleanup_terminal_present(session, block):
    return session in rex_sessions() and any(
        entry["block_id"] == block for entry in hq_cleanup.terminal_blocks(rex_call, session)
    )


def save_cleanup_archive(root, db, owner, address, record):
    row = db.execute("SELECT id, session, block FROM agent_sessions WHERE id = ?", (owner,)).fetchone()
    if row is None or (row["session"], row["block"]) != address:
        raise ValueError("The conversation moved before HQ could archive it.")
    record_agent_archive(root, db, owner, address)
    hq_cleanup.update_record(record, "archive", "done")
    hq_cleanup.save_history(db, owner, record)


def recover_task_cleanups(root, db):
    if db.execute("SELECT 1 FROM task_cleanups WHERE completed IS NULL LIMIT 1").fetchone() is None:
        return
    with hq_cleanup.lease(root) as lease:
        if lease is None:
            return
        runs = db.execute("SELECT * FROM task_cleanups WHERE completed IS NULL").fetchall()
        for run in runs:
            record = json.loads(run["record"])
            record.setdefault("history_id", run["id"])
            address = (run["session"], run["block"])
            previously_archived = record.get("archived_at")
            gone = previously_archived is None and run["agent"] and not cleanup_terminal_present(*address)
            hq_cleanup.interrupted(record)
            with db:
                hq_task_attention.lock(db)
                if previously_archived is not None:
                    try:
                        exact_archived_cleanup_task(db, address, run["agent"], previously_archived)
                    except ValueError:
                        pass  # The journal still retains the result for the requesting client.
                    else:
                        hq_cleanup.save_history(db, run["agent"], record)
                elif gone:
                    try:
                        save_cleanup_archive(root, db, run["agent"], address, record)
                    except ValueError as error:
                        hq_cleanup.update_record(record, "archive", "failed", str(error))
                hq_cleanup.store_record(db, run["id"], record, complete=True)


def execute_task_cleanup(root, review, key, plan, selected, report):
    record = hq_cleanup.run_record(plan, selected, key)
    with hq_cleanup.lease(root) as lease:
        if lease is None:
            raise ValueError("Another task cleanup is already running.")
        if plan.archived_at is not None and cleanup_terminal_present(*plan.address):
            raise ValueError("The original Rex terminal is still open.")
        with open_db(root) as db:
            hq_task_attention.lock(db)
            check_cleanup_owners(db, plan)
            if plan.owner:
                hq_cleanup.require_idle(db, plan.owner)
            hq_cleanup.begin(db, key, plan, record)

        def update(identifier, status, detail=None, holding_folder=None):
            hq_cleanup.update_record(record, identifier, status, detail, holding_folder)
            with open_db(root) as db:
                hq_cleanup.store_record(db, key, record)
            report(identifier, status, detail, holding_folder)

        perform_cleanup_steps(root, review, plan, selected, record, update, (lease,))
        record["progress"]["finished"] = True
        with open_db(root) as db:
            if plan.archived_at is not None:
                hq_task_attention.lock(db)
                check_cleanup_owners(db, plan)
                hq_cleanup.save_history(db, plan.owner, record)
            hq_cleanup.store_record(db, key, record, complete=True)


def perform_cleanup_steps(root, review, plan, selected, record, report, pass_fds):
    stopped = plan.archived_at is not None
    for entry in plan.body["steps"]:
        identifier, kind = entry["id"], entry["kind"]
        if identifier not in selected:
            report(identifier, "skipped", " ".join(entry["reasons"]) or None)
            continue
        if kind in ("review", "worktree") and not stopped:
            report(identifier, "skipped", "Rex did not confirm that all the selected terminals stopped.")
            continue
        report(identifier, "running")
        detail = None
        try:
            if kind == "wait":
                detail = clear_cleanup_wait(root, plan, identifier.removeprefix("wait/"))
            elif kind == "stop":
                stop_cleanup_terminals(root, plan, pass_fds)
                stopped = True
            elif kind == "review":
                row = plan.reviews[identifier]
                checkout = plan.checkouts["worktree/" + hq_cleanup.checkout_key(row["checkout_root"])]
                hq_cleanup_git.require_unchanged_checkout(
                    checkout, executable("git"), "The worktree changed after the preview. HQ kept the local review.",
                    stamp=plan.worktree_stamp,
                )
                if plan.archived_at is not None:
                    hq_cleanup.require_unused_checkout((checkout.root,), entry["confirmation"], rex_call, executable)
                review.change_agent_review(row["slug"], row["revision"], "remove", pass_fds=pass_fds)
            elif kind == "worktree":
                hq_cleanup.remove_checkout(plan.checkouts[identifier], entry["confirmation"], review,
                                           rex_call, executable, pass_fds=pass_fds,
                                           parked=lambda path: report(identifier, "running", f"Holding folder: {path}",
                                                                      str(path)),
                                           stamp=plan.worktree_stamp)
            elif kind == "archive":
                if cleanup_terminal_present(*plan.address):
                    raise ValueError("Rex still lists the primary terminal.")
                with open_db(root) as db:
                    hq_task_attention.lock(db)
                    save_cleanup_archive(root, db, plan.owner, plan.address, record)
        except hq_cleanup.WorktreeHeld as error:
            report(identifier, "failed", str(error), str(error.folder))
        except (OSError, ValueError, RuntimeError, sqlite3.Error, subprocess.SubprocessError) as error:
            report(identifier, "failed", str(error))
        else:
            report(identifier, "done", detail)


def terminal_editor_command(path, line):
    for candidate in ("nvim", "vim", "vi"):
        try:
            editor = executable(candidate)
        except ValueError:
            continue
        return [editor, f"+{line}", "--", str(path)]
    return None


def notes_editor_command(options, path, line):
    template = options.get("notes_editor")
    if template is None:
        if command := terminal_editor_command(path, line):
            return command
        raise ValueError("Install a terminal editor or set notes_editor on the Rex host.")
    if (not isinstance(template, list) or not 2 <= len(template) <= 24
            or not all(isinstance(arg, str) and arg and len(arg) <= 2048 and "\x00" not in arg
                       for arg in template)
            or sum(arg.count("{file}") for arg in template[1:]) != 1
            or sum(arg.count("{line}") for arg in template[1:]) != 1):
        raise ValueError("Set notes_editor to an argument list with one {file} and one {line} placeholder.")
    program = Path(template[0])
    if program.is_absolute():
        if not program.is_file() or not os.access(program, os.X_OK):
            raise ValueError("The configured notes editor is unavailable on the Rex host.")
        editor = str(program)
    else:
        editor = executable(template[0])
    # Replace placeholders only in the template so a path containing braces stays literal.
    return [editor, *(re.sub(r"\{(?:file|line)\}", lambda match: str(path) if match[0] == "{file}" else str(line),
                             arg) for arg in template[1:])]


def open_notes_editor(server, data):
    options = hq_today.today_settings()
    root = hq_today.scoped_notes(data.get("scope"), options)
    path, line, title = hq_today.editor_file(root, data)
    resolved = path.resolve(strict=True)
    if not resolved.is_relative_to(root) or resolved != path:
        raise ValueError("The editor needs a regular file inside the configured notes directory.")
    argv = notes_editor_command(options, path, line)
    anchor = data.get("anchor")
    if anchor is None:
        return open_terminal(None, title, str(root), argv, workspace_label="notes")
    if not isinstance(anchor, dict):
        raise ValueError("Choose a notes terminal to split.")
    session, block = target_address(anchor)
    directory = terminal_directory(server.root, session, block, live_only=True)
    if directory is None or not Path(directory).resolve().is_relative_to(root):
        raise ValueError("That terminal moved out of the notes directory. Select a notes terminal and try again.")
    return open_split_terminal((session, block), title, str(root), argv)


def open_worktree_editor(root, data):
    session, block = target_address(data)
    cwd = terminal_directory(root, session, block, live_only=True)
    checkout, path = hq_git.editor_line(cwd, executable("git"), data.get("root"), data.get("file"),
                                       data.get("line"), data.get("text"))
    argv = terminal_editor_command(path, data["line"])
    if argv is None:
        raise ValueError("Install Neovim, Vim, or vi on the Rex host to open this line.")
    title = f"Edit {hq_pins.line(path.name, 90)}"
    return open_terminal(session, title, str(checkout), argv)


def live_review_terminal(db, key):
    previous = db.execute("SELECT session, block FROM review_terminals WHERE slug = ?", (key,)).fetchone()
    if previous:
        old_session, block = previous["session"], previous["block"]
        if old_session in rex_sessions() and any(
            item["block_id"] == block
            for item in (rex_call("session.list_blocks", {"session_id": old_session})["blocks"] or [])
        ):
            process = rex_call("com.superlogical.terminal.process", {
                "session_id": old_session, "block_id": block, "args": {},
            })
            if process.get("last_exit") is None:
                return dict(previous)
    return None


def review_terminal(db, key, session, title, cwd, command):
    previous = live_review_terminal(db, key)
    if previous is not None:
        return previous
    return launch_review_terminal(db, key, session, title, cwd, command)


def launch_review_terminal(db, key, session, title, cwd, command):
    target = open_terminal(session, title, cwd, command)
    try:
        with db:
            db.execute("""
                INSERT INTO review_terminals VALUES (?, ?, ?)
                ON CONFLICT(slug) DO UPDATE SET session = excluded.session, block = excluded.block
            """, (key, target["session"], target["block"]))
    except sqlite3.Error as error:
        logging.warning("Could not persist a Review terminal link (%s)",
                        getattr(error, "sqlite_errorname", type(error).__name__))
        # Roll back only the block returned by this launch request.
        try:
            rex_call("block.close", {"session_id": target["session"], "block_id": target["block"]})
        except ValueError as cleanup:
            raise ValueError("Rex opened a review terminal, but HQ could not save its link. "
                             "Find that terminal in Command before retrying.") from cleanup
        raise ValueError("HQ could not save the new review terminal. "
                         "Try again when the Rex host can write to its database.") from error
    return target


def pr_terminal_key(repo, number):
    return f"gh:{repo}/pr/{number}"


def branch_pull_source(root, agent):
    with open_db(root) as db:
        target = db.execute("""
            SELECT session, block FROM agent_sessions WHERE id = ? AND archived_at IS NULL
        """, (agent,)).fetchone()
    if target is None:
        raise ValueError("The selected terminal has no live Claude or Codex session.")
    directory = terminal_directory(root, target["session"], target["block"], live_only=True)
    return target["session"], target["block"], *branch_checkout(directory)


def branch_checkout(directory):
    git = hq_git.git_command(executable("git"))
    checkout = hq_git.checkout(git, directory)
    if checkout is None:
        raise ValueError("The selected terminal is outside a live Git checkout.")
    path, git_dir, _ = checkout

    def read(*args):
        return hq_git.read_git(git, path, list(args), 8 * 1024, 2, accepted_status=(0, 1)).removesuffix("\n")

    ref = read("symbolic-ref", "--quiet", "HEAD")
    if not ref.startswith("refs/heads/"):
        raise ValueError("Switch the checkout to a branch or paste the PR URL.")
    branch = ref.removeprefix("refs/heads/")
    remotes = hq_git.github_remotes(git, path)
    origin = remotes.get("origin") or remotes.get("upstream")
    if not origin:
        raise ValueError("This checkout needs a GitHub origin or upstream to find PRs by branch.")
    upstream = remotes.get("upstream")
    push_remote, head = hq_git.github_push_remote(git, path, branch, remotes)
    if head is None:
        raise ValueError("This branch has no identifiable GitHub push remote. Paste the PR URL.")
    default = read("symbolic-ref", "--quiet", f"refs/remotes/{push_remote}/HEAD")
    common = branch in ("main", "master", "develop", "trunk", "HEAD")
    default_branch = common or default == f"refs/remotes/{push_remote}/{branch}"
    return git_dir, branch, head, origin, upstream if upstream != origin else None, default_branch


def branch_pulls(root, agent):
    source = branch_pull_source(root, agent)
    _, _, _, branch, head, origin, upstream, default = source
    if default:
        raise ValueError("Select a feature branch or paste the PR URL.")
    matches = hq_review.github_branch_pulls(executable("gh"), branch, head, origin, upstream)
    try:
        current = branch_pull_source(root, agent)
    except (OSError, ValueError, subprocess.SubprocessError):
        current = None
    if current != source:
        raise ValueError("The terminal's checkout changed. Find by branch again.")
    return {"branch": branch, **matches}


def review_authoring_agents(server, key):
    repo, number = hq_review.coordinate(key)
    key = f"{repo}#{number}"
    pull = next((row for row in server.review.feed()["pulls"]
                 if row["key"] == key and row["lane"] == "mine"), None)
    head = pull.get("authoring_head") if pull else None
    if not head:
        raise ValueError("The PR's head repository and branch are unavailable. Refresh Review and try again.")
    with open_db(server.root) as db:
        rows = db.execute("""
            SELECT id, session, block FROM agent_sessions
            WHERE archived_at IS NULL AND background_viewer = 0 ORDER BY id
        """).fetchall()
    if not rows:
        return []
    sessions = rex_sessions()

    def matched(row):
        session, block = row["session"], row["block"]
        try:
            process = terminal_process(session, block)
        except ValueError:
            if session not in rex_sessions():
                return None
            blocks = rex_call("session.list_blocks", {"session_id": session})["blocks"]
            if all(item["block_id"] != block for item in blocks):
                return None
            raise
        if process.get("last_exit") is not None:
            return None
        try:
            _, branch, repository, *_ = branch_checkout(process_directory(process))
        except (OSError, ValueError, subprocess.SubprocessError):
            return None
        if repository == head["repository"] and branch == head["branch"]:
            return dict(row)
        return None

    pool = ThreadPoolExecutor(max_workers=6)
    try:
        tasks = [pool.submit(matched, row) for row in rows if row["session"] in sessions]
        _, pending = wait(tasks, timeout=5)
        if pending:
            raise ValueError("The Rex checkout lookup timed out. Try again shortly.")
        return [agent for task in tasks if (agent := task.result()) is not None]
    finally:
        pool.shutdown(wait=False, cancel_futures=True)


def pr_checkout(repositories, git, repo):
    started = time.monotonic()
    paths, scanning = repositories.for_lookup()
    deadline = time.monotonic() + 6
    spent = {}

    def rank(path):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            spent[path] = None
            return None
        began = time.monotonic()
        try:
            return ranked(path, remaining)
        finally:
            spent[path] = time.monotonic() - began

    def report(outcome):
        # Says where a slow lookup spent its time, for a host where it overruns.
        elapsed = time.monotonic() - started
        if elapsed >= 1 or outcome != "found":
            slowest = sorted(((seconds if seconds is not None else float("inf"), Path(path).name)
                              for path, seconds in spent.items()), reverse=True)[:5]
            logging.warning("Checkout lookup for %s: %s in %.1fs (index %.1fs, %d projects, %s): %s",
                            repo, outcome, elapsed, deadline - 6 - started, len(paths),
                            "scanning" if scanning else "indexed",
                            ", ".join(f"{name} {'skipped' if seconds == float('inf') else f'{seconds:.1f}s'}"
                                      for seconds, name in slowest))

    def ranked(path, remaining):
        directory = Path(path)
        # A removed discovered root must not fall through to its parent repository.
        if not (directory / ".git").exists():
            return None
        remotes = hq_git.github_remotes(git, directory, min(2, remaining))
        if remotes.get("origin") == repo:
            priority = 0
        elif remotes.get("upstream") == repo:
            priority = 1
        else:
            return None
        return priority, len(directory.parts), str(directory)

    # A checkout is nearly always named after its repository, so those go first: one git
    # call finds it, instead of asking every project for its remotes, which can overrun the
    # deadline on a busy host.
    name = repo.rsplit("/", 1)[-1].casefold()
    likely = [path for path in paths if Path(path).name.casefold() == name]
    found = [result for path in likely if (result := rank(path))]
    if not any(priority == 0 for priority, *_ in found):
        with ThreadPoolExecutor(max_workers=12) as pool:
            found += [result for result in pool.map(rank, [path for path in paths if path not in likely])
                      if result]
    # A checkout found before the deadline is the answer, even if others ran out of time.
    if found:
        report("found")
        return min(found)[2]
    if time.monotonic() >= deadline:
        report("timed out")
        raise ValueError("The Rex host's checkout lookup timed out. Try again shortly.")
    report("not found")
    if scanning:
        raise ValueError("The Rex host is scanning its projects. Try again shortly.")
    raise ValueError(f"{repo} isn't cloned in the Rex host's projects directory.")


def open_pull_tuicr(server, db, data):
    repo, number = hq_review.coordinate(data.get("pr"))
    key = f"{repo}#{number}"
    preferred = data.get("agent")
    linked = None
    if preferred is not None:
        if not isinstance(preferred, dict):
            raise ValueError("Select the PR's linked agent.")
        session, block = target_address(preferred)
        linked = db.execute("""
            SELECT 1 FROM agent_sessions AS agent
            JOIN review_links AS link ON link.agent = agent.id
            WHERE link.pr = ? AND session = ? AND block = ? AND agent.archived_at IS NULL
        """, (key, session, block)).fetchone()
        if linked is None:
            linked = db.execute("""
                SELECT 1 FROM review_launches WHERE pr = ? AND session = ? AND block = ?
            """, (key, session, block)).fetchone()
        if linked is None:
            raise ValueError("The selected agent is no longer linked to this pull request.")
    if linked is None and not server.review.known_pull(repo, number):
        try:
            server.review.overview(key)
        except ValueError as error:
            raise ValueError("Choose a pull request from the Review feed or open a valid GitHub PR link.") from error
    with server.review.terminal_lock:
        terminal_key = pr_terminal_key(repo, number)
        previous = live_review_terminal(db, terminal_key)
        if previous is not None:
            return previous
        git = hq_git.git_command(executable("git"))
        cwd = None
        if linked is not None:
            try:
                agent_path = terminal_directory(server.root, session, block, live_only=True)
                checkout = hq_git.checkout(git, agent_path)
                if checkout and repo in hq_git.github_remotes(git, checkout[0]).values():
                    cwd = agent_path
            except (ValueError, OSError, subprocess.SubprocessError):
                pass
        if cwd is None:
            cwd = pr_checkout(server.repos, git, repo)
        return launch_review_terminal(db, terminal_key, None, f"Review · {key}", cwd,
                                      [executable("tuicr"), "pr", key, "--no-update-check"])


def restore_pinned_tuicr(review, db, data):
    expected = data.get("expected")
    if not isinstance(expected, dict):
        raise ValueError("A saved Review terminal is required.")
    session, block = target_address(expected)
    slug, base, head = data.get("slug"), data.get("base"), data.get("head")
    with review.terminal_lock:
        entry = review.pinned_entry(slug, base, head)
        if entry["health"] != "current":
            raise ValueError("The saved Review worktree is no longer current.")
        target = live_review_terminal(db, f"{slug}:{base}...{head}")
        if target != {"session": session, "block": block}:
            raise ValueError("The saved tuicr terminal has closed or changed.")
        return {**target, "range": entry["pinned_range"]}


def open_tuicr(review, db, slug, pinned=None):
    with review.terminal_lock:
        entry = review.pinned_entry(slug, *pinned) if pinned is not None else review.saved_review(slug)
        command = [executable("tuicr"), "--no-update-check"]
        if entry["key"]:
            cwd = str(Path.home())
            title = f"Review · {entry['key']}"
            command = [command[0], "pr", entry["key"], command[1]]
            terminal_key = pr_terminal_key(*hq_review.coordinate(entry["key"]))
            if slug != terminal_key:
                previous = live_review_terminal(db, slug)
                if previous is not None:
                    return previous
        else:
            cwd, revision = hq_review.local_launch(entry, executable("git"))
            title = f"Review · {entry['branch']}"[:128]
            command.append(f"--revisions={revision}")
            terminal_key = f"{slug}:{revision}"
        target = review_terminal(db, terminal_key, None, title, cwd, command)
        return {**target, "range": entry["pinned_range"]} if pinned is not None else target


def open_branch_tuicr(review, root, data):
    session, block = target_address(data)
    base, topic = data.get("base"), data.get("topic")
    with review.terminal_lock:
        path = terminal_directory(root, session, block, live_only=True)
        cwd, revisions = hq_git.review_revisions(path, executable("git"), data.get("root"), base, topic)
        scope = json.dumps([session, cwd, base, topic, revisions], ensure_ascii=True).encode("ascii")
        terminal_key = "branch-review:" + hashlib.sha256(scope).hexdigest()
        branch = topic.removeprefix("refs/heads/").removeprefix("refs/remotes/")
        title = f"Review · {branch}"[:128]
        command = [executable("tuicr"), "--no-update-check", f"--revisions={revisions}"]
        with open_db(root) as db:
            return review_terminal(db, terminal_key, session, title, cwd, command)


MAX_PROMPT_BYTES = 8192
PROMPT_LIFETIME = 120


def stage_prompt(root, body):
    directory = root / "launch-prompts"
    directory.mkdir(mode=0o700, exist_ok=True)
    now = time.time()
    for old in directory.iterdir():
        if re.fullmatch(r"[0-9a-f]{32}(?:\.[0-9a-f]{32})?", old.name):
            try:
                if old.lstat().st_mtime <= now - PROMPT_LIFETIME:
                    old.unlink(missing_ok=True)
            except FileNotFoundError:
                pass
    ticket = uuid4().hex
    path = directory / ticket
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as stream:
        stream.write(body)
    return path


def consume_prompt(root, ticket):
    if not re.fullmatch(r"[0-9a-f]{32}", ticket):
        raise ValueError("Invalid first message ticket.")
    directory = root / "launch-prompts"
    claimed = directory / f"{ticket}.{uuid4().hex}"
    try:
        (directory / ticket).rename(claimed)
    except FileNotFoundError as error:
        raise ValueError("The first message was already used or has expired.") from error
    try:
        fd = os.open(claimed, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_mtime <= time.time() - PROMPT_LIFETIME:
                raise ValueError("The first message ticket has expired.")
            body = stream.read(MAX_PROMPT_BYTES + 1)
            if len(body) > MAX_PROMPT_BYTES:
                raise ValueError("The first message is too long.")
            return body.decode("utf-8")
    finally:
        claimed.unlink(missing_ok=True)


def review_target(db, route):
    if route["agent"] is not None:
        agent = db.execute("""
            SELECT agent.session, agent.block FROM agent_sessions AS agent
            JOIN review_links AS link ON link.agent = agent.id
            WHERE agent.id = ? AND agent.provider = ? AND link.pr = ? AND agent.archived_at IS NULL
        """, (route["agent"], route["provider"], route["pr"])).fetchone()
        return dict(agent) if agent is not None else None
    # Between creating the Rex terminal and registering its provider hook, the
    # saved address is already exact. If it has a tracked owner, require the link.
    owner = db.execute("""
        SELECT id FROM agent_sessions WHERE session = ? AND block = ? AND archived_at IS NULL
    """, (route["session"], route["block"])).fetchone()
    if owner is not None:
        return None
    return {key: route[key] for key in ("session", "block")}


def review_checkout(git, directory, repo):
    checkout = hq_git.checkout(git, str(directory))
    if not checkout or repo not in hq_git.github_remotes(git, checkout[0]).values():
        raise ValueError(f"Choose a Git checkout of {repo} on the Rex host.")
    return str(checkout[0].resolve()), checkout[1].resolve()


def reuse_review_task(root, pr, provider, depth, directory, session, prompt, checkout, git, start):
    project, git_dir = checkout
    # Distinguish different prompts without storing the user's instructions.
    identity = [pr, provider, depth or "walkthrough", str(directory.resolve()), session, prompt]
    signature = hashlib.sha256(json.dumps(identity, ensure_ascii=True).encode("ascii")).hexdigest()

    with (root / "review-launch.lock").open("a", encoding="ascii") as gate:
        deadline = time.monotonic() + 8
        while True:
            try:
                fcntl.flock(gate, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError as error:
                if time.monotonic() >= deadline:
                    raise ValueError("A review is still opening. Try again shortly.") from error
                time.sleep(0.05)
        with open_db(root) as db:
            route = db.execute("SELECT * FROM review_tasks WHERE signature = ?", (signature,)).fetchone()
            previous = review_target(db, route) if route else None
            workspace = [row["session"] for row in db.execute("""
                SELECT session, max(opened) AS latest FROM review_tasks
                WHERE checkout = ? AND repo_space = 1 GROUP BY session ORDER BY latest DESC, session
            """, (project,))] if session is None else []
        available = rex_sessions() if previous or workspace else set()
        if (previous and previous["session"] in available
                and (session is None or previous["session"] == session)):
            previous_session, block = previous["session"], previous["block"]
            blocks = rex_call("session.list_blocks", {"session_id": previous_session})["blocks"]
            if any(item["block_id"] == block for item in blocks):
                live = terminal_directory(root, previous_session, block, live_only=True)
                live_checkout = hq_git.checkout(git, live)
                if live_checkout and live_checkout[1].resolve() == git_dir:
                    with open_db(root) as db:
                        current = db.execute("SELECT * FROM review_tasks WHERE signature = ?", (signature,)).fetchone()
                        updated = review_target(db, current) if current else None
                    if updated == previous:
                        return dict(previous, reused=True)

        destination = session or next((candidate for candidate in workspace if candidate in available), None)
        target = start(destination, project)
        with open_db(root) as db:
            db.execute("""
                INSERT OR REPLACE INTO review_tasks (
                  signature, pr, provider, checkout, session, block, agent, repo_space, opened
                ) VALUES (?, ?, ?, ?, ?, ?, (
                  SELECT agent.id FROM agent_sessions AS agent
                  JOIN review_links AS link ON link.agent = agent.id
                  WHERE agent.session = ? AND agent.block = ? AND agent.provider = ?
                    AND link.pr = ? AND agent.archived_at IS NULL
                ), ?, ?)
            """, (signature, pr, provider, project, target["session"], target["block"],
                  target["session"], target["block"], provider, pr, session is None, time.time_ns()))
        return target


def launch_agent(root, data, repositories=None, *, split=False):
    provider = data.get("provider")
    if provider not in ("claude", "codex"):
        raise ValueError("Choose Claude or Codex.")
    executable(provider)
    session = data.get("session")
    anchor = data.get("split_anchor")
    if split:
        if not isinstance(anchor, dict) or any(data.get(key) is not None for key in ("session", "review", "workspace_label")):
            raise ValueError("Choose a single Rex pane as the split destination.")
        anchor = target_address(anchor)
        if terminal_process(*anchor).get("last_exit") is not None:
            raise ValueError("The original split pane is no longer running.")
    elif anchor is not None:
        raise ValueError("Use the split launch endpoint for a pane destination.")
    if session is not None:
        if not isinstance(session, str) or session not in rex_sessions():
            raise ValueError("The selected Rex session is no longer available.")
    cwd = data.get("cwd")
    if not isinstance(cwd, str) or "\x00" in cwd:
        raise ValueError("Enter a working directory on the Rex host.")
    pr = data.get("review")
    depth = data.get("review_depth")
    if depth is not None and (pr is None or depth not in REVIEW_DEPTHS):
        raise ValueError("Choose a walkthrough, quick review, detailed review, or feedback draft.")
    reuse = data.get("reuse_review", False)
    if type(reuse) is not bool or (reuse and pr is None):
        raise ValueError("Choose a pull request before reusing a review task.")
    repo, number = hq_review.coordinate(pr) if pr is not None else (None, None)
    git = hq_git.git_command(executable("git")) if repo is not None else None
    if not cwd.strip() and repo is not None and repositories is not None:
        cwd = pr_checkout(repositories, git, repo)
    directory = Path(cwd.strip() or Path.home())
    if not directory.is_absolute() or not directory.is_dir():
        raise ValueError("The working directory must be an existing absolute path on the Rex host.")
    title = data.get("title")
    if not isinstance(title, str) or len(title) > 128 or "\x00" in title:
        raise ValueError("Use a task name of up to 128 characters.")
    title = title.strip() or f"{provider.capitalize()} · {directory.name or '/'}"[:128]
    workspace_label = data.get("workspace_label")
    if workspace_label is not None and (not isinstance(workspace_label, str)
                                        or len(workspace_label) > 128 or "\x00" in workspace_label):
        raise ValueError("Use a space name of up to 128 characters.")
    prompt = data.get("prompt", "")
    if not isinstance(prompt, str) or "\x00" in prompt or len(prompt.encode("utf-8")) > MAX_PROMPT_BYTES:
        raise ValueError("The first message must be at most 8 KiB.")
    arguments = ["launch-interactive", provider, f"--title={title}"]
    checkout = None
    if repo is not None:
        pr = f"{repo}#{number}"
        checkout = review_checkout(git, directory, repo)
        arguments.extend((f"--review={pr}", f"--review-depth={depth or 'walkthrough'}"))
    def start(destination, project=None):
        label = workspace_label or (Path(project).name if project else None)
        ticket = stage_prompt(root, prompt) if prompt.strip() else None
        if ticket:
            arguments.append(f"--prompt-ticket={ticket.name}")
        try:
            return open_agent_terminal(root, destination, title, str(directory), arguments, label, split=anchor)
        except (OSError, ValueError):
            if ticket:
                ticket.unlink(missing_ok=True)
            raise

    if reuse:
        return reuse_review_task(root, pr, provider, depth, directory, session, prompt, checkout, git, start)
    return start(session)


def agent_command(provider, session_id=None):
    program = executable(provider)
    if provider == "claude":
        command = [program, "--settings", json.dumps(claude_settings())]
        return [program, "--resume", session_id, *command[1:]] if session_id else command
    command = [program, *codex_flags()]
    return [program, "resume", session_id, *command[1:]] if session_id else command


def launch_stamp(provider):
    """A digest of the hooks and flags HQ launches `provider` with, and of the login shell its
    terminal starts from. Claude and Codex read them once, at launch, so a session started
    before they changed lacks the newer ones until it restarts. The interpreter is left out: it
    follows the folder's Python, not HQ's hooks."""
    shape = [claude_settings() if provider == "claude" else codex_flags(), login_command([])]
    text = json.dumps(shape, sort_keys=True)
    if sys.executable:
        text = text.replace(sys.executable, "python")
    return hashlib.sha256(text.encode()).hexdigest()[:16]


# Claude's subcommands and the flags of a run that isn't an interactive session in this terminal.
CLAUDE_SUBCOMMANDS = frozenset("""accept-program agents attach auth auto-mode doctor gateway import install
    logs mcp plugin plugins purge respawn rm setup-token stop kill ultrareview update upgrade""".split())
CLAUDE_UNTRACKED_FLAGS = frozenset(("-p", "--print", "-v", "--version", "-h", "--help", "--bg", "--background"))


def terminal_claude(arguments, environ=None):
    """The command and environment for a `claude` typed in a Rex terminal. An interactive session
    there starts as HQ starts the sessions Collie opens: with HQ's hooks and launch stamp, so
    Collie tracks it, says when its reply is read, and doesn't call it outdated. Anything else
    runs as typed: a subcommand, a print or background run, a run that brings its own
    --settings, or a terminal outside Rex."""
    environ = dict(os.environ if environ is None else environ)
    program = executable("claude")
    flags = {argument.split("=", 1)[0] for argument in arguments if argument.startswith("-")}
    interactive = (environ.get("REX_BLOCK")
                   and not (arguments and arguments[0] in CLAUDE_SUBCOMMANDS)
                   and not flags & (CLAUDE_UNTRACKED_FLAGS | {"--settings"}))
    if not interactive:
        return program, [program, *arguments], environ
    environ.update(COLLIE_HQ_STATE=str(workspace()), COLLIE_HQ_LAUNCH=launch_stamp("claude"))
    # A title from an enclosing HQ terminal would name this session after another task.
    environ.pop("COLLIE_HQ_TITLE", None)
    return program, [*agent_command("claude"), *arguments], environ


def agent_environment(root, title, provider=None):
    env = dict(os.environ, COLLIE_HQ_STATE=str(root), COLLIE_HQ_TITLE=title)
    if provider:
        env["COLLIE_HQ_LAUNCH"] = launch_stamp(provider)
    else:
        env.pop("COLLIE_HQ_LAUNCH", None)
    return env


@contextmanager
def track_review_launch(root, key, provider, address):
    if key is None:
        yield
        return
    with open_db(root) as db:
        db.execute("INSERT INTO review_launches VALUES (?, ?, ?, ?)", (key, provider, *address))
    try:
        yield
    finally:
        with open_db(root) as db:
            db.execute("DELETE FROM review_launches WHERE session = ? AND block = ?", address)


def claim_resume(root, ticket, background_job=None, provider_config=None):
    session, block = terminal_address()
    address = (session, block)
    claimable = """SELECT * FROM agent_sessions
        WHERE resume_ticket = ? AND ticket_at > ? AND archived_at IS NOT NULL"""
    with open_db(root) as db:
        pending = db.execute(claimable, (ticket, int(time.time()) - 30)).fetchone()
        if pending is None:
            raise ValueError("This resume request has already been used or expired.")
        hq_cleanup.require_idle(db, pending["id"])
        provider, conversation = pending["provider"], pending["agent_id"]
        try:
            config = provider_config or hq_conversations.config_dir(provider)
            background, jobs = recheck_background(provider, config, conversation, background_job)
            if background:
                command = [executable("claude"), "attach", background.job]
            else:
                if archived_live_conversation(db, pending, config, jobs):
                    raise ValueError("This conversation is already running in another Rex terminal.")
                command = agent_command(provider, conversation)

            with db:
                hq_task_attention.lock(db)
                row = db.execute(claimable, (ticket, int(time.time()) - 30)).fetchone()
                if row is None:
                    raise ValueError("This resume request has already been used or expired.")
                hq_cleanup.require_idle(db, row["id"])
                if hq_task_attention.owner(db, address):
                    raise ValueError("This resume terminal already belongs to another conversation.")
                cwd = Path.cwd()
                if not background and cwd != Path(resume_locations(db, row)[0]).resolve():
                    raise ValueError("The conversation folder changed before resume. Open it again from Archive.")
                save_checkout(db, row["id"], str(cwd), read_checkout(cwd))
                reclaim_archived_agent(db, address, row["id"], bool(background))
                if not background:
                    db.execute("UPDATE agent_sessions SET launch_stamp = ? WHERE id = ?",
                               (launch_stamp(provider), row["id"]))
        except (ValueError, OSError):
            clear_resume_ticket(db, ticket)
            raise
    key, _ = hq_conversations.PROVIDER_CONFIG[provider]
    return run_resumed_agent(root, row["id"], address, row["title"], command, {key: str(config)},
                             None if background else provider)


def run_resumed_agent(root, agent, address, title, command, environment=None, provider=None):
    try:
        env = agent_environment(root, title, provider)
        if environment:
            env.update(environment)
        return subprocess.run(command, env=env, check=False).returncode
    finally:
        with open_db(root) as db:
            record_agent_archive(root, db, agent, address)


def claim_conversation(root, ticket):
    address = terminal_address()
    with open_db(root) as db:
        pending = db.execute("""
            SELECT * FROM conversation_opens WHERE ticket = ? AND opened > ?
        """, (ticket, int(time.time()) - 30)).fetchone()
        if pending is None:
            raise ValueError("This conversation request has already been used or expired.")
        provider, conversation = pending["provider"], pending["conversation"]
        config, directory = Path(pending["config"]), Path(pending["cwd"])
        try:
            if Path.cwd() != directory.resolve(strict=True):
                raise ValueError("Rex could not reopen the conversation's original folder.")
            background, jobs = recheck_background(provider, config, conversation, pending["background_job"])
            if background:
                command = [executable("claude"), "attach", background.job]
            else:
                transcript = hq_conversations.recheck(provider, config, conversation, directory)
                if verified_live_conversation(transcript, jobs):
                    raise ValueError("This conversation is already running in another Rex terminal.")
                command = agent_command(provider, conversation)
            with db:
                hq_task_attention.lock(db)
                removed = db.execute("DELETE FROM conversation_opens WHERE ticket = ? AND opened > ?",
                                     (ticket, int(time.time()) - 30))
                if not removed.rowcount or tracked_conversation(db, conversation) is not None:
                    raise ValueError("This conversation is already open or the request expired.")
                if hq_task_attention.owner(db, address):
                    raise ValueError("This terminal already owns another conversation.")
                register_agent(db, provider, {
                    "hook_event_name": "SessionStart", "source": "resume", "session_id": conversation,
                    "cwd": str(directory), "session_title": pending["title"],
                }, background_viewer=bool(background))
                agent = tracked_conversation(db, conversation)["id"]
        except (ValueError, OSError):
            with db:
                db.execute("DELETE FROM conversation_opens WHERE ticket = ?", (ticket,))
            raise
    key, _ = hq_conversations.PROVIDER_CONFIG[provider]
    return run_resumed_agent(root, agent, address, pending["title"], command, {key: str(config)},
                             None if background else provider)


def agent_attention(db, inventory, now, *, live=False, archive=False, before=None, stable=False):
    age_limit = hq_archive.cutoff(now)
    params = [now - 30]
    if archive:
        page_size = hq_archive.STABLE_PAGE_SIZE if stable else hq_archive.PAGE_SIZE
        selection = "WHERE a.archived_at IS NOT NULL"
        if before is not None:
            selection += " AND a.rowid < ?"
            params.append(before)
        selection += " ORDER BY a.rowid DESC LIMIT ?"
        params.append(page_size + 1)
    elif live:
        selection = "WHERE a.archived_at IS NULL ORDER BY a.rowid DESC"
    else:
        selection = "ORDER BY a.archived_at DESC, a.rowid DESC"
    rows = db.execute(f"""
        SELECT a.rowid AS page_key, a.id, a.provider, a.session, a.block, a.title, a.cwd, a.archived_at, a.background_viewer,
            a.checkout_root, a.agent_id AS conversation, a.launch_stamp,
            a.worktree_stamp IS NOT NULL AND a.main_checkout IS NOT NULL AND NOT a.background_viewer
                AS archive_can_cleanup,
            EXISTS (SELECT 1 FROM agent_archive_hidden h WHERE h.agent = a.id) AS archive_hidden,
            EXISTS (SELECT 1 FROM task_cleanup_history c WHERE c.agent = a.id
                AND c.archived_at = a.archived_at) AS archive_has_cleanup,
            (SELECT json_object('attempt', id, 'archived_at', archived_at)
                FROM task_cleanup_history c WHERE c.agent = a.id AND c.has_holding_folder
                ORDER BY c.rowid DESC LIMIT 1) AS cleanup_recovery,
            EXISTS (SELECT 1 FROM task_cleanups c WHERE c.agent = a.id
                AND c.completed IS NULL) AS archive_cleaning,
            coalesce(a.ticket_at > ?, 0) AS starting, coalesce(p.phase, 'idle') AS phase,
            coalesce(p.revision, 0) AS phase_revision, p.changed_at AS phase_changed_at,
            CASE WHEN EXISTS (SELECT 1 FROM review_links WHERE agent = a.id AND pr = a.review_pr)
                THEN a.review_pr
                ELSE (SELECT t.pr FROM review_tasks t
                    JOIN review_links l ON l.pr = t.pr AND l.agent = t.agent
                    WHERE t.agent = a.id ORDER BY t.opened DESC LIMIT 1)
            END AS review_pr,
            {hq_activity.STANDING} AS standing,
            {hq_codex_turns.DELEGATION} AS delegation,
            CASE WHEN a.archived_at IS NULL THEN (
                SELECT json_group_array(json_object('id', id, 'kind', kind, 'body', body, 'created', created))
                FROM (
                    SELECT id, kind, body, created FROM task_notes
                    WHERE (agent, session, block) = (a.id, a.session, a.block)
                    ORDER BY created DESC, rowid DESC LIMIT 6
                )
            ) ELSE '[]' END AS recent_notes,
            CASE WHEN a.archived_at IS NULL THEN (
                SELECT json_group_array(json_object(
                    'id', id, 'kind', kind, 'body', body, 'resolved', resolved, 'answer', answer
                ))
                FROM (
                    SELECT q.id, q.kind, q.resolved, answer.body AS answer,
                        CASE WHEN length(q.body) > 512 THEN substr(q.body, 1, 511) || '…'
                            ELSE q.body END AS body
                    FROM questions q LEFT JOIN question_answers answer ON answer.question = q.id
                    WHERE (q.agent, q.session, q.block) = (a.id, a.session, a.block) AND q.resolved IS NOT NULL
                    ORDER BY q.resolved DESC, q.rowid DESC LIMIT 6
                )
            ) ELSE '[]' END AS closed_requests
        FROM agent_sessions a LEFT JOIN agent_activity p ON p.agent = a.id
        {hq_activity.STANDING_JOINS}
        {selection}
    """, params).fetchall()
    next_page = None
    if archive and len(rows) > page_size:
        extra = rows.pop()
        if stable:
            # Cut at the first aligned rowid above the overflow row. This keeps
            # older dense pages stable across inserts and resumes, while still
            # packing sparse ranges together. More than page_size distinct
            # ids cannot fit in one range, so at least one row always remains.
            next_page = (extra["page_key"] // page_size + 1) * page_size
            rows = [row for row in rows if row["page_key"] >= next_page]
        else:
            next_page = rows[-1]["page_key"]
    running_claude = [
        row for row in rows if row["provider"] == "claude" and row["archived_at"] is None
    ]
    jobs = (
        inventory.current(viewer=any(row["background_viewer"] for row in running_claude))
        if running_claude else ()
    )
    # Only live processes can have outdated hooks. An archive may have
    # many pages and no live processes at all.
    stamps = {} if archive else {provider: launch_stamp(provider) for provider in ("claude", "codex")}
    agents = []
    for row in rows:
        archived = hq_archive.archived_at(row["archived_at"])
        entry = dict(row, archived_at=archived, archive_old=archived is not None and archived <= age_limit,
                     starting=bool(row["starting"]), archive_hidden=bool(row["archive_hidden"]),
                     archive_has_cleanup=bool(row["archive_has_cleanup"]),
                     cleanup_recovery=json.loads(row["cleanup_recovery"]) if row["cleanup_recovery"] else None,
                     archive_cleaning=bool(row["archive_cleaning"]),
                     archive_can_cleanup=bool(archived is not None and row["archive_can_cleanup"]),
                     background_viewer=bool(row["background_viewer"]), standing=json.loads(row["standing"]),
                     delegation=json.loads(row["delegation"]) if row["delegation"] else None,
                     recent_notes=json.loads(row["recent_notes"]),
                     closed_requests=json.loads(row["closed_requests"]))
        conversation = entry.pop("conversation")
        if not stable:
            entry.pop("page_key")
        # Launched before HQ's hooks last changed: a restart picks up the current ones.
        stamp = entry.pop("launch_stamp")
        entry["outdated"] = (archived is None and not entry["background_viewer"]
                             and stamp != stamps.get(entry["provider"]))
        if entry["archived_at"] is None and entry["checkout_root"] is None:
            entry["checkout_root"] = hq_git.legacy_checkout_root(entry["cwd"])
        if jobs and entry["provider"] == "claude" and entry["archived_at"] is None:
            try:
                job = hq_conversations.background(jobs, conversation)
            except ValueError:
                job = None
            if job and job.state and (entry["background_viewer"] or job.directory == Path(entry["cwd"])):
                entry["background_phase"] = job.state
        agents.append(entry)
    return agents, next_page


def attention(root, db, background, *, live=False):
    now = int(time.time())
    task_links = hq_task_links.listed(db, live=live)
    agents, _ = agent_attention(db, background, now, live=live)
    links = ("SELECT l.pr AS key, l.agent FROM agent_sessions a "
             "CROSS JOIN review_links l ON l.agent = a.id WHERE a.archived_at IS NULL ORDER BY l.pr, l.agent"
             if live else "SELECT pr AS key, agent FROM review_links ORDER BY pr, agent")
    data = {
        "exact_terminal_close": True,
        "terminal_close_preflight": True,
        "questions": [dict(row, review=json.loads(row["review"]), details=json.loads(row["details"]))
                      for row in db.execute("""
            SELECT q.id, q.agent, q.session, q.block, q.body, q.created, q.kind,
                CASE WHEN r.pr IS NULL THEN 'null' ELSE
                    json_object('key', r.pr, 'file', r.file, 'find', r.needle)
                END AS review, coalesce(d.value, 'null') AS details
            FROM active_questions q LEFT JOIN question_review r ON r.question = q.id
            LEFT JOIN question_details d ON d.question = q.id
            WHERE q.resolved IS NULL ORDER BY q.created DESC, q.id
        """)],
        "waits": [dict(row, ready=bool(row["ready"]), preparing=bool(row["preparing"]),
                       # HQ wrote the note itself, for a wait-pr given none: "Approval on #42".
                       default_note=hq_wait.is_default_note(row["note"], row["pr"], row["condition"]),
                       link_title=row["link_title"] or (hq_task_links.default_label(row["link"])
                                                        if row["link"] else None),
                       **hq_wait.presentation(row))
                  for row in db.execute("""
            SELECT w.id, w.session, w.block, w.note, w.until, w.pr, w.condition, w.result, w.watch_error,
                w.calendar, w.link, l.label AS link_title,
                w.pr IS NOT NULL AND w.baseline IS NULL AS preparing,
                w.result IS NOT NULL AS ready
            FROM active_waits w LEFT JOIN task_links l ON l.agent = w.agent AND l.url = w.link
            ORDER BY w.until, w.id
        """)],
        "notifications": hq_notifications.alerts(db),
        "today_counts": hq_today.attention_counts(db),
        "reports": list(hq_reports.ready(root, db)),
        "agents": agents,
        "review_links": [dict(row) for row in db.execute(links)],
        "task_links": task_links,
        "task_pages": hq_task_pages.listed(db, live=live),
        "review_launches": [dict(row) for row in db.execute("""
            SELECT pr AS key, provider, session, block FROM review_launches ORDER BY rowid DESC
        """)],
    }
    if live:
        data["archive_version"] = hq_archive.revision(db, now)
    else:
        data["archived_waits"] = hq_archive.waits(db)
    return data


class Handler(BaseHTTPRequestHandler):
    def setup(self):
        super().setup()
        self.connection.settimeout(10)

    def log_message(self, *_args):
        # Report URLs carry an access capability.
        return

    def do_GET(self):
        url = urlsplit(self.path)
        path = url.path
        branch_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/pulls/branch", path)
        cleanup_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/cleanup-result", path)
        recovery = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/recovery", path)
        if recovery and self.authorized():
            self.send_json({"status": recovery_status(self.server.root, recovery.group(1))})
        elif path.startswith("/reports/"):
            self.serve_report(path)
        elif path == "/v1/attention" and self.authorized():
            live = parse_qs(url.query).get("scope") == ["live"]
            self.server.review.tick()
            with open_db(self.server.root) as db:
                self.refresh_archives(db)
                db.execute("BEGIN")
                data = attention(self.server.root, db, self.server.background, live=live)
            if live:
                self.send_snapshot(data)
            else:
                self.send_json(data)
        elif path == "/v1/archive" and self.authorized():
            self.send_archive(parse_qs(url.query, keep_blank_values=True))
        elif path == "/v1/usage" and self.authorized():
            refresh = "no-cache" in {part.strip().lower() for part in self.headers.get("Cache-Control", "").split(",")}
            self.send_json(self.server.usage.current(refresh=refresh))
        elif path == "/v1/review" and self.authorized():
            self.send_review_feed()
        elif path == "/v1/review/authoring-agents" and self.authorized():
            try:
                agents = review_authoring_agents(self.server, parse_qs(url.query).get("key", [""])[0])
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(agents)
        elif path in ("/v1/epics", "/v1/epics/detail") and self.authorized():
            self.send_epic(path, parse_qs(url.query))
        elif path == "/v1/repos" and self.authorized():
            self.send_json(self.server.repos.current(parse_qs(url.query).get("refresh") == ["1"]))
        elif branch_route and self.authorized():
            try:
                pulls = branch_pulls(self.server.root, branch_route.group(1))
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(pulls)
        elif path in ("/v1/worktree", "/v1/worktree/diff") and self.authorized():
            self.send_worktree(parse_qs(url.query), patch=path.endswith("/diff"))
        elif path.startswith("/v1/task-cleanup/runs/") and self.authorized():
            key = path.removeprefix("/v1/task-cleanup/runs/")
            if not re.fullmatch(r"[0-9a-f]{32}", key):
                self.send_error(404)
                return
            try:
                progress = self.server.cleanup.status(key)
            except ValueError:
                try:
                    with open_db(self.server.root) as db:
                        recover_task_cleanups(self.server.root, db)
                        progress = hq_cleanup.run_progress(db, key)
                except (OSError, ValueError, sqlite3.Error) as error:
                    self.send_json({"message": str(error)}, status=409)
                    return
            if progress is None:
                self.send_json({"message": "This cleanup result is no longer available."}, status=404)
            else:
                self.send_json(progress)
        elif cleanup_route and self.authorized():
            query = parse_qs(url.query, keep_blank_values=True)
            at = query.get("at", [""])[0]
            attempt = query.get("attempt", [None])[0]
            if not re.fullmatch(r"[0-9]{1,18}", at) or (attempt is not None and not re.fullmatch(r"[0-9a-f]{32}", attempt)):
                self.send_json({"message": "Choose a specific archived conversation."}, status=400)
                return
            try:
                with open_db(self.server.root) as db:
                    result = hq_cleanup.read_history(db, cleanup_route.group(1), int(at), attempt, executable)
            except (sqlite3.Error, ValueError, TypeError):
                self.send_json({"message": "HQ could not read the saved cleanup results."}, status=409)
                return
            if result is None:
                self.send_json({"message": "This cleanup result is no longer available."}, status=404)
            else:
                self.send_json(result)
        elif path == "/v1/today" and self.authorized():
            self.send_today(parse_qs(url.query).get("date", [None])[0])
        elif path == "/v1/today/source" and self.authorized():
            query = parse_qs(url.query)
            try:
                source = hq_today.source_note(query.get("item", [None])[0], query.get("scope", [None])[0],
                                              query.get("view", ["source"])[0])
            except (OSError, ValueError, RecursionError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(source)
        elif path in ("/v1/review/pull", "/v1/review/pull/refresh") and self.authorized():
            try:
                overview = self.server.review.overview(unquote(url.query), refresh=path.endswith("/refresh"))
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(overview)
        elif path == "/v1/review/agent-comments" and self.authorized():
            query = parse_qs(url.query)
            try:
                comments = self.server.review.pinned_comments(
                    *(query.get(key, [None])[0] for key in ("slug", "base", "head")))
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(comments)
        elif path == "/v1/review/diff-context" and self.authorized():
            query = parse_qs(url.query)
            try:
                context = self.server.diff_context.read(
                    *(query.get(key, [None])[0] for key in ("ticket", "path", "side", "start", "end", "take"))
                )
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(context)
        elif path in ("/v1/review/diff", "/v1/review/agent-patch") and self.authorized():
            try:
                if path.endswith("/agent-patch"):
                    query = parse_qs(url.query)
                    patch, source = self.server.review.pinned_diff(*(query.get(key, [None])[0]
                                                                   for key in ("slug", "base", "head")))
                else:
                    patch, source = self.server.review.diff(
                        unquote(url.query), lambda git, repo: pr_checkout(self.server.repos, hq_git.git_command(git), repo)
                    )
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                headers = self.server.diff_context.headers(source)
                self.send_body("text/plain; charset=utf-8", patch, headers=headers)
        else:
            self.send_error(404)

    def send_epic(self, path, query):
        try:
            with open_db(self.server.root) as db:
                agents = [dict(row) for row in db.execute("""
                    SELECT id, agent_id, session, block, title, provider
                    FROM agent_sessions WHERE archived_at IS NULL
                """)]
            if path == "/v1/epics":
                data = self.server.epic.list(agents)
            else:
                pulls, reviews = self.server.review.epic_evidence()
                data = self.server.epic.detail(query.get("key", [None])[0], agents, pulls, reviews,
                                               force=query.get("force", ["0"])[0] == "1")
        except (OSError, ValueError, RecursionError, sqlite3.Error) as error:
            self.send_json({"message": str(error)}, status=409)
        else:
            if query.get("force", ["0"])[0] == "1":
                self.send_json(data)
            else:
                self.send_snapshot(data)

    def send_worktree(self, query, patch=False):
        try:
            session, block = target_address({key: query.get(key, [None])[0] for key in ("session", "block")})
            assess_close = not patch and query.get("assess_close") == ["1"]
            path = terminal_directory(self.server.root, session, block, live_only=assess_close)
            git = executable("git")
            if patch:
                root = query.get("root", [None])[0]
                scope = query.get("scope", [None])[0]
                old_blobs = {} if scope in ("staged", "unstaged", "staged-file", "unstaged-file",
                                            "staged-files", "unstaged-files") else None
                value, pinned = hq_git.read_patch(
                    path, git, root, scope, query.get("base", [None])[0],
                    query.get("path", [None])[0], query.get("side", [None])[0],
                    query.get("context", [None])[0], query.get("original", [None])[0],
                    head=query.get("head", [None])[0], topic=query.get("topic", [None])[0],
                    pinned_base=query.get("merge_base", [None])[0], paths=query.get("path", []),
                    old_blobs=old_blobs,
                )
                revisions = pinned
                if scope in ("committed-file", "committed-files"):
                    revisions = (query.get("base", [None])[0], query.get("head", [None])[0])
                source = hq_diff_context.Source.committed(root, git, *revisions) if revisions and value else None
                if source is None and old_blobs and value:
                    source = hq_diff_context.OldBlobs(str(Path(root).resolve()), git, old_blobs)
            else:
                value = hq_git.read_worktree(
                    path, git, include_branches=query.get("branches", ["0"])[0] == "1",
                    include_checkouts=query.get("checkouts", ["0"])[0] == "1",
                    include_lines=query.get("lines") == ["1"],
                    find=query.get("find", [None])[0],
                    assess_close=assess_close,
                )
        except (ValueError, OSError, RecursionError, subprocess.SubprocessError) as error:
            self.send_json({"message": str(error)}, status=409)
        else:
            if patch:
                body = value.encode("utf-8")
                # Older apps read the X-Rune names; send both until they are gone.
                headers = [header for prefix in ("X-Collie-Git", "X-Rune-Git")
                           for header in zip((f"{prefix}-Base", f"{prefix}-Head"), pinned)] if pinned else []
                headers.extend(self.server.diff_context.headers(source))
                self.send_body("text/plain; charset=utf-8", body, headers=headers)
            else:
                self.send_json(value)

    def do_POST(self):
        path = urlsplit(self.path).path
        if not self.authorized():
            self.send_error(404)
            return
        question_route = re.fullmatch(r"/v1/questions/([0-9a-f]{32})/resolve", path)
        wait_route = re.fullmatch(r"/v1/waits/([0-9a-f]{32})/clear", path)
        notification_route = re.fullmatch(r"/v1/notifications/(all|[0-9a-f]{32})/dismiss", path)
        agent_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/resume", path)
        restart_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/restart", path)
        agent_seen = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/seen", path)
        agent_name = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/name", path)
        archive_visibility = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/archive-visibility", path)
        link_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/pulls", path)
        task_link_route = re.fullmatch(r"/v1/agents/([0-9a-f]{32})/links", path)
        if path == "/v1/push/register" and self.server.push is not None:
            try:
                self.server.push.register(self.read_object())
            except (ValueError, sqlite3.Error):
                self.send_json({"message": "Invalid push registration"}, status=400)
            else:
                self.send_json({"registered": True})
            return
        if path == "/v1/review/refresh":
            self.send_review_feed(refresh=True)
            return
        elif path == "/v1/terminals/clipboard-image":
            self.save_clipboard_image()
            return
        elif path == "/v1/terminals/close":
            try:
                close_terminal(self.server.root, self.read_object())
            except (OSError, ValueError, sqlite3.Error) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json({})
            return
        elif path == "/v1/task-cleanup/preview":
            try:
                plan = task_cleanup_preview(self.server.root, self.server.review, self.read_object())
            except sqlite3.Error:
                self.send_json({"message": "HQ could not read the current task."}, status=409)
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(plan.response(self.server.cleanup_secret))
            return
        elif path == "/v1/task-cleanup/start":
            try:
                root, review = self.server.root, self.server.review
                key = self.server.cleanup.submit(
                    self.read_object(), self.server.cleanup_secret,
                    lambda data: task_cleanup_preview(root, review, data),
                    lambda *args: execute_task_cleanup(root, review, *args),
                )
            except sqlite3.Error:
                self.send_json({"message": "HQ could not verify the current task."}, status=409)
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json({"id": key})
            return
        elif path == "/v1/archive/hide-old":
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    result = hq_archive.hide_old(db, data.get("entries"), int(time.time()))
            except (sqlite3.Error, ValueError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(result)
            return
        elif path == "/v1/repos/verify-folder":
            try:
                cwd = self.read_object().get("cwd")
                if not isinstance(cwd, str) or len(cwd) > 4096 or "\x00" in cwd or not Path(cwd).is_absolute():
                    raise ValueError("Use an absolute folder path on the Rex host.")
                if not Path(cwd).is_dir():
                    raise ValueError("That folder does not exist on the Rex host.")
                if not os.access(cwd, os.R_OK | os.X_OK):
                    raise ValueError("Rex could not read that folder.")
            except (ValueError, OSError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json({})
            return
        elif path == "/v1/waits/preview":
            try:
                value, status = hq_wait.time_preview(self.read_object())
            except (ValueError, OSError, OverflowError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(value, status=status)
            return
        elif path == "/v1/today/engineering":
            try:
                # Every action returns the updated reading page. Keep long
                # Unicode editions inside the native reader's decoded limit.
                page = self.server.engineering.request(self.read_object())
                body = json.dumps(page, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
                self.send_body("application/json", body, compress_page=True)
            except (OSError, ValueError, sqlite3.Error) as error:
                self.send_json({"message": str(error)}, status=409)
            return
        elif path == "/v1/today/brief":
            try:
                target = self.server.briefs.request(self.read_object().get("scope"))
                self.send_json({"target": target})
            except (OSError, ValueError) as error:
                self.send_json({"message": str(error)}, status=409)
            return
        elif path == "/v1/today/editor":
            try:
                target = open_notes_editor(self.server, self.read_object())
            except (OSError, ValueError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif path == "/v1/today/conversation":
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    target = open_conversation(self.server.root, db, data)
            except (OSError, ValueError, sqlite3.Error, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif path == "/v1/today":
            try:
                data = self.read_object()
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
            self.send_today(data.get("date"), action=data)
            return
        elif path in ("/v1/review/snooze", "/v1/review/seen"):
            try:
                data = self.read_object()
                feed = self.server.review.feed()
                with open_db(self.server.root) as db:
                    if path.endswith("/snooze"):
                        set_snooze(db, feed, data.get("key"), data.get("duration"))
                    else:
                        mark_review_seen(db, feed, data.get("key"), data.get("clear"))
                    feed = decorate_review_state(db, feed)
            except (OSError, ValueError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(feed)
            return
        elif path == "/v1/review/agent-review":
            try:
                data = self.read_object()
                self.server.review.change_agent_review(data.get("slug"), data.get("revision"), data.get("operation"))
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_review_feed()
            return
        elif path in ("/v1/review/tuicr", "/v1/review/tuicr-pinned", "/v1/review/tuicr-restore"):
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    if path == "/v1/review/tuicr-restore":
                        target = restore_pinned_tuicr(self.server.review, db, data)
                    elif path == "/v1/review/tuicr-pinned":
                        target = open_tuicr(self.server.review, db, data.get("slug"),
                                            (data.get("base"), data.get("head")))
                    elif "pr" in data:
                        if "slug" in data:
                            raise ValueError("Choose one pull request or saved review.")
                        target = open_pull_tuicr(self.server, db, data)
                    else:
                        target = open_tuicr(self.server.review, db, data.get("slug"))
            except sqlite3.Error:
                self.send_json({"message": "HQ could not read its saved Review terminals on the Rex host."},
                               status=409)
            except (ValueError, OSError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif path == "/v1/worktree/tuicr":
            try:
                target = open_branch_tuicr(self.server.review, self.server.root, self.read_object())
            except sqlite3.Error:
                self.send_json({"message": "HQ could not read its saved Review terminals on the Rex host."},
                               status=409)
            except (ValueError, OSError, RecursionError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif path == "/v1/worktree/editor":
            try:
                target = open_worktree_editor(self.server.root, self.read_object())
            except (ValueError, OSError, RecursionError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif path == "/v1/worktree/lazygit":
            try:
                target = open_lazygit(self.server.root, self.read_object())
            except sqlite3.Error:
                self.send_json({"message": "HQ could not inspect the selected terminal."}, status=409)
            except (ValueError, OSError, subprocess.SubprocessError) as error:
                self.send_json({"message": str(error)}, status=409)
            else:
                self.send_json(target)
            return
        elif question_route:
            with open_db(self.server.root) as db:
                hq_task_attention.lock(db)
                identifier = question_route.group(1)
                if hq_task_attention.inactive(db, "questions", identifier):
                    self.send_json({"message": "Resume this conversation before resolving its question."}, status=409)
                    return
                resolved = db.execute("UPDATE questions SET resolved = ? WHERE id = ? AND resolved IS NULL",
                                      (int(time.time()), identifier)).rowcount
                # Dismissed by hand, so kept as an example of a request that wasn't wanted.
                if resolved:
                    hq_dismissals.record(db, identifier)
        elif wait_route:
            with open_db(self.server.root) as db:
                hq_task_attention.lock(db)
                identifier = wait_route.group(1)
                if hq_task_attention.inactive(db, "waits", identifier):
                    self.send_json({"message": "Resume this conversation before clearing its wait."}, status=409)
                    return
                db.execute("DELETE FROM waits WHERE id = ?", (identifier,))
        elif notification_route:
            event = notification_route.group(1)
            with open_db(self.server.root) as db:
                hq_notifications.dismiss(db, None if event == "all" else event)
        elif path == "/v1/waits":
            try:
                data = self.read_object()
                address = target_address(data)
                expected = data.get("agent", ...)
                if expected is not ... and expected is not None and (
                    not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{32}", expected)
                ):
                    raise ValueError("Invalid conversation ID.")
                expected_wait = data.get("expected_wait", ...)
                if expected_wait is not ... and expected_wait is not None and (
                    not isinstance(expected_wait, str) or not re.fullmatch(r"[0-9a-f]{32}", expected_wait)
                ):
                    raise ValueError("Invalid wait ID.")
                with open_db(self.server.root) as db:
                    pr = None
                    if data.get("pr") is not None:
                        agent = db.execute("""
                            SELECT cwd FROM agent_sessions WHERE session = ? AND block = ?
                            AND archived_at IS NULL ORDER BY rowid DESC LIMIT 1
                        """, address).fetchone()
                        pr = hq_wait.reference(data["pr"], agent["cwd"] if agent else None)
                    save_agent_wait(db, address, data.get("note", ""), seconds=data.get("seconds"),
                                    when=data.get("when"), pr=pr, condition=data.get("condition", "approval"),
                                    manual=data.get("manual", False), expected_agent=expected,
                                    expected_wait=expected_wait, keep_time=data.get("keep_time", False),
                                    link=data.get("link"))
                if pr is not None:
                    self.server.waits.changed.set()
            except (hq_wait.ConversationChanged, hq_wait.WaitChanged) as error:
                self.send_json({"message": str(error)}, status=409)
                return
            except (OSError, ValueError) as error:
                self.send_json({"message": str(error)}, status=400)
                return
        elif path in ("/v1/agents", "/v1/agents/split"):
            try:
                self.send_json(launch_agent(self.server.root, self.read_object(), self.server.repos,
                                            split=path.endswith("/split")))
            except (OSError, ValueError, sqlite3.Error, subprocess.SubprocessError) as error:
                logging.warning("Agent launch refused: %s", error)
                self.send_json({"message": str(error)}, status=409)
            return
        elif agent_route:
            try:
                body = self.read_object() if self.headers.get("Content-Length", "0") != "0" else {}
                archived_at = body.get("archived_at")
                if "archived_at" in body and (type(archived_at) is not int or archived_at < 0):
                    raise ValueError("Invalid archive generation.")
                with open_db(self.server.root) as db:
                    recover_task_cleanups(self.server.root, db)
                    self.send_json(resume_agent(self.server.root, db, agent_route.group(1), archived_at))
            except (ValueError, OSError, sqlite3.Error) as error:
                self.send_json({"message": str(error)}, status=409)
            return
        elif restart_route:
            try:
                self.send_json(restart_agent(self.server.root, restart_route.group(1)))
            except (ValueError, OSError, sqlite3.Error) as error:
                self.send_json({"message": str(error)}, status=409)
            return
        elif agent_seen:
            try:
                revision = self.read_object().get("revision")
                with open_db(self.server.root) as db:
                    hq_activity.mark_seen(db, agent_seen.group(1), revision)
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
        elif agent_name:
            try:
                name = self.read_object().get("name")
                with open_db(self.server.root) as db:
                    rename_agent(db, agent_name.group(1), name)
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
        elif archive_visibility:
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    set_archive_visibility(db, archive_visibility.group(1), data.get("hidden"), data.get("archived_at"))
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
        elif link_route:
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    link_review(db, data.get("pr"), agent=link_route.group(1), unlink=data.get("remove", False))
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
        elif task_link_route:
            try:
                data = self.read_object()
                with open_db(self.server.root) as db:
                    if data.get("remove") is True:
                        hq_task_links.remove(db, task_link_route.group(1), link=data.get("id"))
                    else:
                        hq_task_links.add(db, task_link_route.group(1), data.get("url"), data.get("label", ""))
            except ValueError as error:
                self.send_json({"message": str(error)}, status=409)
                return
        else:
            self.send_error(404)
            return
        self.send_json({})

    def refresh_archives(self, db):
        if time.monotonic() < self.server.next_reconcile or not self.server.reconcile_lock.acquire(False):
            return
        try:
            self.server.next_reconcile = time.monotonic() + 4
            try:
                reconcile_agents(self.server.root, db)
                recover_task_cleanups(self.server.root, db)
            except ValueError:
                # An incomplete catalog must not classify any terminal as closed.
                pass
            try:
                recover_stalled_turns(db)
            except (OSError, ValueError, sqlite3.Error):
                logging.exception("Could not check stalled turns")
        finally:
            self.server.reconcile_lock.release()

    def send_archive(self, query):
        try:
            version, before = hq_archive.page_query(query)
            stable = query.get("format") == ["pages-v1"]
        except ValueError as error:
            self.send_json({"message": str(error)}, status=400)
            return
        with open_db(self.server.root) as db:
            db.execute("BEGIN")
            now = int(time.time())
            current = hq_archive.revision(db, now)
            if current == version:
                agents, next_page = agent_attention(db, self.server.background, now,
                                                    archive=True, before=before, stable=stable)
                waits = hq_archive.waits(db, (agent["id"] for agent in agents))
        if current != version:
            self.send_json({"message": "Archive changed while it was loading."}, status=409)
        elif stable:
            # Keep the verified global revision outside the page digest. A change
            # on a different page must not invalidate this page's representation.
            try:
                body = hq_archive.page_body(agents, waits, next_page)
            except ValueError as error:
                self.send_json({"message": str(error)}, status=413)
                return
            self.send_snapshot_body(body, headers=(("X-Collie-Archive-Version", version),))
        else:
            self.send_json({"version": version, "agents": agents, "waits": waits, "next": next_page})

    def send_today(self, day, action=None):
        try:
            with open_db(self.server.root) as db:
                data = hq_today.snapshot(db, day, action)
                if data["configured"]:
                    data["brief_run"] = hq_brief.state(db, data.get("scope"), data["today"])
        except (OSError, ValueError, RecursionError, sqlite3.Error) as error:
            self.send_json({"message": str(error)}, status=409)
        else:
            self.send_snapshot(data)

    def save_clipboard_image(self):
        try:
            query = parse_qs(urlsplit(self.path).query, max_num_fields=2)
            address = target_address({key: values[0] for key, values in query.items()})
            length = int(self.headers.get("Content-Length", 0))
            if self.headers.get_content_type() != "image/png" or not 1 <= length <= hq_clipboard.MAX_IMAGE_BYTES:
                raise ValueError("Expected a PNG clipboard image under 16 MiB.")
            if terminal_process(*address).get("last_exit") is not None:
                raise ValueError("The Rex terminal has exited.")
            timeout = self.connection.gettimeout()
            self.connection.settimeout(5)
            try:
                data = self.rfile.read(length)
            finally:
                self.connection.settimeout(timeout)
            if len(data) != length:
                raise ValueError("The clipboard image transfer was incomplete.")
            path = self.server.clipboard_images.save(data)
        except (OSError, ValueError) as error:
            self.send_json({"message": str(error)}, status=409)
        else:
            self.send_json({"path": path})

    def send_review_feed(self, refresh=False):
        feed = self.server.review.feed(refresh=refresh)
        with open_db(self.server.root) as db:
            feed = decorate_review_state(db, feed)
        self.send_snapshot(feed)

    def read_object(self):
        length = int(self.headers.get("Content-Length", 0))
        if not 1 <= length <= 65536:
            raise ValueError("Invalid request length.")
        data = json.loads(self.rfile.read(length))
        if not isinstance(data, dict):
            raise ValueError("Expected a JSON object.")
        return data

    def authorized(self):
        actual = self.headers.get("Authorization", "").encode("utf-8")
        return hmac.compare_digest(actual, self.server.authorization)

    def send_snapshot(self, value):
        # Manual refresh and write receipts always include the full response.
        if self.command != "GET":
            self.send_json(value)
            return
        # The projection also depends on time, files and provider state. Hash exactly
        # what we would send, after authorization and all normal refresh work.
        self.send_snapshot_body(json.dumps(value).encode("utf-8"))

    def negotiated_encoding(self, body, headers):
        # Small updates already benefit from SSH's 32 KiB sliding window.
        # Only opt in for larger snapshots, and never recompress on a 304.
        compress = False
        if len(body) >= 32 * 1024:
            headers = (*headers, ("Vary", "Accept-Encoding"))
            compress = any(coding.strip().lower() == "gzip"
                           for header in self.headers.get_all("Accept-Encoding", [])
                           for coding in header.split(","))
        return compress, headers

    def send_snapshot_body(self, body, *, headers=()):
        compress, headers = self.negotiated_encoding(body, headers)
        digest = hashlib.sha256(body).hexdigest()
        opaque = f'"gzip-{digest}"' if compress else f'"{digest}"'
        # Compressed bytes can vary between encoders for identical content.
        tag = "W/" + opaque if compress else opaque
        conditions = self.headers.get_all("If-None-Match", [])
        wildcard = len(conditions) == 1 and conditions[0].strip() == "*"
        if wildcard or any(part.strip() in (opaque, "W/" + opaque)
                           for header in conditions for part in header.split(",")):
            self.send_response(304)
            for key, value in headers:
                self.send_header(key, value)
            self.send_header("ETag", tag)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return
        if compress:
            body = gzip.compress(body, compresslevel=6, mtime=0)
            headers = (*headers, ("Content-Encoding", "gzip"))
        self.respond("application/json", len(body), headers=(("ETag", tag), *headers))
        self.wfile.write(body)

    def send_body(self, content_type, body, status=200, *, headers=(), compress_page=False):
        # A patch or repository inventory can be much larger than the feed.
        # Preserve its context headers and always deliver the complete read.
        if (self.command == "GET" or compress_page) and status == 200:
            compress, headers = self.negotiated_encoding(body, headers)
            if compress:
                encoded = gzip.compress(body, compresslevel=3, mtime=0)
                if len(encoded) < len(body):
                    body = encoded
                    headers = (*headers, ("Content-Encoding", "gzip"))
        self.respond(content_type, len(body), status, headers=headers)
        self.wfile.write(body)

    def send_json(self, value, status=200):
        self.send_body("application/json", json.dumps(value).encode("utf-8"), status)

    def respond(self, content_type, length, status=200, *, headers=(), report_page=None):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(length))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        policy = ("default-src 'none'; style-src 'self' 'unsafe-inline'; "
                  "img-src 'self' data:; font-src 'self'; base-uri 'none'; form-action 'none'")
        if report_page is not None:
            if report_page.endswith(".interactive.html"):
                policy += "; sandbox allow-scripts; script-src 'unsafe-inline'; frame-src 'none'"
            else:
                policy += "; frame-src 'self'"
        self.send_header("Content-Security-Policy", policy)
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()

    def serve_report(self, path):
        route = re.fullmatch(r"/reports/([0-9a-f]{48})/(.+)", path)
        if not route:
            self.send_error(404)
            return
        report_id, suffix = route.groups()
        with open_db(self.server.root) as db:
            if db.execute("SELECT 1 FROM reports WHERE id = ?", (report_id,)).fetchone() is None:
                self.send_error(404)
                return
        try:
            candidate = hq_reports.find(self.server.root, report_id, unquote(suffix))
            with candidate.open("rb") as file:
                content_type = mimetypes.guess_type(candidate.name)[0] or "application/octet-stream"
                page = os.fstat(file.fileno())
                headers = (("ETag", f'"{hq_reports.file_revision(page)}"'),) if content_type == "text/html" else ()
                self.respond(content_type, page.st_size, headers=headers,
                             report_page=candidate.name if content_type == "text/html" else None)
                shutil.copyfileobj(file, self.wfile)
        except (FileNotFoundError, ValueError, PermissionError, RuntimeError):
            self.send_error(404)


class Server(ThreadingHTTPServer):
    def service_actions(self):
        try:
            self.clipboard_images.sweep()
        except (OSError, ValueError) as error:
            logging.debug("Could not prune clipboard images: %s", error)

    def handle_error(self, request, client_address):
        if not isinstance(sys.exc_info()[1], ConnectionError):
            super().handle_error(request, client_address)


def serve(root, port):
    token_file = root / "token"
    try:
        fd = os.open(token_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError:
        pass
    else:
        with os.fdopen(fd, "w") as file:
            file.write(secrets.token_hex(32) + "\n")
    token = token_file.read_text().strip()
    if not re.fullmatch(r"[0-9a-f]{64}", token):
        raise ValueError("Invalid host API token.")

    def observe_review(config_key, login, reads, errors):
        try:
            with open_db(root) as db:
                hq_notifications.review_poll(db, config_key, login, reads, errors)
        except (sqlite3.Error, ValueError, KeyError, TypeError):
            logging.exception("Could not record Review notifications")

    def linked_pulls():
        try:
            with open_db(root) as db:
                return [row["pr"] for row in db.execute("""
                    SELECT l.pr FROM review_links l JOIN agent_sessions a ON a.id = l.agent
                    WHERE a.archived_at IS NULL
                    UNION SELECT pr FROM waits WHERE pr IS NOT NULL
                """)]
        except sqlite3.Error:
            logging.exception("Could not read the pull requests tasks link")
            return ()

    with Server(("127.0.0.1", port), Handler) as server:
        server.root = root
        server.push = None
        if os.environ.get("COLLIE_FCM_CREDENTIALS"):
            try:
                import hq_push
                server.push = hq_push.start(root)
            except Exception:
                logging.error("Push unavailable. Check Firebase dependencies and service credentials.")
        server.clipboard_images = hq_clipboard.Images(root)
        server.authorization = f"Bearer {token}".encode("ascii")
        server.cleanup_secret = secrets.token_bytes(32)
        server.cleanup = hq_cleanup.Runs()
        server.reconcile_lock = threading.Lock()
        server.next_reconcile = 0
        server.review = hq_review.Review(executable, root, observe_review, linked_pulls)
        server.diff_context = hq_diff_context.Sources()
        server.epic = hq_epic.Workspace(executable=executable, state=root)
        server.repos = hq_repos.Repositories()
        server.usage = hq_usage.Reader(root, executable)
        server.background = hq_conversations.BackgroundInventory(
            lambda: read_claude_jobs(hq_conversations.config_dir("claude"))
        )
        server.waits = hq_wait.Monitor(lambda: open_db(root), executable)
        server.waits.start()
        server.engineering = hq_engineering.Service(
            lambda: open_db(root),
            lambda *args: hq_engineering.research(*args, codex=executable("codex"), rex_call=rex_call),
        )
        server.briefs = hq_brief.Service(lambda: open_db(root), lambda data: launch_agent(root, data), rex_call)
        server.briefs.start()
        server.turn_briefs = hq_turn_briefs.Service(lambda: open_db(root), land_turn_brief)
        server.turn_briefs.start()
        print(f"HQ listening on 127.0.0.1:{server.server_port}", flush=True)
        server.serve_forever()


def main():
    if sys.argv[1:2] == ["claude"]:
        # Before argparse, since every later argument is Claude's, and before the umask, which
        # Claude would otherwise inherit for the files it writes.
        program, command, environ = terminal_claude(sys.argv[2:])
        os.execve(program, command, environ)
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("setup-claude-usage", help="record Claude Code quota windows for this host")
    ask = commands.add_parser("ask", help="record a question for this terminal")
    ask.add_argument("body")
    ask.add_argument("--key", default=None, help="stable event ID for deduplication")
    ask.add_argument("--review", metavar="OWNER/REPO#N", help="open a diff at this question")
    ask.add_argument("--file", help="repository-relative path for the review link")
    ask.add_argument("--find", help="changed text to find in the file")
    ask.add_argument("--context", default="", help="brief context that helps compare the options")
    ask.add_argument("--option", action="append", default=[], metavar="KEY=TEXT",
                     help="add a choice, repeat to give several")
    ask.add_argument("--recommend", metavar="KEY", help="highlight an option")
    ask.add_argument("--notify", action="store_true", help="also post in the notification center")
    for kind in hq_pins.NOTES:
        note = commands.add_parser(kind, help="leave a pin in this conversation's history")
        note.add_argument("body")
        note.add_argument("--key", help="stable event ID for deduplication")
    pins = commands.add_parser("pins", help="show questions and notes for this conversation")
    pins.add_argument("--all", action="store_true", help="include resolved questions")
    pins.add_argument("--limit", type=int, default=100, help="maximum items to list, default 100")
    pins.add_argument("--json", dest="json_output", action="store_true")
    answer = commands.add_parser("answer", help="record a reply to an HQ question")
    answer.add_argument("id", metavar="ID_OR_LAST")
    answer.add_argument("--answer", metavar="TEXT", help="optionally keep the answer in pin history")
    link = commands.add_parser("link-pr", help="associate this agent session with a pull request")
    link.add_argument("pr")
    link.add_argument("--remove", action="store_true")
    link.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    link.add_argument("--review", action="store_true",
                      help="also mark the session as reviewing the PR, so Collie shows its Review chip")
    task_link = commands.add_parser("link", help="keep a link, such as a Slack thread, with this agent session")
    task_link.add_argument("url")
    task_link.add_argument("--label", default="", help="what Collie calls it; a Slack thread says its date")
    task_link.add_argument("--remove", action="store_true")
    task_link.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    dismissed = commands.add_parser("dismissals", help="list requests dismissed in Collie, as examples for "
                                    "tuning how replies are read")
    dismissed.add_argument("--limit", type=int, default=20)
    dismissed.add_argument("--source", choices=("brief", "reply", "tool", "approval", "ask"))
    dismissed.add_argument("--json", dest="json_output", action="store_true")
    session_info = commands.add_parser("session", help="describe an agent session from its Collie reference")
    session_info.add_argument("reference", help="its session ID (or six or more of its first characters) or "
                              "Claude or Codex conversation ID")
    session_info.add_argument("--json", dest="json_output", action="store_true")
    task_links = commands.add_parser("links", help="list the links kept with this agent session")
    task_links.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    restart = commands.add_parser("restart", help="restart an agent session with HQ's current hooks")
    restart.add_argument("--conversation", metavar="ID", required=True,
                         help="the tracked Claude or Codex conversation to restart")
    rename = commands.add_parser("rename", help="name this agent session in Collie")
    rename.add_argument("name")
    rename.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    wait = commands.add_parser("wait", help="park this terminal with a timer or until cleared")
    until = wait.add_mutually_exclusive_group(required=True)
    until.add_argument("--seconds", type=int)
    until.add_argument("--until-cleared", action="store_true")
    until.add_argument("--until", metavar="TIME", help="duration or local time on the Rex host")
    wait.add_argument("note")
    wait.add_argument("--link", metavar="URL", help="what it waits on, such as a Slack thread")
    wait.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    pr_wait = commands.add_parser("wait-pr", help="park this terminal until a GitHub PR event")
    pr_wait.add_argument("pr")
    pr_wait.add_argument("--for", dest="condition", choices=hq_wait.CONDITIONS, default="approval")
    pr_wait.add_argument("--note", default="")
    pr_wait.add_argument("--conversation", metavar="ID", help="the tracked conversation, not this terminal's")
    commands.add_parser("show-wait", help="show this terminal's current wait")
    commands.add_parser("clear-wait", help="clear this terminal's wait")
    commands.add_parser("report-dir", help="print the directory in which to write index.html and assets")
    report = commands.add_parser("publish-report", help="publish an HTML file to this terminal's task report")
    report.add_argument("file", type=Path)
    report.add_argument("--url", action="store_true", help="print only the portable report URL")
    report_link = commands.add_parser("report-patch-link", help="print a review link for a hosted task report")
    report_link.add_argument("pr", nargs="?", help="GitHub pull request, or omit for a working-copy link")
    report_link.add_argument("file")
    report_link.add_argument("--also-file", action="append", default=[], metavar="FILE",
                             help="include another file from this patch")
    report_link.add_argument("--also-hunk", action="append", nargs=4, default=[],
                             metavar=("FILE", "LINE", "SIDE", "TEXT"),
                             help="include a hunk at an old or new line, with optional verification text (empty to skip)")
    report_link.add_argument("--worktree", choices=("staged", "unstaged", "untracked", "committed"),
                             help="use this checkout on the Rex host")
    report_link.add_argument("--base", help="full local or remote-tracking branch ref for a committed patch")
    report_link.add_argument("--line", type=int)
    report_link.add_argument("--side", choices=("old", "new"))
    report_link.add_argument("--line-text", help="verify the selected code line")
    report_link.add_argument("--html", action="store_true", help="escape the link for an HTML href attribute")
    example = commands.add_parser("brief-example", help="print a version 1 Today brief example")
    example.add_argument("--date", required=True)
    check = commands.add_parser("check-brief", help="check a version 1 Today brief")
    check.add_argument("--date", required=True)
    check.add_argument("file", type=Path)
    publish = commands.add_parser("publish-brief", help="save the brief from its standup terminal")
    publish.add_argument("--run", required=True)
    publish.add_argument("file", type=Path)
    standing = commands.add_parser("update-task", help="publish where the tracked task stands")
    standing.add_argument("summary", nargs="?", help="a short progress or handoff summary")
    standing.add_argument("--decision", action="append", default=[], help="record a decision, repeat for several")
    standing.add_argument("--clear", action="store_true", help="clear the saved summary")
    commands.add_parser("claude", help="start Claude Code with HQ's hooks, so Collie tracks a session "
                        "started from a Rex terminal; arguments go to Claude")
    commands.add_parser("claude-settings", help="print opt-in settings for Claude Code")
    commands.add_parser("claude-hook", help="record Claude Code sessions and questions")
    commands.add_parser("codex-hooks", help="print a Codex hooks.json fragment for session tracking")
    commands.add_parser("codex-hook", help="record a Codex SessionStart event")
    resume = commands.add_parser("resume-ticket", help=argparse.SUPPRESS)
    resume.add_argument("ticket")
    resume.add_argument("--state", type=Path, required=True)
    resume.add_argument("--background-job")
    resume.add_argument("--provider-config", "--background-config", type=Path)
    conversation = commands.add_parser("conversation-ticket", help=argparse.SUPPRESS)
    conversation.add_argument("ticket")
    conversation.add_argument("--state", type=Path, required=True)
    launch = commands.add_parser("launch-interactive", help=argparse.SUPPRESS)
    launch.add_argument("provider", choices=("claude", "codex"))
    launch.add_argument("--title", required=True)
    launch.add_argument("--review")
    launch.add_argument("--review-depth", choices=REVIEW_DEPTHS, default="walkthrough")
    launch.add_argument("--prompt-ticket")
    launch.add_argument("--state", type=Path, required=True)
    daemon = commands.add_parser("serve", help="serve the workspace on loopback")
    daemon.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    if args.command == "setup-claude-usage":
        print(hq_usage.setup_claude_statusline(workspace(), hq_conversations.config_dir("claude")))
        return
    if args.command == "claude-settings":
        print(json.dumps(claude_settings()))
        return
    if args.command == "codex-hooks":
        print(json.dumps({"hooks": codex_hooks()}, indent=2))
        return
    if args.command == "report-patch-link":
        if (args.worktree is None) == (args.pr is None):
            raise ValueError("Choose a pull request or a working-copy patch.")
        if (args.worktree == "committed") != (args.base is not None):
            raise ValueError("Use --base with --worktree committed.")
        options = {"line_text": args.line_text, "for_html": args.html, "also": args.also_file,
                   "hunks": args.also_hunk}
        if args.worktree is not None:
            command = hq_git.git_command(executable("git"), fixed_objects=args.worktree == "committed")
            checkout = hq_git.checkout(command, Path.cwd())
            if not checkout:
                raise ValueError("Run this command from the report task's Git checkout.")
            commits = hq_git.branch_comparison(command, checkout[0], args.base) if args.base else None
            print(hq_reports.worktree_link(checkout[0], args.worktree, args.file, args.line, args.side,
                                           commits=commits, **options))
        else:
            print(hq_reports.patch_link(args.pr, args.file, args.line, args.side, **options))
        return
    if args.command == "brief-example":
        print(json.dumps(hq_brief_document.example(args.date), ensure_ascii=False, indent=2))
        return
    if args.command == "check-brief":
        hq_brief_document.checked(args.file, args.date)
        print("ok")
        return
    if args.command == "resume-ticket":
        raise SystemExit(claim_resume(args.state, args.ticket, args.background_job, args.provider_config))
    if args.command == "conversation-ticket":
        raise SystemExit(claim_conversation(args.state, args.ticket))
    if args.command == "launch-interactive":
        address = terminal_address()
        command = agent_command(args.provider)
        env = agent_environment(args.state, args.title, args.provider)
        prompt = consume_prompt(args.state, args.prompt_ticket) if args.prompt_ticket else ""
        if args.review is not None:
            repo, number = hq_review.coordinate(args.review)
            env["COLLIE_HQ_REVIEW"] = f"{repo}#{number}"
            url = f"https://github.com/{repo}/pull/{number}"
            if args.provider == "claude" and args.review_depth in ("quick", "detailed"):
                # Claude reviews with the review-flow skill: parallel reviewers, a verifier and
                # a Codex cross-check for a detailed review, one audited reviewer for a quick
                # one. It posts nothing without --prepare-draft. Extra instructions are its focus.
                review_prompt = f"/review-flow {number} --repo {repo}"
                if args.review_depth == "quick":
                    review_prompt += " --depth quick"
                if focus := " ".join(prompt.split()):
                    review_prompt += f" --focus {shlex.quote(focus)}"
                command.extend(("--", review_prompt))
                with track_review_launch(args.state, env["COLLIE_HQ_REVIEW"], args.provider, address):
                    raise SystemExit(subprocess.run(command, env=env, check=False).returncode)
            if args.review_depth == "detailed":
                review_prompt = (
                    f"Review {url} in depth. Read the changed files, relevant callers, and tests. "
                    "Start with actionable findings and file and line references, then list "
                    "open questions and any behavior you could not verify."
                )
            elif args.review_depth == "quick":
                review_prompt = (
                    f"Do a quick review of {url}. Focus on consequential correctness risks in "
                    "changed code and its immediate callers. Start with actionable findings and "
                    "file and line references. If there are no findings, say so and state what "
                    "you could not verify."
                )
            elif args.review_depth == "feedback":
                review_prompt = (
                    f"Draft a response to the new feedback on {url}. Identify unresolved requests "
                    "from reviewers and link to the relevant threads. For each, propose the code "
                    "change or reply you would make, flag conflicting requests, and wait for me "
                    "to decide what to apply."
                )
            else:
                review_prompt = (
                    f"Walk me through {url}. Summarize the changes and their intent, "
                    "note risks or missing tests, and wait for my questions."
                )
            review_prompt += " Read the PR without changing files or posting to GitHub."
            prompt = f"{review_prompt}\n\n{prompt}" if prompt else review_prompt
        if prompt:
            command.extend(("--", prompt))
        with track_review_launch(args.state, env.get("COLLIE_HQ_REVIEW") if args.review else None,
                                 args.provider, address):
            raise SystemExit(subprocess.run(command, env=env, check=False).returncode)
    root = workspace()
    with open_db(root) as db:
        if args.command == "ask":
            review = None
            if any(item is not None for item in (args.review, args.file, args.find)):
                review = hq_review.focus(args.review, args.file, args.find)
            details = manual_question_details(args.context, args.option, args.recommend)
            print(question(db, args.body, args.key, review=review, details=details, notify=args.notify))
        elif args.command in hq_pins.NOTES:
            print(hq_pins.record(db, terminal_address(), args.command, args.body, args.key))
        elif args.command == "pins":
            pins = hq_pins.items(db, terminal_address(), args.all, args.limit)
            if args.json_output:
                print(json.dumps(pins, ensure_ascii=False))
            elif pins:
                for pin in pins:
                    value = hq_pins.line(pin["body"], 1000)
                    reply = f" · {pin['answer']}" if pin["answer"] else ""
                    print(f"{pin['id']} {pin['kind']} {pin['state']} {value}{reply}")
            else:
                print("This conversation has no pins.")
        elif args.command == "answer":
            print(hq_pins.answer(db, terminal_address(), args.id, args.answer))
        elif args.command == "link-pr":
            if args.conversation:
                link_review(db, args.pr, agent=tracked_agent(db, args.conversation), unlink=args.remove,
                            reviewing=args.review)
            else:
                link_review(db, args.pr, address=terminal_address(), unlink=args.remove,
                            reviewing=args.review)
        elif args.command == "restart":
            print(json.dumps(restart_agent(root, tracked_agent(db, args.conversation))))
        elif args.command == "dismissals":
            items = hq_dismissals.listed(db, limit=max(1, min(args.limit, hq_dismissals.LIMIT)), origin=args.source)
            print(json.dumps(items, indent=2, ensure_ascii=False) if args.json_output else hq_dismissals.markdown(items))
        elif args.command == "session":
            info = hq_session_ref.describe(root, db, args.reference, epics=held_epics(db, args.reference))
            print(json.dumps(info, indent=2) if args.json_output else hq_session_ref.markdown(info))
        elif args.command in ("link", "links"):
            agent = (tracked_agent(db, args.conversation) if args.conversation
                     else hq_task_attention.owner_id(db, terminal_address()))
            if agent is None:
                raise ValueError("This terminal has no live Claude or Codex session.")
            if args.command == "links":
                for item in hq_task_links.of_agent(db, agent):
                    print(f"{item['title']}\t{item['url']}")
            elif args.remove:
                hq_task_links.remove(db, agent, url=args.url)
            else:
                hq_task_links.add(db, agent, args.url, args.label)
        elif args.command == "rename":
            agent = (tracked_agent(db, args.conversation) if args.conversation
                     else hq_task_attention.owner_id(db, terminal_address()))
            if agent is None:
                raise ValueError("This terminal has no live Claude or Codex session.")
            rename_agent(db, agent, args.name)
        elif args.command == "wait":
            address = conversation_address(db, args.conversation) if args.conversation else terminal_address()
            save_agent_wait(db, address, args.note, seconds=args.seconds, when=args.until,
                            manual=args.until_cleared, link=args.link)
        elif args.command == "wait-pr":
            pr = hq_wait.reference(args.pr, Path.cwd())
            address = conversation_address(db, args.conversation) if args.conversation else terminal_address()
            save_agent_wait(db, address, args.note, pr=pr, condition=args.condition)
        elif args.command == "show-wait":
            wait = db.execute("SELECT * FROM active_waits WHERE session = ? AND block = ?", terminal_address()).fetchone()
            if wait is None:
                print("This terminal has no wait.")
            else:
                print(wait["note"])
                if wait["pr"]:
                    print(f'{wait["pr"]} · {hq_wait.CONDITIONS[wait["condition"]]}')
                elif wait["until"] == 0:
                    print("Until cleared")
                elif not wait["result"]:
                    print(f"Until {hq_wait.presentation(wait)['deadline_label']}")
                if wait["result"]:
                    print(f'Ready · {wait["result"]}')
                elif wait["watch_error"]:
                    print(wait["watch_error"])
        elif args.command == "clear-wait":
            db.execute(
                "DELETE FROM waits WHERE id IN (SELECT id FROM active_waits WHERE session = ? AND block = ?)",
                terminal_address(),
            )
        elif args.command == "report-dir":
            print(hq_reports.directory(root, db, terminal_address()))
        elif args.command == "publish-report":
            report_id = hq_reports.publish(root, db, terminal_address(), args.file)
            print(hq_reports.terminal_url(report_id) if args.url else
                  "Published the task report. " + hq_reports.terminal_link(report_id))
        elif args.command == "publish-brief":
            session, block = terminal_address()
            sender = {"session": session, "block": block}
            print(hq_brief.publish(db, hq_brief.producer(), args.run, sender, args.file))
        elif args.command == "update-task":
            hq_activity.update_standing(db, terminal_address(), args.summary, args.decision, args.clear)
        elif args.command == "claude-hook":
            claude_hook(db)
        elif args.command == "codex-hook":
            codex_hook(db, json.load(sys.stdin))
            print("{}")
    if args.command == "serve":
        serve(root, args.port)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(str(error)) from error
    except KeyboardInterrupt:
        pass
