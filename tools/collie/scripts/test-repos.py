#!/usr/bin/env python3
"""Test bounded host repository discovery and the real Collie workspace picker."""
import json
import os
from contextlib import ExitStack
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=10)


def git(directory):
    directory.mkdir(parents=True)
    subprocess.run(["git", "init", "--quiet", str(directory)], check=True)


def run(root, stack, binary, output):
    repos = root / "projects"
    main = repos / "other" / "another project"
    worktree = repos / "team" / "feature" / "fixture-worktree"
    git(main)
    worktree.mkdir(parents=True)
    (worktree / "src").mkdir()
    (worktree / ".git").write_text("gitdir: /fixture/shared-metadata\n")
    git(repos / "node_modules" / "hidden fixture")
    git(root / "outside" / "private fixture")
    (repos / "escape").symlink_to(root / "outside", target_is_directory=True)

    rex = shutil.which("rex")
    assert rex, "This proof requires Rex"
    config = root / "init.lua"
    config.touch()
    socket = root / "rex.sock"
    # Keep personal shell startup scripts and the first-run Zsh wizard out of this PTY.
    (root / ".zshrc").touch()
    server = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                               str(root / "server"), "--config", str(config), "--restore=false"],
                              env=dict(os.environ, ZDOTDIR=str(root)),
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    stack.callback(stop, server)
    deadline = time.monotonic() + 6
    while not socket.is_socket():
        assert server.poll() is None and time.monotonic() < deadline
        time.sleep(.035)

    def call(method, data=None):
        argv = [rex, "--server", str(socket), "api", "call", method]
        proc = subprocess.run(argv + (["-"] if data is not None else []),
                              input=json.dumps(data) if data is not None else None,
                              check=True, text=True, capture_output=True)
        return json.loads(proc.stdout)

    before = call("session.create", {"label": "Existing terminal", "initial_windows": [{"layout": {
        "block": {"flavor": "com.superlogical.terminal.shell", "options": {"shell": "none", "command": ["/bin/cat"]}},
    }}]})["session_id"]
    state = root / "hq"
    env = dict(os.environ, REX_SERVER=str(socket), COLLIE_SOCKET=str(socket),
               COLLIE_HQ_STATE=str(state), COLLIE_PROJECTS_DIR=str(repos), XDG_CONFIG_HOME=str(root / "config"))
    hq = subprocess.Popen([sys.executable, str(Path(__file__).with_name("hq-host.py")), "serve", "--port", "0"],
                          stdout=subprocess.PIPE, text=True, env=env)
    stack.callback(stop, hq)
    endpoint = hq.stdout.readline().split()[-1]
    token_file = state / "token"
    token = token_file.read_text().strip()

    def inventory(refresh=False, authorized=True):
        query = "?refresh=1" if refresh else ""
        headers = {"Authorization": f"Bearer {token}"} if authorized else {}
        with urlopen(Request(f"http://{endpoint}/v1/repos{query}", headers=headers), timeout=5) as response:
            return json.load(response)

    try:
        inventory(authorized=False)
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("Repository inventory requires the HQ token")

    def settled(refresh=False):
        value = inventory(refresh)
        deadline = time.monotonic() + 6
        while value["scanning"]:
            assert time.monotonic() < deadline, "Repository scan did not finish"
            time.sleep(.025)
            value = inventory()
        assert value["warning"] is None
        return [path for path in value["paths"] if path.startswith(str(root))]

    assert settled() == [str(main), str(worktree)]
    added = repos / "new fixture"
    git(added)
    assert settled() == [str(main), str(worktree)], "Repository cache is missing"
    assert settled(refresh=True) == [str(main), str(worktree), str(added)]
    print("PASS authenticated repository discovery, bounded depth, worktrees, symlink avoidance, and manual rescan")
    if binary:
        if sys.platform == "darwin":
            env["HOME"] = str(root / "app-home")
            settings = Path(env["HOME"]) / "Library" / "Application Support" / "Collie" / "command.json"
        else:
            settings = root / "config" / "collie" / "command.json"
        env.update(COLLIE_HQ_URL=f"http://{endpoint}", COLLIE_HQ_TOKEN_FILE=str(token_file))
        if os.environ.get("COLLIE_TEST_REPOS_SCALE"):
            count = 320
            for index in range(count):
                git(repos / "scale" / f"repo {index:03}")
            last = repos / "scale" / f"repo {count - 1:03}"
            assert len(settled(refresh=True)) == count + 3
            fixture = json.dumps({"first": str(main), "first_match": str(repos / "scale" / "repo 000"),
                                  "last": str(last), "count": count + 3})
            subprocess.run([str(binary), "--proof", str(output)], check=True, timeout=40,
                           env=dict(env, COLLIE_REPOS_SCALE_PROOF=fixture))
            return
        subprocess.run([str(binary), "--proof", str(output)], check=True, timeout=40,
                       env=dict(env, COLLIE_REPO_PROOF=str(worktree)))
        saved = json.loads(settings.read_text())
        assert saved["pinned_repositories"] == [str(worktree)]
        assert saved["recent_repositories"][0] == str(worktree)
        subprocess.run([str(binary), "--proof", str(output / "reopened")], check=True, timeout=30,
                       env=dict(env, COLLIE_REPO_PROOF=f"reopen:{worktree}"))
        assert not json.loads(settings.read_text())["pinned_repositories"]
        gate = root / "both-ready"
        clients = []
        for index, path in enumerate([main, added]):
            proof = root / f"pin-client-{index}"
            proof.mkdir()
            (proof / "repository").write_text(str(path))
            client = subprocess.Popen([str(binary), "--proof", str(proof)],
                                      env=dict(env, COLLIE_REPO_CONCURRENT_PROOF=str(gate)))
            stack.callback(stop, client)
            clients.append((client, proof / "ready"))
        deadline = time.monotonic() + 15
        while not all(ready.exists() for _, ready in clients):
            assert all(client.poll() is None for client, _ in clients), "A pin client exited early"
            assert time.monotonic() < deadline, "The two pin clients did not reach the picker"
            time.sleep(.035)
        gate.touch()
        for client, _ in clients:
            assert client.wait(timeout=15) == 0
        pins = json.loads(settings.read_text())["pinned_repositories"]
        assert set(pins) == {str(main), str(added)}, f"Concurrent clients lost one pin: {pins}"
        print("PASS two Collie processes can update different pins without losing either change")
        listing = call("session.list")["sessions"]
        assert len(listing) == 2 and listing[0]["session_id"] == before
        assert listing[1]["label"] == "fixture-worktree"
        print("PASS application creates only one Rex workspace for the selected folder")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    output = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path("artifacts/repos")
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-repo-proof-")))
        run(root, stack, binary, output)
