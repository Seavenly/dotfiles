#!/usr/bin/env bash
# Drives rec's start and stop against a stand-in for the recorder's Python, so no
# device, notification or real PID file is touched.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=tests/testlib.sh
source "$root/tests/testlib.sh"

tmp="$(mktemp -d)"
cleanup() {
  # A failed check can leave a stand-in recording running.
  local pid
  if [ -f "$tmp/run/rec.pid" ]; then
    for pid in $(head -n 2 "$tmp/run/rec.pid"); do
      kill -KILL "$pid" 2>/dev/null || true
    done
  fi
  rm -rf "$tmp"
}
trap cleanup EXIT
venv="$tmp/data/dotfiles/recorder-venv"
notes="$tmp/notes"
mkdir -p "$venv/bin" "$tmp/home" "$tmp/run" "$notes/raw/meetings"

# Device lookups answer from FAKE_* settings; record.py becomes a recorder that
# writes its file, hears sound (or not) and runs until interrupted.
cat >"$venv/bin/python" <<'PYTHON'
#!/usr/bin/env python3
import os, signal, sys, time
script = os.path.basename(sys.argv[1])
if script == "devices.py":
    sys.exit(1 if os.environ.get("FAKE_NO_MIC") else print("0 1 48000 Test Microphone"))
if script == "clean.py":
    sys.exit(1 if os.environ.get("FAKE_CLEAN") == "fail" else 0)
if script == "transcribe.py":
    if os.environ.get("FAKE_TRANSCRIBE") == "fail":
        sys.exit(1)
    print("  Remote meeting. In the room: Me. On the call: Speaker 1.")
    sys.exit(0)
args = sys.argv[2:]
# Refuse what the real recorder's argument parser would.
for flag in ("--device", "--channels", "--samplerate"):
    if flag in args and not args[args.index(flag) + 1].isdigit():
        print(f"record.py: error: argument {flag}: invalid int value", file=sys.stderr)
        sys.exit(2)
output = args[-1]
mode = os.environ.get("FAKE_MIC", "ok")
if "--started" in args:
    with open(args[args.index("--started") + 1], "w") as started:
        started.write("1000.0\n")
if mode == "crash":
    print("PortAudioError: Device unavailable [Error -9985]", file=sys.stderr)
    sys.exit(1)
open(output, "w").close()
if mode in ("ok", "stuck", "dies") and "--heard" in args:
    open(args[args.index("--heard") + 1], "w").close()
if mode == "dies":
    time.sleep(1.5)
    print("Recording stopped early: the device stopped sending audio for 5 s", file=sys.stderr)
    sys.exit(3)
if mode != "stuck":
    signal.signal(signal.SIGINT, lambda *_: sys.exit(0))
else:
    signal.signal(signal.SIGINT, signal.SIG_IGN)
while True:
    time.sleep(0.1)
PYTHON
chmod +x "$venv/bin/python"

# The call recorder answers macOS's permission from FAKE_ACCESS and FAKE_REQUEST,
# logs what it was asked, and records like the mic stand-in.
mkdir -p "$tmp/calltap-bin"
cat >"$tmp/calltap-bin/calltap" <<'PYTHON'
#!/usr/bin/env python3
import os, signal, sys, time
with open(os.environ["CALLTAP_LOG"], "a") as log:
    log.write(" ".join(sys.argv[1:]) + "\n")
command = sys.argv[1]
if command == "access":
    state = os.environ.get("FAKE_ACCESS", "granted")
    print(state)
    sys.exit({"granted": 0, "denied": 1}.get(state, 2))
if command == "request":
    sys.exit(0 if os.environ.get("FAKE_REQUEST", "grant") == "grant" else 1)
if os.environ.get("FAKE_SYS") == "crash":
    print("couldn't tap the call apps (Core Audio error -1)", file=sys.stderr)
    sys.exit(1)
open(sys.argv[2], "w").close()
signal.signal(signal.SIGINT, lambda *_: sys.exit(0))
while True:
    time.sleep(0.1)
PYTHON
chmod +x "$tmp/calltap-bin/calltap"
export REC_CALLTAP="$tmp/calltap-bin/calltap" CALLTAP_LOG="$tmp/calltap.log"

