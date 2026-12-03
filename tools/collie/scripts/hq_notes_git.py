"""Publish a prepared inbox-only Git commit from the configured notes checkout."""
from dataclasses import dataclass
from contextlib import contextmanager, suppress
import os
from pathlib import Path
import selectors
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from hq_git import REVISION, SCOPE_ENV, git_command
from hq_review import read_command


INBOX = "wiki/inbox.md"
COMMAND = [*git_command("git"), "--no-replace-objects"]
GIT_ENV = {"LC_ALL": "C", "GIT_NO_LAZY_FETCH": "1", "GIT_TERMINAL_PROMPT": "0"}


def read(root, *args, limit=4096, accepted=(0,)):
    return read_command(COMMAND + list(args), limit, timeout=3, cwd=root,
                        unset_env=SCOPE_ENV, extra_env=GIT_ENV, accepted_status=accepted).rstrip("\n")


def git_env(index=None):
    env = {key: value for key, value in os.environ.items() if key not in SCOPE_ENV}
    env.update(GIT_ENV)
    if index is not None:
        env["GIT_INDEX_FILE"] = str(index)
    return env


def run(root, *args, data=None, index=None, accepted=(0,)):
    with subprocess.Popen(COMMAND + list(args), cwd=root, env=git_env(index),
                          stdin=subprocess.PIPE if data is not None else subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          start_new_session=True) as process:
        try:
            output, _ = process.communicate(data, timeout=4)
        except subprocess.TimeoutExpired as error:
            stop(process)
            raise ValueError("Git took too long in the notes checkout.") from error
        if process.returncode not in accepted:
            raise ValueError("Git could not save the inbox. Check the notes checkout and Git identity.")
        return process.returncode, output.decode("utf-8").strip()


def stop(process):
    if process.poll() is not None:
        return
    with suppress(ProcessLookupError):
        os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=1)
    except subprocess.TimeoutExpired:
        with suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)
        process.wait()


@dataclass(frozen=True)
class Commit:
    branch: str
    parent: str
    oid: str
    repository: tuple[int, int] | None = None


def checkout(root):
    try:
        top = read(root, "rev-parse", "--show-toplevel")
        branch = read(root, "symbolic-ref", "-q", "HEAD")
        parent = read(root, "rev-parse", "--verify", "HEAD")
    except ValueError as error:
        raise ValueError("The notes checkout needs a Git branch with an existing commit.") from error
    # Compare real folders: a notes path through a link, such as /tmp on macOS, is the same root.
    if Path(top).resolve() != Path(root).resolve() or not branch.startswith("refs/heads/") or not REVISION.fullmatch(parent):
        raise ValueError("Use the root of a Git branch as the notes directory.")
    return branch, parent


def repository_identity(root):
    git_dir = Path(read(root, "rev-parse", "--path-format=absolute", "--git-common-dir"))
    info = git_dir.stat()
    return info.st_dev, info.st_ino


def require_repository(root, wanted):
    if wanted is not None and repository_identity(root) != wanted:
        raise ValueError("The notes repository changed. Refresh Today and try again.")


def status(root, *paths):
    try:
        return read(root, "status", "--porcelain=v1", "--untracked-files=normal", "--ignore-submodules=none",
                    "--", *paths,
                    limit=2 * 1024 * 1024)
    except ValueError as error:
        raise ValueError("The notes checkout status could not be read.") from error


def require_clean_inbox(root):
    if status(root, INBOX):
        raise ValueError("wiki/inbox.md has uncommitted changes.")
    for marker in ("MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-merge", "rebase-apply"):
        path = read(root, "rev-parse", "--path-format=absolute", "--git-path", marker)
        if Path(path).exists():
            raise ValueError("Finish the Git operation in the notes checkout before saving.")


def undo_parent(root, oid, original_branch):
    branch, parent = checkout(root)
    if not REVISION.fullmatch(oid):
        raise ValueError("The original inbox commit could not be verified.")
    if original_branch is None:
        reflog = read(root, "reflog", "show", "-n", "2000", "--format=%H%x00%gs", branch,
                      limit=256 * 1024)
        # Saves made before the rename to Collie carry the Rune Today message.
        entries = reflog.splitlines()
        if not any(f"{oid}\x00inbox: {name} Today" in entries for name in ("Collie", "Rune")):
            raise ValueError("Switch back to the notes branch where this inbox change was saved.")
    elif branch != original_branch:
        raise ValueError(f"Switch back to {original_branch.removeprefix('refs/heads/')} to undo this inbox save.")
    present, _ = run(root, "merge-base", "--is-ancestor", oid, parent, accepted=(0, 1))
    if present != 0:
        raise ValueError("The original inbox commit is no longer in this branch.")
    return branch, parent


def check_commit_hooks(root, parent, tree, subject, scratch):
    hooks = Path(read(root, "rev-parse", "--path-format=absolute", "--git-path", "hooks"))
    calls = {"pre-commit": (), "prepare-commit-msg": ("message",), "commit-msg": ()}
    enabled = [name for name in calls if (hooks / name).is_file() and os.access(hooks / name, os.X_OK)]
    if not enabled:
        return None

    worktree = scratch / "candidate"
    message = scratch / "commit-message"
    message.write_text(subject + "\n", encoding="utf-8")
    run(root, "worktree", "add", "--detach", "--no-checkout", str(worktree), parent)
    try:
        run(worktree, "read-tree", "--reset", "-u", tree)
        deadline = time.monotonic() + 8
        for name in enabled:
            args = [] if name == "pre-commit" else ["--", str(message), *calls[name]]
            try:
                read_command(
                    COMMAND + ["-c", f"core.hooksPath={hooks}", "hook", "run", name, *args],
                    limit=1024 * 1024, timeout=max(0.1, deadline - time.monotonic()),
                    cwd=worktree, unset_env=SCOPE_ENV, extra_env=dict(GIT_ENV, GIT_EDITOR=":"),
                    capture_diagnostics=True,
                )
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                raise ValueError(f"Git {name} hook stopped the inbox update. {error}") from error
        _, checked_tree = run(worktree, "write-tree")
        dirty, _ = run(worktree, "diff", "--quiet", "--no-ext-diff", "--", INBOX, accepted=(0, 1))
        if checked_tree != tree or dirty:
            raise ValueError("A Git hook changed the candidate inbox files. Make the change in the notes checkout.")
        if message.is_symlink() or not message.is_file() or message.stat().st_size > 1024 * 1024:
            raise ValueError("A Git hook produced an invalid inbox commit message.")
        return message
    finally:
        run(root, "worktree", "remove", "--force", str(worktree))


