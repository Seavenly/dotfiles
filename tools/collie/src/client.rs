#[cfg(all(target_os = "android", feature = "android-client"))]
mod android_connection;
mod archive_resume_ui;
mod archive_retention_ui;
mod rex_ui;
mod bundle;
mod command_ui;
mod connection_ui;
mod epic_ui;
mod journal;
#[cfg(collie_webview)]
mod local_html;
mod notifications;
mod pane_resize;
#[cfg(feature = "desktop")]
mod proof;
#[cfg(any(collie_webview, test))]
#[path = "local_html/keyboard.rs"]
mod report_keyboard;
mod reports;
mod review_ui;
mod servers;
mod system_back;
mod task_cleanup_ui;
mod terminal;
mod theme;
mod today_ui;
mod ui;
mod usage_ui;
mod wait_clock_ui;
mod wait_editor_ui;

use collie::{
    backend::Target,
    worker::{Command, Connection, ShellDirectory, ShellPlace, Snapshot, Worker},
};
use rune::{AppSpec, TextEdit, Tx, Waker};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::oneshot::{self, error::TryRecvError};

enum TerminalResize {
    Queued(Target, u16, u16),
    RetryAfter(Instant),
}

const SELECTION_PENDING_STATUS: &str = "Rex is busy. Switching terminals when ready…";
#[cfg(feature = "desktop")]
const APP_CHROME: rune::Chrome = rune::Chrome {
    full_size_content: true,
    traffic_lights: Some((14.0, 13.0)),
    drag_regions: true,
};

#[derive(Clone, Copy)]
struct SelectionVisit {
    epoch: u64,
    request: u64,
    retry_at: Option<Instant>,
}

pub struct State {
    profile: Option<String>,
    snapshot: Snapshot,
    // Display only. Input, selection and links must only see the live frame.
    offline_screen: Option<collie::terminal_screen::TerminalFrame>,
    worker: Option<Worker>,
    revision: u64,
    selection_request: u64,
    terminal_interaction_revision: u64,
    selecting: Option<SelectionVisit>,
    focused_input: Option<(u64, u64)>,
    hq_worker: Option<hq::Worker>,
    bundle: Option<bundle::Bundle>,
    servers: servers::Manager,
    bundle_tunnel: Option<bundle::Tunnel>,
    ssh_error: Option<String>,
    connection_details: connection_ui::View,
    attention: hq::Attention,
    archive: Arc<hq::archive::Archive>,
    archive_loaded: Option<String>,
    archive_error: Option<String>,
    journal: journal::Journal,
    command: command_ui::CommandView,
    review: review_ui::ReviewState,
    today: today_ui::Today,
    epic: epic_ui::EpicView,
    hq_error: Option<String>,
    last_hq_read: Option<u64>,
    pending_terminal: Option<PendingTerminal>,
    pending_resume: Option<archive_resume_ui::PendingResume>,
    pending_shell: Option<PendingShell>,
    launch: LaunchDraft,
    link_draft: Option<command_ui::pulls::link_editor::Draft>,
    notice: String,
    confirm_close: Option<CloseConfirmation>,
    pending_closes: Vec<PendingClose>,
    native_terminal_open: Option<PendingNativeOpen>,
    task_cleanup: Option<task_cleanup_ui::Dialog>,
    rex_cache: Option<rex_ui::Cache>,
    rex_details: Option<rex_ui::Dialog>,
    kept_previews: Vec<rex_ui::Preview>,
    archive_retention: Option<archive_retention_ui::Dialog>,
    usage: Option<usage_ui::Dialog>,
    archive_undo: Option<notifications::ArchiveUndo>,
    close_focus: Option<CloseFocus>,
    wait_target: Option<Target>,
    wait_return_focus: Option<String>,
    wait_edit_id: Option<String>,
    wait_calendar: wait_editor_ui::Calendar,
    wait_branch: wait_editor_ui::BranchLookup,
    wait_agent: Option<String>,
    wait_note: TextEdit,
    /// The link the wait is on, such as a Slack thread.
    wait_link: TextEdit,
    wait_time: wait_editor_ui::TimerDraft,
    wait_clock: wait_clock_ui::View,
    wait_pr: TextEdit,
    wait_mode: WaitMode,
    wait_condition: hq::PrCondition,
    wait_pending: Option<PendingWait>,
    wait_error: Option<String>,
    show_notifications: bool,
    show_dismissed: bool,
    notification_needs_you: bool,
    blocked_alert_channel: Option<&'static str>,
    notification_search: Option<rune::TextEdit>,
    notification_return_focus: Option<String>,
    notification_activation: Option<(String, Instant)>,
    relative_age_minute: Option<u64>,
    heading_focus: Option<journal::Panel>,
    attention_loaded: bool,
    toast_ids: Vec<String>,
    #[cfg(collie_webview)]
    desktop_alerts: notifications::system::View,
    terminal_resize: Option<TerminalResize>,
    terminal_size: (u16, u16),
    terminal_content_bounds: Option<(f32, f32)>,
    grids: terminal::Grids,
    window_focused: Option<bool>,
    logo: ui::brand::Logo,
    cursor_blink: terminal::cursor::Blink,
    scroll_points: f32,
    touch_scroll: terminal::touch_scroll::TouchScroll,
    wheel_visit: terminal::WheelVisit,
    follow_terminal_cursor: bool,
    terminal_copy: Option<terminal::CopyRequest>,
    terminal_touch_selection: Option<terminal::selection::TouchSelection>,
    popup_menu: Option<rune::PopupMenuRequest>,
    terminal_drag: Option<terminal::DragVisit>,
    terminal_font_pinch: Option<terminal::font_zoom::Pinch>,
    link_hover: terminal::link_hover::LinkHover,
    terminal_search: terminal::search::Bar,
    terminal_ime: terminal::ime::Composition,
    clipboard_image: terminal::clipboard_image::Paste,
    file_upload: terminal::file_upload::Upload,
    compact_drawer: Option<ui::Drawer>,
    drawer_drag: Option<(ui::Drawer, f32)>,
    compact_drafts: HashMap<Target, TextEdit>,
    compact_review_drafts: HashMap<Target, TextEdit>,
    retry_send: Option<terminal::composer::retry::Retry>,
    compact_submissions: Vec<terminal::composer::Submission>,
    compact_terminal_keys: ui::TerminalKeys,
    sheet_key_edit: ui::sheet_keys::Editing,
    foreground_fit: Option<(u64, u64)>,
    expanded_terminal_draft: Option<(bool, Target)>,
    draft_sheet_width: f32,
    draft_drag: f32,
    compact_layout: bool,
    compact_review_pane: review_ui::CompactPane,
    compact_today_terminal: bool,
    compact_epic_pane: epic_ui::CompactPane,
    demo: bool,
    #[cfg(all(target_os = "android", feature = "android-client"))]
    android: android_connection::ConnectionView,
    #[cfg(collie_webview)]
    html: local_html::View,
}

struct PendingShell {
    reply: oneshot::Receiver<Result<Target, String>>,
    focus_origin: command_ui::navigation::FocusOrigin,
    from_launch: bool,
}

struct CloseConfirmation {
    target: Target,
    owner: Option<(String, bool)>,
    return_focus: Option<String>,
    assess: bool,
}

impl CloseConfirmation {
    fn same_owner(&self, agent: Option<&hq::Agent>) -> bool {
        self.owner
            .as_ref()
            .map(|(id, viewer)| (id.as_str(), *viewer))
            == agent.map(|agent| (agent.id.as_str(), agent.background_viewer))
    }
}

struct PendingClose {
    target: Target,
    reply: oneshot::Receiver<Result<(), String>>,
    epoch: u64,
    undo: Option<notifications::ArchiveUndo>,
    focus: Option<CloseFocus>,
    native_undo: bool,
}

struct PendingNativeOpen {
    response: oneshot::Receiver<Result<Target, String>>,
    epoch: u64,
    selection: u64,
    follow: bool,
}

struct CloseFocus {
    target: Target,
    epoch: u64,
    selection: u64,
    today: bool,
}

struct PendingTerminal {
    target: Target,
    started: std::time::Instant,
    review: Option<hq::ReviewLaunch>,
    reused: bool,
    focus_origin: Option<command_ui::navigation::FocusOrigin>,
}

impl PendingTerminal {
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
}

struct LaunchDraft {
    server: String,
    open: bool,
    discard_focus: Option<String>,
    pending: bool,
    focus_origin: Option<command_ui::navigation::FocusOrigin>,
    submit_focus: Option<(String, bool)>,
    provider: hq::Provider,
    shell: bool,
    title: TextEdit,
    cwd: TextEdit,
    prompt: TextEdit,
    from_triage: bool,
    session: Option<String>,
    new_session: bool,
    split: Option<LaunchSplit>,
    repo: Option<(String, String)>,
    review: Option<String>,
    review_depth: hq::ReviewDepth,
    reuse_review: bool,
    error: Option<String>,
}

