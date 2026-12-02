#!/usr/bin/env python3
"""Check `collie-hq session`: a session reference resolves by ID, prefix or conversation, and
describes what HQ knows about the session."""
from pathlib import Path
import runpy
import sys
import tempfile
from types import SimpleNamespace

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_session_ref as ref  # noqa: E402
import hq_reports  # noqa: E402
import hq_task_links  # noqa: E402
import hq_wait  # noqa: E402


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

            info = ref.describe(root, db, first, epics=[{"key": "EPIC-1", "title": "Cache work"}])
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

            brief_agent = "ab12cd" + "2" * 26
            db.execute("""
                INSERT INTO turn_briefs (agent, reply, revision, standing, decisions, asks, written)
                VALUES (?, 'reply-3', 3, 'Ready for QA.', '["Retained compatibility."]', '[]', 1764600001)
            """, (brief_agent,))
            attention, _ = host["agent_attention"](db, SimpleNamespace(current=lambda **_: ()),
                                                   1764600001, live=True)
            app = next(agent for agent in attention if agent["id"] == brief_agent)["standing"]
            info = ref.describe(root, db, brief_agent)
            assert app["summary"] == "Ready for QA." and app["source"] == "brief"
            assert info["where_it_stands"]["summary"] == app["summary"], info
            assert info["where_it_stands"]["decisions"] == app["decisions"], info
            assert info["where_it_stands"]["source"] == "brief", info
            db.execute("INSERT INTO agent_last_reply VALUES (?, 'QA passed.', 1764600002)", (brief_agent,))
            info = ref.describe(root, db, brief_agent)
            assert info["where_it_stands"]["summary"] == "QA passed.", info
            assert "## Last reply" in ref.markdown(info)
            print("PASS the CLI and Inspector both show the current brief and decisions")

        address = ("session:s", f"block:{first[:6]}")
        with host["open_db"](root) as db:
            unpublished = hq_reports.directory(root, db, address)
            assert ref.describe(root, db, first)["report"] is None
            (unpublished / "index.html").write_text("<p>The QA checklist</p>")
            waiting = db.execute("SELECT id FROM waits WHERE agent = ?", (first,)).fetchone()
            hq_wait.complete(db, waiting, ("QA approved the change", "success"), 1764600003)
            info = ref.describe(root, db, first)
            assert info["report"]["url"] == hq_reports.terminal_url(unpublished.name), info
            assert info["wait"]["result"] == "QA approved the change", info
            assert "- Wait complete: QA approved the change" in ref.markdown(info)
            assert "- Task report: collie://report/" in ref.markdown(info)
            assert ref.describe(root, db, brief_agent)["report"] is None
            print("PASS the session handoff links its published report and reports a completed wait")


if __name__ == "__main__":
    main()
