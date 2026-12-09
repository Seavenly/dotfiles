#!/usr/bin/env python3
"""Verify the installed Claude CLI and Collie's hooks against a local Messages fixture."""

import json
import os
from pathlib import Path
import runpy
import shutil
import sqlite3
import subprocess
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from uuid import uuid4

HOST = Path(__file__).with_name("hq-host.py").resolve()
PROMPT = "Summarize the synthetic pull request."
REPLY = "Reviewed the synthetic PR safely."
REPLY_QUESTION = "Which fixture branch should I use?"
INTERACTIVE = "Ask me to choose how to review the synthetic patch."
QUESTION = "Keep the existing patch?"
PERMISSION = "Use Bash to run the synthetic marker."
PRIVATE_COMMAND = "python3 -c 'print(\"COLLIE_PERMISSION_FIXTURE_OK\")'"


class Messages(BaseHTTPRequestHandler):
    received_prompt = False
    received_answer = False
    received_permission_result = False

    def log_message(self, *_):
        return

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
        path = self.path.split("?", 1)[0]
        if path == "/v1/messages/count_tokens":
            body = json.dumps({"input_tokens": 10}).encode()
            content_type = "application/json"
        elif path == "/v1/messages":
            messages = payload.get("messages") or []
            content = json.dumps(messages)
            Messages.received_prompt |= PROMPT in content
            returned = {
                item.get("tool_use_id"): item.get("content")
                for message in messages if isinstance(message.get("content"), list)
                for item in message["content"] if item.get("type") == "tool_result"
            }
            answered = "toolu_collie_fixture" in returned
            approved = "toolu_collie_permission" in returned
            awaiting_answer = INTERACTIVE in content and not answered
            awaiting_permission = PERMISSION in content and not approved
            Messages.received_answer |= INTERACTIVE in content and answered
            Messages.received_permission_result |= (
                PERMISSION in content and approved
                and "COLLIE_PERMISSION_FIXTURE_OK" in json.dumps(returned["toolu_collie_permission"])
            )
            message = {
                "id": "msg_collie_fixture", "type": "message", "role": "assistant",
                "model": payload["model"], "content": [], "stop_reason": None,
                "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 1},
            }
            block = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": REPLY}
            if PROMPT in content:
                delta["text"] += f"\n\n❓ {REPLY_QUESTION}"
            stop = "end_turn"
            if awaiting_answer:
                block = {"type": "tool_use", "id": "toolu_collie_fixture",
                         "name": "AskUserQuestion", "input": {}}
                choice = {"questions": [{
                    "question": QUESTION, "header": "Decision", "multiSelect": False,
                    "options": [
                        {"label": "Keep", "description": "Keep the current patch."},
                        {"label": "Replace", "description": "Use a different patch."},
                    ],
                }]}
                delta = {"type": "input_json_delta", "partial_json": json.dumps(choice)}
                stop = "tool_use"
            elif awaiting_permission:
                block = {"type": "tool_use", "id": "toolu_collie_permission",
                         "name": "Bash", "input": {}}
                delta = {"type": "input_json_delta", "partial_json": json.dumps({
                    "command": PRIVATE_COMMAND, "description": "Print the private fixture marker",
                })}
                stop = "tool_use"
            events = [
                {"type": "message_start", "message": message},
                {"type": "content_block_start", "index": 0, "content_block": block},
                {"type": "content_block_delta", "index": 0, "delta": delta},
                {"type": "content_block_stop", "index": 0},
                {"type": "message_delta", "delta": {"stop_reason": stop,
                 "stop_sequence": None}, "usage": {"output_tokens": 10}},
                {"type": "message_stop"},
            ]
            body = "".join(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"
                           for event in events).encode()
            content_type = "text/event-stream"
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def fixture_environment(root, port):
    env = dict(os.environ)
    for name in (
        "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_CUSTOM_HEADERS", "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDECODE", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY",
    ):
        env.pop(name, None)
    env.update(
        CLAUDE_CONFIG_DIR=str(root / "claude"),
        ANTHROPIC_BASE_URL=f"http://127.0.0.1:{port}",
        ANTHROPIC_API_KEY="collie-synthetic-key",
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1",
        DISABLE_TELEMETRY="1",
        COLLIE_HQ_STATE=str(root / "hq"),
        COLLIE_HQ_TITLE="Installed Claude fixture",
        COLLIE_HQ_REVIEW="fixture/repo#42",
        REX_SESSION=f"session:{uuid4()}",
        REX_BLOCK=f"block:{uuid4()}",
    )
    return env


def run(root):
    hq = runpy.run_path(str(HOST))
    work = root / "work"
    work.mkdir()
    (root / "claude").mkdir()
    with ThreadingHTTPServer(("127.0.0.1", 0), Messages) as model:
        Thread(target=model.serve_forever, daemon=True).start()
        env = fixture_environment(root, model.server_port)
        flags = [
            "--strict-mcp-config", "--mcp-config", '{"mcpServers":{}}',
            "--setting-sources", "user", "--model", "claude-haiku-4-5",
        ]
        try:
            result = subprocess.run([
                *hq["agent_command"]("claude"), "-p", "--output-format", "json",
                *flags, "--tools", "", "--", PROMPT,
            ], env=env, cwd=work, capture_output=True, text=True, timeout=35)
            verify_print(root, env, result)
            interactive(root, work, env, [*hq["agent_command"]("claude"), *flags])
        finally:
            model.shutdown()


