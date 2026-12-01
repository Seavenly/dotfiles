#!/usr/bin/env python3
"""Check how HQ finds a PR's checkout on the Rex host: the folder named after the repository
first, with one git call, and a found checkout kept even when other lookups run out of time."""
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
host = runpy.run_path(str(SCRIPTS / "hq-host.py"), run_name="hq_host")
hq_git = host["hq_git"]
pr_checkout = host["pr_checkout"]


class Repositories:
    def __init__(self, paths):
        self.paths = [str(path) for path in paths]

    def for_lookup(self):
        return self.paths, False


def clone(root, name, origin):
    path = root / name
    subprocess.run(["git", "init", "-q", str(path)], check=True)
    subprocess.run(["git", "-C", str(path), "remote", "add", "origin", f"https://github.com/{origin}.git"],
                   check=True)
    return path


def counting(delay_for=()):
    calls = []
    original = hq_git.github_remotes

    def remotes(command, root, timeout=2):
        calls.append(Path(root).name)
        if Path(root).name in delay_for:
            time.sleep(timeout)
        return original(command, root, timeout)

    hq_git.github_remotes = remotes
    return calls, original


def main():
    git = hq_git.git_command("git")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        others = [clone(root, f"project-{index}", f"owner/project-{index}") for index in range(40)]
        checkout = clone(root, "service", "owner/service")

        calls, original = counting()
        try:
            assert pr_checkout(Repositories([*others, checkout]), git, "owner/service") == str(checkout)
        finally:
            hq_git.github_remotes = original
        assert calls == ["service"], calls
        print("PASS the checkout named after its repository is found with one git call")

        renamed = clone(root, "elsewhere", "owner/renamed")
        calls, original = counting()
        try:
            assert pr_checkout(Repositories([*others, renamed]), git, "owner/renamed") == str(renamed)
        finally:
            hq_git.github_remotes = original
        assert len(calls) == 41, calls
        print("PASS a checkout under another name is still found by asking every project")

        # Forty two-second lookups on twelve workers overrun the six-second deadline.
        slow = [f"project-{index}" for index in range(40)]
        calls, original = counting(delay_for=slow)
        try:
            found = pr_checkout(Repositories([renamed, *others]), git, "owner/renamed")
        finally:
            hq_git.github_remotes = original
        assert found == str(renamed), found
        print("PASS a checkout found before the deadline wins over lookups that ran out of time")

        calls, original = counting(delay_for=slow)
        try:
            pr_checkout(Repositories(others), git, "owner/missing")
        except ValueError as error:
            assert "timed out" in str(error), error
        else:
            raise AssertionError("a lookup that ran out of time found nothing yet didn't say so")
        finally:
            hq_git.github_remotes = original
        print("PASS a lookup that runs out of time without a match says it timed out")


if __name__ == "__main__":
    main()
