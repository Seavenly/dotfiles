"""Paths for local Rune tools that read a desktop profile."""

import argparse
import os
from pathlib import Path
import re
import sys


def profile_name(value):
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,23}", value):
        raise argparse.ArgumentTypeError("Use a Rune profile name of 1 to 24 letters, digits, or hyphens.")
    return value


def profile_directory(profile):
    if sys.platform == "darwin":
        root = Path.home() / "Library/Application Support/Rune Rex"
    else:
        state = Path(os.environ.get("XDG_STATE_HOME", ""))
        if not state.is_absolute():
            state = Path.home() / ".local/state"
        root = state / "rune-rex"
    return root / "profiles" / profile if profile else root
