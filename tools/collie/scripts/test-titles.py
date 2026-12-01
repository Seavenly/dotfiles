#!/usr/bin/env python3
"""Check that a session takes its Claude conversation's own title while nobody has named it,
and keeps a name given by the user or its launch."""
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


def session(db, id_, title, cwd="/work/ffs-app", **flags):
    db.execute("""
        INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, title_user_set, title_auto)
        VALUES (?, 'claude', ?, 'session:s', ?, ?, ?, ?, ?)
    """, (id_, f"conversation-{id_}", f"block:{id_}", cwd, title, flags.get("user", 0), flags.get("auto", 0)))


def title_of(db, id_):
    return db.execute("SELECT title, title_auto FROM agent_sessions WHERE id = ?", (id_,)).fetchone()


def main():
    text = records(
        {"type": "user", "message": {"content": "ai-title\" in a prompt is not a title"}},
        {"type": "ai-title", "aiTitle": "First idea"},
        {"type": "ai-title", "aiTitle": "  Cache   expiry fix "},
    ) + "\nnot json -title\"\n"
    assert hq_titles.from_transcript(text) == "Cache expiry fix"
    renamed = text + "\n" + records({"type": "custom-title", "customTitle": "Expiry"},
                                    {"type": "ai-title", "aiTitle": "Later idea"})
    assert hq_titles.from_transcript(renamed) == "Expiry"
    assert hq_titles.from_transcript(records({"type": "ai-title", "aiTitle": "bad\x07bell"})) is None
    assert hq_titles.from_transcript(records({"type": "ai-title", "aiTitle": "x" * 400})) == "x" * 128
    print("PASS a transcript's latest title is read, a /rename over Claude's own")

    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        transcript = root / "conversation.jsonl"
        transcript.write_text(text)
        assert hq_titles.read(transcript) == "Cache expiry fix" and hq_titles.read(root / "missing") is None
        with host["open_db"](root) as db:
            session(db, "a" * 32, "Claude · ffs-app")
            session(db, "b" * 32, "Renamed by me", user=1)
            session(db, "c" * 32, "Review owner/repo#7")
            session(db, "d" * 32, "Older Claude title", auto=1)
            for id_ in ("a", "b", "c", "d"):
                hq_titles.follow(db, "claude", f"conversation-{id_ * 32}", "Cache expiry fix")
            assert tuple(title_of(db, "a" * 32)) == ("Cache expiry fix", 1)
            assert title_of(db, "b" * 32)["title"] == "Renamed by me"
            assert title_of(db, "c" * 32)["title"] == "Review owner/repo#7"
            assert title_of(db, "d" * 32)["title"] == "Cache expiry fix"
            assert not hq_titles.follow(db, "claude", "conversation-" + "a" * 32, None)
            host["rename_agent"](db, "a" * 32, "My name")
            hq_titles.follow(db, "claude", "conversation-" + "a" * 32, "Another Claude title")
            assert title_of(db, "a" * 32)["title"] == "My name"
        print("PASS a session follows Claude's title until the user or its launch names it")


if __name__ == "__main__":
    main()
