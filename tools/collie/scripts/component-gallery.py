#!/usr/bin/env python3
"""Capture native Collie controls and optionally check against reviewed renders."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile


# Keep time-dependent labels and animated cursors out of the regression matrix.
SCREENS = {
    "STATES": [
        ("phone-connecting", "Connecting"),
        ("phone-offline", "Disconnected"),
        ("phone-offline-short", "Connection · keyboard"),
        ("offline-195", "Connection · hinge and keyboard"),
        ("phone-empty", "Empty workspace"),
        ("wide-command", "Desktop Command"),
        ("wide-today", "Desktop Today"),
        ("wide-review", "Desktop Review"),
        ("wide-epic", "Desktop Epic"),
    ],
    # These suites first assert the complete trajectory, including reduced motion.
    # Keep intermediate frames in the gallery so reviewers can see overlap and clipping.
    "DRAWER_MOTION": [
        ("today-mobile-sessions-0", "Sessions · first frame"),
        ("today-mobile-sessions-3", "Sessions · frame 4"),
        ("today-mobile-details-0", "Details · first frame"),
        ("today-mobile-details-3", "Details · frame 4"),
    ],
    "COMPOSER_MOTION": [
        ("folded-open-05", "Keys · opening"),
        ("folded-close-05", "Keys · closing"),
        ("expanded-open-05", "Expanded draft"),
        ("regular-open-05", "Wide keyboard"),
        ("draft-expand-05", "Draft · expanding"),
        ("draft-middle-keys", "Draft · mid-edit"),
        ("draft-collapse-16", "Draft · collapsed"),
        ("unfolded-open-16", "Inner display · Keys"),
    ],
    "SERVER_UI": [
        ("servers-usage", "Agent usage · selected server"),
        ("about-offline", "About Collie · update unavailable"),
        ("servers-phone-195", "Server directory · narrow"),
        ("servers-desktop", "Server directory · desktop"),
    ],
    "STATUS_MOTION": [
        ("status-instant-0", "Status · first frame"),
        ("status-narrow-11", "Status · narrow"),
        ("notice-narrow", "Scrollable warning"),
        ("notice-drawer", "Warning deferred in drawer"),
        ("status-hinge-11", "Status · hinge"),
        ("show-finder-0", "Finder · first frame"),
        ("finder-commands-0", "Commands · same backdrop"),
        ("commands-toggle-280", "Commands · narrow keyboard"),
        ("palette-close-0", "Dismissal · first frame"),
        ("measure-256-clear", "Network controls · narrow"),
        ("settings-2", "Settings · wide touch"),
        ("inbox-filtered-short", "Notifications · keyboard"),
        ("inbox-history", "Notifications · History"),
        ("connection-entry", "Connection · Details"),
        ("connection-412", "Servers · cover"),
        ("connection-932", "Servers · wide"),
        ("connection-195", "Servers · hinge"),
        ("connection-search", "Servers · search"),
        ("about-phone", "About Collie · update action"),
        ("terminal-info-195", "Terminal details · hinge"),
        ("terminal-info-256", "Terminal details · narrow"),
        ("terminal-only-usage", "Usage · terminal connection"),
        ("task-resources-412", "Task links and pages · touch"),
        ("task-resources-256", "Task links and pages · narrow"),
    ],
    "DRAWER_MENU": [
        ("sessions-drawer", "Sessions"),
        ("sessions-drawer-drag", "Mid-drag"),
        ("sessions-drawer-closing", "Dismissal"),
        ("details-drawer", "Details"),
        ("agents-collapsed", "Collapsed"),
        ("agent-context-menu", "Context menu"),
    ],
    "FINDER_RETURN": [
        ("finder-previous", "Previous task"),
        ("finder-empty", "Finder · search commands"),
        ("finder-usage", "Commands · transferred query"),
        ("finder-filter-keyboard", "Filter above keyboard"),
        ("finder-short-scope", "Filter · clear above tall keyboard"),
        ("archive-folded", "Archive"),
        ("archive-keyboard", "Archive search"),
        ("archive-keyboard-actions", "Archive actions"),
    ],
    "FOLDED_TERMINAL": [
        ("folded-command", "Terminal"),
        ("folded-all-requests", "Pending request"),
        ("folded-request-preview", "Request preview"),
        ("folded-request-keyboard", "Request shortcuts"),
        ("folded-command-shared-grid", "Remote size"),
        ("folded-draft-drag", "Draft gesture"),
        ("folded-command-sheet-keys-reorder", "Reorder keys"),
        ("folded-keys-short", "Short editor"),
    ],
    "RESPONSIVE": [
        ("command-hinge-keyboard-scale125", "Hinge · 125%"),
        ("command-256-keyboard-scale125", "Narrow · 125%"),
        ("command-cutout-keyboard-scale80", "Cutout · 80%"),
        ("command-landscape-terminal-keys", "Landscape"),
        ("today-folded-125-keyboard", "Today · 125%"),
        ("palette-fold-keyboard", "Commands"),
        ("finder-fold-keyboard", "Task search"),
        ("settings-above-short-keyboard", "Settings"),
        ("settings-data-saver", "Network measurement"),
        ("shortcuts-search-touch", "Shortcut filter"),
        ("epic-phone-index", "Epic list"),
        ("review-phone", "Review"),
        ("review-queue-unfolded-touch", "Wide Review"),
        ("today-landscape-triage-keyboard", "Triage"),
        ("command-unfolded-touch", "Unfolded"),
        ("command-unfolded-details-touch", "Docked Details"),
        ("epic-phone-graph", "Epic graph"),
        ("terminal-actions-short-keyboard", "Actions"),
        ("notifications-fold-keyboard", "Notifications"),
    ],
}


def capture(binary, temp, screens):
    current = temp / "renders"

    def run(proof, destination):
        home = temp / f"home-{proof}"
        home.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith(("COLLIE_", "RUNE_REX_", "XDG_"))}
        env.update(HOME=str(home), COLLIE_DEMO="1")
        env[f"COLLIE_{proof}_PROOF"] = "1"
        subprocess.run([binary.resolve(), "--proof", destination], check=True, env=env)

    run("COMPONENT", current)
    if screens:
        manifest = current / "manifest.json"
        frames = json.loads(manifest.read_text())
        for proof, scenes in SCREENS.items():
            directory = temp / proof
            run(proof, directory)
            for key, scene in scenes:
                source = directory / f"{key}.png"
                width, height = struct.unpack(">II", source.read_bytes()[16:24])
                shutil.copyfile(source, current / source.name)
                frames.append(dict(id=key, scene=scene, layout=proof.title().replace("_", " "),
                                   width=width, height=height))
        manifest.write_text(json.dumps(frames, indent=2))
    return current


def load(directory):
    frames = {}
    for item in json.loads((directory / "manifest.json").read_text()):
        key = item["id"]
        if not re.fullmatch(r"[a-zA-Z0-9_-]+", key) or key in frames:
            raise ValueError(f"Invalid or duplicate frame {key!r}")
        frames[key] = item
    if not frames:
        raise ValueError("Empty gallery")
    return frames


def image(directory, key):
    data = (directory / f"{key}.png").read_bytes()
    return "data:image/png;base64," + base64.b64encode(data).decode("ascii")


def compare(current, baseline):
    new = load(current)
    old = load(baseline) if baseline else {}
    frames = []
    for key in dict.fromkeys([*new, *old]):
        after = image(current, key) if key in new else None
        before = image(baseline, key) if key in old else None
        if not baseline:
            status = "Capture"
        elif not before:
            status = "Added"
        elif not after:
            status = "Removed"
        elif before == after and new[key] == old[key]:
            status = "Matched"
        else:
            status = "Changed"
        frames.append(dict(new.get(key) or old[key], status=status, after=after,
                           before=before if before != after else None))
    return frames


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--screens", action="store_true", help="Include device proof scenes")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--record", type=Path, help="Save baseline in a new directory")
    group.add_argument("--baseline", type=Path, help="Compare with a saved baseline")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        current = capture(args.binary, Path(temp), args.screens)
        frames = compare(current, args.baseline)
        if args.record:
            shutil.copytree(current, args.record)
    template = Path(__file__).with_suffix(".html").read_text()
    payload = json.dumps(frames).replace("<", r"\u003c")
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(template.replace("__FRAMES__", payload))
    changes = [f["id"] for f in frames if f["status"] not in {"Matched", "Capture"}]
    print(f"{len(frames)} frames, {len(changes)} changed - {args.report}")
    if changes:
        print(*changes, sep="\n")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
