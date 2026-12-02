#!/usr/bin/env python3
"""Check that the questions one agent reply asks are one notification, that other questions
stay one each, and that dismissing the reply's notification dismisses its questions."""
from pathlib import Path
import runpy
import sys
import tempfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_notifications  # noqa: E402

AGENT = "a" * 32
ADDRESS = ("session:s", "block:b")


def agent_alerts(db):
    return [alert for alert in hq_notifications.alerts(db) if alert["source"] == "agent"]


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        with host["open_db"](root) as db:
            db.execute("""
                INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                VALUES (?, 'claude', 'conversation-1', ?, ?, '/work/app', 'Cache expiry')
            """, (AGENT, *ADDRESS))
        with host["open_db"](root) as db:
            prefix = "reply:claude:conversation-1:4:"
            asked = [host["question"](db, body, prefix + str(index), kind="reply", notify=True, address=ADDRESS)
                     for index, body in enumerate(("Keep the old key format?", "Expire after an hour?",
                                                   "Who owns the cache?"))]
            later = host["question"](db, "Ship it now?", "reply:claude:conversation-1:5:0", kind="reply",
                                     notify=True, address=ADDRESS)
            asked_by_tool = host["question"](db, "Which region?", "claude:conversation-1:tool:1", notify=True,
                                             address=ADDRESS)
        with host["open_db"](root) as db:
            alerts = agent_alerts(db)
        titles = sorted(alert["title"] for alert in alerts)
        assert titles == ["3 questions from Cache expiry", "Question from Cache expiry",
                          "Question from Cache expiry"], titles
        grouped = next(alert for alert in alerts if alert["title"].startswith("3 questions"))
        assert grouped["body"] == "Keep the old key format? · and 2 more", grouped["body"]
        assert grouped["question"] == grouped["id"] == asked[0] and grouped["dismissed"] is None
        assert {alert["id"] for alert in alerts} >= {later, asked_by_tool}
        print("PASS one reply's questions are one notification; other replies and tools keep their own")

        with host["open_db"](root) as db:
            db.execute("UPDATE questions SET resolved = 1 WHERE id = ?", (asked[0],))
            remaining = next(alert for alert in agent_alerts(db) if alert["id"] == grouped["id"])
            assert remaining["question"] == asked[1] and remaining["dismissed"] is None, remaining
            assert remaining["title"] == "2 questions from Cache expiry", remaining
            assert remaining["body"] == "Expire after an hour? · and 1 more", remaining
            db.execute("UPDATE questions SET resolved = 1 WHERE id = ?", (asked[1],))
            remaining = next(alert for alert in agent_alerts(db) if alert["id"] == grouped["id"])
            assert remaining["question"] == asked[2] and remaining["dismissed"] is None, remaining
            assert remaining["title"] == "Question from Cache expiry", remaining
            assert remaining["body"] == "Who owns the cache?", remaining
            print("PASS a partially answered group keeps its ID and opens the next outstanding question")

        with host["open_db"](root) as db:
            hq_notifications.dismiss(db, grouped["id"])
        with host["open_db"](root) as db:
            alerts = agent_alerts(db)
            open_notices = {row["question"] for row in db.execute(
                """SELECT n.question FROM question_notices n JOIN questions q ON q.id = n.question
                WHERE n.dismissed IS NULL AND q.resolved IS NULL""")}
        assert not open_notices & set(asked) and {later, asked_by_tool} <= open_notices, open_notices
        grouped = next(alert for alert in alerts if alert["title"].startswith("3 questions"))
        assert grouped["dismissed"] is not None
        print("PASS dismissing a reply's notification dismisses each of its questions, and only those")


