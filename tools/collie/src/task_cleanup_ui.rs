use std::{
    path::Path,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

use collie::{
    backend::Target,
    hq::task_cleanup::{
        Address, ArchiveRecord, Confirmation, HistoryEntry, Kind, Pending, Plan, Progress, Run,
        Status, Step,
    },
    worker::{Connection, ShellPlace},
};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, row, text};

use crate::{
    State, theme,
    ui::{
        chrome_button, color, danger_button, divider, font, form_overlay, label, primary_button,
        with_availability,
    },
};

const CANCEL: &str = "cleanup-cancel";
const LIST: &str = "cleanup-steps";
const POLL: Duration = Duration::from_millis(150);

pub(super) struct Dialog {
    address: Address,
    epoch: u64,
    return_focus: Option<String>,
    plan: Option<Plan>,
    selected: Vec<bool>,
    cursor: usize,
    armed: Option<usize>,
    phase: Phase,
    progress: Option<Progress>,
    verified_holders: Vec<String>,
    older: Option<HistoryEntry>,
    newer: Option<HistoryEntry>,
    error: Option<String>,
}

impl Dialog {
    fn new(
        address: Address,
        epoch: u64,
        return_focus: Option<String>,
        phase: Phase,
        error: Option<String>,
    ) -> Self {
        Self {
            address,
            epoch,
            return_focus,
            plan: None,
            selected: Vec::new(),
            cursor: 0,
            armed: None,
            phase,
            progress: None,
            verified_holders: Vec::new(),
            older: None,
            newer: None,
            error,
        }
    }

    fn set_plan(&mut self, plan: Plan) {
        self.selected = plan.steps.iter().map(|step| step.selected).collect();
        self.plan = Some(plan);
    }

    fn can_confirm(&self) -> bool {
        matches!(self.phase, Phase::Review)
            && self.error.is_none()
            && self.armed.is_none()
            && self.selected.iter().any(|selected| *selected)
    }
}

enum Phase {
    Checking(Pending<Plan>),
    Review,
    Starting(Pending<Run>),
    Running {
        id: String,
        next: Instant,
        reading: Option<Pending<Progress>>,
    },
    Finished(Option<Instant>),
    History(Option<Pending<ArchiveRecord>>),
}

pub(crate) fn open_history(s: &mut State, id: &str, at: u64, tx: &mut Tx) {
    let Some(agent) = s
        .tracked_agent(id)
        .filter(|entry| entry.archived_at == Some(at) && entry.archive_has_cleanup)
    else {
        return;
    };
    open_saved(s, id, agent.target.clone(), at, None, tx);
}

pub(crate) fn recovery_button(s: &State, agent: &collie::hq::Agent, touch: bool) -> Option<El> {
    let entry = agent.cleanup_recovery.clone()?;
    if agent.archived_at == Some(entry.archived_at) && agent.archive_has_cleanup {
        return None;
    }
    let id = agent.id.clone();
    Some(with_availability(
        chrome_button(
            &format!("task-cleanup-recovery/{id}"),
            "Recovery folder",
            false,
            move |s, tx| open_recovery(s, &id, &entry, tx),
        )
        .h(crate::ui::controls::target_size(touch, 24.0)),
        s.hq_worker.is_some(),
    ))
}

fn open_recovery(s: &mut State, id: &str, entry: &HistoryEntry, tx: &mut Tx) {
    let Some(agent) = s
        .tracked_agent(id)
        .filter(|agent| agent.cleanup_recovery.as_ref() == Some(entry))
    else {
        return;
    };
    open_saved(
        s,
        id,
        agent.target.clone(),
        entry.archived_at,
        Some(&entry.attempt),
        tx,
    );
}

fn open_saved(
    s: &mut State,
    id: &str,
    target: Target,
    at: u64,
    attempt: Option<&str>,
    tx: &mut Tx,
) {
    let Some(worker) = &s.hq_worker else {
        return;
    };
    if s.task_cleanup.is_some() {
        return;
    }
    let (pending, error) = match worker.archive_cleanup_record(id.to_owned(), at, attempt) {
        Ok(pending) => (Some(pending), None),
        Err(error) => (None, Some(error.to_string())),
    };
    s.task_cleanup = Some(Dialog::new(
        Address {
            target,
            agent: Some(id.to_owned()),
            archived_at: Some(at),
        },
        s.snapshot.connection_epoch,
        tx.focused().map(str::to_owned),
        Phase::History(pending),
        error,
    ));
    tx.focus_when_shown(CANCEL, false);
    tx.wake_after(POLL);
}

