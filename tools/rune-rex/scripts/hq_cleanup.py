"""Preview the Git and process effects of explicitly cleaning up a Rex task."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field, replace
import fcntl
from functools import cache
from hashlib import sha256
import hmac
import json
import os
from pathlib import Path
import re
import secrets
import signal
import subprocess
import sys
from tempfile import mkdtemp
from threading import Lock, Thread
import time

import hq_conversations
import hq_cleanup_git
import hq_git
import hq_review

TERMINAL = "com.superlogical.terminal"
MAX_TERMINALS = 48
PLAN_SECONDS = 120
RUN_SECONDS = 15 * 60


class WorktreeHeld(ValueError):
    def __init__(self, failure, folder):
        super().__init__(f"{failure} The worktree was kept at {folder}.")
        self.folder = folder


def migrate_history(db):
    db.execute("""
        CREATE TABLE IF NOT EXISTS task_worktree_assignments (
            stamp TEXT PRIMARY KEY, agent TEXT NOT NULL, branch TEXT
        )
    """)

    def has_result():
        return any(column["name"] == "result" for column in db.execute("PRAGMA table_info(agent_archive_cleaned)"))

    if not has_result():
        if not db.in_transaction:
            db.execute("BEGIN IMMEDIATE")
        if not has_result():
            db.execute("ALTER TABLE agent_archive_cleaned ADD COLUMN result TEXT")

    def installed():
        return db.execute("""
            SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'task_cleanup_history'
        """).fetchone() is not None

    if installed():
        return
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    if installed():
        return
    db.execute("""
        CREATE TABLE task_cleanup_history (
            id TEXT PRIMARY KEY, agent TEXT NOT NULL, archived_at INTEGER NOT NULL,
            result TEXT NOT NULL, has_holding_folder INTEGER NOT NULL
        )
    """)
    db.execute("CREATE INDEX cleanup_history_by_agent ON task_cleanup_history (agent, archived_at)")
    db.execute("""
        INSERT INTO task_cleanup_history
        SELECT agent, agent, archived_at, result, EXISTS (
            SELECT 1 FROM json_each(result, '$.progress.steps') step
            WHERE json_type(step.value, '$.holding_folder') = 'text'
        ) FROM agent_archive_cleaned
        WHERE result IS NOT NULL AND json_valid(result)
    """)


def remember_assignment(db, agent, checkout):
    if checkout.root and db.execute("""
        SELECT 1 FROM task_cleanups c, json_each(c.record, '$.protected_worktrees') root
        WHERE c.completed IS NULL AND root.value = ? LIMIT 1
    """, (checkout.root,)).fetchone():
        raise ValueError("This worktree is finishing cleanup. Start the task again after it completes.")
    if checkout.worktree_stamp:
        db.execute("""
            INSERT INTO task_worktree_assignments (stamp, agent, branch) VALUES (?, ?, ?)
            ON CONFLICT(stamp) DO UPDATE SET agent = excluded.agent, branch = excluded.branch
        """, (checkout.worktree_stamp, agent, checkout.branch))


def assignment(db, stamp):
    return db.execute("SELECT agent, branch FROM task_worktree_assignments WHERE stamp = ?", (stamp,)).fetchone()


def run_record(plan, selected, key):
    # A cleared waiting note should stay cleared even in the lasting result.
    steps = [dict(step, detail="" if step["kind"] == "wait" else step["detail"])
             for step in plan.body["steps"]]
    protected = {str(checkout.root) for identifier, checkout in plan.checkouts.items() if identifier in selected}
    protected.update(row["checkout_root"] for identifier, row in plan.reviews.items() if identifier in selected)
    return {"title": plan.body["title"], "space": plan.body["space"], "steps": steps, "history_id": key,
            "protected_worktrees": sorted(protected),
            "checkout_identities": {identifier: checkout.identity[:3] for identifier, checkout in plan.checkouts.items()},
            "archived_at": plan.archived_at,
            "notes": plan.body["notes"],
            "progress": {"finished": False, "error": None, "steps": [
                pending_outcome(step["id"]) for step in steps
            ]}}


def pending_outcome(identifier):
    return {"id": identifier, "status": "pending", "detail": None, "holding_folder": None}


@contextmanager
def lease(root):
    fd = os.open(root / "task-cleanup.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            yield None
        else:
            yield fd
    finally:
        # A command inherited this descriptor may survive HQ. Its copy of the
        # lock prevents recovery from treating that command as finished.
        os.close(fd)


def in_progress(db, agent):
    return db.execute("""
        SELECT 1 FROM task_cleanups WHERE agent = ? AND completed IS NULL
    """, (agent,)).fetchone() is not None


def require_idle(db, agent):
    if in_progress(db, agent):
        raise ValueError("This conversation is finishing cleanup. Check Archive again shortly.")


def begin(db, key, plan, record):
    db.execute("DELETE FROM task_cleanups WHERE completed <= ?", (int(time.time()) - RUN_SECONDS,))
    db.execute("""
        INSERT INTO task_cleanups (id, agent, session, block, record)
        VALUES (?, ?, ?, ?, ?)
    """, (key, plan.owner, *plan.address, json.dumps(record)))


def update_record(record, identifier, status, detail=None, holding_folder=None):
    step = next(step for step in record["progress"]["steps"] if step["id"] == identifier)
    step.update(status=status, detail=detail, holding_folder=holding_folder)


def store_record(db, key, record, complete=False):
    db.execute("UPDATE task_cleanups SET record = ?, completed = ? WHERE id = ?",
               (json.dumps(record), int(time.time()) if complete else None, key))


def run_progress(db, key):
    row = db.execute("""
        SELECT record FROM task_cleanups
        WHERE id = ? AND (completed IS NULL OR completed > ?)
    """, (key, int(time.time()) - RUN_SECONDS)).fetchone()
    return json.loads(row["record"])["progress"] if row else None


def interrupted(record):
    message = "HQ restarted during cleanup. Check the results before retrying."
    for entry in record["progress"]["steps"]:
        if entry["status"] == "running":
            detail = "HQ lost the result of this step."
            if entry["detail"]:
                detail += f" {entry['detail']}"
            entry.update(status="failed", detail=detail)
        elif entry["status"] == "pending":
            entry.update(status="skipped", detail="Cleanup was interrupted before this step.")
    record["progress"].update(finished=True, error=message)



def save_history(db, agent, record):
    result = dict(record, progress=dict(record["progress"], finished=True))
    holds = any(row.get("holding_folder") for row in record["progress"]["steps"])
    db.execute("""
        INSERT INTO task_cleanup_history (id, agent, archived_at, result, has_holding_folder)
            SELECT ?, id, archived_at, ?, ? FROM agent_sessions WHERE id = ? AND archived_at IS NOT NULL
        ON CONFLICT(id) DO UPDATE SET result = excluded.result, has_holding_folder = excluded.has_holding_folder
    """, (record["history_id"], json.dumps(result), holds, agent))


def history_neighbor(db, agent, position, *, newer):
    operator, direction = (">", "ASC") if newer else ("<", "DESC")
    row = db.execute(f"""
        SELECT id AS attempt, archived_at FROM task_cleanup_history
        WHERE agent = ? AND rowid {operator} ? ORDER BY rowid {direction} LIMIT 1
    """, (agent, position)).fetchone()
    return dict(row) if row else None


def read_history(db, agent, archived_at, attempt, executable):
    row = db.execute("""
        SELECT a.title, c.id, c.rowid, c.result FROM task_cleanup_history c
        JOIN agent_sessions a ON a.id = c.agent
        WHERE c.agent = ? AND c.archived_at = ? AND (? IS NULL OR c.id = ?)
        ORDER BY c.rowid DESC LIMIT 1
    """, (agent, archived_at, attempt, attempt)).fetchone()
    if row is None:
        return None
    result = json.loads(row["result"])
    identities = result.pop("checkout_identities", {})
    verified = [
        outcome["holding_folder"] for outcome in result["progress"]["steps"]
        if outcome.get("holding_folder") and hq_cleanup_git.recovered_location(
            outcome["holding_folder"], identities.get(outcome["id"]), executable,
        )
    ]
    return dict(result, title=row["title"], attempt=row["id"], verified_holders=verified,
                older=history_neighbor(db, agent, row["rowid"], newer=False),
                newer=history_neighbor(db, agent, row["rowid"], newer=True))


@dataclass(frozen=True)
class TaskProcess:
    pid: int
    parent: int
    session: int
    start: str
    name: str


@dataclass
class Plan:
    address: tuple[str, str]
    owner: str | None
    body: dict
    checkouts: dict[str, hq_cleanup_git.Checkout] = field(default_factory=dict)
    reviews: dict = field(default_factory=dict)
    pids: dict[int, str] = field(default_factory=dict)
    detached: tuple[TaskProcess, ...] = ()
    archived_at: int | None = None
    worktree_stamp: str | None = None

    def receipt(self, secret, deadline):
        data = json.dumps([
            deadline, self.address, self.owner, self.body, self.archived_at, self.worktree_stamp,
            {key: [str(checkout.main), str(checkout.git_dir), str(checkout.common_dir),
                   checkout.identity, checkout.branch, checkout.revision, checkout.unmerged_base_ref,
                   asdict(checkout.merge) if checkout.merge else None]
             for key, checkout in self.checkouts.items()},
            {key: entry["revision"] for key, entry in self.reviews.items()},
            self.pids, [asdict(process) for process in self.detached],
        ], sort_keys=True).encode()
        return f"{deadline}.{hmac.digest(secret, data, 'sha256').hex()}"

    def response(self, secret):
        deadline = int(time.monotonic()) + PLAN_SECONDS
        return dict(self.body, receipt=self.receipt(secret, deadline))

    def validate(self, secret, receipt, choices, confirmed):
        if not isinstance(receipt, str) or not re.fullmatch(r"[0-9]{1,15}\.[0-9a-f]{64}", receipt):
            raise ValueError("Open the cleanup preview before running it.")
        deadline = int(receipt.partition(".")[0])
        now = time.monotonic()
        if (not now <= deadline <= now + PLAN_SECONDS
                or not hmac.compare_digest(receipt, self.receipt(secret, deadline))):
            raise ValueError("The cleanup preview expired or the task changed. Check the current plan.")

        steps = {step["id"]: step for step in self.body["steps"]}
        selected = checked_steps(choices, steps)
        confirmations = checked_steps(confirmed, steps)
        if self.archived_at is None and "stop" not in selected:
            raise ValueError("Closing this task requires stopping its listed terminals.")
        if self.archived_at is not None and not selected:
            raise ValueError("Choose a worktree or review to clean up.")
        for identifier in selected:
            if not steps[identifier]["available"]:
                raise ValueError("A selected cleanup step is unavailable.")
        required = {identifier for identifier in selected if steps[identifier]["confirmation"]}
        if confirmations != required:
            raise ValueError("Confirm each worktree or review with an incomplete usage check.")
        return selected | ({"archive"} if self.owner and self.archived_at is None else set())


def checked_steps(values, steps):
    if (not isinstance(values, list) or len(values) > len(steps)
            or any(not isinstance(item, str) or item not in steps for item in values)
            or len(set(values)) != len(values)):
        raise ValueError("Choose steps from the current cleanup preview.")
    return set(values)


class Runs:
    """Keep progress and the receipt for an accepted confirmation for a short retry window."""
    def __init__(self):
        self.lock = Lock()
        self.submissions = Lock()
        self.runs = {}
        self.receipts = {}
        self.active = None

    def submit(self, data, secret, resolve, execute):
        receipt = data.get("receipt")
        with self.submissions:
            if key := self.prior(receipt, data):
                return key
            plan = resolve(data)
            selected = plan.validate(secret, receipt, data.get("steps"), data.get("confirmed"))
            return self.start(plan, selected, data, execute)

    def prior(self, receipt, data):
        with self.lock:
            key = self.receipts.get(receipt) if isinstance(receipt, str) else None
            if key is None:
                return None
            run = self.runs[key]
            if data != run["request"]:
                raise ValueError("This preview was already used with different cleanup choices.")
            return key

    def start(self, plan, selected, data, execute):
        receipt = data["receipt"]
        with self.lock:
            if self.active:
                raise ValueError("Another task cleanup is already running.")
            now = time.monotonic()
            self.runs = {key: run for key, run in self.runs.items() if run["expires"] >= now}
            self.receipts = {receipt: key for receipt, key in self.receipts.items() if key in self.runs}
            key = secrets.token_hex(16)
            outcomes = {row["id"]: pending_outcome(row["id"]) for row in plan.body["steps"]}
            self.runs[key] = {"request": data, "steps": outcomes, "expires": now + RUN_SECONDS,
                              "finished": False, "error": None}
            self.active = key
            try:
                Thread(target=self.run, args=(key, plan, selected, execute),
                       daemon=True, name="hq-task-cleanup").start()
            except RuntimeError:
                self.active = None
                del self.runs[key]
                raise ValueError("HQ could not start the task cleanup.") from None
            self.receipts[receipt] = key
        return key

    def run(self, key, plan, selected, execute):
        def report(identifier, status, detail=None, holding_folder=None):
            with self.lock:
                self.runs[key]["steps"][identifier].update(status=status, detail=detail, holding_folder=holding_folder)

        error = None
        try:
            execute(key, plan, selected, report)
        except Exception as failure:
            error = str(failure) or type(failure).__name__
        finally:
            with self.lock:
                run = self.runs[key]
                run.update(finished=True, error=error, expires=time.monotonic() + RUN_SECONDS)
                for outcome in run["steps"].values():
                    if outcome["status"] in ("pending", "running"):
                        outcome.update(status="failed" if outcome["status"] == "running" else "skipped",
                                       detail="Cleanup stopped before this step completed.")
                self.active = None

    def status(self, key):
        with self.lock:
            run = self.runs.get(key)
            if run is None or run["expires"] < time.monotonic():
                raise ValueError("This cleanup result is no longer available.")
            return {"finished": run["finished"], "error": run["error"],
                    "steps": [dict(outcome) for outcome in run["steps"].values()]}


def step(identifier, kind, title, detail, reasons=(), *, confirmation=False):
    return {"id": identifier, "kind": kind, "title": title, "detail": detail,
            "reasons": list(reasons), "selected": not reasons,
            "available": not reasons or confirmation, "confirmation": confirmation}


def terminal_blocks(rex, session):
    blocks = rex("session.list_blocks", {"session_id": session})["blocks"]
    return [block for block in blocks if block.get("creator_name") == TERMINAL]


def terminal_process(rex, session, block):
    data = rex(f"{TERMINAL}.process", {"session_id": session, "block_id": block, "args": {}})
    if data.get("last_exit") is not None:
        return False, (), ()
    paths, pids = [], []
    for kind in ("foreground", "child"):
        process = data.get(kind) or {}
        cwd = process.get("cwd")
        if isinstance(cwd, str) and Path(cwd).is_absolute():
            paths.append(Path(cwd).resolve())
        pid = process.get("pid")
        if type(pid) is int and pid > 1:
            pids.append(pid)
    return True, tuple(dict.fromkeys(paths)), tuple(dict.fromkeys(pids))


def selected_window(selected, blocks, session, owners):
    """A pane with its own conversation belongs to that conversation."""
    window = selected.get("window_id")
    return [selected, *(block for block in blocks
                         if window and block.get("window_id") == window and block != selected
                         and (session, block["block_id"]) not in owners)]


def checkout_key(path):
    return sha256(os.fsencode(path)).hexdigest()[:32]


def preview(address, owner, owners, waits, review, rex, executable):
    sessions = rex("session.list", {})["sessions"]
    session = next((row for row in sessions if row["session_id"] == address[0]), None)
    if session is None:
        raise ValueError("This task is gone.")
    blocks = terminal_blocks(rex, address[0])
    selected = next((block for block in blocks if block["block_id"] == address[1]), None)
    if selected is None:
        raise ValueError("This terminal is gone.")
    panes = selected_window(selected, blocks, address[0], owners)
    if len(panes) > MAX_TERMINALS:
        raise ValueError("This task has too many terminals to inspect together.")

    def inspect(block):
        try:
            return terminal_process(rex, address[0], block["block_id"])
        except (OSError, ValueError):
            return True, (), ()

    with ThreadPoolExecutor(max_workers=6) as pool:
        processes = list(pool.map(inspect, panes))
    title = owner["title"] if owner else selected.get("label") or "Terminal"
    steps = []
    for pane in panes:
        if wait := waits.get(pane["block_id"]):
            steps.append(step("wait/" + wait["id"], "wait", "Clear waiting note", wait["note"]))
    labels = [pane.get("label") or "Terminal" for pane in panes]
    roots = task_processes(processes)
    detached, _ = detached_processes(roots)
    count = len(panes)
    title_stop = f"Stop {count} {'terminal' if count == 1 else 'terminals'}"
    if detached:
        count = len(detached)
        title_stop += f" and {count} detached {'process' if count == 1 else 'processes'}"
        labels.extend(process.name for process in detached)
    steps.append(step("stop", "stop", title_stop, " · ".join(labels)))
    body = {"title": title, "space": session.get("label") or "Space", "steps": steps,
            "panes": [pane["block_id"] for pane in panes], "notes": []}
    if any(running and not paths for running, paths, _ in processes):
        body["notes"].append("Rex could only verify some terminal folders. The other checkouts will be kept.")
    if detached and not can_signal_detached():
        body["notes"].append("This host can close the Rex panes but cannot safely stop their detached processes.")
    plan = Plan(address, owner["id"] if owner else None, body)
    plan.pids, plan.detached = roots, detached
    directories = {paths[0] for running, paths, _ in processes if running and paths and paths[0].is_dir()}
    checkouts = discover_checkouts(directories, executable, body["notes"], owner["pulls"] if owner else ())
    if checkouts:
        stopping = roots.keys() | {process.pid for process in detached}
        append_checkout_steps(plan, checkouts, stopping, sessions, address, review, rex, executable)
    if owner:
        steps.append(step("archive", "archive", "Archive this conversation",
                          f"Resume {owner['provider'].capitalize()} from Archive."))
    return plan


def archived_preview(address, owner, assigned, pulls, review, rex, executable):
    sessions = rex("session.list", {})["sessions"]
    session = next((row for row in sessions if row["session_id"] == address[0]), None)
    if session and any(block["block_id"] == address[1] for block in terminal_blocks(rex, address[0])):
        raise ValueError("Close the original Rex terminal before cleaning up its archived worktree.")
    body = {"title": owner["title"], "space": (session or {}).get("label") or "Archive",
            "steps": [], "panes": [], "notes": []}
    plan = Plan(address, owner["id"], body, archived_at=owner["archived_at"], worktree_stamp=owner["worktree_stamp"])
    root = Path(owner["checkout_root"] or "")
    if not owner["main_checkout"] or not plan.worktree_stamp or not root.is_absolute():
        body["notes"].append("HQ has no verified linked worktree for this archived conversation.")
        return plan
    if not root.is_dir():
        body["notes"].append("The recorded worktree is no longer at this folder.")
        return plan
    if assigned and assigned["agent"] != owner["id"]:
        body["notes"].append("HQ recorded that another conversation used this checkout later. Its folder and reviews will stay.")
        return plan
    if not assigned or not assigned["branch"]:
        body["notes"].append("HQ could not verify the branch assigned to this conversation. Its folder and reviews will stay.")
        return plan
    checkouts = discover_checkouts({root}, executable, body["notes"], pulls)
    checkout = checkouts.get(root)
    if (checkout is None or str(checkout.main) != owner["main_checkout"]
            or ":".join(map(str, checkout.identity[2])) != owner["checkout_identity"]
            or hq_git.worktree_stamp(root, checkout.git_dir) != plan.worktree_stamp):
        body["notes"].append("HQ could not verify the recorded worktree identity. Its folder and reviews will stay.")
        return plan
    if checkout.branch != assigned["branch"]:
        body["notes"].append("The worktree branch changed after this conversation used it. Its folder and reviews will stay.")
        return plan
    append_checkout_steps(plan, checkouts, (), sessions, address, review, rex, executable)
    return plan


def discover_checkouts(directories, executable, notes, pulls):
    if not directories:
        return {}
    checkouts = {}
    try:
        git = executable("git")
    except ValueError:
        notes.append("Git is unavailable on this Rex host.")
        return checkouts

    @cache
    def merged_pulls():
        return hq_cleanup_git.read_merged_pulls(executable, pulls)

    for directory in sorted(directories):
        try:
            if checkout := hq_cleanup_git.inspect_checkout(directory, git, merged_pulls if pulls else None):
                checkouts[checkout.root] = checkout
        except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
            notes.append(f"Could not inspect the checkout for {directory}.")
    return checkouts


def rex_worktree_users(sessions, excluded, roots, rex):
    sessions = [row["session_id"] for row in sessions]
    if len(sessions) > MAX_TERMINALS:
        return {}, False
    with ThreadPoolExecutor(max_workers=6) as pool:
        try:
            blocks = pool.map(lambda session: terminal_blocks(rex, session), sessions)
            terminals = {(session, block["block_id"]): block.get("window_id") or block["block_id"]
                         for session, items in zip(sessions, blocks, strict=True) for block in items
                         if (session, block["block_id"]) not in excluded}
        except (OSError, ValueError):
            return {}, False
        users = {root: set() for root in roots}
        if len(terminals) > MAX_TERMINALS:
            return users, False

        def inspect(address):
            try:
                return terminal_process(rex, *address)
            except (OSError, ValueError):
                return True, (), ()

        complete = True
        for address, (running, paths, _) in zip(terminals, pool.map(inspect, terminals), strict=True):
            if not running:
                continue
            complete &= bool(paths)
            for root in roots:
                if any(path.is_relative_to(root) for path in paths):
                    users[root].add((address[0], terminals[address]))
    return users, complete


def append_checkout_steps(plan, checkouts, selected_pids, sessions, address, review, rex, executable):
    excluded = {(address[0], block) for block in plan.body["panes"]}
    tab_users, rex_complete = rex_worktree_users(sessions, excluded, checkouts.keys(), rex)
    jobs, jobs_complete = background_folders(executable)
    registry_complete = True
    try:
        entries = local_reviews(review, executable)
    except (OSError, ValueError, TypeError, subprocess.SubprocessError):
        entries = []
        registry_complete = False
        plan.body["notes"].append("The local tuicr review registry could not be read.")
    for root, checkout in checkouts.items():
        hard = list(checkout.reasons)
        if users := tab_users.get(root):
            count = len(users)
            hard.append(f"Also open in {count} other Rex {'tab' if count == 1 else 'tabs'}.")
        pids, proc_complete = process_users(root, selected_pids)
        if pids:
            count = len(pids)
            hard.append(f"Still in use by {count} other {'process' if count == 1 else 'processes'}.")
        if count := sum(directory.is_relative_to(root) for directory in jobs):
            hard.append(f"Also in use by {count} Claude background {'job' if count == 1 else 'jobs'}.")
        if not rex_complete:
            hard.append("HQ could not verify the working folders of other Rex terminals.")
        if not registry_complete:
            hard.append("HQ could not verify the local tuicr reviews.")
        unknown = [] if proc_complete else ["Some local process folders could not be checked."]
        if not jobs_complete:
            unknown.append("The Claude background jobs could not be checked.")
        reasons = hard + unknown
        unrelated_review = False
        for entry in entries:
            if entry["checkout_root"] == str(root):
                if plan.archived_at is not None and entry["branch"].removeprefix("refs/heads/") != checkout.branch:
                    unrelated_review = True
                    continue
                identifier = "review/" + entry["slug"]
                plan.reviews[identifier] = entry
                plan.body["steps"].append(step(identifier, "review", "Remove local tuicr review",
                                               entry["title"], reasons, confirmation=bool(unknown and not hard)))
        detail = f"Branch {checkout.branch} will be kept." if checkout.branch else "Branches are kept."
        if checkout.merge:
            detail = f"GitHub merged {checkout.merge.key}. {detail}"
        if unrelated_review:
            hard.append("A local tuicr review at this checkout belongs to a different branch.")
            reasons = hard + unknown
        identifier = "worktree/" + checkout_key(root)
        plan.checkouts[identifier] = checkout
        plan.body["steps"].append(dict(step(identifier, "worktree", f"Remove {root}", detail, reasons,
                                            confirmation=bool(unknown and not hard)), worktree_folder=str(root)))


def local_reviews(review, executable):
    try:
        executable("tuicr-reviews")
    except ValueError:
        return []
    return hq_review.agent_rows(review.read_agent_registry(timeout=4))


def background_folders(executable):
    try:
        claude = executable("claude")
    except ValueError:
        return (), True
    jobs = hq_conversations.background_jobs(claude, hq_conversations.config_dir("claude"))
    if jobs is None:
        return (), False
    directories = []
    complete = True
    for job in jobs:
        if job["kind"] != "background":
            continue
        cwd = job["cwd"]
        if not isinstance(cwd, str) or "\x00" in cwd or not Path(cwd).is_absolute():
            complete = False
            continue
        try:
            directories.append(Path(cwd).resolve())
        except (OSError, RuntimeError):
            complete = False
    return directories, complete


def require_unused_checkout(roots, accept_incomplete_usage, rex, executable):
    sessions = rex("session.list", {})["sessions"]
    users, complete = rex_worktree_users(sessions, (), roots, rex)
    if not complete or any(users.values()):
        raise ValueError("Rex could not verify that the worktree is free. Git kept it.")
    jobs, complete = background_folders(executable)
    if any(directory.is_relative_to(root) for directory in jobs for root in roots):
        raise ValueError("A Claude background job still uses the worktree. Git kept it.")
    if not complete and not accept_incomplete_usage:
        raise ValueError("The Claude background jobs could not be checked. Git kept the worktree.")


def remove_checkout(expected, accept_incomplete_usage, review, rex, executable, *, pass_fds=(), parked=None, stamp=None):
    git = executable("git")
    current = hq_cleanup_git.require_unchanged_checkout(
        expected, git, "The worktree changed after the preview. Git kept it.", stamp=stamp,
    )
    if any(row["checkout_root"] == str(current.root) for row in local_reviews(review, executable)):
        raise ValueError("A local tuicr review still refers to this worktree. Git kept it.")

    def verify_usage(*roots):
        require_unused_checkout(roots, accept_incomplete_usage, rex, executable)

    verify_usage(current.root)
    deadline = time.monotonic() + 3
    while True:
        active, complete = process_users(current.root)
        if not active or time.monotonic() >= deadline:
            break
        time.sleep(.1)
    if active or not (complete or accept_incomplete_usage):
        raise ValueError("The worktree may still be in use. Git kept it.")
    retire_checkout(current, git, verify_usage, accept_incomplete_usage, pass_fds=pass_fds, notify_parked=parked,
                    stamp=stamp)


def retire_checkout(checkout, git, verify_usage, accept_incomplete_usage, *, pass_fds=(), notify_parked=None, stamp=None):
    # Git remove can silently delete ignored files. Move to a private sibling
    # first so new writes to the original path stay outside the deletion.
    slot = Path(mkdtemp(prefix=".rune-rex-cleanup-", dir=checkout.root.parent))
    parked = slot / "checkout"
    parked_checkout = replace(checkout, root=parked)
    command = hq_git.git_command(git, fixed_objects=True)

    def worktree(*args):
        hq_git.read_git(command, checkout.main, ["worktree", *args], 16 * 1024, 6, pass_fds=pass_fds)

    try:
        if notify_parked:
            notify_parked(parked)
        if stamp is not None and hq_git.worktree_stamp(checkout.root, checkout.git_dir) != stamp:
            raise ValueError("The recorded worktree identity changed before it could move.")
        if reasons := hq_cleanup_git.administrative_reasons(checkout.git_dir):
            raise ValueError(f"The worktree's Git state changed before the move. {' '.join(reasons)}")
        worktree("move", "--", str(checkout.root), str(parked))
        verify_usage(checkout.root, parked)
        hq_cleanup_git.require_unchanged_checkout(
            parked_checkout, git, "The worktree changed while it was closing.",
        )
        active, complete = process_users(parked)
        if active or not (complete or accept_incomplete_usage):
            raise ValueError("The worktree is still in use.")
        if reasons := hq_cleanup_git.administrative_reasons(checkout.git_dir):
            raise ValueError(f"The worktree's Git state changed before removal. {' '.join(reasons)}")
        # The ordinary Git command also guards against tracked or untracked changes.
        # Never send --force or a branch operation from this workflow.
        worktree("remove", "--", str(parked))
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as failure:
        if parked.exists():
            try:
                if checkout.root.exists():
                    raise ValueError("The original folder is occupied.")
                worktree("move", "--", str(parked), str(checkout.root))
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
                raise WorktreeHeld(failure, parked) from None
        raise ValueError(f"{failure} Check the worktree at {checkout.root}.") from None
    finally:
        # An interrupted Git command can leave the worktree inside this directory.
        # rmdir is intentionally safe to call for either outcome.
        try:
            slot.rmdir()
        except OSError:
            pass


def process_users(directory, excluding=()):
    """Find visible same-user processes and report whether any cwd reads were denied."""
    if sys.platform != "linux":
        return [], False
    uid = os.geteuid()
    matches = []
    complete = True
    for process in Path("/proc").iterdir():
        if not process.name.isdecimal():
            continue
        pid = int(process.name)
        if pid in excluding:
            continue
        try:
            if process.stat().st_uid != uid:
                continue
            path = os.readlink(process / "cwd").removesuffix(" (deleted)")
        except (FileNotFoundError, ProcessLookupError):
            # A process can exit between discovery and the cwd read.
            continue
        except PermissionError:
            complete = False
            continue
        if Path(path).is_relative_to(directory):
            matches.append(pid)
    return sorted(matches), complete


def process_start(pid):
    try:
        fields = (Path("/proc") / str(pid) / "stat").read_text().rpartition(") ")[2].split()
    except (FileNotFoundError, ProcessLookupError):
        return None
    # The command name can contain spaces and parentheses. Field 22 is start time.
    return fields[19] if len(fields) >= 20 and fields[0] not in ("Z", "X") else None


def task_processes(processes):
    if sys.platform != "linux":
        return {}
    pids = {pid for _, _, candidates in processes for pid in candidates}
    return {pid: start for pid in sorted(pids) if (start := process_start(pid)) is not None}


def owned_process(pid):
    try:
        process = Path("/proc") / str(pid)
        if process.stat().st_uid != os.geteuid():
            return None
        header, _, details = (process / "stat").read_text(errors="replace").rpartition(") ")
        fields = details.split()
        if len(fields) < 20 or fields[0] in ("Z", "X"):
            return None
        name = "".join(char if char.isprintable() else "?" for char in header.partition("(")[2])
        return TaskProcess(pid, int(fields[1]), int(fields[3]), fields[19], name or "Helper process")
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        return None


def detached_processes(roots):
    """Find descendants rooted at the same live processes Rex reported."""
    if not roots:
        return (), set()
    rows = {}
    children = {}
    for directory in Path("/proc").iterdir():
        if directory.name.isdecimal() and (process := owned_process(int(directory.name))):
            rows[process.pid] = process
            children.setdefault(process.parent, []).append(process)
    pending = [(rows[pid], rows[pid].session, 0)
               for pid, start in roots.items() if pid in rows and rows[pid].start == start]
    seen = {process.pid for process, _, _ in pending}
    detached = []
    while pending:
        process, terminal_session, depth = pending.pop()
        if depth and process.session != terminal_session:
            detached.append((-depth, process.pid, process))
        for child in children.get(process.pid, ()):
            if child.pid not in seen:
                seen.add(child.pid)
                pending.append((child, terminal_session, depth + 1))
    return tuple(process for _, _, process in sorted(detached)), seen


def can_signal_detached():
    return hasattr(os, "pidfd_open") and hasattr(signal, "pidfd_send_signal")


def stop_detached(roots, planned):
    current, related = detached_processes(roots)
    if os.getpid() in related:
        raise ValueError("This terminal is running HQ. Move HQ before closing the task.")
    if set(current) - set(planned):
        raise ValueError("The detached processes changed. Reopen the cleanup preview.")
    if not can_signal_detached():
        return
    for process in current:
        try:
            descriptor = os.pidfd_open(process.pid)
        except ProcessLookupError:
            continue
        try:
            if owned_process(process.pid) == process:
                signal.pidfd_send_signal(descriptor, signal.SIGTERM)
        except ProcessLookupError:
            continue
        finally:
            os.close(descriptor)


def wait_for_exit(pids):
    deadline = time.monotonic() + 3
    while any(process_start(pid) == start for pid, start in pids.items()):
        if time.monotonic() >= deadline:
            raise ValueError("Rex closed the panes, but one or more of their processes are still running.")
        time.sleep(.05)
