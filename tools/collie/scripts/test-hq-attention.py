#!/usr/bin/env python3
"""Exercise live workspace validators against an isolated, authenticated HQ handler."""
from contextlib import contextmanager
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
import gzip
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from threading import Thread
from types import SimpleNamespace

host = runpy.run_path(str(Path(__file__).with_name("hq-host.py")), run_name="hq_host")
LIVE = "/v1/attention?scope=live"
TOKEN = "a" * 64
QUESTION = "b" * 32


@contextmanager
def fixture(handler=host["Handler"]):
    with TemporaryDirectory(prefix="collie-attention-") as folder:
        root = Path(folder)
        with host["open_db"](root) as db:
            for n in range(48):
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, checkout_root, title)
                    VALUES (?, 'codex', ?, ?, ?, '/repo', '/repo', ?)
                """, (f"{n:032x}", f"{n:032x}", f"session:{n}", f"block:{n}", f"Task {n}"))
            db.execute("""
                INSERT INTO questions (id, session, block, event_key, body, created, agent)
                VALUES (?, 'session:0', 'block:0', 'fixture', 'Which option?', 1, ?)
            """, (QUESTION, "0" * 32))
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            server.root = root
            server.authorization = f"Bearer {TOKEN}".encode()
            # Isolate the real DB projection and handler from Rex and provider processes.
            server.review = SimpleNamespace(tick=lambda: None)
            server.background = None
            server.next_reconcile = float("inf")
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                yield server
            finally:
                server.shutdown()
                thread.join()


def get(server, tag=None, *, path=LIVE, token=TOKEN, encoding=None):
    conn = HTTPConnection(*server.server_address, timeout=5)
    headers = {"Authorization": f"Bearer {token}"}
    if encoding:
        headers["Accept-Encoding"] = encoding
    if tag is not None:
        headers["If-None-Match"] = tag
    try:
        conn.request("GET", path, headers=headers)
        response = conn.getresponse()
        return response.status, response.headers, response.read()
    finally:
        conn.close()


def verify(server):
    status, headers, body = get(server)
    assert status == 200 and len(json.loads(body)["agents"]) == 48
    assert json.loads(body)["questions"][0]["id"] == QUESTION
    tag = headers["ETag"]
    assert tag and headers["Cache-Control"] == "no-store"
    for condition in (tag, f'"other", W/{tag}', "*"):
        status, headers, data = get(server, condition)
        assert status == 304 and not data and headers["ETag"] == tag
        assert headers["Cache-Control"] == "no-store"
    # Old clients and the non-live endpoint still receive a full document.
    assert get(server)[2] == body
    assert get(server, '"different"')[2] == body
    assert get(server, '"other,*,tag"')[2] == body
    status, headers, legacy = get(server, tag, path="/v1/attention")
    assert status == 200 and "archived_waits" in json.loads(legacy) and not headers["ETag"]
    status, headers, _ = get(server, tag, token="wrong")
    assert status == 404 and not headers["ETag"]

    with host["open_db"](server.root) as db:
        db.execute("UPDATE questions SET body = 'Next choice?' WHERE id = ?", (QUESTION,))
    status, headers, updated = get(server, tag)
    assert status == 200 and headers["ETag"] != tag
    assert json.loads(updated)["questions"][0]["body"] == "Next choice?"
    assert json.loads(updated)["archive_version"] == json.loads(body)["archive_version"]
    tag = headers["ETag"]
    with host["open_db"](server.root) as db:
        db.execute("UPDATE agent_sessions SET archived_at = 10 WHERE id = ?", (f"{1:032x}",))
    status, headers, updated = get(server, tag)
    assert status == 200 and headers["ETag"] != tag
    archived = json.loads(updated)
    assert len(archived["agents"]) == 47
    tag = headers["ETag"]
    with host["open_db"](server.root) as db:
        db.execute("UPDATE agent_sessions SET title = 'Renamed archive' WHERE id = ?", (f"{1:032x}",))
    status, headers, updated = get(server, tag)
    assert status == 200 and headers["ETag"] != tag
    assert json.loads(updated)["agents"] == archived["agents"]
    assert json.loads(updated)["archive_version"] != archived["archive_version"]
    print("PASS authenticated live revalidation, legacy reads and independent question/archive changes")


def verify_archive_pages(server):
    # Non-aligned page boundaries and one hidden row, with a real live session
    # preceding the archive. A rename must not force the whole list over the wire.
    with host["open_db"](server.root) as db:
        db.executemany("""
            INSERT INTO agent_sessions
                (id, provider, agent_id, session, block, cwd, checkout_root, title, archived_at)
            VALUES (?, 'codex', ?, ?, ?, '/repo', '/repo', ?, ?)
        """, ((f"{i:032x}", f"{i:032x}", f"session:{i}", f"block:{i}", f"Closed {i}", 1000 + i)
              for i in range(100, 1636)))
        db.execute("INSERT INTO agent_archive_hidden (agent) VALUES (?)", (f"{120:032x}",))

    def revision():
        return json.loads(get(server)[2])["archive_version"]

    def path(version, before=None):
        suffix = "" if before is None else f"&before={before}"
        return f"/v1/archive?version={version}&format=pages-v1{suffix}"

    version = revision()
    legacy = f"/v1/archive?version={version}"
    status, headers, body = get(server, path=legacy)
    assert status == 200 and not headers["ETag"]
    assert json.loads(body)["version"] == version and len(json.loads(body)["agents"]) == 256
    pages = {}
    before = None
    while True:
        status, headers, body = get(server, path=path(version, before))
        assert status == 200 and headers["X-Collie-Archive-Version"] == version
        tag = headers["ETag"]
        assert tag and "version" not in json.loads(body)
        pages[before] = (tag, json.loads(body))
        following = pages[before][1]["next"]
        if following is None:
            break
        assert before is None or following < before
        before = following
    rows = [agent for _, page in pages.values() for agent in page["agents"]]
    assert len(rows) == len({r["id"] for r in rows}) == 1536 and len(pages) > 2
    assert sum(r.get("archive_hidden", False) for r in rows) == 1
    status, headers, _ = get(server, pages[None][0], path=path(version), token="wrong")
    assert status == 404 and not headers["ETag"]

    with host["open_db"](server.root) as db:
        db.execute("UPDATE agent_sessions SET title = 'Revised' WHERE id = ?", (f"{120:032x}",))
    assert get(server, pages[None][0], path=path(version))[0] == 409
    version = revision()
    changed = []
    for cursor, (tag, page) in pages.items():
        status, headers, body = get(server, tag, path=path(version, cursor))
        assert headers["X-Collie-Archive-Version"] == version
        if status == 304:
            assert not body and headers["ETag"] == tag
        else:
            assert status == 200 and headers["ETag"] != tag
            changed.extend(agent for agent in json.loads(body)["agents"] if agent["title"] == "Revised")
            assert any(agent["id"] == f"{120:032x}" for agent in page["agents"])
    assert len(changed) == 1
    # Removing a recent agent cannot shift the older, unchanged pages.
    with host["open_db"](server.root) as db:
        db.execute("UPDATE agent_sessions SET archived_at = NULL WHERE id = ?", (f"{1635:032x}",))
    version = revision()
    status, _, body = get(server, pages[None][0], path=path(version))
    assert status == 200 and json.loads(body)["next"] == pages[None][1]["next"]
    second = pages[None][1]["next"]
    assert get(server, pages[second][0], path=path(version, second))[0] == 304
    print("PASS archive page validators follow the requested snapshot and survive unrelated changes")


def verify_archive_limits(server):
    # Valid multilingual standing updates can exceed the decoded page limit
    # despite compressing very well. Sparse keys must not skip a single task.
    summary, decisions = "任" * 2048, ["收" * 320] * 8
    ids = [f"{i + 100:032x}" for i in range(1026)]
    with host["open_db"](server.root) as db:
        db.executemany("""
            INSERT INTO agent_sessions
                (rowid, id, provider, agent_id, session, block, cwd, title, archived_at)
            VALUES (?, ?, 'codex', ?, ?, ?, '/repo', 'Closed', 1000)
        """, ((2048 + i * 1024, key, key, f"s:{key}", f"b:{key}") for i, key in enumerate(ids)))
        db.executemany("""
            INSERT INTO agent_standing (agent, summary, decisions, updated) VALUES (?, ?, ?, 1000)
        """, ((key, summary, json.dumps(decisions)) for key in ids[-256:]))
        db.executemany("""
            INSERT INTO waits (agent, session, block, note, until, id)
            VALUES (?, ?, ?, 'Check result', 1000, ?)
        """, ((key, f"s:{key}", f"b:{key}", key) for key in ids))
    version = json.loads(get(server)[2])["archive_version"]
    suffix, seen, pages = "", [], 0
    while True:
        path = f"/v1/archive?version={version}&format=pages-v1{suffix}"
        status, headers, body = get(server, path=path, encoding="gzip")
        assert status == 200 and headers["X-Collie-Archive-Version"] == version
        if headers["Content-Encoding"] == "gzip":
            body = gzip.decompress(body)
        assert len(body) <= 3 * 1024 * 1024
        page = json.loads(body)
        assert page["agents"] and set(page["waits"]) == {a["id"] for a in page["agents"]}
        assert all("page_key" not in a and a["starting"] is False for a in page["agents"])
        if not seen:
            assert page["agents"][0]["standing"]["decisions"] == decisions
            assert page["agents"][0]["standing"]["summary"] == summary
        seen.extend(a["id"] for a in page["agents"])
        pages += 1
        assert pages < 10
        if page["next"] is None:
            break
        suffix = f'&before={page["next"]}'
    assert seen == ids[::-1]
    print("PASS bounded sparse archive preserves all multilingual updates and matching waits")


def verify_large_reads(server):
    # Diffs and repository inventories are one-shot reads. Compression must
    # preserve source tickets without converting a request into a 304.
    patch = b"".join(f"+    apply_change({i}, 'project/review')\n".encode() for i in range(5000))
    server.review = SimpleNamespace(diff=lambda *_: (patch, "fixture"))
    server.diff_context = SimpleNamespace(headers=lambda source: [("X-Collie-Test", source)])
    server.repos = SimpleNamespace(current=lambda _: {"repos": [f"/projects/{i}" for i in range(3000)]})
    for path in ["/v1/review/diff?fixture", "/v1/repos"]:
        status, headers, raw = get(server, path=path)
        assert status == 200 and len(raw) >= 32768 and not headers["Content-Encoding"]
        assert get(server, path=path, encoding="gzip;q=0")[2] == raw
        status, headers, data = get(server, "*", path=path, encoding="br, gzip")
        assert status == 200 and headers["Content-Encoding"] == "gzip", path
        assert not headers["ETag"] and headers["Vary"] == "Accept-Encoding"
        assert gzip.decompress(data) == raw and int(headers["Content-Length"]) == len(data) < len(raw)
        if "diff" in path:
            assert headers["X-Collie-Test"] == "fixture" and raw == patch
        assert get(server, path=path, token="wrong", encoding="gzip")[0] == 404
        print(f"PASS {path} {len(raw)} → {len(data)} bytes")


def verify_gzip(server):
    # Enough real notes to exceed the SSH compressor's 32 KiB window.
    with host["open_db"](server.root) as db:
        db.executemany("""
            INSERT INTO task_notes (id, agent, session, block, kind, body, created)
            VALUES (?, ?, ?, ?, 'fyi', ?, 1)
        """, ((f"{i:032x}", f"{i:032x}", f"session:{i}", f"block:{i}", "Notes. " * 100)
              for i in range(48)))
    status, headers, plain = get(server)
    assert status == 200 and not headers["Content-Encoding"] and len(plain) > 32 * 1024
    tag = headers["ETag"]
    assert get(server, encoding="gzip;q=0")[2] == plain
    status, headers, body = get(server, tag, encoding="gzip")
    assert status == 200 and headers["Content-Encoding"] == "gzip"
    assert headers["Vary"] == "Accept-Encoding" and headers["Cache-Control"] == "no-store"
    assert gzip.decompress(body) == plain and int(headers["Content-Length"]) == len(body) < len(plain)
    compressed = headers["ETag"]
    assert compressed and tag != compressed
    status, headers, body = get(server, compressed, encoding="gzip")
    assert status == 304 and not body and headers["ETag"] == compressed
    assert headers["Vary"] == "Accept-Encoding"
    assert get(server, compressed)[2] == plain
    status, headers, _ = get(server, compressed, token="wrong", encoding="gzip")
    assert status == 404 and not headers["ETag"]
    # Only a large, read-only snapshot uses this representation.
    with host["open_db"](server.root) as db:
        db.execute("DELETE FROM task_notes")
        db.execute("DELETE FROM agent_sessions WHERE rowid > 2")
    status, headers, body = get(server, compressed, encoding="gzip")
    assert status == 200 and not headers["Content-Encoding"] and len(json.loads(body)["agents"]) == 2
    print("PASS gzip negotiated on large reads, with distinct revalidation and auth before encoding")


def verify_feed(server, path, change):
    status, headers, body = get(server, path=path)
    tag = headers["ETag"]
    assert status == 200 and tag and headers["Cache-Control"] == "no-store", (path, status, tag)
    assert get(server, path=path)[2] == body
    status, headers, data = get(server, tag, path=path)
    assert status == 304 and not data and headers["ETag"] == tag
    status, headers, data = get(server, tag, path=path, token="invalid")
    assert status == 404 and not headers["ETag"]
    change()
    status, headers, updated = get(server, tag, path=path)
    assert status == 200 and headers["ETag"] != tag and updated != body
    print(f"PASS {path} authenticates before revalidation and returns changes immediately")


@contextmanager
def workspace_feeds(server):
    from datetime import datetime
    from unittest.mock import patch

    # Stay within the same clock minute even when the test crosses midnight.
    class Clock(datetime):
        @classmethod
        def now(cls, tz=None):
            return cls(2026, 12, 12, 14, 15, tzinfo=tz)

    pulls = [dict(key=f"demo/repo#{index}", lane="team", title=f"Update feature number {index}",
                  updated="2026-12-12T10:00:00Z", reasons=["review"], number=index,
                  author="sample", draft=False) for index in range(1, 151)]
    server.review.feed = lambda refresh=False: dict(pulls=pulls, repositories=["demo/repo"],
                                                    registry=[], errors=[], refreshing=False)
    notes = server.root / "notes"
    (notes / "briefs").mkdir(parents=True)
    (notes / "wiki").mkdir()
    (notes / "wiki/inbox.md").write_text("")
    brief = notes / "briefs/2026-12-12.md"
    brief.write_text("\n".join(f"Review item {n} in the test workspace." for n in range(400)))
    today = host["hq_today"]
    with patch.object(today, "today_settings", return_value={"notes_root": str(notes)}), \
            patch.object(today, "datetime", Clock):
        yield pulls, brief


def verify_workspaces(server):
    with workspace_feeds(server) as (pulls, brief):
        entry = dict(key="EP-1", title="Run", updated=1, total=0)
        model = dict(entry, stories={})
        server.epic = SimpleNamespace(
            list=lambda agents: dict(entries=[entry]),
            detail=lambda key, agents, pulls, reviews, force: model,
        )
        server.review.epic_evidence = lambda: ([], [])
        verify_feed(server, "/v1/epics", lambda: entry.update(updated=2))
        detail = "/v1/epics/detail?key=EP-1"
        verify_feed(server, detail, lambda: model.update(sources_pending=True))
        tag = get(server, path=detail)[1]["ETag"]
        status, _, data = get(server, tag, path=detail + "&force=1")
        assert status == 200 and json.loads(data) == model
        verify_feed(server, "/v1/review", lambda: pulls[0].update(title="Revised title"))
        conn = HTTPConnection(*server.server_address, timeout=5)
        try:
            conn.request("POST", "/v1/review/refresh", headers={
                "Authorization": f"Bearer {TOKEN}", "If-None-Match": "*"})
            response = conn.getresponse()
            assert response.status == 200 and len(json.loads(response.read())["pulls"]) == 150
            assert not response.headers["ETag"]
        finally:
            conn.close()
        verify_feed(server, "/v1/today", lambda: brief.write_text("Updated brief"))
        tag = get(server, path="/v1/today")[1]["ETag"]
        status, _, data = get(server, tag, path="/v1/today?date=2026-12-11")
        assert status == 200 and json.loads(data)["day"] == "2026-12-11"


if __name__ == "__main__":
    with fixture() as server:
        verify(server)
        verify_workspaces(server)
    with fixture() as server:
        verify_archive_pages(server)
    with fixture() as server:
        verify_gzip(server)
        verify_large_reads(server)
    with fixture() as server:
        verify_archive_limits(server)
