"""Durable terminal waits and their completion events."""
from collections import defaultdict
from dataclasses import dataclass
from datetime import datetime, timezone
import json
import logging
import re
import sqlite3
import subprocess
import threading
import time
from urllib.parse import urlsplit
from uuid import uuid4

import hq_review
import hq_task_attention
import hq_time


CONDITIONS = {"approval": "approval", "merge": "merge", "change": "any change"}
POLL_SECONDS = 30
HISTORY_LIMIT = 200
BATCH_SIZE = 8

FIELDS = """
    title state merged reviewDecision updatedAt
    reviews { totalCount }
    comments { totalCount }
    latestOpinionatedReviews(first: 100) {
      pageInfo { hasNextPage }
      nodes { id state submittedAt author { __typename login } }
    }
    commits(last: 1) { nodes { commit {
      oid statusCheckRollup { state }
    } } }
"""


def migrate(db):
    columns = {row["name"] for row in db.execute("PRAGMA table_info(waits)")}
    required = {"pr": "TEXT", "condition": "TEXT", "baseline": "TEXT",
                "result": "TEXT", "watch_error": "TEXT", "calendar": "INTEGER NOT NULL DEFAULT 0",
                "link": "TEXT"}
    if required.keys() <= columns:
        return
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    columns = {row["name"] for row in db.execute("PRAGMA table_info(waits)")}
    for name, kind in required.items():
        if name not in columns:
            db.execute(f"ALTER TABLE waits ADD COLUMN {name} {kind}")


def git_origin(cwd):
    try:
        origin = hq_review.read_command(
            ["git", "remote", "get-url", "origin"], 4096, timeout=2, cwd=cwd,
        ).strip()
    except (OSError, ValueError, subprocess.SubprocessError):
        return None
    return hq_review.github_remote(origin)


def reference(value, cwd):
    if not isinstance(value, str) or len(value) > 1024:
        raise ValueError("Enter a GitHub pull request URL or owner/repository#number.")
    value = value.strip()
    match = re.fullmatch(r"#?([1-9][0-9]{0,9})", value)
    if match:
        origin = git_origin(cwd) if cwd else None
        if origin is None:
            raise ValueError("This terminal has no GitHub origin. Use owner/repository#number.")
        value = f"{origin}#{match[1]}"
    elif re.match(r"(?:https://)?(?:www\.)?github\.com/", value, re.I):
        url = urlsplit(value if "://" in value else f"https://{value}")
        path = re.fullmatch(rf"/({hq_review.REPO})/pulls?/([1-9][0-9]{{0,9}})(?:/.*)?", url.path)
        if path is None:
            raise ValueError("Enter a GitHub pull request URL.")
        value = f"{path[1]}#{path[2]}"
    repo, number = hq_review.coordinate(value)
    if repo.split("/")[1] in (".", "..") or number > 2147483647:
        raise ValueError("Enter a valid GitHub pull request coordinate.")
    return f"{repo}#{number}"


def default_note(pr, condition):
    number = pr.rsplit("#", 1)[1]
    return {"approval": f"Approval on #{number}", "merge": f"Merge of #{number}",
            "change": f"Activity on #{number}"}[condition]


def is_default_note(note, pr, condition):
    """Whether a PR wait's note is the one HQ gives a wait without its own."""
    return bool(pr) and condition in CONDITIONS and note == default_note(pr, condition)


def until_label(deadline, now=None):
    """When a wait ends, as Herdr's sidebar says it: "9:00" today, "tomorrow 9:00", or
    "12/02/2026 9:00", on the Rex host's clock."""
    today = (now or datetime.now().astimezone()).date()
    clock = f"{deadline.hour}:{deadline.minute:02d}"
    days = (deadline.date() - today).days
    if days == 0:
        return clock
    if days == 1:
        return f"tomorrow {clock}"
    return f"{deadline:%m/%d/%Y} {clock}"


def presentation(row):
    if not row["until"]:
        return {"deadline_label": None, "calendar_time": None, "local_time": None, "until_label": None}
    deadline = datetime.fromtimestamp(row["until"]).astimezone()
    local_time = deadline.strftime("%Y-%m-%d %H:%M")
    return {
        "deadline_label": deadline.strftime("%a %b %d, %H:%M %Z"),
        "calendar_time": local_time if row["calendar"] else None,
        "local_time": local_time,
        "until_label": until_label(deadline),
    }


