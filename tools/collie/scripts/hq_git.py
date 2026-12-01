"""Read the Git checkout of an active Rex terminal without refreshing its index."""
from dataclasses import dataclass
import json
import re
import os
import stat
import subprocess
import time
from functools import lru_cache
from itertools import islice
from pathlib import Path

from hq_review import coordinate, github_remote, pull_timestamp, read_command

STATUS_BYTES = 2 * 1024 * 1024
PATCH_BYTES = 8 * 1024 * 1024
FILE_LIMIT = 120
PATCH_BLOB_LIMIT = 4096
BRANCH_LIMIT = 4000
WORKTREE_LIMIT = 120
BRANCH_PREFIXES = ("refs/heads/", "refs/remotes/")
PATCH_FORMAT = ("--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/",
                "--submodule=short")
CONFLICT_SIDES = ("base", "ours", "theirs")
REVISION = re.compile(r"[0-9a-f]{40}|[0-9a-f]{64}")
SCOPE_ENV = ("GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_PREFIX",
             "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_CONFIG_PARAMETERS",
             "GIT_CONFIG_COUNT")


def parse_status(output, find=None):
    headers = {}
    rows = []
    parts = iter(output.split("\x00"))
    for part in parts:
        kind, space, rest = part.partition(" ")
        if not space:
            continue
        if kind == "#":
            key, _, value = rest.partition(" ")
            headers[key] = value
            continue
        if kind == "?":
            rows.append({"path": rest, "index": ".", "worktree": "?", "kind": "untracked"})
            continue
        separators = {"1": 7, "2": 8, "u": 9}.get(kind)
        if separators is None:
            continue
        original = next(parts, None) if kind == "2" else None
        columns = rest.split(" ", separators)
        if len(columns) != separators + 1 or len(columns[0]) != 2 or not columns[-1]:
            continue
        staged, changed = columns[0]
        row = {"path": columns[-1], "index": staged, "worktree": changed,
               "kind": "conflict" if kind == "u" else "tracked"}
        if kind == "u":
            row["missing_stages"] = [side for side, mode in zip(CONFLICT_SIDES, columns[2:5])
                                     if mode == "000000"]
        if original:
            row["original"] = original
        rows.append(row)
    counters = {"staged": 0, "unstaged": 0, "untracked": 0, "conflicts": 0}
    for row in rows:
        if row["kind"] == "conflict":
            counters["conflicts"] += 1
        elif row["kind"] == "untracked":
            counters["untracked"] += 1
        else:
            counters["staged"] += row["index"] != "."
            counters["unstaged"] += row["worktree"] != "."
    rows.sort(key=lambda row: (
        row["kind"] != "conflict", row["kind"] == "untracked",
        row["index"] == ".", row["path"].casefold(), row["path"],
    ))
    relative = re.fullmatch(r"\+([0-9]+) -([0-9]+)", headers.get("branch.ab", ""))
    branch = headers.get("branch.head")
    revision = headers.get("branch.oid", "")
    result = {
        "branch": None if branch == "(detached)" else branch,
        "detached": branch == "(detached)",
        "revision": revision if REVISION.fullmatch(revision) else None,
        "upstream": headers.get("branch.upstream"),
        "ahead": int(relative[1]) if relative else None,
        "behind": int(relative[2]) if relative else None,
        **counters, "total": len(rows),
    }
    if find:
        words = find.casefold().split()
        def matches(row):
            paths = (row["path"].casefold(), row.get("original", "").casefold())
            return all(any(word in path for path in paths) for word in words)
        rows = [row for row in rows if matches(row)]
        result["file_matches"] = len(rows)
    result["files"] = rows[:FILE_LIMIT]
    return result


def git_command(git, *, fixed_objects=False):
    command = [git, "--no-pager", "--no-optional-locks", "-c", "core.fsmonitor=false",
               "-c", "core.untrackedCache=false"]
    if fixed_objects:
        command.append("--no-replace-objects")
    return command


