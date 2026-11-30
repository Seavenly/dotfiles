#!/bin/bash
# Send one readiness line and hold the SSH process until the parent drops stdin.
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
host=${COLLIE_SSH_HOST:?Missing SSH destination}
socket=${COLLIE_SOCKET:?Missing Collie socket path}
remote=${COLLIE_SSH_SOCKET:?Missing remote Rex socket path}
config=${COLLIE_SSH_CONFIG:-}
local_port=${COLLIE_LOCAL_HQ_PORT:-}
remote_port=${COLLIE_HQ_PORT:-}
report() { printf 'error: %s\n' "$1"; exit 69; }
[[ "$host" != -* && "$host" != *[[:space:]]* ]] || report "Use an SSH host or a host alias."
[[ "$remote" == /* && "$remote" != *:* ]] || report "Use an absolute remote Rex socket path without a colon."
[[ "$socket" == /* && "$socket" != *:* ]] || report "The local Rex socket path is invalid."
scratch=$(dirname "$socket")
log="$scratch/ssh.log"
if [[ -S "$socket" ]]; then rm -f -- "$socket"; fi
forward='' lifetime=''
cleanup() {
  if [[ -n "$lifetime" ]]; then kill "$lifetime" 2>/dev/null || true; wait "$lifetime" 2>/dev/null || true; fi
  if [[ -n "$forward" ]]; then
    kill "$forward" 2>/dev/null || true
    wait "$forward" 2>/dev/null || true
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
args=(-nNT -x -a -S none -o ControlMaster=no -o ForkAfterAuthentication=no
      -o BatchMode=yes -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes
      -o ConnectTimeout=6 -o ServerAliveInterval=12 -o ServerAliveCountMax=2
      -o StreamLocalBindUnlink=yes -L "$socket:$remote")
if [[ -n "$config" ]]; then
  args+=(-F "$config")
fi
if [[ -n "$local_port" ]]; then
  args+=(-L "127.0.0.1:$local_port:127.0.0.1:$remote_port")
fi
/usr/bin/ssh "${args[@]}" "$host" 2>"$log" &
forward=$!
for ((attempt=0; attempt<120; attempt++)); do
  if ! kill -0 "$forward" 2>/dev/null; then
    message=$(LC_ALL=C tr -d '\000-\010\013-\037\177' < "$log" | head -c 480 || true)
    report "${message%%$'\n'*}${message:+ }SSH could not open the Rex forward."
  fi
  if [[ -S "$socket" ]]; then
    if [[ -n "$local_port" ]]; then
      printf 'http://127.0.0.1:%s\n' "$local_port"
    else
      printf 'ready\n'
    fi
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
    exit 0
  fi
  sleep .1
done
report "SSH did not open the Rex socket in time."
