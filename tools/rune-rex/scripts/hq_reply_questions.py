"""Extract questions from a provider's completed Markdown reply."""

from collections import deque
from dataclasses import dataclass
import re


LIST = re.compile(r"^(?:(?P<ref>\d{1,3}|[A-Za-z])[.)]|[-*+])\s+")
REFERENCE = re.compile(r"^(?P<ref>(?:[A-Z]{1,3}|q)?\d{1,3})(?:\s*[:.)–-]\s*|\s+|$)")
LETTER = re.compile(r"^(?P<ref>[A-Za-z])(?:[.)]\s+|\s+-\s+)")
HEADING = re.compile(r"^#{1,6}\s+")
BOLD_LEAD = re.compile(r"^\*\*(.+?)\*\*\s*(.*)$")
FOR_YOU = re.compile(
    r"(?:(?:[0-9]+|one|two|three|four|five|six)\s+)?(?:"
    r"(?:open\s+)?questions(?:\s+for you)?|"
    r"(?:decisions?|calls?|choices?)\s+(?:for you|needed(?: from you)?|i need(?: from you)?)|"
    r"(?:needs? your|waiting on your)\s+(?:calls?|inputs?|decisions?)|i need your input)"
)
RECOMMENDATION = re.compile(
    r"^(?:(?:→|➡\ufe0f?|=>)\s*|(?:recommend(?:ation|ed)?|my pick|my recommendation|"
    r"suggest(?:ion|ed)?)\s*[:–-]\s*)",
    re.I,
)
LINK = re.compile(r"!?\[([^]\n]*)\]\((?:[^\s()]|\([^()]*\))*\)")
URL = re.compile(r"\b(?:https?://|www\.)[^\s<>\]]+", re.I)
SENTENCE = re.compile(r"""[.!?]+["'”’\)\]]{0,3}(?=\s|$)""")
QUERY_RUN = re.compile(r"[^\s?]\?[^\s?\]\)'\"”’.,!;:]")
MARKS = ("❓", "❔")


@dataclass(frozen=True)
class ReplyQuestion:
    text: str
    ref: str = ""
    recommendation: str = ""

    @property
    def body(self):
        return f"{self.ref}: {self.text}" if self.ref else self.text


def reply_lines(value, limit=None):
    if not isinstance(value, str):
        return
    fence = None
    for raw in value[:limit].splitlines():
        cleaned = "".join(char for char in raw if char.isprintable() or char == "\t")
        line = cleaned.strip()
        if marker := re.match(r"^(`{3,}|~{3,})", line):
            token = marker.group(1)
            if fence is None:
                fence = token
                yield ""
            elif token.startswith(fence):
                fence = None
            continue
        if fence is None:
            yield cleaned


def plain(value):
    value = LINK.sub(r"\1", value)
    value = URL.sub("", value)
    value = value.strip().strip("\ufeff")
    value = value.replace("**", "").replace("__", "").replace("`", "")
    return " ".join(value.split())


def splits(value):
    start = 0
    for match in SENTENCE.finditer(value):
        yield value[start:match.end()].strip(), match.group()
        start = match.end()
    if tail := value[start:].strip():
        yield tail, ""


def found_sentences(text):
    return [body for body, ending in splits(text)
            if "?" in ending and len(body) >= 8 and not QUERY_RUN.search(body)
            and any(char.isalpha() for char in body)]


def item(line):
    marker = LIST.match(line)
    if marker is not None:
        return line[marker.end():].strip(), marker["ref"] or "", True
    return line, "", False


def reference(text, fallback):
    label = REFERENCE.match(text) or LETTER.match(text)
    if label is not None:
        return text[label.end():].strip(), label["ref"]
    return text, fallback


def marked(text, fallback):
    lead = BOLD_LEAD.match(text)
    if lead is not None:
        text, ref = reference(plain(lead[1]), fallback)
        rest = plain(lead[2]).lstrip(":–- ")
        if not text:
            text = rest
        elif not found_sentences(text) and (questions := found_sentences(rest)):
            text = f"{text.rstrip('.:')}: {' '.join(questions)}"
    else:
        text, ref = reference(plain(text), fallback)
        text = next((body for body, _ in splits(text)), text)
    text = text.rstrip(".:")[:300].rstrip()
    return ReplyQuestion(text, ref) if text else None


def heading(line):
    name = plain(HEADING.sub("", line)).strip("_*: ").casefold()
    for_you = FOR_YOU.fullmatch(name) is not None
    bold_heading = "?" not in name and re.fullmatch(r"\*\*.+?\*\*:?|__.+?__:?", line)
    return for_you or bool(HEADING.match(line) or bold_heading), for_you


def reply_questions(value):
    lines = list(reply_lines(value))
    asks = {}
    excluded = set()
    headings = set()
    for_you = False
    last = None
    following = 0
    for index, raw in enumerate(lines):
        line = raw.strip()
        if not line or line.startswith((">", "|", "<")):
            excluded.add(index)
            continue
        is_heading, section = heading(line)
        if is_heading:
            for_you = section
            last = None
            excluded.add(index)
            headings.add(index)
            continue
        text, ref, listed = item(line)
        flagged = text.startswith(MARKS)
        if flagged or (for_you and listed and raw == raw.lstrip()):
            ask = marked(text.lstrip("".join(MARKS) + " ") if flagged else text, ref)
            if ask is not None:
                asks[index] = ask
                last = index
                following = 0
            continue
        if last is not None:
            following += 1
            if following <= 3 and (advice := RECOMMENDATION.match(plain(text))):
                original = asks[last]
                first = next((part for part, _ in splits(plain(text)[advice.end():])), "")
                if first:
                    asks[last] = ReplyQuestion(original.text, original.ref, first[:200].rstrip())
                    excluded.add(index)
                last = None
        if for_you and listed and raw != raw.lstrip():
            excluded.add(index)

    # A list belongs with the paragraph introducing it, even when Markdown
    # separates each bullet with a blank line.
    paragraphs = deque(maxlen=2)
    interrupted = True
    section_break = False
    for index, raw in enumerate(lines):
        if index in excluded:
            interrupted = True
            section_break |= index in headings
            continue
        line = raw.strip()
        _, _, listed = item(line)
        if not paragraphs or section_break or (interrupted and not listed):
            paragraphs.append([])
        paragraphs[-1].append((index, line))
        interrupted = False
        section_break = False

    combined = [(index, ask) for index, ask in asks.items()]
    for paragraph in paragraphs:
        for index, line in paragraph:
            if index in asks or lines[index].startswith(("    ", "\t")):
                continue
            text, fallback, listed = item(line)
            text, ref = reference(plain(text), fallback)
            questions = found_sentences(text)
            if questions and (ref or listed):
                combined.append((index, ReplyQuestion(" ".join(questions)[:300].rstrip(), ref)))
            elif questions:
                combined.extend((index, ReplyQuestion(question[:300].rstrip())) for question in questions)

    unique = {}
    for _, ask in sorted(combined, key=lambda match: match[0]):
        key = ("ref", ask.ref.casefold()) if ask.ref else ("text", ask.text.casefold())
        previous = unique.pop(key, None)
        unique[key] = (previous if previous and previous.text == ask.text and previous.recommendation
                       and not ask.recommendation else ask)
    return list(unique.values())[-6:]