def read_git(command, root, args, limit, timeout, accept_partial=False, accepted_status=(0,), pass_fds=()):
    return read_command(command + args, limit, timeout=timeout, cwd=root, accept_partial=accept_partial,
                        unset_env=SCOPE_ENV,
                        extra_env={"LC_ALL":"C", "GIT_NO_LAZY_FETCH":"1", "GIT_TERMINAL_PROMPT":"0"},
                        accepted_status=accepted_status, pass_fds=pass_fds)


def checkout(command, directory):
    if not directory:
        return None
    raw = read_git(command, directory, ["rev-parse", "--path-format=absolute", "--show-toplevel",
                                       "--absolute-git-dir", "--git-common-dir"], 16 * 1024, 2, accept_partial=True)
    parts = raw.removesuffix("\n").split("\n")
    if len(parts) != 3 or any(not Path(path).is_absolute() for path in parts):
        return None
    return tuple(map(Path, parts))


def github_remotes(command, root, timeout=2):
    try:
        output = read_git(command, root, ["remote", "-v"], 16 * 1024, timeout)
    except (ValueError, OSError, subprocess.SubprocessError):
        return {}
    remotes = {}
    for line in output.splitlines():
        name, separator, value = line.partition("\t")
        if separator and name in ("origin", "upstream") and value.endswith(" (fetch)"):
            if repo := github_remote(value.removesuffix(" (fetch)")):
                remotes.setdefault(name, repo.lower())
    return remotes


def github_base_repository(command, root, reference, remotes):
    if reference.startswith("refs/remotes/origin/"):
        return remotes.get("origin")
    if not reference.startswith("refs/heads/"):
        return None
    branch = reference.removeprefix("refs/heads/")

    def tracking(field):
        return read_git(command, root, ["config", "--get-all", f"branch.{branch}.{field}"],
                        8 * 1024, 2, accepted_status=(0, 1)).splitlines()

    remote, merge = tracking("remote"), tracking("merge")
    if not remote and not merge:
        return remotes.get("origin")
    if len(remote) != 1 or remote[0] == "." or merge != [reference]:
        return None
    url = read_git(command, root, ["remote", "get-url", "--", remote[0]], 8 * 1024, 2).removesuffix("\n")
    repo = github_remote(url)
    return repo.lower() if repo else None


def github_push_remote(command, root, branch, remotes):
    def read(*args):
        return read_git(command, root, list(args), 8 * 1024, 2, accepted_status=(0, 1)).removesuffix("\n")

    remote = (read("config", "--get", f"branch.{branch}.pushRemote")
              or read("config", "--get", "remote.pushDefault")
              or read("config", "--get", f"branch.{branch}.remote"))
    if not remote or remote == ".":
        remote = "origin" if "origin" in remotes else "upstream"
    if not re.fullmatch(r"[A-Za-z0-9_./-]+", remote):
        return None, None
    try:
        url = read("remote", "get-url", "--push", "--", remote)
    except ValueError:
        return None, None
    repo = github_remote(url)
    return (remote, repo.lower()) if repo else (None, None)


@dataclass(frozen=True)
class MergedPull:
    key: str
    repository: str
    head_repository: str
    branch: str
    revision: str
    base: str
    merge_commit: str


def github_merged_pull(gh, key):
    repo, number = coordinate(key)
    output = read_command(
        [gh, "api", "--hostname", "github.com", "--method", "GET", f"repos/{repo}/pulls/{number}"],
        256 * 1024, timeout=3,
    )
    pull = json.loads(output)
    head, base = pull.get("head") or {}, pull.get("base") or {}
    head_repo, base_repo = head.get("repo") or {}, base.get("repo") or {}
    revision, commit = head.get("sha"), pull.get("merge_commit_sha")
    head_name = (head_repo.get("full_name") or "").casefold()
    base_name = (base_repo.get("full_name") or "").casefold()
    branch, default = head.get("ref"), base.get("ref")
    if (type(pull.get("number")) is int and pull["number"] == number
            and pull.get("merged") is True and pull.get("state") == "closed"
            and pull_timestamp(pull.get("merged_at"))
            and base_name == repo and default and base_repo.get("default_branch") == default
            and branch and head_name and REVISION.fullmatch(revision or "") and REVISION.fullmatch(commit or "")):
        return MergedPull(f"{repo}#{number}", repo, head_name, branch, revision, default, commit)
    return None


