"""Optional encrypted Android push. No Firebase imports or polling on unconfigured hosts."""
import base64
import json
import logging
import os
import re
import secrets
import sqlite3
import threading
import time
from contextlib import closing

import hq_notifications

LEASE = 30 * 86400
TTL = 600

delivery = logging.getLogger("collie.push")


def enable_previews(db):
    db.execute("""CREATE TABLE IF NOT EXISTS push_previews(
        agent TEXT PRIMARY KEY, revision INTEGER, prompt TEXT, reply TEXT, updated INTEGER)""")


def excerpt(text, limit):
    text = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", text)
    text = " ".join(text.replace("**", "").replace("`", "").split())
    return text if len(text) <= limit else text[:limit-1].rstrip() + "…"


def events(db):
    """Keep the old title available to phones without rich notification support."""
    result = {}
    for row in db.execute("""
        SELECT s.id, s.title, s.provider, s.cwd, a.revision, a.changed_at, p.prompt, p.reply
        FROM agent_sessions s JOIN agent_activity a ON a.agent=s.id
        LEFT JOIN push_previews p ON p.agent=s.id AND p.revision=a.revision
        WHERE s.archived_at IS NULL AND NOT s.background_viewer AND a.phase='done'
    """):
        identifier = f"done-{row['id']}-{row['revision']}"
        title = f"{row['provider'].capitalize()} finished · {row['title']}"
        content = {"title": excerpt(title, 100)}
        if row["reply"]:
            content.update(reply=excerpt(row["reply"], 260), prompt=excerpt(row["prompt"], 120),
                           space=excerpt(os.path.basename(row["cwd"].rstrip("/")), 48))
        result[identifier] = (row["changed_at"] or 0, content)
    for event in hq_notifications.alerts(db):
        if event["dismissed"] is not None:
            continue
        if ((event["source"] == "agent" and event["question"])
                or (event["source"] == "wait" and event["target"])):
            result[event["id"]] = (event["at"], event["title"])
    return result


def message(device, identifier, title, now):
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM

    nonce = secrets.token_bytes(12)
    fields = title.copy() if isinstance(title, dict) else {"title": title[:120]}
    # Reserve room for the nonce, tag, base64 expansion and FCM routing fields.
    for field in ("prompt", "reply"):
        if len(json.dumps(fields, ensure_ascii=False).encode()) > 2500:
            fields.pop(field, None)
    payload = json.dumps({"id": identifier, **fields, "at": now},
                         ensure_ascii=False, separators=(",", ":")).encode()
    binding = device["binding"]
    sealed = AESGCM(device["secret"]).encrypt(nonce, payload, binding.encode())
    return {"message": {
        "token": device["token"],
        "android": {"priority": "HIGH", "ttl": f"{TTL}s"},
        "data": {"binding": binding, "sealed": base64.b64encode(nonce + sealed).decode()},
    }}


def sender(filename):
    from google.oauth2.service_account import Credentials
    from google.auth.transport.requests import AuthorizedSession

    credentials = Credentials.from_service_account_file(
        filename, scopes=["https://www.googleapis.com/auth/firebase.messaging"])
    url = f"https://fcm.googleapis.com/v1/projects/{credentials.project_id}/messages:send"
    session = AuthorizedSession(credentials)
    lock = threading.Lock()

    def send(payload):
        with lock:
            response = session.post(url, json=payload, timeout=8, allow_redirects=False)
        if response.status_code == 404 and any(
            item.get("errorCode") == "UNREGISTERED"
            for item in response.json().get("error", {}).get("details", [])
        ):
            return False
        if response.status_code != 200:
            raise RuntimeError("FCM rejected delivery")
        return True
    return send, credentials.project_id


