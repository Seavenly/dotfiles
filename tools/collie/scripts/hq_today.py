"""Read local notes and coordinate Today's triage decisions on the Rex host."""
from contextlib import contextmanager, nullcontext, suppress
from dataclasses import dataclass
from datetime import date, datetime, timedelta
from hashlib import sha256
from itertools import islice
import json
import os
from pathlib import Path
import re
import stat
import threading
from urllib.parse import urlsplit
from uuid import UUID

from hq_review import coordinate
import hq_legacy
import hq_notes_git
import hq_schema


DAY = re.compile(r"\d{4}-\d{2}-\d{2}")
DAY_FILE = re.compile(r"(\d{4}-\d{2}-\d{2})\.(?:json|md)")
CHECKBOX = re.compile(r"^\s*- \[([ xX])\]\s*(.*)")
DATE_PREFIX = re.compile(r"^(\d{4}-\d{2}(?:-\d{2})?)(?:\s+|$)")
TAG = re.compile(r"(?<!\w)#(mine|waiting|fyi)\b", re.I)
UPDATE = re.compile(r"(?:\*\*)?\bUpdate (\d{4}-\d{2}-\d{2})(?:/(\d{2}(?:-\d{2})?))?"
                    r"(?:\s+\([^)]*\))?(?:\*\*)?:?(?:\*\*)?\s*", re.I)
LINK = re.compile(r"\[\[([^\]]+)\]\]")
LIMIT = 1024 * 1024
MAX_TRIAGE = 7
MAX_ACTION_HISTORY = 20
UNDO_SECONDS = 600
INBOX_ID = re.compile(r"i[0-9a-f]{32}")
DONE_MARKER = re.compile(r"[ \t]\*\*Done \d{4}-\d{2}-\d{2}\.\*\*(?=[ \t]*$)")
NOTE_WRITES = threading.Lock()


def make_date(raw):
    if not isinstance(raw, str) or not DAY.fullmatch(raw):
        raise ValueError("Use a date as YYYY-MM-DD.")
    return date.fromisoformat(raw)


def read_file(path, limit, directory=None):
    flags = os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW
    with os.fdopen(os.open(path, flags, dir_fd=directory), "rb") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("Expected a regular notes file.")
        contents = stream.read(limit + 1)
    if len(contents) > limit:
        raise ValueError("This notes file is too large to display.")
    return contents.decode("utf-8")


def today_settings():
    try:
        options = json.loads(read_file(hq_legacy.config_directory() / "today.json", 65536))
    except FileNotFoundError:
        options = {}
    if not isinstance(options, dict):
        raise ValueError("Today settings must contain a JSON object.")
    return options


def notes_root(options=None):
    if options is None:
        options = today_settings()
    raw = options.get("notes_root") or os.environ.get("COLLIE_NOTES_DIR")
    if raw is None:
        return None
    if not isinstance(raw, str) or not raw:
        raise ValueError("Set notes_root to an absolute path on the Rex host.")
    root = Path(raw).expanduser()
    if not root.is_absolute():
        raise ValueError("Set notes_root to an absolute path on the Rex host.")
    if not root.is_dir():
        raise ValueError("The configured notes directory is unavailable on the Rex host.")
    return root.resolve()


@contextmanager
def notes_folder(root, *names):
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    folder = os.open(root, flags)
    try:
        for name in names:
            child = os.open(name, flags, dir_fd=folder)
            os.close(folder)
            folder = child
        yield folder
    finally:
        os.close(folder)


def line_text(raw, length):
    if not isinstance(raw, str):
        return ""
    return " ".join("".join(c for c in raw if c.isprintable() or c.isspace()).split())[:length]


def normalize_url(raw):
    if not isinstance(raw, str) or len(raw) > 2048 or any(c.isspace() or not c.isprintable() for c in raw):
        return None
    try:
        url = urlsplit(raw)
        if url.scheme in ("http", "https") and url.hostname and not url.username and not url.password:
            return raw
    except ValueError:
        pass
    return None


def references(raw, agents):
    result = []
    if not isinstance(raw, list):
        return result
    for ref in raw[:8]:
        if not isinstance(ref, dict):
            continue
        kind = ref.get("kind")
        label = line_text(ref.get("label"), 80)
        if not label:
            continue
        if kind == "session":
            try:
                identifier = str(UUID(ref.get("session_id", "")))
            except (ValueError, TypeError, AttributeError):
                continue
            result.append({"label": label, "kind": kind, "value": agents.get(identifier),
                           "conversation": identifier})
        elif kind == "pr":
            try:
                repo, number = coordinate(f'{ref.get("repo")}#{ref.get("number")}')
            except ValueError:
                continue
            result.append({"label": label, "kind": kind, "value": f"{repo}#{number}"})
        elif kind in ("jira", "slack", "meeting", "doc", "url"):
            url = normalize_url(ref.get("url"))
            if url:
                # Apps read kind strictly, so web links stay "url"; source names
                # what the link points at for the chip's label and colour.
                result.append({"label": label, "kind": "url", "value": url, "source": kind})
    return result


def identifier(kind, text):
    normalized = " ".join(text.casefold().split())
    return kind + sha256(normalized.encode()).hexdigest()[:32]


def entries(raw, agents, limit=50):
    if not isinstance(raw, list):
        return []
    output = []
    for row in raw[:limit]:
        if not isinstance(row, dict):
            continue
        title = line_text(row.get("title"), 80)
        body = line_text(row.get("text"), 600)
        if title or body:
            output.append({"title": title, "text": body, "refs": references(row.get("refs"), agents)})
    return output


def local_time(raw):
    if not isinstance(raw, str) or len(raw) > 64:
        return None
    try:
        dt = datetime.fromisoformat(raw)
        return dt.astimezone() if dt.tzinfo else None
    except (ValueError, OverflowError, OSError):
        return None


def time_label(raw):
    value = local_time(raw)
    return value.strftime("%H:%M") if value else ""


