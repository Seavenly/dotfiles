#!/usr/bin/env python3
"""Answer Claude and approve Codex in one Collie window using disposable local models."""

from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import runpy
import select
import shutil
import subprocess
import sys
import tempfile
from threading import Thread
import time
from unittest.mock import patch

from codex_test_api import AppServer, respond


SCRIPTS = Path(__file__).resolve().parent
CLAUDE = runpy.run_path(str(SCRIPTS / "test-claude-review.py"))
HOST = runpy.run_path(str(SCRIPTS / "hq-host.py"))
CODEX_MARKER = "COLLIE_CODEX_PAIR_RESULT"
CODEX_PROMPT = "Use the synthetic approval command in this isolated Collie fixture."
CODEX_APPROVAL = "Approve Bash in the Codex terminal."
CODEX_REPLY = "The isolated Codex approval completed."


class CodexModel(BaseHTTPRequestHandler):
    count = 0
    command_output = None

    def log_message(self, *_):
        pass

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        cls = type(self)
        cls.count += 1
        output = next(
            (item.get("output") for item in payload["input"]
             if item.get("type") == "function_call_output" and item.get("call_id") == "pair-approval"),
            None,
        )
        tools = set()
        for tool in payload.get("tools", []):
            tools.add(tool.get("name"))
            tools.update(child.get("name") for child in tool.get("tools", []))
        if output is not None and CODEX_MARKER in json.dumps(output):
            cls.command_output = output
            reply = CODEX_REPLY
        else:
            reply = "Disposable Collie fixture session."
        if output is None and "exec_command" in tools and CODEX_PROMPT in json.dumps(payload["input"]):
            item = {"type": "function_call", "name": "exec_command", "call_id": "pair-approval",
                    "arguments": json.dumps({"cmd": f"printf '{CODEX_MARKER}'", "login": False})}
        else:
            item = {"type": "message", "role": "assistant", "id": "pair-result",
                    "content": [{"type": "output_text", "text": reply}]}
        respond(self, f"pair-{cls.count}", item)


@contextmanager
def child(command, env, cwd=None, **streams):
    with subprocess.Popen(command, env=env, cwd=cwd, text=True, **streams) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=4)


