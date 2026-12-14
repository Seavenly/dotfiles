"""Read the epic-flow files and derive a dependency model for Collie."""
from collections import Counter, defaultdict
from functools import lru_cache
from graphlib import CycleError, TopologicalSorter
import json
import os
from pathlib import Path
import re
import stat
import time

from hq_wait import git_origin
from hq_review import REPO
from hq_epic_sources import AcliJira, Cache, GitHub, Jira

ISSUE = re.compile(r"[A-Z][A-Z0-9_]{0,31}-[1-9][0-9]{0,11}")
STATUSES = ("done", "pr", "built", "building", "stuck", "you", "jira", "ready", "blocked")
ATTENTION = ("you", "stuck", "pr", "built", "building", "jira", "ready", "blocked", "done")
STATUS_NAMES = {"pr": "PR open", "built": "built", "you": "needs you", "jira": "in progress"}
LABELS = {"human-only", "human-gate", "agent-auto"}
FRESH_SECONDS = 14 * 86400
FILE_LIMIT = 2 * 1024 * 1024
MAX_STORIES = 500
MAX_LINKS = 4000
MAX_CACHED_RECORD_CHARS = 16 * 1024


def issue(value):
    if isinstance(value, str):
        value = value.strip().upper()
        if ISSUE.fullmatch(value):
            return value
    return None


def natural(key):
    project, number = key.rsplit("-", 1)
    return project, int(number)


def obj(value):
    return value if isinstance(value, dict) else {}


def label(value, limit=512):
    return value.strip()[:limit] if isinstance(value, str) else ""


def keys(value):
    if not isinstance(value, (list, dict)):
        return set()
    return {key for item in value if (key := issue(item))}


def evidence_path(root, path):
    file = path.resolve()
    if not file.is_relative_to(root):
        raise ValueError("Run file points outside the configured runs directory.")
    return file


