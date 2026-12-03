#!/usr/bin/env python3
"""Serve one synthetic pull request through disposable HQ and Git checkouts."""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import fixture_login

# A pane that only marks a folder. On macOS Rex starts a pane's command under login, which
# runs as root, and reports that process without a folder unless the command is an
# interactive shell holding the terminal, as a real shell pane is.
ANCHOR = ["/bin/zsh", "-f", "-i"] if sys.platform == "darwin" else ["/bin/cat"]


REPO = "sample/context"
FILE = "src/café notes.txt"
TICKET = "X-Collie-Diff-Context"
OLD_TICKET = "X-Collie-Diff-Old-Context"
VERSION = "X-Collie-Diff-Context-Revision"


def fixture_program(path, source):
    path.write_text(f"#!{sys.executable}\n" + source)
    path.chmod(0o700)


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=6)


def verify(root, stack, binary, screenshots):
    real_git = shutil.which("git")
    real_rex = shutil.which("rex")
    assert real_git and real_rex, "Git and Rex are required."
    project, upstream, writer = root / "projects" / "sample", root / "upstream.git", root / "writer"
    home = root / "home"
    home.mkdir()
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(root / "config"),
               XDG_STATE_HOME=str(root / "state"), COLLIE_PROJECTS_DIR=str(project.parent),
               COLLIE_HQ_STATE=str(root / "hq"), GIT_AUTHOR_NAME="Fixture", GIT_AUTHOR_EMAIL="fixture@example.test",
               GIT_COMMITTER_NAME="Fixture", GIT_COMMITTER_EMAIL="fixture@example.test")
    for name in ("COLLIE_HQ_TOKEN", "COLLIE_DEMO", "REX_BLOCK", "REX_SESSION"):
        env.pop(name, None)

    def git(directory, *args):
        return subprocess.check_output([real_git, "-C", str(directory), *args], text=True, env=env).rstrip("\n")

    git(root, "init", "-q", "--bare", "-b", "main", str(upstream))
    git(root, "init", "-q", "-b", "main", str(writer))
    source = writer / FILE
    source.parent.mkdir()
    lines = [f"context {number:03}" for number in range(1, 201)]
    long_file = [f"long gap {number}" for number in range(1, 8501)]
    source.write_text("\n".join(lines) + "\n")
    (writer / "untouched.txt").write_text("not in the patch\n")
    (writer / "second.txt").write_text("\n".join(long_file) + "\n")
    git(writer, "add", ".")
    git(writer, "commit", "-qm", "Base of the comparison")
    git(writer, "push", "-q", str(upstream), "main")
    git(writer, "checkout", "-qb", "review")
    changed = lines.copy()
    changed[59] = "first change"
    changed[129] = "second change"
    source.write_text("\n".join(changed) + "\n")
    (writer / "second.txt").write_text("\n".join([*long_file[:89], "another file", *long_file[90:]]) + "\n")
    git(writer, "commit", "-qam", "Two changes with separate gaps")
    head = git(writer, "rev-parse", "HEAD")
    git(writer, "push", "-q", str(upstream), "HEAD:refs/pull/7/head")
    git(writer, "checkout", "-q", "main")
    (writer / "untouched.txt").write_text("new on the base branch\n")
    git(writer, "commit", "-qam", "Advance the base branch")
    base = git(writer, "rev-parse", "HEAD")
    git(writer, "push", "-q", str(upstream), "main")
    project.parent.mkdir()
    git(root, "clone", "-q", "--single-branch", str(upstream), str(project))
    git(project, "remote", "set-url", "origin", f"https://github.com/{REPO}.git")
    (project / FILE).write_text("edited independently in the checkout\n")
    local_status = git(project, "status", "--porcelain=v1")
    public_refs = git(project, "show-ref")
    index = (project / ".git/index").read_bytes()
    bin_dir = root / "bin"
    bin_dir.mkdir()
    fixture_program(bin_dir / "git", f"""
import os, sys
args = sys.argv[1:]
if "fetch" in args and "--refmap=" in args:
    remote = args.index("--") + 1
    assert args[remote] == "origin", args
    args[remote] = {str(upstream)!r}
os.execv({real_git!r}, [{real_git!r}, *args])
""")
    detail = json.dumps({"number": 7, "head": {"sha": head},
                         "base": {"sha": base, "repo": {"full_name": REPO}}})
    fixture_program(bin_dir / "gh", f"""
import sys
args = sys.argv[1:]
if args[-1] == "repos/{REPO}/pulls/7":
    print({detail!r})
elif args[:3] == ["pr", "diff", "8"]:
    print("GitHub fallback fixture")
elif args[-1] == "user":
    print('{{"login":"fixture"}}')
elif args[:2] == ["pr", "list"]:
    print("[]")
else:
    sys.exit(1)
""")
    socket = root / "rex.sock"
    env.update(PATH=f"{bin_dir}{os.pathsep}{env['PATH']}", REX_SERVER=str(socket), COLLIE_SOCKET=str(socket))
    fixture_login.keep_path(env, root / "login-profile")
    config = root / "rex.lua"
    config.touch()
    rex = subprocess.Popen([real_rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                            str(root / "rex"), "--config", str(config), "--restore=false"],
                           env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    stack.callback(stop, rex)
    deadline = time.monotonic() + 5
    while not socket.is_socket():
        assert rex.poll() is None and time.monotonic() < deadline, "Fixture Rex did not start."
        time.sleep(.02)
    host = str(Path(__file__).with_name("hq-host.py"))
    service = subprocess.Popen([sys.executable, host, "serve", "--port", "0"], env=env,
                               stdout=subprocess.PIPE, text=True)
    stack.callback(stop, service)
    address = service.stdout.readline().split()[-1]
    origin = f"http://{address}"
    token = root / "hq" / "token"
    authorization = {"Authorization": "Bearer " + token.read_text().strip()}

    def read(route, authorized=True):
        with urlopen(Request(origin + route, headers=authorization if authorized else {}), timeout=25) as reply:
            return reply.read(), reply.headers

    def reject(route, status, authorized=True):
        try:
            read(route, authorized)
        except HTTPError as error:
            assert error.code == status, error.read()
        else:
            raise AssertionError(f"Expected HTTP {status} from {route}")

    raw, headers = read("/v1/review/diff?sample%2Fcontext%237")
    patch = raw.decode()
    assert "+first change" in patch and "+second change" in patch
    assert "untouched.txt" not in patch and "edited independently" not in patch
    ticket = headers[TICKET]
    assert ticket and re.fullmatch(r"[0-9a-f]{32}", ticket)
    assert (project / ".git/index").read_bytes() == index, "Review wrote the index."
    assert git(project, "status", "--porcelain=v1") == local_status, "Review edited the working tree."
    assert git(project, "show-ref").replace(f"{head} refs/collie/review/{REPO}/7/head\n", "") == public_refs
    assert not (project / ".git/FETCH_HEAD").exists()

    def route(path=FILE, side="new", start=64, end=126, take="all", source=ticket):
        arguments = dict(ticket=source, path=path, side=side, start=start, take=take)
        if end is not None:
            arguments["end"] = end
        return "/v1/review/diff-context?" + urlencode(arguments)

    def context(**args):
        return json.loads(read(route(**args))[0])

    assert context() == {"start": 64, "total": 200, "lines": lines[63:126]}
    assert context(take="first")["lines"] == lines[63:83]
    assert context(take="last") == {"start": 107, "total": 200, "lines": lines[106:126]}
    assert context(start=1, end=56, side="old", take="last")["lines"] == lines[36:56]
    assert context(start=197, end=None)["lines"] == lines[196:]
    assert context(start=201, end=None) == {"start": 201, "total": 200, "lines": []}
    large = context(path="second.txt", start=94, end=None)
    assert large["start"] == 94 and large["total"] == 8500 and len(large["lines"]) == 8192
    assert context(path="second.txt", start=8286, end=None)["lines"] == long_file[8285:]
    reject(route(path="untouched.txt"), 409)
    reject(route(path="../writer/src/café notes.txt"), 409)
    reject(route(start=100, end=65), 409)
    reject(route(source="a" * 32), 409)
    reject(route(), 404, authorized=False)
    fallback, headers = read("/v1/review/diff?sample%2Fcontext%238")
    assert fallback == b"GitHub fallback fixture\n" and TICKET not in headers
    print("PASS exact PR commits, private fetch, bounded context and authenticated GitHub fallback")

    created = json.loads(subprocess.check_output(
        [real_rex, "--server", str(socket), "api", "call", "session.create", "-"], env=env, text=True,
        input=json.dumps({"label": "Local context", "initial_windows": [{"layout": {"block": {
            "flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "cwd": str(project), "command": ANCHOR,
            },
        }}}]}),
    ))
    target = {"session": created["session_id"], "block": created["initial_windows"][0]["block_ids"][0]}
    # The pane's folder is known once its program holds the terminal, which takes a moment
    # for the interactive shell the pane runs on macOS.
    deadline = time.monotonic() + 10
    while True:
        process = json.loads(subprocess.check_output(
            [real_rex, "--server", str(socket), "api", "call", "com.superlogical.terminal.process", "-"],
            env=env, text=True,
            input=json.dumps({"session_id": target["session"], "block_id": target["block"], "args": {}}),
        ))
        if (process.get("foreground") or {}).get("cwd"):
            break
        assert time.monotonic() < deadline, f"The pane never reported its folder: {process}"
        time.sleep(.05)

    def local_patch(scope, **locators):
        return read("/v1/worktree/diff?" + urlencode(dict(
            target, root=str(project), scope=scope, **locators,
        ), doseq=True))

    staged = lines[:]
    staged[29] = "exact staged baseline"
    (project / FILE).write_text("\n".join(staged) + "\n")
    git(project, "add", "--", FILE)
    working = staged[:40] + ["first inserted line", "second inserted line"] + staged[40:]
    working[131] = "last change in the working tree"
    (project / FILE).write_text("\n".join(working) + "\n")
    index_before = (project / ".git/index").read_bytes()
    staged_patch, staged_headers = local_patch("staged")
    unstaged_patch, working_headers = local_patch("unstaged")
    assert OLD_TICKET in staged_headers and OLD_TICKET in working_headers, "Tracked patches need an old-source ticket"
    assert TICKET not in staged_headers and TICKET not in working_headers, "Older clients must keep their existing behavior"
    assert staged_patch.startswith(b"diff --git ") and b"\x00" not in staged_patch
    assert unstaged_patch.startswith(b"diff --git ") and b"\x00" not in unstaged_patch
    assert b"+exact staged baseline" in staged_patch and b"+last change in the working tree" in unstaged_patch
    assert staged_headers[VERSION] != working_headers[VERSION]
    assert local_patch("unstaged")[1][VERSION] == working_headers[VERSION]
    assert (project / ".git/index").read_bytes() == index_before, "Reading context rewrote the index"
    assert (project / FILE).read_text() == "\n".join(working) + "\n", "Reading context edited the worktree"
    for scope, expected in (("staged-file", staged_headers), ("unstaged-file", working_headers),
                            ("staged-files", staged_headers), ("unstaged-files", working_headers)):
        paths = [FILE, "untouched.txt"] if scope.endswith("-files") else [FILE]
        assert local_patch(scope, path=paths)[1][VERSION] == expected[VERSION], scope
    reject(route(source=working_headers[OLD_TICKET], side="new"), 409)
    reject(route(source=working_headers[OLD_TICKET], path="untouched.txt", side="old"), 409)
    git(project, "add", "--", FILE)
    assert context(source=staged_headers[OLD_TICKET], side="old", start=30, end=30)["lines"] == [lines[29]]
    assert context(source=working_headers[OLD_TICKET], side="old", start=30, end=30)["lines"] == ["exact staged baseline"]
    (project / FILE).write_text("\n".join(working + ["another working-tree change"]) + "\n")
    assert local_patch("unstaged")[1][VERSION] != working_headers[VERSION]
    renamed = "src/moved café notes.txt"
    git(project, "mv", "--", FILE, renamed)
    renamed_patch, renamed_headers = local_patch("staged-file", path=renamed, original=FILE)
    assert b"rename from " in renamed_patch and b"rename to " in renamed_patch
    renamed_ticket = renamed_headers[OLD_TICKET]
    assert context(source=renamed_ticket, path=renamed, side="old", start=30, end=30)["lines"] == [lines[29]]
    reject(route(source=renamed_ticket, path=FILE, side="old"), 409)
    git(project, "mv", "--", renamed, FILE)
    print("PASS staged and working-tree gaps pin the original old blobs across index changes")

    if binary:
        env.update(COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token),
                   COLLIE_DIFF_CONTEXT_PROOF=f"{REPO}#7")
        subprocess.run([binary, "--profile", "pr-context-fixture", "--proof", screenshots],
                       env=env, timeout=40, check=True)
        (project / FILE).write_text("\n".join(staged) + "\n")
        git(project, "add", "--", FILE)
        (project / FILE).write_text("\n".join(working) + "\n")
        env.pop("COLLIE_DIFF_CONTEXT_PROOF")
        env["COLLIE_DIFF_WORKTREE_CONTEXT_PROOF"] = json.dumps(dict(root=str(project), file=FILE, target=target))
        subprocess.run([binary, "--profile", "worktree-context-fixture", "--proof", screenshots],
                       env=env, timeout=25, check=True)


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else None
    screenshots = str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else "artifacts/review-context"
    with TemporaryDirectory(prefix="collie-gap-") as directory, ExitStack() as resources:
        # Resolved, as HQ reports checkouts: macOS keeps temporary folders behind a link.
        verify(Path(directory).resolve(), resources, binary, screenshots)
