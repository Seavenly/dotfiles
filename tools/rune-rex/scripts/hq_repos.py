"""Discover existing project directories on the Rex host."""
import os
from pathlib import Path
import threading
import time

REFRESH = 600
SCAN_TIMEOUT = 15
MAX_ENTRIES = 20_000
MAX_REPOS = 640
SKIP = {"node_modules", "target", "vendor", "dist", "build", "__pycache__"}


def discover(root, home):
    deadline = time.monotonic() + SCAN_TIMEOUT
    roots = {path for path in (home / ".dotfiles", home / "notes") if path.is_dir()}
    pending = [(root, 0)]
    visited = 0
    while pending:
        current, depth = pending.pop()
        marker = current / ".git"
        if current != home and (marker.is_dir() or marker.is_file()):
            roots.add(current)
            if len(roots) == MAX_REPOS:
                return roots, "Repository scan reached its result limit."
            continue
        if depth == 3:
            continue
        try:
            with os.scandir(current) as entries:
                for entry in entries:
                    visited += 1
                    if visited > MAX_ENTRIES or time.monotonic() >= deadline:
                        return roots, "Repository scan reached its search limit."
                    if (entry.name.startswith(".") or entry.name in SKIP
                            or not entry.is_dir(follow_symlinks=False)):
                        continue
                    pending.append((Path(entry.path), depth + 1))
        except (FileNotFoundError, NotADirectoryError):
            continue
        except PermissionError:
            if depth == 0:
                raise
    return roots, None


def serializable_path(path):
    value = str(path)
    try:
        encoded = value.encode("utf-8")
    except UnicodeEncodeError:
        return None
    return value if len(encoded) <= 2048 else None


class Repositories:
    def __init__(self, root=None, home=None):
        self.home = Path(home) if home else Path.home()
        self.root = Path(root or os.environ.get("RUNE_REX_PROJECTS_DIR")
                         or os.environ.get("PROJECTS_DIR") or self.home / "dev").expanduser().absolute()
        self.paths = []
        self.warning = None
        self.at = None
        self.scanning = False
        self.lock = threading.Lock()
        self.ready = threading.Event()

    def current(self, force=False):
        with self.lock:
            freshness = 30 if self.warning else REFRESH
            if not self.scanning and (force or self.at is None or time.monotonic() - self.at >= freshness):
                self.scanning = True
                threading.Thread(target=self.refresh, name="hq-repo-scan", daemon=True).start()
            return {"paths": self.paths, "home": serializable_path(self.home),
                    "scanning": self.scanning, "warning": self.warning}

    def for_lookup(self):
        self.current()
        self.ready.wait(timeout=4)
        with self.lock:
            return self.paths, self.scanning

    def refresh(self):
        try:
            paths, warning = discover(self.root, self.home)
            paths = [value for path in sorted(paths, key=lambda path: (path.name.casefold(), str(path)))
                     if (value := serializable_path(path)) and path != self.home]
        except (OSError, ValueError):
            paths, warning = None, "Cannot scan the Rex host's projects directory."
        with self.lock:
            if paths is not None:
                self.paths = paths
            self.warning = warning
            self.at = time.monotonic()
            self.scanning = False
            self.ready.set()
