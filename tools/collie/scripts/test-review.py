#!/usr/bin/env python3
"""Drive the Collie Review UI with a disposable Rex, local Git and provider fixtures."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, suppress
from datetime import datetime, timedelta, timezone
import asyncio
import base64
from html import escape
import json
import os
from pathlib import Path
import runpy
import shutil
import signal
import socketserver
import sqlite3
import subprocess
import sys
import tempfile
from threading import Event, Thread
import time
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import Request, urlopen
from uuid import uuid4

import fixture_login
from fixture_host import fixture_host
from hq_review import read_command
from hq_wait import Pull as WatchedPull, reference as wait_reference, result as wait_result
from terminal_mouse_fixture import write_receiver

GH = '''
import json, os, re, sys, time
from pathlib import Path
root = Path(os.environ["REVIEW_FIXTURE"])
args = sys.argv[1:]

def activity_fixture(payload):
    connection = (payload.get("data") or {}).get("search")
    if connection is not None:
        connection.setdefault("pageInfo", {"hasNextPage": False})
    print(json.dumps(payload))

if args[:2] == ["api","graphql"]:
    bot_operation = next((name for name in ["CollieBotTimeline", "CollieBotApprovals"]
                          if any(f"query {name}" in arg for arg in args)), None)
    if bot_operation:
        query = next(arg for arg in args if arg.startswith("query="))
        numbers = re.findall(r'p(\\d+): pullRequest\\(number: \\d+\\)', query)
        fields = dict(arg.split("=", 1) for arg in args if "=" in arg and not arg.startswith("query="))
        name = fields["owner"] + "/" + fields["name"]
        with (root / "review-bot-requests").open("a") as log:
            print(json.dumps([name, bot_operation, list(map(int, numbers))]), file=log)
        data = json.loads((root / f"{bot_operation}.json").read_text())
        repository = {"nameWithOwner": name, **{f"p{number}": data.get(number) for number in numbers}}
        print(json.dumps({"data": {"repository": repository}, "errors": [{"message": "Partial fixture"}]}))
        sys.exit(1)
    if any("query CollieWatchedPulls" in arg for arg in args):
        queries = (root / "watched-pulls.json")
        if not queries.exists():
            sys.exit(1)
        data = json.loads(queries.read_text())
        if (root / "pause-watch").exists() and data.get("sample/alpha#2", {}).get("merged"):
            (root / "watch-read-started").touch()
            deadline = time.monotonic() + 6
            while (root / "pause-watch").exists() and time.monotonic() < deadline:
                time.sleep(.05)
        query = args[-1]
        keys = re.findall(r'(p\\d+): repository\\(owner: "([^"]+)", name: "([^"]+)"\\) \\{ pullRequest\\(number: (\\d+)\\)', query)
        output = {alias: {"pullRequest": data.get(f"{owner}/{repo}#{number}")}
                  for alias, owner, repo, number in keys}
        print(json.dumps({"data": output, "errors": [{"message": "Missing PR"}]}))
        sys.exit(1)
    elif any("query CollieReviewDiscussion" in arg for arg in args):
        if "number=2" in args:
            fixture = root / "my-discussion.json"
            if fixture.exists():
                print(fixture.read_text())
            else:
                print(json.dumps({"errors":[{"message":"Discussion fixture unavailable"}]}))
        else:
            print((root / "discussion.json").read_text())
    elif any("query CollieReviewThreadComments" in arg for arg in args):
        fields = dict(arg.split("=", 1) for arg in args if "=" in arg and not arg.startswith("query="))
        threads = json.loads((root / "my-discussion-pages.json").read_text())
        pages = {}
        for field, identifier in fields.items():
            if not field.startswith("thread"):
                continue
            alias = field.removeprefix("thread")
            start = int(fields.get("cursor" + alias, "0"))
            if start and (root / "fail-discussion-page").exists():
                sys.exit(1)
            comments = threads[identifier]
            page_size = 30 if (root / "wide-discussion").exists() else 4
            end = min(start + page_size, len(comments))
            pages["t" + alias] = {"id": identifier, "comments": {
                "totalCount": len(comments), "nodes": comments[start:end],
                "pageInfo": {"hasNextPage": end < len(comments), "endCursor": str(end)},
            }}
        print(json.dumps({"data": pages}))
    elif any("query CollieBranchPulls" in arg for arg in args):
        (root / "branch-lookup-started").touch()
        deadline = time.monotonic() + 5
        while (root / "hold-branch-lookup").exists() and time.monotonic() < deadline:
            time.sleep(.03)
        fields = dict(arg.split("=", 1) for arg in args if "=" in arg and not arg.startswith("query="))
        assert fields["owner"] == "example" and fields["name"] == "fork"
        assert fields["upOwner"] == "sample" and fields["upName"] == "alpha"
        assert fields["includeUpstream"] == "true"
        print((root / "branch-pulls.json").read_text())
    elif any(arg.startswith("search=repo:sample/alpha ") and " author:dev " in arg for arg in args):
        activity_fixture(json.loads((root / "my-feedback.json").read_text()))
    elif not any(arg.startswith("search=repo:sample/beta ") for arg in args):
        activity_fixture({"data":{"search":{"nodes":[]}}})
    elif (root / "rereview-failure").exists():
        print(json.dumps({"errors":[{"message":"Fixture unavailable"}]}))
    else:
        payload = json.loads((root / "rereview.json").read_text())
        query = next(arg[6:] for arg in args if arg.startswith("query="))
        if "viewerReview: reviews(" in query:
            assert "viewer=dev" in args and "author: $viewer" in query
        else:
            for entry in payload["data"]["search"]["nodes"]:
                entry.pop("viewerReview", None)
        activity_fixture(payload)
elif args[:1] == ["api"]:
    if args[-1].startswith("repos/"):
        sys.exit(1)
    with (root / "github-account-requests").open("a") as log:
        print("user", file=log)
    print(json.dumps({"login":"dev"}))
elif args[:2] == ["pr","list"]:
    repo = args[args.index("--repo") + 1]
    search = args[args.index("--search") + 1]
    if "review:approved" in search and (root / "bot-only-search.json").exists():
        with (root / "review-bot-searches").open("a") as log:
            print(json.dumps([repo, search]), file=log)
        print((root / "bot-only-search.json").read_text())
    elif repo == "sample/alpha" and search.startswith("review-requested:dev ") and (root / "limit-direct-search").exists():
        limit = int(args[args.index("--limit") + 1])
        print(json.dumps([{
            "number": number, "title": f"Paginated request {number}", "author": {"login": "teammate"},
            "isDraft": False, "reviewDecision": "REVIEW_REQUIRED", "reviewRequests": [{"login": "dev"}],
            "assignees": [], "labels": [], "updatedAt": "2026-02-04T12:00:00Z",
        } for number in list(range(101, 252))[:limit]]))
    elif repo.startswith("scale/"):
        group = repo.split("/")[1].removeprefix("repo")
        numbers = range(1, 51)
        print(json.dumps([{
            "number": number,
            "title": f"Unique last queue item {group}" if number == 50 else f"Review work item {group}/{number}",
            "author": {"login":"team-member"}, "isDraft": False, "reviewDecision":"REVIEW_REQUIRED",
            "reviewRequests": [{"login":"dev"}], "assignees": [], "labels": [{"name":"perf"}],
            "updatedAt": "2026-02-04T12:00:00Z",
        } for number in numbers]))
    elif repo == "sample/alpha" and (root / "failure").exists():
        sys.exit(1)
    else:
        print((root / f"{repo.split('/')[1]}.json").read_text())
elif args[:2] == ["pr","view"]:
    number = int(args[2])
    if number in (9, 99) or (number == 1 and (root / "overview-refresh-fails").exists()):
        sys.exit(1)
    lint = "SUCCESS" if number == 1 and (root / "overview-refresh-fixed").exists() else "FAILURE"
    if number == 1 and lint == "FAILURE" and (root / "overview-hold-old").exists():
        (root / "overview-old-started").touch()
        until = time.monotonic() + 6
        while not (root / "overview-release-old").exists() and time.monotonic() < until:
            time.sleep(.03)
    closed = (root / f"closed-pull-{number}").exists()
    theme_body = root / "theme-overview.md"
    print(json.dumps({
        "number": number, "title": "Review fixture overview", "author": {"login":"teammate"},
        "isDraft": number == 2, "state": "CLOSED" if closed else "OPEN",
        "reviewDecision":"REVIEW_REQUIRED",
        "mergeable": "CONFLICTING", "headRefName":"fixture-feature", "baseRefName":"fixture-base",
        "additions": 24002, "deletions": 2, "changedFiles": 5,
        "labels": [{"name":"Perf", "color":"0E8A16"}, {"name":"Risk", "color":"bad hex"}],
        "statusCheckRollup": [
            {"name":"fmt","status":"COMPLETED","conclusion":"SUCCESS"},
            {"name":"build","status":"IN_PROGRESS","conclusion":""},
            {"context":"lint","state":lint},
            {"name":"lint","status":"COMPLETED","conclusion":"SUCCESS"}
        ],
        "body": (theme_body.read_text() if theme_body.exists()
                 else "<!--hidden template--> Use a bounded cache for prepared statements."),
    }))
elif args[:2] == ["pr","diff"]:
    number = int(args[2])
    if (root / "track-patch-requests").exists():
        with (root / "patch-requests").open("a") as log:
            print(number, file=log)
    if number == 1 and (root / "fail-patch-refresh").exists():
        sys.exit(1)
    if number in (1, 2):
        pending = root / "hold-patch-refresh"
        if pending.exists():
            (root / "patch-refresh-started").touch()
            deadline = time.monotonic() + 7
            while pending.exists() and time.monotonic() < deadline:
                time.sleep(.04)
            (root / "patch-refresh-finished").touch()
    if number == 1:
        isolated = root / "earlier-pr-only.diff"
        if isolated.exists():
            sys.stdout.buffer.write(isolated.read_bytes())
            sys.exit(0)
    if number == 3 and (root / "slow-diff").exists():
        time.sleep(6)
    if number == 9:
        sys.exit(1)
    if number == 8:
        sys.stdout.write("+" * (8 * 1024 * 1024 + 1))
    elif number == 7:
        print("diff --git a/bad b/bad\\n@@ -1,4 +1,4 @@\\n-only")
    elif number == 10:
        sys.stdout.buffer.write((root / "many.diff").read_bytes())
    else:
        sys.stdout.buffer.write((root / "fixture.diff").read_bytes())
else:
    sys.exit("Unexpected GitHub fixture arguments")
'''

TUICR = '''
import json, os, sys, time
from pathlib import Path
root = Path(os.environ["REVIEW_FIXTURE"])
if sys.argv[1:] == ["review","list","--all"]:
    if (root / "broken-saved-registry").exists():
        print("Fixture registry returned non-JSON output.")
        sys.exit(0)
    entries = [{"kind":"pr","slug":"gh:sample/alpha/pr/1","active":False}]
    if os.environ.get("COLLIE_TEST_REVIEW_FEED_SOURCES"):
        entries.append({"kind":"pr", "slug":"gh:sample/a-very-long-repository-name-for-review/pr/23821","active":False})
    if (root / "saved-first-review").exists():
        entries.append({"kind":"pr","slug":"gh:sample/alpha/pr/7","active":False})
    print(json.dumps(entries))
elif sys.argv[1:3] == ["review", "comments"]:
    assert sys.argv[3:] == ["--repo", str(root / "git"), "--session",
                            (root / "pinned-tuicr-session").read_text()]
    print((root / "pinned-tuicr-comments.json").read_text())
elif (len(sys.argv) == 4 and sys.argv[1] == "pr" and sys.argv[3] == "--no-update-check"
      and sys.argv[2] in ("sample/alpha#1", "sample/alpha#2", "sample/alpha#7", "sample/alpha#17")):
    number = sys.argv[2].rsplit("#", 1)[1]
    (root / f"tuicr-cwd-{number}").write_text(os.getcwd())
    mouse = root / "mouse-fixture.py"
    if mouse.is_file():
        os.execv(sys.executable, [sys.executable, str(mouse), str(root / "mouse-tuicr"),
                                  "TUICR REVIEW FIXTURE"])
    if (root / "scrollbar-history").is_file():
        for i in range(160):
            print(f"tuicr history {i:03d}")
    print("TUICR REVIEW FIXTURE" if number == "1" else f"FIRST REVIEW #{number}", flush=True)
    if (root / "review-cursor").is_file():
        print("\\x1b[?25h\\x1b[5 q", end="", flush=True)
    if number == "1":
        print("\\x1b]8;;https://example.test/collie-review\\x07Review fixture link\\x1b]8;;\\x07", flush=True)
    if (root / "tuicr-touch-input").exists():
        import tty
        tty.setraw(sys.stdin.fileno())
        print("TUICR_TOUCH_READY\\r", flush=True)
        with (root / f"tuicr-touch-bytes-{number}").open("wb", buffering=0) as received:
            while data := os.read(sys.stdin.fileno(), 1024):
                received.write(data)
        sys.exit(0)
    if os.environ.get("COLLIE_TEST_REVIEW_ROUTE_PRESSURE") == "resize-tuicr":
        import tty
        tty.setraw(sys.stdin.fileno())
        os.execv("/bin/cat", ["/bin/cat"])
    for line in sys.stdin:
        if line.strip() == "exit review fixture":
            sys.exit(0)
        print("TUICR_ACK: " + line.strip(), flush=True)
    time.sleep(120)
elif len(sys.argv) == 3 and sys.argv[2].startswith("--revisions="):
    real = os.environ["REVIEW_REAL_TUICR"]
    os.execv(real, [real, *sys.argv[1:]])
else:
    sys.exit("Unexpected tuicr fixture arguments")
'''

AGENT = '''
import json, os, subprocess, sys, time
from pathlib import Path
from uuid import uuid4

provider = Path(sys.argv[0]).name
fixture = Path(os.environ["REVIEW_FIXTURE"])
if provider == "claude" and sys.argv[1:] == ["agents", "--json"]:
    print("[]")
    sys.exit(0)
if sys.argv[1] in ("--resume", "resume"):
    print(f"{provider.upper()}_REVIEW_RESUME", flush=True)
    time.sleep(120)
    sys.exit(0)
hook = {
    "hook_event_name":"SessionStart", "source":"startup",
    "session_id":str(uuid4()), "cwd":os.getcwd(),
}
pr = os.environ.get("COLLIE_HQ_REVIEW", "")
pending_companion = provider == "codex" and pr == "sample/alpha#1" and (fixture / "pending-companion").exists()
if pending_companion or (provider == "codex" and pr == "sample/alpha#7"):
    print("CODEX_WAITING_FOR_HOOK_TRUST", flush=True)
    for line in sys.stdin:
        text = line.strip()
        print("REVIEW_AGENT_INPUT: " + text, flush=True)
        if text == "register fixture hooks":
            break
subprocess.run(
    [sys.executable, os.environ["REVIEW_HQ"], f"{provider}-hook"],
    input=json.dumps(hook), text=True, check=True,
)
if pending_companion:
    subprocess.run(
        [sys.executable, os.environ["REVIEW_HQ"], "ask", "--key", "pending-companion",
         "Codex asks about its own checkout."],
        stdout=subprocess.DEVNULL, check=True,
    )
number = pr.rsplit("#", 1)[-1] or "manual"
path = fixture / f"launched-{provider}-{number}.json"
path.write_text(json.dumps({"argv":sys.argv[1:], "review":pr, "cwd":os.getcwd()}))
print(f"{provider.upper()}_REVIEW_LAUNCH", flush=True)
for line in sys.stdin:
    print("REVIEW_AGENT_INPUT: " + line.strip(), flush=True)
'''


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=10)


def eventually(check, seconds=15):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if value := check():
            return value
        time.sleep(.1)
    raise AssertionError("Expected fixture state did not appear.")


def verify_provider_timeout(root):
    if sys.platform != "linux":
        return
    child_pid = root / "timed-provider-child"
    code = """
