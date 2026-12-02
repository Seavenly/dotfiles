#!/usr/bin/env python3
"""Verify Review reads more than one GitHub search page with local provider fixtures."""

from pathlib import Path
import tempfile

import hq_review as review

REPO = "sample/repository"
LOGIN = "developer"
SETTINGS = review.Config(repositories=(REPO,), hours=None)


def listing(number, updated="2026-11-21T12:00:00Z"):
    return {"number": number, "title": f"Pull request {number}", "author": {"login": "other"},
            "isDraft": False, "reviewDecision": "REVIEW_REQUIRED", "updatedAt": updated,
            "assignees": [], "reviewRequests": [{"login": LOGIN}], "labels": []}


def github_list_run(requests, searches):
    def run(*args, **_):
        if args[:3] == ("gh", "pr", "list"):
            query = args[args.index("--search") + 1]
            if query.startswith(f"review-requested:{LOGIN} "):
                limit = int(args[args.index("--limit") + 1])
                searches.append(limit)
                return requests[:limit]
            return []
        return {"data": {"search": {"nodes": [], "pageInfo": {"hasNextPage": False}}}}
    return run


def direct_requests():
    searches = []
    run = github_list_run([listing(number) for number in range(1, 52)], searches)
    rows, warnings, _, coverage = review.github_rows(run, REPO, LOGIN, SETTINGS, [], {})
    assert len(rows) == 51 and any(row["number"] == 51 for row in rows), len(rows)
    assert not warnings and not coverage
    assert len(searches) == 1
    print("PASS all 51 direct requests arrive without duplicating the search")


def capped_requests():
    previous, _, _, _ = review.github_rows(github_list_run([
        listing(777, "2026-11-20T12:00:00Z"), listing(888, "2026-11-22T12:00:00Z"),
    ], []), REPO, LOGIN, SETTINGS, [], {})
    searches = []
    run = github_list_run([listing(number) for number in range(1, review.SEARCH_LIMIT + 2)], searches)
    rows, warnings, _, coverage = review.github_rows(run, REPO, LOGIN, SETTINGS, previous, {})
    numbers = {row["number"] for row in rows}
    assert len(numbers) == review.SEARCH_LIMIT + 1 and 777 in numbers and 888 not in numbers
    assert review.SEARCH_LIMIT + 1 not in numbers and searches == [review.SEARCH_LIMIT + 1]
    assert not warnings and len(coverage) == 1 and "Review requested" in coverage[0]
    with tempfile.TemporaryDirectory() as directory:
        cache = Path(directory) / "review-feed.json"
        review.save_feed_cache(cache, SETTINGS.feed_key(), 1, 1, {REPO: rows}, warnings, {REPO: coverage})
        restored = review.load_feed_cache(cache, SETTINGS)
        assert restored[2] == {REPO: rows} and restored[4] == {REPO: coverage}
    caught_up, _, _, coverage = review.github_rows(github_list_run([listing(1)], []),
                                                    REPO, LOGIN, SETTINGS, rows, {})
    assert [row["number"] for row in caught_up] == [1] and not coverage
    print("PASS a capped search reports its scope, preserves uncrawled cached results, and clears them after a complete read")


def activity_pages():
    cursors = []

    def run(*args, **options):
        assert 0 < options["timeout"] <= 15
        cursor = next((arg.removeprefix("cursor=") for arg in args if arg.startswith("cursor=")), None)
        cursors.append(cursor)
        if cursor:
            return {"data": {"search": {"nodes": [listing(51)],
                                        "pageInfo": {"hasNextPage": False}}}}
        return {"data": {"search": {"nodes": [listing(number) for number in range(1, 51)],
                                    "pageInfo": {"hasNextPage": True, "endCursor": "page-two"}}}}

    entries, incomplete = review.activity_rows(run, REPO, LOGIN, "is:open")
    assert len(entries) == 51 and cursors == [None, "page-two"] and incomplete is None

    def repeated(*args, **options):
        raw = run(*args, **options)
        raw["data"]["search"]["pageInfo"] = {"hasNextPage": True, "endCursor": "page-two"}
        return raw

    cursors.clear()
    entries, incomplete = review.activity_rows(repeated, REPO, LOGIN, "is:open")
    assert len(entries) == 51 and cursors == [None, "page-two"] and incomplete
    print("PASS activity follows the next cursor and discloses a malformed continuation")


if __name__ == "__main__":
    direct_requests()
    capped_requests()
    activity_pages()
