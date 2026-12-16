use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};

use super::navigation::{ALT, PRIMARY};
use crate::{
    State, theme,
    ui::{
        anchored_menu, chrome_button, color, divider, font, label, menu_item, search_overlay,
        theme_swatches,
    },
};

const INPUT: &str = "shortcut-filter";
const RESULTS: &str = "shortcut-results";
const TRIGGER: &str = "show-shortcuts";
const CONTROLS: &str = "shortcut-settings-controls";
const SETTINGS: &str = "shortcut-settings";
const THEME: &str = "shortcut-theme";
const THEME_MENU: &str = "shortcut-theme-menu";

pub(super) struct Dialog {
    origin: Option<(String, bool)>,
    query: TextEdit,
    displayed_query: String,
    standalone: bool,
    settings_open: bool,
    theme_open: bool,
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.command.shortcuts.take() {
        crate::journal::close_overlay(s, crate::journal::Overlay::Shortcuts, false);
        #[cfg(collie_webview)]
        if dialog.origin.is_none() && s.html.open() {
            crate::local_html::sync_cover(s);
            crate::local_html::focus_page(s, tx);
        }
        if let Some((origin, ring)) = dialog.origin {
            tx.focus(origin, ring);
        }
    } else {
        open_dialog(s, tx, false);
    }
    tx.animated();
}

pub(crate) fn open_settings(s: &mut State, tx: &mut Tx) {
    if s.command.shortcuts.is_none() {
        open_dialog(s, tx, true);
        tx.instant();
    }
}

pub(super) fn open_data_usage(s: &mut State, tx: &mut Tx) {
    open_settings(s, tx);
    tx.focus_when_shown("data-saver", tx.by_keys());
    tx.scroll_into_view_in(CONTROLS, "data-saver");
}

fn open_dialog(s: &mut State, tx: &mut Tx, settings_open: bool) {
    let focused = || tx.focused().map(|key| (key.to_owned(), tx.focus_visible()));
    let origin = if let Some(trigger) = s.take_active_menu_trigger() {
        Some((trigger.to_owned(), tx.focus_visible()))
    } else if tx.focused() == Some(TRIGGER) {
        s.command.shortcut_origin.clone().or_else(focused)
    } else {
        focused()
    };
    crate::journal::open_overlay(
        s,
        crate::journal::Overlay::Shortcuts,
        origin.as_ref().map(|(key, _)| key.as_str()),
    );
    if settings_open {
        s.command.traffic.refresh();
    }
    s.command.shortcuts = Some(Dialog {
        origin,
        query: TextEdit::new(""),
        displayed_query: String::new(),
        standalone: settings_open,
        settings_open,
        theme_open: false,
    });
    tx.focus(if settings_open { SETTINGS } else { INPUT }, false);
    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.is_command('/') && tx.key_base() != Some('/') {
        return false;
    }
    if !tx.key_repeat() {
        toggle(s, tx);
    }
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = &mut s.command.shortcuts {
        if dialog.displayed_query != dialog.query.text {
            dialog.displayed_query.clone_from(&dialog.query.text);
            tx.scroll_to_instant(RESULTS, 0.0, 0.0);
        }
        return;
    }
    // A toolbar press moves focus before its action runs. Sample the previous owner before input.
    let focused = tx.focused().map(|key| (key, tx.focus_visible()));
    if tx.focused() != Some(TRIGGER)
        && s.command
            .shortcut_origin
            .as_ref()
            .map(|(key, visible)| (key.as_str(), *visible))
            != focused
    {
        s.command.shortcut_origin = focused.map(|(key, visible)| (key.to_owned(), visible));
    }
}

pub(crate) fn toolbar_button() -> El {
    chrome_button(TRIGGER, "?", false, toggle)
        .press_on_return()
        .label("Keyboard shortcuts")
        .shortcut_hint(format!("{PRIMARY}/"))
}

struct Shortcut {
    action: &'static str,
    keys: String,
}

fn shortcut(action: &'static str, keys: impl Into<String>) -> Shortcut {
    Shortcut {
        action,
        keys: keys.into(),
    }
}

fn common(s: &State) -> Vec<Shortcut> {
    let mut rows = vec![
        shortcut("Open the Command palette", super::palette::KEYS),
        shortcut(
            "Find tasks and archived conversations",
            format!("{PRIMARY}K"),
        ),
        shortcut("Go to a numbered agent", format!("{PRIMARY}{ALT}1–9")),
        shortcut(
            "Next or previous agent",
            format!("{PRIMARY}{ALT}N or {PRIMARY}{ALT}B"),
        ),
        shortcut("Next agent who needs input", format!("{PRIMARY}{ALT}U")),
        shortcut("Next new reply or ready wait", format!("{PRIMARY}{ALT}O")),
        shortcut("Return to the last view", format!("{PRIMARY}{ALT}L")),
        shortcut("Return to the last space", format!("{PRIMARY}{ALT}P")),
        shortcut("Previous or next space", format!("{PRIMARY}{ALT}[ or ]")),
        shortcut(
            "Adjust or reset the interface size",
            format!("{PRIMARY}{ALT}−, = or 0"),
        ),
    ];
    if s.today.worker.is_some() || s.review.worker.is_some() || s.epic.worker.is_some() {
        rows.push(shortcut(
            "Next workspace",
            super::navigation::NEXT_WORKSPACE_KEYS,
        ));
    }
    if s.hq_worker.is_some() {
        rows.push(shortcut(
            "Open or close notifications",
            format!("{PRIMARY}{ALT}A"),
        ));
    }
    for (available, title, key) in [
        (s.today.worker.is_some(), "Open Today", 'Y'),
        (s.review.worker.is_some(), "Open Review", 'R'),
        (s.epic.worker.is_some(), "Open Epic", 'E'),
    ] {
        if available {
            rows.push(shortcut(title, format!("{PRIMARY}{key}")));
        }
    }
    rows
}

