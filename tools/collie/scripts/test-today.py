#!/usr/bin/env python3
"""Verify Today with a disposable notes repository, Rex and native Collie controls."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import date, datetime, time as day_time, timedelta, timezone
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import Request, urlopen
from unittest.mock import patch
from uuid import uuid4

import fixture_login
import hq_today
import hq_notes_git


def eventually(check, timeout=10):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if result := check():
            return result
        time.sleep(.05)
    raise AssertionError("The expected fixture state did not appear.")


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=10)


def invoke(argv, **kwargs):
    return subprocess.check_output(argv, text=True, **kwargs)


def graph_fixture(path):
    path.write_text(f"#!{sys.executable}\n" + '''
import json, sys
args = sys.argv[1:]
if args[:2] == ["pr", "view"]:
    print(json.dumps({"number": 42, "title": "Today PR fixture", "author": {"login": "worker"},
        "isDraft": False, "state": "OPEN", "reviewDecision": "REVIEW_REQUIRED",
        "mergeable": "MERGEABLE", "headRefName": "today", "baseRefName": "main",
        "additions": 2, "deletions": 1, "changedFiles": 1, "statusCheckRollup": [],
        "body": "A PR linked from the morning brief."}))
elif args[:1] == ["api"]:
    print(json.dumps({"data": {"repository": {"pullRequest": {}}}}))
else:
    print("[]")
''')
    path.chmod(0o700)


def snapshot_fixture(notes, day, ids):
    briefs = notes / "briefs"
    briefs.mkdir()
    (notes / "wiki").mkdir()
    yday = day - timedelta(days=1)
    before = day - timedelta(days=3)
    old = day - timedelta(days=22)
    inbox = notes / "wiki/inbox.md"
    tasks = [
        f"- [ ] {day} #mine **Due fixture zero covers a long inbox title which wraps only "
        f"when selected so its final words remain readable in the Today panel** Check details - [[{old} morning]] "
        f"**Update {yday}:** First update "
        + " ".join(f"**Update {yday}:** History update {i} contains enough context to scroll in the selected row."
                   for i in range(1, 9)),
        *[f"- [ ] {day + timedelta(days=j % 3)} #mine **Due fixture {j}** - [[{old} log]]"
          for j in range(1, 9)],
        f"- [ ] {old} #waiting **Nudge fixture** Wait for feedback",
        f"- [ ] {old} #mine **Stale fixture** Consider revisiting",
        *[f"- [ ] {day} #fyi FYI fixture {i}" for i in range(12)],
    ]
    inbox.write_text("## Open\n" + "\n".join(tasks) + "\n\n## Done\n- [x] archived fixture\n")
    (notes / "wiki" / f"{old} morning.md").write_text("# Source note\n\nTrace the scheduler evidence.\n")
    legacy_lines = "\n".join(f"printf 'Read archived result {index}'" for index in range(1, 25))
    (briefs / f"{before}.md").write_text(
        "# Earlier notes\n\nLegacy markdown still reads.\n\n"
        "- First legacy item\n  Continuation\n- Second legacy item\n\n"
        f"```sh\nprintf legacy\n{legacy_lines}\nprintf again\n```\n"
    )
    (briefs / f"{yday}.json").write_text("{ invalid")
    (briefs / f"{yday}.md").write_text("# Fallback\n\nThe Markdown copy is available.\n")
    brief = {
        "version": 1,
        "date": str(day),
        "generated_at": f"{day}T07:15:00-05:00",
        "window": {"from": f"{yday}T08:30:00-05:00", "to": f"{day}T08:30:00-05:00"},
        "did": [
            {"title": "Finished a cache pass", "text": "2. The agent left **terminal notes** with `cache key` and *test results*.",
             "refs": [
                 {"kind": "session", "label": "Codex notes", "session_id": ids["codex"]},
                 {"kind": "pr", "label": "Review pull request", "repo": "Fixture/Today", "number": 42},
                 {"kind": "session", "label": "Missing transcript", "session_id": str(uuid4())},
                 {"kind": "url", "label": "Invalid", "url": "file:///tmp/private"},
             ]},
        ],
        "outlook": {"meetings": [
            {"at": datetime.combine(day + timedelta(days=1), day_time(0, 5)).astimezone().isoformat(),
             "title": "Upcoming meeting", "url": "https://calendar.example.test/event/upcoming"},
            {"at": "invalid", "title": "Calendar time unavailable"},
            {"at": datetime.combine(yday, day_time(23, 55)).astimezone().isoformat(),
             "title": "Earlier meeting"},
        ], "next": [{"title": "Continue checking", "text": "Run the next test.", "refs": [
            {"kind": "jira", "label": "FIX-12", "key": "FIX-12", "url": "https://jira.example.test/browse/FIX-12"},
            {"kind": "slack", "label": "#fixture-room", "url": "https://slack.example.test/archives/C1"},
        ]}]},
        "items": [{"tag": "mine", "text": "Resolve the brief follow-up", "source": "standup", "refs": []}],
        "sources_note": "Local fixture sources",
    }
    (briefs / f"{day}.json").write_text(json.dumps(brief))
    return inbox, str(yday), str(before)


def verify_inbox_commits(root, notes, inbox, settings, first, http, restart):
    original = inbox.read_bytes()

    def git(*args):
        return invoke(["git", "-C", str(notes), *args]).strip()

    def body(snapshot, action, item):
        return {"action": action, "item": item, "scope": snapshot["scope"],
                "day": snapshot["today"], "inbox_revision": snapshot["inbox_revision"]}

    def send(snapshot, action, item):
        return http(payload=body(snapshot, action, item))

    def expect(request, message):
        try:
            http(payload=request)
        except HTTPError as error:
            assert error.code == 409 and message in json.loads(error.read())["message"]
        else:
            raise AssertionError("An invalid inbox write succeeded")

    def receipt(result, action, status=""):
        wrote = result["inbox_receipt"]
        assert wrote["action"] == action and wrote["commit"] == git("rev-parse", "HEAD")
        assert git("diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD") == "wiki/inbox.md"
        assert git("status", "--porcelain") == status
        return result

    def undo(result, status=""):
        undone = receipt(send(result, "undo", result["triage"]["undo"]["token"]), "undo", status)
        assert inbox.read_bytes() == original and undone["triage"]["handled"] == 0
        return undone

    git("config", "user.name", "Notes fixture")
    git("config", "user.email", "notes@example.invalid")
    git("config", "commit.gpgsign", "false")
    base = git("rev-parse", "HEAD")
    due = first["triage"]["items"][0]["id"]
    assert first["inbox_revision"] is None
    expect(body(first, "done_git", due), "disabled")
    settings.write_text(json.dumps({"notes_root": str(notes), "inbox_git": True}))
    first = http()
    bad = dict(body(first, "done_git", due), inbox_revision="0" * 64)
    expect(bad, "changed")
    admin = notes / ".git"
    original_admin = root / "original-notes-repository"
    admin.rename(original_admin)
    try:
        shutil.copytree(original_admin, admin)
        expect(body(first, "done_git", due), "changed")
        assert git("rev-parse", "HEAD") == base and inbox.read_bytes() == original
    finally:
        shutil.rmtree(admin)
        original_admin.rename(admin)
    branch = git("branch", "--show-current")
    brief = first["triage"]["brief"][0]["id"]
    git("switch", "-qc", "notes-scope-fixture")
    expect(body(first, "done_git", due), "changed")
    expect(body(first, "keep", brief), "changed")
    assert git("rev-parse", "HEAD") == base and inbox.read_bytes() == original
    other_branch = http()
    assert other_branch["triage"]["handled"] == 0
    git("commit", "--allow-empty", "-qm", "Unrelated commit on the same notes branch")
    assert http()["inbox_revision"] == other_branch["inbox_revision"]
    decided = receipt(send(other_branch, "done_git", due), "done_git")
    git("switch", "-q", branch)
    original_branch = http()
    assert due in {item["id"] for item in original_branch["triage"]["items"]}
    assert original_branch["triage"]["handled"] == 0 and inbox.read_bytes() == original
    assert original_branch["triage"]["undo"] is None
    git("switch", "-q", "notes-scope-fixture")
    undo(decided)
    git("switch", "-q", branch)
    git("branch", "-D", "notes-scope-fixture")
    print("PASS Git inbox actions stay in the displayed repository and branch and accept unrelated commits there")
    unrelated = notes / "wiki" / "outside draft.md"
    unrelated.write_text("Unrelated staged work\n")
    git("add", "--", str(unrelated))
    unrelated.write_text("Unrelated unstaged work\n")
    other_status = git("status", "--porcelain")
    other_staged = git("diff", "--cached", "--", str(unrelated))
    def worktree_paths():
        return [line for line in git("worktree", "list", "--porcelain").splitlines()
                if line.startswith("worktree ")]

    worktree_list = worktree_paths()
    hook_dir = notes / ".git" / "local notes hooks"
    hook_dir.mkdir()
    git("config", "core.hooksPath", ".git/local notes hooks")

    def hook(name, contents):
        target = hook_dir / name
        target.write_text("#!/bin/sh\nset -eu\n" + contents)
        target.chmod(0o755)
        return target

    verify_staging = """
