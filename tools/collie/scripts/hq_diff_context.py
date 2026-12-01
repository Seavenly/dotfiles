"""Read unchanged text from the immutable commits behind an open Review patch."""
from collections import OrderedDict
from dataclasses import dataclass
from hashlib import blake2s
import json
import os
import re
import secrets
import subprocess
import threading

import hq_git
from hq_review import read_command


HEADER = "X-Collie-Diff-Context"
OLD_HEADER = "X-Collie-Diff-Old-Context"
REVISION_HEADER = "X-Collie-Diff-Context-Revision"
MAX_SOURCES = 128
MAX_LINES = 8192
MAX_REPLY = 2 * 1024 * 1024
MAX_BLOB = 8 * 1024 * 1024


@dataclass(frozen=True)
class Source:
    ticket_header = HEADER
    root: str
    git: str
    base: str
    head: str

    def revision(self):
        return blake2s(f"{self.base}:{self.head}".encode("ascii"), digest_size=16).hexdigest()

    @classmethod
    def committed(cls, directory, git, base, head):
        hq_git.require_pinned_commits(base, head)
        command = hq_git.git_command(git, fixed_objects=True)
        root = hq_git.required_checkout(command, directory, directory)
        return cls(str(root.resolve()), git, base, head)

    def read(self, path, side, start, end, take):
        hq_git.relative_file(path)
        if side not in ("old", "new"):
            raise ValueError("Choose a side for unchanged lines.")
        start, end = context_range(start, end, take)
        command = hq_git.git_command(self.git, fixed_objects=True)
        revisions = [self.base, self.head]
        changed = hq_git.read_git(
            command, self.root,
            ["--literal-pathspecs", "diff", "--name-only", "-z", "--no-renames",
             "--no-ext-diff", "--no-textconv", *revisions, "--", path],
            hq_git.STATUS_BYTES, 3,
        )
        if path not in changed.split("\x00"):
            raise ValueError("This file is outside the open patch.")
        revision = self.base if side == "old" else self.head
        text = hq_git.read_git(
            command, self.root, ["cat-file", "blob", f"{revision}:{path}"], MAX_BLOB, 3,
        )
        return context_lines(text, start, end, take)


@dataclass(frozen=True)
class OldBlobs:
    ticket_header = OLD_HEADER
    root: str
    git: str
    blobs: dict

    def revision(self):
        stamp = json.dumps(sorted(self.blobs.items()), ensure_ascii=True, separators=(",", ":"))
        return blake2s(stamp.encode("ascii"), digest_size=16).hexdigest()

    def read(self, path, side, start, end, take):
        hq_git.relative_file(path)
        if side != "old":
            raise ValueError("Use the old side to read unchanged lines in this working-copy patch.")
        start, end = context_range(start, end, take)
        revision = self.blobs.get(path)
        if revision is None:
            raise ValueError("This file has no recorded unchanged source in the open patch.")
        text = hq_git.read_git(hq_git.git_command(self.git, fixed_objects=True), self.root,
                               ["cat-file", "blob", revision], MAX_BLOB, 3)
        return context_lines(text, start, end, take)


def context_range(start, end, take):
    if take not in ("first", "last", "all"):
        raise ValueError("Choose a direction for unchanged lines.")
    start, end = line_number(start), line_number(end) if end is not None else None
    if end is not None and end < start:
        raise ValueError("Choose an ordered range of unchanged lines.")
    return start, end


def context_lines(text, start, end, take):
    if "\x00" in text:
        raise ValueError("Unchanged lines are unavailable for binary files.")
    lines = text.removesuffix("\n").split("\n") if text else []
    last = min(end or len(lines), len(lines))
    count = 20 if take != "all" else MAX_LINES
    first = min(start, last + 1) if take != "last" else max(min(start, last + 1), last - count + 1)
    if take != "last":
        last = min(last, first + count - 1)
    selected = lines[first - 1:last]
    # JSON may enlarge byte-heavy lines. Cap the encoded response and keep the
    # endpoint contiguous for both directions.
    budget = MAX_REPLY - 256
    ordered = reversed(selected) if take == "last" else iter(selected)
    accepted = []
    for line in ordered:
        budget -= len(json.dumps(line)) + 2
        if budget < 0:
            break
        accepted.append(line)
    if selected and not accepted:
        raise ValueError("An unchanged line is too large to display.")
    if take == "last":
        first = last + 1 - len(accepted)
        accepted.reverse()
    return {"start": first, "total": len(lines), "lines": accepted}


def line_number(value):
    if not isinstance(value, str) or not re.fullmatch(r"[1-9][0-9]{0,6}", value):
        raise ValueError("Choose a valid line number in this patch.")
    return int(value)


class Sources:
    def __init__(self):
        self.lock = threading.Lock()
        self.sources = OrderedDict()
        self.readers = threading.BoundedSemaphore(2)

    def register(self, source):
        ticket = secrets.token_hex(16)
        with self.lock:
            self.sources[ticket] = source
            if len(self.sources) > MAX_SOURCES:
                self.sources.popitem(last=False)
        return ticket

    def headers(self, source):
        if source is None:
            return []
        return [(source.ticket_header, self.register(source)), (REVISION_HEADER, source.revision())]

    def read(self, ticket, *args):
        with self.lock:
            source = self.sources.get(ticket)
            if source is None:
                raise ValueError("This patch's context expired. Refresh the patch and try again.")
            self.sources.move_to_end(ticket)
        if not self.readers.acquire(blocking=False):
            raise ValueError("Unchanged lines are already loading. Try again shortly.")
        try:
            return source.read(*args)
        finally:
            self.readers.release()


def pull_patch(gh, git, root, repo, number):
    """Diff the same immutable range for both the patch and subsequent gap reads."""
    command = hq_git.git_command(git, fixed_objects=True)
    remotes = hq_git.github_remotes(command, root)
    remote = next((name for name in ("origin", "upstream") if remotes.get(name) == repo), None)
    if remote is None or not os.path.exists(os.path.join(root, ".git")):
        raise ValueError("The pull request checkout changed.")
    pull = json.loads(read_command(
        [gh, "api", "--hostname", "github.com", "--method", "GET", f"repos/{repo}/pulls/{number}"],
        256 * 1024, timeout=4,
    ))
    base, head = pull["base"], pull["head"]
    if pull["number"] != number or base["repo"]["full_name"].casefold() != repo:
        raise ValueError("GitHub returned a different pull request.")
    revisions = {"base": base["sha"], "head": head["sha"]}
    hq_git.require_pinned_commits(*revisions.values())
    missing = []
    for name, sha in revisions.items():
        try:
            hq_git.read_git(command, root, ["cat-file", "-e", f"{sha}^{{commit}}"], 1024, 2)
        except ValueError:
            missing.append(f"+{sha}:refs/collie/review/{repo}/{number}/{name}")
    if missing:
        hq_git.read_git(
            command, root,
            ["fetch", "--no-prune", "--no-prune-tags", "--no-tags", "--no-write-fetch-head",
             "--no-auto-maintenance", "--no-recurse-submodules", "--refmap=", "--", remote, *missing],
            16 * 1024, 12,
        )
    base, head = revisions.values()
    source = Source.committed(root, git, hq_git.branch_point(command, root, base, head), head)
    patch = hq_git.diff_patch(command, source.root, [], ["--unified=3"],
                              [source.base, source.head], []).encode("utf-8")
    if len(patch) > hq_git.PATCH_BYTES:
        raise ValueError("Decoded diff exceeds 8 MiB.")
    return patch, source
