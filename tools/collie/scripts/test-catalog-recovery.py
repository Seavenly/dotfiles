#!/usr/bin/env python3
"""Isolate Rex catalog failures and ambiguous control replies with a real terminal."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import socket
import socketserver
import subprocess
import sys
import tempfile
import threading
import time


COMPOSER_FIRST = "PHONE_SEND_FIRST"
COMPOSER_UNCONFIRMED = "PHONE_SEND_UNCONFIRMED\n\n  Keep this indented line."


def forward_output(upstream, client, allow):
    with contextlib.suppress(OSError):
        if allow is None:
            while data := upstream.recv(65536):
                client.sendall(data)
        else:
            with upstream.makefile("rb") as stream:
                while line := stream.readline():
                    client.sendall(line)
                    if line == b"\r\n":
                        break
                forward_control(stream, client, allow)
    with contextlib.suppress(OSError):
        client.shutdown(socket.SHUT_WR)


def forward_control(stream, peer, allow):
    while len(header := stream.read(2)) == 2:
        size = header[1] & 0x7f
        extended = b""
        if size in (126, 127):
            extended = stream.read(2 if size == 126 else 8)
            size = int.from_bytes(extended, "big")
        mask = stream.read(4) if header[1] & 0x80 else b""
        data = stream.read(size)
        if header[0] & 0xf == 1 and len(data) == size:
            value = bytes(byte ^ mask[i % 4] for i, byte in enumerate(data)) if mask else data
            allowed = allow(json.loads(value))
            if allowed is None:
                return
            if not allowed:
                continue
        peer.sendall(header + extended + mask + data)


class CatalogRelay(socketserver.StreamRequestHandler):
    def handle(self):
        root, rex = self.server.fixture
        route = self.rfile.readline()
        if not route:
            return
        control = b" /api/control " in route
        if not control and (root / "hold-resumed-screen").exists():
            deadline = time.monotonic() + 15
            while (root / "hold-resumed-screen").exists() and time.monotonic() < deadline:
                time.sleep(.01)
        if not control and getattr(self.server, "preview_fault", False):
            # Cut only the terminal data channel. Keep catalog and control live.
            self.server.preview_count += 1
            if self.server.preview_count == 2:
                (root / "hold-resumed-screen").touch()
                (root / "preview-rejected").touch()
                return
            if self.server.preview_count == 1:
                def interrupt():
                    deadline = time.monotonic() + 20
                    while time.monotonic() < deadline:
                        if (root / "cut-preview").exists():
                            with contextlib.suppress(OSError):
                                self.request.shutdown(socket.SHUT_RDWR)
                            return
                        time.sleep(.01)
                threading.Thread(target=interrupt, daemon=True).start()
        suppressed = set()
        delayed_replies = {}
        version_seen = False

        def allow_request(value):
            nonlocal version_seen
            method = value.get("method")
            if method not in ("server.version", "session.list", "session.set_label", "session.new_split",
                              "session.new_window", "session.create",
                              "session.set_layer_state", "session.resize_pane", "session.move_window",
                              "session.move", "session.transfer_window", "block.event"):
                return True
            try:
                mode = (root / "catalog-fault").read_text().strip()
            except FileNotFoundError:
                mode = ""
            if method == "server.version":
                if mode == "reconnect-offline" and not version_seen:
                    return None
                if version_seen and mode == "probe-input" and (root / "catalog-interrupted").exists():
                    delayed_replies[value["id"]] = "health"
                version_seen = True
                return True
            if method == "block.event" and mode in ("resize-retry", "review-route-retry", "select-retry"):
                (root / "input-held").touch()
                deadline = time.monotonic() + 5
                while (root / "catalog-fault").exists() and time.monotonic() < deadline:
                    time.sleep(.01)
            if method == "session.list" and mode in ("close", "timeout", "probe-input"):
                (root / "catalog-interrupted").touch()
                return False if mode == "timeout" else None
            if method == "session.list" and mode in ("shell-focus", "startup-target", "reconnect-catalog", "reconnect-empty"):
                (root / "catalog-interrupted").touch()
                deadline = time.monotonic() + (5 if mode == "shell-focus" else 15)
                while (root / "catalog-fault").exists() and time.monotonic() < deadline:
                    time.sleep(.01)
            if method == "session.set_label" and value.get("payload", {}).get("label") == "Mutation reached Rex":
                with (root / "mutation-count").open("a") as count:
                    count.write("1\n")
                if mode == "mutation":
                    suppressed.add(value["id"])
            if method == "session.new_split" and mode == "split-input":
                delayed_replies[value["id"]] = "split"
            if (method, mode) in (("session.create", "new-space-input"),
                                  ("session.new_window", "new-window-input")):
                delayed_replies[value["id"]] = "shell"
            release = {"session.create": "shell", "session.new_window": "shell",
                       "session.new_split": "split"}.get(method)
            if (release and os.environ.get("COLLIE_TEST_LOST_SHELL_REPLY") == "1"
                    and (root / f"{release}-reply-release").is_file()):
                trace = root / "creation-keys"
                with trace.open("a") as output:
                    output.write(value.get("payload", {}).get("idempotency_key", "") + "\n")
                if len(trace.read_text().splitlines()) == 1:
                    delayed_replies[value["id"]] = "drop-created-shell"
            if method == "session.set_layer_state" and mode == "layer-input":
                delayed_replies[value["id"]] = "layer"
                with (root / "layer-request-count").open("a") as count:
                    count.write("1\n")
            if method == "session.resize_pane" and mode in ("divider-input", "mixed-layout-input"):
                delayed_replies[value["id"]] = "divider"
            if method == "session.move_window" and mode in ("tab-order-input", "mixed-layout-input"):
                delayed_replies[value["id"]] = "tab-order"
                if mode == "mixed-layout-input":
                    with (root / "tab-order-requests").open("a") as requests:
                        requests.write("after divider\n" if (root / "divider-reply-release").exists()
                                       else "before divider\n")
            if method == "session.move" and mode == "space-order-input":
                delayed_replies[value["id"]] = "space-order"
            if method == "session.transfer_window" and mode == "transfer-input":
                delayed_replies[value["id"]] = "tab-transfer"
            if method == "block.event" and mode == "echo-before-ack":
                event = value.get("payload", {}).get("event", {})
                if event.get("payload", {}).get("text") == "VISIBLE_BEFORE_INPUT_ACK":
                    delayed_replies[value["id"]] = "echo"
            if method == "block.event" and mode == "composer-ack":
                event = value.get("payload", {}).get("event", {})
                payload = event.get("payload", {})
                text = payload.get("text")
                if event.get("type") == "paste" and text in (
                    COMPOSER_FIRST, COMPOSER_UNCONFIRMED
                ):
                    with (root / "composer-requests").open("a") as requests:
                        requests.write(json.dumps(text) + "\n")
                    if not (root / "composer-reply-dropped").exists():
                        delayed_replies[value["id"]] = (
                            "composer-sent" if text == COMPOSER_FIRST else "composer-dropped"
                        )
                if event.get("type") == "key" and payload.get("key") == "enter":
                    with (root / "composer-requests").open("a") as requests:
                        requests.write(json.dumps("enter") + "\n")
            return True

        def allow_response(value):
            if value.get("type") == "response" and value.get("id") in suppressed:
                assert "error" not in value or value["error"] is None, f"Rename failed: {value}"
                (root / "mutation-interrupted").touch()
                return False
            if value.get("type") == "response" and value.get("id") in delayed_replies:
                operation = delayed_replies.pop(value["id"])
                assert not value.get("error"), f"Rex {operation} operation failed: {value}"
                if operation == "drop-created-shell":
                    return None
                if operation == "composer-dropped":
                    (root / "composer-reply-dropped").touch()
                    return None
                (root / f"{operation}-reply-held").touch()
                deadline = time.monotonic() + 5
                while not (root / f"{operation}-reply-release").exists() and time.monotonic() < deadline:
                    time.sleep(.01)
            return True

        with socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect(os.fspath(rex))
            upstream.sendall(route)
            response = threading.Thread(target=forward_output,
                                        args=(upstream, self.request, allow_response if control else None),
                                        daemon=True)
            response.start()
            try:
                while line := self.rfile.readline():
                    upstream.sendall(line)
                    if line == b"\r\n":
                        break
                if control:
                    forward_control(self.rfile, upstream, allow_request)
                else:
                    while data := self.rfile.read1(65536):
                        upstream.sendall(data)
            except (BrokenPipeError, ConnectionResetError):
                pass
            finally:
                with contextlib.suppress(OSError):
                    upstream.shutdown(socket.SHUT_RDWR)
                response.join(timeout=2)

def prove(binary, proof, root, mode):
    rex = shutil.which("rex")
    assert rex, "Rex is required"
    backend = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    shell_config = root / "shell-config"
    shell_config.mkdir()
    (shell_config / ".zshrc").touch()
    command = [rex, "server", "run", "--listen", f"unix://{backend}", "--state-dir",
               str(root / "state"), "--config", str(config), "--restore=false"]
    with subprocess.Popen(command, start_new_session=True,
                          env=dict(os.environ, ZDOTDIR=str(shell_config)),
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as server:
        try:
            until = time.monotonic() + 5
            while not backend.is_socket():
                assert server.poll() is None and time.monotonic() < until, "Rex did not start"
                time.sleep(.03)
            agent_status = ('printf "\\033]7501;app=claude-code:state=working:kind=task\\007"; '
                            if mode in ("shell-focus", "split-input") else "")
            terminal = {"block": {"flavor": "com.superlogical.terminal.shell", "options": {
                "shell": "none", "command": ["/bin/sh", "-c",
                                             agent_status + "echo CATALOG_PTY_READY; stty raw -echo; exec /bin/cat"],
            }}}
            layout = terminal
            if mode in ("divider-input", "mixed-layout-input"):
                layout = {"split": {"direction": "horizontal", "ratio": .5,
                                    "before": terminal, "after": terminal}}
            payload = {"label": "Catalog fixture", "initial_windows": [{"layout": layout}]}
            if mode in ("tab-order-input", "transfer-input", "mixed-layout-input"):
                payload["initial_windows"].append({"label": "Unfocused tab", "layout": terminal})
            def rpc(method, args):
                return json.loads(subprocess.check_output(
                    [rex, "--server", str(backend), "api", "call", method, "-"],
                    input=json.dumps(args), text=True,
                ))
            opened = rpc("session.create", payload)
            backup = (rpc("session.create", {"label": "Other live fixture space",
                                           "initial_windows": [{"layout": terminal}]})
                      if mode in ("reconnect-catalog", "reconnect-empty", "space-order-input", "composer-ack",
                                  "transfer-input") else None)
            selections = [opened] + [
                rpc("session.create", dict(payload, label=f"Selection fixture {index}"))
                for index in (1, 2)
            ] if mode == "select-retry" else None
            hidden = None
            if mode == "layer-input":
                session = opened["session_id"]
                window = opened["initial_windows"][0]["window_id"]
                floating = rpc("session.new_layer", {
                    "session_id": session, "window_id": window,
                    "bounds": [.12, .2, .5, .55],
                    "layout": {"block": {"label": "Minimized fixture shell",
                        "flavor": "com.superlogical.terminal.shell", "options": {
                            "shell": "none", "command": ["/bin/sh", "-c",
                                "echo HIDDEN_PTY_READY; stty raw -echo; exec /bin/cat"],
                        }}},
                })
                rpc("session.set_layer_state", {"session_id": session,
                    "layer_id": floating["layer_id"], "state": "minimized"})
                hidden = floating["block_ids"][0]
            front = root / "relay.sock"
            with socketserver.ThreadingUnixStreamServer(str(front), CatalogRelay) as relay:
                relay.daemon_threads = True
                relay.fixture = root, backend
                relay.preview_fault = mode == "preview-retry"
                relay.preview_count = 0
                thread = threading.Thread(target=relay.serve_forever, daemon=True)
                thread.start()
                try:
                    # An inherited demo/proof flag can run a different scenario
                    # successfully. Never read real profiles or saved servers.
                    env = {key: value for key, value in os.environ.items()
                           if not key.startswith(("COLLIE_", "RUNE_REX_", "RUNE_HQ_", "REX_"))}
                    home = root / "app-home"
                    home.mkdir()
                    config_home = root / "app-config"
                    env.update(HOME=str(home), XDG_CONFIG_HOME=str(config_home),
                               XDG_STATE_HOME=str(root / "app-state"),
                               XDG_DATA_HOME=str(root / "app-data"),
                               XDG_CACHE_HOME=str(root / "app-cache"),
                               COLLIE_SOCKET=str(front), COLLIE_CATALOG_PROOF=mode,
                               COLLIE_CATALOG_ROOT=str(root))
                    settings = config_home / "collie"
                    if sys.platform == "darwin":
                        settings = home / "Library/Application Support/Collie"
                    if backup is not None:
                        env["COLLIE_CATALOG_OTHER_TARGET"] = json.dumps({
                            "session": backup["session_id"],
                            "block": backup["initial_windows"][0]["block_ids"][0],
                        })
                    if selections is not None:
                        env["COLLIE_CATALOG_SELECTIONS"] = json.dumps([
                            {"session": selection["session_id"],
                             "block": selection["initial_windows"][0]["block_ids"][0]}
                            for selection in selections
                        ])
                    if hidden is not None:
                        env["COLLIE_CATALOG_HIDDEN_BLOCK"] = hidden
                    app = [binary, "--proof", proof]
                    move = None
                    if mode in ("startup-target", "startup-relocated", "live-relocated"):
                        target = {"session": opened["session_id"],
                                  "block": opened["initial_windows"][0]["block_ids"][0]}
                        profile = settings / "profiles" / "catalog-startup"
                        profile.mkdir(parents=True)
                        (profile / "command.json").write_text(json.dumps({"last_target": target}))
                        if mode == "startup-target":
                            env["COLLIE_CATALOG_STARTUP_PROOF"] = json.dumps(target)
                            (root / "catalog-fault").write_text(mode)
                        else:
                            rpc("session.new_window", {"session_id": target["session"],
                                "window_label": "Source space sibling", "layout": terminal})
                            destination = rpc("session.create", dict(payload, label="Destination space"))["session_id"]
                            move = {"session_id": target["session"],
                                "window_id": opened["initial_windows"][0]["window_id"],
                                "to_session_id": destination}
                            env["COLLIE_CATALOG_RELOCATED_PROOF"] = json.dumps(dict(target, session=destination))
                            if mode == "startup-relocated":
                                rpc("session.transfer_window", move)
                            else:
                                env["COLLIE_CATALOG_RELOCATION_ORIGIN"] = json.dumps(target)
                        app += ["--profile", "catalog-startup"]
                    if mode == "composer-ack":
                        folded = "COLLIE_FOLDED_COMPOSER_RECEIPTS_PROOF"
                        if folded in os.environ:
                            env[folded] = "1"
                        app += ["--profile", "phone-composer"]
                        subprocess.run(app, env=env, timeout=30, check=True)
                        saved = json.loads((settings / "profiles/phone-composer/command.json").read_text())
                        scope = "phone-composer-fixture"
                        drafts = saved.get("terminal_drafts", {}).get(scope, [])
                        assert len(drafts) == 1 and drafts[0]["text"] == COMPOSER_UNCONFIRMED, drafts
                        assert drafts[0].get("send_unconfirmed"), drafts
                        assert saved.get("connections", {}).get(scope, {}).get("last_target") == drafts[0]["target"]
                        subprocess.run(app, env=dict(env, COLLIE_CATALOG_PROOF="composer-reopen"),
                                       timeout=20, check=True)
                        sent = [
                            json.loads(line)
                            for line in (root / "composer-requests").read_text().splitlines()
                        ]
                        assert sent == [
                            COMPOSER_FIRST, "enter", COMPOSER_UNCONFIRMED
                        ], "Collie changed the paste, repeated it, or sent Enter without acknowledgment"
                        for action in ("retry-clear", "retry-send"):
                            profile = settings / "profiles/phone-composer/command.json"
                            profile.write_text(json.dumps(saved))
                            subprocess.run(app, env=dict(env, COLLIE_CATALOG_PROOF="composer-reopen",
                                                         COLLIE_TEST_RESOLVE_SEND=action),
                                           timeout=20, check=True)
                            if action == "retry-send":
                                sent.extend([COMPOSER_UNCONFIRMED, "enter"])
                            assert [json.loads(line) for line in
                                    (root / "composer-requests").read_text().splitlines()] == sent, action
                            assert not json.loads(profile.read_text()).get("terminal_drafts", {}).get(scope)
                        print("PASS Clear sends nothing and Send again submits the exact draft once")
                    elif mode == "live-relocated":
                        with subprocess.Popen(app, env=env) as process:
                            try:
                                deadline = time.monotonic() + 15
                                while not (root / "move-ready").is_file():
                                    assert process.poll() is None and time.monotonic() < deadline, "Collie did not focus before the move"
                                    time.sleep(.02)
                                rpc("session.transfer_window", move)
                                assert process.wait(timeout=20) == 0, "Collie lost the moved terminal or its focus"
                            finally:
                                if process.poll() is None:
                                    process.terminate()
                    elif mode == "reconnect-empty":
                        with subprocess.Popen(app, env=env) as process:
                            try:
                                deadline = time.monotonic() + 12
                                while not (root / "cached-rows-ready").is_file():
                                    assert process.poll() is None and time.monotonic() < deadline, "Collie did not verify the cached rows"
                                    time.sleep(.02)
                                for session in (opened, backup):
                                    rpc("block.close", {
                                        "session_id": session["session_id"],
                                        "block_id": session["initial_windows"][0]["block_ids"][0],
                                    })
                                (root / "catalog-fault").unlink()
                                assert process.wait(timeout=18) == 0, "Collie did not discard the cached rows"
                            finally:
                                if process.poll() is None:
                                    process.terminate()
                    else:
                        subprocess.run(app, env=env, timeout=45, check=True)
                    if mode == "mutation":
                        assert (root / "mutation-count").read_text().splitlines() == ["1"]
                    if os.environ.get("COLLIE_TEST_LOST_SHELL_REPLY") == "1":
                        first, second = (root / "creation-keys").read_text().splitlines()
                        assert first and first == second
                    if mode == "mixed-layout-input":
                        assert (root / "tab-order-requests").read_text().splitlines() == ["after divider"]
                finally:
                    relay.shutdown()
                    thread.join(timeout=3)
        finally:
            server.terminate()
            server.wait(timeout=6)


MODES = (
    "close", "timeout", "mutation", "shell-focus", "split-input", "layer-input",
    "startup-target", "startup-relocated", "live-relocated", "reconnect-catalog", "reconnect-empty",
    "resize-retry", "probe-input", "new-space-input", "new-window-input", "select-retry",
    "divider-input", "echo-before-ack", "tab-order-input", "space-order-input", "transfer-input",
    "mixed-layout-input", "composer-ack", "preview-retry",
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("mode", nargs="?", default="close", choices=(*MODES, "all"))
    args = parser.parse_args()
    if not __debug__:
        parser.error("Run with Python assertions enabled")
    if args.mode == "all" and os.environ.get("COLLIE_TEST_LOST_SHELL_REPLY") == "1":
        parser.error("Unset COLLIE_TEST_LOST_SHELL_REPLY before running all scenarios")
    modes = MODES if args.mode == "all" else (args.mode,)
    for index, mode in enumerate(modes, 1):
        output = args.output / mode if args.mode == "all" else args.output
        print(f"[{index}/{len(modes)}] {mode}", flush=True)
        with tempfile.TemporaryDirectory(prefix="collie-catalog-recovery-") as directory:
            prove(args.binary.resolve(), output.resolve(), Path(directory), mode)


if __name__ == "__main__":
    main()
