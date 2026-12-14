"""Turn briefs: when an enabled agent finishes a turn, a small model reads its
reply and writes what the engineer needs to get back into it: where it stands,
the calls the agent made on its own that the engineer may want to veto, and what it
asks the engineer, each with the context that makes it answerable.

A turn's end only queues a brief (`request`); the hook returns at once. HQ's service
thread (`Service`) writes one brief at a time on the engineer's chosen Claude or Codex
login: no tools, no settings files (so none of the engineer's hooks run,
and HQ never takes the brief for an agent), no session saved. A brief lands only if
its conversation hasn't started another turn since; its asks enrich the cards HQ
found in that reply's text, and its standing and decisions feed Where it stands.

Off unless `turn-briefs.json` in Collie's configuration directory says
`{"enabled": true}`. `provider` is "claude" (the default: Claude Haiku at low effort,
as Herdr uses) or "codex" (a GPT model through `codex exec`, which needs `model`);
`model` and `effort` choose the model and its reasoning effort. `sources` controls
which conversations get briefs and defaults to Claude.
"""

import json
import logging
import os
import sqlite3
import subprocess
import tempfile
import threading
import time
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

import hq_legacy
import hq_schema

# Each provider's default model; Codex has none, so it must be configured.
MODELS = {"claude": "claude-haiku-5-5", "codex": None}
EFFORT = "low"
TIMEOUT_SECONDS = 120
RETRY_SECONDS = 10 * 60
POLL_SECONDS = 2
# The excerpt: entries kept, each entry's length, the characters sent (about 10K
# tokens), and how much of the transcript's end is read to find them.
RECENT_MAX = 120
ENTRY_MAX = 6000
EXCERPT_MAX = 40000
# Records Claude Code writes when a turn ends, and the notice an interrupt leaves.
TURN_ENDS = ("stop_hook_summary", "turn_duration")
INTERRUPTED = "[Request interrupted by user"
TAIL_BYTES = 4 * 1024 * 1024
ASKS_MAX = 6
OPTIONS_MAX = 8
DECISIONS_MAX = 5

SYSTEM = "\n".join([
    "You brief a busy engineer who is switching back into one of several coding-agent sessions"
    " and has forgotten its details.",
    "From the session excerpt (oldest first; the agent's last reply is at the end), return three"
    " separate things. Look for each on its own pass over the excerpt: a reply that asks the"
    " engineer something can also report calls the agent made by itself, and both belong in the"
    " brief.",
    "standing: at most 35 words, in one or two short sentences: where the work is now and what"
    " happens next. Name the concrete things (PR numbers, files, services). No preamble, no counts"
    " or statistics.",
    "decisions: judgment calls the agent made by itself since the engineer's last message"
    " ([Engineer]; all of the excerpt when there is none), in any of its replies, where it picked"
    " one option over another the engineer might have preferred and that changes the outcome: a"
    " design choice, a scope cut or deferral, a default, a workaround, leaving something alone,"
    " choosing what to commit or skip. Wording such as \"I kept\", \"I left\", \"I went with\","
    " \"instead of\", \"rather than\", \"skipped\", \"deferred\", \"for now\" or \"decided on its"
    " own\" usually marks one, and so does a section listing what it decided. Not what it put to"
    " the engineer to decide (those are asks), not what the engineer told it to do, not following"
    " its instructions or rules, not routine steps, not results it reports. Usually none to four;"
    " say what it chose and what it passed over, in one sentence each.",
    "asks: each thing the agent has asked the engineer to answer or decide since the engineer's"
    " last message and that is still open, as one question, with one sentence of context that"
    " makes it answerable without reading the session. That is its last reply and any reply before"
    " it since then: a later reply that only reports progress (a watcher waking it, a status"
    " check) doesn't settle what it asked before. Count the decisions it sets out for the engineer"
    " as asks even when they aren't phrased as questions: items under a heading such as"
    " \"Decisions for you\" or \"Open questions\", lines marked ❓, a recommendation that waits on"
    " the engineer's OK. Only what it actually asks or says it needs; none when it needs nothing."
    " Word the question as the agent posed it, covering all its options, not leaning to one."
    " For each:",
    "  ref: the label the agent gave the question itself, exactly as written (\"Q2\", \"2\", \"B\"),"
    " so the engineer can answer by it. Not an option's label: when only the options are"
    " numbered, the question's ref is empty.",
    "  options: the choices the agent offered for it, each with its ref (its label exactly as"
    " written: \"a\", \"2\", \"Option B\"; empty when unlabeled) and text (the choice in a few"
    " words); empty when it offered none.",
    "  recommended: the ref of the option the agent recommends (its text when the option has no"
    " ref); when it offered no options, what it recommends in a few words (\"Drop it\"); empty"
    " when it recommends nothing.",
    "Use only what the excerpt says.",
])

