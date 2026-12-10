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
if sys.argv[1] == "-c":
    blackhole = "'BlackHole 2ch'" in sys.argv[2] or "'blackhole 2ch'" in sys.argv[2]
    if blackhole:
        sys.exit(1 if os.environ.get("FAKE_NO_BLACKHOLE") else print("1 2 48000"))
    sys.exit(1 if os.environ.get("FAKE_NO_MIC") else print("0 1 48000"))
script = os.path.basename(sys.argv[1])
if script == "clean.py":
    sys.exit(1 if os.environ.get("FAKE_CLEAN") == "fail" else 0)
if script == "transcribe.py":
    if os.environ.get("FAKE_TRANSCRIBE") == "fail":
        sys.exit(1)
    print("  Remote meeting. In the room: Me. On the call: Speaker 1.")
    sys.exit(0)
args = sys.argv[2:]
output = args[-1]
mode = os.environ.get("FAKE_MIC" if output.endswith("mic.wav") else "FAKE_SYS", "ok")
if mode == "crash":
    print("PortAudioError: Device unavailable [Error -9985]", file=sys.stderr)
    sys.exit(1)
open(output, "w").close()
if mode in ("ok", "stuck") and "--heard" in args:
    open(args[args.index("--heard") + 1], "w").close()
if mode != "stuck":
    signal.signal(signal.SIGINT, lambda *_: sys.exit(0))
else:
    signal.signal(signal.SIGINT, signal.SIG_IGN)
while True:
    time.sleep(0.1)
PYTHON
chmod +x "$venv/bin/python"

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
recordings() { find "$notes/raw/meetings" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' '; }

output="$(run_rec)"
assert_contains "$output" "Recording started"
test -f "$tmp/run/rec.pid"
output="$(run_rec)"
assert_contains "$output" "Recording stopped"
test ! -e "$tmp/run/rec.pid"
folder="$(find "$notes/raw/meetings" -mindepth 1 -maxdepth 1 -type d)"
test -e "$folder/mic.wav" && test ! -e "$folder/mic.log"
echo "ok - rec starts and stops a recording, keeping no empty recorder logs"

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
expect_failure "The call recorder (BlackHole) stopped: PortAudioError: Device unavailable" FAKE_SYS=crash
expect_failure "The microphone is sending only silence" FAKE_MIC=silent
expect_failure "No microphone was found." FAKE_NO_MIC=1
expect_failure "BlackHole 2ch, which records the call, isn't installed." FAKE_NO_BLACKHOLE=1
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
  echo "ok - rec notifies a failed start, and when background transcription ends"
fi
