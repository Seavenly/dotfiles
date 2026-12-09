use std::{sync::mpsc::TryRecvError, time::Duration};

use collie::hq::{
    Agent,
    task_cleanup::{ArchiveEntry, HiddenArchive, Pending},
};
use rune::{El, ScrollSpec, Tx, col, row, text};

use crate::{
    State, theme,
    ui::{
        chrome_button, color, divider, font, form_overlay, label, primary_button, relative_age, unix_time,
        with_availability,
    },
};

const LIMIT: usize = 100;
const CLOSE: &str = "archive-retention-close";
const POLL: Duration = Duration::from_millis(150);

pub(super) struct Dialog {
    entries: Vec<Entry>,
    return_focus: Option<String>,
    pending: Option<Pending<HiddenArchive>>,
    hidden: Option<usize>,
    error: Option<String>,
}

struct Entry {
    address: ArchiveEntry,
    title: String,
    provider: &'static str,
    directory: String,
}

pub(crate) fn eligible(agent: &Agent) -> bool {
    agent.archive_old && agent.visible_in_archive() && agent.archive_ready()
}

pub(crate) fn open(s: &mut State, rows: Vec<usize>, tx: &mut Tx) {
    if s.archive_retention.is_some() || s.task_cleanup.is_some() || s.hq_worker.is_none() {
        return;
    }
    let mut older: Vec<_> = rows
        .into_iter()
        .filter_map(|index| {
            let agent = s.archive.agents.get(index)?;
            eligible(agent).then_some(agent)
        })
        .collect();
    older.sort_by_key(|agent| (agent.archived_at, &agent.id));
    let entries: Vec<_> = older
        .into_iter()
        .take(LIMIT)
        .filter_map(|agent| {
            Some(Entry {
                address: ArchiveEntry {
                    id: agent.id.clone(),
                    archived_at: agent.archived_at?,
                },
                title: agent.title.clone(),
                provider: agent.provider.name(),
                directory: agent.cwd.clone(),
            })
        })
        .collect();
    if entries.is_empty() {
        return;
    }
    s.archive_retention = Some(Dialog {
        entries,
        return_focus: tx.focused().map(str::to_owned),
        pending: None,
        hidden: None,
        error: None,
    });
    tx.focus_when_shown(CLOSE, tx.by_keys());
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.archive_retention.take() {
        let focus = if dialog.hidden.is_some() {
            "archive-search"
        } else {
            dialog.return_focus.as_deref().unwrap_or("archive-search")
        };
        tx.focus_when_shown(focus, tx.by_keys());
    }
}

fn hide(s: &mut State, tx: &mut Tx) {
    let (Some(dialog), Some(worker)) = (&mut s.archive_retention, &s.hq_worker) else {
        return;
    };
    if dialog.pending.is_some() || dialog.hidden.is_some() {
        return;
    }
    dialog.error = None;
    match worker.hide_old_archive(
        dialog
            .entries
            .iter()
            .map(|entry| entry.address.clone())
            .collect(),
    ) {
        Ok(pending) => {
            dialog.pending = Some(pending);
            tx.wake_after(POLL);
        }
        Err(error) => dialog.error = Some(error.to_string()),
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.archive_retention else {
        return false;
    };
    let Some(pending) = &dialog.pending else {
        return false;
    };
    let result = match pending.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Disconnected) => Err("HQ stopped responding to Archive.".into()),
        Err(TryRecvError::Empty) => {
            tx.wake_after(POLL);
            return false;
        }
    };
    dialog.pending = None;
    match result {
        Ok(value) => dialog.hidden = Some(value.hidden),
        Err(error) => dialog.error = Some(error),
    }
    tx.focus_when_shown(CLOSE, false);
    true
}

