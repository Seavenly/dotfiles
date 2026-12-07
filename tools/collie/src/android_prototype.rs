//! Collie's phone prototype. The mounted session and all terminal state live on Rex.

use crate::{
    android_ssh::{self, Identity, SshProfile},
    backend::{Backend, Session, Target},
    terminal_screen::{TerminalFrame, TerminalScreen},
    terminal_stream::TerminalStream,
};
use anyhow::{Context, Result};
use rune::{
    App, AppSpec, Color, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, Waker, col, row, text,
    text_input, tok::TextStyle,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};

#[allow(dead_code)]
#[path = "theme.rs"]
mod theme;
use theme::{Role, Theme};

const TITLE: TextStyle = TextStyle::new(21.0, 650.0);
const BODY: TextStyle = TextStyle::new(14.0, 450.0);
const LABEL: TextStyle = TextStyle::new(12.0, 550.0);
const MONO: TextStyle = TextStyle::new(12.0, 400.0).mono().lh(15.0);
const SCREEN: &str = "mobile-terminal-screen";

#[derive(Clone)]
struct Connection {
    profile: SshProfile,
    identity: Identity,
}

#[derive(Clone)]
struct Visit {
    id: u64,
    connection: Arc<Connection>,
    target: Option<Target>,
}

#[derive(Clone, Default)]
struct Update {
    id: u64,
    status: Status,
    sessions: Option<Arc<[Session]>>,
    frame: Option<TerminalFrame>,
    epoch: Option<u64>,
    detail: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Connecting,
    Connected,
    Reconnecting,
    Offline,
}

enum Input {
    Send(String),
    Key(&'static str, &'static str, &'static str, u32),
    History(Option<isize>),
}

struct Request {
    epoch: u64,
    input: Input,
}

struct Worker {
    visits: watch::Sender<Option<Visit>>,
    inputs: mpsc::Sender<Request>,
    updates: watch::Receiver<Update>,
}

struct State {
    worker: Option<Worker>,
    identity: Option<Identity>,
    public_key: String,
    host: TextEdit,
    port: TextEdit,
    user: TextEdit,
    socket: TextEdit,
    fingerprint: TextEdit,
    composer: TextEdit,
    connection: Option<Arc<Connection>>,
    visit_id: u64,
    current: Option<Target>,
    current_title: String,
    sessions: Arc<[Session]>,
    catalog_loaded: bool,
    update: Update,
    notice: String,
}

impl State {
    fn new() -> Self {
        Self {
            worker: None,
            identity: None,
            public_key: String::new(),
            host: TextEdit::new(""),
            port: TextEdit::new("22"),
            user: TextEdit::new(""),
            socket: TextEdit::new(""),
            fingerprint: TextEdit::new(""),
            composer: TextEdit::new(""),
            connection: None,
            visit_id: 0,
            current: None,
            current_title: String::new(),
            sessions: Arc::from([]),
            catalog_loaded: false,
            update: Update::default(),
            notice: String::new(),
        }
    }

    fn connect(&mut self) {
        let profile = (|| -> Result<SshProfile> {
            let required = |field: &TextEdit, name: &str| -> Result<String> {
                let value = field.text.trim();
                anyhow::ensure!(!value.is_empty(), "Enter the {name}.");
                Ok(value.to_owned())
            };
            let host = required(&self.host, "NetBird host")?;
            let port = self
                .port
                .text
                .trim()
                .parse::<u16>()
                .context("Enter a valid SSH port.")?;
            anyhow::ensure!(port != 0, "Enter a valid SSH port.");
            let user = required(&self.user, "SSH user")?;
            let socket = required(&self.socket, "Rex socket path")?;
            anyhow::ensure!(socket.starts_with('/'), "Use an absolute Rex socket path.");
            let fingerprint = required(&self.fingerprint, "SSH host fingerprint")?;
            anyhow::ensure!(
                fingerprint.starts_with("SHA256:"),
                "Use the server's SHA256 host fingerprint."
            );
            Ok(SshProfile {
                host,
                port,
                user,
                socket,
                fingerprint,
            })
        })();
        match (profile, self.identity.clone()) {
            (Ok(profile), Some(identity)) => {
                self.connection = Some(Arc::new(Connection { profile, identity }));
                self.open(None, String::new());
            }
            (Err(error), _) => self.notice = error.to_string(),
            _ => self.notice = "The phone's SSH key is unavailable.".into(),
        }
    }