def span_label(raw):
    if not isinstance(raw, dict):
        return ""
    first, last = (local_time(raw.get(key)) for key in ("from", "to"))
    if first is None or last is None or first >= last:
        return ""
    return f"{first:%a %H:%M} to {last:%a %H:%M}"

def brief_data(raw, day, agents):
    if (not isinstance(raw, dict) or type(raw.get("version")) is not int
            or raw["version"] != 1 or raw.get("date") != day):
        raise ValueError("The JSON brief needs version 1 and a date matching its filename.")
    outlook = raw.get("outlook")
    if not isinstance(outlook, dict):
        outlook = {}
    meeting_data = outlook.get("meetings")
    meetings = []
    for meeting in meeting_data[:40] if isinstance(meeting_data, list) else []:
        if not isinstance(meeting, dict):
            continue
        title = line_text(meeting.get("title"), 80)
        when = local_time(meeting.get("at"))
        if title:
            label = "--:--"
            if when:
                label = when.strftime("%H:%M" if when.date().isoformat() == day else "%a %H:%M")
            url = normalize_url(meeting.get("url"))
            meetings.append({
                "title": f"{label}  {title}", "name": title, "clock": label,
                "at": int(when.timestamp()) if when else None,
                "text": line_text(meeting.get("note"), 600),
                "refs": [{"label": "event", "kind": "url", "value": url, "source": "meeting"}] if url else [],
            })
    meetings.sort(key=lambda entry: (entry["at"] is None, entry["at"] or 0))
    items = {}
    candidates = raw.get("items")
    for item in candidates[:60] if isinstance(candidates, list) else []:
        if not isinstance(item, dict):
            continue
        text = line_text(item.get("text"), 600)
        tag = item.get("tag")
        if not text or tag not in ("mine", "waiting", "fyi"):
            continue
        key = identifier("b", text)
        items.setdefault(key, {"id": key, "title": text, "text": "", "tag": tag, "reason": "",
                               "source": line_text(item.get("source"), 80),
                               "refs": references(item.get("refs"), agents)})
    return {
        "format": "json", "did": entries(raw.get("did"), agents), "meetings": meetings,
        "next": entries(outlook.get("next"), agents), "items": list(items.values()),
        "generated": time_label(raw.get("generated_at")),
        "window_label": span_label(raw.get("window")),
        "sources_note": line_text(raw.get("sources_note"), 600),
    }


def available_days(root, today):
    days = {today}
    try:
        with notes_folder(root, "briefs") as folder, os.scandir(folder) as files:
            for entry in files:
                match = DAY_FILE.fullmatch(entry.name)
                if match and entry.is_file(follow_symlinks=False):
                    try:
                        make_date(match[1])
                    except ValueError:
                        continue
                    days.add(match[1])
    except FileNotFoundError:
        pass
    return sorted(days)


def read_brief(root, day, agents):
    try:
        with notes_folder(root, "briefs") as folder:
            return read_brief_files(folder, day, agents)
    except FileNotFoundError:
        return {"format": "missing"}
    except (OSError, ValueError) as error:
        return {"format": "missing", "issue": f"Could not open the briefs folder. {error}"}


def read_brief_files(folder, day, agents):
    issue = None
    try:
        raw = read_file(day + ".json", LIMIT, folder)
        return brief_data(json.loads(raw), day, agents)
    except FileNotFoundError:
        pass
    except (OSError, ValueError, RecursionError) as error:
        detail = error.msg if isinstance(error, json.JSONDecodeError) else str(error)
        issue = f"Could not read the JSON brief. {detail}"
    try:
        markdown = read_file(day + ".md", LIMIT, folder)
        return {"format": "markdown", "markdown": markdown_text(markdown), "issue": issue}
    except FileNotFoundError:
        return {"format": "missing", "issue": issue}
    except (OSError, ValueError) as error:
        return {"format": "missing", "issue": issue or f"Could not read the Markdown brief. {error}"}


def markdown_text(raw):
    return "".join(c for c in raw[:100000] if c.isprintable() or c in "\n\t")


def plain(raw):
    return line_text(LINK.sub(lambda m: m[1].split("|")[-1].split("#")[0], raw)
                     .replace("**", "").replace("`", ""), 8192)


def optional_date(value):
    try:
        return date.fromisoformat(value if len(value) == 10 else value + "-01")
    except ValueError:
        return None


def span(days):
    if days < 14:
        return f"{days}d"
    if days < 60:
        return f"{round(days / 7)}w"
    return f"{round(days / 30)}mo"


@dataclass(frozen=True)
class Item:
    id: str
    tag: str
    title: str
    body: str
    line: int
    raised: date | None
    due: date | None
    source: str
    updates: tuple

    def view(self, reason=""):
        return {
            "id": self.id, "tag": self.tag, "title": self.title, "text": self.body,
            "reason": reason, "source": self.source, "line": self.line,
            "raised": self.raised.isoformat() if self.raised else None,
            "due": self.due.isoformat() if self.due else None,
            "updates": [{"date": day, "text": text} for day, text in self.updates[-20:]],
        }

    def ranking(self, today):
        if self.tag == "fyi":
            return None
        if self.due:
            remaining = (self.due - today).days
            if -14 <= remaining <= 2:
                if remaining < 0:
                    label = f"Overdue {-remaining}d"
                elif remaining == 0:
                    label = "Due today"
                elif remaining == 1:
                    label = "Due tomorrow"
                else:
                    label = f'Due {self.due.strftime("%a")}'
                return 0, remaining, label
        age = (today - self.raised).days if self.raised else 999
        if 0 <= age <= 3 and (not self.due or self.due <= today):
            return 1, age, "New"
        activity = [day for raw, _ in self.updates if (day := optional_date(raw))]
        if self.raised:
            activity.append(self.raised)
        quiet = (today - max(activity)).days if activity else 999
        if self.tag == "waiting" and quiet >= 5:
            return 2, -quiet, f"No update {span(quiet)}"
        if self.tag == "mine" and quiet >= 14:
            return 3, -quiet, f"Stale {span(quiet)}"
        return None


