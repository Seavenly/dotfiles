#!/usr/bin/env python3
"""Check that Epic's Jira and GitHub evidence outlives HQ, that acli link views are reused
until a story changes, and that the Epic list names epics by their Jira titles."""
import json
import os
from pathlib import Path
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hq_epic  # noqa: E402
from hq_epic_sources import AcliJira, Cache  # noqa: E402

FAKE_ACLI = r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
state = Path(os.environ["FAKE_ACLI_STATE"])
with (state / "calls").open("a") as log:
    log.write(" ".join(sys.argv[1:]) + "\n")
issues = json.loads((state / "issues.json").read_text())
args = sys.argv[1:]
if args[:3] == ["jira", "workitem", "view"]:
    key = args[3]
    fields = {"summary": issues[key]["summary"]}
    if "issuelinks" in args[args.index("--fields") + 1]:
        fields["issuelinks"] = issues[key].get("links", [])
    print(json.dumps({"key": key, "fields": fields}))
elif args[:3] == ["jira", "workitem", "search"]:
    jql = args[args.index("--jql") + 1]
    if " AND updated >= -" in jql:
        # Stories edited since the test last said so, as Jira's updated field would.
        changed = (state / "changed").read_text().split() if (state / "changed").exists() else []
        keys = [key.strip() for key in jql[jql.index("(") + 1:jql.index(")")].split(",")]
        # acli answers `--fields key` alone with null rows.
        only_key = args[args.index("--fields") + 1] == "key"
        print(json.dumps([None if only_key else {"key": key, "fields": {}} for key in keys if key in changed]))
        sys.exit(0)
    if jql.startswith("parent = "):
        keys = [key for key, item in issues.items() if item.get("parent") == jql.split()[2]]
    else:
        keys = [key.strip() for key in jql[jql.index("(") + 1:jql.index(")")].split(",")]
    print(json.dumps([{"key": key, "fields": {
        "summary": issues[key]["summary"],
        "status": {"name": "To Do", "statusCategory": {"key": "new"}}, "labels": []}}
        for key in keys if key in issues]))
else:
    sys.exit(2)
