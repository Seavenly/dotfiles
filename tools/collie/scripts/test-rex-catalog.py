#!/usr/bin/env python3
"""Measure the first Command catalog across a delayed Rex transport."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


def prove(binary, delay, limit, typing=False, typing_limit=None):
    rex = shutil.which("rex")
    assert rex, "Rex is required for this proof"
    with tempfile.TemporaryDirectory(prefix="collie-catalog-proof-") as directory:
        root = Path(directory)
        socket = root / "rex.sock"
        config = root / "init.lua"
        config.touch()
        server = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                                   str(root / "state"), "--config", str(config), "--restore=false"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            until = time.monotonic() + 6
            while not socket.is_socket():
                assert server.poll() is None and time.monotonic() < until, "Rex did not start"
                time.sleep(.03)
            shell = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "command": ["/bin/cat"], "cwd": str(root),
            }}}
            for index in range(48):
                layout = {"split": {"direction": "horizontal", "before": shell, "after": shell}} if index < 8 else shell
                payload = {"label": f"Catalog fixture {index}", "initial_windows": [{"layout": layout}]}
                subprocess.run([rex, "--server", str(socket), "api", "call", "session.create", "-"],
                               input=json.dumps(payload), text=True, check=True, stdout=subprocess.DEVNULL)
            if typing:
                keys = [str(binary), str(socket), str(delay)]
                if typing_limit is not None:
                    keys.append(str(typing_limit))
                subprocess.run(keys, check=True, timeout=60)
            command = [str(binary), "--catalog", str(socket), "48", str(delay)]
            if limit is not None:
                command.append(str(limit))
            subprocess.run(command, check=True, timeout=20)
        finally:
            if server.poll() is None:
                server.terminate()
                server.wait(timeout=6)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--delay", type=int, default=8)
    parser.add_argument("--limit", type=int)
    parser.add_argument("--typing", action="store_true",
                        help="also measure ordered typing and recovery on the disposable server")
    parser.add_argument("--typing-limit", type=int, help="maximum p95 in ms including simulated latency (default 120)")
    options = parser.parse_args()
    if options.typing_limit is not None and (not options.typing or options.typing_limit <= 0):
        parser.error("--typing-limit needs --typing and a positive duration")
    prove(options.binary.resolve(), options.delay, options.limit, options.typing, options.typing_limit)
