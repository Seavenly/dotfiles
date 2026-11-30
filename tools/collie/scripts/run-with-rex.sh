#!/usr/bin/env bash
# Use the Mac Rex client's existing SSH socket for both the terminal and HQ.
set -euo pipefail
# Collie was called Rune Rex: honour settings under the old names.
for old in $(compgen -e); do
  case $old in
    RUNE_REX_*) new=COLLIE_${old#RUNE_REX_} ;;
    RUNE_HQ_*) new=COLLIE_HQ_${old#RUNE_HQ_} ;;
    *) continue ;;
  esac
  [[ -n ${!new+set} ]] || export "$new=${!old}"
done
cd "$(dirname "$0")/.."
socket=${COLLIE_SOCKET:?Set COLLIE_SOCKET to the Rex SSH socket on this Mac}
export COLLIE_HQ_TOKEN_FILE=${COLLIE_HQ_TOKEN_FILE:-"$PWD/hq.token"}
client=${COLLIE_CLIENT:-"$PWD/rex"}
desktop=${COLLIE_BINARY:-"$PWD/collie"}
remote_port=${COLLIE_HQ_PORT:-8765}
local_port=${COLLIE_LOCAL_HQ_PORT:-0}
[[ "$remote_port" =~ ^[1-9][0-9]{0,4}$ && "$remote_port" -le 65535 ]] ||
  { echo "Invalid HQ server port." >&2; exit 64; }
[[ "$local_port" =~ ^(0|[1-9][0-9]{0,4})$ && "$local_port" -le 65535 ]] ||
  { echo "Invalid local HQ port." >&2; exit 64; }
[[ -S "$socket" ]] || { echo "Connect to the host in Rex first." >&2; exit 69; }
[[ -r "$COLLIE_HQ_TOKEN_FILE" ]] || { echo "The local HQ token file is missing." >&2; exit 69; }
export COLLIE_SOCKET="$socket"
rex() { "$client" --server "$socket" "$@"; }
scratch=$(mktemp -d /tmp/collie-hq.XXXXXX)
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
if ! reply=$(rex --timeout 5s api call session.create '{"label":"Collie HQ connection"}'); then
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
export COLLIE_HQ_URL="$hq_url"
if [[ ${1-} == --forward-only ]]; then
  printf '%s\n' "$hq_url"
  # The desktop holds this pipe open while using the forward. Stop if either
  # side disappears so Collie can establish another forward on a fresh port.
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
