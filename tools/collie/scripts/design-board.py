#!/usr/bin/env python3
"""Build a phone-readable design board from Collie's Rune proof captures."""

import argparse
import base64
from html import escape
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


_ENCODING = None


def encoding():
    """WebP where ffmpeg can write it. Homebrew's ffmpeg has none, so there the board uses a
    64-colour PNG, which keeps interface text sharp and the board within its size."""
    global _ENCODING
    if _ENCODING is None:
        encoders = subprocess.run(["ffmpeg", "-hide_banner", "-encoders"], capture_output=True,
                                  text=True).stdout
        _ENCODING = ((["-c:v", "libwebp", "-quality", "86", "-f", "webp"], "image/webp", "")
                     if re.search(r"\blibwebp\b", encoders)
                     else (["-c:v", "png", "-pred", "mixed", "-f", "image2pipe"], "image/png",
                           ",split[a][b];[a]palettegen=max_colors=64:stats_mode=full[p];"
                           "[b][p]paletteuse=dither=none"))
    return _ENCODING


def picture(source, alt, crop=None):
    codec, media, palette = encoding()
    filter_ = (f"crop={crop}" if crop else "scale='min(880,iw)':-2") + palette
    image = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", source, "-vf", filter_, "-frames:v", "1",
        "-threads", "1", *codec, "pipe:1",
    ])
    encoded = base64.b64encode(image).decode("ascii")
    return (
        '<div class="capture">'
        f'<button type="button" aria-label="Zoom: {escape(alt)}" aria-pressed="false" disabled>'
        f'<img alt="{escape(alt)}" src="data:{media};base64,{encoded}">'
        '</button></div>'
    )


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