fn visit_history(s: &mut State, entry: &HistoryEntry, tx: &mut Tx) {
    let (Some(worker), Some(dialog)) = (&s.hq_worker, &mut s.task_cleanup) else {
        return;
    };
    if !matches!(dialog.phase, Phase::History(None)) {
        return;
    }
    let Some(agent) = dialog.address.agent.clone() else {
        return;
    };
    match worker.archive_cleanup_record(agent, entry.archived_at, Some(&entry.attempt)) {
        Ok(pending) => {
            dialog.address.archived_at = Some(entry.archived_at);
            dialog.phase = Phase::History(Some(pending));
            dialog.plan = None;
            dialog.progress = None;
            dialog.error = None;
            dialog.older = None;
            dialog.newer = None;
            tx.focus(CANCEL, false);
            tx.scroll_to_instant(LIST, 0.0, 0.0);
            tx.wake_after(POLL);
        }
        Err(error) => dialog.error = Some(error.to_string()),
    }
}

impl Phase {
    fn busy(&self) -> bool {
        matches!(self, Self::Starting(_) | Self::Running { .. })
    }
}

fn receive<T>(pending: &Pending<T>) -> Option<Result<T, String>> {
    match pending.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Disconnected) => Some(Err("HQ stopped responding to cleanup.".into())),
        Err(TryRecvError::Empty) => None,
    }
}

pub(super) fn open(s: &mut State, target: &Target, tx: &mut Tx) {
    if s.task_cleanup.is_some() {
        return;
    }
    if !matches!(s.snapshot.connection, Connection::Online(_)) || s.hq_worker.is_none() {
        crate::command_ui::navigation::set_feedback(
            s,
            "Task cleanup needs the Rex and HQ connections.".into(),
            tx,
        );
        return;
    }
    if crate::ui::terminal_for(s, target).is_none() {
        return;
    }
    let agent = s
        .attention
        .agents
        .iter()
        .find(|agent| agent.archived_at.is_none() && &agent.target == target);
    if agent.is_some_and(|agent| agent.background_viewer) {
        crate::command_ui::navigation::set_feedback(
            s,
            "Use Close viewer for a running Claude background job.".into(),
            tx,
        );
        return;
    }
    let address = Address {
        target: target.clone(),
        agent: agent.map(|agent| agent.id.clone()),
        archived_at: None,
    };
    let return_focus = s
        .confirm_close
        .take()
        .and_then(|confirm| confirm.return_focus)
        .or_else(|| tx.focused().map(str::to_owned));
    request_preview(s, address, return_focus, tx);
}

pub(crate) fn open_archived(s: &mut State, id: &str, at: u64, tx: &mut Tx) {
    if s.task_cleanup.is_some() || !matches!(s.snapshot.connection, Connection::Online(_)) {
        return;
    }
    let Some(agent) = s.tracked_agent(id).filter(|entry| {
        entry.archived_at == Some(at) && entry.archive_can_cleanup && entry.archive_ready()
    }) else {
        return;
    };
    let address = Address {
        target: agent.target.clone(),
        agent: Some(agent.id.clone()),
        archived_at: Some(at),
    };
    request_preview(s, address, Some(format!("archive-cleanup/{id}")), tx);
}

fn request_preview(s: &mut State, address: Address, return_focus: Option<String>, tx: &mut Tx) {
    let Some(worker) = &s.hq_worker else {
        return;
    };
    let (phase, error) = match worker.cleanup_preview(address.clone()) {
        Ok(request) => (Phase::Checking(request), None),
        Err(error) => (Phase::Review, Some(error.to_string())),
    };
    s.task_cleanup = Some(Dialog::new(
        address,
        s.snapshot.connection_epoch,
        return_focus,
        phase,
        error,
    ));
    tx.focus_when_shown(CANCEL, false);
    tx.wake_after(POLL);
}

