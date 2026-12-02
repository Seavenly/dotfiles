use collie::review::{Lane, Snooze, pull_url};
use rune::{El, Tx, text};

use super::Detail;
use crate::{
    State, theme,
    ui::{anchored_menu, chrome_button, color, font, menu_item},
};

pub(super) const BUTTON: &str = "review-tools";

#[derive(Clone, Copy)]
pub(crate) enum Tool {
    Native,
    Tuicr,
    Overview,
    Context,
    GitHub,
    SnoozeNext,
    SnoozeWeek,
    Unsnooze,
    MarkSeen,
    RestoreFeedback,
}

impl Tool {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Native => "review-native",
            Self::Tuicr => "review-tuicr",
            Self::Overview => "review-close-detail",
            Self::Context => "review-context-toggle",
            Self::GitHub => "review-open-github",
            Self::SnoozeNext => "review-snooze-next",
            Self::SnoozeWeek => "review-snooze-week",
            Self::Unsnooze => "review-snooze-clear",
            Self::MarkSeen => "review-mark-seen",
            Self::RestoreFeedback => "review-restore-feedback",
        }
    }

    fn available(self, s: &State) -> bool {
        let r = &s.review;
        if r.pending && (r.pending_tuicr || !matches!(self, Self::Tuicr)) {
            return false;
        }
        match self {
            Self::Native => r.has_native_patch() && !matches!(r.detail, Detail::Diff(_)),
            Self::Tuicr => s.tuicr_source().is_some(),
            Self::Overview => !r.is_local_diff() && !matches!(r.detail, Detail::Overview),
            Self::Context => {
                matches!(r.detail, Detail::Overview)
                    && r.selection_key().is_some()
                    && r.show_agent
                    && !s.review_companions().is_empty()
            }
            Self::GitHub => {
                matches!(r.detail, Detail::Overview)
                    && r.selection_key().and_then(pull_url).is_some()
            }
            Self::SnoozeNext | Self::SnoozeWeek | Self::Unsnooze => {
                matches!(r.detail, Detail::Overview)
                    && r.selected_pull().is_some_and(|pull| {
                        pull.lane == Lane::Team
                            && !pull.held_by_bot
                            && pull.snoozed_until.is_some() == matches!(self, Self::Unsnooze)
                    })
            }
            Self::MarkSeen | Self::RestoreFeedback => {
                matches!(r.detail, Detail::Overview)
                    && r.selected_pull().is_some_and(|pull| {
                        pull.lane == Lane::Mine
                            && pull.unanswered.is_some_and(|count| {
                                if matches!(self, Self::MarkSeen) {
                                    count > 0
                                } else {
                                    pull.has_seen_mark
                                }
                            })
                    })
            }
        }
    }

    fn label(self, s: &State) -> &'static str {
        match self {
            Self::Native => "Native diff",
            Self::Tuicr if matches!(s.review.detail, Detail::Tuicr(_)) => "Focus tuicr",
            Self::Tuicr => "Open tuicr",
            Self::Overview if s.review.overview_thread.is_some() => "Back to thread",
            Self::Overview => "Overview",
            Self::Context if s.review.show_pr_context => "Hide PR details",
            Self::Context => "PR details",
            Self::GitHub => "Open on GitHub",
            Self::SnoozeNext => "Snooze to next workday",
            Self::SnoozeWeek => "Snooze for one week",
            Self::Unsnooze => "Restore to queue",
            Self::MarkSeen => "Mark feedback seen",
            Self::RestoreFeedback => "Restore feedback",
        }
    }

    pub(crate) fn command_label(self, s: &State) -> Option<&'static str> {
        (ready(s) && self.available(s)).then(|| self.label(s))
    }

    pub(crate) fn run(self, s: &mut State, tx: &mut Tx) {
        if s.review.tools_open {
            close(s, tx);
        }
        if self.command_label(s).is_none() {
            return;
        }
        match self {
            Self::Native => {
                s.open_native_review();
            }
            Self::Tuicr => {
                s.open_review_tuicr(tx);
            }
            Self::Overview => s.return_to_review_overview(tx),
            Self::Context => s.review.show_pr_context = !s.review.show_pr_context,
            Self::GitHub => {
                s.open_review_github(tx);
            }
            Self::SnoozeNext => s.snooze_review(Snooze::NextWorkday),
            Self::SnoozeWeek => s.snooze_review(Snooze::Week),
            Self::Unsnooze => s.snooze_review(Snooze::Clear),
            Self::MarkSeen => {
                s.mark_new_review_feedback_seen();
            }
            Self::RestoreFeedback => s.mark_review_seen(true),
        }
    }
}

fn choices(s: &State) -> impl Iterator<Item = Tool> + '_ {
    [
        Tool::Native,
        Tool::Tuicr,
        Tool::Overview,
        Tool::Context,
        Tool::GitHub,
        Tool::SnoozeNext,
        Tool::SnoozeWeek,
        Tool::Unsnooze,
        Tool::MarkSeen,
        Tool::RestoreFeedback,
    ]
    .into_iter()
    .filter(|tool| tool.available(s))
}

fn ready(s: &State) -> bool {
    s.review.open
        && !s.epic.open
        && !s.today.open
        && !s.show_notifications
        && s.review.selection.is_some()
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let first = choices(s).next();
    if ready(s)
        && let Some(first) = first
    {
        s.review.patch_options_open = false;
        s.review.picker = None;
        s.review.tools_open = true;
        tx.focus_when_shown(first.key(), tx.by_keys());
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    s.review.tools_open = false;
    tx.focus_when_shown(BUTTON, tx.by_keys());
}

pub(super) fn trigger(s: &State, height: f32) -> Option<El> {
    choices(s).next()?;
    Some(
        chrome_button(BUTTON, "Tools", s.review.tools_open, open)
            .label("Review tools")
            .expanded(s.review.tools_open)
            .press_on_return()
            .h(height)
            .gap(4.0)
            .child(text("▾").font(font(10.0, 500.0)).color(color(theme::MUTED))),
    )
}

pub(crate) fn menu(s: &State) -> Option<El> {
    if !s.review.tools_open || !s.review.open || s.epic.open || s.today.open || s.show_notifications
    {
        return None;
    }
    let mut menu = anchored_menu("review-tool-menu", "Review tools", BUTTON)
        .modal_tx(true, close)
        .w(196.0);
    let revision = s.review.selection_revision;
    for tool in choices(s) {
        menu = menu.child(menu_item(tool.key(), tool.label(s), false, move |s, tx| {
            if s.review.tools_open && s.review.selection_revision == revision {
                tool.run(s, tx);
            }
        }));
    }
    Some(menu)
}
