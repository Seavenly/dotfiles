"""Read GitHub and tuicr on the Rex host for the Collie Review workspace."""

from concurrent.futures import ThreadPoolExecutor
from collections import OrderedDict, namedtuple
from dataclasses import asdict, dataclass
from datetime import datetime, time as hour, timedelta, timezone
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import threading
from tempfile import NamedTemporaryFile
import time
from urllib.parse import urlsplit

import hq_legacy


REPO = r"[A-Za-z0-9][A-Za-z0-9-]{0,99}/[A-Za-z0-9_.-]{1,100}"
PR = re.compile(rf"({REPO})#([1-9][0-9]{{0,9}})")
SLUG = re.compile(rf"(?:gh:)?({REPO})/pr/([1-9][0-9]{{0,9}})")
LOCAL_SLUG = re.compile(r"local:[0-9a-f]{32}")
COMMIT = re.compile(r"(?:[0-9a-f]{40}|[0-9a-f]{64})")
LOGIN = re.compile(r"[a-z0-9][a-z0-9-]{0,99}(?:\[bot\])?")
LABEL_COLOR = re.compile(r"[0-9a-fA-F]{6}")
POLL_SECONDS = 300
# The most of a PR description Review renders; GitHub allows 65,536 characters.
DESCRIPTION_LIMIT = 65536
REGISTRY_SECONDS = 60
DIFF_LIMIT = 8 * 1024 * 1024
FEED_LIMIT = 2 * 1024 * 1024
CACHE_LIMIT = 16 * 1024 * 1024
SEARCH_LIMIT = 150
# The most task-linked pull requests outside the feed's searches that one poll reads.
LINKED_LIMIT = 60
LINKED_KEY = re.compile(r"([A-Za-z0-9][A-Za-z0-9-]{0,99}/[A-Za-z0-9_.-]{1,100})#([1-9][0-9]{0,9})")
LINKED_FIELDS = """
    title state isDraft reviewDecision mergeable author { login }
    labels(first: 20) { nodes { name color } }
    latestOpinionatedReviews(last: 20) {
      pageInfo { hasPreviousPage }
      nodes { author { login __typename } state }
    }
    head: commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
"""
ACTIVITY_PAGE_SIZE = 50
ACTIVITY_PAGE_LIMIT = 3
THREAD_PAGE_SIZE = 30
THREAD_PAGE_LIMIT = 4
THREAD_COMMENT_FIELDS = "id author { login __typename } createdAt bodyText body url"
COMMENT_COPY_LIMIT = 4096
DISCUSSION_COPY_BUDGET = 128 * 1024
PR_FIELDS = (
    "number,title,author,isDraft,updatedAt,reviewDecision,reviewRequests,assignees,labels,mergeable,"
    "headRefName,headRepository,headRepositoryOwner"
)
OVERVIEW_FIELDS = (
    "number,title,author,isDraft,state,reviewDecision,mergeable,headRefName,baseRefName,"
    "additions,deletions,changedFiles,statusCheckRollup,body,labels"
)
ACTIVITY_QUERY = """
query CollieReviewActivity($search: String!, $viewer: String!, $pageSize: Int!, $cursor: String) {
  search(query: $search, first: $pageSize, after: $cursor, type: ISSUE) {
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on PullRequest {
        number title updatedAt isDraft reviewDecision mergeable
        author { login }
        labels(first: 20) { nodes { name color } }
        reviews(last: 25) { nodes { author { login } submittedAt } }
        viewerReview: reviews(last: 1, author: $viewer,
                              states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]) {
          nodes { author { login } submittedAt }
        }
        latestOpinionatedReviews(last: 20) {
          pageInfo { hasPreviousPage }
          nodes { author { login __typename } state }
        }
        head: commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
        comments(last: 25) { nodes { author { login } createdAt } }
        commits(last: 10) { nodes { commit { committedDate author { user { login } } } } }
        reviewThreads(last: 15) {
          nodes { comments(last: 5) { nodes { author { login } createdAt } } }
        }
      }
    }
  }
}
"""
DISCUSSION_QUERY = """
query CollieReviewDiscussion($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      author { login }
      commits(last: 10) { nodes { commit { committedDate author { user { login } } } } }
      feedbackComments: comments(last: 25) { nodes { author { login } createdAt } }
      feedbackReviews: reviews(last: 25) { nodes { author { login } submittedAt } }
      reviewThreads(last: 25) {
        pageInfo { hasPreviousPage }
        nodes {
          id path line originalLine diffSide isResolved isOutdated
          comments(first: 1) { totalCount nodes { id author { login __typename } createdAt bodyText body url diffHunk } }
          recent: comments(last: 5) { nodes { id author { login __typename } createdAt bodyText body url } }
        }
      }
      comments(last: 6) { nodes { author { login __typename } bodyText createdAt url } }
      reviews(last: 6) { nodes { author { login __typename } bodyText submittedAt state url } }
    }
  }
}
"""
BRANCH_PULL_QUERY = """
query CollieBranchPulls($owner: String!, $name: String!, $upOwner: String!, $upName: String!,
                      $branch: String!, $includeUpstream: Boolean!) {
  origin: repository(owner: $owner, name: $name) {
    nameWithOwner
    ...BranchPulls
  }
  upstream: repository(owner: $upOwner, name: $upName) @include(if: $includeUpstream) {
    nameWithOwner
    ...BranchPulls
  }
}
fragment BranchPulls on Repository {
  pullRequests(first: 30, states: [OPEN], headRefName: $branch,
               orderBy: {field: UPDATED_AT, direction: DESC}) {
    pageInfo { hasNextPage }
    nodes { number title state headRefName headRepository { nameWithOwner } }
  }
}
"""


@dataclass(frozen=True)
class Hours:
    days: tuple
    first: int
    last: int

    def resumes(self, now):
        if now.isoweekday() in self.days and self.first <= now.hour <= self.last:
            return None
        for offset in range(8):
            date = now.date() + timedelta(days=offset)
            candidate = datetime.combine(date, hour(self.first))
            if date.isoweekday() in self.days and candidate > now:
                return int(candidate.timestamp())
        raise ValueError("Configure at least one working day.")


DEFAULT_HOURS = Hours((1, 2, 3, 4, 5), 8, 17)


@dataclass(frozen=True)
class BotGate:
    repositories: tuple[str, ...]
    review_labels: tuple[str, ...]
    approval_labels: tuple[str, ...]
    other_labels: tuple[str, ...]
    timeout_minutes: int

    @property
    def labels(self):
        return frozenset((*self.review_labels, *self.approval_labels, *self.other_labels))


def bot_gate_config(data, repositories):
    if data is None:
        return None
    if not isinstance(data, dict):
        raise ValueError("bot_gate must be a JSON object.")
    repos = data.get("repositories", [])
    if (not isinstance(repos, list) or not repos or len(repos) > 30
            or any(not isinstance(repo, str) or repo.lower() not in repositories for repo in repos)):
        raise ValueError("bot_gate.repositories must be listed under repositories.")

    def labels(key):
        values = data.get(key, [])
        if (not isinstance(values, list) or len(values) > 12
                or any(not isinstance(value, str) or not 1 <= len(value.strip()) <= 80
                       or any(ord(ch) < 32 or ord(ch) == 127 for ch in value) for value in values)):
            raise ValueError(f"bot_gate.{key} accepts up to 12 non-empty GitHub labels.")
        return tuple(dict.fromkeys(value.strip().casefold() for value in values))

    review, approval, other = (labels(key) for key in ("review_labels", "approval_labels", "other_labels"))
    if not (review or approval or other):
        raise ValueError("Configure at least one label under bot_gate.")
    minutes = data.get("timeout_minutes", 30)
    if type(minutes) is not int or not 0 <= minutes <= 10080:
        raise ValueError("bot_gate.timeout_minutes must be between 0 and 10080.")
    return BotGate(tuple(dict.fromkeys(repo.lower() for repo in repos)), review, approval, other, minutes)


@dataclass(frozen=True)
class Config:
    repositories: tuple = ()
    teams: tuple = ()
    hours: Hours | None = DEFAULT_HOURS
    ignored: frozenset = frozenset(("github-actions",))
    bot_gate: BotGate | None = None

    def feed_key(self):
        config = [self.repositories, self.teams, sorted(self.ignored)]
        if self.bot_gate is not None:
            config.append(asdict(self.bot_gate))
        return sha256(json.dumps(config).encode()).hexdigest()


def working_hours(data):
    if data is None:
        return None
    if not isinstance(data, dict):
        raise ValueError("working_hours must be a JSON object or null.")
    days = data.get("days", list(DEFAULT_HOURS.days))
    first = data.get("first", DEFAULT_HOURS.first)
    last = data.get("last", DEFAULT_HOURS.last)
    if (not isinstance(days, list) or not 1 <= len(days) <= 7
            or any(type(day) is not int or not 1 <= day <= 7 for day in days)):
        raise ValueError("working_hours.days uses ISO weekdays from 1 (Mon) to 7 (Sun).")
    if type(first) is not int or type(last) is not int or not 0 <= first <= last <= 23:
        raise ValueError("Set working_hours.first and last to ordered hours from 0 to 23.")
    return Hours(tuple(sorted(set(days))), first, last)


def snooze_until(duration, now):
    if duration == "week":
        date = now.date() + timedelta(days=7)
    elif duration == "next_workday":
        hours = config().hours or DEFAULT_HOURS
        date = next(now.date() + timedelta(days=offset) for offset in range(1, 8)
                    if (now.date() + timedelta(days=offset)).isoweekday() in hours.days)
    else:
        raise ValueError("Choose the next working day or one week.")
    return int(datetime.combine(date, hour.min).timestamp())