fn prefix(s: &State) -> Vec<Shortcut> {
    if !s.command.preferences.terminal_leader
        || s.show_notifications
        || s.epic.open
        || (s.review.open && s.review_agent_route().is_none() && s.review_tuicr_target().is_none())
    {
        return Vec::new();
    }
    let binding = |action, keys| shortcut(action, format!("Ctrl-A then {keys}"));
    let mut rows: Vec<_> = super::leader::navigation_keys(s)
        .into_iter()
        .map(|(keys, action)| binding(action, keys))
        .collect();
    rows.extend([
        binding("Next or previous agent", "N or P"),
        binding("Return to the last view or space", "Ctrl-L or Ctrl-P"),
        shortcut("Send Ctrl-A to the terminal", "Ctrl-A twice"),
        binding("Cancel the prefix", "Esc or Ctrl-G"),
    ]);
    if !s.review.open || s.review_agent_route().is_some() {
        rows.push(binding("Rename the current task or tab", ","));
    }
    if !s.review.open {
        rows.extend([
            binding(
                "Focus another pane, or the sidebar on the left",
                "arrows or H J K L",
            ),
            binding("Swap with a neighboring pane", "Shift-arrow"),
            binding("Split right or down", "% or \""),
            binding("Zoom the active pane", "Z"),
            binding("Open the new terminal dialog", "Shift-C"),
            binding("Preview task cleanup", "Shift-X"),
        ]);
        if s.hq_worker.is_some() && !s.today.open {
            rows.push(binding("Review a local branch in tuicr", "B"));
        }
        if !s.today.open {
            rows.push(binding("Toggle Spaces and Agents", "Ctrl-B"));
        }
        if s.hq_worker.is_some() && super::split::has_controls(s) {
            rows.push(binding("Start an agent in a split", "Shift-A"));
            rows.push(binding("Open lazygit in a split", "G"));
        }
    }
    rows.push(binding("Go to a numbered agent", "1–9"));
    if s.hq_worker.is_some() {
        rows.push(binding("Open notifications", "I"));
    }
    if !s.review.open {
        rows.push(binding("Close the task", "X"));
        if s.hq_worker.is_some() {
            rows.push(binding("Start an agent", "C"));
            rows.push(binding("Set or edit the task's wait", "W"));
        }
        if !s.today.open {
            rows.push(binding("Toggle the inspector", "Shift-P"));
        }
    }
    for (available, action, keys) in [
        (true, "Open Command", "A"),
        (
            s.review.open,
            "Open the review's task report (R returns to the patch)",
            "V",
        ),
        (s.review.worker.is_some(), "Open Review", "R"),
        (s.today.worker.is_some(), "Open Today", "T"),
        (s.epic.worker.is_some(), "Open Epic", "E"),
        (s.hq_worker.is_some(), "Hide on-screen toasts", "D"),
        (
            super::leader::recorder_installed(),
            "Start or stop a meeting recording",
            "Shift-R",
        ),
    ] {
        if available {
            rows.push(binding(action, keys));
        }
    }
    rows
}

