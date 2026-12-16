"""Offline tests against a disposable HQ database, without any Google credentials."""
import base64
import json
from pathlib import Path
import runpy
import tempfile
import time
import unittest

from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.exceptions import InvalidTag

import hq_activity
import hq_push

open_db = runpy.run_path(str(Path(__file__).with_name("hq-host.py")))["open_db"]


class PushTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.sent = []
        self.push = hq_push.Push(self.root, lambda msg: self.sent.append(msg) or True, "demo")
        self.key = bytes(range(32))
        self.data = dict(binding="a"*32, project="demo", token="test"*10,
                         secret=base64.b64encode(self.key).decode())
        self.push.register(self.data)
        self.assertTrue(self.sent.pop()["validate_only"])
        self.now = int(time.time())

    def test_rejected_sender_keeps_existing_registration(self):
        self.push.send = lambda _: False
        with self.assertRaises(ValueError):
            self.push.register(self.data | dict(token="replacement"*5))
        row, = self.push.devices(self.now)
        self.assertEqual(row["token"], self.data["token"])

    def test_completion(self):
        agent = "b"*32
        with open_db(self.root) as db:
            db.execute("""INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
                VALUES(?,'codex','test','s','b','/','Private title')""", (agent,))
            hq_push.enable_previews(db)
            hq_activity.began(db, "codex", "test", ("s", "b"), prompt="Private question")
            self.assertFalse(hq_push.events(db))
            hq_activity.finished(db, "codex", "test", ("s", "b"), reply="**Useful** answer.")
            events = hq_push.events(db)
            hq_activity.began(db, "codex", "test", ("s", "b"), prompt="Next")
            hq_activity.finished(db, "codex", "test", ("s", "b"))
            self.assertNotIn("reply", next(iter(hq_push.events(db).values()))[1])
        event, = events
        self.assertEqual(event, f"done-{agent}-2")
        at, title = events[event]
        pair = (self.data["binding"], event)
        pending = {pair: (at, 0, at, title)}
        with self.assertLogs("collie.push", level="INFO") as logs:
            self.push.flush(events, pending, at)
        self.assertEqual(logs.output, ["INFO:collie.push:FCM accepted completion on attempt 1"])
        self.assertFalse(pending)
        message = self.sent[0]["message"]
        self.assertNotIn("notification", message)
        for private in ("Private title", "Private question", "Useful"):
            self.assertNotIn(private, json.dumps(message))
        sealed = base64.b64decode(message["data"]["sealed"])
        clear = AESGCM(self.key).decrypt(sealed[:12], sealed[12:], pair[0].encode())
        self.assertEqual(json.loads(clear), dict(id=event, at=at, title="Codex finished · Private title", reply="Useful answer.", prompt="Private question", space=""))
        with self.assertRaises(InvalidTag):
            AESGCM(self.key).decrypt(sealed[:12], sealed[12:], b"wrong-binding")

    def test_validation_rotation_and_expiry(self):
        for bad in (dict(project="other"), dict(token=""), dict(secret="!"*44), dict(binding="")):
            with self.assertRaises(ValueError):
                self.push.register(self.data | bad)
        self.push.register(self.data | dict(token="new"*12))
        row, = self.push.devices(self.now)
        self.assertEqual(row["token"], "new"*12)
        self.assertFalse(self.push.devices(self.now + hq_push.LEASE + 1))
        self.push.register(dict(binding=self.data["binding"], remove=True))
        self.assertFalse(self.push.devices(self.now))

    def test_retry_then_unregister(self):
        pair = (self.data["binding"], "b"*32)
        pending = {pair: (self.now, 0, self.now, "title")}
        self.push.send = lambda _: 1/0
        with self.assertLogs(level="WARNING"):
            self.push.flush({pair[1]}, pending, self.now)
        self.assertEqual(pending[pair][1], 1)
        self.push.send = lambda _: False
        self.push.flush({pair[1]}, pending, self.now + 5)
        self.assertFalse(self.push.devices(self.now))
        self.assertFalse(pending)


if __name__ == "__main__":
    unittest.main()
