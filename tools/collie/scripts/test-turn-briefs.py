#!/usr/bin/env python3
"""Check turn briefs' transcript reading, output parsing and cards without a model call."""
import json
import os
import runpy
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hq_turn_briefs as briefs  # noqa: E402


def record(kind, **fields):
    return json.dumps({"type": kind, **fields})


def verify_read_turn():
    lines = [
        "partial line cut off by the tail",
        record("user", message={"content": "Fix the cache and tell me what you decided."}),
        record("user", message={"content": "<system-reminder>not the engineer</system-reminder>"}),
        record("assistant", message={"id": "m1", "content": [
            {"type": "text", "text": "Looking at the cache."},
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "rg cache   src"}},
        ], "stop_reason": "tool_use"}),
        record("user", message={"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "x"}]}),
        record("assistant", isSidechain=True, message={"id": "side", "content": [
            {"type": "text", "text": "A subagent's words stay out."}], "stop_reason": "end_turn"}),
        record("assistant", message={"id": "m2", "content": [
            {"type": "text", "text": "I kept the old key format. Should I migrate it?"}], "stop_reason": "end_turn"}),
    ]
    reply, recent = briefs.read_turn("\n".join(lines))
    assert reply == "m2", reply
    assert recent == [
        ("Engineer", "Fix the cache and tell me what you decided."),
        ("Agent", "Looking at the cache."),
        ("Agent ran", "Bash: rg cache src"),
        ("Agent", "I kept the old key format. Should I migrate it?"),
    ], recent
    text = briefs.excerpt(recent, limit=80)
    assert text.endswith("[Agent] I kept the old key format. Should I migrate it?") and "[Engineer]" not in text, text
    print("PASS turn briefs read prompts, replies and tools, skipping notes, results and subagents")


def verify_parse_and_cards():
    raw = json.dumps({"is_error": False, "total_cost_usd": 0.001, "structured_output": {
        "standing": "  The cache   fix is in.  ",
        "decisions": ["Kept the old key format instead of migrating.", "", 3],
        "asks": [
            {"ref": "Q1", "question": "Migrate the keys now?", "context": "Old keys still work.",
             "options": [{"ref": "a", "text": "Now"}, {"ref": "b", "text": "Later"}], "recommended": "b"},
            {"ref": "", "question": "Drop the flag?", "context": "", "options": [], "recommended": "Drop it"},
            {"ref": "", "question": "", "context": "", "options": [], "recommended": ""},
        ],
    }})
    brief = briefs.parse(*briefs.claude_brief(raw))
    assert brief["standing"] == "The cache fix is in." and brief["cost"] == 0.001, brief
    assert brief["decisions"] == ["Kept the old key format instead of migrating."], brief["decisions"]
    assert len(brief["asks"]) == 2, brief["asks"]
    body, details = briefs.card(brief["asks"][0])
    assert body == "Q1: Migrate the keys now?" and details["context"] == "Old keys still work.", (body, details)
    assert [(o["label"], o["recommended"]) for o in details["groups"][0]["options"]] == [("a", False), ("b", True)]
    body, details = briefs.card(brief["asks"][1])
    assert body == "Drop the flag?" and details == {"context": "", "groups": [], "recommendation": "Drop it"}
    for bad in ('{"is_error": true, "result": "rate limited"}', "not json", '{"result": "{}"}'):
        try:
            briefs.parse(*briefs.claude_brief(bad))
        except ValueError:
            continue
        raise AssertionError(f"accepted {bad!r}")
    print("PASS turn briefs parse the model's brief, drop empty items, and shape question cards")


def verify_schema_order():
    order = list(json.loads(briefs.SCHEMA)["properties"])
    assert order == ["standing", "decisions", "asks"], order
    print("PASS turn briefs ask for decisions before asks")


def verify_replaced_jobs():
    host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")
    address = ("session:s", "block:b")
    agent, conversation = "a" * 32, "conversation-1"
    config = briefs.Settings("claude", "fixture", "low")
    answer = {"standing": "Ready for QA.", "decisions": [], "asks": [], "cost": None}

    for failure in (False, True):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "transcript.jsonl"
            source.write_text(record("assistant", message={"id": "reply-3", "stop_reason": "end_turn",
                              "content": [{"type": "text", "text": "Ready for QA."}]}) + "\n")

            def open_db():
                return host["open_db"](root)

            def queue():
                with open_db() as db:
                    briefs.request(db, "claude", conversation, address, 3, str(source))

            with open_db() as db:
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                    VALUES (?, 'claude', ?, ?, ?, '/work', 'Fixture task')
                """, (agent, conversation, *address))
                db.execute("INSERT INTO agent_activity (agent, phase, revision) VALUES (?, 'done', 3)", (agent,))

            landed = []
            service = briefs.Service(open_db, lambda _, job, answer: landed.append((job, answer)))

            def replaced_writer(*_args):
                queue()
                if failure:
                    raise ValueError("Old model job timed out.")
                return answer

            with patch.object(briefs, "settings", return_value=config), \
                 patch.object(briefs, "locate", return_value=source), \
                 patch.object(briefs.time, "time", return_value=1764600000):
                queue()
                with patch.object(briefs, "write", side_effect=replaced_writer):
                    assert service.tick()
                with open_db() as db:
                    remaining = db.execute("SELECT failed FROM turn_brief_jobs WHERE agent = ?", (agent,)).fetchone()
                    assert remaining is not None and remaining["failed"] is None, remaining
                    assert db.execute("SELECT count(*) FROM turn_briefs").fetchone()[0] == 0
                assert not landed
                with patch.object(briefs, "write", return_value=answer):
                    assert service.tick() and not service.tick()
                assert len(landed) == 1 and landed[0][1] == answer
    print("PASS an old turn-brief success or failure cannot publish over or remove its same-second replacement")


def verify_codex_source():
    host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")

    agent = "b" * 32
    conversation = "4baef896-47bd-4b6a-ad02-a7dbabc8d812"
    session = "session:685ec8b5-8e6e-44f2-8672-8f624f22960a"
    block = "block:e2932850-a21c-45c1-89eb-a32fca7c6060"
    config = briefs.Settings("claude", "fixture", "low")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        settings_path = root / "turn-briefs.json"

        def open_db():
            return host["open_db"](root)

        def event(hook, turn, reply=None, **payload):
            with open_db() as db:
                host["codex_hook"](db, {"hook_event_name": hook, "session_id": conversation, "turn_id": turn,
                                        "last_assistant_message": reply, "prompt": "Check the parser.", **payload})

        with open_db() as db:
            db.execute("""
                INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                VALUES (?, 'codex', ?, ?, ?, '/work', 'Fixture task')
            """, (agent, conversation, session, block))
        settings_path.write_text('{"enabled": true, "provider": "claude", "model": "fixture"}')
        with patch.dict(os.environ, {"REX_SESSION": session, "REX_BLOCK": block,
                                     "CODEX_HOME": str(root / "codex"), "COLLIE_HQ_STATE": str(root)}), \
             patch.object(briefs.hq_legacy, "config_directory", return_value=root):
            assert briefs.settings() == config
            event("UserPromptSubmit", "default")
            event("Stop", "default", "A default configuration keeps this a regular reply.")
            with open_db() as db:
                assert db.execute("SELECT count(*) FROM turn_brief_jobs").fetchone()[0] == 0
            settings_path.write_text('{"enabled": true, "model": "fixture", "sources": ["claude", "codex"]}')
            enabled = briefs.Settings("claude", "fixture", "low", sources=("claude", "codex"))
            event("UserPromptSubmit", "interrupted")
            event("Interrupt", "interrupted")
            event("Stop", "interrupted", "Incomplete thoughts should never queue.")
            with open_db() as db:
                assert db.execute("SELECT count(*) FROM turn_brief_jobs").fetchone()[0] == 0
            event("UserPromptSubmit", "completed")
            child = dict(agent_id="caf3b103-d6d2-4469-992b-f6182607605b", agent_type="explorer")
            sibling = dict(agent_id="325185c6-dab4-464b-a597-9a8de3722809", agent_type="worker")

            def delegation():
                with open_db() as db:
                    agents, _ = host["agent_attention"](db, None, int(time.time()), live=True)
                    assert [entry["id"] for entry in agents] == [agent]
                    return agents[0].get("delegation")

            event("SubagentStart", "child-turn", **child)
            event("UserPromptSubmit", "child-turn", **child)
            event("UserPromptSubmit", "sibling-turn", **sibling)
            def expected_progress(returned):
                return {"started": 2, "returned": returned, "children": [
                    {"id": sibling["agent_id"], "returned": 0},
                    {"id": child["agent_id"], "returned": returned},
                ]}

            assert delegation() == expected_progress(0), "One turn per child should appear under its parent"
            with open_db() as db:
                row = db.execute("SELECT phase, turn FROM agent_activity WHERE agent = ?", (agent,)).fetchone()
                root_turn = host["hq_activity"].turn_key("completed")
                assert tuple(row) == ("working", root_turn), "A subagent took over the root turn"

            def ask(turn, text, **origin):
                event("PreToolUse", turn, tool_name="request_user_input_async", tool_use_id="fixture-call",
                      tool_input={"questions": [{"title": text}]}, **origin)

            def open_questions():
                with open_db() as db:
                    return {row["body"] for row in db.execute("SELECT body FROM questions WHERE resolved IS NULL")}

            event("SubagentStop", "completed", "A child has its own turn scope.", **child)
            ask("completed", "Root question")
            ask("child-turn", "Child question", **child)
            assert open_questions() == {"Root question", "Child question"}
            event("SubagentStop", "child-turn", "The child finished.", **child)
            assert open_questions() == {"Root question"}, "A completed child left a stale question"
            event("SubagentStop", "child-turn", "Duplicate child delivery.", **child)
            event("UserPromptSubmit", "child-turn", **child)
            assert delegation() == expected_progress(1), "Duplicate and delayed hooks changed progress"
            ask("child-turn", "Late child question", **child)
            assert open_questions() == {"Root question"}, "A retired child turn reopened its question"
            event("Stop", "completed", "Use the wider buffer. ❓ Q1: Ship it?")
            event("Stop", "completed", "A duplicate stop should never replace the queued reply.")

            def writer(settings, title, excerpt):
                assert settings == enabled and title == "Fixture task"
                assert excerpt == "[Agent] Use the wider buffer. ❓ Q1: Ship it?", excerpt
                return {"standing": "Buffer changed.", "decisions": ["Kept the old public API."],
                        "asks": [], "cost": None}

            service = briefs.Service(open_db, host["land_turn_brief"])
            with patch.object(briefs, "write", side_effect=writer) as model:
                assert service.tick() and not service.tick() and model.call_count == 1
            with open_db() as db:
                result = db.execute("SELECT standing FROM turn_briefs WHERE agent = ?", (agent,)).fetchone()
                assert result["standing"] == "Buffer changed."
                assert db.execute("SELECT count(*) FROM turn_brief_jobs").fetchone()[0] == 0
                moved = "block:eb448506-c28f-4d8d-a5cf-bfd7111bcf24"
                db.execute("UPDATE agent_sessions SET block = ? WHERE id = ?", (moved, agent))
                host["hq_task_attention"].relocate(db, (session, moved), agent)
            settings_path.write_text('{"enabled": true, "provider": "codex", "model": "fixture", "sources": ["codex"]}')
            expected = {"standing": "Resumed task verified.", "decisions": [], "asks": [], "cost": None}
            with patch.dict(os.environ, {"REX_BLOCK": moved}), patch.object(briefs, "write", return_value=expected) as model:
                event("UserPromptSubmit", "after-resume")
                event("SubagentStop", "sibling-turn", **sibling)
                assert delegation() is None, "An earlier turn's delegation followed the next turn"
                event("Stop", "after-resume", "Checked the named working tree.")
                assert service.tick() and not service.tick()
                model.assert_called_once_with(briefs.Settings("codex", "fixture", "low", ("codex",)),
                                              "Fixture task", "[Agent] Checked the named working tree.")
            with open_db() as db:
                assert db.execute("SELECT standing FROM turn_briefs WHERE agent = ?", (agent,)).fetchone()[0] == expected["standing"]
    print("PASS opt-in Codex Stop events generate one brief for the exact completed reply, with either writer")


def stamp(seconds):
    return datetime.fromtimestamp(seconds, timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def turn(*records, at=1797266000):
    """A transcript tail whose records are one second apart from `at`."""
    lines = ["partial line cut off by the tail"]
    for index, (kind, fields) in enumerate(records):
        lines.append(record(kind, timestamp=stamp(at + index), **fields))
    return "\n".join(lines)


PROMPT = ("user", {"message": {"content": "Write the integration plan."}})
WORKING = ("assistant", {"message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}]}})
RESULT = ("user", {"message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}})
REPLY = ("assistant", {"message": {"content": [{"type": "text", "text": "The plan is ready. Should I publish it?"}],
                                   "stop_reason": "end_turn"}})
STOPPED = ("system", {"subtype": "stop_hook_summary", "hookCount": 1})
DURATION = ("system", {"subtype": "turn_duration"})
INTERRUPT = ("user", {"message": {"content": [{"type": "text", "text": "[Request interrupted by user for tool use]"}]}})


def verify_turn_end():
    at = 1797266000
    assert briefs.turn_end(turn(PROMPT, WORKING, RESULT, REPLY, STOPPED, DURATION, at=at)) == (
        "done", "The plan is ready. Should I publish it?", at + 5)
    # Notes after the end, and subagents' records, leave it ended.
    note = ("user", {"isMeta": True, "message": {"content": "<local-command-stdout>ok</local-command-stdout>"}})
    side = ("assistant", {"isSidechain": True, "message": {"content": [{"type": "text", "text": "x"}]}})
    assert briefs.turn_end(turn(PROMPT, REPLY, STOPPED, note, side, at=at))[:2] == ("done", "The plan is ready. Should I publish it?")
    for running in ((PROMPT,), (PROMPT, WORKING), (PROMPT, WORKING, RESULT),
                    # A Stop hook that blocks keeps the turn going.
                    (PROMPT, REPLY, STOPPED, WORKING),
                    # The next prompt began a new turn.
                    (PROMPT, REPLY, STOPPED, DURATION, PROMPT),
                    # A duration alone, without the Stop hooks' summary or an interrupt, says too little.
                    (PROMPT, REPLY, DURATION)):
        assert briefs.turn_end(turn(*running)) is None, running
    assert briefs.turn_end(turn(PROMPT, WORKING, RESULT, INTERRUPT, DURATION, at=at)) == ("interrupted", None, at + 4)
    assert briefs.turn_end(turn(PROMPT, WORKING, INTERRUPT)) is None, "the turn's end isn't recorded yet"
    print("PASS a transcript tail tells a finished, interrupted and running Claude turn apart")


def verify_stalled_turns():
    host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")
    began = 1797266000
    cases = {
        # name: (records, when the turn began, the phase it should end in)
        "finished": ((PROMPT, WORKING, RESULT, REPLY, STOPPED, DURATION), began, "done"),
        "interrupted": ((PROMPT, WORKING, RESULT, INTERRUPT, DURATION), began, "idle"),
        "running": ((PROMPT, WORKING), began, "working"),
        # The end on record is the previous turn's: this one began later.
        "earlier": ((PROMPT, REPLY, STOPPED), began + 100, "working"),
    }
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        paths, agents = {}, {}
        with host["open_db"](root) as db:
            for index, (name, (records, started, _)) in enumerate(cases.items()):
                conversation = f"00000000-0000-4000-8000-00000000000{index}"
                agents[name] = (f"{index}" * 32, conversation)
                path = root / f"{conversation}.jsonl"
                path.write_text(turn(*records, at=began + 1) + "\n")
                os.utime(path, (began + 10, began + 10))
                paths[conversation] = str(path)
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                    VALUES (?, 'claude', ?, ?, ?, '/work', ?)
                """, (agents[name][0], conversation, f"session:{name}", f"block:{name}", name))
                db.execute("INSERT INTO agent_activity (agent, phase, revision, changed_at) VALUES (?, 'working', 4, ?)",
                           (agents[name][0], started))

        def phases():
            with host["open_db"](root) as db:
                return {name: db.execute("SELECT phase FROM agent_activity WHERE agent = ?", (agent,)).fetchone()[0]
                        for name, (agent, _) in agents.items()}

        with patch.object(briefs, "locate", side_effect=lambda _path, conversation: paths[conversation]):
            # Within the grace period the turn's own Stop hook may still report it.
            with host["open_db"](root) as db:
                host["recover_stalled_turns"](db, now=began + 20)
            assert set(phases().values()) == {"working"}, phases()
            with host["open_db"](root) as db:
                host["recover_stalled_turns"](db, now=began + 60)
            assert phases() == {name: expected for name, (_, _, expected) in cases.items()}, phases()
        finished = agents["finished"][0]
        with host["open_db"](root) as db:
            assert db.execute("SELECT summary FROM agent_last_reply WHERE agent = ?", (finished,)).fetchone()[0]
            asked = [row[0] for row in db.execute("SELECT body FROM questions WHERE agent = ?", (finished,))]
            assert asked == ["Should I publish it?"], asked
            assert db.execute("SELECT count(*) FROM turn_brief_jobs WHERE agent = ?", (finished,)).fetchone()[0] == 1
    print("PASS a Claude turn whose Stop hook never reported ends from its transcript, as the hook would end it")


if __name__ == "__main__":
    verify_read_turn()
    verify_parse_and_cards()
    verify_schema_order()
    verify_replaced_jobs()
    verify_codex_source()
    verify_turn_end()
    verify_stalled_turns()
