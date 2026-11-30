use std::time::{Duration, Instant};

use rune::{El, Tx, col, row, text};
use rune_rex_prototype::today::{Choice, Decision, DecisionResult, Snapshot};

use crate::{
    State, theme,
    ui::{button, color, font, label, with_availability},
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
    let caption = match decision.action {
        Decision::Done => "Done today".to_owned(),
        Decision::DoneGit => "Moved to Done and committed".to_owned(),
        Decision::Keep => "Kept in inbox and committed".to_owned(),
        Decision::Tomorrow => "Snoozed until tomorrow".to_owned(),
        Decision::Week => entry.snooze_until.as_ref().map_or_else(
            || "Snoozed until next week".to_owned(),
            |day| format!("Snoozed until {day}"),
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
    });
    tx.wake_after(PRESENT_FOR);
}

fn available(s: &State, offer: &Offer) -> bool {
    offer.epoch == s.snapshot.connection_epoch && Instant::now() < offer.until
}

pub(super) fn expire(s: &mut State) -> bool {
    if s.today
        .undo_offer
        .as_ref()
        .is_some_and(|offer| !available(s, offer))
    {
        s.today.undo_offer = None;
        return true;
    }
    false
}

pub(crate) fn dismiss(s: &mut State) {
    s.today.undo_offer = None;
}

fn undo(s: &mut State) {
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
    if !s.today.submit(choice)
        && !s.today.open
        && let Some(error) = &s.today.decision_error
    {
        s.notice = error.clone();
    }
}

pub(crate) fn card(s: &State) -> Option<El> {
    let offer = s
        .today
        .undo_offer
        .as_ref()
        .filter(|offer| available(s, offer))?;
    Some(
        col()
            .key("today-decision-toast")
            .w_full()
            .gap(7.0)
            .padding(11.0)
            .radius(6.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::CHROME))
            .child(
                text(&offer.caption)
                    .font(font(13.0, 650.0))
                    .color(color(theme::TEXT))
                    .truncate(),
            )
            .child(
                label(&offer.title)
                    .truncate()
                    .help_when_truncated(&offer.title),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(with_availability(
                        button("today-toast-undo", "Undo", |s, _| undo(s)).help(
                            if s.today.worker.is_none() {
                                "Undo is available after HQ reconnects"
                            } else {
                                "Undo this inbox decision"
                            },
                        ),
                        !s.today.pending && s.today.worker.is_some(),
                    ))
                    .child(button("today-toast-dismiss", "Dismiss", |s, _| dismiss(s))),
            ),
    )
}
