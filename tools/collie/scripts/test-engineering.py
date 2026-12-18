#!/usr/bin/env python3
"""Offline HQ and optional real native reader proof. Never invokes a live model."""
from concurrent.futures import ThreadPoolExecutor
from datetime import date, timedelta
import gzip
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading
import time
from http.client import HTTPConnection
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


def featured():
    result, links = edition(article(), dict(article(2), topic="Career", title="What good delegation looks like",
        author="Engineering Conversations", medium="Listen", duration="28 min",
        summary="A staff engineer explains when to delegate a decision and how to set checkpoints without interrupting the work."))
    for story in result["stories"]:
        del story["idea"]
    result.update(pick_event="model-1", pick_reason="See which review failures a cheaper model catches.",
                  recommendations=[dict(area="Workflow", action="Compare two review strategies on ten patches.",
                    benefit="Check whether a quick first pass saves time without missing defects.",
                    check="Record time and missed defects for both strategies.", events=["model-1", "model-2"])])
    return result, links


def verify_recommendations(root):
    now = int(time.time())
    for mode in ("full", "none", "missing", "duplicate", "invalid"):
        with host["open_db"](root / mode) as db:
            result, links = featured()
            result["stories"].reverse()
            if mode == "none":
                result["recommendations"] = []
            if mode == "missing":
                links.remove(eng.canonical(article(2)["url"]))
            if mode == "duplicate":
                eng.publish(db, *edition(article(2)), now)
            if mode == "invalid":
                result["recommendations"][0]["events"] = ["model-1", "invented"]
            assert not eng.publish(db, result, links, now)
            stories = eng.page(db, {}, now)["stories"]
            assert stories[0]["pick"] and stories[0]["url"] == article()["url"]
            assert sum(bool(story["idea"]) for story in stories) == int(mode == "full")
            if mode == "full":
                assert stories[0]["related_url"] == article(2)["url"]
                db.execute("UPDATE engineering_stories SET idea_saved=1 WHERE id=1")
                assert eng.page(db, {"view": "ideas"}, now)["stories"] == [dict(stories[0], idea_saved=True)]
    service = eng.Service(lambda: host["open_db"](root / "none"))
    try:
        service.request(dict(action="idea_saved", story=1, value=1))
        raise AssertionError("Saved an empty suggestion")
    except ValueError as error:
        assert "no recommendation" in str(error)
    print("PASS optional recommendations, verified references, saved sources and editor selection")


def verify_dependencies(root):
    with host["open_db"](root) as db:
        for url, first, second in (
            ("https://www.superlogical.com/rex/changelog?platform=server",
             "rex-server-1.0.1", "rex-server-1.0.2-preview.3"),
            ("https://www.superlogical.com/rex/changelog?platform=ios",
             "rex-ios-1.0.2", "rex-ios-1.0.3"),
            ("https://www.superlogical.com/rex/changelog?platform=mac",
             "rex-mac-1.0.0", "rex-mac-1.0.1"),
            ("https://github.com/anomalyco/rune/blob/dev/CHANGELOG.md", "rune-pr-120", "rune-pr-121"),
        ):
            entry = dict(article(), event=first, title=first, url=url)
            assert not eng.publish(db, *edition(entry), 123)
            repeated = dict(entry, title="New headline for " + first)
            assert "No new" in eng.publish(db, *edition(repeated), 124)
            followup = dict(entry, event=second, title=second)
            assert not eng.publish(db, *edition(followup), 125)
            assert eng.page(db, {}, 125)["stories"][0]["url"] == url
        assert eng.dependency_key("example.org/rex/changelog?", "rex-server-1-0-1") == "example.org/rex/changelog?"
    print("PASS new Rex and Rune releases on rolling changelogs without repeated editions")