    fn open(&mut self, target: Option<Target>, title: String) {
        let (Some(worker), Some(connection)) = (&self.worker, &self.connection) else {
            return;
        };
        self.visit_id = self.visit_id.wrapping_add(1);
        self.update = Update {
            id: self.visit_id,
            ..Update::default()
        };
        self.current = target.clone();
        self.current_title = title;
        self.composer.replace_text("");
        self.notice.clear();
        worker.visits.send_replace(Some(Visit {
            id: self.visit_id,
            connection: connection.clone(),
            target,
        }));
    }

    fn disconnect(&mut self) {
        if let Some(worker) = &self.worker {
            worker.visits.send_replace(None);
        }
        self.visit_id = self.visit_id.wrapping_add(1);
        self.connection = None;
        self.current = None;
        self.sessions = Arc::from([]);
        self.catalog_loaded = false;
        self.notice.clear();
    }

    fn back(&mut self) -> bool {
        if self.current.is_some() {
            self.open(None, String::new());
            true
        } else if self.connection.is_some() {
            self.disconnect();
            true
        } else {
            false
        }
    }

    fn request(&mut self, input: Input) -> bool {
        let (Some(worker), Some(epoch)) = (&self.worker, self.update.epoch) else {
            return false;
        };
        if worker.inputs.try_send(Request { epoch, input }).is_ok() {
            self.notice.clear();
            true
        } else {
            self.notice = "Terminal busy. Try again.".into();
            false
        }
    }

    fn send(&mut self) {
        if !self.composer.text.is_empty() && self.request(Input::Send(self.composer.text.clone())) {
            self.composer.replace_text("");
        }
    }

    fn enter(&mut self) {
        self.request(Input::Key("enter", "", "\r", 13));
    }

    fn reconnect(&mut self) {
        let draft = self.composer.text.clone();
        self.open(self.current.clone(), self.current_title.clone());
        self.composer.replace_text(draft);
    }
}

fn setup(state: &mut State, wake: Waker) {
    match Identity::generate().and_then(|key| Ok((key.public_key()?, key))) {
        Ok((public_key, key)) => {
            state.public_key = public_key;
            state.identity = Some(key);
        }
        Err(error) => state.notice = format!("Could not create the phone's SSH key. {error:#}"),
    }
    let (visits, want) = watch::channel(None);
    let (inputs, queue) = mpsc::channel(32);
    let (publish, updates) = watch::channel(Update::default());
    let result = std::thread::Builder::new()
        .name("collie-phone-rex".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    publish.send_modify(|update| {
                        update.status = Status::Offline;
                        update.detail = format!("Could not start network worker. {error}");
                    });
                    wake();
                    return;
                }
            };
            runtime.block_on(work(want, queue, publish, wake));
        });
    match result {
        Ok(_) => {
            state.worker = Some(Worker {
                visits,
                inputs,
                updates,
            })
        }
        Err(error) => state.notice = format!("Could not start network worker. {error}"),
    }
}

fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    let Some(worker) = &mut state.worker else {
        return false;
    };
    if !matches!(worker.updates.has_changed(), Ok(true)) {
        return false;
    }
    let update = worker.updates.borrow_and_update().clone();
    if update.id != state.visit_id || state.connection.is_none() {
        return false;
    }
    if let Some(sessions) = &update.sessions {
        state.sessions = sessions.clone();
        state.catalog_loaded = true;
    }
    if (state.update.frame.is_none() && update.frame.is_some())
        || (state
            .update
            .frame
            .as_ref()
            .is_some_and(|frame| frame.reading_history)
            && update
                .frame
                .as_ref()
                .is_some_and(|frame| !frame.reading_history))
    {
        tx.scroll_to_bottom_instant(SCREEN);
    }
    state.update = update;
    true
}