def coordinate(value):
    match = PR.fullmatch(value) if isinstance(value, str) else None
    if match is None:
        raise ValueError("Enter a pull request as owner/repository#number.")
    return match[1].lower(), int(match[2])


def linked_coordinate(value):
    if isinstance(value, str):
        value = value.strip()
        if value.startswith("https://"):
            url = urlsplit(value)
            path = re.fullmatch(rf"/({REPO})/pull/([1-9][0-9]{{0,9}})/?", url.path)
            if url.netloc == "github.com" and path:
                return coordinate(f"{path[1]}#{path[2]}")
            raise ValueError("Enter a GitHub pull request URL or owner/repository#number.")
    return coordinate(value)


def github_remote(value):
    """Return the GitHub owner/repository of a recognized fetch URL."""
    if value.lower().startswith("git@github.com:"):
        path = value.split(":", 1)[1]
    else:
        try:
            url = urlsplit(value)
            if url.scheme not in ("https", "ssh", "git") or url.hostname != "github.com":
                return None
        except ValueError:
            return None
        path = url.path
    repo = path.strip("/").removesuffix(".git")
    return repo if re.fullmatch(REPO, repo) else None


def pull_timestamp(value):
    if not isinstance(value, str):
        return None
    try:
        clock = datetime.fromisoformat(value.replace("Z", "+00:00"))
        if clock.tzinfo is not None:
            return max(0, int(clock.timestamp()))
    except (OverflowError, OSError, ValueError):
        pass
    return None


def focus(key, file, find):
    repo, number = coordinate(key)
    if (not isinstance(file, str) or not 1 <= len(file) <= 1024
            or file.startswith("/") or any(part in ("", ".", "..") for part in file.split("/"))
            or any(ord(character) < 32 for character in file)):
        raise ValueError("Enter a repository-relative file path for the link.")
    if (not isinstance(find, str) or not 1 <= len(find) <= 512
            or not find.strip() or any(ord(character) < 32 and character != "\t" for character in find)):
        raise ValueError("Enter a short, single line of changed text for the link.")
    return {"key": f"{repo}#{number}", "file": file, "find": find}


def config():
    path = hq_legacy.config_directory() / "review.json"
    try:
        with path.open() as source:
            contents = source.read(65537)
    except FileNotFoundError:
        return Config()
    if len(contents) > 65536:
        raise ValueError("Review configuration exceeds 64 KiB.")
    data = json.loads(contents)
    if not isinstance(data, dict):
        raise ValueError("Review configuration must be a JSON object.")
    repos = data.get("repositories", [])
    teams = data.get("teams", [])
    ignored = data.get("ignored_authors", [])
    if (not isinstance(repos, list) or len(repos) > 30
            or any(not isinstance(r, str) or not re.fullmatch(REPO, r) for r in repos)):
        raise ValueError("Configure up to 30 repositories as owner/repository.")
    if (not isinstance(teams, list) or len(teams) > 30
            or any(not isinstance(t, str) or not re.fullmatch(REPO, t) for t in teams)):
        raise ValueError("Configure up to 30 review teams as organization/team.")
    if (not isinstance(ignored, list) or len(ignored) > 100
            or any(not isinstance(name, str) or not LOGIN.fullmatch(name.lower()) for name in ignored)):
        raise ValueError("Configure up to 100 ignored GitHub logins.")
    repositories = tuple(dict.fromkeys(r.lower() for r in repos))
    return Config(repositories,
                  tuple(dict.fromkeys(t.lower() for t in teams)),
                  working_hours(data.get("working_hours", {})),
                  frozenset(name.lower().removesuffix("[bot]") for name in ignored) | Config.ignored,
                  bot_gate_config(data.get("bot_gate"), repositories))


def read_command(argv, limit, timeout=15, cwd=None, accept_partial=False, unset_env=(), extra_env=None,
                 accepted_status=(0,), capture_diagnostics=False, pass_fds=()):
    """Bound bytes and wall time while github and tuicr run."""
    deadline = time.monotonic() + timeout
    env = dict(os.environ, GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1",
               GH_NO_EXTENSION_UPDATE_NOTIFIER="1", NO_COLOR="1")
    search_paths = [os.environ.get("PATH", os.defpath), str(Path.home() / ".local/bin"),
                    str(Path.home() / ".local/share/mise/shims")]
    env["PATH"] = os.pathsep.join(search_paths)
    for key in unset_env:
        env.pop(key, None)
    if extra_env:
        env.update(extra_env)
    stderr = subprocess.STDOUT if capture_diagnostics else subprocess.DEVNULL
    with subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=stderr, env=env, cwd=cwd, start_new_session=True, pass_fds=pass_fds) as process:
        try:
            data = bytearray()
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not selector.select(remaining):
                        raise ValueError("Command took too long.")
                    chunk = os.read(process.stdout.fileno(), 65536)
                    if not chunk:
                        break
                    data.extend(chunk)
                    if len(data) > limit:
                        raise ValueError(f"Response exceeds {limit // (1024 * 1024)} MiB.")
            output = data.decode("utf-8", errors="replace")
            if process.wait(timeout=max(0, deadline - time.monotonic())) not in accepted_status and not accept_partial:
                if capture_diagnostics:
                    detail = "".join(ch if ch.isprintable() or ch in "\n\t" else " " for ch in output[:1500]).strip()
                    if detail:
                        raise ValueError(detail)
                raise ValueError(f"{Path(argv[0]).name} returned an error.")
            return output
        except (Exception, KeyboardInterrupt):
            # A provider shim can leave descendants holding its output pipe open.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            raise


def object_list(data):
    if not isinstance(data, list) or any(not isinstance(row, dict) for row in data):
        raise ValueError("Provider returned an invalid list.")
    return data


def authoring_head(entry):
    repository = entry.get("headRepository")
    branch = entry.get("headRefName")
    if not isinstance(repository, dict) or not isinstance(branch, str) or not branch or len(branch) > 1024:
        return None
    identity = repository.get("nameWithOwner")
    if not identity:
        owner = entry.get("headRepositoryOwner")
        if isinstance(owner, dict) and isinstance(owner.get("login"), str) and isinstance(repository.get("name"), str):
            identity = f"{owner['login']}/{repository['name']}"
    if isinstance(identity, str) and re.fullmatch(REPO, identity):
        return {"repository": identity.lower(), "branch": branch}
    return None


def github_rows(run, repo, login, settings, previous, previous_approvals):
    org = repo.split("/")[0]
    gate = settings.bot_gate
    if gate is not None and repo not in gate.repositories:
        gate = None
    eligible_teams = [team for team in settings.teams if team.split("/")[0] == org]
    searches = [
        (f"author:{login}", "Your pull requests"),
        (f"assignee:{login} draft:false", "Assigned to you"),
        (f"review-requested:{login} draft:false", "Review requested"),
        *((f"team-review-requested:{team} draft:false", f"Team request · {team}") for team in eligible_teams),
    ]
    entries = {}
    warnings = []
    approvals = {}
    limited = {}
    coverage = []

    def read_search(search, category):
        # gh follows server cursors. The extra result tells us when our budget cut off a search.
        raw = run("gh", "pr", "list", "--repo", repo, "--state", "open", "--limit", str(SEARCH_LIMIT + 1),
                  "--search", f"{search} sort:updated-desc", "--json", PR_FIELDS)
        entries_read = object_list(raw)
        if len(entries_read) > SEARCH_LIMIT:
            limited[category] = entries_read[SEARCH_LIMIT - 1]["updatedAt"]
            coverage.append(f"{repo} · {category}: fetched the newest {SEARCH_LIMIT}.")
        for entry in entries_read[:SEARCH_LIMIT]:
            number = entry["number"]
            if type(number) is not int or not 1 <= number < 10**10:
                raise ValueError("GitHub returned an invalid pull request number.")
            if number not in entries or entries[number]["updatedAt"] <= entry["updatedAt"]:
                entries[number] = entry
    for search, category in searches:
        read_search(search, category)
    if gate is not None and gate.review_labels:
        labels = ",".join(json.dumps(label, ensure_ascii=False) for label in gate.review_labels)
        try:
            read_search(f"review:approved label:{labels} draft:false", "Bot approvals")
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
            warnings.append(f"{repo} · Could not find approved PRs with review bot labels.")

    rows = []
    approved = []
    for number, entry in entries.items():
        author = entry.get("author") or {}
        name = author.get("login") or ""
        draft = entry["isDraft"]
        decision = entry.get("reviewDecision") or ""
        assigned = any(person.get("login", "").lower() == login for person in entry["assignees"])
        direct = any(person.get("login", "").lower() == login for person in entry["reviewRequests"])
        team_requests = {
            slug if "/" in slug else f"{org}/{slug}"
            for person in entry["reviewRequests"] if (slug := (person.get("slug") or "").lower())
        } & set(eligible_teams)
        reasons = (["Assigned to you"] if assigned else []) + (["Review requested"] if direct else [])
        reasons.extend(f"Team request · {team}" for team in sorted(team_requests))
        if name.lower() == login:
            lane = "mine"
        elif not draft and reasons:
            lane = "team"
        else:
            continue
        row = {
            "key": f"{repo}#{number}", "repository": repo, "number": number,
            "title": entry["title"], "author": name, "draft": draft, "updated": entry["updatedAt"],
            "decision": decision, "lane": lane, "reasons": reasons,
            "signals": pull_signals(entry, settings.ignored),
            **label_fields(entry.get("labels") or []),
        }
        if lane == "mine" and (head := authoring_head(entry)) is not None:
            row["authoring_head"] = head
        if lane == "mine" or decision != "APPROVED":
            rows.append(row)
        elif gate is not None and any(label.casefold() in gate.review_labels for label in row["labels"]):
            approved.append(row)
    seen = {row["number"] for row in rows}
    seen.update(number for number, entry in entries.items() if entry.get("reviewDecision") == "APPROVED")
    try:
        rereviews, incomplete = github_rereviews(run, repo, login, settings.ignored, seen)
        rows.extend(rereviews)
        if incomplete:
            coverage.append(f"{repo} · Re-reviews: {incomplete}")
            rows.extend(dict(row) for row in previous if row.get("rereview") and row["number"] not in seen)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
        warnings.append(f"{repo} · Could not check re-reviews. {error}")
        rows.extend(dict(row) for row in previous if row.get("rereview") and row["number"] not in seen)
    if gate is not None:
        warnings.extend(apply_bot_gate(run, repo, gate, rows, previous, int(time.time())))
        if approved:
            rescued, approvals, issues = bot_approved_rows(run, repo, approved, previous_approvals, settings.ignored)
            rows.extend(rescued)
            warnings.extend(issues)
    # Recover older cached rows only where a capped search could still contain them.
    # Prefer fresh data whenever another search returned the same PR.
    present = set(entries) | {row["number"] for row in rows}
    for row in previous:
        if row["number"] in present:
            continue
        if row["lane"] == "mine":
            categories = ("Your pull requests",)
        elif row["decision"] == "APPROVED":
            categories = ("Bot approvals",)
        else:
            categories = row["reasons"]
        if any(category in limited and row["updated"] <= limited[category] for category in categories):
            rows.append(dict(row))
    mine = [row for row in rows if row["lane"] == "mine"]
    if mine:
        cached = {row["number"]: {"feedback_times": row["feedback_times"]} for row in previous
                  if row["lane"] == "mine" and "feedback_times" in row}
        try:
            activity, incomplete = my_activity(run, repo, login, settings.ignored)
            if incomplete:
                coverage.append(f"{repo} · Feedback: {incomplete}")
                activity = cached | activity
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
            warnings.append(f"{repo} · Could not check feedback. {error}")
            activity = cached
        for row in mine:
            row.update(activity.get(row["number"], {}))
    return rows, warnings, approvals, coverage


