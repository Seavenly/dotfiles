#!/usr/bin/env python3
"""Exercise Today brief publication, schedule claims, and the native standup flow."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import datetime
import json
import os
from pathlib import Path
import runpy
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

import fixture_login
import hq_brief
import hq_brief_document
import hq_today

HOST = Path(__file__).with_name("hq-host.py").resolve()


def fixture(root, automatic):
    notes = root / "notes with spaces"
    (notes / "wiki").mkdir(parents=True)
    (notes / "wiki" / "inbox.md").write_text("## Open\n")
    (notes / "skills" / "standup").mkdir(parents=True)
    (notes / "skills" / "standup" / "SKILL.md").write_text("Write a brief from fixture sources.\n")
    config = root / "config" / "collie"
    config.mkdir(parents=True)
    options = {"notes_root": str(notes), "brief_provider": "codex",
               "brief_skill": "skills/standup/SKILL.md", "brief_automatic": automatic}
    (config / "today.json").write_text(json.dumps(options))
    # HQ resolves the notes root (macOS's /var is /private/var), and scopes hash that path.
    return notes.resolve(), config.parent


def target():
    return {kind: f"{kind}:{uuid4()}" for kind in ("session", "block")}


def checks(root):
    notes, config = fixture(root, True)
    host = runpy.run_path(HOST)
    open_db = lambda: host["open_db"](root / "state")
    launched = []
    sessions = set()

    def launch(data):
        time.sleep(.1)
        address = target()
        if data["session"]:
            address["session"] = data["session"]
        sessions.add(address["session"])
        launched.append((data, address))
        return address

    def rex(method, payload):
        if method == "session.list":
            return {"sessions": [{"session_id": session} for session in sessions]}
        raise AssertionError(f"Unexpected Rex call {method}: {payload}")

    def due(day, when):
        service.tick(datetime.fromisoformat(f"{day}T{when}"))

    def rejects(call, expected):
        try:
            call()
        except ValueError as error:
            assert expected in str(error), (expected, str(error))
        else:
            raise AssertionError(f"Expected: {expected}")

    with patch.dict(os.environ, {"XDG_CONFIG_HOME": str(config)}):
        service = hq_brief.Service(open_db, launch, rex)
        scope = hq_today.scope_for(notes)
        due("2026-11-22", "08:00")
        due("2026-11-23", "07:29")
        due("2026-11-24", "16:00")
        assert not launched
        (notes / "briefs").mkdir()
        (notes / "briefs" / "2026-11-25.md").write_text("Already done.\n")
        due("2026-11-25", "07:30")
        assert not launched
        (notes / "wiki" / "inbox.md").rename(notes / "wiki" / "no-inbox.md")
        try:
            due("2026-11-23", "07:30")
        except FileNotFoundError:
            pass
        else:
            raise AssertionError("Automatic launch ignored missing inbox")
        (notes / "wiki" / "no-inbox.md").rename(notes / "wiki" / "inbox.md")
        rejects(lambda: service.request("another-scope"), "refresh Today")
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(lambda _: due("2026-11-23", "07:30"), range(4)))
        assert len(launched) == 1 and "72-hour" in launched[0][0]["prompt"]
        assert launched[0][0]["provider"] == "codex" and launched[0][0]["cwd"] == str(notes)

        # Test publication against a run started on the actual host day.
        moment = datetime.now()
        today = moment.date().isoformat()
        first = hq_brief_document.example(today)
        document = root / "brief.json.tmp"
        document.write_text(json.dumps(first))
        assert hq_brief_document.checked(document, today)
        invalid = json.loads(document.read_text())
        invalid["did"][0]["refs"][0].pop("number")
        document.write_text(json.dumps(invalid))
        rejects(lambda: hq_brief_document.checked(document, today), "$.did[0].refs[0] is missing number")
        invalid = json.loads(json.dumps(first))
        invalid["items"].append(dict(invalid["items"][0], text="  CONFIRM the rollout window "))
        document.write_text(json.dumps(invalid))
        rejects(lambda: hq_brief_document.checked(document, today), "triage keys items by their text")
        document.write_text(json.dumps(first))

        start = moment
        # Use a separate scope for the real-day publication to keep clock tests independent.
        other_notes, other_config = fixture(root / "publish", False)
        os.environ["XDG_CONFIG_HOME"] = str(other_config)
        other_scope = hq_today.scope_for(other_notes)
        address = service.request(other_scope, start)
        assert service.request(other_scope, start) == address
        with open_db() as db:
            record = hq_brief.run(db, other_scope, today)
            run_id = record["id"]
        with open_db() as db:
            rejects(lambda: hq_brief.publish(db, hq_brief.producer(), run_id, target(), document), "no longer active")
        assert not (other_notes / "briefs").exists()
        with open_db() as db:
            destination = hq_brief.publish(db, hq_brief.producer(), run_id, address, document)
        assert json.loads(destination.read_text()) == first and destination.stat().st_mode & 0o777 == 0o600
        assert not list(destination.parent.glob(".*.tmp"))
        with open_db() as db:
            assert hq_brief.state(db, other_scope, today)["status"] == "ready"
            assert db.execute("SELECT count(*) FROM brief_events WHERE title = 'Morning brief ready'").fetchone()[0] == 1
        # A retry only a few seconds later must not start or replace anything.
        rejects(lambda: service.request(other_scope, start), "one minute")
        assert len(launched) == 2
        assert (notes / "wiki" / "inbox.md").read_text() == "## Open\n"
        assert all("First, before the brief" not in data["prompt"] and "beyond the ingest" not in data["prompt"]
                   for data, _ in launched), "a run with nothing to ingest was told to ingest"
        ingest_checks(root, service, open_db, launched)
    print("PASS automatic time bounds, file and inbox gates, durable concurrent claim, strict validation and scoped publication")


def ingest_checks(root, service, open_db, launched):
    notes, config = fixture(root / "ingest", True)
    os.environ["XDG_CONFIG_HOME"] = str(config)
    scope = hq_today.scope_for(notes)
    clock = datetime.fromisoformat("2026-12-03T08:00")  # a Thursday
    day = clock.date().isoformat()

    def note(relative, days_ago, text="Transcript.\n"):
        path = notes / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        stamp = clock.timestamp() - days_ago * 86400
        os.utime(path, (stamp, stamp))

    note("raw/meetings/2026-12-02_1030.md", 1)
    note("raw/meetings/2026-12-01_0900.md", 2)
    note("raw/meetings/2026-11-20_1000.md", 13)
    note("raw/notes/2026-10-01 Old thought.md", 63)
    note("raw/meetings/2026-12-02_1100.txt", 1)
    note("wiki/sources/2026-11-20 Meeting.md", 12, "---\nraw_path: raw/meetings/2026-11-20_1000.md\n---\n")
    expected = ["raw/meetings/2026-12-01_0900.md", "raw/meetings/2026-12-02_1030.md"]
    assert hq_brief.pending_ingest(notes, clock) == expected, hq_brief.pending_ingest(notes, clock)
    assert hq_brief.pending_ingest(root / "missing", clock) == []

    with open_db() as db:
        assert hq_brief.holds_slice(db, scope, clock), "the slice did not wait for a due run with notes to ingest"
        assert not hq_brief.holds_slice(db, scope, clock.replace(hour=16)), "the slice waited after the window"
        assert not hq_brief.holds_slice(db, "another-scope", clock)

    service.request(scope, clock)
    data = launched[-1][0]
    text = data["prompt"]
    assert text.startswith("First, before the brief: 2 notes have come in"), text[:120]
    assert text.index(expected[0]) < text.index(expected[1]) < text.index("Write my standup brief")
    assert "auto-ingest workflow in CLAUDE.md" in text and "beyond the ingest above" in text
    assert "2026-11-20_1000" not in text and "Old thought" not in text
    with open_db() as db:
        entry = hq_brief.run(db, scope, day)
        assert entry["ingest"] == 2 and hq_brief.timeout(entry) == 55 * 60
        assert hq_brief.state(db, scope, day)["ingest"] == 2
        assert hq_brief.holds_slice(db, scope, clock.replace(minute=30)), "the slice did not wait for the ingest"
    # Past the plain deadline, observe asks Rex whether the terminal is still there.
    with patch.object(service, "terminal_failure", return_value=None):
        service.observe(entry, hq_brief.producer(), entry["started"] + 50 * 60)
    with open_db() as db:
        assert hq_brief.run(db, scope, day)["error"] is None, "an ingesting run timed out at the plain deadline"
    service.observe(entry, hq_brief.producer(), entry["started"] + 55 * 60)
    with open_db() as db:
        assert hq_brief.run(db, scope, day)["error"] == "The standup agent did not save a brief within 55 minutes."
        assert not hq_brief.holds_slice(db, scope, clock.replace(hour=9)), "the slice kept waiting for a failed run"


def wait_for(check, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(.04)
    raise AssertionError("The expected standup fixture state never appeared.")


def retire(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=10)


def integration(root, binary, output, stack, provider, focus_delay):
    notes, config = fixture(root, False)
    config_file = config / "collie" / "today.json"
    config_file.write_text(json.dumps(dict(json.loads(config_file.read_text()), brief_provider=provider)))
    rex = shutil.which("rex")
    socket = root / "rex.sock"
    rex_config = root / "init.lua"
    rex_config.touch()
    fake_bin = root / "bin"
    fake_bin.mkdir()
    stub = fake_bin / provider
    interpreter = shutil.which("python3", path="/usr/bin:/bin") or sys.executable
    stub.write_text(f"#!{interpreter}\n" + '''
import json, os, re, subprocess, sys, time
from pathlib import Path

root = Path(os.environ["BRIEF_FIXTURE"])
host = [sys.executable, os.environ["BRIEF_HOST"]]
prompt = sys.argv[-1]
assert "skills/standup/SKILL.md" in prompt and "notes with spaces" in prompt
day = re.search(r"for (\\d{4}-\\d{2}-\\d{2})", prompt)[1]
run = re.search(r"publish-brief --run ([0-9a-f]{32})", prompt)[1]
with (root / "started").open("a") as entry:
    entry.write(Path(sys.argv[0]).name + "\\n")
print("STANDUP_AGENT_READY", flush=True)
while not (root / "ask").is_file():
    time.sleep(.03)
subprocess.run(host + ["ask", "Allow fixture source collection?"], check=True)
while not (root / "publish").is_file():
    time.sleep(.03)
example = json.loads(subprocess.check_output(host + ["brief-example", "--date", day]))
example["did"][0]["title"] = "Standup rendered from Rex"
path = root / "brief.json.tmp"
path.write_text(json.dumps(example))
subprocess.run(host + ["check-brief", "--date", day, str(path)], check=True)
subprocess.run(host + ["publish-brief", "--run", run, str(path)], check=True)
print("STANDUP_BRIEF_SAVED", flush=True)
time.sleep(60)
''')
    stub.chmod(0o700)
    state = root / "hq"
    env = dict(os.environ, PATH=f"{fake_bin}:{os.environ['PATH']}", REX_SERVER=str(socket),
               COLLIE_SOCKET=str(socket), COLLIE_HQ_STATE=str(state), XDG_CONFIG_HOME=str(config),
               XDG_STATE_HOME=str(root / "state"), BRIEF_HOST=str(HOST), BRIEF_FIXTURE=str(root))
    # HQ prefers mise shims to PATH. Keep both provider launches and their
    # configuration inside the disposable fixture, even on a configured host.
    env.update(HOME=str(root), MISE_DATA_DIR=str(root / "mise"), ZDOTDIR=str(root / "login-profile"))
    fixture_login.keep_path(env, Path(root) / "login-profile")
    rex_process = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}",
                                    "--state-dir", str(root / "rex"), "--config", str(rex_config),
                                    "--restore=false"], env=env, stdout=subprocess.DEVNULL,
                                   stderr=subprocess.DEVNULL)
    stack.callback(retire, rex_process)
    wait_for(socket.is_socket)
    command = ["/bin/sh", "-c", "stty raw -echo; exec /bin/cat"] if focus_delay else ["/bin/cat"]
    initial = json.loads(subprocess.check_output([rex, "api", "call", "session.create", "-"], input=json.dumps({
        "label": "Existing work", "initial_windows": [{"layout": {"block": {
            "flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "cwd": str(root), "command": command}}}}],
    }), text=True, env=env))
    serve = [interpreter, str(HOST), "serve", "--port", "0"]
    if focus_delay == "reply":
        env["PYTHONPATH"] = str(HOST.parent)
        serve[1:1] = ["-c", """
