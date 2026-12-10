#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
venv="${XDG_DATA_HOME:-$HOME/.local/share}/dotfiles/recorder-venv"

if [[ ! -x "$venv/bin/python" ]]; then
  echo "ok - recorder capture tests skipped without the optional environment"
  exit 0
fi

PYTHONDONTWRITEBYTECODE=1 "$venv/bin/python" "$root/tests/recorder_capture_test.py"
echo "ok - recorder capture writes off the audio thread, notices a stalled device and picks the Mac's input"
