use std::time::{Duration, Instant};

use collie::{backend::Target, hq::Agent};
use rune::{El, Tx, row, text};

use crate::{
    State, theme,
    ui::{chrome_button, color, font},
};

const ARCHIVE_WAIT: Duration = Duration::from_secs(20);
const UNDO_TIME: Duration = Duration::from_secs(12);

pub(crate) struct ArchiveUndo {
    agent: String,
    target: Target,
    title: String,
    epoch: u64,
    until: Instant,
    archived_at: Option<u64>,
}

impl ArchiveUndo {
    pub(crate) fn new(agent: &Agent, epoch: u64) -> Self {
        Self {
            agent: agent.id.clone(),
            target: agent.target.clone(),
            title: agent.title.clone(),
            epoch,
            until: Instant::now() + ARCHIVE_WAIT,
            archived_at: None,
        }
    }

    pub(super) fn available(&self) -> bool {
        self.archived_at.is_some()
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(undo) = &mut s.archive_undo else {
        return false;
    };
    let now = Instant::now();
    if undo.epoch != s.snapshot.connection_epoch || now >= undo.until {
        s.archive_undo = None;
        return true;
    }
    let live = s
        .attention
        .agents
        .iter()
        .any(|agent| agent.id == undo.agent);
    let archived_at = s
        .archive
        .find_agent(&undo.agent)
        .filter(|agent| !live && agent.target == undo.target)
        .and_then(|agent| agent.archived_at);
    match (undo.archived_at, archived_at) {
        (None, Some(at)) => {
            undo.archived_at = Some(at);
            undo.until = now + UNDO_TIME;
            tx.wake_after(UNDO_TIME);
            tx.announce(
                format!("Archived {}. Undo is available.", undo.title),
                rune::LiveRegion::Polite,
            );
            true
        }
        (Some(previous), current) if current != Some(previous) => {
            s.archive_undo = None;
            true
        }
        _ => {
            tx.wake_after(undo.until.saturating_duration_since(now));
            false
        }
    }
}

pub(crate) fn undo_identity(s: &State) -> Option<(&str, u64)> {
    let undo = s.archive_undo.as_ref()?;
    let archived_at = undo.archived_at?;
    (undo.epoch == s.snapshot.connection_epoch && Instant::now() < undo.until)
        .then_some((&undo.agent, archived_at))
}

pub(crate) fn undo_archive(s: &mut State, tx: &mut Tx) {
    let (Some((id, archived_at)), Some(worker)) = (undo_identity(s), &s.hq_worker) else {
        tx.live_only();
        return;
    };
    match worker.resume(id, archived_at) {
        Ok(reply) => {
            s.archive_undo = None;
            s.follow_archive_resume(reply);
        }
        Err(error) => s.notice = error.to_string(),
    }
}

pub(super) fn card(s: &State) -> Option<El> {
    let (id, archived_at) = undo_identity(s)?;
    let id = id.to_owned();
    let undo = s.archive_undo.as_ref()?;
    let title = format!("Archived {}", undo.title);
    Some(
        row()
            .key("archive-undo-toast")
            .w_full()
            .gap(4.0)
            .px(8.0)
            .py(5.0)
            .items_center()
            .radius(6.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::CHROME))
            .child(
                text(&title)
                    .font(font(12.0, 550.0))
                    .color(color(theme::TEXT))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help_when_truncated(&title),
            )
            .child(
                chrome_button("archive-undo", "Undo", false, move |s, tx| {
                    if undo_identity(s) == Some((&id, archived_at)) {
                        undo_archive(s, tx);
                    } else {
                        tx.live_only();
                    }
                })
                .press_on_return()
                .h(26.0)
                .label("Undo task archive")
                .help("Resume the archived conversation"),
            )
            .child(
                chrome_button("archive-undo-dismiss", "×", false, |s, _| {
                    s.archive_undo = None;
                })
                .press_on_return()
                .size(24.0, 24.0)
                .px(0.0)
                .label("Dismiss archive notice")
                .help("Dismiss archive notice"),
            ),
    )
}
