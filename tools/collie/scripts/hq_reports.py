"""Publish and find the static reports attached to Rex terminals."""

from html import escape
from hashlib import blake2s
import json
import os
from pathlib import Path
import secrets
import shutil
import stat
import tempfile
from urllib.parse import quote, urlencode

from hq_review import linked_coordinate
from hq_task_attention import lock, owner_id


def patch_link(pr, file, line, side, *, also=(), hunks=(), line_text=None, for_html=False):
    repository, number = linked_coordinate(pr)
    if number > 2147483647 or repository.rsplit("/", 1)[1] in (".", ".."):
        raise ValueError("Enter a valid GitHub pull request.")
    return patch_fragment({"pr": f"{repository}#{number}"}, file, line, side, line_text, for_html, also, hunks)


def worktree_link(root, scope, file, line, side, *, commits=None, also=(), hunks=(), line_text=None, for_html=False):
    if scope == "untracked" and (side == "old" or any(hunk[2] == "old" for hunk in hunks)):
        raise ValueError("An untracked file has only a new side.")
    checkout = str(root)
    if len(checkout.encode("utf-8")) > 2048 or any(
        ord(character) < 32 or 127 <= ord(character) <= 159 for character in checkout
    ):
        raise ValueError("Choose a checkout with a shorter path and no control characters.")
    query = {"root": checkout, "scope": scope}
    if commits is not None:
        query["base"], query["head"] = commits
    return patch_fragment(query, file, line, side, line_text, for_html, also, hunks)


def patch_fragment(query, file, line, side, line_text, for_html, also=(), hunks=()):
    paths = [file, *also, *(hunk[0] for hunk in hunks)]
    if any(not 1 <= len(path.encode("utf-8")) <= 1024
           or any(part in ("", ".", "..") for part in path.split("/"))
           or any(ord(character) < 32 or 127 <= ord(character) <= 159 for character in path)
           for path in paths):
        raise ValueError("Enter repository-relative file paths without control characters.")
    if len(paths) > 16 or len({file, *also}) != 1 + len(also):
        raise ValueError("Choose up to 16 patch references, without repeating a whole file.")
    validate_line(line, side, line_text)
    whole_files = set(also)
    if line is None:
        whole_files.add(file)
    seen = {(file, line, side or "new")}
    selections = []
    for path, number, hunk_side, text in hunks:
        if not number.isascii() or not number.isdecimal():
            raise ValueError("Enter a positive diff line number for each hunk.")
        number = int(number)
        validate_line(number, hunk_side, text or None)
        identity = (path, number, hunk_side)
        if path in whole_files or identity in seen:
            raise ValueError("Choose a distinct line in a file that is not already shown in full.")
        seen.add(identity)
        selections.append(json.dumps((path, number, hunk_side, text), ensure_ascii=False, separators=(",", ":")))

    query["file"] = file
    if also:
        query["also"] = also
    if line is not None:
        query["line"] = line
    if side is not None:
        query["side"] = side
    if line_text is not None:
        query["text"] = line_text
    if selections:
        query["hunk"] = selections
    fragment = "#collie-review?" + urlencode(query, doseq=True, quote_via=quote)
    if len(fragment) > 4097:
        raise ValueError("The patch reference is too long. Use a shorter line excerpt or file path.")
    return escape(fragment, quote=True) if for_html else fragment


def validate_line(line, side, line_text):
    if line is not None and not 1 <= line <= 4294967295:
        raise ValueError("Enter a positive diff line number.")
    if side is not None and (line is None or side not in ("old", "new")):
        raise ValueError("Specify a line number when choosing an old or new side.")
    if line_text is not None and (
        line is None or not line_text.strip() or len(line_text.encode("utf-8")) > 320
        or any(ord(character) < 32 and character != "\t" or 127 <= ord(character) <= 159
               for character in line_text)
    ):
        raise ValueError("Supply a line number and one nonempty code line of up to 320 bytes.")


def directory(root, db, address):
    with db:
        lock(db)
        agent = owner_id(db, address)
        db.execute("""
            INSERT INTO reports (id, session, block, agent) VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING
        """, (secrets.token_hex(24), *address, agent))
        report = db.execute("""
            SELECT id FROM active_reports WHERE session = ? AND block = ?
        """, address).fetchone()
    folder = root.resolve() / "reports" / report["id"]
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    if folder.resolve() != folder:
        raise ValueError("The task report directory must stay inside HQ storage.")
    return folder


def find(root, report, suffix):
    folder = root.resolve() / "reports" / report
    candidate = (folder / suffix).resolve(strict=True)
    if not candidate.is_relative_to(folder) or not candidate.is_file():
        raise FileNotFoundError
    return candidate


def file_revision(page):
    stamp = f"{page.st_dev}:{page.st_ino}:{page.st_size}:{page.st_mtime_ns}:{page.st_ctime_ns}"
    return blake2s(stamp.encode("ascii"), digest_size=12).hexdigest()


def ready(root, db, *, agent=None):
    owned = "WHERE agent = ?" if agent is not None else ""
    parameters = (agent,) if agent is not None else ()
    for row in db.execute(f"SELECT id, session, block FROM active_reports {owned} ORDER BY id", parameters):
        try:
            page = find(root, row["id"], "index.html").stat()
        except (OSError, ValueError, RuntimeError):
            continue
        # Metadata identifies an atomic replacement without reading the HTML on every poll.
        yield dict(row, modified=max(0, page.st_mtime_ns // 1_000_000),
                   revision=file_revision(page))


def publish(root, db, address, source):
    if source.suffix.casefold() not in (".html", ".htm"):
        raise ValueError("Choose an HTML file to publish.")
    fd = os.open(source, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as body:
        if not stat.S_ISREG(os.fstat(body.fileno()).st_mode):
            raise ValueError("The report must be a regular HTML file.")
        destination = directory(root, db, address) / "index.html"
        staging = destination.parent.parent / ".staging"
        staging.mkdir(mode=0o700, exist_ok=True)
        if staging.resolve() != staging:
            raise ValueError("The report staging directory must stay inside HQ storage.")
        fd, name = tempfile.mkstemp(dir=staging, prefix="page-")
        temporary = Path(name)
        try:
            with os.fdopen(fd, "wb") as output:
                shutil.copyfileobj(body, output)
                output.flush()
                os.fsync(output.fileno())
            os.replace(temporary, destination)
        finally:
            temporary.unlink(missing_ok=True)
    return destination.parent.name


def terminal_url(report_id):
    return f"collie://report/{report_id}"


def terminal_link(report_id):
    url = terminal_url(report_id)
    return f"\x1b]8;;{url}\x1b\\Open task report in Collie\x1b]8;;\x1b\\"