def verify_provider(root):
    """Exercise the CLI contract with captured-style events and a fake model."""
    def execute(command, *, input, cwd, **options):
        assert "--search" in command and "--ephemeral" in command and "read-only" in command
        assert "--ignore-user-config" in command and "shell_tool" in command
        assert "superlogical.com/rex/changelog" in input and "github.com/anomalyco/rune" in input
        for required in ("?platform=mac", "?platform=ios", "?platform=windows", "Prefer stable",
                         "dev commits and merged PRs", "bootstrap.sh", "avoid duplicate"):
            assert required in input, required
        assert "Host Rex Server 1.0.1" in input and "b" * 40 in input
        assert str(root) not in input
        assert "model" in input and "AI news" in input and "previous-event" in input
        assert "compiler tools" in input and "example.org" in input
        assert command[command.index("--model") + 1] == "fixture"
        schema = json.loads(Path(command[command.index("--output-schema") + 1]).read_text())
        assert schema["properties"]["stories"]["items"]["additionalProperties"] is False
        assert "idea" not in schema["properties"]["stories"]["items"]["required"]
        assert {"recommendations", "pick_event", "pick_reason"} <= set(schema["required"])
        answer = Path(command[command.index("--output-last-message") + 1])
        answer.write_text(json.dumps(edition(article(), article(2))[0]))
        result = dict(type="item.completed", item=dict(type="web_search",
                      results=[dict(url=article()["url"]), dict(url="file:///invalid")]))
        noise = [None, {}, {"item": None, "type": "item.completed"},
                 {"type": "item.completed", "item": dict(type="web_search", results=None)},
                 {"type": "item.started", "item": dict(type="web_search", results=[dict(url=article(2)["url"])])}]
        return subprocess.CompletedProcess(command, 0, "\n".join(map(json.dumps, [*noise, result])))

    (root / "engineering.json").write_text(json.dumps(
        dict(model="fixture", collie_checkout=str(root), interests="compiler tools", sources="example.org")))
    with patch.object(eng.hq_legacy, "config_directory", return_value=root), \
            patch.object(subprocess, "run", side_effect=execute):
        assert eng.collie_checkout() == ""
        for file in ("src/client.rs", "android/AndroidManifest.xml"):
            (root / file).parent.mkdir(exist_ok=True)
            (root / file).touch()
        assert eng.collie_checkout() == str(root)
        assert "unknown" in eng.dependency_context(lambda *_: {"rex_version": "1.0.1 extra"})
        (root / "scripts").mkdir(exist_ok=True)
        (root / "scripts/bootstrap.sh").write_text("revision=" + "b" * 40 + "\n")
        output, links = eng.research(["previous-event"], {}, date.today(),
                                     rex_call=lambda *_: {"rex_version": "1.0.1"})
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
    for view, flag in (("saved", "saved"), ("ideas", "idea_saved")):
        with connect() as db:
            db.execute(f"UPDATE engineering_stories SET {flag}=1")
        cursor = read(view=view)["older"]
        for story in (3, 2, 1):
            remaining = service.request(dict(action=flag, story=story, value=0, view=view, cursor=cursor))
        assert remaining == read(view=view), remaining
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


def verify_relevance(root):
    with host["open_db"](root) as db:
        now = int(time.time())
        first = dict(article(41), url="https://www.youtube.com/shorts/0123456789a?si=a", medium="Watch")
        assert not eng.publish(db, *edition(first), now)
        # Simulate the URL key stored before short-video aliases were recognized.
        db.execute("UPDATE engineering_stories SET url='youtube.com/shorts/0123456789a?si=a'")
        alias = dict(article(42), url="https://youtu.be/0123456789a?t=90", medium="Watch")
        assert "No new" in eng.publish(db, *edition(alias), now)
        podcast = "https://open.spotify.com/episode/0123456789abcdefghijAB"
        assert eng.canonical(podcast + "?si=a&t=132") == eng.canonical(podcast + "?si=b")
        assert eng.canonical("https://example.org/?t=1") != eng.canonical("https://example.org/?t=2")
        assert eng.canonical("https://www.youtube.com/live/0123456789a") == eng.canonical(alias["url"])
        assert eng.canonical("https://youtube.com/watch?v=0123456789b") != eng.canonical(alias["url"])
        since = date.today() - timedelta(days=7)
        stale = dict(article(43), published=(since - timedelta(days=1)).isoformat())
        assert "No new" in eng.publish(db, *edition(stale), now, since=since)
        # Do not accept a valid-looking date prefix with additional text or a week date.
        bad = [dict(article(45), published=since.isoformat() + " unknown"),
               dict(article(46), published=since.strftime("%G-W%V-%u"))]
        fresh = dict(article(44), published=since.isoformat())
        assert not eng.publish(db, *edition(stale, *bad, fresh), now, since=since)
        assert db.execute("SELECT count(*) FROM engineering_stories").fetchone()[0] == 2
        paper = dict(article(51), url="https://arxiv.org/abs/2611.12345v1")
        pdf = dict(article(52), url="https://arxiv.org/pdf/2611.12345v1.pdf")
        revision = dict(article(53), url="https://arxiv.org/html/2611.12345v2")
        episode = dict(article(54), url="https://podcasts.apple.com/us/podcast/a/id123?i=456&t=95")
        mirror = dict(article(55), url="https://podcasts.apple.com/gb/podcast/b/id123?i=456")
        other = dict(article(56), url=episode["url"].replace("456", "457"))
        # Suppression must never expand the set of links verified by search.
        assert eng.canonical(paper["url"]) != eng.canonical(pdf["url"])
        assert not eng.publish(db, *edition(paper, pdf, episode, mirror), now)
        assert db.execute("SELECT count(*) FROM engineering_stories").fetchone()[0] == 4
        assert "No new" in eng.publish(db, *edition(pdf, mirror), now)
        assert not eng.publish(db, *edition(other, revision), now)
        assert db.execute("SELECT count(*) FROM engineering_stories").fetchone()[0] == 6
    print("PASS duplicate videos, papers, episodes and stale articles stay out of new editions")


