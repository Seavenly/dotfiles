#!/usr/bin/env python3
"""Verify the local HQ usage route and the folded Collie usage dialog."""

from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def prove(root, binary, output):
    reset = (datetime.now(timezone.utc) + timedelta(hours=4)).isoformat()
    sample = [
        {
            "agent": agent, "accountLabel": "fixture", "accountId": "private-provider-id",
            "hostName": "private-host-name", "capturedAt": datetime.now(timezone.utc).isoformat(),
            "windows": [{"label": "5h", "usedPercentage": used, "resetsAt": reset}],
        }
        for agent, used in (("codex", 41), ("claude", 63), ("another-provider", 99))
    ]
    helper = root / "moshi-hook"
    helper.write_text(f"#!/bin/sh\n[ \"$*\" = usage ] || exit 22\nprintf '%s\\n' '{json.dumps(sample)}'\n")
    helper.chmod(0o700)
    env = dict(
        os.environ, PATH=f"{root}:{os.environ['PATH']}", XDG_STATE_HOME=str(root / "state"),
        XDG_CONFIG_HOME=str(root / "config"), REX_SERVER=str(root / "unused-rex.sock"),
    )
    script = Path(__file__).with_name("hq-host.py")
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
            assert all(account["windows"][0]["resets_at"] == int(datetime.fromisoformat(reset).timestamp())
                       for account in data["accounts"])
            assert "private-provider-id" not in json.dumps(data) and "private-host-name" not in json.dumps(data)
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