test "$(git diff --cached --name-only)" = wiki/inbox.md || {
    echo "unexpected files in the hook index" >&2
    exit 1
}
git diff --quiet -- wiki/inbox.md || {
    echo "the proposed inbox is missing from the hook worktree" >&2
    exit 1
}
"""
    pre = hook("pre-commit", verify_staging + 'echo "fixture rejects the proposed inbox" >&2\nexit 1\n')
    expect(body(first, "done_git", due), "fixture rejects the proposed inbox")
    pre.unlink()
    message = hook("commit-msg", 'grep -q "^inbox: keep " "$1"\necho "fixture rejects the proposed message" >&2\nexit 1\n')
    brief = first["triage"]["brief"][0]["id"]
    expect(body(first, "keep", brief), "fixture rejects the proposed message")
    message.unlink()
    rewrite = hook("pre-commit", verify_staging + 'echo "fixture hook rewrite" >> wiki/inbox.md\ngit add wiki/inbox.md\n')
    expect(body(first, "done_git", due), "changed the candidate inbox")
    rewrite.unlink()
    assert git("rev-parse", "HEAD") == base and not http()["triage"]["handled"]
    assert http()["triage"]["history"] == first["triage"]["history"]
    assert inbox.read_bytes() == original and git("status", "--porcelain") == other_status
    assert git("diff", "--cached", "--", str(unrelated)) == other_staged
    assert worktree_paths() == worktree_list
    pre = hook("pre-commit", verify_staging)
    prepare = hook("prepare-commit-msg", 'test "$2" = message\nprintf "\nHook validated this inbox update\n" >> "$1"\n')
    message = hook("commit-msg", 'grep -qx "Hook validated this inbox update" "$1"\n')
    checked = receipt(send(first, "done_git", due), "done_git", other_status)
    assert "Hook validated this inbox update" in git("log", "-1", "--format=%B")
    for installed in (pre, prepare, message):
        installed.unlink()
    git("config", "--unset", "core.hooksPath")
    undo(checked, other_status)
    base = git("rev-parse", "HEAD")
    first = http()
    assert worktree_paths() == worktree_list
    print("PASS rejecting Git hooks leave the inbox, index and triage intact, and successful hooks validate only the candidate")
    (root / "fail-inbox-reference-commit").touch()
    expect(body(first, "done_git", due), "Injected reference commit failure")
    assert git("rev-parse", "HEAD") == base and not http()["triage"]["handled"]
    assert inbox.read_bytes() == original
    assert git("status", "--porcelain") == other_status
    with_other_work = receipt(send(first, "done_git", due), "done_git", other_status)
    undo(with_other_work, other_status)
    assert git("diff", "--cached", "--", str(unrelated)) == other_staged
    assert unrelated.read_text() == "Unrelated unstaged work\n"
    git("reset", "-q", "HEAD", "--", str(unrelated))
    unrelated.unlink()
    base = git("rev-parse", "HEAD")
    inbox.write_bytes(b"\n" + original)
    expect(body(http(), "done_git", due), "uncommitted")
    assert inbox.read_bytes() == b"\n" + original and git("rev-parse", "HEAD") == base
    inbox.write_bytes(original)
    print("PASS inbox commits require a clean inbox and preserve unrelated staged and unstaged work on success and failure")

    def concurrent_done(_):
        try:
            return send(first, "done_git", due)
        except HTTPError as error:
            assert error.code == 409
            return None

    with ThreadPoolExecutor(max_workers=2) as pool:
        results = [result for result in pool.map(concurrent_done, range(2)) if result is not None]
    assert len(results) == 1
    done = receipt(results[0], "done_git")
    assert git("rev-parse", "HEAD^") == base and git("log", "-1", "--format=%s").startswith("inbox: done ")
    assert due not in hq_today.read_inbox(notes)
    done_lines = inbox.read_text().split("## Done\n", 1)[1].splitlines()
    assert done_lines[0].startswith("- [x]") and done_lines[0].endswith(
        f"**Done {first['today']}.**")
    assert done["triage"]["history"][0]["commit"] == done["inbox_receipt"]["commit"]
    edited = (date.fromisoformat(first["today"]) + timedelta(days=1)).isoformat()
    inbox.write_text(inbox.read_text().replace(f"**Done {first['today']}.**", f"**Done {edited}.**", 1))
    git("add", "--", "wiki/inbox.md")
    git("commit", "-qm", "Edit the Done date externally")
    assert http()["inbox_revision"] != done["inbox_revision"]
    original_again = undo(done)
    assert original_again["restored_item"] == due
    print("PASS concurrent Done produces one inbox-only commit and Undo restores the exact notes bytes")

    completed = receipt(send(original_again, "done_git", due), "done_git")
    undo_token = completed["triage"]["undo"]["token"]
    branch = git("branch", "--show-current")
    done_oid = git("rev-parse", "HEAD")
    done_bytes = inbox.read_bytes()
    git("switch", "-qc", "fork-after-done")
    expect(body(completed, "undo", undo_token), "Switch back")
    assert git("rev-parse", "HEAD") == done_oid and inbox.read_bytes() == done_bytes
    assert http()["triage"]["undo"] is None
    git("switch", "-q", branch)
    git("branch", "-D", "fork-after-done")
    annotation = f" **Update {first['today']}:** Operator confirmed TTL at 480s."
    stamp = f" **Done {first['today']}.**"
    inbox.write_text(inbox.read_text().replace(stamp, annotation + stamp, 1))
    git("add", "--", "wiki/inbox.md")
    git("commit", "-qm", "Record another observation after Done")
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        # Earlier releases recorded the commit but did not record its branch.
        db.execute("UPDATE today_note_edits SET edit = json_remove(edit, '$.branch') WHERE token = ?", (undo_token,))
    original_line = original.decode().splitlines()[first["triage"]["items"][0]["line"] - 1]
    expected = original.decode().replace(original_line, original_line + annotation, 1)
    original_again = receipt(send(completed, "undo", undo_token), "undo")
    assert inbox.read_text() == expected and original_again["restored_item"] == due
    inbox.write_bytes(original)
    git("add", "--", "wiki/inbox.md")
    git("commit", "-qm", "Restore the fixture notes")
    original_again = http()
    print("PASS Undo stays on the original notes branch and preserves later observations")

    brief = original_again["triage"]["brief"][0]["id"]
    previous = git("rev-parse", "HEAD")
    state_only = send(original_again, "done", brief)
    assert state_only["inbox_receipt"] is None and git("rev-parse", "HEAD") == previous
    ready = send(state_only, "undo", state_only["triage"]["undo"]["token"])
    kept = receipt(send(ready, "keep", brief), "keep")
    assert not kept["triage"]["brief"]
    new_item = next(item for item in hq_today.read_inbox(notes).values() if "Resolve the brief" in item.title)
    assert new_item.id not in {item["id"] for item in kept["triage"]["items"] + kept["triage"]["skim"]}
    assert f"Resolve the brief follow-up (standup; morning brief)" in inbox.read_text()
    kept_bytes = inbox.read_bytes()
    inbox.write_text(inbox.read_text().replace(" (standup; morning brief)", " (standup; morning brief)" + annotation, 1))
    git("add", "--", "wiki/inbox.md")
    git("commit", "-qm", "Add an observation to the kept item")
    changed_oid = git("rev-parse", "HEAD")
    expect(body(kept, "undo", kept["triage"]["undo"]["token"]), "changed")
    assert git("rev-parse", "HEAD") == changed_oid and annotation in inbox.read_text()
    inbox.write_bytes(kept_bytes)
    git("add", "--", "wiki/inbox.md")
    git("commit", "-qm", "Restore the originally kept item")
    undo(kept)
    print("PASS Keep saves the exact brief item without refilling today's slice, and Undo removes it once")

    for interrupted in ("untouched", "staged", "landed"):
        snapshot = http()
        item = next((item for item in snapshot["triage"]["items"] if item["id"] == due), None)
        assert item is not None, (interrupted, snapshot["triage"], snapshot["inbox_write_issue"])
        updated, edit = hq_today.complete_inbox(inbox.read_text(), item, snapshot["today"])
        plan = hq_notes_git.prepare(notes, inbox.read_text(), updated, "inbox: interrupted fixture")
        scope = snapshot["scope"]
        mutation = {"action": "done_git", "item": due, "title": item["title"], "day": snapshot["today"],
                    "token": uuid4().hex, "at": int(time.time()), "edit": edit}
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.execute("INSERT INTO today_note_intents VALUES (?, ?, ?, ?, ?)",
                       (scope, plan.branch, plan.parent, plan.oid, json.dumps(mutation)))
        if interrupted == "staged":
            git("read-tree", "-u", "-m", plan.parent, plan.oid)
            assert git("rev-parse", "HEAD") == plan.parent
            inbox.write_text(updated + "\nExternal edit after the interruption.\n")
            restart()
            interrupted_state = http()
            assert interrupted_state["inbox_write_issue"] and "External edit" in inbox.read_text()
            assert git("rev-parse", "HEAD") == plan.parent
            inbox.write_text(updated)
        if interrupted == "landed":
            hq_notes_git.publish(notes, plan)
        restart()
        recovered = http()
        if interrupted == "untouched":
            assert recovered["inbox_receipt"] is None and git("rev-parse", "HEAD") == plan.parent
        else:
            recovered = receipt(recovered, "done_git")
            assert recovered["inbox_receipt"]["commit"] == plan.oid
            assert http()["triage"]["handled"] == 1
            undo(recovered)
    print("PASS HQ restart reconciles untouched, staged, and landed inbox writes without overwriting a hand edit")


def verify_notes_editor(root, notes, inbox, first, targets, day, yday, http, reject, rpc):
    route = "/v1/today/editor"
    due = first["triage"]["items"][0]["id"]
    scope = first["scope"]
    candidate = {"kind": "inbox", "scope": scope, "item": due, "anchor": targets["claude"]}
    assert first["notes_editor"]
    reject(404, payload=candidate, auth=False, route=route)
    reject(409, payload=dict(candidate, scope="another notes repo"), route=route)
    reject(409, payload=dict(candidate, item="../wiki"), route=route)
    reject(409, payload={"kind": "brief", "scope": scope, "date": "../notes"}, route=route)
    reject(409, payload={"kind": "brief", "scope": scope, "date": str(day + timedelta(days=1))}, route=route)
    outside = rpc("session.create", {"label": "Outside notes", "initial_windows": [{
        "layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
            "shell": "none", "cwd": str(root), "command": ["/bin/cat"]}}}}]})
    outside_target = {"session": outside["session_id"], "block": outside["initial_windows"][0]["block_ids"][0]}
    reject(409, payload=dict(candidate, anchor=outside_target), route=route)

    original = inbox.read_bytes()
    try:
        inbox.write_bytes(b"\n" + original)
        opened = http(payload=candidate, route=route)
        assert opened["session"] == targets["claude"]["session"]
        blocks = rpc("session.list_blocks", {"session_id": opened["session"]})["blocks"]
        windows = {block["block_id"]: block["window_id"] for block in blocks}
        assert windows[opened["block"]] == windows[targets["claude"]["block"]]
        expected_line = first["triage"]["items"][0]["line"] + 1
        eventually(lambda: any(
            data["file"] == str(inbox) and data["line"] == expected_line and data["cwd"] == str(notes)
            for data in (json.loads(path.read_text()) for path in (root / "editor-launches").glob("*.json"))))
    finally:
        inbox.write_bytes(original)
    source = notes / "wiki" / f"{day - timedelta(days=22)} morning.md"
    backup = source.with_suffix(".backup")
    source.rename(backup)
    try:
        source.symlink_to(inbox)
        reject(409, payload=dict(candidate, kind="linked"), route=route)
    finally:
        if source.is_symlink():
            source.unlink()
        backup.rename(source)
    linked = http(payload=dict(candidate, kind="linked"), route=route)
    assert linked["session"] == opened["session"] and linked["block"] != opened["block"]
    eventual_brief = http(payload={"kind": "brief", "scope": scope, "date": yday}, route=route)
    sessions = rpc("session.list", {})["sessions"]
    assert any(row["session_id"] == eventual_brief["session"] and row["label"] == "notes" for row in sessions)
    eventually(lambda: any(data["file"] == str(notes / "briefs" / (yday + ".json")) and data["line"] == 1
                           for data in (json.loads(path.read_text()) for path in
                                        (root / "editor-launches").glob("*.json"))))
    print("PASS editor resolves the live inbox line and broken JSON, checks scope and links, and splits or opens a notes space")


def conversation_fixture(root, fake_bin, env, notes, brief):
    observed = root / "conversation-observed"
    observed.mkdir()
    env.pop("REX_SESSION", None)
    env.pop("REX_BLOCK", None)
    env.update(CLAUDE_CONFIG_DIR=str(root / "claude-config"), CODEX_HOME=str(root / "codex-config"),
               TODAY_CONVERSATION_OBSERVED=str(observed), PYTHONHOME=sys.base_prefix)
    program = f"#!{sys.executable}\n" + r'''
import json, os, sys, time
from pathlib import Path
provider = Path(sys.argv[0]).name
action, key = sys.argv[1:3]
config_key = "CLAUDE_CONFIG_DIR" if provider == "claude" else "CODEX_HOME"
if provider == "claude" and action == "agents":
    assert sys.argv[2:] == ["--json"], sys.argv
    if proof := os.environ.get("TODAY_INVENTORY_PROOF"):
        with Path(proof).open("rb"):
            print("TODAY_INVENTORY_ACTIVE", flush=True)
            time.sleep(15)
        raise SystemExit(0)
    path = Path(os.environ[config_key]) / "fixture-background.json"
    following = path.with_name("fixture-background-next.json")
    # Rex can start a terminal with only REX_BLOCK. The HQ process clears
    # this address, so only the terminal's recheck sees the staged change.
    in_terminal = bool(os.environ.get("REX_BLOCK"))
    if in_terminal and following.is_file():
        following.replace(path)
    gated = path.with_name("fixture-background-gate")
    if not in_terminal and gated.is_file():
        gated.with_suffix(".started").touch()
        stop = time.monotonic() + 2
        while gated.is_file() and time.monotonic() < stop:
            time.sleep(.02)
    print(path.read_text() if path.is_file() else "[]")
    raise SystemExit(0)
if provider == "claude" and action == "attach":
    jobs = json.loads((Path(os.environ[config_key]) / "fixture-background.json").read_text())
    job, = [record for record in jobs if record["id"] == key]
    assert sys.argv[3:] == [] and job["cwd"] == os.getcwd(), sys.argv
    print(f"TODAY_ATTACHED_CLAUDE\n{job['sessionId']}", flush=True)
elif action == "--fixture-live":
    transcript = Path(key)
    handle = transcript.open("rb")
    print("TODAY_LIVE_FIXTURE", flush=True)
else:
    assert action == ("--resume" if provider == "claude" else "resume"), sys.argv
    if provider == "codex":
        transcript, = Path(os.environ[config_key]).glob(f"sessions/*/*/*/*-{key}.jsonl")
    else:
        transcript, = Path(os.environ[config_key]).glob(f"projects/*/{key}.jsonl")
    handle = transcript.open("rb")
    print(f"TODAY_IMPORTED_{provider.upper()}\n{key}", flush=True)
receipt = Path(os.environ["TODAY_CONVERSATION_OBSERVED"]) / str(os.getpid())
pending = receipt.parent.parent / f"conversation-receipt-{os.getpid()}"
pending.write_text(json.dumps({"provider": provider, "action": action, "key": key,
                               "cwd": os.getcwd(), "config": os.environ[config_key]}))
pending.replace(receipt)
time.sleep(120)
'''
    for provider in ("claude", "codex"):
        path = fake_bin / provider
        path.write_text(program)
        path.chmod(0o700)

    def transcript(provider, conversation, directory, identity=None):
        config = Path(env["CLAUDE_CONFIG_DIR" if provider == "claude" else "CODEX_HOME"])
        if provider == "claude":
            path = config / "projects" / "fixture-project" / f"{conversation}.jsonl"
            rows = [{"type": "summary"}, {"type": "user", "sessionId": identity or conversation,
                                         "cwd": str(directory), "message": {"content": "fixture"}}]
        else:
            path = config / "sessions/2026/11/24" / f"rollout-2026-11-24T01-02-03-{conversation}.jsonl"
            rows = [{"type": "session_meta", "payload": {"id": identity or conversation, "cwd": str(directory)}}]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        return path

    checkout = root / "untracked project"
    checkout.mkdir()
    refs = {provider: str(uuid4()) for provider in ("claude", "codex")}
    transcript("claude", refs["claude"], notes)
    transcript("codex", refs["codex"], checkout)
    delay_id = str(uuid4())
    rapid_first, rapid_second = str(uuid4()), str(uuid4())
    transcript("claude", rapid_first, notes)
    transcript("codex", rapid_second, checkout)
    background_job = {"id": "d01c0ffe", "sessionId": str(uuid4()), "cwd": str(checkout),
                      "kind": "background", "state": "working"}
    background_ui = {**background_job, "id": "8ac06d77", "sessionId": str(uuid4()), "state": "blocked"}
    jobs = Path(env["CLAUDE_CONFIG_DIR"]) / "fixture-background.json"
    jobs.write_text(json.dumps([background_job, background_ui]))
    env["TODAY_CLAUDE_BACKGROUND"] = background_ui["sessionId"]
    transcript("codex", delay_id, checkout)
    gate = root / "conversation-gate"
    gate.mkdir()
    env.update(TODAY_CONVERSATION_DELAY=delay_id, TODAY_CONVERSATION_GATE=str(gate),
               TODAY_CONVERSATION_RAPID_FIRST=rapid_first, TODAY_CONVERSATION_RAPID_SECOND=rapid_second)
    document = json.loads(brief.read_text())
    for provider, conversation in refs.items():
        document["did"][0]["refs"].append({"kind": "session", "session_id": conversation,
                                          "label": f"Earlier {provider.title()} task"})
    document["did"][0]["refs"].append({"kind": "session", "session_id": delay_id,
                                      "label": "Delayed reference fixture"})
    document["did"][0]["refs"].append({"kind": "session", "session_id": background_ui["sessionId"],
                                      "label": "Existing background Claude"})
    document["did"].append({"title": "Two more sessions", "refs": [
        {"kind": "session", "session_id": rapid_first, "label": "First pending"},
        {"kind": "session", "session_id": rapid_second, "label": "Latest task"},
    ]})
    brief.write_text(json.dumps(document))
    return transcript, checkout, refs, observed


def verify_background_observation(http, root, env, targets):
    jobs = Path(env["CLAUDE_CONFIG_DIR"]) / "fixture-background.json"
    original = jobs.read_text()
    existing = json.loads(original)
    with sqlite3.connect(root / "hq/attention.sqlite3") as db:
        conversations = {
            provider: db.execute("""
                SELECT agent_id, cwd FROM agent_sessions
                WHERE provider = ? AND (session, block) = (?, ?) AND archived_at IS NULL
            """, (provider, target["session"], target["block"])).fetchone()
            for provider, target in targets.items()
        }
    claude_id, folder = conversations["claude"]
    codex_id, codex_folder = conversations["codex"]
    claude = {"id": "102030ab", "sessionId": claude_id, "cwd": folder,
              "kind": "background", "state": "working"}
    codex = {**claude, "id": "102030ba", "sessionId": codex_id, "cwd": codex_folder}

    def agent(provider):
        target = targets[provider]
        return next(entry for entry in http(route="/v1/attention?scope=live")["agents"]
                    if entry["provider"] == provider
                    and (entry["session"], entry["block"]) == (target["session"], target["block"]))

    def phase(wanted):
        found = agent("claude")
        return found if found.get("background_phase") == wanted else None

    try:
        jobs.write_text(json.dumps([*existing, claude, codex]))
        observed = eventually(lambda: phase("working"), timeout=18)
        assert observed["background_viewer"] is False, "Observing a job changed the original terminal's role"
        assert "background_phase" not in agent("codex"), "A Claude job was attributed to the Codex terminal"
        jobs.write_text(json.dumps([*existing, {**claude, "state": "blocked"}, codex]))
        assert eventually(lambda: phase("blocked"), timeout=18)["id"] == observed["id"]
        jobs.write_text(json.dumps([*existing, {**claude, "cwd": str(root)}, codex]))
        assert eventually(lambda: phase(None), timeout=18)["id"] == observed["id"]
    finally:
        jobs.write_text(original)
    print("PASS HQ follows a tracked Claude terminal's exact background job without changing its identity")


def verify_conversations(http, reject, rex, socket, env, root, fixture, targets, binary, artifacts, origin, stack):
    make_transcript, checkout, refs, observed = fixture
    route = "/v1/today/conversation"

    def rpc(method, values):
        return json.loads(invoke([rex, "--server", str(socket), "api", "call", method, "-"],
                                 input=json.dumps(values), env=env))

    def open_ref(conversation, **kwargs):
        return http(payload={"conversation": conversation, "label": "Earlier task", **kwargs}, route=route)

    def registry(identifier):
        with sqlite3.connect(root / "hq/attention.sqlite3") as db:
            return db.execute("SELECT provider, session, block, cwd FROM agent_sessions WHERE agent_id = ?",
                              (identifier,)).fetchone()

    def archive_entry(provider, conversation):
        entry = uuid4().hex
        old = targets[provider]
        with sqlite3.connect(root / "hq/attention.sqlite3") as db:
            db.execute("""
                INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title, archived_at)
                VALUES (?, ?, ?, ?, ?, ?, 'Previously archived', unixepoch())
            """, (entry, provider, conversation, old["session"], old["block"], str(checkout)))
        return entry

    def verify_archived_outside(provider, conversation):
        entry = archive_entry(provider, conversation)
        archive_route = f"/v1/agents/{entry}/resume"
        before = rpc("session.list", {})
        for endpoint, payload in ((route, {"conversation": conversation}), (archive_route, {})):
            try:
                http(payload=payload, route=endpoint)
            except HTTPError as error:
                assert error.code == 409 and "running outside" in json.load(error)["message"]
            else:
                raise AssertionError(f"Archived {provider} opened a duplicate of a live outside conversation")
        assert rpc("session.list", {}) == before

        def archived_without_ticket():
            with sqlite3.connect(root / "hq/attention.sqlite3") as db:
                archived, ticket = db.execute("SELECT archived_at, resume_ticket FROM agent_sessions WHERE id = ?",
                                              (entry,)).fetchone()
            return archived is not None and ticket is None

        assert archived_without_ticket()
        # Simulate a provider process appearing after HQ issues a valid ticket.
        ticket = uuid4().hex
        with sqlite3.connect(root / "hq/attention.sqlite3") as db:
            db.execute("UPDATE agent_sessions SET resume_ticket = ?, ticket_at = unixepoch() WHERE id = ?",
                       (ticket, entry))
        layout = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
            "shell": "none", "cwd": str(checkout), "command": [
                sys.executable, str(Path(__file__).with_name("hq-host.py").resolve()),
                "resume-ticket", ticket, "--state", str(root / "hq"),
            ],
        }}}
        claimed = rpc("session.create", {"label": "Resume race", "initial_windows": [{"layout": layout}]})
        eventually(archived_without_ticket)
        rpc("session.destroy", {"session_id": claimed["session_id"]})
        print(f"PASS archived {provider} rejects an outside duplicate at issue and claim time")
        return archive_route

    ref_data = http()["brief"]["did"][0]["refs"]
    assert [ref["conversation"] for ref in ref_data[3:5]] == list(refs.values())
    assert ref_data[5]["conversation"] == env["TODAY_CONVERSATION_DELAY"]
    assert ref_data[6]["conversation"] == env["TODAY_CLAUDE_BACKGROUND"]
    assert all(ref["value"] is None for ref in ref_data[3:])
    rapid = http()["brief"]["did"][1]["refs"]
    assert [ref["conversation"] for ref in rapid] == [
        env["TODAY_CONVERSATION_RAPID_FIRST"], env["TODAY_CONVERSATION_RAPID_SECOND"],
    ] and all(ref["value"] is None for ref in rapid)
    reject(404, payload={"conversation": refs["codex"]}, route=route, auth=False)
    reject(409, payload={"conversation": refs["codex"][:12]}, route=route)
    sessions = {space["session_id"] for space in rpc("session.list", {})["sessions"]}
    ambiguous = str(uuid4())
    make_transcript("claude", ambiguous, checkout)
    make_transcript("codex", ambiguous, checkout)
    mismatched = str(uuid4())
    make_transcript("codex", mismatched, checkout, identity=str(uuid4()))
    missing = str(uuid4())
    make_transcript("codex", missing, root / "removed directory")
    for identifier in (ambiguous, mismatched, missing, str(uuid4())):
        reject(409, payload={"conversation": identifier}, route=route)
    assert {space["session_id"] for space in rpc("session.list", {})["sessions"]} == sessions

    verify_background_observation(http, root, env, targets)

    outside = str(uuid4())
    outside_file = make_transcript("codex", outside, checkout)
    outside_env = {key: value for key, value in env.items() if key not in ("REX_SESSION", "REX_BLOCK")}
    inherited = dict(outside_env, REX_SESSION=targets["codex"]["session"], REX_BLOCK=targets["codex"]["block"])
    outside_process = subprocess.Popen([str(root / "bin/codex"), "--fixture-live", str(outside_file)],
                                       cwd=checkout, env=inherited, stdout=subprocess.PIPE, text=True)
    stack.callback(stop, outside_process)
    assert outside_process.stdout.readline().strip() == "TODAY_LIVE_FIXTURE"
    try:
        open_ref(outside)
    except HTTPError as error:
        assert error.code == 409 and "running outside" in json.load(error)["message"]
    else:
        raise AssertionError("Host attempted a duplicate of a live outside conversation")
    outside_archive = verify_archived_outside("codex", outside)
    stop(outside_process)
    retried_outside = http(payload={}, route=outside_archive)
    eventually(lambda: any(json.loads(file.read_text())["key"] == outside for file in observed.iterdir()))
    assert open_ref(outside) == retried_outside
    rpc("block.close", {"session_id": retried_outside["session"], "block_id": retried_outside["block"]})

    running_claude, dormant_claude = str(uuid4()), str(uuid4())
    claude_file = make_transcript("claude", running_claude, checkout)
    make_transcript("claude", dormant_claude, checkout)
    claude_process = subprocess.Popen([str(root / "bin/claude"), "--resume", running_claude],
                                      cwd=checkout, env=outside_env, stdout=subprocess.PIPE, text=True)
    stack.callback(stop, claude_process)
    assert claude_process.stdout.readline().strip() == "TODAY_IMPORTED_CLAUDE"
    try:
        open_ref(running_claude)
    except HTTPError as error:
        assert error.code == 409 and "running outside" in json.load(error)["message"]
    else:
        raise AssertionError("Host attempted a duplicate of a running Claude conversation")
    verify_archived_outside("claude", running_claude)
    imported = open_ref(dormant_claude)
    assert eventually(lambda: registry(dormant_claude)) == (
        "claude", imported["session"], imported["block"], str(checkout))
    assert open_ref(dormant_claude) == imported and claude_process.poll() is None
    stop(claude_process)
    rpc("session.destroy", {"session_id": imported["session"]})

    archived_while_inventory_reads = str(uuid4())
    inventory_file = make_transcript("claude", archived_while_inventory_reads, checkout)
    archive_entry("claude", archived_while_inventory_reads)
    inventory = subprocess.Popen([str(root / "bin/claude"), "agents", "--json"], cwd=checkout,
                                 env=dict(outside_env, TODAY_INVENTORY_PROOF=str(inventory_file)),
                                 stdout=subprocess.PIPE, text=True)
    stack.callback(stop, inventory)
    assert inventory.stdout.readline().strip() == "TODAY_INVENTORY_ACTIVE"
    try:
        resumed = open_ref(archived_while_inventory_reads)
    except HTTPError as error:
        raise AssertionError(f"Claude inventory alone should allow a resume: {json.load(error)['message']}") from error
    eventually(lambda: any(json.loads(file.read_text())["key"] == archived_while_inventory_reads
                           for file in observed.iterdir()))
    assert inventory.poll() is None
    stop(inventory)
    rpc("session.destroy", {"session_id": resumed["session"]})
    print("PASS Archive resumes the exact Claude conversation while an inventory read is still running")

    unknown_claude = subprocess.Popen([str(root / "bin/claude"), "--fixture-live", str(claude_file)],
                                      cwd=checkout, env=outside_env, stdout=subprocess.PIPE, text=True)
    stack.callback(stop, unknown_claude)
    assert unknown_claude.stdout.readline().strip() == "TODAY_LIVE_FIXTURE"
    try:
        open_ref(refs["claude"])
    except HTTPError as error:
        assert error.code == 409 and "could not be identified" in json.load(error)["message"]
    else:
        raise AssertionError("An unverified Claude process must prevent an ambiguous resume")
    jobs = Path(env["CLAUDE_CONFIG_DIR"]) / "fixture-background.json"
    background_job, background_ui = json.loads(jobs.read_text())
    background = background_job["sessionId"]
    assert background_ui["sessionId"] == env["TODAY_CLAUDE_BACKGROUND"]
    existing = {space["session_id"] for space in rpc("session.list", {})["sessions"]}
    reject(409, payload={"conversation": background_job["id"]}, route=route)
    for records in [
        [background_job, {**background_job, "id": "abcd1234"}],
        [background_job, {**background_ui, "id": background_job["id"]}],
        [{**background_job, "cwd": "relative/folder"}],
        [{**background_job, "cwd": str(root / "missing")}],
        [{**background_job, "id": "--resume"}],
    ]:
        jobs.write_text(json.dumps(records))
        reject(409, payload={"conversation": background}, route=route)
    assert {space["session_id"] for space in rpc("session.list", {})["sessions"]} == existing
    jobs.write_text(json.dumps([background_job, background_ui]))
    attached = open_ref(background)
    assert eventually(lambda: registry(background)) == (
        "claude", attached["session"], attached["block"], str(checkout))
    assert open_ref(background) == attached and unknown_claude.poll() is None
    launches = [json.loads(file.read_text()) for file in observed.iterdir()]
    assert sum(item["action"] == "attach" and item["key"] == background_job["id"] for item in launches) == 1
    assert not any(item["key"] == background for item in launches)
    stop(unknown_claude)

    def registered_background(archived):
        return next((entry for entry in http(route="/v1/attention")["agents"]
                     if entry["block"] == attached["block"]
                     and (entry["archived_at"] is not None) == archived), None)

    def background_phase(expected):
        entry = registered_background(False)
        return entry if entry and entry.get("background_phase") == expected else None

    original_entry = eventually(lambda: background_phase("working"))
    assert "conversation" not in original_entry and "agent_id" not in original_entry
    entry_id = original_entry["id"]
    provider_gate = jobs.with_name("fixture-background-gate")
    provider_gate.touch()
    jobs.write_text(json.dumps([{**background_job, "state": "blocked"}, background_ui]))
    def refresh_started():
        registered_background(False)
        return provider_gate.with_suffix(".started").is_file()
    eventually(refresh_started)
    start = time.monotonic()
    assert background_phase("working")["id"] == entry_id
    assert time.monotonic() - start < 0.8, "Background inventory blocked the HQ attention route"
    provider_gate.unlink()
    assert eventually(lambda: background_phase("blocked"))["id"] == entry_id
    assert open_ref(background) == attached
    jobs.write_text(json.dumps([background_job, background_ui]))
    print("PASS the same Claude viewer follows its exact active background job's changing status")
    http(payload={"name": "Background task · release reading"}, route=f"/v1/agents/{entry_id}/name")
    rpc("block.close", {"session_id": attached["session"], "block_id": attached["block"]})
    assert eventually(lambda: registered_background(True))["id"] == entry_id
    assert json.loads(jobs.read_text()) == [background_job, background_ui]
    archive_route = f"/v1/agents/{entry_id}/resume"
    reopened = http(payload={}, route=archive_route)
    assert reopened != attached
    eventually(lambda: sum(
        receipt.get("key") == background_job["id"] and receipt.get("action") == "attach"
        for receipt in (json.loads(path.read_text()) for path in observed.iterdir())
    ) == 2)
    resumed = eventually(lambda: next(
        (entry for entry in http(route="/v1/attention")["agents"]
         if entry["id"] == entry_id and entry["archived_at"] is None), None
    ))
    assert resumed["block"] == reopened["block"] and resumed["title"] == "Background task · release reading"
    assert resumed["background_viewer"] is True
    assert http(payload={}, route=archive_route) == reopened and open_ref(background) == reopened
    assert json.loads(jobs.read_text()) == [background_job, background_ui]
    print("PASS Archive reopens a Claude viewer on the same background session and keeps its task record")

    def archived_without_ticket():
        http(route="/v1/attention")
        with sqlite3.connect(root / "hq/attention.sqlite3") as db:
            row = db.execute("SELECT archived_at, resume_ticket FROM agent_sessions WHERE id = ?", (entry_id,)).fetchone()
        return row[0] is not None and row[1] is None

    rpc("block.close", {"session_id": reopened["session"], "block_id": reopened["block"]})
    eventually(archived_without_ticket)
    jobs.write_text(json.dumps([background_ui]))
    sessions = {space["session_id"] for space in rpc("session.list", {})["sessions"]}
    reject(409, payload={}, route=archive_route)
    assert {space["session_id"] for space in rpc("session.list", {})["sessions"]} == sessions
    jobs.write_text(json.dumps([background_job, background_ui]))
    next_jobs = jobs.with_name("fixture-background-next.json")
    next_jobs.write_text(json.dumps([background_ui]))
    failed = http(payload={}, route=archive_route)
    assert failed != reopened
    eventually(archived_without_ticket)
    assert not next_jobs.exists() and json.loads(jobs.read_text()) == [background_ui]
    attempts = [json.loads(path.read_text()) for path in observed.iterdir()]
    assert sum(item["key"] == background_job["id"] for item in attempts) == 2
    assert not any(item["key"] == background for item in attempts)
    jobs.write_text(json.dumps([background_job, background_ui]))
    retried = http(payload={}, route=archive_route)
    assert retried != failed
    eventually(lambda: sum(
        receipt.get("key") == background_job["id"] and receipt.get("action") == "attach"
        for receipt in (json.loads(path.read_text()) for path in observed.iterdir())
    ) == 3)
    assert open_ref(background) == retried
    print("PASS a missing or changed background job never starts a replacement and can be retried immediately")
    print("PASS a positively identified different Claude conversation stays live while a dormant one opens once")
    print("PASS Today attaches to an exact existing Claude background job without starting a second conversation")

    unknown_file = root / "unidentified activity.txt"
    unknown_file.touch()
    unknown_process = subprocess.Popen([str(root / "bin/codex"), "--fixture-live", str(unknown_file)],
                                       cwd=checkout, env=outside_env, stdout=subprocess.PIPE, text=True)
    stack.callback(stop, unknown_process)
    assert unknown_process.stdout.readline().strip() == "TODAY_LIVE_FIXTURE"
    try:
        open_ref(refs["codex"])
    except HTTPError as error:
        assert error.code == 409 and "could not be identified" in json.load(error)["message"]
    else:
        raise AssertionError("An unverified provider process must prevent an ambiguous resume")
    stop(unknown_process)

    live_id = str(uuid4())
    live_file = make_transcript("codex", live_id, checkout)
    layout = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
        "shell": "none", "cwd": str(checkout), "command": [
            sys.executable, "-c", "import subprocess, sys; raise SystemExit(subprocess.call(sys.argv[1:]))",
            str(root / "bin/codex"), "--fixture-live", str(live_file),
        ],
    }}}
    live = rpc("session.create", {"label": "Untracked running Codex", "initial_windows": [{"layout": layout}]})
    live_address = {"session": live["session_id"], "block": live["initial_windows"][0]["block_ids"][0]}
    eventually(lambda: any(str(live_file) in file.read_text() for file in observed.iterdir()))
    assert open_ref(live_id) == live_address, "An untracked live link must use the exact running Rex terminal"
    live_entry = archive_entry("codex", live_id)
    wait_id = uuid4().hex
    with sqlite3.connect(root / "hq/attention.sqlite3") as db:
        db.execute("""
            INSERT INTO waits (id, agent, session, block, note, until)
            SELECT ?, id, session, block, 'Wait from the archived conversation', unixepoch() + 600
            FROM agent_sessions WHERE id = ?
        """, (wait_id, live_entry))
    assert open_ref(live_id) == live_address, "An archived link must focus the exact live Rex terminal"
    assert http(payload={}, route=f"/v1/agents/{live_entry}/resume") == live_address
    assert registry(live_id) == ("codex", live_address["session"], live_address["block"], str(checkout))
    waits = http(route="/v1/attention")["waits"]
    assert any(row["id"] == wait_id and row["block"] == live_address["block"] for row in waits)
    rpc("session.destroy", {"session_id": live_address["session"]})

    parallel = str(uuid4())
    make_transcript("codex", parallel, checkout)
    def attempt(_):
        try:
            return open_ref(parallel)
        except HTTPError as error:
            assert error.code == 409 and "already starting" in json.load(error)["message"]
            return None
    with ThreadPoolExecutor(max_workers=4) as pool:
        opened = [target for target in pool.map(attempt, range(4)) if target is not None]
    assert opened and all(target == opened[0] for target in opened)
    assert eventually(lambda: registry(parallel)) == ("codex", opened[0]["session"], opened[0]["block"], str(checkout))
    assert open_ref(parallel) == opened[0]
    eventually(lambda: any(json.loads(file.read_text())["key"] == parallel for file in observed.iterdir()))
    if binary:
        typing = targets["codex"]
        if os.environ.get("COLLIE_TEST_TODAY_CONVERSATIONS") == "typing":
            shell = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "cwd": str(checkout), "command": [
                    "/bin/sh", "-c", "echo TODAY_CODEX_TERMINAL; stty raw -echo; exec /bin/cat",
                ],
            }}}
            coding = rpc("session.create", {"label": "Ongoing input fixture",
                                            "initial_windows": [{"layout": shell}]})
            typing = {"session": coding["session_id"], "block": coding["initial_windows"][0]["block_ids"][0]}
        proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=origin,
                         COLLIE_HQ_TOKEN_FILE=str(root / "hq/token"),
                         COLLIE_TODAY_CONVERSATION_PROOF=json.dumps({
                             **refs, "background": background_ui["sessionId"],
                             "rapid_first": env["TODAY_CONVERSATION_RAPID_FIRST"],
                             "rapid_second": env["TODAY_CONVERSATION_RAPID_SECOND"],
                             "typing_session": typing["session"],
                             "typing_block": typing["block"],
                         }))
        subprocess.run([str(binary), "--profile", "brief-conversations", "--proof", str(artifacts)],
                       env=proof_env, check=True, timeout=45)
    else:
        for provider, identifier in refs.items():
            open_ref(identifier, anchor=targets[provider])
            eventually(lambda: registry(identifier))
        open_ref(background_ui["sessionId"])
    viewer = eventually(lambda: registry(background_ui["sessionId"]))
    assert viewer[0] == "claude" and viewer[3] == str(checkout)
    assert open_ref(background_ui["sessionId"]) == {"session": viewer[1], "block": viewer[2]}
    for provider, identifier in refs.items():
        expected = str(checkout if provider == "codex" else root / "notes")
        record = eventually(lambda: registry(identifier))
        assert record[0] == provider and record[3] == expected
        launch = eventually(lambda: next((json.loads(file.read_text()) for file in observed.iterdir()
                                          if identifier in file.read_text()), None))
        assert launch["provider"] == provider and launch["cwd"] == expected
        assert launch["config"] == env["CODEX_HOME" if provider == "codex" else "CLAUDE_CONFIG_DIR"]
    launches = [json.loads(file.read_text()) for file in observed.iterdir()]
    if binary:
        for key in ("TODAY_CONVERSATION_RAPID_FIRST", "TODAY_CONVERSATION_RAPID_SECOND"):
            assert sum(item["key"] == env[key] for item in launches) == 1, key
    assert sum(item["key"] == parallel for item in launches) == 1
    assert sum(item["action"] == "attach" and item["key"] == background_ui["id"] for item in launches) == 1
    print("PASS Today reuses the exact live Rex process, refuses an outside duplicate, and resumes both local providers once")


def fixture_host(repo, root):
    """Give both the disposable HQ and its resume-ticket child the same provider fixtures."""
    source = repo / "hq-host.py"
    if not sys.platform.startswith("linux"):
        return source
    # The real host correctly fences unreadable Codex and Claude processes,
    # including the editor running this test under the same account. Only our
    # scripts represent providers in the fixture. Keep live, outside-Rex and
    # unidentified fixture processes in the real duplicate detection path.
    wrapper = root / "hq-host.py"
    wrapper.write_text(f"""
