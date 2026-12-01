#!/usr/bin/env python3
"""Summarize the local Collie journal without exposing tasks or terminal content."""

import argparse
from collections import Counter, defaultdict
from datetime import date, datetime, timedelta
import json
from pathlib import Path
import re
from statistics import median

from collie_state import profile_directory, profile_name


LAYOUTS = {"command", "today", "review", "epic", "notifications"}
PANELS = {"terminal", "agent", "tuicr", "sidebar", "inspector", "brief", "triage",
          "queue", "patch", "graph", "story", "report", "dialog", "toolbar"}
PROGRAMS = {"terminal", "claude", "codex"}
OVERLAYS = {"finder", "shortcuts", "agent_launch", "shell_launch", "repositories", "park_task"}
LEADER_KEY = re.compile(r"""[A-Za-z0-9?\\:/.,+%"-]|ctrl-[blp]|(?:shift-)?(?:left|right|up|down)""")
CONTROL = re.compile(r"[a-z][a-z0-9-]{0,63}")
AWAY_MS = 30 * 60 * 1000
BOUNCE_MS = 30 * 1000


def records(directory, first, last):
    for offset in range((last - first).days + 1):
        day = first + timedelta(days=offset)
        path = directory / f"events-{day.isoformat()}.jsonl"
        if not path.is_file() or path.is_symlink():
            continue
        with path.open("rb") as stream:
            for line in stream:
                try:
                    entry = json.loads(line)
                    stamp = datetime.fromisoformat(entry["t"].replace("Z", "+00:00"))
                    local_day = stamp.astimezone().date() if stamp.tzinfo else None
                except (UnicodeError, ValueError, KeyError, TypeError, AttributeError,
                        RecursionError, OverflowError):
                    continue
                if local_day and first <= local_day <= last:
                    yield day.isoformat(), entry


def milliseconds(value):
    return value if type(value) is int and 0 <= value <= 2**63 - 1 else None


def choice(record, key, accepted):
    value = record.get(key)
    return value if isinstance(value, str) and value in accepted else None


def opaque(value):
    return value if isinstance(value, str) and len(value) <= 80 else None


def position(record):
    layout = choice(record, "layout", LAYOUTS)
    panel = choice(record, "panel", PANELS)
    if layout and panel:
        return (layout, panel, choice(record, "kind", PROGRAMS),
                opaque(record.get("space")), opaque(record.get("tab")))
    return None