struct LaunchSplit {
    anchor: Target,
    epoch: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitMode {
    Timer,
    Pull,
    Manual,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitWrite {
    Save,
    Clear,
}

struct PendingWait {
    write: WaitWrite,
    origin: Option<(String, bool)>,
}

impl PendingWait {
    fn new(write: WaitWrite, tx: &Tx) -> Self {
        Self {
            write,
            origin: tx.focused().map(|key| (key.to_owned(), tx.focus_visible())),
        }
    }

    fn restore_focus(self, can_retry: bool, tx: &mut Tx) {
        let origin = self
            .origin
            .filter(|(key, _)| can_retry || !matches!(key.as_str(), "wait-save" | "wait-clear"));
        let (key, ring) = origin.unwrap_or_else(|| ("wait-note".into(), false));
        tx.scroll_into_view_in("wait-fields", &key);
        tx.focus_when_shown(key, ring);
    }
}

impl Default for LaunchDraft {
    fn default() -> Self {
        Self {
            server: String::new(),
            open: false,
            discard_focus: None,
            pending: false,
            focus_origin: None,
            submit_focus: None,
            provider: hq::Provider::Claude,
            shell: false,
            title: TextEdit::new(""),
            cwd: TextEdit::new(""),
            prompt: TextEdit::new(""),
            from_triage: false,
            session: None,
            new_session: false,
            split: None,
            repo: None,
            review: None,
            review_depth: hq::ReviewDepth::default(),
            reuse_review: false,
            error: None,
        }
    }
}

impl LaunchDraft {
    fn show_error(&mut self, error: impl Into<String>, tx: &mut Tx) {
        self.error = Some(error.into());
        command_ui::launch::reveal_error(tx);
    }

    fn reject_agent_launch(&mut self, error: impl Into<String>, can_retry: bool, tx: &mut Tx) {
        self.pending = false;
        let origin = self
            .submit_focus
            .take()
            .filter(|(key, _)| can_retry || key != "launch-start");
        let (key, ring) = origin.unwrap_or_else(|| ("launch-name".into(), false));
        tx.focus_when_shown(key, ring);
        self.show_error(error, tx);
    }

    fn workspace_label(&self, cwd: &str) -> Option<String> {
        if self.split.is_some() {
            return None;
        }
        self.repo
            .as_ref()
            .filter(|(path, _)| path == cwd)
            .map(|(_, label)| label.chars().take(128).collect())
    }

    fn new_workspace_path(&self) -> Option<&str> {
        if self.split.is_some() {
            return None;
        }
        self.repo.as_ref().and_then(|(path, _)| {
            ((self.new_session || self.session.is_none()) && path == self.cwd.text.trim())
                .then_some(path.as_str())
        })
    }
}

impl State {
    // The next Rex frame carries the new grid. Only a changed connection
    // notice needs an immediate redraw from the layout handler.
    fn fit_terminal(&mut self, tx: &mut Tx) -> bool {
        // Review sizes the terminal while it shows it; Command fits it again when it returns.
        if self.review_shows_selected_terminal() {
            return false;
        }
        let Some(target) = self.snapshot.selected.as_ref().filter(|_| {
            self.snapshot.interactive && !command_ui::split::dragging_pane_layout(self)
        }) else {
            return false;
        };
        let (cols, rows) = self.terminal_size;
        if self
            .terminal_resize
            .as_ref()
            .is_some_and(|status| match status {
                TerminalResize::Queued(last, width, height) => {
                    last == target && (*width, *height) == (cols, rows)
                }
                TerminalResize::RetryAfter(at) => Instant::now() < *at,
            })
        {
            return false;
        }
        let target = target.clone();
        let notice = self.notice.clone();
        self.terminal_resize = if self.send(Command::Resize(target.clone(), cols, rows)) {
            Some(TerminalResize::Queued(target, cols, rows))
        } else {
            self.schedule_rex_retry(tx).map(TerminalResize::RetryAfter)
        };
        self.notice != notice
    }

    fn command_terminal_hidden(&self) -> bool {
        #[cfg(collie_webview)]
        if self.html.open() {
            return true;
        }
        self.epic.open || self.review.open
            || (self.today.open && self.compact_layout && !self.compact_today_terminal)
    }

    fn fit_on_focus(&mut self, tx: &mut Tx) -> bool {
        if self.command_terminal_hidden() {
            // Returning to the same terminal is a new visit, even at the same size.
            self.foreground_fit = None;
            return false;
        }
        if self.window_focused != Some(true)
            || self.terminal_content_bounds.is_none()
            || !terminal::can_input(self)
            || !command_ui::showing_shell_workspace(self)
            || self.snapshot.interactive
            || self.snapshot.frame.as_ref().is_none_or(|frame| {
                Some(&frame.target) != self.snapshot.selected.as_ref()
                    || (frame.columns, frame.height()) == self.terminal_size
            })
        {
            return false;
        }
        let visit = (self.snapshot.connection_epoch, self.snapshot.selection_ack);
        if self.foreground_fit == Some(visit) {
            return false;
        }
        let Some(target) = self.snapshot.selected.clone() else {
            return false;
        };
        let (cols, rows) = self.terminal_size;
        // A restored Android preview can be unowned after the Activity
        // changes screens. Obtain a normal lease before following layout
        // changes. Never take an intervening owner's lease on this path.
        let resize = if self.snapshot.terminal_owned_elsewhere {
            if !terminal::shared_grid_needs_fit(self) {
                return false;
            }
            Command::TakeTerminalSize {
                target: target.clone(),
                cols,
                rows,
                selection: visit.1,
            }
        } else {
            Command::RequestTerminalSize(target.clone(), cols, rows, visit.0)
        };
        if self.send(resize) {
            self.foreground_fit = Some(visit);
            self.terminal_resize = Some(TerminalResize::Queued(target, cols, rows));
        } else {
            self.schedule_rex_retry(tx);
        }
        true
    }

    fn schedule_rex_retry(&self, tx: &mut Tx) -> Option<Instant> {
        if !self.worker.as_ref().is_some_and(Worker::accepting_commands) {
            return None;
        }
        let delay = Duration::from_millis(40);
        let retry_at = Instant::now() + delay;
        tx.wake_after(delay);
        Some(retry_at)
    }
    fn record_terminal_interaction(&mut self) {
        self.terminal_interaction_revision = self.terminal_interaction_revision.wrapping_add(1);
    }

    fn send(&mut self, command: Command) -> bool {
        if self.demo {
            self.notice = "Demo mode - launch with an SSH host to use your Rex server.".into();
            return false;
        }
        let terminal_input = matches!(
            &command,
            Command::Input(..)
                | Command::ReviewAgentInput(..)
                | Command::PrepareReviewQuestion { .. }
                | Command::ReviewTuicrInput(..)
        );
        match self
            .worker
            .as_ref()
            .map(|w| {
                // A navigation action can restore the previous server and select a
                // terminal in the same event. Only Select carries its own destination.
                if matches!(&command, Command::Select(..)) {
                    w.send(command)
                } else {
                    w.send_for(self.snapshot.connection_epoch, command)
                }
            })
        {
            Some(Ok(())) => {
                if terminal_input {
                    self.record_terminal_interaction();
                }
                self.notice.clear();
                return true;
            }
            Some(Err(e)) => self.notice = e.to_string(),
            None => {
                self.notice =
                    "No connection configured. Launch with scripts/run-mac.sh <ssh-host>.".into()
            }
        }
        false
    }

    fn select(&mut self, target: Target, tx: &mut Tx) {
        let request = self.selection_request.wrapping_add(1);
        let epoch = self.snapshot.connection_epoch;
        // Finish a held pointer gesture in its original lane before queuing the switch.
        self.terminal_drag = None;
        let retry_at = if self.send(Command::Select(target.clone(), request)) {
            None
        } else if matches!(self.snapshot.connection, Connection::Online(_))
            && let Some(at) = self.schedule_rex_retry(tx)
        {
            self.notice = SELECTION_PENDING_STATUS.into();
            Some(at)
        } else {
            return;
        };
        self.selection_request = request;
        self.selecting = Some(SelectionVisit {
            epoch,
            request,
            retry_at,
        });
        self.focused_input = None;
        self.confirm_close = None;
        self.link_draft = None;
        command_ui::terminal_tools::reset(self);
        self.dismiss_wait(false);
        self.terminal_resize = None;
        self.scroll_points = 0.0;
        self.touch_scroll.reset();
        self.follow_terminal_cursor = true;
        self.terminal_copy = None;
        self.terminal_touch_selection = None;
        terminal::search::reset(self);
        command_ui::split::reset_zoom(self);
        // Clear the old frame and disable input immediately, before the worker catches up.
        self.command
            .last_tab
            .insert(target.session.clone(), target.block.clone());
        if self.snapshot.selected.as_ref() != Some(&target) {
            self.offline_screen = None;
        }
        self.snapshot.selected = Some(target);
        self.snapshot.interactive = false;
        self.snapshot.terminal_owned_elsewhere = false;
        self.snapshot.frame = None;
        self.snapshot.terminal_error = None;
    }

    fn retry_terminal_selection(&mut self, tx: &mut Tx) -> bool {
        let Some(mut visit) = self.selecting.filter(|visit| {
            visit.epoch == self.snapshot.connection_epoch
                && visit.retry_at.is_some_and(|at| Instant::now() >= at)
        }) else {
            return false;
        };
        let Some(target) = self.snapshot.selected.clone() else {
            return false;
        };
        let notice = self.notice.clone();
        if self.send(Command::Select(target, visit.request)) {
            visit.retry_at = None;
            self.selecting = Some(visit);
        } else if let Some(at) = self.schedule_rex_retry(tx) {
            visit.retry_at = Some(at);
            self.selecting = Some(visit);
            self.notice.clone_from(&notice);
        } else {
            self.selecting = None;
            self.focused_input = None;
        }
        self.notice != notice
    }

    fn preserve_pending_selection(&mut self, next: &mut Snapshot) {
        let Some(visit) = self.selecting else {
            return;
        };
        if next.connection_epoch != visit.epoch
            || next.selection_ack == visit.request
            || !matches!(next.connection, Connection::Online(_))
        {
            self.selecting = None;
            if self.notice == SELECTION_PENDING_STATUS {
                self.notice.clear();
            }
        } else {
            // Catalog and review changes can arrive before the selection reaches
            // Rex. Keep the old terminal out of the input path until the ack.
            next.selected.clone_from(&self.snapshot.selected);
            next.interactive = false;
            next.terminal_owned_elsewhere = false;
            next.frame = None;
            next.terminal_error = None;
        }
    }

    fn working_directory(&self, target: &Target) -> Option<&str> {
        let absolute = |path: &&str| std::path::Path::new(path).is_absolute();
        ui::terminal_for(self, target)
            .map(|block| block.cwd.as_str())
            .filter(absolute)
            .or_else(|| {
                self.attention
                    .agents
                    .iter()
                    .find(|agent| &agent.target == target && agent.archived_at.is_none())
                    .map(|agent| agent.cwd.as_str())
                    .filter(absolute)
            })
            .or_else(|| self.command.workspace_path(&target.session))
    }

    fn new_terminal(&mut self, session: &str) {
        let cwd = self
            .snapshot
            .selected
            .as_ref()
            .filter(|target| target.session == session)
            .and_then(|target| self.working_directory(target))
            .or_else(|| self.command.workspace_path(session))
            .map(str::to_owned);
        self.create_shell(ShellPlace::Session(session.to_owned()), cwd);
    }

    fn new_space(&mut self) {
        self.create_shell(ShellPlace::NewSpace(None), None);
    }

    fn active_terminal_agent(&self, target: &Target) -> Option<&hq::Agent> {
        self.attention
            .agents
            .iter()
            .find(|agent| &agent.target == target && agent.archived_at.is_none())
    }

    fn close_confirmation_is_current(&self, target: &Target) -> bool {
        self.confirm_close.as_ref().is_some_and(|confirm| {
            &confirm.target == target && confirm.same_owner(self.active_terminal_agent(target))
        })
    }

    fn ask_terminal_close(&mut self, target: Target, tx: &mut Tx) {
        if self
            .pending_closes
            .iter()
            .any(|close| close.target == target)
        {
            command_ui::navigation::set_feedback(
                self,
                "This terminal is already closing.".into(),
                tx,
            );
            return;
        }
        let owner = self
            .active_terminal_agent(&target)
            .map(|agent| (agent.id.clone(), agent.background_viewer));
        self.confirm_close = Some(CloseConfirmation {
            target,
            owner,
            return_focus: tx.focused().map(|key| {
                if key == command_ui::terminal_tools::CLOSE_ACTION {
                    command_ui::terminal_tools::TRIGGER.to_owned()
                } else {
                    key.to_owned()
                }
            }),
            assess: false,
        });
        tx.focus_when_shown("cancel-close", tx.by_keys());
    }

    fn cancel_terminal_close(&mut self, tx: &mut Tx) {
        if let Some(confirm) = self.confirm_close.take() {
            tx.focus_when_shown(
                confirm.return_focus.as_deref().unwrap_or("terminal"),
                tx.by_keys(),
            );
        }
    }

    fn confirm_terminal_close(&mut self, target: &Target) {
        if !self.close_confirmation_is_current(target) {
            return;
        }
        self.confirm_close = None;
        let epoch = self.snapshot.connection_epoch;
        let owner = self.active_terminal_agent(target);
        let undo = owner
            .filter(|_| self.hq_worker.is_some())
            .map(|agent| notifications::ArchiveUndo::new(agent, epoch));
        let focus = (self.snapshot.selected.as_ref() == Some(target)).then(|| CloseFocus {
            target: target.clone(),
            epoch,
            selection: self.selection_request,
            today: self.today.open,
        });
        if self.hq_worker.as_ref().map_or(self.attention.exact_terminal_close,
            |h| h.exact_terminal_close_for(server_id::server_of(&target.session))) {
            if let Some(worker) = &self.hq_worker {
                let native_undo = owner.is_none() && self.native_close_for(target);
                match worker.close_terminal(target, owner, native_undo) {
                    Ok(reply) => {
                        self.notice.clear();
                        self.pending_closes.push(PendingClose {
                            target: target.clone(),
                            reply,
                            epoch,
                            undo,
                            focus,
                            native_undo,
                        });
                    }
                    Err(error) => self.notice = error.to_string(),
                }
                return;
            }
            if owner.is_some() {
                self.notice = "Wait for HQ to reconnect before closing this conversation.".into();
                return;
            }
        }
        let action = if owner.is_none() && self.native_close_for(target) {
            Command::CloseWithUndo(target.clone())
        } else {
            Command::Close(target.clone())
        };
        if self.send(action) {
            self.finish_terminal_close(undo, focus);
        }
    }

    fn native_close_for(&self, target: &Target) -> bool {
        let id = server_id::server_of(&target.session);
        let capable = if servers::multiple(self) {
            self.worker.as_ref().is_some_and(|w| w.server_statuses().iter().any(|m|
                m.id == id && m.native_window_ops && matches!(m.connection, Connection::Online(_))))
        } else {
            self.snapshot.native_window_ops
        };
        let expected = if servers::multiple(self) {
            servers::list(self).iter().any(|m| m.id == id && m.hq)
        } else {
            self.hq_expected()
        };
        capable && (!expected || self.hq_worker.as_ref().is_some_and(|h|
            h.exact_terminal_close_for(id) && h.terminal_close_preflight_for(id)))
    }

    fn finish_terminal_close(
        &mut self,
        undo: Option<notifications::ArchiveUndo>,
        focus: Option<CloseFocus>,
    ) {
        if undo.is_some() {
            self.archive_undo = undo;
        }
        if focus.is_some() {
            self.close_focus = focus;
        }
    }

    fn poll_terminal_closes(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let mut pending = std::mem::take(&mut self.pending_closes);
        pending.retain_mut(|close| {
            if close.epoch != self.snapshot.connection_epoch {
                return false;
            }
            let error = match close.reply.try_recv() {
                Ok(Ok(())) => {
                    if close.native_undo {
                        if self.active_terminal_agent(&close.target).is_some() {
                            command_ui::navigation::set_feedback(
                                self,
                                "The terminal is now an agent task. Reopen its close confirmation."
                                    .into(),
                                tx,
                            );
                            changed = true;
                            return false;
                        }
                        if !self.send(Command::CloseWithUndo(close.target.clone())) {
                            changed = true;
                            return false;
                        }
                    }
                    self.finish_terminal_close(close.undo.take(), close.focus.take());
                    self.restore_focus_after_close(tx);
                    None
                }
                Ok(Err(error)) => Some(error),
                Err(TryRecvError::Closed) => {
                    Some("HQ stopped responding to the terminal close.".into())
                }
                Err(TryRecvError::Empty) => return true,
            };
            if let Some(error) = error {
                command_ui::navigation::set_feedback(self, error, tx);
            }
            changed = true;
            false
        });
        self.pending_closes = pending;
        changed
    }

    fn request_native_open(
        &mut self,
        follow: bool,
        action: impl FnOnce(oneshot::Sender<Result<Target, String>>) -> Command,
    ) {
        if self.native_terminal_open.is_some() {
            return;
        }
        let (reply, response) = oneshot::channel();
        let command = action(reply);
        if !self.snapshot.native_window_ops && !matches!(command, Command::TransferWindow { .. }) {
            return;
        }
        if self.send(command) {
            self.native_terminal_open = Some(PendingNativeOpen {
                response,
                epoch: self.snapshot.connection_epoch,
                selection: self.selection_request,
                follow,
            });
        }
    }

    fn poll_native_open(&mut self, tx: &mut Tx) -> bool {
        let Some(pending) = &mut self.native_terminal_open else {
            return false;
        };
        let result = match pending.response.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => {
                Err("The Rex connection changed during the terminal action.".into())
            }
        };
        let pending = self
            .native_terminal_open
            .take()
            .expect("Native terminal action completed");
        if pending.epoch != self.snapshot.connection_epoch {
            return true;
        }
        match result {
            Ok(target)
                if pending.follow
                    && pending.selection == self.selection_request
                    && command_ui::showing_shell_workspace(self) =>
            {
                self.open_terminal(&target, tx)
            }
            Ok(_) => (),
            Err(error) => command_ui::navigation::set_feedback(self, error, tx),
        }
        true
    }

    fn restore_focus_after_close(&mut self, tx: &mut Tx) {
        let Some(close) = &self.close_focus else {
            return;
        };
        if self.snapshot.connection_epoch != close.epoch
            || self.selection_request != close.selection
            || self.today.open != close.today
            || !command_ui::showing_shell_workspace(self)
            || !terminal::can_input(self)
        {
            self.close_focus = None;
        } else if let Some(frame) = &self.snapshot.frame
            && frame.target != close.target
            && self.snapshot.selected.as_ref() == Some(&frame.target)
        {
            let target = frame.target.clone();
            self.close_focus = None;
            self.request_terminal_size(&target);
            tx.focus_when_shown("terminal", false);
            terminal::cursor::restart(self, tx);
        } else if self.snapshot.selected.is_none()
            && !self
                .snapshot
                .sessions
                .iter()
                .any(|session| session.blocks.iter().any(|block| block.terminal()))
        {
            self.close_focus = None;
            command_ui::sidebar::focus_empty_workspace(self, tx);
        }
    }

    fn create_shell(&mut self, place: ShellPlace, cwd: Option<String>) {
        self.request_shell(place, ShellDirectory::Inherit(cwd), false);
    }

    fn exact_shell_directory(&self, cwd: Option<String>) -> ShellDirectory {
        ShellDirectory::Exact {
            cwd,
            check: self.hq_worker.as_ref().and_then(|hq| hq.folder_check_for(&servers::active(self))),
        }
    }

    fn request_shell(
        &mut self,
        place: ShellPlace,
        directory: ShellDirectory,
        from_launch: bool,
    ) -> bool {
        if self.pending_shell.is_some() {
            return false;
        }
        let (reply, response) = oneshot::channel();
        let epoch = self.snapshot.connection_epoch;
        if self.send(Command::CreateShell {
            place,
            directory,
            epoch,
            reply,
        }) {
            self.pending_shell = Some(PendingShell {
                reply: response,
                focus_origin: command_ui::navigation::FocusOrigin::capture(self),
                from_launch,
            });
            return true;
        }
        false
    }

    fn poll_shell(&mut self, tx: &mut Tx) -> bool {
        let Some(pending) = &mut self.pending_shell else {
            return false;
        };
        let result = match pending.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Closed) => {
                Err("The Rex connection closed while opening the shell.".into())
            }
        };
        let pending = self.pending_shell.take().expect("Shell request completed");
        if pending.from_launch {
            self.launch.pending = false;
            match &result {
                Ok(target) => {
                    self.finish_launch_visit(true);
                    let launch = std::mem::take(&mut self.launch);
                    if let Some(path) = launch.new_workspace_path() {
                        command_ui::CommandView::remember_workspace(
                            self,
                            path.to_owned(),
                            &target.session,
                        );
                    }
                }
                Err(error) => {
                    self.launch.show_error(error.clone(), tx);
                    tx.focus_when_shown("launch-cwd", false);
                    return true;
                }
            }
        }
        match result {
            Ok(target)
                if pending.focus_origin.is_current(self)
                    && command_ui::showing_shell_workspace(self) =>
            {
                self.open_terminal(&target, tx)
            }
            Ok(_) => {}
            Err(error) => self.notice = error,
        }
        true
    }

    fn request_terminal_size(&mut self, target: &Target) {
        if matches!(self.snapshot.connection, Connection::Online(_))
            && self.snapshot.selected.as_ref() == Some(target)
            && !self.snapshot.interactive
            && !self.snapshot.terminal_owned_elsewhere
        {
            let (cols, rows) = self.terminal_size;
            self.send(Command::RequestTerminalSize(
                target.clone(),
                cols,
                rows,
                self.snapshot.connection_epoch,
            ));
        }
    }

    /// Shows `target`'s terminal, or the report it was left on when this switches to it.
    /// Whether `target` is selected, and whether its report shows.
    fn show_terminal_content(&mut self, target: &Target, tx: &mut Tx) -> (bool, bool) {
        #[cfg(collie_webview)]
        let leaving = self
            .snapshot
            .selected
            .clone()
            .filter(|selected| selected != target);
        #[cfg(collie_webview)]
        if let Some(leaving) = &leaving {
            local_html::leave_terminal(self, leaving);
        }
        self.hide_report();
        if self.snapshot.selected.as_ref() != Some(target) {
            self.select(target.clone(), tx);
        }
        let selected = self.snapshot.selected.as_ref() == Some(target);
        #[cfg(collie_webview)]
        let report =
            selected && leaving.is_some() && local_html::reopen_left_report(self, target, tx);
        #[cfg(not(collie_webview))]
        let report = false;
        (selected, report)
    }

    fn preview_terminal(&mut self, target: &Target, tx: &mut Tx) -> bool {
        if !self.show_terminal_content(target, tx).0 {
            return false;
        }
        tx.scroll_into_view(command_ui::tabs::key_for(self, target));
        true
    }

    fn open_terminal(&mut self, target: &Target, tx: &mut Tx) {
        self.expanded_terminal_draft = None;
        self.draft_drag = 0.0;
        ui::Drawer::dismiss(self);
        if command_ui::split::layers::restore_terminal(self, target, tx) {
            return;
        }
        let (selected, report) = self.show_terminal_content(target, tx);
        if !selected {
            return;
        }
        if report {
            self.ack_agent_activity(target);
            tx.scroll_into_view(command_ui::tabs::key_for(self, target));
            return;
        }
        if self.snapshot.frame.is_some() {
            self.request_terminal_size(target);
        } else {
            terminal::prepare_input(self);
        }
        self.ack_agent_activity(target);
        tx.focus("terminal", false);
        terminal::cursor::restart(self, tx);
        tx.scroll_into_view(command_ui::tabs::key_for(self, target));
    }

    fn ack_agent_activity(&self, target: &Target) {
        if self.snapshot.selected.as_ref() == Some(target)
            && let Some(agent) = self.attention.agents.iter().find(|agent| {
                &agent.target == target
                    && agent.archived_at.is_none()
                    && agent.phase == hq::AgentPhase::Done
            })
            && let Some(worker) = &self.hq_worker
        {
            let _ = worker.agent_seen(&agent.id, agent.phase_revision);
        }
    }

    fn show_command(&mut self, tx: &mut Tx) {
        self.expanded_terminal_draft = None;
        self.draft_drag = 0.0;
        self.take_active_menu_trigger();
        self.epic.open = false;
        if self.review.open {
            self.hide_review(tx);
        }
        if self.today.open {
            self.hide_today();
        }
        self.set_notification_center_open(false);
    }

    fn show_task(&mut self, target: &Target, tx: &mut Tx) {
        self.show_command(tx);
        self.open_terminal(target, tx);
    }

    fn reveal_terminal(&mut self, target: &Target, tx: &mut Tx) {
        if self.epic.open || self.review.open {
            self.show_task(target, tx);
        } else {
            self.open_terminal(target, tx);
        }
    }

    fn hide_report(&mut self) {
        #[cfg(collie_webview)]
        self.html.hide();
    }

    fn begin_launch(&mut self, tx: &mut Tx) {
        let current = self.snapshot.selected.clone();
        self.begin_launch_from(current.as_ref(), tx);
    }

    fn begin_launch_from(&mut self, target: Option<&Target>, tx: &mut Tx) {
        self.open_launch(target, false, tx);
    }

    fn begin_shell_launch(&mut self, tx: &mut Tx) {
        let current = self.snapshot.selected.clone();
        self.open_launch(current.as_ref(), true, tx);
    }

    fn begin_split_launch(&mut self, tx: &mut Tx) {
        if self.launch.open || !terminal::can_input(self) {
            return;
        }
        let Some(anchor) = self.snapshot.selected.clone().filter(|target| {
            ui::terminal_for(self, target).is_some_and(|block| block.window_id.is_some())
        }) else {
            return;
        };
        self.open_launch(Some(&anchor), false, tx);
        self.launch.split = Some(LaunchSplit {
            anchor,
            epoch: self.snapshot.connection_epoch,
        });
    }

    fn open_launch(&mut self, target: Option<&Target>, shell: bool, tx: &mut Tx) {
        if self.launch.open {
            return;
        }
        self.hide_report();
        self.dismiss_wait(false);
        self.confirm_close = None;
        journal::open_overlay(self, journal::Overlay::launch(shell), tx.focused());
        let cwd = target
            .and_then(|target| self.working_directory(target))
            .unwrap_or("");
        self.launch = LaunchDraft {
            server: target.map(|t| server_id::server_of(&t.session).to_owned())
                .unwrap_or_else(|| servers::active(self)),
            open: true,
            provider: self.command.launch_provider(),
            shell,
            session: target.map(|target| target.session.clone()),
            cwd: TextEdit::new(cwd),
            ..LaunchDraft::default()
        };
        self.focus_launch_input(tx);
    }

    fn focus_launch_input(&self, tx: &mut Tx) {
        tx.focus(
            if self.launch.shell {
                "launch-cwd"
            } else {
                "launch-name"
            },
            false,
        );
    }

    fn submit_launch(&mut self, tx: &mut Tx) {
        if self.launch.pending {
            return;
        }
        let split_anchor = if let Some(split) = &self.launch.split {
            if split.epoch != self.snapshot.connection_epoch
                || self.snapshot.selected.as_ref() != Some(&split.anchor)
                || ui::terminal_for(self, &split.anchor).is_none()
                || !terminal::can_input(self)
            {
                self.launch.show_error(
                    "The original pane changed. Open the launcher again from the pane you want to split.",
                    tx,
                );
                return;
            }
            Some(split.anchor.clone())
        } else {
            None
        };
        if self.launch.shell {
            self.submit_shell_launch(split_anchor, tx);
            return;
        }
        let Some(worker) = &self.hq_worker else {
            return;
        };
        let title = self.launch.title.text.trim();
        if title.chars().count() > 128 {
            self.launch
                .show_error("Use a task name of up to 128 characters.", tx);
            return;
        }
        let session = if self.launch.new_session || split_anchor.is_some() {
            None
        } else {
            self.launch.session.clone()
        };
        if self.launch.prompt.text.len() > 8192 || self.launch.prompt.text.contains('\0') {
            self.launch
                .show_error("The first message must be at most 8 KiB.", tx);
            return;
        }
        let cwd = self.launch.cwd.text.trim().to_owned();
        let workspace_label = self.launch.workspace_label(&cwd).or_else(|| {
            (self.launch.from_triage
                && self
                    .today
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.notes_cwd.as_deref())
                    == Some(cwd.as_str()))
            .then(|| "Notes".into())
        });
        match worker.launch_on(&self.launch.server, hq::Launch {
            provider: self.launch.provider,
            session,
            split_anchor,
            title: title.to_owned(),
            cwd,
            review: self.launch.review.clone(),
            review_depth: self
                .launch
                .review
                .as_ref()
                .map(|_| self.launch.review_depth),
            reuse_review: self.launch.reuse_review,
            workspace_label,
            prompt: self.launch.prompt.text.clone(),
        }) {
            Ok(()) => {
                self.retain_review_agent_during_launch();
                self.launch.pending = true;
                self.launch.focus_origin = Some(command_ui::navigation::FocusOrigin::capture(self));
                self.launch.submit_focus =
                    tx.focused().map(|key| (key.to_owned(), tx.focus_visible()));
                self.launch.error = None;
            }
            Err(error) => self.launch.show_error(error.to_string(), tx),
        }
    }

    fn submit_shell_launch(&mut self, split_anchor: Option<Target>, tx: &mut Tx) {
        if self.launch.server != servers::active(self) {
            self.launch.show_error("Select the destination server before opening a terminal.", tx);
            return;
        }
        let cwd = self.launch.cwd.text.trim();
        if !cwd.is_empty() && (!cwd.starts_with('/') || cwd.contains('\0')) {
            self.launch
                .show_error("Use an absolute folder path on the Rex host.", tx);
            return;
        }
        let place = match (split_anchor, &self.launch.session, self.launch.new_session) {
            (Some(anchor), _, _) => ShellPlace::Split {
                anchor,
                axis: collie::backend::Axis::Horizontal,
            },
            (None, Some(session), false) => ShellPlace::Session(session.clone()),
            _ => ShellPlace::NewSpace(self.launch.workspace_label(cwd)),
        };
        let directory = self.exact_shell_directory((!cwd.is_empty()).then(|| cwd.to_owned()));
        if !matches!(self.snapshot.connection, Connection::Online(_)) {
            self.launch
                .show_error("Connect to Rex before starting a terminal.", tx);
        } else if self.pending_shell.is_some() {
            self.launch.show_error(
                "Rex is already opening a terminal. Try again in a moment.",
                tx,
            );
        } else if self.request_shell(place, directory, true) {
            self.launch.pending = true;
            self.launch.error = None;
        } else {
            self.launch.show_error(std::mem::take(&mut self.notice), tx);
        }
    }

    fn finish_launch_visit(&mut self, completed: bool) {
        let role = journal::Overlay::launch(self.launch.shell);
        journal::close_overlay(self, role, completed);
    }

    fn cancel_launch(&mut self, tx: &mut Tx) {
        if self.launch.pending {
            return;
        }
        self.finish_launch_visit(false);
        let draft = std::mem::take(&mut self.launch);
        if draft.review.is_some() && !self.review.open {
            self.show_review(tx);
        } else if draft.from_triage && self.today.open {
            tx.focus("today-triage", false);
        }
    }

    fn edit_wait(&mut self, target: Target, tx: &mut Tx) {
        if self.wait_pending.is_some() {
            return;
        }
        let return_focus = self
            .take_active_menu_trigger()
            .or_else(|| tx.focused())
            .map(str::to_owned);
        self.open_terminal(&target, tx);
        if self.snapshot.selected.as_ref() != Some(&target) {
            return;
        }
        let wait = self
            .attention
            .waits
            .iter()
            .find(|wait| wait.target == target);
        self.wait_edit_id = wait.map(|wait| wait.id.clone());
        self.wait_note = TextEdit::new(wait.map_or("", |wait| &wait.note));
        self.wait_link = TextEdit::new(wait.and_then(|wait| wait.link.as_deref()).unwrap_or(""));
        self.wait_time = wait_editor_ui::TimerDraft::open(wait);
        self.wait_calendar = wait_editor_ui::Calendar::default();
        let agent = self
            .attention
            .agents
            .iter()
            .find(|agent| agent.target == target && agent.archived_at.is_none());
        self.wait_agent = agent.map(|agent| agent.id.clone());
        let linked = agent.and_then(|agent| {
            let mut keys = self
                .attention
                .review_links
                .iter()
                .filter(|link| link.agent == agent.id);
            let first = keys.next()?;
            keys.next().is_none().then_some(first.key.as_str())
        });
        let pr = wait.and_then(|wait| wait.pr.as_deref());
        self.wait_pr = TextEdit::new(pr.or(linked).unwrap_or(""));
        self.wait_mode = match wait {
            Some(wait) if wait.pr.is_some() => WaitMode::Pull,
            Some(wait) if wait.until == 0 => WaitMode::Manual,
            _ => WaitMode::Timer,
        };
        self.wait_condition = wait.and_then(|wait| wait.condition).unwrap_or_default();
        self.wait_error = None;
        journal::open_overlay(self, journal::Overlay::ParkTask, return_focus.as_deref());
        self.wait_return_focus = return_focus;
        self.wait_target = Some(target);
        tx.focus_when_shown("wait-note", false);
    }

    fn dismiss_wait(&mut self, completed: bool) -> bool {
        if self.wait_target.take().is_none() {
            return false;
        }
        self.wait_return_focus = None;
        self.wait_edit_id = None;
        self.wait_branch = wait_editor_ui::BranchLookup::default();
        journal::close_overlay(self, journal::Overlay::ParkTask, completed);
        true
    }

    fn return_from_wait(&mut self, id: &str, target: &Target, tx: &mut Tx) {
        if let Some(worker) = &self.hq_worker {
            match worker.clear_wait(id) {
                Ok(()) if ui::terminal_for(self, target).is_some() => {
                    self.open_terminal(target, tx)
                }
                Ok(()) => {}
                Err(error) => command_ui::navigation::set_feedback(self, error.to_string(), tx),
            }
        }
    }

    fn save_wait(&mut self, tx: &mut Tx) {
        if self.wait_pending.is_some() {
            return;
        }
        let Some(target) = self.wait_target.clone() else {
            return;
        };
        if ui::terminal_for(self, &target).is_none() {
            self.wait_error = Some("This terminal is unavailable.".into());
            return;
        }
        let note = self.wait_note.text.trim();
        if note.chars().count() > 8192 || (self.wait_mode != WaitMode::Pull && note.is_empty()) {
            self.wait_error = Some("Enter a note of up to 8,192 characters.".into());
            tx.focus("wait-note", false);
            return;
        }
        let until = match self.wait_mode {
            WaitMode::Pull => {
                let pr = self.wait_pr.text.trim();
                if pr.is_empty() {
                    self.wait_error = Some("Enter a pull request.".into());
                    tx.focus("wait-pr", false);
                    return;
                }
                hq::WaitUntil::Pull {
                    pr: pr.to_owned(),
                    condition: self.wait_condition,
                }
            }
            WaitMode::Timer if self.wait_time.keeps_deadline() => hq::WaitUntil::KeepTime,
            WaitMode::Timer => match wait_clock_ui::input(self.wait_time.text()) {
                Ok(when) => when,
                Err(error) => {
                    self.wait_error = Some(error.into());
                    tx.focus("wait-time", false);
                    return;
                }
            },
            WaitMode::Manual => hq::WaitUntil::Manual,
        };
        if let Some(worker) = &self.hq_worker {
            match worker.save_wait_from_editor(
                target,
                self.wait_agent.clone(),
                self.wait_edit_id.clone(),
                note.to_owned(),
                until,
                self.wait_link.text.trim().to_owned(),
            ) {
                Ok(()) => {
                    self.wait_pending = Some(PendingWait::new(WaitWrite::Save, tx));
                    self.wait_error = None;
                }
                Err(error) => self.wait_error = Some(error.to_string()),
            }
        }
    }

    fn clear_edited_wait(&mut self, tx: &mut Tx) {
        if self.wait_pending.is_some() {
            return;
        }
        let (Some(target), Some(id), Some(worker)) = (
            self.wait_target.as_ref(),
            self.wait_edit_id.as_deref(),
            self.hq_worker.as_ref(),
        ) else {
            return;
        };
        if !self
            .attention
            .waits
            .iter()
            .any(|wait| &wait.target == target && wait.id == id)
        {
            self.wait_error = Some("The wait changed. Reopen it to clear the current wait.".into());
            return;
        }
        match worker.clear_wait_from_editor(id) {
            Ok(()) => {
                self.wait_pending = Some(PendingWait::new(WaitWrite::Clear, tx));
                self.wait_error = None;
            }
            Err(error) => self.wait_error = Some(error.to_string()),
        }
    }

    fn dismiss_notification(&mut self, id: Option<&str>, tx: &mut Tx) -> bool {
        let Some(worker) = &self.hq_worker else {
            return false;
        };
        match worker.dismiss(id) {
            Ok(()) => true,
            Err(error) => {
                command_ui::navigation::set_feedback(self, error.to_string(), tx);
                false
            }
        }
    }

    fn tracked_agent(&self, id: &str) -> Option<&hq::Agent> {
        self.attention
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .or_else(|| self.archive.find_agent(id))
    }

    fn archive_loading(&self) -> bool {
        (self.attention.archive_version.is_some()
            && self.archive_loaded != self.attention.archive_version)
            || (servers::multiple(self) && self.hq_worker.as_ref().is_some_and(hq::Worker::archive_loading))
    }

    fn update_attention(&mut self, mut attention: hq::Attention, tx: &mut Tx) {
        if self.attention_loaded {
            notifications::sync_focus(self, &attention.notifications, tx);
            command_ui::inspector::sync_wait_focus(self, &attention.waits, tx);
            #[cfg(target_os = "macos")]
            for event in self
                .attention
                .notifications
                .iter()
                .filter(|event| notifications::system_alert(event))
            {
                if !attention
                    .notifications
                    .iter()
                    .any(|current| current.id == event.id && notifications::system_alert(current))
                {
                    notifications::system::remove(&event.id);
                }
            }
            self.toast_ids.retain(|id| {
                attention
                    .notifications
                    .iter()
                    .any(|event| event.id == *id && event.dismissed.is_none())
            });
            let fresh = attention.notifications.iter().rev().filter(|event| {
                event.dismissed.is_none()
                    && self
                        .attention
                        .notifications
                        .iter()
                        .all(|known| known.id != event.id || known.dismissed.is_some())
            });
            let fresh: Vec<_> = fresh
                .map(|event| {
                    #[cfg(target_os = "macos")]
                    notifications::system::post(self, event);
                    event.id.clone()
                })
                .collect();
            self.toast_ids.extend(fresh);
            if self.toast_ids.len() > 4 {
                self.toast_ids.drain(..self.toast_ids.len() - 4);
            }
        }
        if attention.archive_version.is_none() {
            let archive = attention.take_legacy_archive();
            if self.archive.agents != archive.agents || self.archive.waits != archive.waits {
                self.archive = Arc::new(archive);
            }
            self.archive_loaded = None;
            self.archive_error = None;
        } else if attention.archive_version != self.attention.archive_version {
            self.archive_error = None;
            let epoch = |version: &Option<String>| {
                version
                    .as_ref()
                    .and_then(|version| version.split_once(':'))
                    .map(|(epoch, _)| epoch.to_owned())
            };
            if epoch(&attention.archive_version) != epoch(&self.attention.archive_version) {
                self.archive = Arc::default();
                self.archive_loaded = None;
            }
        }
        // Attention can show a resumed conversation while the next archive page is in flight.
        if let Some(archive) = self.archive.without_live_agents(&attention.agents) {
            self.archive = Arc::new(archive);
        }
        self.attention_loaded = true;
        self.attention = attention;
        command_ui::inspector::refreshed(self);
        review_ui::sync_question_focus(self, tx);
    }

    fn hq_expected(&self) -> bool {
        self.hq_worker.is_some()
            || self.hq_error.is_some()
            || self.last_hq_read.is_some()
            || self
                .bundle_tunnel
                .as_ref()
                .is_some_and(|tunnel| tunnel.carries_hq())
    }

    fn last_attention_read(&self) -> Option<u64> {
        self.hq_worker
            .as_ref()
            .and_then(hq::Worker::last_read)
            .or(self.last_hq_read)
    }

    fn close_notifications(&mut self, tx: &mut Tx) {
        self.set_notification_center_open(false);
        self.sync_review_previews();
        let key = self.notification_return_focus.take();
        tx.focus_when_shown(key.as_deref().unwrap_or("show-notifications"), tx.by_keys());
    }

    fn set_notification_center_open(&mut self, open: bool) {
        self.show_notifications = open;
        self.notification_search = None;
        #[cfg(collie_webview)]
        local_html::sync_cover(self);
    }

    pub(crate) fn take_active_menu_trigger(&mut self) -> Option<&'static str> {
        use command_ui::navigation::Layout;
        let workspace = match Layout::shown(self) {
            Layout::Today => today_ui::take_menu_focus_trigger(self),
            Layout::Review => review_ui::take_menu_focus_trigger(self),
            Layout::Epic => epic_ui::take_menu_focus_trigger(self),
            Layout::Command => None,
        };
        let inspector = command_ui::inspector::take_focus_trigger(self);
        let sidebar = command_ui::sidebar::take_focus_trigger(self);
        let terminal = command_ui::terminal_tools::take_focus_trigger(self);
        workspace.or(inspector).or(sidebar).or(terminal)
    }

    fn open_notifications(&mut self, tx: &mut Tx) {
        if !self.show_notifications {
            self.terminal_drag = None;
            self.notification_return_focus = self
                .take_active_menu_trigger()
                .or_else(|| tx.focused())
                .map(str::to_owned);
        }
        self.set_notification_center_open(true);
        self.sync_review_previews();
        notifications::focus_first(self, tx);
    }
}

