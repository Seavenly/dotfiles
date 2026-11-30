"""Resolve exact local provider conversations from transcripts and running jobs."""
from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import stat
import subprocess
from threading import Lock, Thread
from time import monotonic
from uuid import UUID

PROVIDER_CONFIG = {"claude": ("CLAUDE_CONFIG_DIR", ".claude"), "codex": ("CODEX_HOME", ".codex")}
UUID_BODY = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"
CODEX_ROLLOUT = re.compile(rf"rollout-.+-({UUID_BODY})(?:_{UUID_BODY})?\.jsonl\Z")
HEADER_BYTES = 512 * 1024
SCAN_SECONDS = 2
BACKGROUND_REFRESH = 4
BACKGROUND_OBSERVE = 12
BACKGROUND_FRESH = 16


@dataclass(frozen=True)
class Transcript:
    provider: str
    conversation: str
    config: Path
    directory: Path
    files: tuple[Path, ...]


@dataclass(frozen=True)
class Background:
    job: str
    directory: Path
    state: str | None = None


class BackgroundInventory:
    def __init__(self, read):
        self.read = read
        self.lock = Lock()
        self.jobs = ()
        self.updated = 0
        self.last_started = None
        self.reading = False

    def current(self, *, viewer):
        now = monotonic()
        interval = BACKGROUND_REFRESH if viewer else BACKGROUND_OBSERVE
        with self.lock:
            if not self.reading and (self.last_started is None or now - self.last_started >= interval):
                self.last_started = now
                self.reading = True
                try:
                    Thread(target=self.refresh, name="claude-background", daemon=True).start()
                except RuntimeError:
                    self.reading = False
            return self.jobs if now - self.updated <= BACKGROUND_FRESH else ()

    def refresh(self):
        jobs = None
        try:
            jobs = self.read()
        except (OSError, ValueError):
            pass
        finally:
            with self.lock:
                self.reading = False
                if jobs is not None:
                    self.jobs = jobs
                    self.updated = monotonic()


def migrate(db):
    query = "PRAGMA table_info(conversation_opens)"
    if "background_job" not in {row["name"] for row in db.execute(query)}:
        if not db.in_transaction:
            db.execute("BEGIN IMMEDIATE")
        if "background_job" not in {row["name"] for row in db.execute(query)}:
            db.execute("ALTER TABLE conversation_opens ADD COLUMN background_job TEXT")


def background_jobs(program, config):
    try:
        result = subprocess.run([program, "agents", "--json"], cwd=Path.home(),
                                env=dict(os.environ, CLAUDE_CONFIG_DIR=str(config)),
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, timeout=2)
        if result.returncode or len(result.stdout) > HEADER_BYTES:
            return None
        jobs = json.loads(result.stdout)
    except (OSError, subprocess.TimeoutExpired, ValueError, RecursionError):
        return None
    if not isinstance(jobs, list):
        return None
    return tuple({key: job.get(key) for key in ("id", "cwd", "sessionId", "kind", "state")}
                 for job in jobs if isinstance(job, dict))


def background(jobs, conversation):
    matches = [job for job in jobs if job.get("sessionId") == conversation]
    if not matches:
        return None
    if len(matches) != 1:
        raise ValueError("More than one Claude background job has this conversation ID.")
    match = matches[0]
    job, cwd = match.get("id"), match.get("cwd")
    if (match.get("kind") != "background" or not isinstance(job, str)
            or not re.fullmatch(r"[a-z0-9]{8}", job)
            or sum(record.get("id") == job for record in jobs) != 1
            or not isinstance(cwd, str) or "\x00" in cwd or not Path(cwd).is_absolute()):
        raise ValueError("The exact Claude background job could not be verified.")
    state = match.get("state")
    return Background(job, Path(cwd), state if state in ("working", "blocked", "idle") else None)


@dataclass(frozen=True)
class Live:
    pid: int
    session: str | None
    block: str | None


def exact_uuid(value):
    try:
        if not isinstance(value, str) or not re.fullmatch(UUID_BODY, value):
            raise ValueError
        return str(UUID(value))
    except ValueError as error:
        raise ValueError("Use the full conversation ID from the brief.") from error


def config_dir(provider, environment=None):
    environment = os.environ if environment is None else environment
    key, default = PROVIDER_CONFIG[provider]
    home = Path(environment.get("HOME") or Path.home())
    return Path(environment.get(key) or home / default).resolve()


def children(path, deadline):
    try:
        with os.scandir(path) as entries:
            for entry in entries:
                if monotonic() > deadline:
                    raise ValueError("The conversation lookup took too long. Try again.")
                yield entry
    except (FileNotFoundError, NotADirectoryError):
        return


