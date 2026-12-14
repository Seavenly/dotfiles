use std::time::{Duration, Instant};

use collie::today::{Choice, Decision, DecisionResult, Snapshot};
use rune::{El, Tx, col, row, text};

use crate::{
    State, theme,
    ui::{chrome_button, color, controls::target_size, label, primary_button, with_availability},
};

const PRESENT_FOR: Duration = Duration::from_secs(5);

pub(super) struct Offer {
    until: Instant,
    epoch: u64,
    scope: String,
    day: String,
    revision: Option<String>,
    pub(super) token: String,
    title: String,
    caption: String,
    short_caption: &'static str,
}

pub(super) fn acknowledge(
    s: &mut State,
    decision: DecisionResult,
    snapshot: &Snapshot,
    tx: &mut Tx,
) {
    if matches!(decision.action, Decision::Undo) {
        return;
    }
    let Some(scope) = snapshot.scope.as_ref() else {
        return;
    };
    if s.today
        .snapshot
        .as_ref()
        .and_then(|current| current.scope.as_ref())
        != Some(scope)
    {
        return;
    }
    let Some(entry) = snapshot.triage.as_ref().and_then(|triage| {
        triage
            .history
            .iter()
            .find(|entry| entry.item == decision.item)
    }) else {
        return;
    };
    let Some(token) = &entry.undo_token else {
        return;
    };
    let (caption, short_caption) = match decision.action {
        Decision::Done => ("Done today".to_owned(), "Done"),
        Decision::DoneGit => ("Moved to Done and committed".to_owned(), "Committed"),
        Decision::Keep => ("Kept in inbox and committed".to_owned(), "Kept"),
        Decision::Tomorrow => ("Snoozed until tomorrow".to_owned(), "Tomorrow"),
        Decision::Week => (
            entry.snooze_until.as_ref().map_or_else(
                || "Snoozed until next week".to_owned(),
                |day| format!("Snoozed until {day}"),
            ),
            "Next week",
        ),
        Decision::Undo => return,
    };
    tx.announce(
        format!("{caption}. Undo is available."),
        rune::LiveRegion::Polite,
    );
    s.today.undo_offer = Some(Offer {
        until: Instant::now() + PRESENT_FOR,
        epoch: s.snapshot.connection_epoch,
        scope: scope.clone(),
        day: snapshot.today.clone(),
        revision: snapshot.inbox_revision.clone(),
        token: token.clone(),
        title: entry.title.clone(),
        caption,
        short_caption,
    });
    tx.wake_after(PRESENT_FOR);
}

fn available(s: &State, offer: &Offer) -> bool {
    offer.epoch == s.snapshot.connection_epoch && Instant::now() < offer.until
}

pub(super) fn expire(s: &mut State, tx: &mut Tx) -> bool {
    if s.today
        .undo_offer
        .as_ref()
        .is_some_and(|offer| !available(s, offer))
    {
        restore_focus(s, tx);
        dismiss(s);
        return true;
    }
    false
}

pub(crate) fn dismiss(s: &mut State) {
    s.today.undo_offer = None;
}

fn undo(s: &mut State, tx: &mut Tx) {
    let Some(offer) = s
        .today
        .undo_offer
        .as_ref()
        .filter(|offer| available(s, offer))
    else {
        return;
    };
    let choice = Choice {
        action: Decision::Undo,
        item: offer.token.clone(),
        day: offer.day.clone(),
        date: s.today.day.clone(),
        scope: offer.scope.clone(),
        inbox_revision: offer.revision.clone(),
    };
    let keyboard = in_header(s) && tx.by_keys();
    if s.today.submit(choice) {
        // The transient button disappears on submission. Keep focus in the
        // pane until the restored item arrives, unless the user moves on.
        if keyboard && let Some(pending) = &mut s.today.pending_decision {
            tx.focus("today-triage", true);
            pending.restore_focus = Some("today-triage".to_owned());
        }
    } else if !s.today.open
        && let Some(error) = &s.today.decision_error
    {
        s.notice = error.clone();
    }
}

// On a short touch display, a floating card can cover the entire list above
// the keyboard. Use the Triage header while that pane is active. The same
// offer stays available as a card when switching to the terminal or Brief.
fn in_header(s: &State) -> bool {
    s.compact_layout
        && s.today.open
        && !s.compact_today_terminal
        && s.today.reading_pane == super::ReadingPane::Triage
        && s.today.triage().is_some()
}

fn restore_focus(s: &State, tx: &mut Tx) {
    if in_header(s) && tx.focus_within("today-decision-toast") {
        s.today.focus_selected(tx);
    }
}

fn undo_button(s: &State, offer: &Offer, touch: bool) -> El {
    with_availability(
        primary_button("today-toast-undo", "Undo", undo)
            .h(target_size(touch, 24.0))
            .px(7.0)
            .label(format!("Undo {}. {}", offer.caption, offer.title))
            .preserve_focus_on_press(true)
            .help(if s.today.worker.is_none() {
                "Undo is available after HQ reconnects"
            } else {
                "Undo this inbox decision"
            }),
        !s.today.pending && s.today.worker.is_some(),
    )
}

fn dismiss_button(touch: bool) -> El {
    chrome_button("today-toast-dismiss", "×", false, |s, tx| {
        restore_focus(s, tx);
        dismiss(s);
    })
    .size(target_size(touch, 23.0), target_size(touch, 24.0))
    .px(0.0)
    .label("Dismiss undo notification")
    .help("Dismiss")
    .press_on_return()
    .preserve_focus_on_press(true)
}

pub(super) fn inline(s: &State, width: f32) -> Option<El> {
    let offer = s
        .today
        .undo_offer
        .as_ref()
        .filter(|offer| in_header(s) && available(s, offer))?;
    let caption = if width >= 420.0 {
        &offer.caption
    } else {
        offer.short_caption
    };
    Some(
        row()
            .key("today-decision-toast")
            .min_w(0.0)
            .grow(1.0)
            .items_center()
            .justify_end()
            .gap(if width >= 280.0 { 8.0 } else { 4.0 })
            .child(
                if width < 256.0 {
                    crate::ui::controls::Feedback::Success.mark()
                } else {
                    label(caption)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .color(color(theme::DONE))
                }
                .help(format!("{}. {}", offer.caption, offer.title)),
            )
            .child(undo_button(s, offer, true))
            .child(dismiss_button(true)),
    )
}

pub(crate) fn card(s: &State, touch: bool) -> Option<El> {
    if in_header(s) {
        return None;
    }
    let offer = s
        .today
        .undo_offer
        .as_ref()
        .filter(|offer| available(s, offer))?;
    Some(
        crate::ui::motion::feedback(col().key("today-decision-toast"))
            .w_full()
            .gap(3.0)
            .padding(9.0)
            .radius(6.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::CHROME))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(5.0)
                    .child(crate::ui::controls::Feedback::Success.mark())
                    .child(
                        text(&offer.caption)
                            .grow(1.0)
                            .min_w(0.0)
                            .font(crate::ui::type_scale::emphasis())
                            .color(color(theme::TEXT))
                            .truncate()
                            .help_when_truncated(&offer.caption),
                    )
                    .child(undo_button(s, offer, touch))
                    .child(dismiss_button(touch)),
            )
            .child(
                label(&offer.title)
                    .truncate()
                    .help_when_truncated(&offer.title),
            ),
    )
}