fn init() -> State {
    let (bundle, notice) = match bundle::Bundle::discover() {
        Ok(bundle) => (bundle, String::new()),
        Err(error) => (None, error.to_string()),
    };
    let demo = collie::legacy::var_os("COLLIE_DEMO").is_some()
        || bundle.as_ref().is_some_and(|bundle| bundle.demo);
    State {
        profile: None,
        offline_screen: None,
        snapshot: if demo {
            ui::demo()
        } else {
            Snapshot::default()
        },
        worker: None,
        revision: 0,
        selection_request: 0,
        terminal_interaction_revision: 0,
        selecting: None,
        focused_input: None,
        hq_worker: None,
        bundle,
        servers: Default::default(),
        bundle_tunnel: None,
        ssh_error: None,
        connection_details: connection_ui::View::default(),
        attention: hq::Attention::default(),
        archive: Arc::default(),
        archive_loaded: None,
        archive_error: None,
        command: command_ui::CommandView::default(),
        review: review_ui::ReviewState::default(),
        hq_error: None,
        last_hq_read: None,
        pending_terminal: None,
        pending_resume: None,
        pending_shell: None,
        launch: LaunchDraft::default(),
        link_draft: None,
        notice,
        confirm_close: None,
        pending_closes: Vec::new(),
        native_terminal_open: None,
        task_cleanup: None,
        archive_retention: None,
        rex_cache: None,
        rex_details: None,
        kept_previews: Vec::new(),
        usage: None,
        archive_undo: None,
        close_focus: None,
        wait_target: None,
        wait_return_focus: None,
        wait_edit_id: None,
        wait_calendar: wait_editor_ui::Calendar::default(),
        wait_branch: wait_editor_ui::BranchLookup::default(),
        wait_agent: None,
        wait_note: TextEdit::new(""),
        wait_link: TextEdit::new(""),
        wait_time: wait_editor_ui::TimerDraft::default(),
        wait_clock: wait_clock_ui::View::default(),
        wait_pr: TextEdit::new(""),
        wait_mode: WaitMode::Timer,
        wait_condition: hq::PrCondition::default(),
        wait_pending: None,
        wait_error: None,
        show_notifications: false,
        show_dismissed: false,
        notification_needs_you: false,
        blocked_alert_channel: None,
        notification_search: None,
        notification_return_focus: None,
        notification_activation: None,
        relative_age_minute: None,
        heading_focus: None,
        today: today_ui::Today::default(),
        epic: epic_ui::EpicView::default(),
        attention_loaded: false,
        toast_ids: Vec::new(),
        #[cfg(collie_webview)]
        desktop_alerts: notifications::system::View::default(),
        terminal_resize: None,
        terminal_size: (96, 30),
        terminal_content_bounds: None,
        grids: terminal::Grids::default(),
        window_focused: None,
        logo: ui::brand::Logo::default(),
        cursor_blink: terminal::cursor::Blink::default(),
        scroll_points: 0.0,
        touch_scroll: Default::default(),
        wheel_visit: terminal::WheelVisit::default(),
        follow_terminal_cursor: true,
        terminal_copy: None,
        terminal_touch_selection: None,
        popup_menu: None,
        terminal_drag: None,
        terminal_font_pinch: None,
        link_hover: Default::default(),
        terminal_search: terminal::search::Bar::default(),
        terminal_ime: terminal::ime::Composition::default(),
        clipboard_image: terminal::clipboard_image::Paste::default(),
        file_upload: Default::default(),
        compact_drawer: None,
        drawer_drag: None,
        compact_drafts: HashMap::new(),
        compact_review_drafts: HashMap::new(),
        retry_send: None,
        compact_submissions: Vec::new(),
        compact_terminal_keys: ui::TerminalKeys::Closed,
        sheet_key_edit: ui::sheet_keys::Editing::Off,
        foreground_fit: None,
        expanded_terminal_draft: None,
        draft_sheet_width: 0.0,
        draft_drag: 0.0,
        compact_layout: false,
        compact_review_pane: review_ui::CompactPane::Queue,
        compact_today_terminal: false,
        compact_epic_pane: epic_ui::CompactPane::Index,
        demo,
        #[cfg(all(target_os = "android", feature = "android-client"))]
        android: android_connection::ConnectionView::default(),
        journal: journal::Journal::default(),
        #[cfg(collie_webview)]
        html: local_html::View::configured(),
    }
}