import os, runpy, sys, time
from pathlib import Path
from hq_brief import Service
original = Service.request
root = Path(os.environ["BRIEF_FIXTURE"])
def delayed(self, scope):
    (root / "launch-held").touch()
    deadline = time.monotonic() + 7
    while not (root / "launch-released").exists() and time.monotonic() < deadline:
        time.sleep(.02)
    return original(self, scope)
Service.request = delayed
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name="__main__")
"""]
    service = subprocess.Popen(serve, env=env,
                               stdout=subprocess.PIPE, text=True)
    stack.callback(retire, service)
    endpoint = "http://" + service.stdout.readline().split()[-1]
    token_path = state / "token"
    with urlopen(Request(endpoint + "/v1/today", headers={"Authorization": "Bearer " + token_path.read_text().strip()})) as response:
        initial_today = json.load(response)
        assert initial_today["brief_run"]["status"] == "later" and initial_today["brief_run"]["enabled"]
    auth_check = Request(endpoint + "/v1/today/brief", data=b"{}", method="POST")
    try:
        urlopen(auth_check, timeout=5)
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("Unauthenticated generation was accepted")
    proof_socket = socket
    if focus_delay == "catalog":
        relay_handler = runpy.run_path(HOST.with_name("test-catalog-recovery.py"))["CatalogRelay"]
        proof_socket = root / "client.sock"
        relay = stack.enter_context(socketserver.ThreadingUnixStreamServer(str(proof_socket), relay_handler))
        relay.daemon_threads = True
        relay.fixture = root, socket
        relay_thread = threading.Thread(target=relay.serve_forever, daemon=True)
        relay_thread.start()
        stack.callback(relay_thread.join, 3)
        stack.callback(relay.shutdown)
    proof_env = dict(env, COLLIE_SOCKET=str(proof_socket),
                     COLLIE_HQ_URL=endpoint, COLLIE_HQ_TOKEN_FILE=str(token_path),
                     COLLIE_TODAY_BRIEF_PROOF=json.dumps({
                         "ask": str(root / "ask"), "publish": str(root / "publish"),
                         "initial": initial["initial_windows"][0]["block_ids"][0],
                         "focus_delay": focus_delay,
                     }))
    subprocess.run([str(binary), "--proof", str(output)], env=proof_env, check=True, timeout=70)
    assert (root / "started").read_text().splitlines() == [provider]
    assert len(list((notes / "briefs").glob("*.json"))) == 1
    assert (notes / "wiki" / "inbox.md").read_text() == "## Open\n"
    print(f"PASS {provider} launched once in the configured checkout and published only the Today brief")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    output = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path("artifacts/standup")
    with tempfile.TemporaryDirectory(prefix="collie-brief-checks-") as temporary:
        checks(Path(temporary))
    if binary:
        tested_delay = os.environ.get("COLLIE_TEST_STANDUP_FOCUS")
        for provider in ("claude", "codex"):
            delay = "reply" if provider == "claude" else "catalog"
            if tested_delay is not None and tested_delay not in ("both", delay):
                continue
            with tempfile.TemporaryDirectory(prefix="collie-brief-rex-") as temporary, ExitStack() as stack:
                integration(Path(temporary), binary, output / provider, stack, provider,
                            delay if tested_delay is not None else None)