import os, sys
from pathlib import Path
sys.path.insert(0, {str(repo)!r})
import hq_conversations

provider_process = hq_conversations.provider_process
def fixture_provider(process, provider):
    if not provider_process(process, provider):
        return False
    expected = os.fsencode(Path(__file__).parent / "bin" / provider)
    arguments = hq_conversations.process_arguments(process)
    return arguments is not None and expected in arguments[:2]

hq_conversations.provider_process = fixture_provider
source = Path({str(source)!r})
exec(compile(source.read_bytes(), str(source), "exec"))
""")
    return wrapper


def run(root, binary, artifacts, stack):
    repo = Path(__file__).resolve().parent
    host = [sys.executable, str(fixture_host(repo, root))]
    notes = root / "notes"
    notes.mkdir()
    config = root / "config"
    (config / "collie").mkdir(parents=True)
    settings = config / "collie/today.json"
    socket = root / "rex.sock"
    fake_bin = root / "bin"
    fake_bin.mkdir()
    graph_fixture(fake_bin / "gh")
    codex = fake_bin / "codex"
    codex.write_text(f"#!{sys.executable}\n"
                     "import sys, time\n"
                     "assert sys.argv[1] == 'resume'\n"
                     "print('TODAY_CODEX_RESUMED', flush=True)\n"
                     "time.sleep(120)\n")
    codex.chmod(0o700)
    env = dict(os.environ, PATH=f"{fake_bin}:{os.environ['PATH']}", REX_SERVER=str(socket),
               XDG_CONFIG_HOME=str(config), XDG_STATE_HOME=str(root / "state"),
               XDG_DATA_HOME=str(root / "data"), COLLIE_HQ_STATE=str(root / "hq"),
               CODEX_HOME=str(root / "codex-config"), CLAUDE_CONFIG_DIR=str(root / "claude-config"))
    fixture_login.keep_path(env, Path(root) / "login-profile")
    env.pop("COLLIE_NOTES_DIR", None)
    conversation_test = os.environ.get("COLLIE_TEST_TODAY_CONVERSATIONS") and sys.platform.startswith("linux")
    if conversation_test:
        # The provider fixtures must be in the environment before Rex starts.
        fixture_path = root / "conversation-brief.json"
        fixture_path.write_text('{"did":[{"refs":[]}]}')
        conversation_fixture_data = conversation_fixture(root, fake_bin, env, notes, fixture_path)
    edit_test = os.environ.get("COLLIE_TEST_TODAY_EDITOR")
    if edit_test:
        log = root / "editor-launches"
        log.mkdir()
        env["TODAY_EDITOR_FIXTURE"] = str(log)
        nvim = fake_bin / "nvim"
        nvim.write_text(f"#!{sys.executable}\n" + r'''
import json, os, sys
from pathlib import Path
assert len(sys.argv) == 4 and sys.argv[1].startswith("+") and sys.argv[2] == "--"
folder = Path(os.environ["TODAY_EDITOR_FIXTURE"])
file = Path(sys.argv[3])
line = int(sys.argv[1][1:])
stage = folder / f"{os.getpid()}.pending"
stage.write_text(json.dumps({"file": str(file), "line": line, "cwd": os.getcwd()}))
stage.rename(stage.with_suffix(".json"))
print(f"TODAY_EDITOR {line} {file.name}", flush=True)
for message in sys.stdin:
    print("TODAY_EDITOR_INPUT " + message.strip(), flush=True)
''')
        nvim.chmod(0o700)
    serve_command = host
    if edit_test:
        gate = root / "editor-gate"
        gate.mkdir()
        env["TODAY_EDITOR_GATE"] = str(gate)
        env["PYTHONPATH"] = str(repo)
        serve_command = [sys.executable, "-c", """