async fn work(
    mut wanted: watch::Receiver<Option<Visit>>,
    mut queue: mpsc::Receiver<Request>,
    publish: watch::Sender<Update>,
    wake: Waker,
) {
    let report = |update| {
        publish.send_replace(update);
        wake();
    };
    let mut epoch = 0_u64;
    loop {
        let visit = wanted.borrow_and_update().clone();
        if let Some(visit) = visit {
            tokio::select! {
                biased;
                changed = wanted.changed() => if changed.is_err() { return; },
                () = run_visit(&visit, &mut queue, &mut epoch, &report) => {
                    if wanted.changed().await.is_err() { return; }
                }
            }
        } else if wanted.changed().await.is_err() {
            return;
        }
    }
}

async fn run_visit(
    visit: &Visit,
    queue: &mut mpsc::Receiver<Request>,
    epoch: &mut u64,
    report: &impl Fn(Update),
) {
    let mut update = Update {
        id: visit.id,
        ..Update::default()
    };
    let mut was_connected = false;
    let mut delay = Duration::from_secs(1);
    report(update.clone());
    loop {
        let error = match run_connection(visit, queue, epoch, &mut update, report).await {
            Ok(()) => return,
            Err(error) => error,
        };
        was_connected |= update.status == Status::Connected;
        update.epoch = None;
        update.status = if was_connected {
            Status::Reconnecting
        } else {
            Status::Offline
        };
        update.detail = format!("{error:#}");
        report(update.clone());
        if !was_connected {
            return;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(8));
    }
}

async fn run_connection(
    visit: &Visit,
    queue: &mut mpsc::Receiver<Request>,
    epoch: &mut u64,
    update: &mut Update,
    report: &impl Fn(Update),
) -> Result<()> {
    let endpoint =
        android_ssh::connect(&visit.connection.profile, &visit.connection.identity).await?;
    let mut backend = Backend::connect_endpoint(&endpoint).await?;
    let Some(target) = &visit.target else {
        let mut refresh = tokio::time::interval(Duration::from_secs(5));
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            refresh.tick().await;
            let sessions = backend.catalog().await?;
            if update.status != Status::Connected
                || update.sessions.as_deref() != Some(sessions.as_slice())
            {
                update.status = Status::Connected;
                update.detail.clear();
                update.sessions = Some(sessions.into());
                report(update.clone());
            }
        }
    };
    let mut stream = TerminalStream::connect_endpoint(&endpoint, &mut backend, target).await?;
    let mut screen = TerminalScreen::restore(stream.initial_snapshot().await?, stream.nonce)?;
    *epoch = epoch.wrapping_add(1);
    update.epoch = Some(*epoch);
    update.frame = Some(screen.frame(target)?);
    update.status = Status::Connected;
    update.detail.clear();
    report(update.clone());
    let mut draw = tokio::time::interval(Duration::from_millis(33));
    draw.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = false;
    loop {
        tokio::select! {
            _ = draw.tick(), if dirty => {
                let frame = screen.frame(target)?;
                if update.frame.as_ref() != Some(&frame) {
                    update.frame = Some(frame);
                    report(update.clone());
                }
                dirty = false;
            }
            request = queue.recv() => {
                let Some(request) = request else { return Ok(()); };
                if request.epoch != *epoch {
                    continue;
                }
                match request.input {
                    Input::History(lines) => {
                        if let Some(lines) = lines {
                            screen.scroll(lines);
                        } else {
                            screen.scroll_to_bottom();
                        }
                        dirty = true;
                    }
                    input => {
                        screen.scroll_to_bottom();
                        dirty = true;
                        if let Err(error) = deliver(&mut backend, target, input).await {
                            return Err(error.context("Input failed. Check the terminal before sending again."));
                        }
                    }
                }
            }
            bytes = stream.read() => {
                screen.feed(&bytes?)?;
                dirty = true;
            }
        }
    }
}

async fn deliver(backend: &mut Backend, target: &Target, input: Input) -> Result<()> {
    let key = |key, mods, text, base| {
        json!({"type":"key","payload":{
            "key":key,"mods":mods,"consumed_mods":"","text":text,
            "unshifted_codepoint":base,"composing":false,"action":"press",
        }})
    };
    let event: Value = match input {
        Input::Send(text) => {
            backend
                .event(target, json!({"type":"paste","payload":{"text":text}}))
                .await?;
            key("enter", "", "\r", 13)
        }
        Input::Key(name, mods, text, base) => key(name, mods, text, base),
        Input::History(_) => return Ok(()),
    };
    backend.event(target, event).await
}

