"""Host notification history and Review feedback observation."""
from collections import Counter
import json
import time
from uuid import uuid4

from hq_wait import HISTORY_LIMIT


def post_review(db, now, title, body, level, pr=None):
    db.execute("""
        INSERT INTO review_events (id, pr, title, body, level, at)
        VALUES (?, ?, ?, ?, ?, ?)
    """, (uuid4().hex, pr, title, body[:300], level, now))


def post_question(db, identity, agent):
    inserted = db.execute("INSERT OR IGNORE INTO question_notices (question, agent) VALUES (?, ?)", (identity, agent))
    if not inserted.rowcount or not db.execute(
        "SELECT 1 FROM question_notices LIMIT 1 OFFSET ?", (HISTORY_LIMIT,)
    ).fetchone():
        return
    # A completed turn produces a bounded number of questions. Keep or retire
    # them together so even the oldest visible reply still has its first ID.
    batches = set()
    count = 0
    expired = []
    for row in db.execute("""
        SELECT n.question, n.agent, CASE WHEN q.kind = 'reply' THEN q.event_key END AS event_key
        FROM question_notices n JOIN questions q ON q.id = n.question
        ORDER BY q.created DESC, n.rowid DESC
    """):
        key = batch_key(row["agent"], row["event_key"])
        if key in batches:
            continue
        if count == HISTORY_LIMIT:
            expired.append((row["question"],))
        else:
            count += 1
            if key is not None:
                batches.add(key)
    db.executemany("DELETE FROM question_notices WHERE question = ?", expired)


def review_poll(db, config_key, login, reads, errors):
    now = int(time.time())
    db.execute("BEGIN IMMEDIATE")
    state = db.execute("SELECT * FROM review_alert_state WHERE id = 1").fetchone()
    viewer = login or (state["viewer"] if state and state["config"] == config_key else "")
    matching = state and state["config"] == config_key and state["viewer"] == viewer
    # An auth outage before the first successful poll can still have a recovery.
    same_config = state and state["config"] == config_key
    if not matching:
        db.execute("DELETE FROM review_alert_baselines")
    was_failing = bool(same_config and state["failing"])
    if errors and not was_failing:
        post_review(db, now, "Review feed failing", errors[0], "error")
    elif not errors and was_failing:
        post_review(db, now, "Review feed recovered", "GitHub pull requests are current again.", "success")

    previous = {row["repo"]: json.loads(row["pulls"])
                for row in db.execute("SELECT repo, pulls FROM review_alert_baselines")}
    seen = {row["pr"]: row["cutoff"] for row in db.execute(
        "SELECT pr, cutoff FROM review_seen WHERE recorded > ?", (now - 30 * 86400,))}
    for repo, rows in reads.items():
        prior = previous.get(repo)
        mine = {}
        for row in rows:
            if row["lane"] != "mine":
                continue
            key = row["key"]
            old = prior.get(key) if prior is not None else None
            feedback = row.get("feedback_times")
            if feedback is None:
                feedback = old["feedback"] if old else None
            decision = row["decision"]
            mine[key] = {"decision": decision, "feedback": feedback}
            if prior is None:
                continue  # Seed each repository on its first successful read.
            cutoff = seen.get(key, "")
            count = sum(timestamp > cutoff for timestamp in feedback or [])
            if old:
                news = False
                if feedback is not None and old["feedback"] is not None:
                    added = Counter(feedback) - Counter(old["feedback"])
                    news = any(timestamp > cutoff for timestamp in added)
                decision_changed = decision != old["decision"]
            else:
                news = count > 0
                decision_changed = True
            if decision_changed and decision == "APPROVED":
                headline, level = "Approved", "success"
            elif decision_changed and decision == "CHANGES_REQUESTED":
                headline, level = "Changes requested", "warning"
            elif news:
                headline, level = ("More feedback" if old else "New feedback"), "info"
            else:
                continue
            comments = f"{count} new comment{'s' if count != 1 else ''} · " if count else ""
            post_review(db, now, f"{headline}: {key}", comments + row["title"], level, key)
        if prior != mine:
            db.execute("""
                INSERT INTO review_alert_baselines (repo, pulls) VALUES (?, ?)
                ON CONFLICT(repo) DO UPDATE SET pulls = excluded.pulls
            """, (repo, json.dumps(mine)))
    db.execute("""
        INSERT INTO review_alert_state (id, config, viewer, failing) VALUES (1, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            config = excluded.config, viewer = excluded.viewer, failing = excluded.failing
        WHERE config != excluded.config OR viewer != excluded.viewer OR failing != excluded.failing
    """, (config_key, viewer, bool(errors)))
    db.execute("""
        DELETE FROM review_events WHERE id IN (
            SELECT id FROM review_events ORDER BY at DESC, rowid DESC LIMIT -1 OFFSET ?
        )
    """, (HISTORY_LIMIT,))


def reply_batch(event_key):
    """The reply a question card came from ("reply:<provider>:<conversation>:<revision>"), so
    the questions one reply asks share one notification; None for any other question."""
    parts = (event_key or "").split(":")
    return ":".join(parts[:4]) if len(parts) > 4 and parts[0] == "reply" else None


def batch_key(agent, event_key):
    batch = reply_batch(event_key)
    return (agent, batch) if batch else None


