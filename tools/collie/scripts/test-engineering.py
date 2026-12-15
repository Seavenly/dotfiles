#!/usr/bin/env python3
"""Offline HQ and optional real native reader proof. Never invokes a live model."""
from concurrent.futures import ThreadPoolExecutor
from datetime import date
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer
from unittest.mock import patch

import hq_engineering as eng

host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")


def article(n=1):
    return dict(event=f"model-{n}", topic="AI models", title="Smaller models take on code review" if n == 1 else f"New model {n}",
                summary="A local model flags risky changes before a larger model reviews the full patch.",
                detail="This could shorten the feedback loop when several agents finish at once.",
                idea="Compare review time and missed defects on ten patches.",
                author="Example Labs", published=date.today().isoformat(), medium="Read",
                duration="4 min", url=f"https://example.org/releases/{n}")


def edition(*items):
    return dict(theme="A second pair of eyes", intro="New ways to check the work of coding agents.",
                stories=list(items)), {eng.canonical(x["url"]) for x in items}


def verify_provider(root):
    """Exercise the CLI contract with captured-style events and a fake model."""
    def execute(command, *, input, cwd, **options):
        assert "--search" in command and "--ephemeral" in command and "read-only" in command
        assert "--ignore-user-config" in command and "shell_tool" in command
        assert "model" in input and "AI news" in input and "previous-event" in input
        assert "compiler tools" in input and "example.org" in input
        assert command[command.index("--model") + 1] == "fixture"
        schema = json.loads(Path(command[command.index("--output-schema") + 1]).read_text())
        assert schema["properties"]["stories"]["items"]["additionalProperties"] is False
        answer = Path(command[command.index("--output-last-message") + 1])
        answer.write_text(json.dumps(edition(article(), article(2))[0]))
        result = dict(type="item.completed", item=dict(type="web_search",
                      results=[dict(url=article()["url"]), dict(url="file:///invalid")]))
        return subprocess.CompletedProcess(command, 0, json.dumps(result))

    (root / "engineering.json").write_text(json.dumps(
        dict(model="fixture", interests="compiler tools", sources="example.org")))
    with patch.object(eng.hq_legacy, "config_directory", return_value=root), \
            patch.object(subprocess, "run", side_effect=execute):
        output, links = eng.research(["previous-event"], {}, date.today())
        assert len(output["stories"]) == 2 and links == {eng.canonical(article()["url"])}
    print("PASS search evidence, model selection, public context and structured output")


def verify_upgrade(root):
    # A version 10 host already has morning notifications and no publication column.
    with host["open_db"](root) as db:
        db.execute("ALTER TABLE brief_events DROP COLUMN publication")
        db.execute("INSERT INTO brief_events(id,title,body,level,at) VALUES('old','Morning','Ready','info',1)")
        for table in ("engineering_runs", "engineering_editions", "engineering_stories"):
            db.execute("DROP TABLE " + table)
        db.execute("PRAGMA user_version = 10")
    with host["open_db"](root) as db:
        assert host["hq_notifications"].alerts(db)[0]["source"] == "today"
        assert eng.latest(db) is None
        assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    print("PASS version 10 upgrade preserves morning notifications without starting research")