fn desktop_init(profile: Option<String>) -> State {
    let mut state = init();
    if !state.demo {
        state.command.load(profile.as_deref());
        state.review.display = state.command.patch_display();
        state.review.sort = state.command.review_sort();
        state.review.show_queue = state.command.review_show_queue();
        state.review.show_agent = state.command.review_show_agent();
        state.review.show_questions = state.command.review_show_questions();
    }
    state.profile = profile;
    state
}

fn setup(s: &mut State, waker: Waker) {
    s.logo.load(waker.clone());
    #[cfg(collie_webview)]
    local_html::setup(waker.clone());
    if s.demo {
        return;
    }
    s.clipboard_image.set_wake(waker.clone());
    let syntax_waker = waker.clone();
    s.review.start_syntax(move || syntax_waker());
    #[cfg(collie_webview)]
    notifications::system::setup(waker.clone());
    if let Err(error) = s.command.setup(waker.clone()) {
        s.notice = format!("Couldn't start the Command settings writer: {error}");
    }
    #[cfg(all(target_os = "android", feature = "android-client"))]
    {
        android_connection::setup(s, waker);
        return;
    }
    #[cfg(not(all(target_os = "android", feature = "android-client")))]
    servers::setup_desktop(s, waker);
}

#[cfg(not(all(target_os = "android", feature = "android-client")))]
fn setup_desktop_connection(s: &mut State, waker: Waker) {
    let configured_socket = collie::legacy::var("COLLIE_SOCKET");
    let socket = configured_socket
        .clone()
        .or_else(|| s.bundle.as_ref()?.socket.clone());
    let use_bundle_hq =
        configured_socket.is_none() && collie::legacy::var_os("COLLIE_HQ_URL").is_none();
    if configured_socket.is_none()
        && let Some(bundle) = s.bundle.clone()
    {
        match bundle::Tunnel::new(bundle, waker.clone(), use_bundle_hq) {
            Ok(Some(tunnel)) => {
                if tunnel.direct_ssh() {
                    s.ssh_error = Some("Opening the SSH connection…".into());
                }
                s.bundle_tunnel = Some(tunnel);
            }
            Ok(None) => {}
            Err(error) => s.notice = error.to_string(),
        }
    }
    if s.bundle_tunnel
        .as_ref()
        .is_none_or(|tunnel| !tunnel.direct_ssh())
    {
        match socket {
            Some(socket) => start_rex(s, socket, waker.clone()),
            None => s.snapshot.connection = Connection::Offline("No server configured. Open a configured Collie app, run scripts/run-mac.sh --ssh <ssh-host>, or set COLLIE_SOCKET to a local Rex Unix socket.".into()),
        }
    }
    if !use_bundle_hq {
        let hq_wake = waker.clone();
        setup_hq(s, hq::Worker::from_environment(move || hq_wake()), waker);
    }
}

