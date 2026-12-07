use rune::Tx;

use super::{Detail, TUICR_INPUT, agent, diff, queue};
use crate::State;

#[derive(Clone, Copy)]
enum Pane {
    Queue,
    Agent,
    Overview,
    Diff,
    Tuicr,
}

impl Pane {
    fn owns(self, key: &str, tx: &Tx) -> bool {
        match self {
            Self::Queue => queue::owns_focus(key),
            Self::Agent => agent_owns_focus(key),
            Self::Overview => {
                matches!(
                    key,
                    "review-overview" | "review-open-github" | super::detail_tools::BUTTON
                ) || key.starts_with("review-thread/")
            }
            Self::Diff => {
                super::patch_toolbar::owns_focus(tx)
                    || key.starts_with("diff-")
                    || matches!(key, "resize-review-native-agent" | diff::REPORT_FILE_PICKER)
            }
            Self::Tuicr => {
                matches!(
                    key,
                    TUICR_INPUT
                        | "review-fit-tuicr"
                        | "review-release-tuicr"
                        | "resize-review-tuicr"
                ) || key.starts_with("terminal-scrollback/review-tuicr/")
            }
        }
    }

    fn focus(self, s: &mut State, tx: &mut Tx) {
        if s.compact_layout && matches!(self, Self::Overview | Self::Diff | Self::Tuicr) {
            s.compact_review_pane = super::CompactPane::Detail;
        }
        match self {
            Self::Queue => queue::focus(s, tx),
            Self::Agent => {
                s.focus_review_agent(tx);
            }
            Self::Overview => tx.focus_when_shown("review-overview", true),
            Self::Diff => tx.focus_when_shown(s.review.patch_keyboard_target(), true),
            Self::Tuicr => {
                if s.review_tuicr_target().is_some() {
                    s.focus_tuicr(tx);
                } else {
                    tx.focus_when_shown(TUICR_INPUT, false);
                }
            }
        }
    }
}

pub(super) fn agent_owns_focus(key: &str) -> bool {
    agent::owns_focus(key)
        || super::questions::owns_focus(key)
        || key.starts_with("terminal-scrollback/review-agent/")
}

pub(crate) fn next(s: &mut State, tx: &mut Tx) -> bool {
    let r = &s.review;
    if !r.open || s.show_notifications {
        return false;
    }
    let mut panes = Vec::with_capacity(4);
    if s.compact_layout || r.queue_visible() {
        panes.push(Pane::Queue);
    }
    let linked = (s.compact_layout || r.show_agent) && !s.review_companions().is_empty();
    let focus_agent = linked
        && (s.compact_layout || r.requested_agent.is_some() || s.review_companion().is_none());
    match &r.detail {
        Detail::Overview => {
            if focus_agent {
                panes.push(Pane::Agent);
            }
            if r.selection_key().is_some() && (s.compact_layout || !linked || r.show_pr_context) {
                panes.push(Pane::Overview);
            }
        }
        Detail::Diff(_) => {
            panes.push(Pane::Diff);
            if focus_agent {
                panes.push(Pane::Agent);
            }
        }
        Detail::Tuicr(_) => {
            panes.push(Pane::Tuicr);
            if focus_agent {
                panes.push(Pane::Agent);
            }
        }
    }
    if panes.is_empty() {
        return false;
    }
    let index = tx
        .focused()
        .map(|key| crate::terminal::search::focus_origin(s, key).unwrap_or(key))
        .and_then(|key| panes.iter().position(|pane| pane.owns(key, tx)))
        .map_or(0, |index| (index + 1) % panes.len());
    super::take_menu_focus_trigger(s);
    panes[index].focus(s, tx);
    true
}
