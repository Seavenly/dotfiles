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
        assert grouped["question"] == asked[0] and grouped["id"] in asked and grouped["dismissed"] is None
        assert {alert["id"] for alert in alerts} >= {later, asked_by_tool}
        print("PASS one reply's questions are one notification; other replies and tools keep their own")

        with host["open_db"](root) as db:
            hq_notifications.dismiss(db, grouped["id"])
        with host["open_db"](root) as db:
            alerts = agent_alerts(db)
            open_notices = {row["question"] for row in db.execute(
                "SELECT question FROM question_notices WHERE dismissed IS NULL")}
        assert not open_notices & set(asked) and {later, asked_by_tool} <= open_notices, open_notices
        grouped = next(alert for alert in alerts if alert["title"].startswith("3 questions"))
        assert grouped["dismissed"] is not None
        print("PASS dismissing a reply's notification dismisses each of its questions, and only those")


if __name__ == "__main__":
    main()