def extract_item(raw, number):
    text = raw
    marked = DATE_PREFIX.match(text)
    raised = optional_date(marked[1]) if marked else None
    if marked:
        text = text[marked.end():]
    found_tag = TAG.search(text)
    tag = found_tag[1].lower() if found_tag else "fyi"
    if found_tag:
        text = text[:found_tag.start()] + text[found_tag.end():]
    marks = list(UPDATE.finditer(text))
    updates = []
    for index, marker in enumerate(marks):
        later = marker[2]
        updated = marker[1]
        if later:
            updated = updated[:8] + later if len(later) == 2 else updated[:5] + later
        next_start = marks[index + 1].start() if index + 1 < len(marks) else len(text)
        updates.append((updated, plain(text[marker.end():next_start])))
    text = text[:marks[0].start()] if marks else text
    source = ""
    separators = list(re.finditer(r" (?:-|\u2014) (?=\[\[)", text))
    if separators:
        split = separators[-1].start()
        links = LINK.findall(text[split:])
        if links:
            source = line_text(links[0].split("|")[0], 180)
        text = text[:split]
    source_day = DATE_PREFIX.match(source + " ")
    origin = optional_date(source_day[1]) if source_day else None
    due = None
    if raised and origin and raised > origin:
        due, raised = raised, origin
    elif not raised:
        raised = origin
    display = plain(text)
    if not display:
        return None
    bold = re.match(r"^\s*\*\*(.+?)\*\*", text)
    if bold:
        title = plain(bold[1])
        body = plain(text[bold.end():])
    else:
        boundary = re.search(r"(?<=.{20})(?:: | - |; |\. )|(?<=.{40}), ", display)
        title = display[:boundary.start()] if boundary else display
        body = display[boundary.end():] if boundary else ""
    return Item(identifier("i", display), tag, title[:240], body[:4000], number,
                raised, due, source, tuple(updates))


def read_inbox_text(root):
    with notes_folder(root, "wiki") as folder:
        return read_file("inbox.md", LIMIT, folder)


def read_inbox_lines(root):
    return read_inbox_text(root).splitlines()


def parse_inbox(lines):
    found = {}
    heading = ""
    for number, raw in enumerate(lines, 1):
        if raw.startswith("## "):
            heading = raw[3:].strip().casefold()
        elif heading == "open" and (match := CHECKBOX.match(raw)) and match[1] == " ":
            item = extract_item(match[2], number)
            if item:
                found.setdefault(item.id, item)
    return found


def read_inbox(root):
    return parse_inbox(read_inbox_lines(root))


class InboxDocument:
    def __init__(self, text):
        self.lines = text.splitlines(keepends=True)
        self.ending = bool(text.endswith(("\n", "\r")))
        self.eol = next((ending for line in self.lines for ending in ("\r\n", "\n", "\r")
                         if line.endswith(ending)), "\n")

    def section(self, name, required=True):
        headings = [(index, line[3:].strip().casefold()) for index, line in enumerate(self.lines)
                    if line.startswith("## ")]
        starts = [index for index, heading in headings if heading == name]
        if not starts and not required:
            return None
        if len(starts) != 1:
            raise ValueError(f"wiki/inbox.md needs one ## {name.title()} section.")
        start = starts[0]
        end = next((index for index, _ in headings if index > start), len(self.lines))
        return range(start + 1, end)

    def insert(self, index, raw):
        if index and not self.lines[index - 1].endswith(("\n", "\r")):
            self.lines[index - 1] += self.eol
        if not raw.endswith(("\n", "\r")):
            raw += self.eol
        self.lines.insert(index, raw)

    def markdown(self):
        text = "".join(self.lines)
        if not self.ending:
            for ending in ("\r\n", "\n", "\r"):
                if text.endswith(ending):
                    return text[:-len(ending)]
        return text

    def open_items(self):
        for index in self.section("open"):
            match = CHECKBOX.match(self.lines[index])
            if match and match[1] == " " and (item := extract_item(match[2], index + 1)):
                yield index, item


def complete_inbox(content, item, day):
    document = InboxDocument(content)
    position = item["line"] - 1
    opened = document.section("open")
    if position not in opened:
        raise ValueError("That item is no longer open.")
    original = document.lines[position]
    match = CHECKBOX.match(original)
    if match is None or match[1] != " " or not (current := extract_item(match[2], position + 1)) or current.id != item["id"]:
        raise ValueError("That item is no longer open.")
    prior = document.lines[position - 1] if position > opened.start else None
    done_line = f"{original[:match.start(1)]}x{original[match.end(1):].rstrip()} **Done {day}.**"
    del document.lines[position]
    done = document.section("done", required=False)
    created = None
    if done is None:
        created = bool(document.lines and document.lines[-1].strip())
        if created:
            document.insert(len(document.lines), document.eol)
        document.insert(len(document.lines), "## Done")
        document.insert(len(document.lines), document.eol)
        done = document.section("done")
    destination = next((index for index in done if document.lines[index].strip()), done.stop)
    original_eol = original[len(original.rstrip("\r\n")):] or document.eol
    document.insert(destination, done_line + original_eol)
    return document.markdown(), {"original": original, "done": done_line,
                                 "previous": prior, "position": position, "created_done": created}


