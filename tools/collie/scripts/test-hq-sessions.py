#!/usr/bin/env python3
"""Exercise archive and resume against an isolated Rex server."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from datetime import date, timedelta
import base64
import json
import os
import pwd
from pathlib import Path
import runpy
import shutil
import sqlite3
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
from uuid import uuid4

# A terminal whose folder Rex reports. On macOS Rex runs a bare command under login, which
# reports none; an interactive shell reports its own.
ANCHOR = ["/bin/zsh", "-f", "-i"] if sys.platform == "darwin" else ["/bin/cat"]

from fixture_host import fixture_host
from hq_reply_questions import reply_questions



def same_dir(path, expected):
    """macOS reports a temporary folder as /private/var/... or /var/... depending on who asks."""
    return Path(path).resolve() == Path(expected).resolve()

def verify_reply_questions():
    def bodies(reply):
        return [ask.body for ask in reply_questions(reply)]

    assert bodies("Fixed it.\n\nShould I open the PR now? Or do you want to look first?") == [
        "Should I open the PR now?", "Or do you want to look first?",
    ]
    assert bodies("Earlier: Why did this fail?\n\nIt is fixed.\n\n**Want me to merge it?**") == [
        "Want me to merge it?",
    ]
    assert bodies("Earlier: Why did this fail?\n\n## Calls for you\n- Pick a branch\n\n"
                  "### Next\n\n**Want me to merge it?**") == [
        "Pick a branch", "Want me to merge it?",
    ]
    assert bodies("Documentation [here](https://example.com/a?b=c).\n\n> Reply in a quote?\n\n"
                  "```text\nWhich fixture should I use?\n```\n\nRun \x60npm test\x60?") == ["Run npm test?"]
    assert bodies("https://example.com/a?key=value\n\n**Decisions I made:**\n- Deploy the change") == []
    choices = reply_questions("Two calls for you:\n\n- **K1: Cache policy**\n  - Another option?\n"
                              "→ Keep it as built. More context.\n\n- **K2: Eviction**: LRU or oldest?")
    assert [(ask.body, ask.recommendation) for ask in choices] == [
        ("K1: Cache policy", "Keep it as built."), ("K2: Eviction: LRU or oldest?", ""),
    ]
    assert bodies("- Should I push it? Do you want to wait?\n- **Q2** Which branch?") == [
        "Should I push it? Do you want to wait?", "Q2: Which branch?",
    ]
    many = " ".join(f"Should I choose option {n}?" for n in range(9))
    assert bodies(many) == [f"Should I choose option {n}?" for n in range(3, 9)]
    print("PASS completed replies find trailing questions, preserve labels and advice, and ignore quoted, nested and URL text")


def stop(process):
    process.terminate()
    process.wait(timeout=10)


def eventually(check, seconds=15):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if result := check():
            return result
        time.sleep(.1)
    raise RuntimeError("Expected state did not appear")


def verify_clipboard_images(root, binary, rpc, origin, token, proof_env, gate):
    png = base64.b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6xkAAAAASUVORK5CYII="
    )
    fixture = root / "clipboard.png"
    fixture.write_bytes(png)
    targets = {}
    for name in ("first", "second"):
        command = f"printf '{name.upper()}_CLIPBOARD_READY\\n'; stty raw -echo; exec /bin/cat -v"
        layout = {"block": {"flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "command": ["/bin/sh", "-c", command]}}}
        session = rpc("session.create", {"label": f"Clipboard {name}", "initial_windows": [{"layout": layout}]})
        targets[name] = dict(session=session["session_id"], block=session["initial_windows"][0]["block_ids"][0])

    def upload(target, body, authorization=token, status=200):
        request = Request(f"{origin}/v1/terminals/clipboard-image?{urlencode(target)}", data=body,
                          headers={"Authorization": f"Bearer {authorization}", "Content-Type": "image/png"})
        try:
            with urlopen(request, timeout=9) as response:
                assert response.status == status
                return json.load(response)
        except HTTPError as error:
            assert error.code == status, error

    upload(targets["first"], png, "wrong-token", 404)
    upload(targets["first"], b"invalid.png", status=409)
    upload(dict(targets["first"], block=f"block:{uuid4()}"), png, status=409)
    staged = Path(upload(targets["first"], png)["path"])
    directory = root / "hq" / "clipboard-images"
    assert staged.parent == directory and staged.read_bytes() == png
    assert staged.stat().st_mode & 0o777 == 0o600 and directory.stat().st_mode & 0o777 == 0o700
    expired = time.time() - 25 * 60 * 60
    os.utime(staged, (expired, expired))
    unrelated = directory / "keep.txt"
    unrelated.write_text("Leave this alone.")
    os.utime(unrelated, (expired, expired))

    output = Path("artifacts/clipboard-proof").resolve()
    output.mkdir(parents=True, exist_ok=True)
    scenario = json.dumps(dict(targets, image=str(fixture), gate=str(gate), directory=str(directory)))
    subprocess.run([str(binary), "--proof", str(output)],
                   env=dict(proof_env, COLLIE_CLIPBOARD_IMAGE_PROOF=scenario),
                   check=True, timeout=35)
    assert not staged.exists() and unrelated.read_text() == "Leave this alone."
    assert all(path.read_bytes() == png for path in directory.glob("collie-image-*.png"))
    print("PASS HQ accepts clipboard PNGs only for live Rex terminals, verifies authorization and prunes its expired files")


def verify_db_lifetime(root):
    open_db = runpy.run_path(str(Path(__file__).with_name("hq-host.py")))["open_db"]
    with open_db(root) as db:
        db.execute("INSERT INTO review_seen VALUES ('fixture/repo#1', 'today', 0)")
    try:
        db.execute("SELECT 1")
    except sqlite3.ProgrammingError as error:
        if "closed database" not in str(error):
            raise
    else:
        raise AssertionError("HQ left a SQLite connection open after its scope")
    with open_db(root) as db:
        assert db.execute("SELECT pr FROM review_seen").fetchone()["pr"] == "fixture/repo#1"
    print("PASS HQ commits state and closes SQLite connections even when the caller keeps a reference")


def verify_attention_migration(root):
    from hq_schema import VERSION
    open_db = runpy.run_path(str(Path(__file__).with_name("hq-host.py")))["open_db"]
    root.mkdir()
    with sqlite3.connect(root / "attention.sqlite3") as db:
        db.executescript("""
            CREATE TABLE questions (id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
                event_key TEXT NOT NULL, body TEXT NOT NULL, created INTEGER NOT NULL,
                resolved INTEGER, kind TEXT NOT NULL DEFAULT 'question', UNIQUE(session, block, event_key));
            CREATE TABLE waits (session TEXT NOT NULL, block TEXT NOT NULL, note TEXT NOT NULL,
                until INTEGER NOT NULL, pr TEXT, PRIMARY KEY(session, block));
            CREATE TABLE reports (id TEXT PRIMARY KEY, session TEXT NOT NULL, block TEXT NOT NULL,
                UNIQUE(session, block));
            CREATE TABLE agent_sessions (id TEXT PRIMARY KEY, provider TEXT NOT NULL, agent_id TEXT NOT NULL,
                session TEXT NOT NULL, block TEXT NOT NULL, cwd TEXT NOT NULL, title TEXT NOT NULL,
                archived_at INTEGER, resume_ticket TEXT, ticket_at INTEGER, UNIQUE(provider, agent_id));
            CREATE TABLE agent_activity (agent TEXT PRIMARY KEY, phase TEXT NOT NULL, turn TEXT, revision INTEGER NOT NULL);
            CREATE TABLE agent_archive_cleaned (agent TEXT PRIMARY KEY, archived_at INTEGER NOT NULL);
            INSERT INTO agent_activity VALUES ('exact', 'working', 'prior turn', 42);
            INSERT INTO agent_archive_cleaned VALUES ('exact', 37);
            INSERT INTO agent_sessions VALUES
                ('exact', 'codex', 'exact-id', 's', 'single', '/', 'Single', NULL, NULL, NULL),
                ('older', 'claude', 'older-id', 's', 'ambiguous', '/', 'Older', 42, NULL, NULL),
                ('newer', 'codex', 'newer-id', 's', 'ambiguous', '/', 'Newer', NULL, NULL, NULL);
        """)
        for block in ("plain", "single", "ambiguous"):
            db.execute("INSERT INTO questions VALUES (?, 's', ?, 'key', 'Question', 12, NULL, 'question')",
                       (block, block))
            db.execute("INSERT INTO waits VALUES ('s', ?, 'Wait', 0, ?)",
                       (block, "fixture/repo#1" if block == "single" else None))
            db.execute("INSERT INTO reports VALUES (?, 's', ?)", (block, block))
        early_owner = str(uuid4())
        db.execute("INSERT INTO questions VALUES ('early', 's', 'plain', ?, 'Before start', 13, NULL, 'question')",
                   (f"claude:{early_owner}:tool",))
        db.execute("INSERT INTO questions VALUES ('wrong', 's', 'single', ?, 'Wrong provider', 14, NULL, 'approval')",
                   (f"claude-permission:{early_owner}:request",))
    report = root / "reports" / "ambiguous" / "index.html"
    report.parent.mkdir(parents=True)
    report.write_text("<p>Original report</p>")

    def check(_):
        with open_db(root) as db:
            assert db.execute("PRAGMA user_version").fetchone()[0] == VERSION
            assert db.execute("SELECT retired FROM codex_turns WHERE conversation = ? AND turn = ?",
                              ("exact-id", "prior turn")).fetchone()[0] == 0
            assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
            archive_times = dict(db.execute("SELECT id, last_archived_at FROM agent_sessions"))
            assert archive_times == {"exact": 37, "older": 42, "newer": 0}
            prior = db.execute("SELECT * FROM agent_activity WHERE agent = 'exact'").fetchone()
            assert prior["changed_at"] is None and prior["phase"] == "working" and prior["revision"] == 42
            for table in ("questions", "waits", "reports"):
                active = {row["block"]: row for row in db.execute(f"SELECT * FROM active_{table}")}
                assert set(active) == {"plain", "single"}
                assert active["plain"]["agent"] is None and active["single"]["agent"] == "exact"
                identifier = active["single"]["id"]
                assert (len(identifier) == 32 if table == "waits" else identifier == "single")
                parked = db.execute(f"SELECT id, agent FROM {table} WHERE block = 'ambiguous'").fetchone()
                assert parked and parked["agent"].startswith("legacy:")
            assert db.execute("SELECT pending_owner FROM questions WHERE id = 'early'").fetchone()[0] == f"claude:{early_owner}"
            wrong = db.execute("SELECT resolved, pending_owner FROM questions WHERE id = 'wrong'").fetchone()
            assert wrong["resolved"] is not None and wrong["pending_owner"] == f"claude:{early_owner}"
            assert db.execute("SELECT agent FROM review_links WHERE pr = 'fixture/repo#1'").fetchone()[0] == "exact"

    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(check, range(2)))
    assert report.read_text() == "<p>Original report</p>"
    print("PASS old DB upgrades atomically, preserves single-owner attention and links, and parks ambiguous rows")


def verify_archived_fork_return(root, host=None):
    """Returning from a discarded /fork can omit SessionStart on the parent."""
    root.mkdir(parents=True)
    host = host or Path(__file__).with_name("hq-host.py").resolve()
    env = dict(os.environ, HOME=str(root), CODEX_HOME=str(root), COLLIE_HQ_STATE=str(root),
               RUNE_REX_HQ_STATE=str(root), REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    parent, fork = str(uuid4()), str(uuid4())

    def emit(session, event, turn):
        payload = dict(hook_event_name=event, session_id=session, cwd=str(root), turn_id=turn)
        subprocess.run([sys.executable, str(host), "codex-hook"], env=env, cwd=root,
                       input=json.dumps(payload), text=True, check=True, stdout=subprocess.DEVNULL)

    def current():
        with sqlite3.connect(root / "attention.sqlite3") as db:
            return db.execute("""SELECT s.agent_id, a.phase FROM agent_sessions s
                LEFT JOIN agent_activity a ON s.id = a.agent WHERE s.archived_at IS NULL""").fetchall()

    emit(parent, "SessionStart", "old")
    emit(parent, "UserPromptSubmit", "old")
    emit(parent, "Stop", "old")
    emit(fork, "SessionStart", "fork")
    emit(fork, "UserPromptSubmit", "fork")
    emit(fork, "Stop", "fork")
    emit(parent, "UserPromptSubmit", "late")
    assert current() == [(fork, "done")], current()
    archive = root / "archived_sessions"
    archive.mkdir()
    path = archive / f"rollout-2026-12-13T08-42-29-{fork}.jsonl"
    def archived_from(origin):
        path.write_text(json.dumps(dict(type="session_meta", payload=dict(id=fork, forked_from_id=origin))) + "\n")
    archived_from(str(uuid4()))
    emit(parent, "UserPromptSubmit", "unrelated")
    assert current() == [(fork, "done")], current()
    archived_from(parent)
    emit(parent, "UserPromptSubmit", "old")
    assert current() == [(fork, "done")], current()
    emit(parent, "UserPromptSubmit", "new")
    assert current() == [(parent, "working")], current()
    emit(fork, "Stop", "fork")
    assert current() == [(parent, "working")], current()
    emit(parent, "Stop", "new")
    assert current() == [(parent, "done")], current()
    print("PASS returning from an archived Codex fork restores parent completion tracking")


def verify_early_question_ownership(root):
    from hq_notifications import alerts

    host = [sys.executable, str(Path(__file__).with_name("hq-host.py").resolve())]
    for index, (first, second, outcome) in enumerate((
        ("claude", "codex", "different"), ("codex", "claude", "different"),
        ("claude", "claude", "different"), ("codex", "codex", "different"),
        ("claude", "claude", "matching"), ("codex", "codex", "matching"),
        ("claude", "claude", "completed"), ("codex", "codex", "completed"),
    )):
        folder = root / str(index)
        folder.mkdir(parents=True)
        incoming = str(uuid4())
        registered = str(uuid4()) if outcome == "different" else incoming
        env = dict(os.environ, HOME=str(folder), XDG_CONFIG_HOME=str(folder),
                   XDG_STATE_HOME=str(folder), COLLIE_HQ_STATE=str(folder),
                   REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")

        def hook(provider, event, conversation, **parts):
            payload = dict(hook_event_name=event, session_id=conversation, cwd=str(folder), **parts)
            subprocess.run(host + [f"{provider}-hook"], env=env, cwd=folder,
                           input=json.dumps(payload), text=True, check=True, stdout=subprocess.DEVNULL)

        command = dict(turn_id=str(uuid4()), tool_name="Bash", tool_input={"command": "true"})
        hook(first, "PermissionRequest", incoming, **command)
        hook(first, "PermissionRequest", incoming, **command)
        if outcome == "completed":
            hook(first, "PostToolUse", incoming, **command)
        subprocess.run(host + ["ask", "--notify", "Manual fixture request"], cwd=folder, env=env,
                       check=True, stdout=subprocess.DEVNULL)
        with sqlite3.connect(folder / "attention.sqlite3") as db:
            db.row_factory = sqlite3.Row
            assert [item["body"] for item in alerts(db)] == ["Manual fixture request"]
            assert db.execute("SELECT count(*) FROM questions WHERE kind = 'approval'").fetchone()[0] == 1
        hook(second, "SessionStart", registered, source="startup")
        with sqlite3.connect(folder / "attention.sqlite3") as db:
            db.row_factory = sqlite3.Row
            rows = db.execute("""
                SELECT q.body, a.provider, a.agent_id FROM active_questions q
                JOIN agent_sessions a ON a.id = q.agent WHERE q.resolved IS NULL
            """).fetchall()
            assert len(rows) == (2 if outcome == "matching" else 1), [tuple(row) for row in rows]
            assert all((row["provider"], row["agent_id"]) == (second, registered) for row in rows)
            notices = [item for item in alerts(db) if item["source"] == "agent"]
            assert len(notices) == len(rows), notices
            assert all(item["agent"] and item["target"]["block"] == env["REX_BLOCK"] for item in notices)
    print("PASS early provider requests and alerts reach only the matching conversation")


def run(root, binary, stack):
    rex = shutil.which("rex")
    if rex is None:
        raise RuntimeError("Rex CLI is required")
    # HQ needs the Python the installer requires (see install-hq-mac.sh), not macOS's 3.9.
    python = sys.executable
    repo = Path(__file__).resolve().parent
    host = [python, str(fixture_host(repo, root))]
    socket = root / "rex.sock"
    fake_bin = root / "bin"
    fake_bin.mkdir()
    work_dir = root / "with spaces"
    work_dir.mkdir()
    shell_config = root / "shell-config"
    shell_config.mkdir()
    (shell_config / ".zshrc").touch()
    # The user's login profile, which sets PATH as Homebrew and mise do.
    login_marker = root / "login-profile-bin"
    (shell_config / ".zprofile").write_text(f'export PATH="{login_marker}:$PATH"\n')
    env = dict(os.environ, PATH=f"{fake_bin}:{os.environ['PATH']}", REX_SERVER=str(socket),
               COLLIE_HQ_STATE=str(root / "hq"), HQ_PROOF_DIR=str(root), COLLIE_PROJECTS_DIR=str(work_dir),
               ZDOTDIR=str(shell_config), CLAUDE_CONFIG_DIR=str(root / "claude"), CODEX_HOME=str(root / "codex"))
    # HQ prefers mise shims over PATH. Never launch a real provider in this fixture.
    env["MISE_DATA_DIR"] = str(root / "mise")
    for provider in ("claude", "codex"):
        stub = fake_bin / provider
        stub.write_text(f"#!{python}\n" + '''
import json, os, pathlib, shlex, subprocess, sys, time, tomllib, uuid
provider = pathlib.Path(sys.argv[0]).name
config = os.environ["CLAUDE_CONFIG_DIR" if provider == "claude" else "CODEX_HOME"]
if provider == "claude" and sys.argv[1:] == ["agents", "--json"]:
    print("[]")
    raise SystemExit(0)
result = pathlib.Path(os.environ["HQ_PROOF_DIR"]) / f"{provider}-{os.getpid()}.json"
pending = result.with_suffix(".pending")
pending.write_text(json.dumps({"argv":sys.argv[1:], "cwd":os.getcwd(), "config":config,
                               "launch":os.environ.get("COLLIE_HQ_LAUNCH"),
                               "path":os.environ.get("PATH", "")}))
if sys.argv[1] not in ("--resume", "resume"):
    if provider == "claude":
        cfg = json.loads(sys.argv[sys.argv.index("--settings") + 1])["hooks"]
        question_event, tool = "PreToolUse", "AskUserQuestion"
    else:
        cfg = {}
        for position, option in enumerate(sys.argv):
            if option == "-c":
                cfg.update(tomllib.loads(sys.argv[position + 1])["hooks"])
        question_event, tool = "PreToolUse", "request_user_input"
    session = str(uuid.uuid4())
    for event, params in (
        ("SessionStart", {"source":"startup"}),
        (question_event, {"tool_name":tool, "tool_use_id":"call", "turn_id":"t",
                          "tool_input":{"questions":[{"question":f"{provider} fixture question?"}]}}),
    ):
        payload = dict(params, hook_event_name=event, session_id=session, cwd=os.getcwd())
        for group in cfg[event]:
            for hook in group["hooks"]:
                subprocess.run(shlex.split(hook["command"]), input=json.dumps(payload), check=True,
                               text=True, stdout=subprocess.DEVNULL)
    print("HQ_LAUNCH_FIXTURE", flush=True)
else:
    session = sys.argv[2]
if provider == "claude":
    path = pathlib.Path(config) / "projects" / "fixture" / f"{session}.jsonl"
    header = {"type": "user", "sessionId": session, "cwd": os.getcwd()}
else:
    path = pathlib.Path(config) / "sessions/2026/11/24" / f"rollout-fixture-{session}.jsonl"
    header = {"type": "session_meta", "payload": {"id": session, "cwd": os.getcwd()}}
path.parent.mkdir(parents=True, exist_ok=True)
if not path.exists():
    path.write_text(json.dumps(header) + "\\n")
transcript = path.open("rb")
# A launch record means the provider is ready for the next live-process
# scan, including an open transcript that proves which conversation it owns.
pending.replace(result)
print("HQ_RESUME_FIXTURE", flush=True)
time.sleep(120)
''')
        stub.chmod(0o700)
    config = root / "init.lua"
    config.touch()
    rex_env = env
    if os.environ.get("COLLIE_TEST_ARCHIVE_CONFIG"):
        rex_env = dict(env, CLAUDE_CONFIG_DIR=str(root / "different-claude"),
                       CODEX_HOME=str(root / "different-codex"))
    srv = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                            str(root / "rex-state"), "--config", str(config), "--restore=false"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=rex_env,
                           start_new_session=True)
    stack.callback(stop, srv)
    eventually(socket.is_socket)

    def rpc(method, params):
        return json.loads(subprocess.check_output([rex, "--server", str(socket), "api", "call", method, "-"],
                                                 input=json.dumps(params), text=True))

    service_command = host
    agent_split = os.environ.get("COLLIE_TEST_AGENT_SPLIT") if binary else None
    launch_gate = root / "launch-admission" if binary and os.environ.get("COLLIE_TEST_LAUNCH_PENDING") else None
    clipboard_gate = root / "clipboard-upload" if binary and os.environ.get("COLLIE_TEST_CLIPBOARD_IMAGE") else None
    archive_scale = os.environ.get("COLLIE_TEST_ARCHIVE_ATTENTION")
    resume_settling = sys.platform.startswith("linux") and os.environ.get("COLLIE_TEST_RESUME_SETTLING")
    resume_focus = binary and os.environ.get("COLLIE_TEST_ARCHIVE_RESUME_FOCUS")
    resume_gate = root / "resume-admission" if resume_focus or os.environ.get("COLLIE_TEST_RESUME_ADMISSION") else None
    if launch_gate is not None:
        launch_gate.mkdir()
        env["HQ_TEST_LAUNCH_PENDING"] = str(launch_gate)
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path

sys.argv.pop(0)
module = runpy.run_path(sys.argv[0])
namespace = module["Handler"].do_POST.__globals__
launch = namespace["launch_agent"]
gate = Path(os.environ["HQ_TEST_LAUNCH_PENDING"])
def held_launch(root, data, repositories, *, split):
    if data["cwd"].endswith("/missing-launch-directory"):
        provider = data["provider"]
        (gate / f"{provider}.ready").touch()
        deadline = time.monotonic() + 8
        while not (gate / f"{provider}.release").is_file():
            if time.monotonic() >= deadline:
                raise ValueError("The launch fixture did not release admission.")
            time.sleep(.025)
    return launch(root, data, repositories, split=split)
namespace["launch_agent"] = held_launch
module["main"]()
""", host[1]]
    elif clipboard_gate is not None:
        env["HQ_TEST_CLIPBOARD_GATE"] = str(clipboard_gate)
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path

