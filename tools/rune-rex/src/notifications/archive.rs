use std::time::{Duration, Instant};

use rune::{El, Tx, col, row, text};
use rune_rex_prototype::{backend::Target, hq::Agent};

use crate::{
    State, theme,
    ui::{button, color, font, label},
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

pub(super) fn card(s: &State) -> Option<El> {
    let undo = s.archive_undo.as_ref()?;
    let archived_at = undo.archived_at?;
    let id = undo.agent.clone();
    Some(
        col()
            .key("archive-undo-toast")
            .w_full()
            .gap(7.0)
            .padding(11.0)
            .radius(6.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::CHROME))
            .child(
                text(format!("Archived {}", undo.title))
                    .font(font(13.0, 650.0))
                    .color(color(theme::TEXT))
                    .truncate(),
            )
            .child(label("Resume the conversation from this archive.").wrap())
            .child(
                row()
                    .gap(6.0)
                    .child(button("archive-undo", "Undo", move |s, _| {
                        if let Some(worker) = &s.hq_worker {
                            match worker.resume(&id, archived_at) {
                                Ok(reply) => {
                                    s.archive_undo = None;
                                    s.follow_archive_resume(reply);
                                }
                                Err(error) => s.notice = error.to_string(),
                            }
                        }
                    }))
                    .child(button("archive-undo-dismiss", "Dismiss", |s, _| {
                        s.archive_undo = None;
                    })),
            ),
    )
}