fn color(role: Role) -> Color {
    rune::color::hex(role.in_theme(Theme::Moon)).expect("Collie theme color")
}

fn copy(text_value: impl Into<String>, style: TextStyle, role: Role) -> El {
    text(text_value).font(style).color(color(role))
}

fn button(label: &str, primary: bool, enabled: bool) -> El {
    let background = if primary && enabled {
        theme::LINK
    } else {
        theme::CHROME
    };
    let foreground = if !enabled {
        theme::MUTED
    } else if primary {
        theme::FIELD
    } else {
        theme::TEXT
    };
    row()
        .role("button")
        .label(label)
        .focusable(enabled)
        .disabled(!enabled)
        .h(44.0)
        .px(12.0)
        .radius(6.0)
        .center()
        .fill(color(background))
        .child(copy(label, LABEL, foreground))
}

fn field(
    state: &State,
    key: &'static str,
    label: &'static str,
    placeholder: &'static str,
    get: impl Fn(&State) -> &TextEdit,
    edit: impl Fn(&mut State) -> &mut TextEdit + 'static,
) -> El {
    col()
        .key(key)
        .gap(5.0)
        .min_w(0.0)
        .grow(1.0)
        .child(copy(label, LABEL, theme::MUTED))
        .child(
            text_input(get(state), BODY)
                .key(format!("{key}-input"))
                .label(label)
                .single_line()
                .placeholder(placeholder, color(theme::MUTED))
                .color(color(theme::TEXT))
                .w_full()
                .h(44.0)
                .px(11.0)
                .radius(6.0)
                .fill(color(theme::FIELD))
                .on_edit(edit),
        )
}

fn setup_view(s: &State) -> El {
    col()
        .key("mobile-setup")
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .gap(14.0)
                .w_full()
                .child(copy("Connect to Rex", TITLE, theme::TEXT))
                .child(
                    copy(
                        "Connect NetBird on this phone, then enter your Rex server’s SSH details.",
                        BODY,
                        theme::MUTED,
                    )
                    .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(8.0)
                        .child(field(
                            s,
                            "host",
                            "NetBird host",
                            "Peer name or IP",
                            |s| &s.host,
                            |s| &mut s.host,
                        ))
                        .child(
                            field(s, "port", "Port", "22", |s| &s.port, |s| &mut s.port)
                                .grow(0.0)
                                .shrink_by(0.0)
                                .min_w(68.0)
                                .w(68.0),
                        ),
                )
                .child(field(
                    s,
                    "user",
                    "SSH user",
                    "Server account",
                    |s| &s.user,
                    |s| &mut s.user,
                ))
                .child(field(
                    s,
                    "socket",
                    "Rex socket",
                    "/absolute/path/to/server.sock",
                    |s| &s.socket,
                    |s| &mut s.socket,
                ))
                .child(field(
                    s,
                    "fingerprint",
                    "Ed25519 host fingerprint",
                    "SHA256:…",
                    |s| &s.fingerprint,
                    |s| &mut s.fingerprint,
                ))
                .child(
                    col()
                        .key("key-info")
                        .gap(6.0)
                        .child(
                            button(
                                "Copy phone’s SSH public key",
                                false,
                                !s.public_key.is_empty(),
                            )
                            .key("mobile-copy-key")
                            .on_press_tx(|s: &mut State, tx| {
                                if !s.public_key.is_empty() {
                                    tx.copy(s.public_key.clone());
                                    s.notice = "Public key copied.".into();
                                }
                            }),
                        )
                        .child(
                            copy(
                                "Add this public key to your server account’s authorized_keys.",
                                LABEL,
                                theme::MUTED,
                            )
                            .wrap(),
                        ),
                )
                .child(
                    button("Connect", true, s.identity.is_some())
                        .key("mobile-connect")
                        .on_press(State::connect),
                )
                .child(
                    copy(&s.notice, LABEL, theme::TEXT)
                        .key("mobile-setup-notice")
                        .wrap(),
                ),
        )
}

