//! Client for the host-owned Today workspace.
use crate::{
    backend::Target,
    hq::{Client, decode},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    pub configured: bool,
    pub scope: Option<String>,
    pub notes_cwd: Option<String>,
    #[serde(default)]
    pub inbox_context: bool,
    #[serde(default)]
    pub notes_editor: bool,
    pub inbox_revision: Option<String>,
    pub inbox_write_issue: Option<String>,
    pub inbox_receipt: Option<InboxReceipt>,
    pub today: String,
    pub day: String,
    #[serde(default)]
    pub day_label: String,
    #[serde(default)]
    pub weekday: String,
    pub clock: Option<Clock>,
    pub days: Vec<String>,
    pub brief: Option<Brief>,
    pub brief_run: Option<BriefRun>,
    pub triage: Option<Triage>,
    pub issue: Option<String>,
    pub restored_item: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Clock {
    pub at: i64,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct BriefRun {
    pub enabled: bool,
    pub status: RunStatus,
    pub issue: Option<String>,
    pub target: Option<Target>,
    /// How many new notes the run ingests before it writes the brief.
    #[serde(default)]
    pub ingest: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Disabled,
    Later,
    Writing,
    Blocked,
    Failed,
    Ready,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Brief {
    pub format: Format,
    #[serde(default)]
    pub did: Vec<Row>,
    #[serde(default)]
    pub meetings: Vec<Row>,
    #[serde(default)]
    pub next: Vec<Row>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub generated: String,
    #[serde(default)]
    pub window_label: String,
    #[serde(default)]
    pub sources_note: String,
    #[serde(default)]
    pub markdown: String,
    pub issue: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Json,
    Markdown,
    Missing,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub text: String,
    pub refs: Vec<Reference>,
    pub name: Option<String>,
    pub clock: Option<String>,
    pub at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Reference {
    pub kind: ReferenceKind,
    pub label: String,
    pub value: Option<String>,
    #[serde(default)]
    pub conversation: Option<String>,
    /// What a web link points at: jira, slack, meeting, doc or url. HQ hosts
    /// from before this field send none.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReferenceKind {
    Session,
    Pr,
    Url,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Triage {
    pub items: Vec<Item>,
    pub brief: Vec<Item>,
    pub skim: Vec<Item>,
    pub fyi: usize,
    pub more: usize,
    pub handled: usize,
    pub had_items: bool,
    pub issue: Option<String>,
    pub undo: Option<Undo>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub item: String,
    pub title: String,
    pub snooze_until: Option<String>,
    pub undo_token: Option<String>,
    pub commit: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct InboxReceipt {
    pub commit: String,
    pub action: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub text: String,
    pub tag: String,
    pub reason: String,
    pub source: String,
    pub line: Option<u64>,
    pub raised: Option<String>,
    pub due: Option<String>,
    #[serde(default)]
    pub updates: Vec<NoteUpdate>,
    #[serde(default)]
    pub refs: Vec<Reference>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NoteUpdate {
    pub date: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Undo {
    pub token: String,
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub struct SourceNote {
    pub title: String,
    pub markdown: String,
    pub inbox: Option<InboxContext>,
}

#[derive(Debug, Deserialize)]
pub struct InboxContext {
    pub first: u64,
    pub focus: u64,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    LinkedNote,
    InboxLine,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Done,
    #[serde(rename = "done_git")]
    DoneGit,
    Keep,
    Tomorrow,
    Week,
    Undo,
}

#[derive(Serialize)]
pub struct Choice {
    pub action: Decision,
    pub item: String,
    pub day: String,
    pub date: Option<String>,
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inbox_revision: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditorSource {
    Inbox { item: String },
    Linked { item: String },
    Brief { date: String },
}

#[derive(Serialize)]
pub struct EditorRequest {
    pub scope: String,
    #[serde(flatten)]
    pub source: EditorSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Target>,
}

#[derive(Debug, Deserialize)]
pub struct EngineeringPage {
    pub run: String,
    pub running: bool,
    pub message: String,
    pub edition: u64,
    pub caption: String,
    pub theme: String,
    pub intro: String,
    #[serde(default)]
    pub collie_checkout: String,
    pub stories: Vec<Story>,
    pub older: u64,
    pub newer: u64,
}

#[derive(Debug, Deserialize)]
pub struct Story {
    pub id: u64,
    pub topic: String,
    pub title: String,
    pub summary: String,
    pub detail: String,
    pub idea: String,
    #[serde(default)]
    pub pick: String,
    #[serde(default)]
    pub area: String,
    #[serde(default)]
    pub benefit: String,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub related_author: String,
    #[serde(default)]
    pub related_url: String,
    pub author: String,
    pub published: String,
    pub medium: String,
    pub duration: String,
    pub url: String,
    pub saved: bool,
    pub idea_saved: bool,
    pub rating: i8,
}

pub type EngineeringResult = std::result::Result<EngineeringPage, String>;

enum Action {
    Engineering(
        serde_json::Value,
        tokio::sync::oneshot::Sender<EngineeringResult>,
    ),
    Read(u64, Option<String>, usize),
    Change(u64, Choice),
    Source(u64, String, String, SourceKind, usize),
    OpenEditor(u64, EditorRequest),
    Generate(u64, String),
    Hide,
}

pub struct Update {
    pub request: u64,
    pub result: std::result::Result<Snapshot, String>,
    pub decision: Option<DecisionResult>,
}

pub struct DecisionResult {
    pub action: Decision,
    pub item: String,
}

pub struct SourceUpdate {
    pub request: u64,
    pub result: std::result::Result<SourceNote, String>,
}

pub struct RunUpdate {
    pub request: u64,
    pub result: std::result::Result<Option<Target>, String>,
}

pub struct EditorUpdate {
    pub request: u64,
    pub result: std::result::Result<Target, String>,
}

pub struct Worker {
    sender: mpsc::SyncSender<Action>,
    visit: Arc<AtomicUsize>,
    updates: mpsc::Receiver<Update>,
    sources: mpsc::Receiver<SourceUpdate>,
    editors: mpsc::Receiver<EditorUpdate>,
    runs: mpsc::Receiver<RunUpdate>,
}

impl Worker {
    pub(crate) fn start(
        client: Client,
        wake: impl Fn() + Send + Sync + 'static,
        interval: Duration,
    ) -> Result<Self> {
        let (sender, actions) = mpsc::sync_channel(8);
        let visit = Arc::new(AtomicUsize::new(0));
        let current_visit = visit.clone();
        let (deliver, updates) = mpsc::channel();
        let (deliver_source, sources) = mpsc::channel();
        let (deliver_editor, editors) = mpsc::channel();
        let (deliver_run, runs) = mpsc::channel();
        let (queue_editor, editor_actions) = mpsc::sync_channel(1);
        let editor_client = client.clone();
        let editor_failure = deliver_editor.clone();
        let wake = Arc::new(wake);
        let editor_wake = wake.clone();
        std::thread::Builder::new()
            .name("today-notes-editor".into())
            .spawn(move || {
                while let Ok((request, choice)) = editor_actions.recv() {
                    let result = editor_client
                        .open_notes_editor(choice)
                        .map_err(|error| error.to_string());
                    if deliver_editor
                        .send(EditorUpdate { request, result })
                        .is_err()
                    {
                        break;
                    }
                    editor_wake();
                }
            })?;
        std::thread::Builder::new()
            .name("today-connection".into())
            .spawn(move || {
                let mut validator = crate::hq::SnapshotValidator::default();
                let mut retry = crate::polling::WorkspaceRetry::default();
                let mut watching = None;
                let mut day = None;
                let mut request = 0;
                let mut previous = None;
                loop {
                    let action = if watching == Some(current_visit.load(Ordering::Relaxed)) {
                        let delay = retry.delay(crate::polling::current().workspace(interval));
                        crate::hq::passive_read(&actions, delay, None)
                    } else {
                        actions
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    };
                    let mut decision = None;
                    let result = match action {
                        Ok(Action::Read(id, date, visit)) => {
                            if visit != current_visit.load(Ordering::Relaxed) {
                                continue;
                            }
                            // Explicit reads and writes need a full response. Side requests
                            // such as Engineering Brief do not change the Today baseline.
                            validator.reset();
                            retry = Default::default();
                            request = id;
                            day = date;
                            watching = Some(visit);
                            client.today(day.as_deref(), None, &mut validator)
                        }
                        Ok(Action::Change(id, change)) => {
                            validator.reset();
                            request = id;
                            day = change.date.clone();
                            decision = Some(DecisionResult {
                                action: change.action,
                                item: change.item.clone(),
                            });
                            client.today(day.as_deref(), Some(change), &mut validator)
                        }
                        Ok(Action::Source(request, item, scope, kind, visit)) => {
                            if visit != current_visit.load(Ordering::Relaxed) {
                                continue;
                            }
                            let result = client
                                .today_source(&item, &scope, kind)
                                .map_err(|error| error.to_string());
                            if deliver_source
                                .send(SourceUpdate { request, result })
                                .is_err()
                            {
                                break;
                            }
                            wake();
                            continue;
                        }
                        Ok(Action::Generate(request, scope)) => {
                            let result = client
                                .generate_brief(&scope)
                                .map_err(|error| error.to_string());
                            if deliver_run.send(RunUpdate { request, result }).is_err() {
                                break;
                            }
                            wake();
                            continue;
                        }
                        Ok(Action::OpenEditor(request, choice)) => {
                            // Dispatch after earlier inbox writes, then keep reading while
                            // Rex creates the editor split.
                            if queue_editor.try_send((request, choice)).is_err() {
                                let result =
                                    Err("The notes editor is busy. Try again shortly.".into());
                                if editor_failure
                                    .send(EditorUpdate { request, result })
                                    .is_err()
                                {
                                    break;
                                }
                                wake();
                            }
                            continue;
                        }
                        Ok(Action::Engineering(data, reply)) => {
                            // Leaving the reader drops the receiver. Only abandon
                            // reads. Saves, votes and generation must still run.
                            if reply.is_closed()
                                && data.get("action").and_then(|a| a.as_str()) == Some("read")
                            {
                                continue;
                            }
                            let result =
                                client.engineering(data).map_err(|error| error.to_string());
                            let _ = reply.send(result);
                            wake();
                            continue;
                        }
                        Ok(Action::Hide) => {
                            watching = None;
                            previous = None;
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if watching != Some(current_visit.load(Ordering::Relaxed)) {
                                continue;
                            }
                            client.today(day.as_deref(), None, &mut validator)
                        }
                    };
                    retry.record(result.is_ok());
                    let Some(result) = result.transpose() else {
                        continue;
                    };
                    let result = result.map_err(|error| error.to_string());
                    if previous
                        .as_ref()
                        .is_none_or(|(id, value)| *id != request || *value != result)
                    {
                        previous = Some((request, result.clone()));
                        if deliver
                            .send(Update {
                                request,
                                result,
                                decision,
                            })
                            .is_err()
                        {
                            break;
                        }
                        wake();
                    }
                }
            })?;
        Ok(Self {
            sender,
            visit,
            updates,
            sources,
            editors,
            runs,
        })
    }

    pub fn read(&self, request: u64, day: Option<String>) -> Result<()> {
        self.sender
            .try_send(Action::Read(
                request,
                day,
                self.visit.load(Ordering::Relaxed),
            ))
            .context("Today is busy. Try again shortly.")
    }

    pub fn change(&self, request: u64, choice: Choice) -> Result<()> {
        self.sender
            .try_send(Action::Change(request, choice))
            .context("Today is busy. Try again shortly.")
    }

    pub fn engineering(
        &self,
        data: serde_json::Value,
    ) -> Result<tokio::sync::oneshot::Receiver<EngineeringResult>> {
        let (send, receive) = tokio::sync::oneshot::channel();
        self.sender
            .try_send(Action::Engineering(data, send))
            .context("Today is busy. Try again shortly.")?;
        Ok(receive)
    }

    pub fn hide(&self) {
        // Invalidate reads even when the bounded queue cannot accept a wakeup.
        // Writes already accepted by the worker must still run in order.
        self.visit.fetch_add(1, Ordering::Relaxed);
        let _ = self.sender.try_send(Action::Hide);
    }

    pub fn updates(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.try_iter()
    }

    pub fn source(
        &self,
        request: u64,
        item: String,
        scope: String,
        kind: SourceKind,
    ) -> Result<()> {
        self.sender
            .try_send(Action::Source(
                request,
                item,
                scope,
                kind,
                self.visit.load(Ordering::Relaxed),
            ))
            .context("Today is busy. Try again shortly.")
    }

    pub fn generate(&self, request: u64, scope: String) -> Result<()> {
        self.sender
            .try_send(Action::Generate(request, scope))
            .context("Today is busy. Try again shortly.")
    }

    pub fn open_editor(&self, request: u64, choice: EditorRequest) -> Result<()> {
        self.sender
            .try_send(Action::OpenEditor(request, choice))
            .context("Today is busy. Try again shortly.")
    }

    pub fn editor_updates(&self) -> impl Iterator<Item = EditorUpdate> + '_ {
        self.editors.try_iter()
    }

    pub fn run_updates(&self) -> impl Iterator<Item = RunUpdate> + '_ {
        self.runs.try_iter()
    }

    pub fn source_updates(&self) -> impl Iterator<Item = SourceUpdate> + '_ {
        self.sources.try_iter()
    }
}

impl Client {
    fn open_notes_editor(&self, mut choice: EditorRequest) -> Result<Target> {
        if let Some(target) = &mut choice.anchor {
            *target = self.local_target(target)?;
        }
        let response = self
            .agent
            .post(format!("{}/v1/today/editor", self.origin))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(16)))
            .build()
            .header("Authorization", &self.authorization)
            .send_json(choice)
            .context("Could not open the notes editor on the Rex host")?;
        decode(response, 64 * 1024).map(|target| self.qualify_target(target))
    }

    fn today(
        &self,
        day: Option<&str>,
        change: Option<Choice>,
        validator: &mut crate::hq::SnapshotValidator,
    ) -> Result<Option<Snapshot>> {
        if let Some(day) = day {
            ensure!(
                day.len() == 10
                    && day
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'-'),
                "Invalid brief date"
            );
        }
        let decode_snapshot = |response| {
            let mut snapshot: Snapshot = decode(response, 4 * 1024 * 1024)?;
            if let Some(run) = &mut snapshot.brief_run {
                run.target = run.target.take().map(|t| self.qualify_target(t));
            }
            Ok(snapshot)
        };
        if let Some(change) = change {
            let response = self
                .agent
                .post(format!("{}/v1/today", self.origin))
                .config()
                .http_status_as_error(false)
                .build()
                .header("Authorization", &self.authorization)
                .send_json(change)
                .context("Could not reach the HQ service")?;
            return decode_snapshot(response).map(Some);
        }
        let path = day.map_or_else(
            || "/v1/today".to_owned(),
            |date| format!("/v1/today?date={date}"),
        );
        validator.read(self.workspace_request(&path), decode_snapshot)
    }

    fn generate_brief(&self, scope: &str) -> Result<Option<Target>> {
        #[derive(Deserialize)]
        struct Launched {
            target: Option<Target>,
        }
        let response = self
            .agent
            .post(format!("{}/v1/today/brief", self.origin))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(16)))
            .build()
            .header("Authorization", &self.authorization)
            .send_json(serde_json::json!({ "scope": scope }))
            .context("Could not reach the HQ brief producer")?;
        Ok(decode::<Launched>(response, 64 * 1024)?
            .target
            .map(|target| self.qualify_target(target)))
    }

    fn engineering(&self, data: serde_json::Value) -> Result<EngineeringPage> {
        let response = self
            .agent
            .post(format!("{}/v1/today/engineering", self.origin))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(12)))
            .build()
            .header("Authorization", &self.authorization)
            .send_json(data)
            .context("Could not reach HQ for Engineering Brief")?;
        ensure!(
            response.status().as_u16() != 404,
            "Update Collie HQ to enable Engineering Brief."
        );
        decode(response, 128 * 1024)
    }

    fn today_source(&self, item: &str, scope: &str, kind: SourceKind) -> Result<SourceNote> {
        ensure!(
            item.len() == 33
                && item
                    .strip_prefix('i')
                    .is_some_and(|key| key.bytes().all(|b| b.is_ascii_hexdigit()))
                && scope.len() == 64
                && scope.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid source reference"
        );
        let response = self
            .agent
            .get(format!(
                "{}/v1/today/source?item={item}&scope={scope}",
                self.origin
            ))
            .query(
                "view",
                match kind {
                    SourceKind::LinkedNote => "source",
                    SourceKind::InboxLine => "inbox",
                },
            )
            .config()
            .http_status_as_error(false)
            .build()
            .header("Authorization", &self.authorization)
            .call()
            .context("Could not reach the HQ service")?;
        let note: SourceNote = decode(response, 4 * 1024 * 1024)?;
        ensure!(
            kind != SourceKind::InboxLine || note.inbox.is_some(),
            "HQ did not return the selected inbox line."
        );
        Ok(note)
    }
}
