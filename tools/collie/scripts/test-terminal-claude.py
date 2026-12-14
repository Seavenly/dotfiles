#!/usr/bin/env python3
"""Check that a `claude` typed in a Rex terminal starts as HQ starts the sessions Collie opens,
through the shell function the dotfiles install, `collie-hq claude`, and a stand-in Claude that
runs the SessionStart hook it was given, as Claude Code does, against a throwaway HQ state.
Subcommands, print runs and terminals outside Rex run as typed. Claude comes from mise's shim
even with a standalone install in ~/.local/bin and first on PATH."""
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import tempfile
from uuid import uuid4

SCRIPTS = Path(__file__).resolve().parent
ALIASES = SCRIPTS.parents[2] / "config/zsh/aliases.zsh"

# Records how it was started, then runs its SessionStart hooks as Claude Code would.
FAKE_CLAUDE = r'''#!/usr/bin/env python3
import json, os, subprocess, sys
args = sys.argv[1:]
with open(os.environ["FAKE_CLAUDE_LOG"], "a") as log:
    log.write(json.dumps({"args": args, "launch": os.environ.get("COLLIE_HQ_LAUNCH"),
                          "program": sys.argv[0],
                          "title": os.environ.get("COLLIE_HQ_TITLE"),
                          "umask": os.umask(0o022)}) + "\n")
if "--settings" in args:
    settings = json.loads(args[args.index("--settings") + 1])
    payload = {"hook_event_name": "SessionStart", "source": "startup",
               "session_id": os.environ["FAKE_CLAUDE_SESSION"], "cwd": os.getcwd()}
    for group in settings.get("hooks", {}).get("SessionStart", []):
        for hook in group["hooks"]:
            subprocess.run(["/bin/sh", "-c", hook["command"]], input=json.dumps(payload), text=True,
                           check=True, stdout=subprocess.DEVNULL)
'''


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        bin_dir, state, work = root / "bin", root / "state", root / "work"
        shims, standalone = root / "data/mise/shims", root / ".local/bin"
        for folder in (bin_dir, state, work, shims, standalone):
            folder.mkdir(parents=True)
        # The same stand-in in every place: the log says which one ran.
        for place in (shims, bin_dir, standalone):
            (place / "claude").write_text(FAKE_CLAUDE)
            (place / "claude").chmod(0o755)
        (bin_dir / "collie-hq").symlink_to(SCRIPTS / "hq-host.py")
        log = root / "claude.log"
        conversation = str(uuid4())
        # This may itself run in an HQ terminal, whose variables a pass-through would keep.
        base = {key: value for key, value in os.environ.items() if not key.startswith("COLLIE_HQ_")}
        base.pop("MISE_DATA_DIR", None)
        env = dict(base, HOME=str(root), XDG_CONFIG_HOME=str(root), XDG_STATE_HOME=str(root),
                   XDG_DATA_HOME=str(root / "data"),
                   COLLIE_HQ_STATE=str(state), PATH=f"{bin_dir}:{os.environ['PATH']}",
                   REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}",
                   COLLIE_HQ_TITLE="Another task", FAKE_CLAUDE_LOG=str(log),
                   FAKE_CLAUDE_SESSION=conversation)

        def typed(*arguments, **changes):
            """Runs `claude ARGUMENTS` as typed at an interactive zsh prompt."""
            run_env = {key: value for key, value in {**env, **changes}.items() if value is not None}
            line = " ".join(["claude", *(json.dumps(argument) for argument in arguments)])
            subprocess.run(["zsh", "-c", f"umask 022; source {json.dumps(str(ALIASES))}; {line}"], env=run_env,
                           cwd=work, check=True, timeout=30)
            return json.loads(log.read_text().splitlines()[-1])

        host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
        os.environ["COLLIE_HQ_STATE"] = str(state)
        stamp = host["launch_stamp"]("claude")

        started = typed("--resume", "picked")
        assert started["args"][0] == "--settings", started["args"]
        assert started["args"][2:] == ["--resume", "picked"], started["args"]
        assert started["launch"] == stamp and started["title"] is None, started
        assert started["umask"] == 0o022, "Claude keeps the terminal's umask, not HQ's"
        assert started["program"] == str(shims / "claude"), f"HQ should run mise's claude: {started}"
        with sqlite3.connect(state / "attention.sqlite3") as db:
            row = db.execute("SELECT title, launch_stamp, archived_at FROM agent_sessions WHERE agent_id = ?",
                             (conversation,)).fetchone()
        assert row is not None, "HQ should track the session typed in the terminal"
        assert row == (f"Claude · {work.name}", stamp, None), row
        print("PASS claude typed in a Rex terminal starts with HQ's hooks and stamp, so Collie tracks it")

        for arguments in (["mcp", "list"], ["-p", "hello"], ["--print=json"], ["--version"],
                          ["--bg"], ["--settings", "{}"]):
            ran = typed(*arguments)
            assert ran["args"] == arguments and ran["launch"] is None, (arguments, ran)
        assert typed("hello", REX_BLOCK=None)["args"] == ["hello"]
        print("PASS subcommands, print and background runs, own settings, and non-Rex terminals run as typed")


if __name__ == "__main__":
    main()
