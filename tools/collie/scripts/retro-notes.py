#!/usr/bin/env python3
"""Read or save decisions from an explicitly requested Collie retrospective."""

import argparse
from datetime import date
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile

from collie_state import profile_directory, profile_name


MAX_BYTES = 48 * 1024
NOTE = re.compile(r"(\d{4}-\d{2}-\d{2})(?:-([0-9]{2}))?\.md\Z")
CHOICES = {"build", "defer", "decline", "unselected"}
COSTS = {"small", "medium", "large"}


def iso_day(value):
    parsed = date.fromisoformat(value)
    if parsed.isoformat() != value:
        raise ValueError("Use full calendar dates in the review window.")
    return parsed


def field(value, name, limit):
    text = value.get(name)
    if not isinstance(text, str) or not text.strip() or len(text) > limit or any(
        ord(character) < 32 or 127 <= ord(character) <= 159 for character in text
    ):
        raise ValueError(f"Each {name} needs one nonempty line of at most {limit} characters.")
    return text.strip()


def render(document):
    if not isinstance(document, dict) or not isinstance(document.get("window"), dict):
        raise ValueError("Provide a review window and its suggestions.")
    window = document["window"]
    start, end = (iso_day(field(window, key, 10)) for key in ("start", "end"))
    if end < start or end > date.today() or (end - start).days >= 30:
        raise ValueError("Use a review window of up to 30 days ending today or earlier.")
    suggestions = document.get("suggestions")
    if not isinstance(suggestions, list) or not 1 <= len(suggestions) <= 7:
        raise ValueError("Record between one and seven suggestions.")
    lines = ["# Collie retrospective", "", f"Journal window {start} to {end}"]
    identifiers = set()
    explicit = False
    for suggestion in suggestions:
        if not isinstance(suggestion, dict):
            raise ValueError("Each suggestion needs an ID, summary, evidence, cost and choice.")
        key = field(suggestion, "id", 60)
        what = field(suggestion, "what", 240)
        evidence = field(suggestion, "evidence", 900)
        cost = field(suggestion, "cost", 12)
        choice = field(suggestion, "choice", 12)
        if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", key) or key in identifiers:
            raise ValueError("Each suggestion needs a unique lowercase ID with words separated by hyphens.")
        if cost not in COSTS or choice not in CHOICES:
            raise ValueError("Use small, medium or large for cost, and build, defer, decline or unselected for choice.")
        identifiers.add(key)
        explicit |= choice != "unselected"
        lines += ["", f"## {what}", "", f"- ID `{key}`",
                  f"- Evidence {evidence}", f"- Cost {cost}", f"- Choice **{choice}**"]
    if not explicit:
        raise ValueError("Record at least one explicit user choice.")
    return ("\n".join(lines) + "\n").encode("utf-8")


def content(path):
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        return None
    with os.fdopen(descriptor, "rb") as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > MAX_BYTES:
            return None
        data = handle.read(MAX_BYTES + 1)
    return data if len(data) <= MAX_BYTES else None


def recent(directory):
    if not directory.is_dir():
        return []
    notes = []
    for path in directory.iterdir():
        if match := NOTE.fullmatch(path.name):
            try:
                day = iso_day(match[1])
            except ValueError:
                continue
            notes.append((day, int(match[2] or 1), path))
    result = []
    for _, _, path in sorted(notes, reverse=True):
        contents = content(path)
        if contents is None:
            continue
        try:
            text = contents.decode("utf-8")
        except UnicodeDecodeError:
            continue
        result.append(text)
        if len(result) == 2:
            break
    return result


def save(directory, data):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    descriptor, name = tempfile.mkstemp(prefix=".collie-retro-", dir=directory)
    scratch = Path(name)
    try:
        with os.fdopen(descriptor, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        day = date.today().isoformat()
        for index in range(1, 100):
            filename = f"{day}.md" if index == 1 else f"{day}-{index:02}.md"
            path = directory / filename
            try:
                os.link(scratch, path, follow_symlinks=False)
            except FileExistsError:
                if content(path) == data:
                    return path
            else:
                return path
        raise ValueError("This profile already has 99 retrospective notes for today.")
    finally:
        scratch.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("recent", "save"))
    location = parser.add_mutually_exclusive_group()
    location.add_argument("--profile", type=profile_name, help="Use a named Collie profile")
    location.add_argument("--dir", type=Path, help="Use a specific retrospective directory")
    args = parser.parse_args()
    directory = args.dir or profile_directory(args.profile) / "retros"
    try:
        if args.command == "recent":
            notes = recent(directory)
            print("\n---\n\n".join(notes) if notes else "No saved retrospectives.", end="\n")
        else:
            raw = sys.stdin.buffer.read(MAX_BYTES + 1)
            if len(raw) > MAX_BYTES:
                raise ValueError("The retrospective is too large.")
            print(save(directory, render(json.loads(raw))))
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
