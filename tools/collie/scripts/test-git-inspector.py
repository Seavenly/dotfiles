#!/usr/bin/env python3
"""Drive the Git inspector against actual local and linked Git worktrees in Rex."""
import json
import os
from contextlib import ExitStack
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import fixture_login

# A pane that only marks a folder. On macOS Rex starts a pane's command under login, which
# runs as root, and reports that process without a folder unless the command is an
# interactive shell holding the terminal, as a real shell pane is.
ANCHOR = ["/bin/zsh", "-f", "-i"] if sys.platform == "darwin" else ["/bin/cat"]

from hq_git import parse_numstat, parse_status


def retire(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=8)


def run(root, stack, binary, output):
    lazygit_case = os.environ.get("COLLIE_TEST_LAZYGIT") if binary else None
    editor_provider = os.environ.get("COLLIE_TEST_GIT_EDITOR_DELAY") if binary else None
    checkout = root / "Main checkout"
    checkout.mkdir()
    linked = root / "Linked worktree"
    spare = root / "Spare checkout"
    missing = root / "Missing checkout"
    conflict = root / "Conflict checkout"
    conflicted_file = "conflict\ndiff --git fixture.txt"
    environment = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)

    def git(*args):
        subprocess.run(["git", "-C", str(checkout), *args], env=environment, check=True, stdout=subprocess.DEVNULL)

    def commit(*args):
        return subprocess.check_output(["git", "-C", str(checkout), "-c", "user.name=Fixture",
                                        "-c", "user.email=fixture@example.invalid", *args],
                                       env=environment, text=True).strip()

    git("init", "--quiet", "--initial-branch=main")
    git("config", "diff.context", "3")
    git("config", "core.filemode", "true")

    def context_file(line):
        return "".join(f"context line {index:03d}\n" if index != 50 else f"{line}\n"
                       for index in range(1, 101))

    (checkout / "old file.txt").write_text("rename evidence\n")
    (checkout / "unstaged.txt").write_text(context_file("original"))
    makefile = checkout / "Makefile"
    makefile.write_text("verify:\n\t@echo ready\n\n")
    executable = checkout / "run-fixture"
    executable.write_text("#!/bin/sh\nprintf fixture\n")
    git("add", "--", "old file.txt", "unstaged.txt", makefile.name, executable.name)
    commit("commit", "-qm", "Baseline")
    git("branch", "feature/command")
    (checkout / "base-only.txt").write_text("advanced base\n")
    git("add", "--", "base-only.txt")
    commit("commit", "-qm", "Base-only commit")
    git("update-ref", "refs/remotes/origin/main", "main")
    git("symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main")
    git("switch", "--quiet", "feature/command")
    (checkout / "committed-only.txt").write_text("topic change\n")
    git("add", "--", "committed-only.txt")
    commit("commit", "-qm", "Topic-only commit")
    git("branch", "feature/delayed-review")
    git("update-ref", "refs/heads/origin/main", "HEAD")
    unrelated = commit("commit-tree", "HEAD^{tree}", "-m", "Independent root")
    git("update-ref", "refs/heads/independent", unrelated)
    git("worktree", "add", "--quiet", "--detach", str(linked))
    git("worktree", "add", "--quiet", str(spare), "main")
    git("worktree", "lock", "--reason", "Fixture asset is mounted", str(spare))
    git("worktree", "add", "--quiet", "--detach", str(missing))
    shutil.rmtree(missing)
    registrations = commit("worktree", "list", "--porcelain", "-z")
    git("mv", "--", "old file.txt", "renamed file.txt")
    (checkout / "unstaged.txt").write_text(context_file("modified"))
    (checkout / "odd\nname.txt").write_text("untracked\n")
    index = (checkout / ".git/index").read_bytes()
    conflict.mkdir()
    document = conflict / conflicted_file

    def merge_git(*args, check=True):
        return subprocess.run(["git", "-C", str(conflict), "-c", "user.name=Fixture",
                               "-c", "user.email=fixture@example.invalid", *args], env=environment,
                              check=check, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    merge_git("init", "-q", "-b", "main")
    document.write_text("base content\n")
    ours_deleted = conflict / "deleted on main.txt"
    theirs_deleted = conflict / "deleted on incoming.txt"
    both_added = conflict / "new on both.txt"
    ours_deleted.write_text("shared settings\n")
    theirs_deleted.write_text("shared settings\n")
    merge_git("add", "--", conflicted_file, ours_deleted.name, theirs_deleted.name)
    merge_git("commit", "-qm", "Before divergence")
    merge_git("switch", "-qc", "incoming")
    document.write_text("incoming content\n")
    ours_deleted.write_text("incoming settings\n")
    theirs_deleted.unlink()
    both_added.write_text("new in incoming\n")
    merge_git("add", "-A")
    merge_git("commit", "-qm", "Incoming change")
    merge_git("switch", "-q", "main")
    document.write_text("local content\n")
    ours_deleted.unlink()
    theirs_deleted.write_text("local settings\n")
    both_added.write_text("new on main\n")
    merge_git("add", "-A")
    merge_git("commit", "-qm", "Local change")
    assert merge_git("merge", "--no-edit", "incoming", check=False).returncode == 1
    conflict_index = (conflict / ".git/index").read_bytes()
    conflict_contents = {file: file.read_bytes() for file in (document, ours_deleted, theirs_deleted, both_added)}
    sample = "# branch.ab +3 -2\0u UU N... 100644 100644 100644 100644 abc def ghi a conflict.txt\0"
    parsed = parse_status(sample)
    assert parsed["conflicts"] == 1 and [parsed["ahead"], parsed["behind"]] == [3, 2]
    stats = parse_numstat("1\t2\tspace and\ttab.txt\0-\t-\tpicture.bin\0"
                          "20\t3\t\0old.txt\0new\nname.txt\0")
    assert stats == {
        "space and\ttab.txt": {"added":1, "removed":2, "binary":0},
        "picture.bin": {"added":0, "removed":0, "binary":1},
        "new\nname.txt": {"added":20, "removed":3, "binary":0},
    }
    large = root / "Large changes"
    small = "small [proof].txt"
    check_large = os.environ.get("COLLIE_TEST_LARGE_LOCAL_DIFF") == "1"
    if check_large:
        def large_git(*args):
            subprocess.run(["git", "-C", str(large), "-c", "user.name=Fixture", "-c",
                            "user.email=fixture@example.invalid", *args], env=environment,
                           check=True, stdout=subprocess.DEVNULL)

        large.mkdir()
        large_git("init", "--quiet", "--initial-branch=main")
        for name in (small, "small p.txt", "large.txt"):
            (large / name).write_text("before\n")
        large_git("add", "--", ".")
        large_git("commit", "-qm", "Baseline")
        (large / small).write_text("small staged fixture\n")
        (large / "small p.txt").write_text("sibling changed\n")
        (large / "large.txt").write_text(("generated content " * 8 + "\n") * 64000)
        large_git("add", "--", ".")
        (large / small).write_text("small unstaged fixture\n")
        (large / "extra").mkdir()
        for number in range(142):
            (large / "extra" / f"draft-{number:03}.md").write_text("scratch notes\n")
        later = "zz-releases/Łódź final\u202e.md"
        (large / "zz-releases").mkdir()
        (large / later).write_text("found the release notes\n")
        large_index = (large / ".git/index").read_bytes()

    rex = shutil.which("rex")
    assert rex, "Rex is required for this proof"
    config = root / "init.lua"
    config.touch()
    socket = root / "rex.sock"
    terminal_env = dict(environment, XDG_CONFIG_HOME=str(root / "terminal-config"),
                        XDG_DATA_HOME=str(root / "terminal-data"), XDG_STATE_HOME=str(root / "terminal-state"))
    if lazygit_case:
        lazygit_executable = Path(os.environ["COLLIE_TEST_LAZYGIT_BIN"])
        assert lazygit_executable.is_absolute() and os.access(lazygit_executable, os.X_OK)
        directory = Path(subprocess.check_output(
            [str(lazygit_executable), "--print-config-dir"], env=terminal_env, text=True,
        ).strip()).resolve()
        assert directory.is_relative_to(root.resolve())
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "config.yml").write_text(
            "disableStartupPopups: true\ngit:\n  autoFetch: false\nupdate:\n  method: never\n"
        )
    host = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                             str(root / "rex"), "--config", str(config), "--restore=false"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            env=terminal_env)
    stack.callback(retire, host)
    deadline = time.monotonic() + 6
    while not socket.is_socket():
        assert host.poll() is None and time.monotonic() < deadline
        time.sleep(.03)

    def terminal(path, title):
        result = json.loads(subprocess.check_output(
            [rex, "--server", str(socket), "api", "call", "session.create", "-"], text=True,
            input=json.dumps({"label": title, "initial_windows": [{"layout": {"block": {
                "flavor": "com.superlogical.terminal.shell", "options": {"shell": "none", "cwd": str(path),
                                                                        "command": ANCHOR},
            }}}]}),
        ))
        return {"session": result["session_id"], "block": result["initial_windows"][0]["block_ids"][0]}

    main = terminal(checkout, "Main checkout")
    second = terminal(linked, "Linked worktree")
    plain = terminal(root, "Outside Git")
    conflict_target = terminal(conflict, "Conflict checkout")
    large_target = terminal(large, "Large changes") if check_large else None
    if binary:
        nested = linked / "nested"
        nested.mkdir()
        unrelated = linked.with_name(linked.name + "-next")
        unrelated.mkdir()

        def pane(path):
            return {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "cwd": str(path), "command": ANCHOR,
            }}}

        def open_tab(name, layout):
            return json.loads(subprocess.check_output(
                [rex, "--server", str(socket), "api", "call", "session.new_window", "-"],
                input=json.dumps({"session_id": second["session"], "window_label": name, "layout": layout}),
                text=True,
            ))["block_ids"]

        other_panes = open_tab("Other panes in this checkout", {"split": {
            "direction": "horizontal", "before": pane(nested), "after": pane(nested),
        }})
        open_tab("Similar folder, separate checkout", pane(unrelated))
    state = root / "hq"
    fixture_bin = root / "bin"
    fixture_bin.mkdir()
    if lazygit_case:
        (fixture_bin / "lazygit").symlink_to(lazygit_executable)
    editor = fixture_bin / "nvim"
    editor.write_text(f"#!{sys.executable}\n" + '''
import json, os, sys
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
block = os.environ["REX_BLOCK"]
pending = root / f"editor-{block}.pending"
pending.write_text(json.dumps({"argv": sys.argv[1:], "cwd": os.getcwd()}))
pending.replace(pending.with_suffix(".json"))
print("GIT_EDITOR_READY", flush=True)
os.execv("/bin/cat", ["/bin/cat"])
''')
    editor.chmod(0o755)
    tuicr = fixture_bin / "tuicr"
    real_tuicr = os.environ.get("COLLIE_TEST_BRANCH_TUICR")
    if real_tuicr:
        assert Path(real_tuicr).is_absolute() and os.access(real_tuicr, os.X_OK)
        tuicr.symlink_to(real_tuicr)
    else:
        tuicr.write_text('#!/bin/sh\nprintf "BRANCH_REVIEW_READY\\n%s\\n" "$PWD"\n'
                         'printf "%s\\n" "$@"\nstty raw -echo\nexec /bin/cat\n')
        tuicr.chmod(0o755)
    env = dict(environment, REX_SERVER=str(socket), COLLIE_SOCKET=str(socket), COLLIE_HQ_STATE=str(state),
               XDG_CONFIG_HOME=str(root / "config"), GIT_DIR=str(root / "incorrect-ambient-directory"),
               PATH=str(fixture_bin) + os.pathsep + environment["PATH"])
    fixture_login.keep_path(env, root / "login-profile")
    if editor_provider:
        env.update(CLAUDE_CONFIG_DIR=str(root / "claude"), CODEX_HOME=str(root / "codex"))
    host_script = Path(__file__).with_name("hq-host.py").resolve()
    service_command = [sys.executable, str(host_script)]
    if binary or check_large:
        env.update(COLLIE_TEST_GIT_SEARCH_MARKER=str(root / "slow-file-query"), PYTHONPATH=str(host_script.parent))
        service_command = [sys.executable, "-c", """
import json, os, runpy, sys, time
from pathlib import Path
import hq_git

read = hq_git.read_worktree
def slow_file_query(*args, **opts):
    if opts.get("find") == "draft-000":
        Path(os.environ["COLLIE_TEST_GIT_SEARCH_MARKER"]).touch()
        time.sleep(.85)
    return read(*args, **opts)

hq_git.read_worktree = slow_file_query
review = hq_git.review_revisions
def delayed_review(directory, git, expected, base, topic):
    if topic == "refs/heads/feature/delayed-review":
        time.sleep(.55)
    return review(directory, git, expected, base, topic)
hq_git.review_revisions = delayed_review
sys.argv.pop(0)
lazygit_case = os.environ.get("COLLIE_TEST_LAZYGIT")
editor_case = os.environ.get("COLLIE_TEST_GIT_EDITOR_DELAY")
if lazygit_case not in ("delayed", "missing") and not editor_case:
    runpy.run_path(sys.argv[0], run_name="__main__")
else:
    host = runpy.run_path(sys.argv[0], run_name="worktree_fixture")
    service = host["main"].__globals__
    if lazygit_case == "delayed":
        open_lazygit = service["open_lazygit"]
        def delayed_lazygit(*args):
            target = open_lazygit(*args)
            root = Path(os.environ["COLLIE_HQ_STATE"]).parent
            (root / "lazygit-started").touch()
            deadline = time.monotonic() + 8
            while not (root / "lazygit-release").exists() and time.monotonic() < deadline:
                time.sleep(.02)
            return target
        service["open_lazygit"] = delayed_lazygit
    elif lazygit_case == "missing":
        executable = service["executable"]
        def without_lazygit(name):
            if name == "lazygit":
                raise ValueError("lazygit is unavailable on the Rex host.")
            return executable(name)
        service["executable"] = without_lazygit
    if editor_case:
        open_editor = service["open_worktree_editor"]
        def delayed_editor(*args):
            root = Path(os.environ["COLLIE_HQ_STATE"]).parent
            target = open_editor(*args)
            if (root / "editor-hold").exists():
                receipt = root / "editor-response"
                receipt.write_text(json.dumps(target))
                receipt.replace(root / "editor-held")
                deadline = time.monotonic() + 8
                while not (root / "editor-release").exists() and time.monotonic() < deadline:
                    time.sleep(.02)
            return target
        service["open_worktree_editor"] = delayed_editor
    host["main"]()
""", str(host_script)]
    service = subprocess.Popen([*service_command, "serve", "--port", "0"],
                               stdout=subprocess.PIPE, env=env, text=True)
    stack.callback(retire, service)
    endpoint = "http://" + service.stdout.readline().split()[-1]
    token_path = state / "token"

    def read(target, authenticated=True, **options):
        headers = {"Authorization": "Bearer " + token_path.read_text().strip()} if authenticated else {}
        with urlopen(Request(f"{endpoint}/v1/worktree?{urlencode(dict(target, **options))}", headers=headers), timeout=12) as response:
            return json.load(response)

    def patch(target, selected, scope, **options):
        query = urlencode(dict(target, root=str(selected), scope=scope, **options))
        headers = {"Authorization": "Bearer " + token_path.read_text().strip()}
        with urlopen(Request(f"{endpoint}/v1/worktree/diff?{query}", headers=headers), timeout=18) as response:
            return response.read().decode("utf-8")

    def post(route, data, authenticated=True):
        headers = {"Content-Type": "application/json"}
        if authenticated:
            headers["Authorization"] = "Bearer " + token_path.read_text().strip()
        request = Request(f"{endpoint}{route}", headers=headers, data=json.dumps(data).encode())
        with urlopen(request, timeout=18) as response:
            return json.load(response)

    def launch_branch(target, selected, base, topic, authenticated=True):
        return post("/v1/worktree/tuicr", dict(target, root=str(selected), base=base, topic=topic), authenticated)

    if lazygit_case:
        before = commit("ls-files", "--stage", "-z")
        scope = dict(session=second["session"], block=other_panes[0])
        try:
            post("/v1/worktree/lazygit", scope, authenticated=False)
        except HTTPError as error:
            assert error.code == 404
        else:
            raise AssertionError("Launching lazygit must require the HQ token")
        fixture = dict(anchor=scope, plain=plain, checkout=str(linked), root=str(root), mode=lazygit_case)
        desktop = dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                       COLLIE_LAZYGIT_PROOF=json.dumps(fixture))
        if sys.platform == "darwin":
            desktop["HOME"] = str(root / "desktop-home")
        subprocess.run([str(binary), "--proof", str(output)], timeout=35, env=desktop, check=True)
        assert commit("ls-files", "--stage", "-z") == before
        return

    try:
        read(main, authenticated=False)
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("Git status must require the HQ token")
    data = read(main)
    repo = data["repository"]
    assert Path(data["directory"]).resolve() == checkout.resolve()
    assert repo["branch"] == "feature/command" and not repo["linked"] and not repo["detached"]
    assert "branches" not in repo, "A status poll enumerated branches without opening the picker"
    assert "checkouts" not in repo, "A status poll enumerated sibling checkouts without opening the list"
    assert "lines" not in repo, "A normal status poll computed line diffs"
    assert "close_assessment" not in repo
    counts = read(main, lines=1)["repository"]
    assert counts["lines"]["staged"] == {"added":0, "removed":0, "binary":0}
    assert counts["lines"]["unstaged"] == {"added":1, "removed":1, "binary":0}
    files = {item["path"]:item for item in counts["files"]}
    assert files["renamed file.txt"]["staged_lines"] == counts["lines"]["staged"]
    assert files["unstaged.txt"]["unstaged_lines"] == counts["lines"]["unstaged"]
    assert "unstaged_lines" not in files["odd\nname.txt"]
    options = read(main, branches=1)["repository"]["branches"]["options"]
    assert {row["reference"] for row in options} == {
        "refs/heads/main", "refs/heads/independent", "refs/heads/feature/delayed-review",
        "refs/remotes/origin/main", "refs/heads/origin/main",
    }
    assert {row["reference"] for row in options if row["suggested"]} == {"refs/remotes/origin/main"}
    if binary and os.environ.get("COLLIE_TEST_BRANCH_PICKER_SCALE"):
        base = commit("rev-parse", "refs/heads/main")
        refs = "".join(f"create refs/heads/scale/branch-{index:03} {base}\n" for index in range(120))
        subprocess.run(["git", "-C", str(checkout), "update-ref", "--stdin"],
                       input=refs, text=True, env=environment, check=True)
        desktop = dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                       COLLIE_BRANCH_PICKER_SCALE_PROOF=json.dumps(main))
        if sys.platform == "darwin":
            desktop["HOME"] = str(root / "desktop-home")
        subprocess.run([str(binary), "--proof", str(output)], env=desktop, check=True, timeout=35)
        assert (checkout / ".git/index").read_bytes() == index
        return
    checkouts = read(main, checkouts=1)["repository"]["checkouts"]
    rows = {row["path"]: row for row in checkouts["options"]}
    assert not checkouts["limited"] and rows.keys() == {str(linked), str(spare), str(missing)}
    assert rows[str(linked)]["available"] and rows[str(linked)]["branch"] is None
    assert rows[str(spare)]["available"] and rows[str(spare)]["branch"] == "main" and rows[str(spare)]["locked"]
    assert not rows[str(missing)]["available"]
    assert [repo[key] for key in ("staged", "unstaged", "untracked", "conflicts", "total")] == [1, 1, 1, 0, 3]
    assert repo["files"][0] == {"path": "renamed file.txt", "original": "old file.txt", "index": "R",
                                "worktree": ".", "kind": "tracked"}
    assert repo["files"][-1]["path"] == "odd\nname.txt"
    rename_matches = read(main, find="OLD renamed")["repository"]
    assert rename_matches["total"] == 3 and rename_matches["file_matches"] == 1
    assert rename_matches["files"] == [repo["files"][0]]
    detached = read(second)["repository"]
    assert detached["linked"] and detached["detached"] and detached["total"] == 0
    assessed = read(second, assess_close=1)["repository"]
    assert assessed["close_assessment"] == {
        "locked": False, "base": "refs/remotes/origin/main", "merged": False,
    }
    assert assessed["detached"] and "branches" not in assessed
    assert read(main, assess_close=1)["repository"]["total"] == 3
    assert read(plain)["repository"] is None
    staged = patch(main, checkout, "staged")
    unstaged = patch(main, checkout, "unstaged")
    assert "rename to renamed file.txt" in staged and "unstaged.txt" not in staged
    assert patch(main, checkout, "staged-file", path="renamed file.txt", original="old file.txt") == staged
    assert patch(main, checkout, "unstaged-file", path="renamed file.txt", original="old file.txt") == ""
    assert "+modified\n" in unstaged and "renamed file.txt" not in unstaged
    expanded = patch(main, checkout, "unstaged", context="40")
    assert " context line 020\n" in expanded and " context line 020\n" not in unstaged
    try:
        patch(main, checkout, "unstaged", context="81")
    except HTTPError as error:
        assert error.code == 409 and "0 to 80" in error.read().decode()
    else:
        raise AssertionError("An out-of-range context count was accepted")
    assert patch(second, linked, "unstaged") == ""
    editor_route = "/v1/worktree/editor"
    opening = dict(main, root=str(checkout), file="unstaged.txt", line=50, text="modified")
    link = checkout / "outside-link"
    link.symlink_to(spare / "unstaged.txt")
    try:
        for candidate, authenticated, code, reason in (
            (opening, False, 404, None),
            (dict(opening, text="original"), True, 409, "changed"),
            (dict(opening, file="../Spare checkout/unstaged.txt"), True, 409, "file in this checkout"),
            (dict(opening, file=link.name), True, 409, "regular file"),
            (dict(opening, **second), True, 409, "different checkout"),
        ):
            try:
                post(editor_route, candidate, authenticated)
            except HTTPError as error:
                assert error.code == code and (reason is None or reason in json.load(error)["message"])
            else:
                raise AssertionError("An invalid edit request opened a terminal")
        assert not list(root.glob("editor-*.json"))
    finally:
        link.unlink()
    opened = post(editor_route, opening)
    assert opened["session"] == main["session"] and opened["block"] != main["block"]
    receipt = root / f"editor-{opened['block']}.json"
    deadline = time.monotonic() + 6
    while not receipt.is_file():
        assert time.monotonic() < deadline, "The editor did not start in the new Rex tab"
        time.sleep(.03)
    assert json.loads(receipt.read_text()) == {"argv": ["+50", "--", str(checkout / "unstaged.txt")],
                                             "cwd": str(checkout)}
    subprocess.run([rex, "--server", str(socket), "api", "call", "block.close", "-"],
                   input=json.dumps({"session_id": opened["session"], "block_id": opened["block"]}),
                   text=True, check=True, stdout=subprocess.DEVNULL)
    print("PASS Git opens a verified current worktree line in a new editor tab and refuses stale or escaped lines")
    if editor_provider:
        assert editor_provider in ("claude", "codex")
        subprocess.run([sys.executable, str(host_script), f"{editor_provider}-hook"], check=True, text=True,
                       env=dict(env, REX_SESSION=main["session"], REX_BLOCK=main["block"]),
                       input=json.dumps({"hook_event_name": "SessionStart",
                           "session_id": "b5715088-3e01-4deb-9ccb-55f6c63ee313",
                           "session_title": f"{editor_provider.title()} worktree",
                           "cwd": str(checkout)}))
        desktop = dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                       COLLIE_GIT_EDITOR_FOCUS_PROOF=json.dumps({
                           "target": main, "checkout": str(checkout), "gate": str(root),
                       }))
        if sys.platform == "darwin":
            desktop["HOME"] = str(root / "desktop-home")
        subprocess.run([str(binary), "--proof", str(output), "--profile", "git-editor-focus"],
                       check=True, timeout=40, env=desktop)
        return
    branch_patch = patch(main, checkout, "branch", base="refs/remotes/origin/main")
    assert "+topic change\n" in branch_patch and "base-only.txt" not in branch_patch
    assert all(path not in branch_patch for path in ("unstaged.txt", "renamed file.txt", "odd"))
    assert patch(second, linked, "branch", base="refs/heads/main") == branch_patch
    new_patch = patch(main, checkout, "untracked", path="odd\nname.txt")
    assert '+++ "b/odd\\nname.txt"' in new_patch and "+untracked\n" in new_patch
    for name, content, marker in (("empty.html", b"", "new file mode"),
                                  ("binary attachment", b"\x00fixture", "Binary files"),
                                  ("-", b"literal dash\n", "+literal dash\n")):
        file = checkout / name
        file.write_bytes(content)
        assert marker in patch(main, checkout, "untracked", path=name)
        file.unlink()
    symlink = checkout / "outside link"
    symlink.symlink_to(root / "init.lua")
    for path, message in (("unstaged.txt", "no longer untracked"),
                          ("../init.lua", "Choose a file"),
                          (symlink.name, "regular file")):
        try:
            patch(main, checkout, "untracked", path=path)
        except HTTPError as error:
            assert error.code == 409 and message in error.read().decode()
        else:
            raise AssertionError(f"Untracked diff returned an invalid source {path}")
    symlink.unlink()
    conflicted = read(conflict_target)["repository"]
    assert conflicted["conflicts"] == 4 and conflicted["files"][0]["path"] == conflicted_file
    for side, line in (("base", "base content"), ("ours", "local content"), ("theirs", "incoming content")):
        result = patch(conflict_target, conflict, "conflict", path=conflicted_file, side=side)
        assert result.startswith('diff --git "a/conflict') and "* Unmerged path" not in result
        assert "<<<<<<< HEAD" in result and (f" {line}\n" in result or f"-{line}\n" in result)
    for file, side, line in ((ours_deleted, "ours", "incoming settings"),
                             (theirs_deleted, "theirs", "local settings"),
                             (both_added, "base", "new on main")):
        result = patch(conflict_target, conflict, "conflict", path=file.name, side=side)
        assert "--- /dev/null\n" in result and f"+{line}\n" in result, (file, side, result)
    by_file = {file["path"]: file for file in conflicted["files"]}
    assert by_file[ours_deleted.name]["missing_stages"] == ["ours"]
    assert by_file[theirs_deleted.name]["missing_stages"] == ["theirs"]
    assert by_file[both_added.name]["missing_stages"] == ["base"]
    assert patch(conflict_target, conflict, "conflict", path=ours_deleted.name, side="theirs") == ""
    for address, selected, name, side, message in (
        (main, checkout, "unstaged.txt", "ours", "no longer conflicted"),
        (conflict_target, conflict, conflicted_file, "--cached", "Choose the base"),
    ):
        try:
            patch(address, selected, "conflict", path=name, side=side)
        except HTTPError as error:
            assert error.code == 409 and message in error.read().decode()
        else:
            raise AssertionError(f"Invalid conflict comparison succeeded for {name}")
    for reference, message in (("--cached", "Choose a local"), ("refs/heads/missing", "base branch is unavailable"),
                               ("refs/heads/independent", "No shared history")):
        try:
            patch(main, checkout, "branch", base=reference)
        except HTTPError as error:
            assert error.code == 409 and message in error.read().decode(), (reference, message)
        else:
            raise AssertionError(f"Expected a clear branch comparison error for {reference}")
    try:
        patch(second, checkout, "unstaged")
    except HTTPError as error:
        assert error.code == 409 and "different checkout" in error.read().decode()
    else:
        raise AssertionError("Diff from a changed terminal directory returned the wrong repository")
    base_ref, topic_ref = "refs/remotes/origin/main", "refs/heads/feature/command"
    assert patch(main, checkout, "branch-pair", base=base_ref, topic=topic_ref) == branch_patch
    reverse_patch = patch(main, checkout, "branch-pair", base=topic_ref, topic=base_ref)
    assert "base-only.txt" in reverse_patch
    assert all(path not in reverse_patch for path in ("committed-only.txt", "unstaged.txt", "renamed file.txt", "odd"))
    print("PASS native branch pairs read either topic from its branch point without touching the checkout")
    for target, folder, base, topic, auth, status, message in (
        (main, checkout, base_ref, topic_ref, False, 404, ""),
        (main, checkout, "--all", topic_ref, True, 409, "base"),
        (main, checkout, base_ref, "HEAD", True, 409, "topic"),
        (main, checkout, base_ref, base_ref, True, 409, "different"),
        (main, checkout, base_ref, "refs/heads/independent", True, 409, "shared history"),
        (second, checkout, base_ref, topic_ref, True, 409, "different checkout"),
    ):
        try:
            launch_branch(target, folder, base, topic, auth)
        except HTTPError as error:
            assert error.code == status and message in error.read().decode(), (base, topic, error)
        else:
            raise AssertionError(f"Invalid branch pair succeeded: {base}, {topic}")
        if auth:
            try:
                patch(target, folder, "branch-pair", base=base, topic=topic)
            except HTTPError as error:
                assert error.code == status and message in error.read().decode(), (base, topic, error)
            else:
                raise AssertionError(f"Invalid native branch pair succeeded: {base}, {topic}")
    expected_revisions = commit("rev-parse", base_ref) + "..." + commit("rev-parse", topic_ref)
    with ThreadPoolExecutor(max_workers=2) as calls:
        one, two = calls.map(lambda _: launch_branch(main, checkout, base_ref, topic_ref), range(2))
    assert one == two and one["session"] == main["session"] and one["block"] != main["block"]
    if binary:
        command = [str(binary), "--proof", str(output), "--profile", "inspector-proof"]
        initial_topic = commit("rev-parse", base_ref)
        advanced_topic = commit("commit-tree", f"{topic_ref}^{{tree}}", "-p", initial_topic,
                                "-m", "Move the chosen topic while Review is open")
        initial_head = commit("rev-parse", topic_ref)
        advanced_head = commit("commit-tree", f"{base_ref}^{{tree}}", "-p", initial_head,
                               "-m", "Advance the checked-out branch while Review is open")
        desktop = dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                       COLLIE_WORKTREE_EDITOR_PROOF=str(root),
                       COLLIE_WORKTREE_PROOF=json.dumps({"linked":second["block"], "plain":plain["block"],
                                                         "source": main["block"],
                                                         "linked_path":str(linked), "spare":str(spare),
                                                         "other_panes":other_panes,
                                                         "conflict":conflict_target["block"],
                                                         "conflicted_file":conflicted_file,
                                                         "branch_review": one["block"],
                                                         "checkout": str(checkout),
                                                         "initial_topic": initial_topic,
                                                         "advanced_topic": advanced_topic,
                                                         "initial_head": initial_head,
                                                         "advanced_head": advanced_head,
                                                         "real_tuicr": bool(real_tuicr),
                                                         "revisions": expected_revisions}))
        if sys.platform == "darwin":
            desktop["HOME"] = str(root / "desktop-home")

        def inspect(profile_env, timeout):
            completed = subprocess.run(command, timeout=timeout, env=profile_env,
                                       stderr=subprocess.PIPE, text=True)
            sys.stderr.write(completed.stderr)
            completed.check_returncode()
            assert not any("command-agents-scroll" in line and "is 0 pt tall" in line
                           for line in completed.stderr.splitlines()), "Command collapsed its Agents viewport"

        workspace_resume = os.environ.get("COLLIE_TEST_GIT_WORKSPACE_RESUME")
        if workspace_resume:
            proof = [str(binary), "--proof", str(output / "workspace"), "--profile", "git-workspace"]
            modes = (
                ("draft-workspace-save", "draft-workspace-reopen",
                 "draft-workspace-discarded", "draft-workspace-saved")
                if workspace_resume == "draft" else ("workspace-save", "workspace-reopen")
            )
            for mode in modes:
                if mode == "workspace-reopen":
                    source = checkout / "unstaged.txt"
                    contents = source.read_bytes()
                    assert contents.count(b"modified\n") == 1
                    source.write_bytes(contents.replace(b"modified\n", b"Inserted after closing Collie\nmodified\n"))
                subprocess.run(proof, check=True, timeout=30, env=dict(
                    desktop, COLLIE_GIT_BOOKMARK_PROOF=json.dumps(dict(mode=mode, source=main, other=second)),
                ))
            return

        inspect(desktop, 45)
        only_terminal = dict(desktop, COLLIE_TEST_INSPECTOR_REOPEN="terminal-only")
        only_terminal.pop("COLLIE_HQ_URL")
        only_terminal.pop("COLLIE_HQ_TOKEN_FILE")
        only_terminal.pop("COLLIE_HQ_TOKEN", None)
        inspect(only_terminal, 14)
        inspect(dict(desktop, COLLIE_TEST_INSPECTOR_REOPEN="git"), 14)
        if os.environ.get("COLLIE_TEST_GIT_BOOKMARK"):
            proof = [str(binary), "--proof", str(output / "bookmark"), "--profile"]
            payload = {"source": main, "other": second}

            def bookmark(mode, profile="git-bookmark", **expected):
                subprocess.run(proof + [profile], check=True, timeout=30, env=dict(
                    desktop, COLLIE_GIT_BOOKMARK_PROOF=json.dumps(dict(payload, mode=mode, **expected)),
                ))

            bookmark("save")
            source = checkout / "unstaged.txt"
            contents = source.read_bytes()
            try:
                assert contents.count(b"modified\n") == 1
                moved = contents.replace(b"modified\n", b"Inserted after closing Collie\nmodified\n")
                source.write_bytes(moved)
                bookmark("resume")
                source.write_bytes(moved.replace(b"modified\n", b"Replacement at the saved location\n"))
                bookmark("stale")
            finally:
                source.write_bytes(contents)
            bookmark("head-save", "git-head-bookmark", head=initial_head)
            git("update-ref", topic_ref, advanced_head, initial_head)
            try:
                bookmark("head-resume", "git-head-bookmark", head=initial_head)
            finally:
                git("update-ref", topic_ref, initial_head, advanced_head)
    advanced_tip = commit("commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "Fixture advancement")
    git("update-ref", topic_ref, advanced_tip)
    advanced = launch_branch(main, checkout, base_ref, topic_ref)
    assert advanced["block"] != one["block"], "A moved ref reused a review of the old commits"
    git("update-ref", topic_ref, expected_revisions.split("...")[1])
    if large_target:
        all_files = read(large_target)["repository"]
        assert len(all_files["files"]) == 120 and all_files["total"] == 146
        assert later not in {row["path"] for row in all_files["files"]}
        filtered = read(large_target, find="łódź final")["repository"]
        assert filtered["file_matches"] == 1 and filtered["files"][0]["path"] == later
        assert read(large_target, find="missing fixture")["repository"]["file_matches"] == 0
        try:
            patch(large_target, large, "staged")
        except HTTPError as error:
            assert error.code == 409 and "exceeds 8 MiB" in error.read().decode()
        else:
            raise AssertionError("Large fixture is too small to exceed the repository patch cap")
        staged_file = patch(large_target, large, "staged-file", path=small, original="small p.txt")
        unstaged_file = patch(large_target, large, "unstaged-file", path=small)
        assert "\n+small staged fixture\n" in staged_file and "sibling changed" not in staged_file
        assert "\n-small staged fixture\n+small unstaged fixture\n" in unstaged_file
        try:
            patch(large_target, large, "staged-file", path="../init.lua")
        except HTTPError as error:
            assert error.code == 409 and "Choose a file" in error.read().decode()
        else:
            raise AssertionError("A file path outside the active checkout was accepted")
        if binary:
            subprocess.run([str(binary), "--proof", str(output / "large")], check=True, timeout=30,
                           env=dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                                    COLLIE_WORKTREE_TRACKED_FILE_PROOF=large_target["block"]))
        assert (large / ".git/index").read_bytes() == large_index
        assert (large / small).read_text() == "small unstaged fixture\n"
    assert (checkout / ".git/index").read_bytes() == index
    assert (checkout / "unstaged.txt").read_text() == context_file("modified")
    assert commit("worktree", "list", "--porcelain", "-z") == registrations
    assert (conflict / ".git/index").read_bytes() == conflict_index
    assert all(file.read_bytes() == contents for file, contents in conflict_contents.items())
    print("PASS scoped Git reads preserve indexes and worktrees across untracked files, merge conflicts, and branch changes")

    makefile.write_text("verify:\n    @echo ready\n\n")
    makefile.chmod(0o755)
    executable.chmod(0o755)
    make_patch = patch(main, checkout, "unstaged-file", path=makefile.name)
    assert "-\t@echo ready\n+    @echo ready\n \n" in make_patch
    git("config", "diff.suppressBlankEmpty", "true")
    compact_patch = patch(main, checkout, "unstaged-file", path=makefile.name)
    assert "-\t@echo ready\n+    @echo ready\n\n" in compact_patch
    for diff in (make_patch, patch(main, checkout, "unstaged-file", path=executable.name)):
        assert "\nold mode 100644\nnew mode 100755\n" in diff
    if binary:
        ui_env = dict(env, COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                      COLLIE_LOCAL_FIDELITY_PROOF=main["block"])
        if sys.platform == "darwin":
            ui_env["HOME"] = str(root / "fidelity-home")
        subprocess.run([str(binary), "--proof", str(output / "fidelity"), "--profile", "local-diff-fidelity"],
                       env=ui_env, check=True, timeout=30)
    assert (checkout / ".git/index").read_bytes() == index
    assert makefile.read_bytes() == b"verify:\n    @echo ready\n\n"
    assert (makefile.stat().st_mode & 0o777) == 0o755 and (executable.stat().st_mode & 0o777) == 0o755


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    output = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path("artifacts/git-inspector")
    with ExitStack() as stack:
        # Resolved, as HQ reports checkouts: macOS keeps temporary folders behind a link.
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-git-proof-"))).resolve()
        run(root, stack, binary, output)
