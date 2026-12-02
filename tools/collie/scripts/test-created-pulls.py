#!/usr/bin/env python3
"""Check that a PR an agent opens with `gh pr create`, itself or through a subagent, links to
its session in HQ. Each event runs through the exact hook command HQ gives Claude Code and
Codex, as their harnesses run it, against a throwaway HQ state."""
import json
import os
from pathlib import Path
import re
import runpy
import sqlite3
import subprocess
import sys
import tempfile
from uuid import uuid4

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_created_pulls  # noqa: E402

SESSION_HOOK = [sys.executable, str(SCRIPTS / "hq-host.py")]


def commands(provider, event):
    """The commands HQ registers for `event` on a Bash call, in the harness's order."""
    if provider == "claude":
        groups = host["claude_settings"]()["hooks"][event]
        return [hook["command"] for group in groups if group.get("matcher") in (None, "Bash")
                for hook in group["hooks"]]
    return [hook["command"] for group in host["codex_hooks"]()[event]
            if re.fullmatch(group.get("matcher", ".*"), "Bash") for hook in group["hooks"]]


class Terminal:
    def __init__(self, root, provider, shell="/bin/sh"):
        self.provider, self.shell = provider, shell
        self.conversation = str(uuid4())
        self.env = dict(os.environ, HOME=str(root), XDG_CONFIG_HOME=str(root), XDG_STATE_HOME=str(root),
                        COLLIE_HQ_STATE=str(root), REX_SESSION=f"session:{uuid4()}",
                        REX_BLOCK=f"block:{uuid4()}")
        self.cwd = root
        root.mkdir(parents=True, exist_ok=True)
        subprocess.run(SESSION_HOOK + [f"{provider}-hook"], env=self.env, cwd=root, check=True,
                       stdout=subprocess.DEVNULL, input=json.dumps(dict(
                           hook_event_name="SessionStart", source="startup",
                           session_id=self.conversation, cwd=str(root))), text=True)

    def ran(self, command, event="PostToolUse", env=None, **fields):
        payload = dict(hook_event_name=event, session_id=self.conversation, cwd=str(self.cwd),
                       tool_name="Bash", tool_input={"command": command}, tool_use_id=str(uuid4()),
                       **fields)
        if self.provider == "codex":
            payload.setdefault("turn_id", "turn-1")
        for hook in commands(self.provider, event):
            subprocess.run([self.shell, "-c", hook], env=env or self.env, cwd=self.cwd, check=True,
                           stdout=subprocess.DEVNULL, input=json.dumps(payload), text=True, timeout=10)

    def links(self):
        with sqlite3.connect(self.cwd / "attention.sqlite3") as db:
            return sorted(row[0] for row in db.execute("""
                SELECT l.pr FROM review_links l JOIN agent_sessions a ON a.id = l.agent
                WHERE a.provider = ? AND a.agent_id = ?
            """, (self.provider, self.conversation)))


def bash(stdout, stderr=""):
    return {"stdout": stdout, "stderr": stderr, "interrupted": False, "isImage": False}


def detection():
    def opened(command, **fields):
        return hq_created_pulls.opened(dict(tool_name="Bash", tool_input={"command": command}, **fields))

    url = "https://github.com/sample/alpha/pull/12"
    assert opened("gh pr create --draft --title Fixture", tool_response=bash(url + "\n")) == ["sample/alpha#12"]
    assert opened("cd /work/tree && GH_PROMPT_DISABLED=1 gh pr create -R sample/alpha --fill",
                  tool_response=bash(f"\nCreating pull request for fixture into main in sample/alpha\n\n{url}\n")
                  ) == ["sample/alpha#12"]
    assert opened("gh pr new --fill", tool_response=f"Exit code: 0\nOutput:\n{url}/\n") == ["sample/alpha#12"]
    # A merely mentioned PR, such as the one the body cites, stays unlinked.
    assert opened("gh pr create --body-file body.md",
                  tool_response=bash(f"{url}\n", "Follows https://github.com/sample/alpha/pull/7\n")
                  ) == ["sample/alpha#12"]
    for command in ("gh pr view 12", "gh pr list", "git push origin fixture", "echo gh pr; true"):
        assert opened(command, tool_response=bash(f"{url}\n")) == [], command
    assert hq_created_pulls.opened(dict(tool_name="Read", tool_input={"command": "gh pr create"},
                                        tool_response=bash(url))) == []
    assert opened("gh pr create", tool_response=bash("https://github.com/sample/alpha/pull/0\n")) == []
    print("PASS only gh pr create's own PR URLs count as opened")


def main():
    detection()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)

        claude = Terminal(root / "claude", "claude")
        claude.ran("gh pr view 7", tool_response=bash("https://github.com/sample/alpha/pull/7\n"))
        claude.ran("git status", tool_response=bash("https://github.com/sample/alpha/pull/8\n"))
        assert claude.links() == [], claude.links()
        # A subagent's call carries the parent's session ID and its own agent ID.
        claude.ran("cd .claude/worktrees/fixture && gh pr create --draft --title Fixture",
                   agent_id="a" * 17, agent_type="general-purpose",
                   tool_response=bash("https://github.com/sample/alpha/pull/21\n"))
        assert claude.links() == ["sample/alpha#21"], claude.links()
        claude.ran("gh pr create --fill", event="PostToolUseFailure", is_interrupt=False,
                   error='Exit code 1\na pull request for branch "fixture" into branch "main" already exists:\n'
                         'https://github.com/sample/beta/pull/5')
        claude.ran("gh pr create --fill", tool_response=bash("https://github.com/sample/alpha/pull/21\n"))
        assert claude.links() == ["sample/alpha#21", "sample/beta#5"], claude.links()
        print("PASS Claude links the PRs it and its subagents open, including one the branch already has")

        outside = dict(claude.env)
        outside.pop("REX_BLOCK")
        claude.ran("gh pr create --fill", env=outside, tool_response=bash("https://github.com/sample/alpha/pull/30\n"))
        other = Terminal(root / "claude", "claude")
        other.env["REX_BLOCK"] = claude.env["REX_BLOCK"]
        other.env["REX_SESSION"] = claude.env["REX_SESSION"]
        other.ran("gh pr create --fill", tool_response=bash("https://github.com/sample/alpha/pull/31\n"))
        assert claude.links() == ["sample/alpha#21", "sample/beta#5"] and other.links() == []
        print("PASS a PR opened outside Rex or by a conversation the terminal doesn't own stays unlinked")

        codex = Terminal(root / "codex", "codex", shell="/bin/bash")
        codex.ran("gh pr create --fill", tool_response="Exit code: 0\nWall time: 1.2 seconds\nOutput:\n"
                  "https://github.com/sample/gamma/pull/3\n")
        codex.ran("gh pr create --fill", agent_id=str(uuid4()),
                  tool_response={"output": "https://github.com/sample/gamma/pull/4\n", "exit_code": 0})
        codex.ran("gh pr create --fill", tool_response="Exit code: 1\nOutput:\na pull request for branch "
                  '"fixture" into branch "main" already exists:\nhttps://github.com/sample/gamma/pull/2\n')
        codex.ran("gh pr checks 9", tool_response="https://github.com/sample/gamma/pull/9\n")
        assert codex.links() == ["sample/gamma#2", "sample/gamma#3", "sample/gamma#4"], codex.links()
        print("PASS Codex links the PRs it and its subagents open")


if __name__ == "__main__":
    main()
