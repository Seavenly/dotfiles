#!/usr/bin/env python3
"""Exercise the journal reader with dated, incomplete and private fixture records."""

from concurrent.futures import ThreadPoolExecutor
from datetime import date, datetime, timedelta
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile


SCRIPT = Path(__file__).with_name("journal-summary.py")


def run(root):
    now = datetime.now().astimezone().replace(hour=9, minute=0, second=0, microsecond=0)
    private = "fixture-private-task-id"
    terminal = {"layout": "command", "panel": "terminal", "kind": "claude", "tab": private,
                "space": "fixture-private-space"}
    patch = {"layout": "review", "panel": "patch", "tab": "fixture-other-tab",
             "space": terminal["space"]}

    def record(event, elapsed=0, **fields):
        return {"t": (now + timedelta(seconds=elapsed)).isoformat(), "ev": event, **fields}

    events = [
        record("start", layout="command"),
        record("focus", **terminal, prev_ms=None),
        record("action", key="s", act="finder", via="leader", panel="terminal"),
        record("action", key="d", act="hide_toasts", via="leader", panel="terminal"),
        record("action", key="ctrl-l", act="previous_view", via="leader", panel="terminal"),
        record("action", key="ctrl-b", act="toggle_sidebar", via="leader", panel="terminal"),
        record("action", key="right", act="focus_pane", via="leader", panel="terminal"),
        record("action", key="shift-left", act="swap_panes", via="leader", panel="terminal"),
        record("action", key="%", act="split_right", via="leader", panel="terminal"),
        record("action", key='"', act="split_down", via="leader", panel="terminal"),
        record("action", key="shift-PRIVATE_INPUT", act="swap_panes", via="leader", panel="terminal"),
        record("leader.unbound", key="q", panel="terminal"),
        record("leader.unbound", key="PRIVATE_INPUT", panel="terminal"),
        record("control", control="task-links", via="pointer", panel="inspector"),
        record("control", control="task-links", via="keyboard", panel="inspector"),
        record("control", control="wait-save", via="pointer", panel="dialog"),
        record("control", control="question-go/PRIVATE_ID", via="pointer", panel="inspector"),
        record("control", control="Review", via="pointer", panel="toolbar"),
        record("control", control="epic-story", via="shaken", panel="graph"),
        record("overlay.open", role="finder", panel="terminal"),
        record("overlay.close", role="finder", outcome="cancel", ms=2000),
        record("start", 60, layout="review"),
        record("focus", 60, **patch, prev_ms=60000),
        record("start", 70, layout="command"),
        record("focus", 70, **terminal, prev_ms=10000),
        record("focus", 1930, **dict(terminal, panel="sidebar"), prev_ms=1860000),
        record("agent.wait", status="blocked", ended="working", ms=120000,
               seen_ms=15000, agent=private),
        record("agent.wait", status="done", ended="gone", ms=90000, seen_ms=None),
    ]
    day = now.date()
    source = root / f"events-{day}.jsonl"
    source.write_text("".join(json.dumps(event) + "\n" for event in events)
                      + '{"t":"unfinished\n' + "[]\n")
    old = day - timedelta(days=15)
    (root / f"events-{old}.jsonl").write_text(json.dumps(record("start")))
    (root / "other.jsonl").write_text(json.dumps(record("start")))
    (root / f"events-{day - timedelta(days=1)}.jsonl").symlink_to(source)
    before = source.read_bytes()

    cmd = [sys.executable, str(SCRIPT), "--dir", str(root)]
    output = subprocess.check_output([*cmd, "--json"], text=True)
    summary = json.loads(output)
    assert summary["records"] == len(events) and summary["active_days"] == 1
    assert summary["starts"] == 3
    assert summary["focus"] == {
        "layout_ms": {"command": 60000, "review": 10000},
        "panel_ms": {"terminal": 60000, "patch": 10000},
        "program_ms": {"claude": 60000}, "away_ms": 1860000,
        "switches": {"layout": 2, "space": 0, "tab": 2},
        "bounces": {"command/terminal via review/patch": 1},
    }, summary
    assert {(item["key"], item["action"]) for item in summary["leader_actions"]} == {
        ("s", "finder"), ("d", "hide_toasts"), ("ctrl-l", "previous_view"),
        ("ctrl-b", "toggle_sidebar"),
        ("right", "focus_pane"), ("shift-left", "swap_panes"),
        ("%", "split_right"), ('"', "split_down"),
    }
    assert summary["unbound_keys"] == {"q": 1} and "PRIVATE_INPUT" not in output
    assert summary["controls"] == [
        {"control": "task-links", "panel": "inspector", "count": 2, "pointer": 1, "keyboard": 1},
        {"control": "wait-save", "panel": "dialog", "count": 1, "pointer": 1, "keyboard": 0},
    ], summary["controls"]
    assert "PRIVATE_ID" not in output
    assert summary["overlays"]["finder"]["cancel"]["median_ms"] == 2000
    assert summary["waits"]["blocked"]["median_ms"] == 120000
    assert summary["waits"]["blocked"]["first_look"]["p90_ms"] == 15000
    assert summary["waits"]["done"]["unseen"]["count"] == 1
    report = subprocess.check_output(cmd, text=True)
    assert "Less than two days" in report and "Returned quickly to" in report
    assert "120.0s" in report and "## Finder" in report
    assert "- task-links · inspector · 2 (1 pointer, 1 keyboard)" in report
    assert all(private not in value and terminal["space"] not in value for value in (output, report))
    assert source.read_bytes() == before
    print("PASS journal summary counts completed intervals, bounces and waits without leaking task identities")


