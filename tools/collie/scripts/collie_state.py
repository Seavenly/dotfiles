"""Paths for local Collie tools that read a desktop profile."""

import argparse
import os
from pathlib import Path
import re
import sys

from hq_legacy import migrated


def profile_name(value):
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,23}", value):
        raise argparse.ArgumentTypeError("Use a Collie profile name of 1 to 24 letters, digits, or hyphens.")
    return value


def profile_directory(profile):
    if sys.platform == "darwin":
        support = Path.home() / "Library/Application Support"
        root = migrated(support / "Rune Rex", support / "Collie")
    else:
        state = Path(os.environ.get("XDG_STATE_HOME", ""))
        if not state.is_absolute():
            state = Path.home() / ".local/state"
        root = migrated(state / "rune-rex", state / "collie")
    return root / "profiles" / profile if profile else root

