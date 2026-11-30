"""Collie was called Rune Rex. Keep folders made under the old name working."""

import os
from pathlib import Path


def migrated(old, new):
    """Move ``old`` to ``new`` once, then leave a link at ``old`` for app
    bundles, agent hooks and tools that still name it. When ``new`` already
    exists, ``old`` is left alone. Mirrors ``src/legacy.rs`` in the app."""
    old, new = Path(old), Path(new)
    if not new.exists() and old.is_dir() and not old.is_symlink():
        try:
            old.rename(new)
        except OSError:
            pass  # Another process moved it first, or the move isn't possible.
    if new.is_dir() and not os.path.lexists(old):
        try:
            old.symlink_to(new.name)
        except OSError:
            pass
    return new


def config_directory():
    """The host's Collie settings, such as today.json and review.json."""
    config = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config"))
    return migrated(config / "rune-rex", config / "collie")