def dates(path, deadline, levels=3):
    if not levels:
        yield path
        return
    for entry in children(path, deadline):
        if entry.name.isascii() and entry.name.isdecimal() and entry.is_dir(follow_symlinks=False):
            yield from dates(Path(entry.path), deadline, levels - 1)


def candidate_paths(provider, config, conversation, deadline):
    if provider == "claude":
        for project in children(config / "projects", deadline):
            if project.is_dir(follow_symlinks=False):
                yield Path(project.path) / f"{conversation}.jsonl"
        return
    for folder in dates(config / "sessions", deadline):
        for entry in children(folder, deadline):
            match = CODEX_ROLLOUT.fullmatch(entry.name)
            if match and match[1] == conversation:
                yield Path(entry.path)


def transcript_directory(path, provider, conversation):
    # O_NOFOLLOW and O_NONBLOCK also guard a file replaced after enumeration.
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except (FileNotFoundError, NotADirectoryError):
        return None
    except OSError as error:
        raise ValueError("The matching transcript could not be opened as a local file.") from error
    with os.fdopen(descriptor, "rb") as handle:
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            raise ValueError("The matching transcript is not a regular file.")
        limit = HEADER_BYTES
        while limit:
            raw = handle.readline(limit + 1)
            limit -= len(raw)
            if not raw or limit < 0 or not raw.endswith(b"\n"):
                break
            try:
                item = json.loads(raw)
            except (ValueError, RecursionError):
                continue
            if not isinstance(item, dict):
                continue
            if provider == "codex":
                if item.get("type") != "session_meta":
                    continue
                metadata = item.get("payload")
                if not isinstance(metadata, dict) or metadata.get("id") != conversation:
                    break
                cwd = metadata.get("cwd")
            else:
                if item.get("sessionId") != conversation or item.get("isSidechain"):
                    continue
                cwd = item.get("cwd")
            if isinstance(cwd, str) and "\x00" not in cwd and Path(cwd).is_absolute():
                return Path(cwd)
            if provider == "codex":
                break
    return None


def match_transcript(provider, config, conversation, deadline):
    paths = {}
    for path in candidate_paths(provider, config, conversation, deadline):
        directory = transcript_directory(path, provider, conversation)
        if directory is not None:
            paths[path] = directory
    directories = set(paths.values())
    if len(directories) > 1:
        raise ValueError("The transcript has conflicting original folders.")
    if paths:
        return Transcript(provider, conversation, config, directories.pop(), tuple(paths))
    return None


def find(conversation):
    conversation = exact_uuid(conversation)
    deadline = monotonic() + SCAN_SECONDS
    matches = []
    for provider in PROVIDER_CONFIG:
        config = config_dir(provider)
        match = match_transcript(provider, config, conversation, deadline)
        if match is not None:
            matches.append(match)
    if len(matches) > 1:
        raise ValueError("Both providers have this conversation ID. Open it from the provider directly.")
    return matches[0] if matches else None


def recheck(provider, config, conversation, directory):
    verified = match_transcript(provider, config, conversation, monotonic() + SCAN_SECONDS)
    if verified is None or verified.directory != directory:
        raise ValueError("The source transcript changed before the resume started.")
    return verified


def archived_transcript(provider, config, conversation, directory):
    match = match_transcript(provider, config, conversation, monotonic() + SCAN_SECONDS)
    # Legacy archive entries may have no saved transcript. Still check for
    # provider processes whose identity cannot be ruled out.
    return match or Transcript(provider, conversation, config, Path(directory), ())


def provider_process(process, provider):
    try:
        name = (process / "comm").read_text().strip()
        if name == provider:
            return True
        binary = Path(os.readlink(process / "exe")).name
        return binary == provider or (
            provider == "codex"
            and (binary.startswith("codex-x86_64-") or binary.startswith("codex-aarch64-"))
        )
    except (FileNotFoundError, ProcessLookupError, PermissionError, UnicodeError):
        return False


def process_environment(process, provider):
    keys = {"HOME", "REX_SESSION", "REX_BLOCK", PROVIDER_CONFIG[provider][0]}
    with (process / "environ").open("rb") as handle:
        raw = handle.read(HEADER_BYTES + 1)
    if len(raw) > HEADER_BYTES:
        raise ValueError("The provider process environment is too large to verify.")
    result = {}
    for field in raw.split(b"\x00"):
        key, sep, value = field.partition(b"=")
        if sep and (name := os.fsdecode(key)) in keys:
            result[name] = os.fsdecode(value)
    return result


def open_files(process, deadline):
    for entry in children(process / "fd", deadline):
        try:
            target = os.readlink(entry.path).removesuffix(" (deleted)")
        except (FileNotFoundError, ProcessLookupError):
            continue
        if target.startswith("/") and target.endswith(".jsonl"):
            yield Path(target)


