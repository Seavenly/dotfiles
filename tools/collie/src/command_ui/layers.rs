//! What the keys do where focus is, in layers from the most specific: the focused item
//! (an agent row, a story, a pull request), then the panel it sits in. The Ctrl-A hint
//! shows these above the prefix's own keys, so it says what can be done right here.

use super::{
    Catalog,
    navigation::{ALT, PRIMARY},
    pulls, sidebar,
};
use crate::State;

pub(crate) struct Layer {
    pub(crate) title: &'static str,
    pub(crate) keys: Vec<(String, &'static str)>,
}

fn layer(title: &'static str, keys: &[(&str, &'static str)]) -> Layer {
    Layer {
        title,
        keys: keys
            .iter()
            .map(|(keys, action)| ((*keys).to_owned(), *action))
            .collect(),
    }
}

/// The item and panel layers for the element with key `origin`, most specific first.
pub(crate) fn for_focus(s: &State, origin: &str) -> Vec<Layer> {
    item(s, origin)
        .into_iter()
        .chain(panel(s, origin))
        .collect()
}

pub(crate) fn terminal(origin: &str) -> bool {
    origin == "terminal"
        || origin.starts_with("terminal-scrollback/")
        || origin == "review-tuicr-input"
        || origin.starts_with("review-agent-terminal/")
}

fn item(s: &State, origin: &str) -> Option<Layer> {
    if let Some(block) = origin.strip_prefix("block/") {
        let catalog = Catalog::new(s);
        let agent = catalog
            .all()
            .any(|tab| tab.block.block_id == block && tab.group.is_some());
        return Some(if agent {
            layer(
                "Agent",
                &[
                    ("↵", "Show its terminal"),
                    ("→", "Preview it or its pull requests"),
                    ("W / U", "Park it, or return it"),
                    ("A", "Open its pending request"),
                    ("P", "Show its pull requests"),
                    ("E", "Open its epic"),
                    ("Shift-R", "Open its review"),
                    ("Shift-X", "Preview its cleanup"),
                    ("Y", "Copy its session reference"),
                    ("⌥↑ ⌥↓", "Move it up or down"),
                ],
            )
        } else {
            layer(
                "Shell",
                &[("↵", "Show it"), ("Shift-↑ ↓", "Move it up or down")],
            )
        });
    }
    if origin.starts_with("space/") {
        return Some(layer(
            "Space",
            &[
                ("↵", "Show it"),
                ("← →", "Fold or unfold its shells"),
                ("Shift-↑ ↓", "Move it up or down"),
            ],
        ));
    }
    if origin.starts_with(pulls::SIDEBAR_ROW) {
        return Some(layer(
            "Pull request",
            &[
                ("↵", "Show it in the inspector"),
                ("↑ ↓", "Move between the task's pull requests"),
            ],
        ));
    }
    if origin.starts_with("sidebar-archive/") {
        return Some(layer("Archived conversation", &[("↵", "Resume it")]));
    }
    if s.today.open && origin.starts_with("triage/") {
        return Some(layer(
            "Inbox item",
            &[
                ("D", "Mark it done today"),
                ("S / Shift-S", "Snooze it until tomorrow or Monday"),
                ("A", "Draft an agent task from it"),
                ("E", "Read it in its inbox"),
            ],
        ));
    }
    if s.epic.open && origin.starts_with("epic-story/") {
        return Some(layer(
            "Story",
            &[
                ("↵", "Open its pull request or tracker page"),
                ("O", "Open it in the tracker"),
                ("T", "Open its local tuicr review"),
                ("A", "Go to its driving agent"),
                ("I", "Show or hide its details"),
                ("G", "Refresh its evidence"),
            ],
        ));
    }
    if s.review.open && origin.starts_with("review-pr/") {
        return Some(layer(
            "Pull request",
            &[
                ("↵", "Open it"),
                ("A", "Focus its agent"),
                ("R / Shift-R", "Start a quick or detailed review agent"),
                ("T", "Open or focus tuicr"),
                ("Shift-D", "Open its native patch"),
                ("D", "Mark its new feedback seen"),
                ("S / Shift-S", "Snooze or restore it"),
                ("C", "Copy its review reference"),
            ],
        ));
    }
    if origin.starts_with("inspector-pr/") || origin.starts_with("inspector-pr-") {
        return Some(layer(
            "Pull request",
            &[
                ("↵", "Open it in Review"),
                ("D", "Mark its new feedback seen"),
                ("O", "Open it on GitHub"),
                ("G", "Refresh its details"),
            ],
        ));
    }
    if origin.starts_with("question-")
        || origin.starts_with("attention-")
        || origin.starts_with("wait-card/")
    {
        return Some(layer(
            "Request",
            &[
                ("↵", "Show its task"),
                ("Y", "Copy it with its options"),
                ("X", "Resolve it"),
            ],
        ));
    }
    None
}