fn context(s: &State, origin: Option<&str>) -> (&'static str, Vec<Shortcut>) {
    let origin = origin.unwrap_or_default();
    let focus = || shortcut("Move focus between panes", format!("{PRIMARY}\\"));
    if s.show_notifications {
        return (
            "Notifications",
            vec![
                shortcut("Search notifications", "/"),
                shortcut("Move through notifications", "↑ ↓ or J K"),
                shortcut("Open the notification", "Return"),
                shortcut("Dismiss the notification", "D or Delete"),
                shortcut("Show or hide dismissed notifications", "U"),
                shortcut("Switch between all notifications and requests", "A"),
            ],
        );
    }
    if s.epic.open {
        return (
            "Epic",
            vec![
                focus(),
                shortcut("Move across stories", "Arrow keys or H J K L"),
                shortcut("Previous or next epic", "[ or ]"),
                shortcut("Show or hide completed stories", "D"),
                shortcut(
                    if s.compact_layout {
                        "Open story details"
                    } else {
                        "Show or hide story details"
                    },
                    "I",
                ),
                shortcut(
                    if s.compact_layout {
                        "Open the epic list"
                    } else {
                        "Show or hide the epic list"
                    },
                    "E",
                ),
                shortcut("Go to the driving agent", "A"),
                shortcut("Open the story’s pull request or tracker page", "Return"),
                shortcut("Open the story in the tracker", "O"),
                shortcut("Open the story’s local tuicr review", "T"),
                shortcut("Refresh story evidence", "G"),
                shortcut("Find an epic", "/"),
            ],
        );
    }
    let find = || shortcut("Find in terminal output", format!("{PRIMARY}F"));
    let font = || {
        shortcut(
            "Adjust or reset terminal text",
            format!("{PRIMARY}+ / − / 0"),
        )
    };
    let back = || shortcut("Back to Command", format!("{PRIMARY}B"));
    if s.today.open {
        if crate::today_ui::history_focus(origin) {
            let open = s.today.recent_actions_open();
            let primary = if origin != "today-history" {
                "Undo the focused decision"
            } else if open {
                "Hide recent actions"
            } else {
                "Show recent actions"
            };
            return (
                "Today · Recent actions",
                vec![
                    focus(),
                    shortcut(primary, "Return"),
                    shortcut("Undo the last triage action", "U"),
                    shortcut("Show or hide recent actions", "R"),
                    shortcut(
                        if open {
                            "Close recent actions"
                        } else {
                            "Return to the terminal"
                        },
                        "Esc",
                    ),
                    back(),
                ],
            );
        }
        if crate::today_ui::triage_focus(origin) {
            return (
                "Today · Triage",
                vec![
                    focus(),
                    shortcut("Move through inbox items", "↑ ↓ or J K"),
                    shortcut("Page through Triage", "Page Up · Page Down"),
                    shortcut("Mark the item done today", "D"),
                    shortcut("Snooze the item until tomorrow", "S"),
                    shortcut("Snooze the item until next Monday", "Shift-S"),
                    shortcut("Draft an agent task from the selected item", "A"),
                    shortcut("Read the selected item in its inbox context", "E"),
                    shortcut("Undo the last triage action", "U"),
                    shortcut("Show or hide skim items", "F"),
                    shortcut("Show or hide recent actions", "R"),
                    shortcut("Return to the terminal", "Esc"),
                    back(),
                ],
            );
        }
        let rows = vec![
            focus(),
            shortcut("Previous or next date", "P or N"),
            shortcut("Refresh the selected brief", "R in Brief"),
            shortcut(
                "Read the Brief one page at a time",
                "Page Up · Page Down in Brief",
            ),
            shortcut("Select a visible terminal tab", format!("{PRIMARY}1–9")),
            shortcut("New terminal in this space", format!("{PRIMARY}T")),
            shortcut(
                "Split terminal right or down",
                format!("{PRIMARY}D or {PRIMARY}{ALT}D"),
            ),
            shortcut(
                "Focus another terminal pane",
                format!("{PRIMARY}{ALT}↑ ↓ ← →"),
            ),
            find(),
            font(),
            back(),
        ];
        return ("Today", rows);
    }
    if s.review.open {
        if crate::review_ui::question_focus(origin) {
            return (
                "Review · Agent questions",
                vec![
                    shortcut("Read more of the question", "Page Up · Page Down"),
                    shortcut("Jump to the start or end of the questions", "Home · End"),
                    shortcut("Move between question actions", "Tab · Shift-Tab"),
                    shortcut("Open the focused action", "Return"),
                    shortcut("Close details or return to the Questions toggle", "Esc"),
                    focus(),
                ],
            );
        }
        if origin == "review-tuicr-input" || origin.starts_with("review-agent-terminal/") {
            let mut rows = vec![
                find(),
                shortcut("Copy selected terminal text", format!("{PRIMARY}C")),
                shortcut("Paste into the focused terminal", format!("{PRIMARY}V")),
                shortcut(
                    "Cycle focus through visible Review panes",
                    format!("{PRIMARY}\\"),
                ),
                back(),
            ];
            if origin.starts_with("review-agent-terminal/") {
                let key = if cfg!(target_os = "macos") {
                    format!("{PRIMARY}⇧D")
                } else {
                    format!("{PRIMARY}D")
                };
                rows.insert(1, shortcut("Open Review drafts", key));
            }
            return ("Review · Terminal", rows);
        }
        #[cfg(collie_webview)]
        if s.html.in_review() {
            return (
                "Report in Review",
                vec![
                    shortcut("Find in the report", format!("{PRIMARY}F")),
                    shortcut("Comment on selected report text", format!("{PRIMARY}⇧M")),
                    shortcut("Open report drafts", format!("{PRIMARY}⇧D")),
                    shortcut(
                        "Next or previous comment",
                        format!("{PRIMARY}⇧↓ or {PRIMARY}⇧↑"),
                    ),
                    shortcut("Open report outline", format!("{PRIMARY}⇧O")),
                    shortcut("Go to a file in the patch", format!("{PRIMARY}P")),
                    shortcut("Swap the report and patch", format!("{PRIMARY}[")),
                    focus(),
                ],
            );
        }
        if s.review.is_local_diff() {
            let mut rows = vec![
                focus(),
                shortcut("Find in patch", format!("{PRIMARY}F")),
                shortcut(
                    "Find next or previous patch match",
                    format!("{PRIMARY}G · {PRIMARY}⇧G"),
                ),
                shortcut("Jump to a changed file", format!("{PRIMARY}P")),
                shortcut("Open Patch options", "O in diff"),
                shortcut("Filter patch actions", "/ in Patch options"),
                shortcut("Focus the current hunk or restore the patch", "H in diff"),
                shortcut("Move between code lines", "↑ ↓ in diff"),
                shortcut("Focus the next collapsed context gap", "X in diff"),
                shortcut(
                    "Move between hunks or files",
                    "J K for hunks · N P for files",
                ),
                shortcut("Copy highlighted location or file path", "Y in diff"),
                shortcut(
                    "Copy a report link for the selection or highlight",
                    format!("{PRIMARY}⇧C"),
                ),
                shortcut("Copy the line with its Git context", "? in diff"),
                shortcut("Copy the selected hunk for an agent", "! in diff"),
                shortcut(
                    "Draft a note for selected text or the highlighted line",
                    "C in diff",
                ),
                shortcut("Comment on selected code", format!("{PRIMARY}⇧M")),
                shortcut("Open local review drafts", "D in diff"),
                shortcut("Open more draft actions", "M in drafts"),
                shortcut("Prepare a saved question for its agent", "P in drafts"),
                shortcut("Refresh the Git patch", "G in diff"),
            ];
            if s.review.worktree_editor_target().is_some() {
                rows.push(shortcut(
                    "Open the working-copy line in an editor",
                    "E in diff",
                ));
            }
            rows.push(back());
            return ("Git patch", rows);
        }
        return (
            "Review · Queue and patch",
            vec![
                shortcut(
                    "Swap the review's task report and patch",
                    format!("{PRIMARY}[ or Ctrl-A then V / R"),
                ),
                shortcut("Move through the Review queue", "↑ ↓ or J K"),
                shortcut(
                    "Jump to an adjacent Review lane",
                    "Tab, Shift-Tab, ← → or H L",
                ),
                shortcut("Open the focused Review row", "Return or double-click"),
                shortcut("Focus the first search result", "Return in the filter"),
                shortcut("Choose the Review queue scope", "F in the Review queue"),
                shortcut(
                    "Clear filters or leave the queue for the review panes",
                    "Esc",
                ),
                shortcut("Open or focus tuicr", "T in the Review queue"),
                shortcut(
                    "Focus the selected pull request’s agent",
                    "A in the Review queue",
                ),
                shortcut("Start a review agent", "R for quick · Shift-R for detailed"),
                shortcut("Open the native patch", "Shift-D in the Review queue"),
                shortcut("Mark new PR feedback seen", "D in the Review queue"),
                shortcut(
                    "Snooze or restore the Team PR",
                    "S or Shift-S in the Review queue",
                ),
                shortcut("Copy the review reference", "C in the Review queue"),
                shortcut(
                    "Cycle focus through visible Review panes",
                    format!("{PRIMARY}\\"),
                ),
                shortcut(
                    "Copy selected text from a Review terminal",
                    format!("{PRIMARY}C"),
                ),
                shortcut(
                    "Find in the focused terminal or diff",
                    format!("{PRIMARY}F"),
                ),
                shortcut(
                    "Find next or previous patch match",
                    format!("{PRIMARY}G · {PRIMARY}⇧G"),
                ),
                shortcut("Jump to a changed file", format!("{PRIMARY}P")),
                shortcut(
                    "Move through changed files in the file rail",
                    "↑ ↓ or Home End",
                ),
                shortcut("Open the focused changed file", "Return in the file rail"),
                shortcut("Open Patch options", "O in diff"),
                shortcut("Filter patch actions", "/ in Patch options"),
                shortcut("Focus the current hunk or restore the patch", "H in diff"),
                shortcut("Move between code lines", "↑ ↓ in diff"),
                shortcut("Focus the next collapsed context gap", "X in diff"),
                shortcut(
                    "Jump between hunks or files",
                    "J K for hunks · N P for files",
                ),
                shortcut("Copy highlighted location or file path", "Y in diff"),
                shortcut(
                    "Copy a report link for the selection or highlight",
                    format!("{PRIMARY}⇧C"),
                ),
                shortcut("Mark the PR file viewed or unviewed", "V in diff"),
                shortcut("Move to the next unviewed PR file", "U in diff"),
                shortcut("Jump between open discussions", "[ and ] in diff"),
                shortcut(
                    "Draft a note for selected text or the highlighted line",
                    "C in diff",
                ),
                shortcut("Comment on selected code", format!("{PRIMARY}⇧M")),
                shortcut("Open local review drafts", "D in diff"),
                shortcut("Open more draft actions", "M in drafts"),
                shortcut("Prepare a saved question for its agent", "P in drafts"),
                shortcut("Resume an archived conversation", "R in drafts"),
                shortcut("Ask about the selected line or hunk", "A in diff"),
                shortcut("Show or hide agent questions", "Q in diff"),
                shortcut("Cycle automatic, split, and stacked layouts", "S in diff"),
                shortcut("Toggle line wrapping", "W in diff"),
                shortcut(
                    "Toggle linked changes and the full patch",
                    "L in a report diff",
                ),
                shortcut("Copy linked changes", "Shift-C in a report diff"),
                shortcut("Copy PR and code context for the agent", "? in diff"),
                shortcut("Copy the selected hunk for an agent", "! in diff"),
                shortcut("Refresh the PR patch", "G in diff"),
                back(),
            ],
        );
    }
    if origin == "inspector-pulls"
        || origin.starts_with("inspector-pr/")
        || origin.starts_with("inspector-pr-")
    {
        return (
            "Command · Pull requests",
            vec![
                shortcut("Move between pull requests", "↑ ↓ or J K"),
                shortcut("Open the focused PR in Review", "Return"),
                shortcut("Mark new feedback on your PR seen", "D"),
                shortcut("Open the focused PR on GitHub", "O"),
                shortcut("Refresh the focused PR’s details", "G"),
                shortcut("Return to the task sidebar", "Esc, ← or H"),
            ],
        );
    }
    if origin == "inspector-activity"
        || origin.starts_with("question-")
        || origin.starts_with("attention-")
        || origin.starts_with("standing-agent/")
        || origin.starts_with("wait-card/")
        || origin.starts_with("wait-return/")
        || origin.starts_with("wait-review/")
    {
        return (
            "Command · Attention",
            vec![
                shortcut("Move through requests, waits and updates", "↑ ↓ or J K"),
                shortcut("Show the focused task", "Return"),
                shortcut("Copy the focused request and its options", "Y"),
                shortcut("Resolve the focused question or approval", "X or Delete"),
                shortcut("Switch between this task and all agents", "A"),
                shortcut("Move focus between panes", format!("{PRIMARY}\\")),
            ],
        );
    }
    let mut rows = vec![
        shortcut("Select a visible terminal tab", format!("{PRIMARY}1–9")),
        shortcut("Toggle shells across spaces", format!("{PRIMARY}{ALT}T")),
        shortcut(
            "Previous or next tab",
            if cfg!(target_os = "macos") {
                format!("{PRIMARY}⇧[ or ]")
            } else {
                format!("{PRIMARY}[ or ]")
            },
        ),
        shortcut("Move focus between panes", format!("{PRIMARY}\\")),
        shortcut("Move within Spaces and Agents", "↑ ↓ or J K"),
        shortcut("Preview a task or its pull requests", "→ in Agents"),
        shortcut("Reorder a space, shell or task", "Shift-↑ ↓"),
        shortcut("Switch between Spaces and Agents", "Tab"),
        shortcut("Park or return to the focused task", "W or U in sidebar"),
        shortcut("Open the focused task’s pending request", "A in sidebar"),
        shortcut("Preview cleanup for the focused task", "Shift-X in sidebar"),
        shortcut("Show the focused task’s pull requests", "P in sidebar"),
        shortcut("Open the focused agent’s epic", "E in Agents"),
        shortcut("Open the focused agent’s review", "Shift-R in Agents"),
        shortcut(
            "Pin or unpin the focused agent at the top",
            "Shift-P in Agents",
        ),
        shortcut("Toggle Spaces and Agents", format!("{PRIMARY}{ALT}S")),
        shortcut("Toggle the inspector", format!("{PRIMARY}I")),
        shortcut(
            "Hide or restore both side panels",
            format!("{PRIMARY}{ALT}\\"),
        ),
        shortcut("Choose an inspector tab", "← → or Home End"),
        find(),
        font(),
        shortcut("Open a repository", format!("{PRIMARY}P")),
        shortcut("New space or terminal", format!("{PRIMARY}N or {PRIMARY}T")),
        shortcut(
            "Split terminal right or down",
            format!("{PRIMARY}D or {PRIMARY}{ALT}D"),
        ),
        shortcut(
            "Focus another terminal pane",
            format!("{PRIMARY}{ALT}↑ ↓ ← →"),
        ),
        shortcut(
            "Zoom or restore a split pane",
            format!("{PRIMARY}{ALT}Return"),
        ),
        shortcut("Pin or unpin a terminal", format!("{PRIMARY}{ALT}J")),
        shortcut("Reorder a focused task", format!("{ALT}↑ or {ALT}↓")),
    ];
    if cfg!(target_os = "macos") {
        rows.push(shortcut("Swap with a neighboring pane", "⌘⌥⇧↑ ↓ ← →"));
    }
    if s.hq_worker.is_some() {
        rows.push(shortcut(
            "Start a Claude or Codex task",
            format!("{PRIMARY}L"),
        ));
    }
    ("Command", rows)
}

