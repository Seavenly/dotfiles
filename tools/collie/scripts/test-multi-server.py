#!/usr/bin/env python3
"""Check the production server manager and launcher across six cold starts."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def serve_hq(marker, created, token):
    """Reuse every HQ ID on both hosts to expose unscoped routing."""
    address = dict(session=created["session_id"], block=created["initial_windows"][0]["block_ids"][0])
    agent = dict(id="1"*32, provider="codex", title="Same task", starting=False, **address)
    archived = dict(agent, id="2"*32, title="Completed", session="old", block="old", archived_at=123)
    note = dict(id="3"*32, title="Same task", body="Ready", target=address,
                agent=agent["id"], source="agent", level="info")
    brief = dict(id="4"*32, title="Engineering brief", body="New edition",
                 source="engineering", level="info")
    dismissed = threading.Event()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def respond(self, data):
            if self.headers.get("Authorization") != f"Bearer {token}":
                self.send_error(401)
                return
            payload = json.dumps(data).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def do_GET(self):
            if self.path == "/v1/usage":
                used = 17 if marker == "FIRST" else 62
                self.respond(dict(accounts=[dict(provider="codex", label="",
                                                windows=[dict(label="7d", used=used)])]))
            elif self.path.startswith("/v1/attention"):
                self.respond(dict(questions=[], waits=[], reports=[], agents=[agent, archived],
                                  notifications=[brief] if dismissed.is_set() else [note, brief]))
            else:
                self.send_error(404)

        def do_POST(self):
            if self.path == "/v1/notifications/" + "3"*32 + "/dismiss":
                dismissed.set()
                self.respond({})
            else:
                self.send_error(404)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, dismissed


def run(binary, output):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="collie-hosts-") as scratch:
        root = Path(scratch)
        config = root / "init.lua"
        config.touch()
        sockets = [root / f"{marker}.sock" for marker in ("FIRST", "SECOND")]
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("COLLIE_", "RUNE_REX_", "RUNE_HQ_", "REX_"))}
        env.update(HOME=scratch, XDG_CONFIG_HOME=str(root / "config"),
                   XDG_STATE_HOME=str(root / "state"), COLLIE_SOCKET=str(sockets[0]),
                   COLLIE_SECOND_SOCKET=str(sockets[1]))
        processes = []
        hosts = []
        try:
            for socket in sockets:
                marker = socket.stem
                server = subprocess.Popen(
                    ["rex", "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                     str(root / marker), "--config", str(config), "--restore=false"],
                    env=env, cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                )
                processes.append(server)
                deadline = time.monotonic() + 5
                while not socket.is_socket():
                    if server.poll() is not None or time.monotonic() > deadline:
                        raise RuntimeError(f"Failed to start {marker}")
                    time.sleep(.03)
                block = {"flavor": "com.superlogical.terminal.shell", "options": {
                    "shell": "none", "cwd": scratch,
                    "command": ["/bin/sh", "-c", f"echo {marker}; exec /bin/cat"],
                }}
                created = subprocess.check_output(
                    ["rex", "--server", str(socket), "api", "call", "session.create", "-"],
                    input=json.dumps({"label": "Shared name", "initial_windows": [
                        {"layout": {"block": block}}]}), text=True, env=env,
                    timeout=10,
                )
                token = os.urandom(32).hex()
                token_file = root / f"{marker}.token"
                token_file.write_text(token)
                host, dismissed = serve_hq(marker, json.loads(created), token)
                hosts.append((host, dismissed))
                prefix = "COLLIE_" if len(hosts) == 1 else "COLLIE_SECOND_"
                env[prefix + "HQ_URL"] = f"http://127.0.0.1:{host.server_port}"
                env[prefix + "HQ_TOKEN_FILE"] = str(token_file)
            for phase in ("retry-home", "add", "retry-hq", "restore", "disconnected", "secondary"):
                if phase in ("retry-home", "retry-hq"):
                    # Leave Rex intact and restore only the affected local
                    # token file between the first and second retry.
                    key = "COLLIE_HQ_TOKEN_FILE" if phase == "retry-home" else "COLLIE_SECOND_HQ_TOKEN_FILE"
                    held = Path(env[key])
                    held.rename(held.with_suffix(".held"))
                subprocess.run([binary, "--proof", output], check=True, timeout=45,
                               env=dict(env, COLLIE_MULTI_SERVER_PROOF=phase))
                if phase == "add":
                    assert hosts[1][1].is_set() and not hosts[0][1].is_set()
                    registry = next((root / "config").rglob("servers.json"))
                    assert registry.stat().st_mode & 0o077 == 0
                    assert token not in registry.read_text()
        finally:
            for host, _ in hosts:
                host.shutdown()
                host.server_close()
            for server in processes:
                server.terminate()
                try:
                    server.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
