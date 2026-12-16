"""Read Codex's account limits and store Claude Code's status-line limits."""

import json
import math
import os
from pathlib import Path
import selectors
import shlex
import subprocess
import sys
import tempfile
import threading
import time

MAX_BYTES = 1024 * 1024
CLAUDE_WINDOWS = {"five_hour": ("5h", 5 * 3600), "seven_day": ("7d", 7 * 86400)}


def positive_seconds(value):
    return value if type(value) is int and 0 < value < 2**63 else None


def window(label, used, reset, duration):
    if type(used) not in (int, float) or not 0 <= used <= 100 or not math.isfinite(used):
        return None
    return {
        "label": label,
        "used": used,
        "resets_at": positive_seconds(reset),
        "duration_seconds": positive_seconds(duration),
    }


def codex_windows(result):
    buckets = result.get("rateLimitsByLimitId")
    if not isinstance(buckets, dict) or not buckets:
        buckets = {"codex": result.get("rateLimits")}
    for key in sorted(buckets, key=lambda ident: (ident != "codex", ident)):
        limits = buckets[key]
        if not isinstance(limits, dict):
            continue
        title = limits.get("limitName")
        bucket = key if not isinstance(title, str) or not title.strip() else " ".join(title.split())
        for kind in ("primary", "secondary"):
            values = limits.get(kind)
            if not isinstance(values, dict):
                continue
            minutes = values.get("windowDurationMins")
            duration = minutes * 60 if type(minutes) is int and minutes > 0 else None
            name = kind.capitalize()
            if duration:
                name = (f"{minutes // 1440}d" if minutes % 1440 == 0
                        else f"{minutes // 60}h" if minutes % 60 == 0 else f"{minutes}m")
            if key != "codex":
                name = f"{bucket[:80]} · {name}"
            meter = window(name, values.get("usedPercent"), values.get("resetsAt"), duration)
            if meter:
                yield meter


def read_codex(program):
    with subprocess.Popen(
        [program, "app-server", "--listen", "stdio://", "-c", "features.daemon_auto_start=false"],
        cwd=Path.home(), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    ) as server, selectors.DefaultSelector() as input_ready:
        deadline = time.monotonic() + 7
        input_ready.register(server.stdout, selectors.EVENT_READ)
        pending = b""

        def send(method, **message):
            server.stdin.write(json.dumps(dict(method=method, **message)).encode() + b"\n")
            server.stdin.flush()

        def receive(request):
            nonlocal pending
            while time.monotonic() < deadline:
                line, separator, rest = pending.partition(b"\n")
                if not separator:
                    if not input_ready.select(max(0, deadline - time.monotonic())):
                        break
                    chunk = os.read(server.stdout.fileno(), 65536)
                    if not chunk or len(pending) + len(chunk) > MAX_BYTES:
                        break
                    pending += chunk
                    continue
                pending = rest
                message = json.loads(line)
                if not isinstance(message, dict) or message.get("id") != request:
                    continue
                result = message.get("result")
                if isinstance(result, dict):
                    return result
                break
            raise ValueError("Codex did not return account limits.")

        try:
            send("initialize", id=1, params={"clientInfo": {"name": "collie", "version": "1.0"}})
            receive(1)
            send("initialized")
            send("account/rateLimits/read", id=2)
            return list(codex_windows(receive(2)))[:24]
        finally:
            if server.poll() is None:
                server.kill()


def replace(path, data):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as pending:
        try:
            json.dump(data, pending, indent=2)
            pending.write("\n")
            pending.flush()
            os.replace(pending.name, path)
        finally:
            Path(pending.name).unlink(missing_ok=True)


def record_claude(root, data):
    rates = data.get("rate_limits") if isinstance(data, dict) else None
    if not isinstance(rates, dict):
        return
    now = int(time.time())
    meters = []
    for key, (name, duration) in CLAUDE_WINDOWS.items():
        quota = rates.get(key)
        if not isinstance(quota, dict):
            continue
        meter = window(name, quota.get("used_percentage"), quota.get("resets_at"), duration)
        if meter and meter["resets_at"] and meter["resets_at"] > now:
            meters.append(meter)
    if meters:
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        replace(root / "claude-usage.json", {"captured_at": now, "windows": meters})


def read_claude(root, now):
    try:
        data = json.loads((root / "claude-usage.json").read_text())
    except (OSError, ValueError):
        return []
    if not isinstance(data, dict) or not isinstance(data.get("windows"), list):
        return []
    # Rebuild the same public projection on read. Older or partially written
    # files can contain invalid meters or fields unrelated to account limits.
    supported = dict(CLAUDE_WINDOWS.values())
    windows = []
    for row in data["windows"]:
        if not isinstance(row, dict):
            continue
        label = row.get("label")
        if not isinstance(label, str) or label not in supported:
            continue
        meter = window(label, row.get("used"), row.get("resets_at"), supported[label])
        if meter and meter["resets_at"] and meter["resets_at"] > now:
            windows.append(meter)
            del supported[label]
    captured = positive_seconds(data.get("captured_at"))
    return [account("claude", windows, captured)] if windows else []


def setup_claude_statusline(root, config):
    command = shlex.join([
        sys.executable, str(Path(__file__).resolve()), "record-claude", str(root.resolve()),
    ])
    path = (config / "settings.json").resolve()
    try:
        settings = json.loads(path.read_text())
    except FileNotFoundError:
        settings = {}
    if not isinstance(settings, dict):
        raise ValueError(f"Claude settings are not a JSON object: {path}")
    statusline = {"type": "command", "command": command}
    if settings.get("statusLine") == statusline:
        return "Claude usage tracking is already enabled."
    if "statusLine" in settings:
        raise ValueError(f"Claude already has a status line. Add this command to your status-line script: {command}")
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    settings["statusLine"] = statusline
    replace(path, settings)
    return "Claude usage tracking is enabled. Open a Claude Code session and run a normal turn to populate it."


def account(provider, windows, captured_at):
    return {"provider": provider, "label": "", "captured_at": captured_at, "windows": windows}


class Reader:
    def __init__(self, root, executable):
        self.root = root
        self.executable = executable
        self.lock = threading.Lock()
        self.codex = []
        self.message = None
        self.refresh_at = 0
        self.last_check = None

    def current(self, *, refresh=False):
        requested = time.monotonic()
        with self.lock:
            # Concurrent refreshes share any check that completed while
            # they waited for the lock. Normal opens reuse the cached result.
            if requested >= self.refresh_at or (refresh and (self.last_check is None or requested > self.last_check)):
                self.refresh_codex()
            return {"accounts": self.codex + read_claude(self.root, int(time.time())), "message": self.message}

    def refresh_codex(self):
        self.message = None
        try:
            program = self.executable("codex")
        except (OSError, ValueError):
            self.codex = []
        else:
            try:
                meters = read_codex(program)
                self.codex = [account("codex", meters, int(time.time()))] if meters else []
            except (OSError, ValueError, subprocess.SubprocessError):
                self.message = "Could not refresh Codex usage from this host."
        self.last_check = time.monotonic()
        self.refresh_at = self.last_check + (15 if self.message else 45)


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] != "record-claude":
        raise SystemExit("Usage: python3 hq_usage.py record-claude STATE_DIRECTORY")
    try:
        record_claude(Path(sys.argv[2]), json.loads(sys.stdin.buffer.read(MAX_BYTES)))
    except (OSError, ValueError):
        pass
