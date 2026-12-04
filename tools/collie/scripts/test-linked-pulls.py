#!/usr/bin/env python3
"""Check that Review reads how each PR a live task links stands, including one in a
repository Review doesn't watch, through HQ's real feed poll against a fake GitHub."""
from pathlib import Path
import re
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hq_review as review  # noqa: E402

WATCHED = "sample/alpha"
OTHER = "sample/infra"
LOGIN = "developer"
SETTINGS = review.Config(repositories=(WATCHED,), hours=None)


def listing(number):
    return {"number": number, "title": f"Queue PR {number}", "author": {"login": LOGIN},
            "isDraft": False, "reviewDecision": "REVIEW_REQUIRED", "updatedAt": "2026-11-20T12:00:00Z",
            "assignees": [], "reviewRequests": [], "labels": []}


def linked_pull(number, state="OPEN", decision="APPROVED", checks="SUCCESS"):
    return {"number": number, "updatedAt": "2026-11-21T12:00:00Z", "title": f"Linked PR {number}",
            "state": state, "isDraft": False, "reviewDecision": decision, "mergeable": "MERGEABLE",
            "author": {"login": LOGIN}, "labels": {"nodes": []},
            "latestOpinionatedReviews": {"pageInfo": {"hasPreviousPage": False},
                                         "nodes": [{"state": "APPROVED",
                                                    "author": {"login": "reviewer", "__typename": "User"}}]},
            "head": {"nodes": [{"commit": {"statusCheckRollup": {"state": checks}}}]}}


class GitHub:
    def __init__(self):
        self.pulls = {OTHER: {7: linked_pull(7), 8: linked_pull(8, state="MERGED")},
                      WATCHED: {9: linked_pull(9, decision="CHANGES_REQUESTED", checks="FAILURE")}}
        self.read = []
        self.failing = set()

    def __call__(self, name, *args, accept_partial=False, timeout=15):
        if args[:2] == ("api", "--hostname") and args[-1] == "user":
            return {"login": LOGIN}
        if args[:2] == ("pr", "list"):
            return [listing(1)] if args[args.index("--search") + 1].startswith(f"author:{LOGIN} ") else []
        query = next(arg[len("query="):] for arg in args if arg.startswith("query="))
        if "CollieLinkedPulls" not in query:
            return {"data": {"search": {"nodes": [], "pageInfo": {"hasNextPage": False}}}}
        owner = next(arg[len("owner="):] for arg in args if arg.startswith("owner="))
        name = next(arg[len("name="):] for arg in args if arg.startswith("name="))
        repo = f"{owner}/{name}"
        if repo in self.failing:
            raise OSError("GitHub is unavailable")
        numbers = [int(number) for number in re.findall(r"\bp([0-9]+): pullRequest", query)]
        self.read.append((repo, sorted(numbers)))
        return {"data": {"repository": {"nameWithOwner": repo, **{
            f"p{number}": self.pulls[repo][number] for number in numbers if number in self.pulls[repo]}}}}


def poll(feed, github):
    feed.run_json = github
    feed.poll_github(True)
    return feed.feed()


def main():
    review.config = lambda: SETTINGS
    links = [f"{OTHER}#7", f"{OTHER}#8", f"{WATCHED}#1", f"{WATCHED}#9"]
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        feed = review.Review(lambda name: name, root, lambda *_: None, lambda: links)
        feed.schedule = lambda refresh: None
        github = GitHub()
        state = poll(feed, github)
        linked = {row["key"]: row for row in state["linked_pulls"]}
        assert set(linked) == {f"{OTHER}#7", f"{WATCHED}#9"}, linked
        assert [row["key"] for row in state["pulls"]] == [f"{WATCHED}#1"], state["pulls"]
        assert linked[f"{OTHER}#7"]["decision"] == "APPROVED"
        assert linked[f"{OTHER}#7"]["signals"]["human_approval"] is True
        assert linked[f"{WATCHED}#9"]["signals"]["checks"] == "failing"
        assert sorted(github.read) == [(WATCHED, [9]), (OTHER, [7, 8])], github.read
        print("PASS a task's PRs outside the queue get their status, and only the queue lists queue PRs")

        github.read.clear()
        poll(feed, github)
        assert sorted(github.read) == [(WATCHED, [9]), (OTHER, [7])], github.read
        print("PASS a merged linked PR isn't read again")

        github.failing.add(OTHER)
        assert f"{OTHER}#7" in {row["key"] for row in poll(feed, github)["linked_pulls"]}
        github.failing.clear()
        print("PASS a linked PR keeps its last status when GitHub can't be read")

        restored = review.Review(lambda name: name, root, lambda *_: None, lambda: links)
        restored.schedule = lambda refresh: None
        assert {row["key"] for row in restored.feed()["linked_pulls"]} == {f"{OTHER}#7", f"{WATCHED}#9"}
        print("PASS linked PR status survives an HQ restart")

        links[:] = [f"{WATCHED}#1"]
        assert poll(feed, github)["linked_pulls"] == []
        print("PASS a PR no live task links drops out")


if __name__ == "__main__":
    main()