sys.argv.pop(0)
module = runpy.run_path(sys.argv[0])
handler = module["Handler"]
save = handler.save_clipboard_image
gate = Path(os.environ["HQ_TEST_CLIPBOARD_GATE"])
def gated_upload(self):
    if gate.is_file() and not gate.with_suffix(".release").is_file():
        gate.with_suffix(".ready").touch()
        until = time.monotonic() + 6
        while not gate.with_suffix(".release").is_file() and time.monotonic() < until:
            time.sleep(.02)
    return save(self)
handler.save_clipboard_image = gated_upload
module["main"]()
""", host[1]]
    elif resume_gate is not None:
        env["HQ_TEST_RESUME_GATE"] = str(resume_gate)
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path
import hq_conversations

archived_transcript = hq_conversations.archived_transcript
def pause_first_lookup(provider, config, conversation, directory):
    gate = Path(os.environ["HQ_TEST_RESUME_GATE"])
    if gate.is_file() and gate.read_text() == conversation:
        try:
            with gate.with_suffix(".ready").open("x"):
                pass
        except FileExistsError:
            pass
        else:
            deadline = time.monotonic() + 8
            while not gate.with_suffix(".release").is_file():
                if time.monotonic() >= deadline:
                    raise ValueError("The resume fixture did not release its transcript lookup.")
                time.sleep(.025)
    return archived_transcript(provider, config, conversation, directory)

hq_conversations.archived_transcript = pause_first_lookup
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name="__main__")
""", host[1]]
    elif os.environ.get("COLLIE_TEST_SLOW_WAIT_CLOCK"):
        env["COLLIE_TEST_WAIT_CLOCK_MARKER"] = str(root / "slow-clock-request")
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path
import hq_wait

deadline = hq_wait.time_deadline
def slow_clock(seconds=None, when=None, now=None):
    if when == 'in 3h17m':
        Path(os.environ['COLLIE_TEST_WAIT_CLOCK_MARKER']).touch()
        time.sleep(.95)
    return deadline(seconds, when, now)