fn restore_focus(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = s.task_cleanup.take() else {
        return;
    };
    let focus = if dialog.address.archived_at.is_some()
        || crate::ui::terminal_for(s, &dialog.address.target).is_some()
    {
        dialog.return_focus.as_deref().unwrap_or("terminal")
    } else if s.snapshot.selected.is_some() {
        "terminal"
    } else {
        "new-terminal"
    };
    tx.focus_when_shown(focus, tx.by_keys());
}

fn current_target(s: &State, dialog: &Dialog) -> bool {
    if dialog.epoch != s.snapshot.connection_epoch
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        return false;
    }
    if let Some(at) = dialog.address.archived_at {
        return dialog
            .address
            .agent
            .as_deref()
            .and_then(|id| s.tracked_agent(id))
            .is_some_and(|agent| {
                agent.target == dialog.address.target
                    && agent.archived_at == Some(at)
                    && agent.archive_ready()
            });
    }
    crate::ui::terminal_for(s, &dialog.address.target).is_some()
}

fn can_recheck(s: &State, dialog: &Dialog) -> bool {
    let (Some(at), Some(plan), Some(progress)) =
        (dialog.address.archived_at, &dialog.plan, &dialog.progress)
    else {
        return false;
    };
    matches!(dialog.phase, Phase::History(None))
        && dialog
            .newer
            .as_ref()
            .is_none_or(|entry| entry.archived_at != at)
        && s.hq_worker.is_some()
        && current_target(s, dialog)
        && dialog
            .address
            .agent
            .as_deref()
            .and_then(|id| s.tracked_agent(id))
            .is_some_and(|agent| agent.archive_can_cleanup)
        && progress.steps.iter().any(|outcome| {
            matches!(outcome.status, Status::Failed | Status::Skipped)
                && outcome.holding_folder.is_none()
                && plan.steps.iter().any(|step| {
                    step.id == outcome.id && matches!(step.kind, Kind::Review | Kind::Worktree)
                })
        })
}

fn recheck_history(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = s
        .task_cleanup
        .as_ref()
        .filter(|dialog| can_recheck(s, dialog))
    else {
        return;
    };
    let address = dialog.address.clone();
    let return_focus = dialog.return_focus.clone();
    request_preview(s, address, return_focus, tx);
}

fn start(s: &mut State, tx: &mut Tx) {
    let current = s
        .task_cleanup
        .as_ref()
        .is_some_and(|dialog| current_target(s, dialog));
    let Some(dialog) = &mut s.task_cleanup else {
        return;
    };
    let (Some(worker), Some(plan)) = (&s.hq_worker, &dialog.plan) else {
        return;
    };
    if !dialog.can_confirm() {
        return;
    }
    if !current {
        dialog.error = Some("This task changed. Open a fresh cleanup preview.".into());
        return;
    }
    let picked: Vec<_> = plan
        .steps
        .iter()
        .zip(&dialog.selected)
        .filter_map(|(step, selected)| selected.then_some(step))
        .collect();
    let request = Confirmation {
        address: dialog.address.clone(),
        receipt: plan.receipt.clone(),
        steps: picked.iter().map(|step| step.id.clone()).collect(),
        confirmed: picked
            .iter()
            .filter(|step| step.confirmation)
            .map(|step| step.id.clone())
            .collect(),
    };
    dialog.armed = None;
    dialog.error = None;
    match worker.cleanup_start(request) {
        Ok(request) => {
            dialog.phase = Phase::Starting(request);
            tx.wake_after(POLL);
        }
        Err(error) => dialog.error = Some(error.to_string()),
    }
}