def time_deadline(seconds=None, when=None, now=None):
    now = datetime.now() if now is None else now
    current = int(now.timestamp())
    if when is not None:
        if seconds is not None:
            raise ValueError("Choose one time for this wait.")
        until, calendar = hq_time.parse(when, now)
        if until <= current:
            raise ValueError("That time has already passed in the Rex host's timezone.")
        return until, calendar
    if type(seconds) is not int or not 1 <= seconds <= hq_time.MAX_SECONDS:
        raise ValueError("Use a duration between one second and 31 days.")
    return current + seconds, False


def clock_fields(value):
    return {
        "year": value.year, "month": value.month, "day": value.day,
        "hour": value.hour, "minute": value.minute,
    }


def time_preview(data):
    now = datetime.now()
    context = {"host_time": clock_fields(now)}
    seconds, when = data.get("seconds"), data.get("when")
    if data.get("clock_only") is True and seconds is None and when is None:
        return context, 200
    try:
        until, calendar = time_deadline(seconds, when, now)
        return {
            **context,
            **presentation({"until": until, "calendar": calendar}),
            "deadline_time": clock_fields(datetime.fromtimestamp(until)),
        }, 200
    except (ValueError, OSError, OverflowError) as error:
        return {**context, "message": str(error)}, 409


class ConversationChanged(ValueError):
    pass


class WaitChanged(ValueError):
    pass


def save(db, address, note, *, seconds=None, when=None, pr=None, condition=None, manual=False,
         expected_agent=..., expected_wait=..., keep_time=False, link=None):
    """`link` is what the task waits on, such as a Slack thread, kept with the wait."""
    if not isinstance(note, str) or len(note) > 8192:
        raise ValueError("Enter a note of up to 8,192 characters.")
    note = note.strip()
    if type(manual) is not bool:
        raise ValueError("Choose whether to wait until cleared.")
    if type(keep_time) is not bool:
        raise ValueError("Choose whether to keep the saved timer.")
    calendar = False
    if keep_time:
        if (expected_wait is ... or expected_wait is None or not note or manual
                or seconds is not None or when is not None or pr is not None):
            raise ValueError("Keep the timer only when editing a saved timed wait.")
    elif manual:
        if pr is not None or seconds is not None or when is not None or not note:
            raise ValueError("A wait until cleared needs a note and has no timer or pull request.")
        until = 0
    elif pr is None:
        if not note:
            raise ValueError("Enter a note for this wait.")
        until, calendar = time_deadline(seconds, when)
    else:
        if not isinstance(condition, str) or condition not in CONDITIONS or seconds is not None or when is not None:
            raise ValueError("Choose approval, merge, or any change.")
        until = 0
        note = note or default_note(pr, condition)
    hq_task_attention.lock(db)
    agent = hq_task_attention.owner_id(db, address)
    if expected_agent is not ... and expected_agent != agent:
        raise ConversationChanged("This terminal changed conversations. Reopen Park task to save a wait.")
    if expected_wait is not ...:
        if agent is None:
            row = db.execute("""
                SELECT id, until, calendar FROM waits WHERE agent IS NULL AND session = ? AND block = ?
            """, address).fetchone()
        else:
            row = db.execute("SELECT id, until, calendar FROM waits WHERE agent = ?", (agent,)).fetchone()
        if expected_wait != (row[0] if row else None):
            raise WaitChanged("The wait changed. Reopen Park task to edit the current wait.")
        if keep_time:
            until, calendar = row[1], bool(row[2])
            if until <= int(datetime.now().timestamp()):
                raise ValueError("The timer already ended. Choose a new time or clear the wait.")
    db.execute("""
        INSERT INTO waits (session, block, note, until, id, pr, condition, calendar, agent, link)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT DO UPDATE SET
            note = excluded.note, until = excluded.until, id = excluded.id,
            pr = excluded.pr, condition = excluded.condition, calendar = excluded.calendar,
            link = excluded.link,
            baseline = CASE WHEN waits.pr = excluded.pr AND waits.result IS NULL
                            THEN waits.baseline ELSE NULL END,
            result = NULL, watch_error = NULL
    """, (*address, note, until, uuid4().hex, pr, condition, calendar, agent, link))