fn caption(count: usize) -> String {
    if count == 1 {
        "1 conversation".into()
    } else {
        format!("{count} conversations")
    }
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.archive_retention.as_ref()?;
    let busy = dialog.pending.is_some();
    let hidden = dialog.hidden;
    let count = dialog.entries.len();
    let title = "Hide older conversations";
    let short = touch && height < 235.0;
    let heading = col()
        .key("archive-retention-heading")
        .w_full()
        .padding(if short { 10.0 } else { 15.0 })
        .gap(5.0)
        .child(
            text(title)
                .font(font(17.0, 650.0))
                .color(color(theme::TEXT)),
        )
        .child(
            label(if let Some(hidden) = hidden {
                format!("Moved {} to Hidden.", caption(hidden))
            } else if dialog
                .entries
                .iter()
                .any(|entry| entry.address.archived_at == 0)
            {
                format!(
                    "{} · At least seven days old or date unavailable",
                    caption(count)
                )
            } else {
                format!("{} closed at least seven days ago.", caption(count))
            })
            .wrap(),
        )
        .child(label("You can restore them from Hidden.").wrap());
    let mut list = col().w_full().gap(3.0).padding(8.0);
    if hidden.is_none() {
        let now = unix_time();
        for entry in &dialog.entries {
            let age = if entry.address.archived_at == 0 {
                None
            } else {
                relative_age(entry.address.archived_at, now)
            };
            list = list.child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .gap(3.0)
                    .padding(7.0)
                    .key(format!("older-archive/{}", entry.address.id))
                    .child(
                        row()
                            .w_full()
                            .gap(7.0)
                            .items_center()
                            .child(
                                text(&entry.title)
                                    .font(font(12.0, 600.0))
                                    .color(color(theme::TEXT))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate()
                                    .help_when_truncated(&entry.title),
                            )
                            .child(label(entry.provider))
                            .child(label(age.as_deref().unwrap_or("Date unavailable"))),
                    )
                    .children((!entry.directory.is_empty()).then(|| {
                        label(&entry.directory)
                            .truncate()
                            .help_when_truncated(&entry.directory)
                    })),
            );
        }
    }
    let (heading, scroll_heading) = if short {
        (None, Some(heading))
    } else {
        (Some(heading), None)
    };
    let content = (short || hidden.is_none()).then(|| {
        col()
            .key("archive-retention-list")
            .w_full()
            .min_h(0.0)
            .shrink()
            .max_h(260.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(scroll_heading)
            .children(hidden.is_none().then_some(list.key("archive-retention-entries")))
    });
    let actions = row()
        .key("archive-retention-actions")
        .w_full()
        .min_w(0.0)
        .shrink_by(0.0)
        .gap(8.0)
        .px(12.0)
        .py(if short { 6.0 } else { 12.0 })
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).children(
                dialog
                    .error
                    .as_ref()
                    .map(|error| label(error).color(color(theme::WORKING)).wrap()),
            ),
        )
        .child(with_availability(
            chrome_button(
                CLOSE,
                if hidden.is_some() { "Close" } else { "Cancel" },
                false,
                close,
            )
            .h(if touch { 44.0 } else { 28.0 })
            .press_on_return(),
            !busy,
        ))
        .children(hidden.is_none().then(|| {
            with_availability(
                primary_button(
                    "archive-retention-confirm",
                    &if busy {
                        "Moving…".into()
                    } else {
                        format!("Hide {count}")
                    },
                    hide,
                )
                .h(if touch { 44.0 } else { 30.0 }),
                !busy && s.hq_worker.is_some(),
            )
        }));
    Some(
        form_overlay("archive-retention-overlay", bounds)
            .child(
                col()
                    .key("archive-retention-dialog")
                    .role("dialog")
                    .label(title)
                    .modal_tx(!busy, close)
                    .w((width - 28.0).clamp(0.0, 520.0))
                    .max_h((height - 28.0).clamp(0.0, 400.0))
                    .min_h(0.0)
                    .radius(9.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::PANEL))
                    .children(heading)
                    .children(content)
                    .child(divider())
                    .child(actions),
            ),
    )
}

pub(super) fn finished(s: &State) -> bool {
    s.archive_retention
        .as_ref()
        .is_some_and(|dialog| dialog.hidden.is_some())
}