def nodes(entry, name):
    connection = entry.get(name)
    return object_list(connection.get("nodes") or []) if connection else []


def github_pull_batch(run, repo, numbers, operation, fields, variables=()):
    owner, name = repo.split("/")
    pulls = {}
    for start in range(0, len(numbers), 20):
        batch = numbers[start:start + 20]
        aliases = " ".join(
            f"p{number}: pullRequest(number: {number}) {{ number updatedAt {fields} }}" for number in batch
        )
        params = "".join(f", ${key}: {kind}" for key, kind, _ in variables)
        query = f"""query {operation}($owner: String!, $name: String!{params}) {{
          repository(owner: $owner, name: $name) {{ nameWithOwner {aliases} }}
        }}"""
        args = tuple(arg for key, _, value in variables for arg in ("-f", f"{key}={value}"))
        try:
            raw = run("gh", "api", "graphql", "--hostname", "github.com", "-f", f"query={query}",
                      "-f", f"owner={owner}", "-f", f"name={name}", *args, accept_partial=True)
            repository = (raw.get("data") or {}).get("repository") or {}
            if (repository.get("nameWithOwner") or "").casefold() != repo:
                continue
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
            continue
        for number in batch:
            pull = repository.get(f"p{number}")
            if isinstance(pull, dict) and pull.get("number") == number:
                pulls[number] = pull
    return pulls


def bot_approval(pull, updated, ignored):
    if pull.get("updatedAt") != updated:
        return None
    data = pull.get("latestOpinionatedReviews")
    if not isinstance(data, dict):
        return None
    page = data.get("pageInfo")
    if not isinstance(page, dict) or page.get("hasPreviousPage") is not False:
        return None
    reviews = data.get("nodes")
    if not isinstance(reviews, list) or any(not isinstance(review, dict) for review in reviews):
        return None
    bots = set()
    for review in reviews:
        state = review.get("state")
        if not isinstance(state, str):
            return None
        if state != "APPROVED":
            continue
        person = review.get("author")
        if not isinstance(person, dict) or not isinstance(person.get("login"), str) or not person["login"]:
            return ()  # A deleted account counts as a person.
        login = person["login"].casefold()
        if person.get("__typename") != "Bot" and not login.endswith("[bot]") and login not in ignored:
            return ()
        bots.add(person["login"])
    return tuple(sorted(bots, key=str.casefold))


def bot_approved_rows(run, repo, candidates, previous, ignored):
    needed = sorted(row["number"] for row in candidates
                    if (row["number"], row["updated"]) not in previous)
    fields = """
        latestOpinionatedReviews(last: 100) {
          pageInfo { hasPreviousPage }
          nodes { state author { __typename login } }
        }
    """
    pulls = github_pull_batch(run, repo, needed, "CollieBotApprovals", fields)
    accepted, cache, incomplete = [], {}, []
    for row in candidates:
        key = row["number"], row["updated"]
        verdict = previous.get(key)
        if verdict is None:
            verdict = bot_approval(pulls.get(key[0], {}), key[1], ignored)
        if verdict is None:
            incomplete.append(key[0])
            continue
        cache[key] = verdict
        if verdict:
            row["signals"]["human_approval"] = False
            row["bot_note"] = f"Approved by {', '.join(verdict)} alone. A human review is still requested."
            accepted.append(row)
    return accepted, cache, bot_warnings(repo, "approvals", incomplete)


def bot_timeline(run, repo, numbers, cutoff):
    since = datetime.fromtimestamp(cutoff, timezone.utc).isoformat()
    fields = """
        state isDraft createdAt
        timelineItems(last: 40, since: $since, itemTypes: [READY_FOR_REVIEW_EVENT, UNLABELED_EVENT]) {
          pageInfo { hasPreviousPage }
          nodes {
            __typename
            ... on ReadyForReviewEvent { createdAt }
            ... on UnlabeledEvent { createdAt label { name } }
          }
        }
    """
    return github_pull_batch(run, repo, numbers, "CollieBotTimeline", fields, (("since", "DateTime!", since),))


def bot_wait_start(pull, updated, labels, cutoff):
    if pull.get("updatedAt") != updated or pull.get("state") != "OPEN" or pull.get("isDraft") is not False:
        return None
    created = pull_timestamp(pull.get("createdAt"))
    timeline = pull.get("timelineItems")
    if created is None or not isinstance(timeline, dict):
        return None
    page = timeline.get("pageInfo")
    events = timeline.get("nodes")
    if not isinstance(page, dict) or type(page.get("hasPreviousPage")) is not bool:
        return None
    if not isinstance(events, list) or any(not isinstance(event, dict) for event in events):
        return None
    times = [created]
    for event in events:
        kind = event.get("__typename")
        if kind == "UnlabeledEvent":
            label = event.get("label")
            if not isinstance(label, dict) or not isinstance(label.get("name"), str):
                return None
            if label["name"].casefold() not in labels:
                continue
        elif kind != "ReadyForReviewEvent":
            return None
        at = pull_timestamp(event.get("createdAt"))
        if at is None:
            return None
        times.append(at)
    since = max(times)
    if since <= cutoff and page["hasPreviousPage"]:
        return None
    return since


def apply_bot_gate(run, repo, gate, rows, previous, now):
    labels = gate.labels
    cutoff = now - gate.timeout_minutes * 60
    known = {(row["number"], row["updated"]): row["bot_wait_since"] for row in previous
             if type(row.get("bot_wait_since")) is int}
    pending = []
    for row in rows:
        if row["lane"] != "team":
            continue
        for field in ("held_by_bot", "bot_note", "bot_wait_since", "review_gate_label"):
            row.pop(field, None)
        seen = {label.casefold(): label for label in row["labels"]}
        needs_review = seen.keys() & set(gate.review_labels)
        approved = seen.keys() & set(gate.approval_labels)
        found = seen.keys() & labels
        if needs_review:
            matching = [seen[label] for label in sorted(needs_review)]
            row["review_gate_label"] = matching[0]
            row["bot_note"] = f"Bot labels: {', '.join(matching)}"
        elif approved:
            row["held_by_bot"] = True
            row["bot_note"] = f"Bot approved: {', '.join(seen[label] for label in sorted(approved))}"
        elif found:
            row["bot_note"] = f"Bot labels: {', '.join(seen[label] for label in sorted(found))}"
        elif not gate.timeout_minutes:
            row["held_by_bot"] = True
            row["bot_note"] = "Waiting for the review bot"
        else:
            pending.append(row)
    numbers = sorted({row["number"] for row in pending
                      if (row["number"], row["updated"]) not in known})
    errors = []
    timelines = bot_timeline(run, repo, numbers, cutoff)
    for row in pending:
        number = row["number"]
        since = known.get((number, row["updated"]))
        if since is None:
            since = bot_wait_start(timelines.get(number, {}), row["updated"], labels, cutoff)
        if since is None:
            errors.append(number)
            continue
        row["bot_wait_since"] = since
        if since > cutoff:
            row["held_by_bot"] = True
            row["bot_note"] = "Waiting for the review bot"
        else:
            row["bot_note"] = f"Bot: no review after {gate.timeout_minutes} min"
    return bot_warnings(repo, "timing", errors)


