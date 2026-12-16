#!/usr/bin/env python3
"""Verify the local HQ usage route and shared Collie usage dialog."""

import json
import os
import shlex
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def prove(root, binary, output):
    reset = int(time.time()) + 4 * 3600
    expired = reset - 5 * 3600
    weekly = reset + 6 * 86400 + 9 * 3600
    codex = root / "codex"
    codex.write_text(f"""#!{sys.executable}
import json
import sys
from pathlib import Path
usage = Path(__file__).with_name("used")
used = int(usage.read_text()) if usage.exists() else 41
if used == 43:
    # The next refresh fails once, with a previous meter still available.
    usage.write_text("-1")
elif used == -1:
    usage.write_text("44")
    sys.exit(1)
assert sys.argv[1:4] == ["app-server", "--listen", "stdio://"]
hello = json.loads(input())
assert hello["method"] == "initialize"
print(json.dumps({{"id": hello["id"], "result": {{}}}}), flush=True)
assert json.loads(input())["method"] == "initialized"
read = json.loads(input())
assert read["method"] == "account/rateLimits/read"
print(json.dumps({{"id": read["id"], "result": {{"rateLimits": {{
    "primary": {{"usedPercent": used, "windowDurationMins": 300, "resetsAt": {reset}}},
    "secondary": {{"usedPercent": 99, "windowDurationMins": 10080, "resetsAt": {expired}}},
}}}}}}), flush=True)
""")
    codex.chmod(0o700)
    config = root / "claude"
    config.mkdir()
    settings_file = config / "settings.json"
    settings_file.write_text(json.dumps({"language": "english"}))
    env = dict(
        os.environ, PATH=f"{root}:{os.environ['PATH']}", XDG_STATE_HOME=str(root / "state"),
        XDG_CONFIG_HOME=str(root / "config"), REX_SERVER=str(root / "unused-rex.sock"),
        CLAUDE_CONFIG_DIR=str(config), COLLIE_HQ_STATE=str(root / "state" / "collie-hq"),
    )
    # HQ prefers mise shims over PATH. Never launch a real provider in this fixture.
    env["MISE_DATA_DIR"] = str(root / "mise")
    script = Path(__file__).with_name("hq-host.py")
    subprocess.run([sys.executable, str(script), "setup-claude-usage"], env=env, check=True)
    settings = json.loads(settings_file.read_text())
    assert settings["language"] == "english"
    subprocess.run(shlex.split(settings["statusLine"]["command"]), check=True, text=True,
                   input=json.dumps({"session_id": "private-id", "rate_limits": {
                       "five_hour": {"used_percentage": 63, "resets_at": reset},
                       "seven_day": {"used_percentage": 99.9, "resets_at": weekly},
                   }}))
    settings["statusLine"]["command"] = "existing-status-line"
    settings_file.write_text(json.dumps(settings))
    existing = subprocess.run([sys.executable, str(script), "setup-claude-usage"], env=env,
                              capture_output=True, text=True)
    assert existing.returncode != 0 and "already has a status line" in existing.stderr
    assert json.loads(settings_file.read_text()) == settings
    with subprocess.Popen(
        [sys.executable, str(script), "serve", "--port", "0"],
        env=env, text=True, stdout=subprocess.PIPE,
    ) as service:
        try:
            address = service.stdout.readline().strip().rsplit(" ", 1)[-1]
            assert address.startswith("127.0.0.1:"), address
            origin = f"http://{address}"
            token_path = root / "state" / "collie-hq" / "token"
            try:
                urlopen(origin + "/v1/usage", timeout=3)
            except HTTPError as error:
                assert error.code in (401, 404), error
            else:
                raise AssertionError("Usage was readable without the HQ token")
            request = Request(origin + "/v1/usage", headers={
                "Authorization": f"Bearer {token_path.read_text().strip()}",
            })
            with urlopen(request, timeout=3) as response:
                data = json.load(response)
            assert data["message"] is None
            assert [(account["provider"], account["windows"][0]["used"]) for account in data["accounts"]] == [
                ("codex", 41), ("claude", 63),
            ]
            assert all(account["windows"][0]["resets_at"] == reset
                       for account in data["accounts"])
            assert all(account["windows"][0]["duration_seconds"] == 18000 for account in data["accounts"])
            assert "private-id" not in json.dumps(data)
            # A damaged status-line entry must not invalidate the whole Usage
            # view or expose unrelated metadata when the cache is read back.
            cache = root / "state" / "collie-hq" / "claude-usage.json"
            good = json.loads(cache.read_text())
            broken = json.loads(cache.read_text())
            broken["windows"][0]["session_id"] = "private-id"
            broken["windows"][:0] = [
                {"label": "5h", "resets_at": reset},
                {"label": "7d", "used": "unknown", "resets_at": weekly},
                {"label": "7d", "used": 88, "resets_at": 2**80},
            ]
            cache.write_text(json.dumps(broken))
            with urlopen(request, timeout=3) as response:
                assert json.load(response) == data, "Malformed Claude meters escaped the usage reader"
            cache.write_text(json.dumps(good))
            # An ordinary reopen uses HQ's cached result. Explicit Refresh must
            # consult the provider even if the user just opened the dialog.
            (root / "used").write_text("42")
            with urlopen(request, timeout=3) as response:
                assert json.load(response)["accounts"][0]["windows"][0]["used"] == 41
            request.add_header("Cache-Control", "no-cache")
            with urlopen(request, timeout=3) as response:
                assert json.load(response)["accounts"][0]["windows"][0]["used"] == 42, "Refresh served stale usage"
            (root / "used").write_text("41")
            with urlopen(request, timeout=3) as response:
                assert json.load(response)["accounts"][0]["windows"][0]["used"] == 41
            (root / "used").write_text("43")
            print("PASS HQ authorizes usage and limits the response to the supported providers and meter fields")
            subprocess.run([str(binary), "--proof", str(output)], env=dict(
                env, COLLIE_DEMO="1", COLLIE_FOLDED_TERMINAL_PROOF="1", COLLIE_USAGE_UI_PROOF="1",
                COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
            ), check=True, timeout=20)
        finally:
            service.terminate()
            service.wait(timeout=5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="collie-usage-") as directory:
        prove(Path(directory), Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