# Notifications are recorded rather than shown.
mkdir -p "$tmp/fake-bin"
cat >"$tmp/fake-bin/osascript" <<'SH'
#!/usr/bin/env bash
cat >/dev/null
shift
printf '%s | %s | %s\n' "$@" >>"$ALERTS"
SH
chmod +x "$tmp/fake-bin/osascript"
export ALERTS="$tmp/alerts"

run_rec() {
  env HOME="$tmp/home" XDG_DATA_HOME="$tmp/data" TMPDIR="$tmp/run/" NOTES_DIR="$notes" \
    REC_NOTIFY=0 REC_MIC_GRACE_SECONDS=1 REC_STOP_SECONDS=1 "$@" "$root/bin/rec" 2>&1
}
# Runs rec with arguments, in the same isolated setting.
rec_with() {
  env HOME="$tmp/home" XDG_DATA_HOME="$tmp/data" TMPDIR="$tmp/run/" NOTES_DIR="$notes" \
    REC_NOTIFY=0 "$root/bin/rec" "$@" 2>&1
}
recordings() { find "$notes/raw/meetings" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' '; }

output="$(run_rec)" || { echo "not ok - rec didn't start: $output"; exit 1; }
assert_contains "$output" "Recording started"
assert_contains "$output" "Mic: Test Microphone (device 0, 48000Hz)"
assert_contains "$output" "Call: what call apps play"
assert_not_contains "$output" "Note:"
test -f "$tmp/run/rec.pid"
folder="$(find "$notes/raw/meetings" -mindepth 1 -maxdepth 1 -type d)"
assert_contains "$(cat "$CALLTAP_LOG")" "record $folder/system.wav --align $folder/.mic-started"
output="$(run_rec)"
assert_contains "$output" "Recording stopped"
test ! -e "$tmp/run/rec.pid"
test -e "$folder/mic.wav" && test -e "$folder/system.wav" && test ! -e "$folder/mic.log"
test ! -e "$folder/.mic-started"
echo "ok - rec starts and stops a recording of the mic and the call apps, keeping no empty logs"

