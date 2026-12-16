#!/usr/bin/env python3
"""Run the fast HQ fixtures with an isolated home and no external server or provider."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


FIXTURES = (
    "hq-schema",
    "hq-time",
    "hq-attention",
    "notifications",
    "session-ref",
    "dismissals",
    "task-links",
    "turn-briefs",
    "brief",
    "engineering",
    "review-pagination",
    "titles",
    "journal-summary",
)


def check():
    if not __debug__:
        print("Run with Python assertions enabled", file=sys.stderr)
        return 1
    scripts = Path(__file__).resolve().parent
    started = time.monotonic()
    failed = []
    with tempfile.TemporaryDirectory(prefix="collie-offline-") as directory:
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("COLLIE_", "RUNE_REX_", "RUNE_HQ_", "REX_"))}
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        env["PYTHONUNBUFFERED"] = "1"
        for name in FIXTURES:
            home = Path(directory) / name
            home.mkdir()
            fixture_env = dict(
                env, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                XDG_DATA_HOME=str(home / "data"), XDG_STATE_HOME=str(home / "state"),
                CODEX_HOME=str(home / "codex"), CLAUDE_CONFIG_DIR=str(home / "claude"),
            )
            print(f"Checking {name}", flush=True)
            result = subprocess.run([sys.executable, scripts / f"test-{name}.py"],
                                    env=fixture_env, cwd=scripts.parent)
            if result.returncode:
                failed.append(name)
    elapsed = time.monotonic() - started
    if failed:
        print(f"Failed in {elapsed:.2f}s: {', '.join(failed)}", file=sys.stderr)
        return 1
    print(f"Passed {len(FIXTURES)} offline Collie fixtures in {elapsed:.2f}s.")
    return 0


if __name__ == "__main__":
    sys.exit(check())