fn catalog_view(s: &State) -> El {
    let mut content = col().key("mobile-catalog-content").w_full().gap(12.0);
    let mut any = false;
    for session in &*s.sessions {
        let mut group = col().key(session.session_id.clone()).w_full().gap(4.0);
        let mut terminals = session
            .blocks
            .iter()
            .filter(|block| block.terminal())
            .peekable();
        if terminals.peek().is_none() {
            continue;
        }
        any = true;
        let session_label = if session.label.is_empty() {
            "Rex session"
        } else {
            &session.label
        };
        group = group.child(
            copy(session_label, LABEL, theme::MUTED)
                .key("session-name")
                .truncate(),
        );
        for block in terminals {
            let name = if block.display_name().is_empty() {
                "Terminal"
            } else {
                block.display_name()
            };
            let target = Target {
                session: session.session_id.clone(),
                block: block.block_id.clone(),
            };
            let mut kind = "";
            for status in &block.statuses {
                let app = status.application().to_ascii_lowercase();
                if app.contains("claude") {
                    kind = "Claude";
                    break;
                }
                if app.contains("codex") {
                    kind = "Codex";
                    break;
                }
            }
            let status = block.activity();
            let detail = match (kind, status) {
                ("", "unreported") => "Terminal".into(),
                ("", state) => state.to_owned(),
                (kind, "unreported") => kind.to_owned(),
                (kind, state) => format!("{kind} · {state}"),
            };
            let title = name.to_owned();
            group = group.child(
                row()
                    .key(block.block_id.clone())
                    .role("button")
                    .label(format!("{name}, {detail}"))
                    .focusable(true)
                    .w_full()
                    .min_h(62.0)
                    .px(12.0)
                    .gap(8.0)
                    .items_center()
                    .radius(6.0)
                    .fill(color(theme::PANEL))
                    .child(
                        col()
                            .min_w(0.0)
                            .grow(1.0)
                            .gap(3.0)
                            .child(copy(name, BODY, theme::TEXT).truncate())
                            .child(copy(detail, LABEL, theme::MUTED).truncate()),
                    )
                    .child(copy("›", TITLE, theme::LINK))
                    .on_press(move |s: &mut State| s.open(Some(target.clone()), title.clone())),
            );
        }
        content = content.child(group);
    }
    if !any {
        let empty = if s.catalog_loaded {
            "No terminals found in this Rex server."
        } else if s.update.status == Status::Offline {
            "Couldn’t load your Rex sessions."
        } else {
            "Finding sessions…"
        };
        content = content.child(copy(empty, BODY, theme::MUTED).key("catalog-empty").wrap());
    }
    col()
        .key("mobile-catalog")
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .scroll(ScrollSpec::default())
        .child(content)
}