def verify_transfer(root):
    # A six-story edition with supplementary Unicode characters can cross
    # the native reader's 128 KiB limit if each character takes two escapes.
    now = int(time.time())
    with host["open_db"](root) as db:
        entries = []
        for n in range(6):
            item = article(n)
            item["url"] += "?source=" + "a" * 900
            for field in ("summary", "detail", "idea", "title", "author", "event"):
                item[field] = str(n) + "𠮷" * (eng.LIMITS[field] - 1)
            entries.append(item)
        assert not eng.publish(db, *edition(*entries), now)
    with ThreadingHTTPServer(("127.0.0.1", 0), host["Handler"]) as server:
        server.root = root
        server.authorization = b"Bearer fixture"
        server.engineering = eng.Service(lambda: host["open_db"](root))
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            for encoding in ("identity", "gzip", "gzip;q=0"):
                client = HTTPConnection(*server.server_address, timeout=5)
                try:
                    client.request("POST", "/v1/today/engineering", b'{"action":"read"}',
                                   {"Authorization": "Bearer fixture", "Accept-Encoding": encoding,
                                    "Content-Type": "application/json"})
                    response = client.getresponse()
                    assert response.status == 200
                    body = response.read()
                    if encoding == "gzip":
                        assert response.getheader("Content-Encoding") == encoding
                        assert response.getheader("Vary") == "Accept-Encoding"
                        assert gzip.decompress(body) == plain and len(body) < len(plain)
                    else:
                        assert response.getheader("Content-Encoding") is None
                        plain = body
                        assert len(body) < 128 * 1024, len(body)
                        assert [x["detail"] for x in json.loads(body)["stories"]] == [x["detail"] for x in entries]
                finally:
                    client.close()
        finally:
            server.shutdown()
            thread.join()
    print("PASS large Unicode edition fits the native reader and supports negotiated compression")


def renderer(root, binary, directory):
    token = "e" * 64
    (root / "token").write_text(token)
    class Handler(host["Handler"]):
        def do_GET(self):
            if self.path == "/v1/today":
                today = date.today().isoformat()
                self.send_json(dict(configured=False, today=today, day=today, days=[]))
                return
            self.send_json({"agents": [], "waits": []})

    class Service(eng.Service):
        def request(self, data):
            if data.get("action") == "saved" and data.get("story") == 2:
                raise ValueError("Story could not be saved. Reload to check its status.")
            result = super().request(data)
            result["collie_checkout"] = "/work/collie"
            # Simulate a second edition published from another client.
            if data.get("action") == "saved" and data["value"] == 0:
                with self.connect() as db:
                    assert not eng.publish(db, *edition(article(3)), int(time.time()))
            # Saved lists still return their full contents while a new edition runs.
            if data.get("view") == "saved":
                result["running"] = True
            return result

    def research(*args):
        output, links = featured()
        output["recommendations"][0]["area"] = "Collie"
        return output, links

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        server.root = root
        server.authorization = f"Bearer {token}".encode()
        server.engineering = Service(lambda: host["open_db"](root), research)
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
        verify_recommendations(Path(tmp))
        verify_dependencies(Path(tmp) / "dependencies")
        verify_upgrade(Path(tmp) / "upgrade")
        verify(Path(tmp) / "db")
        verify_relevance(Path(tmp) / "relevance")
        verify_transfer(Path(tmp) / "transfer")
        if len(sys.argv) == 3:
            renderer(Path(tmp), *sys.argv[1:])
