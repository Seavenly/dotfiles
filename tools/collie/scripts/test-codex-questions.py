#!/usr/bin/env python3
"""Verify the installed Codex hook contract with a disposable local model fixture."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
from threading import Event, Thread
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from uuid import uuid4

from codex_test_api import AppServer, respond

root = Path(__file__).resolve().parents[1]
scratch = root / ".deps"
scratch.mkdir(exist_ok=True)
hq = runpy.run_path(str(root / "scripts/hq-host.py"))
QUESTION = "Use the isolated test workspace?"
qdata = {"questions":[{"id":"confirm","header":"Confirm","question":QUESTION,
                       "options":[{"label":"Yes","description":"Use it."},{"label":"No","description":"Stay here."}]}]}

class Model(BaseHTTPRequestHandler):
    count = 0
    after_command = Event()
    release_command = Event()
    command_output = None
    def log_message(self, *_):
        pass
    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        Model.count += 1
        response_id = f"fixture-{self.count}"
        if self.count == 1:
            item = {"type":"function_call","call_id":"fixture-call","name":"request_user_input",
                    "arguments":json.dumps(qdata)}
        elif self.count == 3:
            item = {"type":"function_call","call_id":"approval-call","name":"exec_command",
                    "arguments":json.dumps({"cmd":"printf 'COLLIE_CODEX_APPROVAL_OUTPUT'", "login":False})}
        else:
            if self.count == 4:
                Model.command_output = next((item.get("output") for item in request["input"]
                                             if item.get("type") == "function_call_output"
                                             and item.get("call_id") == "approval-call"), None)
                self.after_command.set()
                self.release_command.wait(timeout=12)
            item = {"type":"message","role":"assistant","id":"result",
                    "content":[{"type":"output_text","text":"Fixture completed.\n\n❓ Which fixture branch should I use?"}]}
        respond(self, response_id, item)

with tempfile.TemporaryDirectory(prefix="collie-codex-test-", dir=scratch) as top:
    temp = Path(top)
    workspace = temp / "work"
    workspace.mkdir()
    codex_config = temp / "codex"
    codex_config.mkdir()
    rules = codex_config / "rules"
    rules.mkdir()
    (rules / "fixture.rules").write_text('prefix_rule(pattern=["printf"], decision="prompt")\n')
    state = temp / "hq"
    with ThreadingHTTPServer(("127.0.0.1",0), Model) as model:
        Thread(target=model.serve_forever, daemon=True).start()
        (codex_config/"config.toml").write_text(f'''
model = "mock-model"
model_provider = "fixture"
approval_policy = "on-request"
sandbox_mode = "read-only"
[analytics]
enabled = false
[model_providers.fixture]
name = "Collie fixture"
base_url = "http://127.0.0.1:{model.server_port}/v1"
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
supports_websockets = false
[[hooks.SessionStart]]
matcher = "^startup$"
[[hooks.SessionStart.hooks]]
type = "command"
command = "/bin/true"
''')
        safe = ("PATH","HOME","USER","LANG","TERM","SHELL","LD_LIBRARY_PATH","MISE_DATA_DIR","MISE_CONFIG_DIR")
        env = {key: os.environ[key] for key in safe if key in os.environ}
        env.update(CODEX_HOME=str(codex_config), COLLIE_HQ_STATE=str(state),
                   REX_SESSION="session:"+str(uuid4()), REX_BLOCK="block:"+str(uuid4()))
        cmd = ["codex","app-server", *hq["codex_flags"]()]
        with (temp/"codex.stderr").open("w+") as err:
            process = subprocess.Popen(cmd,cwd=workspace,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                                       stderr=err, text=True,bufsize=1)
            api = AppServer(process)
            rpc, send, next_msg, seen = api.call, api.send, api.next_message, api.seen
            try:
                api.initialize()
                listed = api.hooks(workspace)
                ours = [hook for hook in listed if "codex-hook" in hook.get("command", hook.get("handler", {}).get("command", ""))]
                extra = [hook for hook in listed if hook.get("command", hook.get("handler", {}).get("command")) == "/bin/true"]
                assert len(ours) == sum(map(len, hq["codex_hooks"]().values())) and len(extra) == 1, [(h["eventName"],h["source"]) for h in listed]
                assert all(hook["trustStatus"] == "untrusted" for hook in ours + extra)
                assert all(hook["source"] == "sessionFlags" for hook in ours)
                print("PASS installed Codex lists Collie's session-scoped hooks alongside pre-existing user hooks; all start untrusted",flush=True)
                trust = api.trust(ours)
                trusted = api.hooks(workspace)
                assert all(hook["trustStatus"] == ("trusted" if hook["key"] in trust else "untrusted") for hook in trusted)
                thread_id = rpc("thread/start",{"cwd":str(workspace),"model":"mock-model"})["thread"]["id"]
                rpc("turn/start",{"threadId":thread_id,"input":[{"type":"text","text":"Use a synthetic question.","text_elements":[]}],
                                  "collaborationMode":{"mode":"plan","settings":{"model":"mock-model","reasoning_effort":"medium"}}})
                while not seen or seen[-1].get("method") != "item/tool/requestUserInput":
                    seen.append(next_msg())
                prompt = seen[-1]
                with hq["open_db"](state) as db:
                    row = db.execute("SELECT body FROM questions WHERE resolved IS NULL").fetchone()
                    assert row and row["body"] == QUESTION
                    assert db.execute("SELECT agent_id FROM agent_sessions").fetchone()["agent_id"] == thread_id
                send({"id":prompt["id"],"result":{"answers":{"confirm":{"answers":["Yes"]}}}})
                while next_msg().get("method") != "turn/completed":
                    pass
                with hq["open_db"](state) as db:
                    live = db.execute("SELECT kind, body FROM questions WHERE resolved IS NULL").fetchall()
                    assert [tuple(row) for row in live] == [("reply", "Which fixture branch should I use?")]
                    assert db.execute("SELECT summary FROM agent_last_reply").fetchone()["summary"] == "Fixture completed."
                print("PASS installed Codex fired the real question hooks, tracked the thread and cleared the prompt after an answer",flush=True)

                rpc("turn/start",{"threadId":thread_id,"input":[{"type":"text","text":"Use a synthetic approval.","text_elements":[]}],
                                  "collaborationMode":{"mode":"default","settings":{"model":"mock-model","reasoning_effort":"medium"}}})
                while not seen or seen[-1].get("method") != "item/commandExecution/requestApproval":
                    seen.append(next_msg())
                approval = seen[-1]
                with hq["open_db"](state) as db:
                    pending = db.execute("SELECT kind, body FROM questions WHERE resolved IS NULL").fetchall()
                    assert len(pending) == 1 and pending[0]["kind"] == "approval", [tuple(row) for row in pending]
                    assert "COLLIE_CODEX_APPROVAL_OUTPUT" not in pending[0]["body"], "The approval exposed command arguments"
                assert not Model.after_command.is_set(), "The command returned before approval"
                send({"id":approval["id"],"result":{"decision":"accept"}})
                assert Model.after_command.wait(timeout=8), "Codex did not return to the model after the command"
                assert "COLLIE_CODEX_APPROVAL_OUTPUT" in json.dumps(Model.command_output), Model.command_output
                with hq["open_db"](state) as db:
                    live = db.execute("SELECT kind, body FROM questions WHERE resolved IS NULL").fetchall()
                    assert not live, "Codex approval remained open while its next model request was waiting"
                Model.release_command.set()
                while next_msg().get("method") != "turn/completed":
                    pass
                print("PASS real Codex approval stayed passive and cleared as soon as the command finished",flush=True)
            except BaseException:
                err.seek(0)
                print(err.read()[-2600:])
                raise
            finally:
                Model.release_command.set()
                process.terminate()
                process.wait(timeout=10)
                model.shutdown()