def read_branches(command, root, repository):
    output = read_git(command, root, ["for-each-ref", f"--count={BRANCH_LIMIT + 1}",
                                      "--format=%(refname)%00%(symref)", *BRANCH_PREFIXES], 1024 * 1024, 3)
    records = output.split("\n")[:-1]
    current = "refs/heads/" + repository["branch"] if repository["branch"] else None
    nearby = {"refs/remotes/" + repository["upstream"]} if repository["upstream"] else set()
    branches = []
    default = None
    for record in records[:BRANCH_LIMIT]:
        ref, _, destination = record.partition("\x00")
        if destination:
            nearby.add(destination)
            if ref == "refs/remotes/origin/HEAD" and destination.startswith(BRANCH_PREFIXES):
                default = destination
        elif ref.startswith(BRANCH_PREFIXES) and ref != current:
            branches.append(ref)
    if not default:
        default = next((ref for ref in ("refs/heads/main", "refs/heads/master")
                        if ref == current or ref in branches), None)
    return {"options":[{"reference":ref, "suggested":ref in nearby} for ref in branches],
            "limited":len(records) > BRANCH_LIMIT, "current":current, "default":default}


def worktree_records(command, root):
    output = read_git(command, root, ["worktree", "list", "--porcelain", "-z"], 1024 * 1024, 3)
    for record in output.split("\x00\x00"):
        if record:
            yield dict(field.partition(" ")[::2] for field in record.split("\x00"))


@dataclass(frozen=True)
class CheckoutLocation:
    root: str | None = None
    main: str | None = None
    identity: str | None = None
    worktree_stamp: str | None = None
    branch: str | None = None


def worktree_stamp(root, git_dir):
    try:
        marker = (root / ".git").lstat()
        administration = git_dir.stat()
    except OSError:
        return None
    if not stat.S_ISREG(marker.st_mode):
        return None
    # A new linked checkout can reuse both the directory and the branch name.
    # The locator's creation or replacement changes its inode or change time.
    return (f"{administration.st_dev}:{administration.st_ino}:"
            f"{marker.st_dev}:{marker.st_ino}:{marker.st_ctime_ns}")


def checkout_location(directory, git):
    command = git_command(git)
    paths = checkout(command, directory)
    if paths is None:
        return CheckoutLocation(root="")
    root, location, common = paths
    exact = str(root.resolve())
    info = common.stat()
    identity = f"{info.st_dev}:{info.st_ino}"
    if location.resolve() == common.resolve():
        return CheckoutLocation(exact, exact, identity)
    stamp = worktree_stamp(Path(exact), location)
    try:
        records = worktree_records(command, root)
        primary = next(records, {})
        linked = next((entry for entry in records if entry.get("worktree") == exact), {})
    except (OSError, ValueError, subprocess.SubprocessError):
        return CheckoutLocation(exact, identity=identity, worktree_stamp=stamp)
    ref = linked.get("branch", "")
    branch = ref.removeprefix("refs/heads/") if ref.startswith("refs/heads/") else None
    candidate = primary.get("worktree", "")
    if ("bare" not in primary and "\ufffd" not in candidate
            and Path(candidate).is_absolute() and Path(candidate).is_dir()):
        return CheckoutLocation(exact, str(Path(candidate).resolve()), identity, stamp, branch)
    return CheckoutLocation(exact, identity=identity, worktree_stamp=stamp, branch=branch)


def checkout_roots(directory, git):
    checkout = checkout_location(directory, git)
    return checkout.root or None, checkout.main


def main_checkout(directory, git):
    return checkout_roots(directory, git)[1]


