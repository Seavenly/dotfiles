#!/usr/bin/env python3
"""Check `collie-hq session`: a session reference resolves by ID, prefix or conversation, and
describes what HQ knows about the session."""
from pathlib import Path
import runpy
import sys
import tempfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_session_ref as ref  # noqa: E402
import hq_task_links  # noqa: E402


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        first, second = "ab12cd" + "0" * 26, "ab12ce" + "1" * 26
        with host["open_db"](root) as db:
            for id_, conversation, title in ((first, "11111111-2222-3333-4444-555555555555", "Cache expiry"),
                                             (second, "66666666-7777-8888-9999-000000000000", "Other task")):
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                    VALUES (?, 'claude', ?, 'session:s', ?, '/work/app', ?)
                """, (id_, conversation, f"block:{id_[:6]}", title))
            db.execute("INSERT INTO review_links VALUES ('owner/app#12', ?)", (first,))
            db.execute("INSERT INTO agent_standing VALUES (?, 'Halfway through the eviction rewrite.', "
                       "'[\"Kept the old key format.\"]', 1764600000)", (first,))
            hq_task_links.add(db, first, "https://example.slack.com/archives/C0123/p1764600000123456", "Thread")
            host["save_agent_wait"](db, ("session:s", "block:" + first[:6]), "API sign-off", manual=True)

        with host["open_db"](root) as db:
            for reference in (first, first[:7], "11111111-2222-3333-4444-555555555555", f"  {first.upper()} "):
                assert ref.resolve(db, reference)["id"] == first, reference
            for missing in ("ab12c0", "ab12"):
                try:
                    ref.resolve(db, missing)
                except ValueError as error:
                    assert "No Collie" in str(error), error
                else:
                    raise AssertionError(f"{missing!r} resolved")
            db.execute("UPDATE agent_sessions SET id = ? WHERE id = ?", ("ab12cd" + "2" * 26, second))
            try:
                ref.resolve(db, "ab12cd")
            except ValueError as error:
                assert "matches 2 sessions" in str(error), error
            else:
                raise AssertionError("an ambiguous prefix resolved")
            print("PASS a reference resolves by session ID, prefix or conversation, and refuses an ambiguous one")

            info = ref.describe(db, first, epics=[{"key": "EPIC-1", "title": "Cache work"}])
            assert info["reference"] == f"collie-hq session {first}" and info["state"] == "live"
            assert info["pull_requests"] == ["owner/app#12"] and info["links"][0]["title"] == "Thread"
            assert info["wait"]["note"] == "API sign-off" and info["wait"]["until"] is None
            assert info["where_it_stands"]["decisions"] == ["Kept the old key format."]
            text = ref.markdown(info)
            for expected in ("# Cache expiry", "Claude conversation: 11111111-2222-3333-4444-555555555555",
                             "Pull requests: owner/app#12", "Link: Thread", "Epic: EPIC-1 · Cache work",
                             "Waiting on: API sign-off · until cleared", "Halfway through the eviction rewrite.",
                             "Decided: Kept the old key format."):
                assert expected in text, (expected, text)
            print("PASS a session's description gives its conversation, PRs, links, epic, wait and standing")


if __name__ == "__main__":
    main()
