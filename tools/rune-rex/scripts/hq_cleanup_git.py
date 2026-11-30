"""Verify the exact Git worktree and history before cleanup can change it."""
from dataclasses import dataclass, replace
from pathlib import Path
from stat import S_ISREG
import subprocess

import hq_git


@dataclass(frozen=True)
class Checkout:
    root: Path
    main: Path | None
    git_dir: Path
    common_dir: Path
    identity: tuple[tuple[int, int], ...]
    branch: str | None
    revision: str | None
    working_copy_reasons: tuple[str, ...]
    unmerged_base_ref: str | None
    merge: hq_git.MergedPull | None = None

    @property
    def unmerged_base(self):
        if self.unmerged_base_ref:
            return self.unmerged_base_ref.removeprefix("refs/remotes/origin/").removeprefix("refs/heads/")
        return None

    @property
    def reasons(self):
        if self.unmerged_base is None or self.merge:
            return self.working_copy_reasons
        return (*self.working_copy_reasons, f"{self.branch} is outside {self.unmerged_base} in local Git history.")


def read_merged_pulls(executable, keys):
    try:
        gh = executable("gh")
    except ValueError:
        return ()
    matches = []
    for key in keys:
        try:
            if pull := hq_git.github_merged_pull(gh, key):
                matches.append(pull)
        except (OSError, ValueError, AttributeError, TypeError, subprocess.SubprocessError):
            continue
    return tuple(matches)


def _verify_merged_pull(checkout, git, pulls):
    if checkout.unmerged_base_ref is None:
        return checkout
    base = checkout.unmerged_base
    candidates = [pull for pull in pulls if pull.branch == checkout.branch
                  and pull.revision == checkout.revision and pull.base == base]
    if not candidates:
        return checkout
    command = hq_git.git_command(git, fixed_objects=True)
    try:
        remotes = hq_git.github_remotes(command, checkout.root)
        repository = hq_git.github_base_repository(command, checkout.root, checkout.unmerged_base_ref, remotes)
        _, head = hq_git.github_push_remote(command, checkout.root, checkout.branch, remotes)
    except (OSError, ValueError, subprocess.SubprocessError):
        return checkout
    for pull in candidates:
        if pull.repository == repository and pull.head_repository == head:
            return replace(checkout, merge=pull)
    return checkout


def _directory_identity(directory):
    info = directory.stat()
    return info.st_dev, info.st_ino


def recovered_location(folder, expected, executable):
    if expected is None:
        return False
    try:
        path = Path(folder)
        if not path.is_absolute() or path.resolve(strict=True) != path:
            return False
        paths = hq_git.checkout(hq_git.git_command(executable("git"), fixed_objects=True), path)
        return (paths is not None and paths[0].resolve() == path
                and tuple(map(_directory_identity, paths)) == tuple(map(tuple, expected)))
    except (OSError, ValueError, RuntimeError, TypeError, subprocess.SubprocessError):
        return False


def administrative_reasons(git_dir):
    operations = (
        (("rebase-apply", "rebase-merge", "REBASE_HEAD"), "A Git patch apply or rebase is in progress."),
        (("MERGE_HEAD", "MERGE_AUTOSTASH"), "A Git merge is in progress."),
        (("CHERRY_PICK_HEAD", "REVERT_HEAD", "sequencer"), "A Git cherry-pick or revert is in progress."),
        (("BISECT_START", "BISECT_LOG"), "A Git bisect is in progress."),
        (("index.lock", "HEAD.lock"), "Git has a pending index or HEAD write."),
        (("config.worktree.lock",), "Git has a pending worktree configuration write."),
    )
    reasons = []
    for markers, message in operations:
        for marker in markers:
            try:
                (git_dir / marker).lstat()
            except FileNotFoundError:
                continue
            except OSError:
                return [*reasons, "Git's in-progress state could not be inspected."]
            reasons.append(message)
            break
    try:
        settings = (git_dir / "config.worktree").lstat()
    except FileNotFoundError:
        pass
    except OSError:
        reasons.append("Git could not inspect the worktree's local configuration.")
    else:
        if not S_ISREG(settings.st_mode) or settings.st_size:
            reasons.append("Worktree-local Git configuration would be lost.")
    return reasons


def _private_history_reasons(command, root, main):
    try:
        local_refs = hq_git.read_git(command, root, [
            "for-each-ref", "--format=%(refname)", "refs/worktree", "refs/rewritten", "refs/bisect",
        ], 16 * 1024, 3)
        if local_refs.strip():
            return ["Worktree-local Git references would be lost."]
        log = hq_git.read_git(command, root, ["reflog", "show", "--format=%H", "HEAD"], 64 * 1024, 3)
        tips = sorted(set(log.splitlines()))
        if not all(hq_git.REVISION.fullmatch(tip) for tip in tips):
            raise ValueError("Unexpected Git reflog entry.")
        if tips:
            # Common refs and the main checkout's reflogs survive this worktree.
            unique = hq_git.read_git(command, main, [
                "rev-list", "--single-worktree", "--max-count=1", *tips, "--not", "--all", "--reflog",
            ], 1024, 4)
            if unique.strip():
                return ["Its HEAD reflog is the only recorded history for local commits."]
    except (OSError, ValueError, subprocess.SubprocessError):
        return ["Git could not verify the worktree's private history."]
    return []