class Push:
    def __init__(self, root, send, project):
        self.project = project
        self.send = send
        self.root = root
        self.path = root / "push.sqlite3"
        self.path.touch(mode=0o600, exist_ok=True)
        self.path.chmod(0o600)
        with closing(sqlite3.connect(self.path)) as db:
            db.execute("""CREATE TABLE IF NOT EXISTS devices(
                binding TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE, secret BLOB NOT NULL,
                registered INTEGER NOT NULL, expires INTEGER NOT NULL)""")

    def register(self, data):
        binding = data.get("binding")
        if not isinstance(binding, str) or not re.fullmatch("[0-9a-f]{32}", binding):
            raise ValueError("Invalid binding")
        now = int(time.time())
        if data.get("remove") is True:
            with closing(sqlite3.connect(self.path)) as db, db:
                db.execute("DELETE FROM devices WHERE binding=?", (binding,))
            return
        if not self.project or data.get("project") != self.project:
            raise ValueError("Firebase project mismatch")
        token, secret = data.get("token"), data.get("secret")
        if not isinstance(token, str) or not re.fullmatch(r"[A-Za-z0-9_:.-]{20,4096}", token):
            raise ValueError("Invalid push registration")
        if not isinstance(secret, str) or len(secret) != 44:
            raise ValueError("Invalid key")
        key = base64.b64decode(secret, validate=True)
        if len(key) != 32:
            raise ValueError("Invalid key")
        # Validate the sender, permissions and payload before retiring live alerts.
        # Never hold an HQ database transaction across this request.
        test = message(dict(binding=binding, secret=key, token=token), "0"*32, "", now)
        try:
            accepted = self.send(dict(test, validate_only=True))
        except Exception:
            raise ValueError("Could not verify push delivery") from None
        if not accepted:
            raise ValueError("Invalid push token")
        with closing(sqlite3.connect(self.path)) as db, db:
            db.execute("DELETE FROM devices WHERE expires<=?", (now,))
            db.execute("DELETE FROM devices WHERE token=? AND binding<>?", (token, binding))
            db.execute("""INSERT INTO devices VALUES(?,?,?,?,?)
                ON CONFLICT(binding) DO UPDATE SET token=excluded.token, secret=excluded.secret,
                expires=excluded.expires""", (binding, token, key, now, now + LEASE))

    def devices(self, now):
        with closing(sqlite3.connect(self.path)) as db:
            db.row_factory = sqlite3.Row
            return db.execute("SELECT * FROM devices WHERE expires>?", (now,)).fetchall()

    def run(self):
        # Baseline existing history on startup. Observe local DB changes without
        # a network poll, a write transaction, or blocking HQ's HTTP threads.
        with closing(sqlite3.connect(self.root / "attention.sqlite3")) as db:
            db.row_factory = sqlite3.Row
            enable_previews(db)
            previous, version, pending = None, None, {}
            prune_at = 0
            while True:
                try:
                    now = int(time.time())
                    if now >= prune_at:
                        with db:
                            db.execute("DELETE FROM push_previews WHERE updated<?", (now - 86400,))
                        prune_at = now + 3600
                    current = db.execute("PRAGMA data_version").fetchone()[0]
                    if current != version:
                        latest = events(db)
                        if previous is not None:
                            for key in latest.keys() - previous.keys():
                                at, title = latest[key]
                                if at >= now - TTL:
                                    eligible = [d for d in self.devices(now) if d["registered"] <= at]
                                    if not eligible:
                                        delivery.info("Push skipped: no eligible registration")
                                    for device in eligible:
                                        pending[(device["binding"], key)] = (now, 0, at, title)
                        previous, version = latest, current
                    if pending:
                        self.flush(previous, pending, now)
                except (sqlite3.Error, OSError, ValueError, KeyError, TypeError):
                    logging.warning("Push storage unavailable, retrying")
                time.sleep(1)

    def flush(self, latest, pending, now):
        devices = {d["binding"]: d for d in self.devices(now)}
        for pair, (due, attempts, at, title) in list(pending.items()):
            binding, key = pair
            if key not in latest or binding not in devices or now - at >= TTL:
                del pending[pair]
            elif due <= now:
                try:
                    if not self.send(message(devices[binding], key, title, at)):
                        with closing(sqlite3.connect(self.path)) as db, db:
                            db.execute("DELETE FROM devices WHERE binding=? AND token=?",
                                       (binding, devices[binding]["token"]))
                        devices.pop(binding)
                        delivery.info("FCM retired an unregistered device")
                    else:
                        kind = "completion" if key.startswith("done-") else "activity"
                        delivery.info("FCM accepted %s on attempt %d", kind, attempts + 1)
                    del pending[pair]
                except Exception:
                    # Credentials, registration tokens and message contents must not reach logs.
                    logging.warning("Push delivery failed, will retry")
                    pending[pair] = (now + min(60, 5 * 2**min(4, attempts)), attempts + 1, at, title)


def start(root):
    filename = os.environ.get("COLLIE_FCM_CREDENTIALS")
    if not filename:
        return None
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    push = Push(root, *sender(filename))
    # Scope informational logs to delivery outcomes only. Never log payloads or tokens.
    if not delivery.hasHandlers():
        delivery.addHandler(logging.StreamHandler())
    delivery.setLevel(logging.INFO)
    threading.Thread(target=push.run, daemon=True, name="collie-push").start()
    return push