fn refresh(s: &mut State, tx: &mut Tx) {
    let current = s
        .task_cleanup
        .as_ref()
        .is_some_and(|dialog| current_target(s, dialog));
    let (Some(dialog), Some(worker)) = (&mut s.task_cleanup, &s.hq_worker) else {
        return;
    };
    if !matches!(dialog.phase, Phase::Review) || !current {
        return;
    }
    match worker.cleanup_preview(dialog.address.clone()) {
        Ok(request) => {
            dialog.plan = None;
            dialog.error = None;
            dialog.selected.clear();
            dialog.cursor = 0;
            dialog.armed = None;
            dialog.phase = Phase::Checking(request);
            tx.focus_when_shown(CANCEL, false);
            tx.wake_after(POLL);
        }
        Err(error) => dialog.error = Some(error.to_string()),
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.task_cleanup else {
        return false;
    };
    let now = Instant::now();
    match &mut dialog.phase {
        Phase::Checking(request) => {
            if let Some(result) = receive(request) {
                dialog.phase = Phase::Review;
                match result {
                    Ok(plan) => dialog.set_plan(plan),
                    Err(error) => dialog.error = Some(error),
                }
                return true;
            }
        }
        Phase::Starting(request) => {
            if let Some(result) = receive(request) {
                dialog.phase = match result {
                    Ok(run) => Phase::Running {
                        id: run.id,
                        next: now,
                        reading: None,
                    },
                    Err(error) => {
                        dialog.error = Some(error);
                        Phase::Review
                    }
                };
                tx.wake_after(POLL);
                return true;
            }
        }
        Phase::Running { id, next, reading } => {
            if let Some(result) = reading.as_ref().and_then(receive) {
                *reading = None;
                *next = now + Duration::from_millis(200);
                match result {
                    Ok(progress) => {
                        dialog.error = progress.error.clone();
                        if progress.finished {
                            let kept = dialog.plan.as_ref().is_some_and(|plan| {
                                progress.steps.iter().any(|outcome| {
                                    outcome.status == Status::Skipped
                                        && plan.steps.iter().any(|step| {
                                            step.id == outcome.id && step.kind == Kind::Worktree
                                        })
                                })
                            });
                            let dismiss = (!progress.failed() && !kept)
                                .then(|| now + Duration::from_millis(900));
                            dialog.phase = Phase::Finished(dismiss);
                            tx.focus_when_shown(CANCEL, false);
                        }
                        dialog.progress = Some(progress);
                    }
                    Err(error) => {
                        dialog.error = Some(error);
                        *next = now + Duration::from_secs(1);
                    }
                }
                tx.wake_after(POLL);
                return true;
            }
            if reading.is_none() && now >= *next {
                match s
                    .hq_worker
                    .as_ref()
                    .map(|worker| worker.cleanup_progress(id.clone()))
                {
                    Some(Ok(request)) => *reading = Some(request),
                    Some(Err(error)) => {
                        dialog.error = Some(error.to_string());
                        *next = now + Duration::from_secs(1);
                        tx.wake_after(Duration::from_secs(1));
                        return true;
                    }
                    None => {
                        let message = "HQ disconnected. The Rex host may still be running cleanup.";
                        let changed = dialog.error.as_deref() != Some(message);
                        dialog.error = Some(message.into());
                        *next = now + Duration::from_secs(1);
                        tx.wake_after(Duration::from_secs(1));
                        return changed;
                    }
                }
            }
        }
        Phase::History(Some(request)) => {
            if let Some(result) = receive(request) {
                dialog.phase = Phase::History(None);
                match result {
                    Ok(record) => {
                        dialog.set_plan(record.plan);
                        dialog.progress = Some(record.progress);
                        dialog.verified_holders = record.verified_holders;
                        dialog.older = record.older;
                        dialog.newer = record.newer;
                    }
                    Err(error) => dialog.error = Some(error),
                }
                return true;
            }
        }
        Phase::History(None) => return false,
        Phase::Review | Phase::Finished(None) => return false,
        Phase::Finished(Some(dismiss)) if now >= *dismiss => {
            restore_focus(s, tx);
            return true;
        }
        Phase::Finished(Some(dismiss)) => {
            tx.wake_after(dismiss.saturating_duration_since(now));
            return false;
        }
    }
    tx.wake_after(POLL);
    false
}

fn selectable(step: &Step) -> bool {
    step.available && !step.kind.required()
}

fn toggle(dialog: &mut Dialog, index: usize) {
    let Some(step) = dialog.plan.as_ref().and_then(|plan| plan.steps.get(index)) else {
        return;
    };
    dialog.armed = None;
    dialog.cursor = index;
    if dialog.error.is_some() || !selectable(step) {
        return;
    }
    if step.confirmation && !dialog.selected[index] {
        dialog.armed = Some(index);
    } else {
        dialog.selected[index] = !dialog.selected[index];
    }
}

fn decide_step(dialog: &mut Dialog, index: usize, include: bool, tx: &mut Tx) {
    if dialog.armed != Some(index) {
        return;
    }
    dialog.armed = None;
    if include {
        dialog.selected[index] = true;
    }
    let row = format!("cleanup-step/{index}");
    tx.scroll_into_view_in(LIST, &row);
    tx.focus_when_shown(row, tx.by_keys());
    tx.instant();
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.task_cleanup else {
        return false;
    };
    if let Some(armed) = dialog.armed {
        let mut mods = event.mods;
        mods.shift = false;
        let include = mods == Default::default()
            && matches!(&event.key, Key::Text(value) if value.eq_ignore_ascii_case("y"))
            && !tx.key_repeat();
        decide_step(dialog, armed, include, tx);
        return true;
    }
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        if !dialog.phase.busy() || dialog.error.is_some() {
            restore_focus(s, tx);
        }
        return true;
    }
    if dialog.phase.busy() && dialog.error.is_none() {
        return true;
    }
    let Some(plan) = dialog
        .plan
        .as_ref()
        .filter(|_| matches!(dialog.phase, Phase::Review) && dialog.error.is_none())
    else {
        return false;
    };
    let forward = match &event.key {
        Key::Down => true,
        Key::Up => false,
        Key::Text(value) if value == "j" => true,
        Key::Text(value) if value == "k" => false,
        _ => return false,
    };
    let focused = tx
        .focused()
        .and_then(|key| key.strip_prefix("cleanup-step/"))
        .and_then(|index| index.parse::<usize>().ok());
    let mut candidates = plan.steps.iter().enumerate().filter(|(index, step)| {
        selectable(step)
            && focused.is_none_or(|current| {
                if forward {
                    *index > current
                } else {
                    *index < current
                }
            })
    });
    let next = if forward {
        candidates.next()
    } else {
        candidates.next_back()
    };
    if let Some((index, _)) = next {
        dialog.cursor = index;
        let key = format!("cleanup-step/{index}");
        tx.scroll_into_view_in(LIST, &key);
        tx.focus_when_shown(&key, true);
    }
    true
}