@dataclass(frozen=True)
class Pull:
    title: str
    state: str
    checks: str | None
    approvers: tuple
    requested: tuple
    head: str
    fingerprint: tuple

    @classmethod
    def parse(cls, raw, ignored):
        state = "MERGED" if raw["merged"] else raw["state"]
        if state not in ("OPEN", "CLOSED", "MERGED"):
            raise ValueError("Unknown pull request state.")
        reviews = raw["latestOpinionatedReviews"]
        if reviews["pageInfo"]["hasNextPage"]:
            # Partial opinionated reviews cannot establish a reliable approval baseline.
            raise ValueError("Too many current reviewers to determine pull request status.")
        approved = []
        requested = []
        for row in reviews["nodes"]:
            author = row.get("author") or {}
            login = author.get("login") or ""
            if row["state"] == "CHANGES_REQUESTED":
                requested.append((row.get("submittedAt") or "", row["id"], login))
            if row["state"] == "APPROVED" and hq_review.human_reviewer(author, ignored):
                approved.append(login)
        decision = raw["reviewDecision"]
        if decision != "APPROVED" and (decision is not None or requested):
            approved.clear()
        commits = raw["commits"]["nodes"]
        commit = commits[-1]["commit"] if commits else {}
        rollup = commit.get("statusCheckRollup") or {}
        checks = rollup.get("state")
        head = commit.get("oid", "")
        fingerprint = (state, decision, checks, head, raw["reviews"]["totalCount"],
                       raw["comments"]["totalCount"], raw["updatedAt"])
        return cls(raw["title"], state, checks, tuple(sorted(set(approved), key=str.casefold)),
                   tuple(sorted(requested)), head, fingerprint)

    def baseline(self):
        return {"fingerprint": self.fingerprint, "checks": self.checks, "head": self.head,
                "requested_at": max((row[0] for row in self.requested), default=""),
                "request_ids": [row[1] for row in self.requested]}


def result(key, condition, baseline, pull):
    label = f"PR #{key.rsplit('#', 1)[1]}"
    failed = ("FAILURE", "ERROR")
    if pull.state == "MERGED":
        if condition == "approval":
            if pull.approvers:
                return f"{label} was approved and merged", "success"
            return f"{label} merged without a human approval", "warning"
        return f"{label} merged", "success"
    if pull.state == "CLOSED":
        suffix = " without merging" if condition == "merge" else ""
        return f"{label} was closed{suffix}", "warning"
    if baseline is None or condition == "merge":
        return None
    if condition == "approval":
        if pull.approvers:
            names = " and ".join(pull.approvers[:2])
            if len(pull.approvers) > 2:
                names = f"{', '.join(pull.approvers[:2])} and {len(pull.approvers) - 2} others"
            return f"{label} approved by {names}", "success"
        for timestamp, review_id, login in reversed(pull.requested):
            if timestamp >= baseline["requested_at"] and review_id not in baseline["request_ids"]:
                text = f"{login} requested changes on {label}" if login else f"Changes requested on {label}"
                return text, "warning"
        if pull.checks in failed and (baseline["checks"] not in failed or baseline["head"] != pull.head):
            return f"{label}: checks failed", "warning"
    if condition == "change" and tuple(baseline["fingerprint"]) != pull.fingerprint:
        if baseline["checks"] != pull.checks:
            if pull.checks in failed:
                return f"{label}: checks failed", "warning"
            if pull.checks == "SUCCESS":
                return f"{label}: checks passed", "success"
        return f"{label} changed", "info"
    return None


def load_pulls(gh, keys, ignored):
    selections = []
    for i, key in enumerate(keys):
        repo, number = hq_review.coordinate(key)
        owner, name = repo.split("/")
        selections.append(
            f'p{i}: repository(owner: "{owner}", name: "{name}") {{ '
            f"pullRequest(number: {number}) {{ {FIELDS} }} }}"
        )
    query = "query CollieWatchedPulls { " + " ".join(selections) + " }"
    raw = json.loads(hq_review.read_command(
        [gh, "api", "graphql", "-f", f"query={query}"], hq_review.FEED_LIMIT,
        accept_partial=True,
    ))
    data = raw.get("data") or {}
    pulls = {}
    for i, key in enumerate(keys):
        try:
            item = (data.get(f"p{i}") or {}).get("pullRequest")
            if item is not None:
                pulls[key] = Pull.parse(item, ignored)
        except (AttributeError, TypeError, ValueError, KeyError):
            continue
    return pulls


def complete(db, wait, event, now, title=None):
    reason, level = event
    wait = db.execute("""
        UPDATE waits SET result = ?, watch_error = NULL
        WHERE id IN (SELECT id FROM active_waits WHERE id = ? AND result IS NULL)
        RETURNING *
    """, (reason, wait["id"])).fetchone()
    if wait is None:
        return
    agent = db.execute("SELECT id, title FROM agent_sessions WHERE id = ?", (wait["agent"],)).fetchone()
    parts = [reason]
    if title:
        parts.append(title)
    if wait["pr"] and wait["note"] != default_note(wait["pr"], wait["condition"]):
        parts.append(wait["note"])
    db.execute("""
        INSERT INTO wait_events (id, session, block, agent, pr, title, body, level, at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
    """, (wait["id"], wait["session"], wait["block"], agent["id"] if agent else None,
          wait["pr"], f'{agent["title"] if agent else "Terminal"} is ready',
          " · ".join(parts), level, now))