def verify_brief_enrichment():
    job = dict(agent=AGENT, provider="claude", conversation="conversation-1",
               session=ADDRESS[0], block=ADDRESS[1])
    with tempfile.TemporaryDirectory() as directory, host["open_db"](Path(directory)) as db:
        db.execute("""
            INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
            VALUES (?, 'claude', 'conversation-1', ?, ?, '/work/app', 'Cache expiry')
        """, (AGENT, *ADDRESS))
        for revision, disposition in enumerate(("open", "resolved", "dismissed"), 1):
            job["revision"] = revision
            db.execute("""
                INSERT INTO agent_activity (agent, phase, revision) VALUES (?, 'working', ?)
                ON CONFLICT(agent) DO UPDATE SET phase = excluded.phase, revision = excluded.revision
            """, (AGENT, revision - 1))
            host["finish_agent_turn"](db, "claude", "conversation-1", ADDRESS, interrupted=False,
                                      reply="❓ Q1: Keep the old key format?")
            original = db.execute("SELECT id FROM questions ORDER BY rowid DESC LIMIT 1").fetchone()["id"]
            if disposition == "resolved":
                db.execute("UPDATE questions SET resolved = 1 WHERE id = ?", (original,))
            elif disposition == "dismissed":
                hq_notifications.dismiss(db, original)
            ask = dict(ref="q1", question="Keep the existing key format?", context="Migration risk.",
                       options=[], recommended="")
            brief = {"asks": [ask]}
            host["land_turn_brief"](db, job, brief)
            row = db.execute("""
                SELECT q.body, q.resolved, d.value AS details, n.dismissed FROM questions q
                JOIN question_notices n ON n.question = q.id
                LEFT JOIN question_details d ON d.question = q.id WHERE q.id = ?
            """, (original,)).fetchone()
            assert row["body"] == "q1: Keep the existing key format?", dict(row)
            assert "Migration risk." in row["details"], dict(row)
            assert (row["resolved"] is not None) == (disposition == "resolved"), dict(row)
            assert (row["dismissed"] is not None) == (disposition == "dismissed"), dict(row)
            prefix = f"reply:claude:conversation-1:{revision}:"
            assert db.execute("SELECT count(*) FROM questions WHERE event_key LIKE ?", (prefix + "%",)).fetchone()[0] == 1
            if disposition == "open":
                assert any(alert["question"] == original and alert["dismissed"] is None
                           for alert in agent_alerts(db))
                missing = dict(ask, ref="Q2", question="Can we delete the fallback?")
                host["land_turn_brief"](db, job, {"asks": [missing]})
                host["land_turn_brief"](db, job, {"asks": [missing]})
                notice = db.execute("""
                    SELECT q.resolved, n.dismissed FROM questions q JOIN question_notices n ON n.question = q.id
                    WHERE q.event_key LIKE ? AND q.id != ?
                """, (prefix + "%", original)).fetchall()
                assert [tuple(item) for item in notice] == [(None, None)], notice
                grouped = next(alert for alert in agent_alerts(db) if alert["id"] == original)
                assert grouped["title"] == "2 questions from Cache expiry", grouped
                assert db.execute("SELECT resolved FROM questions WHERE id = ?",
                                  (original,)).fetchone()[0] is None
            if disposition == "dismissed":
                missing = dict(ask, ref="Q2", question="Can we delete the fallback?")
                host["land_turn_brief"](db, job, {"asks": [missing]})
                reopened = next(alert for alert in agent_alerts(db) if alert["id"] == original)
                assert reopened["question"] != original and reopened["dismissed"] is None, reopened
                assert reopened["body"] == "Q2: Can we delete the fallback?", reopened
    print("PASS turn brief enrichment retains the original card, notice and disposition and alerts for new asks")


def verify_history_keeps_reply_together():
    with tempfile.TemporaryDirectory() as directory, host["open_db"](Path(directory)) as db:
        db.execute("""
            INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
            VALUES (?, 'claude', 'conversation-1', ?, ?, '/work/app', 'Cache expiry')
        """, (AGENT, *ADDRESS))
        questions = [host["question"](db, text, f"reply:claude:conversation-1:1:{index}",
                                      kind="reply", notify=True, address=ADDRESS)
                     for index, text in enumerate(("Keep the key?", "Set an expiry?", "Add a test?"))]
        db.execute("UPDATE questions SET created = 1000")
        db.executemany("""
            INSERT INTO review_events (id, title, body, level, at) VALUES (?, 'PR update', '', 'info', ?)
        """, [(f"review-{index}", 1001 if index else 999)
              for index in range(hq_notifications.HISTORY_LIMIT - 1)])
        history = hq_notifications.alerts(db)
        replies = [event for event in history if event["source"] == "agent"]
        assert len(history) == hq_notifications.HISTORY_LIMIT
        assert history[-1]["id"] == "review-0"
        assert len(replies) == 1 and replies[0]["id"] == questions[0], replies
        assert replies[0]["question"] == questions[0]
        assert replies[0]["title"] == "3 questions from Cache expiry"
        assert replies[0]["body"] == "Keep the key? · and 2 more"
    print("PASS a reply keeps its whole group and first request at the notification history boundary")


def verify_agent_history_counts_replies():
    with tempfile.TemporaryDirectory() as directory, host["open_db"](Path(directory)) as db:
        db.execute("""
            INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
            VALUES (?, 'codex', 'conversation-1', ?, ?, '/work/app', 'Cache expiry')
        """, (AGENT, *ADDRESS))
        reply = [host["question"](db, text, f"reply:codex:conversation-1:1:{index}",
                                  kind="reply", notify=True, address=ADDRESS)
                 for index, text in enumerate(("Keep the key?", "Set an expiry?", "Add a test?"))]
        for index in range(hq_notifications.HISTORY_LIMIT - 1):
            host["question"](db, f"Approve operation {index}?", f"codex:fixture:{index}",
                             kind="approval", notify=True, address=ADDRESS)
        history = agent_alerts(db)
        assert len(history) == hq_notifications.HISTORY_LIMIT
        assert history[-1]["id"] == history[-1]["question"] == reply[0], history[-1]
        assert history[-1]["title"] == "3 questions from Cache expiry", history[-1]
        assert history[-1]["body"] == "Keep the key? · and 2 more", history[-1]
        hq_notifications.dismiss(db, reply[0])
        assert agent_alerts(db)[-1]["dismissed"] is not None
        host["question"](db, "Approve the latest operation?", "codex:fixture:latest",
                         kind="approval", notify=True, address=ADDRESS)
        assert len(agent_alerts(db)) == hq_notifications.HISTORY_LIMIT
        assert not set(reply) & {row["question"] for row in db.execute("SELECT question FROM question_notices")}
        kept = db.execute("SELECT count(*) FROM questions WHERE event_key LIKE 'reply:%'").fetchone()[0]
        assert kept == len(reply), "Retiring an alert must keep its original requests"
    print("PASS agent-only history keeps complete replies and evicts a reply as one card")


if __name__ == "__main__":
    main()
    verify_brief_enrichment()
    verify_history_keeps_reply_together()
    verify_agent_history_counts_replies()