'''


def wait_for(predicate, timeout=10):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if predicate():
            return
        time.sleep(0.02)
    raise AssertionError("timed out")


def verify_cache_outlives_a_restart(root):
    store = root / "cache.json"
    reads = []

    def reader(signature, _previous):
        reads.append(signature)
        return {"title": f"read {len(reads)}"}, None

    signature = ("EPIC-1", ("EPIC-2", "EPIC-3"))
    first = Cache("Jira", reader, 120, store)
    assert first.current("EPIC-1", signature) == (None, None, True)
    wait_for(lambda: first.peek("EPIC-1") is not None)
    assert oct(store.stat().st_mode & 0o777) == "0o600", oct(store.stat().st_mode)
    second = Cache("Jira", reader, 120, store)
    evidence, warning, pending = second.current("EPIC-1", signature)
    assert evidence == {"title": "read 1"} and warning is None and not pending, (evidence, pending)
    assert len(reads) == 1, reads
    print("PASS a saved Epic cache answers at once after a restart, without a new read")

    tuple_key = Cache("GitHub", reader, 90, root / "github.json")
    tuple_key.current(("EPIC-1", "owner/repo"), ("owner/repo", (("EPIC-2", 4),)))
    wait_for(lambda: tuple_key.peek(("EPIC-1", "owner/repo")) is not None)
    reloaded = Cache("GitHub", reader, 90, root / "github.json")
    assert reloaded.current(("EPIC-1", "owner/repo"), ("owner/repo", (("EPIC-2", 4),)))[2] is False
    print("PASS tuple keys and signatures read back equal to the ones requests make")

    before = len(reads)
    stale = Cache("Jira", reader, 0, store)
    evidence, _, pending = stale.current("EPIC-1", signature)
    assert evidence == {"title": "read 1"} and pending, (evidence, pending)
    wait_for(lambda: len(reads) == before + 1 and stale.peek("EPIC-1") == {"title": f"read {before + 1}"})
    print("PASS an expired saved read still shows while its refresh runs")


def fake_acli(root, issues):
    state = root / "acli"
    state.mkdir(parents=True)
    (state / "issues.json").write_text(json.dumps(issues))
    script = state / "acli"
    script.write_text(FAKE_ACLI)
    script.chmod(0o755)
    os.environ["FAKE_ACLI_STATE"] = str(state)
    return script, state


def views(state):
    calls = (state / "calls").read_text().splitlines() if (state / "calls").exists() else []
    return sorted(call.split()[3] for call in calls if call.startswith("jira workitem view") and "issuelinks" in call)


def verify_links_reused_until_a_story_changes(root):
    blocks = {"type": {"name": "Blocks"}, "outwardIssue": {"key": "EPIC-3", "fields": {"summary": "Third"}}}
    issues = {
        "EPIC-1": {"summary": "The epic"},
        "EPIC-2": {"summary": "Second", "parent": "EPIC-1", "links": [blocks]},
        "EPIC-3": {"summary": "Third", "parent": "EPIC-1"},
    }
    script, state = fake_acli(root, issues)
    store = root / "links.json"
    jira = AcliJira("https://example.atlassian.net", str(script), store)
    evidence, _ = jira.read(("EPIC-1", ()), None)
    assert evidence["title"] == "The epic" and evidence["stories"]["EPIC-2"]["blocks"] == ["EPIC-3"], evidence
    assert views(state) == ["EPIC-2", "EPIC-3"], views(state)

    (state / "calls").unlink()
    again = AcliJira("https://example.atlassian.net", str(script), store)
    evidence, _ = again.read(("EPIC-1", ()), None)
    assert views(state) == [] and evidence["stories"]["EPIC-2"]["blocks"] == ["EPIC-3"], views(state)
    print("PASS saved link views are reused after a restart while stories are unchanged")

    (state / "changed").write_text("EPIC-3")
    issues["EPIC-3"]["links"] = [{"type": {"name": "Blocks"},
                                 "outwardIssue": {"key": "EPIC-2", "fields": {"summary": "Second"}}}]
    (state / "issues.json").write_text(json.dumps(issues))
    evidence, _ = again.read(("EPIC-1", ()), None)
    assert views(state) == ["EPIC-3"], views(state)
    assert evidence["stories"]["EPIC-3"]["blocks"] == ["EPIC-2"], evidence["stories"]["EPIC-3"]
    print("PASS only a story Jira says changed is viewed again")

    calls = (state / "calls").read_text()
    assert "updated >= -2m" in calls, calls
    print("PASS the changed-story search asks about the time since the kept views, in relative minutes")


def verify_list_uses_jira_titles(root):
    runs = root / "runs"
    for key, title in (("EPIC-1", None), ("EPIC-9", "Named by its run")):
        directory = runs / f"epic-{key}"
        directory.mkdir(parents=True)
        (directory / "epic.json").write_text(json.dumps({"epic": key, **({"title": title} if title else {})}))
    script, _ = fake_acli(root / "titles", {"EPIC-1": {"summary": "The epic"}, "EPIC-9": {"summary": "Jira's"}})
    workspace = hq_epic.Workspace(root=str(runs), state=str(root / "state"))
    workspace.jira = AcliJira("https://example.atlassian.net", str(script))
    workspace.tracker = Cache("Jira", workspace.jira.read, 120)
    workspace.titles = Cache("Jira titles", workspace.jira.titles, 3600, root / "state" / "epic-titles.json")
    first = {entry["key"]: entry["title"] for entry in workspace.list([])["entries"]}
    assert first == {"EPIC-1": "EPIC-1", "EPIC-9": "Named by its run"}, first
    wait_for(lambda: workspace.titles.peek("epics"))
    named = {entry["key"]: entry["title"] for entry in workspace.list([])["entries"]}
    assert named == {"EPIC-1": "The epic", "EPIC-9": "Named by its run"}, named
    print("PASS the Epic list names epics by their Jira titles, after any name a run gives")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        # Keep the host's own Collie settings, and so its Jira sign-in, out of the test.
        os.environ["XDG_CONFIG_HOME"] = str(root / "config")
        for name in ("COLLIE_EPIC_JIRA_URL", "COLLIE_EPIC_JIRA_EMAIL", "COLLIE_EPIC_JIRA_TOKEN_FILE"):
            os.environ.pop(name, None)
        verify_cache_outlives_a_restart(root / "cache")
        verify_links_reused_until_a_story_changes(root / "links")
        verify_list_uses_jira_titles(root / "list")
