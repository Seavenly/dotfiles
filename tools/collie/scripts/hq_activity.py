"""Track agent lifecycle events and explicitly published task updates."""
import hashlib
import json
import re
import shlex
import time

import hq_review
from hq_reply_questions import reply_lines, reply_questions


REVIEW_COMMANDS = ("/review-flow", "/monitor-pr")


# Inspector and the session handoff read the same sources and precedence.
STANDING = """
CASE
    -- What the agent published itself, unless a turn brief is newer; then the
    -- brief, unless the last reply is newer than it (its own brief is coming).
    WHEN s.agent IS NOT NULL AND (b.agent IS NULL OR s.updated >= b.written) THEN json_object(
        'summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated
    )
    WHEN b.agent IS NOT NULL AND (r.agent IS NULL OR b.written >= r.updated) THEN json_object(
        'summary', b.standing, 'decisions', json(b.decisions), 'updated', b.written,
        'source', 'brief'
    )
    WHEN s.agent IS NOT NULL THEN json_object(
        'summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated
    )
    WHEN r.agent IS NOT NULL THEN json_object(
        'summary', r.summary, 'decisions', json_array(), 'updated', r.updated, 'source', 'reply'
    )
    ELSE 'null'
END
"""
STANDING_JOINS = """
LEFT JOIN agent_standing s ON s.agent = a.id
LEFT JOIN turn_briefs b ON b.agent = a.id
LEFT JOIN agent_last_reply r ON r.agent = a.id
"""


def migrate(db):
    def has_changed_at():
        return any(row["name"] == "changed_at" for row in db.execute("PRAGMA table_info(agent_activity)"))

    if not has_changed_at():
        if not db.in_transaction:
            db.execute("BEGIN IMMEDIATE")
        if not has_changed_at():
            db.execute("ALTER TABLE agent_activity ADD COLUMN changed_at INTEGER")


def review_request(prompt):
    if not isinstance(prompt, str) or not 1 <= len(prompt) <= 8192:
        return None
    first, _, tail = prompt.partition("\n")
    lead = "Walk me through PR "
    if first.startswith(lead):
        targets = first[len(lead):].split()
        return review_coordinates(targets[:1], None) if targets else None
    if tail.strip() or not first.startswith("/") or first.split(maxsplit=1)[0] not in REVIEW_COMMANDS:
        return None

    try:
        args = iter(shlex.split(first)[1:])
    except ValueError:
        return None
    repo = None
    targets = []
    for token in args:
        name, separator, value = token.partition("=")
        if name in ("--repo", "--depth", "--focus"):
            value = value if separator else next(args, "")
            if name == "--focus":
                if not value:
                    return None
            elif name == "--repo":
                if repo is not None or not re.fullmatch(hq_review.REPO, value):
                    return None
                repo = value.lower()
            elif not value or value.startswith("-"):
                return None
        elif token.startswith("-"):
            return None
        else:
            targets.append(token)
    return review_coordinates(targets, repo)


def review_coordinates(targets, repo):
    coordinates, numbers = set(), set()
    for token in targets:
        token = token.rstrip(".,").strip("`<>")
        bare = re.fullmatch(r"#?([1-9][0-9]{0,9})", token)
        if bare:
            numbers.add(int(bare[1]))
            continue
        try:
            owner_repo, number = hq_review.linked_coordinate(token)
        except ValueError:
            return None
        if repo and repo != owner_repo:
            return None
        coordinates.add((owner_repo, number))

    if len(coordinates) == 1:
        (owner_repo, number), = coordinates
        if numbers - {number}:
            return None
    elif not coordinates and len(numbers) == 1:
        owner_repo = repo
        number, = numbers
    else:
        return None
    if number > 2147483647 or (owner_repo and owner_repo.rsplit("/", 1)[1] in (".", "..")):
        return None
    return owner_repo, number