hq_wait.time_deadline = slow_clock
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name='__main__')
""", host[1]]
    elif archive_scale:
        env["HQ_TEST_ARCHIVE_GATE"] = str(root / "archive-page")
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import os, runpy, sys, time
from pathlib import Path

sys.argv.pop(0)
module = runpy.run_path(sys.argv[0])
handler = module["Handler"]
send_archive = handler.send_archive
gate = Path(os.environ["HQ_TEST_ARCHIVE_GATE"])
def gated_archive(self, query):
    if gate.is_file() and not gate.with_suffix(".release").is_file():
        gate.with_suffix(".ready").touch()
        until = time.monotonic() + 8
        while not gate.with_suffix(".release").is_file() and time.monotonic() < until:
            time.sleep(.025)
    return send_archive(self, query)
handler.send_archive = gated_archive
module["main"]()
""", host[1]]
    elif agent_split == "legacy":
        env["PYTHONPATH"] = str(repo)
        service_command = [host[0], "-c", """
import runpy, sys
sys.argv.pop(0)
module = runpy.run_path(sys.argv[0])
handler = module["Handler"]
original = handler.do_POST
def without_split(self):
    if self.path == "/v1/agents/split":
        self.send_error(404)
    else:
        original(self)
handler.do_POST = without_split
module["main"]()
""", host[1]]
    service = subprocess.Popen(service_command + ["serve", "--port", "0"], stdout=subprocess.PIPE, text=True, env=env)
    stack.callback(stop, service)
    url = "http://" + service.stdout.readline().split()[-1]
    token_file = root / "hq" / "token"
    token = token_file.read_text().strip()
    proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=url,
                     COLLIE_HQ_TOKEN_FILE=str(token_file), XDG_CONFIG_HOME=str(root / "proof-config"))
    if sys.platform == "darwin":
        proof_env["HOME"] = str(root / "proof-home")
    if launch_gate is not None:
        subprocess.run([str(binary), "--proof", "artifacts/launch-pending"], check=True, timeout=45,
                       env=dict(proof_env, COLLIE_LAUNCH_PROOF_CWD=str(work_dir)))
        prompt = "--first line: $fixture\nSecond line ‘literal’"
        for provider in ("claude", "codex"):
            launches = [json.loads(path.read_text()) for path in root.glob(f"{provider}-*.json")]
            assert len(launches) == 1 and same_dir(launches[0]["cwd"], work_dir)
            assert launches[0]["argv"][-2:] == ["--", prompt]
        print("PASS a rejected launch starts no process and each corrected request delivers its exact draft once")
        return
    if clipboard_gate is not None:
        verify_clipboard_images(root, binary, rpc, url, token, proof_env, clipboard_gate)
        return
    if agent_split:
        def window(title):
            return {"window_label": title, "layout": {"block": {
                "flavor": "com.superlogical.terminal.shell", "label": title, "options": {
                    "cwd": str(work_dir), "shell": "none",
                    "command": ["/bin/sh", "-c", "echo SPLIT_ANCHOR_READY; stty raw -echo; exec /bin/cat"],
                },
            }}}
        created = rpc("session.create", {"label": "Agent split fixture",
                                         "initial_windows": [window("Anchor"), window("Disposable origin")]})
        session = created["session_id"]
        anchor, stale = (dict(session=session, block=item["block_ids"][0]) for item in created["initial_windows"])
        window_id = created["initial_windows"][0]["window_id"]
        payload = {"provider": "claude", "cwd": str(work_dir), "title": "Invalid split", "split_anchor": anchor}
        for endpoint, body, status in (
            ("/v1/agents", payload, 409),
            ("/v1/agents/split", dict(payload, session=session), 404 if agent_split == "legacy" else 409),
        ):
            try:
                urlopen(Request(url + endpoint, method="POST", data=json.dumps(body).encode(),
                                headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"}))
            except HTTPError as error:
                assert error.code == status, (endpoint, error.code)
            else:
                raise AssertionError(f"Conflicting split destination accepted by {endpoint}")
        subprocess.run([str(binary), "--proof", "artifacts/agent-split"], check=True, timeout=65,
                       env=dict(proof_env, COLLIE_AGENT_SPLIT_PROOF=json.dumps({
                           "anchor": anchor, "stale": stale, "window": window_id, "cwd": str(work_dir),
                           "legacy": agent_split == "legacy",
                       })))
        windows = rpc("session.view", {"session_id": session})["windows"]
        assert [window["window_id"] for window in windows] == [window_id]
        blocks = rpc("session.list_blocks", {"session_id": session})["blocks"]
        expected = 1 if agent_split == "legacy" else 4
        assert len(blocks) == expected and all(block["window_id"] == window_id for block in blocks)
        assert {item["session_id"] for item in rpc("session.list", {})["sessions"]} == {session}
        if agent_split == "legacy":
            assert not list(root.glob("claude-*.json")) and not list(root.glob("codex-*.json"))
            return
        for provider in ("claude", "codex"):
            records = [json.loads(path.read_text()) for path in root.glob(f"{provider}-*.json")]
            assert len(records) == 1 and same_dir(records[0]["cwd"], work_dir)
            assert records[0]["argv"][-1] == "Inspect the fixture without changing files."
        print("PASS split launch keeps provider prompts, cwd, and all four terminal blocks in one Rex window")
        return
    if binary and os.environ.get("COLLIE_TEST_LAUNCH_FOCUS"):
        relay_app = runpy.run_path(str(Path(__file__).with_name("test-catalog-recovery.py")))["CatalogRelay"]
        windows = []
        for index in (1, 2):
            windows.append({"layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                "cwd": str(work_dir), "shell": "none",
                "command": ["/bin/sh", "-c", f"echo LAUNCH_FOCUS_READY_{index}; stty raw -echo; exec /bin/cat"],
            }}}})
        created = rpc("session.create", {"label": "Launch focus fixture", "initial_windows": windows})
        targets = [dict(session=created["session_id"], block=window["block_ids"][0])
                   for window in created["initial_windows"]]
        front = root / "focus-relay.sock"
        with socketserver.ThreadingUnixStreamServer(str(front), relay_app) as relay:
            relay.daemon_threads = True
            relay.fixture = root, socket
            thread = threading.Thread(target=relay.serve_forever, daemon=True)
            thread.start()
            try:
                subprocess.run([str(binary), "--proof", "artifacts/launch-focus"], check=True, timeout=40,
                               env=dict(proof_env, COLLIE_SOCKET=str(front),
                                        COLLIE_AGENT_LAUNCH_FOCUS_PROOF=json.dumps({
                                            "directory": str(root), "targets": targets,
                                        })))
            finally:
                relay.shutdown()
                thread.join(timeout=3)
        return
    if binary and os.environ.get("COLLIE_TEST_NOTIFICATION_SCALE") == "1":
        layout = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
            "cwd": str(work_dir), "shell": "none", "command": ["/bin/cat"],
        }}}
        rpc("session.create", {"label": "Notification fixture", "initial_windows": [{"layout": layout}]})
        now = int(time.time())
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.executemany("""
                INSERT INTO review_events (id, pr, title, body, level, at, dismissed)
                VALUES (?, ?, ?, ?, 'info', ?, ?)
            """, [(f"notice-{index:03}", f"fixture/changes#{index + 1}",
                  f"Review changed {index}", "A long review notification includes the action and its source.",
                  now - 200 + index, now if index < 100 else None) for index in range(200)])
        subprocess.run([str(binary), "--proof", "artifacts/notification-scale"], check=True, timeout=30,
                       env=dict(proof_env, COLLIE_NOTIFICATION_HISTORY_PROOF="1"))
        return
    command_width = os.environ.get("COLLIE_TEST_COMMAND_WIDTH")
    catch_up_scale = binary and os.environ.get("COLLIE_TEST_CATCH_UP_SCALE")
    attention_scale = binary and os.environ.get("COLLIE_TEST_ATTENTION_SCALE")
    delegation = binary and os.environ.get("COLLIE_TEST_CODEX_DELEGATION")
    if binary and not any((command_width, resume_focus, catch_up_scale, attention_scale, archive_scale, delegation)):
        cold_env = dict(proof_env, XDG_CONFIG_HOME=str(root / "cold-config"),
                        COLLIE_SHELL_COLD_PROOF_CWD=str(work_dir))
        if sys.platform == "darwin":
            cold_env["HOME"] = str(root / "cold-home")
        subprocess.run([str(binary), "--profile", "fixture-shell-cold", "--proof", str(root / "cold-proof")],
                       env=cold_env, check=True, timeout=25)
        sessions = rpc("session.list", {})["sessions"]
        assert len(sessions) == 1 and sessions[0]["label"] == work_dir.name, sessions
        cold_session = sessions[0]["session_id"]
        cold_blocks = rpc("session.list_blocks", {"session_id": cold_session})["blocks"]
        assert len(cold_blocks) == 1
        proc = rpc("com.superlogical.terminal.process", {
            "session_id": cold_session, "block_id": cold_blocks[0]["block_id"], "args": {},
        })
        # Rex starts the shell through login(1), so the shell is the foreground process, and
        # macOS reports the temporary folder under /private.
        shell = proc["foreground"]
        assert Path(shell["cwd"]).resolve() == work_dir.resolve(), shell
        rpc("session.destroy", {"session_id": cold_session})
        subprocess.run([str(binary), "--proof", "artifacts/providers-regression"],
                       env=proof_env, check=True, timeout=50)
        launch_env = dict(proof_env, XDG_CONFIG_HOME=str(root / "app-config"))
        if sys.platform == "darwin":
            launch_env["HOME"] = str(root / "app-home")
        app = [str(binary), "--profile", "fixture-providers", "--proof", "artifacts/providers"]
        subprocess.run(app, env=dict(launch_env, COLLIE_LAUNCH_PROOF_CWD=str(work_dir)),
                       check=True, timeout=45)
        subprocess.run(app, env=dict(launch_env, COLLIE_LAUNCH_PREFERENCE_PROOF="1"),
                       check=True, timeout=15)
        shell_dir = root / "shell checkout"
        shell_dir.mkdir()
        subprocess.run(app, env=dict(launch_env, COLLIE_SHELL_LAUNCH_PROOF_CWD=str(shell_dir)),
                       check=True, timeout=45)
        prompt = "--first line: $fixture\nSecond line ‘literal’"
        for provider in ("claude", "codex"):
            launches = [json.loads(p.read_text()) for p in root.glob(f"{provider}-*.json")]
            assert len(launches) == 1 and same_dir(launches[0]["cwd"], work_dir)
            assert launches[0]["argv"][-2:] == ["--", prompt], (provider, launches[0]["argv"][-2:])
        assert not list((root / "hq" / "launch-prompts").iterdir()), "A delivered first message was kept on disk"
        assert "with spaces" in [item["label"] for item in rpc("session.list", {})["sessions"]]
        assert "shell checkout" in [item["label"] for item in rpc("session.list", {})["sessions"]]
        print("PASS each provider receives the unchanged first message as one argument in the chosen directory")
    fixture = {}
    for provider in ("claude", "codex"):
        agent_id = str(uuid4())
        layout = {"block":{"flavor":"com.superlogical.terminal.shell",
                            "options":{"shell":"none", "command":["/bin/cat"]}}}
        created = rpc("session.create", {"label":provider, "initial_windows":[{"layout":layout}]})
        address = {"session":created["session_id"], "block":created["initial_windows"][0]["block_ids"][0]}
        hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
        hook = {"hook_event_name":"SessionStart", "source":"startup", "session_id":agent_id,
                "cwd":str(work_dir), "session_title":f"Archive {provider}"}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(hook), text=True,
                       stdout=subprocess.DEVNULL, env=hook_env, check=True)
        subprocess.run(host + ["wait","--seconds","600",f"{provider} wait"], env=hook_env, check=True)
        subprocess.run(host + ["link-pr", f"fixture/{provider}#1"], env=hook_env, check=True)
        fixture[provider] = (agent_id, address)

    def request(path, post=False, payload=None):
        body = json.dumps(payload).encode() if payload is not None else None
        req = Request(url + path, data=body,
                      headers={"Authorization":f"Bearer {token}"}, method="POST" if post else "GET")
        with urlopen(req, timeout=15) as response:
            return json.load(response)

    def attention():
        return request("/v1/attention")

    if delegation:
        conversation, target = fixture["codex"]
        hook_env = dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"])
        first, second = str(uuid4()), str(uuid4())
        gate = root / "codex-delegation"

        def delegated_event(event, turn, child=None):
            payload = dict(hook_event_name=event, session_id=conversation, turn_id=turn)
            if child:
                payload.update(agent_id=child, agent_type="worker")
            subprocess.run(host + ["codex-hook"], env=hook_env, input=json.dumps(payload), text=True,
                           stdout=subprocess.DEVNULL, check=True)

        delegated_event("UserPromptSubmit", "root")
        delegated_event("SubagentStart", "one", first)
        delegated_event("SubagentStart", "two", second)

        def advance_delegation():
            eventually(gate.with_suffix(".started").is_file, seconds=12)
            delegated_event("SubagentStop", "one", first)
            eventually(gate.with_suffix(".returned").is_file, seconds=12)
            delegated_event("UserPromptSubmit", "another-root-turn")

        with ThreadPoolExecutor(max_workers=1) as pool:
            updates = pool.submit(advance_delegation)
            subprocess.run([str(binary), "--profile", "codex-delegation-fixture", "--proof", "artifacts/codex-delegation"],
                           timeout=30, check=True, env=dict(proof_env, COLLIE_AGENT_DELEGATION_PROOF=json.dumps(
                               {"target": target, "gate": str(gate)})))
            updates.result()
        return

    if archive_scale:
        verify_scaled_archive(root, work_dir, binary, env, proof_env, host, fixture, request, attention)
        return

    before_preview = attention()["waits"]
    date_only = request("/v1/waits/preview", post=True, payload={"clock_only": True})
    assert date_only["host_time"] and "deadline_time" not in date_only
    clock = request("/v1/waits/preview", post=True, payload={"when": "tomorrow 9am"})
    assert "09:00" in clock["deadline_label"] and clock["calendar_time"].endswith("09:00")
    host_time, deadline = clock["host_time"], clock["deadline_time"]

    def day(value):
        return date(value["year"], value["month"], value["day"])

    assert day(deadline) == day(host_time) + timedelta(days=1)
    assert (deadline["hour"], deadline["minute"]) == (9, 0)
    assert request("/v1/waits/preview", post=True, payload={"seconds": 120})["calendar_time"] is None
    try:
        request("/v1/waits/preview", post=True, payload={"when": "2000-01-01 09:00"})
    except HTTPError as error:
        rejected = json.load(error)
        assert error.code == 409 and "already passed" in rejected["message"]
        assert rejected["host_time"] and "deadline_time" not in rejected
    else:
        raise AssertionError("Preview accepted a date before the Rex host's current time")
    assert attention()["waits"] == before_preview, "Preview changed a persisted wait"
    print("PASS the host previews calendar times without changing any wait")

    def saved_wait(address):
        return next(wait for wait in attention()["waits"]
                    if wait["block"] == address["block"] and wait["session"] == address["session"])

    for provider, (_, address) in fixture.items():
        observed = saved_wait(address)
        changed = dict(address, seconds=600, note=observed["note"])
        request("/v1/waits", post=True,
                payload=dict(address, note=observed["note"], expected_wait=observed["id"], keep_time=True))
        replacement = saved_wait(address)
        assert replacement["id"] != observed["id"] and replacement["until"] == observed["until"]
        for obsolete in (None, observed["id"]):
            try:
                request("/v1/waits", post=True, payload=dict(changed, expected_wait=obsolete))
            except HTTPError as error:
                assert error.code == 409 and "wait changed" in json.load(error)["message"]
            else:
                raise AssertionError(f"A stale editor replaced the current {provider} wait")
            assert saved_wait(address)["id"] == replacement["id"]
        request(f"/v1/waits/{observed['id']}/clear", post=True, payload={})
        assert saved_wait(address)["id"] == replacement["id"]
    print("PASS stale editor saves and clears preserve the replacement wait for Claude and Codex")

    registered = {}

    def agent(provider, archived=None):
        return next((row for row in attention()["agents"] if row["provider"] == provider
                     and (row["id"] == registered[provider] if provider in registered
                          else row["title"] == f"Archive {provider}")
                     and (archived is None or (row["archived_at"] is not None) == archived)), None)

    if catch_up_scale or attention_scale:
        priority = catch_up_scale == "priority"
        count = 12 if priority else 96
        fixture_name = "Activity" if attention_scale else "Catch up"
        terminals = []
        for index in range(4):
            group = rpc("session.create", {"label": f"{fixture_name} fixture {index + 1}", "initial_windows": [
                {"layout": layout} for _ in range(count // 4)
            ]})
            terminals.extend((group["session_id"], window["block_ids"][0]) for window in group["initial_windows"])
        stamp = int(time.time())
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            for index, (session, block) in enumerate(terminals):
                identity = uuid4().hex
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, title, cwd)
                    VALUES (?, ?, ?, ?, ?, ?, ?)
                """, (identity, ("claude", "codex")[index % 2], str(uuid4()), session, block,
                      f"{fixture_name} task {index:02}", str(work_dir)))
                if priority:
                    wait_id = uuid4().hex
                    if index == 0:
                        question_id = uuid4().hex
                        ready_id = wait_id
                        db.execute("""
                            INSERT INTO questions (id, session, block, agent, event_key, body, created)
                            VALUES (?, ?, ?, ?, ?, ?, ?)
                        """, (question_id, session, block, identity, question_id,
                              "Which release should we use?", stamp - 20))
                    elif index == 1:
                        standing_id = identity
                        first_parked = wait_id
                        db.execute("INSERT INTO agent_standing (agent, summary, decisions, updated) VALUES (?, ?, ?, ?)",
                                   (identity, "Prepared the release changes for review.", "[]", stamp))
                    db.execute("""
                        INSERT INTO waits (id, session, block, agent, note, until, result)
                        VALUES (?, ?, ?, ?, ?, ?, ?)
                    """, (wait_id, session, block, identity, f"Fixture wait {index:02}",
                          stamp - 30 if index == 0 else stamp + 120 + index,
                          "Checks completed" if index == 0 else None))
                elif attention_scale:
                    question, hold = uuid4().hex, uuid4().hex
                    if index == 0:
                        first_question = question
                        first_wait = hold
                    db.execute("""
                        INSERT INTO questions (id, session, block, agent, event_key, body, created)
                        VALUES (?, ?, ?, ?, ?, ?, ?)
                    """, (question, session, block, identity, question, f"Fixture question {index:02}?",
                          stamp - count + index))
                    db.execute("""
                        INSERT INTO waits (id, session, block, agent, note, until) VALUES (?, ?, ?, ?, ?, ?)
                    """, (hold, session, block, identity, f"Fixture wait {index:02}", stamp + 3600 + index))
                else:
                    db.execute("INSERT INTO agent_standing (agent, summary, decisions, updated) VALUES (?, ?, ?, ?)",
                               (identity, f"Fixture status summary {index:02}", "[]", stamp - index))
        if priority:
            timer_gate = root / "finish-parked-wait"
            last_waits_gate = root / "finish-all-parked-waits"
            def finish_wait_when_focused():
                try:
                    eventually(timer_gate.is_file, seconds=18)
                except RuntimeError:
                    return
                with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                    db.execute("UPDATE waits SET result = ? WHERE id = ?", ("Checks completed", first_parked))
                try:
                    eventually(last_waits_gate.is_file, seconds=12)
                except RuntimeError:
                    return
                with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                    db.execute("UPDATE waits SET result = ? WHERE result IS NULL", ("Fixture complete",))

            threading.Thread(target=finish_wait_when_focused, daemon=True).start()
            scope = dict(keep=fixture["claude"][1], question=question_id, ready=ready_id,
                         update=standing_id, first_parked=first_parked, timer_gate=str(timer_gate),
                         last_waits_gate=str(last_waits_gate))
            args = [str(binary), "--profile", "activity-priority", "--proof", "artifacts/activity-priority"]
            subprocess.run(args,
                           timeout=35, check=True, env=dict(proof_env, COLLIE_ACTIVITY_PRIORITY_PROOF=json.dumps(scope)))
            with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                db.execute("UPDATE waits SET result = NULL, until = ? WHERE id = ?",
                           (int(time.time()) + 300, first_parked))
            subprocess.run(args, timeout=35, check=True, env=dict(
                proof_env, COLLIE_ACTIVITY_PRIORITY_PROOF=json.dumps(dict(scope, reopen=True))))
            return
        if attention_scale:
            keep_session, keep_block = terminals[0]
            proof = {"count": count, "first_question": first_question, "first_wait": first_wait,
                     "last_wait": hold, "keep": {"session": keep_session, "block": keep_block},
                     "last": {"session": session, "block": block}}
            subprocess.run([str(binary), "--profile", "activity-scale", "--proof", "artifacts/activity-scale"],
                           timeout=45, check=True, env=dict(proof_env, COLLIE_ATTENTION_SCALE_PROOF=json.dumps(proof)))
            return
        stable = fixture["claude"][1]
        print(f"Testing Catch up with {count} real Rex terminals")
        subprocess.run([str(binary), "--profile", "catch-up-scale", "--proof", "artifacts/catch-up"],
                       timeout=40, check=True, env=dict(proof_env, COLLIE_CATCH_UP_SCALE_PROOF=json.dumps(
                           {"count": count, "last": identity, "keep": stable})))
        return

    if resume_focus:
        spare = rpc("session.create", {"label": "Continue here", "initial_windows": [{"layout": layout}]})
        stable = {"session": spare["session_id"], "block": spare["initial_windows"][0]["block_ids"][0]}
        for provider, (conversation, address) in fixture.items():
            rpc("block.close", {"session_id": address["session"], "block_id": address["block"]})
            archived = eventually(lambda: agent(provider, archived=True))
            resume_gate.write_text(conversation)
            ready = resume_gate.with_suffix(".ready")
            release = resume_gate.with_suffix(".release")
            find_output = resume_focus == "find"
            search_archive = resume_focus == "archive"
            from_finder = resume_focus == "finder"
            proof = {"agent": archived["id"], "keep": stable, "ready": str(ready),
                     "release": str(release),
                     "go_to_today": provider == "codex" and not (find_output or search_archive or from_finder),
                     "find_output": find_output, "search_archive": search_archive, "from_finder": from_finder}
            try:
                subprocess.run([str(binary), "--profile", f"resume-focus-{provider}", "--proof",
                                f"artifacts/resume-focus-{provider}"], timeout=25, check=True,
                               env=dict(proof_env, COLLIE_ARCHIVE_RESUME_FOCUS_PROOF=json.dumps(proof)))
            finally:
                resume_gate.unlink()
                ready.unlink(missing_ok=True)
                release.unlink(missing_ok=True)
            assert agent(provider, archived=False)["block"] != address["block"]
        return

    def lifecycle(provider):
        session_id, addr = fixture[provider]
        hook_env = dict(env, REX_SESSION=addr["session"], REX_BLOCK=addr["block"])

        def emit(event, turn, **fields):
            payload = dict(fields, hook_event_name=event, session_id=session_id,
                           prompt="private activity fixture prompt")
            if provider == "codex":
                payload["turn_id"] = turn
            subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                           check=True, env=hook_env, stdout=subprocess.DEVNULL)

        def phase(expected):
            result = agent(provider, archived=False)
            assert result["phase"] == expected, result
            assert "private activity fixture prompt" not in json.dumps(attention())
            return result

        def reply_cards():
            return [item for item in attention()["questions"] if item["kind"] == "reply"
                    and item["block"] == addr["block"]]

        phase("idle")
        emit("UserPromptSubmit", "first")
        working = phase("working")
        assert abs(int(time.time()) - working["phase_changed_at"]) < 10
        began_at = working["phase_changed_at"] - 120
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.execute("UPDATE agent_activity SET changed_at = ? WHERE agent = ?", (began_at, working["id"]))
        emit("UserPromptSubmit", "first")
        repeated = phase("working")
        assert repeated["phase_revision"] == working["phase_revision"]
        assert repeated["phase_changed_at"] == began_at
        summary = f"{provider.title()} finished its first fixture turn."
        reply = f"""### Summary