fn panel(s: &State, origin: &str) -> Option<Layer> {
    let panes = format!("{PRIMARY}\\");
    let focus_panes = || (panes.clone(), "Focus another pane");
    let terminal_keys = |title| Layer {
        title,
        keys: vec![
            (format!("{PRIMARY}1–9"), "Select a visible tab"),
            (format!("{PRIMARY}T"), "New terminal"),
            (
                format!("{PRIMARY}D / {PRIMARY}{}D", ALT),
                "Split right or down",
            ),
            (format!("{PRIMARY}F"), "Find in its output"),
            focus_panes(),
        ],
    };
    if s.epic.open {
        return Some(Layer {
            title: "Epic",
            keys: vec![
                ("← → ↑ ↓".into(), "Move across stories"),
                ("[ ]".into(), "Previous or next epic"),
                (
                    "D".into(),
                    if s.command.epic_hide_done() {
                        "Show completed stories"
                    } else {
                        "Hide completed stories"
                    },
                ),
                ("E".into(), "Show or hide the epic list"),
                ("/".into(), "Find an epic"),
                focus_panes(),
            ],
        });
    }
    if s.review.open {
        if terminal(origin) {
            return Some(Layer {
                title: "Review terminal",
                keys: vec![(format!("{PRIMARY}F"), "Find in its output"), focus_panes()],
            });
        }
        #[cfg(target_os = "macos")]
        if s.html.in_review() {
            return Some(Layer {
                title: "Review report",
                keys: vec![
                    (format!("{PRIMARY}["), "Return to the patch"),
                    (format!("{PRIMARY}F"), "Find in the report"),
                    ("Ctrl-A R".into(), "Return to the patch"),
                    focus_panes(),
                ],
            });
        }
        return Some(Layer {
            title: "Review",
            keys: vec![
                (format!("{PRIMARY}["), "Swap task report and patch"),
                ("↑ ↓".into(), "Move through the queue"),
                ("Tab / ← →".into(), "Jump to another lane"),
                ("F".into(), "Choose the queue's scope"),
                (format!("{PRIMARY}P"), "Jump to a changed file"),
                focus_panes(),
            ],
        });
    }
    if s.today.open {
        if crate::today_ui::triage_focus(origin) {
            return Some(Layer {
                title: "Triage",
                keys: vec![
                    ("↑ ↓".into(), "Move through inbox items"),
                    ("U".into(), "Undo the last action"),
                    ("F".into(), "Show or hide skim items"),
                    ("R".into(), "Show or hide recent actions"),
                    focus_panes(),
                ],
            });
        }
        if crate::today_ui::brief_focus(origin) {
            return Some(Layer {
                title: "Brief",
                keys: vec![
                    ("↑ ↓".into(), "Move through its rows"),
                    ("← → ↵".into(), "Pick and open a link"),
                    ("P / N".into(), "Previous or next day"),
                    ("G".into(), "Write the brief"),
                    ("C / E".into(), "Copy or edit it"),
                    focus_panes(),
                ],
            });
        }
        return terminal(origin).then(|| terminal_keys("Terminal"));
    }
    if sidebar::includes_focus(origin) {
        return Some(Layer {
            title: "Sidebar",
            keys: vec![
                ("↑ ↓".into(), "Move through Spaces and Agents"),
                ("Tab".into(), "Switch between Spaces and Agents"),
                (format!("{PRIMARY}{}S", ALT), "Toggle Spaces and Agents"),
                ("Esc".into(), "Back to the terminal"),
            ],
        });
    }
    if origin.starts_with("inspector-") || origin.starts_with("question-") {
        return Some(Layer {
            title: "Inspector",
            keys: vec![
                ("← →".into(), "Choose an inspector tab"),
                ("A".into(), "This task or all agents"),
                ("Esc".into(), "Back to the sidebar"),
            ],
        });
    }
    terminal(origin).then(|| terminal_keys("Terminal"))
}
