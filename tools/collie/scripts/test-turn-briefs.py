#!/usr/bin/env python3
"""Check turn briefs' transcript reading, output parsing and cards without a model call."""
import json
import sys
from pathlib import Path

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


if __name__ == "__main__":
    verify_read_turn()
    verify_parse_and_cards()
    verify_schema_order()
