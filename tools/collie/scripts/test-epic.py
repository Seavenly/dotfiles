#!/usr/bin/env python3
"""Exercise read-only Epic discovery, evidence, and navigation on disposable data."""
from contextlib import ExitStack
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from urllib.parse import parse_qs, urlsplit

import fixture_login
from hq_epic import Workspace, derive
from hq_epic_sources import GitHub, Jira, brief_pull
from hq_review import Review, agent_rows


def put(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(body, (dict, list)):
        body = json.dumps(body)
    path.write_text(body)


def hashes(root):
    return {path.relative_to(root): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in root.rglob("*") if path.is_file() and not path.is_symlink()}


def newest_record(root):
    key = "DUPLICATE-1"
    canonical = root / f"epic-{key}" / "epic.json"
    copy = root / "epic-resumed-copy" / "epic.json"
    put(canonical, {"epic": key, "title": "Original record", "stories": {"DUPLICATE-2": {}}})
    put(copy, {"epic": key, "title": "Resumed record", "stories": {"DUPLICATE-3": {}}})
    published = int(time.time()) * 1_000_000_000
    observed = [directory / "epic.json" for directory in root.glob("epic-*")]
    for index, path in enumerate(observed):
        stamp = published + (index + 1) * 100_000_000
        os.utime(path, ns=(stamp, stamp))
    workspace = Workspace(root=root)
    want = json.loads(observed[-1].read_text())
    [entry] = workspace.list([])["entries"]
    assert entry["title"] == want["title"], entry
    assert entry["updated"] == published // 1_000_000_000
    assert workspace.detail(key, [], {}, {})["stories"].keys() == want["stories"].keys()

    os.utime(canonical, ns=(published, published))
    os.utime(copy, ns=(published, published))
    [entry] = workspace.list([])["entries"]
    assert entry["title"] == "Original record", entry
    assert list(workspace.detail(key, [], {}, {})["stories"]) == ["DUPLICATE-2"]
    size = canonical.stat().st_size
    put(canonical, {"epic": key, "title": "Restored record", "stories": {"DUPLICATE-4": {}}})
    os.utime(canonical, ns=(published, published))
    assert canonical.stat().st_size == size
    [entry] = workspace.list([])["entries"]
    assert entry["title"] == "Restored record", entry
    assert list(workspace.detail(key, [], {}, {})["stories"]) == ["DUPLICATE-4"]
    print("PASS Epic uses the newest record within the same second, with a stable tie-break", flush=True)


def pure_model():
    data = {"stories": {
        "EPIC-2": {"jiraStatus": "Done", "pr": {"number": 10}},
        "EPIC-3": {"state": "built", "agentApproved": True, "pr": {"number": 11},
                   "blockedBy": {"EPIC-2": True}, "stackedOn": {"EPIC-2": "sha"}},
        "EPIC-4": {"state": "running", "agentApproved": True, "stackedOn": ["EPIC-3"]},
        "EPIC-5": {"state": "ready", "blockedBy": ["EPIC-4"]},
        "EPIC-6": {"state": "built", "reviewSlug": "local-lineage", "blockedBy": ["EPIC-4"]},
        "EPIC-7": {"label": "human-only", "needsHuman": {"why": "Check the migration"}},
        "EPIC-8": {"blockedBy": ["OTHER-1"]},
        "EPIC-11": {},
    }}
    pulls = {
        "example/repo#10": {"number": 10, "state": "MERGED"},
        "example/repo#11": {"number": 11, "state": "OPEN", "decision": "APPROVED"},
    }
    tracker = {"EPIC-9": {"title": "Tracker only", "category": "indeterminate"}}
    review = {"local-lineage": {"status": "waiting"}}
    outside = {"OTHER-1": {"title": "Outside blocker", "category": "done"}}
    model = derive(data, "example/repo", {"EPIC-4": {"slices": 5, "done": 2, "finished": False, "failing": False}},
                   pulls, review, tracker, outside)
    expected = {"EPIC-2": "done", "EPIC-3": "pr", "EPIC-4": "building", "EPIC-5": "blocked",
                "EPIC-6": "built", "EPIC-7": "you", "EPIC-8": "ready", "EPIC-9": "jira", "EPIC-11": "ready"}
    assert {key: story["status"] for key, story in model["stories"].items()} == expected
    assert model["waves"] == [
        ["EPIC-7", "EPIC-9", "EPIC-8", "EPIC-11", "EPIC-2"], ["EPIC-3"], ["EPIC-4"], ["EPIC-6", "EPIC-5"],
    ]
    assert model["stories"]["EPIC-4"]["words"] == "Slice 3 of 5"
    assert model["stories"]["EPIC-3"]["words"] == "#11 · approved"
    for evidence, words, problem in (
        ({"merge_state": "BLOCKED", "checks": "FAILURE"}, "Checks failing · #11", True),
        ({"merge_state": "DIRTY"}, "Conflict · #11", True),
        ({"merge_state": "BEHIND"}, "Base update required · #11", True),
        ({"merge_state": "CLEAN", "unresolved": 1}, "Unresolved threads · #11", True),
        ({"checks": "PENDING"}, "#11 · checks running", False),
    ):
        updated = {**pulls, "example/repo#11": {**pulls["example/repo#11"], **evidence}}
        story = derive(data, "example/repo", {}, updated, review)["stories"]["EPIC-3"]
        assert (story["status"], story["words"], story["evidence_problem"]) == ("pr", words, problem)
    assert {"source": "EPIC-3", "target": "EPIC-4", "stacked": True} in model["edges"]
    assert model["outside"] == [{"key": "OTHER-1", "title": "Outside blocker", "status": "", "done": True}]
    # A merged PR finishes a story only when the tracker agrees: a story reopened for its
    # live checks stays open, and the story it blocks keeps waiting.
    reopened = {"stories": {"EPIC-12": {"label": "human-gate", "state": "integrated", "pr": {"number": 12}},
                            "EPIC-13": {"pr": {"number": 13}},
                            "EPIC-14": {"blockedBy": ["EPIC-12"]}}}
    merged = {"example/repo#12": {"number": 12, "state": "MERGED"},
              "example/repo#13": {"number": 13, "state": "MERGED"}}
    open_tracker = {"EPIC-12": {"status": "In Progress", "category": "indeterminate", "labels": ["human-gate"]},
                    "EPIC-13": {"status": "In Review", "category": "indeterminate"},
                    "EPIC-14": {"status": "To Do", "category": "new"}}
    result = derive(reopened, "example/repo", {}, merged, {}, open_tracker)["stories"]
    assert (result["EPIC-12"]["status"], result["EPIC-12"]["words"]) == ("you", "Merged #12 · In Progress in tracker")
    assert (result["EPIC-13"]["status"], result["EPIC-13"]["words"]) == ("jira", "Merged #13 · In Review in tracker")
    assert (result["EPIC-14"]["status"], result["EPIC-14"]["words"]) == ("blocked", "Waits on EPIC-12 (needs you)")
    closed = derive(reopened, "example/repo", {}, merged, {},
                    {**open_tracker, "EPIC-12": {"status": "Done", "category": "done"}})["stories"]
    assert (closed["EPIC-12"]["status"], closed["EPIC-12"]["words"]) == ("done", "Merged #12")
    unknown = derive(reopened, "example/repo", {}, merged, {})["stories"]
    assert unknown["EPIC-13"]["status"] == "done", "without tracker evidence a merge still finishes a story"
    cyclic = {"stories": {"EPIC-2": {"blockedBy": ["EPIC-3"]}, "EPIC-3": {"blockedBy": ["EPIC-2"]}}}
    result = derive(cyclic, None, {}, {}, {})
    assert result["cycle"] and result["counts"]["blocked"] == 2
    print("PASS Epic status precedence, tracker-only stories, outside blockers, waves and cycles", flush=True)


def review_aliases():
    row = {"kind": "manifest", "base": "main", "branch": "topic", "worktree": "/x",
           "manifest": "/x/review.json", "health": "current", "slug": "fixture@topic/commits/abcdef0..baababa",
           "base_sha": "a" * 40, "head_sha": "b" * 40}
    review = SimpleNamespace(lock=threading.Lock(), by_repo={}, agent_reviews=agent_rows([row]))
    token = row["slug"]
    canonical = review.agent_reviews[0]["slug"]
    data = {"stories": {"EPIC-3": {"reviewSlug": token}, "EPIC-4": {"reviewSlug": canonical},
                        "EPIC-5": {"reviewSlug": token + " "}}}

    def stories():
        _, evidence = Review.epic_evidence(review)
        return derive(data, None, {}, {}, evidence)["stories"]

    result = stories()
    assert result["EPIC-3"]["review"]["slug"] == result["EPIC-4"]["review"]["slug"] == canonical
    assert result["EPIC-3"]["review"]["pinned_range"] == {"base": "a" * 40, "head": "b" * 40}
    assert result["EPIC-5"]["review"] is None
    for lifecycle, words in (
        ("review_ready", "In local review · ready to raise"),
        ("changes_requested", "Changes requested locally"),
        ("approved", "Approved locally · ready to raise"),
    ):
        review.agent_reviews = agent_rows([dict(row, lifecycle=lifecycle)])
        result = stories()["EPIC-3"]
        assert result["status"] == "built" and result["words"] == words, result
    review.agent_reviews = agent_rows([dict(row, lifecycle="changes_requested")])
    data["stories"]["EPIC-3"]["blockedBy"] = ["EPIC-5"]
    result = stories()["EPIC-3"]
    assert result["words"] == "Changes requested locally · waits on EPIC-5 (ready)", result
    review.agent_reviews = agent_rows([row, dict(row, manifest="/y/review.json")])
    result = stories()
    assert result["EPIC-3"]["review"] is None and result["EPIC-4"]["review"]["slug"] == canonical
    print("PASS Epic resolves exact review tokens without choosing between ambiguous registry rows", flush=True)


def thread_evidence():
    pull = {"number": 10, "title": "Disposable example", "state": "OPEN"}
    page = {"hasPreviousPage": False}
    valid = brief_pull(dict(pull, reviewThreads={"nodes": [{"isResolved": True}], "pageInfo": page}), "example/repo")
    missing = brief_pull(dict(pull, reviewThreads={"nodes": [], "pageInfo": {}}), "example/repo")
    malformed = brief_pull(dict(pull, reviewThreads={"nodes": [{"isResolved": 0}], "pageInfo": page}), "example/repo")
    assert valid["unresolved"] == 0 and valid["unresolved_partial"] is False
    assert missing["unresolved"] == malformed["unresolved"] == 0
    assert missing["unresolved_partial"] is malformed["unresolved_partial"] is True
    print("PASS Epic distinguishes a complete empty thread count from unavailable evidence", flush=True)


def pr_identity(root):
    record = root / "epic-CACHE-1" / "epic.json"
    workspace = Workspace(root=str(root), executable=lambda _: "gh")
    github = GitHub(lambda _: "gh")
    workspace.github.reader = github.read
    hold = threading.Event()
    failing = False

    def query(repo, owner, project, stories, deadline):
        if failing:
            assert hold.wait(3)
            raise ValueError("Fixture upstream unavailable")
        data = {"exact": {}}
        for index, (key, number) in enumerate(stories):
            title_matches = [{"number": 99, "title": f"{key}: Older association",
                              "state": "OPEN", "updatedAt": "2026-11-25"}] if number == 20 else []
            data[f"s{index}"] = {"nodes": title_matches}
            if number:
                data["exact"][f"p{index}"] = {
                    "number": number, "title": "PR without a story key", "state": "OPEN",
                    "files": {"nodes": [{"path": f"change-{number}.py", "additions": 1, "deletions": 0}]},
                }
        return {"data": data}

    github.query = query

    def write(number):
        put(record, {"epic": "CACHE-1", "repo": "fixture/project", "stories": {
            "CACHE-2": {"pr": {"number": number}},
            "CACHE-3": {"pr": {"number": 30}},
        }})

    def detail(force=False):
        return workspace.detail("CACHE-1", [], {}, {}, force)

    def settled():
        until = time.monotonic() + 4
        while time.monotonic() < until:
            value = detail()
            if not value["sources_pending"]:
                return value
            time.sleep(.02)
        raise AssertionError("The Epic evidence stayed pending")

    write(10)
    before = settled()["stories"]
    assert before["CACHE-2"]["pr"]["changed"][0]["path"] == "change-10.py"
    failing = True
    write(20)
    try:
        pending = detail()
        assert pending["sources_pending"]
        moved = pending["stories"]["CACHE-2"]
        assert moved["pr_key"] == "fixture/project#20" and moved["pr"] is None, moved
        assert pending["stories"]["CACHE-3"]["pr"] == before["CACHE-3"]["pr"]
    finally:
        hold.set()
    failed = settled()
    moved = failed["stories"]["CACHE-2"]
    assert moved["pr_key"] == "fixture/project#20" and moved["pr"] is None and failed["issues"], moved
    assert failed["stories"]["CACHE-3"]["pr"] == before["CACHE-3"]["pr"]
    failing = False
    detail(force=True)
    after = settled()["stories"]["CACHE-2"]
    assert after["pr_key"] == "fixture/project#20" and after["pr"]["changed"][0]["path"] == "change-20.py"
    print("PASS changing a recorded PR fences Epic evidence before, during, and after a provider failure", flush=True)


def jira_fixture(root):
    token = root / "fixture-jira-token"
    token.write_text("example-fixture-token")
    requests = []

    def item(key, title, state="To Do", category="new", links=None):
        return {"key": key, "fields": {"summary": title, "issuelinks": links or [], "labels": ["agent-auto"],
                                       "status": {"name": state, "statusCategory": {"key": category}}}}

    def serve(request, timeout):
        url = urlsplit(request.full_url)
        assert url.scheme == "https" and url.netloc == "fixture.atlassian.net"
        assert request.get_method() == "GET" and timeout > 0
        assert request.headers["Authorization"].startswith("Basic ")
        q = parse_qs(url.query)
        requests.append((url.path, q))
        if url.path.endswith("/EPIC-1"):
            data = {"fields": {"summary": "Tracker epic title"}}
        elif q["jql"][0].startswith("key in "):
            assert q["jql"] == ["key in (EPIC-8)"]
            data = {"issues": [item("EPIC-8", "Only recorded in workflow")]}
        elif q.get("nextPageToken") == ["cursor-next"]:
            data = {"issues": [item("EPIC-3", "Second tracker page", "In Progress", "indeterminate")]}
        else:
            assert q["jql"] == ["parent = EPIC-1 ORDER BY Rank ASC"]
            data = {"issues": [item("EPIC-2", "Cross-scope requirement", links=[
                {"type": {"name": "Blocks"}, "inwardIssue": item("OTHER-1", "Prerequisite", "Done", "done")},
                {"type": {"name": "Relates"}, "outwardIssue": item("OTHER-7", "Other work")},
            ])], "nextPageToken": "cursor-next"}
        return io.BytesIO(json.dumps(data).encode())

    reader = Jira("https://fixture.atlassian.net", "fixture@example.test", token, opener=serve)
    payload, warning = reader.read(("EPIC-1", ("EPIC-8",)), None)
    assert warning is None and len(requests) == 4
    assert payload["title"] == "Tracker epic title"
    assert set(payload["stories"]) == {"EPIC-2", "EPIC-3", "EPIC-8"}
    assert payload["stories"]["EPIC-2"]["blocked_by"] == ["OTHER-1"]
    assert payload["outside"]["OTHER-1"]["category"] == "done"
    assert "OTHER-7" not in payload["outside"]
    print("PASS Jira paging, explicit story keys, links and outside blocker evidence", flush=True)


def stop(process):
    process.terminate()
    process.wait(timeout=10)


def run(binary, artifacts, root, stack):
    home = root / "home"
    home.mkdir()
    env = dict(os.environ, HOME=str(home))
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    rex = shutil.which("rex")
    assert rex is not None, "This proof requires Rex"
    server = subprocess.Popen(
        [rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir", str(root / "rex"),
         "--config", str(config), "--restore=false"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env,
    )
    stack.callback(stop, server)
    deadline = time.monotonic() + 8
    while not socket.is_socket():
        assert time.monotonic() < deadline and server.poll() is None
        time.sleep(.03)
    fixture = subprocess.check_output(
        [rex, "--server", str(socket), "api", "call", "session.create", "-"],
        input=json.dumps({"label": "Epic workspace", "initial_windows": [{"layout": {"block": {
            "flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "cwd": str(root),
                "command": ["/bin/sh", "-c", "echo EPIC_HOLDER_READY; exec /bin/cat"]},
        }}}]}), text=True,
    )
    fixture = json.loads(fixture)
    session = fixture["session_id"]
    block = fixture["initial_windows"][0]["block_ids"][0]
    runs = root / "runs"
    alpha = runs / "epic-EPIC-1" / "epic.json"
    put(alpha, {"epic": "EPIC-1", "title": "Runtime API rollout", "repo": "fixture/app",
                "holder": {"session": "bg-job-d01c0ffe"}, "stories": {
        "EPIC-2": {"summary": "Pin the protocol baseline", "jiraStatus": "Done"},
        "EPIC-3": {"summary": "Handle reconnect while typing", "state": "running",
                   "stackedOn": {"EPIC-2": "sha"}, "runs": [{"runDir": "/other/location/run3"}]},
        "EPIC-4": {"summary": "Add hotkey telemetry", "state": "built", "blockedBy": ["EPIC-3"],
                   "pr": {"number": 72}, "reviewSlug": "local-finished"},
        "EPIC-5": {"summary": "Verify Gatekeeper on the Mac", "label": "human-only",
                   "needsHuman": "Double-check the signed build"},
        "EPIC-6": {"summary": "Verify a closed run", "runs": ["run6"]},
        "EPIC-7": {"summary": "Publish the compatibility notes", "reviewSlug": "fixture-review"},
        "EPIC-8": {"summary": "Accept the downstream rollout", "blockedBy": ["OTHER-9"]},
    }})
    old = int(time.time()) - 20 * 86400
    os.utime(alpha, (old, old))
    put(runs / "epic-BETA-1" / "epic.json",
        {"epic": "BETA-1", "title": "Background indexing", "stories": {"BETA-2": {"summary": "Index docs"}}})
    put(runs / "epic-BROKEN-1" / "epic.json", "{broken json")
    outside = root / "outside.json"
    put(outside, {"epic": "ESCAPE-1", "stories": {}})
    link = runs / "epic-ESCAPE-1" / "epic.json"
    link.parent.mkdir()
    link.symlink_to(outside)
    put(runs / "run3" / "out" / "plan.md", "## Slices\n### 1. Protocol\n### 2) Reconnect\n### 3. Verify\n## Followup\n### 4. Optional\n")
    put(runs / "run3" / "gate" / "ledger.json", [
        {"slice": "baseline", "kind": "suite", "exit": 0},
        {"slice": "s1", "kind": "suite", "exit": 0},
        {"slice": "s2", "kind": "suite", "exit": 1},
        {"slice": "s2", "kind": "suite", "exit": 0},
        {"slice": "s3", "kind": "check", "exit": 0},
        {"slice": "s3", "kind": "suite", "exit": 1},
    ])
    put(runs / "run6" / "out" / "report.md", "The run stopped before approval.\n")
    before = hashes(runs)
    fake_bin = root / "bin"
    fake_bin.mkdir()
    gh = fake_bin / "gh"
    mode = root / "provider-mode"
    mode.write_text("ready")
    gh.write_text(f"#!{sys.executable}\n" + r'''
import json, os, pathlib, re, sys, time
query = next((arg[6:] for arg in sys.argv if arg.startswith("query=")), "")
if sys.argv[1:4] == ["pr", "diff", "72"]:
    assert sys.argv[4:] == ["--repo", "fixture/app", "--color", "never"]
    for path in ("src/terminal/metrics.rs", "src/main.rs", "src/runtime/usage.rs",
                 "tests/metrics.rs", "docs/terminal.md"):
        print(f"diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}")
        print("@@ -1 +1 @@\n-before\n+after")
    sys.exit(0)
if "query CollieEpicPulls" not in query:
    sys.exit(17)
assert "--hostname" in sys.argv and sys.argv[sys.argv.index("--hostname") + 1] == "github.com"
assert os.environ["GH_PROMPT_DISABLED"] == "1"
assert "mergeStateStatus" in query and "hasPreviousPage" in query
mode = pathlib.Path(os.environ["EPIC_PROOF_MODE"]).read_text()
if mode == "failed":
    sys.exit(17)
if mode == "slow":
    time.sleep(1.2)
data = {"exact": {}}
for alias, key in re.findall(r'(s[0-9]+): search\(query:"repo:[^ ]+ is:pr in:title ([A-Z0-9-]+)', query):
    if key == "EPIC-2":
        data[alias] = {"nodes": [{"number": 10, "title": "EPIC-2: Pin baseline", "state": "MERGED"}]}
    elif key == "EPIC-4":
        data[alias] = {"nodes": [{"number": 80, "title": "EPIC-40: Different work", "state": "OPEN"}]}
        direct = "p" + alias[1:]
        assert f"{direct}: pullRequest(number:72)" in query
        data["exact"][direct] = {
            "number": 72, "title": "EPIC-4: Add metrics", "state": "OPEN", "isDraft": False,
            "reviewDecision": "APPROVED", "mergeable": "MERGEABLE", "mergeStateStatus": "BLOCKED",
            "baseRefName": "main",
            "additions": 18, "deletions": 2, "changedFiles": 5,
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE" if mode == "check-failure" else "SUCCESS"}}}]},
            "reviewThreads": {"nodes": [{"isResolved": True}, {"isResolved": False}],
                              "pageInfo": {"hasPreviousPage": True}},
            "files": {"nodes": [{"path": "src/terminal/metrics.rs", "additions": 12, "deletions": 1}]},
        }
    else:
        data[alias] = {"nodes": []}
print(json.dumps({"data": data}))
''')
    gh.chmod(0o700)
    tuicr = fake_bin / "tuicr"
    tuicr.write_text('#!/bin/sh\ncase "$1" in pr) exit 2 ;; esac\necho EPIC_LOCAL_TUICR_READY\nexec /bin/cat\n')
    tuicr.chmod(0o700)
    registry = shutil.which("tuicr-reviews")
    assert registry, "The local review registry CLI is required"
    projection = fake_bin / "tuicr-reviews"
    projection.write_text(f"#!{sys.executable}\n" + f"REGISTRY = {registry!r}\n" + '''
import json, subprocess, sys
args = sys.argv[1:]
if args == ["list", "--json"]:
    rows = json.loads(subprocess.check_output([REGISTRY, *args]))
    for row in rows:
        if row.get("branch") == "fixture-review":
            row["lifecycle"] = "changes_requested"
    print(json.dumps(rows))
else:
    raise SystemExit(subprocess.run([REGISTRY, *args]).returncode)
''')
    projection.chmod(0o700)
    env = dict(env, PATH=f"{fake_bin}:{env['PATH']}", REX_SERVER=str(socket),
               COLLIE_SOCKET=str(socket), COLLIE_HQ_STATE=str(root / "hq"),
               XDG_CONFIG_HOME=str(root / "config"), COLLIE_EPIC_ROOT=str(runs), EPIC_PROOF_MODE=str(mode),
               COLLIE_PROJECTS_DIR=str(root), GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull,
               TUICR_REVIEWS_FILE=str(root / "local-reviews.jsonl"))
    fixture_login.keep_path(env, Path(root) / "login-profile")
    worktree = root / "checkout"
    git = ["git", "-C", str(worktree), "-c", "user.name=Epic Fixture", "-c", "user.email=fixture@example.invalid"]
    worktree.mkdir()
    for args in (["init", "-qb", "fixture-base"], ["commit", "-qm", "Base", "--allow-empty"],
                 ["switch", "-q", "-c", "fixture-review"], ["commit", "-qm", "Review", "--allow-empty"]):
        subprocess.run(git + args, env=env, check=True)
    subprocess.run(["tuicr-reviews", "add", "--worktree", str(worktree), "--base", "fixture-base",
                    "--branch", "fixture-review", "--summary", "Epic local review fixture"],
                   env=env, check=True, stdout=subprocess.DEVNULL)
    host_script = Path(__file__).with_name("hq-host.py").resolve()
    serve = [sys.executable, str(host_script)]
    transport_test = binary and os.environ.get("COLLIE_TEST_EPIC_TRANSPORT")
    if transport_test:
        env["PYTHONPATH"] = str(host_script.parent)
        env["EPIC_TRANSPORT_FIXTURE"] = str(root)
        serve = [sys.executable, "-c", """
import os, runpy, sys, time
from pathlib import Path
from urllib.parse import urlsplit

root = Path(os.environ["EPIC_TRANSPORT_FIXTURE"])
host = runpy.run_path(sys.argv.pop(1), run_name="epic_fixture")
get = host["Handler"].do_GET
def setting(path):
    try:
        return path.read_text().strip()
    except FileNotFoundError:
        return ""
def controlled_get(self):
    route = {"/v1/epics": "index", "/v1/epics/detail": "detail"}.get(urlsplit(self.path).path)
    if route:
        gate = root / f"epic-{route}-response"
        if setting(gate) == "hold":
            (root / f"epic-{route}-held").touch()
            deadline = time.monotonic() + 6
            while setting(gate) == "hold" and time.monotonic() < deadline:
                time.sleep(.02)
        if setting(gate) == "fail":
            self.send_json({"message": f"Fixture {route} unavailable"}, status=503)
            return
    get(self)
host["Handler"].do_GET = controlled_get
host["main"]()
""", str(host_script)]
    host = subprocess.Popen([*serve, "serve", "--port", "0"],
                            stdout=subprocess.PIPE, text=True, env=env)
    stack.callback(stop, host)
    origin = "http://" + host.stdout.readline().split()[-1]
    token_path = root / "hq" / "token"
    token = token_path.read_text().strip()
    holder_provider = os.environ.get("COLLIE_EPIC_HOLDER_PROVIDER", "claude")
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        db.execute("""
            INSERT INTO agent_sessions (id,provider,agent_id,session,block,title,cwd)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        """, ("db" * 16, holder_provider, "d01c0ffe-d0ac-4f3f-bff1-b4f14a3d13cd",
              session, block, "Runtime rollout", str(root)))
        db.execute("""
            INSERT INTO questions (id,agent,session,block,event_key,body,created)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        """, ("be" * 16, "db" * 16, session, block, "epic-holder-fixture", "Include the fallback in this rollout?",
              int(time.time())))
        db.execute("""
            INSERT INTO questions (id,agent,session,block,event_key,body,created)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        """, ("ad" * 16, "db" * 16, session, block, "epic-older-request", "Check the prior branch name.",
              int(time.time()) - 300))
        db.execute("""
            INSERT INTO questions (id,agent,session,block,event_key,body,created)
            VALUES (?, ?, ?, ?, ?, ?, ?)
        """, ("ac" * 16, "db" * 16, session, block, "epic-middle-request", "Confirm the compatibility check.",
              int(time.time()) - 150))

    def get(path, authenticated=True):
        headers = {"Authorization": "Bearer " + token} if authenticated else {}
        with urlopen(Request(origin + path, headers=headers), timeout=6) as response:
            return json.load(response)

    if transport_test:
        subprocess.run([str(binary), "--profile", "epic-transport", "--proof", str(artifacts)],
                       env=dict(env, COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
                                COLLIE_EPIC_PROOF="transport"),
                       check=True, timeout=30)
        return

    if binary and os.environ.get("COLLIE_TEST_EPIC_SCALE") == "1":
        stories = {}
        for number in range(2, 502):
            story = {"summary": f"Dependency graph fixture story {number:03}"}
            if number >= 52:
                story["blockedBy"] = [f"SCALE-{number - 50}"]
            stories[f"SCALE-{number}"] = story
        put(runs / "epic-SCALE-1" / "epic.json", {
            "epic": "SCALE-1", "title": "Large dependency graph", "stories": stories,
        })
        expected = hashes(runs)
        subprocess.run([str(binary), "--profile", "epic-scale", "--proof", str(artifacts)],
                       env=dict(env, COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
                                COLLIE_EPIC_PROOF="scale"), check=True, timeout=60)
        assert hashes(runs) == expected
        return

    if binary and os.environ.get("COLLIE_TEST_EPIC_INDEX_SCALE") == "1":
        stamp = int(time.time())
        for number in range(1, 321):
            key = f"INDEX-{number}"
            record = runs / f"epic-{key}" / "epic.json"
            put(record, {"epic": key, "title": f"Workspace {number:03} browser polish",
                         "stories": {"INDEX-1000": {"summary": f"Review workspace {number}"}}})
            os.utime(record, (stamp, stamp))
        expected = hashes(runs)
        subprocess.run([str(binary), "--profile", "epic-index-scale", "--proof", str(artifacts)],
                       env=dict(env, COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
                                COLLIE_EPIC_PROOF="index-scale"), check=True, timeout=45)
        assert hashes(runs) == expected
        return

    leader_review = os.environ.get("COLLIE_TEST_EPIC_LEADER_REVIEW") == "1"
    if leader_review:
        link = Request(
            origin + f"/v1/agents/{'db' * 16}/pulls",
            data=json.dumps({"pr": "fixture/app#72"}).encode(),
            headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"},
        )
        with urlopen(link, timeout=6) as response:
            assert response.status == 200

    try:
        get("/v1/epics", False)
    except HTTPError as error:
        assert error.code == 404
    else:
        raise AssertionError("Epic discovery must require HQ authentication")
    listing = get("/v1/epics")["entries"]
    assert [entry["key"] for entry in listing] == ["BETA-1", "EPIC-1"]
    assert listing[1]["holder"]["agent"] == "db" * 16
    assert listing[1]["holder"]["block"] == block
    assert listing[1]["holder"]["provider"] == holder_provider
    detail = get("/v1/epics/detail?key=EPIC-1")
    assert detail["stories"]["EPIC-3"]["run"] == {
        "id": "run3", "done": 2, "slices": 3, "failing": True, "finished": False,
    }
    assert detail["stories"]["EPIC-4"]["pr_key"] == "fixture/app#72"
    assert detail["stories"]["EPIC-6"]["status"] == "stuck"
    assert detail["outside"][0]["key"] == "OTHER-9"
    assert detail["counts"]["done"] == 1
    print("PASS Epic authenticated discovery, held older runs, independent sources and bounded paths", flush=True)

    report = runs / "run6" / "out" / "report.md"
    ledger = runs / "run3" / "gate" / "ledger.json"
    run_report = runs / "run3" / "out" / "report.md"
    original_report, original_ledger = report.read_bytes(), ledger.read_bytes()
    try:
        report.write_bytes(b"x" * (2 * 1024 * 1024 + 1))
        large = get("/v1/epics/detail?key=EPIC-1")
        assert large["stories"]["EPIC-6"]["status"] == "stuck", large["stories"]["EPIC-6"]
        ledger.write_text("{broken json")
        active = get("/v1/epics/detail?key=EPIC-1")
        story = active["stories"]["EPIC-3"]
        assert story["status"] == "building" and story["run"]["unavailable"], story
        assert "EPIC-3 run evidence is unavailable" in active["issues"]
        if binary:
            proof_env = dict(env, COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path),
                             COLLIE_EPIC_PROOF="evidence")
            proof = [str(binary), "--proof", str(artifacts)]
            if sys.platform != "darwin":
                proof.extend(["--profile", "epic-evidence-proof"])
            subprocess.run(proof, env=proof_env, check=True, timeout=30)
        run_report.write_text("Run finished before approval.\n")
        closed = get("/v1/epics/detail?key=EPIC-1")["stories"]["EPIC-3"]
        assert closed["status"] == "stuck" and closed["run"]["finished"], closed
        run_report.unlink()
        ledger.unlink()
        plan = runs / "run3" / "out" / "plan.md"
        saved_plan = plan.read_bytes()
        try:
            plan.unlink()
            missing = get("/v1/epics/detail?key=EPIC-1")["stories"]["EPIC-3"]
            assert missing["status"] == "building" and "unavailable" in missing["words"], missing
        finally:
            plan.write_bytes(saved_plan)
    finally:
        report.write_bytes(original_report)
        ledger.write_bytes(original_ledger)
        run_report.unlink(missing_ok=True)
    print("PASS Epic preserves finished and running status with large, damaged or missing records", flush=True)

    deadline = time.monotonic() + 5
    while not (local := get("/v1/review")["agent_reviews"]):
        assert time.monotonic() < deadline, "Local review registry did not settle"
        time.sleep(.05)
    assert len(local) == 1 and local[0]["token"] == "fixture-review" and local[0]["health"] == "current"
    linked = get("/v1/epics/detail?key=EPIC-1")["stories"]["EPIC-7"]
    assert linked["review_slug"] == local[0]["token"] and linked["review"]["slug"] == local[0]["slug"]
    assert linked["status"] == "built" and linked["words"] == "Changes requested locally"

    def settled(key="EPIC-1"):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            model = get(f"/v1/epics/detail?key={key}")
            if not model["sources_pending"]:
                return model
            time.sleep(.05)
        raise AssertionError("Provider did not finish reading evidence")

    observed = settled()
    assert observed["stories"]["EPIC-2"]["words"] == "Merged #10"
    assert observed["stories"]["EPIC-4"]["status"] == "pr"
    assert observed["stories"]["EPIC-4"]["words"] == "Merge blocked · #72"
    assert observed["stories"]["EPIC-4"]["evidence_problem"]
    pr = observed["stories"]["EPIC-4"]["pr"]
    assert pr["checks"] == "SUCCESS" and pr["unresolved"] == 1 and pr["file_count"] == 5
    assert pr["merge_state"] == "BLOCKED" and pr["unresolved_partial"] is True
    assert pr["changed"] == [{"path": "src/terminal/metrics.rs", "added": 12, "removed": 1}]
    mode.write_text("failed")
    get("/v1/epics/detail?key=EPIC-1&force=1")
    stale = settled()
    assert any("GitHub" in error for error in stale["issues"])
    assert stale["stories"]["EPIC-4"]["pr"] == pr
    mode.write_text("slow")
    start = time.monotonic()
    reading = get("/v1/epics/detail?key=EPIC-1&force=1")
    other = get("/v1/epics/detail?key=BETA-1")
    assert time.monotonic() - start < .85, "A slow provider blocked unrelated Epic reads"
    assert reading["sources_pending"] and other["key"] == "BETA-1"
    assert not settled()["issues"]
    print("PASS GitHub matches exact and title-linked PRs, retains prior evidence on failure and reads in the background", flush=True)
    if binary:
        env.update(COLLIE_HQ_URL=origin, COLLIE_HQ_TOKEN_FILE=str(token_path), COLLIE_EPIC_PROOF="1")
        proof = [str(binary), "--proof", str(artifacts)]
        if os.environ.get("COLLIE_TEST_EPIC_PHONE"):
            subprocess.run(proof + ["--profile", "epic-phone"],
                           env=dict(env, COLLIE_EPIC_PROOF="phone"), check=True, timeout=35)
            assert hashes(runs) == before
            return
        if os.environ.get("COLLIE_TEST_EPIC_SEVERITY"):
            mode.write_text("check-failure")
            get("/v1/epics/detail?key=EPIC-1&force=1")
            failed = settled()["stories"]["EPIC-4"]
            assert failed["pr"]["checks"] == "FAILURE" and failed["status"] == "pr"
            subprocess.run(proof + ["--profile", "epic-severity"],
                           env=dict(env, COLLIE_EPIC_PROOF="failure-cues"), check=True, timeout=35)
            mode.write_text("ready")
            get("/v1/epics/detail?key=EPIC-1&force=1")
            assert settled()["stories"]["EPIC-4"]["pr"]["checks"] == "SUCCESS"
        if os.environ.get("COLLIE_TEST_EPIC_OUTSIDE_LINK"):
            subprocess.run(proof + ["--profile", "epic-outside-link"],
                           env=dict(env, COLLIE_EPIC_PROOF="outside-link"), check=True, timeout=35)
        if sys.platform == "darwin":
            subprocess.run(proof, env=env, check=True, timeout=45)
        else:
            proof.extend(["--profile", "epic-proof"])
            subprocess.run(proof, env=env, check=True, timeout=45)
            if not leader_review:
                subprocess.run(proof, env=dict(env, COLLIE_EPIC_PROOF="reopen"), check=True, timeout=20)
    if binary and os.environ.get("COLLIE_TEST_EPIC_OWNER"):
        original = {"session": session, "block": block}
        layout = {"block": {"label": "Relocated Epic driver", "flavor": "com.superlogical.terminal.shell",
                            "options": {"shell": "none", "command": ["/bin/cat"], "cwd": str(root)}}}
        created = subprocess.check_output(
            [rex, "--server", str(socket), "api", "call", "session.create", "-"],
            input=json.dumps({"label":"Relocated Epic driver", "initial_windows":[{"layout": layout}]}),
            text=True, env=env,
        )
        created = json.loads(created)
        relocated = {"session": created["session_id"], "block": created["initial_windows"][0]["block_ids"][0]}
        gate = root / "epic-driver-address"
        fixture = {"original": original, "relocated": relocated, "gate": str(gate)}
        owner_proof = subprocess.Popen(
            [str(binary), "--profile", "epic-owner", "--proof", str(artifacts)], env=dict(
                env, COLLIE_EPIC_PROOF="holder-owner", COLLIE_EPIC_OWNER_FIXTURE=json.dumps(fixture),
            ),
        )
        def reached(phase):
            deadline = time.monotonic() + 12
            while not gate.with_suffix(phase).is_file():
                assert owner_proof.poll() is None and time.monotonic() < deadline, f"Epic did not reach {phase}"
                time.sleep(.04)

        def bind(provider, conversation, target, title):
            subprocess.run([sys.executable, str(Path(__file__).with_name("hq-host.py")), f"{provider}-hook"],
                           env=dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"]),
                           input=json.dumps({"hook_event_name":"SessionStart", "source":"startup",
                                             "session_id": conversation, "session_title": title, "cwd": str(root)}),
                           text=True, check=True, stdout=subprocess.DEVNULL)
        try:
            reached(".opened")
            replacement = "codex" if holder_provider == "claude" else "claude"
            bind(replacement, "79a7997e-3eb3-4b7e-a30b-cdf4529f3552", original, "Different Epic task")
            reached(".detached")
            bind(holder_provider, "d01c0ffe-d0ac-4f3f-bff1-b4f14a3d13cd", relocated, "Runtime rollout")
            assert owner_proof.wait(timeout=15) == 0
        finally:
            stop(owner_proof)
    assert hashes(runs) == before
    print("PASS Epic reads leave all run files byte-identical", flush=True)


if __name__ == "__main__":
    pure_model()
    review_aliases()
    thread_evidence()
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else None
    artifacts = Path(sys.argv[2]) if len(sys.argv) > 2 else Path("artifacts/epic")
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-epic-")))
        os.environ["XDG_CONFIG_HOME"] = str(root / "config")
        os.environ.pop("COLLIE_EPIC_JIRA_URL", None)
        newest_record(root / "duplicate-records")
        pr_identity(root / "cache-identity")
        jira_fixture(root)
        run(binary, artifacts, root, stack)