def known_review(db, root, number):
    candidates = {row["pr"] for row in db.execute("SELECT pr FROM active_waits WHERE pr LIKE ?", (f"%#{number}",))}
    if len(candidates) > 1:
        return None
    try:
        saved = hq_review.load_feed_cache(root / "review-feed.json", hq_review.config())
    except (OSError, KeyError, TypeError, ValueError):
        saved = None
    if saved:
        candidates.update(f"{repo}#{number}" for repo, rows in saved.by_repo.items()
                          if any(row.get("number") == number for row in rows))
        # The feed also carries open PRs outside the configured searches.
        # A bare number must not prefer a listed PR over one of those.
        for key in saved.linked:
            match = hq_review.PR.fullmatch(key)
            if match and int(match[2]) == number:
                candidates.add(key.lower())
    return next(iter(candidates)) if len(candidates) == 1 else None


def link_review_request(db, root, provider, conversation, address, prompt):
    reference = review_request(prompt)
    if reference is None:
        return
    repo, number = reference
    key = f"{repo}#{number}" if repo else known_review(db, root, number)
    if key is None:
        return

    agent = db.execute("""
        UPDATE agent_sessions SET review_pr = ?
        WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL
        RETURNING id
    """, (key, provider, conversation, *address)).fetchone()
    if agent is not None:
        db.execute("INSERT OR IGNORE INTO review_links (pr, agent) VALUES (?, ?)", (key, agent["id"]))


def reply_opening(value):
    parts = []
    for raw in reply_lines(value, 4096):
        line = raw.strip()
        if not line or line.startswith(("#", ">", "|", "<")):
            if parts:
                break
            continue
        if not parts and re.fullmatch(r"\*\*[^.!?*]{1,50}\*\*:?", line):
            continue
        parts.append(re.sub(r"^(?:[-*+] |[0-9]+[.)] )", "", line))
    if not parts:
        return None
    excerpt = " ".join(" ".join(parts).split())
    if len(excerpt) <= 360:
        return excerpt or None
    prefix = excerpt[:359]
    cut = prefix.rfind(" ")
    return prefix[:cut if cut >= 300 else 359].rstrip() + "…"


def turn_key(turn):
    return hashlib.sha256(turn.encode()).hexdigest() if isinstance(turn, str) and turn else None


def permission_hook_guard(command, root, directory):
    # A tool completion normally needs no Python process or database access.
    return (
        f'state="${{COLLIE_HQ_STATE:-}}"; [ -n "$state" ] || state={shlex.quote(str(root))}; '
        'block="${REX_BLOCK:-}"; [ -n "$block" ] || exit 0; '
        'if [ -n "${REX_SESSION:-}" ]; then '
        f'if [ -f "$state/{directory}/${{REX_SESSION}}_$block" ]; then exec {command}; fi; '
        'else '
        # In zsh an empty glob aborts the hook before the file check.
        'if [ -n "${ZSH_VERSION:-}" ]; then setopt NULL_GLOB; fi; '
        f'for marker in "$state/{directory}/"session:*_"$block"; do '
        f'if [ -f "$marker" ]; then exec {command}; fi; done; fi'
    )


def began(db, provider, conversation, address, turn=None, prompt=None):
    identity = turn_key(turn)
    started = db.execute("""
        INSERT INTO agent_activity (agent, phase, turn, revision, changed_at)
        SELECT id, 'working', ?, 1, ? FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL
        ON CONFLICT(agent) DO UPDATE SET phase = 'working', turn = excluded.turn,
            revision = agent_activity.revision + 1, changed_at = excluded.changed_at
        WHERE agent_activity.turn IS NOT excluded.turn
            OR (excluded.turn IS NULL AND agent_activity.phase != 'working')
        RETURNING agent, revision
    """, (identity, int(time.time()), provider, conversation, *address)).fetchone()
    if started is None:
        return False
    # Installed only on push hosts. Bind the excerpt to this turn's eventual
    # completion revision, including when two turns finish in the same second.
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='push_previews'").fetchone():
        excerpt = " ".join(prompt[:1024].split())[:160] if isinstance(prompt, str) else ""
        db.execute("INSERT OR REPLACE INTO push_previews VALUES(?,?,?,?,?)",
                   (started["agent"], started["revision"] + 1, excerpt, "", int(time.time())))
        db.execute("DELETE FROM push_previews WHERE rowid IN "
                   "(SELECT rowid FROM push_previews ORDER BY rowid DESC LIMIT -1 OFFSET 60)")
    return True