# Decisions come before asks so the model settles them first, rather than after it
# has spent its attention on the questions.
SCHEMA = json.dumps({
    "type": "object",
    "additionalProperties": False,
    "required": ["standing", "decisions", "asks"],
    "properties": {
        "standing": {"type": "string"},
        "decisions": {"type": "array", "items": {"type": "string"}},
        "asks": {
            "type": "array",
            "items": {
                "type": "object",
                "additionalProperties": False,
                "required": ["ref", "question", "context", "options", "recommended"],
                "properties": {
                    "ref": {"type": "string"},
                    "question": {"type": "string"},
                    "context": {"type": "string"},
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": False,
                            "required": ["ref", "text"],
                            "properties": {"ref": {"type": "string"}, "text": {"type": "string"}},
                        },
                    },
                    "recommended": {"type": "string"},
                },
            },
        },
    },
})


@dataclass(frozen=True)
class Settings:
    provider: str
    model: str
    effort: str
    sources: tuple[str, ...] = ("claude",)


def settings():
    """The configured brief writer, or None while briefs are off."""
    try:
        raw = (hq_legacy.config_directory() / "turn-briefs.json").read_text()
    except FileNotFoundError:
        return None
    options = json.loads(raw)
    if not isinstance(options, dict) or options.get("enabled") is not True:
        return None
    provider = options.get("provider", "claude")
    if provider not in MODELS:
        raise ValueError('turn-briefs.json: provider must be "claude" or "codex".')
    model = options.get("model", MODELS[provider])
    effort = options.get("effort", EFFORT)
    if not isinstance(model, str) or not model.strip():
        raise ValueError(f"turn-briefs.json: set the {provider} model to write briefs with.")
    if not isinstance(effort, str) or not effort.strip():
        raise ValueError("turn-briefs.json: effort must be a reasoning effort such as low.")
    sources = options.get("sources", ["claude"])
    if not isinstance(sources, list) or any(not isinstance(source, str) or source not in MODELS
                                            for source in sources):
        raise ValueError('turn-briefs.json: sources must be a list of "claude" or "codex".')
    return Settings(provider, model.strip(), effort.strip(), tuple(dict.fromkeys(sources)))


def migrate(db):
    hq_schema.apply(db, """
        CREATE TABLE IF NOT EXISTS turn_brief_jobs (
            agent TEXT PRIMARY KEY, provider TEXT NOT NULL, conversation TEXT NOT NULL,
            session TEXT NOT NULL, block TEXT NOT NULL, transcript TEXT NOT NULL,
            revision INTEGER NOT NULL, requested INTEGER NOT NULL, failed INTEGER,
            generation TEXT NOT NULL DEFAULT '', source_turn TEXT, source_reply TEXT
        );
        CREATE TABLE IF NOT EXISTS turn_briefs (
            agent TEXT PRIMARY KEY, reply TEXT NOT NULL, revision INTEGER NOT NULL,
            standing TEXT NOT NULL, decisions TEXT NOT NULL, asks TEXT NOT NULL,
            written INTEGER NOT NULL, cost REAL
        );
    """)
    additions = {"generation": "TEXT NOT NULL DEFAULT ''", "source_turn": "TEXT", "source_reply": "TEXT"}

    def columns():
        return {row["name"] for row in db.execute("PRAGMA table_info(turn_brief_jobs)")}

    if not additions.keys() <= columns():
        if not db.in_transaction:
            db.execute("BEGIN IMMEDIATE")
        missing = additions.keys() - columns()
        for name in sorted(missing):
            db.execute(f"ALTER TABLE turn_brief_jobs ADD COLUMN {name} {additions[name]}")
        if "generation" in missing:
            db.execute("UPDATE turn_brief_jobs SET generation = lower(hex(randomblob(16)))")


