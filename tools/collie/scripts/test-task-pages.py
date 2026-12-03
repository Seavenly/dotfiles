#!/usr/bin/env python3
"""Check that the HTML pages an agent writes, or names in its reply, are kept with its session
in HQ and listed while their files exist. Each event runs through the exact hook command HQ
gives Claude Code and Codex, as their harnesses run it, against a throwaway HQ state."""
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
import hq_task_pages  # noqa: E402

SESSION_HOOK = [sys.executable, str(SCRIPTS / "hq-host.py")]


def commands(provider, event, tool):
    """The commands HQ registers for `event` on a call to `tool`, in the harness's order."""
    if provider == "claude":
        groups = host["claude_settings"]()["hooks"][event]
        return [hook["command"] for group in groups
                if group.get("matcher") is None or re.fullmatch(group["matcher"], tool or "")
                for hook in group["hooks"]]
    return [hook["command"] for group in host["codex_hooks"]()[event]
            if re.fullmatch(group.get("matcher", ".*"), tool or "") for hook in group["hooks"]]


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

    def send(self, event, tool=None, **fields):
        payload = dict(hook_event_name=event, session_id=self.conversation, cwd=str(self.cwd), **fields)
        if tool:
            payload.update(tool_name=tool, tool_use_id=str(uuid4()))
        if self.provider == "codex":
            payload.setdefault("turn_id", "turn-1")
        for hook in commands(self.provider, event, tool):
            subprocess.run([self.shell, "-c", hook], env=self.env, cwd=self.cwd, check=True,
                           stdout=subprocess.DEVNULL, input=json.dumps(payload), text=True, timeout=10)

    def pages(self):
        with sqlite3.connect(self.cwd / "attention.sqlite3") as db:
            db.row_factory = sqlite3.Row
            agent = db.execute("SELECT id FROM agent_sessions WHERE provider = ? AND agent_id = ?",
                               (self.provider, self.conversation)).fetchone()["id"]
            return [page["path"] for page in hq_task_pages.listed(db) if page["agent"] == agent]


def detection(root):
    overview = root / "Documents" / "overviews" / "pr overview.html"
    overview.parent.mkdir(parents=True)
    overview.write_text("<title>Overview</title>")
    plain = root / "plain.html"
    plain.write_text("<p>plain</p>")
    (root / "notes.md").write_text("# notes")
    reply = (f"I wrote the overview: file://{str(overview).replace(' ', '%20')}.\n"
             f"Also `{plain}` and the notes at {root / 'notes.md'}, plus {root / 'missing.html'}.")
    assert hq_task_pages.mentioned(reply) == [str(overview.resolve()), str(plain.resolve())], \
        hq_task_pages.mentioned(reply)
    assert hq_task_pages.mentioned(f"Saved to {plain}.") == [str(plain.resolve())]
    assert hq_task_pages.mentioned("See https://example.test/page.html and src/page.html") == []
    patch = f"*** Begin Patch\n*** Add File: plain.html\n+<p>\n*** Update File: notes.md\n*** End Patch"
    assert hq_task_pages.written(dict(tool_name="apply_patch", tool_input={"command": patch},
                                      cwd=str(root))) == [str(plain.resolve())]
    assert hq_task_pages.written(dict(tool_name="Write", tool_input={"file_path": str(root / "notes.md")})) == []
    print("PASS only existing HTML files an agent writes or names count as its pages")


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        detection(root / "detection")

        claude = Terminal(root / "claude", "claude")
        written = claude.cwd / "design overview.html"
        written.write_text("<title>Design</title>")
        claude.send("PostToolUse", "Write", tool_input={"file_path": str(written), "content": "<title>"},
                    tool_response={"type": "create", "filePath": str(written)})
        claude.send("PostToolUse", "Write", tool_input={"file_path": str(claude.cwd / "notes.md")})
        assert claude.pages() == [str(written.resolve())], claude.pages()
        # Named after the written page and sorting after it by name, so only time orders it first.
        scripted = claude.cwd / "z built page.html"
        scripted.write_text("<p>built</p>")
        claude.send("Stop", last_assistant_message=f"The page is at `{scripted}`.")
        assert claude.pages() == [str(scripted.resolve()), str(written.resolve())], claude.pages()
        print("PASS Claude keeps the pages it writes and the ones its reply names, newest first")

        written.unlink()
        assert claude.pages() == [str(scripted.resolve())], claude.pages()
        print("PASS a page whose file is gone drops out of the list")

        codex = Terminal(root / "codex", "codex", shell="/bin/bash")
        patch = "*** Begin Patch\n*** Add File: review/overview.html\n+<title>Review</title>\n*** End Patch"
        (codex.cwd / "review").mkdir()
        (codex.cwd / "review" / "overview.html").write_text("<title>Review</title>")
        codex.send("PostToolUse", "apply_patch", tool_input={"command": patch}, tool_response="Success")
        assert codex.pages() == [str((codex.cwd / "review" / "overview.html").resolve())], codex.pages()
        print("PASS Codex keeps the pages its patches add")

        # An HQ database from before pages existed gains their table on its next use.
        with sqlite3.connect(codex.cwd / "attention.sqlite3") as db:
            db.execute("DROP TABLE task_pages")
            db.execute("PRAGMA user_version = 8")
        codex.send("PostToolUse", "apply_patch", tool_input={"command": patch}, tool_response="Success")
        assert codex.pages() == [str((codex.cwd / "review" / "overview.html").resolve())], codex.pages()
        print("PASS an older HQ database gains the pages table")


if __name__ == "__main__":
    main()
