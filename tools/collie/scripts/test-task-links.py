#!/usr/bin/env python3
"""Check the links HQ keeps with an agent conversation: adding, labelling, removing, the
link a wait's note carries, and the names Collie shows for links without a label."""
from datetime import datetime
from pathlib import Path
import runpy
import sys
import tempfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
import hq_task_links as links  # noqa: E402

THREAD = "https://example.slack.com/archives/C0123ABCD/p1764600000123456"


def agent(db, id_, session="session:s", block="block:b"):
    db.execute("""
        INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
        VALUES (?, 'claude', ?, ?, ?, '/tmp', 'Task')
    """, (id_, f"conversation-{id_}", session, block))


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        with host["open_db"](root) as db:
            agent(db, "a" * 32)
            agent(db, "b" * 32, block="block:other")

        with host["open_db"](root) as db:
            first = links.add(db, "a" * 32, f"  {THREAD}  ")
            again = links.add(db, "a" * 32, THREAD, "Deploy freeze thread")
            assert first == again, (first, again)
            links.add(db, "b" * 32, "https://docs.example.test/plans/rollout")
        with host["open_db"](root) as db:
            kept = links.listed(db)
        started = datetime.fromtimestamp(1764600000)
        assert [(item["agent"], item["url"], item["title"]) for item in kept] == [
            ("a" * 32, THREAD, "Deploy freeze thread"),
            ("b" * 32, "https://docs.example.test/plans/rollout", "docs.example.test · rollout"),
        ], kept
        assert links.default_label(THREAD) == f"Slack thread · {started:%b} {started.day}"
        assert links.default_label(THREAD.replace("p1764600000123456", "p1764600000123456?thread_ts=1764000000.000100")) \
            .startswith("Slack thread · ")
        print("PASS a task keeps a link once, takes a label, and names an unlabelled one by its page")

        for bad in ("ftp://example.test/file", "https://user:secret@example.test/", "not a link", "https://"):
            try:
                with host["open_db"](root) as db:
                    links.add(db, "a" * 32, bad)
            except ValueError:
                continue
            raise AssertionError(f"accepted {bad!r}")
        print("PASS only plain http and https links without credentials are kept")

        with host["open_db"](root) as db:
            host["save_agent_wait"](db, ("session:s", "block:other"),
                                    f"waiting on the API review in {THREAD.replace('C0123ABCD', 'C0999')} today",
                                    manual=True)
        with host["open_db"](root) as db:
            urls = [item["url"] for item in links.of_agent(db, "b" * 32)]
        assert THREAD.replace("C0123ABCD", "C0999") in urls, urls
        print("PASS a link in a wait's note is kept with the waiting conversation")

        doc = "https://docs.example.test/plans/launch"
        with host["open_db"](root) as db:
            host["save_agent_wait"](db, ("session:s", "block:b"), "launch sign-off", manual=True, link=doc)
            wait = db.execute("SELECT link FROM waits WHERE session = 'session:s' AND block = 'block:b'").fetchone()
            assert wait["link"] == doc, dict(wait)
            assert doc in [item["url"] for item in links.of_agent(db, "a" * 32)]
            host["save_agent_wait"](db, ("session:s", "block:b"), "launch sign-off", manual=True, link="")
            assert db.execute("SELECT link FROM waits WHERE block = 'block:b'").fetchone()["link"] is None
            host["save_agent_wait"](db, ("session:s", "block:b"), "launch sign-off", manual=True, link=doc)
        print("PASS a wait keeps the link it waits on, and an empty link clears it")

        with host["open_db"](root) as db:
            links.remove(db, "a" * 32, url=THREAD)
            assert [item["url"] for item in links.of_agent(db, "a" * 32)] == [doc]
            link = next(item["id"] for item in links.of_agent(db, "b" * 32) if "docs." in item["url"])
            links.remove(db, "b" * 32, link=link)
            try:
                links.remove(db, "b" * 32, link=link)
            except ValueError:
                pass
            else:
                raise AssertionError("removed a link twice")
        print("PASS a link is removed by its URL or ID, once")

        with host["open_db"](root) as db:
            links.add(db, "b" * 32, THREAD, "Kept")
            # No background Claude jobs on this host.
            idle = type("Idle", (), {"current": lambda self, viewer=False: None})()
            data = host["attention"](root, db, idle)
        waited = next(item for item in data["waits"] if item["block"] == "block:b")
        assert (waited["link"], waited["link_title"]) == (doc, "docs.example.test · launch"), waited
        assert sorted((item["agent"], item["url"], item["title"]) for item in data["task_links"]
                      if item["agent"] == "b" * 32) == [
            ("b" * 32, THREAD, "Kept"),
            ("b" * 32, THREAD.replace("C0123ABCD", "C0999"), links.default_label(THREAD)),
        ], data["task_links"]
        print("PASS HQ's attention lists the kept links for Collie")

        literal = "https://en.wikipedia.org/wiki/Shell_(computing)"
        punctuation = "https://docs.example.test/query?q=punctuation,;"
        with host["open_db"](root) as db:
            links.add(db, "a" * 32, literal)
            links.add(db, "a" * 32, punctuation)
            assert {literal, punctuation} <= {item["url"] for item in links.of_agent(db, "a" * 32)}
        assert links.found_in(f"See ({literal}).") == literal
        assert links.found_in(f"[Documentation]({literal})") == literal
        print("PASS explicit URLs keep legal punctuation and prose removes only its delimiters")

        with host["open_db"](root) as db:
            one, other = "a" * 32, "b" * 32
            links.add(db, one, doc, "Launch checklist")
            links.add(db, other, doc, "Independent QA")
            host["save_agent_wait"](db, ("session:s", "block:other"), f"read {doc}", manual=True, link="")
            assert db.execute("SELECT link FROM waits WHERE agent = ?", (other,)).fetchone()["link"] is None
            host["save_agent_wait"](db, ("session:s", "block:other"), "QA", manual=True, link=doc)
            db.execute("UPDATE agent_sessions SET session = 'session:new', block = 'block:new' WHERE id = ?", (other,))
            host["hq_task_attention"].relocate(db, ("session:new", "block:new"), other)
            waits = host["attention"](root, db, idle, live=True)["waits"]
        assert {wait["block"]: wait["link_title"] for wait in waits} == {
            "block:b": "Launch checklist", "block:new": "Independent QA",
        }, waits
        print("PASS each wait shows its own conversation's label even when a shared URL follows a move")


if __name__ == "__main__":
    main()
