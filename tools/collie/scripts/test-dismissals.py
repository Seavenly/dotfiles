#!/usr/bin/env python3
"""Check that requests dismissed from Collie are kept as examples: where each came from, what
it said, and the turn its parser or brief read, listed by `collie-hq dismissals`."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_dismissals  # noqa: E402

AGENT = "a" * 32
CONVERSATION = "11111111-2222-3333-4444-555555555555"
ADDRESS = ("session:s", "block:b")


def record(kind, **fields):
    return json.dumps({"type": kind, **fields})


def main():
    assert hq_dismissals.source("reply", "reply:claude:c:4:0") == "reply"
    assert hq_dismissals.source("reply", "reply:claude:c:4:brief:ab") == "brief"
    assert hq_dismissals.source("approval", "claude:c:permission:1") == "approval"
    assert hq_dismissals.source("question", "manual:abc") == "ask"
    assert hq_dismissals.source("question", "claude:c:tool:1") == "tool"
    print("PASS a dismissed request says whether a brief, the reply parser, a tool or an ask made it")

    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        transcript = root / "conversation.jsonl"
        transcript.write_text("\n".join([
            record("user", message={"content": "Tidy the cache module."}),
            record("assistant", message={"id": "m1", "content": [
                {"type": "text", "text": "Done. I kept the old key format; tell me if you want it migrated."}],
                "stop_reason": "end_turn"}),
        ]) + "\n")
        with host["open_db"](root) as db:
            db.execute("""
                INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                VALUES (?, 'claude', ?, ?, ?, '/work/app', 'Cache tidy')
            """, (AGENT, CONVERSATION, *ADDRESS))
            db.execute("""
                INSERT INTO turn_brief_jobs (agent, provider, conversation, session, block,
                    transcript, revision, requested) VALUES (?, 'claude', ?, ?, ?, ?, 3, 0)
            """, (AGENT, CONVERSATION, *ADDRESS, str(transcript)))
            db.execute("""
                INSERT INTO turn_briefs VALUES (?, 'm1', 3, 'The cache is tidy.', '[]', ?, 1764600000, 0.001)
            """, (AGENT, json.dumps([{"question": "Migrate the keys now?"}])))
        with host["open_db"](root) as db:
            brief = host["question"](db, "Migrate the keys now?", "reply:claude:x:3:brief:f1", kind="reply",
                                     address=ADDRESS)
            parsed = host["question"](db, "Tell me if you want it migrated?", "reply:claude:x:3:0", kind="reply",
                                      address=ADDRESS)
            tool = host["question"](db, "Which region?", "claude:x:tool:1", address=ADDRESS)
            for question in (brief, parsed, tool):
                db.execute("UPDATE questions SET resolved = 1 WHERE id = ?", (question,))
                hq_dismissals.record(db, question)
        with host["open_db"](root) as db:
            items = {item["question"]: item for item in hq_dismissals.listed(db)}
            briefs = hq_dismissals.listed(db, origin="brief")
        assert [item["source"] for item in (items[brief], items[parsed], items[tool])] == ["brief", "reply", "tool"]
        assert items[brief]["title"] == "Cache tidy" and items[brief]["brief"]["asks"][0]["question"].startswith("Migrate")
        assert "kept the old key format" in items[brief]["turn"] and "Tidy the cache module" in items[parsed]["turn"]
        assert items[tool]["turn"] is None and [item["question"] for item in briefs] == [brief]
        print("PASS a dismissed reply card keeps the turn it was read from, and a brief's card its brief")

        env = dict(os.environ, COLLIE_HQ_STATE=str(root), XDG_CONFIG_HOME=str(root / "config"))
        output = subprocess.run([sys.executable, str(SCRIPTS / "hq-host.py"), "dismissals", "--source", "reply"],
                                env=env, capture_output=True, text=True, check=True).stdout
        assert "## Tell me if you want it migrated?" in output and "reply · Cache tidy" in output, output
        assert "Which region?" not in output and "kept the old key format" in output
        print("PASS collie-hq dismissals lists them, with the turn each was read from")


if __name__ == "__main__":
    main()