import subprocess, sys, time
from pathlib import Path
child = subprocess.Popen(["/bin/sleep", "15"])
Path(sys.argv[1]).write_text(str(child.pid))
time.sleep(15)
"""
    try:
        read_command([sys.executable, "-c", code, str(child_pid)], 1024, timeout=.5)
        raise AssertionError("Expected provider timeout.")
    except ValueError as error:
        assert str(error) == "Command took too long."
    pid = int(child_pid.read_text())
    status = Path(f"/proc/{pid}/status")

    def stopped():
        try:
            return "State:\tZ" in status.read_text()
        except (FileNotFoundError, ProcessLookupError):
            return True

    try:
        eventually(stopped, seconds=2)
    except (AssertionError, OSError):
        with suppress(ProcessLookupError):
            os.kill(pid, signal.SIGTERM)
        raise
    print("PASS a provider timeout stops its subprocesses")


def check_schedule(root, host, env, stack, repositories):
    config_root = root / "paused-config"
    settings = config_root / "collie"
    settings.mkdir(parents=True)
    state = root / "paused-hq"
    tomorrow = datetime.now().isoweekday() % 7 + 1
    (settings / "review.json").write_text(json.dumps({
        "repositories": repositories,
        "working_hours": {"days": [tomorrow], "first": 8, "last": 17},
    }))
    def start():
        service = subprocess.Popen(host + ["serve", "--port", "0"], stdout=subprocess.PIPE, text=True,
                                   env=dict(env, XDG_CONFIG_HOME=str(config_root), COLLIE_HQ_STATE=str(state)))
        stack.callback(stop, service)
        return service, "http://" + service.stdout.readline().split()[-1]

    service, url = start()
    token = (state / "token").read_text().strip()

    def feed(refresh=False):
        route = "/v1/review/refresh" if refresh else "/v1/review"
        req = Request(url + route, method="POST" if refresh else "GET",
                      headers={"Authorization": f"Bearer {token}"})
        with urlopen(req, timeout=15) as response:
            return json.load(response)

    requests = root / "github-account-requests"
    count = len(requests.read_text().splitlines())
    paused = eventually(lambda: read_paused(feed))
    assert datetime.fromtimestamp(paused["paused_until"]).isoweekday() == tomorrow
    assert paused["agent_reviews"] and not paused["pulls"]
    assert len(requests.read_text().splitlines()) == count
    feed(refresh=True)
    fresh = eventually(lambda: read_paused(feed))
    assert fresh["pulls"] and fresh["updated"] and fresh["paused_until"]
    assert len(requests.read_text().splitlines()) == count + 1
    assert feed()["pulls"] == fresh["pulls"]
    assert len(requests.read_text().splitlines()) == count + 1
    stop(service)
    service, url = start()
    restored = eventually(lambda: read_paused(feed))
    assert restored["pulls"] == fresh["pulls"] and restored["updated"] == fresh["updated"]
    assert len(requests.read_text().splitlines()) == count + 1
    print("PASS working-hours pause, independent local reads, manual refresh, and cache recovery after restart")


def read_paused(feed):
    result = feed()
    return result if result["paused_until"] and not result["refreshing"] else None


def prepare(root, work, fake_bin):
    def git(*args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Review Fixture", "-c",
             "user.email=fixture@example.invalid", *args], cwd=work,
        )

    git("init", "-q")
    (work / "src").mkdir()
    small = work / "src" / "a small b test.rs"
    tail = "\nfn check_ratio() -> i32 {\n" + "    // Unchanged context.\n" * 12
    extra = ""
    if os.environ.get("COLLIE_TEST_REPORT_REVIEW_LINKS"):
        extra = "\n" + "// Separate finding.\n" * 12 + "const BATCH: u32 = 11;\n"
    small.write_text(f"fn example() -> i32 {{\n    12\n}}\n{tail}    25\n}}\n{extra}")
    unchanged = "".join(f"Retained rename context line {index}\n" for index in range(10))
    (work / "src" / "café.txt").write_text(unchanged + "previous wording\n")
    (work / "src" / "removed.txt").write_text("removed content\n")
    git("add", ".")
    git("commit", "-qm", "Base for Collie fixture")
    git("branch", "fixture-base")
    explanation = "A long normal line of Rust documentation. " * 11 + "Find café checkpoint"
    small.write_text(f"fn example() -> i32 {{\n    // {explanation}\n    42\n}}\n{tail}    27\n}}\n"
                     + extra.replace("BATCH: u32 = 11", "BATCH: u32 = 33"))
    git("mv", "src/café.txt", "src/café relocated.txt")
    (work / "src" / "café relocated.txt").write_text(unchanged + "current wording\n")
    (work / "src" / "removed.txt").unlink()
    (work / "src" / "asset.bin").write_bytes(b"\0\x01\x02")
    (work / "src" / "large.txt").write_text("".join(
        f"numbered changed fixture line {index:05d}\n" if index != 23980
        else "ANCHOR: visible deep link near the end\n" for index in range(24000)
    ))
    git("add", "-A")
    (root / "fixture.diff").write_bytes(git("diff", "--cached", "--find-renames",
                                           "--no-ext-diff", "--no-color", "--no-textconv"))
    git("switch", "-qc", "fixture-feature")
    git("commit", "-qm", "Review fixture changes")

    if os.environ.get("COLLIE_TEST_REVIEW_REFRESH_PATCH"):
        original = small.read_bytes()
        small.write_bytes(original.replace(b"    42\n", b"    // Additional setup.\n    42\n", 1))
        (root / "moved-line.diff").write_bytes(git("diff", "fixture-base", "--find-renames",
                                                   "--no-ext-diff", "--no-color", "--no-textconv"))
        small.write_bytes(original)

    many = root / "many"
    changes = many / "changes"
    changes.mkdir(parents=True)
    subprocess.run(["git", "init", "-q"], cwd=many, check=True)
    for index in range(1200):
        (changes / f"file-{index:04}.txt").write_text(f"Unique file content {index:04}\n")
    subprocess.run(["git", "add", "."], cwd=many, check=True)
    (root / "many.diff").write_bytes(subprocess.check_output(
        ["git", "diff", "--cached", "--no-ext-diff", "--no-color"], cwd=many,
    ))

    def pull(number, title, author="teammate", draft=False, request=(), assigned=(),
             decision="", labels=(), mergeable="MERGEABLE"):
        return {
            "number": number, "title": title, "author": {"login": author},
            "isDraft": draft, "reviewRequests": list(request), "assignees": list(assigned),
            "labels": list(labels), "mergeable": mergeable,
            "reviewDecision": decision, "updatedAt": f"2026-01-{29 - number:02d}T12:00:00Z",
        }

    direct = [{"login": "dev"}]
    (root / "alpha.json").write_text(json.dumps([
        pull(1, "Cache prepared statements", request=direct, mergeable="CONFLICTING",
             labels=[{"name": "Perf", "color": "0E8A16"}, {"name": "Risk", "color": "bad hex"}, {"name": " "}]),
        pull(2, "Draft command helpers", "dev", True, decision="CHANGES_REQUESTED"),
        pull(5, "Ignore draft from reviewer feed", draft=True, request=direct),
        pull(6, "Ignore approved teammate change", request=direct, decision="APPROVED"),
        pull(7, "Malformed patch case", "teammate-helper", assigned=direct),
        pull(8, "Oversize patch case", assigned=direct),
        pull(9, "Unavailable patch case", assigned=direct),
    ]))
    (root / "beta.json").write_text(json.dumps([
        pull(3, "Tighten queue dispatch", request=[{"slug": "platform", "organization": {"login": "sample"}}]),
    ]))
    def activity(number, title, comment=None, commit=False, decision=""):
        review = {"author": {"login": "Dev"}, "submittedAt": "2026-01-04T16:00:00Z"}
        result = pull(number, title, decision=decision)
        result["reviews"] = {"nodes": [review]}
        result["viewerReview"] = {"nodes": [review]}
        result["reviewThreads"] = {"nodes": []}
        if comment:
            result["reviewThreads"]["nodes"].append({"comments": {"nodes": [
                {"author": {"login": comment}, "createdAt": "2026-01-05T16:00:00Z"},
            ]}})
        if commit:
            result["commits"] = {"nodes": [{"commit": {"committedDate": "2026-01-06T16:00:00Z"}}]}
        return result

    busy = activity(13, "Reviewed with new commits", commit=True)
    busy["reviews"] = {"nodes": [
        {"author": {"login": f"activity-{i}[bot]"}, "submittedAt": "2026-01-05T16:00:00Z"}
        for i in range(25)
    ]}
    newer_review = activity(15, "Already reviewed the new commits", commit=True)
    newer_review["viewerReview"] = {"nodes": [
        {"author": {"login": "dev"}, "submittedAt": "2026-01-07T16:00:00Z"},
    ]}
    (root / "rereview.json").write_text(json.dumps({"data": {"search": {"nodes": [
        activity(4, "New thread reply after review", "teammate"),
        activity(10, "Bot comment only", "queue-bot[bot]"),
        activity(11, "Ignored author only", "config-ignored"),
        activity(12, "Your own follow-up only", "dev"),
        busy,
        activity(14, "Already approved", comment="teammate", decision="APPROVED"),
        newer_review,
    ]}}}))
    own = pull(2, "Draft command helpers", "dev", True, decision="CHANGES_REQUESTED")
    own["commits"] = {"nodes": [{"commit": {
        "committedDate": "2026-01-05T14:00:00Z", "author": {"user": {"login": "dev"}},
    }}]}
    own["comments"] = {"nodes": [
        {"author": {"login": "reviewer"}, "createdAt": "2026-01-04T15:00:00Z"},
        {"author": {"login": "reviewer"}, "createdAt": "2026-01-05T15:00:00Z"},
        {"author": {"login": "config-ignored"}, "createdAt": "2026-01-05T16:00:00Z"},
    ]}
    own["reviews"] = {"nodes": [
        {"author": {"login": "reviewer"}, "submittedAt": "2026-01-05T17:00:00Z"},
    ]}
    own["head"] = {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}
    own["latestOpinionatedReviews"] = {"pageInfo": {"hasPreviousPage": False}, "nodes": [
        {"state": "APPROVED", "author": {"login": "app", "__typename": "Bot"}},
    ]}
    (root / "my-feedback.json").write_text(json.dumps({"data": {"search": {"nodes": [own]}}}))
    def thread(identifier, line, side, outdated=False, resolved=False, *,
               path="src/a small b test.rs",
               hunk="@@ -1,3 +1,4 @@\n fn example() -> i32 {\n-    12\n+    // Documentation\n+    42\n }"):
        note = {
            "author": {"login": "reviewer"},
            "bodyText": f"Discuss {identifier}.",
            "createdAt": "2026-02-01T11:00:00Z",
            "url": "https://github.com/sample/alpha/pull/1#discussion_r13",
            "diffHunk": hunk,
        }
        if identifier == "removed-thread":
            note["body"] = (note["bodyText"] + "\n\n    keep_queue();\n\n" + "Context for the migration. " * 18
                            + "\n\nPreserve the final restoration step.")
            note["bodyText"] = note["body"]
        return {
            "id": identifier, "path": path, "line": line, "originalLine": line,
            "diffSide": side, "isResolved": resolved, "isOutdated": outdated,
            "comments": {"totalCount": 2, "nodes": [note]}, "recent": {"nodes": [note, {
                **note, "id": f"{identifier}-reply", "bodyText": "A prior reply", "body": "A prior reply",
            }]},
        }
    more_threads = []
    more_notes = []
    if os.environ.get("COLLIE_TEST_REVIEW_CALM"):
        for index in range(10):
            item = thread(f"dense-{index}", 3, "RIGHT")
            for note in item["recent"]["nodes"]:
                note["createdAt"] = f"2026-01-{index + 1:02d}T11:00:00Z"
                note["url"] = f"https://github.com/sample/beta/pull/3#discussion_r{index + 40}"
            more_threads.append(item)
            more_notes.append({
                "author": {"login": "reviewer"}, "bodyText": f"Follow-up note {index}.",
                "createdAt": f"2026-01-{index + 1:02d}T11:00:00Z",
                "url": f"https://github.com/sample/beta/pull/3#issuecomment-{index + 20}",
            })
    if any(os.environ.get(flag) for flag in ("COLLIE_TEST_REVIEW_REFRESH_PATCH",
                                              "COLLIE_TEST_REPORT_REVIEW_LINKS")):
        more_threads.append(thread("deep-thread", 23981, "RIGHT", path="src/large.txt",
                                   hunk="@@ -0,0 +23981 @@\n+ANCHOR: visible deep link near the end"))
    (root / "discussion.json").write_text(json.dumps({"data": {"repository": {"pullRequest": {
        "reviewThreads": {
            "pageInfo": {"hasPreviousPage": False}, "nodes": [
                thread("new-thread", 3, "RIGHT"), thread("removed-thread", 2, "LEFT"),
                thread("resolved-thread", 3, "RIGHT", resolved=True),
                thread("outdated-thread", 3, "RIGHT", outdated=True),
                *more_threads,
            ],
        },
        "comments": {"nodes": [
            {"author": {"login": "reviewer"}, "bodyText": "Top-level feedback",
             "createdAt": "2026-02-01T11:00:00Z", "url": "https://other.invalid/ignored"},
            *more_notes,
        ]},
        "reviews": {"nodes": [
            {"author": {"login": "reviewer"}, "state": "CHANGES_REQUESTED",
             "submittedAt": "2026-02-01T13:00:00Z"},
        ]},
    }}}}))
    for name, source in [("gh", GH), ("tuicr", TUICR), ("claude", AGENT), ("codex", AGENT)]:
        script = fake_bin / name
        script.write_text(f"#!{sys.executable}\n" + source)
        script.chmod(0o700)


def register_local_reviews(root, work, registry, env):
    missing = root / "retired worktree"
    missing.mkdir()
    for entry, title in ((work, "Review local fixture changes"), (missing, "Missing worktree review")):
        subprocess.run([
            registry, "add", "--worktree", str(entry), "--base", "fixture-base",
            "--branch", "fixture-feature", "--summary", title,
        ], env=env, check=True)
    missing.rmdir()
    subprocess.run(["git", "branch", "fixture-manifest-base", "fixture-base"], cwd=work, check=True)
    base = subprocess.check_output(["git", "rev-parse", "fixture-manifest-base"], cwd=work, text=True).strip()
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=work, text=True).strip()
    manifest = root / "review-manifest.json"
    manifest.write_text(json.dumps({
        "schema": "agent-flow.local-review/v1", "run_id": "fixture-manifest", "flow": "feature",
        "summary": "Review the pinned commits", "created_at": "2026-02-01T11:00:00Z",
        "repo": str(work), "worktree": str(work),
        "base": {"branch": "fixture-manifest-base", "sha": base},
        "head": {"branch": "fixture-feature", "sha": head},
        "kanban": {"board": "reviews", "tenant": "fixture", "task": "t_review"},
        "external_ref": None,
        "artifacts": {
            "review_summary": str(root / "review.md"), "verification": str(root / "verification.json"),
            "journal": str(root / "journal.md"), "automated_findings": None, "diagram": None,
        },
        "automated_review": {
            "status": "passed", "reviewed_head_sha": head, "findings_path": None,
            "urgency": "standard", "max_comments": 20,
            "per_tier_caps": {"critical": 20, "important": 20, "recommended": 20, "nit": 0},
        },
        "review": {
            "status": "review_ready", "session_slug": None, "reviewed_head_sha": None,
            "consumed_comment_ids": [], "generation": 0, "events": [],
            "comment_dispositions": [], "integration_receipts": [],
        },
    }))
    subprocess.run([registry, "add", "--manifest", str(manifest)], env=env, check=True)
    if os.environ.get("COLLIE_TEST_PINNED_PATCH"):
        evidence = root / "tuicr-fixture-evidence.txt"
        evidence.write_text("Opened the pinned range in a disposable review fixture.\n")
        session = f"{work.name}@fixture-feature/commits/{head[:7]}..{head[:7]}"
        (root / "pinned-tuicr-session").write_text(session)
        path = "src/a small b test.rs"
        (root / "pinned-tuicr-comments.json").write_text(json.dumps([
            {"id": "fixture-new", "path": path, "start_line": 3, "end_line": 4,
             "side": "new", "comment_type": "suggestion", "author": "Fixture reviewer",
             "content": "Check this path.\n    Keep the café branch explicit."},
            {"id": "fixture-old", "path": path, "start_line": 2, "end_line": 2,
             "side": "old", "comment_type": "issue", "author": "Fixture reviewer",
             "content": "Why was the original value removed?"},
            {"id": "fixture-file", "path": path, "comment_type": "note",
             "author": "Fixture reviewer", "content": "Read the entire file."},
        ]))
        subprocess.run([
            "agent-flow", "review", "transition", "--manifest", str(manifest), "--to", "reviewing",
            "--expected-generation", "0", "--actor", "Fixture reviewer",
            "--reason", "Read-only compatibility fixture", "--evidence", str(evidence),
            "--session-slug", session,
        ], env=env, check=True, stdout=subprocess.DEVNULL)
    # The manifest must still review the old base after the named branch advances.
    subprocess.run(["git", "branch", "-f", "fixture-manifest-base", head], cwd=work, check=True)


def interrupted_transport(root, upstream, stack, heartbeat=False, hold_paste=None):
    path = root / "client.sock"
    request = root / "interrupt-client"
    ping = b"rune idle control"
    ready = Event()
    stop_proxy = Event()
    interrupted = []

    async def proxy():
        clients = set()
        blocked_until = 0
        primary = None
        held_paste = False

        async def copy(reader, writer):
            while data := await reader.read(65536):
                writer.write(data)
                await writer.drain()

        async def websocket(reader, writer, from_client=False):
            nonlocal held_paste
            while True:
                header = await reader.readexactly(2)
                length = header[1] & 127
                extra = await reader.readexactly(2 if length == 126 else 8 if length == 127 else 0)
                if extra:
                    length = int.from_bytes(extra, "big")
                mask = await reader.readexactly(4 if header[1] & 128 else 0)
                payload = await reader.readexactly(length)
                if heartbeat and from_client and header[0] == 0x8a and len(payload) == len(ping) and mask:
                    decoded = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
                    if decoded == ping:
                        request.with_suffix(".pong").touch()
                        # The test injected this ping. The real server did not send it.
                        continue
                if hold_paste and not held_paste and from_client and header[0] == 0x81 and mask:
                    decoded = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
                    call = json.loads(decoded)
                    if call.get("method") == "block.event":
                        event = call["payload"]["event"]
                        if event.get("type") == "paste" and event["payload"]["text"].startswith(
                            "QUESTION_CODEX_CONTEXT"
                        ):
                            held_paste = True
                            hold_paste.with_suffix(".waiting").touch()
                            while not hold_paste.with_suffix(".reject").is_file():
                                if stop_proxy.is_set():
                                    return
                                await asyncio.sleep(.01)
                            rejection = json.dumps({
                                "type": "response", "id": call["id"], "error": "Fixture paste rejected",
                            }).encode()
                            assert len(rejection) < 126
                            primary.write(bytes((0x81, len(rejection))) + rejection)
                            await primary.drain()
                            continue
                writer.write(header + extra + mask + payload)
                await writer.drain()

        async def client(reader, writer):
            nonlocal primary
            remote = None
            try:
                if time.monotonic() < blocked_until:
                    return
                source, remote = await asyncio.open_unix_connection(upstream)
                if time.monotonic() < blocked_until:
                    return
                pair = (writer, remote)
                clients.add(pair)
                try:
                    if heartbeat or hold_paste:
                        handshake = await reader.readuntil(b"\r\n\r\n")
                        remote.write(handshake)
                        await remote.drain()
                        if primary is None and handshake.startswith(b"GET /api/control "):
                            primary = writer
                            writer.write(await source.readuntil(b"\r\n\r\n"))
                            await writer.drain()
                    if (heartbeat or hold_paste) and primary is writer:
                        streams = (websocket(reader, remote, True), websocket(source, writer))
                    else:
                        streams = (copy(reader, remote), copy(source, writer))
                    tasks = [asyncio.create_task(stream) for stream in streams]
                    try:
                        await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                    finally:
                        for task in tasks:
                            task.cancel()
                        await asyncio.gather(*tasks, return_exceptions=True)
                except (ConnectionError, asyncio.IncompleteReadError):
                    pass
                finally:
                    clients.discard(pair)
                    if primary is writer:
                        primary = None
            finally:
                writer.transport.abort()
                if remote is not None:
                    remote.transport.abort()

        async with await asyncio.start_unix_server(client, path=path):
            ready.set()
            while not stop_proxy.is_set():
                if request.is_file():
                    request.unlink(missing_ok=True)
                    if heartbeat:
                        assert primary is not None, "The primary control socket closed before the ping"
                        primary.write(bytes((0x89, len(ping))) + ping)
                        await primary.drain()
                        continue
                    blocked_until = time.monotonic() + .35
                    interrupted.append(len(clients))
                    for pair in tuple(clients):
                        for connection in pair:
                            connection.transport.abort()
                await asyncio.sleep(.01)

    thread = Thread(target=lambda: asyncio.run(proxy()), daemon=True)
    thread.start()
    stack.callback(thread.join, 2)
    stack.callback(stop_proxy.set)
    assert ready.wait(timeout=3)
    return path, request, interrupted


def run(root, binary, artifacts, stack):
    verify_provider_timeout(root)
    rex = shutil.which("rex")
    real_tuicr = shutil.which("tuicr")
    registry = shutil.which("tuicr-reviews")
    if not (rex and real_tuicr and registry):
        raise RuntimeError("Rex, tuicr and tuicr-reviews are required")
    host = [sys.executable, str(fixture_host(Path(__file__).resolve().parent, root))]
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    fake_bin = root / "bin"
    fake_bin.mkdir()
    work = root / "git"
    work.mkdir()
    prepare(root, work, fake_bin)
    if os.environ.get("COLLIE_TEST_PR_INSPECTOR"):
        alpha = root / "alpha.json"
        pulls = json.loads(alpha.read_text())
        shared = next(pull for pull in pulls if pull["number"] == 7)
        pulls.append(dict(shared, number=4, title="Follow-up owned by both tasks"))
        alpha.write_text(json.dumps(pulls))
    if os.environ.get("COLLIE_TEST_REVIEW_AUTHORING_AGENTS") or os.environ.get("COLLIE_TEST_PR_FEEDBACK"):
        alpha = root / "alpha.json"
        pulls = json.loads(alpha.read_text())
        next(row for row in pulls if row["number"] == 2).update(
            headRefName="fixture-feature", headRepository={"name": "Fork"},
            headRepositoryOwner={"login": "Example"},
        )
        alpha.write_text(json.dumps(pulls))
    projects = root / "projects"
    canonical = projects / "deep" / "checkout"
    fork = projects / "fork"
    for directory, remotes in [
        (work, {"origin": "https://github.com/sample/alpha.git"}),
        (canonical, {"origin": "ssh://git@github.com/Sample/Alpha.git"}),
        (fork, {"origin": "https://github.com/example/fork.git", "upstream": "git@github.com:sample/alpha.git"}),
    ]:
        directory.mkdir(parents=True, exist_ok=True)
        if directory != work:
            subprocess.run(["git", "init", "-q"], cwd=directory, check=True)
        for name, url in remotes.items():
            subprocess.run(["git", "remote", "add", name, url], cwd=directory, check=True)
    config_root = root / "config"
    settings = config_root / "collie"
    settings.mkdir(parents=True)
    review_settings = settings / "review.json"
    review_settings.write_text(json.dumps({
        "repositories": ["Sample/Alpha", "sample/beta"],
        "teams": ["sample/platform"],
        "ignored_authors": ["config-ignored"],
        "working_hours": None,
    }))
    bot_gate_proof = os.environ.get("COLLIE_TEST_BOT_GATE")
    if bot_gate_proof:
        prepare_bot_gate(root, review_settings)
    env = dict(os.environ, PATH=f"{fake_bin}:{os.environ['PATH']}", REX_SERVER=str(socket),
               COLLIE_HQ_STATE=str(root / "hq"), COLLIE_PROJECTS_DIR=str(projects),
               XDG_CONFIG_HOME=str(config_root),
               XDG_STATE_HOME=str(root / "state"), XDG_DATA_HOME=str(root / "data"),
               REVIEW_FIXTURE=str(root), REVIEW_REAL_TUICR=real_tuicr, REVIEW_HQ=host[1],
               CLAUDE_CONFIG_DIR=str(root / "claude"), CODEX_HOME=str(root / "codex"),
               TUICR_REVIEWS_FILE=str(root / "local-reviews.jsonl"))
    fixture_login.keep_path(env, Path(root) / "login-profile")
    env.pop("REX_SESSION", None)
    env.pop("REX_BLOCK", None)
    if sys.platform == "darwin":
        # On macOS Collie keeps its profile under ~/Library, which ignores XDG, so a proof
        # that loads and saves it would otherwise rewrite the real one: task order, pins
        # and interface size included. Modes that need their own home still set one.
        (root / "home").mkdir(exist_ok=True)
        env["HOME"] = str(root / "home")
    register_local_reviews(root, work, registry, env)
    agent_actions = os.environ.get("COLLIE_TEST_AGENT_ACTIONS")
    if agent_actions:
        subprocess.run([registry, "add", "--worktree", str(work), "--base", "fixture-manifest-base",
                        "--branch", "fixture-feature", "--summary", "Legacy pipeline overlap"],
                       env=env, check=True)
    registry_before = Path(env["TUICR_REVIEWS_FILE"]).read_bytes()
    manifest_before = (root / "review-manifest.json").read_bytes()
    srv = subprocess.Popen([rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir",
                            str(root / "rex-state"), "--config", str(config), "--restore=false"],
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env,
                           start_new_session=True)
    stack.callback(stop, srv)
    eventually(socket.is_socket)

    def rpc(method, params):
        return json.loads(subprocess.check_output(
            [rex, "--server", str(socket), "api", "call", method, "-"],
            input=json.dumps(params), text=True, env=env,
        ))

    wait_proof = os.environ.get("COLLIE_PR_WAIT_PROOF")
    notification_route = os.environ.get("COLLIE_TEST_NOTIFICATION_ROUTE")
    command = host
    if wait_proof or binary:
        command = [sys.executable, "-c",
                   """