fn terminal_view(s: &State) -> El {
    let live = s.update.epoch.is_some();
    let has_history = s
        .update
        .frame
        .as_ref()
        .and_then(|frame| frame.scrollback)
        .is_some_and(|history| history.end() != 0);
    let screen = col()
        .key(SCREEN)
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_xy()
        .radius(6.0)
        .fill(color(theme::FIELD));
    let screen = if let Some(frame) = &s.update.frame {
        let lines = frame.contents();
        screen.child(col().padding(8.0).child(copy(
            lines.trim_end_matches('\n'),
            MONO,
            theme::TEXT,
        )))
    } else {
        screen.child(copy("Opening terminal…", BODY, theme::MUTED).padding(10.0))
    };
    col()
        .key("mobile-terminal")
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .gap(6.0)
        .child(screen)
        .child(
            row()
                .key("mobile-terminal-history")
                .gap(4.0)
                .child(
                    button("Older", false, live && has_history)
                        .key("history-older")
                        .on_press(|s: &mut State| {
                            let rows = s
                                .update
                                .frame
                                .as_ref()
                                .map_or(12, |frame| frame.height() as isize / 2)
                                .max(1);
                            s.request(Input::History(Some(-rows)));
                        }),
                )
                .child(
                    button("Newer", false, live && has_history)
                        .key("history-newer")
                        .on_press(|s: &mut State| {
                            let rows = s
                                .update
                                .frame
                                .as_ref()
                                .map_or(12, |frame| frame.height() as isize / 2)
                                .max(1);
                            s.request(Input::History(Some(rows)));
                        }),
                )
                .child(
                    button("Live", false, live && has_history)
                        .key("history-live")
                        .on_press_tx(|s: &mut State, tx| {
                            if s.request(Input::History(None)) {
                                tx.scroll_to_bottom_instant(SCREEN);
                            }
                        }),
                ),
        )
        .child(
            row()
                .key("mobile-terminal-keys")
                .gap(4.0)
                .children(
                    [
                        ("Esc", "escape", "", "", 0),
                        ("Tab", "tab", "", "\t", 9),
                        ("↑", "arrow_up", "", "", 0),
                        ("↓", "arrow_down", "", "", 0),
                        ("Ctrl-C", "key_c", "ctrl", "", 99),
                    ]
                    .into_iter()
                    .map(|(label, code, mods, value, base)| {
                        button(label, false, live)
                            .key(format!("terminal-key-{code}"))
                            .on_press(move |s: &mut State| {
                                s.request(Input::Key(code, mods, value, base));
                            })
                    }),
                )
                .child(
                    button("Enter", false, live)
                        .key("terminal-enter")
                        .on_press(State::enter),
                ),
        )
        .child(
            row()
                .key("mobile-terminal-composer")
                .gap(6.0)
                .child(
                    text_input(&s.composer, BODY)
                        .key("mobile-composer")
                        .label("Terminal input")
                        .single_line()
                        .placeholder("Type a message or command", color(theme::MUTED))
                        .color(color(theme::TEXT))
                        .h(44.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .px(10.0)
                        .radius(6.0)
                        .fill(color(theme::FIELD))
                        .on_edit(|s: &mut State| &mut s.composer)
                        .on_submit(|s: &mut State, _| s.send()),
                )
                .child(
                    button("Send", true, live)
                        .key("mobile-send")
                        .on_press(State::send),
                ),
        )
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    let connected = s.connection.is_some();
    let title = if s.current.is_some() {
        s.current_title.as_str()
    } else if connected {
        "Sessions"
    } else {
        "Collie"
    };
    let status = if connected {
        match s.update.status {
            Status::Connecting => "Connecting…",
            Status::Connected => "Connected",
            Status::Reconnecting => "Reconnecting…",
            Status::Offline => "Offline",
        }
    } else {
        ""
    };
    let mut header = row()
        .key("mobile-header")
        .items_center()
        .gap(8.0)
        .w_full()
        .h(48.0);
    if connected {
        header = header.child(button("‹ Back", false, true).key("mobile-back").on_press(
            |s: &mut State| {
                s.back();
            },
        ));
    }
    header = header.child(
        copy(title, TITLE, theme::TEXT)
            .key("mobile-title")
            .min_w(0.0)
            .grow(1.0)
            .truncate(),
    );
    if connected {
        header = header.child(copy(status, LABEL, theme::MUTED).key("mobile-status"));
    }
    let content = if s.current.is_some() {
        terminal_view(s)
    } else if connected {
        catalog_view(s)
    } else {
        setup_view(s)
    };
    let mut root = col()
        .w_full()
        .h_full()
        .pt(top + 8.0)
        .pr(right + 12.0)
        .pb(bottom + 8.0)
        .pl(left + 12.0)
        .gap(8.0)
        .fill(color(theme::CANVAS))
        .child(header)
        .child(content);
    if connected && (!s.update.detail.is_empty() || !s.notice.is_empty()) {
        let message = if s.notice.is_empty() {
            &s.update.detail
        } else {
            &s.notice
        };
        root = root.child(
            row()
                .key("mobile-network-detail")
                .gap(6.0)
                .items_center()
                .child(
                    copy(message, LABEL, theme::MUTED)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    button("Retry", false, true)
                        .key("mobile-retry")
                        .on_press(State::reconnect),
                ),
        );
    }
    root
}

fn key(s: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    event.key == Key::Escape && s.back()
}

pub fn start() {
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(key),
        min_size: Some((320.0, 420.0)),
        ..AppSpec::new("Collie", (390.0, 780.0), State::new, view)
    };
    App::new(spec).run();
}
