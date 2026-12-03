#!/usr/bin/env bash
# Install or update HQ on a Mac that runs its own Rex server, as a launchd
# agent of the current user. Rerun it after updating this source tree: it
# copies the host code again and restarts the agent.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "Use collie-hq.service with systemd on Linux." >&2; exit 69; }

label=local.collie.hq
# Collie was called Rune Rex; its HQ agent had this label.
old_label=local.rune-rex.hq
bin="$HOME/.local/bin"
agent="$HOME/Library/LaunchAgents/$label.plist"
log="$HOME/Library/Logs/collie-hq.log"
domain="gui/$(id -u)"
rex_cli=${REX_CLI:-"$HOME/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"}

# HQ needs Python 3.10 or newer, and launchd runs it without your shell's PATH,
# so the agent keeps an absolute interpreter path. A mise shim follows mise's
# global Python across upgrades; a versioned install path would not.
supported() { [[ "$1" == /* && -x "$1" ]] && "$1" -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; }
python=${COLLIE_HQ_PYTHON:-${RUNE_HQ_PYTHON:-}}
if [[ -z "$python" ]]; then
  for candidate in "$HOME/.local/share/mise/shims/python3" /opt/homebrew/bin/python3 /usr/local/bin/python3 "$(command -v python3 || true)"; do
    if supported "$candidate"; then python=$candidate; break; fi
  done
fi
supported "$python" ||
  { echo "Set COLLIE_HQ_PYTHON to an absolute path to Python 3.10 or newer." >&2; exit 69; }
# The installed collie-hq names this interpreter in its shebang, so shells with
# an older python3 first on PATH (macOS's own 3.9, Rex panes) still run it. A
# shebang can't hold whitespace.
[[ "$python" != *[[:space:]]* ]] ||
  { echo "COLLIE_HQ_PYTHON can't contain whitespace: collie-hq names it in its shebang." >&2; exit 69; }
[[ -x "$rex_cli" ]] ||
  { echo "Rex CLI not found at $rex_cli. Install Rex.app, or set REX_CLI." >&2; exit 69; }

mkdir -p "$bin" "$(dirname "$agent")" "$(dirname "$log")"
for module in scripts/hq_*.py; do
  install -m 644 "$module" "$bin/${module##*/}"
done
host=$(mktemp)
trap 'rm -f "$host"' EXIT
{ printf '#!%s\n' "$python"; tail -n +2 scripts/hq-host.py; } > "$host"
install -m 755 "$host" "$bin/collie-hq"
# Agents started under Rune Rex call ~/.local/bin/rune-hq from their hooks.
ln -sfn collie-hq "$bin/rune-hq"
# HQ and the Collie bundle find Rex as ~/.local/bin/rex. Never replace a real file.
if [[ -e "$bin/rex" && ! -L "$bin/rex" ]]; then
  echo "Keeping the existing $bin/rex; HQ uses it." >&2
else
  ln -sfn "$rex_cli" "$bin/rex"
fi

agent_path="$bin:$HOME/.local/share/mise/shims:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
/usr/bin/python3 - "$agent" "$label" "$python" "$bin/collie-hq" "$agent_path" "$HOME" "$log" <<'PY'
import plistlib
import sys

agent, label, python, hq, path, home, log = sys.argv[1:]
with open(agent, "wb") as handle:
    plistlib.dump({
        "Label": label,
        "ProgramArguments": [python, hq, "serve"],
        "EnvironmentVariables": {"PATH": path},
        "WorkingDirectory": home,
        "Umask": 0o077,
        "RunAtLoad": True,
        "KeepAlive": {"SuccessfulExit": False},
        "ThrottleInterval": 10,
        "StandardOutPath": log,
        "StandardErrorPath": log,
    }, handle)
PY
plutil -lint -s "$agent"

# Stop the old agent, and Rune Rex's, completely before loading the new code.
for stale in "$old_label" "$label"; do
  launchctl bootout "$domain/$stale" 2>/dev/null || true
  for _ in {1..40}; do
    launchctl print "$domain/$stale" >/dev/null 2>&1 || break
    sleep .25
  done
done
rm -f "$HOME/Library/LaunchAgents/$old_label.plist"
listener() { lsof -nP -t -iTCP:8765 -sTCP:LISTEN 2>/dev/null | head -1; }
if [[ -n "$(listener)" ]]; then
  echo "Another process (pid $(listener)) holds 127.0.0.1:8765. Stop it, then rerun this script." >&2
  exit 69
fi
launchctl bootstrap "$domain" "$agent"
for _ in {1..40}; do
  pid=$(launchctl print "$domain/$label" 2>/dev/null | awk '$1 == "pid" { print $3; exit }')
  if [[ -n "$pid" && "$(listener)" == "$pid" ]]; then
    echo "HQ running from $bin/collie-hq on 127.0.0.1:8765 (launchd $label, pid $pid, log $log)."
    exit 0
  fi
  sleep .25
done
echo "HQ did not start listening on 127.0.0.1:8765; see $log." >&2
exit 70
