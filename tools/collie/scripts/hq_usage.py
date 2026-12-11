"""Read the host's Claude and Codex account quotas on demand."""

from datetime import datetime
import json
import math
import subprocess
import threading
import time


def epoch(value):
    if not isinstance(value, str) or len(value) > 40:
        return None
    try:
        stamp = datetime.fromisoformat(value)
        return int(stamp.timestamp()) if stamp.tzinfo else None
    except (OverflowError, OSError, ValueError):
        return None


def label(value):
    return " ".join(value.split())[:100] if isinstance(value, str) else ""


def normalize(data):
    if not isinstance(data, list):
        raise ValueError("Invalid usage response.")
    accounts = []
    for entry in data:
        if not isinstance(entry, dict) or entry.get("agent") not in ("claude", "codex"):
            continue
        raw_windows = entry.get("windows")
        if not isinstance(raw_windows, list):
            continue
        windows = []
        for window in raw_windows:
            if not isinstance(window, dict):
                continue
            title = label(window.get("label"))
            used = window.get("usedPercentage")
            if not title or type(used) not in (int, float) or not 0 <= used <= 100 or not math.isfinite(used):
                continue
            windows.append({"label": title, "used": used, "resets_at": epoch(window.get("resetsAt"))})
        if windows:
            accounts.append({
                "provider": entry["agent"],
                "label": label(entry.get("accountLabel")),
                "captured_at": epoch(entry.get("capturedAt")),
                "windows": windows[:24],
            })
    return accounts[:24]


class Reader:
    def __init__(self, executable):
        self.executable = executable
        self.lock = threading.Lock()
        self.accounts = []
        self.result = None
        self.refresh_at = 0

    def current(self):
        with self.lock:
            if time.monotonic() < self.refresh_at:
                return self.result
            try:
                helper = self.executable("moshi-hook")
            except (OSError, ValueError):
                status = "Usage needs moshi-hook on the Rex host."
            else:
                try:
                    result = subprocess.run(
                        [helper, "usage"], capture_output=True, check=True, timeout=8,
                    )
                    self.accounts = normalize(json.loads(result.stdout))
                    status = None
                except (OSError, subprocess.SubprocessError, ValueError):
                    status = "Could not refresh account usage on this host."
            self.result = {"accounts": self.accounts, "message": status}
            self.refresh_at = time.monotonic() + (15 if status else 45)
            return self.result