CURRENT = [
    ("Command", None, [
        ("terminal-tabs.png", "Terminal selection", "The active tab stays selected under the pointer. The task rail keeps the active shell visible while a different agent needs attention.", "508:179:2:42"),
        ("palette-hover.png", "Keyboard result and pointer hover", "The accent edge and stronger fill show which command Return will run. The pointer can skim another result without moving keyboard selection.", "548:132:406:74"),
        ("git-find.png", "Inspector search", "Find leaves room for the matching files. Escape restores the Git toolbar and returns focus to Find.", "260:328:780:48"),
        ("approval.png", "A pending approval", "The agent and request stay visible above the actions. Moving keyboard focus leaves the neighboring requests in place.", "260:284:780:48"),
        ("approval.png", "Parked tasks", "Each countdown sits beside its task. The current task can show more of its note, and help gives the exact deadline.", "260:178:780:315"),
        ("empty-command.png", "An empty workspace", "A terminal-only profile offers one main action after Rex confirms the space list. If a space survives, the action opens a shell there.", "330:188:464:238"),
    ]),
    ("Review", None, [
        ("patch-options.png", "Patch options", "Go to file and Find in patch are one step away. Other actions open in the same menu, and Search covers every group.", "416:351:621:44"),
        ("find-match.png", "Exact match in the patch", "The outline follows the matching text into view, including on long lines in a split patch. Escape keeps the selected line in place.", "416:180:734:91"),
        ("patch-picker.png", "Files and hunks from a report", "The chosen scope and highlighted match are distinct. The count keeps missing files visible while the user browses the linked changes.", "478:250:16:91"),
        ("empty-queue.png", "An empty Review queue beside a patch", "The queue gives setup guidance while the open patch remains in view.", "650:230:2:42"),
        ("linked-patch.png", "Linked excerpt", "The report link opens the related files and hunks. A slim edge marks the exact change.", "660:221:3:88"),
        ("ask.png", "Question with exact context", "The editor names the file, side, line and recipient. Paste to agent places the draft in the linked terminal for a final Return.", "550:336:5:142"),
        ("ask-error.png", "A paste that needs a retry", "The short editor keeps the source, note, error and actions visible. The draft still has its full context for copying or retrying.", "494:416:8:7"),
        ("paste-wait.png", "A paste in progress", "The footer shows the paste in progress and keeps every action in place until Rex responds.", "494:325:8:52"),
        ("paste-ready.png", "Ready in the linked terminal", "The receiving terminal shows when the prompt is ready for a final Return.", "418:84:622:504"),
        ("side-handoff.png", "Send cue beside the patch", "The short cue leaves room for the receiving agent, Questions, and the route to Command.", "375:98:1125:114"),
        ("agent-questions.png", "A question from the linked agent", "The compact preview gives the recommended choice. Keyboard focus enters the reading pane so paging leaves the patch and terminal in place.", "301:153:738:485"),
        ("agent-switcher.png", "Switch the linked terminal", "The current agent's name opens the chooser. Keyboard focus distinguishes the next choice from the active terminal.", "460:145:316:490"),
        ("review-threads.png", "Discussion and source", "The author and the exact patch link share one line. The thread text has the width of the pane.", "696:245:337:383"),
        ("drafts.png", "Filtered review drafts", "Source and Edit stay beside the selected draft. Filter and scope belong in the header.", "602:204:219:218"),
        ("draft-actions.png", "Draft action scopes", "More separates actions on the selected draft from actions on the review. Deleting a filtered set asks for the exact count.", "602:314:219:163"),
        ("entry-removal.png", "Queue entry confirmation", "The destructive action uses a danger fill. The quieter Cancel receives keyboard focus.", "460:112:333:112"),
    ]),
    ("Today", None, [
        ("triage.png", "Expanded item and focus", "The accent edge marks the expanded item, while the outline marks the next keyboard target. The actions come before scrollable history.", "552:346:13:441"),
        ("latest-update.png", "Latest inbox update", "The selected item shows its latest update and the count. The full history opens from the same row.", "460:416:0:224"),
        ("recent-actions.png", "Undo a specific triage decision", "The outline identifies the decision. The footer shows that Return undoes it, and Escape closes recent actions.", "560:395:4:440"),
        ("inbox-source.png", "Exact source line", "The source starts at the cited line number even when the raw note wraps. Page Down moves the source pane.", "460:154:0:49"),
        ("saving.png", "Pending inbox write", "Saving stays beside the item while its title and actions remain readable.", "552:196:13:440"),
        ("today-complete.png", "A completed triage list", "Later arrivals stay in the inbox. The completion message shows how many remain.", "460:120:0:218"),
    ]),
    ("Epic", None, [
        ("epic.png", "Epic completion", "The bar measures completed stories. The summary calls out work that needs attention, and cards retain their named states.", "554:230:192:51"),
        ("epic.png", "Story evidence", "The story detail shows the Epic driver's request beside the dependency graph.", "460:369:579:51"),
    ]),
    ("Shared controls", None, [
        ("close.png", "Safe confirmation", "The close dialog reads checkout details over a stable terminal grid. Cancel keeps keyboard focus while details appear.", "637:302:201:170"),
        ("shortcuts.png", "Search shortcuts", "The reference opens on search. Settings is a separate disclosure, and Escape folds it before leaving Shortcuts.", "714:263:163:63"),
        ("shortcuts-settings.png", "Shortcut settings", "Size and Theme share a row above three profile switches, even in a narrow window.", "532:159:14:62"),
        ("shortcuts-theme.png", "Theme choices", "The current theme has a check mark. Arrows browse the swatches, and Return applies the choice while keeping the shortcut search.", "250:212:172:117"),
        ("notifications.png", "Short notification list", "The heading and Close stay put when filtering. A short list shows its full alerts and their actions.", "466:347:22:42"),
        ("park-error.png", "Park validation", "The rejected wait keeps the entered PR and keyboard focus. The error stays above the actions as the form scrolls.", "472:402:19:14"),
    ]),
]

ROLES = (
    "CANVAS", "PANEL", "CHROME", "FIELD", "BORDER", "OPTION_HOVER", "SELECTED",
    "TEXT", "PROSE", "MUTED", "QUIET", "ACCENT", "LINK", "PANE_EDGE", "PANE_FOCUS",
    "PRIMARY", "PRIMARY_HOVER", "DANGER", "DANGER_HOVER", "ERROR_PANEL", "ERROR_TEXT",
    "WORKING", "BLOCKED", "DONE", "DIFF_ADDED", "DIFF_ADDED_FOCUS", "DIFF_ADDED_INLINE",
    "DIFF_REMOVED", "DIFF_REMOVED_FOCUS", "DIFF_REMOVED_INLINE",
)