@lru_cache(maxsize=256)
def legacy_checkout_root(directory):
    # Older live conversations recorded their launch directory only.
    if not directory or not Path(directory).is_absolute() or not Path(directory).is_dir():
        return ""
    try:
        paths = checkout(git_command("git"), directory)
        return str(paths[0].resolve()) if paths else ""
    except (OSError, ValueError, subprocess.SubprocessError):
        return ""



def read_checkouts(command, root):
    records = []
    for fields in worktree_records(command, root):
        path = fields.get("worktree", "")
        if not Path(path).is_absolute() or path == str(root):
            continue
        branch = fields.get("branch", "").removeprefix("refs/heads/")
        revision = fields.get("HEAD", "")
        records.append({
            "path": path, "branch": branch or None,
            "revision": revision if REVISION.fullmatch(revision) else None,
            "locked": "locked" in fields, "bare": "bare" in fields,
            "available": "bare" not in fields and "prunable" not in fields
                         and "\ufffd" not in path and Path(path).is_dir(),
        })
        if len(records) > WORKTREE_LIMIT:
            break
    return {"options": records[:WORKTREE_LIMIT], "limited": len(records) > WORKTREE_LIMIT}


def parse_numstat(output):
    result = {}
    records = iter(output.split("\x00"))
    for record in records:
        if not record:
            continue
        parts = record.split("\t", 2)
        if len(parts) != 3:
            raise ValueError("Git returned an incomplete line count.")
        added, removed, path = parts
        if not path:
            before, path = next(records, ""), next(records, "")
            if not before or not path:
                raise ValueError("Git returned an incomplete rename line count.")
        binary = added == removed == "-"
        if not binary and not (added.isascii() and removed.isascii() and added.isdecimal() and removed.isdecimal()):
            raise ValueError("Git returned an invalid line count.")
        result[path] = {"added": 0 if binary else int(added),
                        "removed": 0 if binary else int(removed), "binary": int(binary)}
    return result


def line_counts(command, root, repository):
    args = ["diff", "--numstat", "-z", "--diff-filter=ACDMRTXB", "--ignore-submodules=none", *PATCH_FORMAT]
    by_scope = {}
    for scope, options in (("staged", ["--cached"]), ("unstaged", [])):
        by_scope[scope] = (
            parse_numstat(read_git(command, root, [*args, *options, "--"], STATUS_BYTES, 3))
            if repository[scope] else {}
        )
    totals = {}
    for scope, counts in by_scope.items():
        totals[scope] = {name: sum(count[name] for count in counts.values())
                         for name in ("added", "removed", "binary")}
        field = "index" if scope == "staged" else "worktree"
        for change in repository["files"]:
            if change["kind"] == "tracked" and change[field] != ".":
                if count := counts.get(change["path"]):
                    change[scope + "_lines"] = count
    return totals

def close_assessment(command, root, repository, branches):
    path = root.resolve()
    registered = next((entry for entry in worktree_records(command, root)
                       if entry.get("worktree") == str(path)), None)
    default = branches["default"]
    assessment = {"locked": None if registered is None else "locked" in registered,
                  "base": default, "merged": None}
    revision = repository["revision"]
    if default is None or revision is None:
        return assessment
    name = default.removeprefix("refs/remotes/origin/").removeprefix("refs/heads/")
    refs = (f"refs/remotes/origin/{name}", f"refs/heads/{name}")
    for reference in refs:
        target = read_git(command, root, ["show-ref", "--hash", "--verify", "--", reference],
                          1024, 2, accept_partial=True).strip()
        if not REVISION.fullmatch(target):
            continue
        common = read_git(command, root, ["merge-base", "--all", revision, target],
                          64 * 1024, 3, accepted_status=(0, 1)).splitlines()
        if revision in common:
            assessment.update(merged=True, base=reference)
            return assessment
        if assessment["merged"] is None:
            assessment.update(merged=False, base=reference)
    return assessment


