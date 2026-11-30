"""Shared app-server and loopback Responses helpers for installed Codex proofs."""

import json
from queue import Queue
from threading import Thread


class AppServer:
    def __init__(self, process):
        self.process = process
        self.incoming = Queue()
        self.sequence = 0
        self.seen = []
        Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            for line in self.process.stdout:
                self.incoming.put(json.loads(line))
        finally:
            self.incoming.put(None)

    def send(self, message):
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def next_message(self):
        item = self.incoming.get(timeout=20)
        if item is None:
            raise RuntimeError("The disposable Codex app server stopped")
        return item

    def call(self, method, params):
        self.sequence += 1
        address = self.sequence
        self.send({"id": address, "method": method, "params": params})
        while True:
            item = self.next_message()
            if item.get("id") == address and "method" not in item:
                if "error" in item:
                    raise RuntimeError(item["error"])
                return item["result"]
            self.seen.append(item)

    def initialize(self):
        self.call("initialize", {
            "clientInfo": {"name": "collie-integration-test", "version": "0.0.1"},
            "capabilities": {"experimentalApi": True},
        })
        self.send({"method": "initialized"})

    def hooks(self, cwd):
        listing = self.call("hooks/list", {"cwds": [str(cwd)]})
        return listing["data"][0]["hooks"]

    def trust(self, hooks):
        permitted = {hook["key"]: {"trusted_hash": hook["currentHash"]} for hook in hooks}
        self.call("config/batchWrite", {
            "edits": [{"keyPath": "hooks.state", "value": permitted, "mergeStrategy": "upsert"}],
            "reloadUserConfig": True,
        })
        return permitted


def respond(handler, response_id, item):
    events = [
        ("response.created", {"response": {"id": response_id}}),
        ("response.output_item.done", {"item": item}),
        ("response.completed", {"response": {"id": response_id}}),
    ]
    body = "".join(
        f"event: {event}\ndata: {json.dumps(dict(payload, type=event))}\n\n"
        for event, payload in events
    ).encode()
    handler.send_response(200)
    handler.send_header("Content-Type", "text/event-stream")
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)