def palette_values(theme_source, index=0):
    source = theme_source.read_text()
    if "palette! {" in source:
        roles = re.findall(r'^    (\w+): \w+ = \[([^\]\n]+)\];', source, re.MULTILINE)
        return {role: re.findall(r'"(#[\da-fA-F]{6})"', values)[index]
                for role, values in roles}
    return dict(re.findall(r'pub const (\w+): &str = "(#[0-9a-fA-F]{6})";', source))


def swatches(values, roles=ROLES):
    return "".join(
        f'<li><i style="background:{values[role]}"></i>'
        f'<span>{role.replace("_", " ").title()}<br><code>{values[role]}</code></span></li>'
        for role in roles
        if role in values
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
footer { padding: 8px 0; color: var(--soft); font-size: 13px; }
nav { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 13px; }
a, summary { color: inherit; text-underline-offset: 3px; }
nav a { padding: 7px 9px; border: 1px solid var(--line); border-radius: 6px; font-size: 13px; text-decoration: none; }
a:focus-visible, summary:focus-visible { outline: 2px solid var(--primary, #7a66c4); outline-offset: 3px; }
section { border-top: 1px solid var(--line); padding: 16px 0; }
.specimens { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 18rem), 1fr)); gap: 15px; }
figure { min-width: 0; margin: 0; }
img { display: block; width: 100%; height: auto; border-radius: 5px; }
.capture { max-width: 100%; overflow-x: auto; border-radius: 5px; }
.capture button { display: block; width: 100%; padding: 0; border: 0; background: transparent; appearance: none; }
.capture button:enabled { cursor: zoom-in; }
.capture button:focus-visible { outline: 2px solid var(--primary, #7a66c4); outline-offset: -3px; }
.capture button[aria-pressed="true"] { width: max-content; cursor: zoom-out; }
.capture button[aria-pressed="true"] img { width: auto; }
figcaption { font-size: 14px; margin-top: 7px; }
details { border-top: 1px solid var(--line); margin-top: 13px; padding-top: 7px; }
summary { cursor: pointer; font-size: 14px; padding: 6px 0; }
details .capture { margin-top: 6px; }
.swatches { display: grid; grid-template-columns: repeat(auto-fit, minmax(9rem, 1fr));
            padding: 0; list-style: none; gap: 8px; }
.swatches li { display: flex; align-items: center; gap: 8px; min-width: 0; font-size: 14px; }
.swatches i { border: 1px solid var(--line); border-radius: 4px; width: 34px; height: 34px; flex: none; }
code { font-size: 12px; }
"""


CAPTURE_SCRIPT = """<script>
for (const capture of document.querySelectorAll('.capture')) {
  const button = capture.querySelector('button');
  const image = capture.querySelector('img');
  function fit() {
    button.setAttribute('aria-pressed', 'false');
    capture.scrollLeft = 0;
  }
  function update() {
    button.disabled = image.naturalWidth <= capture.clientWidth;
    if (button.disabled) fit();
  }
  image.addEventListener('load', update);
  new ResizeObserver(update).observe(capture);
  update();
  button.addEventListener('click', () => {
    if (button.getAttribute('aria-pressed') === 'true') fit();
    else button.setAttribute('aria-pressed', 'true');
  });
}
</script>"""


def render(captures, theme_source, revision, components=SECTIONS,
           title="Collie design baseline"):
    nav = []
    sections = []
    for index, (area, overview, specimens) in enumerate(components):
        section_id = f"section-{index}"
        nav.append(f'<a href="#{section_id}">{escape(area)}</a>')
        cards = []
        for file, label, note, crop in specimens:
            capture = picture(captures / file, label, crop)
            cards.append(f"<figure><h3>{escape(label)}</h3>{capture}"
                         f"<figcaption>{escape(note)}</figcaption></figure>")
        full = ""
        if overview:
            capture = picture(captures / overview, f"Complete {area} capture")
            full = f"<details><summary>Full capture</summary>{capture}</details>"
        sections.append(f'<section id="{section_id}"><h2>{escape(area)}</h2>'
                        f'<div class="specimens">{"".join(cards)}</div>{full}</section>')
    nav.append('<a href="#colors">Color roles</a>')
    return f"""<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escape(title)}</title>
<style>{STYLES}</style>
<main>
<header>
<h1>{escape(title)}</h1>
<p>Tap a wide capture to zoom. Swipe sideways to explore.</p>
<nav aria-label="Workspaces and components">{"".join(nav)}</nav>
</header>
{"".join(sections)}
<section id="colors">
<h2>Color roles</h2>
<p class="description">Rosé Pine Moon chrome. Terminal programs and report content have their own colors.</p>
<ul class="swatches">{swatches(palette_values(theme_source))}</ul>
</section>
<footer>Rune captures from {escape(revision)} using fixture data.</footer>
</main>
{CAPTURE_SCRIPT}
</html>
"""


def render_current(captures, theme_source, revision):
    return render(captures, theme_source, revision, CURRENT, "Collie design system")


def capture_current(binary, destination):
    """Capture the current board from the same disposable fixtures used for UI proofs."""
    fixtures = [
        ("terminal-exit", "--workspace", {}, {
            "terminal-tabs.png": "artifacts/terminal-workspace/terminal-tab-selected-hover.png",
        }),
        ("terminal-exit", "--menu-overlays", {}, {
            "palette-hover.png": "artifacts/terminal-menu-overlays/palette-keyboard-and-pointer.png",
        }),
        ("terminal-exit", "--first-space", {}, {
            "empty-command.png": "artifacts/terminal-first-space/command-empty-125.png",
        }),
        ("terminal-exit", "--ui-scale", {}, {
            "shortcuts.png": "artifacts/terminal-ui-scale/shortcuts-interface-125.png",
            "shortcuts-settings.png": "artifacts/terminal-ui-scale/shortcuts-settings-narrow-125.png",
            "shortcuts-theme.png": "artifacts/terminal-ui-scale/shortcuts-theme-125.png",
        }),
        ("git-inspector", ".", {}, {
            "git-find.png": "command-git-search-125.png",
            "close.png": "command-close-assessment-125.png",
        }),
        ("hq-sessions", ".", {"COLLIE_TEST_COMMAND_WIDTH": "approval"}, {
            "approval.png": "approval/command-compact-requests-125.png",
        }),
        ("review", ".", {
            "COLLIE_TEST_REVIEW_AGENT_AUTO": "1",
            "COLLIE_LAPTOP_SCALE_PROOF": "1",
        }, {
            "patch-options.png": "review-laptop-125-options-keyboard.png",
        }),
        ("review", ".", {
            "COLLIE_TEST_REPORT_REVIEW_LINKS": "1",
            "COLLIE_TEST_PATCH_THEME_CAPTURE": "1",
            "COLLIE_TEST_REPORT_PASTE_GATE": "1",
        }, {
            "linked-patch.png": "patch-theme-moon.png",
            "ask.png": "review-ask-narrow-125.png",
            "ask-error.png": "review-long-ask-error-125.png",
            "paste-wait.png": "review-paste-pending-125.png",
            "paste-ready.png": "review-paste-ready-125.png",
            "patch-picker.png": "report-patch-linked-files-narrow.png",
        }),
        ("review", ".", {"COLLIE_TEST_REVIEW_QUESTION_PANE": "1"}, {
            "agent-questions.png": "questions-keyboard-focus.png",
        }),
        ("review", ".", {"COLLIE_TEST_REVIEW_COMPACT_AGENT_BAR": "1"}, {
            "agent-switcher.png": "review-agent-switcher-laptop-125.png",
        }),
        ("review", ".", {"COLLIE_TEST_REVIEW_AGENT_SIDE": "1"}, {
            "side-handoff.png": "review-agent-handoff-beside-125.png",
        }),
        ("review", ".", {"COLLIE_TEST_REVIEW_CALM": "1"}, {
            "review-threads.png": "review-overview-laptop-125.png",
        }),
        ("review", ".", {"COLLIE_TEST_AGENT_ACTIONS": "1"}, {
            "entry-removal.png": "agent-review-removal.png",
        }),
        ("hq-diff-context", ".", {}, {
            "empty-queue.png": "context-empty-queue.png",
        }),
        ("review", ".", {"COLLIE_TEST_NOTIFICATION_ROUTE": "1"}, {
            "notifications.png": "notification-center-compact-125.png",
        }),
        ("review", ".", {"COLLIE_PR_WAIT_PROOF": "1", "COLLIE_LAPTOP_SCALE_PROOF": "1"}, {
            "park-error.png": "park-error-125.png",
        }),
        ("review", ".", {"COLLIE_TEST_REVIEW_DRAFTS": "1"}, {
            "find-match.png": "review-find-unicode-split-125.png",
            "drafts.png": "review-drafts-filter-laptop-125.png",
            "draft-actions.png": "review-drafts-actions-laptop-125.png",
        }),
        ("today", ".", {}, {
            "triage.png": "today-keyboard-focused-item.png",
            "latest-update.png": "today-update-preview-125.png",
            "recent-actions.png": "today-recent-actions.png",
            "inbox-source.png": "today-source-line-125.png",
            "today-complete.png": "today-finished-inbox-backlog-125.png",
        }),
        ("today", ".", {"COLLIE_TEST_INBOX_COMMITS": "1"}, {
            "saving.png": "today-inbox-saving.png",
        }),
        ("epic", ".", {}, {
            "epic.png": "epic-laptop-request-125.png",
        }),
    ]
    excluded = ("COLLIE_", "RUNE_REX_", "RUNE_HQ_", "REX_", "TUICR_", "GIT_", "GH_", "GITHUB_",
                "CODEX_", "CLAUDE_", "OPENAI_", "ANTHROPIC_")
    environment = {
        key: value for key, value in os.environ.items() if not key.startswith(excluded)
    }
    scripts = Path(__file__).resolve().parent
    # Each fixture appends its own directory and socket name to TMPDIR.
    # Resolved: macOS keeps /tmp behind a link, and Git and HQ report the real folder.
    with tempfile.TemporaryDirectory(dir=Path("/tmp").resolve(), prefix="cb-") as root:
        captures = {}
        for index, (name, argument, flags, names) in enumerate(fixtures):
            work = Path(root) / str(index)
            work.mkdir()
            # A home of its own: on macOS Collie keeps its profile under ~/Library, which
            # ignores XDG, so a fixture would otherwise rewrite the real one.
            (work / "home").mkdir()
            env = dict(environment, **flags, TMPDIR=str(work), HOME=str(work / "home"),
                       XDG_CONFIG_HOME=str(work / "config"),
                       XDG_DATA_HOME=str(work / "data"),
                       XDG_STATE_HOME=str(work / "state"),
                       GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull,
                       PYTHONUNBUFFERED="1")
            # A fixture can fail a later check after taking the captures the board needs, as
            # some Linux-tuned layout checks do on macOS; only missing captures stop the board.
            result = subprocess.run([sys.executable, scripts / f"test-{name}.py", binary, argument],
                                    cwd=work, env=env)
            if result.returncode:
                print(f"warning: test-{name}.py {argument} {sorted(flags)} exited with "
                      f"{result.returncode}", file=sys.stderr)
            captures.update({label: work / image for label, image in names.items()})
        missing = [name for name, path in captures.items() if not path.is_file()]
        if missing:
            raise FileNotFoundError(f"Proof captures missing: {', '.join(missing)}")
        destination.mkdir(parents=True, exist_ok=True)
        for name, source in captures.items():
            shutil.copyfile(source, destination / name)


THEMES = [
    ("moon", "Rosé Pine Moon", "The default. Violet surfaces, salmon selection, and lavender focus."),
    ("graphite", "Graphite", "Blue-grey surfaces with a mint selection and focus."),
    ("warm", "Warm Charcoal", "Warm-grey surfaces with a peach selection and cream text."),
    ("paper", "Paper", "Ivory surfaces, plum focus, and soft green and rose diff lanes."),
    ("rex", "Rex Dark", "Neutral charcoal with a cool blue focus ring."),
    ("moshi", "Moshi Dark", "Nearly black surfaces, soft white text, and a green accent."),
    ("kanagawa", "Kanagawa Wave", "Ink-blue surfaces with warm ivory text and muted blue highlights."),
    ("midnight", "Midnight", "Deep navy surfaces with luminous cyan controls."),
    ("ember", "Ember", "Plum surfaces with coral accents and soft amber highlights."),
    ("porcelain", "Porcelain", "Cool white surfaces, blue-grey text and teal controls."),
]


def render_themes(captures, theme_source, revision, selected):
    choices, panels = [], []
    variants = [(index, key, title, description)
                for index, (key, title, description) in enumerate(THEMES)
                if key in selected]
    show_patch = all((captures / f"patch-theme-{key}.png").is_file() for _, key, _, _ in variants)
    show_command = all((captures / f"command-theme-{key}.png").is_file() for _, key, _, _ in variants)
    for index, key, title, description in variants:
        checked = " checked" if not choices else ""
        choices.append(f'<input class="theme-input" type="radio" name="theme" id="pick-{key}"{checked}>'
                       f'<label for="pick-{key}">{title}</label>')
        source = captures / f"theme-{key}.png"
        queue = picture(source, f"Focused Review queue in {title}", "326:282:3:44")
        detail = picture(source, f"Review overview and action in {title}", "516:370:330:44")
        full = picture(source, f"Complete Review window in {title}")
        patch = ""
        if show_patch:
            patch = picture(captures / f"patch-theme-{key}.png",
                            f"Report-linked patch with a selected addition in {title}", "560:246:237:97")
            patch = f"<details><summary>Report-linked patch</summary>{patch}</details>"
        command = ""
        if show_command:
            command = picture(captures / f"command-theme-{key}.png",
                              f"The same pending agent approval in {title}")
            command = f'<details class="theme-approval"><summary>Command approval</summary>{command}</details>'
        tokens = swatches(palette_values(theme_source, index),
                          ("CANVAS", "PANEL", "CHROME", "SELECTED", "LINK", "ACCENT", "TEXT",
                           "PRIMARY", "DANGER", "BLOCKED", "DIFF_ADDED", "DIFF_REMOVED"))
        panels.append(f'<section id="theme-{key}"><h2>{title}</h2>'
                      f'<p class="description">{description}</p>'
                      '<div class="specimens">'
                      f'<figure>{queue}<figcaption>Queue selection and keyboard focus</figcaption></figure>'
                      f'<figure>{detail}<figcaption>Primary action, status and thread link</figcaption></figure>'
                      '</div>'
                      f'{patch}{command}'
                      f'<details><summary>Color roles</summary><ul class="swatches">{tokens}</ul></details>'
                      f'<details><summary>Full capture</summary>{full}</details></section>')
    palette_source = captures / "theme-command-palette.png"
    palette = ""
    if palette_source.is_file():
        palette = picture(palette_source, "Theme choices in the command palette", "558:228:401:69")
    active_theme = ",\n".join(f"#pick-{key}:checked ~ .theme-panels #theme-{key}"
                              for _, key, _, _ in variants)
    return f"""<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Collie theme comparison</title>
<style>{STYLES}
.theme-input {{ position:absolute; width:1px; height:1px; opacity:0; }}
.theme-picker {{ display:grid; grid-template-columns:repeat(4,minmax(0,1fr)); gap:6px; }}
@media (max-width:540px) {{ .theme-picker {{ grid-template-columns:repeat(2,minmax(0,1fr)); }} }}
.theme-input + label {{ display:flex; justify-content:center; align-items:center; min-height:42px;
                        padding:6px 9px; border:1px solid var(--line); border-radius:6px;
                        cursor:pointer; font-size:14px; -webkit-tap-highlight-color:transparent; }}
.theme-input:focus-visible + label {{ outline:2px solid var(--primary, #7a66c4); outline-offset:2px; }}
.theme-input:checked + label {{ border-color:currentColor; font-weight:650;
                               background:color-mix(in srgb, var(--ink) 7%, transparent); }}
.theme-panels {{ grid-column:1 / -1; margin-top:6px; }}
.theme-panels section {{ display:none; }}
{active_theme} {{ display:block; }}
.specimens {{ align-items:start; margin-top:12px; }}
.theme-approval .capture {{ max-width:260px; }}
.theme-switch .capture {{ margin-top:10px; }}
</style>
<main>
<header>
<h1>Collie theme comparison</h1>
<p>Compare the same Review across themes. Tap a wide capture to zoom.</p>
</header>
<div class="theme-picker" role="group" aria-label="Theme">
{"".join(choices)}
<div class="theme-panels">{"".join(panels)}</div>
</div>
<section class="theme-switch">
<h2>Switch themes in Collie</h2>
<p>Open <strong>Theme</strong> in Shortcuts Settings, or search for <strong>interface theme</strong> in the command palette.</p>
{palette}
</section>
<footer>Rune captures from {escape(revision)} using fixture data.</footer>
</main>
{CAPTURE_SCRIPT}
</html>
"""


POLISH = [
    ("Command", "Finder narrows down from a fixed search field, so the caret keeps its position as results change.",
     [("finder.png", "Finder with the selected matching task", "630:148:365:70"),
      ("finder-before.png", "Earlier Finder at the same query", "630:148:365:347")]),
    ("Review", "The file and viewed progress stay together beneath continuous code when the file rail is hidden.",
     [("patch.png", "Current file and progress at the foot of the patch", "718:156:322:322"),
      ("patch-before.png", "Earlier file header above the patch", "718:168:322:51")]),
    ("Today", "Triage actions stay close to the task. The accent marks the expanded item and the outline marks the next keyboard target.",
     [("triage.png", "Expanded triage row and the separately focused row", "552:346:13:441"),
      ("triage-before.png", "Earlier triage row with actions below history", "552:346:13:441")]),
    ("Epic", "The story title leads. State glyphs and actionable evidence get the color.",
     [("epic.png", "Epic progress and the near dependency cards", "540:300:222:44"),
      ("epic-before.png", "Earlier Epic progress and story cards", "540:300:222:44")]),
    ("Draft library", "Search and the saved draft lead. Editing, copying, and deletion are quiet everyday actions.",
     [("drafts.png", "Draft library with a recovered draft selected", "628:305:203:172"),
      ("drafts-before.png", "Earlier draft library with filled action buttons", "628:305:203:172")]),
]


def render_polish(captures, _theme_source, revision):
    navigation, sections = [], []
    for index, (title, description, specimens) in enumerate(POLISH):
        section_id = f"section-{index}"
        navigation.append(f'<a href="#{section_id}">{escape(title)}</a>')
        after, before = (picture(captures / filename, alt, crop) for filename, alt, crop in specimens)
        sections.append(
            f'<section id="{section_id}"><h2>{escape(title)}</h2>'
            f'<p class="description">{escape(description)}</p>'
            f'<figure>{after}</figure>'
            f'<details><summary>Earlier capture</summary>{before}</details></section>'
        )
    return f"""<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Collie design progress</title>
<style>{STYLES}
section figure {{ margin-top:10px; }}
</style>
<main>
<header>
<h1>Collie design progress</h1>
<p>Current Rune captures at {escape(revision)}. Open the earlier capture beneath each example to compare. Tap a wide capture to zoom, then swipe to explore.</p>
<nav aria-label="Components">{"".join(navigation)}</nav>
</header>
{"".join(sections)}
</main>
{CAPTURE_SCRIPT}
</html>
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--compare-themes", action="store_true")
    modes.add_argument("--compare-polish", action="store_true")
    modes.add_argument("--current", action="store_true")
    parser.add_argument("--theme", action="append", choices=[key for key, _, _ in THEMES],
                        help="Include a theme in the comparison. Repeat to compare several.")
    parser.add_argument("--capture-with", type=Path,
                        help="Capture the current components from a built Collie executable")
    parser.add_argument("captures", type=Path)
    parser.add_argument("theme_source", type=Path)
    parser.add_argument("revision")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.capture_with:
        if not args.current:
            parser.error("--capture-with requires --current")
        if not sys.platform.startswith(("linux", "darwin")):
            parser.error("Automatic fixture captures require Linux or macOS")
        binary = args.capture_with.resolve()
        if not binary.is_file() or not os.access(binary, os.X_OK):
            parser.error("--capture-with requires an executable Collie binary")
        capture_current(binary, args.captures)
    if args.theme and not args.compare_themes:
        parser.error("--theme requires --compare-themes")
    if args.compare_themes:
        selected = args.theme or ["moon", "graphite", "warm", "paper"]
        board = render_themes(args.captures, args.theme_source, args.revision, selected)
    else:
        renderer = render_polish if args.compare_polish else render_current if args.current else render
        board = renderer(args.captures, args.theme_source, args.revision)
    if len(board.encode()) >= 512_000:
        parser.error("The inline board must be under 512 KB")
    args.output.write_text(board, encoding="utf-8")