def request(db, provider, conversation, address, revision, transcript, *, turn=None, reply=None):
    """Queue a brief of the conversation's latest reply, replacing any still waiting."""
    if provider == "claude":
        if not isinstance(transcript, str) or not Path(transcript).is_absolute():
            return
        turn = reply = None
    elif provider == "codex":
        if not turn or not isinstance(reply, str) or not reply.strip():
            return
        try:
            config = settings()
        except (OSError, ValueError):
            return   # A configuration error must leave the agent's Stop hook usable.
        if config is None or provider not in config.sources:
            return
        # Stop gives us the exact reply, independently of rollout versions or flush timing.
        # Keep the beginning and the end when clipped, where questions are often collected.
        reply = reply.strip()
        if len(reply) > EXCERPT_MAX - 16:
            reply = reply[:ENTRY_MAX] + "\n…\n" + reply[-(EXCERPT_MAX - ENTRY_MAX - 16):]
        transcript = ""
    else:
        return
    db.execute("""
        INSERT INTO turn_brief_jobs (agent, provider, conversation, session, block, transcript,
            revision, requested, generation, source_turn, source_reply)
        SELECT id, ?, ?, session, block, ?, ?, ?, lower(hex(randomblob(16))), ?, ? FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL
        ON CONFLICT(agent) DO UPDATE SET transcript = excluded.transcript,
            revision = excluded.revision, requested = excluded.requested, failed = NULL,
            generation = excluded.generation, source_turn = excluded.source_turn, source_reply = excluded.source_reply,
            session = excluded.session, block = excluded.block
    """, (provider, conversation, transcript, revision, int(time.time()), turn, reply, provider, conversation,
          *address))


# --- The excerpt ---------------------------------------------------------------

# Claude Code's own notes in a user record: not something the engineer sent.
NOTES = ("<task-notification", "<system-reminder", "<local-command-stdout",
         "<local-command-stderr", "<local-command-caveat", "<bash-stdout", "<bash-stderr",
         "<user-memory-input")


def _prompt(record):
    """What the engineer sent in a user record, or None for a tool result or a note."""
    if record.get("isMeta") or record.get("isCompactSummary") or record.get("isVisibleInTranscriptOnly"):
        return None
    content = (record.get("message") or {}).get("content")
    if isinstance(content, str):
        return None if content.lstrip().startswith(NOTES) else content
    if not isinstance(content, list):
        return None
    if any(isinstance(block, dict) and block.get("type") == "tool_result" for block in content):
        return None
    text = "\n".join(block.get("text") or "" for block in content
                     if isinstance(block, dict) and block.get("type") == "text")
    if any(isinstance(block, dict) and block.get("type") == "image" for block in content):
        return text or "[an image]"
    return text if text.strip() and not text.lstrip().startswith(NOTES) else None


def _tool_line(block):
    name = str(block.get("name") or "")
    given = block.get("input") if isinstance(block.get("input"), dict) else {}
    what = next((value for key in ("description", "command", "file_path", "notebook_path", "url",
                                   "pattern", "query", "prompt")
                 if isinstance(value := given.get(key), str) and value.strip()), "")
    line = f"{name}: {' '.join(what.split())}" if what else name
    return line[:200]


def read_turn(text):
    """The session's recent entries and its last completed reply's ID, from a transcript tail."""
    recent = []
    final = None

    def note(who, value):
        value = str(value or "").strip()
        if value:
            recent.append((who, value if len(value) <= ENTRY_MAX else value[:ENTRY_MAX] + "…"))

    for line in text.splitlines():
        if not line.startswith("{"):
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if not isinstance(record, dict) or record.get("isSidechain"):
            continue
        if record.get("type") == "user":
            said = _prompt(record)
            if said is not None:
                note("Engineer", said)
            continue
        if record.get("type") != "assistant":
            continue
        message = record.get("message") or {}
        blocks = [block for block in message.get("content") or [] if isinstance(block, dict)]
        for block in blocks:
            if block.get("type") == "text":
                note("Agent", block.get("text"))
            elif block.get("type") == "tool_use":
                note("Agent ran", _tool_line(block))
        if message.get("stop_reason") in ("end_turn", "stop_sequence") and any(
                block.get("type") == "text" and (block.get("text") or "").strip() for block in blocks):
            final = message.get("id") or record.get("uuid")
    return final, recent[-RECENT_MAX:]