def read_file(root, path):
    """Read a bounded regular file whose canonical path stays inside the runs directory."""
    file = evidence_path(root, path)
    fd = os.open(file, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > FILE_LIMIT:
            raise ValueError("Run evidence must be a regular file of at most 2 MiB.")
        data = handle.read(FILE_LIMIT + 1)
        if len(data) > FILE_LIMIT:
            raise ValueError("Run evidence grew beyond 2 MiB while reading.")
        return data.decode("utf-8"), info.st_mtime_ns


def has_report(root, path):
    if not stat.S_ISREG(evidence_path(root, path).lstat().st_mode):
        raise ValueError("Run report must be a regular file.")
    return True


def read_ledger(root, path):
    steps = json.loads(read_file(root, path)[0])
    if not isinstance(steps, list):
        raise ValueError("Expected a gate ledger array.")
    return steps


def holder(data, agents):
    recorded = label(obj(data.get("holder")).get("session"), 128)
    recorded = recorded.removeprefix("bg-job-").removeprefix("session:").lower()
    if len(recorded) < 8:
        return None
    matches = []
    for agent in agents:
        ids = (agent["agent_id"].lower(), agent["session"].removeprefix("session:").lower())
        if any(len(other) >= 8 and (recorded.startswith(other) or other.startswith(recorded))
               for other in ids):
            matches.append(agent)
    if len(matches) != 1:
        return None
    agent = matches[0]
    return {"agent": agent["id"], **{field: agent[field] for field in ("session", "block", "title", "provider")}}


def read_progress(root, story):
    runs = story.get("runs")
    if not isinstance(runs, list) or not runs:
        return None
    run = runs[-1]
    if isinstance(run, dict):
        run = run.get("runDir")
    if not isinstance(run, str):
        return None
    run = Path(run).name
    if not re.fullmatch(r"[a-zA-Z0-9_.-]{1,160}", run) or run in (".", ".."):
        return None
    base = root / run
    unavailable = False

    def read_optional(reader, relative):
        nonlocal unavailable
        try:
            return reader(root, base / relative)
        except FileNotFoundError:
            return None
        except (OSError, ValueError, RecursionError):
            unavailable = True
            return None

    plan = read_optional(read_file, "out/plan.md")
    steps = read_optional(read_ledger, "gate/ledger.json")
    finished = bool(read_optional(has_report, "out/report.md"))
    if plan is None and steps is None and not (finished or unavailable):
        return None
    plan = plan[0] if plan else ""
    section = re.search(r"(?mi)^##[ \t]+Slices[ \t]*$", plan or "")
    body = re.split(r"(?m)^##[ \t]+", plan[section.end():], maxsplit=1)[0] if section else ""
    slices = len(re.findall(r"(?m)^###[ \t]+\d+[.)](?:\s|$)", body))
    suite = {}
    last = 0
    for entry in map(obj, steps or []):
        name = entry.get("slice")
        code = entry.get("exit")
        if (entry.get("kind") == "suite" and isinstance(name, str)
                and re.fullmatch(r"s[1-9][0-9]*", name) and type(code) is int):
            suite[name] = code
            last = code
    result = {"id": run, "slices": slices, "done": sum(code == 0 for code in suite.values()),
              "failing": last != 0, "finished": finished}
    if unavailable:
        result["unavailable"] = True
    return result


def tracked_stories(data):
    return {key: obj(item) for raw, item in obj(data.get("stories")).items()
            if (key := issue(raw))}


def parse_record(raw):
    data = obj(json.loads(raw))
    return data, len(tracked_stories(data))


# Evidence is read and checked on each request. Only decoding and counting
# unchanged, small documents is shared, and callers treat the data as read-only.
cached_record = lru_cache(maxsize=384)(parse_record)


def pr_coordinate(story, repo):
    number = obj(story.get("pr")).get("number")
    if repo and type(number) is int and 0 < number <= 9_999_999_999:
        return f"{repo.lower()}#{number}"
    return None


def pr_words(pull):
    decision = pull.get("decision")
    checks = pull.get("checks")
    merge = pull.get("merge_state")
    unresolved = pull.get("unresolved")
    for condition, words, problem in (
        (pull.get("mergeable") == "CONFLICTING" or merge == "DIRTY", "Conflict", True),
        (checks in ("FAILURE", "ERROR"), "Checks failing", True),
        (decision == "CHANGES_REQUESTED", "Changes requested", True),
        (pull.get("draft") or merge == "DRAFT", "draft", False),
        (merge == "BLOCKED", "Merge blocked", True),
        (merge == "BEHIND", "Base update required", True),
        (type(unresolved) is int and unresolved > 0, "Unresolved threads", True),
        (checks in ("PENDING", "EXPECTED"), "checks running", False),
        (decision == "APPROVED", "approved", False),
    ):
        if condition:
            return words, problem
    return "in review", False


def status_for(story, blockers):
    pull = story["pr"] or {}
    run = story["run"]
    review = story["review"]
    record = story["state"]
    human = story["label"] in ("human-only", "human-gate") or record == "needs-human"
    built = record in ("built", "integrated")
    approved = story["approved"]
    waits = ", ".join(f"{key} ({STATUS_NAMES.get(status, status)})"
                      for key, status in blockers if status != "done")
    merged = pull.get("state") == "MERGED"
    # The tracker decides when a story is done. A merge settles it only when the tracker
    # hasn't said; a story reopened after its merge, say for live checks, stays open.
    if story["category"] == "done" or (merged and story["category"] is None):
        words = f'Merged #{pull["number"]}' if merged else "Done in tracker"
        return "done", words, False
    if merged:
        words = f'Merged #{pull["number"]} · {story["tracker_status"] or "Open"} in tracker'
        return ("you" if human else "jira"), words, False
    if pull.get("state") == "OPEN":
        words, problem = pr_words(pull)
        number = pull["number"]
        note = f"{words} · #{number}" if problem else f"#{number} · {words}"
        return "pr", note, problem
    if human and (story["needs"] or story["label"] == "human-only"):
        return "you", story["needs"] or "A person owns this story", False
    if run and not run["finished"] and not (built or (approved and record != "running")):
        if run.get("unavailable"):
            return "building", "Run progress unavailable", False
        slices, done = run["slices"], run["done"]
        words = ("Starting" if not slices else
                 f"{done} of {slices} slices passed · final review" if done >= slices else
                 f"Slice {done + 1} of {slices}")
        if run["failing"]:
            if slices and done < slices:
                words = f"Slice {done + 1}/{slices}"
            return "building", f"Gate failing · {words}", True
        return "building", words, False
    if approved or built or review:
        lifecycle = review.get("status") if review else None
        revising = lifecycle == "changes_requested"
        words = ("Changes requested locally" if revising else
                 "Approved locally" if lifecycle == "approved" else
                 "In local review" if review else "Built")
        if waits:
            words += f" · waits on {waits}"
        elif not revising:
            words += " · ready to raise"
        return "built", words, revising
    if run and run["finished"]:
        return "stuck", "Run ended without an approved build", False
    if record == "running":
        return "building", "Run progress unavailable", False
    if story["category"] == "indeterminate":
        return "jira", story["tracker_status"] or "In progress in tracker", False
    if human:
        return "you", "Needs a person", False
    if waits:
        return "blocked", f"Waits on {waits}", False
    return "ready", "Dependencies landed" if blockers else "Ready to start", False


def derive(data, repo, runs, pulls, reviews, tracker=None, outside_issues=None):
    """Combine independent evidence, then arrange stories in dependency order."""
    tracker = tracker or {}
    outside_issues = outside_issues or {}
    recorded = tracked_stories(data)
    if len(recorded.keys() | tracker.keys()) > MAX_STORIES:
        raise ValueError(f"An epic can show up to {MAX_STORIES} stories.")
    stories = {}
    for key in sorted(recorded.keys() | tracker.keys(), key=natural):
        raw = recorded.get(key, {})
        issue_data = tracker.get(key, {})
        coordinate = pr_coordinate(raw, repo)
        pull = pulls[key] if key in pulls else pulls.get(coordinate)
        pull_title = re.sub(rf"^{re.escape(key)}\b[:\s-]*", "", label(obj(pull).get("title")), flags=re.I)
        title = label(issue_data.get("title")) or label(raw.get("summary")) or pull_title or key
        tracker_status = label(issue_data.get("status") or raw.get("jiraStatus"), 160)
        category = issue_data.get("category")
        if category is None and tracker_status.casefold() == "done":
            category = "done"
        story_labels = issue_data.get("labels", ())
        story_label = next((item for item in story_labels if item in LABELS), None)
        if story_label is None and isinstance(raw.get("label"), str) and raw["label"] in LABELS:
            story_label = raw["label"]
        recorded_review = raw.get("reviewSlug")
        slug = label(recorded_review, 400)
        review = reviews.get(recorded_review) if isinstance(recorded_review, str) else None
        needs = raw.get("needsHuman")
        if isinstance(needs, dict):
            needs = needs.get("why")
        stacked = keys(raw.get("stackedOn"))
        blocked = keys(raw.get("blockedBy")) | keys(issue_data.get("blocked_by")) | stacked
        stories[key] = {
            "key": key, "title": title, "tracker_status": tracker_status, "label": story_label,
            "category": category, "state": label(raw.get("state"), 64),
            "approved": raw.get("agentApproved") is True, "needs": label(needs, 1800),
            "blockers": sorted(blocked, key=natural), "blocks": [],
            "stacked_on": sorted(stacked, key=natural), "pr": pull,
            "pr_key": pull.get("key", coordinate) if pull else coordinate,
            "run": runs.get(key), "review_slug": slug or None, "review": review,
            "tracked": key in recorded,
        }
    for key, story in stories.items():
        for child in keys(tracker.get(key, {}).get("blocks")) & stories.keys():
            blockers = set(stories[child]["blockers"])
            stories[child]["blockers"] = sorted(blockers | {key}, key=natural)
    if sum(len(story["blockers"]) for story in stories.values()) > MAX_LINKS:
        raise ValueError(f"An epic can show up to {MAX_LINKS:,} dependencies.")
    graph = {key: set(story["blockers"]) & stories.keys() for key, story in stories.items()}
    edges, outside = [], {}
    for key, story in stories.items():
        for dependency in story["blockers"]:
            if dependency in stories:
                stories[dependency]["blocks"].append(key)
                edges.append({"source": dependency, "target": key, "stacked": dependency in story["stacked_on"]})
            else:
                data_external = outside_issues.get(dependency, {})
                outside[dependency] = {"key": dependency, "title": label(data_external.get("title")) or dependency,
                                       "status": label(data_external.get("status")),
                                       "done": data_external.get("category") == "done"}
    sorter = TopologicalSorter(graph)
    try:
        sorter.prepare()
    except CycleError:
        cycle = True
    else:
        cycle = False
    depths = {}
    waves = defaultdict(list)

    def place(key):
        story = stories[key]
        conditions = []
        for dependency in story["blockers"]:
            status = (stories[dependency].get("status", "blocked") if dependency in stories
                      else "done" if outside[dependency]["done"] else "blocked")
            conditions.append((dependency, status))
        story["status"], story["words"], story["evidence_problem"] = status_for(story, conditions)
        depth = 1 + max((depths[blocker] for blocker in graph[key] if blocker in depths), default=-1)
        depths[key] = depth
        waves[depth].append(key)

    while ready := sorter.get_ready():
        for key in sorted(ready, key=natural):
            place(key)
        sorter.done(*ready)
    for key in stories.keys() - depths.keys():
        # Seed the unresolved cycle members so downstream stories stay blocked.
        stories[key]["status"] = "blocked"
    for key in sorted(stories.keys() - depths.keys(), key=natural):
        place(key)

    ordered_waves = [sorted(waves[depth], key=lambda key: (ATTENTION.index(stories[key]["status"]), natural(key)))
                     for depth in sorted(waves)]
    counts = Counter(story["status"] for story in stories.values())
    return {"stories": stories, "waves": ordered_waves, "edges": edges,
            "outside": sorted(outside.values(), key=lambda row: natural(row["key"])),
            "counts": {key: counts[key] for key in STATUSES}, "cycle": cycle}


def runs_root(root=None):
    return Path(root or os.environ.get("COLLIE_EPIC_ROOT")
                or Path.home() / ".agent-teams" / "runs").expanduser().resolve()


def records(root, agents):
    """Each epic's run summary and data, by key, with the live session holding it."""
    root = Path(root)
    records = {}
    newest = {}
    now = int(time.time())
    for directory in root.glob("epic-*"):
        try:
            raw, modified_ns = read_file(root, directory / "epic.json")
            modified = modified_ns // 1_000_000_000
            recent = modified >= now - FRESH_SECONDS
            if recent and len(raw) <= MAX_CACHED_RECORD_CHARS:
                data, total = cached_record(raw)
            else:
                data, total = obj(json.loads(raw)), None
            key = issue(data.get("epic")) or issue(directory.name.removeprefix("epic-"))
            if not data or not key:
                continue
            agent = holder(data, agents)
            if not recent and agent is None:
                continue
            order = (modified_ns, directory.name == f"epic-{key}", directory.name)
            if key in newest and newest[key] >= order:
                continue
            summary = {
                "key": key, "title": label(data.get("title") or data.get("summary")) or key,
                "holder": agent, "updated": modified,
                "total": len(tracked_stories(data)) if total is None else total,
            }
            records[key] = (summary, data)
            newest[key] = order
        except (OSError, ValueError, RecursionError):
            continue
    return records


class Workspace:
    def __init__(self, root=None, executable=None, state=None):
        # With HQ's state folder, what GitHub and Jira said outlives a restart.
        def store(name):
            return Path(state) / name if state else None

        self.github = Cache("GitHub", GitHub(executable).read, 90, store("epic-github.json")) if executable else None
        self.jira_config_error = None
        try:
            # A token file when one is configured; else the Atlassian CLI's own sign-in.
            self.jira = Jira.configured() or AcliJira.configured(store("epic-jira-links.json"))
        except ValueError as error:
            self.jira = None
            self.jira_config_error = str(error)
        self.tracker = Cache("Jira", self.jira.read, 120, store("epic-jira.json")) if self.jira else None
        self.titles = Cache("Jira titles", self.jira.titles, 3600, store("epic-titles.json")) if self.jira else None
        self.root = runs_root(root)

    def records(self, agents):
        return records(self.root, agents)

    def tracker_titles(self, keys):
        """Jira's name for each epic: one search for the whole list, then any newer title an
        epic's own read brought back."""
        if not self.titles or not keys:
            return {}
        found = dict(obj(self.titles.current("epics", tuple(keys))[0]))
        for key in keys:
            if title := label(obj(self.tracker.peek(key)).get("title")):
                found[key] = title
        return found

    def list(self, agents):
        records = self.records(agents)
        titles = self.tracker_titles(sorted(records, key=natural))
        entries = []
        for entry, _ in records.values():
            # A run that names its epic keeps that name; otherwise Jira's replaces the bare key.
            if entry["title"] == entry["key"] and (title := label(titles.get(entry["key"]))):
                entry = {**entry, "title": title}
            entries.append(entry)
        entries.sort(key=lambda entry: (-entry["updated"], natural(entry["key"])))
        return {"entries": entries}

    def detail(self, key, agents, pulls, reviews, force=False):
        key = issue(key)
        if not key:
            raise ValueError("Select a valid epic key.")
        record = self.records(agents).get(key)
        if record is None:
            raise ValueError(f"{key} is no longer in the current runs list.")
        summary, data = record
        repo_path = label(data.get("repo"), 4096)
        repo = repo_path if re.fullmatch(REPO, repo_path) else None
        if not repo and Path(repo_path).is_absolute() and Path(repo_path).is_dir():
            repo = git_origin(repo_path)
        recorded = tracked_stories(data)
        if len(recorded) > MAX_STORIES:
            raise ValueError(f"An epic can show up to {MAX_STORIES} stories.")
        runs, issues = {}, []
        if self.jira_config_error:
            issues.append(self.jira_config_error)
        tracker, outside, tracker_title, pending = {}, {}, None, False
        if self.tracker:
            value, warning, reading = self.tracker.current(key, (key, tuple(sorted(recorded))), force)
            pending |= reading
            if warning:
                issues.append(warning)
            if value:
                tracker, outside, tracker_title = value["stories"], value["outside"], value["title"]
        if len(recorded.keys() | tracker.keys()) > MAX_STORIES:
            raise ValueError(f"An epic can show up to {MAX_STORIES} stories.")
        if repo and self.github and (recorded or tracker):
            numbers = tuple(
                (story_key, obj(recorded.get(story_key, {}).get("pr")).get("number"))
                for story_key in sorted(recorded.keys() | tracker.keys())
            )
            signature = (repo, tuple((story_key, number if type(number) is int and 0 < number < 2**31 else None)
                                     for story_key, number in numbers))
            value, warning, reading = self.github.current((key, repo.lower()), signature, force)
            pending |= reading
            if warning:
                issues.append(warning)
            if value:
                requested = dict(signature[1])
                current = {story: evidence.pull for story, evidence in value.items()
                           if story in requested and evidence.requested == requested[story]}
                pulls = {**pulls, **current}
        for story_key, story in recorded.items():
            progress = read_progress(self.root, story)
            if progress and progress.get("unavailable"):
                issues.append(f"{story_key} run evidence is unavailable")
            if progress is not None:
                runs[story_key] = progress
        model = derive(data, repo, runs, pulls, reviews, tracker, outside)
        return {**summary, **model,
                "title": label(tracker_title) or summary["title"], "total": len(model["stories"]),
                "issues": issues, "repo": repo, "sources_pending": pending,
                "tracker_origin": self.jira.origin if self.jira else None}