def durations(samples):
    values = sorted(samples)
    return {"count": len(values), "median_ms": median(values) if values else None,
            "p90_ms": values[(9 * len(values) - 1) // 10] if values else None}


class Focus:
    def __init__(self):
        self.layout = Counter()
        self.panel = Counter()
        self.program = Counter()
        self.switches = Counter({"layout": 0, "space": 0, "tab": 0})
        self.bounces = Counter()
        self.away = 0
        self.reset()

    def reset(self):
        self.before = self.previous = None

    def visit(self, entry):
        current = position(entry)
        elapsed = milliseconds(entry.get("prev_ms"))
        if current is None or self.previous is None or elapsed is None:
            self.reset()
            self.previous = current
            return
        layout, panel, program, _, _ = self.previous
        if elapsed > AWAY_MS:
            self.away += elapsed
        else:
            self.layout[layout] += elapsed
            self.panel[panel] += elapsed
            if program:
                self.program[program] += elapsed
        for index, name in ((0, "layout"), (3, "space"), (4, "tab")):
            left, right = self.previous[index], current[index]
            if left is not None and right is not None and left != right:
                self.switches[name] += 1
        if self.before == current and current != self.previous and elapsed < BOUNCE_MS:
            self.bounces[f"{current[0]}/{current[1]} via {layout}/{panel}"] += 1
        self.before, self.previous = self.previous, current

    def summary(self):
        return {"layout_ms": dict(self.layout), "panel_ms": dict(self.panel),
                "program_ms": dict(self.program), "away_ms": self.away,
                "switches": dict(self.switches), "bounces": dict(self.bounces.most_common(10))}


def summarize(directory, first, last):
    focus = Focus()
    actions = Counter()
    controls = Counter()
    unbound = Counter()
    opened = Counter()
    outcomes = defaultdict(list)
    waits = defaultdict(list)
    starts = count = 0
    active = set()
    for day, entry in records(directory, first, last):
        event = entry.get("ev")
        if event == "start":
            starts += 1
        elif event == "action":
            key, action = entry.get("key"), entry.get("act")
            if (entry.get("via") == "leader"
                    and isinstance(key, str) and LEADER_KEY.fullmatch(key)
                    and isinstance(action, str) and re.fullmatch(r"[a-z][a-z0-9_-]{0,63}", action)):
                actions[(key, action)] += 1
        elif event == "control":
            name, panel = entry.get("control"), choice(entry, "panel", PANELS)
            via = choice(entry, "via", {"pointer", "keyboard"})
            if isinstance(name, str) and CONTROL.fullmatch(name) and panel and via:
                controls[(name, panel, via)] += 1
        elif event == "leader.unbound":
            key = entry.get("key")
            if isinstance(key, str) and len(key) == 1 and 32 < ord(key) < 127:
                unbound[key] += 1
        elif event == "focus":
            focus.visit(entry)
        elif event == "overlay.open":
            if role := choice(entry, "role", OVERLAYS):
                opened[role] += 1
        elif event == "overlay.close":
            role = choice(entry, "role", OVERLAYS)
            outcome = choice(entry, "outcome", {"done", "cancel"})
            elapsed = milliseconds(entry.get("ms"))
            if role and outcome and elapsed is not None:
                outcomes[(role, outcome)].append(elapsed)
        elif event == "agent.wait":
            elapsed = milliseconds(entry.get("ms"))
            if (status := choice(entry, "status", {"blocked", "done"})) and elapsed is not None:
                seen = milliseconds(entry.get("seen_ms"))
                waits[status].append((elapsed, seen if seen is not None and seen <= elapsed else None))
        else:
            continue
        count += 1
        active.add(day)
    overlays = {}
    for role in sorted(OVERLAYS):
        done = durations(outcomes[(role, "done")])
        cancel = durations(outcomes[(role, "cancel")])
        if opened[role] or done["count"] or cancel["count"]:
            overlays[role] = {"opened": opened[role], "done": done, "cancel": cancel}
    return {
        "from": first.isoformat(), "through": last.isoformat(), "records": count,
        "active_days": len(active), "starts": starts,
        "leader_actions": [{"key": key, "action": action, "count": amount}
                           for (key, action), amount in actions.most_common(15)],
        "unbound_keys": dict(unbound.most_common(15)),
        "controls": controls_used(controls),
        "focus": focus.summary(), "overlays": overlays,
        "waits": {status: {
            **durations(elapsed for elapsed, _ in samples),
            "unseen": durations(elapsed for elapsed, seen in samples if seen is None),
            "first_look": durations(seen for _, seen in samples if seen is not None),
        } for status, samples in sorted(waits.items())},
    }


def controls_used(counts, limit=30):
    """The controls chosen most, each with where it sits and how it was reached."""
    totals = Counter()
    for (name, panel, via), amount in counts.items():
        totals[(name, panel)] += amount
    return [{"control": name, "panel": panel, "count": total,
             "pointer": counts[(name, panel, "pointer")], "keyboard": counts[(name, panel, "keyboard")]}
            for (name, panel), total in sorted(totals.items(), key=lambda item: (-item[1], item[0]))[:limit]]


def seconds(ms):
    return "n/a" if ms is None else f"{ms / 1000:.1f}s"


def markdown(summary):
    lines = [
        "# Collie usage",
        f'{summary["from"]} to {summary["through"]}',
        "",
        f'{summary["records"]} events across {summary["active_days"]} days. {summary["starts"]} workspace entries.',
    ]
    if summary["active_days"] < 2:
        lines.append("Less than two days have recorded events.")
    focus = summary["focus"]
    for heading, key in (("Focus by workspace", "layout_ms"), ("Focus by pane", "panel_ms"),
                         ("Focus by program", "program_ms")):
        if focus[key]:
            lines += ["", f"## {heading}", ""]
            lines.extend(f"- {name} · {seconds(ms)}"
                         for name, ms in sorted(focus[key].items(), key=lambda item: (-item[1], item[0])))
    if focus["away_ms"]:
        lines.append(f'- Away · {seconds(focus["away_ms"])}')
    if any(focus["switches"].values()):
        lines += ["", "## Focus switches", ""]
        lines.extend(f"- {name} · {count}" for name, count in focus["switches"].items())
        lines.extend(f"- Returned quickly to {name} · {count}" for name, count in focus["bounces"].items())
    if summary["leader_actions"]:
        lines += ["", "## Ctrl-A actions", ""]
        lines.extend(f'- {item["key"]} · {item["action"]} · {item["count"]}'
                     for item in summary["leader_actions"])
    if summary["controls"]:
        lines += ["", "## Controls", ""]
        lines.extend(f'- {item["control"]} · {item["panel"]} · {item["count"]}'
                     f' ({item["pointer"]} pointer, {item["keyboard"]} keyboard)'
                     for item in summary["controls"])
    if summary["unbound_keys"]:
        lines += ["", "## Unbound Ctrl-A keys", ""]
        lines.extend(f"- `{key}` · {count}" for key, count in summary["unbound_keys"].items())
    for role, data in summary["overlays"].items():
        heading = role.replace("_", " ").capitalize()
        lines += ["", f"## {heading}", "", f'- Opened · {data["opened"]}']
        for caption, outcome in (("Completed", "done"), ("Cancelled", "cancel")):
            stats = data[outcome]
            lines.append(f'- {caption} · {stats["count"]} · median {seconds(stats["median_ms"])}')
    if summary["waits"]:
        lines += ["", "## Agent waits", ""]
        for status, data in summary["waits"].items():
            lines.append(f'- {status.capitalize()} · {data["count"]} · median {seconds(data["median_ms"])}'
                         f' · p90 {seconds(data["p90_ms"])}')
            lines.append(f'  First look median {seconds(data["first_look"]["median_ms"])}'
                         f' · {data["unseen"]["count"]} without focus')
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--days", type=int, default=7, help="Days to include, including today (1 to 30)")
    parser.add_argument("--dir", type=Path, help="Read a particular journal directory")
    parser.add_argument("--profile", type=profile_name, help="Read a named Collie profile")
    parser.add_argument("--json", action="store_true", help="Print aggregate JSON")
    args = parser.parse_args()
    if not 1 <= args.days <= 30:
        parser.error("--days must be between 1 and 30")
    if args.dir and args.profile:
        parser.error("Choose --dir or --profile")
    today = date.today()
    result = summarize(args.dir or profile_directory(args.profile) / "journal", today - timedelta(days=args.days - 1), today)
    print(json.dumps(result, indent=2) if args.json else markdown(result))


if __name__ == "__main__":
    main()
