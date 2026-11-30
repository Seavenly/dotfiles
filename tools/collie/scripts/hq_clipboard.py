"""Private, short-lived clipboard images shared with Rex terminals."""
import os
import re
import shutil
import stat
import threading
import time
from uuid import uuid4

MAX_IMAGE_BYTES = 16 * 1024 * 1024
STORAGE_BYTES = 64 * 1024 * 1024
DISK_RESERVE_BYTES = 64 * 1024 * 1024
MAX_FILES = 128
KEEP_SECONDS = 24 * 60 * 60


def validate_png(data):
    if (len(data) < 33 or len(data) > MAX_IMAGE_BYTES
            or data[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"):
        raise ValueError("Expected a PNG clipboard image under 16 MiB.")
    width = int.from_bytes(data[16:20], "big")
    height = int.from_bytes(data[20:24], "big")
    if not width or not height or width * height > 64 * 1024 * 1024:
        raise ValueError("The clipboard image dimensions are out of range.")


class Images:
    def __init__(self, root):
        self.path = root.absolute() / "clipboard-images"
        self.lock = threading.Lock()
        self.next_sweep = 0

    def check_folder(self):
        metadata = self.path.lstat()
        if (not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != os.getuid()
                or metadata.st_mode & 0o077):
            raise ValueError("The Rex clipboard image folder must be private.")

    def prune(self, now):
        count = size = 0
        for path in self.path.iterdir():
            # rune-image- files were written before the rename to Collie.
            if not re.fullmatch(r"(?:collie|rune)-image-[0-9a-f]{32}\.png", path.name):
                continue
            try:
                metadata = path.lstat()
                if not stat.S_ISREG(metadata.st_mode) or metadata.st_uid != os.getuid():
                    continue
                if metadata.st_mtime <= now - KEEP_SECONDS:
                    path.unlink()
                else:
                    count += 1
                    size += metadata.st_size
            except FileNotFoundError:
                continue
        return count, size

    def sweep(self):
        now = time.monotonic()
        if now < self.next_sweep or not self.lock.acquire(blocking=False):
            return
        try:
            self.next_sweep = now + 300
            self.check_folder()
            self.prune(time.time())
        except FileNotFoundError:
            pass
        finally:
            self.lock.release()

    def save(self, data):
        validate_png(data)
        with self.lock:
            self.path.mkdir(mode=0o700, exist_ok=True)
            self.check_folder()
            count, stored = self.prune(time.time())
            free = shutil.disk_usage(self.path).free
            if (count >= MAX_FILES or stored + len(data) > STORAGE_BYTES
                    or free - len(data) < DISK_RESERVE_BYTES):
                raise ValueError("The Rex clipboard image folder is out of space.")
            path = self.path / f"collie-image-{uuid4().hex}.png"
            descriptor = os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            try:
                with os.fdopen(descriptor, "wb") as file:
                    file.write(data)
            except OSError:
                path.unlink(missing_ok=True)
                raise
            return str(path)