def turn_end(text):
    """How the last turn in a transcript tail ended: ("done", reply, at), ("interrupted", None, at),
    or None while it may still be running. `at` is when Claude recorded the end, in epoch seconds.

    Claude Code writes a turn's end into the transcript itself (its Stop hooks' summary and the
    turn's duration), so the end is known even when a hook never reported it. An interrupted
    turn runs no Stop hook; it ends with the interrupt notice and, usually, its duration.
    """
    ended_at = None
    completed = interrupted = False
    reply = None
    for line in text.splitlines():
        if not line.startswith("{"):
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if not isinstance(record, dict) or record.get("isSidechain"):
            continue
        kind = record.get("type")
        if kind == "system" and record.get("subtype") in TURN_ENDS:
            completed = completed or record.get("subtype") == "stop_hook_summary"
            ended_at = _epoch(record.get("timestamp"))
        elif kind == "user":
            content = (record.get("message") or {}).get("content")
            texts = [content] if isinstance(content, str) else [
                block.get("text") or "" for block in content or ()
                if isinstance(block, dict) and block.get("type") == "text"]
            if any(text.lstrip().startswith(INTERRUPTED) for text in texts):
                interrupted, ended_at = True, None
            elif _prompt(record) is not None:
                completed = interrupted = False
                reply = ended_at = None
            elif isinstance(content, list) and any(
                    isinstance(block, dict) and block.get("type") == "tool_result" for block in content):
                completed, ended_at = False, None
        elif kind == "assistant":
            blocks = (record.get("message") or {}).get("content") or []
            said = "\n".join(block.get("text") or "" for block in blocks
                             if isinstance(block, dict) and block.get("type") == "text").strip()
            if said:
                reply = said
            completed = interrupted = False
            ended_at = None
    if ended_at is None:
        return None
    if completed:
        return "done", reply, ended_at
    if interrupted:
        return "interrupted", None, ended_at
    return None


def _epoch(stamp):
    try:
        return datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp()
    except (AttributeError, ValueError):
        return None


def excerpt(recent, limit=EXCERPT_MAX):
    """The recent entries, oldest first, up to `limit` characters from the end."""
    lines = []
    used = 0
    for who, value in reversed(recent):
        line = f"[{who}] {value}"
        if used + len(line) > limit and lines:
            break
        lines.insert(0, line)
        used += len(line) + 2
    return "\n\n".join(lines)


def locate(path, conversation):
    """The conversation's transcript: where the hook said, else wherever Claude Code keeps
    it now (a conversation resumed from another folder lives under that folder's project)."""
    if Path(path).is_file():
        return path
    found = sorted((Path.home() / ".claude" / "projects").glob(f"*/{conversation}.jsonl"),
                   key=lambda candidate: candidate.stat().st_mtime, reverse=True)
    return str(found[0]) if found else None


def transcript_tail(path):
    with open(path, "rb") as handle:
        handle.seek(0, os.SEEK_END)
        size = handle.tell()
        handle.seek(max(0, size - TAIL_BYTES))
        return handle.read().decode("utf-8", "replace")


# --- Writing -------------------------------------------------------------------

def _text(value, limit):
    return " ".join(str(value or "").split())[:limit]


def claude_brief(output):
    """The brief and its cost from `claude -p --output-format json`, or ValueError."""
    try:
        reply = json.loads(output)
    except ValueError as error:
        raise ValueError(f"claude -p gave no JSON: {output[:300]}") from error
    if not isinstance(reply, dict):
        raise ValueError("claude -p gave no JSON object")
    if reply.get("is_error"):
        raise ValueError(f"claude -p: {str(reply.get('result') or reply.get('subtype') or 'error')[:300]}")
    brief = reply.get("structured_output")
    if brief is None and isinstance(reply.get("result"), str):
        try:
            brief = json.loads(reply["result"])
        except ValueError:
            brief = None
    cost = reply.get("total_cost_usd")
    return brief, cost if isinstance(cost, (int, float)) else None