def verify_print(root, env, result):
    if result.returncode:
        diagnostic = (result.stdout + result.stderr)[:500]
        raise RuntimeError(f"Claude fixture exited with code {result.returncode}. {diagnostic}")
    assert Messages.received_prompt and REPLY in result.stdout
    with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
        rows = db.execute("""
            SELECT a.provider, a.session, a.block, l.pr FROM agent_sessions a
            JOIN review_links l ON a.id = l.agent
        """).fetchall()
        assert rows == [("claude", env["REX_SESSION"], env["REX_BLOCK"], "fixture/repo#42")]
        assert db.execute("SELECT summary FROM agent_last_reply").fetchone() == (REPLY,)
        assert db.execute("SELECT body FROM questions WHERE kind = 'reply'").fetchone() == (REPLY_QUESTION,)
    print("PASS installed Claude answered through the local fixture and registered its review-linked conversation")


def until(check, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(.1)
    raise RuntimeError("Expected disposable Claude state did not appear.")


def accept_onboarding(screen, keys, accepted):
    now = time.monotonic()
    prompts = (
        ("theme", ("choose the text style",), ("enter",)),
        ("key", ("do you want to use this api key?",), ("enter",)),
        ("notes", ("security notes:",), ("enter",)),
        ("trust", ("trust this folder", "trust the files"), ("enter",)),
    )
    for stage, phrases, answer in prompts:
        if not any(phrase in screen for phrase in phrases):
            accepted.pop(stage, None)
            continue
        if now - accepted.get(stage, 0) < 1:
            continue
        if stage == "key":
            if "collie-synthetic-key" not in screen:
                raise RuntimeError("The custom API key was not the fixture credential.")
            if not any(selected in screen for selected in ("❯ 1. yes", "❯ yes")):
                if now - accepted.get("key-up", 0) >= 1 and any(
                    selected in screen for selected in ("❯ 2. no", "❯ no")
                ):
                    keys("up")
                    accepted["key-up"] = now
                return None
        if stage == "trust":
            if "❯ no, exit" in screen:
                if "yes, i trust this folder" not in screen:
                    return None
                answer = ("down",)
            elif not any(selected in screen for selected in ("❯ 1. yes", "❯ yes")):
                return None
        keys(*answer)
        accepted[stage] = now
        break


def interactive(root, work, env, command):
    rex = shutil.which("rex")
    if rex is None:
        raise RuntimeError("A Rex CLI is required for the interactive fixture.")
    config = root / "init.lua"
    config.touch()
    socket = root / "rex.sock"
    env = dict(env, REX_SERVER=str(socket))
    # Print-mode uses synthetic IDs. Interactive hooks must resolve the real fixture block.
    env.pop("REX_SESSION", None)
    env.pop("REX_BLOCK", None)
    with subprocess.Popen([
        rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir", str(root / "rex-state"),
        "--config", str(config), "--restore=false",
    ], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True) as server:
        try:
            until(socket.is_socket)
            rex = [rex, "--server", str(socket)]

            def rpc(method, args):
                return json.loads(subprocess.check_output(
                    [*rex, "api", "call", method, "-"], input=json.dumps(args), text=True,
                ))

            result = rpc("session.create", {"label": "Interactive Claude fixture", "initial_windows": [
                {"layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                    "shell": "none", "cwd": str(work),
                    "command": [*command, "--tools", "AskUserQuestion", "--", INTERACTIVE],
                }}}},
            ]})
            session = result["session_id"]
            block = result["initial_windows"][0]["block_ids"][0]
            address = {"session_id": session, "block_id": block}

            def terminal():
                return rpc("com.superlogical.terminal.format", {**address, "args": {"trim": True}})["content"]

            def keys(*args):
                subprocess.run([*rex, "block", "send-key", "-s", session, "-b", block, *args],
                               check=True, stdout=subprocess.DEVNULL)

            def question():
                with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                    return db.execute("SELECT body, resolved FROM questions WHERE block = ?", (block,)).fetchone()

            def wait_prompt(visible):
                screen = terminal().lower()
                if (entry := question()) and visible(screen):
                    return entry
                accept_onboarding(screen, keys, accepted)
                return None

            accepted = {}
            try:
                assert until(lambda: wait_prompt(lambda screen: QUESTION.lower() in screen
                                                and "1. keep" in screen)) == (QUESTION, None)
                keys("enter")
                until(lambda: question() and question()[1] is not None and Messages.received_answer)
                print("PASS installed interactive Claude raised and cleared AskUserQuestion in its Rex terminal")
                result = rpc("session.create", {"label": "Claude permission fixture", "initial_windows": [
                    {"layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                        "shell": "none", "cwd": str(work),
                        "command": [*command, "--permission-mode", "default", "--tools", "Bash", "--", PERMISSION],
                    }}}},
                ]})
                session = result["session_id"]
                block = result["initial_windows"][0]["block_ids"][0]
                address = {"session_id": session, "block_id": block}
                accepted.clear()
                assert until(lambda: wait_prompt(lambda screen: "do you want" in screen
                                                 or "allow" in screen)) == ("Approve Bash in the Claude terminal.", None)
                with sqlite3.connect(root / "hq" / "attention.sqlite3") as db:
                    event = db.execute("""
                        SELECT q.kind, q.body, q.event_key FROM questions q
                        JOIN question_notices n ON q.id = n.question WHERE q.block = ?
                    """, (block,)).fetchall()
                    assert len(event) == 1 and event[0][0] == "approval"
                    assert "COLLIE_PERMISSION_FIXTURE_OK" not in repr(event)
                keys("enter")

                def approval_completed():
                    entry = question()
                    return (
                        entry is not None
                        and entry[1] is not None
                        and Messages.received_permission_result
                        and REPLY in terminal()
                    )

                until(approval_completed)
                print("PASS installed Claude surfaced an exact Bash approval and cleared it after the user approved")
            except RuntimeError:
                print("Disposable Claude terminal tail:", terminal()[-1400:])
                raise
        finally:
            server.terminate()
            server.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="collie-claude-test-") as top:
        run(Path(top))
