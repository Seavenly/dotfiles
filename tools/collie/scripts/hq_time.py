"""Parse durations and wall-clock deadlines in the Rex host's timezone."""

from dataclasses import dataclass
from datetime import date, datetime, time, timedelta
from decimal import Decimal
from math import ceil
import re

MAX_SECONDS = 31 * 86400
SPAN = re.compile(
    r"(?:in\s+)?"
    r"(?:(\d+)\s*(?:weeks?|wks?|w)\s*)?"
    r"(?:(\d+(?:\.\d+)?)\s*(?:days?|d)\s*)?"
    r"(?:(\d+(?:\.\d+)?)\s*(?:hours?|hrs?|h)\s*)?"
    r"(?:(\d+)\s*(?:minutes?|mins?|m))?"
)
WEEKDAYS = ("monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday")
MONTHS = ("january", "february", "march", "april", "may", "june", "july", "august",
          "september", "october", "november", "december")


@dataclass(frozen=True)
class Day:
    date: date
    repeat_days: int = 0


def clock(value):
    if value == "noon":
        return time(12)
    if value == "midnight":
        return time(0)
    if re.fullmatch(r"[0-9]{3,4}", value):
        value = f"{value[:-2]}:{value[-2:]}"
    match = re.fullmatch(r"([0-9]{1,2})(?::([0-9]{2}))?\s*(am|pm|a|p)?", value)
    if match is None:
        return None
    hour, minute, meridiem = int(match[1]), int(match[2] or "0"), match[3]
    if meridiem:
        if not 1 <= hour <= 12:
            return None
        hour = hour % 12 + (12 if meridiem.startswith("p") else 0)
    return time(hour, minute) if hour < 24 and minute < 60 else None


def prefix(name, values):
    name = name.removesuffix(".")
    if len(name) < 3:
        return None
    return next((index for index, value in enumerate(values) if value.startswith(name)), None)


def next_month_day(month, day, today):
    try:
        date(2000, month, day)
    except ValueError as error:
        raise ValueError("Enter a valid calendar date.") from error
    for year in range(today.year, min(today.year + 8, 9999) + 1):
        try:
            candidate = date(year, month, day)
        except ValueError:
            continue  # February 29 in a common year.
        if candidate >= today:
            return candidate
    raise ValueError("That date is outside the supported calendar.")


def calendar_day(value, today):
    first, space, remainder = value.partition(" ")
    if space and prefix(first, WEEKDAYS) is not None:
        value = remainder
    if re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", value):
        try:
            return date.fromisoformat(value)
        except ValueError as error:
            raise ValueError("Enter a valid calendar date.") from error
    if match := re.fullmatch(r"([0-9]{1,2})/([0-9]{1,2})", value):
        return next_month_day(int(match[1]), int(match[2]), today)
    parts = value.split()
    if len(parts) == 2:
        for word, number in (parts, parts[::-1]):
            month = prefix(word, MONTHS)
            match = re.fullmatch(r"([0-9]{1,2})(?:st|nd|rd|th)?", number)
            if month is not None and match:
                return next_month_day(month + 1, int(match[1]), today)
    return None


def read_day(value, today):
    if value == "today":
        return Day(today)
    if value in ("tomorrow", "tmr", "tmrw"):
        return Day(today + timedelta(days=1))
    weekday = prefix(value, WEEKDAYS)
    if weekday is not None:
        return Day(today + timedelta(days=(weekday - today.weekday()) % 7), repeat_days=7)
    parsed = calendar_day(value, today)
    return Day(parsed) if parsed is not None else None


def wall_candidates(day, clock_time, zone):
    wall = datetime.combine(day, clock_time)
    results = set()
    for fold in (0, 1):
        stamp = int(wall.replace(tzinfo=zone, fold=fold).timestamp())
        if datetime.fromtimestamp(stamp, zone).replace(tzinfo=None) == wall:
            results.add(stamp)
    return sorted(results)


def wall_deadline(day, clock_time, now):
    stamp = now.timestamp()
    attempts = (0, day.repeat_days) if day.repeat_days else (0,)
    for offset in attempts:
        current = day.date + timedelta(days=offset)
        choices = wall_candidates(current, clock_time, now.tzinfo)
        if forward := next((choice for choice in choices if choice > stamp), None):
            return forward
        if choices and not day.repeat_days:
            return choices[-1]
        if not choices and (not day.repeat_days
                            or datetime.combine(current, clock_time) > now.replace(tzinfo=None)):
            raise ValueError("That time is skipped by the Rex host's clock. Choose another time.")
    raise ValueError("Choose a future time.")


def parse(value, now=None, default_time=time(9)):
    """Return a Unix deadline and whether the expression names a wall-clock time."""
    if not isinstance(value, str) or not 1 <= len(value) <= 128:
        raise ValueError("Enter a duration or a date and time.")
    now = datetime.now() if now is None else now
    normalized = " ".join(value.casefold().replace(",", " ").split())
    if match := SPAN.fullmatch(normalized):
        if any(part is not None for part in match.groups()):
            scale = (604800, 86400, 3600, 60)
            seconds = ceil(sum(Decimal(part or "0") * unit for part, unit in zip(match.groups(), scale)))
            if not 1 <= seconds <= MAX_SECONDS:
                raise ValueError("A duration must be between one second and 31 days.")
            return ceil(now.timestamp() + seconds), False

    parts = [part for part in normalized.split() if part not in ("at", "on")]
    subject = " ".join(parts)
    if parsed_time := clock(subject):
        return wall_deadline(Day(now.date(), repeat_days=1), parsed_time, now), True
    if day := read_day(subject, now.date()):
        return wall_deadline(day, default_time, now), True
    for pivot in range(1, len(parts)):
        left, right = " ".join(parts[:pivot]), " ".join(parts[pivot:])
        for day_text, time_text in ((left, right), (right, left)):
            if (parsed_time := clock(time_text)) and (day := read_day(day_text, now.date())):
                return wall_deadline(day, parsed_time, now), True
    raise ValueError("Use a duration like 2h30m or a Rex host time like Friday 3pm.")
