#!/usr/bin/env python3
"""Loopback-only Collie release feed for the phone's SSH forward."""

from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re


VERSION = r"[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}"
PUBLIC = re.compile(
    rf"/(?:app/)?(?:index\.html|install-{VERSION}\.html|collie-android-latest\.json|"
    rf"collie-android-{VERSION}-arm64-v8a\.apk(?:\.gz)?)"
    rf"|/archive-[a-zA-Z0-9]+/collie-{VERSION}\.apk"
)


def byte_range(value, size):
    """Parse a single byte range. Ignore unsupported range units and multi-ranges."""
    match = re.fullmatch(r"bytes=([0-9]{0,19})-([0-9]{0,19})", value)
    if not match or not any(match.groups()):
        return None
    left, right = match.groups()
    start = int(left) if left else max(0, size - int(right))
    end = min(size, int(right) + 1) if left and right else size
    return start, end


class ReleaseHandler(SimpleHTTPRequestHandler):
    timeout = 30

    def send_head(self):
        path = self.path.partition("?")[0]
        if path == "/app":
            self.send_response(301)
            self.send_header("Location", "/app/")
            self.end_headers()
            return None
        if path in ("/", "/app/"):
            path += "index.html"
        # Never list the publisher's directory or expose lock files, staging
        # files and temporary rollback copies while replacing a release.
        file = Path(self.directory) / path[1:]
        if not PUBLIC.fullmatch(path) or file.parent.is_symlink() or file.is_symlink():
            self.send_error(404)
            return None
        try:
            stream = file.open("rb")
        except OSError:
            self.send_error(404)
            return None
        try:
            # Published files are immutable and atomically replaced. Measure
            # and serve the same open file even if a new release arrives.
            stat = os.fstat(stream.fileno())
            size = stat.st_size
            tag = f'"{stat.st_dev:x}-{stat.st_ino:x}-{stat.st_mtime_ns:x}-{size:x}"'
            apk = path.endswith((".apk", ".apk.gz"))
            part = None
            if apk and self.command == "GET" and self.headers.get("If-Range", tag) == tag:
                part = byte_range(self.headers.get("Range", ""), size)
            start, end = part or (0, size)
            if part and start >= end:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.send_header("Content-Length", "0")
                self.end_headers()
                stream.close()
                return None
            self.send_response(206 if part else 200)
            if part:
                self.send_header("Content-Range", f"bytes {start}-{end-1}/{size}")
            if apk:
                self.send_header("Accept-Ranges", "bytes")
                self.send_header("ETag", tag)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Type", self.guess_type(str(file)))
            self.send_header("Content-Length", str(end - start))
            self.send_header("Last-Modified", self.date_time_string(stat.st_mtime))
            self.end_headers()
            self.start, self.count = start, end - start
            return stream
        except BaseException:
            stream.close()
            raise

    def copyfile(self, source, outputfile):
        if self.count:
            try:
                self.connection.sendfile(source, offset=self.start, count=self.count)
            except (BrokenPipeError, ConnectionResetError, TimeoutError):
                pass  # The user cancelled or the SSH forward was interrupted.


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 18766), ReleaseHandler) as server:
        server.serve_forever()