def linked_rows(run, login, keys, skip, previous, ignored):
    """Status rows for the open pull requests that tasks link and the feed's searches don't
    return, such as a PR in a repository Review doesn't watch, so a task shows how each of its
    PRs stands. Returns the rows by key and the keys GitHub says are closed or merged. A PR
    whose read fails keeps its last row."""
    wanted = {}
    for key in keys:
        match = LINKED_KEY.fullmatch(key) if isinstance(key, str) else None
        if match is None or key.lower() in skip:
            continue
        numbers = wanted.setdefault(match[1].lower(), [])
        if sum(map(len, wanted.values())) <= LINKED_LIMIT:
            numbers.append(int(match[2]))
    rows, closed = {}, set()
    for repo, numbers in wanted.items():
        pulls = github_pull_batch(run, repo, sorted(set(numbers)), "CollieLinkedPulls", LINKED_FIELDS)
        for number in numbers:
            key = f"{repo}#{number}"
            pull = pulls.get(number)
            if pull is None:
                if key in previous:
                    rows[key] = previous[key]
                continue
            if pull.get("state") != "OPEN":
                closed.add(key)
                continue
            name = ((pull.get("author") or {}).get("login") or "")
            rows[key] = {
                "key": key, "repository": repo, "number": number,
                "title": pull.get("title") or "", "author": name, "draft": pull.get("isDraft") is True,
                "updated": pull.get("updatedAt") or "", "decision": pull.get("reviewDecision") or "",
                "lane": "mine" if name.lower() == login else "team", "reasons": ["Linked to a task"],
                "signals": pull_signals(pull, ignored), **label_fields(nodes(pull, "labels")),
            }
    return rows, closed


def bot_warnings(repo, subject, incomplete):
    if not incomplete:
        return []
    names = ", ".join(f"#{number}" for number in incomplete[:5])
    suffix = f" and {len(incomplete) - 5} more" if len(incomplete) > 5 else ""
    return [f"{repo} · Could not check review bot {subject} for {names}{suffix}."]


def github_branch_pulls(gh, branch, head, origin, upstream):
    owner, name = origin.split("/")
    up_owner, up_name = (upstream or origin).split("/")
    argv = [gh, "api", "graphql", "--hostname", "github.com", "-f", f"query={BRANCH_PULL_QUERY}",
            "-f", f"owner={owner}", "-f", f"name={name}", "-f", f"branch={branch}",
            "-f", f"upOwner={up_owner}", "-f", f"upName={up_name}",
            "-F", f"includeUpstream={'true' if upstream else 'false'}"]
    try:
        raw = json.loads(read_command(argv, 256 * 1024, timeout=8, accept_partial=True))
        data = raw.get("data") or {}
    except (OSError, ValueError, subprocess.SubprocessError, AttributeError) as error:
        raise ValueError("GitHub did not return pull requests for this branch. Try again or paste the PR URL.") from error
    searches = [("origin", origin)]
    if upstream:
        searches.append(("upstream", upstream))
    pulls = {}
    partial = bool(raw.get("errors"))
    read = False
    for alias, expected in searches:
        repo = data.get(alias) or {}
        if (repo.get("nameWithOwner") or "").lower() != expected:
            partial = True
            continue
        connection = repo.get("pullRequests") or {}
        if "nodes" not in connection:
            partial = True
            continue
        read = True
        partial |= bool((connection.get("pageInfo") or {}).get("hasNextPage"))
        for entry in nodes(repo, "pullRequests"):
            number, title = entry.get("number"), entry.get("title")
            head_repo = (entry.get("headRepository") or {}).get("nameWithOwner") or ""
            if (entry.get("state") != "OPEN" or entry.get("headRefName") != branch
                    or head_repo.lower() != head or type(number) is not int
                    or not isinstance(title, str) or not 1 <= number <= 9_999_999_999):
                continue
            key = f"{expected}#{number}"
            pulls[key] = {"key": key, "title": title[:240]}
    if not read:
        raise ValueError("GitHub did not return pull requests for this checkout's repositories.")
    return {"partial": partial or len(pulls) > 12, "pulls": list(pulls.values())[:12]}


def label_fields(values):
    labels = {}
    for item in object_list(values)[:32]:
        name = item.get("name")
        if not isinstance(name, str) or not name.strip():
            continue
        color = item.get("color")
        labels[name] = color.lower() if isinstance(color, str) and LABEL_COLOR.fullmatch(color) else "ededed"
    return {"labels": list(labels), "label_colors": labels}


def author(entry):
    return ((entry.get("author") or {}).get("login") or "").lower()


def human_reviewer(person, ignored):
    login = (person.get("login") or "").casefold()
    return bool(login and person.get("__typename") != "Bot"
                and not login.endswith("[bot]") and login not in ignored)


def pull_signals(entry, ignored):
    heads = nodes(entry, "head")
    checks = (heads[-1].get("commit", {}).get("statusCheckRollup") or {}).get("state") if heads else None
    review_data = entry.get("latestOpinionatedReviews")
    human_approval = None
    if review_data is not None:
        approved = any(
            review.get("state") == "APPROVED" and human_reviewer(review.get("author") or {}, ignored)
            for review in nodes(entry, "latestOpinionatedReviews")
        )
        if approved or not review_data.get("pageInfo", {}).get("hasPreviousPage"):
            human_approval = approved
    return {
        "conflicts": entry.get("mergeable") == "CONFLICTING",
        "checks": {"ERROR": "failing", "FAILURE": "failing",
                   "PENDING": "running", "EXPECTED": "running"}.get(checks),
        "human_approval": human_approval,
    }


def note_events(entry):
    events = [(review, review.get("submittedAt")) for review in nodes(entry, "reviews")]
    events.extend((comment, comment.get("createdAt")) for comment in nodes(entry, "comments"))
    for thread in nodes(entry, "reviewThreads"):
        events.extend((comment, comment.get("createdAt")) for comment in nodes(thread, "comments"))
    return [(author(entry), timestamp) for entry, timestamp in events if timestamp]


def human_feedback(events, login, ignored, after):
    return [timestamp for name, timestamp in events if timestamp > after
            and name and name != login and name not in ignored and not name.endswith("[bot]")]


def has_activity(entry, login, ignored):
    if not isinstance(entry.get("viewerReview"), dict):
        raise ValueError("GitHub did not return your latest review.")
    last = max((review.get("submittedAt") or "" for review in nodes(entry, "viewerReview")
                if author(review) == login), default="")
    return bool(last) and (
        any((item["commit"].get("committedDate") or "") > last for item in nodes(entry, "commits"))
        or bool(human_feedback(note_events(entry), login, ignored, last))
    )


def activity_rows(run, repo, login, constraint):
    search = f"repo:{repo} is:pr is:open {constraint} sort:updated-desc"
    entries = []
    used_cursors = set()
    cursor = ()
    deadline = time.monotonic() + 15
    for page in range(ACTIVITY_PAGE_LIMIT):
        try:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise ValueError("Search budget reached.")
            raw = run("gh", "api", "graphql", "--hostname", "github.com",
                      "-f", f"query={ACTIVITY_QUERY}", "-f", f"search={search}", "-f", f"viewer={login}",
                      "-F", f"pageSize={ACTIVITY_PAGE_SIZE}", *cursor, timeout=remaining)
            if raw.get("errors"):
                raise ValueError("GitHub returned incomplete review activity.")
            search_page = raw["data"]["search"]
            info = search_page["pageInfo"]
            if type(info["hasNextPage"]) is not bool:
                raise ValueError("GitHub omitted the pagination status.")
            entries.extend(object_list(search_page["nodes"]))
            if not info["hasNextPage"]:
                return entries, None
            next_cursor = info.get("endCursor")
            if not isinstance(next_cursor, str) or not next_cursor or next_cursor in used_cursors:
                raise ValueError("GitHub returned an invalid pagination cursor.")
            used_cursors.add(next_cursor)
            cursor = ("-f", f"cursor={next_cursor}")
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
            if page == 0 and not entries:
                raise
            return entries, "GitHub could not complete pagination."
    return entries, f"fetched the newest {len(entries)}."


def my_activity(run, repo, login, ignored):
    activity = {}
    entries, incomplete = activity_rows(run, repo, login, f"author:{login}")
    for entry in entries:
        if author(entry) != login or type(entry.get("number")) is not int:
            continue
        events = note_events(entry)
        own_times = [timestamp for name, timestamp in events if name == login]
        for item in nodes(entry, "commits"):
            commit = item["commit"]
            commit_author = (commit.get("author") or {}).get("user") or {}
            if (commit_author.get("login") or "").lower() == login and commit.get("committedDate"):
                own_times.append(commit["committedDate"])
        activity[entry["number"]] = {
            "feedback_times": human_feedback(events, login, ignored, max(own_times, default="")),
            "signals": pull_signals(entry, ignored),
        }
    return activity, incomplete


def github_rereviews(run, repo, login, ignored, seen):
    rows = []
    entries, incomplete = activity_rows(run, repo, login, f"reviewed-by:{login} draft:false")
    for entry in entries:
        number = entry.get("number")
        name = author(entry)
        if type(number) is not int or not 1 <= number < 10**10 or number in seen:
            continue
        seen.add(number)
        if (entry.get("isDraft") or entry.get("reviewDecision") == "APPROVED" or name == login
                or not has_activity(entry, login, ignored)):
            continue
        rows.append({
            "key": f"{repo}#{number}", "repository": repo, "number": number,
            "title": entry["title"], "author": name, "draft": False, "updated": entry["updatedAt"],
            "decision": entry.get("reviewDecision") or "", "lane": "team",
            "reasons": ["New activity since your review"], "rereview": True,
            "signals": pull_signals(entry, ignored),
            **label_fields(nodes(entry, "labels")),
        })
    return rows, incomplete


