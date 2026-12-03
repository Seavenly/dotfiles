use std::{
    collections::{HashMap, HashSet},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

use collie::{
    backend::Target,
    hq::{AgentPhase, Provider},
    worker::Connection,
};
use rune::Tx;
use serde::Serialize;
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::{State, command_ui::CommandView, ui::terminal_for};

const RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const WAIT_SAMPLE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Command,
    Today,
    Review,
    Epic,
    Notifications,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Panel {
    Terminal,
    Agent,
    Tuicr,
    Sidebar,
    Inspector,
    Brief,
    Triage,
    Queue,
    Patch,
    Graph,
    Story,
    #[cfg(target_os = "macos")]
    Report,
    Dialog,
    Toolbar,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Overlay {
    Finder,
    Shortcuts,
    AgentLaunch,
    ShellLaunch,
    Repositories,
    ParkTask,
}

impl Overlay {
    pub(crate) fn launch(shell: bool) -> Self {
        if shell {
            Self::ShellLaunch
        } else {
            Self::AgentLaunch
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Cancel,
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Program {
    Terminal,
    Claude,
    Codex,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct Position {
    layout: Layout,
    panel: Panel,
    space: Option<String>,
    tab: Option<String>,
    kind: Option<Program>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Blocked,
    Done,
    Idle,
    Working,
    Gone,
}

impl Phase {
    fn waiting(self) -> bool {
        matches!(self, Self::Blocked | Self::Done)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "ev")]
enum Event {
    #[serde(rename = "start")]
    Start { layout: Layout },
    #[serde(rename = "action")]
    Action {
        key: String,
        act: &'static str,
        via: &'static str,
        panel: Panel,
    },
    #[serde(rename = "leader.unbound")]
    Unbound { key: char, panel: Panel },
    /// A control chosen by pointer or keyboard: its name only, never an ID, title or text.
    #[serde(rename = "control")]
    Control {
        control: String,
        via: &'static str,
        panel: Panel,
    },
    #[serde(rename = "overlay.open")]
    OverlayOpen { role: Overlay, panel: Panel },
    #[serde(rename = "overlay.close")]
    OverlayClose {
        role: Overlay,
        ms: u64,
        outcome: Outcome,
    },
    #[serde(rename = "focus")]
    Focus {
        #[serde(flatten)]
        position: Position,
        prev_ms: Option<u64>,
    },
    #[serde(rename = "agent.wait")]
    Wait {
        agent: String,
        tab: String,
        status: Phase,
        ended: Phase,
        ms: u64,
        seen_ms: Option<u64>,
    },
}

#[derive(Serialize)]
struct Record<'a> {
    t: &'a str,
    #[serde(flatten)]
    event: Event,
}

struct Sample {
    agent: String,
    tab: String,
    phase: Phase,
    seen: bool,
}

struct Waiting {
    tab: String,
    phase: Phase,
    since: Instant,
    seen_ms: Option<u64>,
}

impl Waiting {
    fn finished(self, agent: String, ended: Phase, now: Instant) -> Event {
        Event::Wait {
            agent,
            tab: self.tab,
            status: self.phase,
            ended,
            ms: elapsed_ms(self.since, now),
            seen_ms: self.seen_ms,
        }
    }
}

fn elapsed_ms(since: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(since)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

#[derive(Default)]
struct Observer {
    position: Option<(Position, Instant)>,
    waits: HashMap<String, Waiting>,
}

impl Observer {
    fn focus(&mut self, position: Position, now: Instant) -> Vec<Event> {
        let previous = self.position.as_ref();
        if previous.is_some_and(|(last, _)| last == &position) {
            return Vec::new();
        }
        let mut events = Vec::with_capacity(2);
        if previous.is_none_or(|(last, _)| last.layout != position.layout) {
            events.push(Event::Start {
                layout: position.layout,
            });
        }
        events.push(Event::Focus {
            position: position.clone(),
            prev_ms: previous.map(|(_, since)| elapsed_ms(*since, now)),
        });
        self.position = Some((position, now));
        events
    }

    fn waits(&mut self, samples: Vec<Sample>, now: Instant) -> Vec<Event> {
        let mut previous = std::mem::take(&mut self.waits);
        let mut events = Vec::new();
        for Sample {
            agent,
            tab,
            phase,
            seen,
        } in samples
        {
            let mut matched = previous.remove(&agent);
            if matched.as_ref().is_some_and(|record| record.phase != phase) {
                let record = matched.take().expect("a previously waiting agent");
                events.push(record.finished(agent.clone(), phase, now));
            }
            if phase.waiting() {
                let mut record = matched.unwrap_or(Waiting {
                    tab: String::new(),
                    phase,
                    since: now,
                    seen_ms: None,
                });
                record.tab = tab;
                if seen && record.seen_ms.is_none() {
                    record.seen_ms = Some(elapsed_ms(record.since, now));
                }
                self.waits.insert(agent, record);
            }
        }
        events.extend(
            previous
                .into_iter()
                .map(|(agent, record)| record.finished(agent, Phase::Gone, now)),
        );
        events
    }

    fn seen(&mut self, agent: &str, now: Instant) {
        if let Some(record) = self.waits.get_mut(agent)
            && record.seen_ms.is_none()
        {
            record.seen_ms = Some(elapsed_ms(record.since, now));
        }
    }
}

struct Writer {
    tx: mpsc::SyncSender<(SystemTime, Event)>,
    error: Arc<Mutex<Option<String>>>,
    worker: thread::JoinHandle<()>,
}

impl Writer {
    fn start(directory: PathBuf) -> io::Result<Self> {
        let (tx, messages) = mpsc::sync_channel(256);
        let error = Arc::new(Mutex::new(None));
        let issue = error.clone();
        let worker = thread::Builder::new()
            .name("usage-journal".into())
            .spawn(move || {
                if let Err(error) = record(directory, messages) {
                    *issue.lock().expect("journal error lock") = Some(error.to_string());
                }
            })?;
        Ok(Self { tx, error, worker })
    }

    fn submit(&self, events: impl IntoIterator<Item = Event>) {
        let now = SystemTime::now();
        for event in events {
            // The native input path must never wait for disk.
            let _ = self.tx.try_send((now, event));
        }
    }

    fn close(self) {
        drop(self.tx);
        let _ = self.worker.join();
    }
}

fn local_stamp(when: SystemTime) -> io::Result<(String, String)> {
    let utc = OffsetDateTime::from(when);
    let local = utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC));
    let stamp = local.format(&Rfc3339).map_err(io::Error::other)?;
    Ok((local.date().to_string(), stamp))
}

fn record(directory: PathBuf, messages: mpsc::Receiver<(SystemTime, Event)>) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)?;
    expire(&directory, SystemTime::now());
    let mut open: Option<(String, File)> = None;
    while let Ok((when, event)) = messages.recv() {
        let (day, stamp) = local_stamp(when)?;
        if open.as_ref().is_none_or(|(opened, _)| opened != &day) {
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(directory.join(format!("events-{day}.jsonl")))?;
            open = Some((day, file));
        }
        let mut row = serde_json::to_vec(&Record { t: &stamp, event })?;
        row.push(b'\n');
        open.as_mut()
            .expect("journal file for today")
            .1
            .write_all(&row)?;
    }
    Ok(())
}

fn expire(directory: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(day) = name
            .to_str()
            .and_then(|name| name.strip_prefix("events-")?.strip_suffix(".jsonl"))
        else {
            continue;
        };
        if day.len() != 10
            || !day.bytes().enumerate().all(|(i, byte)| {
                if i == 4 || i == 7 {
                    byte == b'-'
                } else {
                    byte.is_ascii_digit()
                }
            })
        {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_file())
            && entry
                .metadata()
                .and_then(|value| value.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > RETENTION)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(super) fn directory(profile: Option<&str>) -> Option<PathBuf> {
    let root = collie::legacy::state_root()?;
    Some(match profile {
        Some(name) => root.join("profiles").join(name).join("journal"),
        None => root.join("journal"),
    })
}

fn opaque(value: &str, prefix: &str) -> Option<String> {
    let body = value.strip_prefix(prefix)?;
    (body.len() == 36
        && body.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        }))
    .then(|| value.to_owned())
}

fn current_layout(s: &State) -> Layout {
    if s.show_notifications {
        Layout::Notifications
    } else if s.review.open {
        Layout::Review
    } else if s.today.open {
        Layout::Today
    } else if s.epic.open {
        Layout::Epic
    } else {
        Layout::Command
    }
}

pub(crate) fn current_panel(s: &State, key: &str) -> Panel {
    if s.connection_details.open
        || s.launch.open
        || s.wait_target.is_some()
        || s.confirm_close.is_some()
        || s.command.shortcuts_open()
        || !s.journal.overlays.is_empty()
    {
        return Panel::Dialog;
    }
    #[cfg(target_os = "macos")]
    if s.html.open() {
        return Panel::Report;
    }
    if key == "terminal" {
        Panel::Terminal
    } else if key.starts_with("review-agent-terminal/") {
        Panel::Agent
    } else if key == "review-tuicr-input" {
        Panel::Tuicr
    } else if key.starts_with("space/") || key.starts_with("block/") {
        Panel::Sidebar
    } else if crate::command_ui::inspector::owns_focus(key) {
        Panel::Inspector
    } else if crate::today_ui::triage_focus(key) {
        Panel::Triage
    } else if crate::today_ui::brief_focus(key) {
        Panel::Brief
    } else if crate::review_ui::queue_owns_focus(key) {
        Panel::Queue
    } else if key.starts_with("diff-") || key == "review-overview" {
        Panel::Patch
    } else if let Some(panel) = crate::epic_ui::focus_panel(key) {
        panel
    } else {
        Panel::Toolbar
    }
}

fn tab(s: &State, target: &Target) -> Option<String> {
    terminal_for(s, target)
        .and_then(|terminal| opaque(terminal.window_id.as_deref()?, "window:"))
        .or_else(|| opaque(&target.block, "block:"))
}

fn samples(s: &State, seen: Option<&Target>) -> Vec<Sample> {
    let blocked: HashSet<_> = s
        .attention
        .questions
        .iter()
        .map(|item| &item.target)
        .collect();
    s.attention
        .agents
        .iter()
        .filter(|agent| agent.archived_at.is_none())
        .filter_map(|agent| {
            if agent.id.len() != 32 || !agent.id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let phase = if blocked.contains(&agent.target) {
                Phase::Blocked
            } else {
                match agent.phase {
                    AgentPhase::Done => Phase::Done,
                    AgentPhase::Idle => Phase::Idle,
                    AgentPhase::Working => Phase::Working,
                }
            };
            Some(Sample {
                agent: agent.id.clone(),
                tab: tab(s, &agent.target)?,
                phase,
                seen: seen == Some(&agent.target),
            })
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Journal {
    writer: Option<Writer>,
    observer: Observer,
    overlays: HashMap<Overlay, Instant>,
    sampled: Option<Instant>,
    failed: bool,
}

fn record_event(s: &State, event: Event) {
    if s.command.usage_journal()
        && !s.journal.failed
        && let Some(writer) = &s.journal.writer
    {
        writer.submit([event]);
    }
}

pub(crate) fn leader_action(s: &State, key: impl Into<String>, act: &'static str, panel: Panel) {
    record_event(
        s,
        Event::Action {
            key: key.into(),
            act,
            via: "leader",
            panel,
        },
    );
}

pub(crate) fn leader_unbound(s: &State, key: char, panel: Panel) {
    record_event(s, Event::Unbound { key, panel });
}

/// The control a key names, for the journal: the part before any `/`, which is where Collie
/// puts IDs, PR coordinates and paths (`question-go/<id>`), so none of those are kept.
fn control_name(key: &str) -> Option<&str> {
    let name = key.split('/').next()?;
    (!name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
    .then_some(name)
}

/// Records that the control keyed `key` was chosen, by pointer or keyboard.
pub(crate) fn pressed(s: &State, key: &str, tx: &Tx) {
    let Some(control) = control_name(key) else {
        return;
    };
    record_event(
        s,
        Event::Control {
            control: control.to_owned(),
            via: if tx.by_keys() { "keyboard" } else { "pointer" },
            panel: current_panel(s, key),
        },
    );
}

/// `action`, recorded in the journal as the control `name` when it runs: for presses that
/// don't go through `ui::button`, such as rows and cards.
pub(crate) fn press(
    name: &'static str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |s, tx| {
        pressed(s, name, tx);
        action(s, tx);
    }
}

pub(crate) fn open_overlay(s: &mut State, role: Overlay, origin: Option<&str>) {
    if !s.command.usage_journal()
        || s.journal.failed
        || s.journal.writer.is_none()
        || s.journal.overlays.contains_key(&role)
    {
        return;
    }
    let panel = current_panel(s, origin.unwrap_or_default());
    s.journal.overlays.insert(role, Instant::now());
    record_event(s, Event::OverlayOpen { role, panel });
}

pub(crate) fn close_overlay(s: &mut State, role: Overlay, completed: bool) {
    if let Some(since) = s.journal.overlays.remove(&role) {
        let outcome = if completed {
            Outcome::Done
        } else {
            Outcome::Cancel
        };
        record_event(
            s,
            Event::OverlayClose {
                role,
                ms: elapsed_ms(since, Instant::now()),
                outcome,
            },
        );
    }
}

pub(super) fn close(s: &mut State) {
    let pending: Vec<_> = s.journal.overlays.keys().copied().collect();
    for role in pending {
        close_overlay(s, role, false);
    }
    if let Some(writer) = s.journal.writer.take() {
        writer.close();
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.command.usage_journal() || s.demo {
        if s.journal.writer.is_some() || s.journal.failed {
            s.journal = Journal::default();
        }
        return false;
    }
    if s.journal.failed {
        return false;
    }
    if s.journal.writer.is_none() {
        let started = directory(s.profile.as_deref())
            .ok_or_else(|| io::Error::other("No local state directory"))
            .and_then(Writer::start);
        match started {
            Ok(writer) => s.journal.writer = Some(writer),
            Err(error) => {
                s.notice = format!("Usage journal could not start: {error}");
                s.journal.failed = true;
                return true;
            }
        }
    }
    let layout = current_layout(s);
    let panel = current_panel(s, tx.focused().unwrap_or(""));
    let target = match (layout, panel) {
        (Layout::Review, Panel::Agent) => s.review_agent_route().map(|route| route.target.clone()),
        (Layout::Review, Panel::Tuicr) => s.review_tuicr_target(),
        (Layout::Command | Layout::Today, _) => s.snapshot.selected.clone(),
        _ => None,
    };
    let agent = target.as_ref().and_then(|target| {
        s.attention
            .agents
            .iter()
            .find(|agent| agent.archived_at.is_none() && &agent.target == target)
    });
    let position = Position {
        layout,
        panel,
        space: target
            .as_ref()
            .and_then(|target| opaque(&target.session, "session:")),
        tab: target.as_ref().and_then(|target| tab(s, target)),
        kind: target
            .as_ref()
            .map(|_| match agent.map(|agent| agent.provider) {
                Some(Provider::Claude) => Program::Claude,
                Some(Provider::Codex) => Program::Codex,
                None => Program::Terminal,
            }),
    };
    let now = Instant::now();
    let mut events = s.journal.observer.focus(position, now);
    let focused_terminal = matches!(panel, Panel::Terminal | Panel::Agent);
    if focused_terminal && let Some(agent) = agent {
        s.journal.observer.seen(&agent.id, now);
    }
    if matches!(s.snapshot.connection, Connection::Online(_))
        && s.hq_worker.is_some()
        && s.attention_loaded
        && s.hq_error.is_none()
        && s.journal
            .sampled
            .is_none_or(|last| now.duration_since(last) >= WAIT_SAMPLE)
    {
        let seen = target.as_ref().filter(|_| focused_terminal);
        let sampled = samples(s, seen);
        events.extend(s.journal.observer.waits(sampled, now));
        s.journal.sampled = Some(now);
    }
    let writer = s.journal.writer.as_ref().expect("journal started");
    let error = writer.error.lock().expect("journal error lock").take();
    if let Some(error) = error {
        s.notice = format!("Usage journal paused: {error}");
        s.journal.failed = true;
        return true;
    }
    if !events.is_empty() {
        writer.submit(events);
        tx.wake_after(WAIT_SAMPLE);
    }
    false
}

pub(crate) fn setting(s: &State) -> rune::El {
    let enabled = s.command.usage_journal();
    crate::ui::chrome_button("usage-journal", "Journal", enabled, move |s, _| {
        CommandView::save_usage_journal(s, !enabled);
    })
    .press_on_return()
    .checked(enabled)
    .help("Record workspace focus, agent waits, and shortcut usage in this profile's local journal")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn focus_records_changes_only_and_keeps_the_previous_duration() {
        let initial = Position {
            layout: Layout::Command,
            panel: Panel::Terminal,
            space: None,
            tab: None,
            kind: Some(Program::Terminal),
        };
        let now = Instant::now();
        let mut journal = Observer::default();
        assert_eq!(
            journal.focus(initial.clone(), now),
            vec![
                Event::Start {
                    layout: Layout::Command
                },
                Event::Focus {
                    position: initial.clone(),
                    prev_ms: None
                },
            ]
        );
        assert!(
            journal
                .focus(initial.clone(), now + Duration::from_secs(5))
                .is_empty()
        );
        let next = Position {
            panel: Panel::Sidebar,
            ..initial
        };
        assert_eq!(
            journal.focus(next.clone(), now + Duration::from_secs(12)),
            vec![Event::Focus {
                position: next,
                prev_ms: Some(12_000)
            },]
        );
    }

    #[test]
    fn agent_wait_tracks_first_focus_and_missing_agents() {
        let now = Instant::now();
        let mut journal = Observer::default();
        let sample = |phase, seen| Sample {
            agent: "agent".into(),
            tab: "tab".into(),
            phase,
            seen,
        };
        assert!(
            journal
                .waits(vec![sample(Phase::Blocked, false)], now)
                .is_empty()
        );
        journal.seen("agent", now + Duration::from_secs(15));
        journal.seen("agent", now + Duration::from_secs(19));
        assert_eq!(
            journal.waits(
                vec![sample(Phase::Working, true)],
                now + Duration::from_secs(30)
            ),
            vec![Event::Wait {
                agent: "agent".into(),
                tab: "tab".into(),
                status: Phase::Blocked,
                ended: Phase::Working,
                ms: 30_000,
                seen_ms: Some(15_000)
            },]
        );
        assert!(
            journal
                .waits(
                    vec![sample(Phase::Done, false)],
                    now + Duration::from_secs(31)
                )
                .is_empty()
        );
        assert_eq!(
            journal.waits(Vec::new(), now + Duration::from_secs(36)),
            vec![Event::Wait {
                agent: "agent".into(),
                tab: "tab".into(),
                status: Phase::Done,
                ended: Phase::Gone,
                ms: 5_000,
                seen_ms: None
            },]
        );
    }

    #[test]
    fn writer_keeps_daily_files_private_and_expires_only_its_own_files() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("journal");
        let writer = Writer::start(directory.clone())?;
        let now = SystemTime::now();
        for (time, layout) in [
            (now, Layout::Command),
            (now + Duration::from_secs(48 * 60 * 60), Layout::Review),
        ] {
            writer
                .tx
                .send((time, Event::Start { layout }))
                .map_err(io::Error::other)?;
        }
        writer.close();
        let files = fs::read_dir(&directory)?.collect::<io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 2);
        for file in files {
            assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
            let line: serde_json::Value = serde_json::from_slice(&fs::read(file.path())?)?;
            assert_eq!(line["ev"], "start");
            let stamp = line["t"].as_str().expect("wall clock timestamp");
            assert!(file.file_name().to_string_lossy().contains(&stamp[..10]));
        }
        let notes = directory.join("notes.txt");
        fs::write(&notes, "keep")?;
        expire(&directory, now + RETENTION + Duration::from_secs(60));
        assert_eq!(fs::read_to_string(notes)?, "keep");
        assert_eq!(fs::read_dir(directory)?.count(), 1);
        Ok(())
    }
}
