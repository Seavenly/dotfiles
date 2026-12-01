"""Bounded, background reads of GitHub and Jira evidence for Epic."""
import base64
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import threading
import time
from urllib.error import HTTPError
from urllib.parse import urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

import hq_legacy
from hq_review import FEED_LIMIT, REPO, read_command

ISSUE = re.compile(r"[A-Z][A-Z0-9_]{0,31}-[1-9][0-9]{0,11}")
PR_FIELDS = """
fragment EpicPull on PullRequest {
  number title state mergedAt updatedAt isDraft reviewDecision mergeable mergeStateStatus baseRefName
  additions deletions changedFiles
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  reviewThreads(last: 50) { pageInfo { hasPreviousPage } nodes { isResolved } }
  files(first: 3) { nodes { path additions deletions } }
}
"""


def obj(value):
    return value if isinstance(value, dict) else {}


def issue(value):
    return value if isinstance(value, str) and ISSUE.fullmatch(value) else None


def frozen(value):
    """A value read back from JSON as the tuples it was built from, so a saved signature
    compares equal to the one a request makes."""
    return tuple(frozen(item) for item in value) if isinstance(value, list) else value


def load_json(path):
    try:
        data = json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return None
    return data


def save_json(path, data):
    """Replace `path` whole, readable only by its owner, so a crash mid-write leaves the
    previous copy and a cache of tracker titles stays private."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.{os.getpid()}.{threading.get_ident()}")
    descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(descriptor, "w") as handle:
        json.dump(data, handle, separators=(",", ":"))
    os.replace(temporary, path)


@dataclass
class Entry:
    evidence: object = None
    issue: str | None = None
    at: float = 0
    signature: object = None


class Cache:
    """One reader per source. Requests return the prior evidence while a read is in flight.

    With a `store`, the evidence outlives HQ: a restart shows the last read at once and
    refreshes it in the background, instead of waiting on a cold read."""

    LIMIT = 16

    def __init__(self, label, reader, ttl, store=None):
        self.label = label
        self.reader = reader
        self.ttl = ttl
        self.store = store
        self.lock = threading.Lock()
        self.records = OrderedDict()
        self.jobs = OrderedDict()
        self.running = None
        self.thread = None
        if store:
            self.load()

    def load(self):
        rows = load_json(self.store)
        now, wall = time.monotonic(), time.time()
        for row in map(obj, rows if isinstance(rows, list) else []):
            saved = row.get("at")
            if type(saved) not in (int, float) or row.get("evidence") is None:
                continue
            warning = row.get("issue")
            self.records[frozen(row.get("key"))] = Entry(
                row["evidence"], warning if isinstance(warning, str) else None,
                now - max(0.0, wall - saved), frozen(row.get("signature")),
            )
        while len(self.records) > self.LIMIT:
            self.records.popitem(last=False)

    def save(self):
        """Write the records; the caller holds the lock."""
        offset = time.time() - time.monotonic()
        rows = [{"key": key, "evidence": entry.evidence, "issue": entry.issue,
                 "at": entry.at + offset, "signature": entry.signature}
                for key, entry in self.records.items() if entry.evidence is not None]
        try:
            save_json(self.store, rows)
        except (OSError, TypeError, ValueError):
            pass

    def peek(self, key):
        """The last evidence read for `key`, without asking for a newer read."""
        with self.lock:
            return self.records.get(key, Entry()).evidence

    def current(self, key, signature, force=False):
        with self.lock:
            previous = self.records.get(key, Entry())
            if key in self.records:
                self.records.move_to_end(key)
            now = time.monotonic()
            ttl = min(30, self.ttl) if previous.issue else self.ttl
            if self.running != key and (force or previous.signature != signature or now - previous.at >= ttl):
                self.jobs[key] = signature
                self.jobs.move_to_end(key)
                while len(self.jobs) > 8:
                    self.jobs.popitem(last=False)
                if self.thread is None:
                    self.thread = threading.Thread(target=self.work, name=f"epic-{self.label.lower()}", daemon=True)
                    self.thread.start()
            pending = self.running == key or key in self.jobs
            return previous.evidence, previous.issue, pending

    def work(self):
        while True:
            with self.lock:
                if not self.jobs:
                    self.thread = None
                    return
                key, signature = self.jobs.popitem(last=True)
                self.running = key
                prior = self.records.get(key, Entry()).evidence
            try:
                evidence, warning = self.reader(signature, prior)
            except (OSError, ValueError, RecursionError, TypeError, KeyError, AttributeError,
                    subprocess.SubprocessError) as error:
                # Provider output may contain configuration or credentials.
                explanation = f" (HTTP {error.code})" if isinstance(error, HTTPError) else ""
                evidence, warning = prior, f"{self.label} evidence is unavailable{explanation}"
            with self.lock:
                self.records[key] = Entry(evidence, warning, time.monotonic(), signature)
                self.records.move_to_end(key)
                while len(self.records) > self.LIMIT:
                    self.records.popitem(last=False)
                if self.store:
                    self.save()
                self.running = None


def choose_pull(nodes, key, explicit):
    matches = []
    for node in map(obj, nodes):
        number, title = node.get("number"), node.get("title")
        if (type(number) is not int or number <= 0 or not isinstance(title, str)
                or node.get("state") not in ("OPEN", "MERGED")):
            continue
        if number == explicit or re.match(rf"^{re.escape(key)}\b", title, re.I):
            matches.append(node)
    return max(matches, key=lambda node: (
        node["number"] == explicit, node["state"] == "OPEN",
        node.get("mergedAt") or node.get("updatedAt") or "", node["number"],
    ), default=None)


def brief_pull(node, repo):
    number = node["number"]
    commits = obj(node.get("commits")).get("nodes") or []
    last = obj(obj(commits[-1]).get("commit")) if isinstance(commits, list) and commits else {}
    discussion = obj(node.get("reviewThreads"))
    threads = discussion.get("nodes")
    resolved = [obj(thread).get("isResolved") for thread in threads] if isinstance(threads, list) else None
    files = obj(node.get("files")).get("nodes") or []
    return {
        "key": f"{repo.lower()}#{number}", "number": number,
        "title": node["title"][:512], "state": node["state"], "draft": node.get("isDraft") is True,
        "decision": node.get("reviewDecision") or "", "mergeable": node.get("mergeable"),
        "merge_state": node.get("mergeStateStatus"),
        "checks": obj(last.get("statusCheckRollup")).get("state"), "base": node.get("baseRefName"),
        "added": node.get("additions"), "removed": node.get("deletions"),
        "file_count": node.get("changedFiles"),
        "unresolved": sum(item is False for item in resolved) if resolved is not None else None,
        "unresolved_partial": resolved is None or any(type(item) is not bool for item in resolved)
        or obj(discussion.get("pageInfo")).get("hasPreviousPage") is not False,
        "changed": [{
            "path": item["path"][:512], "added": item["additions"], "removed": item["deletions"],
        } for item in map(obj, files[:3]) if isinstance(item.get("path"), str)
            and type(item.get("additions")) is int and type(item.get("deletions")) is int],
    }


@dataclass(frozen=True)
class PullEvidence:
    requested: int | None
    pull: dict | None


class GitHub:
    def __init__(self, executable):
        self.executable = executable

    def read(self, signature, previous):
        repo, stories = signature
        if not re.fullmatch(REPO, repo) or any(not issue(key) for key, _ in stories):
            raise ValueError("Invalid repository or story key.")
        owner, name = repo.split("/")
        wanted = dict(stories)
        found = {key: value for key, value in (previous or {}).items()
                 if key in wanted and value.requested == wanted[key]}
        partial = False
        deadline = time.monotonic() + 25
        for start in range(0, len(stories), 20):
            batch = stories[start:start + 20]
            try:
                payload = self.query(repo, owner, name, batch, deadline)
            except (OSError, ValueError, subprocess.SubprocessError):
                partial = True
                continue
            data = obj(payload.get("data"))
            failed = [error["path"] for error in map(obj, payload.get("errors") or [])
                      if isinstance(error.get("path"), list) and error["path"]]
            partial |= bool(payload.get("errors")) or not data
            for index, (key, number) in enumerate(batch):
                search = f"s{index}"
                direct = f"p{index}"
                matches = obj(data.get(search)).get("nodes")
                exact = obj(data.get("exact")).get(direct) if number else None
                if not isinstance(matches, list) or any(path[0] == search for path in failed):
                    partial = True
                    continue
                node = choose_pull(matches + [exact], key, number)
                if (number and (node is None or node["number"] != number)
                        and any(path[0] == "exact" and (len(path) == 1 or path[1] == direct) for path in failed)):
                    continue
                # A verified empty result displaces an older open PR in the queue cache.
                found[key] = PullEvidence(number, brief_pull(node, repo) if node else None)
        return found, "Some GitHub PR evidence could not be refreshed" if partial else None

    def query(self, repo, owner, name, stories, deadline):
        fields, exact = [], []
        for index, (key, number) in enumerate(stories):
            search = json.dumps(f"repo:{repo} is:pr in:title {key} sort:updated-desc")
            fields.append(f"s{index}: search(query:{search}, type:ISSUE, first:5) {{ nodes {{ ...EpicPull }} }}")
            if type(number) is int and 0 < number < 2**31:
                exact.append(f"p{index}: pullRequest(number:{number}) {{ ...EpicPull }}")
        if exact:
            fields.append(f"exact: repository(owner:{json.dumps(owner)}, name:{json.dumps(name)}) {{ " + " ".join(exact) + " }")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ValueError("GitHub background read timed out.")
        query = "query CollieEpicPulls { " + " ".join(fields) + " } " + PR_FIELDS
        raw = read_command(
            [self.executable("gh"), "api", "graphql", "--hostname", "github.com", "-f", f"query={query}"],
            FEED_LIMIT, timeout=min(8, remaining), accept_partial=True,
        )
        return obj(json.loads(raw))


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


class Jira:
    def __init__(self, origin, email, token_file, opener=None):
        address = urlsplit(origin)
        if (address.scheme != "https" or not address.hostname
                or not re.fullmatch(r"[a-z0-9][a-z0-9-]*\.atlassian\.net", address.hostname)
                or address.netloc != address.hostname or address.path not in ("", "/")
                or address.query or address.fragment):
            raise ValueError("Use the HTTPS URL of the Jira Cloud site.")
        self.origin = f"https://{address.hostname}"
        self.email = email
        self.token_file = Path(token_file).expanduser()
        self.opener = opener or build_opener(NoRedirect()).open

    @classmethod
    def configured(cls):
        settings = [os.environ.get(key) for key in
                    ("COLLIE_EPIC_JIRA_URL", "COLLIE_EPIC_JIRA_EMAIL", "COLLIE_EPIC_JIRA_TOKEN_FILE")]
        return cls(*settings) if all(settings) else None

    def get(self, path, params, deadline):
        with self.token_file.open("rb") as handle:
            token = handle.read(4097).strip()
        if not token or len(token) > 4096:
            raise ValueError("Invalid Jira token file.")
        basic = base64.b64encode(self.email.encode("utf-8") + b":" + token).decode("ascii")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise ValueError("Jira background read timed out.")
        request = Request(self.origin + path + "?" + urlencode(params),
                          headers={"Accept": "application/json", "Authorization": f"Basic {basic}"})
        with self.opener(request, timeout=min(7, remaining)) as response:
            raw = response.read(FEED_LIMIT + 1)
        if len(raw) > FEED_LIMIT:
            raise ValueError("Jira response exceeds the evidence limit.")
        return obj(json.loads(raw))

    def search(self, jql, deadline):
        fields = "summary,status,labels,issuelinks"
        params = {"jql": jql, "fields": fields, "maxResults": 100}
        cursors = set()
        rows = {}
        while True:
            result = self.get("/rest/api/3/search/jql", params, deadline)
            issues = result.get("issues")
            if not isinstance(issues, list):
                raise ValueError("Jira returned invalid issues.")
            for row in map(obj, issues):
                if key := issue(row.get("key")):
                    rows[key] = row
            if len(rows) > 500:
                raise ValueError("Jira returned more than 500 issues.")
            next_page = result.get("nextPageToken")
            if not next_page:
                return rows
            if not isinstance(next_page, str) or len(next_page) > 2048 or next_page in cursors:
                raise ValueError("Jira returned an invalid page token.")
            cursors.add(next_page)
            params["nextPageToken"] = next_page

    def summaries(self, jql, deadline):
        result = self.get("/rest/api/3/search/jql", {"jql": jql, "fields": "summary", "maxResults": 100},
                          deadline)
        rows = result.get("issues")
        return {key: row for row in map(obj, rows if isinstance(rows, list) else [])
                if (key := issue(row.get("key")))}

    def titles(self, signature, _previous):
        """Each epic's summary, in one search per 45 epics: what the Epic list names them by
        before any of them is opened."""
        keys = [key for key in signature if issue(key)]
        deadline = time.monotonic() + 20
        found = {}
        for start in range(0, len(keys), 45):
            rows = self.summaries(f"key in ({', '.join(keys[start:start + 45])})", deadline)
            for key, row in rows.items():
                summary = obj(row.get("fields")).get("summary")
                if isinstance(summary, str) and summary.strip():
                    found[key] = summary.strip()[:512]
        return found, None

    def read(self, signature, _previous):
        key, recorded = signature
        if not issue(key) or any(not issue(story) for story in recorded):
            raise ValueError("Invalid tracker key.")
        deadline = time.monotonic() + 20
        children = self.search(f"parent = {key} ORDER BY Rank ASC", deadline)
        extras = sorted(set(recorded) - children.keys())
        for start in range(0, len(extras), 45):
            batch = ", ".join(extras[start:start + 45])
            children.update(self.search(f"key in ({batch})", deadline))
        stories, related = {}, {}
        for child_key, raw in children.items():
            facts = issue_facts(raw)
            blockers, dependents = [], []
            for link in map(obj, obj(raw.get("fields")).get("issuelinks") or []):
                if obj(link.get("type")).get("name", "").casefold() != "blocks":
                    continue
                for mode, target in (("inwardIssue", blockers), ("outwardIssue", dependents)):
                    linked = obj(link.get(mode))
                    if linked_key := issue(linked.get("key")):
                        target.append(linked_key)
                        related[linked_key] = issue_facts(linked)
            stories[child_key] = {**facts, "blocked_by": blockers, "blocks": dependents}
        title = ""
        try:
            epic = self.get(f"/rest/api/3/issue/{key}", {"fields": "summary"}, deadline)
            title = obj(epic.get("fields")).get("summary") or ""
        except (OSError, ValueError):
            pass
        outside = {key: value for key, value in related.items() if key not in stories}
        return {"stories": stories, "outside": outside, "title": title, "origin": self.origin}, None


class AcliJira(Jira):
    """Jira through `acli`, the Atlassian CLI, on its own sign-in, as Herdr reads it: no
    token file to keep. `acli` searches return Jira's REST issue JSON but can't include
    issue links, or the time an issue last changed, so each story's links come from a view
    of it, which takes seconds. A view is kept until a JQL search on `updated` says the
    story changed, since adding or removing a link changes it; with a `store` the views
    outlive HQ."""

    # How long a story's links are kept when the search for changed stories fails, and at
    # most when it says the story hasn't changed.
    LINKS_SECONDS = 600
    LINKS_KEEP_SECONDS = 7 * 86400
    LINKS_LIMIT = 4000
    TIMEOUT_SECONDS = 45

    def __init__(self, origin, executable="acli", store=None):
        super().__init__(origin, "", os.devnull)
        self.executable = executable
        self.store = store
        self.links = {}
        self.links_lock = threading.Lock()
        rows = load_json(store) if store else None
        for key, row in (rows if isinstance(rows, dict) else {}).items():
            row = obj(row)
            if issue(key) and type(row.get("at")) in (int, float) and isinstance(row.get("links"), list):
                self.links[key] = (row["at"], row["links"])

    @classmethod
    def configured(cls, store=None):
        """An `acli` signed in to a Jira Cloud site, when `epic.json` in Collie's
        configuration directory says `{"jira": "acli"}`; else None."""
        try:
            options = json.loads((hq_legacy.config_directory() / "epic.json").read_text())
        except (OSError, ValueError):
            return None
        if not isinstance(options, dict) or options.get("jira") != "acli":
            return None
        executable = shutil.which("acli")
        if executable is None:
            return None
        try:
            result = subprocess.run([executable, "jira", "auth", "status"], capture_output=True,
                                    text=True, timeout=15)
        except (OSError, subprocess.SubprocessError):
            return None
        site = re.search(r"Site:\s*([a-z0-9][a-z0-9-]*\.atlassian\.net)", result.stdout)
        return cls(f"https://{site.group(1)}", executable, store) if result.returncode == 0 and site else None

    def acli(self, *args):
        result = subprocess.run([self.executable, "jira", "workitem", *args, "--json"],
                                capture_output=True, text=True, timeout=self.TIMEOUT_SECONDS)
        if result.returncode != 0:
            raise ValueError(f"acli: {(result.stderr or result.stdout).strip()[:200]}")
        return json.loads(result.stdout)

    def issue_links(self, key, keep):
        """The story's links: the kept view when `keep` says it still holds, else a new one."""
        now = time.time()
        with self.links_lock:
            kept = self.links.get(key)
        if kept and keep(now - kept[0]):
            return kept[1]
        try:
            links = obj(obj(self.acli("view", key, "--fields", "key,issuelinks")).get("fields")).get("issuelinks")
        except (OSError, ValueError, subprocess.SubprocessError):
            return kept[1] if kept else []
        links = links if isinstance(links, list) else []
        with self.links_lock:
            self.links[key] = (now, links)
        return links

    def changed(self, keys):
        """The stories among `keys` that changed since their kept link views were read, from
        one JQL search per 45 stories; None when Jira couldn't say."""
        now = time.time()
        with self.links_lock:
            ages = [now - self.links[key][0] for key in keys if key in self.links]
        if not ages:
            return set()
        # Relative minutes, so Jira's time zone for the user doesn't matter, with a margin
        # for clocks and Jira's own indexing.
        since = int(max(ages) // 60) + 2
        found = set()
        try:
            for start in range(0, len(keys), 45):
                batch = ", ".join(keys[start:start + 45])
                # `--fields key` alone gives null rows, so ask for the summary too.
                rows = self.acli("search", "--jql", f"key in ({batch}) AND updated >= -{since}m",
                                 "--fields", "key,summary", "--paginate")
                found |= {key for row in map(obj, rows if isinstance(rows, list) else [])
                          if (key := issue(row.get("key")))}
        except (OSError, ValueError, subprocess.SubprocessError):
            return None
        return found

    def save_links(self):
        with self.links_lock:
            kept = sorted(self.links.items(), key=lambda item: item[1][0])[-self.LINKS_LIMIT:]
            self.links = dict(kept)
            rows = {key: {"at": at, "links": links} for key, (at, links) in kept}
        try:
            save_json(self.store, rows)
        except (OSError, TypeError, ValueError):
            pass

    def search(self, jql, deadline):
        found = self.acli("search", "--jql", jql, "--fields", "key,summary,status,labels", "--paginate")
        rows = {key: row for row in map(obj, found if isinstance(found, list) else [])
                if (key := issue(row.get("key")))}
        if len(rows) > 500:
            raise ValueError("Jira returned more than 500 issues.")
        changed = self.changed(list(rows))

        def links(key):
            if changed is None:
                return self.issue_links(key, lambda age: age < self.LINKS_SECONDS)
            return self.issue_links(key, lambda age: key not in changed and age < self.LINKS_KEEP_SECONDS)

        with ThreadPoolExecutor(6) as pool:
            for key, found_links in zip(rows, pool.map(links, rows)):
                rows[key] = {**rows[key], "fields": {**obj(rows[key].get("fields")), "issuelinks": found_links}}
        if self.store:
            self.save_links()
        return rows

    def summaries(self, jql, _deadline):
        found = self.acli("search", "--jql", jql, "--fields", "key,summary", "--paginate")
        return {key: row for row in map(obj, found if isinstance(found, list) else [])
                if (key := issue(row.get("key")))}

    def get(self, path, params, deadline):
        # Only the epic's own summary is read this way.
        if not (match := re.fullmatch(r"/rest/api/3/issue/([A-Z][A-Z0-9_]*-\d+)", path)):
            raise ValueError("acli reads only issues.")
        return obj(self.acli("view", match.group(1), "--fields", "key,summary"))


def issue_facts(item):
    fields = obj(item.get("fields"))
    status = obj(fields.get("status"))
    return {
        "title": fields.get("summary"), "status": status.get("name"),
        "category": obj(status.get("statusCategory")).get("key"),
        "labels": [label for label in fields.get("labels") or [] if isinstance(label, str)],
    }