def finished(db, provider, conversation, address, interrupted=False, turn=None, reply=None):
    identity = turn_key(turn)
    now = int(time.time())
    finished_agent = db.execute("""
        UPDATE agent_activity SET phase = ?, revision = revision + 1, changed_at = ?
        WHERE agent = (SELECT id FROM agent_sessions
            WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL)
          AND phase = 'working' AND (turn IS NULL OR turn = ?)
        RETURNING agent, revision
    """, ("idle" if interrupted else "done", now, provider, conversation, *address, identity)).fetchone()
    if finished_agent is None or interrupted:
        return None
    summary = reply_opening(reply)
    if db.execute("SELECT 1 FROM sqlite_master WHERE name='push_previews'").fetchone():
        db.execute("UPDATE push_previews SET reply=?, updated=? WHERE agent=? AND revision=?",
                   (summary or "", now, finished_agent["agent"], finished_agent["revision"]))
    if summary is not None:
        db.execute("""
            INSERT INTO agent_last_reply (agent, summary, updated) VALUES (?, ?, ?)
            ON CONFLICT(agent) DO UPDATE SET summary = excluded.summary, updated = excluded.updated
        """, (finished_agent["agent"], summary, now))
        db.execute("""
            DELETE FROM agent_last_reply WHERE agent IN (
                SELECT agent FROM agent_last_reply ORDER BY updated DESC, rowid DESC LIMIT -1 OFFSET 60
            )
        """)
    return finished_agent["revision"]


def reset(db, provider, conversation, *, keep_done=False):
    """A provider process started: no turn of the conversation runs. A resumed conversation keeps
    a reply that hasn't been seen yet, such as one before a restart."""
    db.execute("""
        UPDATE agent_activity SET phase = CASE WHEN ? AND phase = 'done' THEN 'done' ELSE 'idle' END,
            turn = NULL, revision = revision + 1, changed_at = ?
        WHERE agent = (SELECT id FROM agent_sessions WHERE provider = ? AND agent_id = ?)
          AND (phase NOT IN ('idle', CASE WHEN ? THEN 'done' END) OR turn IS NOT NULL)
    """, (keep_done, int(time.time()), provider, conversation, keep_done))


def mark_seen(db, agent, revision):
    if type(revision) is not int or not 0 < revision <= 2**63 - 1:
        raise ValueError("Invalid agent activity revision.")
    db.execute("""
        UPDATE agent_activity SET phase = 'idle', revision = revision + 1, changed_at = ?
        WHERE agent = ? AND revision = ? AND phase = 'done'
          AND EXISTS (SELECT 1 FROM agent_sessions WHERE id = agent AND archived_at IS NULL)
    """, (int(time.time()), agent, revision))


def update_standing(db, address, summary, decisions, clear):
    if clear:
        if summary is not None or decisions:
            raise ValueError("Choose either a task summary or --clear.")
    else:
        summary = (summary or "").strip()
        decisions = [decision.strip() for decision in decisions]
        if not 1 <= len(summary) <= 2048:
            raise ValueError("Supply a task summary of 1–2,048 characters or use --clear.")
        if len(decisions) > 8 or any(not 1 <= len(decision) <= 320 for decision in decisions):
            raise ValueError("Include up to eight decisions of 1–320 characters each.")
    db.execute("BEGIN IMMEDIATE")
    entry = db.execute("""
        SELECT id FROM agent_sessions WHERE session = ? AND block = ? AND archived_at IS NULL
        ORDER BY rowid DESC LIMIT 1
    """, address).fetchone()
    if entry is None:
        raise ValueError("This terminal has no tracked Claude or Codex task.")
    if clear:
        db.execute("DELETE FROM agent_standing WHERE agent = ?", (entry["id"],))
        db.execute("DELETE FROM agent_last_reply WHERE agent = ?", (entry["id"],))
    else:
        db.execute("""
            INSERT INTO agent_standing (agent, summary, decisions, updated) VALUES (?, ?, ?, ?)
            ON CONFLICT(agent) DO UPDATE SET summary = excluded.summary, decisions = excluded.decisions,
                updated = excluded.updated
        """, (entry["id"], summary, json.dumps(decisions, ensure_ascii=False), int(time.time())))
