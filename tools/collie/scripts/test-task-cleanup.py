#!/usr/bin/env python3
"""Test task cleanup through an isolated HQ instance, Rex server and Git repo."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
import select
import signal
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4
import fixture_login
from fixture_host import fixture_host


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=8)


def run(root, stack, binary=None, output=None):
    env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull,
               COLLIE_HQ_STATE=str(root / "hq"), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), HOME=str(root / "home"),
               CLAUDE_CONFIG_DIR=str(root / "claude"), CODEX_HOME=str(root / "codex"))
    Path(env["HOME"]).mkdir()
    main = root / "main"
    main.mkdir()
    linked = root / "work tree"
    nearby = root / "work tree-other"
    nearby.mkdir()

    def git(directory, *args):
        return subprocess.check_output(["git", "-C", directory, "-c", "user.name=Fixture",
                                        "-c", "user.email=fixture@example.invalid", *args],
                                       env=env, text=True).strip()

    git(main, "init", "-q", "-b", "main")
    (main / ".gitignore").write_text("private.env\n")
    git(main, "add", ".gitignore")
    git(main, "commit", "-qm", "Baseline")
    git(main, "worktree", "add", "-qb", "feature", linked)
    reference = git(main, "rev-parse", "refs/heads/feature")
    nested = linked / "nested"
    nested.mkdir()
    alias = root / "alternate path"
    alias.symlink_to(nested, target_is_directory=True)

    fixture_bin = root / "bin"
    fixture_bin.mkdir()
    env["MISE_DATA_DIR"] = str(root / "mise")
    env["PATH"] = f"{fixture_bin}{os.pathsep}{env['PATH']}"
    fixture_login.keep_path(env, root / "login-profile")
    tuicr = fixture_bin / "tuicr-reviews"
    registry = root / "reviews.json"
    entry = json.dumps([{"kind": "legacy", "worktree": str(linked), "base": "main",
                         "branch": "feature", "summary": "fixture review"}])
    registry.write_text(entry)
    change_during_run = root / "late-change"
    change_during_move = root / "move-change"
    pause_review = root / "pause-review"
    review_paused = root / "review-paused"
    release_review = root / "release-review"
    pause_move = root / "pause-move"
    move_paused = root / "move-paused"
    release_move = root / "release-move"
    real_git = shutil.which("git")
    assert real_git
    git_wrapper = fixture_bin / "git"
    git_wrapper.write_text(f"""#!{sys.executable}
import os
from pathlib import Path
import subprocess
import sys
import time
args = sys.argv[1:]
command = [{real_git!r}, *args]
moving = args[-5:-2] == ["worktree", "move", "--"] and args[-2] == {str(linked)!r}
if moving and Path({str(pause_move)!r}).exists():
    subprocess.run(command, check=True)
    Path({str(move_paused)!r}).write_text(args[-1])
    deadline = time.monotonic() + 12
    while not Path({str(release_move)!r}).exists() and time.monotonic() < deadline:
        time.sleep(.02)
elif moving and Path({str(change_during_move)!r}).exists():
    subprocess.run(command, check=True)
    (Path(args[-1]) / "private.env").write_text("created while Git moved the worktree")
else:
    os.execv(command[0], command)
""")
    git_wrapper.chmod(0o755)
    github = fixture_bin / "gh"
    hosted_pull = root / "hosted-pull.json"
    github.write_text(f"""#!{sys.executable}
from pathlib import Path
import sys
if (sys.argv[1:6] == ["api", "--hostname", "github.com", "--method", "GET"]
    and sys.argv[6:] in (["repos/example/fixture/pulls/17"], ["repos/example/upstream/pulls/17"])):
    print(Path({str(hosted_pull)!r}).read_text())
else:
    sys.exit(19)
""")
    github.chmod(0o755)
    background = root / "claude-jobs.json"
    background.write_text("[]")
    for provider in ("claude", "codex"):
        cli = fixture_bin / provider
        resume_flag = "--resume" if provider == "claude" else "resume"
        cli.write_text(f"""#!{sys.executable}
import os
from pathlib import Path
import sys
if {provider!r} == "claude" and sys.argv[1:] == ["agents", "--json"]:
    print(Path({str(background)!r}).read_text())
elif len(sys.argv) >= 3 and sys.argv[1] == {resume_flag!r}:
    Path({str(root / (provider + "-resumed"))!r}).write_text(sys.argv[2])
    os.execl("/bin/cat", "cat")
else:
    sys.exit(19)
""")
        cli.chmod(0o755)
    tuicr.write_text(f"""#!{sys.executable}
import json
from pathlib import Path
import sys
import time
registry = Path({str(registry)!r})
args = sys.argv[1:]
if args == ["list", "--json"]:
    print(registry.read_text())
elif args == ["rm", "--worktree", {str(linked)!r}, "--base", "main", "--branch", "feature"]:
    if Path({str(pause_review)!r}).exists():
        Path({str(review_paused)!r}).touch()
        deadline = time.monotonic() + 12
        while not Path({str(release_review)!r}).exists() and time.monotonic() < deadline:
            time.sleep(.02)
        sys.exit(20)
    registry.write_text("[]")
    if Path({str(change_during_run)!r}).exists():
        (Path({str(linked)!r}) / "private.env").write_text("created after the terminal stopped")
elif (len(args) == 7 and args[0:2] == ["rm", "--worktree"] and args[3:6] == ["--base", "main", "--branch"]
      and Path(args[2]).parent == Path({str(root)!r})
      and args[6] in ("archived-claude", "archived-codex", "recheck-claude", "recheck-codex")):
    entries = json.loads(registry.read_text())
    remaining = [entry for entry in entries if (entry["worktree"], entry["base"], entry["branch"])
                 != (args[2], args[4], args[6])]
    if remaining == entries:
        sys.exit(19)
    registry.write_text(json.dumps(remaining))
else:
    sys.exit(19)