# A second recording in the same minute gets its own folder.
marker="$folder/keep"
touch "$marker"
run_rec >/dev/null
run_rec >/dev/null
test -e "$marker" && test "$(recordings)" -eq 2
rm -rf "$notes/raw/meetings"/*
echo "ok - rec never takes over another recording's folder"

expect_failure() {
  local expected="$1" status=0
  shift
  output="$(run_rec "$@")" || status=$?
  assert_status "$status" 1
  assert_contains "$output" "$expected"
  test ! -e "$tmp/run/rec.pid"
  test "$(recordings)" -eq 0
}
expect_failure "The microphone recorder stopped: PortAudioError: Device unavailable" FAKE_MIC=crash
expect_failure "The call recorder stopped: couldn't tap the call apps (Core Audio error -1)" FAKE_SYS=crash
expect_failure "The microphone is sending only silence" FAKE_MIC=silent
expect_failure "No microphone was found." FAKE_NO_MIC=1
echo "ok - rec says why a recording didn't start, and leaves nothing behind"

# While another rec holds the lock, a press is refused; a dead holder's lock is taken over.
sleep 30 &
holder=$!
mkdir "$tmp/run/rec.pid.lock"
echo "$holder" >"$tmp/run/rec.pid.lock/pid"
status=0
output="$(run_rec)" || status=$?
assert_status "$status" 1
assert_contains "$output" "already starting or stopping"
kill "$holder"
wait "$holder" 2>/dev/null || true
output="$(run_rec)"
assert_contains "$output" "Recording started"
echo "ok - rec takes a lock, so two quick presses can't start two recordings"

# A recorder that ignores the interrupt is killed rather than waited on forever.
run_rec >/dev/null
rm -rf "$notes/raw/meetings"/*
run_rec FAKE_MIC=stuck >/dev/null || true
output="$(run_rec)"
assert_contains "$output" "didn't stop on its own and was killed"
assert_contains "$output" "Recording stopped"
echo "ok - rec stops a stuck recorder instead of hanging"

# Hotkey and menu bar launches show nothing, so failures and results are notified.
alerting() {
  : >"$ALERTS"
  env PATH="$tmp/fake-bin:$PATH" HOME="$tmp/home" XDG_DATA_HOME="$tmp/data" TMPDIR="$tmp/run/" \
    NOTES_DIR="$notes" REC_MIC_GRACE_SECONDS=1 "$@" 2>&1 || true
}
if [ "$(uname -s)" = Darwin ]; then
  alerting FAKE_MIC=crash "$root/bin/rec" >/dev/null
  assert_contains "$(cat "$ALERTS")" "Recording didn't start | The microphone recorder stopped"
  post_dir="$notes/raw/meetings/post"
  mkdir -p "$post_dir"
  alerting FAKE_CLEAN=fail "$root/bin/rec" __post "$post_dir" >"$post_dir/post.log"
  assert_contains "$(cat "$post_dir/post.log")" "Cleaning failed; transcribing the uncleaned mic."
  assert_contains "$(cat "$ALERTS")" "Transcript ready | post: Remote meeting. In the room: Me. On the call: Speaker 1. | Glass"
  alerting FAKE_TRANSCRIBE=fail "$root/bin/rec" __post "$post_dir" >"$post_dir/post.log"
  assert_contains "$(cat "$ALERTS")" "Transcription failed | post: see $post_dir/post.log | Basso"
  rm -rf "$post_dir"
  echo "ok - rec notifies a failed start, and when background transcription ends"
fi

# Until it's stopped, a recording can't be cleaned or transcribed as the latest one.
run_rec >/dev/null
status=0
output="$(rec_with clean)" || status=$?
assert_status "$status" 1
assert_contains "$output" "is still recording"
run_rec >/dev/null
echo "ok - rec won't clean or transcribe a recording still going"

# The latest recording is the latest by name, whatever was touched last.
rm -rf "$notes/raw/meetings"/*
mkdir "$notes/raw/meetings/2026-01-05_1030" "$notes/raw/meetings/2026-01-05_1100" \
  "$notes/raw/meetings/2026-01-05_1100-2"
touch -t 202601060900 "$notes/raw/meetings/2026-01-05_1030"
touch -t 202601050900 "$notes/raw/meetings/2026-01-05_1100-2"
output="$(rec_with clean)"
assert_contains "$output" "Cleaning mic audio: $notes/raw/meetings/2026-01-05_1100-2"
rm -rf "$notes/raw/meetings"/*
echo "ok - rec takes the latest recording by its name"

# A recorder that ends on its own is reported when the recording stops.
run_rec FAKE_MIC=dies >/dev/null
sleep 2
output="$(run_rec)"
assert_contains "$output" "Warning: the mic track stopped early: the device stopped sending audio for 5 s"
rm -rf "$notes/raw/meetings"/*
echo "ok - rec reports a track that stopped early"

# macOS is asked once for System Audio Recording; without it only the mic is recorded.
: >"$CALLTAP_LOG"
run_rec FAKE_ACCESS=unknown >/dev/null
assert_contains "$(cat "$CALLTAP_LOG")" "request"
assert_contains "$(cat "$CALLTAP_LOG")" "record "
run_rec >/dev/null
: >"$CALLTAP_LOG"
output="$(run_rec FAKE_ACCESS=unknown FAKE_REQUEST=deny)"
assert_contains "$output" "Note: The app that started rec isn't allowed to record system audio, so only the mic is recorded."
assert_not_contains "$(cat "$CALLTAP_LOG")" "record "
output="$(run_rec)"
assert_contains "$output" "Recording stopped"
assert_not_contains "$output" "Warning"
rm -rf "$notes/raw/meetings"/*
echo "ok - rec asks once to record the call, and records only the mic when it may not"

if [ "$(uname -s)" = Darwin ]; then
  alerting FAKE_ACCESS=denied "$root/bin/rec" >"$tmp/started"
  assert_contains "$(cat "$tmp/started")" "Allow it in System Settings > Privacy & Security > Screen & System Audio Recording."
  assert_contains "$(cat "$ALERTS")" "Recording without call audio | The app that started rec isn't allowed"
  run_rec >/dev/null
  alerting "$root/bin/rec" __alert "Recording stopped early" "The mic recorder stopped"
  assert_contains "$(cat "$ALERTS")" "Recording stopped early | The mic recorder stopped | Basso"
  echo "ok - rec warns when the call can't be recorded, and passes on the recorder's alerts"
fi

output="$(rec_with help)"
assert_contains "$output" "Usage: rec"
echo "ok - rec help shows the usage"