def github_overview(run, repo, number):
    raw = run("gh", "pr", "view", str(number), "--repo", repo, "--json", OVERVIEW_FIELDS)
    if not isinstance(raw, dict) or raw.get("number") != number:
        raise ValueError("GitHub returned another pull request.")
    successful, pending, failed = set(), set(), set()
    for check in object_list(raw.get("statusCheckRollup") or []):
        name = check.get("name") or check.get("context") or "Unnamed check"
        state = check.get("status")
        verdict = str(check.get("conclusion") or check.get("state") or state or "").upper()
        if state and state != "COMPLETED" or verdict in ("PENDING", "EXPECTED", "QUEUED", "IN_PROGRESS"):
            pending.add(name)
        elif verdict in ("SUCCESS", "NEUTRAL", "SKIPPED"):
            successful.add(name)
        elif verdict:
            failed.add(name)
    pending -= failed
    successful -= failed | pending
    body = raw.get("body") or ""
    # The whole description, for Review to render as Markdown; excerpt stays for older apps.
    description = re.sub(r"<!--.*?(?:-->|$)", "", body, flags=re.DOTALL).strip()[:DESCRIPTION_LIMIT]
    excerpt = description[:1200]
    return {
        "key": f"{repo}#{number}", "title": raw["title"],
        "author": (raw.get("author") or {}).get("login") or "",
        "base": raw["baseRefName"], "head": raw["headRefName"], "draft": raw["isDraft"],
        "state": raw["state"], "decision": raw.get("reviewDecision") or "",
        "mergeable": raw.get("mergeable") or "",
        "added": raw["additions"], "removed": raw["deletions"], "files": raw["changedFiles"],
        "checks": {"passing": len(successful), "pending": len(pending), "failed": len(failed),
                   "failures": sorted(failed)[:4]},
        "excerpt": excerpt, "description": description, **label_fields(raw.get("labels") or []),
    }


def discussion_link(value, repo, number):
    if not isinstance(value, str) or len(value) > 512:
        return None
    url = urlsplit(value)
    if (url.scheme == "https" and url.netloc == "github.com"
            and url.path.lower() == f"/{repo}/pull/{number}" and url.fragment):
        return value
    return None


def discussion_note(raw, timestamp, repo, number, *, keep_body=False):
    body = raw.get("bodyText") or ""
    preview = " ".join(body.split())
    excerpt = preview if len(preview) <= 280 else preview[:279].rstrip() + "…"
    note = {
        "author": (raw.get("author") or {}).get("login") or "Unknown author",
        "body": excerpt, "at": raw.get(timestamp) or "",
        "url": discussion_link(raw.get("url"), repo, number),
    }
    if keep_body:
        original = raw.get("body")
        note["_copy_source"] = original if isinstance(original, str) else body
    return note


def keep_thread_copy_bodies(threads):
    budget = DISCUSSION_COPY_BUDGET
    replies = [thread["feedback_notes"] for thread in threads]
    # Give each visible thread and its first unread reply room before later replies.
    notes = [*threads, *(reply[0] for reply in replies if reply)]
    notes.extend(note for reply in replies for note in reply[1:])
    for note in notes:
        source = note.pop("_copy_source")
        if source == note["body"]:
            note["copy_complete"] = True
            continue
        encoded = source.encode("utf-8", errors="replace")
        limit = min(COMMENT_COPY_LIMIT, budget)
        copied = encoded[:limit].decode("utf-8", errors="ignore")
        if copied:
            note["copy_body"] = copied
            budget -= len(copied.encode("utf-8"))
        note["copy_complete"] = len(encoded) <= limit


def discussion_visible(raw, ignored):
    person = raw.get("author") or {}
    login = author(raw)
    return person.get("__typename") != "Bot" and login not in ignored and not login.endswith("[bot]")


def distinct_thread_comments(comments):
    distinct = {}
    for comment in comments:
        identifier = comment.get("id") or (author(comment), comment.get("createdAt"), comment.get("url"))
        distinct.setdefault(identifier, comment)
    return list(distinct.values())


def thread_comment_pages(run, thread_ids, deadline):
    cursors = {index: None for index in thread_ids}
    collected = {index: [] for index in thread_ids}
    complete = {}
    for _ in range(THREAD_PAGE_LIMIT):
        remaining = deadline - time.monotonic()
        if not cursors or remaining <= 0:
            break
        params = []
        fields = []
        args = []
        for index, cursor in cursors.items():
            params.extend((f"$thread{index}: ID!", f"$cursor{index}: String"))
            fields.append(f"""t{index}: node(id: $thread{index}) {{
              ... on PullRequestReviewThread {{
                id
                comments(first: {THREAD_PAGE_SIZE}, after: $cursor{index}) {{
                  totalCount pageInfo {{ endCursor hasNextPage }}
                  nodes {{ {THREAD_COMMENT_FIELDS} }}
                }}
              }}
            }}""")
            args.extend(("-f", f"thread{index}={thread_ids[index]}"))
            if cursor is not None:
                args.extend(("-f", f"cursor{index}={cursor}"))
        query = f"query CollieReviewThreadComments({', '.join(params)}) {{ {' '.join(fields)} }}"
        try:
            raw = run("gh", "api", "graphql", "--hostname", "github.com",
                      "-f", f"query={query}", *args, timeout=min(remaining, 4))
            if raw.get("errors") or not isinstance(raw.get("data"), dict):
                break
        except (OSError, ValueError, TypeError, AttributeError, subprocess.SubprocessError):
            break
        for index, previous in list(cursors.items()):
            del cursors[index]
            thread = raw["data"].get(f"t{index}") or {}
            if thread.get("id") != thread_ids[index]:
                continue
            try:
                connection = thread["comments"]
                page = connection["pageInfo"]
                comments = nodes(thread, "comments")
                total = connection["totalCount"]
                if type(total) is not int or type(page["hasNextPage"]) is not bool:
                    continue
            except (KeyError, ValueError, TypeError, AttributeError):
                continue
            collected[index].extend(comments)
            cursor = page.get("endCursor")
            if page["hasNextPage"]:
                if comments and isinstance(cursor, str) and cursor and cursor != previous:
                    cursors[index] = cursor
            else:
                available = distinct_thread_comments(collected[index])
                if len(available) == total:
                    complete[index] = available
    return complete


def discussion_threads(run, pull, deadline):
    threads = [(thread, distinct_thread_comments((*nodes(thread, "comments"), *nodes(thread, "recent"))))
               for thread in nodes(pull, "reviewThreads")]
    missing = {index: thread["id"] for index, (thread, comments) in enumerate(threads)
               if thread.get("comments", {}).get("totalCount", len(comments)) > len(comments)}
    additional = thread_comment_pages(run, missing, deadline)
    return ([(thread, additional.get(index, comments)) for index, (thread, comments) in enumerate(threads)],
            len(additional) != len(missing))


def discussion_baseline(pull, viewer, threads):
    own = []
    for field, when in (
        ("comments", "createdAt"), ("feedbackComments", "createdAt"),
        ("reviews", "submittedAt"), ("feedbackReviews", "submittedAt"),
    ):
        own.extend(event.get(when) or "" for event in nodes(pull, field) if author(event) == viewer)
    for _, comments in threads:
        own.extend(comment.get("createdAt") or "" for comment in comments if author(comment) == viewer)
    if author(pull) == viewer:
        for node in nodes(pull, "commits"):
            commit = node.get("commit") or {}
            person = (commit.get("author") or {}).get("user") or {}
            if (person.get("login") or "").lower() == viewer:
                own.append(commit.get("committedDate") or "")
    return max(own, default="")


def discussion_line_context(thread):
    roots = nodes(thread, "comments")
    if not roots or "diffHunk" not in roots[0]:
        return None
    hunk = roots[0]["diffHunk"]
    number = thread.get("originalLine")
    side = thread.get("diffSide")
    if (not isinstance(hunk, str) or len(hunk) > 65536
            or type(number) is not int or not 1 <= number <= 2**32 - 1
            or side not in ("LEFT", "RIGHT")):
        return {"text": None}
    heading, _, body = hunk.partition("\n")
    match = re.fullmatch(r"@@ -(\d{1,10})(?:,\d+)? \+(\d{1,10})(?:,\d+)? @@.*", heading)
    if match:
        old, new = map(int, match.groups())
        for row in body.split("\n"):
            if row == r"\ No newline at end of file":
                continue
            prefix, content = row[:1], row[1:]
            if prefix not in (" ", "-", "+"):
                break
            if (side == "LEFT" and prefix != "+" and old == number
                    or side == "RIGHT" and prefix != "-" and new == number):
                return {"text": content if content.strip() and len(content) <= 4096 else None}
            old += prefix != "+"
            new += prefix != "-"
    return {"text": None}


