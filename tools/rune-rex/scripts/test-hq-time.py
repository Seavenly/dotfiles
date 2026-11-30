#!/usr/bin/env python3
"""Exercise the documented wait grammar and host clock transitions."""

from datetime import datetime, time
from zoneinfo import ZoneInfo

from hq_time import parse

ZONE = ZoneInfo("America/New_York")


def local(value, fold=0):
    return datetime.fromisoformat(value).replace(tzinfo=ZONE, fold=fold)


def check(expression, expected, now, calendar=True, **kwargs):
    actual = parse(expression, now, **kwargs)
    assert actual == (int(expected.timestamp()), calendar), (
        expression, datetime.fromtimestamp(actual[0], ZONE), expected, actual[1]
    )


def rejects(expression, now, message=""):
    try:
        parse(expression, now)
    except ValueError as error:
        assert message in str(error), (expression, error)
    else:
        raise AssertionError(f"Accepted invalid time: {expression!r}")


now = local("2026-11-12 11:20")
for value, deadline in (
    ("9", "2026-11-13 09:00"), ("3:15pm", "2026-11-12 15:15"),
    ("Friday", "2026-11-13 09:00"), ("thu", "2026-11-19 09:00"),
    ("thu. 5pm", "2026-11-12 17:00"), ("jan 5", "2027-01-05 09:00"),
    ("nov 12", "2026-11-12 09:00"), ("2026-11-03", "2026-11-03 09:00"),
    ("today 8am", "2026-11-12 08:00"), ("AT 1430", "2026-11-12 14:30"),
    ("12am", "2026-11-13 00:00"), ("noon", "2026-11-12 12:00"),
    ("midnight", "2026-11-13 00:00"), ("2:30 p, Fri", "2026-11-13 14:30"),
    ("tmrw at 9am", "2026-11-13 09:00"), ("fri nov 20", "2026-11-20 09:00"),
    ("20th nov at 14:30", "2026-11-20 14:30"), ("11/20", "2026-11-20 09:00"),
):
    check(value, local(deadline), now)
check("fri", local("2026-11-13 17:00"), now, default_time=time(17))
for value, deadline in (
    ("in 2h", "2026-11-12 13:20"), ("90m", "2026-11-12 12:50"),
    ("1h30m", "2026-11-12 12:50"), ("in 3d", "2026-11-15 11:20"),
    ("2w", "2026-11-26 11:20"), ("1.5 hours", "2026-11-12 12:50"),
    ("1 wk 2 days 3 hr 4 min", "2026-11-21 14:24"),
):
    check(value, local(deadline), now, calendar=False)
for value in ("", "blah", "fri 25", "feb 30", "13/1", "25:00", "13pm",
              "in h", "14:3", "0pm", "24", "9:60", "32d", "1m 1h", "0m"):
    rejects(value, now)

spring = local("2026-03-08 01:30")
check("in 2h", local("2026-03-08 04:30"), spring, calendar=False)
rejects("today 2:30am", spring, "skipped")
fall = local("2026-11-01 01:45")
check("today 1:30am", local("2026-11-01 01:30", fold=1), fall)
print("PASS wait grammar, explicit past dates, DST gaps and overlaps, and elapsed durations")