def timed_events(db, now=None):
    now = int(time.time()) if now is None else now
    waits = db.execute("""
        SELECT * FROM active_waits WHERE pr IS NULL AND result IS NULL AND until > 0 AND until <= ? ORDER BY until
    """, (now,)).fetchall()
    if not waits:
        return
    with db:
        for wait in waits:
            clock = datetime.fromtimestamp(wait["until"], tz=timezone.utc).astimezone().strftime("%H:%M")
            complete(db, wait, (f'{wait["note"]} · {clock}', "info"), now)
        trim(db)


def trim(db):
    db.execute("""
        DELETE FROM wait_events WHERE id IN (
            SELECT id FROM wait_events ORDER BY at DESC, rowid DESC LIMIT -1 OFFSET ?
        )
    """, (HISTORY_LIMIT,))


class Monitor:
    def __init__(self, open_db, executable):
        self.open_db = open_db
        self.executable = executable
        self.changed = threading.Event()

    def start(self):
        threading.Thread(target=self.timers, name="wait-timers", daemon=True).start()
        threading.Thread(target=self.run, name="wait-pulls", daemon=True).start()

    def timers(self):
        while True:
            try:
                with self.open_db() as db:
                    timed_events(db)
            except (OSError, sqlite3.Error):
                logging.exception("Could not update timed waits")
            time.sleep(1)

    def run(self):
        while True:
            self.changed.clear()
            try:
                self.poll()
            except (OSError, sqlite3.Error):
                logging.exception("Could not update pull request waits")
            self.changed.wait(POLL_SECONDS)

    def poll(self):
        with self.open_db() as db:
            # A wait that fired while its PR was open stays watched until the PR merges or closes.
            waits = db.execute("""
                SELECT id, pr FROM active_waits WHERE pr IS NOT NULL
                AND (result IS NULL OR json_extract(baseline, '$.fired_open'))
            """).fetchall()
        if not waits:
            return
        by_pr = defaultdict(list)
        for wait in waits:
            by_pr[wait["pr"]].append(wait["id"])
        keys = sorted(by_pr)
        try:
            github = self.executable("gh")
            ignored = hq_review.config().ignored
        except (OSError, ValueError):
            github = None
        for start in range(0, len(keys), BATCH_SIZE):
            batch = keys[start:start + BATCH_SIZE]
            try:
                pulls = load_pulls(github, batch, ignored) if github else {}
            except (OSError, ValueError, TypeError, AttributeError, subprocess.SubprocessError):
                pulls = {}
            now = int(time.time())
            with self.open_db() as db:
                db.execute("BEGIN IMMEDIATE")
                for key in batch:
                    for identifier in by_pr[key]:
                        self.observe(db, identifier, pulls.get(key), now)
                trim(db)

    @staticmethod
    def observe(db, identifier, pull, now):
        wait = db.execute("SELECT * FROM active_waits WHERE id = ?", (identifier,)).fetchone()
        if wait is None:
            return
        if wait["result"] is not None:
            # It fired on an approval or a change. Once the PR merges or closes there is nothing
            # left to return for, so the task stops reading as ready.
            if pull is not None and pull.state in ("MERGED", "CLOSED"):
                db.execute("DELETE FROM waits WHERE id = ? AND result IS NOT NULL", (identifier,))
            return
        if pull is None:
            if wait["watch_error"] is None:
                db.execute("UPDATE waits SET watch_error = ? WHERE id = ?",
                           ("GitHub status unavailable. This wait is still active.", identifier))
            return
        baseline = json.loads(wait["baseline"]) if wait["baseline"] else None
        if baseline and pull.fingerprint[-1] < baseline["fingerprint"][-1]:
            return
        event = result(wait["pr"], wait["condition"], baseline, pull)
        if event is not None:
            complete(db, wait, event, now, pull.title)
            if pull.state == "OPEN":
                db.execute("""
                    UPDATE waits SET baseline = json_set(baseline, '$.fired_open', json('true'))
                    WHERE id = ? AND baseline IS NOT NULL
                """, (identifier,))
        elif baseline is None or wait["watch_error"]:
            db.execute("UPDATE waits SET baseline = ?, watch_error = NULL WHERE id = ?",
                       (wait["baseline"] or json.dumps(pull.baseline()), identifier))