fn start_rex(s: &mut State, socket: String, wake: Waker) {
    if s.worker.as_ref().is_none_or(|w| w.active_server().is_empty()) {
        s.snapshot.connection = Connection::Connecting;
    }
    if let Some(worker) = &s.worker {
        if let Err(error) = worker.add_unix("", socket, None) {
            s.ssh_error = Some(error.to_string());
        }
    } else {
        s.worker = Some(Worker::start_for(socket, s.command.last_target(), move || wake()));
    }
}

fn setup_hq(s: &mut State, result: anyhow::Result<Option<hq::Worker>>, waker: Waker) {
    match result {
        Ok(worker) => servers::home_hq(s, worker, waker),
        Err(error) => servers::home_hq_error(s, error.to_string()),
    }
}

fn install_hq(s: &mut State, result: anyhow::Result<Option<hq::Worker>>, waker: Waker) {
    match result {
        Ok(worker) => {
            if let Some(hq) = &worker && hq.has_server(hq.primary_server()) {
                let review_waker = waker.clone();
                match hq.review(move || review_waker()) {
                    Ok(review) => s.review.replace_reader(Some(review)),
                    Err(error) => s.hq_error = Some(error.to_string()),
                }
                let epic_waker = waker.clone();
                if let Ok(epic) = hq.epic(move || epic_waker()) {
                    s.epic.replace_reader(Some(epic));
                }
                let today_waker = waker.clone();
                match hq.today(move || today_waker()) {
                    Ok(today) => {
                        s.today.replace_worker(Some(today));
                        if s.today.open {
                            s.today.read(s.today.day.clone());
                        }
                    }
                    Err(error) => s.today.error = Some(error.to_string()),
                }
            }
            s.hq_worker = worker;
            servers::sync_readers(s);
        }
        Err(error) => s.hq_error = Some(error.to_string()),
    }
}

