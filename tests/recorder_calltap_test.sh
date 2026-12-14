#!/usr/bin/env bash
# Builds the call recorder the way rec does, into a scratch data folder, and runs
# its own checks of timing, call-app matching and WAV writing. No audio is tapped.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=tests/testlib.sh
source "$root/tests/testlib.sh"

if [ "$(uname -s)" != Darwin ] || ! command -v xcrun >/dev/null 2>&1; then
  echo "ok - calltap tests skipped without macOS and its Command Line Tools"
  exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
built="$tmp/data/dotfiles/recorder/calltap"
build() { env -u REC_CALLTAP HOME="$tmp" XDG_DATA_HOME="$tmp/data" NOTES_DIR="$tmp/notes" "$root/bin/rec" __build; }

build
"$built" self-test
echo "ok - rec builds calltap, and calltap passes its own checks"

touch -t 202601010000 "$built"
stale="$(stat -f %m "$built")"
build
test "$(stat -f %m "$built")" -gt "$stale"
fresh="$(stat -f %m "$built")"
build
test "$(stat -f %m "$built")" -eq "$fresh"
echo "ok - rec rebuilds calltap only when its source is newer"

status=0
"$built" record 2>/dev/null || status=$?
assert_status "$status" 2
echo "ok - calltap refuses a call it doesn't understand"