def process_arguments(process):
    with (process / "cmdline").open("rb") as handle:
        raw = handle.read(HEADER_BYTES + 1)
    return raw.split(b"\x00") if len(raw) <= HEADER_BYTES else None


def process_terminal(pid):
    stat = (Path("/proc") / str(pid) / "stat").read_bytes().rpartition(b") ")[2].split()
    parent, group, _session, tty, foreground = map(int, stat[1:6])
    return parent, group, tty, foreground


def foreground_descendant(pid, terminal_pids):
    """A provider launched through HQ can share the wrapper's foreground process group."""
    try:
        parent, group, tty, foreground = process_terminal(pid)
        if not tty or group != foreground:
            return False
        for _ in range(12):
            ancestor = parent
            if ancestor <= 1:
                return False
            parent, _, ancestor_tty, _ = process_terminal(ancestor)
            if ancestor_tty != tty:
                return False
            if ancestor in terminal_pids:
                return True
    except (OSError, ValueError):
        return False
    return False


def codex_other_thread(process, transcript, files):
    arguments = process_arguments(process)
    if arguments is None:
        return False
    if b"app-server" in arguments or any(transcript.conversation.encode() in arg for arg in arguments):
        return False
    return any(
        path.is_relative_to(transcript.config / "sessions")
        and (other := CODEX_ROLLOUT.fullmatch(path.name))
        and other[1] != transcript.conversation
        for path in files
    )


def other_background_viewer(arguments, jobs, transcript):
    if len(arguments) not in (3, 4) or arguments[-2] != b"attach" or Path(
        os.fsdecode(arguments[-3])
    ).name != "claude":
        return False
    job = os.fsdecode(arguments[-1])
    for record in jobs:
        if record.get("id") == job:
            try:
                conversation = exact_uuid(record.get("sessionId"))
                return (conversation != transcript.conversation
                        and background(jobs, conversation) is not None)
            except ValueError:
                return False
    return False


def is_claude_inventory_read(arguments):
    if not arguments:
        return False
    command = arguments[:-1] if arguments[-1] == b"" else arguments
    return (len(command) in (3, 4) and command[-2:] == [b"agents", b"--json"]
            and Path(os.fsdecode(command[-3])).name == "claude")


def claude_other_thread(arguments, transcript, files, jobs):
    if not arguments or b"--fork-session" in arguments:
        return False
    if other_background_viewer([arg for arg in arguments if arg], jobs, transcript):
        return True
    projects = transcript.config / "projects"
    candidates = {path for path in files if path.parent.parent == projects
                  and re.fullmatch(UUID_BODY, path.stem)}
    if len(candidates) != 1:
        return False
    path = next(iter(candidates))
    other = path.stem
    if other == transcript.conversation:
        return False
    resumes = []
    for index, argument in enumerate(arguments):
        if argument == b"--":
            break
        flag, inline, value = argument.partition(b"=")
        if flag in (b"-r", b"--resume"):
            resumes.append(value if inline else next(iter(arguments[index + 1:index + 2]), b""))
    return resumes == [other.encode()] and transcript_directory(path, "claude", other) is not None


def live(transcript, background=(), *, deadline=None):
    """Open-file evidence proves the same thread. Unknown matching processes fence a new one."""
    proc = Path("/proc")
    if not (proc / "self" / "environ").is_file():
        raise ValueError("This Rex host cannot verify whether an untracked conversation is already running.")
    matches = []
    unclear = []
    scan_deadline = monotonic() + SCAN_SECONDS
    deadline = scan_deadline if deadline is None else min(deadline, scan_deadline)
    for entry in children(proc, deadline):
        if not entry.name.isascii() or not entry.name.isdecimal():
            continue
        process = Path(entry.path)
        try:
            if entry.stat().st_uid != os.getuid() or not provider_process(process, transcript.provider):
                continue
            env = process_environment(process, transcript.provider)
            if config_dir(transcript.provider, env) != transcript.config:
                continue
            address = (env.get("REX_SESSION"), env.get("REX_BLOCK"))
            live_process = Live(int(entry.name), *address)
            arguments = None
            if transcript.provider == "claude":
                try:
                    arguments = process_arguments(process)
                except PermissionError:
                    pass
                if is_claude_inventory_read(arguments):
                    continue  # The inventory can read transcripts without owning a conversation.
            files = tuple(open_files(process, deadline))
            if any(path in transcript.files for path in files):
                matches.append(live_process)
            else:
                different = (claude_other_thread(arguments, transcript, files, background)
                             if transcript.provider == "claude"
                             else codex_other_thread(process, transcript, files))
                if not different:
                    unclear.append(live_process)
        except (FileNotFoundError, ProcessLookupError):
            continue
        except PermissionError:
            unclear.append(Live(int(entry.name), None, None))
    return matches, unclear