import os, runpy, sqlite3, sys, time
from pathlib import Path
import hq_review, hq_wait

if os.environ.get('COLLIE_PR_WAIT_PROOF') or os.environ.get('COLLIE_TEST_NOTIFICATION_ROUTE'):
    hq_wait.POLL_SECONDS = 1
if os.environ.get('COLLIE_TEST_REVIEW_FEED_SOURCES') == 'legacy':
    feed = hq_review.Review.feed
    def legacy_feed(self, refresh=False):
        result = feed(self, refresh)
        result.pop('sources', None)
        return result
    hq_review.Review.feed = legacy_feed
if os.environ.get('COLLIE_TEST_REVIEW_STORAGE'):
    real_connect = sqlite3.connect
    class FaultedWrite(sqlite3.Connection):
        def execute(self, sql, *args):
            gate = Path(os.environ['REVIEW_FIXTURE']) / 'fail-terminal-write'
            if 'INSERT INTO review_terminals VALUES' in sql and gate.is_file():
                gate.unlink()
                super().execute('PRAGMA query_only=ON')
            return super().execute(sql, *args)
    def connect(*args, **kwargs):
        return real_connect(*args, factory=FaultedWrite, **kwargs)
    sqlite3.connect = connect
original = hq_review.Review.overview
def held_overview(self, key, *, refresh=False):
    folder = Path(os.environ['REVIEW_FIXTURE'])
    hold = folder / 'hold-overview'
    if key == 'sample/beta#3' and hold.is_file():
        (folder / 'held-overview-started').touch()
        until = time.monotonic() + 6
        while hold.is_file() and time.monotonic() < until:
            time.sleep(.03)
    return original(self, key, refresh=refresh)
hq_review.Review.overview = held_overview
def hold_local_review(read):
    def read_held(self, slug, *args):
        entry = read(self, slug, *args)
        folder = Path(os.environ['REVIEW_FIXTURE'])
        hold = folder / 'hold-pinned-tuicr'
        if entry.get('pinned_range') and hold.is_file():
            (folder / 'held-pinned-tuicr-started').touch()
            until = time.monotonic() + 8
            while hold.is_file() and time.monotonic() < until:
                time.sleep(.03)
            (folder / 'held-pinned-tuicr-released').touch()
        return entry
    return read_held