def parse(brief, cost=None):
    """A brief as HQ keeps it, from the model's structured output, or ValueError."""
    if not isinstance(brief, dict) or not isinstance(brief.get("standing"), str):
        raise ValueError("the model returned no brief")
    asks = []
    raw_asks = brief.get("asks")
    for ask in raw_asks if isinstance(raw_asks, list) else []:
        if not isinstance(ask, dict) or not _text(ask.get("question"), 1):
            continue
        options = [{"ref": _text(option.get("ref"), 24), "text": _text(option.get("text"), 320)}
                   for option in ask.get("options") or [] if isinstance(option, dict)
                   and _text(option.get("text"), 1)][:OPTIONS_MAX]
        asks.append({"ref": _text(ask.get("ref"), 24), "question": _text(ask.get("question"), 2000),
                     "context": _text(ask.get("context"), 2000), "options": options,
                     "recommended": _text(ask.get("recommended"), 320)})
        if len(asks) == ASKS_MAX:
            break
    raw_decisions = brief.get("decisions")
    decisions = [_text(decision, 320) for decision in raw_decisions if isinstance(decision, str)
                 and decision.strip()][:DECISIONS_MAX] if isinstance(raw_decisions, list) else []
    return {"standing": _text(brief["standing"], 800), "asks": asks, "decisions": decisions,
            "cost": cost}


def write(settings, title, text):
    """One brief from the configured provider, run with no tools, settings or saved session."""
    prompt = f"Session: {title or 'an agent'}\n\nExcerpt:\n\n{text}"
    state = Path.home() / ".local" / "state"
    state.mkdir(parents=True, exist_ok=True)
    if settings.provider == "claude":
        command = ["claude", "-p", "--model", settings.model, "--effort", settings.effort,
                   "--no-session-persistence", "--tools", "", "--setting-sources", "",
                   "--strict-mcp-config", "--output-format", "json", "--json-schema", SCHEMA,
                   "--system-prompt", SYSTEM]
        result = subprocess.run(command, input=prompt, capture_output=True, text=True,
                                timeout=TIMEOUT_SECONDS, cwd=state)
        if result.returncode != 0 and not result.stdout.strip():
            raise ValueError(f"claude -p exited {result.returncode}: {result.stderr.strip()[:300]}")
        return parse(*claude_brief(result.stdout))
    # Codex takes no system prompt of its own, so the instructions lead the prompt. Its
    # user configuration (and so its hooks) and rules are skipped, and the sandbox is
    # read-only with nothing to read: the brief comes from the excerpt alone.
    with tempfile.TemporaryDirectory(dir=state) as scratch:
        schema = Path(scratch) / "schema.json"
        answer = Path(scratch) / "brief.json"
        schema.write_text(SCHEMA)
        command = ["codex", "exec", "--ephemeral", "--ignore-user-config", "--ignore-rules",
                   "--skip-git-repo-check", "--sandbox", "read-only", "--cd", scratch,
                   "--model", settings.model, "--config", f"model_reasoning_effort={settings.effort}",
                   "--output-schema", str(schema), "--output-last-message", str(answer), "-"]
        result = subprocess.run(command, input=f"{SYSTEM}\n\n{prompt}", capture_output=True,
                                text=True, timeout=TIMEOUT_SECONDS, cwd=scratch)
        if result.returncode != 0:
            raise ValueError(f"codex exec exited {result.returncode}: {result.stderr.strip()[-300:]}")
        try:
            return parse(json.loads(answer.read_text()))
        except (OSError, ValueError) as error:
            raise ValueError(f"codex exec gave no brief: {error}") from error


def card(ask):
    """A brief's ask as a question card: its body and details, as HQ stores them."""
    body = f"{ask['ref']}: {ask['question']}" if ask["ref"] else ask["question"]
    recommended = ask["recommended"]
    options = [{"label": option["ref"] or str(index + 1), "text": option["text"],
                "recommended": bool(recommended) and recommended in (option["ref"], option["text"])}
               for index, option in enumerate(ask["options"])]
    details = {"context": ask["context"], "groups": [{"heading": "", "options": options}] if options else []}
    if recommended and not any(option["recommended"] for option in options):
        details["recommendation"] = recommended
    return body, details