fn normalized(value: &str) -> String {
    let mut words = String::new();
    let mut glyphs = value.chars().peekable();
    while let Some(glyph) = glyphs.next() {
        match glyph {
            '⌘' => words.push_str(" command "),
            '⌃' => words.push_str(" control "),
            '⌥' => words.push_str(" alt "),
            '⇧' => words.push_str(" shift "),
            '←' => words.push_str(" left "),
            '→' => words.push_str(" right "),
            '↑' => words.push_str(" up "),
            '↓' => words.push_str(" down "),
            '[' => words.push_str(" left bracket "),
            ']' => words.push_str(" right bracket "),
            '/' => words.push_str(" slash "),
            '\\' => words.push_str(" backslash "),
            '?' => words.push_str(" question mark "),
            '%' => words.push_str(" percent "),
            '"' => words.push_str(" quote "),
            ',' => words.push_str(" comma "),
            ':' => words.push_str(" colon "),
            '−' => words.push_str(" minus "),
            '+' if glyphs.peek().is_none_or(|next| next.is_whitespace()) => {
                words.push_str(" plus ");
            }
            glyph if glyph.is_alphanumeric() => words.extend(glyph.to_lowercase()),
            _ => words.push(' '),
        }
    }
    words
        .split_whitespace()
        .map(|word| match word {
            "cmd" => "command",
            "ctrl" => "control",
            "opt" | "option" => "alt",
            "esc" => "escape",
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Shortcut {
    fn matches(&self, query: &str, chord: bool) -> bool {
        if query.is_empty() {
            return true;
        }
        let keys = normalized(&self.keys);
        if chord {
            return format!(" {keys} ").contains(&format!(" {query} "));
        }
        let action = normalized(self.action);
        query.split_whitespace().all(|word| {
            if word.len() > 1 && action.contains(word) {
                return true;
            }
            keys.split_whitespace().any(|key| key == word)
        })
    }

    fn row(self) -> El {
        row()
            .h(27.0)
            .w_full()
            .gap(14.0)
            .items_center()
            .child(
                text(self.action)
                    .font(font(12.0, 500.0))
                    .color(color(theme::TEXT))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help_when_truncated(self.action),
            )
            .child(
                text(crate::ui::keycap(&self.keys).into_owned())
                    .font(font(11.0, 550.0).mono())
                    .color(color(theme::PROSE)),
            )
    }
}

fn section(title: &str, shortcuts: Vec<Shortcut>, query: &str, chord: bool) -> Option<(El, usize)> {
    let rows: Vec<_> = shortcuts
        .into_iter()
        .filter(|row| row.matches(query, chord))
        .collect();
    (!rows.is_empty()).then(|| {
        let count = rows.len();
        let content = col()
            .w_full()
            .gap(3.0)
            .child(label(title).color(color(theme::ACCENT)))
            .children(rows.into_iter().map(Shortcut::row));
        (content, count)
    })
}

fn page(_: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let amount = match event.key {
        Key::PageDown => 1,
        Key::PageUp => -1,
        _ => return false,
    };
    tx.scroll_page(RESULTS, amount);
    tx.live_only();
    true
}

fn toggle_settings(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = &mut s.command.shortcuts {
        dialog.settings_open = !dialog.settings_open;
        if dialog.settings_open {
            s.command.traffic.refresh();
        }
        dialog.theme_open = false;
        tx.focus_when_shown(SETTINGS, tx.by_keys());
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    match s.command.shortcuts.as_ref() {
        Some(dialog) if dialog.theme_open => close_theme(s, tx),
        Some(dialog) if dialog.settings_open && !dialog.standalone => toggle_settings(s, tx),
        _ => toggle(s, tx),
    }
}

fn theme_option(theme: theme::Theme) -> String {
    format!("shortcut-theme/{}", theme.key())
}

fn close_theme(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = &mut s.command.shortcuts {
        dialog.theme_open = false;
        tx.focus_when_shown(THEME, tx.by_keys());
    }
}

fn open_theme(s: &mut State, tx: &mut Tx) {
    let current = s.command.interface_theme();
    if let Some(dialog) = &mut s.command.shortcuts {
        dialog.theme_open = true;
        let option = theme_option(current);
        tx.focus_when_shown(&option, tx.by_keys());
        tx.scroll_into_view_in(THEME_MENU, option);
    }
}

fn theme_control(s: &State, open: bool, touch: bool) -> El {
    let current = s.command.interface_theme();
    chrome_button(
        THEME,
        &format!("Theme · {} ▾", current.name()),
        open,
        open_theme,
    )
    .label(format!(
        "Interface theme. Current theme is {}",
        current.name()
    ))
    .has_popup(rune::HasPopup::Menu)
    .controls(THEME_MENU)
    .expanded(open)
    .press_on_return()
    .h(if touch { 44.0 } else { 28.0 })
}

fn theme_menu(current: theme::Theme, touch: bool) -> El {
    let menu = anchored_menu(THEME_MENU, "Interface theme", THEME)
        .anchored_fit(THEME, rune::Side::Bottom, rune::Align::End, 4.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false });
    let menu = if touch { menu.gap(0.).padding(4.) } else { menu };
    // The card is shorter than the list at larger zoom levels. Use the
    // full safe pane, which still excludes hinges and the keyboard.
    menu.anchored_in("shortcuts-overlay")
        .modal_tx(true, close_theme)
        .w(196.0)
        .children(theme::Theme::ALL.map(|theme| {
            let selected = current == theme;
            menu_item(
                &theme_option(theme),
                theme.name(),
                selected,
                move |s, tx| {
                    super::CommandView::set_interface_theme(s, theme, tx);
                    close_theme(s, tx);
                },
            )
            .role("menuitemradio")
            .h(if touch { 44.0 } else { 28.0 })
            .checked(selected)
            .focus_selected(selected)
            .press_on_return()
            .child(el().grow(1.0))
            .child(
                el().w(18.0)
                    .a11y_hidden()
                    .center()
                    .children(selected.then(|| label("✓").color(color(theme::PROSE)))),
            )
            .child(theme_swatches(theme))
        }))
}

fn data_settings(s: &State) -> El {
    let enabled = s.command.data_saver();
    let metered = s.command.saver_metered_only();
    let hint = if enabled && metered {
        #[cfg(all(target_os = "android", collie_webview))]
        let saving = crate::android_host::metered();
        #[cfg(not(all(target_os = "android", collie_webview)))]
        let saving = true;
        if saving {
            "Saving data now. Busy previews can pause in the background."
        } else {
            "Unmetered network. Normal checks are active."
        }
    } else {
        "Refresh less often. Pause busy previews in the background."
    };
    col()
        .w_full()
        .gap(4.0)
        .child(divider())
        .child(label("Data usage"))
        .child(
            row().flex_wrap().gap(4.0).child(
                crate::ui::controls::setting_switch("data-saver", "Data saver", enabled, |s, _| {
                    let next = !s.command.data_saver();
                    super::CommandView::change(s, move |prefs| prefs.data_saver = next);
                    s.command.apply_data_policy();
                })
                .h(44.0)
                .help(hint),
            ).children(enabled.then(|| {
                crate::ui::controls::setting_switch("saver-metered", "Metered only", metered, |s, _| {
                    let next = !s.command.saver_metered_only();
                    super::CommandView::change(s, move |prefs| prefs.saver_metered_only = next);
                    s.command.apply_data_policy();
                })
                .h(44.0)
                .help("Use Android’s network status to resume normal refreshes on unmetered Wi-Fi.")
            })),
        )
        .child(label(hint).wrap())
        .children(s.command.traffic.view())
}

fn settings(s: &State, dialog: &Dialog, touch: bool) -> El {
    let control_height = crate::ui::controls::target_size(touch, 28.0);
    let switches = row()
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .child(super::leader::setting(s).h(control_height))
        .child(
            crate::ui::controls::setting_switch(
                "panel-key-hints",
                "Panel hints",
                s.command.panel_hints(),
                |s, _| {
                    let visible = !s.command.panel_hints();
                    super::CommandView::change(s, move |prefs| prefs.panel_hints = visible);
                },
            )
            .h(control_height)
            .help("Show shortcut hints at the bottom of workspace panes"),
        )
        .children((!s.demo).then(|| crate::journal::setting(s).h(control_height)));
    let link = |key: &str, title: &str, detail: String, about: bool| {
        crate::ui::controls::settings_link(key, title, &detail, control_height, move |s, tx| {
            crate::connection_ui::from_settings(s, tx, about)
        })
    };
    let servers = crate::servers::counts(s).map_or_else(
        || crate::servers::name(s, "").unwrap_or_default().into(),
        |(online, total)| format!("{online}/{total} online"),
    );
    #[cfg(collie_webview)]
    let alerts = crate::notifications::system::controls(s).map(|control| {
        col()
            .w_full()
            .gap(4.)
            .child(divider())
            .child(label("Notifications"))
            .child(row().child(control.key("settings-alerts")))
    });
    #[cfg(not(collie_webview))]
    let alerts: Option<El> = None;
    col()
        .gap(6.0)
        .child(label("Appearance"))
        .child(
            row()
                .gap(12.0)
                .items_center()
                .flex_wrap()
                .child(super::ui_scale::controls(s, touch))
                .child(theme_control(s, dialog.theme_open, touch)),
        )
        .child(
            row().child(
                crate::ui::controls::setting_switch(
                    "reduce-motion",
                    "Reduce motion",
                    s.command.reduce_motion(),
                    |s, _| {
                        super::CommandView::change(s, |prefs| {
                            prefs.reduce_motion = !prefs.reduce_motion
                        });
                    },
                )
                .h(control_height),
            ),
        )
        .children(alerts)
        .children(crate::notifications::channel_settings(s))
        .child(divider())
        .child(link("settings-servers", "Servers", servers, false))
        .child(link(
            "settings-about",
            "About Collie",
            crate::CLIENT_VERSION.into(),
            true,
        ))
        .child(divider())
        .child(label("This profile"))
        .child(switches)
        .children((!s.demo).then(|| {
            label("The local journal records workspace focus, agent waits and shortcut use.").wrap()
        }))
        .children((s.command.traffic.available() || (s.demo && touch)).then(|| data_settings(s)))
        .key(CONTROLS)
        .role("group")
        .label("Settings")
        .w_full()
        .min_h(42.0)
        .px(13.0)
        .py(6.0)
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.command.shortcuts.as_ref()?;
    let settings_only = dialog.settings_open;
    let title = if settings_only {
        "Settings"
    } else {
        "Keyboard shortcuts"
    };
    let query = normalized(&dialog.query.text);
    let chord = dialog.query.text.contains('+')
        || query
            .split_whitespace()
            .any(|word| matches!(word, "control" | "command" | "alt" | "shift"));
    let (workspace, local) = context(s, dialog.origin.as_ref().map(|(key, _)| key.as_str()));
    let sections: Vec<_> = [
        section(workspace, local, &query, chord),
        section("Ctrl-A prefix", prefix(s), &query, chord),
        section("Global", common(s), &query, chord),
    ]
    .into_iter()
    .flatten()
    .collect();
    let matches: usize = sections.iter().map(|(_, count)| count).sum();
    let max_results = (height - 184.0).clamp(72.0, 464.0);
    let results_height = (30 * matches + 36 * sections.len() + 24) as f32;
    let contents = if sections.is_empty() {
        col()
            .w_full()
            .padding(13.0)
            .child(label("No matching shortcuts"))
    } else {
        col()
            .w_full()
            .padding(13.0)
            .gap(14.0)
            .children(sections.into_iter().map(|(content, _)| content))
    };
    let mut filter_row = row()
        .gap(8.0)
        .w_full()
        .px(13.0)
        .h(46.0)
        .items_center()
        .child(
            text_input(&dialog.query, font(13.0, 500.0))
                .key(INPUT)
                .role("searchbox")
                .label("Find a shortcut")
                .single_line()
                .align_y(rune::Align::Center)
                .h(crate::ui::controls::target_size(touch, 32.0))
                .px(9.0)
                .grow(1.0)
                .min_w(0.0)
                .radius(5.0)
                .border(1.0, color(theme::BORDER))
                .fill(color(theme::PANEL))
                .color(color(theme::TEXT))
                .placeholder("Find an action or key combination…", color(theme::MUTED))
                .on_edit(|s: &mut State| {
                    &mut s
                        .command
                        .shortcuts
                        .as_mut()
                        .expect("shortcuts are open")
                        .query
                })
                .on_input_key(page),
        );
    if !dialog.query.text.is_empty() {
        filter_row = filter_row.child(
            chrome_button("clear-shortcut-filter", "Clear", false, |s, tx| {
                if let Some(dialog) = &mut s.command.shortcuts {
                    dialog.query = TextEdit::new("");
                    tx.focus(INPUT, false);
                }
            })
            .h(crate::ui::controls::target_size(touch, 28.0)),
        );
    }
    let heading_label = text(match (width < 320.0, settings_only) {
        (true, true) => "Settings",
        (true, false) => "Shortcuts",
        _ => title,
    })
    .font(font(15.0, 650.0))
    .color(color(theme::TEXT))
    .grow(1.0)
    .min_w(0.0)
    .truncate();
    let header_control_height = crate::ui::controls::target_size(touch, 28.0);
    let close = chrome_button(
        "close-shortcuts",
        if width < 285. { "×" } else { "Close" },
        false,
        toggle,
    )
    .label("Close")
    .min_w(44.)
    .h(header_control_height)
    .press_on_return();
    let heading = row()
        .h(45.0)
        .px(13.0)
        .gap(6.0)
        .items_center()
        .child(heading_label)
        .child(
            chrome_button(
                SETTINGS,
                if settings_only {
                    "Shortcuts"
                } else {
                    "Settings"
                },
                false,
                toggle_settings,
            )
            .h(header_control_height)
            .label(if settings_only {
                "Return to keyboard shortcuts"
            } else {
                "Settings"
            })
            .controls("shortcuts-dialog")
            .press_on_return(),
        )
        .child(close);
    let standalone = settings_only && dialog.standalone;
    let overlay = if standalone {
        crate::ui::form_overlay("shortcuts-overlay", bounds).py(if height < 270. {
            4.
        } else {
            12.
        })
    } else {
        search_overlay("shortcuts-overlay", bounds)
    };
    Some(
        overlay
            .px(if standalone && width < 285. { 4. } else { 12. })
            .child(
                crate::ui::controls::dialog(
                    "shortcuts-dialog",
                    title,
                    if standalone {
                        theme::PANEL
                    } else {
                        theme::CHROME
                    },
                )
                .w_full()
                .max_w(if standalone { 470. } else { 568. })
                .shrink()
                .modal_tx(true, dismiss)
                .on_key(|s: &mut State, event, tx| {
                    s.command.shortcuts.as_ref().is_some_and(|dialog| {
                        dialog.settings_open && !dialog.theme_open
                            && crate::ui::controls::scroll_key(CONTROLS, event, tx)
                    })
                })
                .child(heading)
                .children(
                    dialog
                        .settings_open
                        .then(|| {
                            [
                                divider(),
                                settings(s, dialog, touch)
                                    .shrink()
                                    .min_h(0.0)
                                    .scroll(ScrollSpec::default()),
                            ]
                        })
                        .into_iter()
                        .flatten(),
                )
                .children(
                    (!settings_only)
                        .then(|| {
                            [
                                divider(),
                                filter_row,
                                divider(),
                                col()
                                    .key(RESULTS)
                                    .w_full()
                                    .h(results_height.clamp(72.0, max_results))
                                    .min_h(0.0)
                                    .shrink()
                                    .scroll(ScrollSpec {
                                        stick_bottom: false,
                                    })
                                    .child(contents),
                            ]
                        })
                        .into_iter()
                        .flatten(),
                )
                .children(
                    dialog
                        .theme_open
                        .then(|| theme_menu(s.command.interface_theme(), touch)),
                ),
            ),
    )
}