def await_state(check, what, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(.1)
    raise RuntimeError(f"The disposable fixture did not reach {what}")


def setup_codex(config, port, cwd, command, env, errors):
    rules = config / "rules"
    rules.mkdir(parents=True)
    (rules / "pair.rules").write_text('prefix_rule(pattern=["printf"], decision="prompt")\n')
    (config / "config.toml").write_text(f"""
model = "mock-model"
model_provider = "fixture"
approval_policy = "on-request"
sandbox_mode = "read-only"
[analytics]
enabled = false
[projects.{json.dumps(str(cwd))}]
trust_level = "trusted"
[model_providers.fixture]
name = "Collie fixture"
base_url = "http://127.0.0.1:{port}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
supports_websockets = false
""")
    with child([*command, "app-server"], env, cwd, stdin=subprocess.PIPE,
               stdout=subprocess.PIPE, stderr=errors) as process:
        api = AppServer(process)
        api.initialize()
        hooks = api.hooks(cwd)
        assert hooks and all(hook["source"] == "sessionFlags" for hook in hooks)
        api.trust(hooks)
        assert all(hook["trustStatus"] == "trusted" for hook in api.hooks(cwd))


def run(binary, captures, root):
    home, work, config, state = (root / name for name in ("home", "work", "codex", "hq"))
    sock = root / "rex.sock"
    for folder in (home, work, state, root / "claude"):
        folder.mkdir()
    keep = {"PATH", "USER", "LANG", "SHELL", "LD_LIBRARY_PATH", "MISE_DATA_DIR", "MISE_CONFIG_DIR"}
    base = {key: value for key, value in os.environ.items() if key in keep}
    base.update(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                XDG_STATE_HOME=str(home / "state"), XDG_CACHE_HOME=str(home / "cache"),
                CODEX_HOME=str(config), COLLIE_HQ_STATE=str(state), REX_SERVER=str(sock),
                TERM="xterm-256color")
    with ExitStack() as resources:
        claude_model = resources.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), CLAUDE["Messages"]))
        codex_model = resources.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), CodexModel))
        for model in (claude_model, codex_model):
            Thread(target=model.serve_forever, daemon=True).start()
            resources.callback(model.shutdown)
        with patch.dict(os.environ, base, clear=True):
            claude = HOST["agent_command"]("claude")
            codex = HOST["agent_command"]("codex")
            env = CLAUDE["fixture_environment"](root, claude_model.server_port)
        for key in ("REX_SESSION", "REX_BLOCK", "COLLIE_HQ_REVIEW", "COLLIE_HQ_TITLE"):
            env.pop(key, None)
        errors = resources.enter_context((captures / "codex-setup.log").open("w"))
        setup_codex(config, codex_model.server_port, work, codex, env, errors)
        config_file = root / "init.lua"
        config_file.touch()
        rex = shutil.which("rex")
        assert rex, "The fixture needs the installed Rex CLI"
        rex_log = resources.enter_context((captures / "rex.log").open("w"))
        resources.enter_context(child([
            rex, "server", "run", "--listen", f"unix://{sock}", "--config", str(config_file),
            "--state-dir", str(root / "rex-state"), "--restore=false",
        ], env, stdout=rex_log, stderr=rex_log))
        await_state(sock.is_socket, "Rex listening")
        rex_cmd = [rex, "--server", str(sock), "--autostart=false", "--timeout", "4s"]

        def rpc(method, args):
            return json.loads(subprocess.check_output(
                [*rex_cmd, "api", "call", method, "-"], input=json.dumps(args), env=env, text=True,
            ))

        def launch(label, command):
            result = rpc("session.create", {"label": label, "initial_windows": [
                {"layout": {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                    "shell": "none", "cwd": str(work), "command": command,
                }}}},
            ]})
            return {"session": result["session_id"], "block": result["initial_windows"][0]["block_ids"][0]}

        codex_target = launch("Codex approval", [*codex, "--", CODEX_PROMPT])
        claude_target = launch("Claude question", [
            *claude, "--strict-mcp-config", "--mcp-config", '{"mcpServers":{}}',
            "--setting-sources", "user", "--model", "claude-haiku-4-5",
            "--tools", "AskUserQuestion", "--", CLAUDE["INTERACTIVE"],
        ])

        def screen(target):
            result = rpc("com.superlogical.terminal.format", {
                "session_id": target["session"], "block_id": target["block"], "args": {"trim": True},
            })
            return result["content"]

        def claude_keys(*keys):
            subprocess.run([
                *rex_cmd, "block", "send-key", "-s", claude_target["session"],
                "-b", claude_target["block"], *keys,
            ], check=True, env=env, stdout=subprocess.DEVNULL)

        expected = {("question", CLAUDE["QUESTION"], claude_target["block"]),
                    ("approval", CODEX_APPROVAL, codex_target["block"])}
        accepted = {}

        def requests_are_ready():
            with HOST["open_db"](state) as db:
                live = db.execute("SELECT kind, body, block FROM questions WHERE resolved IS NULL").fetchall()
                if expected <= set(map(tuple, live)):
                    return True
                if any(row[2] == claude_target["block"] for row in live):
                    return False
            terminal = screen(claude_target).lower()
            if CLAUDE["QUESTION"].lower() not in terminal:
                CLAUDE["accept_onboarding"](terminal, claude_keys, accepted)
            return False

        try:
            await_state(requests_are_ready, "two real pending provider requests")
            assert not CLAUDE["Messages"].received_answer, "Claude reported an answer before Collie opened its prompt"
            assert CodexModel.command_output is None, (
                "Codex returned command output before Collie approved the command", CodexModel.command_output,
            )
            hq_errors = resources.enter_context((captures / "hq.log").open("w"))
            def start_hq(port=0):
                server = resources.enter_context(child(
                    [sys.executable, str(SCRIPTS / "hq-host.py"), "serve", "--port", str(port)],
                    env, stdout=subprocess.PIPE, stderr=hq_errors,
                ))
                assert select.select([server.stdout], [], [], 8)[0], "The disposable HQ server did not start"
                listen = server.stdout.readline().strip()
                assert listen.startswith("HQ listening on 127.0.0.1:"), listen
                return server, listen.split()[-1]

            hq, listen = start_hq()
            fixture = {
                "claude": {"target": claude_target, "prompt": CLAUDE["QUESTION"], "reply": CLAUDE["REPLY"]},
                "codex": {"target": codex_target, "prompt": CODEX_APPROVAL, "reply": CODEX_REPLY},
                "compact": os.environ.get("COLLIE_TEST_PROVIDER_PAIR_COMPACT") == "1",
            }
            restart = os.environ.get("COLLIE_TEST_PROVIDER_PAIR_RESTART") == "1"
            if restart:
                fixture["hq_restart"] = str(root)
            proof_env = dict(
                env, COLLIE_SOCKET=str(sock), COLLIE_HQ_URL="http://" + listen,
                COLLIE_HQ_TOKEN_FILE=str(state / "token"), COLLIE_CLI_PAIR_PROOF=json.dumps(fixture),
            )
            command = [str(binary), "--proof", str(captures)]
            if restart:
                with child(command, proof_env) as app:
                    def phase(name):
                        def ready():
                            assert app.poll() is None, f"Collie exited before {name}"
                            return (root / name).is_file()
                        await_state(ready, name, 15)
                    phase("hq-restart-ready")
                    hq.terminate()
                    hq.wait(timeout=6)
                    phase("hq-restart-offline")
                    _, resumed = start_hq(int(listen.rsplit(":", 1)[-1]))
                    assert resumed == listen
                    assert app.wait(timeout=50) == 0
            else:
                subprocess.run(command, timeout=50, check=True, env=proof_env)
            assert CLAUDE["Messages"].received_answer, "The real Claude model never received its choice"
            assert CODEX_MARKER in json.dumps(CodexModel.command_output), "The real Codex command never ran"
        except BaseException:
            for provider, target in (("claude", claude_target), ("codex", codex_target)):
                try:
                    (captures / f"{provider}-terminal.txt").write_text(screen(target))
                    statuses = rpc("com.superlogical.terminal.program_status", {
                        "session_id": target["session"], "block_id": target["block"], "args": {},
                    })
                    (captures / f"{provider}-status.json").write_text(json.dumps(statuses, indent=2))
                except subprocess.CalledProcessError:
                    pass  # Rex can remove the fixture terminal when the provider process exits.
            raise


if __name__ == "__main__":
    binary, captures = map(lambda path: Path(path).resolve(), sys.argv[1:])
    captures.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="collie-provider-pair-") as scratch:
        run(binary, captures, Path(scratch))
