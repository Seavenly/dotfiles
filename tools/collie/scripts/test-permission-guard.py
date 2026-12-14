#!/usr/bin/env python3
"""Run the generated PostToolUse fast path in the shells used by Codex."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from hq_activity import permission_hook_guard


with tempfile.TemporaryDirectory(prefix="permission guard ") as tmp:
    root = Path(tmp)
    markers = root / "codex-permissions"
    command = permission_hook_guard("echo handled", root, markers.name)
    for shell in ("sh", "bash", "zsh"):
        if not shutil.which(shell):
            continue

        def check(expected="", session=""):
            env = dict(os.environ, COLLIE_HQ_STATE=tmp, REX_SESSION=session, REX_BLOCK="block:one")
            result = subprocess.run([shell, "-c", command], env=env, text=True,
                                    capture_output=True, check=False)
            assert (result.returncode, result.stdout, result.stderr) == (0, expected, ""), (shell, result)

        check()
        markers.mkdir()
        (markers / "session:a_block:other").touch()
        check()
        (markers / "session:a_block:one").touch()
        check("handled\n")
        check("handled\n", "session:a")
        check("", "session:b")
        shutil.rmtree(markers)
        print(f"PASS {shell} permission guard")