{summary}

Unstored reply detail. Is this rhetorical question relevant?

### Decisions for you

- Q1: Choose a deployment window
  → After your review.
  - This nested option isn't its own question.
- Q1: Choose a deployment window

```
❓ Ignore this code comment?
```

### Next steps

❓ Q2: Which branch should I use?
Should I start a canary after review?
"""
        emit("Stop", "first", last_assistant_message=reply)
        emit("Stop", "first", last_assistant_message=reply)
        done = phase("done")
        assert done["phase_revision"] > working["phase_revision"]
        assert done["phase_changed_at"] > began_at
        assert done["standing"]["summary"] == summary and done["standing"]["source"] == "reply"
        assert done["standing"]["decisions"] == []
        assert "Unstored reply detail" not in json.dumps(attention())
        cards = reply_cards()
        assert {item["body"] for item in cards} == {
            "Q1: Choose a deployment window", "Q2: Which branch should I use?", "Should I start a canary after review?",
        }
        assert len(cards) == 3
        first = next(item for item in cards if item["body"].startswith("Q1:"))
        assert first["details"]["recommendation"] == "After your review."
        ids = {item["id"] for item in cards}
        # The reply's three questions are one notification, opening its first question.
        notices = [item for item in attention()["notifications"]
                   if item["dismissed"] is None and item["question"] in ids]
        assert len(notices) == 1 and notices[0]["title"].startswith("3 questions from "), notices
        path = f"/v1/agents/{done['id']}/seen"
        request(path, post=True, payload={"revision":done["phase_revision"]})
        phase("idle")
        assert {item["id"] for item in reply_cards()} == ids
        if provider == "codex":
            emit("UserPromptSubmit", "first")
            phase("idle")
        emit("UserPromptSubmit", "second")
        assert not reply_cards(), "A new prompt did not retire the old reply questions"
        assert all(item["dismissed"] is not None for item in attention()["notifications"]
                   if item["question"] in ids), "Retired reply questions kept their notification open"
        request(path, post=True, payload={"revision":done["phase_revision"]})
        phase("working")
        if provider == "codex":
            emit("Stop", "first", last_assistant_message="❓ A stale reply must never add a question.")
            assert phase("working")["standing"] == done["standing"]
            assert not reply_cards()
        emit("Interrupt" if provider == "codex" else "SessionEnd", "second",
             last_assistant_message="An interrupted reply must never replace the preview.")
        assert phase("idle")["standing"] == done["standing"]
        if binary:
            subprocess.run(host + ["clear-wait"], env=hook_env, check=True)
            emit("UserPromptSubmit", "third")
            emit("Stop", "third", last_assistant_message="A finished fixture reply is visible in Activity.\n\n"
                 "❓ Should the changes go to the fixture branch?")
            done = phase("done")
            subprocess.run([str(binary), "--proof", f"artifacts/agent-activity-{provider}"],
                           env=dict(proof_env, COLLIE_ACTIVITY_PROOF=done["id"]), check=True, timeout=40)
            phase("idle")
            card, = reply_cards()
            request(f"/v1/questions/{card['id']}/resolve", post=True)
            subprocess.run(host + ["wait", "--seconds", "600", f"{provider} wait"], env=hook_env, check=True)
        print(f"PASS {provider}: ordered completion, bounded reply previews and deliberate acknowledgement")

    def codex_attention():
        session_id, addr = fixture["codex"]
        hook_env = dict(env, REX_SESSION=addr["session"], REX_BLOCK=addr["block"])
        def emit(event, turn, **fields):
            payload = dict(fields, hook_event_name=event, session_id=session_id, turn_id=turn)
            result = subprocess.check_output(host + ["codex-hook"], input=json.dumps(payload),
                                             text=True, env=hook_env)
            assert json.loads(result) == {}
        def prompts():
            return [q for q in attention()["questions"] if q["block"] == addr["block"]]
        emit("UserPromptSubmit", "b")
        inp = {"questions":[{"question":"Choose a fixture option?"}]}
        for turn in ("a", "a", "b"):
            emit("PreToolUse", turn, tool_name="request_user_input", tool_use_id="call", tool_input=inp)
        command = {"command":"private fixture command"}
        emit("PermissionRequest", "b", tool_name="Bash", tool_input=command)
        emit("PermissionRequest", "b", tool_name="Bash", tool_input=dict(command, description="Retry"))
        assert sorted(q["kind"] for q in prompts()) == ["approval","question","question"]
        assert all("private fixture command" not in q["body"] for q in prompts())
        approval = next(q for q in prompts() if q["kind"] == "approval")
        def approval_notice():
            return next(event for event in attention()["notifications"] if event["question"] == approval["id"])
        assert approval_notice()["body"] == "Approve Bash in the Codex terminal."
        assert approval_notice()["dismissed"] is None
        if binary:
            output = Path(command_width or "artifacts/command-polish").resolve()
            subprocess.run([str(binary), "--profile", "command-preview", "--proof", str(output)],
                           env=dict(proof_env, COLLIE_COMMAND_PREVIEW_PROOF=approval["id"]), check=True, timeout=35)
            subprocess.run([str(binary), "--profile", "codex-approval-action", "--proof", str(output)],
                           env=dict(proof_env, COLLIE_APPROVAL_ACTION_PROOF=approval["id"]), check=True, timeout=30)
        emit("PostToolUse", "a", tool_name="request_user_input", tool_use_id="call")
        assert len(prompts()) == 2
        emit("Interrupt", "a")
        assert len(prompts()) == 2
        emit("PostToolUse", "a", tool_name="Bash", tool_use_id="older", tool_input=command)
        emit("PostToolUse", "b", tool_name="Bash", tool_use_id="other", tool_input={"command":"different command"})
        assert len(prompts()) == 2 and approval_notice()["dismissed"] is None
        emit("PostToolUse", "b", tool_name="Bash", tool_use_id="approved", tool_input=command)
        assert len(prompts()) == 1 and approval_notice()["dismissed"] is not None
        emit("PermissionRequest", "b", tool_name="Bash", tool_input=command)
        assert {q["id"] for q in prompts() if q["kind"] == "approval"}.isdisjoint({approval["id"]})
        assert len(prompts()) == 2
        emit("Stop", "b")
        assert not prompts()
        assert approval_notice()["dismissed"] is not None
        emit("UserPromptSubmit", "async-turn")
        emit("PreToolUse", "async-turn", tool_name="request_user_input_async", tool_use_id="async",
             tool_input={"questions":[{"title":"Follow up when ready?"}]})
        followup, = prompts()
        assert followup["body"] == "Follow up when ready?"
        emit("UserPromptSubmit", "async-turn")
        assert [q["id"] for q in prompts()] == [followup["id"]], "A replayed prompt cleared its open async question"
        emit("Stop", "async-turn")
        assert [q["id"] for q in prompts()] == [followup["id"]], "Normal Stop should preserve async questions"
        emit("UserPromptSubmit", "c")
        assert not prompts()
        emit("PreToolUse", "async-turn", tool_name="request_user_input", tool_use_id="late",
             tool_input={"questions":[{"question":"Retired turn question?"}]})
        emit("PermissionRequest", "b", tool_name="Bash", tool_input=command)
        assert not prompts(), "A retired turn reopened a request during a newer turn"
        emit("PreToolUse", "c", tool_name="request_user_input", tool_use_id="late",
             tool_input={"questions":[{"question":"Live turn question?"}]})
        current, = prompts()
        emit("UserPromptSubmit", "async-turn")
        emit("Stop", "async-turn")
        assert [q["id"] for q in prompts()] == [current["id"]]
        emit("Stop", "c", last_assistant_message="Completed the current fixture turn.")
        assert not prompts() and next(
            agent for agent in attention()["agents"] if agent["block"] == addr["block"]
            and agent["archived_at"] is None
        )["phase"] == "done", "Replaying the retired turn prevented the live turn from finishing"
        print("PASS Codex replays preserve live async questions and retired turns cannot resurrect requests")
        print("PASS Codex: deduplicate, clear by tool ID or turn, retain async questions until follow-up, omit approval command")

    if command_width:
        codex_attention()
        return
    for provider in fixture:
        lifecycle(provider)
    codex_attention()

    def question_options():
        _, claude = fixture["claude"]
        claude_env = dict(env, REX_SESSION=claude["session"], REX_BLOCK=claude["block"])
        command = host + ["ask", "--key", "rollout-decision",
                          "--context", "The staged route can be reverted.",
                          "--option", "canary=Release at 5% first",
                          "--option", "all=Release to everyone", "--recommend", "canary",
                          "How should we release?"]
        manual = subprocess.check_output(command, env=claude_env, text=True).strip()
        assert subprocess.check_output(command, env=claude_env, text=True).strip() == manual
        bad = subprocess.run(host + ["ask", "--option", "one=Original", "--recommend", "other", "Invalid"],
                             env=claude_env, capture_output=True, text=True)
        assert bad.returncode and "Recommend one of the supplied option keys." in bad.stderr
        expected = {
            "context": "The staged route can be reverted.",
            "groups": [{"heading": "", "options": [
                {"label": "canary", "text": "Release at 5% first", "recommended": True},
                {"label": "all", "text": "Release to everyone", "recommended": False},
            ]}],
        }
        requests = {item["id"]: item for item in attention()["questions"]}
        assert requests[manual]["details"] == expected
        ids = {}
        for provider, (conversation, address) in fixture.items():
            hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
            first = f"{provider.title()} deployment strategy?"
            second = f"{provider.title()} deployment schedule?"
            prompts = [
                {"question": first, "header": "Strategy", "options": [
                    {"label": "Canary (Recommended)", "description": "Send five percent first."},
                    {"label": "Everyone", "description": "Release all at once."}]},
                {"question": second, "header": "Schedule", "options": [
                    {"label": "Morning", "description": "During the support team's shift."}]},
            ]
            tool = "AskUserQuestion" if provider == "claude" else "request_user_input"
            payload = {"hook_event_name": "PreToolUse", "session_id": conversation, "turn_id": "choices",
                       "tool_name": tool, "tool_use_id": "rollout-options",
                       "tool_input": {"questions": prompts, "answers": {"private": "fixture private answer"}}}
            subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                           stdout=subprocess.DEVNULL, env=hook_env, check=True)
            selected = next(q for q in attention()["questions"] if q["body"] == f"{first}\n{second}")
            assert selected["block"] == address["block"] and "fixture private answer" not in json.dumps(selected)
            notices = [item for item in attention()["notifications"] if item["question"] == selected["id"]]
            assert len(notices) == 1 and notices[0]["source"] == "agent" and notices[0]["target"] == address
            groups = selected["details"]["groups"]
            assert [item["heading"] for item in groups] == [first, second]
            assert groups[0]["options"][0] == {
                "label": "Canary", "text": "Send five percent first.", "recommended": True,
            }
            ids[provider] = selected["id"]
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            now = int(time.time())
            db.executemany("UPDATE questions SET created = ? WHERE id = ?",
                           [(now - 120, manual), (now - 100, ids["codex"]), (now - 80, ids["claude"])])
        if binary:
            selector = json.dumps({"manual": manual, **ids})
            subprocess.run([str(binary), "--proof", "artifacts/attention-options"],
                           env=dict(proof_env, COLLIE_ATTENTION_OPTIONS=selector), check=True, timeout=35)
            assert all(q["id"] != ids["codex"] for q in attention()["questions"])
        for identifier in (manual, *ids.values()):
            request(f"/v1/questions/{identifier}/resolve", post=True)
        print("PASS durable choice groups, retry keys, and recommendations from CLI, Claude, and Codex")

    question_options()

    def claude_permissions():
        conversation, address = fixture["claude"]
        hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
        marker = root / "hq" / "claude-permissions" / f"{address['session']}_{address['block']}"

        def emit(event, arguments):
            payload = {"hook_event_name":event, "session_id":conversation,
                       "tool_name":"Bash", "tool_input":arguments}
            subprocess.run(host + ["claude-hook"], input=json.dumps(payload), text=True,
                           stdout=subprocess.DEVNULL, env=hook_env, check=True)

        def active():
            return {item["id"] for item in attention()["questions"]
                    if item["kind"] == "approval" and item["block"] == address["block"]}

        first = {"description":"Test a public example", "command":"PRIVATE_FIRST_FIXTURE_ARGUMENT"}
        second = {"description":"Test another example", "command":"PRIVATE_SECOND_FIXTURE_ARGUMENT"}
        emit("PermissionRequest", first)
        first_ids = active()
        assert len(first_ids) == 1 and marker.is_file()
        if binary:
            subprocess.run([str(binary), "--profile", "claude-approval-action", "--proof", "artifacts/command-polish"],
                           env=dict(proof_env, COLLIE_APPROVAL_ACTION_PROOF=next(iter(first_ids))),
                           check=True, timeout=30)
        emit("PermissionRequest", dict(reversed(list(first.items()))))
        assert active() == first_ids
        emit("PermissionRequest", second)
        second_ids = active() - first_ids
        assert len(second_ids) == 1
        assert "PRIVATE_" not in json.dumps(attention())
        emit("PostToolUse", first)
        assert active() == second_ids and marker.is_file()
        emit("PostToolUseFailure", second)
        assert not active() and not marker.exists()
        emit("PermissionRequest", first)
        assert len(active()) == 1 and not active() & first_ids
        emit("UserPromptSubmit", {})
        assert not active() and not marker.exists()
        print("PASS Claude isolates parallel approvals, retains no arguments, and clears the exact request or obsolete turn")

    claude_permissions()
    notice_question = None
    if binary:
        ready = root / "question-notice-ready"
        body = "Should I keep the current migration plan?"
        address = fixture["codex"][1]
        fixture_notice = {"other": fixture["claude"][1]["block"], "target": address,
                          "ready": str(ready), "body": body}
        with ExitStack() as notice_stack:
            ui = subprocess.Popen([str(binary), "--proof", "artifacts/question-notice"],
                                  env=dict(proof_env, COLLIE_QUESTION_NOTICE_PROOF=json.dumps(fixture_notice)))
            notice_stack.callback(lambda: stop(ui) if ui.poll() is None else None)
            eventually(ready.exists)
            hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
            args = host + ["ask", "--notify", "--key", "live-notice", body]
            notice_question = subprocess.check_output(args, env=hook_env, text=True).strip()
            assert subprocess.check_output(args, env=hook_env, text=True).strip() == notice_question
            assert ui.wait(timeout=25) == 0
        events = [item for item in attention()["notifications"] if item["question"] == notice_question]
        assert len(events) == 1 and events[0]["dismissed"] is not None
        assert all(item["id"] != notice_question for item in attention()["questions"])
        print("PASS manual notice deduplication and independent question resolution")
    standings = {}
    for provider, (_, address) in fixture.items():
        hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
        initial = host + ["update-task", f"Initial {provider} update."]
        subprocess.run(initial, env=hook_env, check=True)
        assert agent(provider, archived=False)["standing"]["summary"] == initial[-1]
        subprocess.run(host + ["update-task", "--clear"], env=hook_env, check=True)
        assert agent(provider, archived=False)["standing"] is None
        summary = f"{provider.title()} rollout checks passed.\nReady for review."
        decision = "Keep the API compatible through the café release"
        subprocess.run(host + ["update-task", summary, "--decision", decision], env=hook_env, check=True)
        standings[provider] = observed = agent(provider, archived=False)["standing"]
        assert observed == {"summary": summary, "decisions": [decision], "updated": observed["updated"]}
        assert 0 <= time.time() - observed["updated"] < 5
        invalid = subprocess.run(host + ["update-task", "   "], env=hook_env, capture_output=True)
        assert invalid.returncode and agent(provider, archived=False)["standing"] == observed
    unrelated = dict(env, REX_SESSION=f"session:{uuid4()}", REX_BLOCK=f"block:{uuid4()}")
    assert subprocess.run(host + ["update-task", "Cannot update another task"], env=unrelated,
                          capture_output=True).returncode
    if binary:
        known = ",".join(agent(provider, archived=False)["id"] for provider in fixture)
        foreground = fixture["claude"][1]
        note_env = dict(env, REX_SESSION=foreground["session"], REX_BLOCK=foreground["block"])
        for kind, body in (("decided", "Keep the compatibility route through release."),
                           ("fyi", "The migration fixture passed without a retry.")):
            subprocess.run(host + [kind, body], env=note_env, check=True, stdout=subprocess.DEVNULL)
        background = fixture["codex"][1]
        hook_env = dict(env, REX_SESSION=background["session"], REX_BLOCK=background["block"])
        note_ids = [subprocess.check_output(host + ["fyi", f"Codex-only note {number}"], env=hook_env, text=True).strip()
                    for number in range(8)]
        notes = agent("codex", archived=False)["recent_notes"]
        assert [entry["id"] for entry in notes] == note_ids[-1:-7:-1]
        catch_up = [
            subprocess.check_output(host + ["ask", "--key", f"catch-up-{number}", body],
                                    env=hook_env, text=True).strip()
            for number, body in enumerate(["Is the rollout ready?", "Do we need a follow-up?"])
        ]
        for provider in ("claude", "codex"):
            address = fixture[provider][1]
            ask_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
            expected_closed = []
            for number in range(8):
                body = f"{provider.title()} closed fixture {number}"
                identifier = subprocess.check_output(
                    host + ["ask", "--key", f"closed-{number}", body], env=ask_env, text=True
                ).strip()
                answer = f"{provider.title()} recorded choice {number}" if number % 2 else None
                if answer:
                    subprocess.run(host + ["answer", identifier, "--answer", answer], env=ask_env,
                                   check=True, stdout=subprocess.DEVNULL)
                else:
                    request(f"/v1/questions/{identifier}/resolve", post=True)
                expected_closed.append((identifier, body, answer))
            closed = agent(provider, archived=False)["closed_requests"]
            assert [(entry["id"], entry["body"], entry["answer"]) for entry in closed] == expected_closed[-1:-7:-1]
            assert all(entry["resolved"] > 0 for entry in closed)
        subprocess.run([str(binary), "--proof", "artifacts/task-standing"],
                       env=dict(proof_env, COLLIE_TASK_STANDING_PROOF=known), check=True, timeout=45)
        for question in catch_up:
            request(f"/v1/questions/{question}/resolve", post=True)
    names = {}
    for provider, (conversation, addr) in fixture.items():
        current = agent(provider, archived=False)
        entry = registered[provider] = current["id"]
        path = f"/v1/agents/{entry}/name"
        try:
            request(path, post=True, payload={"name":"bad\nname"})
        except HTTPError as error:
            assert error.code == 409
        else:
            raise AssertionError("A task label must fit on one line")
        assert agent(provider, archived=False)["title"] == current["title"]
        name = names[provider] = f"{provider.title()} · Release triage"
        if binary:
            subprocess.run([str(binary), "--proof", f"artifacts/agent-renamed-{provider}"], check=True, timeout=30,
                           env=dict(proof_env, COLLIE_AGENT_RENAME_PROOF=f"{entry},{name}"))
        else:
            request(path, post=True, payload={"name":name})
        hook_env = dict(env, REX_SESSION=addr["session"], REX_BLOCK=addr["block"])
        subprocess.run(host + [f"{provider}-hook"], env=hook_env, text=True, check=True, stdout=subprocess.DEVNULL,
                       input=json.dumps({"hook_event_name":"SessionStart", "session_id":conversation,
                                         "source":"resume", "cwd":str(work_dir), "session_title":"New provider title"}))
        assert agent(provider, archived=False)["title"] == name
        assert agent(provider, archived=False)["standing"] == standings[provider]
    if binary:
        proof_ids = ",".join(agent(provider, archived=False)["id"] for provider in fixture)
        subprocess.run([str(binary), "--proof", "artifacts/archive"],
                       env=dict(proof_env, COLLIE_ARCHIVE_PROOF=proof_ids), check=True, timeout=50)
    for provider, (agent_id, original) in fixture.items():
        row = agent(provider, archived=False)
        current = {key: row[key] for key in ("session", "block")}
        hook_env = dict(env, REX_SESSION=current["session"], REX_BLOCK=current["block"])
        payload = {"hook_event_name":"PermissionRequest", "session_id":agent_id, "tool_name":"Bash",
                   "tool_input":{"command":"fixture no-op"}, "turn_id":"closing", "tool_use_id":"closing"}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                       stdout=subprocess.DEVNULL, env=hook_env, check=True)
        assert any(question["kind"] == "approval" and question["block"] == current["block"]
                   for question in attention()["questions"])
        rpc("block.close", {"session_id":current["session"], "block_id":current["block"]})
        archived = eventually(lambda: agent(provider, archived=True))
        assert archived["title"] == names[provider]
        assert archived["standing"] == standings[provider]
        assert not any(question["kind"] == "approval" and question["block"] == current["block"]
                       for question in attention()["questions"])
        if provider == "codex" and notice_question is not None:
            archived_notice = next(item for item in attention()["notifications"] if item["question"] == notice_question)
            assert archived_notice["agent"] == archived["id"] and archived_notice["agent_archived_at"] is not None
        if provider == "codex":
            name = names[provider] = "Codex · Follow-up review"
            if binary:
                subprocess.run([str(binary), "--proof", "artifacts/agent-renamed-archive"], check=True, timeout=30,
                               env=dict(proof_env, COLLIE_AGENT_RENAME_PROOF=f"{archived['id']},{name}"))
            else:
                request(f"/v1/agents/{archived['id']}/name", post=True, payload={"name":name})
            assert agent(provider, archived=True)["title"] == name

        def resume(_):
            try:
                return request(f"/v1/agents/{archived['id']}/resume", post=True)
            except HTTPError as error:
                message = json.load(error)["message"]
                if error.code != 409 or "already starting" not in message:
                    raise AssertionError(f"{provider} concurrent resume failed: {message}") from error
                return None

        before = set(root.glob(f"{provider}-*.json"))
        if resume_settling:
            marker = root / f"{provider}-previous-process"
            arguments = ["--resume" if provider == "claude" else "resume", agent_id]
            with marker.open("w") as stream:
                finishing = subprocess.Popen([fake_bin / provider, *arguments], env=hook_env, cwd=work_dir,
                                             stdout=stream, stderr=subprocess.STDOUT)
            try:
                eventually(lambda: "HQ_RESUME_FIXTURE" in marker.read_text(), seconds=5)
                before = set(root.glob(f"{provider}-*.json"))
                with ThreadPoolExecutor(max_workers=1) as pool:
                    first = pool.submit(resume, 0)
                    try:
                        time.sleep(.55)
                        if first.done():
                            first.result()
                            raise AssertionError("Resume opened another terminal before its old process exited")
                    finally:
                        stop(finishing)
                    replies = [first.result(timeout=8)]
            finally:
                if finishing.poll() is None:
                    stop(finishing)
            print(f"PASS {provider} waits for the exact just-closed terminal's process to exit")
        elif resume_gate is None:
            with ThreadPoolExecutor(max_workers=2) as pool:
                replies = [item for item in pool.map(resume, range(2)) if item]
        else:
            resume_gate.write_text(agent_id)
            ready = resume_gate.with_suffix(".ready")
            release = resume_gate.with_suffix(".release")
            with ThreadPoolExecutor(max_workers=1) as pool:
                first = pool.submit(resume, 0)
                try:
                    eventually(ready.is_file, seconds=6)
                    assert resume(1) is None, "A retry reached Rex before the first resume finished verification"
                    assert set(root.glob(f"{provider}-*.json")) == before
                finally:
                    release.touch()
                replies = [first.result(timeout=8)]
            resume_gate.unlink()
            ready.unlink()
            release.unlink()
            print(f"PASS {provider} reserves the conversation before inspecting live processes")
        assert replies and replies[0] and all(item == replies[0] for item in replies)
        target = replies[0]
        assert target != original and target != current
        resumed = eventually(lambda: agent(provider, archived=False))
        assert resumed["title"] == names[provider]
        assert resumed["standing"] == standings[provider]
        if provider == "codex" and notice_question is not None:
            moved = next(item for item in attention()["notifications"] if item["question"] == notice_question)
            assert moved["agent"] == resumed["id"] and moved["target"] == target
        assert {key: resumed[key] for key in ("session", "block")} == target
        assert {"key": f"fixture/{provider}#1", "agent": resumed["id"]} in attention()["review_links"]
        capture = eventually(lambda: set(root.glob(f"{provider}-*.json")) - before)
        assert len(capture) == 1
        record = json.loads(next(iter(capture)).read_text())
        flags = ["--resume", agent_id] if provider == "claude" else ["resume", agent_id]
        assert record["argv"][:2] == flags and same_dir(record["cwd"], work_dir)
        config_key = "CLAUDE_CONFIG_DIR" if provider == "claude" else "CODEX_HOME"
        assert same_dir(record["config"], env[config_key]), \
            f"{provider} resumed under Rex's different provider configuration"
        assert any(wait["block"] == target["block"] and wait["note"] == f"{provider} wait"
                   for wait in attention()["waits"])
        assert resume(None) == target
        assert len(set(root.glob(f"{provider}-*.json")) - before) == 1
        print(f"PASS {provider}: external close, same conversation on resume, wait transfer and concurrent deduplication")
    print("PASS task names survive provider SessionStart, archive, edits while archived and resume")
    print("PASS both providers can publish or clear a summary and retain it through archive and resume")

    main = root / "resume main project"
    main.mkdir()
    git_env = dict(env, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)

    def git(*arguments):
        subprocess.run(["git", "-C", str(main), "-c", "user.name=Fixture",
                        "-c", "user.email=fixture@example.invalid", *arguments],
                       env=git_env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    git("init", "--quiet", "--initial-branch=main")
    git("commit", "--quiet", "--allow-empty", "-m", "Restore fixture")

    def resume_workspace(directory):
        layout = {"block": {"flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "cwd": str(directory), "command": ANCHOR}}}
        return rpc("session.create", {"label": "Repository space", "initial_windows": [{"layout": layout}]})

    main_space = resume_workspace(main)["session_id"]
    nearby = main.with_name(main.name + "-unrelated")
    nearby.mkdir()
    decoy = resume_workspace(nearby)["session_id"]
    def resume_worktree(provider, mode):
        replaced = mode in ("removed", "recreated")
        worktree = root / f"resume worktree {provider} {mode}"
        git("worktree", "add", "--quiet", "--detach", str(worktree))
        conversation = str(uuid4())
        title = f"Restore {mode} worktree · {provider}"
        layout = {"block":{"flavor":"com.superlogical.terminal.shell",
                            "options":{"shell":"none", "cwd":str(worktree), "command":ANCHOR}}}
        created = rpc("session.create", {"label": title, "initial_windows":[{"layout":layout}]})
        address = {"session":created["session_id"], "block":created["initial_windows"][0]["block_ids"][0]}
        hook_env = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
        payload = {"hook_event_name":"SessionStart", "source":"startup", "session_id":conversation,
                   "cwd":str(worktree), "session_title":title}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                       stdout=subprocess.DEVNULL, env=hook_env, check=True)
        rpc("block.close", {"session_id":address["session"], "block_id":address["block"]})
        archived = eventually(lambda: next((row for row in attention()["agents"]
                                            if row["title"] == title and row["archived_at"]), None))
        if address["session"] in {space["session_id"] for space in rpc("session.list", {})["sessions"]}:
            rpc("session.destroy", {"session_id": address["session"]})
        if mode == "reassigned":
            new_owner = "codex" if provider == "claude" else "claude"
            later = rpc("session.create", {"label": "New checkout owner", "initial_windows": [{"layout": layout}]})
            new_session, new_block = later["session_id"], later["initial_windows"][0]["block_ids"][0]
            new_payload = dict(payload, session_id=str(uuid4()), session_title="New checkout owner")
            subprocess.run(host + [f"{new_owner}-hook"], input=json.dumps(new_payload), text=True,
                           stdout=subprocess.DEVNULL, env=dict(env, REX_SESSION=new_session, REX_BLOCK=new_block),
                           check=True)
            rpc("session.destroy", {"session_id": new_session})
            eventually(lambda: any(row["session"] == new_session and row["archived_at"]
                                   for row in attention()["agents"]))
        if replaced:
            git("worktree", "remove", str(worktree))
        if mode == "recreated":
            git("worktree", "add", "--quiet", "--detach", str(worktree))
        elif replaced:
            replacement = worktree if provider == "claude" else root / "unrelated codex repo"
            replacement.mkdir()
            subprocess.run(["git", "-C", str(replacement), "init", "--quiet"], env=git_env, check=True)
            if provider == "codex":
                worktree.symlink_to(replacement, target_is_directory=True)
            if provider == "claude":
                with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                    db.execute("UPDATE agent_sessions SET checkout_identity = NULL WHERE id = ?", (archived["id"],))
        before = set(root.glob(f"{provider}-*.json"))
        try:
            resumed = request(f"/v1/agents/{archived['id']}/resume", post=True)
        except HTTPError as error:
            raise AssertionError(f"{provider} could not resume its {mode} worktree: {json.load(error)['message']}") from error
        assert resumed["session"] == main_space, f"{provider} should reuse the workspace for the exact main folder"
        try:
            launched = eventually(lambda: set(root.glob(f"{provider}-*.json")) - before)
        except RuntimeError as error:
            snapshot = rpc("com.superlogical.terminal.format", {
                "session_id": resumed["session"], "block_id": resumed["block"],
                "args": {"format": "vt", "max_bytes": 4096},
            })
            raise AssertionError(f"{provider} in its {mode} worktree did not resume: {snapshot['content']}") from error
        record = json.loads(next(iter(launched)).read_text())
        assert record["argv"][1] == conversation
        expected = main if replaced or mode == "reassigned" else worktree
        assert same_dir(record["cwd"], expected), f"{provider} resumed in {record['cwd']}, expected {expected}"

    for provider in ("claude", "codex"):
        resume_worktree(provider, "removed")
        resume_worktree(provider, "surviving")
        resume_worktree(provider, "reassigned")
    resume_worktree("codex", "recreated")
    rpc("session.destroy", {"session_id": decoy})
    print("PASS both providers reuse the main workspace and verify surviving, recycled, and reassigned worktree paths")

    for provider in ("claude", "codex"):
        title = f"Restore window position · {provider}"
        layout = {"block": {"flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "command": ["/bin/cat"]}}}
        created = rpc("session.create", {"label": title, "initial_windows": [
            {"window_label": name, "layout": layout} for name in ("Before", title, "After")
        ]})
        session = created["session_id"]
        block = created["initial_windows"][1]["block_ids"][0]
        address = {"session_id": session}
        hook_env = dict(env, REX_SESSION=session, REX_BLOCK=block)
        payload = {"hook_event_name": "SessionStart", "source": "startup", "session_id": str(uuid4()),
                   "cwd": str(main), "session_title": title}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                       stdout=subprocess.DEVNULL, env=hook_env, check=True)
        agent = eventually(lambda: next((row for row in attention()["agents"] if row["title"] == title), None))
        def observed_position():
            attention()
            with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                return db.execute("SELECT window_position FROM agent_sessions WHERE id = ?",
                                  (agent["id"],)).fetchone()[0] == 1

        eventually(observed_position)
        rpc("block.close", {**address, "block_id": block})
        eventually(lambda: next((row for row in attention()["agents"]
                                 if row["id"] == agent["id"] and row["archived_at"]), None))
        try:
            result = request(f"/v1/agents/{agent['id']}/resume", post=True)
        except HTTPError as error:
            raise AssertionError(
                f"{provider} could not restore its window ({error.code}): {json.load(error)['message']}"
            ) from error
        assert result["session"] == session
        labels = [window["label"] for window in rpc("session.view", address)["windows"]]
        assert labels == ["Before", title, "After"], labels
        rpc("session.destroy", address)
    print("PASS Claude and Codex return to their previous window position when their space survives")

    for provider in ("claude", "codex"):
        title = f"Restart · {provider}"
        layout = {"block": {"flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "command": ["/bin/cat"]}}}
        created = rpc("session.create", {"label": title, "initial_windows": [
            {"window_label": name, "layout": layout} for name in ("Before", title, "After")
        ]})
        session = created["session_id"]
        block = created["initial_windows"][1]["block_ids"][0]
        address = {"session_id": session}
        conversation = str(uuid4())
        payload = {"hook_event_name": "SessionStart", "source": "startup", "session_id": conversation,
                   "cwd": str(main), "session_title": title}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                       stdout=subprocess.DEVNULL, env=dict(env, REX_SESSION=session, REX_BLOCK=block), check=True)
        agent = eventually(lambda: next((row for row in attention()["agents"] if row["title"] == title), None))
        # A session HQ didn't start, or started before its hooks changed, carries no current stamp.
        assert agent["outdated"], agent
        recovery = f"/v1/agents/{agent['id']}/recovery"
        assert request(recovery) == {"status": "missing"}
        if provider == "claude":
            transcript = Path(env["CLAUDE_CONFIG_DIR"]) / "projects" / "fixture" / f"{conversation}.jsonl"
            header = {"type": "user", "sessionId": conversation, "cwd": str(main)}
        else:
            transcript = Path(env["CODEX_HOME"]) / "sessions/2026/11/24" / f"rollout-test-{conversation}.jsonl"
            header = {"type": "session_meta", "payload": {"id": conversation, "cwd": str(main)}}
        transcript.parent.mkdir(parents=True, exist_ok=True)
        transcript.write_text(json.dumps(header).replace(conversation, str(uuid4())) + "\n")
        assert request(recovery) == {"status": "missing"}
        transcript.write_text(json.dumps(header) + "\n")
        assert request(recovery) == {"status": "verified"}
        transcript.unlink()
        eventually(lambda: attention() and sqlite3.connect(root / "hq" / "attention.sqlite3").execute(
            "SELECT window_position FROM agent_sessions WHERE id = ?", (agent["id"],)).fetchone()[0] == 1)
        rpc("block.close", {**address, "block_id": block})
        eventually(lambda: next((row for row in attention()["agents"]
                                 if row["id"] == agent["id"] and row["archived_at"]), None))
        before = set(root.glob(f"{provider}-*.json"))
        first = request(f"/v1/agents/{agent['id']}/resume", post=True)
        first_launch = eventually(lambda: set(root.glob(f"{provider}-*.json")) - before)
        old_pid = int(next(iter(first_launch)).stem.split("-")[1])
        resumed = eventually(lambda: next((row for row in attention()["agents"] if row["id"] == agent["id"]
                                           and row["archived_at"] is None), None))
        assert not resumed["outdated"], "a session HQ resumes runs the current hooks"
        pull = f"sample/alpha#{7 if provider == 'claude' else 8}"
        request(f"/v1/agents/{agent['id']}/pulls", post=True, payload={"pr": pull})
        hold = subprocess.check_output(
            host + ["ask", "Which release should we use?"],
            env=dict(env, REX_SESSION=first["session"], REX_BLOCK=first["block"]), text=True).strip()
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.execute("UPDATE agent_sessions SET launch_stamp = NULL WHERE id = ?", (agent["id"],))
            # A reply the user hasn't read yet.
            db.execute("""INSERT INTO agent_activity (agent, phase, revision, changed_at)
                          VALUES (?, 'done', 1, 0) ON CONFLICT(agent) DO UPDATE SET phase = 'done'""",
                       (agent["id"],))
        assert next(row for row in attention()["agents"] if row["id"] == agent["id"])["outdated"]

        before = set(root.glob(f"{provider}-*.json"))
        if provider == "claude":
            restarted = request(f"/v1/agents/{agent['id']}/restart", post=True)
        else:
            # From another terminal, as an agent restarting the user's other sessions would.
            restarted = json.loads(subprocess.check_output(
                host + ["restart", "--conversation", conversation], env=env, text=True))
        assert restarted["session"] == session and restarted["block"] != first["block"], restarted
        record = json.loads(next(iter(eventually(lambda: set(root.glob(f"{provider}-*.json")) - before))).read_text())
        assert record["argv"][1] == conversation and record["launch"], record
        if Path(pwd.getpwuid(os.getuid()).pw_shell).name == "zsh":
            assert str(login_marker) in record["path"].split(":"), (
                f"{provider} started without the user's login PATH: {record['path']}")
        try:
            os.kill(old_pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError(f"{provider}'s old process outlived its restart")
        # The provider reports its resume as it starts, as Claude and Codex do.
        subprocess.run(host + [f"{provider}-hook"], text=True, stdout=subprocess.DEVNULL, check=True,
                       input=json.dumps(dict(payload, source="resume")),
                       env=dict(env, REX_SESSION=restarted["session"], REX_BLOCK=restarted["block"],
                                COLLIE_HQ_LAUNCH=record["launch"]))
        after = next(row for row in attention()["agents"] if row["id"] == agent["id"])
        assert after["archived_at"] is None and not after["outdated"], after
        assert after["phase"] == "done", f"{provider} lost its unread reply in the restart: {after['phase']}"
        assert (after["session"], after["block"]) == (restarted["session"], restarted["block"])
        snapshot = attention()
        assert {"key": pull, "agent": agent["id"]} in snapshot["review_links"], snapshot["review_links"]
        kept = [question for question in snapshot["questions"] if question["id"] == hold]
        assert kept and kept[0]["block"] == restarted["block"], kept
        labels = [window["label"] for window in rpc("session.view", address)["windows"]]
        assert labels == ["Before", title, "After"], labels

        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.execute("""INSERT INTO agent_activity (agent, phase, revision, changed_at)
                          VALUES (?, 'working', 1, 0) ON CONFLICT(agent) DO UPDATE SET phase = 'working'""",
                       (agent["id"],))
        try:
            request(f"/v1/agents/{agent['id']}/restart", post=True)
        except HTTPError as error:
            assert error.code == 409 and "working" in json.load(error)["message"]
        else:
            raise AssertionError(f"{provider} restarted in the middle of a turn")
        rpc("session.destroy", address)
    print("PASS Claude and Codex restart in place between turns, keeping their PRs, questions and unread reply")

    for provider in ("claude", "codex"):
        title = f"Reused {provider} terminal"
        layout = {"block": {"flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "command": ["/bin/cat"]}}}
        created = rpc("session.create", {"label": title, "initial_windows": [{"layout": layout}]})
        session = created["session_id"]
        block = created["initial_windows"][0]["block_ids"][0]
        hook_env = dict(env, REX_SESSION=session, REX_BLOCK=block)
        first, second = str(uuid4()), str(uuid4())

        def cli(*args, payload=None):
            return subprocess.check_output(host + list(args), env=hook_env, cwd=work_dir, text=True,
                                           input=json.dumps(payload) if payload else None).strip()

        def hook(conversation, event, **attrs):
            cli(f"{provider}-hook", payload=dict(attrs, session_id=conversation,
                                                 cwd=str(work_dir), hook_event_name=event))

        def attached(kind, address=block):
            return [row for row in attention()[kind] if row["block"] == address]

        def report_body(report):
            with urlopen(f"{url}/reports/{report['id']}/index.html", timeout=5) as response:
                return response.read().decode()

        def publish(label):
            page = root / "conversation.html"
            page.write_text(f"<h1>{label}</h1>")
            cli("publish-report", str(page))

        def pins(*options):
            return {pin["id"]: pin for pin in json.loads(cli("pins", "--json", *options))}

        def refuse_answer(identifier, expected):
            result = subprocess.run(host + ["answer", identifier, "--answer", "Wrong target"],
                                    env=hook_env, cwd=work_dir, text=True, capture_output=True)
            assert result.returncode != 0 and expected in result.stderr

        plain_question = cli("ask", "Provisional request before registration", "--key", "plain-key", "--notify")
        plain_note = cli("fyi", "  Provisional\n update\t日本語\a ")
        hook(first, "SessionStart", source="startup", session_title=title + " A")
        assert [q["id"] for q in attached("questions")] == [plain_question]
        assert pins()[plain_note]["body"] == "Provisional update 日本語"
        request(f"/v1/questions/{plain_question}/resolve", post=True)
        with ThreadPoolExecutor(max_workers=4) as pool:
            decisions = set(pool.map(lambda _: cli("decided", "Keep the old route."), range(4)))
        decision, = decisions
        assert pins()[decision]["state"] == "logged"
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            db.execute("UPDATE task_notes SET created = ? WHERE id = ?", (int(time.time()) - 601, decision))
        later_decision = cli("decided", "Keep the old route.")
        assert later_decision != decision
        stable_note = cli("fyi", "The current plan", "--key", "brief-note")
        assert cli("fyi", "A retry with different text", "--key", "brief-note") == stable_note
        old_ask = cli("ask", "Which release should we use?")
        assert cli("ask", "Which release should we use?", "--notify") == old_ask
        assert [n["question"] for n in attention()["notifications"]].count(old_ask) == 1
        assert cli("answer", "last", "--answer", "Use the\n latest\tstable.") == old_ask
        assert cli("answer", old_ask, "--answer", "Use the latest stable.") == old_ask
        refuse_answer(old_ask, "already resolved")
        assert old_ask not in pins()
        assert pins("--all")[old_ask]["answer"] == "Use the latest stable."
        assert pins("--all")[old_ask]["state"] == "answered"
        assert not any(q["id"] == old_ask for q in attached("questions"))
        new_ask = cli("ask", "Which release should we use?")
        assert new_ask != old_ask
        assert cli("answer", new_ask) == new_ask
        first_question = cli("ask", "Question from A", "--key", "same-key", "--notify")
        assert set(pins("--all", "--limit", "1")) == {first_question}
        cli("wait", "Wait from A", "--until-cleared")
        publish("Report from A")
        first_wait, = attached("waits")
        first_report, = attached("reports")
        first_agent, = attached("agents")
        notes = first_agent["recent_notes"]
        history = first_agent["closed_requests"]
        assert [(entry["id"], entry["answer"]) for entry in history] == [
            (new_ask, ""), (old_ask, "Use the latest stable."), (plain_question, None),
        ]
        assert [note["id"] for note in notes] == [stable_note, later_decision, plain_note, decision]
        assert [note["kind"] for note in notes] == ["fyi", "decided", "fyi", "decided"]
        assert all(note["created"] > 0 for note in notes)

        hook(second, "SessionStart", source="clear" if provider == "claude" else "startup",
             session_title=title + " B")
        for kind in ("questions", "waits", "reports"):
            assert not attached(kind), f"{provider} B inherited A's {kind}"
        assert not pins("--all"), f"{provider} B inherited A's pin history"
        assert all(not row["recent_notes"] for row in attached("agents")), "Archived notes leaked to the reused terminal"
        assert all(not row["closed_requests"] for row in attached("agents")), "Old requests leaked to a new conversation"
        refuse_answer(first_question, "current conversation")
        second_note = cli("decided", "Keep the old route.")
        assert second_note != decision
        assert attention()["archived_waits"][first_agent["id"]] == {"note": "Wait from A", "ready": False}
        assert report_body(first_report) == "<h1>Report from A</h1>"
        for path in (f"/v1/questions/{first_question}/resolve", f"/v1/waits/{first_wait['id']}/clear"):
            try:
                request(path, post=True)
            except HTTPError as error:
                assert error.code == 409, error
            else:
                raise AssertionError(f"A's previous client could mutate parked state via {path}")
        try:
            request("/v1/waits", post=True, payload={
                "session": session, "block": block, "agent": first_agent["id"], "manual": True,
                "note": "Draft from the previous conversation",
            })
        except HTTPError as error:
            assert error.code == 409 and "changed conversations" in json.load(error)["message"]
        else:
            raise AssertionError(f"{provider} B accepted a stale wait draft from A")
        hook(first, "UserPromptSubmit", turn_id="late-a", prompt="late callback")
        hook(first, "PreToolUse", turn_id="late-a", tool_use_id="late-a",
             tool_name="AskUserQuestion" if provider == "claude" else "request_user_input",
             tool_input={"questions": [{"question": "Old callback from A?"}]})
        hook(first, "PermissionRequest", turn_id="late-a", tool_name="Bash",
             tool_input={"command": "printf old-fixture"})
        assert not attached("questions"), f"{provider} B received A's stale provider callback"
        second_question = cli("ask", "Question from B", "--key", "same-key", "--notify")
        second_agent, = [agent for agent in attached("agents") if agent["archived_at"] is None]
        assert [row["id"] for row in second_agent["recent_notes"]] == [second_note]
        request("/v1/waits", post=True, payload={
            "session": session, "block": block, "agent": second_agent["id"], "manual": True, "note": "Wait from B",
            "expected_wait": None,
        })
        publish("Report from B")
        second_wait, = attached("waits")
        second_report, = attached("reports")
        assert second_question != first_question and second_wait["id"] != first_wait["id"]
        assert second_report["id"] != first_report["id"]
        assert report_body(second_report) == "<h1>Report from B</h1>"
        assert report_body(first_report) == "<h1>Report from A</h1>"

        archived_first = next(agent for agent in attached("agents") if agent["id"] == first_agent["id"])
        archive_route = f"/v1/agents/{first_agent['id']}/archive-visibility"
        archived_at = archived_first["archived_at"]
        for path, timestamp in ((archive_route, archived_at - 1),
                                (f"/v1/agents/{second_agent['id']}/archive-visibility", archived_at)):
            try:
                request(path, post=True, payload={"hidden": True, "archived_at": timestamp})
            except HTTPError as error:
                assert error.code == 409
            else:
                raise AssertionError("A stale or live entry accepted an archive filter change")
        for _ in range(2):
            request(archive_route, post=True, payload={"hidden": True, "archived_at": archived_at})
        assert next(agent for agent in attached("agents") if agent["id"] == first_agent["id"])["archive_hidden"]
        assert not next(agent for agent in attached("agents") if agent["id"] == second_agent["id"])["archive_hidden"]
        assert report_body(first_report) == "<h1>Report from A</h1>"

        resume_address = request(f"/v1/agents/{first_agent['id']}/resume", post=True)
        resumed = resume_address["block"]
        eventually(lambda: attached("reports", resumed))
        assert first_agent["id"] not in attention()["archived_waits"]
        assert not next(agent for agent in attached("agents", resumed) if agent["id"] == first_agent["id"])["archive_hidden"]
        resumed_agent, = attached("agents", resumed)
        assert resumed_agent["recent_notes"] == notes
        assert resumed_agent["closed_requests"] == history
        assert [q["id"] for q in attached("questions", resumed)] == [first_question]
        assert [w["id"] for w in attached("waits", resumed)] == [first_wait["id"]]
        assert [r["id"] for r in attached("reports", resumed)] == [first_report["id"]]
        assert [q["id"] for q in attached("questions")] == [second_question]
        assert [w["id"] for w in attached("waits")] == [second_wait["id"]]
        assert [r["id"] for r in attached("reports")] == [second_report["id"]]
        assert set(pins()) == {second_note, second_question}
        hook_env = dict(env, REX_SESSION=resume_address["session"], REX_BLOCK=resumed)
        resumed_pins = pins("--all")
        assert {plain_note, decision, later_decision, stable_note, first_question, old_ask, new_ask} <= resumed_pins.keys()
        assert second_note not in resumed_pins and second_question not in resumed_pins
        print(f"PASS {provider} conversation reuse isolates and resumes its pins, waits and HTML")

    if binary:
        archive_count = 1200 if os.environ.get("COLLIE_TEST_LARGE_ARCHIVE") else 84
        shell = rpc("session.create", {"label": "Archive browse fixture", "initial_windows": [{
            "layout": {"block": {"flavor": "com.superlogical.terminal.shell",
                                 "options": {"shell": "none", "command": ["/bin/cat"]}}},
        }]})
        live_session = shell["session_id"]
        live_block = shell["initial_windows"][0]["block_ids"][0]
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            stamp = int(time.time())
            for index in range(archive_count):
                identity = uuid4().hex
                provider = ("claude", "codex")[index % 2]
                db.execute("""
                    INSERT INTO agent_sessions (id, provider, agent_id, session, block, title, cwd, archived_at)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                """, (identity, provider, str(uuid4()), f"session:{uuid4()}", f"block:{uuid4()}",
                      f"Archive scale fixture {index:02}", str(work_dir), stamp - index))
        proof = subprocess.run([str(binary), "--proof", "artifacts/archive-scale"], timeout=45, text=True,
                               capture_output=True, env=dict(proof_env, RUNE_PERF_WARN="1",
                               COLLIE_ARCHIVE_SCALE_PROOF=f"{identity},{archive_count},{live_session},{live_block}"))
        sys.stdout.write(proof.stdout)
        sys.stderr.write(proof.stderr)
        proof.check_returncode()
        assert not any("virtualized list" in line and " built " in line
                       for line in proof.stderr.splitlines()), "Archive built offscreen row controls"

    if binary and os.environ.get("COLLIE_TEST_LARGE_SIDEBAR"):
        first = None
        for index in range(54):
            provider = ("claude", "codex")[index % 2]
            label = f"Sidebar {'task' if index >= 20 else 'space'} {index:02d}"
            layout = {"block":{"flavor":"com.superlogical.terminal.shell",
                                "options":{"shell":"none", "command":["/bin/sh", "-c", "stty raw -echo; exec /bin/cat"]}}}
            created = rpc("session.create", {"label":label, "initial_windows":[{"layout":layout}]})
            session, block = created["session_id"], created["initial_windows"][0]["block_ids"][0]
            if first is None:
                first = (session, block)
            if index >= 20:
                hook_env = dict(env, REX_SESSION=session, REX_BLOCK=block)
                payload = {"session_id":str(uuid4()), "cwd":str(work_dir), "session_title":label,
                           "source":"startup", "turn_id":"fixture-turn"}
                hooks = ("SessionStart", "UserPromptSubmit") if index < 50 else ("SessionStart",)
                for event in hooks:
                    subprocess.run(host + [f"{provider}-hook"], env=hook_env, text=True,
                                   input=json.dumps(dict(payload, hook_event_name=event)),
                                   stdout=subprocess.DEVNULL, check=True)
                if index >= 50:
                    deadline = ["--until-cleared"] if index < 52 else ["--seconds", str((index - 51) * 1200)]
                    subprocess.run(host + ["wait", *deadline, f"Sidebar hold {index}"], env=hook_env, check=True)
        subprocess.run([str(binary), "--proof", "artifacts/large-command-sidebar"], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_LARGE_SIDEBAR_PROOF=",".join(first)))


def verify_scaled_archive(root, work, binary, env, proof_env, host, fixture, request, attention):
    count = 18_000
    finder_only = os.environ.get("COLLIE_TEST_ARCHIVE_ATTENTION") == "finder"
    rows = [(uuid4().hex, ("claude", "codex")[index % 2], str(uuid4()),
             f"session:{uuid4()}", f"block:{uuid4()}", f"Archive backlog fixture {index:05d}",
             str(work), 1700000000 + index) for index in range(count)]
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        db.executemany("""
            INSERT INTO agent_sessions (id, provider, agent_id, session, block, title, cwd, archived_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        """, rows)
        if not finder_only:
            db.executemany("INSERT INTO agent_archive_hidden (agent) VALUES (?)",
                           ((row[0],) for row in rows[2:]))
    deep = []
    for identifier, provider, conversation, _, block, _, _, archived_at in rows[:2]:
        title = f"Deep archive {provider.title()}"
        request(f"/v1/agents/{identifier}/name", post=True, payload={"name": title})
        if provider == "claude":
            path = Path(env["CLAUDE_CONFIG_DIR"]) / "projects" / "fixture" / f"{conversation}.jsonl"
            header = {"type": "user", "sessionId": conversation, "cwd": str(work)}
        else:
            path = Path(env["CODEX_HOME"]) / "sessions/2026/11/24" / f"rollout-fixture-{conversation}.jsonl"
            header = {"type": "session_meta", "payload": {"id": conversation, "cwd": str(work)}}
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(header) + "\n")
        deep.append({"id": identifier, "title": title, "provider": provider,
                     "archived_at": archived_at, "block": block})

    if finder_only:
        proof = dict(deep[-1], count=count, other=deep[0])
        subprocess.run([str(binary), "--proof", "artifacts/archive-finder"], check=True, timeout=60,
                       env=dict(proof_env, COLLIE_ARCHIVE_FINDER_PROOF=json.dumps(proof)))
        return

    def live():
        return request("/v1/attention?scope=live")

    def page(version, before=None):
        cursor = "" if before is None else f"&before={before}"
        return request(f"/v1/archive?version={version}{cursor}")

    legacy = attention()
    combined_size = len(json.dumps(legacy).encode())
    assert len(legacy["agents"]) == count + 2 and combined_size > 10 * 1024 * 1024
    del legacy
    initial = live()
    live_size = len(json.dumps(initial).encode())
    assert len(initial["agents"]) == 2 and live_size < 16_384 and "archived_waits" not in initial
    version = initial["archive_version"]
    first = page(version)
    assert len(first["agents"]) == 256 and first["next"] is not None
    assert all(entry["archive_hidden"] for entry in first["agents"])
    assert not {row["id"] for row in first["agents"]} & {entry["id"] for entry in deep}
    assert {row["id"] for row in first["agents"]}.isdisjoint(
        row["id"] for row in page(version, first["next"])["agents"])
    route = f"/v1/agents/{deep[0]['id']}/archive-visibility"
    request(route, post=True, payload={"archived_at": deep[0]["archived_at"], "hidden": True})
    assert live()["archive_version"] != version
    try:
        page(version, first["next"])
    except HTTPError as error:
        assert error.code == 409
    else:
        raise AssertionError("A stale archive cursor was accepted after a visibility change")
    request(route, post=True, payload={"archived_at": deep[0]["archived_at"], "hidden": False})
    version = live()["archive_version"]
    print(f"PASS {count} archived conversations take {combined_size} B on the legacy route and {live_size} B on live attention")

    def ask(provider):
        _, address = fixture[provider]
        scoped = dict(env, REX_SESSION=address["session"], REX_BLOCK=address["block"])
        return subprocess.check_output(host + ["ask", "--key", f"archive-scale-{provider}",
                                                f"New live {provider.title()} question."],
                                       text=True, env=scoped).strip()

    first_question = ask("claude")
    assert live()["archive_version"] == version, "A live question invalidated the archive"
    if binary is None:
        return
    profile = "archive-attention"
    if sys.platform == "darwin":
        config = Path(proof_env["HOME"]) / "Library/Application Support/Collie"
    else:
        config = Path(proof_env["XDG_CONFIG_HOME"]) / "collie"
    settings = config / "profiles" / profile / "command.json"
    settings.parent.mkdir(parents=True, exist_ok=True)
    settings.write_text(json.dumps({"task_order": [deep[0]["id"], deep[1]["block"]]}))
    gate = root / "archive-page"
    gate.touch()
    second = root / "archive-next-question"

    def ask_during_archive():
        eventually(gate.with_suffix(".ready").is_file)
        identifier = ask("codex")
        assert live()["archive_version"] == version
        second.write_text(identifier)

    proof = {"count": count, "question": first_question, "next_question": str(second),
             "ready": str(gate.with_suffix(".ready")), "release": str(gate.with_suffix(".release")),
             "archived": deep}
    with ThreadPoolExecutor(max_workers=1) as pool:
        added = pool.submit(ask_during_archive)
        try:
            subprocess.run([str(binary), "--profile", profile, "--proof", "artifacts/archive-attention"],
                           check=True, timeout=50,
                           env=dict(proof_env, COLLIE_ARCHIVE_ATTENTION_PROOF=json.dumps(proof)))
            added.result()
        finally:
            gate.unlink(missing_ok=True)

    for saved in deep:
        restored = next(agent for agent in live()["agents"] if agent["id"] == saved["id"])
        assert restored["title"] == saved["title"] and restored["provider"] == saved["provider"]
    order = json.loads(settings.read_text())["task_order"]
    ids = [saved["id"] for saved in deep]
    assert [key for key in order if key in ids] == ids, (order, ids)
    assert deep[1]["block"] not in order
    print("PASS two deep archived conversations relocate with the correct providers")
    print("PASS saved task order survives delayed archive loading and aliases the old block to the exact conversation")


if __name__ == "__main__":
    verify_reply_questions()
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-archive-")))
        verify_db_lifetime(root / "connection-lifetime")
        verify_attention_migration(root / "legacy-attention")
        verify_archived_fork_return(root / "fork-return")
        verify_early_question_ownership(root / "early-questions")
        run(root, binary, stack)