fn poll_bundle_tunnel(s: &mut State, tx: &mut Tx) -> bool {
    let Some(tunnel) = &mut s.bundle_tunnel else {
        return false;
    };
    let home = s.worker.as_ref().and_then(|w| w.server_statuses().into_iter().find(|m| m.id.is_empty()));
    let rex_online = home.as_ref().is_some_and(|m| matches!(m.connection, Connection::Online(_)));
    let Some(update) = tunnel.poll(rex_online, tx) else {
        return false;
    };
    let direct = tunnel.direct_ssh();
    let mut reconnect = false;
    let mut first_socket = None;
    match update {
        bundle::Update::Ready(hq) => {
            if direct {
                s.ssh_error = None;
                if home.is_none() {
                    first_socket = tunnel
                        .socket()
                        .map(|socket| (socket.to_owned(), tunnel.wake.clone()));
                } else {
                    reconnect = !rex_online;
                }
            }
            let wake = tunnel.wake.clone();
            tunnel.retry_now();
            if let Some((origin, token)) = hq {
                let attention_wake = wake.clone();
                let worker = hq::Worker::start(&origin, &token, move || attention_wake());
                if worker.is_err() && !direct {
                    tunnel.failed();
                    tx.wake_after(std::time::Duration::from_secs(1));
                }
                setup_hq(s, worker.map(Some), wake);
            }
        }
        bundle::Update::Unavailable(message) => {
            if direct {
                s.ssh_error = Some(message.clone());
                if s.worker.is_none() {
                    s.snapshot.connection = Connection::Offline(message.clone());
                }
            }
            if !tunnel.carries_hq() {
                return true;
            }
            s.last_hq_read = s
                .hq_worker
                .as_ref()
                .and_then(hq::Worker::last_read)
                .or(s.last_hq_read);
            let wake = tunnel.wake.clone();
            servers::home_hq(s, None, wake);
            if servers::multiple(s) {
                return true;
            }
            if let Some(draft) = &mut s.link_draft {
                draft.interrupted();
            }
            s.wait_clock.set_reader(None);
            s.wait_branch.interrupted();
            s.hq_error = Some(message);
            s.command.stop_hq_readers();
            s.review.replace_reader(None);
            s.epic.replace_reader(None);
            s.today.replace_worker(None);
            s.today.pending = false;
            if s.launch.pending && !s.launch.shell {
                s.launch.reject_agent_launch(
                    "The connection was interrupted. Check the agent list before retrying.",
                    false,
                    tx,
                );
            }
            if let Some(pending) = s.wait_pending.take() {
                let verb = match pending.write {
                    WaitWrite::Save => "saved",
                    WaitWrite::Clear => "cleared",
                };
                s.wait_error = Some(format!(
                    "The connection was interrupted. Check whether the wait was {verb}."
                ));
                if s.wait_target.is_some() {
                    pending.restore_focus(false, tx);
                }
            }
        }
    }
    if let Some((socket, wake)) = first_socket {
        start_rex(s, socket, wake);
    } else if reconnect && let Some(w) = &s.worker {
        let _ = w.reconnect_server("");
    }
    true
}