def read_worktree(directory, git, include_branches=False, include_checkouts=False,
                  include_lines=False, find=None, assess_close=False):
    if find is not None and (len(find) > 160 or "\x00" in find):
        raise ValueError("Search for a file using up to 160 characters.")
    result = {"directory": str(directory) if directory else None, "repository": None}
    command = git_command(git)
    paths = checkout(command, directory)
    if not paths:
        return result
    root, location, common = paths
    output = read_git(command, root, ["status", "--porcelain=v2", "-z", "--branch",
                                      "--untracked-files=all", "--ignore-submodules=none"], STATUS_BYTES, 3)
    repository = {
        "root": str(root), "linked": location.resolve() != common.resolve(),
        **parse_status(output, find),
    }
    if include_branches or assess_close and repository["linked"]:
        try:
            branches = read_branches(command, root, repository)
            if include_branches:
                repository["branches"] = branches
            if assess_close and repository["linked"]:
                repository["close_assessment"] = close_assessment(command, root, repository, branches)
        except (OSError, ValueError) as error:
            if include_branches and "branches" not in repository:
                repository["branch_error"] = str(error)
            if assess_close:
                repository["close_error"] = str(error)
    if include_checkouts:
        try:
            repository["checkouts"] = read_checkouts(command, root)
        except (OSError, ValueError) as error:
            repository["checkout_error"] = str(error)
    if include_lines:
        try:
            repository["lines"] = line_counts(command, root, repository)
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            repository["line_error"] = str(error)
    result["repository"] = repository
    return result


def branch_revision(command, root, reference, role):
    if (not isinstance(reference, str) or not reference.startswith(BRANCH_PREFIXES)
            or "\x00" in reference or len(reference) > 4096):
        raise ValueError(f"Choose a local or remote-tracking {role} branch.")
    revision = read_git(command, root, ["show-ref", "--hash", "--verify", "--", reference], 1024, 2,
                        accept_partial=True).strip()
    if not REVISION.fullmatch(revision):
        raise ValueError(f"The {role} branch is unavailable in this checkout.")
    return revision


def branch_point(command, root, base, head):
    common = read_git(command, root, ["merge-base", "--all", base, head], 64 * 1024, 3,
                      accept_partial=True).splitlines()
    if len(common) != 1 or not REVISION.fullmatch(common[0]):
        if not common:
            raise ValueError("No shared history is available between these branches.")
        raise ValueError("Git found multiple possible branch points for this comparison.")
    return common[0]


def branch_comparison(command, root, reference):
    base = branch_revision(command, root, reference, "base")
    head = read_git(command, root, ["rev-parse", "--verify", "HEAD^{commit}"], 1024, 2,
                    accept_partial=True).strip()
    if not REVISION.fullmatch(head):
        raise ValueError("This checkout has no current commit to compare.")
    return [branch_point(command, root, base, head), head]


def required_checkout(command, directory, expected):
    if (not isinstance(expected, str) or not Path(expected).is_absolute()
            or len(expected) > 4096 or "\x00" in expected):
        raise ValueError("Choose the checkout you want to compare.")
    paths = checkout(command, directory)
    if not paths or paths[0].resolve() != Path(expected).resolve():
        raise ValueError("The terminal moved to a different checkout. Open Git again to read its changes.")
    return paths[0]


def branch_pair(command, root, base, topic):
    if base == topic:
        raise ValueError("Choose different base and topic branches.")
    return branch_revision(command, root, base, "base"), branch_revision(command, root, topic, "topic")


def review_revisions(directory, git, expected, base, topic):
    command = git_command(git)
    root = required_checkout(command, directory, expected)
    first, last = branch_pair(command, root, base, topic)
    branch_point(command, root, first, last)
    return str(root), f"{first}...{last}"


def relative_file(path):
    if (not isinstance(path, str) or path in ("", ".") or len(path) > 4096 or "\x00" in path
            or Path(path).is_absolute() or ".." in Path(path).parts or str(Path(path)) != path):
        raise ValueError("Choose a file in this checkout.")
    return Path(path)


def file_status(command, root, *paths):
    for path in paths:
        relative_file(path)
    return read_git(command, root, ["--literal-pathspecs", "status", "--porcelain=v2", "-z",
                                    "--untracked-files=all", "--ignore-submodules=none", "--", *paths],
                    STATUS_BYTES, 3)


