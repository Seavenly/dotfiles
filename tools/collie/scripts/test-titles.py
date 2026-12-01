#!/usr/bin/env python3
"""Check how a session takes its conversation's names: the latest name someone chose (in
Collie, or with /rename in Claude) wins, and suggested names (Claude's own, Codex's thread
name) apply only while nobody has chosen one."""
import json
from pathlib import Path
import runpy
import sys
import tempfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_titles  # noqa: E402


def records(*items):
    return "\n".join(json.dumps(item) for item in items)


def session(db, id_, title, provider="claude", cwd="/work/ffs-app", user=0, auto=0):
    db.execute("""
        INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, title_user_set, title_auto)
        VALUES (?, ?, ?, 'session:s', ?, ?, ?, ?, ?)
    """, (id_, provider, f"conversation-{id_}", f"block:{id_}", cwd, title, user, auto))
    return f"conversation-{id_}"


def title_of(db, id_):
    return db.execute("SELECT title FROM agent_sessions WHERE id = ?", (id_,)).fetchone()["title"]


def verify_reading(root):
    text = records(
        {"type": "user", "message": {"content": 'ai-title" in a prompt is not a title'}},
        {"type": "ai-title", "aiTitle": "First idea"},
        {"type": "ai-title", "aiTitle": "  Cache   expiry fix "},
    ) + "\nnot json -title\"\n"
    assert hq_titles.from_transcript(text) == (None, "Cache expiry fix")
    renamed = text + "\n" + records({"type": "custom-title", "customTitle": "Expiry"},
                                    {"type": "ai-title", "aiTitle": "Later idea"})
    assert hq_titles.from_transcript(renamed) == ("Expiry", "Later idea")
    assert hq_titles.from_transcript(records({"type": "ai-title", "aiTitle": "bad\x07bell"})) == (None, None)
    transcript = root / "conversation.jsonl"
    transcript.write_text(renamed)
    assert hq_titles.claude_names(transcript) == ("Expiry", "Later idea")
    assert hq_titles.claude_names(root / "missing") == (None, None)
    codex = root / "codex"
    codex.mkdir()
    (codex / "session_index.jsonl").write_text(records(
        {"id": "thread-1", "thread_name": "Old name"},
        {"id": "thread-2", "thread_name": "Another thread"},
        {"id": "thread-1", "thread_name": "Payments retry"},
    ) + "\n")
    assert hq_titles.codex_name(codex, "thread-1") == "Payments retry"
    assert hq_titles.codex_name(codex, "thread-9") is None
    assert hq_titles.codex_name(root / "nowhere", "thread-1") is None
    print("PASS chosen and suggested names are read from Claude transcripts and Codex's index")


def verify_precedence(root):
    with host["open_db"](root) as db:
        unnamed = session(db, "a" * 32, "Claude · ffs-app")
        mine = session(db, "b" * 32, "Renamed by me", user=1)
        launched = session(db, "c" * 32, "Review owner/repo#7")
        hq_titles.follow(db, "claude", unnamed, suggested="Cache expiry fix")
        hq_titles.follow(db, "claude", mine, suggested="Cache expiry fix")
        hq_titles.follow(db, "claude", launched, suggested="Cache expiry fix")
        assert title_of(db, "a" * 32) == "Cache expiry fix"
        assert title_of(db, "b" * 32) == "Renamed by me"
        assert title_of(db, "c" * 32) == "Review owner/repo#7"
        hq_titles.follow(db, "claude", unnamed, suggested="Cache expiry and eviction")
        assert title_of(db, "a" * 32) == "Cache expiry and eviction"
        print("PASS Claude's suggested name applies only while nobody has chosen one, and keeps up")

        hq_titles.follow(db, "claude", launched, chosen="Expiry review")
        assert title_of(db, "c" * 32) == "Expiry review"
        hq_titles.follow(db, "claude", launched, chosen="Expiry review", suggested="Something else")
        assert title_of(db, "c" * 32) == "Expiry review"
        host["rename_agent"](db, "c" * 32, "Named in Collie")
        hq_titles.follow(db, "claude", launched, chosen="Expiry review", suggested="Something else")
        assert title_of(db, "c" * 32) == "Named in Collie"
        hq_titles.follow(db, "claude", launched, chosen="Renamed again in Claude")
        assert title_of(db, "c" * 32) == "Renamed again in Claude"
        print("PASS the latest chosen name wins, between /rename in Claude and a rename in Collie")

        hq_titles.follow(db, "claude", mine, chosen="Chosen before HQ saw it")
        assert title_of(db, "b" * 32) == "Renamed by me"
        hq_titles.follow(db, "claude", mine, chosen="Chosen afterwards")
        assert title_of(db, "b" * 32) == "Chosen afterwards"
        print("PASS a name chosen in Claude before HQ saw it doesn't undo one chosen in Collie")

        codex = session(db, "d" * 32, "Codex · ffs-app", provider="codex")
        hq_titles.follow(db, "codex", codex, suggested="Payments retry")
        assert title_of(db, "d" * 32) == "Payments retry"
        host["rename_agent"](db, "d" * 32, "Mine")
        hq_titles.follow(db, "codex", codex, suggested="Payments retry, renamed")
        assert title_of(db, "d" * 32) == "Mine"
        print("PASS Codex's thread name names an unnamed session, and a rename in Collie stays")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        verify_reading(root)
        verify_precedence(root / "state")