def verify(root):
    connect = lambda: host["open_db"](root)
    calls = []
    release = threading.Event()

    def generate(history, votes, since):
        calls.append((history, votes))
        release.wait(3)
        return edition(article(), dict(article(2), event="MODEL 1"), dict(article(4), title=article()["title"]),
                       dict(article(3), url=article()["url"]+"?utm_source=example"))

    service = eng.Service(connect, generate)
    read = lambda **opts: service.request(dict(action="read", **opts))
    assert read()["stories"] == [] and calls == []
    with ThreadPoolExecutor(max_workers=4) as pool:
        pages = list(pool.map(lambda _: service.request(dict(action="generate", run="")), range(4)))
    assert len({p["run"] for p in pages}) == 1 and all(p["running"] for p in pages)
    release.set()

    def settled():
        for _ in range(200):
            page = read()
            if not page["running"]:
                return page
            time.sleep(.02)
        raise AssertionError("Research did not settle")

    first = settled()
    assert len(first["stories"]) == 1 and len(calls) == 1, first
    assert service.request(dict(action="generate", run="")) == first
    for field in ("saved", "idea_saved", "rating"):
        service.request(dict(action=field, story=1, value=1))
    assert read(view="saved")["stories"] == read(view="ideas")["stories"]
    release.clear()
    pending = service.request(dict(action="generate", run=first["run"]))
    assert pending["stories"] and pending["running"]
    progress = read(run=pending["run"], checking=True)
    assert progress["running"] and progress["stories"] == []
    release.set()
    second = settled()
    assert second["edition"] == first["edition"] and "No new" in second["message"]
    assert calls[1][1]["AI models"] == 1 and calls[1][0][0][0] == "model-1"
    with connect() as db:
        for i in range(2, 10):
            eng.publish(db, *edition(article(i)), int(time.time()))
        db.execute("UPDATE engineering_stories SET saved=1")
        assert db.execute("SELECT count(*) FROM brief_runs").fetchone()[0] == 0
        assert db.execute("SELECT count(*) FROM brief_events").fetchone()[0] == 2
        assert [e["source"] for e in host["hq_notifications"].alerts(db)] == ["engineering"] * 2
        host["hq_brief"].event(db, int(time.time()), "Morning", "Morning edition")
        assert host["hq_notifications"].alerts(db)[0]["source"] == "today"
    assert read(cursor=read()["older"])["newer"] == read()["edition"]
    next_saved = read(view="saved", cursor=read(view="saved")["older"])
    assert len(next_saved["stories"]) == 3 and next_saved["newer"] == 9
    assert read(view="saved", cursor=next_saved["newer"]) == read(view="saved")
    service.generate = lambda *_: (edition(article(10))[0], set())
    with patch.object(eng.logging, "warning") as warning:
        service.request(dict(action="generate", run=second["run"]))
        assert "verify" in settled()["message"] and read()["edition"] == 9
        warning.assert_called_once()
    with connect() as db:
        db.execute("INSERT INTO engineering_runs(id, started) VALUES('interrupted', 0)")
    restarted = eng.Service(connect, generate)
    recovered = restarted.request(dict(action="read"))
    assert "interrupted" in recovered["message"] and not recovered["running"] and len(calls) == 2
    assert recovered["edition"] == 9
    assert eng.canonical("https://youtu.be/0123456789a?t=22") == eng.canonical(
        "https://www.youtube.com/watch?v=0123456789a")
    for url in ("file:///tmp/private", "https://host@other.com/", "http://example.org"):
        try:
            eng.canonical(url)
        except ValueError:
            continue
        raise AssertionError(url)
    print("PASS manual requests, concurrency, history, votes, saved lists, duplicate and source checks")


def renderer(root, binary, directory):
    token = "e" * 64
    (root / "token").write_text(token)
    class Handler(host["Handler"]):
        def do_GET(self):
            self.send_json({"agents": [], "waits": []})

    def research(*args):
        return edition(article(), dict(article(2), topic="Career", title="What good delegation looks like",
                                       author="Engineering Conversations", medium="Listen", duration="28 min",
                                       summary="A staff engineer explains when to delegate a decision and how to set checkpoints without interrupting the work."))

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.root = root
        server.authorization = f"Bearer {token}".encode()
        server.engineering = eng.Service(lambda: host["open_db"](root), research)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        env = {k: v for k, v in os.environ.items() if not k.startswith(("COLLIE_", "RUNE_REX_", "XDG_"))}
        env.update(HOME=str(root), COLLIE_DEMO="1", COLLIE_ENGINEERING_PROOF="1",
                   COLLIE_HQ_URL=f"http://127.0.0.1:{server.server_port}", COLLIE_HQ_TOKEN_FILE=str(root / "token"))
        try:
            subprocess.run([binary, "--proof", directory], env=env, check=True, timeout=60)
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        verify_provider(Path(tmp))
        verify_upgrade(Path(tmp) / "upgrade")
        verify(Path(tmp) / "db")
        if len(sys.argv) == 3:
            renderer(Path(tmp), *sys.argv[1:])