def reopen_inbox(content, item, edit):
    document = InboxDocument(content)
    done = document.section("done")
    matches = []
    for index in done:
        raw = document.lines[index]
        line = raw.rstrip("\r\n")
        checked = CHECKBOX.match(line)
        if not checked or checked[1] not in ("x", "X") or not (stamp := DONE_MARKER.search(checked[2])):
            continue
        start = checked.start(2) + stamp.start()
        end = checked.start(2) + stamp.end()
        without_stamp = line[:start] + line[end:]
        parsed = extract_item(without_stamp[checked.start(2):], index + 1)
        if parsed and parsed.id == item:
            reopened = without_stamp[:checked.start(1)] + " " + without_stamp[checked.end(1):]
            if line == edit["done"] or reopened == edit["original"].rstrip():
                reopened = edit["original"]
            else:
                reopened += raw[len(line):]
            matches.append((index, reopened, parsed.tag))
    if len(matches) != 1:
        raise ValueError("That exact item is no longer in the Done section.")
    index, reopened, tag = matches[0]
    del document.lines[index]
    header = done.start - 1
    if (edit.get("created_done") is not None and document.lines[header] == f"## Done{document.eol}"
            and document.lines[done.start:done.stop - 1] == [document.eol]):
        if edit["created_done"] and header > 0 and document.lines[header - 1] == document.eol:
            header -= 1
        del document.lines[header:done.stop - 1]
    opened = document.section("open")
    items = list(document.open_items())
    if any(row.id == item for _, row in items):
        raise ValueError("That item already appears in the Open section.")
    previous = edit["previous"]
    if previous is None:
        destination = opened.start
    elif (position := edit["position"] - 1) in opened and document.lines[position] == previous:
        destination = position + 1
    else:
        anchors = [index for index in opened if document.lines[index] == previous]
        if len(anchors) == 1:
            destination = anchors[0] + 1
        else:
            fallback = items[-1][0] if items else opened.start - 1
            destination = next((index for index, row in reversed(items) if row.tag == tag), fallback) + 1
    document.insert(destination, reopened)
    return document.markdown()


def inbox_link(ref):
    address = ref.get("value")
    if ref["kind"] == "pr" and address:
        repo, number = coordinate(address)
        address = f"https://github.com/{repo}/pull/{number}"
    if ref["kind"] not in ("pr", "url") or not (url := normalize_url(address)):
        return ""
    name = ref["label"].replace("[", "").replace("]", "")
    for character in "()<>":
        url = url.replace(character, f"%{ord(character):02X}")
    return f" [{name}]({url})" if name else ""


def keep_inbox(content, item, day):
    document = InboxDocument(content)
    opened = document.section("open")
    tags = ("mine", "waiting", "fyi")
    tag = item["tag"] if item["tag"] in tags else "fyi"
    title = item["title"].replace("\u2014", "-")
    source = (item["source"] or "brief").replace("\u2014", "-")
    new_line = f"- [ ] {day} #{tag} {title} ({source}; morning brief)"
    new_line += "".join(inbox_link(ref) for ref in item.get("refs", []))
    kept = extract_item(CHECKBOX.match(new_line)[2], 0)
    if kept is None:
        raise ValueError("The brief item has no text to keep.")
    items = list(document.open_items())
    if any(row.id == kept.id for _, row in items):
        raise ValueError("That item is already in the inbox.")
    if same := [index for index, row in items if row.tag == tag]:
        destination = same[-1] + 1
    elif items:
        destination = next((index for index, row in items if tags.index(row.tag) > tags.index(tag)),
                           items[-1][0] + 1)
    else:
        destination = next((index for index in opened if document.lines[index].strip()), opened.stop)
    document.insert(destination, new_line)
    return document.markdown(), {"kept": kept.id, "line": new_line}


def unkeep_inbox(content, edit):
    document = InboxDocument(content)
    items = [index for index, row in document.open_items() if row.id == edit["kept"]]
    if len(items) != 1 or document.lines[items[0]].rstrip("\r\n") != edit["line"]:
        raise ValueError("The kept item changed or is no longer unique in the inbox.")
    del document.lines[items[0]]
    return document.markdown()


def scope_for(root):
    return sha256(os.fsencode(root)).hexdigest()


@dataclass(frozen=True)
class NotesBranch:
    branch: str
    parent: str
    repository: tuple[int, int]
    scope: str


def notes_branch(root, scope):
    branch, parent = hq_notes_git.checkout(root)
    repository = hq_notes_git.repository_identity(root)
    key = json.dumps((scope, *repository, branch), ensure_ascii=True)
    return NotesBranch(branch, parent, repository, sha256(key.encode()).hexdigest())


def scoped_notes(scope, options=None):
    root = notes_root(options)
    if root is None or not isinstance(scope, str) or scope != scope_for(root):
        raise ValueError("The notes directory changed. Refresh Today before opening the source.")
    return root


def inbox_item(root, identifier):
    if not isinstance(identifier, str) or not INBOX_ID.fullmatch(identifier):
        raise ValueError("A valid inbox item is required.")
    lines = read_inbox_lines(root)
    item = parse_inbox(lines).get(identifier)
    if item is None:
        raise ValueError("This item is no longer in the inbox.")
    return lines, item


def linked_note(root, item):
    if not item.source:
        raise ValueError("This inbox item no longer has a source note.")
    page = item.source.partition("#")[0].strip()
    parts = page.split("/")
    if (len(parts) > 10 or "\\" in page or any(p in ("", ".", "..") for p in parts)):
        raise ValueError("This source link is outside the notes wiki.")
    file = parts[-1] if parts[-1].lower().endswith(".md") else parts[-1] + ".md"
    try:
        with notes_folder(root, "wiki", *parts[:-1]) as folder:
            contents = read_file(file, LIMIT, folder)
    except FileNotFoundError as error:
        raise ValueError("The linked source note is missing from the wiki.") from error
    return root.joinpath("wiki", *parts[:-1], file), contents


def source_note(identifier, scope, view="source"):
    root = scoped_notes(scope)
    if view not in ("source", "inbox"):
        raise ValueError("Choose the linked source or the inbox line.")
    lines, item = inbox_item(root, identifier)
    if view == "inbox":
        first = max(1, item.line - 4)
        return {"title": "wiki/inbox.md", "markdown": "",
                "inbox": {"first": first, "focus": item.line,
                          "lines": [line_text_raw(line) for line in lines[first - 1:item.line + 4]]}}
    _, contents = linked_note(root, item)
    return {"title": item.source, "markdown": markdown_text(contents)}