def github_discussion(run, repo, number, ignored):
    deadline = time.monotonic() + 14
    owner, name = repo.split("/")
    raw = run("gh", "api", "graphql", "--hostname", "github.com",
              "-f", f"query={DISCUSSION_QUERY}", "-f", f"owner={owner}",
              "-f", f"name={name}", "-F", f"number={number}")
    if raw.get("errors"):
        raise ValueError("GitHub returned incomplete discussion data.")
    data = raw["data"]
    viewer = ((data.get("viewer") or {}).get("login") or "").lower()
    pull = data["repository"]["pullRequest"]
    threads, feedback_incomplete = discussion_threads(run, pull, deadline)
    baseline = discussion_baseline(pull, viewer, threads) if viewer else ""
    tracks_feedback = bool(not feedback_incomplete and viewer and (baseline or author(pull) == viewer))

    def fresh(entry, timestamp):
        return (tracks_feedback and timestamp > baseline and author(entry) != viewer
                and human_reviewer(entry.get("author") or {}, ignored))

    unclosed = []
    for thread, comments in threads:
        if thread.get("isResolved"):
            continue
        visible = sorted((comment for comment in comments if discussion_visible(comment, ignored)),
                         key=lambda comment: comment.get("createdAt") or "")
        if not visible:
            continue
        note = discussion_note(visible[0], "createdAt", repo, number, keep_body=True)
        feedback = sorted(
            (discussion_note(comment, "createdAt", repo, number, keep_body=True) for comment in visible
             if fresh(comment, comment.get("createdAt") or "")),
            key=lambda comment: comment["at"],
        )
        line = thread.get("line")
        unclosed.append(dict(
            note, path=thread["path"], id=thread["id"], outdated=bool(thread["isOutdated"]),
            line=line if type(line) is int and 1 <= line <= 2**32 - 1 else None,
            old=thread.get("diffSide") == "LEFT", context=discussion_line_context(thread),
            replies=max(0, max(len(comments), thread["comments"].get("totalCount", 1)) - 1),
            updated=max((comment.get("createdAt") or "" for comment in visible), default=note["at"]),
            feedback_times=[comment["at"] for comment in feedback],
            feedback_notes=feedback,
        ))
    conversation = []
    for field, timestamp in (("comments", "createdAt"), ("reviews", "submittedAt")):
        for entry in nodes(pull, field):
            if not discussion_visible(entry, ignored):
                continue
            note = discussion_note(entry, timestamp, repo, number)
            state = entry.get("state") or ""
            if field == "reviews":
                if not note["at"] or not (note["body"] or state in ("APPROVED", "DISMISSED", "CHANGES_REQUESTED")):
                    continue
                note["verdict"] = state
            note["fresh"] = bool(fresh(entry, note["at"]))
            conversation.append(note)
    incomplete = bool(pull.get("reviewThreads", {}).get("pageInfo", {}).get("hasPreviousPage"))
    visible_threads = sorted(unclosed, key=lambda row: (bool(row["feedback_times"]), row["updated"]),
                             reverse=True)[:8]
    keep_thread_copy_bodies(visible_threads)
    return {
        "open_threads": len(unclosed),
        "older_threads": incomplete,
        "feedback_incomplete": feedback_incomplete,
        "threads": visible_threads,
        "conversation": sorted(conversation, key=lambda row: row["at"], reverse=True)[:6],
    }



def registry_rows(run):
    rows = []
    for entry in object_list(run("tuicr", "review", "list", "--all")):
        slug = entry.get("slug")
        if not isinstance(slug, str) or not 1 <= len(slug) <= 1024:
            continue
        match = SLUG.fullmatch(slug)
        if match and entry.get("kind") == "pr":
            rows.append({"slug": slug, "key": f"{match[1].lower()}#{int(match[2])}",
                         "active": entry.get("active") is True})
    return rows


def agent_rows(entries):
    rows = {}
    for entry in entries:
        kind = entry.get("kind")
        lifecycle = entry.get("lifecycle")
        if kind not in ("manifest", "legacy") or lifecycle in ("archived", "integrated"):
            continue
        worktree, base, branch = (entry.get(field) for field in ("worktree", "base", "branch"))
        if (not all(isinstance(field, str) and field and "\x00" not in field
                    for field in (worktree, base, branch)) or not Path(worktree).is_absolute()):
            continue
        manifest = entry.get("manifest")
        if kind == "manifest" and (not isinstance(manifest, str) or "\x00" in manifest
                                   or not Path(manifest).is_absolute()):
            continue
        identity = [kind, manifest] if kind == "manifest" else [kind, worktree, base, branch]
        slug = f"local:{sha256(json.dumps(identity).encode()).hexdigest()[:32]}"
        token = entry.get("slug") or branch
        if not isinstance(token, str) or not token.isprintable() or len(token) > 200:
            token = slug
        base_sha, head_sha = entry.get("base_sha"), entry.get("head_sha")
        pinned = kind == "manifest" and all(isinstance(sha, str) and COMMIT.fullmatch(sha)
                                             for sha in (base_sha, head_sha))
        session = local_range_session(entry.get("session_slug")) if pinned else None
        try:
            path = Path(worktree).resolve(strict=True)
            checkout_root = str(path) if path.is_dir() else ""
        except (OSError, RuntimeError, ValueError):
            checkout_root = ""
        rows[slug] = {
            "slug": slug, "key": None, "active": False, "token": token,
            "revision": sha256(json.dumps(entry, sort_keys=True).encode()).hexdigest()[:32],
            "manifest": manifest,
            "title": (entry.get("summary") or branch)[:200],
            "branch": branch, "worktree": worktree, "checkout_root": checkout_root,
            "status": lifecycle or "review_ready", "health": entry.get("health") or "unknown",
            "kind": kind, "base": base, "base_sha": base_sha, "head_sha": head_sha,
            "pinned_range": {"base": base_sha, "head": head_sha} if pinned else None,
            "session_slug": session,
        }
    return list(rows.values())


def same_folder(first, second):
    """Whether two paths name one folder, however each is spelled: a registry can record a
    worktree through a symbolic link, such as macOS's /tmp for /private/tmp."""
    if not isinstance(first, str) or not isinstance(second, str):
        return False
    if first == second:
        return True
    try:
        return Path(first).resolve() == Path(second).resolve()
    except (OSError, RuntimeError, ValueError):
        return False


def local_range_session(raw):
    if not isinstance(raw, str) or len(raw) > 500 or not raw.isprintable():
        return None
    prefix, sep, endpoints = raw.rpartition("/commits/")
    if (not sep or "@" not in prefix or prefix.startswith("-")
            or any(part in ("", ".", "..") for part in prefix.split("/"))
            or not re.fullmatch(r"[0-9a-f]{7,64}\.\.[0-9a-f]{7,64}", endpoints)):
        return None
    return raw


def matches_pinned_session(command, worktree, session, base, head):
    from hq_git import checkout, read_git

    paths = checkout(command, worktree)
    if paths is None or paths[0].resolve() != Path(worktree).resolve():
        return False
    root = paths[0]
    endpoints = session.rsplit("/", 1)[-1].split("..")

    def resolve(ref):
        return read_git(command, root, ["rev-parse", "--verify", "--end-of-options", ref],
                        1024, 2).strip()
    # tuicr releases print the selected endpoints in differing orders. The
    # earliest commit is inclusive, so its parent must be the native diff base.
    start, finish = (resolve(f"{endpoint}^{{commit}}") for endpoint in endpoints)
    if start == head:
        start, finish = finish, start
    if finish != head:
        return False
    common = read_git(command, root, ["merge-base", "--all", base, head], 4096, 2).strip()
    if resolve(f"{start}^1") != common:
        return False
    ancestor = read_git(command, root, ["merge-base", start, head], 1024, 2).strip()
    return ancestor == start


def tuicr_comments(raw):
    if isinstance(raw, dict):
        raw = raw.get("comments")
    if not isinstance(raw, list):
        raise ValueError("Tuicr did not return a comment list.")
    notes = {}
    for entry in raw[:80]:
        if not isinstance(entry, dict):
            continue
        identifier, body = entry.get("id"), entry.get("content")
        if (not isinstance(identifier, str) or not identifier or len(identifier) > 96
                or not identifier.isprintable() or not isinstance(body, str) or not body.strip()):
            continue
        path, start, end, side = (entry.get(field) for field in ("path", "start_line", "end_line", "side"))
        if (not isinstance(path, str) or not path or len(path) > 1024
                or not path.isprintable() or any(part in ("", ".", "..") for part in path.split("/"))):
            path = None
        if (path is None or side not in ("old", "new") or type(start) is not int
                or not 0 < start <= 0xffffffff):
            start = end = None
        elif type(end) is not int or not start <= end <= 0xffffffff:
            end = start
        kind = entry.get("comment_type")
        if kind not in ("issue", "suggestion", "note", "praise"):
            kind = "note"
        body = "".join(char for char in body if char in "\n\t" or char.isprintable())
        if not body.strip():
            continue
        author = entry.get("author")
        if not isinstance(author, str):
            author = ""
        author = "".join(char for char in author if char.isprintable()).strip()[:80]
        excerpt = body.encode("utf-8")[:4096].decode("utf-8", errors="ignore")
        notes.setdefault(identifier, {
            "id": identifier, "path": path, "start": start, "end": end, "old": side == "old",
            "kind": kind, "author": author,
            "body": excerpt, "truncated": len(excerpt) < len(body),
        })
    return {"comments": list(notes.values()), "limited": len(raw) > 80}


def local_launch(entry, git):
    if entry["health"] != "current":
        raise ValueError(f"Review worktree is not current ({entry['health']}).")
    try:
        cwd = Path(entry["worktree"]).resolve(strict=True)
    except OSError as error:
        raise ValueError("The review worktree is missing.") from error
    if not cwd.is_dir():
        raise ValueError("The review worktree is missing.")
    if entry["kind"] == "manifest":
        base, head = entry["base_sha"], entry["head_sha"]
    else:
        def commit(ref):
            if ref.startswith("-") or len(ref) > 500:
                raise ValueError("Invalid branch name in the review registry.")
            return read_command([git, "rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}"],
                                1024 * 1024, timeout=3, cwd=cwd).strip()

        base, head = commit(entry["base"]), commit(entry["branch"])
    if not all(isinstance(sha, str) and COMMIT.fullmatch(sha) for sha in (base, head)):
        raise ValueError("The review registry omitted its base or head commit.")
    return str(cwd), f"{base}...{head}"


FeedCache = namedtuple("FeedCache", "attempted updated by_repo errors search_limits linked")


def load_feed_cache(path, settings):
    with path.open("rb") as source:
        persisted = source.read(CACHE_LIMIT + 1)
    if len(persisted) > CACHE_LIMIT:
        return None
    data = json.loads(persisted)
    if not isinstance(data, dict) or data.get("version") != 1 or data.get("key") != settings.feed_key():
        return None
    attempted = data["attempted"]
    updated = data["updated"]
    by_repo = data["repositories"]
    errors = data["errors"]
    search_limits = data.get("search_limits", {})
    if (type(attempted) is not int or (updated is not None and type(updated) is not int)
            or not isinstance(by_repo, dict) or not isinstance(errors, list)
            or any(not isinstance(error, str) for error in errors)
            or not isinstance(search_limits, dict)
            or any(not isinstance(limits, list) or any(not isinstance(limit, str) for limit in limits)
                   for limits in search_limits.values())):
        return None
    groups = {}
    for repo in settings.repositories:
        rows = object_list(by_repo.get(repo, []))
        if not all(isinstance(row.get("updated"), str) for row in rows):
            return None
        groups[repo] = rows
    linked = {row["key"]: row for row in object_list(data.get("linked", []))
              if isinstance(row.get("key"), str) and isinstance(row.get("updated"), str)}
    return FeedCache(attempted, updated, groups, errors,
                     {repo: search_limits[repo] for repo in groups if repo in search_limits}, linked)


