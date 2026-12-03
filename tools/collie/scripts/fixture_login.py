"""A login profile for a test's fixture shell.

HQ starts its terminals from the user's login shell, which takes PATH from the user's profile:
on macOS, /etc/zprofile's path_helper first puts the system folders and Homebrew ahead of
whatever PATH the shell inherited, then the user's profile adds theirs. A fixture that puts
stub tools first on PATH describes that as its user's profile, so its terminals find the stubs
as a user's terminals find their own tools."""
import os
from pathlib import Path
import shlex


def keep_path(env, directory):
    """Have `env`'s login zsh end its profile with `env`'s PATH, and return `env`."""
    directory = Path(env.get("ZDOTDIR") or directory)
    directory.mkdir(parents=True, exist_ok=True)
    (directory / ".zprofile").write_text(f"export PATH={shlex.quote(env['PATH'])}\n")
    env["ZDOTDIR"] = str(directory)
    return env