fn apply_rex_snapshot(s: &mut State, mut snapshot: Snapshot, tx: &mut Tx) -> bool {
    if s.snapshot.connection_epoch != snapshot.connection_epoch {
        s.touch_scroll.reset();
        // The worker starts a new selection sequence on each connection.
        #[cfg(collie_webview)]
        s.rebase_report_selection(&snapshot);
        s.selection_request = snapshot.selection_ack;
        s.reset_review_routes();
        command_ui::sidebar::reset_menu(s);
        terminal::search::reset(s);
        s.focused_input = None;
        s.terminal_drag = None;
    }
    s.preserve_pending_selection(&mut snapshot);
    let preserve_moved_focus = tx.focused() == Some("terminal")
        && s.snapshot.connection_epoch == snapshot.connection_epoch
        && command_ui::showing_shell_workspace(s)
        && s.snapshot
            .selected
            .as_ref()
            .zip(snapshot.selected.as_ref())
            .is_some_and(|(old, new)| old.session != new.session && old.block == new.block);
    if s.snapshot.selected != snapshot.selected {
        // Explicit selections update the local target before Rex acknowledges
        // them. A replacement PTY needs a fresh focus decision. A moved
        // block is still the same terminal, and an in-app close can restore focus below.
        if s.snapshot.selected.is_some() && tx.focused() == Some("terminal") {
            if !preserve_moved_focus {
                tx.blur();
            }
            command_ui::leader::cancel(s);
        }
        s.terminal_resize = None;
        s.focused_input = None;
        s.confirm_close = None;
        command_ui::terminal_tools::reset(s);
        command_ui::sidebar::reset_menu(s);
        s.dismiss_wait(false);
        s.scroll_points = 0.0;
        s.touch_scroll.reset();
        s.follow_terminal_cursor = true;
        s.terminal_drag = None;
        terminal::search::reset(s);
    }
    if !snapshot.interactive {
        s.terminal_resize = None;
    }
    let cursor_rect = |current: &Snapshot| {
        current
            .frame
            .as_ref()
            .map(|frame| (frame.columns, frame.height(), frame.cursor))
    };
    let cursor_changed = cursor_rect(&snapshot) != cursor_rect(&s.snapshot);
    let blink_changed = terminal::cursor::frame_changed(s, &snapshot);
    let review_caret_changed = s.review.agent_follow_cursor
        && terminal::review_caret_position(snapshot.review.agent.as_ref())
            != terminal::review_caret_position(s.snapshot.review.agent.as_ref());
    let search_changed = terminal::search::result_changed(s, &snapshot);
    let catalog_changed = !std::sync::Arc::ptr_eq(&s.snapshot.sessions, &snapshot.sessions);
    if catalog_changed
        && snapshot.catalog_loaded
        && snapshot.catalog_error.is_none()
        && matches!(snapshot.connection, Connection::Online(_))
    {
        let live = |target: &Target| {
            snapshot.sessions.iter().any(|session| {
                session.session_id == target.session
                    && session
                        .blocks
                        .iter()
                        .any(|block| block.block_id == target.block)
            })
        };
        // An incomplete or disconnected catalog says nothing about deleted terminals.
        let statuses = s.worker.as_ref().map(Worker::server_statuses);
        let mut removed = Vec::new();
        for (review, drafts) in [
            (false, &mut s.compact_drafts),
            (true, &mut s.compact_review_drafts),
        ] {
            drafts.retain(|target, draft| {
                let keep = live(target) || statuses.as_ref().is_some_and(|members| {
                    !members.iter().any(|m| m.id == server_id::server_of(&target.session)
                        && m.catalog_loaded && m.catalog_error.is_none()
                        && matches!(m.connection, Connection::Online(_)))
                });
                if !keep && !draft.text.is_empty() {
                    removed.push((review, target.clone()));
                }
                keep
            });
        }
        for (review, target) in removed {
            command_ui::CommandView::save_terminal_draft(s, review, &target);
        }
    }
    let terminal_path = (catalog_changed
        && tx.focused() == Some("terminal")
        && s.snapshot.connection_epoch == snapshot.connection_epoch
        && s.snapshot.selected == snapshot.selected
        && command_ui::showing_shell_workspace(s))
    .then(|| command_ui::split::terminal_focus_path(s));
    let size_released = s.snapshot.terminal_owned_elsewhere
        && !snapshot.terminal_owned_elsewhere
        && s.snapshot.selected == snapshot.selected
        && s.window_focused != Some(false)
        && tx.focus_within("workspace-terminal-pane")
        && command_ui::showing_shell_workspace(s);
    terminal::remember_screen(&mut s.snapshot, &mut snapshot, &mut s.offline_screen);
    s.snapshot = snapshot;
    terminal::touch_scroll::update(s);
    if preserve_moved_focus {
        s.focused_input = Some((s.snapshot.connection_epoch, s.snapshot.selection_ack));
    }
    if preserve_moved_focus
        || terminal_path.is_some_and(|old| old != command_ui::split::terminal_focus_path(s))
    {
        tx.focus("terminal", tx.focus_visible());
    }
    if s.snapshot.terminal_error.is_some()
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        s.focused_input = None;
    }
    if let Some(frame) = &s.snapshot.frame
        && s.snapshot.selected.as_ref() == Some(&frame.target)
    {
        let target = frame.target.clone();
        let focused = s.focused_input.take();
        if size_released || (focused == Some((s.snapshot.connection_epoch, s.snapshot.selection_ack))
            && tx.focused() == Some("terminal"))
        {
            s.request_terminal_size(&target);
        }
        command_ui::CommandView::remember_target(s, target);
    }
    s.restore_focus_after_close(tx);
    if cursor_changed {
        terminal::reveal_cursor(s, tx);
    }
    if blink_changed {
        terminal::cursor::restart(s, tx);
    }
    if review_caret_changed {
        terminal::reveal_review_caret(s, tx);
    }
    if search_changed {
        terminal::search::reveal(s, tx);
    }
    catalog_changed
}