import os, runpy, sys, time
from pathlib import Path
sys.argv.pop(0)
module = runpy.run_path(sys.argv[0])
original = module["open_notes_editor"]
gate = Path(os.environ["TODAY_EDITOR_GATE"])
def delayed(server, request):
    armed = gate / "armed"
    if armed.is_file():
        armed.unlink()
        (gate / "started").touch()
        deadline = time.monotonic() + 5
        while not (gate / "released").is_file() and time.monotonic() < deadline:
            time.sleep(.02)
    return original(server, request)
original.__globals__["open_notes_editor"] = delayed
module["main"]()
""", host[1]]
    if conversation_test:
        env["PYTHONPATH"] = str(repo)
        serve_command = [sys.executable, "-c", """
import hq_conversations, os, runpy, sys, time
from pathlib import Path
original = hq_conversations.find
def delayed(conversation):
    if conversation in (os.environ["TODAY_CONVERSATION_DELAY"], os.environ["TODAY_CONVERSATION_RAPID_FIRST"]):
        rapid = conversation == os.environ["TODAY_CONVERSATION_RAPID_FIRST"]
        gate = Path(os.environ["TODAY_CONVERSATION_GATE"])
        prefix = "rapid-" if rapid else ""
        gate.joinpath(prefix + "started").touch()
        deadline = time.monotonic() + 5
        while not gate.joinpath(prefix + "released").is_file() and time.monotonic() < deadline:
            time.sleep(.02)
    return original(conversation)