def inspect_checkout(directory, git, merged_pulls=None):
    command = hq_git.git_command(git, fixed_objects=True)
    paths = hq_git.checkout(command, directory)
    if paths is None:
        return None
    root, git_dir, common_dir = (path.resolve(strict=True) for path in paths)
    if git_dir == common_dir:
        return None

    reasons = administrative_reasons(git_dir)
    primary, entry = _registered_checkout(command, root)
    main = _verified_primary(command, primary, root, common_dir)
    if main is None:
        reasons.append("Its main checkout could not be verified.")
    if entry is None:
        reasons.append("Git did not verify the linked worktree registration.")
    elif "locked" in entry:
        reasons.append("Git has locked this worktree.")

    branch = revision = unmerged_base_ref = None
    try:
        output = hq_git.read_git(command, root, [
            "status", "--porcelain=v2", "-z", "--branch", "--no-renames",
            "--untracked-files=all", "--ignore-submodules=none", "--ignored=matching",
        ], hq_git.STATUS_BYTES, 4)
        status = hq_git.parse_status(output)
        branch, revision = status["branch"], status["revision"]
        if status["total"]:
            count = status["total"]
            reasons.append(f"{count} uncommitted {'change' if count == 1 else 'changes'}.")
        ignored = sum(line.startswith("! ") for line in output.split("\x00"))
        if ignored:
            reasons.append(f"{ignored} ignored {'entry' if ignored == 1 else 'entries'} would be lost.")
    except (OSError, ValueError, subprocess.SubprocessError):
        reasons.append("Git could not read its status.")
        status = None

    if status:
        try:
            indexed = hq_git.read_git(command, root, ["ls-files", "-v", "-z"], hq_git.STATUS_BYTES, 4)
            if any(entry and (entry[0] == "S" or entry[0].islower()) for entry in indexed.split("\x00")):
                reasons.append("The index hides changes to one or more tracked files.")
        except (OSError, ValueError, subprocess.SubprocessError):
            reasons.append("Git could not verify the index flags.")
        if status["detached"]:
            reasons.append("Detached HEAD.")
        elif not branch or not revision:
            reasons.append("The branch and its commit could not be verified.")
        else:
            unmerged_base_ref = _assess_ancestry(command, root, status, reasons)
    if main is not None and not reasons:
        reasons.extend(_private_history_reasons(command, root, main))
    paths = (root, git_dir, common_dir) if main is None else (root, git_dir, common_dir, main)
    checkout = Checkout(root, main, git_dir, common_dir, tuple(map(_directory_identity, paths)),
                        branch, revision, tuple(reasons), unmerged_base_ref)
    if merged_pulls is not None and unmerged_base_ref and not reasons:
        return _verify_merged_pull(checkout, git, merged_pulls())
    return checkout


def _registered_checkout(command, root):
    records = hq_git.worktree_records(command, root)
    primary = next(records, {})
    for entry in records:
        candidate = entry.get("worktree")
        if candidate and Path(candidate).is_absolute() and "\ufffd" not in candidate:
            if Path(candidate).resolve() == root and not ({"bare", "prunable"} & entry.keys()):
                return primary, entry
    return primary, None


def _verified_primary(command, primary, root, common_dir):
    raw = primary.get("worktree")
    if "bare" in primary or not raw or "\ufffd" in raw or not Path(raw).is_absolute():
        return None
    main = Path(raw).resolve()
    if main == root or not main.is_dir():
        return None
    paths = hq_git.checkout(command, main)
    if paths is not None and tuple(path.resolve() for path in paths) == (main, common_dir, common_dir):
        return main
    return None


def _assess_ancestry(command, root, status, reasons):
    try:
        branches = hq_git.read_branches(command, root, status)
        ancestry = hq_git.close_assessment(command, root, status, branches)
    except (OSError, ValueError, subprocess.SubprocessError):
        ancestry = {}
    if ancestry.get("merged") is False:
        return ancestry["base"]
    elif ancestry.get("merged") is not True:
        reasons.append("Git could not verify ancestry in the default branch.")
    return None


def require_unchanged_checkout(expected, git, error, *, stamp=None):
    def recorded_merge():
        return (expected.merge,) if expected.merge else ()

    current = inspect_checkout(expected.root, git, recorded_merge)
    if (current != expected or current.reasons
            or stamp is not None and hq_git.worktree_stamp(current.root, current.git_dir) != stamp):
        raise ValueError(error)
    return current
