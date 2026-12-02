"""Pull requests an agent opens, read from the shell commands its harness reports after
each tool call, so the session links each one without being asked to. A subagent's
commands report the parent conversation, so a PR a subagent opens links to its task.

Only `gh pr create` counts. It prints the new PR's URL on a line of its own, or, when the
branch already has one, that PR's URL after saying so. PR URLs a command merely mentions,
such as `gh pr view` output, don't link."""
import re

import hq_review

CREATE = re.compile(r"\bgh\b[^\n;&|]*?\bpr\s+(?:create|new)\b")
URL = re.compile(r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/pull/[1-9][0-9]{0,9}/?")
LIMIT = 20


def guard(command):
    """Run `command` only for a payload that may be a `gh pr create`, so the many other
    shell commands an agent runs start no Python process."""
    return (
        '[ -n "${REX_BLOCK:-}" ] || exit 0; payload="$(cat)"; '
        f'case "$payload" in *"pr create"*|*"pr new"*) printf "%s" "$payload" | {command};; esac'
    )


def texts(value):
    """Every string in a tool response: Claude's Bash reports stdout and stderr, a failed
    command its `error`, and Codex its output text, whose shape the docs leave open."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, dict):
        for item in value.values():
            yield from texts(item)
    elif isinstance(value, list):
        for item in value:
            yield from texts(item)


def opened(payload):
    """The `owner/repository#number` of each PR the reported command opened."""
    arguments = payload.get("tool_input")
    command = arguments.get("command") if isinstance(arguments, dict) else None
    if payload.get("tool_name") != "Bash" or not isinstance(command, str) or not CREATE.search(command):
        return []
    found = []
    for text in texts([payload.get("tool_response"), payload.get("error")]):
        for line in text.splitlines():
            if not URL.fullmatch(line.strip()):
                continue
            try:
                repo, number = hq_review.linked_coordinate(line.strip())
            except ValueError:
                continue
            if (key := f"{repo}#{number}") not in found:
                found.append(key)
    return found[:LIMIT]


def link(db, provider, conversation, address, payload):
    keys = opened(payload)
    if not keys:
        return
    agent = db.execute("""
        SELECT id FROM agent_sessions
        WHERE provider = ? AND agent_id = ? AND session = ? AND block = ? AND archived_at IS NULL
    """, (provider, conversation, *address)).fetchone()
    if agent is not None:
        db.executemany("INSERT OR IGNORE INTO review_links (pr, agent) VALUES (?, ?)",
                       [(key, agent["id"]) for key in keys])