hq_conversations.find = delayed
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name="__main__")
""", host[1]]
    if os.environ.get("COLLIE_TEST_SLOW_TODAY") or os.environ.get("COLLIE_TEST_INBOX_COMMITS"):
        env["PYTHONPATH"] = str(repo)
        env["TODAY_SLOW_FIXTURE"] = str(root / "slow-brief")
        env["TODAY_INBOX_WRITE_GATE"] = str(root / "hold-inbox-write")
        env["TODAY_INBOX_FAILURE"] = str(root / "fail-inbox-reference-commit")
        serve_command = [sys.executable, "-c", """
import os, runpy, sys, time
from pathlib import Path
import hq_today
import hq_notes_git

snapshot = hq_today.snapshot
def slow_snapshot(db, requested=None, action=None, now=None):
    marker = Path(os.environ["TODAY_SLOW_FIXTURE"])
    if requested is not None and marker.exists():
        marker.unlink()
        time.sleep(2.25)
    if action is not None:
        gate = Path(os.environ["TODAY_INBOX_WRITE_GATE"])
        deadline = time.monotonic() + 5
        while gate.is_file() and time.monotonic() < deadline:
            time.sleep(.02)
    return snapshot(db, requested, action, now)

hq_today.snapshot = slow_snapshot
send = hq_notes_git.send
def maybe_fail_reference(ref, message, expected):
    marker = Path(os.environ["TODAY_INBOX_FAILURE"])
    if message.strip() == "commit" and marker.exists():
        marker.unlink()
        raise ValueError("Injected reference commit failure")
    return send(ref, message, expected)