def editor_file(root, data):
    kind = data.get("kind")
    if kind == "brief":
        day = make_date(data.get("date")).isoformat()
        with notes_folder(root, "briefs") as folder:
            for suffix in ("json", "md"):
                name = f"{day}.{suffix}"
                try:
                    info = os.stat(name, dir_fd=folder, follow_symlinks=False)
                except FileNotFoundError:
                    continue
                if not stat.S_ISREG(info.st_mode):
                    raise ValueError("The requested brief is not a regular notes file.")
                return root / "briefs" / name, 1, f"Edit brief · {day}"
        raise ValueError("There is no brief file for that day.")
    if kind not in ("inbox", "linked"):
        raise ValueError("Choose an inbox item, its source note, or a brief.")
    _, item = inbox_item(root, data.get("item"))
    if kind == "inbox":
        return root / "wiki" / "inbox.md", item.line, "Edit inbox"
    path, _ = linked_note(root, item)
    return path, 1, f"Edit {path.name[:80]}"


def line_text_raw(line):
    body = "".join(char for char in line if char == "\t" or char.isprintable())
    return body if len(body) <= 4000 else body[:4000] + "…"


def ranked_slice(items, today, cap):
    if cap == 0:
        return []
    groups = [[], [], [], []]
    for item in items:
        rank = item.ranking(today)
        if rank:
            index, score, _ = rank
            groups[index].append((score, item.line, item.id))
    for group in groups:
        group.sort()
    chosen = [[] for _ in groups]
    for index in (2, 3):
        if cap and groups[index]:
            chosen[index].append(groups[index].pop(0))
            cap -= 1
    for index in (0, 1):
        chosen[index].extend(groups[index][:cap])
        cap -= len(chosen[index])
    distributed = 0
    for index, size in ((2, (cap + 1) // 2), (3, cap // 2)):
        extra = groups[index][:size]
        chosen[index].extend(extra)
        del groups[index][:len(extra)]
        distributed += len(extra)
    spill = cap - distributed
    for index in (2, 3):
        extra = groups[index][:spill]
        chosen[index].extend(extra)
        spill -= len(extra)
    return [key for group in chosen for _, _, key in group]


def migrate(db):
    hq_schema.apply(db, """
        CREATE TABLE IF NOT EXISTS today_days (
            root TEXT NOT NULL, day TEXT NOT NULL, slots TEXT NOT NULL, cap INTEGER NOT NULL,
            PRIMARY KEY (root, day)
        );
        CREATE TABLE IF NOT EXISTS today_actions (
            root TEXT NOT NULL, day TEXT NOT NULL, item TEXT NOT NULL,
            action TEXT NOT NULL, title TEXT NOT NULL, snooze TEXT,
            token TEXT NOT NULL, at INTEGER NOT NULL,
            PRIMARY KEY (root, day, item)
        );
        CREATE TABLE IF NOT EXISTS today_note_edits (
            root TEXT NOT NULL, token TEXT NOT NULL, oid TEXT NOT NULL, edit TEXT NOT NULL,
            PRIMARY KEY (root, token)
        );
        CREATE TABLE IF NOT EXISTS today_note_intents (
            root TEXT PRIMARY KEY, branch TEXT NOT NULL, parent TEXT NOT NULL, oid TEXT NOT NULL,
            mutation TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS today_counts (
            id INTEGER PRIMARY KEY CHECK(id = 1), day TEXT NOT NULL, scope TEXT,
            slice INTEGER NOT NULL, brief INTEGER NOT NULL, opened INTEGER NOT NULL, fyi INTEGER NOT NULL,
            error TEXT, updated_at INTEGER NOT NULL
        );
    """)


def store_counts(db, day, scope, counts, error, now):
    db.execute("""
        INSERT INTO today_counts (id, day, scope, slice, brief, opened, fyi, error, updated_at)
        VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET day = excluded.day, scope = excluded.scope, slice = excluded.slice,
            brief = excluded.brief, opened = excluded.opened, fyi = excluded.fyi,
            error = excluded.error, updated_at = excluded.updated_at
        WHERE today_counts.day != excluded.day OR today_counts.scope IS NOT excluded.scope
            OR today_counts.slice != excluded.slice OR today_counts.brief != excluded.brief
            OR today_counts.opened != excluded.opened OR today_counts.fyi != excluded.fyi
            OR today_counts.error IS NOT excluded.error
    """, (day, scope, *counts, error, now))


def attention_counts(db):
    row = db.execute("""
        SELECT updated_at, slice, brief, opened AS open, fyi, error FROM today_counts WHERE day = ?
    """, (date.today().isoformat(),)).fetchone()
    return dict(row) if row else None


def refresh_counts(db):
    now = datetime.now()
    today = now.date()
    day, stamp = today.isoformat(), int(now.timestamp())
    try:
        settings = today_settings()
        root = notes_root(settings)
        if root is None:
            clear_counts(db)
            return
        scope = scope_for(root)
        with NOTE_WRITES:
            # The interactive read returns the receipt for a recovered inbox
            # edit. Background counts must leave that recovery available.
            if db.execute("SELECT 1 FROM today_note_intents WHERE root = ?", (scope,)).fetchone():
                return
            branch = None
            if settings.get("inbox_git") is True:
                with suppress(OSError, ValueError):
                    branch = notes_branch(root, scope)
            _, inbox, issue = inbox_snapshot(root)
            items = read_brief(root, day, {}).get("items", [])
            db.execute("BEGIN IMMEDIATE")
            triage = todays_triage(db, scope, today, inbox, items, issue, stamp, branch=branch)
            publish_counts(db, day, scope, inbox, triage, stamp)
    except (OSError, ValueError, RecursionError) as error:
        db.rollback()
        store_counts(db, day, None, (0, 0, 0, 0), str(error), stamp)


def clear_counts(db):
    if db.execute("SELECT 1 FROM today_counts WHERE id = 1").fetchone():
        db.execute("DELETE FROM today_counts WHERE id = 1")


def publish_counts(db, day, scope, inbox, triage, stamp):
    issue = triage["issue"]
    if issue is None:
        actionable = len(triage["items"]) + len(triage["brief"])
        fyi = sum(item.tag == "fyi" for item in inbox.values())
        counts = (actionable, len(triage["brief"]), len(inbox) - fyi, fyi)
    else:
        counts = (0, 0, 0, 0)
    store_counts(db, day, scope, counts, issue, stamp)


def find_agents(db):
    matches = {}
    for row in db.execute("""
        SELECT id, agent_id, archived_at FROM agent_sessions
        ORDER BY archived_at IS NULL DESC
    """):
        matches.setdefault(row["agent_id"], []).append((row["id"], row["archived_at"]))
    agents = {}
    for identifier, candidates in matches.items():
        live = [id for id, archived in candidates if archived is None]
        if len(live) == 1:
            agents[identifier] = live[0]
        elif len(candidates) == 1:
            agents[identifier] = candidates[0][0]
    return agents


def todays_triage(db, scope, today, inbox, brief, issue, now, *, pending=None, branch=None):
    day = today.isoformat()
    state_scope = branch.scope if branch else scope
    stored = db.execute("SELECT slots, cap FROM today_days WHERE root = ? AND day = ?",
                        (state_scope, day)).fetchone()
    acts = {}
    for row in db.execute("""
        SELECT a.*, e.oid, e.edit FROM today_actions AS a
        LEFT JOIN today_note_edits AS e ON e.root = a.root AND e.token = a.token
        WHERE a.day = ? AND (
            a.root = ?
            OR (a.root = ? AND (e.oid IS NULL OR json_extract(e.edit, '$.branch') = ?))
        )
        ORDER BY a.at DESC, a.rowid DESC
    """, (day, state_scope, scope, branch.branch if branch else None)):
        acts.setdefault(row["item"], row)
    snoozed = {row["item"] for row in db.execute("""
        SELECT item FROM today_actions WHERE root = ? AND day <= ? AND snooze > ?
    """, (scope, day, day))}
    kept = {json.loads(row["edit"])["kept"] for row in acts.values() if row["action"] == "keep" and row["edit"]}
    if pending and pending["action"] == "keep":
        kept.add(pending["edit"]["kept"])
    available = set(inbox) - snoozed - acts.keys() - kept
    fyi_keys = {key for key, item in inbox.items() if item.tag == "fyi"}
    actionable = available - fyi_keys
    # Before the slice is picked, what was handled today keeps its slot.
    brief_ids = {item["id"] for item in brief}
    slots = json.loads(stored["slots"]) if stored else [key for key in acts if key not in brief_ids]
    cap = stored["cap"] if stored else MAX_TRIAGE
    # While the morning brief run ingests new notes, show the ranking but pick the
    # slice only once it is done, so the action items it adds rank into today's.
    hold = stored is None and slice_waits(db, scope, now)
    if issue is None and pending is None:
        # External edits free slots. Choices made in Today keep their slots until tomorrow.
        reserved = [key for key in slots if key in acts or key in snoozed
                    or (key in inbox and key not in fyi_keys)]
        candidates = ranked_slice((inbox[key] for key in actionable - set(reserved)),
                                  today, max(0, cap - len(reserved)))
        active = reserved + candidates
        if not hold and (stored is None or active != slots or cap != len(active)):
            db.execute("""
                INSERT INTO today_days VALUES (?, ?, ?, ?) ON CONFLICT(root, day) DO UPDATE SET
                    slots = excluded.slots, cap = excluded.cap
            """, (state_scope, day, json.dumps(active), len(active)))
        slots = active
    ranked = [inbox[key] for key in slots if key in actionable]
    shown = [item.view(item.ranking(today)[2] if item.ranking(today) else "Today") for item in ranked]
    brief_items = [item for item in brief if item["id"] not in snoozed and item["id"] not in acts]
    fyi = sorted((inbox[key] for key in available & fyi_keys),
                 key=lambda item: (item.raised or date.min, item.line), reverse=True)
    history = [
        {"item": row["item"], "title": row["title"], "snooze_until": row["snooze"],
         "undo_token": row["token"] if now - UNDO_SECONDS <= row["at"] <= now else None,
         "commit": row["oid"], "state_scope": row["root"]}
        for row in islice(acts.values(), MAX_ACTION_HISTORY)
    ]
    latest = next((entry for entry in history if entry["undo_token"] is not None), None)
    undo = {"token": latest["undo_token"], "title": latest["title"]} if latest else None
    return {
        "items": shown, "brief": brief_items, "skim": [item.view() for item in fyi[:10]],
        "fyi": len(fyi), "more": len(actionable) - len(shown),
        "handled": len(acts), "had_items": bool(slots or brief or acts), "issue": issue,
        "undo": undo, "history": history,
    }


def slice_waits(db, scope, now):
    # hq_brief imports this module, so it is imported where it is needed.
    import hq_brief
    return hq_brief.holds_slice(db, scope, datetime.fromtimestamp(now))


def validate_decision(scope, day, action):
    if not isinstance(action, dict) or action.get("day") != day.isoformat():
        raise ValueError("The host day changed. Refresh Today before making another decision.")
    if action.get("scope") != scope:
        raise ValueError("The notes directory changed. Refresh Today before making another decision.")


def apply_triage(db, scope, day, triage, action, now):
    validate_decision(scope, day, action)
    kind = action.get("action")
    if kind == "undo":
        token = action.get("item")
        entry = next((row for row in triage["history"]
                      if row["undo_token"] is not None and row["undo_token"] == token), None)
        if entry is None:
            raise ValueError("That decision can no longer be undone.")
        db.execute("DELETE FROM today_actions WHERE root = ? AND day = ? AND token = ?",
                   (scope, day.isoformat(), token))
        return entry["item"]
    if kind not in ("done", "tomorrow", "week"):
        raise ValueError("Choose done, tomorrow, or next week.")
    item = next((item for item in triage["items"] + triage["brief"] + triage["skim"]
                 if item["id"] == action.get("item")), None)
    if item is None:
        raise ValueError("That item is no longer in today's triage list.")
    days = {"tomorrow": 1, "week": 8 - day.isoweekday()}.get(kind)
    until = (day + timedelta(days=days)).isoformat() if days else None
    db.execute("""
        INSERT INTO today_actions (root, day, item, action, title, snooze, token, at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    """, (scope, day.isoformat(), item["id"], kind, item["title"], until, os.urandom(16).hex(), now))


def inbox_revision(content, brief, branch):
    if content is None or "\x00" in content:
        return None
    evidence = json.dumps(brief, sort_keys=True, ensure_ascii=False)
    return sha256((branch.scope + "\x00" + content + "\x00" + evidence).encode()).hexdigest()


def finish_note_edit(db, scope, pending):
    mutation = json.loads(pending["mutation"])
    action_scope = mutation.get("action_scope", scope)
    db.execute("BEGIN IMMEDIATE")
    still_pending = db.execute("""
        DELETE FROM today_note_intents WHERE root = ? AND oid = ?
    """, (scope, pending["oid"])).rowcount
    if still_pending:
        if mutation["action"] == "undo":
            db.execute("DELETE FROM today_actions WHERE root = ? AND token = ?", (action_scope, mutation["token"]))
            db.execute("DELETE FROM today_note_edits WHERE root = ? AND token = ?", (action_scope, mutation["token"]))
        else:
            db.execute("""
                INSERT INTO today_actions (root, day, item, action, title, snooze, token, at)
                VALUES (?, ?, ?, ?, ?, NULL, ?, ?)
            """, (action_scope, mutation["day"], mutation["item"], mutation["action"], mutation["title"],
                  mutation["token"], mutation["at"]))
            db.execute("INSERT INTO today_note_edits VALUES (?, ?, ?, ?)",
                       (action_scope, mutation["token"], pending["oid"],
                        json.dumps(dict(mutation["edit"], branch=pending["branch"]))))
    db.commit()
    restored = mutation["item"] if mutation["action"] == "undo" else None
    return restored, {"commit": pending["oid"], "action": mutation["action"], "branch": pending["branch"]}


def recover_note_edit(db, root, scope):
    pending = db.execute("SELECT * FROM today_note_intents WHERE root = ?", (scope,)).fetchone()
    if pending is None:
        return None
    mutation = json.loads(pending["mutation"])
    repository = tuple(mutation["repository"]) if "repository" in mutation else None
    plan = hq_notes_git.Commit(pending["branch"], pending["parent"], pending["oid"], repository)
    if hq_notes_git.landed(root, plan):
        return finish_note_edit(db, scope, pending)
    original_branch = False
    with suppress(ValueError):
        original_branch = hq_notes_git.checkout(root) == (plan.branch, plan.parent)
    if original_branch and hq_notes_git.staged_commit(root, plan):
        if not mutation.get("rollback"):
            hq_notes_git.publish(root, plan, already_applied=True)
            return finish_note_edit(db, scope, pending)
        hq_notes_git.rollback(root, plan)
    paths = (hq_notes_git.INBOX,) if original_branch else ()
    if not hq_notes_git.status(root, *paths):
        db.execute("DELETE FROM today_note_intents WHERE root = ? AND oid = ?", (scope, plan.oid))
        db.commit()
        return None
    raise ValueError("An interrupted inbox save needs the original staged change or a clean notes checkout.")


def write_note_edit(db, root, scope, day, triage, action, now, content, branch):
    kind = action["action"]
    expected = branch.branch, branch.parent
    if kind == "undo":
        history = next(row for row in triage["history"] if row["undo_token"] == action.get("item"))
        action_scope = history["state_scope"]
        entry = db.execute("""
            SELECT a.*, e.edit, e.oid FROM today_actions AS a JOIN today_note_edits AS e
            ON e.root = a.root AND e.token = a.token
            WHERE a.root = ? AND a.day = ? AND a.token = ?
        """, (action_scope, day.isoformat(), action.get("item"))).fetchone()
        if entry is None:
            raise ValueError("That inbox decision can no longer be undone.")
        prior = json.loads(entry["edit"])
        if hq_notes_git.undo_parent(root, entry["oid"], prior.get("branch")) != expected:
            raise ValueError("The notes branch changed. Refresh Today and try again.")
        if entry["action"] == "keep":
            updated = unkeep_inbox(content, prior)
            subject = f"inbox: unkeep {prior['kept']}"
        else:
            updated = reopen_inbox(content, entry["item"], prior)
            subject = f"inbox: reopen {line_text(entry['title'], 60)}"
        mutation = {"action": kind, "token": entry["token"], "item": entry["item"]}
    else:
        action_scope = branch.scope
        candidates = triage["brief"] if kind == "keep" else triage["items"] + triage["skim"]
        item = next((item for item in candidates if item["id"] == action.get("item")), None)
        if item is None:
            raise ValueError("That item is no longer in today's triage list.")
        if kind == "keep":
            updated, edit = keep_inbox(content, item, day)
            subject = f"inbox: keep {line_text(item['title'], 60)}"
        else:
            updated, edit = complete_inbox(content, item, day)
            subject = f"inbox: done {line_text(item['title'], 60)}"
        mutation = {"action": kind, "item": item["id"], "title": item["title"], "day": day.isoformat(),
                    "token": os.urandom(16).hex(), "at": now, "edit": edit}
    mutation.update(action_scope=action_scope, repository=branch.repository)
    db.commit()
    plan = hq_notes_git.prepare(root, content, updated, subject, expected=expected, repository=branch.repository)
    pending = {"oid": plan.oid, "branch": plan.branch, "mutation": json.dumps(mutation)}
    db.execute("INSERT INTO today_note_intents VALUES (?, ?, ?, ?, ?)",
               (scope, plan.branch, plan.parent, plan.oid, pending["mutation"]))
    db.commit()
    try:
        hq_notes_git.publish(root, plan)
    except (OSError, ValueError) as error:
        mutation["rollback"] = True
        db.execute("UPDATE today_note_intents SET mutation = ? WHERE root = ? AND oid = ?",
                   (json.dumps(mutation), scope, plan.oid))
        db.commit()
        try:
            recovered = recover_note_edit(db, root, scope)
        except (OSError, ValueError):
            raise ValueError(f"{error} The inbox was left with its current contents.") from error
        if recovered is not None:
            return recovered
        raise
    return finish_note_edit(db, scope, pending)


def snapshot(db, requested=None, action=None, now=None):
    settings = today_settings()
    root = notes_root(settings)
    scope = scope_for(root) if root is not None else None
    writes = settings.get("inbox_git") is True
    has_pending_write = scope is not None and db.execute(
        "SELECT 1 FROM today_note_intents WHERE root = ?", (scope,)).fetchone() is not None
    with NOTE_WRITES if writes or has_pending_write else nullcontext():
        return today_snapshot(db, root, scope, writes, requested, action, now)


def inbox_snapshot(root):
    try:
        content = read_inbox_text(root)
        return content, parse_inbox(content.splitlines()), None
    except (OSError, ValueError) as error:
        issue = "No inbox at wiki/inbox.md." if isinstance(error, FileNotFoundError) else f"Could not read the inbox. {error}"
        return None, {}, issue


def today_snapshot(db, root, scope, writes, requested, action, now):
    clock = now or datetime.now()
    today = clock.date()
    now = int(clock.timestamp())
    shown = make_date(requested) if requested is not None else today
    day = shown.isoformat()
    if root is None:
        if action is not None:
            raise ValueError("Configure a notes directory on the Rex host first.")
        clear_counts(db)
        return {"configured": False, "today": today.isoformat(), "day": day, "days": [today.isoformat()]}
    listing_issue = None
    write_issue = None
    recovered = None
    pending = None
    try:
        recovered = recover_note_edit(db, root, scope)
    except (OSError, ValueError) as error:
        write_issue = str(error)
    branch = None
    if writes:
        try:
            branch = notes_branch(root, scope)
        except (OSError, ValueError) as error:
            write_issue = write_issue or str(error)
    if write_issue and branch:
        intent = db.execute("SELECT mutation FROM today_note_intents WHERE root = ? AND branch = ?",
                            (scope, branch.branch)).fetchone()
        if intent:
            pending = json.loads(intent["mutation"])
    try:
        days = available_days(root, today.isoformat())
    except (OSError, ValueError) as error:
        listing_issue = f"Could not list briefs. {error}"
        days = [today.isoformat()]
    agents = find_agents(db)
    brief = read_brief(root, day, agents)
    today_brief = brief if day == today.isoformat() else read_brief(root, today.isoformat(), agents)
    content, inbox, issue = inbox_snapshot(root)
    items = today_brief.get("items", [])
    revision = inbox_revision(content, items, branch) if branch else None
    db.execute("BEGIN IMMEDIATE")
    triage = todays_triage(db, scope, today, inbox, items, issue, now, pending=pending, branch=branch)
    restored_item, receipt = recovered or (None, None)
    if receipt and (branch is None or receipt["branch"] != branch.branch):
        restored_item, receipt = None, None
    if action is not None:
        validate_decision(scope, today, action)
        kind = action.get("action")
        undoing_commit = kind == "undo" and any(
            entry["undo_token"] is not None and entry["undo_token"] == action.get("item") and entry["commit"]
            for entry in triage["history"])
        token = action.get("item")
        if kind == "undo" and not undoing_commit and branch and isinstance(token, str):
            prior = db.execute("""
                SELECT json_extract(edit, '$.branch') AS branch
                FROM today_note_edits WHERE token = ? LIMIT 1
            """, (token,)).fetchone()
            if prior and prior["branch"] and prior["branch"] != branch.branch:
                raise ValueError(f"Switch back to {prior['branch'].removeprefix('refs/heads/')} to undo this inbox save.")
        if kind in ("done_git", "keep") or undoing_commit:
            if write_issue:
                raise ValueError(write_issue)
            if not writes:
                raise ValueError("Inbox commits are disabled on the Rex host.")
            if revision is None or (kind != "undo" and action.get("inbox_revision") != revision):
                raise ValueError("The notes or brief changed. Refresh Today before committing.")
            restored_item, receipt = write_note_edit(db, root, scope, today, triage, action, now, content, branch)
            content = read_inbox_text(root)
            revision = inbox_revision(content, items, branch)
            inbox = parse_inbox(content.splitlines())
            db.execute("BEGIN IMMEDIATE")
        else:
            restored_item = apply_triage(db, scope, today, triage, action, now)
        triage = todays_triage(db, scope, today, inbox, items, issue, now, pending=pending, branch=branch)
    publish_counts(db, today.isoformat(), scope, inbox, triage, now)
    return {"configured": True, "scope": scope, "notes_cwd": str(root), "inbox_context": True,
            "notes_editor": True,
            "inbox_revision": revision, "inbox_write_issue": write_issue, "inbox_receipt": receipt,
            "today": today.isoformat(), "day": day, "days": days,
            "day_label": f"{shown:%a %b} {shown.day}",
            "weekday": shown.strftime("%a"),
            "clock": {"at": now // 60 * 60, "label": clock.strftime("%H:%M")},
            "brief": brief, "triage": triage, "issue": listing_issue,
            "restored_item": restored_item}
