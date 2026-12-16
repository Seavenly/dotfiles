#!/usr/bin/env python3
"""Exercise terminal input, layouts and exit recovery in disposable Rex sessions."""

import json
import fcntl
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

from terminal_mouse_fixture import write_receiver


FLOATING_PROOFS = {"floating", "floating-controls", "floating-move", "floating-geometry", "floating-navigation"}
CAPTURE_PROOFS = FLOATING_PROOFS | {
    "unfold", "search", "wheel", "wheel-momentum", "touch-latency", "touch-history-flick", "cursor", "split", "split-wheel-momentum", "font", "palette", "panels", "profiles",
    "tab-scope", "leader", "shift-enter", "menu", "ime", "ui-scale", "workspace", "shared", "menu-overlays",
    "empty", "first-space",
}


def run(binary, root, mode):
    rex = shutil.which("rex")
    if rex is None:
        raise RuntimeError("Rex CLI is required")
    socket = root / "rex.sock"
    config = root / "init.lua"
    config.touch()
    shell_config = root / "shell-config"
    shell_config.mkdir()
    (shell_config / ".zshrc").touch()
    with subprocess.Popen(
        [rex, "server", "run", "--listen", f"unix://{socket}", "--state-dir", str(root / "state"),
         "--config", str(config), "--restore=false"],
        env=dict(os.environ, ZDOTDIR=str(shell_config)),
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
    ) as rex_server:
        try:
            ready = time.monotonic() + 5
            while not socket.is_socket():
                if time.monotonic() > ready or rex_server.poll() is not None:
                    raise RuntimeError("Disposable Rex did not start.")
                time.sleep(.05)

            def rpc(method, args):
                return json.loads(subprocess.check_output(
                    [rex, "--server", str(socket), "api", "call", method, "-"],
                    input=json.dumps(args), text=True,
                ))

            def terminal(title, command):
                result = rpc("session.create", {"label": title, "initial_windows": [{"layout": {
                    "block": {"flavor": "com.superlogical.terminal.shell",
                              "options": {"shell": "none", "command": ["/bin/sh", "-c", command]}},
                }}]})
                return result["initial_windows"][0]["block_ids"][0]

            env = dict(os.environ, COLLIE_SOCKET=str(socket),
                       XDG_CONFIG_HOME=str(root / "config"), XDG_STATE_HOME=str(root / "app-state"))
            for key in ("COLLIE_DEMO", "COLLIE_HQ_URL", "RUNE_REX_DEMO", "RUNE_REX_HQ_URL"):
                env.pop(key, None)
            if sys.platform == "darwin":
                env["HOME"] = str(root / "app-home")
                settings = Path(env["HOME"]) / "Library" / "Application Support" / "Collie"
            else:
                settings = Path(env["XDG_CONFIG_HOME"]) / "collie"
            split_fixture = mode in ("split", "split-wheel-momentum")
            if split_fixture or mode in FLOATING_PROOFS:
                cwd = root / "Split fixture checkout"
                cwd.mkdir()
                size_trace = root / "active-pane-sizes"

                def pane(label, marker):
                    history = (
                        'i=0; while [ "$i" -lt 112 ]; do printf "fixture history %03d\\n" "$i"; '
                        'i=$((i + 1)); done; '
                        if split_fixture else ""
                    )
                    command = ["/bin/sh", "-c",
                               history + 'printf "%s\\n\\033[6 q" "$1"; stty raw -echo; exec /bin/cat',
                               "sh", marker]
                    if mode == "split" and label == "Build shell":
                        receiver = r"""
import os, signal, sys, termios, tty
marker, trace = sys.argv[1:]
with open(trace, "ab", buffering=0) as output:
    def remember_size(*_):
        rows, columns = termios.tcgetwinsize(0)
        output.write(f"{columns}x{rows}\n".encode())
    tty.setraw(0)
    signal.signal(signal.SIGWINCH, remember_size)
    history = "".join(f"fixture history {line:03d}\r\n" for line in range(112))
    os.write(1, (history + marker + "\r\n\x1b[6 q").encode())
    while data := os.read(0, 4096):
        os.write(1, data)
"""
                        command = [sys.executable, "-c", receiver, marker, str(size_trace)]
                    return {"block": {"flavor": "com.superlogical.terminal.shell", "label": label,
                                      "options": {"shell": "none", "cwd": str(cwd), "command": command}}}

                windows = [
                    {"window_label": "Build and logs", "layout": {"split": {"direction": "horizontal", "ratio": .58,
                        "before": pane("Build shell", "BUILD_PANE_READY"),
                        "after": pane("Logs shell", "LOGS_PANE_READY")}}},
                    {"window_label": "Scratch", "layout": pane("Scratch", "SCRATCH_TAB_READY")},
                ]
                if mode == "split-wheel-momentum":
                    windows.append({"window_label": "Primary", "layout": pane("Primary", "PRIMARY_TAB_READY")})
                result = rpc("session.create", {"label": "Split workspace", "initial_windows": windows})
                group, scratch, *others = result["initial_windows"]
                env["COLLIE_SPLIT_PROOF"] = json.dumps({"session": result["session_id"],
                    "window": group["window_id"], "left": group["block_ids"][0],
                    "right": group["block_ids"][1], "scratch": scratch["block_ids"][0],
                    "cwd": str(cwd), "size_trace": str(size_trace), "cursor_proof": True,
                    "companion_primary": others[0]["block_ids"][0] if others else None})
                if mode in FLOATING_PROOFS:
                    env.pop("COLLIE_SPLIT_PROOF")
                    address = {"session_id": result["session_id"], "window_id": group["window_id"]}
                    floating = rpc("session.new_layer", dict(address, bounds=[.16, .18, .6, .59],
                        layout={"split": {"direction": "vertical", "ratio": .43,
                            "before": pane("Floating build", "FLOAT_TOP_READY"),
                            "after": pane("Floating logs", "FLOAT_BOTTOM_READY")}}))
                    back = rpc("session.new_layer", dict(address, bounds=[.08, .08, .4, .28],
                        layout=pane("Background floating shell", "FLOAT_BACK_READY")))
                    hidden = rpc("session.new_layer", dict(address, bounds=[.05, .1, .36, .56],
                        layout=pane("Minimized shell", "FLOAT_HIDDEN_READY")))
                    rpc("session.lower_layer", {"session_id": result["session_id"], "layer_id": back["layer_id"]})
                    rpc("session.set_layer_state", {"session_id": result["session_id"],
                                                     "layer_id": hidden["layer_id"], "state": "minimized"})
                    other_space = None
                    if mode == "floating":
                        opened = rpc("session.create", {"label": "Separate scratch space", "initial_windows": [
                            {"layout": pane("Workspace scratch", "OTHER_SPACE_READY")},
                        ]})
                        other_space = {"session": opened["session_id"],
                                       "block": opened["initial_windows"][0]["block_ids"][0]}
                    env["COLLIE_FLOATING_PROOF"] = json.dumps({
                        "session": result["session_id"], "tiled": group["block_ids"][0],
                        "scratch": scratch["block_ids"][0] if mode == "floating" else None,
                        "other_space": other_space,
                        "layer": floating["layer_id"], "blocks": floating["block_ids"],
                        "back": back["layer_id"], "hidden": hidden["layer_id"],
                        "hidden_block": hidden["block_ids"][0],
                        "controls": mode in ("floating-controls", "floating-move"),
                        "move": mode == "floating-move",
                        "geometry": mode == "floating-geometry",
                        "navigation": mode == "floating-navigation", "cursor_proof": True,
                    })
            elif mode == "agent-context-rename":
                rpc("session.create", {"label": "Rename fixture", "initial_windows": [{
                    "window_label": "Original tab label",
                    "layout": {"block": {"flavor": "com.superlogical.terminal.shell",
                        "label": "Original agent name", "options": {"shell": "none", "command": [
                            "/bin/sh", "-c",
                            'printf "\\033]7501;app=codex:state=working:kind=task\\007"; exec /bin/cat',
                        ]}}},
                }]})
                env["COLLIE_REX_AGENT_CONTEXT_RENAME_PROOF"] = "1"
            elif mode in ("panels", "profiles", "prefs-lock", "ui-scale", "journal"):
                terminal("Panel layout fixture", 'echo PANEL_LAYOUT_READY; stty raw -echo; exec /bin/cat')
                if mode == "ui-scale":
                    env["COLLIE_UI_SCALE_PROOF"] = "initial"
                elif mode == "journal":
                    env["COLLIE_JOURNAL_PROOF"] = "1"
                elif mode == "prefs-lock":
                    env["COLLIE_PANELS_PROOF"] = f"locked:{root}"
                else:
                    env["COLLIE_PANELS_PROOF"] = "initial"
            elif mode == "tab-scope":
                assert sys.platform == "linux", "The tab fixture isolates its Linux XDG settings"

                def pane(label, provider=""):
                    return {"block": {"flavor": "com.superlogical.terminal.shell", "label": label,
                                      "options": {"shell": "none", "command": [
                                          "/bin/sh", "-c",
                                          'if [ -n "$2" ]; then printf "\\033]7501;app=%s:state=working:kind=task\\007" "$2"; fi; '
                                          'printf "%s\\n" "$1"; stty raw -echo; exec /bin/cat',
                                          "sh", label, provider]}}}

                def window(label, layout):
                    return {"window_label": label, "layout": layout}

                home = rpc("session.create", {"label": "Home scope", "initial_windows": [
                    window("Claude only", pane("Claude only", "claude-code")),
                    window("West shell", pane("West shell")),
                    window("Codex only", pane("Codex only", "codex")),
                    window("East shell", pane("East shell")),
                    window("Agent with shell", {"split": {"direction": "horizontal",
                        "before": pane("Mixed shell"), "after": pane("Mixed Codex", "codex")}}),
                ]})
                remote = rpc("session.create", {"label": "Remote scope", "initial_windows": [
                    window("Remote shell", pane("Remote shell")),
                    window("Remote Codex", pane("Remote Codex", "codex")),
                ]})
                solo = rpc("session.create", {"label": "Solo agent", "initial_windows": [
                    window("Solo Claude", pane("Solo Claude", "claude-code")),
                ]})
                agent_only = solo["initial_windows"][0]["block_ids"][0]
                claude, west, codex, east, mixed = home["initial_windows"]
                remote_shell, remote_codex = remote["initial_windows"]
                scenario = {"home": home["session_id"], "remote_space": remote["session_id"],
                            "solo_space": solo["session_id"], "claude": claude["block_ids"][0],
                            "west": west["block_ids"][0], "east": east["block_ids"][0],
                            "codex": codex["block_ids"][0], "mixed": mixed["block_ids"],
                            "mixed_window": mixed["window_id"], "remote_shell": remote_shell["block_ids"][0],
                            "remote_codex": remote_codex["block_ids"][0], "agent_only": agent_only, "reopen": False}
                env["COLLIE_TAB_SCOPE_PROOF"] = json.dumps(scenario)
            elif mode == "leader":
                if sys.platform == "darwin":
                    # A stand-in for the dotfiles recorder: it toggles the real `rec.pid`
                    # and logs each run, and fails as `rec` does when it can't build its call recorder.
                    recorder_tmp = root / "recorder-tmp"
                    recorder_tmp.mkdir()
                    env["TMPDIR"] = str(recorder_tmp)
                    rec = Path(env["HOME"]) / ".local" / "bin" / "rec"
                    rec.parent.mkdir(parents=True)
                    rec.write_text('#!/bin/sh\n'
                                   'printf "%s\\n" "$*" >> "$TMPDIR/rec-runs.log"\n'
                                   'if [ -f "$TMPDIR/rec-fail" ]; then echo "Error: Couldn\'t build the call recorder."; '
                                   'echo "Install the Command Line Tools: xcode-select --install"; exit 1; fi\n'
                                   'if [ -f "$TMPDIR/rec.pid" ]; then rm "$TMPDIR/rec.pid"; '
                                   'echo "Recording stopped: fixture"; else printf "1\\n" > "$TMPDIR/rec.pid"; '
                                   'echo "Recording started"; fi\n')
                    rec.chmod(0o755)
                terminal("Prefix fixture", 'stty raw -echo; printf "PREFIX_FIXTURE_READY\r\n"; '
                         'while bytes=$(od -An -v -t x1 -N1 | tr -d " \n"); do '
                         '[ -n "$bytes" ] || exit; printf "RECEIVED_%s\r\n" "$bytes"; done')
                env["COLLIE_TERMINAL_INPUT_PROOF"] = "leader"
            elif mode == "shift-enter":
                # Turns on the kitty keyboard protocol's disambiguation, as Claude Code does,
                # so Shift-Enter has a sequence of its own, then prints each byte it receives.
                # dd reads one byte at a time, so a multi-byte key arrives whole.
                terminal("Keys fixture", 'stty raw -echo; printf "\\033[>1u"; printf "KEYS_FIXTURE_READY\r\n"; '
                         'while bytes=$(dd bs=1 count=1 2>/dev/null | od -An -v -t x1 | tr -d " \n"); do '
                         '[ -n "$bytes" ] || exit; printf "RECEIVED_%s\r\n" "$bytes"; done')
                env["COLLIE_TERMINAL_INPUT_PROOF"] = "shift-enter"
            elif mode == "menu":
                source = terminal("Clipboard source", 'printf "MENU_SOURCE_READY\n"; '
                                  'printf "\\033]8;;file:///tmp/review.html\\007Local file\\033]8;;\\007\n"; '
                                  'printf "\\033]8;;https://example.com/review?q=1\\007Review 日本\\033]8;;\\007\n"; '
                                  'printf "\\033]8;;https://example.com@other.example/\\007Misleading host\\033]8;;\\007\n"; '
                                  'stty raw -echo; exec /bin/cat')
                other = terminal("Other terminal", 'printf "MENU_OTHER_READY\n"; stty raw -echo; exec /bin/cat')
                env["COLLIE_TERMINAL_MENU_PROOF"] = f"{source},{other}"
            elif mode == "ime":
                paths = [root / "visible-bytes", root / "hidden-bytes"]
                windows = []
                for title, filename, cursor in zip(("Visible cursor", "Hidden cursor"), paths, ("?25h", "?25l")):
                    windows.append({"window_label": title, "layout": {"block": {
                        "flavor": "com.superlogical.terminal.shell", "label": title,
                        "options": {"shell": "none", "command": ["/bin/sh", "-c",
                            # Capture raw input so navigation keys leave the readiness marker in place.
                            r'''stty raw -echo; printf 'IME_FIXTURE_READY\r\n\033[%s' "$2"; exec tee "$1" >/dev/null''',
                            "fixture", str(filename), cursor]},
                    }}})
                session = rpc("session.create", {"label": "Composition fixture", "initial_windows": windows})
                env["COLLIE_TERMINAL_IME_PROOF"] = json.dumps([
                    {"block": window["block_ids"][0], "bytes": str(filename)}
                    for window, filename in zip(session["initial_windows"], paths)
                ])
            elif mode == "report-paste":
                receiver = write_receiver(root)
                recipients = []
                for marker in ("ORIGINAL_REPORT_TERMINAL", "OTHER_REPORT_TERMINAL"):
                    trace = root / marker
                    block = terminal(marker, shlex.join(
                        [sys.executable, str(receiver), str(trace), marker]))
                    recipients.append([block, str(trace)])
                env["COLLIE_REPORT_TERMINAL_PASTE_PROOF"] = json.dumps(recipients)
            elif mode == "mouse-pointer":
                trace = root / "mouse-bytes"
                program = write_receiver(root)
                other = terminal("Other terminal", "echo MOUSE_OTHER_TERMINAL; exec /bin/cat")
                active = terminal("Mouse reporting fixture", shlex.join(
                    [sys.executable, str(program), str(trace), "TERMINAL_INPUT_READY"]))
                env.update(COLLIE_TERMINAL_INPUT_PROOF=mode, COLLIE_MOUSE_TRACE=str(trace),
                           COLLIE_MOUSE_OTHER=other, COLLIE_MOUSE_ACTIVE=active)
            elif mode in ("touch-mouse", "touch-flick", "touch-flick-reverse", "touch-transcript-flick"):
                receiver = r"""
import os
import re
import select
import sys
import tty
tty.setraw(0)
os.write(1, b"\x1b[?1049h\x1b[?1000h\x1b[?1006hTERMINAL_INPUT_READY")
data = os.read(0, 4096)
while select.select([0], [], [], 0.15)[0]:
    data += os.read(0, 4096)
events = re.findall(rb"\x1b\[<(64|65);\d+;(\d+)M", data)
expected = sys.argv[1].encode()
last_transcript_row = int(sys.argv[2])
count = sum(int(row) <= last_transcript_row for _, row in events)
if any(direction != expected for direction, _ in events):
    count = 0
os.write(1, f"\r\nTOUCH_WHEEL_EVENTS:{count}\r\n".encode())
os.read(0, 4096)
"""
                direction = "65" if mode == "touch-flick-reverse" else "64"
                last_transcript_row = "20" if mode == "touch-transcript-flick" else "250"
                terminal("Touch wheel fixture", shlex.join(
                    [sys.executable, "-c", receiver, direction, last_transcript_row]))
                env["COLLIE_TERMINAL_INPUT_PROOF"] = mode
            elif mode in ("file-upload", "image-upload"):
                if mode == "image-upload":
                    picked = root / "Fold screenshot.png"
                    picked.write_bytes((Path(__file__).resolve().parents[1] / "assets/icon.png").read_bytes())
                else:
                    picked = root / "Fold recording.mp4"
                    picked.write_bytes(bytes(range(256)) * 700)
                receipt = root / "upload-receipt"
                terminal("Upload fixture", shlex.join([
                    "/bin/sh", "-c",
                    'printf "TERMINAL_INPUT_READY\\n"; IFS= read -r path; printf "%s" "$path" > "$1"; exec /bin/cat',
                    "sh", str(receipt),
                ]))
                env.update(COLLIE_TERMINAL_INPUT_PROOF="file-upload", COLLIE_UPLOAD_FIXTURE=str(picked),
                           COLLIE_UPLOAD_RECEIPT=str(receipt))
            elif mode in ("wheel", "wheel-momentum", "touch-latency", "touch-history-flick", "focus", "shared", "full-screen", "mouse-tracking", "copy", "render-cost", "paced-echo", "pan", "unfold", "search", "cursor", "font", "palette", "menu-overlays"):
                if mode in ("full-screen", "mouse-tracking"):
                    flags = "\\033[?1000h\\033[?1006h" if mode == "mouse-tracking" else "\\033[?1007h"
                    terminal("Input fixture", f'stty raw -echo; printf "\\033[?1049h{flags}TERMINAL_INPUT_READY"; '
                             'od -An -t x1 -N3; printf "\\r\\nWHEEL_REACHED_APP"; sleep 15')
                elif mode == "copy":
                    terminal("Input fixture", 'printf "TERMINAL_INPUT_READY\\nclip 日本 é\\n"; '
                             'printf "%040d\\nhard-break\\n" 0; '
                             'stty -echo; read -r ready; '
                             'geometry=$(stty size); columns=${geometry#* }; '
                             'printf "%0*dwrapped\\n" "$columns" 0; '
                             'exec /bin/cat')
                elif mode == "unfold":
                    program = r"""import os, signal
def draw(*args):
    cols, rows = os.get_terminal_size()
    with open("grid.log", "a") as log:
        print(cols, rows, file=log)
    ruler = "-" * (cols - 1) + "|"
    print(f"\033[2J\033[HTERMINAL_INPUT_READY\r\n{cols} x {rows}\r\n{ruler}\033[{rows};1H{ruler}\033[H", end="", flush=True)
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
"""
                    workspace = root / "Workspace"
                    workspace.mkdir()
                    terminal("Grid", f"cd {shlex.quote(str(workspace))} && stty raw -echo && exec " +
                             shlex.join([sys.executable, "-c", program]))
                elif mode == "pan":
                    terminal("Input fixture", 'stty raw -echo; printf "\\033[?1049h\\033[2JTERMINAL_INPUT_READY"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\\033[53;145HLIVE_EDGE"; '
                             'od -An -t x1 -N1 >/dev/null; printf "_OK"; sleep 15')
                elif mode == "render-cost":
                    terminal("Input fixture", 'i=0; while [ "$i" -lt 160 ]; do '
                             'printf "\\033[36m%03d\\033[0m | Collie | 日本語 | 1234567890 | Sample output fills the terminal viewport\\n" "$i"; '
                             'i=$((i + 1)); done; printf "TERMINAL_INPUT_READY\\n"; '
                             'stty raw -echo; exec /bin/cat')
                elif mode == "paced-echo":
                    program = r"""import os
import time

os.write(1, b"TERMINAL_INPUT_READY\r\n")
count = 0
while key := os.read(0, 1):
    assert key == b"x", key
    count += 1
    time.sleep(.006)
    os.write(1, f"[{count:03}]\r\n".encode())
"""
                    terminal("Input fixture", "stty raw -echo; exec " +
                             shlex.join([sys.executable, "-c", program]))
                elif mode == "search":
                    terminal("Different terminal", 'echo OTHER_SEARCH_FIXTURE; exec /bin/cat')
                    terminal("Input fixture", 'i=0; while [ "$i" -lt 400 ]; do '
                             'case "$i" in 15|190|371) printf "NeedleCase %03d 日本é\n" "$i" ;; '
                             '*) printf "ordinary line %03d\n" "$i" ;; esac; '
                             'i=$((i + 1)); done; stty -echo; echo TERMINAL_INPUT_READY; exec /bin/cat')
                elif mode == "cursor":
                    terminal("Input fixture", 'stty raw -echo; printf "\033[?12h\033[5 qTERMINAL_INPUT_READY"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\r\n\033[?12l\033[4 qSTEADY_UNDERLINE"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\r\n\033[?25lCURSOR_HIDDEN"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\r\n\033[?25h\033[2 qSTEADY_BLOCK"; exec /bin/cat')
                elif mode == "menu-overlays":
                    terminal("Menu focus fixture", 'echo MENU_FOCUS_READY; stty raw -echo; exec /bin/cat')
                elif mode == "palette":
                    terminal("Palette fixture",
                             'stty raw -echo; printf "DEFAULT_COLORS\r\n\033[48;2;0;0;0mEXPLICIT_BLACK\033[0m\r\n\033[32mDone\033[0m  \033[34mAgent\033[0m  \033[31mError\033[0m  \033[7mSelected\033[0m"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\033]11;rgb:16/23/29\007\r\nPROGRAM_BACKGROUND"; '
                             'od -An -t x1 -N1 >/dev/null; printf "\033]111\007\r\nRESET_COLORS"; exec /bin/cat')
                elif mode == "wheel-momentum":
                    history = 'i=0; while [ "$i" -lt 160 ]; do printf "history %03d\\n" "$i"; i=$((i + 1)); done; '
                    for name, marker in (("Original scroll", "FIRST_WHEEL_READY"),
                                         ("Other scroll", "SECOND_WHEEL_READY")):
                        terminal(name, history + f'printf "{marker}\\n"; exec /bin/cat')
                else:
                    terminal("Input fixture", 'i=0; while [ "$i" -lt 160 ]; do '
                             'printf "fixture history %03d\\n" "$i"; i=$((i + 1)); done; '
                             'stty -echo; echo TERMINAL_INPUT_READY; exec /bin/cat')
                env["COLLIE_TERMINAL_INPUT_PROOF"] = mode
            elif mode == "same-space-exit":
                def window(title, command):
                    return {"window_label": title, "layout": {"block": {
                        "flavor": "com.superlogical.terminal.shell", "label": title,
                        "options": {"shell": "none", "command": ["/bin/sh", "-c", command]},
                    }}}

                session = rpc("session.create", {"label": "Exit fixture", "initial_windows": [
                    window("Surviving PTY", "echo BACKUP_TERMINAL_READY; exec /bin/cat"),
                    window("Exiting PTY", "echo EXIT_TERMINAL_READY; read -r line"),
                ]})
                env["COLLIE_EXIT_PROOF"] = session["initial_windows"][1]["block_ids"][0]
                env["COLLIE_EXIT_SAME_SPACE"] = "1"
            elif mode == "first-space":
                env["COLLIE_FIRST_SPACE_PROOF"] = "1"
            elif mode != "workspace":
                if mode not in ("empty", "close-last"):
                    terminal("Surviving PTY", "echo BACKUP_TERMINAL_READY; exec /bin/cat")
                env["COLLIE_EXIT_PROOF"] = terminal("Exiting PTY",
                                                     "echo EXIT_TERMINAL_READY; read -r line")
            if mode == "close-last":
                env["COLLIE_CLOSE_LAST"] = "1"
            if mode == "empty":
                env["COLLIE_EXIT_NO_BACKUP"] = "1"
            else:
                env.pop("COLLIE_EXIT_NO_BACKUP", None)
            proof = Path(f"artifacts/terminal-{mode}").resolve() if mode in CAPTURE_PROOFS else root / "proof"
            if mode == "prefs-lock":
                with subprocess.Popen([str(binary), "--proof", str(proof)], env=env) as ui:
                    def until_file(name, seconds):
                        deadline = time.monotonic() + seconds
                        while not (root / name).is_file():
                            if ui.poll() is not None or time.monotonic() > deadline:
                                raise AssertionError(f"Collie did not reach {name} within {seconds} seconds")
                            time.sleep(.025)

                    try:
                        until_file("prefs-ready", 10)
                        settings.mkdir(parents=True, exist_ok=True)
                        with (settings / ".command.lock").open("a+b") as lock:
                            fcntl.flock(lock, fcntl.LOCK_EX)
                            started = time.monotonic()
                            (root / "prefs-locked").touch()
                            until_file("prefs-responsive", 2)
                            print(f"Rex echoed the keystroke in {(time.monotonic() - started) * 1000:.0f} ms while settings were locked")
                            assert ui.poll() is None, "The app closed before flushing its queued settings"
                        assert ui.wait(timeout=10) == 0
                    finally:
                        if ui.poll() is None:
                            ui.terminate()
                            ui.wait(timeout=5)
                assert json.loads((settings / "command.json").read_text())["inspector"] is False
                print("PASS settings persist after a competing writer releases the lock")
                return
            proof_command = [str(binary), "--proof", str(proof)]
            if mode == "ime":
                proof_command[1:1] = ["--profile", "phone-ime-fixture"]
                path = settings / "profiles" / "phone-ime-fixture" / "command.json"
                ready = root / "terminal-drafts-ready"
                with subprocess.Popen(proof_command, env=dict(env, COLLIE_TERMINAL_DRAFT_CRASH_READY=str(ready))) as ui:
                    try:
                        deadline = time.monotonic() + 15
                        while not ready.is_file() and ui.poll() is None and time.monotonic() < deadline:
                            time.sleep(.02)
                        assert ready.is_file(), "Collie did not finish editing the drafts"
                        while ui.poll() is None and time.monotonic() < deadline:
                            if path.is_file():
                                saved = json.loads(path.read_text())
                                drafts = saved.get("terminal_drafts", {}).get("phone-rex-test", [])
                                if {entry["text"] for entry in drafts} == {
                                    "Keep this with the first terminal", "次の質問について"
                                }:
                                    break
                            time.sleep(.02)
                        else:
                            raise AssertionError("Unsent drafts did not reach disk before process death")
                        assert ui.poll() is None, "Collie exited before the fixture could stop it"
                    finally:
                        if ui.poll() is None:
                            ui.kill()
                        ui.wait(timeout=5)
                subprocess.run(proof_command, env=dict(env, COLLIE_REOPEN_TERMINAL_DRAFTS="1"),
                               timeout=15, check=True)
                return
            if mode == "search":
                # Exercise the Android sheet and system Back with the same live scrollback.
                subprocess.run([str(binary), "--profile", "phone-find", "--proof", str(proof / "android")],
                               env=dict(env, COLLIE_TERMINAL_INPUT_PROOF="search-phone"),
                               timeout=30, check=True)
            result = subprocess.run(proof_command, env=env, timeout=35,
                                    stdout=subprocess.PIPE if mode == "unfold" else None, text=True)
            if result.stdout:
                print(result.stdout, end="")
            if result.returncode:
                rpc("server.version", {})
                print("The disposable Rex control API remains available after the UI failure.", flush=True)
            result.check_returncode()
            if mode == "unfold":
                # A settled screenshot misses an intermediate SIGWINCH that
                # reflows the live shell with the previous display's sidebar.
                # Opening the keyboard can also change rows without a reflow.
                def changes(columns):
                    result = []
                    for value in columns:
                        if not result or value != result[-1]:
                            result.append(value)
                    return result

                settled = changes(re.findall(r"^\S+ grid \((\d+),", result.stdout, re.MULTILINE))
                sizes = (workspace / "grid.log").read_text().splitlines()
                received = changes(size.split()[0] for size in sizes)
                # Ignore the initial shell and the previous owner's preview.
                assert settled and settled[0] in received, (received, settled)
                actual = received[received.index(settled[0]):]
                assert actual == settled, f"Unexpected live terminal reflow: {actual}, expected {settled}"
                print("PASS live terminal columns", " → ".join(actual))
            if mode in ("file-upload", "image-upload"):
                args = shlex.split(receipt.read_text())
                assert len(args) == 1, args
                uploaded = Path(args[0])
                assert uploaded.is_absolute() and uploaded.read_bytes() == picked.read_bytes()
                print("PASS terminal upload preserves the exact selected file")
            if mode == "journal":
                summary = Path(__file__).with_name("journal-summary.py")
                exported = subprocess.check_output([sys.executable, str(summary), "--json"],
                                                   env=env, text=True, timeout=5)
                report = json.loads(exported)
                assert report["active_days"] == 1 and report["records"] > 5
                assert {item["action"]: item["count"] for item in report["leader_actions"]} == {
                    "finder": 1, "new_shell": 2,
                }
                assert report["unbound_keys"] == {"q": 1}
                assert report["overlays"]["shell_launch"]["done"]["count"] == 1
                assert report["overlays"]["shell_launch"]["cancel"]["count"] == 1
                assert report["overlays"]["repositories"]["cancel"]["count"] == 1
                assert report["overlays"]["finder"]["done"]["count"] == 1
                assert report["overlays"]["finder"]["cancel"]["count"] == 1
                controls = {(item["control"], item["panel"]) for item in report["controls"]}
                assert ("close-shortcuts", "dialog") in controls and any(
                    name == "space-row" for name, _ in controls), report["controls"]
                assert "Panel layout fixture" not in exported and "PRIVATE_" not in exported
                print("PASS the journal summary reads actual Collie events and emits aggregate counts")
            if mode in ("panels", "profiles"):
                main = settings / "command.json"
                main_bytes = main.read_bytes()
                preferences = json.loads(main_bytes)
                if mode == "profiles":
                    preview = [str(binary), "--profile", "preview", "--proof", str(proof)]
                    subprocess.run(preview, env=dict(env, COLLIE_PANELS_PROOF="preview"), timeout=15, check=True)
                    subprocess.run(preview, env=dict(env, COLLIE_PANELS_PROOF="preview-reopen"), timeout=15, check=True)
                    saved = json.loads((settings / "profiles" / "preview" / "command.json").read_text())
                    assert saved["sidebar"] is True and saved["inspector"] is False
                    assert saved["last_target"] == preferences["last_target"]
                    assert main.read_bytes() == main_bytes, "The preview modified the main profile"
                    for args in [["--profile"], ["--profile", "../main"], ["--profile", "one", "--profile", "two"]]:
                        invalid = subprocess.run([str(binary), *args], capture_output=True, text=True, timeout=5)
                        assert invalid.returncode == 2 and "profile" in invalid.stderr.lower()
                    print("PASS preview settings are isolated, the Rex terminal is shared, and invalid profiles fail early")
                    assert preferences["sidebar"] is False and preferences["inspector"] is True
                env["COLLIE_PANELS_PROOF"] = f"reopen:{preferences['sidebar_width']}"
                subprocess.run([str(binary), "--proof", str(proof)], env=env, timeout=10, check=True)
            if mode == "ui-scale":
                saved = json.loads((settings / "command.json").read_text())
                assert saved["interface_scale"] == 90
                subprocess.run([str(binary), "--proof", str(proof)],
                               env=dict(env, COLLIE_UI_SCALE_PROOF="reopen"), timeout=10, check=True)
            if mode == "journal":
                saved = json.loads((settings / "command.json").read_text())
                assert saved["usage_journal"] is False
            if mode == "tab-scope":
                listed = rpc("session.list", {})["sessions"]
                assert [space["session_id"] for space in listed] == [
                    scenario["remote_space"], scenario["home"], scenario["solo_space"],
                ], listed
                with (settings / "command.json").open() as saved:
                    preferences = json.load(saved)
                    assert preferences["shell_tabs_all_spaces"] is False and preferences["sidebar_width"] == 96
                    assert preferences["spaces_collapsed"] is True
                scenario["reopen"] = True
                env["COLLIE_TAB_SCOPE_PROOF"] = json.dumps(scenario)
                subprocess.run([str(binary), "--proof", str(proof)], env=env, timeout=12, check=True)
            if mode == "split":
                fixture = json.loads(env["COLLIE_SPLIT_PROOF"])
                view = rpc("session.view", {"session_id": fixture["session"]})
                assert len(view["windows"]) == 2
                window = view["windows"][1]
                assert window["window_id"] == fixture["window"]
                label = "Pairing, lab" if os.environ.get("COLLIE_TEST_PREFIX_RENAME") else "Pairing lab"
                assert window["label"] == label
                before = window["layers"][0]["layout"]["split"]
                assert {before["before"]["block_id"], before["after"]["block_id"]} == {fixture["left"], fixture["right"]}
                if os.environ.get("COLLIE_TEST_PANE_DOCK") == "1":
                    assert before["direction"] == "vertical" and before["ratio"] == .5
                    assert before["after"]["block_id"] == fixture["right"]
                else:
                    assert .58 < before["ratio"] < .69
                assert window.get("zoomed_block_id") is None
        finally:
            rex_server.terminate()
            rex_server.wait(timeout=10)


if __name__ == "__main__":
    mode = sys.argv[2].removeprefix("--") if len(sys.argv) > 2 else "exit"
    with tempfile.TemporaryDirectory(prefix="collie-terminal-exit-") as temp:
        run(Path(sys.argv[1]).resolve(), Path(temp), mode)