fn open_worktree_folder(s: &mut State, folder: &str, tx: &mut Tx) {
    let Some(dialog) = &s.task_cleanup else {
        return;
    };
    if s.hq_worker.is_none()
        || !matches!(s.snapshot.connection, Connection::Online(_))
        || dialog.epoch != s.snapshot.connection_epoch
        || !Path::new(folder).is_absolute()
    {
        return;
    }
    let space = &dialog.address.target.session;
    if crate::server_id::server_of(space) != crate::servers::active(s) {
        s.notice = "Select the server that owns this folder before opening it.".into();
        return;
    }
    let place = if s
        .snapshot
        .sessions
        .iter()
        .any(|session| &session.session_id == space)
    {
        ShellPlace::Session(space.clone())
    } else {
        ShellPlace::NewSpace(
            Path::new(folder)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
        )
    };
    let directory = s.exact_shell_directory(Some(folder.to_owned()));
    if s.request_shell(place, directory, false) {
        restore_focus(s, tx);
    }
}

fn folder_actions(folder: &str, online: bool, verified: bool, index: usize) -> El {
    let copy = folder.to_owned();
    let open = copy.clone();
    row()
        .gap(5.0)
        .items_center()
        .flex_wrap()
        .child(
            chrome_button(
                &format!("cleanup-copy-folder/{index}"),
                "Copy path",
                false,
                move |_, tx| {
                    tx.copy(copy.clone());
                    tx.announce("Worktree path copied", rune::LiveRegion::Polite);
                },
            )
            .press_on_return()
            .h(21.0)
            .px(7.0)
            .help(folder),
        )
        .children(verified.then(|| {
            with_availability(
                chrome_button(
                    &format!("cleanup-open-folder/{index}"),
                    "Open shell",
                    false,
                    move |s, tx| {
                        open_worktree_folder(s, &open, tx);
                    },
                )
                .press_on_return()
                .h(21.0)
                .px(7.0)
                .help(folder),
                online,
            )
        }))
}