def editor_line(directory, git, expected, file, line, source):
    name = relative_file(file)
    if name.parts[0] == ".git":
        raise ValueError("Choose a working-copy file in this checkout.")
    if (type(line) is not int or not 1 <= line <= PATCH_BYTES or not isinstance(source, str)
            or len(source) > 16384 or "\n" in source or "\x00" in source):
        raise ValueError("Choose one current text line from the patch.")
    root = required_checkout(git_command(git), directory, expected).resolve()
    path = root / name
    try:
        if not stat.S_ISREG(path.lstat().st_mode) or path.resolve(strict=True) != path:
            raise ValueError("Choose a regular file inside this checkout.")
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(descriptor, "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > PATCH_BYTES:
                raise ValueError("Choose a regular text file up to 8 MiB inside this checkout.")
            raw = next(islice(stream, line - 1, line), None)
    except FileNotFoundError as error:
        raise ValueError("The working-copy file is gone. Refresh the patch and try again.") from error
    if raw is None or raw.removesuffix(b"\n").removesuffix(b"\r").decode("utf-8", "replace") != source:
        raise ValueError("The working-copy line changed. Refresh the patch and try again.")
    return root, path


def untracked_patch(command, root, path):
    if file_status(command, root, path) != f"? {path}\x00":
        raise ValueError("This file is no longer untracked. Refresh Git to review its current state.")
    return worktree_addition(command, root, path)


def worktree_addition(command, root, path, *, limit=PATCH_BYTES, timeout=8):
    candidate = root / path
    if not stat.S_ISREG(candidate.lstat().st_mode) or not candidate.resolve().is_relative_to(root.resolve()):
        raise ValueError("Choose a regular file inside this checkout.")
    # Git interprets a bare dash as stdin, even after the option terminator.
    source = "./-" if path == "-" else path
    return read_git(command, root, ["diff", "--no-index", *PATCH_FORMAT, "--", os.devnull, source],
                    limit, timeout, accepted_status=(0, 1))


def conflict_patch(command, root, path, side, context):
    if side not in CONFLICT_SIDES:
        raise ValueError("Choose the base, ours, or theirs for the comparison.")
    status = parse_status(file_status(command, root, path))
    conflict = next((row for row in status["files"] if row["path"] == path and row["kind"] == "conflict"), None)
    if conflict is None:
        raise ValueError("This file is no longer conflicted. Refresh Git to review its current state.")
    if side in conflict["missing_stages"]:
        try:
            return worktree_addition(command, root, path)
        except FileNotFoundError:
            return ""
    patch = read_git(command, root, ["--literal-pathspecs", "diff", f"--{side}", *PATCH_FORMAT, *context, "--", path],
                     PATCH_BYTES, 8)
    return patch.removeprefix(f"* Unmerged path {path}\n")


def tracked_patch(command, root, path, original, staged, context, old_blobs=None):
    candidates = [path, original] if original is not None and original != path else [path]
    status = parse_status(file_status(command, root, *candidates))
    change = next((row for row in status["files"] if row["path"] == path and row["kind"] == "tracked"), None)
    field = "index" if staged else "worktree"
    if change is None or change[field] == ".":
        return ""
    # A rename requires both names. Git's current status supplies the pairing.
    previous = change.get("original") if change[field] in "RC" else None
    if previous is not None:
        paths = [path, previous]
    elif staged and change[field] in "AD":
        paths = rename_pair(command, root, path, ["--cached"], []) or [path]
    else:
        paths = [path]
    options = ["--cached"] if staged else []
    return diff_patch(command, root, options, context, [], paths, old_blobs=old_blobs)


def rename_pairs(command, root, options, revisions):
    # Restricting the initial read to one name hides the other half of a rename.
    output = read_git(command, root, ["diff", *options, "--name-status", "-z", "--find-renames",
                                     "--diff-filter=R", *PATCH_FORMAT, *revisions, "--"], STATUS_BYTES, 3)
    fields = iter(output.split("\x00"))
    for status in fields:
        if not status.startswith("R"):
            break
        old, new = next(fields, None), next(fields, None)
        if old and new:
            yield old, new


def rename_pair(command, root, path, options, revisions):
    return next((list(pair) for pair in rename_pairs(command, root, options, revisions) if path in pair), None)


def split_blob_patch(output, old_blobs):
    raw, separator, patch = output.partition("\x00\x00")
    if not separator:
        if "\x00" in output:
            raise ValueError("Git returned incomplete patch metadata.")
        return output
    if len(raw.encode("utf-8")) > STATUS_BYTES:
        return patch
    fields = iter(raw.split("\x00"))
    blobs = {}
    for header in fields:
        parts = header.split()
        if len(parts) != 5 or not parts[0].startswith(":"):
            return patch
        old_mode, _, revision, _, status = parts
        original = next(fields, None)
        path = next(fields, None) if status[0] in "RC" else original
        if not original or not path:
            return patch
        if (old_mode in (":100644", ":100755") and REVISION.fullmatch(revision)
                and revision.strip("0") and "\ufffd" not in path):
            if path in blobs or len(blobs) >= PATCH_BLOB_LIMIT:
                return patch
            blobs[path] = revision
    old_blobs.update(blobs)
    return patch


def diff_patch(command, root, options, context, revisions, paths, *, old_blobs=None):
    # One Git invocation keeps the old blob IDs tied to the exact patch, even if
    # another process stages or edits files immediately afterward.
    raw = ["--patch-with-raw", "-z", "--no-abbrev"] if old_blobs is not None else []
    output = read_git(command, root, ["--literal-pathspecs", "diff", *options, *PATCH_FORMAT,
                                      *context, *raw, "--find-renames", "--diff-filter=ACDMRT",
                                      *revisions, "--", *paths],
                      PATCH_BYTES + (STATUS_BYTES if raw else 0), 8)
    if old_blobs is None:
        return output
    patch = split_blob_patch(output, old_blobs)
    if len(patch.encode("utf-8")) > PATCH_BYTES:
        raise ValueError("Decoded diff exceeds 8 MiB.")
    return patch


def require_pinned_commits(base, head):
    if not all(isinstance(sha, str) and REVISION.fullmatch(sha) for sha in (base, head)):
        raise ValueError("This review has no pinned base and head.")


def pinned_file_patch(command, root, base, head, path, context):
    require_pinned_commits(base, head)
    relative_file(path)
    revisions = [f"{base}^{{commit}}", f"{head}^{{commit}}"]
    status = read_git(command, root, ["--literal-pathspecs", "diff", "--name-status", "-z",
                                     *PATCH_FORMAT, *revisions, "--", path], STATUS_BYTES, 3)
    paths = rename_pair(command, root, path, [], revisions) if status.startswith(("A\x00", "D\x00")) else None
    return diff_patch(command, root, [], context, revisions, paths or [path])


def read_pinned_patch(worktree, git, base, head):
    require_pinned_commits(base, head)
    command = git_command(git, fixed_objects=True)
    try:
        root = required_checkout(command, worktree, worktree)
        patch = diff_patch(command, root, [], [], [f"{base}...{head}"], []).encode("utf-8")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise ValueError("The pinned commits could not be read in this review checkout.") from error
    if len(patch) > PATCH_BYTES:
        raise ValueError("The pinned patch exceeds 8 MiB.")
    return patch


def report_paths(paths):
    if len(paths) < 2 or len(paths) > 16 or len(set(paths)) != len(paths):
        raise ValueError("Choose 2 to 16 distinct report files.")
    for path in paths:
        relative_file(path)
        if len(path.encode("utf-8")) > 1024 or any(
            ord(character) < 32 or 127 <= ord(character) <= 159 for character in path
        ):
            raise ValueError("Choose shorter file paths without control characters.")
    return set(paths)


def untracked_report_patch(command, root, paths):
    entries = file_status(command, root, *paths).split("\x00")
    present = {entry[2:] for entry in entries if entry.startswith("? ")}
    deadline = time.monotonic() + 8
    remaining = PATCH_BYTES
    parts = []
    for path in sorted(paths & present):
        timeout = deadline - time.monotonic()
        if timeout <= 0 or remaining <= 0:
            raise ValueError("The report patch exceeded its time or size limit.")
        try:
            patch = worktree_addition(command, root, path, limit=remaining, timeout=timeout)
        except FileNotFoundError:
            continue
        remaining -= len(patch.encode("utf-8"))
        if remaining < 0:
            raise ValueError("The report patch exceeds 8 MiB.")
        parts.append(patch)
    return "".join(parts)


def report_patch(command, root, scope, paths, reference, head, context, old_blobs=None):
    paths = report_paths(paths)
    if scope == "untracked-files":
        return untracked_report_patch(command, root, paths)
    revisions = []
    if scope == "committed-files":
        require_pinned_commits(reference, head)
        revisions = [f"{commit}^{{commit}}" for commit in (reference, head)]
    options = ["--cached"] if scope == "staged-files" else []
    output = read_git(command, root, ["--literal-pathspecs", "diff", *options, "--name-status", "-z",
                                     "--no-renames", "--diff-filter=ACDMT", *PATCH_FORMAT,
                                     *revisions, "--", *sorted(paths)], STATUS_BYTES, 3)
    fields = output.split("\x00")
    statuses = {path: status for status, path in zip(fields[::2], fields[1::2]) if path in paths}
    selected = set(statuses)
    if any(status in ("A", "D") for status in statuses.values()):
        for old, new in rename_pairs(command, root, options, revisions):
            if old in statuses or new in statuses:
                selected.update((old, new))
    if not selected:
        return ""
    return diff_patch(command, root, options, context, revisions, sorted(selected), old_blobs=old_blobs)


REPORT_PATCH_SCOPES = ("staged-files", "unstaged-files", "untracked-files", "committed-files")

def read_patch(directory, git, expected, scope, reference=None, path=None, side=None, context=None, original=None,
               *, head=None, topic=None, pinned_base=None, paths=(), old_blobs=None):
    if scope not in ("staged", "unstaged", "branch", "branch-pair", "untracked", "conflict", "staged-file",
                     "unstaged-file", "committed-file", *REPORT_PATCH_SCOPES):
        raise ValueError("Choose staged, unstaged, committed branch changes, or a file to review.")
    if context is not None and (not isinstance(context, str) or not re.fullmatch(r"[0-9]{1,2}", context)
                                or int(context) > 80):
        raise ValueError("Choose 0 to 80 unchanged lines of Git context.")
    context = [f"--unified={int(context)}"] if context is not None else []
    compare_branches = scope in ("branch", "branch-pair")
    command = git_command(git, fixed_objects=old_blobs is not None or compare_branches
                          or scope in ("committed-file", "committed-files"))
    root = required_checkout(command, directory, expected)
    if scope in REPORT_PATCH_SCOPES:
        return report_patch(command, root, scope, paths, reference, head, context, old_blobs), None
    if scope == "untracked":
        return untracked_patch(command, root, path), None
    if scope == "conflict":
        return conflict_patch(command, root, path, side, context), None
    if scope == "committed-file":
        return pinned_file_patch(command, root, reference, head, path, context), None
    if scope in ("staged-file", "unstaged-file"):
        return tracked_patch(command, root, path, original, scope == "staged-file", context, old_blobs), None
    revisions, pinned = [], None
    if compare_branches:
        if pinned_base is None and head is None:
            if scope == "branch":
                pinned_base, head = branch_comparison(command, root, reference)
            else:
                base, head = branch_pair(command, root, reference, topic)
                pinned_base = branch_point(command, root, base, head)
        else:
            require_pinned_commits(pinned_base, head)
        pinned = (pinned_base, head)
        revisions = [f"{revision}^{{commit}}" for revision in pinned]
    options = ["--cached"] if scope == "staged" else []
    return diff_patch(command, root, options, context, revisions, [], old_blobs=old_blobs), pinned