def run_retrospectives(root):
    notes = root / "retros"
    script = SCRIPT.with_name("retro-notes.py")
    command = [sys.executable, str(script)]
    day = date.today()
    start = (day - timedelta(days=6)).isoformat()

    def decision(choice, evidence):
        return {"window": {"start": start, "end": day.isoformat()}, "suggestions": [
            {"id": "review-return", "what": "Keep the selected line", "evidence": evidence,
             "cost": "small", "choice": choice},
        ]}

    def save(document):
        return subprocess.run([*command, "save", "--dir", str(notes)],
                              input=json.dumps(document), capture_output=True, text=True)

    def recent():
        return subprocess.check_output([*command, "recent", "--dir", str(notes)], text=True)

    assert recent().strip() == "No saved retrospectives."
    missing = save(decision("unselected", "No choice made"))
    assert missing.returncode != 0 and not notes.exists()
    invalid = save({**decision("build", "Fixture"), "suggestions": [None]})
    assert invalid.returncode != 0 and not notes.exists()

    sample = decision("build", "Initial observation")
    with ThreadPoolExecutor(max_workers=4) as executor:
        results = list(executor.map(save, [sample] * 4))
    assert all(result.returncode == 0 for result in results)
    paths = {result.stdout.strip() for result in results}
    assert len(paths) == 1
    first = Path(paths.pop())
    assert first.parent == notes and stat.S_IMODE(first.stat().st_mode) == 0o600
    assert "**build**" in first.read_text()

    second = save(decision("defer", "Wait for more data"))
    third = save(decision("decline", "A change already addressed it"))
    assert second.returncode == third.returncode == 0
    assert len(list(notes.iterdir())) == 3
    assert "Initial observation" in first.read_text()
    private = root / "elsewhere.md"
    private.write_text("Private unrelated transcript")
    (notes / f"{day}-98.md").symlink_to(private)
    result = recent()
    assert result.index("**decline**") < result.index("**defer**")
    assert "Initial observation" not in result and private.read_text() not in result
    assert not any(path.name.startswith(".collie-retro-") for path in notes.iterdir())
    print("PASS retrospective notes require explicit choices, preserve independent decisions, and ignore other files")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="collie-journal-summary-") as temp:
        run(Path(temp))
        run_retrospectives(Path(temp))