fn step_row(dialog: &Dialog, step: &Step, index: usize, online: bool) -> El {
    let outcome = dialog
        .progress
        .as_ref()
        .and_then(|progress| progress.steps.iter().find(|outcome| outcome.id == step.id));
    let checked = dialog.selected[index];
    let armed = dialog.armed == Some(index);
    let can_toggle =
        matches!(dialog.phase, Phase::Review) && dialog.error.is_none() && selectable(step);
    let (mark, tone) = match outcome.map(|outcome| outcome.status) {
        Some(Status::Running) => ("…", theme::WORKING),
        Some(Status::Done) => ("✓", theme::DONE),
        Some(Status::Failed) => ("×", theme::BLOCKED),
        Some(Status::Skipped) => ("–", theme::MUTED),
        _ if checked => ("✓", theme::TEXT),
        _ if can_toggle => ("", theme::MUTED),
        _ => ("–", theme::MUTED),
    };
    let mut details = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(&step.title)
                .font(font(12.0, 620.0))
                .color(color(theme::TEXT))
                .wrap(),
        )
        .children((!step.detail.is_empty()).then(|| label(&step.detail).wrap()));
    if let Some(detail) = outcome.and_then(|outcome| outcome.detail.as_deref()) {
        details = details.child(label(detail).color(color(tone)).wrap());
    } else if !step.reasons.is_empty() && outcome.is_none_or(|step| step.status != Status::Done) {
        let action = if armed {
            "Confirm this step"
        } else if checked {
            "Confirmed"
        } else {
            "Keep"
        };
        details = details.child(
            label(format!("{action} · {}", step.reasons.join(" ")))
                .color(color(theme::WORKING))
                .wrap(),
        );
    }
    if let Some(outcome) =
        outcome.filter(|outcome| matches!(outcome.status, Status::Failed | Status::Skipped))
        && let Some(folder) = outcome
            .holding_folder
            .as_deref()
            .or(step.worktree_folder.as_deref())
        && matches!(dialog.phase, Phase::Finished(_) | Phase::History(_))
    {
        let verified = !matches!(dialog.phase, Phase::History(_))
            || outcome.holding_folder.is_none()
            || dialog.verified_holders.iter().any(|path| path == folder);
        if !verified {
            details = details.child(label("HQ could not verify this holding folder.").wrap());
        }
        details = details.child(folder_actions(folder, online, verified, index));
    }
    let mark = text(mark).font(font(12.0, 650.0)).color(color(tone));
    let mark = row().w(15.0).h(15.0).center().radius(3.0).child(mark);
    let mark = if can_toggle {
        mark.border(
            1.0,
            color(if armed { theme::WORKING } else { theme::MUTED }),
        )
        .fill(color(if checked {
            theme::SELECTED
        } else {
            theme::PANEL
        }))
    } else {
        mark
    };
    let mut element = row()
        .key(format!("cleanup-step/{index}"))
        .w_full()
        .gap(8.0)
        .padding(8.0)
        .items_start()
        .radius(5.0)
        .fill(color(
            if matches!(dialog.phase, Phase::Review) && dialog.cursor == index {
                theme::CHROME
            } else {
                theme::PANEL
            },
        ))
        .child(mark)
        .child(details);
    if can_toggle {
        element = element
            .role("checkbox")
            .label(&step.title)
            .checked(checked)
            .focusable(true)
            .press_on_return()
            .focus_ring(1.0, 0.0, color(theme::LINK))
            .on_press_tx(crate::journal::press(
                "cleanup-step",
                move |s: &mut State, _| {
                    if let Some(dialog) = &mut s.task_cleanup {
                        toggle(dialog, index);
                    }
                },
            ));
    }
    element
}

