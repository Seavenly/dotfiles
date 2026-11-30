#!/usr/bin/env bash
# Use the Mac Rex client's existing SSH socket for both the terminal and HQ.
set -euo pipefail
cd "$(dirname "$0")/.."
socket=${RUNE_REX_SOCKET:?Set RUNE_REX_SOCKET to the Rex SSH socket on this Mac}
export RUNE_REX_HQ_TOKEN_FILE=${RUNE_REX_HQ_TOKEN_FILE:-"$PWD/hq.token"}
client=${RUNE_REX_CLIENT:-"$PWD/rex"}
desktop=${RUNE_REX_BINARY:-"$PWD/rune-rex"}
remote_port=${RUNE_REX_HQ_PORT:-8765}
local_port=${RUNE_REX_LOCAL_HQ_PORT:-0}
[[ "$remote_port" =~ ^[1-9][0-9]{0,4}$ && "$remote_port" -le 65535 ]] ||
  { echo "Invalid HQ server port." >&2; exit 64; }
[[ "$local_port" =~ ^(0|[1-9][0-9]{0,4})$ && "$local_port" -le 65535 ]] ||
  { echo "Invalid local HQ port." >&2; exit 64; }
[[ -S "$socket" ]] || { echo "Connect to the host in Rex first." >&2; exit 69; }
[[ -r "$RUNE_REX_HQ_TOKEN_FILE" ]] || { echo "The local HQ token file is missing." >&2; exit 69; }
export RUNE_REX_SOCKET="$socket"
rex() { "$client" --server "$socket" "$@"; }
scratch=$(mktemp -d /tmp/rune-hq.XXXXXX)
forward='' lifetime='' session=''
cleanup() {
  if [[ -n "$lifetime" ]]; then kill "$lifetime" 2>/dev/null || true; wait "$lifetime" 2>/dev/null || true; fi
  if [[ -n "$forward" ]]; then kill "$forward" 2>/dev/null || true; wait "$forward" 2>/dev/null || true; fi
  if [[ -n "$session" ]]; then rex --timeout 3s session kill "$session" >/dev/null 2>&1 || true; fi
  rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
if ! reply=$(rex --timeout 5s api call session.create '{"label":"Rune HQ connection"}'); then
  echo "Rex could not start the HQ connection." >&2
  exit 69
fi
if ! session=$(python3 -c 'import json, sys; print(json.load(sys.stdin)["session_id"])' <<< "$reply"); then
  echo "Rex did not return the HQ connection session." >&2
  exit 69
fi
: >"$scratch/forward.log"
"$client" --server "$socket" forward open --session "$session" --no-open \
  --bind 127.0.0.1 --port "$local_port" "$remote_port" >"$scratch/forward.log" &
forward=$!
hq_url=''
for ((i=0;i<40;i++)); do
  kill -0 "$forward" 2>/dev/null || { echo "Rex could not forward the HQ port." >&2; exit 69; }
  if IFS= read -r endpoint <"$scratch/forward.log" &&
     [[ "$endpoint" =~ ^http://(127\.0\.0\.1|localhost):([1-9][0-9]{0,4})/?$ && "${BASH_REMATCH[2]}" -le 65535 ]]; then
    hq_url="http://127.0.0.1:${BASH_REMATCH[2]}"
    break
  fi
  sleep .25
done
if [[ -z "$hq_url" ]]; then
  echo "Rex did not report a local HQ port:" >&2
  head -c 500 "$scratch/forward.log" >&2
  exit 69
fi
export RUNE_REX_HQ_URL="$hq_url"
if [[ ${1-} == --forward-only ]]; then
  printf '%s\n' "$hq_url"
  # The desktop holds this pipe open while using the forward. Stop if either
  # side disappears so Rune can establish another forward on a fresh port.
  # Read the parent's lifetime pipe without a timeout. macOS Bash 3.2
  # returns the same status for a timed-out read and for EOF.
  exec 3<&0
  {
    IFS= read -r _ <&3 || true
    kill "$forward" 2>/dev/null || true
  } &
  lifetime=$!
  exec 3<&-
  wait "$forward" || true
else
  "$desktop" "$@"
fi
