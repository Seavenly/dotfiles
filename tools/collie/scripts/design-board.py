#!/usr/bin/env python3
"""Build a phone-readable design board from Collie's Rune proof captures."""

import argparse
import base64
from html import escape
from pathlib import Path
import re
import subprocess


def picture(source, alt, crop=None):
    filter_ = f"crop={crop}" if crop else "scale='min(880,iw)':-2"
    image = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", source, "-vf", filter_, "-frames:v", "1",
        "-c:v", "libwebp", "-threads", "1", "-quality", "86", "-f", "webp", "pipe:1",
    ])
    encoded = base64.b64encode(image).decode("ascii")
    return f'<img alt="{escape(alt)}" src="data:image/webp;base64,{encoded}">'


SECTIONS = [
    ("Command", "command.png", [
        ("command.png", "Agent rail", "The active shell uses a salmon edge. A diamond and a written status identify the pending Codex request.", "248:168:4:124"),
        ("command.png", "Terminal header", "These quiet actions are a reference for other surface headers.", "323:33:759:44"),
    ]),
    ("Review", "review-patch.png", [
        ("review-queue.png", "Selected pull request", "Selection and keyboard focus coexist. The row also fits repository, age, provider and review state.", "322:143:4:43"),
        ("review-patch.png", "Patch lines", "Line numbers and changed spans carry meaning. Repeated outlines, headings and badges compete with the code.", "481:218:330:99"),
        ("review-queue.png", "Overview actions", "Retry and Draft replies share the same filled treatment even though they have different jobs.", "399:305:952:100"),
    ]),
    ("Today", "today.png", [
        ("today.png", "Triage rows", "The expanded row and the next keyboard target compete for attention.", "552:359:11:441"),
        ("today-feedback.png", "Undo feedback", "The action notice is useful. Filled buttons give Undo and Dismiss equal weight.", "342:127:679:507"),
    ]),
    ("Epic", "epic.png", [
        ("epic.png", "Story cards", "Strokes show dependencies. Status and action reasons both use saturated state colors.", "522:237:227:120"),
        ("epic.png", "Story actions", "Review and browser actions are quiet links. The dependency link reads like a large form action.", "318:499:1037:43"),
    ]),
    ("Shared controls", "park.png", [
        ("park.png", "Park dialog", "Blue confirmation appears in some forms. Suggestions, selection, focus and commitment need separate roles.", "526:438:417:201"),
        ("connection.png", "Dialog actions", "Keyboard focus clearly reaches Close. Copy details and Reconnect currently have the same weight.", "495:64:432:513"),
    ]),
    ("Report", None, [
        ("report.png", "Example report content", "Collie's checked-in example rendered in Chromium. Native WebKit chrome and the in-place comment editor require a Mac capture.", "448:487:14:5"),
    ]),
]

ROLES = (
    "CANVAS", "PANEL", "CHROME", "FIELD", "BORDER", "SELECTED",
    "TEXT", "PROSE", "MUTED", "QUIET", "ACCENT", "LINK", "PANE_FOCUS",
    "WORKING", "BLOCKED", "DONE", "DIFF_ADDED", "DIFF_REMOVED",
)


def swatches(theme_source):
    values = dict(re.findall(r'pub const (\w+): &str = "(#[0-9a-fA-F]{6})";',
                             theme_source.read_text()))
    return "".join(
        f'<li><i style="background:{values[role]}"></i>'
        f'<span>{role.replace("_", " ").title()}<br><code>{values[role]}</code></span></li>'
        for role in ROLES
    )


STYLES = """
:root { color-scheme: light dark; --paper: var(--background, #f6f5f1);
        --ink: var(--foreground, #25262b); --soft: var(--muted-foreground, #635f6b);
        --line: var(--border, #c7c4ce); }
@media (prefers-color-scheme: dark) {
  :root { --paper: var(--background, #171721); --ink: var(--foreground, #efedf6);
          --soft: var(--muted-foreground, #b5b1c6); --line: var(--border, #504b60); }
}
*, *::before, *::after { box-sizing: border-box; }
body { margin: 0; background: var(--paper); color: var(--ink); font: 16px/1.5 system-ui, sans-serif; }
main { max-width: 48rem; margin: auto; padding: clamp(12px, 4vw, 28px); }
header { padding-bottom: 16px; }
h1 { font-size: clamp(24px, 6.5vw, 42px); line-height: 1.13; margin: 0 0 8px; letter-spacing: -.035em; }
h2 { font-size: 21px; margin: 0 0 8px; }
h3 { font-size: 15px; margin: 0 0 6px; }
p { margin: 0; }
header p, .description, figcaption { color: var(--soft); }
nav { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 13px; }
a, summary { color: inherit; text-underline-offset: 3px; }
nav a { padding: 7px 9px; border: 1px solid var(--line); border-radius: 6px; font-size: 13px; text-decoration: none; }
a:focus-visible, summary:focus-visible { outline: 2px solid var(--primary, #7a66c4); outline-offset: 3px; }
section { border-top: 1px solid var(--line); padding: 16px 0; }
.specimens { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr)); gap: 15px; }
figure { min-width: 0; margin: 0; }
img { display: block; width: 100%; height: auto; border-radius: 5px; }
figcaption { font-size: 14px; margin-top: 7px; }
details { border-top: 1px solid var(--line); margin-top: 13px; padding-top: 7px; }
summary { cursor: pointer; font-size: 14px; padding: 6px 0; }
details img { margin-top: 6px; }
.swatches { display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr));
            padding: 0; list-style: none; gap: 8px; }
.swatches li { display: flex; align-items: center; gap: 8px; min-width: 0; font-size: 14px; }
.swatches i { border: 1px solid var(--line); border-radius: 4px; width: 34px; height: 34px; flex: none; }
code { font-size: 12px; }
"""


def render(captures, theme_source, revision):
    nav = []
    sections = []
    for index, (title, overview, specimens) in enumerate(SECTIONS):
        section_id = f"section-{index}"
        nav.append(f'<a href="#{section_id}">{escape(title)}</a>')
        cards = []
        for file, label, note, crop in specimens:
            capture = picture(captures / file, f"{label} in the baseline capture", crop)
            cards.append(f"<figure><h3>{escape(label)}</h3>{capture}"
                         f"<figcaption>{escape(note)}</figcaption></figure>")
        full = ""
        if overview:
            capture = picture(captures / overview, f"Complete {title} baseline capture")
            full = f"<details><summary>Full capture</summary>{capture}</details>"
        sections.append(f'<section id="{section_id}"><h2>{escape(title)}</h2>'
                        f'<div class="specimens">{"".join(cards)}</div>{full}</section>')
    nav.append('<a href="#colors">Color roles</a>')
    return f"""<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Collie design baseline</title>
<style>{STYLES}</style>
<main>
<header>
<h1>Collie design baseline</h1>
<p>Current components from {escape(revision)}, rendered in Rune with fixture data.</p>
<nav aria-label="Workspaces and components">{"".join(nav)}</nav>
</header>
{"".join(sections)}
<section id="colors">
<h2>Color roles</h2>
<p class="description">Rosé Pine Moon chrome. Terminal programs and report content have their own colors.</p>
<ul class="swatches">{swatches(theme_source)}</ul>
</section>
</main>
</html>
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", type=Path)
    parser.add_argument("theme_source", type=Path)
    parser.add_argument("revision")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    board = render(args.captures, args.theme_source, args.revision)
    if len(board.encode()) >= 512_000:
        parser.error("The inline board must be under 512 KB")
    args.output.write_text(board, encoding="utf-8")