def prepare(root, original, updated, subject, expected=None, repository=None):
    require_repository(root, repository)
    branch, parent = checkout(root)
    if expected is not None and (branch, parent) != expected:
        raise ValueError("The notes branch changed. Refresh Today and try again.")
    require_clean_inbox(root)
    listing = read(root, "ls-tree", parent, "--", INBOX)
    fields = listing.split()
    if len(fields) != 4 or fields[0] not in ("100644", "100755") or fields[1] != "blob" or fields[3] != INBOX:
        raise ValueError("Track wiki/inbox.md as a regular file before saving inbox commits.")
    mode, _, previous, _ = fields
    _, before = run(root, "hash-object", "--stdin", f"--path={INBOX}", data=original.encode("utf-8"))
    if previous != before:
        raise ValueError("The inbox changed. Refresh Today and try again.")
    _, blob = run(root, "hash-object", "-w", "--stdin", f"--path={INBOX}", data=updated.encode("utf-8"))
    if blob == previous:
        raise ValueError("The inbox change did not produce a new Git version.")
    with TemporaryDirectory(prefix="collie-inbox-index-") as folder:
        scratch = Path(folder)
        index = scratch / "index"
        run(root, "read-tree", parent, index=index)
        run(root, "update-index", "--cacheinfo", f"{mode},{blob},{INBOX}", index=index)
        _, tree = run(root, "write-tree", index=index)
        message = check_commit_hooks(root, parent, tree, subject, scratch)
        signed = read(root, "config", "--type=bool", "--get", "commit.gpgsign", accepted=(0, 1)) == "true"
        signing = ["-S"] if signed else []
        contents = ["-F", str(message)] if message else ["-m", subject]
        _, oid = run(root, "commit-tree", tree, "-p", parent, *signing, *contents)
    if not REVISION.fullmatch(oid):
        raise ValueError("Git did not return the inbox commit.")
    return Commit(branch, parent, oid, repository)


def send(ref, message, expected):
    try:
        ref.stdin.write(message.encode("ascii"))
        ref.stdin.flush()
        until = time.monotonic() + 4
        data = bytearray()
        with selectors.DefaultSelector() as wait:
            wait.register(ref.stdout, selectors.EVENT_READ)
            while len(data) < len(expected):
                remaining = until - time.monotonic()
                if remaining <= 0 or not wait.select(remaining):
                    break
                reply = os.read(ref.stdout.fileno(), 128)
                if not reply:
                    break
                data += reply
        if data == expected:
            return
    except BrokenPipeError:
        pass
    raise ValueError("The notes branch changed or could not be locked.")


@contextmanager
def locked_branch(root, plan, destination):
    # Preparing an update of symbolic HEAD locks both HEAD and its branch until commit.
    # That leaves Git's index merge free to reject any concurrent edit to the inbox.
    require_repository(root, plan.repository)
    with subprocess.Popen(COMMAND + ["update-ref", "-m", "inbox: Collie Today", "--stdin"],
                          cwd=root, env=git_env(), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, start_new_session=True) as ref:
        try:
            send(ref, f"start\nupdate HEAD {destination} {plan.parent}\nprepare\n", b"start: ok\nprepare: ok\n")
            require_repository(root, plan.repository)
            if checkout(root) != (plan.branch, plan.parent):
                raise ValueError("The notes branch changed. Refresh Today and try again.")
            yield ref
        finally:
            ref.stdin.close()
            try:
                ref.wait(timeout=2)
            except subprocess.TimeoutExpired:
                stop(ref)


def publish(root, plan, already_applied=False):
    with locked_branch(root, plan, plan.oid) as ref:
        if already_applied:
            if not staged_commit(root, plan):
                raise ValueError("The pending notes update no longer matches the checkout.")
        else:
            require_clean_inbox(root)
            run(root, "read-tree", "-u", "-m", plan.parent, plan.oid)
        send(ref, "commit\n", b"commit: ok\n")


def rollback(root, plan):
    with locked_branch(root, plan, plan.parent):
        if not staged_commit(root, plan):
            return False
        run(root, "read-tree", "-u", "-m", plan.oid, plan.parent)
        return True


def staged_commit(root, plan):
    if status(root, INBOX) != f"M  {INBOX}":
        return False
    cached, _ = run(root, "diff", "--cached", "--quiet", "--no-ext-diff", plan.oid, "--", INBOX,
                    accepted=(0, 1))
    worktree, _ = run(root, "diff", "--quiet", "--no-ext-diff", "--", INBOX, accepted=(0, 1))
    return cached == worktree == 0


def landed(root, plan):
    require_repository(root, plan.repository)
    branch, _ = run(root, "show-ref", "--verify", "--quiet", plan.branch, accepted=(0, 1))
    if branch != 0:
        return False
    code, _ = run(root, "merge-base", "--is-ancestor", plan.oid, plan.branch, accepted=(0, 1))
    return code == 0