hq_notes_git.send = maybe_fail_reference
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name="__main__")
""", host[1]]
    rex = shutil.which("rex")
    cfg = root / "init.lua"
    cfg.touch()
    server = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                               str(root / "rex"), "--config", str(cfg), "--restore=false"], env=env,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              start_new_session=True)
    stack.callback(stop, server)
    eventually(socket.is_socket)
    ids = {}
    targets = {}
    for provider in ("claude", "codex"):
        layout = {"block": {"label": f"{provider.title()} fixture",
                            "flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "cwd": str(notes), "command": [
                                "/bin/sh", "-c", f"echo TODAY_{provider.upper()}_TERMINAL; exec /bin/cat",
                            ]}}}
        app = json.loads(invoke([rex, "--server", str(socket), "api", "call", "session.create", "-"],
                                input=json.dumps({"label": provider, "initial_windows": [{"layout": layout}]}),
                                env=env))
        targets[provider] = {"session": app["session_id"],
                             "block": app["initial_windows"][0]["block_ids"][0]}
        ids[provider] = str(uuid4())
        target = targets[provider]
        hook_env = dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"])
        hook = {"hook_event_name": "SessionStart", "source": "startup", "session_id": ids[provider],
                "cwd": str(notes), "session_title": f"{provider.title()} fixture"}
        invoke(host + [f"{provider}-hook"], env=hook_env, input=json.dumps(hook))
        if provider == "claude":
            invoke(host + ["link-pr", "fixture/today#42"], env=hook_env)
    if binary:
        def pane(name, marker):
            return {"block": {"label": name, "flavor": "com.superlogical.terminal.shell",
                              "options": {"shell": "none", "cwd": str(notes), "command": [
                                  "/bin/sh", "-c", f"echo {marker}; exec /bin/cat",
                              ]}}}
        scratch = {"session_id": targets["codex"]["session"], "window_label": "Today scratch",
                   "layout": {"split": {"direction": "horizontal",
                                        "before": pane("Today scratch", "TODAY_SCRATCH_READY"),
                                        "after": pane("Today peer", "TODAY_PEER_READY")}}}
        invoke([rex, "--server", str(socket), "api", "call", "session.new_window", "-"],
               input=json.dumps(scratch), env=env)
    day = date.today()
    inbox, yday, before = snapshot_fixture(notes, day, ids)
    copy_test = os.environ.get("COLLIE_TEST_COPY_BRIEF")
    if copy_test:
        (notes / "briefs" / f"{yday}.json").write_text(json.dumps({
            "version": 1, "date": yday,
            "did": [{"title": "Yesterday's completed review", "text": "Checked the rollout."}],
            "items": [{"tag": "waiting", "text": "Check yesterday's decision", "source": "retro",
                       "refs": [{"kind": "doc", "label": "Planning note [phase 2]",
                                 "url": "https://example.invalid/notes/(phase2)"}]}],
        }))
    if conversation_test:
        source = next(notes.glob(f"*/{day}.json"))
        document = json.loads(source.read_text())
        additions = json.loads(fixture_path.read_text())["did"]
        document["did"][0]["refs"].extend(additions[0]["refs"])
        document["did"][1:1] = additions[1:]
        source.write_text(json.dumps(document))
    original_files = {p.relative_to(notes): hashlib.sha256(p.read_bytes()).digest()
                      for p in notes.rglob("*") if p.is_file()}
    invoke(["git", "init", "-q"], cwd=notes)
    invoke(["git", "add", "."], cwd=notes)
    invoke(["git", "-c", "user.name=Fixture", "-c", "user.email=f@example.invalid",
            "commit", "-qm", "Fixture notes"], cwd=notes)
    commit = invoke(["git", "rev-parse", "HEAD"], cwd=notes)
    service = None
    origin = None
    token = None

    def start():
        nonlocal service, origin, token
        if service:
            stop(service)
        port = origin.rsplit(":", 1)[1] if origin else "0"
        service = subprocess.Popen(serve_command + ["serve", "--port", port], env=env, text=True,
                                   stdout=subprocess.PIPE, start_new_session=True)
        stack.callback(stop, service)
        ready = service.stdout.readline()
        assert ready.startswith("HQ listening"), ready
        origin = "http://" + ready.split()[-1]
        token = (root / "hq/token").read_text().strip()

    def http(query="", payload=None, auth=True, route="/v1/today"):
        request = Request(origin + route + query,
                          data=json.dumps(payload).encode() if payload is not None else None,
                          headers={"Authorization": f"Bearer {token}"} if auth else {})
        with urlopen(request, timeout=8) as response:
            return json.load(response)

    def reject(code, *args, **kwargs):
        try:
            http(*args, **kwargs)
        except HTTPError as error:
            assert error.code == code, error.code
            return
        raise AssertionError(f"Expected HTTP {code}")

    start()
    assert not http()["configured"]
    reject(404, auth=False)
    reject(409, "?date=" + quote("../wiki/inbox.md"))
    verify_fyi_retag(root, settings, day, http)
    settings.write_text(json.dumps({"notes_root": str(notes)}))
    start()
    counts = eventually(lambda: http(route="/v1/attention")["today_counts"])
    first = http()
    assert first["days"] == [before, yday, str(day)] and first["brief"]["format"] == "json"
    assert len(first["brief"]["did"][0]["refs"]) == (7 if conversation_test else 3), first
    if copy_test:
        item, = first["triage"]["brief"]
        assert first["brief"].get("items") == [item], first["brief"]
        after = http(payload={"item": item["id"], "action": "done", "day": str(day), "scope": first["scope"]})
        assert not after["triage"]["brief"] and after["brief"]["items"] == [item]
        historical = http("?date=" + yday)
        assert not historical["triage"]["brief"]
        assert [row["title"] for row in historical["brief"]["items"]] == ["Check yesterday's decision"]
        if binary:
            ui = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=origin,
                      COLLIE_HQ_TOKEN_FILE=str(root / "hq/token"), COLLIE_TODAY_PROOF=f"copy:{yday}")
            subprocess.run([str(binary), "--profile", "fixture-today-copy", "--proof", str(artifacts)],
                           env=ui, check=True, timeout=30)
        assert invoke(["git", "status", "--porcelain"], cwd=notes) == ""
        print("PASS a brief keeps its dated commitments after triage and across historic dates")
        return
    if conversation_test:
        verify_conversations(http, reject, rex, socket, env, root, conversation_fixture_data,
                             targets, binary, artifacts, origin, stack)
        assert invoke(["git", "status", "--porcelain"], cwd=notes) == ""
        return
    assert [entry["name"] for entry in first["brief"]["meetings"]] == [
        "Earlier meeting", "Upcoming meeting", "Calendar time unavailable"]
    assert first["brief"]["meetings"][-1]["clock"] == "--:--"
    # Web links keep kind "url" for older apps and name their source for the chip.
    assert [(ref["kind"], ref["source"]) for ref in first["brief"]["next"][0]["refs"]] == [("url", "jira"), ("url", "slack")]
    assert first["brief"]["meetings"][1]["refs"] == [
        {"label": "event", "kind": "url", "value": "https://calendar.example.test/event/upcoming", "source": "meeting"}]
    assert first["brief"]["window_label"] and first["clock"]["label"]
    assert http("?date=" + yday)["brief"]["issue"] and http("?date=" + before)["brief"]["format"] == "markdown"
    triage = first["triage"]
    assert len(triage["items"]) == 7 and triage["more"] == 4 and triage["fyi"] == 12
    assert counts == {
        "updated_at": counts["updated_at"], "slice": len(triage["items"]) + len(triage["brief"]),
        "brief": len(triage["brief"]), "open": 11, "fyi": 12, "error": None,
    }
    assert http(route="/v1/attention")["today_counts"] == counts
    assert [item["title"] for item in triage["items"][-2:]] == ["Nudge fixture", "Stale fixture"]
    assert triage["items"][0]["updates"][0]["text"] == "First update"
    assert triage["items"][0]["due"] == str(day)
    due = triage["items"][0]["id"]
    scope = first["scope"]
    source_query = f"/source?item={due}&scope={scope}"
    context = http(source_query + "&view=inbox")
    assert first["inbox_context"] and context["title"] == "wiki/inbox.md"
    center = context["inbox"]["focus"] - context["inbox"]["first"]
    assert "Due fixture zero" in context["inbox"]["lines"][center]
    unchanged = inbox.read_bytes()
    try:
        inbox.write_bytes(b"\n" + unchanged)
        moved = http(source_query + "&view=inbox")["inbox"]
        assert moved["focus"] == context["inbox"]["focus"] + 1
        assert moved["lines"][moved["focus"] - moved["first"]] == context["inbox"]["lines"][center]
    finally:
        inbox.write_bytes(unchanged)
    reject(409, f"/source?item={due}&scope=other&view=inbox")
    reject(409, source_query + "&view=../unrelated")
    assert "Trace the scheduler evidence" in http(source_query)["markdown"]
    reject(404, source_query, auth=False)
    reject(409, f"/source?item=../outside&scope={scope}")
    reject(409, payload={"item": due, "action": "done", "day": yday, "scope": first["scope"]})
    reject(409, payload={"item": due, "action": "done", "day": str(day), "scope": "another checkout"})
    if edit_test:
        def rpc(method, values):
            return json.loads(invoke([rex, "--server", str(socket), "api", "call", method, "-"],
                                     input=json.dumps(values), env=env))

        settings.write_text(json.dumps({"notes_root": str(notes),
                                        "notes_editor": ["nvim", "+{line}", "--", "{file}"]}))
        if binary:
            editor_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=origin,
                              COLLIE_HQ_TOKEN_FILE=str(root / "hq/token"), COLLIE_TODAY_PROOF=due)
            subprocess.run([str(binary), "--profile", "today-editor-focus", "--proof", str(artifacts)],
                           env=dict(editor_env, COLLIE_TODAY_EDITOR_PROOF="focus"),
                           check=True, timeout=45)
            briefs = notes / "briefs"
            for name, mode in ((f"{yday}.md", "repair"), (f"{day}.json", "missing")):
                path = briefs / name
                content = path.read_bytes()
                path.unlink()
                try:
                    subprocess.run([str(binary), "--profile", f"today-editor-{mode}", "--proof", str(artifacts)],
                                   env=dict(editor_env, COLLIE_TODAY_EDITOR_PROOF=mode),
                                   check=True, timeout=45)
                finally:
                    path.write_bytes(content)
        verify_notes_editor(root, notes, inbox, first, targets, day, yday, http, reject, rpc)
        assert invoke(["git", "rev-parse", "HEAD"], cwd=notes) == commit
        assert invoke(["git", "status", "--porcelain"], cwd=notes) == ""
        return
    if os.environ.get("COLLIE_TEST_INBOX_COMMITS"):
        verify_inbox_commits(root, notes, inbox, settings, first, http, start)
        if binary:
            before_ui = invoke(["git", "rev-parse", "HEAD"], cwd=notes).strip()
            hook = notes / ".git/hooks/pre-commit"
            hook.write_text('#!/bin/sh\necho "Review the inbox wording before saving" >&2\nexit 1\n')
            hook.chmod(0o755)
            proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=origin,
                             COLLIE_HQ_TOKEN_FILE=str(root / "hq/token"), COLLIE_TODAY_PROOF=due,
                             COLLIE_TODAY_INBOX_COMMIT_PROOF="1",
                             COLLIE_TODAY_INBOX_HOOK=str(hook))
            subprocess.run([str(binary), "--profile", "fixture-today-git", "--proof", str(artifacts)],
                           env=proof_env, check=True, timeout=50)
            assert not hook.exists()
            assert inbox.read_bytes() == unchanged
            assert invoke(["git", "rev-list", "--count", f"{before_ui}..HEAD"], cwd=notes).strip() == "4"
        return
    if binary:
        proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=origin,
                         COLLIE_HQ_TOKEN_FILE=str(root / "hq/token"), COLLIE_TODAY_PROOF=due)
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "app-home")
        seconds = int(env.get("COLLIE_TODAY_SOAK_SECONDS", "0"))
        app = [str(binary), "--profile", "fixture-today", "--proof", str(artifacts)]
        subprocess.run(app, env=dict(proof_env, COLLIE_TODAY_PROOF="phone"), check=True, timeout=30)
        subprocess.run(app, env=proof_env, check=True, timeout=55 + seconds)
        observed = http()
        if seconds and observed["today"] != str(day):
            assert observed["triage"]["handled"] == 0
            with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                assert db.execute("SELECT count(*) FROM today_actions WHERE root = ? AND day = ?",
                                  (first["scope"], str(day))).fetchone() == (1,)
            print("PASS the new day resets visible triage and preserves the prior day's saved action")
            return
        assert observed["triage"]["handled"] == 1
        if os.environ.get("COLLIE_TEST_TODAY_REVIEW_RETURN"):
            path = notes / "briefs" / f"{before}.json"
            current_path = notes / "briefs" / f"{day}.json"
            current_contents = current_path.read_bytes()
            current = json.loads(current_contents)
            link = {"kind": "pr", "label": "Review the earlier rollout", "repo": "Fixture/Today", "number": 42}
            path.write_text(json.dumps({
                "version": 1, "date": before,
                "generated_at": f"{before}T08:00:00-05:00",
                "window": {"from": f"{before}T07:30:00-05:00", "to": f"{before}T08:00:00-05:00"},
                "did": [{"title": "Earlier rollout", "text": "A historical brief reading position.", "refs": [link]}],
                "outlook": {"meetings": [], "next": []}, "items": [],
            }))
            current["items"][0]["refs"] = [dict(link, label="Review the follow-up")]
            current_path.write_text(json.dumps(current))
            try:
                subprocess.run([str(binary), "--profile", "fixture-today-back", "--proof", str(artifacts)],
                               env=dict(proof_env, COLLIE_TODAY_PROOF=f"review-return:{before}",
                                        COLLIE_TODAY_REWRITE_FILE=str(path)),
                               check=True, timeout=30)
            finally:
                path.unlink(missing_ok=True)
                current_path.write_bytes(current_contents)
        old = targets["codex"]
        invoke([rex, "--server", str(socket), "api", "call", "block.close", "-"], env=env,
               input=json.dumps({"session_id": old["session"], "block_id": old["block"]}))

        def codex_agent():
            return next(agent for agent in http(route="/v1/attention")["agents"]
                        if agent["provider"] == "codex")

        eventually(lambda: codex_agent()["archived_at"])
        subprocess.run(app, check=True, timeout=30,
                       env=dict(proof_env, COLLIE_TODAY_RESUME_PROOF="1", COLLIE_TODAY_SAVED_WIDTH="1"))
        resumed = codex_agent()
        assert resumed["block"] != old["block"] and resumed["archived_at"] is None
        print("PASS archived Codex opens the same conversation from a Today session reference")
    else:
        changed = http(payload={"item": due, "action": "done", "day": str(day), "scope": first["scope"]})
        assert changed["triage"]["handled"] == 1
    assert http(route="/v1/attention")["today_counts"]["slice"] == counts["slice"] - 1
    old = http()
    start()
    assert http()["triage"] == old["triage"], "Daily decisions did not survive restart"
    assert invoke(["git", "status", "--porcelain"], cwd=notes) == ""
    assert invoke(["git", "rev-parse", "HEAD"], cwd=notes) == commit
    assert all(hashlib.sha256((notes / path).read_bytes()).digest() == digest
               for path, digest in original_files.items())
    print("PASS Git history and notes bytes are unchanged after triage writes and the host restart")

    start_items = http()["triage"]["items"]
    target = start_items[1]
    lines = inbox.read_text().splitlines()
    inbox.write_text("\n".join(line for line in lines if target["title"] not in line) + "\n")
    refreshed = http()["triage"]
    assert len(refreshed["items"]) == len(start_items) and target["id"] not in {item["id"] for item in refreshed["items"]}
    assert refreshed["handled"] == 1 and due not in {item["id"] for item in refreshed["items"]}
    next_item = refreshed["items"][0]["id"]
    action = {"action": "done", "day": str(day), "item": next_item, "scope": first["scope"]}
    def write(_):
        try:
            http(payload=action)
            return 200
        except HTTPError as error:
            return error.code
    with ThreadPoolExecutor(max_workers=2) as pool:
        assert sorted(pool.map(write, range(2))) == [200, 409]
    inbox.rename(inbox.with_suffix(".backup"))
    (root / "outside.md").write_text("Content outside notes")
    inbox.symlink_to(root / "outside.md")
    current = http()
    assert current["triage"]["issue"] and "outside notes" not in json.dumps(current)
    unavailable = http(route="/v1/attention")["today_counts"]
    assert unavailable["error"] and all(unavailable[key] == 0 for key in ("slice", "brief", "open", "fyi"))
    inbox.unlink()
    assert "No inbox" in http()["triage"]["issue"]
    inbox.with_suffix(".backup").rename(inbox)
    assert http()["triage"]["issue"] is None
    assert http(route="/v1/attention")["today_counts"]["error"] is None
    print("PASS Today publishes exact daily counts at startup and after actions, and distinguishes a missing inbox")
    source = notes / "wiki" / f"{day - timedelta(days=22)} morning.md"
    source.rename(source.with_suffix(".backup"))
    source.symlink_to(root / "outside.md")
    reject(409, source_query)
    source.unlink()
    source.with_suffix(".backup").rename(source)
    too_large = notes / "briefs" / f"{day - timedelta(days=7)}.json"
    too_large.write_bytes(b" " * (hq_today.LIMIT + 1))
    broken = http("?date=" + too_large.stem)["brief"]
    assert broken["format"] == "missing" and "too large" in broken["issue"]
    print("PASS frozen slice refills outside removals, rejects duplicate or stale actions, and recovers from missing files")
    verify_day_rollover(env, day, due)
    snapshot = http()
    result = snapshot
    scope = snapshot["scope"]
    for item in snapshot["triage"]["items"] + snapshot["triage"]["brief"]:
        result = http(payload={"action": "done", "day": str(day), "item": item["id"], "scope": scope})
    assert not result["triage"]["items"] and not result["triage"]["brief"]
    inbox.write_text(inbox.read_text().replace("## Open\n", f"## Open\n- [ ] {day} #mine New afternoon work\n"))
    after = http()["triage"]
    assert not after["items"] and after["had_items"] and after["more"] > 0
    if binary:
        subprocess.run([str(binary), "--profile", "fixture-today-complete", "--proof", str(artifacts)],
                       env=dict(proof_env, COLLIE_TODAY_PROOF=f"complete:{after['more']}"),
                       check=True, timeout=25)
    print("PASS finishing today's slice leaves it finished after afternoon additions")
    large = "\n".join(f"- [ ] {day} #mine Work item {index} with fixture details" for index in range(4000))
    inbox.write_text("## Open\n" + large + "\n")
    started = time.monotonic()
    summary = http()["triage"]
    assert time.monotonic() - started < 3
    assert not summary["items"] and summary["more"] == 4000
    print("PASS a 4,000-item inbox reads within the client timeout and does not refill a finished slice")


def verify_fyi_retag(root, settings, day, http):
    for count in (1, hq_today.MAX_TRIAGE + 1):
        notes = root / f"retag-{count}"
        wiki = notes / "wiki"
        wiki.mkdir(parents=True)
        invoke(["git", "init", "-q"], cwd=notes)
        inbox = wiki / "inbox.md"
        original = "## Open\n" + "".join(
            f"- [ ] {day} #mine Rollout item {index:02d}\n" for index in range(count)
        )
        inbox.write_text(original)
        settings.write_text(json.dumps({"notes_root": str(notes)}))
        first = http()["triage"]
        moved = first["items"][0]
        previous = {item["id"] for item in first["items"]}
        inbox.write_text(original.replace(f"#mine {moved['title']}", f"#fyi {moved['title']}"))
        refreshed = http()["triage"]
        actionable = {item["id"] for item in refreshed["items"]}
        assert [item["id"] for item in refreshed["skim"]] == [moved["id"]]
        assert moved["id"] not in actionable and refreshed["fyi"] == 1, refreshed
        assert previous - {moved["id"]} <= actionable, refreshed
        assert len(actionable - previous) == first["more"] and refreshed["more"] == 0, refreshed
        counts = http(route="/v1/attention")["today_counts"]
        assert counts["slice"] == counts["open"] == len(actionable) and counts["fyi"] == 1
    print("PASS retagging a frozen inbox item as FYI moves it to Skim and refills from actionable work when available")


def verify_day_rollover(environment, day, due):
    from unittest.mock import patch

    host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")))
    timezone_offset = timezone.utc
    first = datetime.combine(day, datetime.min.time(), tzinfo=timezone_offset) + timedelta(hours=12)
    tomorrow = first + timedelta(days=1)
    state = Path(environment["COLLIE_HQ_STATE"])
    with patch.dict(os.environ, environment), host["open_db"](state) as db:
        current = hq_today.snapshot(db, now=first)
        db.commit()
        next_day = hq_today.snapshot(db, now=tomorrow)
        db.commit()
        assert next_day["day"] == str(tomorrow.date()) and next_day["triage"]["handled"] == 0
        assert next_day["brief"]["format"] == "missing"
        assert due in {item["id"] for item in next_day["triage"]["items"]}, "Tomorrow snooze did not expire"
        browsed = hq_today.snapshot(db, current["day"], now=tomorrow)
        assert browsed["day"] == current["day"] and browsed["today"] == next_day["today"]
    print("PASS host date rollover resets daily handling while browsing stays on the chosen brief")


def verify_action_history():
    day = date(2026, 11, 23)
    now = 10000
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        hq_today.migrate(db)
        db.executemany(
            "INSERT INTO today_actions VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            [("notes-a", str(day), f"item-{index}", "done", f"Task {index}", None,
              f"token-{index}", now - (700 if index < 2 else index))
             for index in range(21)]
            + [("notes-b", str(day), "separate", "done", "Another inbox", None, "other", now)],
        )
        triage = hq_today.todays_triage(db, "notes-a", day, {}, [], None, now)
        history = triage["history"]
        assert len(history) == 20 and triage["handled"] == 21
        assert history[0]["item"] == "item-2" and history[-1]["item"] == "item-1"
        assert history[-1]["undo_token"] is None
        assert triage["undo"] == {"token": "token-2", "title": "Task 2"}

        def undo(token, state):
            return hq_today.apply_triage(db, "notes-a", day, state, {
                "scope": "notes-a", "day": str(day), "action": "undo", "item": token,
            }, now)

        assert undo("token-3", triage) == "item-3"
        updated = hq_today.todays_triage(db, "notes-a", day, {}, [], None, now)
        for invalid in ("token-3", "token-1", "other", None):
            try:
                undo(invalid, updated)
            except ValueError:
                pass
            else:
                raise AssertionError("A used, expired, or foreign decision remained undoable")
        assert updated["undo"] == triage["undo"] and updated["handled"] == 20
    print("PASS recent Today actions are bounded, expired tokens cannot undo, and other inboxes stay isolated")


def verify_slice_waits_for_ingest():
    day = date(2026, 12, 3)
    now = int(datetime(2026, 12, 3, 8).timestamp())

    def inbox(*titles):
        return hq_today.parse_inbox(["## Open", *(f"- [ ] {day} #mine **{title}** - [[Source]]" for title in titles)])

    with sqlite3.connect(":memory:") as db, patch.object(hq_today, "slice_waits", return_value=True):
        db.row_factory = sqlite3.Row
        hq_today.migrate(db)
        before = inbox("Old task", "Handled while waiting")
        waiting = hq_today.todays_triage(db, "notes-a", day, before, [], None, now)
        assert [item["title"] for item in waiting["items"]] == ["Old task", "Handled while waiting"]
        assert db.execute("SELECT count(*) FROM today_days").fetchone()[0] == 0, "picked the slice while ingesting"
        handled = next(key for key, item in before.items() if item.title == "Handled while waiting")
        db.execute("INSERT INTO today_actions VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                   ("notes-a", str(day), handled, "done", "Handled while waiting", None, "token", now))
        hq_today.slice_waits.return_value = False
        after = inbox("Old task", "From yesterday's meeting")
        picked = hq_today.todays_triage(db, "notes-a", day, after, [], None, now)
        assert [item["title"] for item in picked["items"]] == ["Old task", "From yesterday's meeting"]
        slots = json.loads(db.execute("SELECT slots FROM today_days").fetchone()["slots"])
        assert handled in slots and len(slots) == 3, slots
    print("PASS today's slice waits for an ingesting brief run, then takes its new items and keeps handled slots")


def verify_inbox_splices():
    day = date(2026, 11, 24)
    text = ("## Open\r\n\r\n- [ ] 2026-11-16 #waiting Ask ops about DNS\r\n"
            "- [ ] 2026-11-05 #fyi Watch releases\r\n\r\n## Done")
    item = next(iter(hq_today.parse_inbox(text.splitlines()).values())).view()
    changed, record = hq_today.complete_inbox(text, item, day)
    assert changed.endswith("- [x] 2026-11-16 #waiting Ask ops about DNS **Done 2026-11-24.**")
    assert hq_today.reopen_inbox(changed, item["id"], record) == text
    edited = changed.replace("2026-11-24.", "2026-11-25.").replace("Watch releases", "Review releases")
    assert hq_today.reopen_inbox(edited, item["id"], record) == text.replace("Watch", "Review")
    missing = text.removesuffix("\r\n\r\n## Done")
    newly_done, edit = hq_today.complete_inbox(missing, item, day)
    assert "## Done\r\n\r\n- [x]" in newly_done
    assert hq_today.reopen_inbox(newly_done, item["id"], edit) == missing
    brief = {"tag": "waiting", "title": "Nudge security — renewal", "source": "standup",
             "refs": [{"kind": "pr", "value": "sample/alpha#5", "label": "[PR]"},
                      {"kind": "session", "value": uuid4().hex, "label": "Terminal"}]}
    kept, meta = hq_today.keep_inbox(text, brief, day)
    inserted = ("- [ ] 2026-11-24 #waiting Nudge security - renewal (standup; morning brief)"
                " [PR](https://github.com/sample/alpha/pull/5)")
    assert f"DNS\r\n{inserted}\r\n- [ ] 2026-11-05" in kept
    assert hq_today.unkeep_inbox(kept, meta) == text
    try:
        hq_today.keep_inbox(kept, brief, day)
    except ValueError as error:
        assert "already" in str(error)
    else:
        raise AssertionError("An identical kept brief item was inserted twice")
    print("PASS inbox edits preserve CRLF, missing final newline, edited Done dates, and unrelated lines")


if __name__ == "__main__":
    verify_action_history()
    verify_slice_waits_for_ingest()
    verify_inbox_splices()
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    artifacts = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path("artifacts/today")
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-today-")))
        run(root, binary, artifacts, stack)