""")
    tuicr.chmod(0o755)

    rex = shutil.which("rex")
    assert rex, "Rex is required for the task cleanup fixture."
    socket = root / "rex.sock"
    config = root / "rex.lua"
    config.touch()
    env.update(REX_SERVER=str(socket), COLLIE_SOCKET=str(socket))
    server = subprocess.Popen(
        [rex, "server", "run", "--listen", f"unix://{socket}", "--config", str(config),
         "--restore=false", "--state-dir", str(root / "rex")],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env,
    )
    stack.callback(stop, server)
    deadline = time.monotonic() + 5
    while not socket.is_socket():
        assert time.monotonic() < deadline and server.poll() is None, "Fixture Rex did not start."
        time.sleep(.03)
    state = root / "hq" / "attention.sqlite3"
    state.parent.mkdir()
    legacy_marker = "0" * 32
    with sqlite3.connect(state) as db:
        db.execute("CREATE TABLE agent_archive_cleaned (agent TEXT PRIMARY KEY, archived_at INTEGER NOT NULL)")
        db.execute("INSERT INTO agent_archive_cleaned VALUES (?, ?)", (legacy_marker, 1))

    def rex_call(method, data):
        return json.loads(subprocess.check_output([rex, "--server", str(socket), "api", "call", method, "-"],
                                                 input=json.dumps(data), env=env, text=True, timeout=6))

    def pane(directory, label):
        return {"block": {"flavor": "com.superlogical.terminal.shell", "label": label,
                          "options": {"cwd": str(directory), "shell": "none", "command": ["/bin/cat"]}}}

    def space(label, layout):
        row = rex_call("session.create", {"label": label, "initial_windows": [{"layout": layout}]})
        return row["session_id"], row["initial_windows"][0]["block_ids"]

    def close(session, block):
        rex_call("block.close", {"session_id": session, "block_id": block})

    session, (primary, sibling) = space("Fixture space", {"split": {
        "direction": "horizontal", "before": pane(linked, "Primary"),
        "after": pane(nearby, "Supporting shell"),
    }})
    other_session, (other,) = space("Another task", pane(alias, "Terminal in the same checkout"))
    main_session, (main_block,) = space("Protected main", pane(main, "Main checkout"))
    scripts = Path(__file__).resolve().parent
    host = [sys.executable, str(fixture_host(scripts, root))]
    clock = root / "archive-clock" if os.environ.get("COLLIE_TEST_ARCHIVE_GENERATION") else None
    service_command = host
    if clock is not None:
        env["HQ_TEST_ARCHIVE_CLOCK"] = str(clock)
        env["PYTHONPATH"] = str(scripts)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path

class Clock:
    def __getattr__(self, name):
        return getattr(time, name)

    def time(self):
        try:
            return float(Path(os.environ["HQ_TEST_ARCHIVE_CLOCK"]).read_text())
        except FileNotFoundError:
            return time.time()

sys.argv.pop(0)
main = runpy.run_path(sys.argv[0])["main"]
main.__globals__["time"] = Clock()
main()
""", host[1]]

    def start_service():
        service = subprocess.Popen([*service_command, "serve", "--port", "0"], stdout=subprocess.PIPE, env=env, text=True)
        stack.callback(stop, service)
        return service, "http://" + service.stdout.readline().split()[-1]

    service, endpoint = start_service()
    token_file = root / "hq" / "token"
    token = token_file.read_text().strip()

    def http(route, data=None, status=200, credential=token):
        if data is not None:
            data = json.dumps(data).encode()
        req = Request(endpoint + route, data, headers={
            "Authorization": f"Bearer {credential}", "Content-Type": "application/json",
        })
        try:
            with urlopen(req, timeout=15) as response:
                assert response.status == status
                return json.load(response)
        except HTTPError as failure:
            assert failure.code == status, failure.read()
            return None if status == 404 else json.load(failure)

    def address(block, agent=None, space=session):
        return {"session": space, "block": block, "agent": agent}

    def preview(block, agent=None, status=200, credential=token, space=session):
        return http("/v1/task-cleanup/preview", address(block, agent, space), status, credential)

    def steps(plan, kind):
        return [row for row in plan["steps"] if row["kind"] == kind]

    def read_result(run, timeout=15):
        deadline = time.monotonic() + timeout
        while True:
            result = http(f"/v1/task-cleanup/runs/{run['id']}")
            if result["finished"]:
                return result
            assert time.monotonic() < deadline, result
            time.sleep(.05)

    preview(primary, status=404, credential="invalid")
    assert "conversation changed" in preview(primary, agent=uuid4().hex, status=409)["message"]
    wait = dict(env, REX_SESSION=session, REX_BLOCK=primary)
    subprocess.run([*host, "wait", "--seconds", "600", "Wait for the fixtures"], env=wait, check=True)
    plan = preview(primary)
    assert plan["space"] == "Fixture space" and plan["title"] == "Primary", plan
    assert plan["panes"] == [primary, sibling], plan
    assert [row["kind"] for row in plan["steps"]] == ["wait", "stop", "review", "worktree"], plan
    assert steps(plan, "wait")[0]["detail"] == "Wait for the fixtures"
    (worktree,) = steps(plan, "worktree")
    assert worktree["detail"] == "Branch feature will be kept."
    assert not worktree["selected"] and not worktree["available"]
    assert "Also open in 1 other Rex tab." in worktree["reasons"], plan
    assert steps(plan, "review")[0]["detail"] == "fixture review"
    assert git(main, "rev-parse", "refs/heads/feature") == reference
    assert len(rex_call("session.list_blocks", {"session_id": session})["blocks"]) == 2
    renewed = preview(primary)
    assert {k: v for k, v in renewed.items() if k != "receipt"} == {
        k: v for k, v in plan.items() if k != "receipt"
    }, "Preview changed a task, wait, registry or worktree."
    close(other_session, other)
    background.write_text(json.dumps([{"id": "task1234", "kind": "background", "cwd": str(alias),
                                       "sessionId": str(uuid4()), "state": "working"}]))
    (in_use,) = steps(preview(primary), "worktree")
    assert not in_use["available"] and "Also in use by 1 Claude background job." in in_use["reasons"]
    background.write_text("[]")

    (linked / "private.env").write_text("fixture-only settings")
    (linked / "new.txt").write_text("uncommitted work")
    (risky,) = steps(preview(primary), "worktree")
    assert {"1 uncommitted change.", "1 ignored entry would be lost."} <= set(risky["reasons"]), risky
    assert not risky["available"]
    (linked / "private.env").unlink()
    (linked / "new.txt").unlink()
    git(linked, "update-index", "--assume-unchanged", ".gitignore")
    (linked / ".gitignore").write_text("locally modified without refreshing the index\n")
    (hidden,) = steps(preview(primary), "worktree")
    assert "The index hides changes to one or more tracked files." in hidden["reasons"]
    assert not hidden["available"]
    git(linked, "update-index", "--no-assume-unchanged", ".gitignore")
    git(linked, "restore", ".gitignore")
    git(main, "worktree", "lock", linked)
    (locked,) = steps(preview(primary), "worktree")
    assert "Git has locked this worktree." in locked["reasons"] and not locked["available"]
    git(main, "worktree", "unlock", linked)
    git(linked, "commit", "--allow-empty", "-qm", "Unmerged checkpoint")
    (unmerged,) = steps(preview(primary), "worktree")
    assert "feature is outside main in local Git history." in unmerged["reasons"] and not unmerged["available"]
    git(linked, "switch", "--detach", reference)
    (detached,) = steps(preview(primary), "worktree")
    assert "Detached HEAD." in detached["reasons"] and not detached["available"]
    print("PASS cleanup preview is read-only and protects a shared, dirty, ignored, locked, unmerged or detached checkout")

    git(linked, "branch", "-f", "feature", reference)
    git(linked, "switch", "-q", "feature")
    def register(provider, space, block, directory):
        identity = str(uuid4())
        hook = {"hook_event_name": "SessionStart", "source": "startup", "session_id": identity,
                "cwd": str(directory), "session_title": f"{provider} cleanup fixture"}
        subprocess.run([*host, f"{provider}-hook"], input=json.dumps(hook), text=True, check=True,
                       env=dict(env, REX_SESSION=space, REX_BLOCK=block), stdout=subprocess.DEVNULL)
        with sqlite3.connect(state) as db:
            row, = db.execute("SELECT id FROM agent_sessions WHERE agent_id = ?", (identity,)).fetchall()
        return row[0]

    for provider in ("claude", "codex"):
        created = rex_call("session.create", {"label": "Cleanup tab order", "initial_windows": [
            {"window_label": label, "layout": pane(nearby, label)} for label in ("Before", "Task", "After")
        ]})
        tab_session = created["session_id"]
        before, task, _ = created["initial_windows"]
        task_block = task["block_ids"][0]
        agent = register(provider, tab_session, task_block, nearby)
        with sqlite3.connect(state) as db:
            # Model a recent catalog poll with the task still between the two tabs.
            db.execute("UPDATE agent_sessions SET window_position = 1 WHERE id = ?", (agent,))
            identity, = db.execute("SELECT agent_id FROM agent_sessions WHERE id = ?", (agent,)).fetchone()
        plan = preview(task_block, agent, space=tab_session)
        rex_call("session.move_window", {"session_id": tab_session, "window_id": task["window_id"],
                                        "before_window_id": before["window_id"]})
        result = read_result(http("/v1/task-cleanup/start", dict(
            address(task_block, agent, tab_session), receipt=plan["receipt"], steps=["stop"], confirmed=[],
        )))
        assert [outcome["status"] for outcome in result["steps"]] == ["done", "done"], result
        resumed = http(f"/v1/agents/{agent}/resume", {})
        assert resumed["session"] == tab_session, resumed
        windows = rex_call("session.view", {"session_id": tab_session})["windows"]
        labels = [window["label"] for window in windows]
        assert labels == [f"{provider} cleanup fixture", "Before", "After"], labels
        marker = root / f"{provider}-resumed"
        deadline = time.monotonic() + 5
        while not marker.exists() or not marker.read_text():
            if time.monotonic() >= deadline:
                snapshot = rex_call("com.superlogical.terminal.format", {
                    "session_id": tab_session, "block_id": resumed["block"],
                    "args": {"format": "vt", "max_bytes": 4096},
                })
                raise AssertionError(f"{provider} did not resume: {snapshot['content']}")
            time.sleep(.025)
        assert marker.read_text() == identity
        rex_call("session.destroy", {"session_id": tab_session})
    print("PASS cleanup remembers a just-moved tab and reopens the exact Claude or Codex conversation in its slot")

    close_session, (close_primary, close_peer) = space("Exact terminal close", {"split": {
        "direction": "horizontal", "before": pane(nearby, "Agent"),
        "after": pane(nearby, "Supporting terminal"),
    }})
    old_owner = register("claude", close_session, close_primary, nearby)
    if binary:
        gate = root / "close-replacement"
        fixture = {"target": address(close_primary, space=close_session), "owner": old_owner, "gate": str(gate)}
        exact_close = subprocess.Popen(
            [binary, "--proof", output], env=dict(
                env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                COLLIE_EXACT_CLOSE_PROOF=json.dumps(fixture),
            ),
        )
        stack.callback(stop, exact_close)
        deadline = time.monotonic() + 15
        while not gate.with_suffix(".ready").is_file():
            assert exact_close.poll() is None and time.monotonic() < deadline, "Archive confirmation did not open"
            time.sleep(.025)
    new_owner = register("codex", close_session, close_primary, nearby)
    if binary:
        gate.touch()
        assert exact_close.wait(timeout=25) == 0, "The Archive client did not preserve the live replacement"
    subprocess.run([*host, "wait", "--seconds", "600", "Keep my archived wait"],
                   env=dict(env, REX_SESSION=close_session, REX_BLOCK=close_primary), check=True)
    close_route = "/v1/terminals/close"
    close_body = dict(address(close_primary, new_owner, close_session), background_viewer=False)
    http(close_route, close_body, status=404, credential="invalid")
    for stale in ({"agent": old_owner}, {"agent": None}, {"background_viewer": True}):
        rejected = http(close_route, dict(close_body, **stale), status=409)
        assert "changed" in rejected["message"], rejected

    def open_blocks():
        return {block["block_id"] for block in rex_call("session.list_blocks", {
            "session_id": close_session,
        })["blocks"]}

    assert open_blocks() == {close_primary, close_peer}
    assert http(close_route, close_body) == {}
    assert open_blocks() == {close_peer}
    waits = http("/v1/attention")["archived_waits"]
    assert waits[new_owner]["note"] == "Keep my archived wait", waits
    assert http(close_route, dict(address(close_peer, space=close_session), background_viewer=False)) == {}
    print("PASS HQ closes only the confirmed conversation or shell, preserving its wait and supporting pane")

    if clock is not None:
        created = rex_call("session.create", {"label": "Archive generation", "initial_windows": [
            {"window_label": label, "layout": pane(nearby, label)} for label in ("Task", "Other")
        ]})
        archive_space = created["session_id"]
        archive_block = created["initial_windows"][0]["block_ids"][0]
        owner = register("codex", archive_space, archive_block, nearby)

        def recorded_archive():
            with sqlite3.connect(state) as db:
                return db.execute("SELECT archived_at FROM agent_sessions WHERE id = ?", (owner,)).fetchone()[0]

        frozen = clock.with_suffix(".pending")
        frozen.write_text(str(int(time.time())))
        frozen.replace(clock)
        try:
            scope = address(archive_block, owner, archive_space)
            plan = preview(archive_block, owner, space=archive_space)
            first = read_result(http("/v1/task-cleanup/start", dict(
                scope, receipt=plan["receipt"], steps=["stop"], confirmed=[],
            )))
            assert all(row["status"] == "done" for row in first["steps"]), first
            archived_at = recorded_archive()
            history = f"/v1/agents/{owner}/cleanup-result"
            stop(service)
            service, endpoint = start_service()
            previous_receipt = http(f"{history}?at={archived_at}")
            assert previous_receipt["steps"]
            resume = f"/v1/agents/{owner}/resume"
            resumed = http(resume, {"archived_at": archived_at})
            deadline = time.monotonic() + 5
            while recorded_archive() is not None:
                assert time.monotonic() < deadline, "The archived conversation did not resume"
                time.sleep(.025)
            assert http(resume, {"archived_at": archived_at}) == resumed
            http(close_route, dict(resumed, agent=owner, background_viewer=False))
            next_archive = recorded_archive()
            http(f"/v1/agents/{owner}/archive-visibility", {"hidden": True, "archived_at": archived_at}, status=409)
            assert next_archive is not None and next_archive > archived_at, (archived_at, next_archive)
            rejected = http(resume, {"archived_at": archived_at}, status=409)
            assert "archived conversation changed" in rejected["message"].lower(), rejected
            assert recorded_archive() == next_archive
            assert http(f"{history}?at={archived_at}") == previous_receipt
            http(f"{history}?at={next_archive}", status=404)
            assert http(resume, {"archived_at": next_archive}) != resumed
        finally:
            clock.unlink()
            rex_call("session.destroy", {"session_id": archive_space})
        print("PASS a conversation reclosed in the same second rejects stale Resume and Hide and keeps its earlier receipt")

    codex = register("codex", session, primary, linked)
    claude = register("claude", session, sibling, nearby)
    assert not steps(preview(main_block, space=main_session), "worktree")
    with sqlite3.connect(state) as db:
        # Conversations registered before the main checkout was stored must still resume.
        db.execute("UPDATE agent_sessions SET main_checkout = NULL WHERE id = ?", (codex,))
    subprocess.run([*host, "wait", "--seconds", "600", "Codex wait"], env=wait, check=True)
    plan = preview(primary, codex)
    assert plan["panes"] == [primary], plan
    assert plan["title"] == "codex cleanup fixture"
    picked = [row for row in plan["steps"] if row["available"]]
    assert [row["kind"] for row in picked] == ["wait", "stop", "review", "worktree", "archive"], plan
    request = dict(address(primary, codex), receipt=plan["receipt"], steps=[row["id"] for row in picked],
                   confirmed=[row["id"] for row in picked if row["confirmation"]])
    if request["confirmed"]:
        rejected = http("/v1/task-cleanup/start", dict(request, confirmed=[]), status=409)
        assert "Confirm each worktree" in rejected["message"]
    (linked / "private.env").write_text("created after preview")
    rejected = http("/v1/task-cleanup/start", request, status=409)
    assert "preview expired or the task changed" in rejected["message"], rejected
    assert (linked / "private.env").is_file()
    assert len(rex_call("session.list_blocks", {"session_id": session})["blocks"]) == 2
    (linked / "private.env").unlink()

    if binary:
        # Drive the extra confirmation deterministically. An isolated PID
        # namespace can inspect every process, so that alone need not trigger it.
        background.write_text(json.dumps([{"kind": "background", "cwd": None}]))
    fresh = preview(primary, codex)
    if binary:
        worktree, = steps(fresh, "worktree")
        assert worktree["available"] and worktree["confirmation"], fresh
        fixture = {"target": address(primary), "other": address(sibling), "agent": codex,
                   "changed_file": str(linked / "private.env"),
                   # The touch check opens the worktree, then the keyboard
                   # check confirms each optional step individually.
                   "confirmations": [fresh["steps"].index(worktree)] + [
                       index for index, row in enumerate(fresh["steps"])
                       if row["confirmation"] and row["kind"] != "worktree"]}
        subprocess.run([binary, "--proof", output], check=True, timeout=55,
                       env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                COLLIE_TASK_CLEANUP_PROOF=json.dumps(fixture)))
        background.write_text("[]")
    else:
        request["receipt"] = fresh["receipt"]
        with ThreadPoolExecutor(max_workers=2) as pool:
            running, repeat = pool.map(lambda _: http("/v1/task-cleanup/start", request), range(2))
        assert repeat == running, "Concurrent confirmations must return the same run."
        assert http("/v1/task-cleanup/start", request) == running, "An exact retry must return the same run."
        rejected = http("/v1/task-cleanup/start", dict(request, steps=["stop"]), status=409)
        assert "different cleanup choices" in rejected["message"], rejected
        result = read_result(running)
        assert not result["error"] and all(row["status"] == "done" for row in result["steps"]), result
    assert not linked.exists() and main.exists() and nearby.exists() and registry.read_text() == "[]"
    assert git(main, "rev-parse", "refs/heads/feature") == reference
    remaining, = rex_call("session.list_blocks", {"session_id": session})["blocks"]
    assert remaining["block_id"] == sibling
    assert not Path(linked).exists()
    with sqlite3.connect(state) as db:
        archived, checkout = db.execute("SELECT archived_at, main_checkout FROM agent_sessions WHERE id = ?",
                                         (codex,)).fetchone()
        assert archived and checkout == str(main)
        assert db.execute("SELECT archived_at FROM task_cleanup_history WHERE agent = ?",
                          (codex,)).fetchone() == (archived,)
        assert db.execute("SELECT archived_at, result FROM agent_archive_cleaned WHERE agent = ?",
                          (legacy_marker,)).fetchone() == (1, None)
        assert db.execute("SELECT archived_at FROM agent_sessions WHERE id = ?", (claude,)).fetchone() == (None,)
        assert not db.execute("SELECT id FROM waits WHERE agent = ?", (codex,)).fetchall()
    history = f"/v1/agents/{codex}/cleanup-result?at={archived}"
    saved = http(history)
    assert saved["progress"]["finished"] and all(row["status"] == "done" for row in saved["progress"]["steps"])
    assert "Codex wait" not in json.dumps(saved) and "receipt" not in saved
    http(history, credential="invalid", status=404)
    http(f"/v1/agents/{codex}/cleanup-result?at={archived - 1}", status=404)
    stop(service)
    service, endpoint = start_service()
    assert http(history) == saved, "Saved cleanup results must survive an HQ restart."
    print("PASS the archived cleanup record survives HQ restart and remains scoped to the exact closed conversation")
    claude_plan = preview(sibling, claude)
    assert claude_plan["panes"] == [sibling] and len(claude_plan["steps"]) == 2
    claude_run = http("/v1/task-cleanup/start", dict(address(sibling, claude), receipt=claude_plan["receipt"],
                                                   steps=["stop", "archive"], confirmed=[]))
    result = read_result(claude_run)
    assert all(row["status"] == "done" for row in result["steps"]), result
    print("PASS cleanup revalidates exact Codex and Claude tasks, retires only scoped waits and terminals, and keeps the branch")

    git(main, "worktree", "add", "-q", linked, "feature")
    registry.write_text(entry)
    pause_review.touch()
    interrupted_session, (interrupted_block,) = space("Interrupted cleanup", pane(linked, "Interrupted terminal"))
    interrupted_agent = register("codex", interrupted_session, interrupted_block, linked)
    plan = preview(interrupted_block, interrupted_agent, space=interrupted_session)
    data = dict(address(interrupted_block, interrupted_agent, interrupted_session), receipt=plan["receipt"],
                steps=[row["id"] for row in plan["steps"] if row["available"]],
                confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
    interrupted_run = http("/v1/task-cleanup/start", data)
    deadline = time.monotonic() + 8
    while not review_paused.exists():
        assert time.monotonic() < deadline, http(f"/v1/task-cleanup/runs/{interrupted_run['id']}")
        time.sleep(.03)
    resume = f"/v1/agents/{interrupted_agent}/resume"
    assert "finishing cleanup" in http(resume, {}, status=409)["message"]
    stop(service)
    service, endpoint = start_service()
    in_progress = http(f"/v1/task-cleanup/runs/{interrupted_run['id']}")
    assert not in_progress["finished"] and in_progress["steps"][1]["status"] == "running", in_progress
    assert "finishing cleanup" in http(resume, {}, status=409)["message"]
    release_review.touch()
    recovered = read_result(interrupted_run)
    assert "HQ restarted" in recovered["error"], recovered
    assert [row["status"] for row in recovered["steps"]] == ["done", "failed", "skipped", "done"], recovered
    assert linked.exists() and registry.read_text() == entry
    with sqlite3.connect(state) as db:
        at, = db.execute("SELECT archived_at FROM agent_sessions WHERE id = ?", (interrupted_agent,)).fetchone()
    assert http(f"/v1/agents/{interrupted_agent}/cleanup-result?at={at}")["progress"] == recovered
    pause_review.unlink()
    git(main, "worktree", "remove", linked)
    print("PASS cleanup keeps its exact resume claim across an HQ restart and records interrupted steps without replay")

    git(main, "worktree", "add", "-q", linked, "feature")
    registry.write_text(entry)
    change_during_run.touch()
    late_session, (late_block,) = space("Late file change", pane(linked, "Terminal with late changes"))
    late_agent = register("claude", late_session, late_block, linked)
    plan = preview(late_block, late_agent, space=late_session)
    request = dict(address(late_block, late_agent, late_session), receipt=plan["receipt"],
                   steps=[row["id"] for row in plan["steps"] if row["available"]],
                   confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
    assert len(request["steps"]) == 4, plan
    result = read_result(http("/v1/task-cleanup/start", request))
    stop_result, review_result, worktree_result, archive_result = result["steps"]
    assert stop_result["status"] == review_result["status"] == archive_result["status"] == "done"
    assert worktree_result["status"] == "failed" and "changed after the preview" in worktree_result["detail"]
    with sqlite3.connect(state) as db:
        at, = db.execute("SELECT archived_at FROM agent_sessions WHERE id = ?", (late_agent,)).fetchone()
    saved = http(f"/v1/agents/{late_agent}/cleanup-result?at={at}")
    assert saved["progress"]["steps"] == result["steps"]
    assert (linked / "private.env").read_text() == "created after the terminal stopped"
    assert registry.read_text() == "[]" and git(main, "rev-parse", "refs/heads/feature") == reference
    print("PASS cleanup reports a partial failure and keeps an ignored file created after stopping the terminal")

    (linked / "private.env").unlink()
    change_during_move.touch()
    moved_session, (moved_block,) = space("Late move change", pane(linked, "Terminal in moved checkout"))
    plan = preview(moved_block, space=moved_session)
    request = dict(address(moved_block, space=moved_session), receipt=plan["receipt"],
                   steps=[row["id"] for row in plan["steps"] if row["available"]],
                   confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
    assert len(request["steps"]) == 2, plan
    result = read_result(http("/v1/task-cleanup/start", request))
    stop_result, worktree_result = result["steps"]
    assert stop_result["status"] == "done"
    assert worktree_result["status"] == "failed" and "changed while it was closing" in worktree_result["detail"]
    assert (linked / "private.env").read_text() == "created while Git moved the worktree"
    assert git(linked, "branch", "--show-current") == "feature"
    assert not list(root.glob(".collie-cleanup-*")), "The restored checkout should leave no empty holding folder."
    print("PASS a late ignored file restores the same moved checkout and leaves the branch intact")

    (linked / "private.env").unlink()
    change_during_move.unlink()
    git(main, "remote", "add", "origin", "https://github.com/example/fixture.git")
    (linked / "branch.txt").write_text("squash fixture\n")
    git(linked, "add", "branch.txt")
    git(linked, "commit", "-qm", "Feature commit")
    feature = git(linked, "rev-parse", "HEAD")
    git(main, "cherry-pick", "--no-commit", feature)
    git(main, "commit", "-qm", "Squashed change")
    squash = git(main, "rev-parse", "HEAD")
    assert feature != squash
    merged_session, (merged_block,) = space("Squash merge", pane(linked, "Agent at merged commit"))
    agent = register("codex", merged_session, merged_block, linked)
    subprocess.run([*host, "link-pr", "example/fixture#17"], check=True,
                   env=dict(env, REX_SESSION=merged_session, REX_BLOCK=merged_block))
    pull = {"number": 17, "state": "closed", "merged": True, "merged_at": "2025-04-08T10:00:00Z",
            "merge_commit_sha": squash,
            "base": {"ref": "main", "repo": {"full_name": "Example/Fixture", "default_branch": "main"}},
            "head": {"ref": "feature", "sha": feature, "repo": {"full_name": "Example/Fixture"}}}
    hosted_pull.write_text(json.dumps(pull))
    valid = preview(merged_block, agent, space=merged_session)
    (merged,) = steps(valid, "worktree")
    assert merged["available"] and "GitHub merged example/fixture#17" in merged["detail"], valid
    request = dict(address(merged_block, agent, merged_session), receipt=valid["receipt"],
                   steps=[row["id"] for row in valid["steps"] if row["available"]],
                   confirmed=[row["id"] for row in valid["steps"] if row["confirmation"]])
    for changed in [
        dict(pull, merged=False),
        dict(pull, head=dict(pull["head"], sha=reference)),
        dict(pull, head=dict(pull["head"], repo={"full_name": "Other/Fixture"})),
        dict(pull, base=dict(pull["base"], ref="other")),
    ]:
        hosted_pull.write_text(json.dumps(changed))
        (worktree,) = steps(preview(merged_block, agent, space=merged_session), "worktree")
        assert not worktree["available"] and "feature is outside main in local Git history." in worktree["reasons"]
        result = http("/v1/task-cleanup/start", request, status=409)
        assert "preview expired or the task changed" in result["message"]
    git(main, "remote", "add", "upstream", "https://github.com/example/upstream.git")
    subprocess.run([*host, "link-pr", "example/upstream#17"], check=True,
                   env=dict(env, REX_SESSION=merged_session, REX_BLOCK=merged_block))
    upstream_pull = dict(pull, base=dict(pull["base"], repo={"full_name": "Example/Upstream", "default_branch": "main"}))
    hosted_pull.write_text(json.dumps(upstream_pull))
    unrelated_merge = preview(merged_block, agent, space=merged_session)
    (worktree,) = steps(unrelated_merge, "worktree")
    assert not worktree["available"] and "feature is outside main in local Git history." in worktree["reasons"]
    git(main, "config", "branch.main.remote", "upstream")
    git(main, "config", "branch.main.merge", "refs/heads/main")
    tracked_merge = preview(merged_block, agent, space=merged_session)
    (worktree,) = steps(tracked_merge, "worktree")
    assert worktree["available"] and "GitHub merged example/upstream#17" in worktree["detail"], tracked_merge
    http("/v1/task-cleanup/start", request, status=409)
    git(main, "config", "--unset", "branch.main.remote")
    git(main, "config", "--unset", "branch.main.merge")
    assert linked.is_dir()
    hosted_pull.write_text(json.dumps(pull))
    request["receipt"] = preview(merged_block, agent, space=merged_session)["receipt"]
    result = read_result(http("/v1/task-cleanup/start", request))
    assert all(row["status"] == "done" for row in result["steps"]), result
    assert not linked.exists() and git(main, "rev-parse", "refs/heads/feature") == feature
    print("PASS squash merge evidence must match the commit, head repository and actual default-branch remote")

    now = int(time.time())
    edge = now - 7 * 86400
    old, invalid, recent = (uuid4().hex for _ in range(3))
    with sqlite3.connect(state) as db:
        db.executemany("""
            INSERT INTO agent_sessions
                (id, provider, agent_id, session, block, cwd, title, archived_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        """, [
            (old, "claude", str(uuid4()), session, sibling, str(main), "At the seven-day boundary", edge),
            (invalid, "codex", str(uuid4()), session, sibling, str(nearby), "Invalid legacy date", "invalid"),
            (recent, "codex", str(uuid4()), session, sibling, str(main), "Recent archived task", edge + 3600),
        ])
    selection = [{"id": invalid, "archived_at": 0}, {"id": old, "archived_at": edge}]

    def visible_archive():
        attention = http("/v1/attention")
        return {row["id"]: row for row in attention["agents"] if row["id"] in (old, invalid, recent)}

    archived = visible_archive()
    assert archived[invalid]["archived_at"] == 0
    assert archived[invalid]["archive_old"] and archived[old]["archive_old"] and not archived[recent]["archive_old"]
    http("/v1/archive/hide-old", {"entries": selection}, credential="invalid", status=404)
    bad = [selection[0], {"id": old, "archived_at": edge - 1}]
    http("/v1/archive/hide-old", {"entries": bad}, status=409)
    assert not any(row["archive_hidden"] for row in visible_archive().values()), "A stale batch must not hide a subset."
    http("/v1/archive/hide-old", {"entries": [{"id": recent, "archived_at": edge + 3600}]}, status=409)
    with sqlite3.connect(state) as db:
        db.execute("UPDATE agent_sessions SET ticket_at = ? WHERE id = ?", (now, old))
    http("/v1/archive/hide-old", {"entries": selection}, status=409)
    with sqlite3.connect(state) as db:
        db.execute("UPDATE agent_sessions SET ticket_at = NULL WHERE id = ?", (old,))
    if binary:
        fixture = {"old": old, "invalid": invalid, "recent": recent}
        subprocess.run([binary, "--proof", output], check=True, timeout=30,
                       env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                COLLIE_ARCHIVE_RETENTION_PROOF=json.dumps(fixture)))
    else:
        assert http("/v1/archive/hide-old", {"entries": selection}) == {"hidden": 2}
        assert {identifier for identifier, row in visible_archive().items() if row["archive_hidden"]} == {old, invalid}
        http(f"/v1/agents/{invalid}/archive-visibility", {"hidden": False, "archived_at": 0})
        assert not visible_archive()[invalid]["archive_hidden"]
    assert main.is_dir() and nearby.is_dir() and git(main, "rev-parse", "refs/heads/feature") == feature
    print("PASS archive can hide scoped old entries and restore them without affecting Git or recent conversations")

    git(main, "switch", "-qc", "patch-source")
    (main / "branch.txt").write_text("content from incoming patch\n")
    git(main, "commit", "-qam", "Patch source")
    patch = root / "pending-apply.patch"
    patch.write_text(git(main, "format-patch", "-1", "--stdout", "--no-signature") + "\n")
    git(main, "switch", "-q", "main")
    (main / "branch.txt").write_text("conflicting content in the base\n")
    git(main, "commit", "-qam", "Divergent base")
    git(main, "worktree", "add", "-qb", "pending-apply", linked)
    failed_apply = subprocess.run(
        ["git", "-C", linked, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "am", patch],
        env=env, capture_output=True,
    )
    assert failed_apply.returncode != 0 and git(linked, "status", "--porcelain") == ""
    git_patch = Path(git(linked, "rev-parse", "--path-format=absolute", "--git-path", "rebase-apply/patch"))
    assert git_patch.is_file()
    registry.write_text(json.dumps([{"kind": "legacy", "worktree": str(linked),
                                    "base": "main", "branch": "pending-apply", "summary": "Pending work"}]))
    apply_session, (apply_block,) = space("Pending operation", pane(linked, "Shell with pending patch"))
    pending = preview(apply_block, space=apply_session)
    assert all(not row["available"] and "A Git patch apply or rebase is in progress." in row["reasons"]
               for row in pending["steps"] if row["kind"] in ("review", "worktree")), pending
    assert git_patch.is_file()
    print("PASS cleanup keeps a pending Git operation and its review even when porcelain status is empty")

    git(linked, "am", "--abort")
    close(apply_session, apply_block)
    git(main, "worktree", "remove", linked)
    git(main, "worktree", "add", "-qb", "move-restart", linked)
    registry.write_text("[]")
    pause_move.touch()
    held_session, (held_block,) = space("Restart after move", pane(linked, "Worktree about to move"))
    held_agent = register("claude", held_session, held_block, linked)
    plan = preview(held_block, held_agent, space=held_session)
    data = dict(address(held_block, held_agent, held_session), receipt=plan["receipt"],
                steps=[row["id"] for row in plan["steps"] if row["available"]],
                confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
    held = http("/v1/task-cleanup/start", data)
    deadline = time.monotonic() + 8
    while not move_paused.exists():
        assert time.monotonic() < deadline, http(f"/v1/task-cleanup/runs/{held['id']}")
        time.sleep(.03)
    parked = Path(move_paused.read_text())
    assert parked.is_dir() and not linked.exists()
    (parked / "private.env").write_text("held through an HQ restart")
    stop(service)
    service, endpoint = start_service()
    assert "finishing cleanup" in http(f"/v1/agents/{held_agent}/resume", {}, status=409)["message"]
    release_move.touch()
    recovered = read_result(held)
    assert [row["status"] for row in recovered["steps"]] == ["done", "failed", "done"], recovered
    assert str(parked) in recovered["steps"][1]["detail"]
    assert (parked / "private.env").read_text() == "held through an HQ restart"
    assert git(parked, "branch", "--show-current") == "move-restart"
    print("PASS restart after moving a worktree preserves its data and records the exact holding folder")

    move_paused.unlink()
    release_move.unlink()
    git(main, "worktree", "add", "-qb", "late-terminal", linked)
    late_session, (late_block,) = space("Terminal after move", pane(linked, "Worktree about to move"))
    late_agent = register("codex", late_session, late_block, linked)
    plan = preview(late_block, late_agent, space=late_session)
    data = dict(address(late_block, late_agent, late_session), receipt=plan["receipt"],
                steps=[row["id"] for row in plan["steps"] if row["available"]],
                confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
    late = http("/v1/task-cleanup/start", data)
    deadline = time.monotonic() + 8
    while not move_paused.exists():
        assert time.monotonic() < deadline, http(f"/v1/task-cleanup/runs/{late['id']}")
        time.sleep(.03)
    parked = Path(move_paused.read_text())
    new_session, (new_block,) = space("Started during cleanup", pane(parked, "New checkout user"))
    try:
        release_move.touch()
        result = read_result(late)
        assert [row["status"] for row in result["steps"]] == ["done", "failed", "done"], result
        assert "Rex could not verify" in result["steps"][1]["detail"], result
        assert linked.is_dir() and git(linked, "branch", "--show-current") == "late-terminal"
    finally:
        close(new_session, new_block)
    print("PASS cleanup restores a moved worktree when a new Rex terminal starts in the holding folder")

    def archive_existing(provider, label, directory):
        space_id, (block,) = space(label, pane(directory, "Agent worktree"))
        owner = register(provider, space_id, block, directory)
        close(space_id, block)
        deadline = time.monotonic() + 8
        while True:
            agent = next(row for row in http("/v1/attention")["agents"] if row["id"] == owner)
            if agent["archived_at"] is not None:
                break
            assert time.monotonic() < deadline, agent
            time.sleep(.08)
        return directory, dict(address(block, owner, space_id), archived_at=agent["archived_at"])

    def archive_worktree(provider, branch, directory=None):
        directory = directory or root / branch
        git(main, "worktree", "add", "-qb", branch, directory)
        return archive_existing(provider, branch, directory)

    for provider in ("claude", "codex"):
        branch = f"archived-{provider}"
        directory, scope = archive_worktree(provider, branch)
        registry.write_text(json.dumps([{"kind": "legacy", "worktree": str(directory),
                                        "base": "main", "branch": branch, "summary": "Archived review"}]))
        head = git(directory, "rev-parse", "HEAD")
        owner, at = scope["agent"], scope["archived_at"]
        wrong = dict(scope, archived_at=scope["archived_at"] - 1)
        http("/v1/task-cleanup/preview", wrong, status=409)
        wrong = dict(scope, block=other)
        http("/v1/task-cleanup/preview", wrong, status=409)
        holding_space, (holding_block,) = space("Another user of the archive", pane(directory, "Keep this shell"))
        occupied = http("/v1/task-cleanup/preview", scope)
        assert [row["kind"] for row in occupied["steps"]] == ["review", "worktree"]
        assert all(not row["available"] and any("other Rex tab" in reason for reason in row["reasons"])
                   for row in occupied["steps"]), occupied
        close(holding_space, holding_block)
        with sqlite3.connect(state) as db:
            db.execute("UPDATE agent_sessions SET ticket_at = ? WHERE id = ?", (int(time.time()), owner))
        http("/v1/task-cleanup/preview", scope, status=409)
        with sqlite3.connect(state) as db:
            db.execute("UPDATE agent_sessions SET ticket_at = NULL WHERE id = ?", (owner,))
        plan = http("/v1/task-cleanup/preview", scope)
        assert [step["kind"] for step in plan["steps"]] == ["review", "worktree"], plan
        assert directory.is_dir() and len(json.loads(registry.read_text())) == 1
        selection = dict(scope, receipt=plan["receipt"],
                         steps=[row["id"] for row in plan["steps"] if row["available"]],
                         confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
        (directory / "notes.tmp").write_text("Do not delete after preview")
        http("/v1/task-cleanup/start", selection, status=409)
        assert (directory / "notes.tmp").is_file() and len(json.loads(registry.read_text())) == 1
        (directory / "notes.tmp").unlink()
        result_path = f"/v1/agents/{owner}/cleanup-result?at={at}"
        if binary and provider == "claude":
            fixture = {"agent": owner, "worktree": str(directory),
                       "confirmations": [index for index, row in enumerate(plan["steps"]) if row["confirmation"]]}
            subprocess.run([binary, "--proof", output], check=True, timeout=35,
                           env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                    COLLIE_ARCHIVED_CLEANUP_PROOF=json.dumps(fixture)))
            result = http(result_path)["progress"]
        else:
            result = read_result(http("/v1/task-cleanup/start", selection))
        assert [row["status"] for row in result["steps"]] == ["done", "done"], result
        assert not directory.exists() and git(main, "rev-parse", f"refs/heads/{branch}") == head
        record = http(result_path)
        assert record["progress"] == result
    print("PASS safely clean only the worktree and review of exact archived Claude and Codex conversations")

    directory, scope = archive_worktree("codex", "new-checkout-same-path")
    git(main, "worktree", "remove", directory)
    git(main, "worktree", "add", "-q", directory, "new-checkout-same-path")
    plan = http("/v1/task-cleanup/preview", scope)
    assert not any(row["available"] for row in plan["steps"]), plan
    assert directory.is_dir() and git(directory, "branch", "--show-current") == "new-checkout-same-path"
    print("PASS archive cleanup keeps a replacement checkout at the exact same path and branch")

    for first, later, switch_branch in (("codex", "claude", True), ("claude", "codex", False)):
        branch = f"checkout-first-used-by-{first}"
        directory, older = archive_worktree(first, branch)
        registry.write_text("[]")
        before = http("/v1/task-cleanup/preview", older)
        assert any(row["kind"] == "worktree" and row["available"] for row in before["steps"]), before
        stale = dict(older, receipt=before["receipt"],
                     steps=[row["id"] for row in before["steps"] if row["available"]],
                     confirmed=[row["id"] for row in before["steps"] if row["confirmation"]])
        if switch_branch:
            branch = f"checkout-repurposed-for-{later}"
            git(directory, "switch", "-qc", branch)
            changed = http("/v1/task-cleanup/preview", older)
            assert not any(row["available"] for row in changed["steps"]), changed
            assert any("branch changed" in note for note in changed["notes"]), changed
        _, newer = archive_existing(later, branch, directory)
        later_review = [{"kind": "legacy", "worktree": str(directory), "base": "main",
                         "branch": branch, "summary": "The newer task's review"}]
        registry.write_text(json.dumps(later_review))
        if not switch_branch:
            stop(service)
            service, endpoint = start_service()
        replaced = http("/v1/task-cleanup/preview", older)
        assert not any(row["available"] for row in replaced["steps"]), replaced
        assert any("another conversation used" in note for note in replaced["notes"]), replaced
        http("/v1/task-cleanup/start", stale, status=409)
        latest = http("/v1/task-cleanup/preview", newer)
        assert [row["kind"] for row in latest["steps"] if row["available"]] == ["review", "worktree"], latest
        assert directory.is_dir() and json.loads(registry.read_text()) == later_review
    print("PASS archived cleanup rejects later checkout assignments, including same-branch reuse")

    directory, exact = archive_worktree("claude", "check-mismatched-review-branch")
    foreign = [{"kind": "legacy", "worktree": str(directory), "base": "main",
                "branch": "a-different-branch", "summary": "A different branch's review"}]
    registry.write_text(json.dumps(foreign))
    guarded = http("/v1/task-cleanup/preview", exact)
    assert [row["kind"] for row in guarded["steps"]] == ["worktree"], guarded
    assert not guarded["steps"][0]["available"] and any(
        "different branch" in reason for reason in guarded["steps"][0]["reasons"]
    ), guarded
    assert directory.is_dir() and json.loads(registry.read_text()) == foreign
    registry.write_text("[]")
    print("PASS archive keeps local reviews from another branch and any checkout they still reference")

    for provider in ("claude", "codex"):
        branch = f"recheck-{provider}"
        directory, scope = archive_worktree(provider, branch)
        registry.write_text(json.dumps([{"kind": "legacy", "worktree": str(directory),
                                        "base": "main", "branch": branch, "summary": "Earlier local review"}]))
        first_plan = http("/v1/task-cleanup/preview", scope)
        review_step, worktree_step = first_plan["steps"]
        first = http("/v1/task-cleanup/start", dict(
            scope, receipt=first_plan["receipt"], steps=[review_step["id"]],
            confirmed=[review_step["id"]] if review_step["confirmation"] else [],
        ))
        partial = read_result(first)
        assert [row["status"] for row in partial["steps"]] == ["done", "skipped"], partial
        assert json.loads(registry.read_text()) == []
        history = f"/v1/agents/{scope['agent']}/cleanup-result?at={scope['archived_at']}"
        initial = http(history)
        assert initial["progress"] == partial and initial["attempt"] == first["id"]
        remaining = http("/v1/task-cleanup/preview", scope)
        (last_step,) = remaining["steps"]
        assert last_step["id"] == worktree_step["id"] and last_step["available"], remaining
        assert directory.is_dir()
        if binary:
            fixture = {"agent": scope["agent"], "worktree": str(directory),
                       "confirm": last_step["confirmation"], "provider": provider}
            subprocess.run([binary, "--proof", output], check=True, timeout=45,
                           env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                    COLLIE_CLEANUP_RECHECK_PROOF=json.dumps(fixture)))
        else:
            result = read_result(http("/v1/task-cleanup/start", dict(
                scope, receipt=remaining["receipt"], steps=[last_step["id"]],
                confirmed=[last_step["id"]] if last_step["confirmation"] else [],
            )))
            assert [row["status"] for row in result["steps"]] == ["done"], result
        assert not directory.exists() and json.loads(registry.read_text()) == []
        latest = http(history)
        assert latest["older"] == {"attempt": first["id"], "archived_at": scope["archived_at"]}, latest
        earlier = http(history + f"&attempt={first['id']}")
        assert earlier["progress"] == partial
        assert earlier["newer"] == {"attempt": latest["attempt"], "archived_at": scope["archived_at"]}
        http(history + "&attempt=" + "0" * 32, status=404)
    print("PASS fresh archived cleanup retries leave completed reviews alone and keep both attempts for both providers")

    move_paused.unlink()
    release_move.unlink()
    git(main, "worktree", "remove", linked)
    directory, scope = archive_worktree("codex", "archived-move-restart", linked)
    plan = http("/v1/task-cleanup/preview", scope)
    (worktree,) = plan["steps"]
    interrupted = http("/v1/task-cleanup/start", dict(
        scope, receipt=plan["receipt"], steps=[worktree["id"]],
        confirmed=[worktree["id"]] if worktree["confirmation"] else [],
    ))
    deadline = time.monotonic() + 8
    while not move_paused.exists():
        assert time.monotonic() < deadline, http(f"/v1/task-cleanup/runs/{interrupted['id']}")
        time.sleep(.03)
    parked = Path(move_paused.read_text())
    (parked / "private.env").write_text("held from Archive")
    stop(service)
    service, endpoint = start_service()
    owner, at = scope["agent"], scope["archived_at"]
    assert "finishing cleanup" in http(f"/v1/agents/{owner}/resume", {}, status=409)["message"]
    release_move.touch()
    result = read_result(interrupted)
    record = http(f"/v1/agents/{owner}/cleanup-result?at={at}")
    assert record["progress"] == result and len(result["steps"]) == 1, result
    assert result["steps"][0]["status"] == "failed" and str(parked) in result["steps"][0]["detail"]
    assert result["steps"][0]["holding_folder"] == str(parked)
    assert not directory.exists() and (parked / "private.env").read_text() == "held from Archive"
    if binary:
        protected = root / "kept shell checkout"
        git(main, "worktree", "add", "-qb", "kept-shell-checkout", protected)
        (protected / "private.env").write_text("This ignored file must stay")
        protected_session, (protected_block,) = space("Keep the worktree", pane(protected, "Protected shell"))
        fixture = {"agent": owner, "folder": str(parked), "protected_folder": str(protected),
                   "protected": address(protected_block, space=protected_session)}
        subprocess.run([binary, "--proof", output], check=True, timeout=35,
                       env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                COLLIE_CLEANUP_FOLDER_PROOF=json.dumps(fixture)))
        assert (protected / "private.env").read_text() == "This ignored file must stay"
    print("PASS archived cleanup recovers its exact report after an HQ restart without moving the worktree again")

    history = f"/v1/agents/{owner}/cleanup-result?at={at}"
    def prove_recovery(archived, verified):
        if binary:
            fixture = {"agent": owner, "folder": str(parked), "archived": archived, "verified": verified}
            subprocess.run([binary, "--proof", output], check=True, timeout=35,
                           env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_file),
                                    COLLIE_CLEANUP_RECOVERY_PROOF=json.dumps(fixture)))

    resumed = http(f"/v1/agents/{owner}/resume", {})
    deadline = time.monotonic() + 8
    while True:
        active = next(row for row in http("/v1/attention")["agents"] if row["id"] == owner)
        if active["archived_at"] is None and active["block"] == resumed["block"]:
            break
        assert time.monotonic() < deadline, active
        time.sleep(.08)
    preserved = http(history)
    assert preserved["progress"] == record["progress"]
    assert preserved["verified_holders"] == [str(parked)], preserved
    assert active["cleanup_recovery"]["archived_at"] == at, active
    assert active["cwd"] == str(main), active
    prove_recovery(False, True)
    close(resumed["session"], resumed["block"])
    deadline = time.monotonic() + 8
    while True:
        current = next(row for row in http("/v1/attention")["agents"] if row["id"] == owner)
        if current["archived_at"] and current["archived_at"] != at:
            break
        assert time.monotonic() < deadline, current
        time.sleep(.08)
    stop(service)
    service, endpoint = start_service()
    current = next(row for row in http("/v1/attention")["agents"] if row["id"] == owner)
    assert current["cleanup_recovery"] == active["cleanup_recovery"], current
    assert http(history)["verified_holders"] == [str(parked)]
    prove_recovery(True, True)
    moved = parked.with_name("recovered-checkout")
    git(main, "worktree", "move", parked, moved)
    parked.mkdir()
    assert http(history)["verified_holders"] == []
    prove_recovery(True, False)
    assert (moved / "private.env").read_text() == "held from Archive"
    print("PASS a holding-folder recovery survives resume, reclose, and HQ restart and rejects a reused folder")

    if sys.platform == "linux" and hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal"):
        launch_helper = """
import subprocess
import sys
subprocess.Popen(sys.argv[1:], stdin=subprocess.DEVNULL,
                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
sys.stdin.read()
"""
        child_program = """
import os
from pathlib import Path
import signal
import sys
import time
if sys.argv[2] == "keep":
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
Path(sys.argv[1]).write_text(str(os.getpid()))
time.sleep(60)
"""
        parent_script = root / "detached-parent.py"
        parent_script.write_text(launch_helper)
        child_script = root / "detached-child.py"
        child_script.write_text(child_program)

        def cleanup_helper(directory, mode):
            marker = root / f"detached-helper-{mode}.pid"
            command = [sys.executable, str(parent_script), sys.executable, str(child_script), str(marker), mode]
            terminal = {"block": {"flavor": "com.superlogical.terminal.shell", "label": "Detached helper fixture",
                                  "options": {"cwd": str(directory), "shell": "none", "command": command}}}
            session, (block,) = space("Stop exact helper", terminal)
            deadline = time.monotonic() + 5
            while not marker.exists() or not marker.read_text():
                if time.monotonic() >= deadline:
                    snapshot = rex_call("com.superlogical.terminal.format", {
                        "session_id": session, "block_id": block, "args": {"format": "vt", "max_bytes": 4096},
                    })
                    raise AssertionError(f"Detached fixture did not start: {snapshot['content']}")
                time.sleep(.03)
            descriptor = os.pidfd_open(int(marker.read_text()))
            try:
                plan = preview(block, space=session)
                selected = dict(address(block, space=session), receipt=plan["receipt"],
                                steps=[row["id"] for row in plan["steps"] if row["available"]],
                                confirmed=[row["id"] for row in plan["steps"] if row["confirmation"]])
                result = read_result(http("/v1/task-cleanup/start", selected))
                assert "1 detached process" in plan["steps"][0]["title"], plan
                exited = bool(select.select([descriptor], [], [], 1)[0])
                if mode == "stop":
                    assert [row["status"] for row in result["steps"]] == ["done"] and exited, result
                else:
                    assert [row["status"] for row in result["steps"]] == ["failed", "skipped"], result
                    assert not exited and directory.is_dir()
            finally:
                try:
                    signal.pidfd_send_signal(descriptor, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                os.close(descriptor)

        unrelated = subprocess.Popen(["/bin/sleep", "60"], cwd=nearby, env=env, start_new_session=True)
        try:
            cleanup_helper(nearby, "stop")
            assert unrelated.poll() is None, "Cleanup stopped a process outside the Rex task."
        finally:
            stop(unrelated)
        print("PASS task cleanup stops the exact detached descendant that Rex's terminal close leaves running")
        busy_checkout = root / "helper-wont-stop"
        git(main, "worktree", "add", "-qb", "helper-wont-stop", busy_checkout)
        cleanup_helper(busy_checkout, "keep")
        print("PASS cleanup keeps the worktree when its detached process ignores a graceful stop")

    history_checkout = root / "local Git history"
    git(main, "worktree", "add", "-qb", "local-history", history_checkout)
    history_session, (history_block,) = space("Local Git history", pane(history_checkout, "Preserve local commits"))

    def history_step():
        (worktree,) = steps(preview(history_block, space=history_session), "worktree")
        return worktree

    assert history_step()["available"]
    git(main, "config", "extensions.worktreeConfig", "true")
    git(history_checkout, "config", "--worktree", "collie.fixture-note", "worktree-specific setting")
    assert git(history_checkout, "status", "--porcelain") == ""
    worktree = history_step()
    assert not worktree["available"] and "Worktree-local Git configuration would be lost." in worktree["reasons"], worktree
    local_config = Path(git(history_checkout, "rev-parse", "--path-format=absolute", "--git-path", "config.worktree"))
    assert "worktree-specific setting" in local_config.read_text()
    local_config.write_text("")
    assert history_step()["available"]
    print("PASS a clean worktree retains its private Git configuration and an empty configuration adds no protection")
    git(history_checkout, "update-ref", "refs/worktree/collie-fixture", "HEAD")
    assert git(history_checkout, "status", "--porcelain") == ""
    worktree = history_step()
    assert not worktree["available"] and "Worktree-local Git references would be lost." in worktree["reasons"], worktree
    git(history_checkout, "update-ref", "-d", "refs/worktree/collie-fixture")
    git(history_checkout, "switch", "-q", "--detach")
    git(history_checkout, "commit", "--allow-empty", "-qm", "Local draft")
    draft = git(history_checkout, "rev-parse", "HEAD")
    git(history_checkout, "switch", "-q", "local-history")
    assert git(history_checkout, "status", "--porcelain") == ""
    worktree = history_step()
    assert not worktree["available"] and "Its HEAD reflog is the only recorded history for local commits." in worktree["reasons"], worktree
    git(main, "branch", "saved-local-draft", draft)
    plan = preview(history_block, space=history_session)
    (worktree,) = steps(plan, "worktree")
    assert worktree["available"], worktree
    result = read_result(http("/v1/task-cleanup/start", dict(
        address(history_block, space=history_session), receipt=plan["receipt"], steps=["stop", worktree["id"]],
        confirmed=[worktree["id"]] if worktree["confirmation"] else [],
    )))
    assert all(outcome["status"] == "done" for outcome in result["steps"]), result
    assert not history_checkout.exists() and git(main, "rev-parse", "saved-local-draft") == draft
    print("PASS cleanup protects private refs and orphaned HEAD reflog commits in otherwise clean worktrees")


if __name__ == "__main__":
    with TemporaryDirectory(prefix="rr-cleanup-") as directory, ExitStack() as children:
        binary = Path(sys.argv[1]).resolve() if len(sys.argv) >= 2 else None
        output = Path(sys.argv[2]).resolve() if len(sys.argv) == 3 else Path(directory) / "screens"
        run(Path(directory), children, binary, output)