def save_feed_cache(path, key, attempted, updated, by_repo, errors, search_limits, linked=None):
    data = json.dumps({
        "version": 1, "key": key, "attempted": attempted, "updated": updated,
        "repositories": by_repo, "errors": errors, "search_limits": search_limits,
        "linked": list((linked or {}).values()),
    }, ensure_ascii=False).encode()
    if len(data) > CACHE_LIMIT:
        return
    with NamedTemporaryFile(prefix=".review-feed-", dir=path.parent, delete=False) as temporary:
        stage = Path(temporary.name)
        try:
            temporary.write(data)
            temporary.close()
            stage.replace(path)
        finally:
            stage.unlink(missing_ok=True)


class Review:
    def __init__(self, executable, root, observe_poll, linked=lambda: ()):
        self.executable = executable
        self.observe_poll = observe_poll
        # The PR keys live tasks link or wait on.
        self.linked = linked
        self.linked_rows = {}
        self.linked_closed = set()
        self.lock = threading.Lock()
        self.terminal_lock = threading.Lock()
        self.registry_lock = threading.Lock()
        self.diff_slots = threading.BoundedSemaphore(2)
        self.overview_slots = threading.BoundedSemaphore(3)
        self.comment_slots = threading.BoundedSemaphore(2)
        self.overviews = OrderedDict()
        self.cache_path = root / "review-feed.json"
        self.next_github = 0
        self.next_registry = 0
        self.github_running = False
        self.registry_running = False
        self.repositories = ()
        self.by_repo = {}
        self.bot_approvals = {}
        self.registry = []
        self.agent_reviews = []
        self.github_errors = []
        self.search_limits = {}
        self.saved_review_errors = []
        self.agent_review_errors = []
        self.updated = None
        self.paused_until = None
        self.cache_key = None
        self.restore()

    def restore(self):
        try:
            settings = config()
            saved = load_feed_cache(self.cache_path, settings)
        except (OSError, ValueError, TypeError, KeyError):
            return  # A fresh read replaces a missing or invalid cache.
        if saved is None:
            return
        attempted, self.updated, self.by_repo, self.github_errors, self.search_limits, self.linked_rows = saved
        self.repositories = settings.repositories
        self.cache_key = settings.feed_key()
        if self.repositories and settings.hours is not None:
            self.paused_until = settings.hours.resumes(datetime.now())
        age = time.time() - attempted
        if 0 <= age < POLL_SECONDS:
            self.next_github = time.monotonic() + POLL_SECONDS - age
            if self.paused_until is not None:
                self.next_github = min(self.next_github,
                                       time.monotonic() + max(1, self.paused_until - time.time()))

    def tick(self):
        with self.lock:
            self.schedule(False)

    def schedule(self, refresh):
        now = time.monotonic()
        if not self.github_running and (refresh or now >= self.next_github):
            self.github_running = True
            threading.Thread(target=self.poll_github, args=(refresh,), name="review-feed",
                             daemon=True).start()
        if not self.registry_running and (refresh or now >= self.next_registry):
            self.registry_running = True
            threading.Thread(target=self.poll_registry, name="review-registry", daemon=True).start()

    def feed(self, refresh=False):
        with self.lock:
            self.schedule(refresh)
            rows = [row for repo in self.repositories for row in self.by_repo.get(repo, [])]
            # GitHub lanes each have a bounded working set across all configured repositories.
            pulls = sorted(rows, key=lambda row: row["updated"], reverse=True)
            listed = {row["key"] for row in rows}
            return {
                "repositories": self.repositories, "pulls": pulls[:3000],
                # Only for how a task's PRs stand: the queue lists `pulls` alone.
                "linked_pulls": [row for key, row in sorted(self.linked_rows.items()) if key not in listed],
                "omitted_pulls": max(0, len(pulls) - 3000),
                "search_limits": [limit for repo in self.repositories for limit in self.search_limits.get(repo, ())],
                "registry": self.registry,
                "agent_reviews": [
                    {field: row[field] for field in ("slug", "title", "branch", "worktree", "checkout_root", "status", "health",
                                                     "kind", "revision", "token", "pinned_range", "session_slug")}
                    for row in self.agent_reviews
                ],
                "errors": self.github_errors + self.saved_review_errors + self.agent_review_errors,
                "sources": {
                    "github": {"errors": self.github_errors, "refreshing": self.github_running},
                    "saved": {"errors": self.saved_review_errors, "refreshing": self.registry_running},
                    "agents": {"errors": self.agent_review_errors, "refreshing": self.registry_running},
                },
                "updated": self.updated, "paused_until": self.paused_until,
                "resumes_at": datetime.fromtimestamp(self.paused_until).strftime("%a %H:%M")
                if self.paused_until is not None else None,
                "refreshing": self.github_running or self.registry_running,
            }

    def known_pull(self, repo, number):
        with self.lock:
            return repo in self.repositories and any(
                row["number"] == number for row in self.by_repo.get(repo, ())
            )

    def epic_evidence(self):
        with self.lock:
            pulls = {
                row["key"]: {
                    "key": row["key"], "number": row["number"], "title": row["title"],
                    "state": "OPEN", "decision": row["decision"], "draft": row["draft"],
                }
                for rows in self.by_repo.values() for row in rows
            }
            reviews = {
                row["slug"]: {"slug": row["slug"], "status": row["status"], "health": row["health"],
                              "pinned_range": row["pinned_range"]}
                for row in self.agent_reviews
            }
            aliases = {}
            for row in self.agent_reviews:
                token = row["token"]
                if not LOCAL_SLUG.fullmatch(token):
                    aliases[token] = None if token in aliases else reviews[row["slug"]]
            reviews.update({token: entry for token, entry in aliases.items() if entry is not None})
        return pulls, reviews

    def run_json(self, name, *args, accept_partial=False, timeout=15):
        return json.loads(read_command([self.executable(name), *args], FEED_LIMIT,
                                       accept_partial=accept_partial, timeout=timeout))

    def read_linked(self, login, by_repo, previous, closed, ignored):
        """The linked PRs' rows after this poll, and the keys known to be closed."""
        try:
            keys = {key.lower() for key in self.linked() if isinstance(key, str)}
        except (OSError, ValueError, TypeError):
            return previous, closed
        listed = {row["key"] for rows in by_repo.values() for row in rows}
        closed &= keys
        try:
            rows, ended = linked_rows(self.run_json, login, sorted(keys), listed | closed,
                                      previous, ignored)
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
            return {key: row for key, row in previous.items() if key in keys}, closed
        return rows, closed | ended

    def poll_github(self, forced):
        errors = []
        resumes = None
        key = None
        attempted = None
        login = None
        observed = {}
        with self.lock:
            repos, by_repo = self.repositories, self.by_repo.copy()
            linked, closed = self.linked_rows.copy(), set(self.linked_closed)
            approvals = self.bot_approvals.copy()
            search_limits = self.search_limits.copy()
            updated, last_errors = self.updated, self.github_errors
        try:
            options = config()
            repos = options.repositories
            key = options.feed_key()
            if key != self.cache_key:
                updated, last_errors = None, []
                by_repo, approvals, search_limits = {}, {}, {}
            approvals = {repo: approvals[repo] for repo in repos if repo in approvals}
            by_repo = {repo: by_repo[repo] for repo in repos if repo in by_repo}
            search_limits = {repo: search_limits[repo] for repo in repos if repo in search_limits}
            if repos and options.hours is not None:
                resumes = options.hours.resumes(datetime.now())
            if repos and (forced or resumes is None):
                attempted = int(time.time())
                try:
                    login = self.run_json("gh", "api", "--hostname", "github.com", "user")["login"].lower()
                except (ValueError, OSError, KeyError, TypeError, AttributeError,
                        subprocess.SubprocessError) as error:
                    raise ValueError("Could not read the configured GitHub account. Check gh auth on the Rex host.") from error
                if not LOGIN.fullmatch(login):
                    raise ValueError("GitHub returned an invalid login.")
                with ThreadPoolExecutor(max_workers=min(4, len(repos))) as pool:
                    reads = {repo: pool.submit(github_rows, self.run_json, repo, login, options,
                                               by_repo.get(repo, []), approvals.get(repo, {}))
                             for repo in repos}
                    for repo, result in reads.items():
                        try:
                            by_repo[repo], warnings, approvals[repo], search_limits[repo] = result.result()
                            observed[repo] = by_repo[repo]
                            errors.extend(warnings)
                        except (OSError, ValueError, KeyError, TypeError, AttributeError,
                                subprocess.SubprocessError) as error:
                            errors.append(f"{repo} · {error}")
                linked, closed = self.read_linked(login, by_repo, linked, closed, options.ignored)
        except (OSError, ValueError) as error:
            errors.append(f"GitHub · {error}")
        finally:
            if attempted is not None and not errors:
                updated = int(time.time())
            if attempted is None and resumes is not None and not errors:
                errors = last_errors
            if attempted is not None:
                self.observe_poll(key, login, observed, errors)
                try:
                    save_feed_cache(self.cache_path, key, attempted, updated, by_repo, errors, search_limits,
                                    linked)
                except (OSError, ValueError) as error:
                    errors = [*errors, f"Review cache · {error.strerror if isinstance(error, OSError) else error}"]
            with self.lock:
                self.repositories, self.by_repo, self.bot_approvals = repos, by_repo, approvals
                self.linked_rows, self.linked_closed = linked, closed
                self.github_errors = errors
                self.search_limits = search_limits
                self.updated = updated
                if key is not None:
                    self.cache_key = key
                self.paused_until = resumes
                interval = POLL_SECONDS if resumes is None else max(1, min(POLL_SECONDS, resumes - time.time()))
                self.next_github = time.monotonic() + interval
                self.github_running = False

    def poll_registry(self):
        with self.registry_lock:
            saved_errors, agent_errors = [], []
            with self.lock:
                registry, agents = self.registry, self.agent_reviews
            try:
                try:
                    registry = registry_rows(self.run_json)
                except (OSError, ValueError, subprocess.SubprocessError) as error:
                    saved_errors.append(f"tuicr · {error}")
                try:
                    registry_cli = self.executable("tuicr-reviews")
                except ValueError:
                    registry_cli = None
                if registry_cli:
                    try:
                        agents = agent_rows(self.read_agent_registry())
                    except (OSError, ValueError, TypeError, subprocess.SubprocessError) as error:
                        agent_errors.append(f"Local reviews · {error}")
            finally:
                with self.lock:
                    self.registry, self.agent_reviews = registry, agents
                    self.saved_review_errors, self.agent_review_errors = saved_errors, agent_errors
                    self.next_registry = time.monotonic() + REGISTRY_SECONDS
                    self.registry_running = False

    def read_agent_registry(self, timeout=15):
        data = read_command([self.executable("tuicr-reviews"), "list", "--json"], FEED_LIMIT, timeout=timeout)
        return object_list(json.loads(data))

    def change_agent_review(self, slug, revision, operation, *, pass_fds=()):
        if not isinstance(slug, str) or not LOCAL_SLUG.fullmatch(slug):
            raise ValueError("Select a local agent review.")
        if operation not in ("approve", "unapprove", "remove"):
            raise ValueError("Choose a local review action.")
        if not self.registry_lock.acquire(timeout=0.5):
            raise ValueError("The local review registry is busy. Try again shortly.")
        try:
            entries = self.read_agent_registry(timeout=4)
            row = next((entry for entry in agent_rows(entries) if entry["slug"] == slug), None)
            if row is None or row["revision"] != revision:
                with self.lock:
                    self.next_registry = 0
                raise ValueError("The local review changed. Refresh the queue and try again.")

            key = tuple(row[field] for field in ("worktree", "base", "branch"))
            argv = ["--worktree", key[0], "--base", key[1], "--branch", key[2]]
            if operation == "remove":
                if row["kind"] == "manifest":
                    argv = ["--manifest", row["manifest"]]
                elif any(entry.get("kind") == "manifest"
                         and (same_folder(entry.get("worktree"), key[0]),
                              entry.get("base"), entry.get("branch")) == (True, *key[1:])
                         for entry in entries):
                    raise ValueError("A pipeline review shares this worktree and branch range. Remove its projection first.")
                command = "rm"
            else:
                if row["kind"] != "legacy":
                    raise ValueError("Pipeline reviews are approved through agent-flow.")
                approved = operation == "approve"
                if (row["status"] == "approved") == approved:
                    raise ValueError("This review already has that approval state.")
                if approved and row["health"] != "current":
                    raise ValueError(f"Review worktree is not current ({row['health']}).")
                command = "toggle-approved"

            # Publish a fresh registry under the same lock as the periodic reader.
            # A client retry must observe the current projection before any mutation.
            with self.lock:
                self.next_registry = 0
            read_command([self.executable("tuicr-reviews"), command, *argv], 16 * 1024, timeout=4, pass_fds=pass_fds)
            agents = agent_rows(self.read_agent_registry(timeout=4))
            with self.lock:
                self.agent_reviews = agents
                self.next_registry = time.monotonic() + REGISTRY_SECONDS
            result = next((entry for entry in agents if entry["slug"] == slug), None)
            if operation == "remove":
                if result is not None:
                    raise ValueError("The registry still contains this review.")
            elif result is None or (result["status"] == "approved") != approved:
                raise ValueError("The registry has a different approval state. Refresh and check the review.")
        finally:
            self.registry_lock.release()

    def diff(self, key, checkout):
        from hq_diff_context import pull_patch

        repo, number = coordinate(key)
        if not self.diff_slots.acquire(blocking=False):
            raise ValueError("Two diffs are already loading. Try again shortly.")
        try:
            gh = self.executable("gh")
            try:
                git = self.executable("git")
                return pull_patch(gh, git, checkout(git, repo), repo, number)
            except (OSError, ValueError, TypeError, KeyError, AttributeError, subprocess.SubprocessError):
                # A clone is optional. A failed fetch, shallow history or no
                # local checkout should still leave a readable GitHub patch.
                pass
            patch = read_command([gh, "pr", "diff", str(number), "--repo", repo,
                                  "--color", "never"], DIFF_LIMIT, timeout=25)
            encoded = patch.encode("utf-8")
            if len(encoded) > DIFF_LIMIT:
                raise ValueError("Decoded diff exceeds 8 MiB.")
            return encoded, None
        except (OSError, subprocess.SubprocessError) as error:
            raise ValueError("Could not read the pull request diff.") from error
        finally:
            self.diff_slots.release()

    def pinned_entry(self, slug, base, head):
        if not isinstance(slug, str) or not LOCAL_SLUG.fullmatch(slug):
            raise ValueError("Select a pinned agent review.")
        try:
            entries = agent_rows(self.read_agent_registry(timeout=4))
        except (OSError, ValueError, TypeError, subprocess.SubprocessError) as error:
            raise ValueError("The local review registry could not be read.") from error
        review = next((entry for entry in entries if entry["slug"] == slug), None)
        if not review or review["pinned_range"] != {"base": base, "head": head}:
            raise ValueError("The pinned review changed. Refresh the queue and try again.")
        return review

    def pinned_diff(self, slug, base, head):
        from hq_diff_context import Source
        from hq_git import branch_point, git_command, read_pinned_patch

        if not self.diff_slots.acquire(blocking=False):
            raise ValueError("Two diffs are already loading. Try again shortly.")
        try:
            review = self.pinned_entry(slug, base, head)
            git = self.executable("git")
            patch = read_pinned_patch(review["worktree"], git, base, head)
            common = branch_point(git_command(git, fixed_objects=True), review["worktree"], base, head)
            return patch, Source.committed(review["worktree"], git, common, head)
        finally:
            self.diff_slots.release()

    def pinned_comments(self, slug, base, head):
        from hq_git import git_command

        if not self.comment_slots.acquire(blocking=False):
            raise ValueError("Tuicr comments are busy. Try again shortly.")
        try:
            review = self.pinned_entry(slug, base, head)
            session = review["session_slug"]
            if session is None:
                return {"session": None, "comments": [], "limited": False}
            worktree = review["worktree"]
            command = [*git_command(self.executable("git")), "--no-replace-objects"]
            if not matches_pinned_session(command, worktree, session, base, head):
                raise ValueError("These saved tuicr comments belong to another commit range.")
            if Path("/", session).exists():
                raise ValueError("The registered tuicr session is not a local range identifier.")
            raw = read_command([self.executable("tuicr"), "review", "comments", "--repo",
                                worktree, "--session", session], 1024 * 1024, timeout=3, cwd="/")
            return {"session": session, **tuicr_comments(json.loads(raw))}
        except (OSError, subprocess.SubprocessError) as error:
            raise ValueError("Could not read the saved tuicr comments.") from error
        finally:
            self.comment_slots.release()

    def overview(self, key, *, refresh=False):
        repo, number = coordinate(key)
        key = f"{repo}#{number}"
        started = time.monotonic()
        with self.lock:
            cached = self.overviews.get(key)
            if not refresh and cached and started - cached[0] < 120:
                self.overviews.move_to_end(key)
                return cached[1]
        if not self.overview_slots.acquire(blocking=False):
            raise ValueError("GitHub details are busy. Try again shortly.")
        try:
            with ThreadPoolExecutor(max_workers=2) as pool:
                facts = pool.submit(github_overview, self.run_json, repo, number)
                try:
                    ignored = config().ignored
                except (OSError, ValueError, KeyError, TypeError):
                    ignored = Config().ignored
                discussion = pool.submit(github_discussion, self.run_json, repo, number, ignored)
                result = facts.result()
                try:
                    result["discussion"] = discussion.result()
                except (OSError, ValueError, KeyError, TypeError, AttributeError,
                        subprocess.SubprocessError):
                    result["discussion_error"] = "Could not read the GitHub review discussion."
        except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
            raise ValueError(f"Could not read GitHub details for {key}.") from error
        finally:
            self.overview_slots.release()
        with self.lock:
            cached = self.overviews.get(key)
            if cached and cached[0] > started:
                return cached[1]
            self.overviews[key] = (started, result)
            self.overviews.move_to_end(key)
            if len(self.overviews) > 128:
                self.overviews.popitem(last=False)
        return result

    def saved_review(self, slug):
        if not isinstance(slug, str) or not (SLUG.fullmatch(slug) or LOCAL_SLUG.fullmatch(slug)):
            raise ValueError("Select a registered tuicr review.")
        try:
            entries = (agent_rows(self.read_agent_registry()) if LOCAL_SLUG.fullmatch(slug)
                       else registry_rows(self.run_json))
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            raise ValueError("Could not read the tuicr registry.") from error
        for entry in entries:
            if entry["slug"] == slug:
                return entry
        raise ValueError("This tuicr review is no longer in the registry. Refresh the feed.")