fn poll(s: &mut State, _: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    #[cfg(all(target_os = "android", feature = "android-client"))]
    {
        changed |= android_connection::poll(s, tx);
    }
    changed |= command_ui::navigation::poll_feedback(s, std::time::Instant::now(), tx);
    let mut reorder = false;
    if let Some(update) = s.worker.as_ref().and_then(|w| w.next_update(s.revision)) {
        s.revision = update.revision;
        let snapshot = update.snapshot;
        let hidden_output = update.only_terminal_output
            && s.command_terminal_hidden()
            && s.selecting.is_none()
            && s.snapshot.connection_epoch == snapshot.connection_epoch
            && s.snapshot.selected == snapshot.selected
            && s.snapshot.frame.is_some();
        if hidden_output {
            // Keep the output handy for an immediate return to Command.
            s.snapshot.frame = snapshot.frame;
        } else {
            reorder = apply_rex_snapshot(s, snapshot, tx);
            changed = true;
        }
    }
    if servers::multiple(s) { servers::sync_readers(s); }
    changed |= s.retry_terminal_selection(tx);
    if cfg!(target_os = "android") {
        changed |= s.fit_on_focus(tx);
    }
    changed |= s.fit_terminal(tx);
    changed |= terminal::search::poll(s);
    changed |= terminal::composer::poll(s, tx);
    changed |= poll_bundle_tunnel(s, tx);
    changed |= servers::poll(s, tx);
    if let Some(update) = s.hq_worker.as_ref().and_then(hq::Worker::take_update) {
        match update {
            Ok(attention) => {
                s.update_attention(attention, tx);
                reorder = true;
                s.hq_error = None;
            }
            Err(error) => s.hq_error = Some(error),
        }
        changed = true;
    }
    if let Some(update) = s
        .hq_worker
        .as_ref()
        .and_then(|worker| worker.take_archive_for(s.attention.archive_version.as_deref()))
    {
        match update.result {
            Ok(archive) => {
                if s.archive_loaded.as_ref() != Some(&update.version) {
                    s.archive = archive.without_live_agents(&s.attention.agents)
                        .map(Arc::new).unwrap_or(archive);
                }
                s.archive_loaded = Some(update.version);
                s.archive_error = None;
                reorder = true;
            }
            Err(error) => s.archive_error = Some(error),
        }
        changed = true;
    }
    if let Some(error) = s.hq_worker.as_ref().and_then(hq::Worker::take_action_error) {
        command_ui::navigation::set_feedback(s, error, tx);
        changed = true;
    }
    changed |= s.poll_terminal_closes(tx);
    changed |= s.poll_native_open(tx);
    changed |= s.poll_archive_resume(tx);
    changed |= notifications::poll_archive(s, tx);
    changed |= task_cleanup_ui::poll(s, tx);
    changed |= rex_ui::poll(s, tx);
    changed |= archive_retention_ui::poll(s, tx);
    changed |= usage_ui::poll(s, tx);
    #[cfg(collie_webview)]
    {
        changed |= notifications::system::poll(s, tx);
    }
    changed |= notifications::poll_activation(s, tx);
    changed |= wait_clock_ui::poll(s, tx);
    changed |= wait_editor_ui::poll_branch(s);
    changed |= command_ui::pulls::link_editor::poll(s, tx);
    changed |= command_ui::inspector::links::poll(s);
    if let Some(result) = s.hq_worker.as_ref().and_then(hq::Worker::take_wait_result)
        && let Some(pending) = s.wait_pending.take()
    {
        match result {
            Ok(()) if s.dismiss_wait(true) => tx.focus("terminal", false),
            Ok(()) => {}
            Err(error) => {
                s.wait_error = Some(error);
                if let Some(target) = &s.wait_target {
                    pending.restore_focus(ui::terminal_for(s, target).is_some(), tx);
                }
            }
        }
        changed = true;
    }
    for result in s
        .hq_worker
        .as_ref()
        .map_or_else(Vec::new, hq::Worker::take_opened)
    {
        match result {
            Ok(hq::OpenedTarget { target, reused }) => {
                s.finish_launch_visit(true);
                let launch = std::mem::take(&mut s.launch);
                command_ui::CommandView::remember_launch_provider(s, launch.provider);
                if let Some(path) = launch.new_workspace_path() {
                    command_ui::CommandView::remember_workspace(
                        s,
                        path.to_owned(),
                        &target.session,
                    );
                }
                let review = launch.review.map(|key| hq::ReviewLaunch {
                    key,
                    provider: launch.provider,
                    target: target.clone(),
                });
                s.pending_terminal = Some(PendingTerminal {
                    target,
                    started: std::time::Instant::now(),
                    review,
                    reused,
                    focus_origin: launch.focus_origin,
                });
                tx.wake_after(PendingTerminal::TIMEOUT);
            }
            Err(error) => s.launch.reject_agent_launch(error, true, tx),
        }
        changed = true;
    }
    if let Some(pending) = s.pending_terminal.take() {
        let origin_is_current = pending
            .focus_origin
            .as_ref()
            .is_some_and(|origin| origin.is_current(s));
        let follow = origin_is_current && command_ui::showing_shell_workspace(s);
        #[cfg(collie_webview)]
        let follow = follow && !s.html.open();
        if ui::terminal_for(s, &pending.target).is_some() {
            if let Some(receipt) = pending.review {
                s.record_review_launch(receipt, pending.reused, origin_is_current, tx);
            } else if follow {
                s.open_terminal(&pending.target, tx);
            } else {
                command_ui::navigation::set_feedback(
                    s,
                    "Agent started. Open it from Command.".into(),
                    tx,
                );
            }
            changed = true;
        } else if pending.started.elapsed() >= PendingTerminal::TIMEOUT {
            if let Some(receipt) = pending.review {
                s.review_launch_timeout(&receipt.key);
            } else if follow {
                s.notice = "The agent terminal did not appear in Rex.".into();
            }
            changed = true;
        } else {
            s.pending_terminal = Some(pending);
        }
    }
    if reorder {
        command_ui::order::reconcile(s);
    }
    changed |= terminal::selection::cancel_hidden_touch(s, tx);
    changed |= terminal::poll_copy(s, tx);
    changed |= terminal::clipboard_image::poll(s, tx);
    changed |= terminal::file_upload::poll(s, tx);
    terminal::touch_scroll::poll(s, tx);
    changed |= terminal::cursor::poll(s, tx);
    changed |= command_ui::leader::poll(s, tx);
    changed |= command_ui::CommandView::poll_settings(s, tx);
    changed |= command_ui::finder::poll(s, tx);
    #[cfg(target_os = "macos")]
    {
        changed |= command_ui::poll_recorder(s, tx);
    }
    changed |= command_ui::palette::poll(s, tx);
    command_ui::shortcuts::poll(s, tx);
    changed |= command_ui::rename::poll(s);
    changed |= command_ui::tabs::poll(s, tx);
    changed |= command_ui::sidebar::poll(s, tx);
    changed |= ui::poll_age(s, tx);
    changed |= ui::poll_heading_focus(s, tx);
    changed |= command_ui::inspector::sync_hint_focus(s, tx);
    changed |= command_ui::repositories::poll(s, tx);
    changed |= command_ui::companion::sync(s, tx);
    changed |= command_ui::worktrees::poll(s, tx);
    changed |= command_ui::split::sync(s, tx);
    changed |= s.poll_shell(tx);
    changed |= s.sync_review_feed();
    changed |= s.poll_review(tx);
    changed |= command_ui::pulls::poll(s, tx);
    changed |= s.poll_today(tx);
    changed |= s.poll_epic(tx);
    #[cfg(collie_webview)]
    {
        changed |= local_html::poll(s, tx);
    }
    changed |= review_ui::drafts::poll_preparation(s, tx);
    changed |= command_ui::navigation::sync_workspace(s, tx);
    command_ui::navigation::observe(s);
    changed |= journal::poll(s, tx);
    changed |= terminal::ime::poll(s, tx);
    changed |= terminal::font_zoom::cancel_hidden(s);
    changed |= s.poll_review_previews(tx, changed);
    changed |= s.poll_review_agent_size(tx);
    changed |= s.poll_review_tuicr_size(tx);
    if changed {
        tx.instant();
    }
    changed
}

#[cfg(feature = "desktop")]
pub fn run_desktop() {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|argument| argument == "--version") {
        println!("collie {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args
        .first()
        .is_some_and(|argument| argument == "--check-connection")
    {
        if let Err(error) = bundle::Bundle::check_connection() {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    let profile = match take_profile(&mut args) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    if let Some(index) = args.iter().position(|arg| arg == "--proof") {
        let directory = args.get(index + 1).map_or("artifacts", String::as_str);
        if let Err(e) = proof::run(std::path::Path::new(directory), profile) {
            eprintln!("UI proof failed: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let app = client_app(move || desktop_init(profile))
        .args(args)
        .chrome(APP_CHROME);
    #[cfg(target_os = "macos")]
    let app = app.on_window(local_html::attach);
    #[cfg(target_os = "macos")]
    notifications::desktop::install();
    app.run();
}

#[cfg(all(target_os = "android", feature = "android-client"))]
fn run_android_client() {
    client_app(|| desktop_init(None)).run();
}

fn client_app(init_state: impl FnOnce() -> State + 'static) -> rune::App<State> {
    let (initial_size, min_size) = if cfg!(target_os = "android") {
        ((390.0, 780.0), (280.0, 360.0))
    } else {
        ((1360.0, 840.0), (1040.0, 640.0))
    };
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(client_key),
        families: ("Inter", "ui-monospace"),
        min_size: Some(min_size),
        ..AppSpec::new("Collie", initial_size, init, ui::view)
    };
    let app = rune::App::new(spec)
        .on_ime(terminal::ime::event)
        .on_popup_menu(ui::show_popup_menu)
        .on_modifiers(terminal::link_hover::modifiers)
        .init(init_state)
        .on_close_request(|s, tx| {
            if command_ui::CommandView::wait_for_drafts_before_close(s, tx) {
                rune::CloseResponse::Defer
            } else {
                rune::CloseResponse::Close
            }
        })
        .on_quit_request(|s, tx| {
            if command_ui::CommandView::wait_for_drafts_before_close(s, tx) {
                rune::QuitResponse::Defer
            } else {
                rune::QuitResponse::Quit
            }
        })
        .on_close(|s, _| {
            s.save_review_bookmark();
            s.command.close_settings();
            journal::close(s);
        });
    #[cfg(collie_webview)]
    let app = app.on_open_url(local_html::queue_report_link);
    app
}

fn client_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    s.touch_scroll.stop_coasting();
    if event.key == rune::Key::Escape && s.popup_menu.is_some() {
        ui::resolve_popup_menu(s, None, tx);
        return true;
    }
    if event.key == rune::Key::Escape && s.retry_send.is_some() {
        terminal::composer::retry::keep(s, tx);
        return true;
    }
    if event.key == rune::Key::Escape && s.usage.is_some() {
        usage_ui::close(s, tx);
        return true;
    }
    #[cfg(all(target_os = "android", feature = "android-client"))]
    if !s.demo && s.android.editing {
        return system_back::navigate(s, event, tx);
    }
    if event.key == rune::Key::Escape
        && let Some((drawer, _)) = ui::Drawer::dismiss(s)
    {
        tx.focus(drawer.trigger(), true);
        return true;
    }
    terminal::selection::touch_key(s, event, tx)
        || command_ui::key(s, event, tx)
        || system_back::navigate(s, event, tx)
}

#[cfg(feature = "desktop")]
fn take_profile(args: &mut Vec<String>) -> Result<Option<String>, &'static str> {
    let Some(index) = args.iter().position(|arg| arg == "--profile") else {
        return Ok(None);
    };
    let valid = args.get(index + 1).is_some_and(|name| {
        (1..=24).contains(&name.len())
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    });
    if !valid {
        return Err(
            "Use a profile name of up to 24 lowercase letters, digits, or hyphens. Start with a letter or digit.",
        );
    }
    if args[index + 2..].iter().any(|arg| arg == "--profile") {
        return Err("Choose one profile with --profile NAME.");
    }
    let name = args.remove(index + 1);
    args.remove(index);
    Ok(Some(name))
}
