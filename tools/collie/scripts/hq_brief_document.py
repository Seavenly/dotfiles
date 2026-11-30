"""Validate and atomically publish the version 1 Today brief format."""

from datetime import datetime, time, timedelta
import json
import os
import re
from uuid import UUID, uuid4

import hq_today
from hq_review import coordinate

STAMP = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:\d{2})")
ISSUE_KEY = re.compile(r"[A-Z][A-Z0-9_]+-\d+")
WEB_KINDS = {"jira", "slack", "meeting", "doc", "url"}


def fields(value, path, required, optional=()):
    if not isinstance(value, dict):
        raise ValueError(f"{path} must be an object.")
    for name in required:
        if name not in value:
            raise ValueError(f"{path} is missing {name}.")
    extras = value.keys() - set(required) - set(optional)
    if extras:
        raise ValueError(f"{path} has an unknown field: {min(extras)}.")
    return value


def line(value, path, limit=600, empty=False):
    if (not isinstance(value, str) or len(value) > limit
            or (not empty and not value.strip())
            or any(not char.isprintable() or char == "—" for char in value)):
        raise ValueError(f"{path} must be one line of up to {limit} characters using plain hyphens.")
    return value


def timestamp(value, path):
    if isinstance(value, str) and STAMP.fullmatch(value):
        try:
            return datetime.fromisoformat(value.replace("Z", "+00:00"))
        except ValueError:
            pass
    raise ValueError(f"{path} must be an ISO datetime with a timezone offset.")


def array(value, path, limit):
    if not isinstance(value, list) or len(value) > limit:
        raise ValueError(f"{path} must be an array of up to {limit} entries.")
    for index, item in enumerate(value):
        yield item, f"{path}[{index}]"


def url(value, path):
    if hq_today.normalize_url(value) is None:
        raise ValueError(f"{path} must be an HTTP or HTTPS link.")


def references(value, path):
    for ref, location in array(value, path, 8):
        fields(ref, location, ("kind", "label"), ("url", "session_id", "session_name", "repo", "number", "key"))
        kind = ref["kind"]
        if kind not in ("session", "pr", *WEB_KINDS):
            raise ValueError(f"{location}.kind is unavailable.")
        required = {
            "session": ("session_id",), "pr": ("repo", "number"), "jira": ("url", "key"),
        }.get(kind, ("url",))
        optional = ("session_name",) if kind == "session" else ("url",) if kind == "pr" else ()
        fields(ref, location, ("kind", "label", *required), optional)
        line(ref["label"], location + ".label", 80)
        if "url" in ref:
            url(ref["url"], location + ".url")
        if kind == "session":
            try:
                value = ref["session_id"]
                valid = isinstance(value, str) and str(UUID(value)) == value
            except ValueError:
                valid = False
            if not valid:
                raise ValueError(f"{location}.session_id must be a full lowercase UUID.")
            if "session_name" in ref:
                line(ref["session_name"], location + ".session_name", 80)
        elif kind == "pr":
            if not isinstance(ref["repo"], str) or type(ref["number"]) is not int:
                raise ValueError(f"{location} needs a repository and a pull request number.")
            try:
                coordinate(f'{ref["repo"]}#{ref["number"]}')
            except ValueError as error:
                raise ValueError(f"{location} needs an owner/repository and positive pull request number.") from error
        elif kind == "jira" and (not isinstance(ref["key"], str) or not ISSUE_KEY.fullmatch(ref["key"])):
            raise ValueError(f"{location}.key must be a Jira issue key.")


def rows(value, path):
    for row, location in array(value, path, 40):
        fields(row, location, ("title", "text", "refs"))
        line(row["title"], location + ".title", 80)
        line(row["text"], location + ".text")
        references(row["refs"], location + ".refs")


def validate(raw, day):
    hq_today.make_date(day)
    fields(raw, "$", ("version", "date", "window", "generated_at", "did", "outlook", "items"), ("sources_note",))
    if type(raw["version"]) is not int or raw["version"] != 1:
        raise ValueError("$.version must be 1.")
    if raw["date"] != day:
        raise ValueError("$.date must match the brief's date.")
    window = fields(raw["window"], "$.window", ("from", "to"))
    if timestamp(window["from"], "$.window.from") >= timestamp(window["to"], "$.window.to"):
        raise ValueError("$.window.from must be before $.window.to.")
    timestamp(raw["generated_at"], "$.generated_at")
    if "sources_note" in raw:
        line(raw["sources_note"], "$.sources_note", empty=True)
    rows(raw["did"], "$.did")
    outlook = fields(raw["outlook"], "$.outlook", ("meetings", "next"))
    rows(outlook["next"], "$.outlook.next")
    for meeting, path in array(outlook["meetings"], "$.outlook.meetings", 40):
        fields(meeting, path, ("at", "title"), ("note", "url"))
        timestamp(meeting["at"], path + ".at")
        line(meeting["title"], path + ".title", 80)
        if "note" in meeting:
            line(meeting["note"], path + ".note")
        if "url" in meeting:
            url(meeting["url"], path + ".url")
    unique_actions = {}
    for item, path in array(raw["items"], "$.items", 60):
        fields(item, path, ("tag", "text", "source", "refs"))
        if item["tag"] not in ("mine", "waiting", "fyi"):
            raise ValueError(f"{path}.tag must be mine, waiting, or fyi.")
        key = " ".join(line(item["text"], path + ".text").casefold().split())
        if key in unique_actions:
            raise ValueError(f"{path}.text repeats {unique_actions[key]}; triage keys items by their text.")
        unique_actions[key] = path + ".text"
        line(item["source"], path + ".source", 80)
        references(item["refs"], path + ".refs")


def unique_fields(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"The JSON brief repeats the field {key!r}.")
        result[key] = value
    return result


def checked(file, day):
    source = hq_today.read_file(file, hq_today.LIMIT)
    try:
        document = json.loads(source, object_pairs_hook=unique_fields)
    except (json.JSONDecodeError, RecursionError) as error:
        raise ValueError(f"Invalid brief JSON: {error}") from error
    validate(document, day)
    return source


def example(day):
    day = hq_today.make_date(day)
    start = datetime.combine(day, time(8)).astimezone()
    previous = datetime.combine(day - timedelta(days=3 if day.weekday() == 0 else 1), time(8)).astimezone()
    return {
        "version": 1, "date": day.isoformat(),
        "window": {"from": previous.isoformat(), "to": start.isoformat()},
        "generated_at": start.isoformat(),
        "did": [{"title": "Cache rollout review", "text": "The rollout plan is ready.",
                 "refs": [{"kind": "pr", "label": "Cache plan", "repo": "example/service", "number": 42}]}],
        "outlook": {"meetings": [], "next": []},
        "items": [{"tag": "mine", "text": "Confirm the rollout window", "source": "standup", "refs": []}],
        "sources_note": "",
    }


def write_document(root, day, contents):
    with hq_today.notes_folder(root) as notes:
        try:
            os.mkdir("briefs", mode=0o700, dir_fd=notes)
        except FileExistsError:
            pass
    with hq_today.notes_folder(root, "briefs") as folder:
        temporary = f".collie-brief-{uuid4().hex}.tmp"
        fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=folder)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as file:
                file.write(contents)
                file.flush()
                os.fsync(file.fileno())
            os.replace(temporary, f"{day}.json", src_dir_fd=folder, dst_dir_fd=folder)
            os.fsync(folder)
        finally:
            try:
                os.unlink(temporary, dir_fd=folder)
            except FileNotFoundError:
                pass