def alerts(db):
    result = []
    batches = {}
    # Each source can contribute at most one page to the merged history. Keep
    # those candidates through grouping so a reply stays whole at the cutoff.
    for row in db.execute("""
        WITH recent_waits AS (
            SELECT *, rowid AS position FROM wait_events ORDER BY at DESC, rowid DESC LIMIT :limit
        ), recent_reviews AS (
            SELECT *, rowid AS position FROM review_events ORDER BY at DESC, rowid DESC LIMIT :limit
        ), recent_briefs AS (
            SELECT *, rowid AS position FROM brief_events ORDER BY at DESC, rowid DESC LIMIT :limit
        )
        SELECT e.id, coalesce(a.session, e.session) AS session, coalesce(a.block, e.block) AS block,
            e.pr, e.title, e.body, e.level, e.at, e.dismissed, a.id AS agent,
            a.archived_at AS agent_archived_at, 'wait' AS source, e.position, NULL AS question, NULL AS day,
            NULL AS event_key
        FROM recent_waits e LEFT JOIN agent_sessions a ON a.id = e.agent
        UNION ALL
        SELECT id, NULL, NULL, pr, title, body, level, at, dismissed, NULL, NULL, 'review', position, NULL, NULL,
            NULL
        FROM recent_reviews
        UNION ALL
        SELECT n.question,
            CASE WHEN q.agent IS NULL OR a.id IS NOT NULL THEN coalesce(a.session, q.session) END,
            CASE WHEN q.agent IS NULL OR a.id IS NOT NULL THEN coalesce(a.block, q.block) END, NULL,
            CASE WHEN q.kind = 'approval' THEN 'Approval requested'
                ELSE 'Question from ' || coalesce(a.title, 'a Rex terminal') END,
            substr(q.body, 1, 300), 'warning', q.created, coalesce(n.dismissed, q.resolved),
            a.id, a.archived_at, 'agent', n.rowid, n.question, NULL,
            CASE WHEN q.kind = 'reply' THEN q.event_key END
        FROM question_notices n JOIN questions q ON q.id = n.question
            LEFT JOIN agent_sessions a ON a.id = n.agent
        WHERE q.pending_owner IS NULL
        UNION ALL
        SELECT id, session, block, NULL, title, body, level, at, dismissed, NULL, NULL, publication, position, NULL, day,
            NULL
        FROM recent_briefs
        ORDER BY at DESC, position DESC, source, id
    """, {"limit": HISTORY_LIMIT}):
        key = batch_key(row["agent"], row["event_key"])
        group = batches.get(key)
        if group is None and len(result) == HISTORY_LIMIT:
            continue
        event = dict(row)
        session, block = event.pop("session"), event.pop("block")
        event["target"] = {"session": session, "block": block} if session and block else None
        event.pop("position")
        event.pop("event_key")
        # The questions one reply asks are one notification, as one message would be:
        # "3 questions from <task>", the reply's first question, and how many more.
        if group is not None:
            group["questions"].insert(0, event)
            continue
        if key is not None:
            batches[key] = {"event": event, "questions": [event]}
        result.append(event)
    for group in batches.values():
        questions = group["questions"]
        if len(questions) < 2:
            continue
        event = group["event"]
        outstanding = [item for item in questions if item["dismissed"] is None]
        relevant = outstanding or questions
        first = relevant[0]
        count = len(relevant)
        name = first["title"].removeprefix("Question from ")
        # Keep the first notice's ID while a brief adds questions or the user answers them.
        event["id"] = questions[0]["id"]
        event["title"] = f"{count} questions from {name}" if count > 1 else first["title"]
        event["body"] = f"{first['body'][:240]} · and {count - 1} more" if count > 1 else first["body"]
        event["question"] = first["question"]
        event["dismissed"] = None if outstanding else max(item["dismissed"] for item in questions)
    return result


def dismiss(db, notification=None):
    now = int(time.time())
    if notification is None:
        db.execute("UPDATE wait_events SET dismissed = ? WHERE dismissed IS NULL", (now,))
        db.execute("UPDATE review_events SET dismissed = ? WHERE dismissed IS NULL", (now,))
        db.execute("UPDATE brief_events SET dismissed = ? WHERE dismissed IS NULL", (now,))
        db.execute("""
            UPDATE question_notices SET dismissed = ? WHERE dismissed IS NULL
            AND EXISTS (SELECT 1 FROM questions q WHERE q.id = question_notices.question AND q.resolved IS NULL)
        """, (now,))
    else:
        params = (now, notification)
        db.execute("UPDATE wait_events SET dismissed = ? WHERE id = ? AND dismissed IS NULL", params)
        db.execute("UPDATE review_events SET dismissed = ? WHERE id = ? AND dismissed IS NULL", params)
        db.execute("UPDATE brief_events SET dismissed = ? WHERE id = ? AND dismissed IS NULL", params)
        db.execute("""
            UPDATE question_notices SET dismissed = ? WHERE question = ? AND dismissed IS NULL
            AND EXISTS (SELECT 1 FROM questions q WHERE q.id = question_notices.question AND q.resolved IS NULL)
        """, params)
        # A notification for a reply's questions stands for all of them.
        source = db.execute("SELECT agent, event_key FROM questions WHERE id = ? AND kind = 'reply'",
                            (notification,)).fetchone()
        if source and (batch := reply_batch(source["event_key"])):
            db.execute("""
                UPDATE question_notices SET dismissed = ? WHERE dismissed IS NULL AND question IN (
                    SELECT q.id FROM questions q WHERE q.resolved IS NULL AND q.agent IS ? AND q.kind = 'reply'
                        AND substr(q.event_key, 1, ?) = ?)
            """, (now, source["agent"], len(batch) + 1, batch + ":"))
