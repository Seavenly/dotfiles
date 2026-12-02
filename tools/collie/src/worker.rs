use crate::{
    backend::{Axis, Backend, LabelTarget, PanePlacement, Session, SplitBoundary, Target},
    hq::FolderCheck,
    protocol::target_missing,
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
mod panes;
mod readers;
mod selection;
use readers::{PreviewReader, Readers};

type Wake = Arc<dyn Fn() + Send + Sync>;
pub const MAX_PASSIVE_PANES: usize = 7;

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Connecting,
    Online(String),
    Offline(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub connection: Connection,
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
                    .is_ok_and(|frame| frame.target == route.target)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewAgentRoute {
    pub target: Target,
    pub serial: u64,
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
    Select(Target, u64),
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
    MoveWindow {
        session: String,
        window: String,
        before: Option<String>,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    Input(Target, TerminalInput, u64, InputRequirement),
    Resize(Target, u16, u16),
    ResizeSplit {
        boundary: SplitBoundary,
        ratio: f32,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    ResizeFloating {
        session: String,
        window: String,
        layer: String,
        previous: [f32; 4],
        bounds: [f32; 4],
        reply: oneshot::Sender<Result<u64, String>>,
    },
    SetFloatingMinimized {
        session: String,
        layer: String,
        minimized: bool,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    MovePane {
        target: Target,
        window: String,
        placement: PanePlacement,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    SwapPanes {
        target: Target,
        window: String,
        other: String,
        reply: oneshot::Sender<Result<u64, String>>,
    },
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
        route: ReviewAgentRoute,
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
    Clipboard(oneshot::Receiver<serde_json::Value>),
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

pub struct Worker {
    tx: mpsc::Sender<Envelope>,
    shared: Arc<Mutex<(u64, Snapshot)>>,
}

struct Envelope {
    epoch: u64,
    command: Command,
}

pub struct ReservedCommand {
    epoch: u64,
    slot: mpsc::OwnedPermit<Envelope>,
}

impl ReservedCommand {
    pub fn send(self, command: Command) {
        self.slot.send(Envelope {
            epoch: self.epoch,
            command,
        });
    }
}

impl Worker {
    pub fn start(socket: String, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::start_for(socket, None, wake)
    }

    pub fn start_for(
        socket: String,
        selected: Option<Target>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel(64);
        let shared = Arc::new(Mutex::new((0, Snapshot::default())));
        let output = shared.clone();
        std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => tokio::task::LocalSet::new()
                    .block_on(&rt, run(socket, rx, output, Arc::new(wake), selected)),
                Err(e) => {
                    let mut value = output.lock().unwrap();
                    value.0 += 1;
                    value.1.connection = Connection::Offline(e.to_string());
                    drop(value);
                    wake();
                }
            }
        });
        Self { tx, shared }
    }
    pub fn send(&self, command: Command) -> Result<()> {
        let epoch = self.shared.lock().unwrap().1.connection_epoch;
        self.send_for(epoch, command)
    }

    pub fn send_for(&self, epoch: u64, command: Command) -> Result<()> {
        self.tx
            .try_send(Envelope { epoch, command })
            .map_err(|e| anyhow::anyhow!("Action was not sent: {e}"))
    }

    pub fn reserve_for(&self, epoch: u64) -> Option<ReservedCommand> {
        let slot = self.tx.clone().try_reserve_owned().ok()?;
        Some(ReservedCommand { epoch, slot })
    }

    pub fn accepting_commands(&self) -> bool {
        !self.tx.is_closed()
    }

    pub fn snapshot(&self, last: u64) -> Option<(u64, Snapshot)> {
        let value = self.shared.lock().unwrap();
        (value.0 != last).then(|| value.clone())
    }
}

fn publish(shared: &Mutex<(u64, Snapshot)>, snapshot: &Snapshot, wake: &Wake) {
    let mut value = shared.lock().unwrap();
    if value.1 == *snapshot {
        return;
    }
    value.0 += 1;
    value.1 = snapshot.clone();
    drop(value);
    wake();
}

async fn run(
    socket: String,
    mut rx: mpsc::Receiver<Envelope>,
    shared: Arc<Mutex<(u64, Snapshot)>>,
    wake: Wake,
    mut selected: Option<Target>,
) {
    let mut connection_epoch = 0u64;
    let first_retry = Duration::from_millis(450);
    let mut retry = first_retry;
    let mut cached_sessions = None;
    loop {
        connection_epoch = connection_epoch.wrapping_add(1);
        let mut snapshot = Snapshot {
            selected,
            connection_epoch,
            cached_sessions,
            ..Snapshot::default()
        };
        publish(&shared, &snapshot, &wake);
        let started = tokio::time::Instant::now();
        let result = connected(&socket, &mut rx, &mut snapshot, &shared, &wake).await;
        selected = snapshot.selected.clone();
        cached_sessions = if snapshot.sessions.is_empty() {
            snapshot.cached_sessions.clone()
        } else {
            Some(Arc::clone(&snapshot.sessions))
        };
        match result {
            Ok(false) => return, // UI gone; dropping the connection releases ownership, never closes sessions.
            Ok(true) => retry = first_retry,
            Err(e) => {
                snapshot.connection = Connection::Offline(format!("{e:#}"));
                snapshot.interactive = false;
                snapshot.terminal_owned_elsewhere = false;
                snapshot.frame = None;
                snapshot.companion = None;
                snapshot.split_panes.clear();
                snapshot.review = ReviewPreviews::default();
                // No automatic replay of input or mutations after an uncertain result.
                while rx.try_recv().is_ok() {}
                publish(&shared, &snapshot, &wake);
                if started.elapsed() >= Duration::from_secs(15) {
                    retry = first_retry;
                }
                match wait_to_reconnect(&mut rx, retry, &wake).await {
                    Some(true) => retry = first_retry,
                    Some(false) => retry = (retry * 2).min(Duration::from_secs(12)),
                    None => return,
                }
            }
        }
    }
}

async fn wait_to_reconnect(
    rx: &mut mpsc::Receiver<Envelope>,
    delay: Duration,
    wake: &Wake,
) -> Option<bool> {
    let delay = tokio::time::sleep(delay);
    tokio::pin!(delay);
    loop {
        tokio::select! {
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

enum FinishedLayout {
    Split {
        reply: oneshot::Sender<Result<Target, String>>,
        result: Result<Target, String>,
    },
    LayerState {
        reply: oneshot::Sender<Result<u64, String>>,
        result: Result<u64, String>,
    },
}

async fn connected(
    socket: &str,
    rx: &mut mpsc::Receiver<Envelope>,
    state: &mut Snapshot,
    shared: &Mutex<(u64, Snapshot)>,
    wake: &Wake,
) -> Result<bool> {
    let mut backend = Backend::connect(socket).await?;
    state.connection = Connection::Online(backend.control.version.clone());
    state.native_window_ops = backend.control.api_revision >= 24;
    let mut readers = Readers::start(socket, wake.clone());
    // The saved address can be verified by its stream while the independent
    // catalog reader loads all spaces and terminal metadata.
    if state.selected.is_some() {
        readers.preview.select(state.selected.clone());
    }
    let mut agent_preview = PreviewReader::start(socket, wake.clone());
    let mut tuicr_preview = PreviewReader::start(socket, wake.clone());
    let mut companion_preview = PreviewReader::start(socket, wake.clone());
    let mut companion_target = None;
    let pane_changed = Arc::new(Notify::new());
    let mut pane_readers = panes::PaneReaders::new(socket, pane_changed.clone());
    let mut tuicr_target = None;
    let mut tuicr_controller = None::<Backend>;
    // Its own connection, so sizing the review agent never releases the Command terminal.
    let mut agent_controller = None::<Backend>;
    let mut tried_preview_again = false;
    let mut closed_active = None;
    let mut layout_commands = JoinSet::new();
    loop {
        tokio::select! {
            result = backend.control.service_idle() => {
                result.context("Rex control transport interrupted")?;
            }
            completed = layout_commands.join_next(), if !layout_commands.is_empty() => {
                match completed {
                    Some(Ok(FinishedLayout::Split { reply, result })) => {
                        finish_shell(&readers, wake, reply, result);
                    }
                    Some(Ok(FinishedLayout::LayerState { reply, result })) => {
                        readers.refresh_catalog();
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    }
                    _ => wake(),
                }
            }
            command = rx.recv() => {
                let Some(Envelope { epoch, command }) = command else { return Ok(false) };
                if epoch != state.connection_epoch && !matches!(command, Command::Reconnect) {
                    if let Command::PrepareReviewQuestion { reply, .. } = command
                        && reply.send(Err("Rex reconnected before sending the question. Try again.")).is_ok()
                    {
                        wake();
                    }
                    continue;
                }
                match command {
                    Command::Reconnect => return Ok(true),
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
                                terminal_disconnected(state, &readers, &mut backend, format!("{error:#}")).await?;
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
                                terminal_disconnected(state, &readers, &mut backend, format!("{error:#}")).await?;
                            }
                            Err(error) => return Err(error),
                        }
                    },
                    Command::CreateShell { place, directory, epoch, reply } => {
                        if state.connection_epoch != epoch {
                            finish_shell(&readers, wake, reply,
                                Err("The Rex connection changed. Try opening the shell again.".into()));
                        } else if matches!(place, ShellPlace::Split { .. }) {
                            // Keep a delayed split response off the active terminal's input connection.
                            let socket = socket.to_owned();
                            layout_commands.spawn(async move {
                                let result = async {
                                    let mut client = Backend::connect(&socket).await?;
                                    open_shell(&mut client, place, directory, None).await
                                }.await.map_err(|error| format!("{error:#}"));
                                FinishedLayout::Split { reply, result }
                            });
                        } else {
                            let result = open_shell(&mut backend, place, directory, state.selected.as_ref())
                                .await.map_err(|error| format!("{error:#}"));
                            finish_shell(&readers, wake, reply, result);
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
                        let result = backend.undo_close().await.map_err(|error| format!("{error:#}"));
                        if result.is_ok() { readers.refresh_catalog(); }
                        if reply.send(result).is_ok() { wake(); }
                    },
                    Command::TransferWindow { source, window, destination, reply } => {
                        let result = backend.transfer_window(&source, &window, destination)
                            .await.map_err(|error| format!("{error:#}"));
                        if result.is_ok() { readers.refresh_catalog(); }
                        if reply.send(result).is_ok() { wake(); }
                    },
                    Command::MoveSession { session, neighbor, after, reply } => {
                        let result = backend.move_session(&session, &neighbor, after)
                            .await.map_err(|error| format!("{error:#}"));
                        if result.is_ok() { readers.refresh_catalog(); }
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    },
                    Command::MoveWindow { session, window, before, reply } => {
                        let result = backend.move_window(&session, &window, before.as_deref())
                            .await.map_err(|error| format!("{error:#}"));
                        if result.is_ok() { readers.refresh_catalog(); }
                        if reply.send(result).is_ok() { wake(); }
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
                            && match requirement {
                                InputRequirement::Frame => state.frame.as_ref().is_some_and(|frame| frame.target == target),
                                InputRequirement::Selection(serial) => state.selection_ack == serial && state.terminal_error.is_none(),
                            } => {
                        let result = deliver_input(&mut backend, &target, input).await;
                        match result {
                            Ok(true) => readers.preview.scroll_to_bottom(),
                            Ok(false) => {},
                            Err(error) if target_missing(&error) => {
                                terminal_disconnected(state, &readers, &mut backend, format!("{error:#}")).await?;
                            }
                            Err(error) => return Err(error),
                        }
                    },
                    Command::Resize(target, cols, rows) if state.interactive && state.selected.as_ref() == Some(&target) => {
                        if let Err(error) = backend.resize(&target, cols, rows).await {
                            if !target_missing(&error) {
                                return Err(error);
                            }
                            terminal_disconnected(state, &readers, &mut backend, format!("{error:#}")).await?;
                        }
                    },
                    Command::ResizeSplit { boundary, ratio, reply } => {
                        let result = backend.resize_split(&boundary, ratio).await.map_err(|error| format!("{error:#}"));
                        readers.refresh_catalog();
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    },
                    Command::ResizeFloating { session, window, layer, previous, bounds, reply } => {
                        let result = backend.resize_floating(&session, &window, &layer, previous, bounds)
                            .await.map_err(|error| format!("{error:#}"));
                        readers.refresh_catalog();
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    },
                    Command::SetFloatingMinimized { session, layer, minimized, reply } => {
                        // A restore can finish while the user keeps typing in the original pane.
                        let socket = socket.to_owned();
                        layout_commands.spawn(async move {
                            let result = async {
                                let mut client = Backend::connect(&socket).await?;
                                client.set_floating_minimized(&session, &layer, minimized).await
                            }.await.map_err(|error| format!("{error:#}"));
                            FinishedLayout::LayerState { reply, result }
                        });
                    },
                    Command::MovePane { target, window, placement, reply } => {
                        let result = backend.move_pane(&target, &window, placement)
                            .await.map_err(|error| format!("{error:#}"));
                        readers.refresh_catalog();
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    },
                    Command::SwapPanes { target, window, other, reply } => {
                        let result = backend.swap_panes(&target, &window, &other)
                            .await.map_err(|error| format!("{error:#}"));
                        readers.refresh_catalog();
                        if reply.send(result).is_ok() {
                            wake();
                        }
                    },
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
                        if state.review.receives_agent_input(&visit) => {
                        match deliver_input(&mut backend, &visit.target, input).await {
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
                    Command::PrepareReviewQuestion { route, text, reply } => {
                        let result = if state.review.receives_agent_input(&route) {
                            let paste = json!({"type": "paste", "payload": {"text": text}});
                            match backend.event(&route.target, paste).await {
                                Ok(()) => {
                                    state.review.agent_input_error = None;
                                    agent_preview.scroll_to_bottom();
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
                                None => Backend::connect(socket).await?,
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
                                None => Backend::connect(socket).await?,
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
                            && let Some(controller) = &mut tuicr_controller => {
                        match deliver_input(controller, &target, input).await {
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
                if let Some((epoch,result))=update && epoch==readers.catalog_epoch() {
                    let sessions = match result {
                        Ok(sessions) => sessions,
                        Err(error) => {
                            // A failed read gets a new socket. Keep the terminal and its
                            // ownership as long as the ordered control connection still answers.
                            backend.control.call("server.version", json!({})).await
                                .context("Rex control stopped responding while the session catalog was unavailable")?;
                            state.catalog_error = Some(error);
                            publish(shared, state, wake);
                            continue;
                        }
                    };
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
                        readers.preview.select(state.selected.clone());
                    } else if state.terminal_error.is_some() && !tried_preview_again {
                        tried_preview_again = true;
                        readers.preview.select(state.selected.clone());
                    } else if readers.preview.epoch() == 0 {
                        readers.preview.select(state.selected.clone());
                    }
                    if state.sessions.as_ref() != sessions.as_ref() {
                        state.sessions = sessions;
                    }
                    state.cached_sessions = None;
                    closed_active = None;
                    if let Some(target) = &state.selected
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
            changed=readers.preview.frames.changed()=> {
                changed.context("Terminal screen reader stopped")?;
                let update=readers.preview.frames.borrow_and_update().clone();
                if let Some((epoch,result))=update && epoch==readers.preview.epoch() {
                    match result {
                        Ok(frame) if state.selected.as_ref() == Some(&frame.target) => {
                            state.frame = Some(frame);
                            state.terminal_error = None;
                            tried_preview_again = false;
                        }
                        Err(error) => terminal_disconnected(state, &readers, &mut backend, error).await?,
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
        publish(shared, state, wake);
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
) -> Result<bool> {
    match input {
        TerminalInput::Event(event) => backend.event(target, event).await.map(|_| true),
        TerminalInput::Clipboard(reply) => {
            let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), reply).await else {
                return Ok(false);
            };
            backend.event(target, event).await.map(|_| true)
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
                        "data": key.repeat(lines.unsigned_abs().min(24))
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
