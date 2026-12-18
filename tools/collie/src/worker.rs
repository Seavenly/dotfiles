use crate::{
    backend::{Axis, Backend, LabelTarget, Session, Target},
    hq::FolderCheck,
    protocol::{Endpoint, target_missing},
    terminal_screen::{SelectionEvent, TerminalFrame},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::time::Duration;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::JoinSet,
};
mod catalog;
pub mod inspect;
mod layout;
mod panes;
mod readers;
mod routing;
mod selection;
mod servers;
pub use servers::{ServerStatus, Worker};
mod motion;
#[cfg(feature = "client")]
mod upload;
#[cfg(feature = "client")]
pub mod download;
#[cfg(feature = "client")]
pub mod forward;
pub use layout::Change as LayoutChange;
use readers::{PreviewReader, Readers};

type Wake = Arc<dyn Fn() + Send + Sync>;
pub const MAX_PASSIVE_PANES: usize = 7;
const COMMAND_CAPACITY: usize = 64;

enum Source {
    Unix(String),
    #[cfg(feature = "android-client")]
    Ssh(crate::android_ssh::SshProfile, crate::android_ssh::Identity),
}

impl Source {
    async fn connect(&self) -> Result<Endpoint> {
        match self {
            Self::Unix(path) => Ok(Endpoint::Unix(path.clone())),
            #[cfg(feature = "android-client")]
            Self::Ssh(profile, identity) => crate::android_ssh::connect(profile, identity).await,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Connecting,
    Online(String),
    Offline(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub connection: Connection,
    /// The independent catalog has returned a list for this connection, possibly empty.
    pub catalog_loaded: bool,
    pub catalog_error: Option<String>,
    pub connection_epoch: u64,
    pub selection_ack: u64,
    pub native_window_ops: bool,
    pub selected: Option<Target>,
    pub interactive: bool,
    pub terminal_owned_elsewhere: bool,
    pub frame: Option<TerminalFrame>,
    pub terminal_error: Option<String>,
    pub companion: Option<CompanionPreview>,
    pub split_panes: HashMap<Target, Result<TerminalFrame, String>>,
    pub review: ReviewPreviews,
    pub sessions: Arc<[Session]>,
    /// Display-only rows from the last catalog while a new control connection loads.
    pub cached_sessions: Option<Arc<[Session]>>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            connection: Connection::Connecting,
            catalog_loaded: false,
            catalog_error: None,
            connection_epoch: 0,
            selection_ack: 0,
            native_window_ops: false,
            sessions: Arc::default(),
            cached_sessions: None,
            selected: None,
            interactive: false,
            terminal_owned_elsewhere: false,
            frame: None,
            terminal_error: None,
            companion: None,
            split_panes: HashMap::new(),
            review: ReviewPreviews::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionPreview {
    pub target: Target,
    pub output: Result<TerminalFrame, String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewPreviews {
    pub agent: Option<Result<TerminalFrame, String>>,
    pub agent_route: Option<ReviewAgentRoute>,
    pub agent_input_error: Option<String>,
    pub tuicr: Option<Result<TerminalFrame, String>>,
    pub tuicr_interactive: bool,
    pub tuicr_owns_size: bool,
    pub tuicr_error: Option<String>,
}

impl ReviewPreviews {
    fn receives_agent_input(&self, route: &ReviewAgentRoute) -> bool {
        self.agent_route.as_ref() == Some(route)
            && self.agent.as_ref().is_some_and(|frame| {
                frame
                    .as_ref()
                    .is_ok_and(|frame| frame.live_for(&route.target))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewAgentRoute {
    pub target: Target,
    pub serial: u64,
}

#[derive(Debug)]
pub enum ReviewQuestionDestination {
    Review(ReviewAgentRoute),
    Terminal { target: Target, selection: u64 },
}

impl ReviewQuestionDestination {
    fn target(&self) -> &Target {
        match self {
            Self::Review(route) => &route.target,
            Self::Terminal { target, .. } => target,
        }
    }

    pub fn accepts(&self, snapshot: &Snapshot) -> bool {
        match self {
            Self::Review(route) => snapshot.review.receives_agent_input(route),
            Self::Terminal { target, selection } => {
                snapshot.selected.as_ref() == Some(target)
                    && snapshot.frame.as_ref().is_none_or(|frame| !frame.paused)
                    && snapshot.selection_ack == *selection
                    && snapshot.terminal_error.is_none()
            }
        }
    }
}

#[derive(Debug)]
pub enum ShellPlace {
    NewSpace(Option<String>),
    Session(String),
    Split { anchor: Target, axis: Axis },
}

#[derive(Debug)]
pub enum ShellDirectory {
    Inherit(Option<String>),
    Exact {
        cwd: Option<String>,
        check: Option<FolderCheck>,
    },
}

#[derive(Debug)]
pub enum Command {
    Reconnect,
    Inspect {
        target: Target,
        reply: oneshot::Sender<Result<inspect::Details, String>>,
    },
    Select(Target, u64),
    #[cfg(feature = "client")]
    Forward {
        target: Target,
        request: forward::Request,
        reply: oneshot::Sender<Result<forward::Lease, String>>,
    },
    #[cfg(feature = "client")]
    Download {
        target: Target,
        request: download::Request,
        reply: oneshot::Sender<Result<download::Response, String>>,
    },
    #[cfg(feature = "client")]
    UploadFile {
        target: Target,
        selection: u64,
        file: rune::FileHandle,
        reply: oneshot::Sender<Result<(), String>>,
    },
    TakeTerminalSize {
        target: Target,
        cols: u16,
        rows: u16,
        selection: u64,
    },
    RequestTerminalSize(Target, u16, u16, u64),
    CreateShell {
        place: ShellPlace,
        directory: ShellDirectory,
        epoch: u64,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    Close(Target),
    CloseWithUndo(Target),
    UndoClose(oneshot::Sender<Result<Target, String>>),
    TransferWindow {
        source: Target,
        window: String,
        destination: String,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    SetLabel {
        target: LabelTarget,
        label: String,
        epoch: u64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    MoveSession {
        session: String,
        neighbor: String,
        after: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Input(Target, TerminalInput, u64, InputRequirement),
    Resize(Target, u16, u16),
    #[doc(hidden)]
    QueuedMotion(Arc<Mutex<Option<Command>>>),
    Layout(LayoutChange, oneshot::Sender<Result<u64, String>>),
    TerminalViewport {
        target: Target,
        connection: u64,
        selection: u64,
        change: ViewportChange,
    },
    Selection(Target, u64, SelectionAction),
    TerminalSearch(Target, u64, SearchAction),
    Companion(Option<Target>),
    ShowPanes {
        active: Option<Target>,
        targets: Vec<Target>,
    },
    PassiveViewport {
        surface: PassiveTerminal,
        target: Target,
        connection: u64,
        selection: u64,
        change: ViewportChange,
    },
    ReviewAgent(Option<ReviewAgentRoute>),
    ReviewAgentInput(ReviewAgentRoute, TerminalInput),
    PrepareReviewQuestion {
        destination: ReviewQuestionDestination,
        text: String,
        reply: oneshot::Sender<Result<(), &'static str>>,
    },
    ReviewAgentResize(ReviewAgentRoute, u16, u16),
    ReviewAgentViewport(ReviewAgentRoute, ViewportChange),
    ReviewAgentSelection(ReviewAgentRoute, SelectionAction),
    ReviewAgentSearch(ReviewAgentRoute, SearchAction),
    ReviewTuicr(Option<Target>),
    ReviewTuicrControl {
        target: Target,
        size: (u16, u16),
        take: bool,
    },
    ReviewTuicrInput(Target, TerminalInput),
    ReviewTuicrViewport(Target, ViewportChange),
    ReviewTuicrSelection(Target, SelectionAction),
    ReviewTuicrSearch(Target, SearchAction),
    ReviewTuicrResize(Target, u16, u16),
    ReviewTuicrRelease(Target),
}

pub type ClipboardText = Result<Option<String>, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRequirement {
    Frame,
    Selection(u64),
}

#[derive(Debug)]
pub enum ViewportChange {
    Scroll(isize),
    Live,
    Row(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassiveTerminal {
    Split,
    Companion,
}

#[derive(Debug)]
pub enum SelectionAction {
    Pointer(SelectionEvent),
    Copy(oneshot::Sender<ClipboardText>),
}

#[derive(Debug)]
pub enum SearchAction {
    Query { revision: u64, text: String },
    Move(isize),
    Close,
}
#[derive(Debug)]
pub enum TerminalInput {
    Event(Value),
    Submit(String, oneshot::Sender<bool>),
    Clipboard(oneshot::Receiver<serde_json::Value>),
    /// Wheel lines for a program that tracks the mouse. Rex reports one notch to the program
    /// per wheel event, whatever its delta, so each line is sent as its own event.
    WheelNotches {
        cell: (u16, u16),
        lines: isize,
    },
    ScrollKeys {
        lines: isize,
        application_cursor: bool,
    },
}

impl From<Value> for TerminalInput {
    fn from(event: Value) -> Self {
        Self::Event(event)
    }
}

#[derive(Default)]
struct Published {
    // Manual retry wakes only this server's current backoff. No command
    // may survive a successful reconnect and tear down a healthy session.
    retry: Arc<Notify>,
    // Keep a bounded diagnosis across retries without persisting any RPC
    // payloads, hostnames or terminal output.
    last_drop: Option<(std::time::Instant, &'static str, u32)>,
    #[cfg(feature = "android-client")]
    alert_catalog: tokio::sync::watch::Sender<Arc<[Session]>>,
    revision: u64,
    last_full_revision: u64,
    snapshot: Snapshot,
}

pub struct Update {
    pub revision: u64,
    pub only_terminal_output: bool,
    pub snapshot: Snapshot,
}

#[derive(Clone, Copy)]
enum Change {
    Full,
    TerminalOutput,
}

#[derive(Debug)]
struct Envelope {
    epoch: u64,
    command: Command,
}

pub struct ReservedCommand {
    server: String,
    epoch: u64,
    slot: mpsc::OwnedPermit<Envelope>,
}

impl ReservedCommand {
    pub fn send(self, mut command: Command) {
        if routing::localize(&self.server, &mut command).is_err() {
            return;
        }
        self.slot.send(Envelope {
            epoch: self.epoch,
            command,
        });
    }
}

impl Published {
    fn changed(&mut self, change: Change) {
        self.revision += 1;
        if matches!(change, Change::Full) {
            self.last_full_revision = self.revision;
        }
    }
}

impl Snapshot {
    fn clear_views(&mut self) {
        self.interactive = false;
        self.terminal_owned_elsewhere = false;
        self.frame = None;
        self.terminal_error = None;
        self.companion = None;
        self.split_panes.clear();
        self.review = ReviewPreviews::default();
    }
}

fn publish(shared: &Mutex<Published>, snapshot: &Snapshot, wake: &Wake, change: Change) {
    let mut value = shared.lock().unwrap();
    // Focus changes immediately revoke the previous visit. A final in-flight
    // frame must never restore a terminal or overwrite a newer selection.
    if value.snapshot.connection_epoch != snapshot.connection_epoch || value.snapshot == *snapshot {
        return;
    }
    value.changed(change);
    value.snapshot = snapshot.clone();
    drop(value);
    wake();
}

pub(crate) fn run_local<T>(rt: &tokio::runtime::Runtime, worker: impl Future<Output = T>) -> T {
    // Dropping the LocalSet cancels pending previews. Their SSH streams
    // spawn a close message in Drop, so teardown must still be inside Tokio.
    rt.block_on(async { tokio::task::LocalSet::new().run_until(worker).await })
}

async fn run(
    source: Source,
    mut rx: mpsc::Receiver<Envelope>,
    shared: Arc<Mutex<Published>>,
    wake: Wake,
    server: &str,
    mut focus: tokio::sync::watch::Receiver<bool>,
) {
    let manual_retry = shared.lock().unwrap().retry.clone();
    let first_retry = Duration::from_millis(450);
    let mut retry = first_retry;
    let mut fast_retry = None;
    loop {
        let started = tokio::time::Instant::now();
        let result = async {
            let endpoint = source.connect().await?;
            let mut readers = Readers::start(&endpoint,wake.clone(),manual_retry.clone());
            loop {
                let (mut state,active) = {
                    let value = shared.lock().unwrap();
                    (value.snapshot.clone(), *focus.borrow_and_update())
                };
                // Keep SSH and the catalog alive across visits. Cancel all
                // pending terminal work and drop its control socket together
                // so an interrupted request cannot leak into the next visit.
                tokio::select! {
                    biased;
                    changed = focus.changed() => {
                        if changed.is_err() {return Ok(false);}
                        readers.preview.select(None);
                    }
                    result = connected(&endpoint,&mut rx,&mut state,&shared,&wake,&mut readers,server,active) => return result,
                }
            }
        }.await;
        match result {
            Ok(false) => return,
            Ok(true) => retry = first_retry,
            Err(e) => {
                // Subscribe before publishing Offline, including a resume
                // between the UI wake and the first poll of the retry timer.
                let foreground = RESUMED.notified();
                let manual = manual_retry.notified();
                let resumed = async {
                    tokio::select! {
                        _ = foreground => (),
                        _ = manual => (),
                    }
                };
                // No automatic replay of input or mutations after an uncertain result.
                while rx.try_recv().is_ok() {}
                let established = {
                    let mut value = shared.lock().unwrap();
                    let established = matches!(value.snapshot.connection, Connection::Online(_));
                    if established {
                        let reason = if e.is::<tokio::time::error::Elapsed>() {
                            "Rex request timed out"
                        } else if e
                            .chain()
                            .any(|cause| cause.to_string() == "Rex control transport interrupted")
                        {
                            "Rex control stream interrupted"
                        } else if e.is::<std::io::Error>() {
                            "Transport I/O failed"
                        } else {
                            "Rex operation failed"
                        };
                        let count = value
                            .last_drop
                            .map_or(1, |(_, _, count)| count.saturating_add(1));
                        value.last_drop = Some((std::time::Instant::now(), reason, count));
                    }
                    value.snapshot.connection = Connection::Offline(format!("{e:#}"));
                    value.snapshot.clear_views();
                    value.changed(Change::Full);
                    established
                };
                wake();
                if started.elapsed() >= Duration::from_secs(15) {
                    retry = first_retry;
                }
                // One prompt retry after an established transport drops. A flapping
                // server still backs off, even if each handshake briefly succeeds.
                let immediate = established
                    && fast_retry.is_none_or(|at: tokio::time::Instant| {
                        at.elapsed() >= Duration::from_secs(15)
                    });
                let delay = if immediate {
                    fast_retry = Some(tokio::time::Instant::now());
                    Duration::ZERO
                } else {
                    retry
                };
                match wait_to_reconnect(&mut rx, delay, &wake, resumed).await {
                    Some(false) if immediate => retry = first_retry,
                    Some(true) => retry = first_retry,
                    Some(false) => retry = (retry * 2).min(Duration::from_secs(12)),
                    None => return,
                }
            }
        }
        {
            let mut value = shared.lock().unwrap();
            let old = std::mem::take(&mut value.snapshot);
            value.snapshot = Snapshot {
                selected: old.selected,
                connection_epoch: servers::fresh_epoch(),
                cached_sessions: if old.sessions.is_empty() {
                    old.cached_sessions
                } else {
                    Some(old.sessions)
                },
                ..Snapshot::default()
            };
            value.changed(Change::Full);
        }
        wake();
    }
}

static RESUMED: Notify = Notify::const_new();

#[cfg(any(all(target_os = "android", collie_webview), test))]
pub(crate) fn resume_connections() {
    RESUMED.notify_waiters();
}

async fn wait_to_reconnect(
    rx: &mut mpsc::Receiver<Envelope>,
    delay: Duration,
    wake: &Wake,
    resumed: impl std::future::Future<Output = ()>,
) -> Option<bool> {
    let delay = tokio::time::sleep(delay);
    // Only workers currently backing off should retry. Never enqueue a
    // reconnect command on a healthy server or retain it for a later failure.
    tokio::pin!(delay, resumed);
    loop {
        tokio::select! {
            _ = &mut resumed => return Some(true),
            _ = &mut delay => return Some(false),
            command = rx.recv() => match command {
                Some(Envelope { command: Command::Reconnect, .. }) => return Some(true),
                Some(Envelope { command: Command::PrepareReviewQuestion { reply, .. }, .. }) => {
                    if reply.send(Err("Rex was disconnected before sending the question. Try again.")).is_ok() {
                        wake();
                    }
                },
                Some(_) => {},
                None => return None,
            },
        }
    }
}

async fn connected(
    endpoint: &Endpoint,
    rx: &mut mpsc::Receiver<Envelope>,
    state: &mut Snapshot,
    shared: &Mutex<Published>,
    wake: &Wake,
    readers: &mut Readers,
    server: &str,
    active: bool,
) -> Result<bool> {
    // Opening an existing read-only preview is independent of the command
    // handshake. Frames stay queued until the control connection succeeds.
    // A focus change or failed connection cancels the reader with this visit.
    if active && state.selected.is_some() {
        readers.preview.select(state.selected.clone());
    }
    let mut backend = Backend::connect_endpoint(endpoint).await?;
    state.connection = Connection::Online(backend.control.version.clone());
    state.native_window_ops = backend.control.api_revision >= 24;
    publish(shared, state, wake, Change::Full);
    let layout = layout::Worker::start(endpoint, readers.catalog_refresher(), wake.clone());
    let mut agent_preview = PreviewReader::start(endpoint, wake.clone());
    let mut tuicr_preview = PreviewReader::start(endpoint, wake.clone());
    let mut companion_preview = PreviewReader::start(endpoint, wake.clone());
    let mut companion_target = None;
    let pane_changed = Arc::new(Notify::new());
    let mut pane_readers = panes::PaneReaders::new(endpoint, pane_changed.clone());
    let mut tuicr_target = None;
    let mut tuicr_controller = None::<Backend>;
    // Its own connection, so sizing the review agent never releases the Command terminal.
    let mut agent_controller = None::<Backend>;
    let mut tried_preview_again = false;
    let mut closed_active = None;
    let mut shell_commands = JoinSet::<(_, Result<Target, String>)>::new();
    let mut uploads = JoinSet::<()>::new();
    loop {
        let mut change = Change::Full;
        tokio::select! {
            result = backend.control.service_idle() => {
                result.context("Rex control transport interrupted")?;
            }
            completed = shell_commands.join_next(), if !shell_commands.is_empty() => {
                match completed {
                    Some(Ok((reply, result))) => {
                        finish_shell(readers, wake, reply, result.map(|t| routing::qualify_target(server,t)));
                    }
                    _ => wake(),
                }
            }
            _ = uploads.join_next(), if !uploads.is_empty() => {}
            command = rx.recv() => {
                let Some(Envelope { epoch, command }) = command else { return Ok(false) };
                let command = match command {
                    Command::QueuedMotion(slot) => {
                        let Some(sample) = slot.lock().unwrap().take() else { continue };
                        sample
                    }
                    command => command,
                };
                if epoch != state.connection_epoch ||
                    (!active && !matches!(command, Command::Reconnect) && routing::catalog_owner(&command).is_none()) {
                    if let Command::PrepareReviewQuestion { reply, .. } = command
                        && reply.send(Err("Rex reconnected before sending the question. Try again.")).is_ok()
                    {
                        wake();
                    }
                    continue;
                }
                match command {
                    Command::Reconnect => return Ok(true),
                    Command::Inspect { target, mut reply } => {
                        let endpoint = endpoint.clone();
                        let wake = wake.clone();
                        uploads.spawn_local(async move {
                            tokio::select! {
                                _ = reply.closed() => return,
                                result = inspect::read(&endpoint, &target) => {
                                    let _ = reply.send(result.map_err(|_| "Could not inspect this terminal.".into()));
                                    wake();
                                }
                            }
                        });
                    }
                    #[cfg(feature = "client")]
                    Command::Forward { target, request, reply } => {
                        uploads.spawn_local(forward::run(endpoint.clone(),target,request,reply,wake.clone()));
                    }
                    #[cfg(feature = "client")]
                    Command::Download { target, request, mut reply } => {
                        let endpoint = endpoint.clone();
                        let wake = wake.clone();
                        uploads.spawn_local(async move {
                            tokio::select! {
                                _ = reply.closed() => return,
                                result = tokio::time::timeout(Duration::from_secs(35), download::read(&endpoint,&target,request)) => {
                                    let _ = reply.send(result.map_err(|_|"Preview timed out.".to_owned()).and_then(|r|r.map_err(|e|e.to_string())));
                                    wake();
                                }
                            }
                        });
                    }
                    #[cfg(feature = "client")]
                    Command::UploadFile { target, selection, file, reply }
                        if state.selected.as_ref() == Some(&target) && state.selection_ack == selection =>
                    {
                        let endpoint = endpoint.clone();
                        let wake = wake.clone();
                        uploads.spawn_local(async move {
                            let result = upload::to_terminal(endpoint, target, file)
                                .await.map_err(|error| format!("{error:#}"));
                            let _ = reply.send(result);
                            wake();
                        });
                    }
                    #[cfg(feature = "client")]
                    Command::UploadFile { reply, .. } => {
                        let _ = reply.send(Err("The destination terminal changed before upload started.".into()));
                        wake();
                    }
                    Command::Select(target, selection_ack) => {
                        backend.release().await?;
                        closed_active = None;
                        state.selected = Some(target);
                        state.selection_ack = selection_ack;
                        state.interactive = false;
                        state.terminal_owned_elsewhere = false;
                        state.frame = None;
                        state.terminal_error = None;
                        tried_preview_again = false;
                        readers.preview.select(state.selected.clone());
                    },
                    Command::TakeTerminalSize { target, cols, rows, selection }
                        if state.selected.as_ref() == Some(&target) && selection == state.selection_ack => {
                        match backend.take_size(&target, cols, rows).await {
                            Ok(()) => {
                                state.interactive = true;
                                state.terminal_owned_elsewhere = false;
                                readers.refresh_catalog();
                            },
                            Err(error) if target_missing(&error) => {
                                terminal_disconnected(state, readers, &mut backend, format!("{error:#}")).await?;
                            }
                            Err(error) => return Err(error),
                        }
                    },
                    Command::RequestTerminalSize(target, cols, rows, epoch)
                        if state.connection_epoch == epoch && state.selected.as_ref() == Some(&target) => {
                        match backend.request_size(&target, cols, rows).await {
                            Ok(owned) => {
                                state.interactive = owned;
                                state.terminal_owned_elsewhere = !owned;
                                readers.refresh_catalog();
                            }
                            Err(error) if target_missing(&error) => {
                                terminal_disconnected(state, readers, &mut backend, format!("{error:#}")).await?;
                            }
                            Err(error) => return Err(error),
                        }
                    },
                    Command::CreateShell { place, directory, epoch, reply } => {
                        if state.connection_epoch != epoch {
                            finish_shell(readers, wake, reply,
                                Err("The Rex connection changed. Try opening the shell again.".into()));
                        } else {
                            // Shell creation can wait on directory checks and layout replies.
                            // Keep that work off the active terminal's ordered input connection.
                            let endpoint = endpoint.clone();
                            let selected = state.selected.clone();
                            shell_commands.spawn(async move {
                                let result = async {
                                    let mut client = Backend::connect_for_shell_creation(&endpoint).await?;
                                    open_shell(&mut client, place, directory, selected.as_ref()).await
                                }.await.map_err(|error| format!("{error:#}"));
                                (reply, result)
                            });
                        }
                    },
                    Command::SetLabel { target, label, epoch, reply } => {
                        let result = if state.connection_epoch == epoch {
                            backend.set_label(&target, &label).await
                                .map_err(|error| format!("{error:#}"))
                        } else {
                            Err("The Rex connection changed. Try again.".into())
                        };
                        if result.is_ok() {
                            readers.refresh_catalog();
                        }
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    }
                    Command::Close(ref target) | Command::CloseWithUndo(ref target) => {
                        backend.close_terminal(target, matches!(command, Command::CloseWithUndo(_)) && state.native_window_ops).await?;
                        if state.selected.as_ref() == Some(target) {
                            closed_active = Some(target.clone());
                            state.selected = None;
                            state.frame = None;
                            state.interactive = false;
                            state.terminal_owned_elsewhere = false;
                            state.terminal_error = None;
                            tried_preview_again = false;
                            readers.preview.select(None);
                        }
                        readers.refresh_catalog();
                    },
                    Command::UndoClose(reply) => {
                        let result = backend.undo_close().await.map(|t| routing::qualify_target(server,t)).map_err(|error| format!("{error:#}"));
                        if result.is_ok() { readers.refresh_catalog(); }
                        if reply.send(result).is_ok() { wake(); }
                    },
                    Command::TransferWindow { source, window, destination, reply } => {
                        layout.submit(layout::Job::TransferTab { source, window, destination, reply, server:server.to_owned() });
                    },
                    Command::MoveSession { session, neighbor, after, reply } => {
                        layout.submit(layout::Job::ReorderSpace { session, neighbor, after, reply });
                    },
                    Command::ShowPanes { active, mut targets } if active == state.selected => {
                        targets.retain(|target| active.as_ref().is_some_and(|active| {
                            active.session == target.session && active != target
                        }));
                        pane_readers.set(targets, &mut state.split_panes);
                    }
                    Command::PassiveViewport { surface, target, connection, selection, change }
                        if state.connection_epoch == connection && state.selection_ack == selection => {
                        match surface {
                            PassiveTerminal::Split if state.selected.as_ref() != Some(&target) => {
                                pane_readers.viewport(&target, change);
                            }
                            PassiveTerminal::Companion if companion_target.as_ref() == Some(&target) => {
                                companion_preview.viewport(change);
                            }
                            _ => {}
                        }
                    }
                    Command::Input(target, input, epoch, requirement)
                        if state.connection_epoch == epoch && state.selected.as_ref() == Some(&target)
                            && !readers.preview.paused()
                            && state.frame.as_ref().is_none_or(|frame| !frame.paused)
                            && (!matches!(input, TerminalInput::WheelNotches { .. })
                                || state.frame.as_ref().is_some_and(|frame| frame.target == target
                                    && frame.wheel == crate::terminal_screen::WheelBehavior::Mouse))
                            && match requirement {
                                InputRequirement::Frame => state.frame.as_ref().is_some_and(|frame| frame.target == target),
                                InputRequirement::Selection(serial) => state.selection_ack == serial && state.terminal_error.is_none(),
                            } => {
                        let result = readers.preview.with_live_frames(
                            &target, deliver_input(&mut backend, &target, input, wake), |frame| {
                                tried_preview_again = false;
                                let change = set_command_frame(state, frame);
                                publish(shared, state, wake, change);
                            },
                        ).await;
                        match result {
                            Ok(true) => readers.preview.scroll_to_bottom(),
                            Ok(false) => {},
                            Err(error) if target_missing(&error) => {
                                terminal_disconnected(state, readers, &mut backend, format!("{error:#}")).await?;
                            }
                            Err(error) => return Err(error),
                        }
                    },
                    Command::Resize(target, cols, rows) if state.interactive && state.selected.as_ref() == Some(&target) => {
                        if let Err(error) = backend.resize(&target, cols, rows).await {
                            if !target_missing(&error) {
                                return Err(error);
                            }
                            terminal_disconnected(state, readers, &mut backend, format!("{error:#}")).await?;
                        }
                    },
                    Command::Layout(change, reply) => layout.submit(layout::Job::Revision(change, reply)),
                    Command::TerminalViewport { target, connection, selection, change }
                        if state.connection_epoch == connection && state.selection_ack == selection
                            && state.selected.as_ref() == Some(&target) =>
                    {
                        readers.preview.viewport(change);
                    },
                    Command::Selection(target, epoch, action)
                        if state.connection_epoch == epoch && state.selected.as_ref() == Some(&target) && state.frame.is_some() => {
                        readers.preview.selection(action);
                    },
                    Command::TerminalSearch(target, epoch, action)
                        if state.connection_epoch == epoch && state.selected.as_ref() == Some(&target) && state.frame.is_some() => {
                        readers.preview.search(action);
                    },
                    Command::Companion(target) => {
                        companion_target = target.clone();
                        state.companion = None;
                        companion_preview.select(target);
                    },
                    Command::ReviewAgent(route) => {
                        agent_controller = None;
                        state.review.agent = None;
                        state.review.agent_input_error = None;
                        agent_preview.select(route.as_ref().map(|visit| visit.target.clone()));
                        state.review.agent_route = route;
                    }
                    Command::ReviewAgentInput(visit, input)
                        if state.review.receives_agent_input(&visit) && !agent_preview.paused() => {
                        let result = agent_preview.with_live_frames(
                            &visit.target, deliver_input(&mut backend, &visit.target, input, wake), |frame| {
                                state.review.agent = Some(Ok(frame));
                                publish(shared, state, wake, Change::Full);
                            },
                        ).await;
                        match result {
                            Ok(true) => {
                                state.review.agent_input_error = None;
                                agent_preview.scroll_to_bottom();
                            }
                            Ok(false) => {},
                            Err(error) => {
                                state.review.agent_input_error = Some(format!("{error:#}"));
                                if target_missing(&error) { readers.refresh_catalog(); }
                            }
                        }
                    }
                    Command::PrepareReviewQuestion { destination, text, reply } => {
                        let suspended = match &destination {
                            ReviewQuestionDestination::Review(_) => agent_preview.paused(),
                            ReviewQuestionDestination::Terminal { .. } => readers.preview.paused(),
                        };
                        let result = if !suspended && destination.accepts(state) {
                            let paste = json!({"type": "paste", "payload": {"text": text}});
                            match backend.event(destination.target(), paste).await {
                                Ok(()) => {
                                    match destination {
                                        ReviewQuestionDestination::Review(_) => {
                                            state.review.agent_input_error = None;
                                            agent_preview.scroll_to_bottom();
                                        }
                                        ReviewQuestionDestination::Terminal { .. } => {
                                            readers.preview.scroll_to_bottom();
                                        }
                                    }
                                    Ok(())
                                }
                                Err(error) => {
                                    if target_missing(&error) { readers.refresh_catalog(); }
                                    Err("Rex could not confirm the paste. Check the agent terminal before retrying.")
                                }
                            }
                        } else {
                            Err("The agent terminal changed before the paste. Reconnect and try again.")
                        };
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    }
                    Command::ReviewAgentResize(visit, cols, rows)
                        if state.review.agent_route.as_ref() == Some(&visit) => {
                        let result = async {
                            let mut connection = match agent_controller.take() {
                                Some(connection) => connection,
                                None => Backend::connect_endpoint(endpoint).await?,
                            };
                            // Refused while another client holds the size; Review asks again later.
                            connection.request_size(&visit.target, cols, rows).await?;
                            Ok::<_, anyhow::Error>(connection)
                        }.await;
                        match result {
                            Ok(connection) => agent_controller = Some(connection),
                            Err(error) => {
                                state.review.agent_input_error = Some(format!("{error:#}"));
                                if target_missing(&error) { readers.refresh_catalog(); }
                            }
                        }
                    }
                    Command::ReviewAgentViewport(visit, change) if state.review.agent_route.as_ref() == Some(&visit) => {
                        agent_preview.viewport(change);
                    }
                    Command::ReviewAgentSelection(visit, action)
                        if state.review.agent_route.as_ref() == Some(&visit) => {
                        agent_preview.selection(action);
                    }
                    Command::ReviewAgentSearch(visit, action)
                        if state.review.agent_route.as_ref() == Some(&visit) => {
                        agent_preview.search(action);
                    }
                    Command::ReviewTuicr(target) => {
                        tuicr_controller = None;
                        state.review.tuicr_interactive = false;
                        state.review.tuicr_owns_size = false;
                        state.review.tuicr_error = None;
                        state.review.tuicr = None;
                        tuicr_target = target.clone();
                        tuicr_preview.select(target);
                        readers.refresh_catalog();
                    }
                    Command::ReviewTuicrControl { target, size: (cols, rows), take }
                        if tuicr_target.as_ref() == Some(&target) => {
                        let result = async {
                            let mut connection = match tuicr_controller.take() {
                                Some(connection) => connection,
                                None => Backend::connect_endpoint(endpoint).await?,
                            };
                            let owns_size = if take {
                                connection.take_size(&target, cols, rows).await?;
                                true
                            } else {
                                connection.request_size(&target, cols, rows).await?
                            };
                            Ok::<_, anyhow::Error>((connection, owns_size))
                        }.await;
                        match result {
                            Ok((connection, owns_size)) => {
                                tuicr_controller = Some(connection);
                                state.review.tuicr_interactive = true;
                                state.review.tuicr_owns_size = owns_size;
                                state.review.tuicr_error = None;
                            }
                            Err(error) => review_error(&mut state.review, &mut tuicr_controller, error),
                        }
                    }
                    Command::ReviewTuicrInput(target, input)
                        if tuicr_target.as_ref() == Some(&target)
                            && !tuicr_preview.paused()
                            && state.review.tuicr.as_ref().is_some_and(|v| v.as_ref().is_ok_and(|f| f.live_for(&target)))
                            && let Some(controller) = &mut tuicr_controller => {
                        let result = tuicr_preview.with_live_frames(
                            &target, deliver_input(controller, &target, input, wake), |frame| {
                                state.review.tuicr = Some(Ok(frame));
                                publish(shared, state, wake, Change::Full);
                            },
                        ).await;
                        match result {
                            Ok(true) => tuicr_preview.scroll_to_bottom(),
                            Ok(false) => {},
                            Err(error) => review_error(&mut state.review, &mut tuicr_controller, error),
                        }
                    }
                    Command::ReviewTuicrViewport(target, change)
                        if tuicr_target.as_ref() == Some(&target) => {
                        tuicr_preview.viewport(change);
                    }
                    Command::ReviewTuicrSelection(target, action)
                        if tuicr_target.as_ref() == Some(&target) => {
                        tuicr_preview.selection(action);
                    }
                    Command::ReviewTuicrSearch(target, action)
                        if tuicr_target.as_ref() == Some(&target) => {
                        tuicr_preview.search(action);
                    }
                    Command::ReviewTuicrResize(target, cols, rows)
                        if state.review.tuicr_owns_size
                            && tuicr_target.as_ref() == Some(&target) && let Some(controller) = &mut tuicr_controller => {
                        match controller.request_size(&target, cols, rows).await {
                            Ok(owns_size) => state.review.tuicr_owns_size = owns_size,
                            Err(error) => review_error(&mut state.review, &mut tuicr_controller, error),
                        }
                    }
                    Command::ReviewTuicrRelease(target)
                        if tuicr_target.as_ref() == Some(&target) => {
                        tuicr_controller = None;
                        state.review.tuicr_interactive = false;
                        state.review.tuicr_owns_size = false;
                    }
                    _ => {},
                }
            },
            changed=readers.catalog.changed()=> {
                changed.context("Agent metadata reader stopped")?;
                let update=readers.catalog.borrow_and_update().clone();
                if let Some((epoch,scope,result))=update && epoch==readers.catalog_epoch() {
                    // Alert-only samples lack window layouts and working directories.
                    // They must never replace workspace data or change terminal selection.
                    if scope == catalog::Read::Alerts {
                        #[cfg(all(target_os = "android", collie_webview))]
                        if let Ok(sessions) = result {
                            let _ = shared.lock().unwrap().alert_catalog.send(sessions);
                        }
                        continue;
                    }
                    let sessions = match result {
                        Ok(sessions) => sessions,
                        Err(error) => {
                            // The reader reconnects independently. The control loop observes its
                            // own socket failure while keeping terminal input moving.
                            state.catalog_error = Some(error);
                            publish(shared, state, wake, Change::Full);
                            continue;
                        }
                    };
                    #[cfg(all(target_os = "android", collie_webview))]
                    let _ = shared.lock().unwrap().alert_catalog.send(sessions.clone());
                    state.catalog_loaded = true;
                    state.catalog_error = None;
                    let exists = state.selected.as_ref().is_some_and(|target| selection::locate(&sessions, target).is_some());
                    if !exists {
                        backend.release().await?;
                        let origin = state.selected.as_ref().or(closed_active.as_ref());
                        state.selected = selection::replacement(&state.sessions, &sessions, origin);
                        state.frame=None;
                        state.interactive=false;
                        state.terminal_owned_elsewhere = false;
                        state.terminal_error = None;
                        tried_preview_again = false;
                        if active {readers.preview.select(state.selected.clone());}
                    } else if active && state.terminal_error.is_some() && !tried_preview_again
                        && let Some(target) = state.selected.clone()
                    {
                        tried_preview_again = true;
                        readers.preview.recover(target);
                    } else if active && readers.preview.epoch() == 0 {
                        readers.preview.select(state.selected.clone());
                    }
                    if state.sessions.as_ref() != sessions.as_ref() {
                        state.sessions = sessions;
                    }
                    state.cached_sessions = None;
                    closed_active = None;
                    if active && let Some(target) = &state.selected
                        && let Some((_, block)) = selection::locate(&state.sessions, target)
                    {
                        state.terminal_owned_elsewhere = block.owner.as_ref()
                            .is_some_and(|owner| owner != &backend.control.client_id);
                        if state.terminal_owned_elsewhere {
                            state.interactive = false;
                        }
                    }
                }
            },
            changed=readers.preview.frames.changed(), if active => {
                changed.context("Terminal screen reader stopped")?;
                let update=readers.preview.frames.borrow_and_update().clone();
                if let Some((epoch,result))=update && epoch==readers.preview.epoch() {
                    match result {
                        Ok(frame) if state.selected.as_ref() == Some(&frame.target) => {
                            tried_preview_again = false;
                            change = set_command_frame(state, frame);
                        }
                        Err(error) => terminal_disconnected(state, readers, &mut backend, error).await?,
                        _ => {},
                    }
                }
            },
            changed=agent_preview.frames.changed()=> {
                changed.context("Review agent reader stopped")?;
                let update=agent_preview.frames.borrow_and_update().clone();
                if let Some((epoch,result))=update && epoch==agent_preview.epoch() {
                    state.review.agent = Some(result);
                }
            },
            changed=companion_preview.frames.changed()=> {
                changed.context("Pinned terminal reader stopped")?;
                let update = companion_preview.frames.borrow_and_update().clone();
                if let Some((epoch, output)) = update && epoch == companion_preview.epoch()
                    && let Some(target) = &companion_target {
                    state.companion = Some(CompanionPreview { target: target.clone(), output });
                }
            },
            _=pane_changed.notified()=> {
                pane_readers.read(&mut state.split_panes);
            },
            changed=tuicr_preview.frames.changed()=> {
                changed.context("Review tuicr reader stopped")?;
                let update=tuicr_preview.frames.borrow_and_update().clone();
                if let Some((epoch,result))=update && epoch==tuicr_preview.epoch() {
                    if result.is_err() {
                        tuicr_controller = None;
                        state.review.tuicr_interactive = false;
                        state.review.tuicr_owns_size = false;
                    }
                    state.review.tuicr = Some(result);
                }
            },
        }
        backend.control.ensure_usable()?;
        publish(shared, state, wake, change);
    }
}

fn set_command_frame(state: &mut Snapshot, frame: TerminalFrame) -> Change {
    let same_grid = state.frame.as_ref().is_some_and(|old| {
        old.target == frame.target && old.columns == frame.columns
            && old.height() == frame.height() && old.paused == frame.paused
    });
    let recovering = state.terminal_error.take().is_some();
    state.frame = Some(frame);
    // First frames, sizing, and recovery affect connection details and focus
    // even when Command isn't on screen.
    if same_grid && !recovering {
        Change::TerminalOutput
    } else {
        Change::Full
    }
}

async fn open_shell(
    backend: &mut Backend,
    place: ShellPlace,
    directory: ShellDirectory,
    selected: Option<&Target>,
) -> Result<Target> {
    let anchor = match &place {
        ShellPlace::Session(session) => selected.filter(|target| &target.session == session),
        ShellPlace::Split { anchor, .. } => Some(anchor),
        ShellPlace::NewSpace(_) => None,
    };
    let verify_with = anchor.or(selected);
    let cwd = match directory {
        ShellDirectory::Inherit(fallback) => match anchor {
            Some(target) => backend
                .process_directory(target)
                .await
                .ok()
                .flatten()
                .or(fallback),
            None => fallback,
        },
        ShellDirectory::Exact { cwd, check } => {
            if verify_with.is_none()
                && let Some(path) = &cwd
            {
                check
                    .context("Connect to HQ or open a home shell to verify a folder first.")?
                    .verify(path.clone())
                    .await?;
            }
            cwd
        }
    };
    if let (Some(path), Some(target)) = (cwd.as_deref(), verify_with) {
        backend.verify_directory(target, path).await?;
    }
    match place {
        ShellPlace::NewSpace(label) => {
            backend
                .create_session_in(label.as_deref(), cwd.as_deref())
                .await
        }
        ShellPlace::Session(session) => backend.new_terminal_in(&session, cwd.as_deref()).await,
        ShellPlace::Split { anchor, axis } => {
            backend.split_terminal(&anchor, axis, cwd.as_deref()).await
        }
    }
}

fn finish_shell(
    readers: &Readers,
    wake: &Wake,
    reply: oneshot::Sender<Result<Target, String>>,
    result: Result<Target, String>,
) {
    if result.is_ok() {
        readers.refresh_catalog();
    }
    if reply.send(result).is_ok() {
        wake();
    }
}

async fn deliver_input(
    backend: &mut Backend,
    target: &Target,
    input: TerminalInput,
    wake: &Wake,
) -> Result<bool> {
    match input {
        TerminalInput::Event(event) => backend.event(target, event).await.map(|_| true),
        TerminalInput::Submit(text, reply) => {
            let result = async {
                if !text.is_empty() {
                    backend
                        .event(target, json!({"type": "paste", "payload": {"text": text}}))
                        .await?;
                }
                backend
                    .event(
                        target,
                        json!({
                            "type": "key", "payload": {
                                "key": "enter", "mods": "", "consumed_mods": "", "text": "\r",
                                "unshifted_codepoint": 13, "composing": false, "action": "press"
                            }
                        }),
                    )
                    .await
            }
            .await;
            if reply.send(result.is_ok()).is_ok() {
                wake();
            }
            result.map(|_| true)
        }
        TerminalInput::Clipboard(reply) => {
            let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), reply).await else {
                return Ok(false);
            };
            backend.event(target, event).await.map(|_| true)
        }
        TerminalInput::WheelNotches { cell, lines } => {
            if lines == 0 {
                return Ok(false);
            }
            backend
                .wheel_notches(target, cell, lines)
                .await
                .map(|_| true)
        }
        TerminalInput::ScrollKeys {
            lines,
            application_cursor,
        } => {
            backend.attach(&target.session).await?;
            let key = match (lines.is_negative(), application_cursor) {
                (true, false) => "\x1b[A",
                (false, false) => "\x1b[B",
                (true, true) => "\x1bOA",
                (false, true) => "\x1bOB",
            };
            backend
                .terminal_call(
                    target,
                    "write",
                    json!({
                        "data": key.repeat(lines.unsigned_abs().min(crate::backend::MAX_SCROLL_BATCH))
                    }),
                )
                .await
                .map(|_| true)
        }
    }
}

async fn terminal_disconnected(
    state: &mut Snapshot,
    readers: &Readers,
    backend: &mut Backend,
    message: String,
) -> Result<()> {
    // The PTY data stream can end before the next catalog reports a closed block.
    // Preserve the control connection and reconcile through Rex.
    backend.release().await?;
    state.frame = None;
    state.interactive = false;
    state.terminal_owned_elsewhere = false;
    state.terminal_error = Some(message);
    readers.preview.select(None);
    readers.refresh_catalog();
    Ok(())
}

fn review_error(
    review: &mut ReviewPreviews,
    controller: &mut Option<Backend>,
    error: anyhow::Error,
) {
    *controller = None;
    review.tuicr_interactive = false;
    review.tuicr_owns_size = false;
    review.tuicr_error = Some(format!("tuicr control stopped. {error:#}"));
}

#[cfg(test)]
#[tokio::test]
async fn foreground_wakes_offline_servers_without_saving_retries() {
    let resume = Notify::new();
    let wake: Wake = Arc::new(|| {});
    let (tx, mut rx) = mpsc::channel(1);
    let (_second, mut other) = mpsc::channel(1);
    let delay = Duration::from_secs(12);
    let first = wait_to_reconnect(&mut rx, delay, &wake, resume.notified());
    let second = wait_to_reconnect(&mut other, delay, &wake, resume.notified());
    tokio::pin!(first, second);
    let soon = Duration::from_millis(80);
    assert!(
        tokio::time::timeout(soon, async {
            tokio::select! { _ = &mut first => (), _ = &mut second => () }
        })
        .await
        .is_err()
    );
    resume.notify_waiters();
    let result = tokio::time::timeout(soon, async { tokio::join!(first, second) }).await;
    assert_eq!(
        result.expect("still waiting for background backoff"),
        (Some(true), Some(true))
    );

    let (manual, mut next) = mpsc::channel(1);
    let retry = wait_to_reconnect(&mut next, delay, &wake, resume.notified());
    tokio::pin!(retry);
    assert!(tokio::time::timeout(soon, &mut retry).await.is_err());
    manual
        .send(Envelope {
            epoch: 1,
            command: Command::Reconnect,
        })
        .await
        .unwrap();
    assert_eq!(retry.await, Some(true));
    drop(tx);
}