// A decision applies to one step, never to the whole plan. Give its full
// title and reasons their own scroll position. A long worktree path must
// not compete with the two choices for space in the footer.
fn step_decision(step: &Step) -> El {
    col()
        .w_full()
        .gap(5.0)
        .px(4.0)
        .child(
            text(&step.title)
                .key("cleanup-decision-title")
                .font(crate::ui::type_scale::emphasis())
                .color(color(theme::TEXT))
                .wrap_anywhere(),
        )
        .children((!step.reasons.is_empty()).then(|| {
            label(step.reasons.join(" "))
                .key("cleanup-decision-warning")
                .color(color(theme::WORKING))
                .wrap()
        }))
        .children((!step.detail.is_empty()).then(|| {
            label(&step.detail).key("cleanup-decision-detail").wrap_anywhere()
        }))
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.task_cleanup.as_ref()?;
    let history = matches!(dialog.phase, Phase::History(_));
    let archived = dialog.address.archived_at.is_some();
    let touch_decision = if touch { dialog.armed } else { None };
    let compact = touch && height <= 300.0;
    let title = if touch_decision.is_some() {
        "Include this step?"
    } else if history {
        "Cleanup results"
    } else if archived {
        "Clean up archived worktree"
    } else {
        "Close task and clean up"
    };
    let busy = dialog.phase.busy();
    let finished = matches!(dialog.phase, Phase::Finished(_) | Phase::History(_));
    let secondary_height = if touch { 44.0 } else { 28.0 };
    let primary_height = if touch { 44.0 } else { 30.0 };
    let mut heading = col().w_full().gap(5.0).px(12.0).py(if compact { 8.0 } else { 15.0 })
        .child(text(title)
            .font(font(if compact { 15.0 } else { 17.0 }, 650.0))
            .color(color(theme::TEXT))
            .wrap());
    let mut steps = col().w_full().gap(2.0).padding(8.0);
    if let Some(plan) = &dialog.plan {
        let context = label(format!("{} · {}", plan.title, plan.space)).wrap();
        if compact && touch_decision.is_none() {
            steps = steps.child(context.px(8.0).pb(4.0));
        } else if !compact {
            heading = heading.child(context);
        }
    }
    if dialog.older.is_some() || dialog.newer.is_some() {
        let mut results = row().gap(6.0).items_center();
        if let Some(entry) = dialog.older.clone() {
            results = results.child(
                chrome_button(
                    "cleanup-older-result",
                    "Older result",
                    false,
                    move |s, tx| {
                        visit_history(s, &entry, tx);
                    },
                )
                .press_on_return(),
            );
        }
        if let Some(entry) = dialog.newer.clone() {
            results = results.child(
                chrome_button(
                    "cleanup-newer-result",
                    "Newer result",
                    false,
                    move |s, tx| {
                        visit_history(s, &entry, tx);
                    },
                )
                .press_on_return(),
            );
        }
        heading = heading.child(results);
    }
    let online = matches!(s.snapshot.connection, Connection::Online(_))
        && s.hq_worker.is_some()
        && dialog.epoch == s.snapshot.connection_epoch;
    if let Some(index) = touch_decision {
        steps = steps.child(step_decision(dialog.plan.as_ref()?.steps.get(index)?));
    } else if let Some(plan) = &dialog.plan {
        for (index, step) in plan.steps.iter().enumerate() {
            steps = steps.child(step_row(dialog, step, index, online));
        }
        for message in &plan.notes {
            steps = steps.child(label(message).wrap());
        }
    }
    let status = match &dialog.phase {
        Phase::Checking(_) => Some("Checking worktrees and reviews…"),
        Phase::Starting(_) => Some("Confirming task identity…"),
        Phase::Running { .. } if archived => Some("Running cleanup…"),
        Phase::Running { .. } => Some("Closing task…"),
        Phase::Finished(Some(_)) => Some("Done."),
        Phase::Finished(None) if dialog.progress.as_ref().is_some_and(Progress::failed) => {
            Some("Some steps failed. See the results above.")
        }
        Phase::Finished(None) => Some("Done. See the kept worktree folders above."),
        Phase::History(Some(_)) => Some("Loading cleanup results…"),
        Phase::History(None) => None,
        Phase::Review if touch_decision.is_some() => None,
        Phase::Review if dialog.armed.is_some() => Some("Press Y to confirm this step."),
        Phase::Review
            if archived
                && dialog.error.is_none()
                && !dialog.selected.iter().any(|selected| *selected)
                && dialog
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.steps.iter().any(|step| step.confirmation)) =>
        {
            Some("Select a step to review its usage check.")
        }
        Phase::Review => None,
    };
    let actions = row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .px(12.0)
        .py(if compact { 6.0 } else { 12.0 })
        .items_center()
        .child(
            col()
                .min_w(0.0)
                .grow(1.0)
                .gap(3.0)
                .children(status.map(|status| label(status).wrap()))
                .children(
                    dialog
                        .error
                        .as_ref()
                        .map(|error| label(error).color(color(theme::WORKING)).wrap()),
                ),
        );
    let actions = if let Some(index) = touch_decision {
        let decide = |include| {
            move |s: &mut State, tx: &mut Tx| {
                if let Some(dialog) = &mut s.task_cleanup {
                    decide_step(dialog, index, include, tx);
                }
            }
        };
        actions
            .child(
                chrome_button("cleanup-step-keep", "Keep as is", false, decide(false))
                    .h(secondary_height)
                    .shortcut_hint("Escape"),
            )
            .child(
                primary_button("cleanup-step-include", "Include step", decide(true))
                    .h(primary_height)
                    .shortcut_hint("Y"),
            )
    } else {
        actions
            .children((!busy || dialog.error.is_some()).then(|| {
                chrome_button(
                    CANCEL,
                    if finished || busy { "Close" } else { "Cancel" },
                    false,
                    restore_focus,
                )
                .h(secondary_height)
                .press_on_return()
            }))
            .children(can_recheck(s, dialog).then(|| {
                primary_button(
                    "cleanup-recheck-history",
                    "Recheck remaining work",
                    recheck_history,
                )
                .h(primary_height)
            }))
            .children(
                (matches!(dialog.phase, Phase::Review)
                    && dialog.error.is_some()
                    && s.hq_worker.is_some()
                    && current_target(s, dialog))
                .then(|| primary_button("cleanup-refresh", "Check again", refresh).h(primary_height)),
            )
            .children((!finished && !busy && dialog.error.is_none()).then(|| {
                with_availability(
                    danger_button(
                        "cleanup-confirm",
                        if archived {
                            "Run cleanup"
                        } else {
                            "Close task"
                        },
                        start,
                    )
                    .h(primary_height),
                    dialog.can_confirm(),
                )
            }))
    };
    Some(
        form_overlay("cleanup-overlay", bounds)
            .child(
                crate::ui::controls::dialog("cleanup-dialog", title, theme::PANEL)
                    .modal_tx(
                        (!busy || dialog.error.is_some()) && dialog.armed.is_none(),
                        restore_focus,
                    )
                    .on_key(key)
                    .w((width - 28.0).clamp(0.0, 560.0))
                    .max_h((height - if compact { 12.0 } else { 28.0 }).clamp(0.0, 432.0))
                    .child(heading)
                    .child(divider())
                    .child(
                        col()
                            .key(if touch_decision.is_some() { "cleanup-decision-scroll" } else { LIST })
                            .w_full()
                            .min_h(0.0)
                            .shrink()
                            .max_h(300.0)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .scroll_edge_fade(6.0)
                            .child(steps),
                    )
                    .child(divider())
                    .child(actions),
            ),
    )
}

pub(super) fn review_ready(s: &State) -> bool {
    s.task_cleanup
        .as_ref()
        .is_some_and(|dialog| matches!(dialog.phase, Phase::Review) && dialog.plan.is_some())
}

pub(super) fn finished(s: &State) -> bool {
    s.task_cleanup
        .as_ref()
        .is_some_and(|dialog| matches!(dialog.phase, Phase::Finished(_)))
}

pub(super) fn confirmation_error(s: &State) -> bool {
    s.task_cleanup.as_ref().is_some_and(|dialog| {
        matches!(dialog.phase, Phase::Review) && dialog.plan.is_some() && dialog.error.is_some()
    })
}

pub(super) fn history_ready(s: &State) -> bool {
    s.task_cleanup
        .as_ref()
        .is_some_and(|dialog| matches!(dialog.phase, Phase::History(None)) && dialog.plan.is_some())
}