hq_review.Review.pinned_entry = hold_local_review(hq_review.Review.pinned_entry)
hq_review.Review.saved_review = hold_local_review(hq_review.Review.saved_review)
sys.argv.pop(0)
runpy.run_path(sys.argv[0], run_name='__main__')
""", host[1]]
        env["PYTHONPATH"] = str(Path(__file__).resolve().parent)
    service = None
    url = None

    def restart_service():
        nonlocal service, url
        if service is not None:
            stop(service)
        port = url.rsplit(":", 1)[1] if url else "0"
        service = subprocess.Popen(command + ["serve", "--port", port], stdout=subprocess.PIPE,
                                   text=True, env=env)
        stack.callback(lambda process: stop(process) if process.poll() is None else None, service)
        line = service.stdout.readline()
        assert line.startswith("HQ listening"), line
        url = "http://" + line.split()[-1]

    restart_service()
    token_file = root / "hq" / "token"
    token = token_file.read_text().strip()

    def request(route, data=None, auth=True):
        req = Request(url + route, data=None if data is None else json.dumps(data).encode(),
                      headers={"Authorization": f"Bearer {token}"} if auth else {})
        with urlopen(req, timeout=30) as response:
            body = response.read()
            return json.loads(body) if response.headers["Content-Type"] == "application/json" else body

    def expect_error(code, route, data=None, auth=True):
        try:
            request(route, data, auth)
        except HTTPError as error:
            assert error.code == code, error.code
            return error.read().decode()
        raise AssertionError(f"Expected {code} from {route}")

    if bot_gate_proof:
        proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=url,
                         COLLIE_HQ_TOKEN_FILE=str(token_file), COLLIE_REVIEW_RESTORE_PROOF="bot-gate")
        verify_bot_gate(root, review_settings, request, expect_error, binary, artifacts, proof_env, rpc)
        return
    if agent_actions:
        proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=url,
                         COLLIE_HQ_TOKEN_FILE=str(token_file), COLLIE_REVIEW_RESTORE_PROOF="agent-actions")
        verify_agent_review_actions(root, work, request, expect_error, binary, artifacts, proof_env, rpc)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_AUTHORING_AGENTS"):
        proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=url,
                         COLLIE_HQ_TOKEN_FILE=str(token_file))
        verify_authoring_agents(root, work, fork, request, binary, artifacts, proof_env, host, rpc)
        return

    fullscreen = os.environ.get("COLLIE_REVIEW_FULLSCREEN")
    route_pressure = os.environ.get("COLLIE_TEST_REVIEW_ROUTE_PRESSURE")
    mouse_fixture = write_receiver(root) if os.environ.get("COLLIE_TEST_REVIEW_MOUSE") else None
    review_cursor = os.environ.get("COLLIE_TEST_REVIEW_CURSOR")
    if review_cursor:
        (root / "review-cursor").touch()
    scrollbar = os.environ.get("COLLIE_TEST_REVIEW_SCROLLBAR")
    if scrollbar:
        (root / "scrollbar-history").touch()
    first = {}
    conversations = {}
    bridge_stub = os.environ.get("COLLIE_TEST_REPORT_REVIEW_LINKS") and os.environ.get("COLLIE_TEST_REPORT_BRIDGE")
    terminal_report = root / "terminal-report-link"
    for provider, pr in (("claude", "sample/alpha#1"), ("codex", "sample/alpha#2")):
        cwd = work if provider == "claude" else work / "src"
        if os.environ.get("COLLIE_TEST_LOCAL_REVIEW_CHECKOUT"):
            cwd = work / "packages" / provider
            cwd.mkdir(parents=True)
        script = f"echo {provider.upper()}_REVIEW_AGENT; exec /bin/cat"
        if review_cursor:
            script = (r"printf '\033[?25h\033[5 q'; "
                      f"echo {provider.upper()}_REVIEW_AGENT; stty -echo; exec /bin/cat")
        if route_pressure:
            script = f"echo {provider.upper()}_REVIEW_AGENT; stty raw -echo; exec /bin/cat"
        if any(os.environ.get(mode) for mode in (
            "COLLIE_TEST_REPORT_REVIEW_LINKS", "COLLIE_TEST_REVIEW_QUESTION_OWNER",
            "COLLIE_TEST_REVIEW_COMPACT",
        )):
            script = f"echo {provider.upper()}_REVIEW_AGENT; stty -echo; exec /bin/cat"
        if scrollbar or review_cursor:
            history = f'printf "{provider} history %03d\\n" "$i";'
            script = 'i=0; while [ "$i" -lt 160 ]; do ' + history + ' i=$((i + 1)); done; ' + script
        if provider == "claude" and os.environ.get("COLLIE_TEST_REVIEW_CARET"):
            script = (r'echo CLAUDE_REVIEW_AGENT; stty raw -echo; '
                      r'while [ "$(stty size)" != "50 140" ]; do sleep .05; done; '
                      r'printf "\033[47;134H"; exec /bin/cat')
        if fullscreen:
            flags = r"\033[?1000h\033[?1006h" if provider == "claude" else r"\033[?1007h"
            script = (rf'stty raw -echo; printf "\033[?1049h{flags}{provider.upper()}_REVIEW_AGENT"; '
                      r'od -An -t x1 -N3; printf "\r\nWHEEL_REACHED_AGENT"; sleep 30')
        terminal_command = ([sys.executable, str(mouse_fixture), str(root / f"mouse-{provider}"),
                             f"{provider.upper()}_REVIEW_AGENT"]
                            if mouse_fixture else ["/bin/sh", "-c", script])
        if bridge_stub and provider == "claude":
            terminal_command = [
                "/bin/sh", "-c",
                'echo CLAUDE_REVIEW_AGENT; until [ -s "$1" ]; do sleep .03; done; cat "$1"; stty -echo; exec /bin/cat',
                "report-fixture", str(terminal_report),
            ]
        layout = {"block": {
            "label": f"{provider.title()} fixture",
            "flavor": "com.superlogical.terminal.shell",
            "options": {"shell": "none", "cwd": str(cwd), "command": terminal_command},
        }}
        created = rpc("session.create", {"label": provider, "initial_windows": [{"layout": layout}]})
        session = created["session_id"]
        block = created["initial_windows"][0]["block_ids"][0]
        hook_env = dict(env, REX_SESSION=session, REX_BLOCK=block)
        conversations[provider] = str(uuid4())
        hook = {"hook_event_name": "SessionStart", "source": "startup",
                "session_id": conversations[provider], "cwd": str(cwd), "session_title": f"{provider.title()} fixture"}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(hook), text=True,
                       stdout=subprocess.DEVNULL, env=hook_env, check=True)
        subprocess.run(host + ["link-pr", pr], env=hook_env, check=True)
        if provider == "claude":
            question = subprocess.check_output(host + [
                "ask", "--key", "review-anchor", "--review", pr, "--file", "src/large.txt",
                "--find", "ANCHOR: visible deep link near the end",
                "--context", "The backfill still reads the old response.",
                "--option", "a=Replace the old response now",
                "--option", "b=Keep the old response until the backfill finishes",
                "--recommend", "b", "Review the addition at the end?",
            ], env=hook_env, text=True).strip()
            wide_question = subprocess.check_output(host + [
                "ask", "--key", "review-wide-patch", "--review", "sample/alpha#10",
                "--file", "changes/file-1199.txt", "--find", "Unique file content 1199",
                "Review the last file?",
            ], env=hook_env, text=True).strip()
        first[provider] = {"session": session, "block": block}

    def placements():
        return {provider: rpc("session.list_blocks", {"session_id": addr["session"]})["blocks"]
                for provider, addr in first.items()}

    before = {provider: [(block["block_id"], block["window_id"]) for block in blocks]
              for provider, blocks in placements().items()}
    expect_error(404, "/v1/review", auth=False)
    expect_error(404, "/v1/review/diff?sample/alpha%231", auth=False)
    expect_error(404, "/v1/review/pull?sample/alpha%231", auth=False)
    expect_error(404, "/v1/review/pull/refresh?sample/alpha%231", auth=False)
    expect_error(409, "/v1/review/tuicr", {"slug": "gh:sample/alpha/pr/99"})
    expect_error(409, "/v1/review/diff?" + quote("bad input"))
    assert "exceeds" in expect_error(409, "/v1/review/diff?sample/alpha%238")
    agent_reviews = eventually(lambda: request("/v1/review")["agent_reviews"])
    missing = next(row for row in agent_reviews if row["health"] == "missing_worktree")
    assert "not current" in expect_error(409, "/v1/review/tuicr", {"slug": missing["slug"]})
    final_feed = eventually(lambda: loaded_feed(request))
    rereviews = {row["number"] for row in final_feed["pulls"] if row.get("rereview")}
    assert rereviews == {4, 13}, rereviews
    example = next(row for row in final_feed["pulls"] if row["key"] == "sample/alpha#1")
    assert example["updated_at"] == int(datetime(2026, 1, 28, 12, tzinfo=timezone.utc).timestamp())
    assert example["labels"] == ["Perf", "Risk"] and example["label_colors"] == {"Perf": "0e8a16", "Risk": "ededed"}
    assert example["signals"] == {"conflicts": True, "checks": None, "human_approval": None}
    own = next(row for row in final_feed["pulls"] if row["lane"] == "mine")
    assert own["signals"] == {"conflicts": False, "checks": "failing", "human_approval": False}
    route = "/v1/review/tuicr"
    expect_error(404, route, {"pr": "sample/alpha#7"}, auth=False)
    assert "Review feed" in expect_error(409, route, {"pr": "sample/alpha#99"})
    assert "no longer linked" in expect_error(409, route, {"pr": "sample/alpha#2", "agent": first["claude"]})
    assert "isn't cloned" in expect_error(409, route, {"pr": "sample/beta#3"})
    assert not list(root.glob("tuicr-cwd-*")), "Rejected launch opened a tuicr process"

    proof_env = dict(env, COLLIE_SOCKET=str(socket), COLLIE_HQ_URL=url,
                     COLLIE_HQ_TOKEN_FILE=str(token_file),
                     COLLIE_REVIEW_PROOF=f"{question},{wide_question}")
    if os.environ.get("COLLIE_TEST_LARGE_QUEUE") == "only":
        verify_large_queue(root, settings, binary, artifacts, proof_env)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_PATCH_SCROLL"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="patch-scroll"))
        return
    if os.environ.get("COLLIE_TEST_PHONE_WORKSPACE_RESUME"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            settings = Path(env["HOME"]) / "Library" / "Application Support" / "Collie"
        settings.mkdir(parents=True, exist_ok=True)
        prefs = settings / "command.json"
        claude, codex = first["claude"], first["codex"]
        prefs.write_text(json.dumps({"last_epic": "legacy-epic", "last_target": claude, "pinned_terminal": codex}))
        for phase in ("save", "reopen"):
            subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=40,
                           env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"workspace-resume:{phase}",
                                    COLLIE_PHONE_REX_TARGETS=json.dumps([claude, codex])))
            if phase == "save":
                saved = json.loads(prefs.read_text())
                today = saved["connections"]["today-fixture"]
                assert today["workspace"] == {
                    "kind": "today", "day": "2026-01-28", "terminal": True, "pane": "triage",
                }, today
                assert today["last_epic"] == "legacy-epic" and today["last_target"] == claude, today
                review = saved["connections"]["review-fixture"]
                assert review["last_target"] == codex and review["pinned_terminal"] == claude, review
                assert today["pinned_terminal"] == codex, today
                saved["connections"]["upgrade-fixture"] = {"last_epic": "upgrade-epic"}
                saved["connections"]["legacy-today-fixture"] = {
                    "workspace": {"kind": "today", "day": None, "terminal": False},
                }
                saved["last_target"] = codex
                saved["pinned_terminal"] = codex
                prefs.write_text(json.dumps(saved))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_TUICR_TOUCH"):
        (root / "tuicr-touch-input").touch()
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="tuicr-touch"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_SEARCH_COVERAGE"):
        (root / "limit-direct-search").touch()
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="search-coverage",
        ))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_PATCH_LANES"):
        editor = fake_bin / "nvim"
        editor.write_text("#!/bin/sh\nprintf 'COLLIE_EDITOR_FIXTURE %s\\n' \"$1\"\nexec /bin/cat\n")
        editor.chmod(0o755)
        file = work / "src/a small b test.rs"
        file.write_text(file.read_text().replace("    42\n", "    43\n"))
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="patch-lanes",
            COLLIE_PATCH_LANES_TARGET=json.dumps(first["claude"]),
        ))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_FEED_SOURCES"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="feed-sources",
            COLLIE_REVIEW_FEED_ORIGIN=json.dumps(first["claude"]),
        ))
        return
    focus_fixture = os.environ.get("COLLIE_TEST_REVIEW_LAUNCH_FOCUS")
    if focus_fixture or route_pressure:
        relay_handler = runpy.run_path(Path(__file__).with_name("test-catalog-recovery.py"))["CatalogRelay"]
        socket_path = root / "review-relay.sock"
        relay = stack.enter_context(socketserver.ThreadingUnixStreamServer(str(socket_path), relay_handler))
        relay.daemon_threads = True
        relay.fixture = root, socket
        thread = Thread(target=relay.serve_forever, daemon=True)
        thread.start()
        stack.callback(thread.join, 3)
        stack.callback(relay.shutdown)
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if route_pressure:
            mode = "route-pressure"
            proof_env["COLLIE_REVIEW_ROUTE_PRESSURE"] = json.dumps({
                "directory": str(root), "resize": route_pressure == "resize",
                "resize_tuicr": route_pressure == "resize-tuicr",
                "hidden_command": route_pressure == "hidden-command", **first,
            })
        else:
            mode = f"launch-focus:{question}" if focus_fixture == "question" else "launch-focus"
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=45,
                       env=dict(proof_env, COLLIE_SOCKET=str(socket_path),
                                COLLIE_REVIEW_RESTORE_PROOF=mode))
        return
    if mouse_fixture:
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="mouse-reporting",
        ), timeout=45, check=True)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_PARKING"):
        manual = rpc("session.create", {"label": "Review · sample/alpha#1", "initial_windows": [{
            "window_label": "Manual review shell", "layout": {"block": {
                "flavor": "com.superlogical.terminal.shell", "label": "Manual review shell",
                "options": {"shell": "none", "cwd": str(work), "command": ["/bin/cat"]},
            }},
        }]})
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"parking:{manual['session_id']}",
        ), timeout=40, check=True)
        assert any(row["session_id"] == manual["session_id"] for row in rpc("session.list", {})["sessions"])
        return
    if os.environ.get("COLLIE_TEST_REVIEW_STORAGE"):
        def terminals():
            return {(session["session_id"], block["block_id"])
                    for session in rpc("session.list", {})["sessions"]
                    for block in rpc("session.list_blocks", {"session_id": session["session_id"]})["blocks"] or []}

        before = terminals()
        gate = root / "fail-terminal-write"
        gate.touch()
        pull = {"pr": "Sample/Alpha#7"}
        message = expect_error(409, "/v1/review/tuicr", pull)
        assert "could not save the new review terminal" in message
        assert not gate.exists(), "The injected write error never occurred"
        assert terminals() == before, "A failed HQ write changed the live Rex terminals"
        assert request("/v1/review")["pulls"]
        gate.touch()
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="storage-recovery"))
        assert not gate.exists(), "Collie never reached the failing write"
        opened = request("/v1/review/tuicr", pull)
        assert request("/v1/review/tuicr", pull) == opened
        assert terminals() == before | {(opened["session"], opened["block"])}
        print("PASS a failed SQLite write rolls back only the newly opened Review PTY and retries once storage returns")
        return
    heartbeat = bool(os.environ.get("COLLIE_TEST_REVIEW_HEARTBEAT"))
    if heartbeat or os.environ.get("COLLIE_TEST_REVIEW_TRANSPORT"):
        before = json.loads(subprocess.check_output([rex, "--server", str(socket), "whoami", "--json"]))
        path, request_file, interrupted = interrupted_transport(root, socket, stack, heartbeat)
        proof_env.pop("COLLIE_REVIEW_PROOF")
        mode = "heartbeat" if heartbeat else "transport"
        proof_env.update(COLLIE_SOCKET=str(path), COLLIE_REVIEW_TRANSPORT_GATE=str(request_file),
                         COLLIE_REVIEW_RESTORE_PROOF=f"{mode}:{question}")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=proof_env)
        after = json.loads(subprocess.check_output([rex, "--server", str(socket), "whoami", "--json"]))
        assert before["instance_id"] == after["instance_id"] and before["pid"] == after["pid"]
        if heartbeat:
            assert request_file.with_suffix(".pong").is_file() and not interrupted
            print("PASS idle heartbeat preserved the same real Rex server")
            return
        assert len(interrupted) == 2 and all(interrupted)
        print("PASS two unannounced client transport interruptions left the same Rex server running")
        return
    if os.environ.get("COLLIE_TEST_WIDE_DISCUSSION"):
        verify_wide_discussion(root, binary, artifacts, proof_env, request)
        return
    if os.environ.get("COLLIE_TEST_PINNED_PATCH"):
        verify_pinned_patch(root, work, binary, artifacts, proof_env, request, expect_error, final_feed, rpc)
        return
    if os.environ.get("COLLIE_TEST_PROMPT_PR_LINKS"):
        agents = verify_prompt_review_links(env, host, request, first, conversations)
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="prompt-pr-links", COLLIE_PROMPT_PR_AGENTS=json.dumps(agents),
        ))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_CALM"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="calm-overview"))
        return
    if os.environ.get("COLLIE_TEST_LOCAL_REVIEW_CHECKOUT"):
        sibling = root / "another" / work.name
        sibling.parent.mkdir()
        subprocess.run(["git", "worktree", "add", "--quiet", "--detach", str(sibling), "HEAD"],
                       cwd=work, check=True)
        nested = work / "independent"
        nested.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=nested, check=True)
        excluded = []
        for label, directory in (("Sibling with same name", sibling), ("Nested standalone repo", nested)):
            cwd = directory / "packages"
            cwd.mkdir()
            opened = rpc("session.create", {"label": label, "initial_windows": [{"layout": {"block": {
                "label": label, "flavor": "com.superlogical.terminal.shell",
                "options": {"shell": "none", "cwd": str(cwd), "command": ["/bin/cat"]},
            }}}]})
            target = {"session": opened["session_id"], "block": opened["initial_windows"][0]["block_ids"][0]}
            excluded.append(target)
            subprocess.run(host + ["claude-hook"], env=dict(
                env, REX_SESSION=target["session"], REX_BLOCK=target["block"],
            ), input=json.dumps({"hook_event_name": "SessionStart", "source": "startup",
                                "session_id": str(uuid4()), "cwd": str(cwd), "session_title": label}),
                text=True, check=True, stdout=subprocess.DEVNULL)
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            if "checkout_root" in {row[1] for row in db.execute("PRAGMA table_info(agent_sessions)")}:
                # The existing Codex conversation predates checkout identities.
                db.execute("UPDATE agent_sessions SET checkout_root = NULL WHERE block = ?", (first["codex"]["block"],))
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=45, env=dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="checkout-membership",
            COLLIE_LOCAL_REVIEW_CHECKOUT=json.dumps(dict(first, excluded=excluded)),
        ))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_QUESTION_OWNER"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        local_file = work / "src/a small b test.rs"
        local_file.write_text(local_file.read_text().replace("    42\n", "    43\n"))
        live_follow = os.environ.get("COLLIE_TEST_REVIEW_LOCAL_LIVE_FOLLOW")

        def move_target(label, marker):
            new = rpc("session.create", {"label": label,
                "initial_windows": [{"layout": {"block": {
                    "flavor": "com.superlogical.terminal.shell", "label": label,
                    "options": {"shell": "none", "cwd": str(work),
                                "command": ["/bin/sh", "-c", "stty -echo; echo \"$1\"; exec /bin/cat", "fixture", marker]},
                }}}]})
            return {"session": new["session_id"], "block": new["initial_windows"][0]["block_ids"][0]}

        for provider, replacement in (("claude", "codex"), ("codex", "claude")):
            original = first[provider]
            question_id = subprocess.check_output(host + [
                "ask", "--notify", "--key", "review-owner-test", "--review", "sample/alpha#10",
                "--file", "changes/file-1199.txt", "--find", "Unique file content 1199",
                "Show this change with my conversation",
            ], env=dict(env, REX_SESSION=original["session"], REX_BLOCK=original["block"]), text=True).strip()
            relocated = move_target(f"Relocated {provider}", "RELOCATED_REVIEW_AGENT")
            follow = move_target(f"Moved live {provider}", "WORKTREE_AGENT_FOLLOW") if live_follow else None
            draft_follow = (move_target(f"Moved during Drafts {provider}", "DRAFTS_AGENT_FOLLOW")
                            if live_follow else None)
            prepare_follow = (move_target(f"Moved during question {provider}", "QUESTION_AGENT_FOLLOW")
                              if live_follow else None)
            signal_path = root / f"question-owner-{provider}"
            fixture = {"question": question_id, "original": original, "relocated": relocated,
                       "prefix": str(signal_path), "provider": provider, "checkout": str(work),
                       "follow": follow, "draft_follow": draft_follow, "prepare_follow": prepare_follow}
            ui = subprocess.Popen([str(binary), "--profile", f"question-owner-{provider}",
                                   "--proof", str(artifacts / provider)], env=dict(
                proof_env, COLLIE_REVIEW_RESTORE_PROOF="question-owner",
                COLLIE_REVIEW_QUESTION_OWNER=json.dumps(fixture),
            ))

            def registered(kind, conversation, target, title):
                subprocess.run(host + [f"{kind}-hook"], env=dict(
                    env, REX_SESSION=target["session"], REX_BLOCK=target["block"],
                ), input=json.dumps({"hook_event_name": "SessionStart", "source": "startup",
                                     "session_id": conversation, "cwd": str(work), "session_title": title}),
                    text=True, check=True, stdout=subprocess.DEVNULL)

            def ready(stage):
                assert ui.poll() is None, f"Review quit before {provider} reached {stage}"
                return signal_path.with_suffix(stage).is_file()

            try:
                eventually(lambda: ready(".opened"))
                registered(replacement, str(uuid4()), original, f"Replacement {replacement}")
                eventually(lambda: ready(".detached"))
                registered(provider, conversations[provider], relocated, f"Relocated {provider}")
                if follow is not None:
                    eventually(lambda: ready(".local-watch"))
                    resume_target = json.loads(signal_path.with_suffix(".local-watch").read_text())
                    registered(replacement, str(uuid4()), resume_target, f"Replacement in {provider} worktree")
                    eventually(lambda: ready(".local-detached"))
                    registered(provider, conversations[provider], follow, f"Moved live {provider}")
                if draft_follow is not None:
                    eventually(lambda: ready(".draft-follow"))
                    registered(provider, conversations[provider], draft_follow, f"Moved during Drafts {provider}")
                if prepare_follow is not None:
                    eventually(lambda: ready(".prepare-follow"))
                    registered(provider, conversations[provider], prepare_follow, f"Moved during question {provider}")
                assert ui.wait(timeout=30) == 0, f"Review lost the {provider} question owner"
            finally:
                stop(ui)
        print("PASS both question owners survive exact relocation without routing to the replacement conversation")
        return
    if os.environ.get("COLLIE_TEST_REPORT_REVIEW_LINKS"):
        page = root / "patch-reference.html"

        def patch_link(pr, file, *args):
            return subprocess.check_output(host + ["report-patch-link", pr, file, *args], env=env, text=True).strip()

        def worktree_link(scope, file, *args, directory=work):
            return subprocess.check_output(host + ["report-patch-link", "--worktree", scope, file, *args],
                                           cwd=directory, env=env, text=True).strip()

        fixed_base = ("--base", "refs/heads/fixture-base")
        fixed_head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=work, text=True).strip()
        committed_routes = {
            "committed": worktree_link("committed", "src/large.txt", *fixed_base, "--line", "23981",
                                       "--line-text", "ANCHOR: visible deep link near the end"),
            "committed-group": worktree_link("committed", "src/large.txt", *fixed_base, "--line", "23981",
                                             "--line-text", "ANCHOR: visible deep link near the end",
                                             "--also-file", "src/café.txt", "--also-file", "src/missing.txt"),
            "committed-rename": worktree_link("committed", "src/café.txt", *fixed_base, "--line", "11",
                                              "--side", "old", "--line-text", "previous wording"),
        }
        assert all(f"head={fixed_head}" in route for route in committed_routes.values())
        advanced = work / "src/large.txt"
        advanced.write_text(advanced.read_text().replace("ANCHOR: visible deep link near the end",
                                                          "Later checkout changed this line"))
        subprocess.run(["git", "add", "--", "src/large.txt"], cwd=work, check=True)
        subprocess.run(["git", "-c", "user.name=Review Fixture", "-c", "user.email=fixture@example.invalid",
                        "commit", "-qm", "Advance the checkout after publishing the report references"],
                       cwd=work, check=True)
        assert fixed_head != subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=work, text=True).strip()

        tracked = "src/a small b test.rs"
        source = work / tracked
        source.write_text(source.read_text().replace("    42\n", "    55\n"))
        subprocess.run(["git", "add", "--", tracked], cwd=work, check=True)
        source.write_text(source.read_text().replace("    55\n", "    // Shift the report line.\n    65\n"))
        added = "src/café & + report.txt"
        (work / added).write_text("Working copy overview\nA new file reference\n")
        (work / "src/report supplement.txt").write_text("A related untracked file\n")
        (work / "src/unrelated local draft.txt").write_text("Outside the report's finding\n")
        original, renamed = "src/café relocated.txt", "src/café + report renamed.txt"
        subprocess.run(["git", "mv", "--", original, renamed], cwd=work, check=True)
        renamed_file = work / renamed
        renamed_file.write_text(renamed_file.read_text().replace("current wording", "staged wording"))
        subprocess.run(["git", "add", "--", renamed], cwd=work, check=True)
        renamed_file.write_text(renamed_file.read_text().replace("staged wording", "working wording"))
        advanced.write_text(advanced.read_text() + "\nAn unrelated staged and unstaged change.\n")
        subprocess.run(["git", "add", "--", "src/large.txt"], cwd=work, check=True)
        advanced.write_text(advanced.read_text() + "This unrelated change is unstaged.\n")
        routes = {
            **committed_routes,
            "new": patch_link("Sample/Alpha#1", "src/a small b test.rs", "--line", "3"),
            "multi": patch_link("sample/alpha#1", tracked, "--line", "3", "--line-text", "42",
                                "--also-hunk", tracked, "1", "new", "fn example() -> i32 {",
                                "--also-hunk", tracked, "4", "new", "const BATCH: u32 = 33;",
                                "--also-hunk", tracked, "2", "old", "A hunk that disappeared",
                                "--also-hunk", "src/café.txt", "11", "old", "previous wording"),
            "deep-group": patch_link("sample/alpha#1", "src/large.txt", "--line", "23981",
                                      "--line-text", "ANCHOR: visible deep link near the end",
                                      "--also-hunk", tracked, "3", "new", "42"),
            "old": patch_link("https://github.com/sample/alpha/pull/1", "src/removed.txt",
                              "--line", "1", "--side", "old"),
            "file": patch_link("sample/alpha#1", "src/large.txt"),
            "missing-file": patch_link("sample/alpha#1", "src/no-longer-in-patch.rs"),
            "group": patch_link("sample/alpha#1", "src/removed.txt", "--line", "1",
                                "--side", "old", "--line-text", "removed content", "--also-file", tracked,
                                "--also-file", "src/no-longer-in-patch.rs"),
            "moved": patch_link("sample/alpha#1", "src/a small b test.rs", "--line", "2",
                                "--line-text", "  42"),
            "stale": patch_link("sample/alpha#1", "src/a small b test.rs", "--line", "3",
                                "--line-text", "missing"),
            "stale-primary-with-related": patch_link(
                "sample/alpha#1", tracked, "--line", "3", "--line-text", "missing",
                "--also-hunk", "src/café.txt", "11", "old", "previous wording"),
            "missing-primary-with-related": patch_link(
                "sample/alpha#1", "src/no-longer-in-patch.rs",
                "--also-hunk", "src/café.txt", "11", "old", "previous wording"),
            "ambiguous": patch_link("sample/alpha#1", "src/a small b test.rs", "--line", "1",
                                    "--line-text", "// Unchanged context."),
            "wrong-side": patch_link("sample/alpha#1", "src/a small b test.rs", "--line", "3",
                                     "--side", "old", "--line-text", "42"),
            "staged": worktree_link("staged", tracked, "--line", "3", "--side", "old", "--line-text", "42"),
            "staged-context": worktree_link("staged", "src/large.txt"),
            "unstaged": worktree_link("unstaged", tracked, "--line", "3", "--line-text", "65",
                                      directory=work / "src"),
            "untracked": worktree_link("untracked", added, "--line", "2", "--line-text", "A new file reference"),
            "staged-group": worktree_link("staged", original, "--line", "11", "--side", "old",
                                          "--line-text", "current wording", "--also-hunk", tracked, "3", "old", "42",
                                          "--also-file", "src/missing.txt"),
            "staged-group-second": worktree_link("staged", original, "--line", "11",
                                                 "--line-text", "staged wording", "--also-hunk", tracked, "3", "old", "42",
                                                 "--also-file", "src/missing.txt"),
            "unstaged-group": worktree_link("unstaged", tracked, "--line", "4", "--line-text", "65",
                                            "--also-file", renamed),
            "untracked-group": worktree_link("untracked", added, "--line", "2", "--line-text", "A new file reference",
                                             "--also-file", "src/report supplement.txt", "--also-file", "src"),
            "rename-old": worktree_link("staged", original, "--line", "11", "--side", "old",
                                        "--line-text", "current wording"),
            "rename-new": worktree_link("staged", renamed, "--line", "11", "--line-text", "staged wording"),
            "missing-group": worktree_link("unstaged", "src/missing-primary.rs", "--also-file",
                                            "src/missing-related.rs"),
            "wrong-checkout": worktree_link("unstaged", tracked, "--also-file", renamed,
                                            directory=canonical),
        }
        href = patch_link("Sample/Alpha#1", "src/a small b test.rs", "--line", "3", "--html")
        assert href == escape(routes["new"], quote=True)
        working_href = worktree_link("untracked", added, "--line", "2",
                                     "--line-text", "A new file reference", "--html")
        assert working_href == escape(routes["untracked"], quote=True)
        assert patch_link("sample/alpha#1", "docs/café & %+.md").endswith(
            "file=docs%2Fcaf%C3%A9%20%26%20%25%2B.md"
        )
        for name, args in [("../outside", []), ("src/file.rs", ["--side", "old"]),
                           ("src/file.rs", ["--also-file", "../outside"]),
                           ("src/file.rs", ["--also-file", "src/file.rs"]),
                           ("src/file.rs", ["--also-hunk", "../outside", "1", "new", ""]),
                           ("src/file.rs", ["--line", "3", "--also-hunk", "src/file.rs", "3", "new", "same"]),
                           ("/absolute", []), ("src/file.rs", ["--line", "0"]),
                           ("src/file.rs", ["--line-text", "42"]),
                           ("src/file.rs", ["--line", "1", "--line-text", "a\nb"]),
                           ("src/file.rs", ["--line", "1", "--line-text", " "]),
                           ("src/file.rs", ["--line", "1", "--line-text", "é" * 161])]:
            error = subprocess.run(host + ["report-patch-link", "sample/alpha#1", name, *args],
                                   env=env, text=True, capture_output=True)
            assert error.returncode != 0 and not error.stdout, (name, args)
        for args in [("--worktree", "committed", tracked),
                     ("--worktree", "unstaged", tracked, *fixed_base),
                     ("--worktree", "committed", tracked, "--base", "--not-a-branch"),
                     ("--worktree", "staged", tracked, "--also-file", tracked)]:
            error = subprocess.run(host + ["report-patch-link", *args], cwd=work, env=env,
                                   text=True, capture_output=True)
            assert error.returncode != 0 and not error.stdout, args
        page.write_text(f'<a href="{href}">Open patch</a>\n<a href="{working_href}">Open working-copy patch</a>'
                        '\n<a href="appendix/route%20notes.html">Read the route notes</a>')
        for provider, target in first.items():
            report_env = dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"])
            folder = Path(subprocess.check_output(host + ["report-dir"], env=report_env, text=True).strip())
            appendix = folder / "appendix" / "route notes.html"
            appendix.parent.mkdir()
            appendix.write_text("<p>The new route keeps the café parser deterministic.</p>")
            output = subprocess.check_output(host + ["publish-report", str(page)], env=report_env)
            if bridge_stub and provider == "claude":
                ready = terminal_report.with_suffix(".ready")
                ready.write_bytes(output)
                ready.replace(terminal_report)
        claude = first["claude"]
        marked_question = subprocess.check_output(host + [
            "ask", "--key", "marked-review-line", "--review", "sample/alpha#1",
            "--file", tracked, "--find", "42", "Why is this the right threshold?",
        ], env=dict(env, REX_SESSION=claude["session"], REX_BLOCK=claude["block"]), text=True).strip()
        ambiguous_question = subprocess.check_output(host + [
            "ask", "--key", "ambiguous-review-line", "--review", "sample/alpha#1",
            "--file", tracked, "--find", "// Unchanged context.", "Which repeated context line?",
        ], env=dict(env, REX_SESSION=claude["session"], REX_BLOCK=claude["block"]), text=True).strip()
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if bridge_stub or sys.platform == "darwin":
            home = root / "report-proof-home"
            home.mkdir(mode=0o700)
            proof_env["HOME"] = str(home)
        if bridge_stub:
            proof_env["COLLIE_REPORT_BRIDGE_FIXTURE"] = str(root / "webkit-click")
        report_env = dict(
            proof_env, COLLIE_REVIEW_RESTORE_PROOF="report-links",
            COLLIE_REPORT_LINK_TASKS=json.dumps(first), COLLIE_REPORT_LINK_ROUTES=json.dumps(routes),
            COLLIE_MARKED_REVIEW_QUESTION=marked_question,
            COLLIE_AMBIGUOUS_REVIEW_QUESTION=ambiguous_question,
        )
        if os.environ.get("COLLIE_TEST_REPORT_PASTE_GATE"):
            gate = root / "review-paste"
            path, _, _ = interrupted_transport(root, socket, stack, hold_paste=gate)
            report_env.update(COLLIE_SOCKET=str(path), COLLIE_REPORT_PASTE_GATE=str(gate))
        cmd = [str(binary), "--proof", str(artifacts)]
        if bridge_stub and os.environ.get("COLLIE_TEST_REPORT_RELOCATION"):
            new = rpc("session.create", {"label": "Moved report task", "initial_windows": [
                {"layout": {"block": {"label": "Moved report terminal",
                    "flavor": "com.superlogical.terminal.shell",
                    "options": {"shell": "none", "cwd": str(work), "command": ["/bin/cat"]}}}}
            ]})
            target = {"session": new["session_id"], "block": new["initial_windows"][0]["block_ids"][0]}
            signal = root / "move-report"
            proof = subprocess.Popen(cmd, env=dict(
                report_env, COLLIE_REPORT_RELOCATION=json.dumps({"target": target, "signal": str(signal)}),
            ))
            try:
                def requested_move():
                    assert proof.poll() is None, "Review quit before the report relocation"
                    return signal.is_file()

                eventually(requested_move, seconds=30)
                for provider, conversation, destination in (
                    ("claude", conversations["claude"], target),
                    ("codex", str(uuid4()), claude),
                ):
                    subprocess.run(host + [f"{provider}-hook"], input=json.dumps({
                        "hook_event_name": "SessionStart", "source": "startup", "session_id": conversation,
                        "cwd": str(work), "session_title": f"{provider.title()} report relocation fixture",
                    }), env=dict(env, REX_SESSION=destination["session"], REX_BLOCK=destination["block"]),
                        check=True, text=True, stdout=subprocess.DEVNULL)
                assert proof.wait(timeout=35) == 0
            finally:
                stop(proof)
        else:
            subprocess.run(cmd, check=True, timeout=35, env=report_env)
        return
    if os.environ.get("COLLIE_TEST_WAIT_LINKS"):
        verify_wait_links(root, env, host, request, first, restart_service)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_TASK_REUSE"):
        verify_review_task_reuse(root, request, expect_error, restart_service, rpc, canonical, fork)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_REFRESH_PATCH"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="refresh-patch"))
        return
    if focus := os.environ.get("COLLIE_TEST_REVIEW_INITIAL_PATCH_FOCUS"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"initial-patch-focus:{focus}"))
        return
    if review_cursor:
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="agent-cursor"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_QUESTION_PANE"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "questions-pane-home")
        args = [str(binary), "--profile", "review-questions-fixture", "--proof", str(artifacts)]
        subprocess.run(args, check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"question-pane:{question}"))
        subprocess.run(args, check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="question-pane-reopen"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_QUEUE_HINTS"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="queue-hints"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_AGENT_AUTO"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "agent-auto-home")
        subprocess.run([str(binary), "--profile", "agent-auto-fixture", "--proof", str(artifacts)],
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"agent-auto:{question}"),
                       check=True, timeout=35)
        return
    if any(os.environ.get(mode) for mode in (
        "COLLIE_TEST_REVIEW_AGENT_SWITCH", "COLLIE_TEST_REVIEW_COMPACT_AGENT_BAR",
        "COLLIE_TEST_REVIEW_COMPOSER_DRAFTS",
    )):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="agent-switch"))
        if os.environ.get("COLLIE_TEST_REVIEW_COMPOSER_DRAFTS"):
            if sys.platform == "darwin":
                settings = Path(env["HOME"]) / "Library" / "Application Support" / "Collie"
            saved = json.loads((settings / "command.json").read_text())
            drafts = saved["terminal_drafts"]["phone-review-test"]
            assert {(entry["review"], entry["text"]) for entry in drafts} == {
                (True, "Draft for the Claude review"),
                (True, "Draft for the Codex review\n\nPlease explain the error check."),
            }, drafts
        return
    if os.environ.get("COLLIE_TEST_REVIEW_AGENT_SIDE"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "agent-side-home")
        for mode in (question, "reopen"):
            subprocess.run([str(binary), "--profile", "agent-side-fixture", "--proof", str(artifacts)],
                           env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"agent-side:{mode}"),
                           check=True, timeout=35)
        return
    if os.environ.get("COLLIE_TEST_REVIEW_RECENT_POSITIONS"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "recent-review-home")
        for stage in ("save", "reopen"):
            subprocess.run(
                [str(binary), "--profile", "recent-position-fixture", "--proof", str(artifacts)],
                env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"recent-positions:{stage}"),
                check=True, timeout=35,
            )
        return
    if os.environ.get("COLLIE_TEST_REVIEW_KEY_RENDER"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="key-render"))
        return
    if scrollbar:
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="scrollbar"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_CLIPBOARD_IMAGE"):
        png = base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6xkAAAAASUVORK5CYII="
        )
        (root / "clipboard-fixture.png").write_bytes(png)
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="clipboard-image"))
        stored = [path.read_bytes() for path in (root / "hq" / "clipboard-images").glob("collie-image-*.png")]
        assert len(stored) == 5 and stored.count(png) == 4
        converted, = (data for data in stored if data != png)
        assert converted[:8] == b"\x89PNG\r\n\x1a\n"
        assert converted[16:24] == b"\x00\x00\x00\x01\x00\x00\x00\x02", "JPEG orientation was lost"
        return
    if os.environ.get("COLLIE_TEST_REVIEW_CARET"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"agent-caret:{question}"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_AGENT_CONTEXT"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="agent-context"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_LINK_OPEN"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35,
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="link-open"))
        return
    if os.environ.get("COLLIE_TEST_REVIEW_DRAFT_LIBRARY"):
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / "draft-library-home")
            config = Path(proof_env["HOME"]) / "Library" / "Application Support" / "Collie"
        else:
            config = settings
        profile = config / "profiles" / "draft-library-fixture"
        profile.mkdir(parents=True)
        path = profile / "command.json"
        drafts = [{
            "anchor": {"pr": "sample/alpha#2", "path": "old/keep.rs", "line": 12,
                       "left": False, "signature": "earlier-version"},
            "body": "A draft for a departed review.",
        }, *({
            "anchor": {"pr": f"sample/inactive#{number}", "path": "src/lib.rs", "line": 1,
                       "left": False, "signature": f"fixture-{number}"},
            "body": f"Detached draft {number}",
        } for number in range(1, 128))]
        if os.environ.get("COLLIE_TEST_DRAFT_FILTER_STRESS"):
            for draft in drafts[1:]:
                draft["kind"] = "question"
                draft["source_context"] = "Recorded source for the review about the parser.\n" * 128
        path.write_text(json.dumps({"review_drafts": drafts}))
        subprocess.run([str(binary), "--profile", "draft-library-fixture", "--proof", str(artifacts)],
                       env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF="draft-library"), check=True, timeout=45)
        saved = json.loads(path.read_text())["review_drafts"]
        assert len(saved) == 128 and saved[0]["body"] == "A note for the current review."
        assert saved[1:] == drafts[1:]
        return
    patch_proof = next((mode for mode in ("viewed", "drafts")
                        if os.environ.get(f"COLLIE_TEST_REVIEW_{mode.upper()}")), None)
    if patch_proof:
        proof_env.pop("COLLIE_REVIEW_PROOF")
        if sys.platform == "darwin":
            proof_env["HOME"] = str(root / f"{patch_proof}-home")
        stages = ("start", "reopen", "shifted", "updated", "moved") if patch_proof == "drafts" else ("start", "reopen", "updated")
        patch_path = root / "fixture.diff"
        patch = patch_path.read_bytes()
        for stage in stages:
            if stage == "shifted":
                assert b"@@ -1,5 +1,6 @@" in patch
                patch_path.write_bytes(patch.replace(b"@@ -1,5 +1,6 @@", b"@@ -6,5 +6,6 @@", 1))
            elif stage == "updated":
                assert b"+    42" in patch
                patch_path.write_bytes(patch.replace(b"+    42", b"+    43", 1))
            subprocess.run([str(binary), "--profile", f"{patch_proof}-fixture", "--proof", str(artifacts)],
                           env=dict(proof_env, COLLIE_REVIEW_RESTORE_PROOF=f"{patch_proof}:{stage}"),
                           check=True, timeout=28)
        return
    if os.environ.get("COLLIE_TEST_PR_FEEDBACK"):
        verify_my_pr_feedback(root, binary, artifacts, proof_env, host, first["codex"], canonical)
        return
    if os.environ.get("COLLIE_TEST_PR_INSPECTOR"):
        verify_command_pull_rail(work, binary, artifacts, proof_env, host, rpc, request)
        return
    if wait_proof:
        run_waits(root, binary, artifacts, proof_env, request, first, restart_service, rpc)
        return
    if notification_route:
        verify_notification_routes(binary, artifacts, proof_env, request, first, rpc)
        return
    if os.environ.get("COLLIE_REVIEW_ALERT_PROOF"):
        run_review_alerts(root, binary, artifacts, proof_env, request, restart_service)
        return
    soak = int(proof_env.get("COLLIE_REVIEW_SOAK_SECONDS", "0"))
    compact = os.environ.get("COLLIE_TEST_REVIEW_COMPACT")
    profile = ["--profile", "compact-review-fixture"] if compact else []
    subprocess.run([str(binary), *profile, "--proof", str(artifacts)], env=proof_env,
                   check=True, timeout=85 + soak)
    if fullscreen or compact or os.environ.get("COLLIE_TEST_REVIEW_READING"):
        return
    assert Path((root / "tuicr-cwd-2").read_text()).resolve() == (work / "src").resolve()
    assert Path((root / "tuicr-cwd-7").read_text()).resolve() == canonical.resolve()
    with ThreadPoolExecutor(max_workers=2) as pool:
        opened_first = list(pool.map(lambda _: request(route, {"pr": "Sample/Alpha#7"}), range(2)))
    (root / "saved-first-review").touch()
    assert opened_first[0] == opened_first[1] == request(route, {"slug": "gh:sample/alpha/pr/7"})
    terminal = dict(key="sample/alpha#7", **opened_first[0])
    assert terminal in request("/v1/review").get("open_diffs", []), "Review feed omitted the open PR diff terminal"
    print("PASS first-time tuicr opens in the verified linked cwd or canonical checkout and shares saved identity")
    if os.environ.get("COLLIE_TEST_REVIEW_RESTORE"):
        restore_env = dict(proof_env)
        if sys.platform == "darwin":
            restore_env["HOME"] = str(root / "app-home")
            profile_home = Path(restore_env["HOME"]) / "Library" / "Application Support" / "Collie"
        else:
            profile_home = settings
        for stage in (f"save:{question}", "reopen"):
            subprocess.run([str(binary), "--profile", "fixture-review", "--proof", str(artifacts)],
                           env=dict(restore_env, COLLIE_REVIEW_RESTORE_PROOF=stage),
                           check=True, timeout=35)
            saved = json.loads((profile_home / "profiles" / "fixture-review" / "command.json").read_text())
            bookmark = saved["last_review"]
            assert saved["review_queue_width"] == 332
            assert saved["review_companion_height"] == 212
            assert saved["review_tuicr_width"] == 532
            digest = bookmark["position"].pop("line_digest")
            assert len(digest) == 32 and all(type(byte) is int and 0 <= byte <= 255 for byte in digest)
            assert bookmark == {"key": "sample/alpha#1", "native": True, "agent": first["claude"],
                                "position": {"path": "src/large.txt", "location": {"New": 23991}, "highlight": True}}, bookmark
    with ThreadPoolExecutor(max_workers=2) as pool:
        opened = list(pool.map(
            lambda _: request("/v1/review/tuicr", {"slug": "gh:sample/alpha/pr/1"}), range(2)
        ))
    assert opened[0] == opened[1] and opened[0]["session"] not in {p["session"] for p in first.values()}
    if os.environ.get("COLLIE_TEST_REVIEW_RESTORE"):
        saved_target = json.dumps({"tuicr": opened[0], "agent": first["claude"]})
        reopen = [str(binary), "--profile", "fixture-review-tuicr", "--proof", str(artifacts)]
        def prove_tuicr_restore(stage):
            subprocess.run(reopen, env=dict(restore_env, COLLIE_REVIEW_RESTORE_PROOF=stage),
                           check=True, timeout=35)
        prove_tuicr_restore("save-tuicr")
        before_restore = rpc("session.list", {})["sessions"]
        prove_tuicr_restore(f"reopen-tuicr:{saved_target}")
        assert rpc("session.list", {})["sessions"] == before_restore
        stored = profile_home / "profiles" / "fixture-review-tuicr" / "command.json"
        contents = stored.read_bytes()
        saved = json.loads(contents)
        assert saved["last_review"] == {
            "key": "sample/alpha#1", "native": False, "position": None, "tuicr": opened[0],
            "agent": first["claude"],
        }
        foreign = {"tuicr": opened_first[0], "agent": first["codex"]}
        saved["last_review"].update(foreign)
        stored.write_text(json.dumps(saved))
        try:
            prove_tuicr_restore("foreign-bookmark:" + json.dumps(foreign))
        finally:
            stored.write_bytes(contents)
        assert rpc("session.list", {})["sessions"] == before_restore
        print("PASS reopening cannot route to a tuicr or agent terminal linked to another PR")
    old = {"session_id": opened[0]["session"], "block_id": opened[0]["block"]}
    rpc("com.superlogical.terminal.write", {**old, "args": {"data": "exit review fixture\r"}})

    def review_exited():
        sessions = rpc("session.list", {})["sessions"] or []
        if not any(session["session_id"] == old["session_id"] for session in sessions):
            return True
        blocks = rpc("session.list_blocks", {"session_id": old["session_id"]})["blocks"] or []
        if not any(block["block_id"] == old["block_id"] for block in blocks):
            return True
        try:
            return rpc("com.superlogical.terminal.process", {**old, "args": {}})["last_exit"]
        except subprocess.CalledProcessError:
            return False

    eventually(review_exited)
    if os.environ.get("COLLIE_TEST_REVIEW_RESTORE"):
        before_restore = rpc("session.list", {})["sessions"]
        prove_tuicr_restore(f"retired-tuicr:{saved_target}")
        assert rpc("session.list", {})["sessions"] == before_restore
        print("PASS a retired tuicr bookmark opens its PR without starting a replacement terminal")
    assert request("/v1/review/tuicr", {"slug": "gh:sample/alpha/pr/1"}) != opened[0]
    after = {provider: [(block["block_id"], block["window_id"]) for block in blocks]
             for provider, blocks in placements().items()}
    assert before == after
    assert Path(env["TUICR_REVIEWS_FILE"]).read_bytes() == registry_before
    assert (root / "review-manifest.json").read_bytes() == manifest_before
    for provider, number in (("claude", 1), ("codex", 2)):
        record = json.loads((root / f"launched-{provider}-{number}.json").read_text())
        assert record["review"] == f"sample/alpha#{number}"
        prompt = record["argv"][-1]
        assert f"https://github.com/sample/alpha/pull/{number}" in prompt
        assert "without changing files or posting to GitHub" in prompt
        assert ("Walk me through" if provider == "claude" else "in depth") in prompt
    first_review = json.loads((root / "launched-codex-7.json").read_text())
    # macOS reports the temporary folder as /private/var or /var depending on who asks.
    assert first_review["review"] == "sample/alpha#7" and Path(first_review["cwd"]).resolve() == canonical.resolve(), \
        first_review["cwd"]
    assert "Do a quick review" in first_review["argv"][-1]
    print("PASS Review launch selects the exact checkout or returns an actionable missing-checkout error")
    print("PASS Review API authorization, response limit, process reopen, concurrent reuse, and stable agent placements")
    verify_review_intents(root, request, expect_error, canonical)
    verify_pending_launch(root, binary, artifacts, proof_env, request, expect_error, restart_service, rpc, canonical)
    verify_queue_mutations(root, request, expect_error)
    check_schedule(root, host, env, stack, ["sample/alpha"])
    if os.environ.get("COLLIE_TEST_LARGE_QUEUE"):
        verify_large_queue(root, settings, binary, artifacts, proof_env)


def verify_large_queue(root, settings, binary, artifacts, env):
    (settings / "review.json").write_text(json.dumps({
        "repositories": [f"scale/repo{index:02}" for index in range(1, 25)],
        "working_hours": None,
    }))
    scale_env = dict(env, COLLIE_REVIEW_QUEUE_PROOF="1")
    scale_env.pop("COLLIE_REVIEW_PROOF")
    command = [str(binary), "--proof", str(artifacts)]
    if os.environ.get("COLLIE_TEST_INTERFACE_THEME") == "live":
        (root / "theme-overview.md").write_text(
            "Use a bounded cache for prepared statements.\n\n"
            "| Check | Expected |\n| --- | --- |\n| Capacity | 32 entries |\n\n"
            "```rust\nlet capacity = 32;\n```\n\n"
            "- [x] Keep query results unchanged\n"
        )
        command.extend(["--profile", "appearance-fixture"])
        subprocess.run(command, env=scale_env, check=True, timeout=35)
        scale_env["COLLIE_TEST_INTERFACE_THEME"] = "reopen"
    subprocess.run(command, env=scale_env, check=True, timeout=35)


def verify_wide_discussion(root, binary, artifacts, env, request):
    person = {"login": "reviewer", "__typename": "User"}
    threads, pages = [], {}
    for index in range(8):
        key = f"wide-{index}"
        lead = {"id": f"{key}-root", "author": person, "bodyText": "An earlier review",
                "createdAt": "2026-01-01T00:00:00Z"}
        records = [lead, *({"id": f"{key}-{reply}", "author": person, "bodyText": "🙂" * 280,
                            "createdAt": f"2030-01-01T00:{reply:02}:00Z"} for reply in range(26))]
        pages[key] = records
        threads.append({"id": key, "path": "src/a small b test.rs", "line": 3, "diffSide": "RIGHT",
                        "isResolved": False, "isOutdated": False,
                        "comments": {"totalCount": len(records), "nodes": [lead]},
                        "recent": {"nodes": records[-5:]}})
    (root / "wide-discussion").touch()
    (root / "my-discussion-pages.json").write_text(json.dumps(pages))
    (root / "my-discussion.json").write_text(json.dumps({"data": {"viewer": {"login": "dev"},
        "repository": {"pullRequest": {"author": {"login": "dev"}, "reviewThreads": {"nodes": threads},
            "comments": {"nodes": [{"author": {"login": "dev"}, "createdAt": "2026-01-02T00:00:00Z"}]}},
        }}}))
    overview = request("/v1/review/pull/refresh?sample/alpha%232")
    assert len(json.dumps(overview).encode()) > 512 * 1024
    assert not overview["discussion"]["feedback_incomplete"]
    env.pop("COLLIE_REVIEW_PROOF")
    subprocess.run([str(binary), "--proof", str(artifacts)], env=dict(
        env, COLLIE_REVIEW_RESTORE_PROOF="wide-discussion",
    ), check=True, timeout=35)


def verify_pinned_patch(root, work, binary, artifacts, env, request, expect_error, feed, rpc):
    manifest_path = root / "review-manifest.json"
    manifest_before = manifest_path.read_bytes()
    manifest = json.loads(manifest_before)
    entry = next(row for row in feed["agent_reviews"] if row["title"] == "Review the pinned commits")
    git = ["git", "-C", str(work), "-c", "user.name=Review Fixture", "-c", "user.email=fixture@example.invalid"]
    file = work / "src" / "a small b test.rs"
    file.write_text(file.read_text().replace("    42", "    99999"))
    subprocess.run(git + ["add", "--", str(file)], check=True)
    subprocess.run(git + ["commit", "-qm", "Advance the reviewed topic"], check=True)
    file.write_text(file.read_text().replace("    99999", "    88888"))
    subprocess.run(git + ["add", "--", str(file)], check=True)
    index_before = (work / ".git" / "index").read_bytes()
    base, head = manifest["base"]["sha"], manifest["head"]["sha"]
    route = f"/v1/review/agent-patch?slug={entry['slug']}&base={base}&head={head}"
    expect_error(404, route, auth=False)
    patch = request(route)
    assert b"+    42" in patch and b"99999" not in patch and b"88888" not in patch
    assert "changed" in expect_error(409, route.replace(head, "f" * 40))
    notes_route = route.replace("/agent-patch?", "/agent-comments?")
    expect_error(404, notes_route, auth=False)
    comments = request(notes_route)
    assert comments["session"] == (root / "pinned-tuicr-session").read_text()
    assert [(note["old"], note["start"]) for note in comments["comments"]] == [
        (False, 3), (True, 2), (False, None)]
    assert comments["comments"][0]["body"] == "Check this path.\n    Keep the café branch explicit."
    assert "changed" in expect_error(409, notes_route.replace(head, "f" * 40))
    from hq_git import read_pinned_patch
    try:
        read_pinned_patch(str(work), shutil.which("git"), base, "f" * 40)
    except ValueError as error:
        assert "pinned" in str(error).lower()
    else:
        raise AssertionError("A missing pinned commit was treated as an empty patch")
    assert manifest_path.read_bytes() == manifest_before
    new_head = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    from hq_git import git_command
    from hq_review import matches_pinned_session
    identity = f"{work.name}@fixture-feature/commits/"
    parent = subprocess.check_output(git + ["rev-parse", f"{head}^1"], text=True).strip()
    sibling = subprocess.check_output(
        git + ["commit-tree", f"{head}^{{tree}}", "-p", parent, "-m", "Unrelated sibling"],
        text=True,
    ).strip()
    command = [*git_command(shutil.which("git")), "--no-replace-objects"]
    for start, finish in ((sibling, head), (head, sibling)):
        assert not matches_pinned_session(command, str(work), f"{identity}{start}..{finish}", base, head), (
            "A saved tuicr session accepted a sibling outside the pinned range"
        )
    for start, finish in ((head, new_head), (new_head, head)):
        assert matches_pinned_session(command, str(work), f"{identity}{start}..{finish}", base, new_head)
    next_manifest = root / "next-pinned-manifest.json"
    next_manifest.write_bytes(manifest_before)
    transition = [
        "agent-flow", "review", "transition", "--manifest", str(next_manifest),
        "--actor", "Fixture reviewer", "--reason", "Exercise a new recorded patch",
        "--evidence", str(root / "tuicr-fixture-evidence.txt"),
    ]
    for status, generation, extra in (
        ("changes_requested", "1", []),
        ("review_ready", "2", ["--head-sha", new_head]),
    ):
        subprocess.run(transition + ["--to", status, "--expected-generation", generation] + extra,
                       env=env, check=True, stdout=subprocess.DEVNULL)
    env.pop("COLLIE_REVIEW_PROOF")
    next_manifest_bytes = next_manifest.read_bytes()
    tuicr_route = "/v1/review/tuicr-pinned"
    older_scope = {"slug": entry["slug"], "base": base, "head": head}
    expect_error(404, tuicr_route, older_scope, auth=False)
    assert "changed" in expect_error(409, tuicr_route, dict(older_scope, head=new_head))
    profile = "pinned-" + uuid4().hex[:16]
    config = (Path.home() / "Library" / "Application Support" / "Collie" if sys.platform == "darwin"
              else Path(env["XDG_CONFIG_HOME"]) / "collie")
    profile_dir = config / "profiles" / profile
    proof = [str(binary), "--profile", profile, "--proof", str(artifacts)]

    def prove(mode, **extra_env):
        subprocess.run(proof, env=dict(env, COLLIE_REVIEW_RESTORE_PROOF=f"{mode}:{entry['slug']}", **extra_env),
                       check=True, timeout=45)

    try:
        prove("pinned-patch")
        saved = json.loads((profile_dir / "command.json").read_text())["last_review"]
        assert saved["pinned"] == {"base": base, "head": head}
        digest = saved["position"].pop("line_digest")
        assert len(digest) == 32 and all(isinstance(byte, int) and 0 <= byte <= 255 for byte in digest)
        assert saved["position"] == {"path": "src/a small b test.rs", "location": {"New": 3}, "highlight": True}
        assert "another commit range" in expect_error(409, notes_route.replace(head, new_head))
        assert "changed" in expect_error(409, tuicr_route, older_scope)
        prove("stale-pinned-bookmark")
        manifest_path.write_bytes(manifest_before)
        subprocess.run(git + ["update-ref", "refs/heads/fixture-feature", head, new_head], check=True)
        request("/v1/review/refresh", {})
        eventually(lambda: any(row["slug"] == entry["slug"] and row["health"] == "current"
                               and (row.get("pinned_range") or {}).get("head") == head
                               for row in request("/v1/review")["agent_reviews"]))
        prove("restore-pinned-bookmark")
        # The tuicr proof starts from a newly opened queue without a patch bookmark.
        (profile_dir / "command.json").unlink()
        next_manifest.write_bytes(next_manifest_bytes)
        (root / "previous-pinned-manifest.json").write_bytes(manifest_before)
        prove("pinned-tuicr")
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            targets = db.execute("SELECT session, block FROM review_terminals WHERE slug LIKE ?",
                                 (entry["slug"] + ":%",)).fetchall()
            original = db.execute("SELECT session, block FROM review_terminals WHERE slug = ?",
                                  (f"{entry['slug']}:{base}...{head}",)).fetchone()
        assert len(set(targets)) == 2
        assert original
        expected = dict(zip(("session", "block"), original))
        restore = "/v1/review/tuicr-restore"
        saved_scope = dict(older_scope, expected=expected)
        assert request(restore, saved_scope) == {**expected, "range": {"base": base, "head": head}}
        wrong = dict(saved_scope, expected={**expected, "block": f"block:{uuid4()}"})
        assert "closed or changed" in expect_error(409, restore, wrong)
        assert "changed" in expect_error(409, restore, dict(saved_scope, head=new_head))
        prove("restore-pinned-tuicr", COLLIE_PINNED_TUICR_TARGET=json.dumps(expected))
        for session, block in targets:
            process = rpc("com.superlogical.terminal.process", {"session_id": session, "block_id": block, "args": {}})
            assert process.get("last_exit") is None, "Changing pins stopped the existing tuicr process"
        rpc("block.close", {"session_id": expected["session"], "block_id": expected["block"]})
        assert "closed or changed" in expect_error(409, restore, saved_scope)
        with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
            assert db.execute("SELECT session, block FROM review_terminals WHERE slug = ?",
                              (f"{entry['slug']}:{base}...{head}",)).fetchone() == original
    finally:
        manifest_path.write_bytes(manifest_before)
        subprocess.run(git + ["update-ref", "refs/heads/fixture-feature", new_head], check=True)
        if profile_dir.is_dir():
            shutil.rmtree(profile_dir)
    assert (work / ".git" / "index").read_bytes() == index_before
    print("PASS native worktree patch uses the immutable manifest range after both branches advance")
    print("PASS saved tuicr notes stay on exact old and new sides and never carry to another commit range")


def verify_my_pr_feedback(root, binary, artifacts, env, host, target, canonical):
    owner_env = dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"])
    subprocess.run(host + ["link-pr", "--remove", "sample/alpha#2"], env=owner_env, check=True)
    client_env = dict(env, COLLIE_REVIEW_FEEDBACK_PROOF="1")
    client_env.pop("COLLIE_REVIEW_PROOF")
    subprocess.run([str(binary), "--proof", str(artifacts)], env=client_env, check=True, timeout=30)
    launched = json.loads((root / "launched-claude-2.json").read_text())
    assert launched["review"] == "sample/alpha#2" and Path(launched["cwd"]).resolve() == canonical.resolve()
    prompt = launched["argv"][-1]
    assert "Draft a response to the new feedback" in prompt
    assert "https://github.com/sample/alpha/pull/2" in prompt
    assert "without changing files or posting to GitHub" in prompt
    print("PASS unlinked My PR feedback starts in the canonical checkout with the exact read-only prompt")


def write_my_discussion(path):
    all_comments = {}

    def note(identifier, login, body, when, actor="User"):
        return {
            "id": identifier, "author": {"login": login, "__typename": actor},
            "bodyText": body, "createdAt": when,
            "url": f"https://github.com/sample/alpha/pull/2#discussion_{identifier}",
        }

    def thread(identifier, lead, replies=(), *, resolved=False):
        comments = [lead, *replies]
        all_comments[identifier] = comments
        return {
            "id": identifier, "path": "src/a small b test.rs", "line": 3, "diffSide": "RIGHT",
            "isResolved": resolved, "isOutdated": False,
            "comments": {"totalCount": len(comments), "nodes": [lead]},
            "recent": {"nodes": comments[-5:]},
        }

    old = "2026-01-04T16:00:00Z"
    own = "2026-01-05T12:00:00Z"
    first = "2026-01-05T13:00:00Z"
    second = "2026-01-05T14:00:00Z"
    latest = "2026-01-05T15:00:00Z"
    bot = note("bot", "app", "Ignore this bot reply", second, "Bot")
    ignored = note("ignored", "config-ignored", "Ignore configured author", latest)
    answered = thread("answered", note("answered-origin", "reviewer", "Already answered", old),
                      [note("own-reply", "dev", "My own reply", own),
                       *(note(f"answered-bot-{index}", "app", "Ignore this bot reply", latest, "Bot")
                         for index in range(6))])
    first_body = "First new reply\n\n    keep_queue();\n\n" + "Detailed reproduction. " * 19 + "\nKeep the final step."
    first_reply = {**note("first", "reviewer", first_body, first), "body": first_body}
    has_replies = thread("has-replies", note("origin", "reviewer", "New replies on this thread", old),
                         [first_reply, bot,
                          note("second", "teammate", "Second new reply", second), ignored,
                          *(note(f"bot-{index}", "app", "Ignore this bot reply", latest, "Bot")
                            for index in range(4))])
    path.write_text(json.dumps({"data": {"viewer": {"login": "Dev"}, "repository": {"pullRequest": {
        "author": {"login": "dev"},
        "reviewThreads": {"pageInfo": {"hasPreviousPage": False}, "nodes": [
            answered, has_replies, thread("bot-only", bot),
            thread("resolved", note("resolved-note", "reviewer", "Already resolved", latest), resolved=True),
        ]},
        "comments": {"nodes": [
            note("old-comment", "reviewer", "Earlier conversation", old),
            note("new-comment", "reviewer", "Please clarify final status", latest),
            bot, ignored,
        ]},
        "reviews": {"nodes": []},
    }}}}))
    path.with_name("my-discussion-pages.json").write_text(json.dumps(all_comments))


def verify_command_pull_rail(work, binary, artifacts, env, host, rpc, request):
    write_my_discussion(work.parent / "my-discussion.json")
    setup_branch_pulls(work)
    providers = ("claude", "codex")
    layout = [
        {"label": f"Rail {name.title()}", "layout": {"block": {
            "label": f"Rail {name.title()}", "flavor": "com.superlogical.terminal.shell",
            "options": {"shell": "none", "cwd": str(work), "command": ["/bin/cat"]},
        }}}
        for name in providers
    ]
    created = rpc("session.create", {"label": "Review fixture space", "initial_windows": layout})
    targets = {}
    for name, window, own in zip(providers, created["initial_windows"], (1, 2), strict=True):
        target = {"session": created["session_id"], "block": window["block_ids"][0]}
        targets[name] = target
        hook_env = dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"])
        event = {"hook_event_name": "SessionStart", "source": "startup", "session_id": str(uuid4()),
                 "cwd": str(work), "session_title": f"Rail {name.title()}"}
        subprocess.run(host + [f"{name}-hook"], input=json.dumps(event), text=True, check=True,
                       env=hook_env, stdout=subprocess.DEVNULL)
        for number in (own, 4):
            subprocess.run(host + ["link-pr", f"sample/alpha#{number}"], check=True, env=hook_env)
    unlinked = rpc("session.create", {"label": "PR discovery fixture", "initial_windows": [layout[0]]})
    target = {"session": unlinked["session_id"], "block": unlinked["initial_windows"][0]["block_ids"][0]}
    targets["unlinked"] = target
    event = {"hook_event_name": "SessionStart", "source": "startup", "session_id": str(uuid4()),
             "cwd": str(work), "session_title": "Unlinked review task"}
    subprocess.run(host + ["claude-hook"], input=json.dumps(event), text=True, check=True,
                   env=dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"]),
                   stdout=subprocess.DEVNULL)
    request("/v1/waits", dict(targets["codex"], pr="sample/alpha#2", condition="approval",
                              note="Waiting for another reviewer"))
    verify_branch_pull_source(work, request, targets["codex"])
    client_env = dict(env, COLLIE_INSPECTOR_PRS_PROOF=json.dumps(targets))
    client_env.pop("COLLIE_REVIEW_PROOF")
    subprocess.run([str(binary), "--proof", str(artifacts)], env=client_env, check=True, timeout=45)
    feed = request("/v1/review")
    seen = next(pull for pull in feed["pulls"] if pull["key"] == "sample/alpha#2")
    assert seen["unanswered"] == 0 and seen["has_seen_mark"] and seen["feedback_seen_at"]
    discussion = request("/v1/review/pull?sample/alpha%232")["discussion"]
    assert [thread["id"] for thread in discussion["threads"]] == ["has-replies", "answered"]
    assert discussion["threads"][0]["feedback_times"] == ["2026-01-05T13:00:00Z", "2026-01-05T14:00:00Z"]
    first, second = discussion["threads"][0]["feedback_notes"]
    assert first["body"].startswith("First new reply") and "Keep the final step." not in first["body"]
    assert first["url"].endswith("#discussion_first") and second["url"].endswith("#discussion_second")
    assert first["copy_complete"] and "\n\n    keep_queue();\n\n" in first["copy_body"]
    assert first["copy_body"].endswith("Keep the final step.")
    assert not discussion["threads"][1]["feedback_times"]
    assert [note["fresh"] for note in discussion["conversation"]] == [True, False]
    print("PASS mark seen from Command reached HQ for that My PR")
    verify_long_discussion(work.parent, request)
    verify_overview_refresh_order(work.parent, request)


def verify_long_discussion(root, request):
    pages_path = root / "my-discussion-pages.json"
    initial_path = root / "my-discussion.json"
    pages = json.loads(pages_path.read_text())
    initial = json.loads(initial_path.read_text())
    comments = pages["has-replies"]
    second = next(note for note in comments if note["id"] == "second")
    comments[-4:-4] = [{
        **second, "id": f"later-{i}", "bodyText": f"Later human reply {i}",
        "createdAt": f"2026-01-05T14:0{i}:00Z",
        "url": f"https://github.com/sample/alpha/pull/2#discussion_later-{i}",
    } for i in range(1, 6)]
    oversized = next(note for note in comments if note["id"] == "later-5")
    oversized["body"] = oversized["bodyText"] = "λ" * 4000
    threads = initial["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
    thread = next(node for node in threads if node["id"] == "has-replies")
    thread["comments"]["totalCount"] = len(comments)
    thread["recent"]["nodes"] = comments[-5:]
    pages_path.write_text(json.dumps(pages))
    initial_path.write_text(json.dumps(initial))
    route = "/v1/review/pull/refresh?sample/alpha%232"
    data = request(route)["discussion"]
    thread = next(node for node in data["threads"] if node["id"] == "has-replies")
    assert not data["feedback_incomplete"] and len(thread["feedback_times"]) == 7
    assert thread["feedback_notes"][0]["url"].endswith("#discussion_first")
    clipped = thread["feedback_notes"][-1]
    assert not clipped["copy_complete"] and clipped["copy_body"] == "λ" * 2048
    failed = root / "fail-discussion-page"
    failed.touch()
    try:
        data = request(route)["discussion"]
        thread = next(node for node in data["threads"] if node["id"] == "has-replies")
        assert data["feedback_incomplete"] and not thread["feedback_notes"]
        assert thread["body"] == "New replies on this thread"
    finally:
        failed.unlink()
    data = request(route)["discussion"]
    assert not data["feedback_incomplete"] and len(data["threads"][0]["feedback_times"]) == 7
    print("PASS busy threads keep the first unread human reply and recover after a failed page")


def setup_branch_pulls(work):
    git = ["git", "-C", str(work)]
    subprocess.run(git + ["switch", "-q", "-c", "collie/branch-lookup"], check=True)
    subprocess.run(git + ["remote", "set-url", "origin", "https://github.com/example/fork.git"], check=True)
    subprocess.run(git + ["remote", "add", "upstream", "git@github.com:sample/alpha.git"], check=True)

    def pull(number, title, head="example/fork", branch="collie/branch-lookup", state="OPEN"):
        return {"number": number, "title": title, "headRepository": {"nameWithOwner": head},
                "headRefName": branch, "state": state}

    def repository(name, *pulls):
        return {"nameWithOwner": name, "pullRequests": {"nodes": pulls, "pageInfo": {"hasNextPage": False}}}

    (work.parent / "branch-pulls.json").write_text(json.dumps({"data": {
        "origin": repository("Example/Fork", pull(9, "Open companion PR in the fork")),
        "upstream": repository("Sample/Alpha", pull(7, "Review the branch in the upstream repository"),
                               pull(18, "Different fork", head="other/fork"),
                               pull(19, "Different branch case", branch="Collie/branch-lookup"),
                               pull(20, "Closed PR", state="CLOSED")),
    }}))


def verify_authoring_agents(root, work, fork, request, binary, artifacts, env, host, rpc):
    git = ["git", "-C", str(fork)]
    subprocess.run(git + ["switch", "-q", "-c", "fixture-feature"], check=True)
    subprocess.run(git + ["-c", "user.name=Review Fixture", "-c", "user.email=fixture@example.invalid",
                          "commit", "-qm", "Fork checkout", "--allow-empty"], check=True)
    detached = root / "detached-fork"
    subprocess.run(git + ["worktree", "add", "-q", "--detach", str(detached), "HEAD"], check=True)

    def open_agent(provider, title, directory):
        created = rpc("session.create", {"label": title, "initial_windows": [{"layout": {"block": {
            "label": title, "flavor": "com.superlogical.terminal.shell",
            "options": {"shell": "none", "cwd": str(directory), "command": ["/bin/cat"]},
        }}}]})
        session, block = created["session_id"], created["initial_windows"][0]["block_ids"][0]
        hook = {"hook_event_name": "SessionStart", "source": "startup",
                "session_id": str(uuid4()), "cwd": str(directory), "session_title": title}
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(hook), text=True, check=True,
                       env=dict(env, REX_SESSION=session, REX_BLOCK=block), stdout=subprocess.DEVNULL)
        return {"session": session, "block": block}

    first = open_agent("claude", "Claude branch owner", fork)
    open_agent("codex", "Same branch in upstream clone", work)
    open_agent("claude", "Detached checkout of the fork", detached)
    key = "sample/alpha#2"
    feed = eventually(lambda: loaded_feed(request))
    assert any(row["key"] == key and row.get("unanswered", 0) > 0 for row in feed["pulls"])

    def placements():
        return {row["session_id"]: rpc("session.list_blocks", {"session_id": row["session_id"]})["blocks"]
                for row in rpc("session.list", {})["sessions"]}

    def proof(name, address, *, other=None, unread=False):
        lookup = request("/v1/review/authoring-agents?key=" + quote(key, safe=""))
        expected = {tuple(address.values())}
        if other:
            expected.add(tuple(other.values()))
        assert {(row["session"], row["block"]) for row in lookup} == expected, lookup
        before = {session: [block["block_id"] for block in blocks] for session, blocks in placements().items()}
        config = {"target": address, "chooser": other is not None, "unread": unread}
        subprocess.run([str(binary), "--profile", f"authoring-{name}", "--proof", str(artifacts)],
                       env=dict(env, COLLIE_REVIEW_RESTORE_PROOF="authoring:" + json.dumps(config)),
                       check=True, timeout=35)
        after = {session: [block["block_id"] for block in blocks] for session, blocks in placements().items()}
        assert before == after, "Opening the author's task created or replaced a Rex pane"
        assert not request("/v1/attention")["review_links"], "Viewing an agent persisted a link"

    proof("unread", first, unread=True)
    request("/v1/review/seen", {"key": key, "clear": False})
    proof("seen", first)
    second = open_agent("codex", "Codex branch owner", fork)
    proof("choose", second, other=first)
    print("PASS My PRs reuses the exact live fork checkout and lets you choose between matching agents")


def verify_branch_pull_source(work, request, target):
    root = work.parent
    git = ["git", "-C", str(work)]
    agent = next(row for row in request("/v1/attention")["agents"]
                 if all(row[key] == value for key, value in target.items()))
    link = f"/v1/agents/{agent['id']}/pulls/branch"

    def fail(route=link, status=409, *, auth=True):
        try:
            request(route, auth=auth)
        except HTTPError as error:
            assert error.code == status
            return error.read().decode()
        raise AssertionError(f"Expected {status} for {route}")

    fail(auth=False, status=404)
    fail("/v1/agents/" + "0" * 32 + "/pulls/branch")
    result = request(link)
    assert result["branch"] == "collie/branch-lookup" and not result["partial"]
    assert [row["key"] for row in result["pulls"]] == ["example/fork#9", "sample/alpha#7"]
    (root / "branch-lookup-started").unlink()
    hold = root / "hold-branch-lookup"
    hold.touch()
    with ThreadPoolExecutor(max_workers=1) as pool:
        lookup = pool.submit(fail)
        try:
            eventually((root / "branch-lookup-started").exists)
            subprocess.run(git + ["switch", "-q", "-c", "another-branch"], check=True)
            assert request("/v1/attention")["agents"], "A slow branch lookup blocked attention"
        finally:
            hold.unlink()
        assert "checkout changed" in lookup.result()
    subprocess.run(git + ["switch", "-q", "-c", "develop"], check=True)
    assert "feature branch" in fail()
    subprocess.run(git + ["switch", "-q", "--detach"], check=True)
    assert "to a branch" in fail()
    subprocess.run(git + ["switch", "-q", "collie/branch-lookup"], check=True)
    print("PASS branch lookup matches the exact open head repository and branch, rejects stale and detached checkouts, and leaves attention responsive")


def verify_overview_refresh_order(root, request):
    coordinate = "sample/alpha%231"
    refresh = f"/v1/review/pull/refresh?{coordinate}"
    (root / "overview-hold-old").touch()
    with ThreadPoolExecutor(max_workers=2) as pool:
        older = pool.submit(request, refresh)
        eventually((root / "overview-old-started").exists)
        (root / "overview-refresh-fixed").touch()
        try:
            newer = request(refresh)
            assert newer["key"] == "sample/alpha#1" and newer["checks"]["failed"] == 0
        finally:
            (root / "overview-release-old").touch()
        assert older.result()["checks"] == newer["checks"]
    assert request(f"/v1/review/pull?{coordinate}")["checks"] == newer["checks"]
    print("PASS a slower earlier overview cannot replace a newer forced refresh in the HQ cache")


def verify_review_intents(root, request, expect_error, canonical):
    for provider in ("claude", "codex"):
        record = root / f"launched-{provider}-13.json"
        for intent, wording in (("walkthrough", "Walk me through"),
                                ("quick", "consequential correctness risks"),
                                ("detailed", "in depth"),
                                ("feedback", "Draft a response to the new feedback")):
            marker = f"Fixture request for {provider} {intent}"
            target = request("/v1/agents", {"provider": provider, "cwd": "", "title": marker,
                                    "review": "sample/alpha#13", "review_depth": intent,
                                    "prompt": marker})

            def get_launch():
                try:
                    data = json.loads(record.read_text())
                    return data if marker in data["argv"][-1] else None
                except (FileNotFoundError, json.JSONDecodeError):
                    return None

            launched = eventually(get_launch)
            assert Path(launched["cwd"]).resolve() == canonical.resolve() and launched["review"] == "sample/alpha#13"
            prompt = launched["argv"][-1]
            if provider == "claude" and intent in ("quick", "detailed"):
                # Claude reviews with the review-flow skill, the request as its focus.
                depth = " --depth quick" if intent == "quick" else ""
                assert prompt == f"/review-flow 13 --repo sample/alpha{depth} --focus '{marker}'", prompt
            else:
                assert "https://github.com/sample/alpha/pull/13" in prompt and wording in prompt
                assert "without changing files or posting to GitHub" in prompt
            tracked = next(agent for agent in request("/v1/attention")["agents"]
                           if all(agent[key] == value for key, value in target.items()))
            assert tracked["review_pr"] == "sample/alpha#13"
    expect_error(409, "/v1/agents", {"provider": "codex", "cwd": "", "title": "Bad intent",
                                     "review": "sample/alpha#13", "review_depth": "unknown"})
    print("PASS both providers receive walkthrough, quick, detailed, and feedback prompts in the exact checkout, "
          "Claude's reviews through review-flow")


def verify_review_task_reuse(root, request, expect_error, restart_service, rpc, canonical, fork):
    def launch(pr="sample/alpha#7", provider="codex", review_depth="quick", **options):
        return request("/v1/agents", dict({"review": pr, "provider": provider, "review_depth": review_depth,
                                         "cwd": "", "title": "Review reuse fixture", "reuse_review": True}, **options))

    def target(value):
        return {key: value[key] for key in ("session", "block")}

    with ThreadPoolExecutor(max_workers=2) as pool:
        concurrent = [target(value) for value in pool.map(lambda _: launch(), range(2))]
    pending, duplicate = concurrent
    assert pending == duplicate, "Concurrent launches made two Codex terminals for the same review"
    receipt = dict(pending, key="sample/alpha#7", provider="codex")
    eventually(lambda: receipt in request("/v1/attention")["review_launches"])
    restart_service()
    assert target(launch()) == pending, "An HQ restart duplicated a review waiting for hook trust"

    quick_claude = target(launch(provider="claude"))
    detailed_claude = target(launch(provider="claude", review_depth="detailed"))
    other_pr = target(launch(pr="sample/alpha#13", provider="claude"))
    grouped = [pending, quick_claude, detailed_claude, other_pr]
    assert len({value["block"] for value in grouped}) == 4
    assert {value["session"] for value in grouped} == {pending["session"]}, "A checkout acquired multiple default Review spaces"
    assert target(launch(provider="claude", review_depth="detailed")) == detailed_claude
    explicit_prompt = target(launch(provider="claude", review_depth="detailed", prompt="Investigate scheduling."))
    assert explicit_prompt["session"] == pending["session"] and explicit_prompt != detailed_claude
    fork_agent = target(launch(provider="claude", cwd=str(fork)))
    assert fork_agent["session"] != pending["session"], "Review reused another worktree’s space"
    assert target(launch(provider="claude", cwd=str(fork))) == fork_agent
    assert target(launch(provider="claude", cwd=str(canonical))) == quick_claude

    def linked_agent(address, pr):
        attention = request("/v1/attention")
        return next((agent for agent in attention["agents"] if target(agent) == address and any(
            link["key"] == pr and link["agent"] == agent["id"] for link in attention["review_links"]
        )), None)

    tracked = eventually(lambda: linked_agent(quick_claude, "sample/alpha#7"))
    assert tracked["review_pr"] == "sample/alpha#7"
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        db.execute("UPDATE agent_sessions SET review_pr = NULL WHERE id = ?", (tracked["id"],))
    assert linked_agent(quick_claude, "sample/alpha#7")["review_pr"] == "sample/alpha#7", "Older review task lost its intent"
    request(f"/v1/agents/{tracked['id']}/pulls", {"pr": "sample/alpha#7", "remove": True})
    assert next(agent for agent in request("/v1/attention")["agents"] if agent["id"] == tracked["id"])["review_pr"] is None
    new_link = target(launch(provider="claude"))
    assert new_link != quick_claude and new_link["session"] == pending["session"]
    rpc("block.close", {"session_id": pending["session"], "block_id": pending["block"]})
    replacement = target(launch())
    assert replacement["session"] == pending["session"] and replacement["block"] != pending["block"]
    for reuse in (True, False):
        assert "Choose a Git checkout of sample/alpha" in expect_error(
            409, "/v1/agents", {"provider": "claude", "cwd": str(root), "title": "Incorrect checkout",
                               "review": "sample/alpha#7", "reuse_review": reuse})
    separate = target(launch(provider="claude", cwd=str(canonical), reuse_review=False))
    assert separate["session"] != pending["session"] and separate != new_link
    print("PASS concurrent and restarted Review launches preserve live intent-specific terminals and exact repository spaces")


def verify_pending_launch(root, binary, artifacts, env, request, expect_error, restart_service, rpc, canonical):
    (root / "pending-companion").touch()

    def launch():
        target = request("/v1/agents", {"provider": "codex", "cwd": str(canonical),
                                       "title": "Pending Codex fixture", "review": "sample/alpha#1"})
        receipt = dict(target, key="sample/alpha#1", provider="codex")
        eventually(lambda: receipt in request("/v1/attention")["review_launches"])
        return target, receipt

    target, receipt = launch()
    restart_service()
    assert receipt in request("/v1/attention")["review_launches"]
    assert "no longer linked" in expect_error(409, "/v1/review/tuicr",
                                             {"pr": "sample/alpha#2", "agent": target})
    assert request("/v1/review/tuicr", {"pr": "sample/alpha#1", "agent": target})
    client_env = dict(env, COLLIE_REVIEW_PENDING_PROOF=json.dumps(target))
    client_env.pop("COLLIE_REVIEW_PROOF")
    subprocess.run([str(binary), "--proof", str(artifacts)], env=client_env, check=True, timeout=35)
    assert receipt not in request("/v1/attention")["review_launches"]
    target, receipt = launch()
    rpc("block.close", {"session_id": target["session"], "block_id": target["block"]})
    eventually(lambda: receipt not in request("/v1/attention")["review_launches"])
    print("PASS closing an untrusted terminal removes its pending launch from the exact PR")


def watched_pull(title, timestamp, *, state="OPEN", decision="APPROVED", login="ci[bot]", checks="FAILURE"):
    return {
        "title": title, "state": state, "merged": state == "MERGED",
        "reviewDecision": decision, "updatedAt": timestamp,
        "reviews": {"totalCount": 1}, "comments": {"totalCount": 0},
        "latestOpinionatedReviews": {
            "pageInfo": {"hasNextPage": False},
            "nodes": [{"id": login, "state": "APPROVED", "submittedAt": timestamp,
                       "author": {"login": login, "__typename": "User"}}],
        },
        "commits": {"nodes": [{"commit": {"oid": "head", "statusCheckRollup": {"state": checks}}}]},
    }


def verify_wait_rules(work):
    key = "sample/alpha#1"
    before = "2026-02-04T12:00:00Z"
    after = "2026-02-04T12:05:00Z"
    ignored = {"team-bot"}
    def make(**params):
        return watched_pull("Review", before, **params)

    def parse(pull):
        return WatchedPull.parse(pull, ignored)
    old = make(decision="CHANGES_REQUESTED")
    old["latestOpinionatedReviews"]["nodes"][0].update(state="CHANGES_REQUESTED")
    baseline = parse(old).baseline()
    assert wait_result(key, "approval", baseline, parse(old)) is None
    green = make(checks="SUCCESS", decision=None, login="team-bot")
    assert wait_result(key, "approval", baseline, parse(green)) is None
    assert wait_result(key, "change", baseline, parse(green)) == ("PR #1: checks passed", "success")
    moved = make(checks="PENDING")
    commit = moved["commits"]["nodes"][0]["commit"]
    commit["oid"] = "pushed"
    assert wait_result(key, "approval", baseline, parse(moved)) is None
    commit["statusCheckRollup"]["state"] = "FAILURE"
    assert wait_result(key, "approval", baseline, parse(moved)) == ("PR #1: checks failed", "warning")
    new_request = make(checks="SUCCESS", decision="CHANGES_REQUESTED", login="new[bot]")
    new_request["latestOpinionatedReviews"]["nodes"][0].update(state="CHANGES_REQUESTED", submittedAt=after)
    assert wait_result(key, "approval", baseline, parse(new_request)) == (
        "new[bot] requested changes on PR #1", "warning",
    )
    approval = make(decision=None, login="reviewer")
    assert wait_result(key, "approval", baseline, parse(approval)) == ("PR #1 approved by reviewer", "success")
    assert wait_result(key, "approval", None, parse(approval)) is None
    closed = parse(make(state="CLOSED"))
    assert wait_result(key, "merge", None, closed) == ("PR #1 was closed without merging", "warning")
    assert wait_result(key, "change", None, closed) == ("PR #1 was closed", "warning")
    merged = parse(make(state="MERGED"))
    assert wait_result(key, "approval", None, merged) == ("PR #1 merged without a human approval", "warning")
    assert wait_result(key, "merge", None, merged) == ("PR #1 merged", "success")
    for origin in ("https://github.com/sample/alpha.git", "git@github.com:sample/alpha.git",
                   "ssh://git@github.com/sample/alpha"):
        subprocess.run(["git", "config", "remote.origin.url", origin], cwd=work, check=True)
        assert wait_reference("#1", work) == key
    assert wait_reference("www.github.com/sample/alpha/pulls/1/files", None) == key
    print("PASS wait rules distinguish existing failures from new failures, bot approval from human approval, and closure from merge")

    # A wait that fired while its PR was open clears once the PR merges or closes; a wait for the
    # merge itself stays ready.
    hq = runpy.run_path(str(Path(__file__).resolve().parent / "hq-host.py"), run_name="hq_waits")
    from hq_wait import Monitor
    with tempfile.TemporaryDirectory() as state, hq["open_db"](Path(state)) as db:
        for identifier, block, condition in (("approved", "block:b", "approval"),
                                             ("merging", "block:m", "merge")):
            db.execute("""INSERT INTO agent_sessions (id, provider, agent_id, session, block, cwd, title)
                          VALUES (?, 'claude', ?, 'session:s', ?, '/', 'Fixture')""", (identifier, identifier, block))
            db.execute("""INSERT INTO waits (session, block, note, until, id, pr, condition, agent, baseline)
                          VALUES ('session:s', ?, '', 0, ?, ?, ?, ?, ?)""",
                       (block, identifier, key, condition, identifier, json.dumps(baseline)))
        watched = """SELECT id FROM waits WHERE pr IS NOT NULL
                     AND (result IS NULL OR json_extract(baseline, '$.fired_open')) ORDER BY id"""
        Monitor.observe(db, "approved", parse(approval), 1)
        assert db.execute("SELECT result FROM waits WHERE id = 'approved'").fetchone()[0] == "PR #1 approved by reviewer"
        Monitor.observe(db, "approved", parse(approval), 2)
        assert [row[0] for row in db.execute(watched)] == ["approved", "merging"]
        Monitor.observe(db, "merging", merged, 3)
        Monitor.observe(db, "approved", merged, 3)
        remaining = {row[0]: row[1] for row in db.execute("SELECT id, result FROM waits")}
        assert remaining == {"merging": "PR #1 merged"}, remaining
        assert [row[0] for row in db.execute(watched)] == [], "a wait that fired on the merge needn't be watched"
    print("PASS a PR wait that fired while open clears when the PR merges, and a merge wait stays ready")


def verify_wait_links(root, env, host, request, targets, restart_service):
    def attention():
        return request("/v1/attention")

    def links():
        return {(link["key"], link["agent"]) for link in attention()["review_links"]}

    def agent_id(target):
        return next(agent["id"] for agent in attention()["agents"]
                    if all(agent[key] == value for key, value in target.items()))

    claude, codex = targets["claude"], targets["codex"]
    claude_id, codex_id = agent_id(claude), agent_id(codex)
    endpoint_pr, terminal_pr, previous_pr = "sample/alpha#4", "sample/alpha#13", "sample/alpha#7"
    assert not {endpoint_pr, terminal_pr, previous_pr}.intersection(key for key, _ in links())
    request("/v1/waits", dict(claude, pr=endpoint_pr, condition="approval"))
    wait = next(wait for wait in attention()["waits"] if wait["block"] == claude["block"])
    assert wait["note"] == "Approval on #4" and wait["default_note"], (
        "A PR wait given no note should say HQ wrote its note")
    request(f"/v1/waits/{wait['id']}/clear", {})
    kept = links()
    assert (endpoint_pr, claude_id) in kept and (endpoint_pr, codex_id) not in kept, (
        "Clearing a PR wait lost the exact Claude task's association")

    codex_env = dict(env, REX_SESSION=codex["session"], REX_BLOCK=codex["block"])
    subprocess.run(host + ["wait-pr", "https://github.com/Sample/Alpha/pull/13", "--for", "merge"],
                   env=codex_env, check=True)
    subprocess.run(host + ["clear-wait"], env=codex_env, check=True)
    assert (terminal_pr, codex_id) in links() and (terminal_pr, claude_id) not in links()
    request("/v1/waits", dict(codex, pr=previous_pr, condition="merge"))
    restart_service()
    assert (previous_pr, codex_id) in links() and (previous_pr, claude_id) not in links()
    request(f"/v1/agents/{codex_id}/pulls", {"pr": previous_pr, "remove": True})
    restart_service()
    assert (previous_pr, codex_id) not in links(), "A later restart resurrected an explicitly unlinked PR"
    assert (terminal_pr, codex_id) in links() and (endpoint_pr, claude_id) in links()
    print("PASS API and CLI wait links stay with their exact tasks and unlink survives restart")


def run_waits(root, binary, artifacts, env, request, targets, restart_service, rpc):
    verify_wait_rules(root / "git")
    fixture = root / "watched-pulls.json"
    first_clock = "2026-02-04T12:00:00Z"
    next_clock = "2026-02-04T12:05:00Z"

    def snapshot(when, **kwargs):
        data = {
            "sample/alpha#1": watched_pull("Claude review", when, **kwargs),
            "sample/alpha#2": watched_pull("Codex review", when,
                                           state="MERGED" if kwargs else "OPEN"),
        }
        pending = fixture.with_suffix(".pending")
        pending.write_text(json.dumps(data))
        pending.replace(fixture)

    snapshot(first_clock)
    codex = targets["codex"]
    cmd_env = dict(env, REX_SESSION=codex["session"], REX_BLOCK=codex["block"])
    subprocess.run([sys.executable, env["REVIEW_HQ"], "wait-pr",
                    "https://github.com/Sample/Alpha/pull/2", "--for", "merge"],
                   env=cmd_env, check=True)
    with ExitStack() as stack:
        ui = subprocess.Popen(
            [str(binary), "--proof", str(artifacts)],
            env=dict(env, COLLIE_PR_WAIT_TARGETS=json.dumps(targets)),
        )
        stack.callback(lambda: stop(ui) if ui.poll() is None else None)

        def active(predicate):
            attention = request("/v1/attention")
            waits = attention["waits"]
            return len(waits) == 2 and not attention["notifications"] and all(
                not wait["ready"] and predicate(wait) for wait in waits
            )

        eventually(lambda: active(lambda wait: not wait["preparing"]))
        fixture.unlink()
        eventually(lambda: active(lambda wait: wait["watch_error"]))
        restart_service()
        eventually(lambda: active(lambda wait: wait["watch_error"] and not wait["preparing"]))
        snapshot("2026-02-04T11:00:00Z", login="stale-approval")
        time.sleep(1.5)
        assert active(lambda wait: True), "Stale PR read completed an active wait"
        snapshot(next_clock, login="reviewer")
        assert ui.wait(timeout=35) == 0
    final = request("/v1/attention")
    assert len(final["notifications"]) == 2
    assert all(event["dismissed"] is not None for event in final["notifications"])
    assert {event["pr"] for event in final["notifications"]} == {"sample/alpha#1", "sample/alpha#2"}
    restart_service()
    assert request("/v1/attention")["notifications"] == final["notifications"]
    request("/v1/waits", dict(codex, pr="sample/alpha#2", condition="merge"))
    def repeated():
        notifications = request("/v1/attention")["notifications"]
        unread = [event for event in notifications if event["dismissed"] is None]
        return len(notifications) == 3 and len(unread) == 1 and unread[0]["pr"] == "sample/alpha#2"
    eventually(repeated)
    snapshot(first_clock)
    request("/v1/waits", dict(codex, pr="sample/alpha#2", condition="change"))
    def codex_wait():
        return next(wait for wait in request("/v1/attention")["waits"] if wait["block"] == codex["block"])
    eventually(lambda: not codex_wait()["preparing"] and not codex_wait()["ready"])
    (root / "pause-watch").touch()
    snapshot(next_clock, login="reviewer")
    eventually(lambda: (root / "watch-read-started").exists())
    request("/v1/waits", dict(codex, pr="sample/alpha#2", condition="approval", note="Edited in flight"))
    assert not codex_wait()["default_note"], "An agent's own note isn't HQ's"
    replacement = codex_wait()["id"]
    request("/v1/waits", dict(targets["claude"], seconds=1, note="Timed during a slow GitHub read"))
    eventually(lambda: any(event["pr"] is None for event in request("/v1/attention")["notifications"]),
               seconds=4)
    assert (root / "pause-watch").exists()
    snapshot(first_clock)
    (root / "pause-watch").unlink()
    time.sleep(1.5)
    new_wait = codex_wait()
    assert new_wait["id"] == replacement and not new_wait["ready"] and not new_wait["preparing"]
    rpc("block.close", {"session_id": codex["session"], "block_id": codex["block"]})
    original = next(event for event in final["notifications"] if event["pr"] == "sample/alpha#2")
    def archived_event():
        return next((event for event in request("/v1/attention")["notifications"]
                     if event["id"] == original["id"] and event["agent_archived_at"] is not None), None)
    eventually(archived_event)
    subprocess.run([str(binary), "--proof", str(artifacts)],
                   env=dict(env, COLLIE_PR_ALERT_RESUME_PROOF=original["id"]), check=True, timeout=25)
    moved = next(event for event in request("/v1/attention")["notifications"]
                 if event["id"] == original["id"])
    assert moved["agent"] == original["agent"] and moved["agent_archived_at"] is None
    assert moved["target"]["block"] != codex["block"]
    print("PASS partial GitHub responses, missing reads, older snapshots, and exactly one event for each provider")
    print("PASS active baselines and dismissed history survive restart; a later wait creates an independent event")
    print("PASS a pending GitHub read leaves timers running and cannot complete a replacement wait")
    print("PASS archived notification resumes the same conversation and follows its new terminal")


def verify_notification_routes(binary, artifacts, env, request, targets, rpc):
    def notifications():
        return request("/v1/attention")["notifications"]

    for provider in ("claude", "codex"):
        request("/v1/waits", dict(targets[provider], seconds=1, note=f"{provider.title()} fixture ready"))

    def notified(provider):
        return next((event for event in notifications() if event.get("target") == targets[provider]), None)

    claude = eventually(lambda: notified("claude"))
    codex = eventually(lambda: notified("codex"))
    rpc("block.close", {"session_id": targets["codex"]["session"], "block_id": targets["codex"]["block"]})

    def archived():
        return next((event for event in notifications()
                     if event["id"] == codex["id"] and event.get("agent_archived_at")), None)

    eventually(archived)
    subprocess.run([str(binary), "--profile", "notification-route", "--proof", str(artifacts)],
                   env=dict(env, COLLIE_NOTIFICATION_ROUTE_PROOF=f'{claude["id"]},{codex["id"]}'),
                   check=True, timeout=30)
    resumed = next(event for event in notifications() if event["id"] == codex["id"])
    assert resumed["agent"] == codex["agent"] and resumed["agent_archived_at"] is None
    assert resumed["target"] != targets["codex"]
    print("PASS timed alerts point to their original live or resumed Rex conversations")


def run_review_alerts(root, binary, artifacts, env, request, restart_service):
    def events():
        return request("/v1/attention")["notifications"]

    def refresh():
        request("/v1/review/refresh", {})
        eventually(lambda: loaded_feed(request))

    assert not events(), "The first pull read should seed notification state"
    alpha = root / "alpha.json"
    rows = json.loads(alpha.read_text())
    next(row for row in rows if row["number"] == 1)["assignees"] = [{"login": "dev"}]
    alpha.write_text(json.dumps(rows))
    refresh()
    assert not events(), "A Team PR requested an alert"

    feedback = root / "my-feedback.json"
    changes = json.loads(feedback.read_text())
    fresh = (datetime.now(timezone.utc) + timedelta(seconds=20)).strftime("%Y-%m-%dT%H:%M:%SZ")
    changes["data"]["search"]["nodes"][0]["comments"]["nodes"].append(
        {"author": {"login": "reviewer"}, "createdAt": fresh}
    )
    feedback.write_text(json.dumps(changes))
    refresh()
    feedback_event, = events()
    assert feedback_event["title"] == "More feedback: sample/alpha#2"
    assert feedback_event["target"] is None and feedback_event["level"] == "info"
    request("/v1/review/seen", {"key": "sample/alpha#2", "clear": False})
    refresh()
    assert events() == [feedback_event], "Mark seen duplicated feedback"
    restart_service()
    refresh()
    assert events() == [feedback_event], "Restart duplicated feedback"
    request("/v1/review/seen", {"key": "sample/alpha#2", "clear": True})
    refresh()
    assert events() == [feedback_event], "Restore feedback duplicated old news"

    next(row for row in rows if row["number"] == 2)["reviewDecision"] = "APPROVED"
    alpha.write_text(json.dumps(rows))
    refresh()
    assert {row["title"] for row in events()} == {"Approved: sample/alpha#2", feedback_event["title"]}
    (root / "failure").touch()
    refresh()
    refresh()
    failure, = (event for event in events() if event["title"] == "Review feed failing")
    assert failure["level"] == "error"
    (root / "failure").unlink()
    refresh()
    recovery, = (event for event in events() if event["title"] == "Review feed recovered")
    assert recovery["level"] == "success"
    subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=50,
                   env=dict(env, COLLIE_REVIEW_ALERT_PROOF=f'{feedback_event["id"]},{failure["id"]}'))
    assert len(events()) == 4 and all(event["dismissed"] is not None for event in events())
    print("PASS My PR feedback and decision alerts, quiet Team PRs, and one alert per failure or recovery")
    ids = [uuid4().hex for _ in range(80)]
    now = int(time.time())
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        db.executemany("""
            INSERT INTO review_events (id, title, body, level, at)
            VALUES (?, ?, ?, 'info', ?)
        """, [(identity, f"Notification {index + 1}", "History fixture " * (index % 8 + 1),
                now - index - 1) for index, identity in enumerate(ids)])
    subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=25,
                   env=dict(env, COLLIE_NOTIFICATION_SCALE_PROOF=",".join(ids[-3:])))


def verify_prompt_review_links(env, host, request, targets, conversations):
    agents = {row["provider"]: row for row in request("/v1/attention")["agents"]}
    claude, codex = agents["claude"], agents["codex"]

    def emit(provider, event, turn, prompt, address=None):
        target = address or targets[provider]
        payload = {"hook_event_name": event, "session_id": conversations[provider],
                   "turn_id": turn, "cwd": agents[provider]["cwd"]}
        payload["prompt" if event == "UserPromptSubmit" else "last_assistant_message"] = prompt
        subprocess.run(host + [f"{provider}-hook"], input=json.dumps(payload), text=True,
                       env=dict(env, REX_SESSION=target["session"], REX_BLOCK=target["block"]),
                       check=True, stdout=subprocess.DEVNULL)

    def inspect():
        state = request("/v1/attention")
        return ({(row["agent"], row["key"]) for row in state["review_links"]},
                {row["id"]: row["review_pr"] for row in state["agents"]})

    initial, _ = inspect()
    invalid = [
        "Here’s the example: /review-flow sample/alpha#7",
        "    /review-flow sample/alpha#7",
        "```sh\n/review-flow sample/alpha#7\n```",
        "/review-flow sample/alpha#7 sample/beta#3",
        "/review-flow #1190",
        "/monitor-pr --repo sample/alpha sample/beta#3",
        "/monitor-pr https://github.com.example.test/sample/alpha/pull/7",
        "/monitor-pr sample/alpha#2147483648",
        "/review-flow sample/alpha#7\nHere is quoted output",
        "/review-flow sample/alpha#7 --focus",
    ]
    for index, prompt in enumerate(invalid):
        emit("claude", "UserPromptSubmit", str(index), prompt)
        emit("claude", "Stop", str(index), "/review-flow sample/alpha#7")
    emit("claude", "UserPromptSubmit", "foreign", "/review-flow sample/alpha#7", targets["codex"])
    assert inspect()[0] == initial

    codex_address = dict(env, REX_SESSION=targets["codex"]["session"], REX_BLOCK=targets["codex"]["block"])
    subprocess.run(host + ["wait-pr", "sample/beta#7", "--for", "merge"],
                   env=codex_address, check=True, stdout=subprocess.DEVNULL)
    emit("claude", "UserPromptSubmit", "ambiguous", "/review-flow #7")
    assert inspect()[1][claude["id"]] is None, "The feed and a wait disagree about the bare PR number"
    subprocess.run(host + ["clear-wait"], env=codex_address, check=True)
    request(f"/v1/agents/{codex['id']}/pulls", {"pr": "sample/beta#7", "remove": True})
    emit("claude", "Stop", "ambiguous", "")
    emit("claude", "UserPromptSubmit", "unique", "/review-flow #7 --depth=quick")
    assert inspect()[1][claude["id"]] == "sample/alpha#7"
    emit("claude", "Stop", "unique", "")
    emit("claude", "UserPromptSubmit", "real", '/review-flow --repo "Sample/Alpha" #7 --depth=quick --focus \'the auth path\'')
    emit("codex", "UserPromptSubmit", "codex-first", "/monitor-pr sample/beta#3 #3")
    claims = {(claude["id"], "sample/alpha#7"), (codex["id"], "sample/beta#3")}
    links, roles = inspect()
    assert links == initial | claims
    assert roles[claude["id"]] == "sample/alpha#7" and roles[codex["id"]] == "sample/beta#3"
    request(f"/v1/agents/{codex['id']}/pulls", {"pr": "sample/beta#3", "remove": True})
    emit("codex", "UserPromptSubmit", "codex-first", "/monitor-pr sample/beta#3")
    assert (codex["id"], "sample/beta#3") not in inspect()[0]
    emit("codex", "UserPromptSubmit", "codex-next",
         "Walk me through PR <https://github.com/sample/beta/pull/3>. Start with the tests.")
    assert inspect()[0] == initial | claims
    request(f"/v1/agents/{claude['id']}/name", {"name": "Inspect dependency rollout"})
    request(f"/v1/agents/{codex['id']}/name", {"name": "Review terminal regressions"})
    print("PASS explicit Claude and Codex prompts link one exact PR, with bare numbers resolved only when unique")
    return [dict(targets["claude"], pr="sample/alpha#7"), dict(targets["codex"], pr="sample/beta#3")]


def verify_agent_review_actions(root, work, request, expect_error, binary, artifacts, env, rpc):
    path = "/v1/review/agent-review"

    def entries(feed):
        return {row["title"]: row for row in feed["agent_reviews"]}

    def change(row, operation):
        return {field: row[field] for field in ("slug", "revision")} | {"operation": operation}

    def feed():
        raw = loaded_feed(request)
        return raw if raw and len(raw["agent_reviews"]) == 4 else None

    original = entries(eventually(feed))
    legacy = original["Review local fixture changes"]
    manifest = original["Review the pinned commits"]
    missing = original["Missing worktree review"]
    overlap = original["Legacy pipeline overlap"]
    manifest_path = root / "review-manifest.json"
    manifest_bytes = manifest_path.read_bytes()
    git_head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=work)
    assert legacy["kind"] == "legacy" and legacy["token"] == "fixture-feature"
    assert manifest["kind"] == "manifest" and manifest["status"] == "review_ready"
    expect_error(404, path, change(legacy, "approve"), auth=False)
    assert "agent-flow" in expect_error(409, path, change(manifest, "approve"))
    assert "missing_worktree" in expect_error(409, path, change(missing, "approve"))
    assert "shares this worktree" in expect_error(409, path, change(overlap, "remove"))
    assert entries(request("/v1/review")) == original
    assert manifest_path.read_bytes() == manifest_bytes

    def attempt(_):
        try:
            return request(path, change(legacy, "approve"))
        except HTTPError as error:
            assert error.code == 409, error.code
            message = error.read().decode()
            assert "changed" in message or "busy" in message, message
            return None

    with ThreadPoolExecutor(max_workers=2) as executor:
        result = list(executor.map(attempt, range(2)))
    approved, = (entries(data)["Review local fixture changes"] for data in result if data)
    assert approved["status"] == "approved" and approved["revision"] != legacy["revision"]
    assert "changed" in expect_error(409, path, change(legacy, "approve"))
    unapproved = entries(request(path, change(approved, "unapprove")))["Review local fixture changes"]
    assert unapproved["status"] == "review_ready"
    print("PASS local actions reject stale, pipeline, overlapping and missing-worktree requests")

    layout = {"block": {"label": "Local review fixture", "flavor": "com.superlogical.terminal.shell",
                        "options": {"shell": "none", "command": ["/bin/sh", "-c", "exec /bin/cat"]}}}
    rpc("session.create", {"label": "Local review fixture", "initial_windows": [{"layout": layout}]})
    subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=55, env=env)
    final = entries(request("/v1/review"))
    assert "Review the pinned commits" not in final and final["Legacy pipeline overlap"] == overlap
    assert final["Missing worktree review"] == missing and final["Review local fixture changes"] == unapproved
    assert manifest_path.read_bytes() == manifest_bytes
    assert work.is_dir() and subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=work) == git_head
    subprocess.check_call(["git", "show-ref", "--verify", "refs/heads/fixture-feature"],
                          cwd=work, stdout=subprocess.DEVNULL)
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as connection:
        (session, block), = connection.execute("SELECT session, block FROM review_terminals")
    process = rpc("com.superlogical.terminal.process", {"session_id": session, "block_id": block, "args": {}})
    assert process["last_exit"] is None
    print("PASS projection-only removal preserves the manifest, branch, checkout and live Rex session")


def prepare_bot_gate(root, config):
    data = json.loads(config.read_text())
    data["ignored_authors"] = ["config-ignored[bot]"]
    data["bot_gate"] = {
        "repositories": ["Sample/Alpha"],
        "review_labels": ["Needs Human", "Second opinion"],
        "approval_labels": ["Bot Approved"],
        "other_labels": ["Bot Changed", "Bot Revised"],
        "timeout_minutes": 30,
    }
    config.write_text(json.dumps(data))
    moment = datetime.now(timezone.utc).replace(microsecond=0)
    recent, old = ((moment - timedelta(minutes=minutes)).strftime("%Y-%m-%dT%H:%M:%SZ")
                   for minutes in (3, 90))

    def pull(number, title, *labels, decision="REVIEW_REQUIRED", requested=True):
        return {
            "number": number, "title": title, "author": {"login": "teammate"},
            "isDraft": False, "reviewDecision": decision, "updatedAt": recent,
            "assignees": [], "reviewRequests": [{"login": "dev"}] if requested else [],
            "labels": [{"name": label} for label in labels],
        }

    def timeline(number, created=old, events=(), **fields):
        return {"number": number, "state": "OPEN", "isDraft": False, "updatedAt": recent,
                "createdAt": created,
                "timelineItems": {"pageInfo": {"hasPreviousPage": False}, "nodes": list(events)},
                **fields}

    def reviews(number, *people):
        return {"number": number, "updatedAt": recent, "latestOpinionatedReviews": {
            "pageInfo": {"hasPreviousPage": False},
            "nodes": [{"state": "APPROVED", "author": person} for person in people],
        }}

    standard = [
        pull(21, "Gate Review Requested", "Bot Approved", "Needs Human"),
        pull(22, "Gate Bot Cleared", "Bot Approved"),
        pull(23, "Gate Bot Changed", "Bot Changed"),
        pull(24, "Gate Newly Created"),
        pull(25, "Gate Marked Ready"),
        pull(26, "Gate Unlabeled"),
        pull(27, "Gate Time Expired"),
        pull(28, "Gate Timing Unavailable"),
        pull(29, "Gate Unrelated Label Removed"),
        pull(40, "Gate No Review Label", decision="APPROVED"),
    ]
    (root / "alpha.json").write_text(json.dumps(standard))
    (root / "bot-only-search.json").write_text(json.dumps([
        pull(31, "Gate Bot-only Approvals", "Needs Human", decision="APPROVED"),
        pull(32, "Gate Human Approval", "Needs Human", decision="APPROVED"),
        pull(33, "Gate Deleted Reviewer", "Needs Human", decision="APPROVED"),
        pull(34, "Gate No Approvals", "Second opinion", decision="APPROVED"),
        pull(35, "Gate Unrelated Approved", "Needs Human", decision="APPROVED", requested=False),
    ]))
    ready = {"__typename": "ReadyForReviewEvent", "createdAt": recent}
    unlabel = {"__typename": "UnlabeledEvent", "createdAt": recent, "label": {"name": "bot approved"}}
    (root / "CollieBotTimeline.json").write_text(json.dumps({
        24: timeline(24, recent),
        25: timeline(25, events=[ready]),
        26: timeline(26, events=[unlabel]),
        27: timeline(27),
        28: timeline(28, updatedAt=old),
        29: timeline(29, events=[dict(unlabel, label={"name": "hotfix"})]),
    }))
    app = {"login": "review-app", "__typename": "Bot"}
    ignored = {"login": "config-ignored", "__typename": "User"}
    user = {"login": "review-person", "__typename": "User"}
    (root / "CollieBotApprovals.json").write_text(json.dumps({
        31: reviews(31, app, ignored), 32: reviews(32, app, user), 33: reviews(33, app, None), 34: reviews(34),
    }))


def verify_bot_gate(root, config, request, expect_error, binary, artifacts, env, rpc):
    def refresh():
        request("/v1/review/refresh", {})
        return eventually(lambda: loaded_feed(request))

    def data(feed):
        return {row["number"]: row for row in feed["pulls"]}

    def requests():
        return [json.loads(line) for line in (root / "review-bot-requests").read_text().splitlines()]

    initial = eventually(lambda: loaded_feed(request))
    rows = data(initial)
    assert set(rows) == {3, 4, 13, 21, 22, 23, 24, 25, 26, 27, 28, 29, 31}
    assert {number for number, row in rows.items() if row.get("held_by_bot")} == {22, 24, 25, 26}
    assert rows[21]["bot_note"] == "Bot labels: Needs Human" and rows[21]["review_gate_label"] == "Needs Human"
    assert rows[23]["bot_note"] == "Bot labels: Bot Changed"
    assert "review_gate_label" not in rows[23]
    assert rows[27]["bot_note"] == rows[29]["bot_note"] == "Bot: no review after 30 min"
    assert "bot_note" not in rows[28] and any("timing for #28" in error for error in initial["errors"])
    assert rows[31]["bot_note"] == "Approved by config-ignored, review-app alone. A human review is still requested."
    assert rows[31]["reasons"] == ["Review requested"] and rows[31]["signals"]["human_approval"] is False
    assert "held" in expect_error(409, "/v1/review/snooze", {"key": "sample/alpha#22", "duration": "week"})
    assert {tuple(c[:2]) for c in requests()} == {
        ("sample/alpha", "CollieBotTimeline"), ("sample/alpha", "CollieBotApprovals"),
    }
    assert [json.loads(line) for line in (root / "review-bot-searches").read_text().splitlines()] == [
        ["sample/alpha", 'review:approved label:"needs human","second opinion" draft:false sort:updated-desc'],
    ]
    assert requests()[1][2] == [31, 32, 33, 34]

    layout = {"block": {"label": "Review bot fixture", "flavor": "com.superlogical.terminal.shell",
                        "options": {"shell": "none", "command": ["/bin/sh", "-c", "exec /bin/cat"]}}}
    rpc("session.create", {"label": "Review bot fixture", "initial_windows": [{"layout": layout}]})
    request("/v1/review/snooze", {"key": "sample/alpha#23", "duration": "week"})
    subprocess.run([str(binary), "--proof", str(artifacts)], check=True, timeout=35, env=env)
    alpha_file = root / "alpha.json"
    team = json.loads(alpha_file.read_text())
    next(row for row in team if row["number"] == 23)["labels"] = [{"name": "Bot Revised"}]
    alpha_file.write_text(json.dumps(team))
    revised = data(refresh())[23]
    assert revised["bot_note"] == "Bot labels: Bot Revised" and revised["snoozed_until"]
    followup = requests()[2:]
    assert followup == [["sample/alpha", "CollieBotTimeline", [28]]], followup

    approved = root / "bot-only-search.json"
    found = json.loads(approved.read_text())
    updated = (datetime.now(timezone.utc) + timedelta(seconds=1)).strftime("%Y-%m-%dT%H:%M:%SZ")
    next(row for row in found if row["number"] == 31)["updatedAt"] = updated
    approved.write_text(json.dumps(found))
    opinions = root / "CollieBotApprovals.json"
    changed = json.loads(opinions.read_text())
    changed["31"]["updatedAt"] = updated
    changed["31"]["latestOpinionatedReviews"]["nodes"].append(
        {"state": "APPROVED", "author": {"login": "review-person", "__typename": "User"}})
    opinions.write_text(json.dumps(changed))
    assert 31 not in data(refresh())
    assert [row[2] for row in requests() if row[1] == "CollieBotApprovals"] == [[31, 32, 33, 34], [31]]

    config_data = json.loads(config.read_text())
    config_data["bot_gate"]["timeout_minutes"] = 0
    config_data["bot_gate"]["review_labels"] = []
    config.write_text(json.dumps(config_data))
    search_log = (root / "review-bot-searches").read_bytes()
    previous = requests()
    latest = data(refresh())
    assert {number for number, row in latest.items() if row.get("held_by_bot")} == {21, 22, 24, 25, 26, 27, 28, 29}
    assert requests() == previous and (root / "review-bot-searches").read_bytes() == search_log
    print("PASS bot label precedence, timeout and timeline fallbacks, bot-only approval freshness, and repo opt-in")


def loaded_feed(request):
    feed = request("/v1/review")
    return feed if not feed["refreshing"] and feed["pulls"] else None


def verify_queue_mutations(root, request, expect_error):
    expect_error(409, "/v1/review/snooze", {"key": "sample/alpha#2", "duration": "week"})
    snoozed = request("/v1/review/snooze", {"key": "sample/alpha#1", "duration": "week"})
    def first(feed):
        return next(row for row in feed["pulls"] if row["key"] == "sample/alpha#1")
    assert first(snoozed).get("snoozed_until")

    gh_data = root / "alpha.json"
    rows = json.loads(gh_data.read_text())
    next(row for row in rows if row["number"] == 1)["assignees"] = [{"login": "dev"}]
    gh_data.write_text(json.dumps(rows))
    (root / "rereview-failure").touch()
    request("/v1/review/refresh", {})
    def read_changed():
        feed = loaded_feed(request)
        return feed if feed and "Assigned to you" in first(feed)["reasons"] else None
    changed = eventually(read_changed)
    assert first(changed).get("snoozed_until") is None
    assert {row["number"] for row in changed["pulls"] if row.get("rereview")} == {4, 13}
    assert any("Could not check re-reviews" in error for error in changed["errors"])
    print("PASS new assignment wakes a snoozed Team PR and partial provider failure keeps known re-reviews")

    def mine(feed):
        return next(row for row in feed["pulls"] if row["key"] == "sample/alpha#2")
    assert mine(changed)["unanswered"] == 2
    seen = request("/v1/review/seen", {"key": "sample/alpha#2", "clear": False})
    assert mine(seen)["unanswered"] == 0 and mine(seen)["has_seen_mark"]
    newer = (datetime.now(timezone.utc) + timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%SZ")
    datafile = root / "my-feedback.json"
    data = json.loads(datafile.read_text())
    data["data"]["search"]["nodes"][0]["comments"]["nodes"].append(
        {"author": {"login": "reviewer"}, "createdAt": newer}
    )
    datafile.write_text(json.dumps(data))
    request("/v1/review/refresh", {})
    def new_feedback():
        feed = loaded_feed(request)
        return feed if feed and mine(feed)["unanswered"] == 1 else None
    assert mine(eventually(new_feedback))["has_seen_mark"]
    print("PASS feedback skips older and ignored activity and counts new activity after a seen mark")


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    output = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else Path("artifacts/review")
    with ExitStack() as stack:
        temp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="collie-review-")))
        run(temp, binary, output, stack)
