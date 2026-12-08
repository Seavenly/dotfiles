#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
venv="${XDG_DATA_HOME:-$HOME/.local/share}/dotfiles/recorder-venv"

if [[ ! -x "$venv/bin/python" ]]; then
  echo "ok - recorder transcription tests skipped without the optional environment"
  exit 0
fi

"$venv/bin/python" "$root/tests/recorder_transcribe_test.py"
echo "ok - recorder transcription gates call echo, splits speaker turns and names voices"