class Service:
    """Writes queued briefs one at a time on a thread of its own.

    `land(db, job, brief)` records a written brief's asks as the agent's reply cards;
    it runs in the same transaction that checks the conversation is still on that turn.
    """

    def __init__(self, open_db, land):
        self.open_db = open_db
        self.land = land

    def start(self):
        threading.Thread(target=self.monitor, name="turn-briefs", daemon=True).start()

    def monitor(self):
        previous = None
        while True:
            try:
                worked = self.tick()
                previous = None
            except (OSError, ValueError, sqlite3.Error, subprocess.SubprocessError) as error:
                worked = False
                if str(error) != previous:
                    logging.warning("Turn briefs: %s", error)
                previous = str(error)
            if not worked:
                time.sleep(POLL_SECONDS)

    def tick(self):
        config = settings()
        if config is None or not config.sources:
            return False
        now = int(time.time())
        providers = ", ".join("?" for _ in config.sources)
        with self.open_db() as db:
            job = db.execute(f"""
                SELECT j.*, a.title FROM turn_brief_jobs j JOIN agent_sessions a ON a.id = j.agent
                WHERE a.archived_at IS NULL AND (j.failed IS NULL OR j.failed <= ?)
                AND j.provider IN ({providers}) ORDER BY j.requested LIMIT 1
            """, (now - RETRY_SECONDS, *config.sources)).fetchone()
            if job is None:
                return False
            job = dict(job)
        try:
            if job["provider"] == "codex":
                reply = job["source_turn"]
                recent = [("Agent", job["source_reply"])]
            else:
                transcript = locate(job["transcript"], job["conversation"])
                reply, recent = read_turn(transcript_tail(transcript)) if transcript is not None else (None, [])
                if transcript is None:
                    logging.warning("Turn briefs: %s: no transcript for conversation %s", job["title"],
                                    job["conversation"])
            if reply is None:
                with self.open_db() as db:
                    self._finish(db, job)
                return True
            with self.open_db() as db:
                done = db.execute("SELECT reply FROM turn_briefs WHERE agent = ?", (job["agent"],)).fetchone()
            if done is not None and done["reply"] == reply:
                with self.open_db() as db:
                    self._finish(db, job)
                return True
            started = time.monotonic()
            brief = write(config, job["title"], excerpt(recent))
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            with self.open_db() as db:
                failed = db.execute("""
                    UPDATE turn_brief_jobs SET failed = ?
                    WHERE agent = ? AND revision = ? AND generation = ?
                """, (int(time.time()), job["agent"], job["revision"], job["generation"])).rowcount
            if not failed:
                return True
            raise ValueError(f"{job['title']}: {error}") from error
        with self.open_db() as db:
            if not db.in_transaction:
                db.execute("BEGIN IMMEDIATE")
            # Claim this exact queue entry. The removal and publish commit together.
            if not self._finish(db, job):
                return True
            current = db.execute("""
                SELECT coalesce(p.revision, 0) AS revision FROM agent_sessions a
                LEFT JOIN agent_activity p ON p.agent = a.id
                WHERE a.id = ? AND a.archived_at IS NULL
            """, (job["agent"],)).fetchone()
            # A new prompt moved the conversation on: this brief is about a reply already
            # behind it, and the next turn's end will ask for a fresh one.
            if current is not None and current["revision"] == job["revision"]:
                db.execute("""
                    INSERT INTO turn_briefs (agent, reply, revision, standing, decisions, asks,
                        written, cost) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(agent) DO UPDATE SET reply = excluded.reply,
                        revision = excluded.revision, standing = excluded.standing,
                        decisions = excluded.decisions, asks = excluded.asks,
                        written = excluded.written, cost = excluded.cost
                """, (job["agent"], reply, job["revision"], brief["standing"],
                      json.dumps(brief["decisions"], ensure_ascii=False),
                      json.dumps(brief["asks"], ensure_ascii=False), int(time.time()), brief["cost"]))
                self.land(db, job, brief)
            else:
                return True
        logging.info("Turn brief for %s in %.1fs: %d asks, %d decisions", job["title"],
                     time.monotonic() - started, len(brief["asks"]), len(brief["decisions"]))
        return True

    @staticmethod
    def _finish(db, job):
        return db.execute("DELETE FROM turn_brief_jobs WHERE agent = ? AND revision = ? AND generation = ?",
                          (job["agent"], job["revision"], job["generation"])).rowcount > 0
