pub mod archive;
mod servers;
use crate::server_id::{local, server_of};
#[cfg(test)]
mod attention_tests;
pub mod task_cleanup;
pub mod usage;
pub mod wait_clock;

use crate::backend::Target;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use ureq::http::Uri;

/// Only defer timer-driven reads. Explicit refreshes, actions and shutdown
/// must always wake their worker, even with the Activity stopped.
pub(crate) fn passive_read<T>(
    requests: &mpsc::Receiver<T>,
    interval: Duration,
    background_limit: Option<Duration>,
) -> Result<T, mpsc::RecvTimeoutError> {
    #[cfg(all(target_os = "android", collie_webview))]
    {
        wait_for_read(
            requests,
            interval,
            background_limit,
            crate::android_host::interest,
        )
    }
    #[cfg(not(all(target_os = "android", collie_webview)))]
    {
        let _ = background_limit;
        requests.recv_timeout(interval)
    }
}

#[cfg(any(all(target_os = "android", collie_webview), test))]
fn wait_for_read<T>(
    requests: &mpsc::Receiver<T>,
    interval: Duration,
    background_limit: Option<Duration>,
    interest: impl Fn() -> crate::polling::Interest,
) -> Result<T, mpsc::RecvTimeoutError> {
    let start = std::time::Instant::now();
    let mut wait = interval;
    loop {
        match requests.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let interest = interest();
                if interest.visible
                    || (interest.alerts
                        && background_limit.is_some_and(|limit| start.elapsed() >= limit))
                {
                    return Err(mpsc::RecvTimeoutError::Timeout);
                }
                wait = Duration::from_secs(1);
            }
            result => return result,
        }
    }
}

#[cfg(test)]
#[test]
fn background_reads_preserve_alerts_explicit_requests_and_shutdown() {
    use mpsc::RecvTimeoutError::{Disconnected, Timeout};
    let (tx, rx) = mpsc::channel();
    use crate::polling::Interest;
    let wait = |limit, visible, alerts| {
        wait_for_read(&rx, Duration::ZERO, limit, || Interest { visible, alerts })
    };
    assert_eq!(wait(Some(Duration::ZERO), false, true), Err(Timeout));
    tx.send(42).unwrap();
    assert_eq!(wait(None, false, false), Ok(42));
    assert_eq!(wait(None, true, false), Err(Timeout));
    // Simulate an action arriving after the regular interval. Even an expired
    // alert deadline must not cause a background read if alerts are off.
    assert_eq!(
        wait_for_read(&rx, Duration::ZERO, Some(Duration::ZERO), || {
            tx.send(7).unwrap();
            Interest::default()
        }),
        Ok(7)
    );
    drop(tx);
    assert_eq!(wait(None, false, true), Err(Disconnected));
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Attention {
    #[serde(default)]
    pub exact_terminal_close: bool,
    #[serde(default)]
    pub terminal_close_preflight: bool,
    pub questions: Vec<Question>,
    pub waits: Vec<Wait>,
    #[serde(default)]
    pub archived_waits: HashMap<String, ArchivedWait>,
    #[serde(default)]
    pub archive_version: Option<String>,
    pub reports: Vec<Report>,
    #[serde(default)]
    pub agents: Vec<Agent>,
    #[serde(default)]
    pub review_links: Vec<crate::review::Link>,
    /// Links kept with each conversation, such as the Slack threads its task waits on.
    #[serde(default)]
    pub task_links: Vec<TaskLink>,
    /// HTML pages each conversation wrote or named, such as an overview, while their files exist.
    #[serde(default)]
    pub task_pages: Vec<TaskPage>,
    #[serde(default)]
    pub review_launches: Vec<ReviewLaunch>,
    #[serde(default)]
    pub notifications: Vec<Notification>,
    #[serde(default)]
    pub today_counts: Option<TodayCounts>,
}

impl Attention {
    pub fn take_legacy_archive(&mut self) -> archive::Archive {
        let agents = self
            .agents
            .extract_if(.., |agent| agent.archived_at.is_some())
            .collect();
        archive::Archive::new(agents, std::mem::take(&mut self.archived_waits))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TaskLink {
    pub id: String,
    /// The conversation it is kept with.
    pub agent: String,
    pub url: String,
    /// Its label, or a name HQ gives it from the URL ("Slack thread · Dec 1").
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TaskPage {
    /// The conversation that wrote or named it.
    pub agent: String,
    /// The page's file on the Rex host, resolved.
    pub path: String,
    /// When the agent last wrote or named it, in Unix milliseconds.
    pub seen: u64,
    /// When the file last changed, in Unix milliseconds.
    pub modified: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TodayCounts {
    pub slice: u32,
    pub brief: u32,
    pub open: u32,
    pub fyi: u32,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ArchivedWait {
    pub note: String,
    pub ready: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ReviewLaunch {
    pub key: String,
    pub provider: Provider,
    #[serde(flatten)]
    pub target: Target,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub provider: Provider,
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub checkout_root: Option<String>,
    #[serde(flatten)]
    pub target: Target,
    pub archived_at: Option<u64>,
    #[serde(default)]
    pub archive_hidden: bool,
    #[serde(default)]
    pub archive_has_cleanup: bool,
    pub cleanup_recovery: Option<task_cleanup::HistoryEntry>,
    #[serde(default)]
    pub archive_can_cleanup: bool,
    #[serde(default)]
    pub archive_old: bool,
    #[serde(default)]
    pub archive_cleaning: bool,
    #[serde(default)]
    pub background_viewer: bool,
    /// Launched before HQ's hooks last changed, so it lacks the newer ones until it restarts.
    #[serde(default)]
    pub outdated: bool,
    #[serde(default)]
    pub background_phase: Option<BackgroundPhase>,
    pub starting: bool,
    #[serde(default)]
    pub phase: AgentPhase,
    #[serde(default)]
    pub phase_revision: u64,
    #[serde(default)]
    pub phase_changed_at: Option<u64>,
    #[serde(default)]
    pub delegation: Option<Delegation>,
    #[serde(default)]
    pub standing: Option<Standing>,
    #[serde(default)]
    pub recent_notes: Vec<TaskNote>,
    #[serde(default)]
    pub closed_requests: Vec<ClosedRequest>,
    #[serde(default)]
    pub review_pr: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Delegation {
    pub started: u32,
    pub returned: u32,
    /// Older hosts report totals only.
    #[serde(default)]
    pub children: Vec<DelegatedChild>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DelegatedChild {
    pub id: String,
    /// SQLite stores the return flag as 0 or 1.
    pub returned: u8,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ClosedRequest {
    pub id: String,
    pub kind: String,
    pub body: String,
    pub resolved: u64,
    pub answer: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TaskNote {
    pub id: String,
    pub kind: TaskNoteKind,
    pub body: String,
    pub created: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskNoteKind {
    Decided,
    Fyi,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Standing {
    pub summary: String,
    pub decisions: Vec<String>,
    pub updated: u64,
    #[serde(default)]
    pub source: StandingSource,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StandingSource {
    Reply,
    #[default]
    #[serde(other)]
    Published,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AgentPhase {
    Working,
    Done,
    #[default]
    #[serde(other)]
    Idle,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundPhase {
    Working,
    Blocked,
    Idle,
    #[serde(other)]
    Unknown,
}

impl Agent {
    pub fn provider_name(&self) -> &str {
        self.provider.name()
    }

    pub fn visible_in_archive(&self) -> bool {
        self.archived_at.is_some() && !self.archive_hidden
    }

    pub fn archive_ready(&self) -> bool {
        self.archived_at.is_some() && !self.starting && !self.archive_cleaning
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(flatten)]
    pub target: Target,
    pub body: String,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub review: Option<crate::review::Focus>,
    #[serde(default)]
    pub details: Option<QuestionDetails>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct QuestionDetails {
    pub context: String,
    pub groups: Vec<QuestionOptions>,
    pub recommendation: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct QuestionOptions {
    pub heading: String,
    pub options: Vec<QuestionOption>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    pub text: String,
    pub recommended: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Wait {
    #[serde(default)]
    pub id: String,
    #[serde(flatten)]
    pub target: Target,
    pub note: String,
    pub until: u64,
    #[serde(default)]
    pub deadline_label: Option<String>,
    /// When it ends in a few words, as the sidebar says it: "9:00", "tomorrow 9:00".
    #[serde(default)]
    pub until_label: Option<String>,
    #[serde(default)]
    pub calendar_time: Option<String>,
    #[serde(default)]
    pub local_time: Option<String>,
    pub ready: bool,
    pub pr: Option<String>,
    pub condition: Option<PrCondition>,
    /// HQ wrote the note itself, for a PR wait given none: "Approval on #42".
    #[serde(default)]
    pub default_note: bool,
    pub result: Option<String>,
    pub watch_error: Option<String>,
    #[serde(default)]
    pub preparing: bool,
    /// What the task waits on, such as a Slack thread, and its name.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub link_title: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Notification {
    pub id: String,
    pub target: Option<Target>,
    pub agent: Option<String>,
    pub agent_archived_at: Option<u64>,
    pub pr: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    pub day: Option<String>,
    pub title: String,
    pub body: String,
    pub level: String,
    pub source: String,
    #[serde(default)]
    pub at: u64,
    pub dismissed: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PrCondition {
    #[default]
    Approval,
    Merge,
    Change,
}

impl PrCondition {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval",
            Self::Merge => "Merge",
            Self::Change => "Any change",
        }
    }
}

pub enum WaitUntil {
    KeepTime,
    Seconds(u64),
    When(String),
    Pull { pr: String, condition: PrCondition },
    Manual,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Report {
    pub id: String,
    pub modified: Option<u64>,
    pub revision: Option<String>,
    #[serde(flatten)]
    pub target: Target,
}

fn token_valid(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|c| c.is_ascii_hexdigit())
}

type Update = std::result::Result<Attention, String>;
type WaitResult = std::result::Result<(), String>;

enum WaitBaseline {
    Unspecified,
    Observed(Option<String>),
}

enum Action {
    Resolve(String),
    SaveWait {
        target: Target,
        agent: Option<String>,
        baseline: WaitBaseline,
        note: String,
        until: WaitUntil,
        /// The link it waits on; empty clears it. None leaves HQ to find one in the note.
        link: Option<String>,
    },
    ClearWait {
        id: String,
        report: bool,
    },
    Dismiss(Option<String>),
    Resume {
        id: String,
        archived_at: u64,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    Restart {
        id: String,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    CloseTerminal {
        target: Target,
        agent: Option<String>,
        background_viewer: bool,
        verify_only: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    OpenConversation {
        conversation: String,
        label: String,
        anchor: Option<Target>,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    SetArchiveVisibility {
        id: String,
        hidden: bool,
        archived_at: u64,
    },
    AgentSeen(String, u64),
    RenameAgent {
        id: String,
        name: String,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    ReviewBranch {
        review: crate::worktree::BranchReview,
        reply: tokio::sync::oneshot::Sender<Result<Target, String>>,
    },
    OpenLazygit {
        anchor: Target,
        reply: oneshot::Sender<Result<Target, String>>,
    },
    LinkReview {
        id: String,
        pr: String,
        remove: bool,
        reply: Option<oneshot::Sender<Result<(), String>>>,
    },
    TaskLink {
        id: String,
        change: TaskLinkChange,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Launch(Launch),
}

pub enum TaskLinkChange {
    Add { url: String, label: String },
    Remove { link: String },
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDepth {
    #[default]
    Walkthrough,
    Quick,
    Detailed,
    Feedback,
}

#[derive(Serialize)]
pub struct Launch {
    pub provider: Provider,
    pub session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_anchor: Option<Target>,
    pub title: String,
    pub cwd: String,
    pub review: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_depth: Option<ReviewDepth>,
    pub reuse_review: bool,
    pub workspace_label: Option<String>,
    pub prompt: String,
}

pub type LaunchResult = std::result::Result<OpenedTarget, String>;

#[derive(Deserialize)]
pub struct OpenedTarget {
    #[serde(flatten)]
    pub target: Target,
    #[serde(default)]
    pub reused: bool,
}

#[derive(Deserialize)]
pub struct BranchPulls {
    pub branch: String,
    pub partial: bool,
    pub pulls: Vec<BranchPull>,
}

#[derive(Deserialize)]
pub struct BranchPull {
    pub key: String,
    pub title: String,
}

#[derive(Clone, Deserialize)]
pub struct AuthoringAgent {
    pub id: String,
    #[serde(flatten)]
    pub target: Target,
}

enum BranchLookup {
    Pulls {
        id: String,
        reply: oneshot::Sender<Result<BranchPulls, String>>,
    },
    Authoring {
        server: String,
        key: String,
        reply: oneshot::Sender<Result<Vec<AuthoringAgent>, String>>,
    },
}

impl WaitUntil {
    fn wire(self) -> serde_json::Value {
        match self {
            Self::KeepTime => serde_json::json!({"keep_time": true}),
            Self::Seconds(seconds) => serde_json::json!({"seconds": seconds}),
            Self::When(when) => serde_json::json!({"when": when}),
            Self::Manual => serde_json::json!({"manual": true}),
            Self::Pull { pr, condition } => serde_json::json!({"pr": pr, "condition": condition}),
        }
    }
}

#[derive(Clone)]
pub struct Worker {
    members: Arc<[Member]>,
    primary: String,
    combined: Arc<Mutex<servers::Combined>>,
}

#[derive(Clone)]
struct Member {
    retry_archive: Arc<AtomicBool>,
    refresh: mpsc::SyncSender<()>,
    commands: mpsc::SyncSender<(String, Action)>,
    update: Arc<Mutex<servers::Latest>>,
    archive: Arc<Mutex<Option<archive::Update>>>,
    action_error: Arc<Mutex<Option<String>>>,
    opened: Arc<Mutex<Vec<LaunchResult>>>,
    wait_result: Arc<Mutex<Option<WaitResult>>>,
    branch_lookups: mpsc::SyncSender<BranchLookup>,
    client: Client,
    last_read: Arc<AtomicU64>,
}

impl Worker {
    #[cfg(all(target_os = "android", collie_webview))]
    pub(crate) fn register_push(&self, registration: serde_json::Value) -> Result<bool> {
        let response: serde_json::Value = self
            .client_for("")?
            .post_json("/v1/push/register", Some(registration))?;
        Ok(response["registered"] == true)
    }

    pub fn from_environment(wake: impl Fn() + Send + Sync + 'static) -> Result<Option<Self>> {
        let Some(origin) = crate::legacy::var_os("COLLIE_HQ_URL") else {
            return Ok(None);
        };
        let origin = origin.to_str().context("Invalid HQ URL")?;
        let token =
            crate::legacy::var_os("COLLIE_HQ_TOKEN_FILE").context("HQ token file is missing")?;
        Self::start(origin, token.as_ref(), wake).map(Some)
    }

    pub fn start(
        origin: &str,
        token_file: &std::path::Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let client = Client::new(origin, token_file)?;
        Self::with_client(client, wake, |_| {})
    }

    #[cfg(all(target_os = "android", feature = "android-client"))]
    pub(crate) fn start_with_token(
        origin: &str,
        token: &str,
        wake: impl Fn() + Send + Sync + 'static,
        observe: impl FnMut(&Attention) + Send + 'static,
    ) -> Result<Self> {
        Self::with_client(Client::with_token(origin, token)?, wake, observe)
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn reopen_if_changed(
        &self,
        server: &str,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Option<Self>> {
        let current = &self.member(server)?.client;
        let Some(path) = &current.token_file else {
            return Ok(None);
        };
        let next = Client::new(&current.origin, path)?;
        if next.authorization == current.authorization {
            return Ok(None);
        }
        Self::with_client(next, wake, |_| {}).map(Some)
    }

    fn with_client(
        client: Client,
        wake: impl Fn() + Send + Sync + 'static,
        mut observe: impl FnMut(&Attention) + Send + 'static,
    ) -> Result<Self> {
        let (commands, receiver) = mpsc::sync_channel::<(String, Action)>(16);
        let (branch_lookups, lookups) = mpsc::sync_channel::<BranchLookup>(1);
        let update = Arc::new(Mutex::new(servers::Latest::default()));
        let shared = Arc::clone(&update);
        let action_error = Arc::new(Mutex::new(None));
        let failed_action = Arc::clone(&action_error);
        let opened = Arc::new(Mutex::new(Vec::new()));
        let opened_target = Arc::clone(&opened);
        let wait_result = Arc::new(Mutex::new(None));
        let wait_written = Arc::clone(&wait_result);
        let attention_client = client.clone();
        let last_read = Arc::new(AtomicU64::new(0));
        let attention_read = last_read.clone();
        let wake = Arc::new(wake);
        let attention_wake = wake.clone();
        let archive_wake = wake.clone();
        let retry_archive = Arc::new(AtomicBool::new(false));
        let (refresh_archive, archive) =
            archive::start(client.clone(), retry_archive.clone(), move || archive_wake())?;
        let (refresh_attention, attention_requests) = mpsc::sync_channel(1);
        let refresh = refresh_attention.clone();
        let branch_wake = wake.clone();
        let branch_client = client.clone();
        std::thread::Builder::new()
            .name("pr-branch-client".into())
            .spawn(move || {
                while let Ok(lookup) = lookups.recv() {
                    let delivered = match lookup {
                        BranchLookup::Pulls { id, reply } if !reply.is_closed() => reply
                            .send(
                                branch_client
                                    .branch_pulls(&id)
                                    .map_err(|error| error.to_string()),
                            )
                            .is_ok(),
                        BranchLookup::Authoring { key, reply, server } if !reply.is_closed() => {
                            reply
                                .send(
                                    branch_client
                                        .authoring_agents(&key)
                                        .map(|mut agents| {
                                            for agent in &mut agents {
                                                agent.id =
                                                    crate::server_id::qualify(&server, &agent.id);
                                                agent.target = servers::qualified_target(
                                                    &server,
                                                    agent.target.clone(),
                                                );
                                            }
                                            agents
                                        })
                                        .map_err(|error| error.to_string()),
                                )
                                .is_ok()
                        }
                        _ => false,
                    };
                    if delivered {
                        branch_wake();
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("hq-attention".into())
            .spawn(move || {
                let mut previous = None;
                let mut validator = SnapshotValidator::default();
                let mut misses = 0u8;
                loop {
                    let result = attention_client
                        .poll_attention(Duration::from_secs(3), &mut validator)
                        .map_err(|error| error.to_string());
                    let healthy = result.is_ok();
                    if healthy {
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        attention_read.store(now, Ordering::Relaxed);
                    }
                    // Once HQ is ready, a single missed read can clear on the next poll.
                    misses = if healthy { 0 } else { misses.saturating_add(1) };
                    let visible = misses != 1 || !matches!(previous, Some(Ok(_)));
                    if visible
                        && let Some(result) = result.transpose()
                        && previous.as_ref() != Some(&result)
                    {
                        if let Ok(attention) = &result {
                            observe(attention);
                        }
                        previous = Some(result.clone());
                        shared.lock().expect("HQ update lock").publish(result);
                        attention_wake();
                    }
                    // A 304 is a successful heartbeat. Retry an unfinished archive
                    // even when no UI update or alert observation is needed.
                    if healthy
                        && let Some(Ok(attention)) = &previous
                        && let Some(version) = &attention.archive_version
                    {
                        let _ = refresh_archive.try_send(version.clone());
                    }
                    let (active, background) = crate::polling::current().attention_retry(misses);
                    if matches!(
                        passive_read(&attention_requests, active, Some(background)),
                        Err(mpsc::RecvTimeoutError::Disconnected)
                    ) {
                        break;
                    }
                }
            })?;
        let action_client = client.clone();
        std::thread::Builder::new()
            .name("hq-actions".into())
            .spawn(move || {
                while let Ok((server, action)) = receiver.recv() {
                    let launched = matches!(action, Action::Launch(_));
                    let writing_wait = matches!(
                        action,
                        Action::SaveWait { .. } | Action::ClearWait { report: true, .. }
                    );
                    let replying = matches!(
                        action,
                        Action::Resume { .. }
                            | Action::Restart { .. }
                            | Action::RenameAgent { .. }
                            | Action::CloseTerminal { .. }
                            | Action::OpenConversation { .. }
                            | Action::ReviewBranch { .. }
                            | Action::OpenLazygit { .. }
                            | Action::LinkReview { reply: Some(_), .. }
                            | Action::TaskLink { .. }
                    );
                    let result = action_client.apply(action, &server);
                    if launched {
                        let result = result
                            .and_then(|target| target.context("HQ omitted the terminal"))
                            .map_err(|error| error.to_string());
                        opened_target.lock().expect("HQ open lock").push(result);
                        wake();
                    } else if writing_wait {
                        *wait_written.lock().expect("HQ wait lock") =
                            Some(result.map(|_| ()).map_err(|error| error.to_string()));
                        wake();
                    } else if replying {
                        wake();
                    } else if let Err(error) = result {
                        *failed_action.lock().expect("HQ action error lock") =
                            Some(format!("{error:#}"));
                        wake();
                    }
                    let _ = refresh_attention.try_send(());
                }
            })?;
        Ok(Self::group(
            vec![Member {
                retry_archive,
                refresh,
                commands,
                update,
                archive,
                action_error,
                opened,
                wait_result,
                branch_lookups,
                client,
                last_read,
            }],
            "",
        ))
    }

    // Reuse the bounded action refresh queue and the reader's HTTP validator.
    // Activity transitions must never queue multiple reads behind a slow one.
    #[cfg(any(all(target_os = "android", collie_webview), test))]
    pub(crate) fn resume_attention(&self) {
        for member in self.members.iter() {
            let _ = member.refresh.try_send(());
        }
    }

    pub fn review(&self, wake: impl Fn() + Send + Sync + 'static) -> Result<crate::review::Worker> {
        crate::review::Worker::start(self.client_for(&self.primary)?, self.review_members(), wake)
    }

    pub fn epic(&self, wake: impl Fn() + Send + Sync + 'static) -> Result<crate::epic::Worker> {
        crate::epic::Worker::start(self.client_for(&self.primary)?, wake)
    }

    pub fn repos(&self, wake: impl Fn() + Send + 'static) -> Result<crate::repos::Worker> {
        crate::repos::Worker::start(self.client_for(&self.primary)?, wake)
    }

    pub fn folder_check(&self) -> FolderCheck {
        FolderCheck(self.client_for(&self.primary).ok())
    }

    pub fn image_destination(&self) -> ImageDestination {
        ImageDestination(self.members.iter().map(|m| m.client.clone()).collect())
    }

    pub fn wait_clock(&self, wake: impl Fn() + Send + 'static) -> Result<wait_clock::Worker> {
        wait_clock::Worker::start(self.client_for(&self.primary)?, wake)
    }

    pub fn worktree(&self, wake: impl Fn() + Send + 'static) -> Result<crate::worktree::Worker> {
        crate::worktree::Worker::start(self.client_for(&self.primary)?, wake)
    }

    pub fn today(&self, wake: impl Fn() + Send + Sync + 'static) -> Result<crate::today::Worker> {
        crate::today::Worker::start(
            self.client_for(&self.primary)?,
            wake,
            Duration::from_secs(15),
        )
    }

    pub fn folder_check_for(&self, server: &str) -> Option<FolderCheck> {
        Some(FolderCheck(Some(self.client_for(server).ok()?)))
    }

    pub fn repos_for(
        &self,
        server: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<crate::repos::Worker> {
        crate::repos::Worker::start(self.client_for(server)?, wake)
    }

    pub fn wait_clock_for(
        &self,
        server: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<wait_clock::Worker> {
        wait_clock::Worker::start(self.client_for(server)?, wake)
    }

    pub fn worktree_for(
        &self,
        server: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<crate::worktree::Worker> {
        crate::worktree::Worker::start(self.client_for(server)?, wake)
    }

    pub fn resume(
        &self,
        id: &str,
        archived_at: u64,
    ) -> Result<oneshot::Receiver<Result<Target, String>>> {
        ensure!(token_valid(local(id), 32), "Invalid archived session ID");
        let (reply, result) = oneshot::channel();
        self.submit(Action::Resume {
            id: id.into(),
            archived_at,
            reply,
        })
        .context("Could not request session resume")?;
        Ok(result)
    }

    /// Starts a live session again in a new terminal where it was, with HQ's current hooks.
    pub fn restart(&self, id: &str) -> Result<oneshot::Receiver<Result<Target, String>>> {
        ensure!(token_valid(local(id), 32), "Invalid session ID");
        let (reply, result) = oneshot::channel();
        self.submit(Action::Restart {
            id: id.into(),
            reply,
        })
        .context("Could not request the restart")?;
        Ok(result)
    }

    pub fn close_terminal(
        &self,
        target: &Target,
        owner: Option<&Agent>,
        verify_only: bool,
    ) -> Result<oneshot::Receiver<Result<(), String>>> {
        let (reply, received) = oneshot::channel();
        self.submit(Action::CloseTerminal {
            target: target.clone(),
            agent: owner.map(|agent| agent.id.clone()),
            background_viewer: owner.is_some_and(|agent| agent.background_viewer),
            verify_only,
            reply,
        })
        .context("Could not request the terminal close")?;
        Ok(received)
    }

    pub fn open_conversation(
        &self,
        conversation: String,
        label: String,
        anchor: Option<Target>,
    ) -> Result<oneshot::Receiver<Result<Target, String>>> {
        let (reply, received) = oneshot::channel();
        self.submit(Action::OpenConversation {
            conversation,
            label,
            anchor,
            reply,
        })
        .context("Could not request the brief conversation")?;
        Ok(received)
    }

    pub fn agent_seen(&self, id: &str, revision: u64) -> Result<()> {
        ensure!(
            token_valid(local(id), 32) && revision != 0,
            "Invalid agent activity revision"
        );
        self.submit(Action::AgentSeen(id.into(), revision))
            .context("Could not acknowledge the agent update")
    }

    pub fn set_archive_visibility(&self, id: &str, hidden: bool, archived_at: u64) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid agent task ID");
        self.submit(Action::SetArchiveVisibility {
            id: id.into(),
            hidden,
            archived_at,
        })
        .context("Could not change archive visibility")
    }

    pub fn rename_agent(
        &self,
        id: &str,
        name: &str,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    ) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid agent task ID");
        self.submit(Action::RenameAgent {
            id: id.into(),
            name: name.into(),
            reply,
        })
        .context("Could not save the agent task name")
    }

    pub fn launch(&self, launch: Launch) -> Result<()> {
        self.submit(Action::Launch(launch))
            .context("Could not request agent launch")
    }

    pub fn review_branch(
        &self,
        review: crate::worktree::BranchReview,
        reply: tokio::sync::oneshot::Sender<Result<Target, String>>,
    ) -> Result<()> {
        self.submit(Action::ReviewBranch { review, reply })
            .context("Could not request a local branch review")
    }

    pub fn open_lazygit(
        &self,
        anchor: Target,
        reply: oneshot::Sender<Result<Target, String>>,
    ) -> Result<()> {
        self.submit(Action::OpenLazygit { anchor, reply })
            .context("Could not request lazygit")
    }

    pub fn resolve(&self, id: &str) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid HQ question ID");
        self.submit(Action::Resolve(id.into()))
            .context("Could not send question resolution")
    }

    pub fn link_review(&self, id: &str, pr: String, remove: bool) -> Result<()> {
        self.send_link(id, pr, remove, None)
    }

    pub fn save_review_link(
        &self,
        id: &str,
        pr: String,
        reply: oneshot::Sender<Result<(), String>>,
    ) -> Result<()> {
        self.send_link(id, pr, false, Some(reply))
    }

    fn send_link(
        &self,
        id: &str,
        pr: String,
        remove: bool,
        reply: Option<oneshot::Sender<Result<(), String>>>,
    ) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid agent session ID");
        ensure!(
            !pr.is_empty() && pr.len() <= 1024,
            "Enter a pull request URL or owner/repository#number."
        );
        self.submit(Action::LinkReview {
            id: id.into(),
            pr,
            remove,
            reply,
        })
        .context("Could not update the agent's pull request link")
    }

    /// Keeps a link with the conversation, or removes one, answering on `reply`.
    pub fn change_task_link(
        &self,
        id: &str,
        change: TaskLinkChange,
        reply: oneshot::Sender<Result<(), String>>,
    ) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid agent session ID");
        if let TaskLinkChange::Add { url, label } = &change {
            ensure!(
                !url.trim().is_empty() && url.len() <= 2048 && label.len() <= 200,
                "Enter a link of up to 2,048 characters and a label of up to 200."
            );
        }
        self.submit(Action::TaskLink {
            id: id.into(),
            change,
            reply,
        })
        .context("Could not update the task's links")
    }

    pub fn find_branch_pulls(
        &self,
        id: &str,
        reply: oneshot::Sender<Result<BranchPulls, String>>,
    ) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid agent session ID");
        self.member(server_of(id))?
            .branch_lookups
            .try_send(BranchLookup::Pulls {
                id: local(id).into(),
                reply,
            })
            .context("A branch lookup is already queued. Try again shortly.")
    }

    pub fn find_authoring_agents(
        &self,
        key: &str,
        reply: oneshot::Sender<Result<Vec<AuthoringAgent>, String>>,
    ) -> Result<()> {
        ensure!(
            crate::review::pull_url(key).is_some(),
            "Invalid pull request"
        );
        self.member(&self.primary)?
            .branch_lookups
            .try_send(BranchLookup::Authoring {
                server: self.primary.clone(),
                key: key.into(),
                reply,
            })
            .context("A branch lookup is already queued. Try again shortly.")
    }

    pub fn save_wait_until(
        &self,
        target: Target,
        agent: Option<String>,
        note: String,
        until: WaitUntil,
    ) -> Result<()> {
        self.queue_wait(target, agent, note, until, WaitBaseline::Unspecified, None)
    }

    pub fn save_wait_from_editor(
        &self,
        target: Target,
        agent: Option<String>,
        expected_wait: Option<String>,
        note: String,
        until: WaitUntil,
        link: String,
    ) -> Result<()> {
        self.queue_wait(
            target,
            agent,
            note,
            until,
            WaitBaseline::Observed(expected_wait),
            Some(link),
        )
    }

    fn queue_wait(
        &self,
        target: Target,
        agent: Option<String>,
        note: String,
        until: WaitUntil,
        baseline: WaitBaseline,
        link: Option<String>,
    ) -> Result<()> {
        self.submit(Action::SaveWait {
            target,
            agent,
            baseline,
            note,
            until,
            link,
        })
        .context("Could not send the wait")
    }

    pub fn clear_wait(&self, id: &str) -> Result<()> {
        self.queue_clear_wait(id, false)
    }

    pub fn clear_wait_from_editor(&self, id: &str) -> Result<()> {
        self.queue_clear_wait(id, true)
    }

    fn queue_clear_wait(&self, id: &str, report: bool) -> Result<()> {
        ensure!(token_valid(local(id), 32), "Invalid wait ID");
        self.submit(Action::ClearWait {
            id: id.into(),
            report,
        })
        .context("Could not clear the wait")
    }

    pub fn dismiss(&self, id: Option<&str>) -> Result<()> {
        ensure!(
            id.is_none_or(|id| token_valid(local(id), 32)),
            "Invalid notification ID"
        );
        self.submit(Action::Dismiss(id.map(str::to_owned)))
            .context("Could not dismiss the notification")
    }

    pub fn report_url(&self, report: &Report) -> Option<String> {
        let member = self.member(server_of(&report.id)).ok()?;
        member.client.local_target(&report.target).ok()?;
        let id = local(&report.id);
        token_valid(id, 48).then(|| format!("{}/reports/{id}/index.html", member.client.origin))
    }
}

#[derive(Clone)]
pub(crate) struct Client {
    pub(crate) server: String,
    pub(crate) origin: String,
    pub(crate) authorization: String,
    token_file: Option<std::path::PathBuf>,
    pub(crate) agent: ureq::Agent,
}

/// One validator per authenticated reader. Only a decoded response may
/// satisfy a later timer tick. The caller owns the last delivered value.
/// Reset on an explicit action so a previous GET cannot mask its outcome.
#[derive(Default)]
pub(crate) struct SnapshotValidator {
    last: Option<(Uri, ureq::http::HeaderValue)>,
}

impl SnapshotValidator {
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }

    pub(crate) fn read<T>(
        &mut self,
        mut request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
        decode: impl FnOnce(ureq::http::Response<ureq::Body>) -> Result<T>,
    ) -> Result<Option<T>> {
        // Consume before the request so a failure forces a full retry.
        let last = self.last.take();
        let url = request.uri_ref().context("Invalid HQ request")?.clone();
        let sent = last.filter(|(previous, _)| *previous == url);
        if let Some((_, tag)) = &sent {
            request = request.header("If-None-Match", tag);
        }
        let response = request.call().context("Could not reach the HQ service")?;
        let tag = response.headers().get("ETag").cloned();
        if response.status() == 304 {
            ensure!(
                sent.as_ref()
                    .is_some_and(|(_, value)| Some(value) == tag.as_ref()),
                "HQ returned an unmatched snapshot validator"
            );
            self.last = sent;
            return Ok(None);
        }
        let ok = response.status() == 200;
        let data = decode(response)?;
        if ok {
            self.last = tag.map(|tag| (url, tag));
        }
        Ok(Some(data))
    }
}

pub struct FolderCheck(Option<Client>);
pub struct ImageDestination(Vec<Client>);

impl ImageDestination {
    pub const MAX_BYTES: usize = 16 * 1024 * 1024;

    pub fn save(&self, target: &Target, png: &[u8]) -> Result<String> {
        #[derive(Deserialize)]
        struct ImageFile {
            path: String,
        }
        ensure!(
            png.len() <= Self::MAX_BYTES,
            "The clipboard image is larger than 16 MiB."
        );
        let client = self
            .0
            .iter()
            .find(|c| c.server == server_of(&target.session))
            .context("This server has no connected HQ service")?;
        let target = client.local_target(target)?;
        let response = client
            .agent
            .post(format!("{}/v1/terminals/clipboard-image", client.origin))
            .config()
            .timeout_global(Some(Duration::from_secs(9)))
            .http_status_as_error(false)
            .build()
            .query("session", target.session.as_str())
            .query("block", target.block.as_str())
            .header("Authorization", &client.authorization)
            .header("Content-Type", "image/png")
            .send(png)
            .context("Could not save the clipboard image on the Rex host")?;
        let ImageFile { path } = decode(response, 16 * 1024)?;
        let file = std::path::Path::new(&path);
        ensure!(
            path.len() <= 4096
                && !path.chars().any(char::is_control)
                && file.is_absolute()
                && file
                    .file_name()
                    .and_then(|name| name.to_str())
                    // HQ names them collie-image-; an HQ from before the rename, rune-image-.
                    .and_then(|name| {
                        name.strip_prefix("collie-image-")
                            .or_else(|| name.strip_prefix("rune-image-"))?
                            .strip_suffix(".png")
                    })
                    .is_some_and(
                        |id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    ),
            "HQ returned an invalid clipboard image path."
        );
        Ok(path)
    }
}

impl std::fmt::Debug for FolderCheck {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FolderCheck")
            .finish_non_exhaustive()
    }
}

impl FolderCheck {
    pub(crate) async fn verify(self, cwd: String) -> Result<()> {
        tokio::task::spawn_blocking(move || {
            self.0
                .context("This server has no connected HQ service")?
                .post_json_with_timeout::<serde_json::Value>(
                    "/v1/repos/verify-folder",
                    Some(serde_json::json!({ "cwd": cwd })),
                    Duration::from_secs(4),
                )
                .map(|_| ())
                .context("Could not verify the folder on the Rex host")
        })
        .await?
    }
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(
    mut response: ureq::http::Response<ureq::Body>,
    limit: u64,
) -> Result<T> {
    check_status(&mut response)?;
    Ok(response.body_mut().with_config().limit(limit).read_json()?)
}

fn check_status(response: &mut ureq::http::Response<ureq::Body>) -> Result<()> {
    if !response.status().is_success() {
        #[derive(Deserialize)]
        struct Failure {
            message: String,
        }
        let status = response.status();
        let message = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_json::<Failure>()
            .map_or_else(
                |_| format!("HQ returned {status}"),
                |failure| failure.message,
            );
        anyhow::bail!("{message}");
    }
    Ok(())
}

pub fn check_attention(origin: &str, token_file: &std::path::Path) -> Result<Attention> {
    Client::new(origin, token_file)?.attention()
}

#[cfg(all(feature = "android-client", any(target_os = "android", test)))]
pub(crate) fn check_forwarded_attention(origin: &str, token: &str) -> Result<()> {
    Client::with_token(origin, token)?.read_attention(Duration::from_secs(15))?;
    Ok(())
}

impl Client {
    fn new(origin: &str, token_file: &std::path::Path) -> Result<Self> {
        let token = std::fs::read_to_string(token_file).context("Cannot read HQ token file")?;
        let mut client = Self::with_token(origin, token.trim())?;
        client.token_file = Some(token_file.to_owned());
        Ok(client)
    }

    fn with_token(origin: &str, token: &str) -> Result<Self> {
        let uri: Uri = origin.parse().context("Invalid HQ URL")?;
        ensure!(
            uri.scheme_str() == Some("http")
                && uri.host() == Some("127.0.0.1")
                && uri.port_u16().is_some_and(|port| port != 0)
                && uri.path() == "/"
                && uri.query().is_none()
                && !origin.contains('@'),
            "HQ URL must point to a forwarded port on 127.0.0.1"
        );
        ensure!(token_valid(token, 64), "Invalid HQ token");
        Ok(Self {
            server: String::new(),
            origin: origin.trim_end_matches('/').to_owned(),
            authorization: format!("Bearer {token}"),
            token_file: None,
            agent: ureq::Agent::config_builder()
                .max_redirects(0)
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(3)))
                .build()
                .into(),
        })
    }

    fn branch_pulls(&self, id: &str) -> Result<BranchPulls> {
        let response = self
            .agent
            .get(format!("{}/v1/agents/{id}/pulls/branch", self.origin))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(25)))
            .build()
            .header("Authorization", &self.authorization)
            .call()
            .context("Could not look up pull requests by branch")?;
        decode(response, 64 * 1024)
    }

    fn authoring_agents(&self, key: &str) -> Result<Vec<AuthoringAgent>> {
        let response = self
            .agent
            .get(format!("{}/v1/review/authoring-agents", self.origin))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .query("key", key)
            .header("Authorization", &self.authorization)
            .call()
            .context("Could not look up the authoring agent")?;
        decode(response, 256 * 1024)
    }

    fn attention(&self) -> Result<Attention> {
        self.read_attention(Duration::from_secs(3))
    }

    fn read_attention(&self, timeout: Duration) -> Result<Attention> {
        self.poll_attention(timeout, &mut SnapshotValidator::default())?
            .context("HQ omitted the requested snapshot")
    }

    // Workspace endpoints return actionable JSON details for failed requests.
    pub(crate) fn workspace_request(
        &self,
        path: &str,
    ) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent
            .get(format!("{}{path}", self.origin))
            .config()
            .http_status_as_error(false)
            .build()
            .header("Authorization", &self.authorization)
    }

    fn poll_attention(
        &self,
        timeout: Duration,
        validator: &mut SnapshotValidator,
    ) -> Result<Option<Attention>> {
        // Connection setup needs the original HTTP status on a rejected token.
        let request = self
            .agent
            .get(format!("{}/v1/attention?scope=live", self.origin))
            .config()
            .timeout_global(Some(timeout))
            .build()
            .header("Authorization", &self.authorization);
        validator.read(request, |mut response| {
            ensure!(
                response.status() == 200,
                "Unexpected HQ attention status {}",
                response.status()
            );
            Ok(response.body_mut().read_json()?)
        })
    }

    fn apply(&self, action: Action, server: &str) -> Result<Option<OpenedTarget>> {
        let (path, error) = match action {
            Action::Resolve(id) => (
                format!("/v1/questions/{id}/resolve"),
                "Could not resolve the HQ question",
            ),
            Action::ClearWait { id, .. } => {
                (format!("/v1/waits/{id}/clear"), "Could not clear the wait")
            }
            Action::Dismiss(id) => (
                format!(
                    "/v1/notifications/{}/dismiss",
                    id.as_deref().unwrap_or("all")
                ),
                "Could not dismiss the notification",
            ),
            Action::SaveWait {
                target,
                agent,
                baseline,
                note,
                until,
                link,
            } => {
                let mut body = until.wire();
                if let Some(link) = link {
                    body["link"] = link.into();
                }
                body["session"] = target.session.into();
                body["block"] = target.block.into();
                body["agent"] = agent.into();
                body["note"] = note.into();
                if let WaitBaseline::Observed(expected) = baseline {
                    body["expected_wait"] = expected.into();
                }
                self.post_json::<serde_json::Value>("/v1/waits", Some(body))?;
                return Ok(None);
            }
            Action::Resume {
                id,
                archived_at,
                reply,
            } => {
                let resumed = self
                    .post_json(
                        &format!("/v1/agents/{id}/resume"),
                        Some(serde_json::json!({ "archived_at": archived_at })),
                    )
                    .map_err(|error| error.to_string());
                let _ = reply.send(resumed.map(|target| servers::qualified_target(server, target)));
                return Ok(None);
            }
            Action::Restart { id, reply } => {
                // HQ waits for the old process to exit before it resumes the conversation.
                let restarted = self
                    .post_json_with_timeout(
                        &format!("/v1/agents/{id}/restart"),
                        None,
                        Duration::from_secs(30),
                    )
                    .map_err(|error| error.to_string());
                let _ =
                    reply.send(restarted.map(|target| servers::qualified_target(server, target)));
                return Ok(None);
            }
            Action::CloseTerminal {
                target,
                agent,
                background_viewer,
                verify_only,
                reply,
            } => {
                if !reply.is_closed() {
                    let result = self
                        .post_json::<serde_json::Value>(
                            "/v1/terminals/close",
                            Some(serde_json::json!({
                                "session": target.session,
                                "block": target.block,
                                "agent": agent,
                                "background_viewer": background_viewer,
                                "verify_only": verify_only,
                            })),
                        )
                        .map(|_| ())
                        .map_err(|error| error.to_string());
                    let _ = reply.send(result);
                }
                return Ok(None);
            }
            Action::OpenConversation {
                conversation,
                label,
                anchor,
                reply,
            } => {
                if !reply.is_closed() {
                    let result = self.post_json(
                        "/v1/today/conversation",
                        Some(serde_json::json!({"conversation": conversation, "label": label, "anchor": anchor})),
                    ).map_err(|error| error.to_string());
                    let _ =
                        reply.send(result.map(|target| servers::qualified_target(server, target)));
                }
                return Ok(None);
            }
            Action::SetArchiveVisibility {
                id,
                hidden,
                archived_at,
            } => {
                self.post_json::<serde_json::Value>(
                    &format!("/v1/agents/{id}/archive-visibility"),
                    Some(serde_json::json!({"hidden": hidden, "archived_at": archived_at})),
                )?;
                return Ok(None);
            }
            Action::AgentSeen(id, revision) => {
                self.post_json::<serde_json::Value>(
                    &format!("/v1/agents/{id}/seen"),
                    Some(serde_json::json!({"revision": revision})),
                )?;
                return Ok(None);
            }
            Action::RenameAgent { id, name, reply } => {
                let result = self
                    .post_json::<serde_json::Value>(
                        &format!("/v1/agents/{id}/name"),
                        Some(serde_json::json!({"name": name})),
                    )
                    .map(|_| ())
                    .map_err(|error| error.to_string());
                let _ = reply.send(result);
                return Ok(None);
            }
            Action::Launch(launch) => {
                let needs_checkout = launch.review.is_some() && launch.cwd.trim().is_empty();
                let split = launch.split_anchor.is_some();
                let path = if split {
                    "/v1/agents/split"
                } else {
                    "/v1/agents"
                };
                let body = serde_json::to_value(launch)?;
                // Allow time for a cold repository scan before the Rex launch.
                let timeout = Duration::from_secs(if needs_checkout { 24 } else { 12 });
                let response = self.post(path, Some(body), timeout)?;
                if split && response.status().as_u16() == 404 {
                    anyhow::bail!(
                        "This HQ service does not support split launches. Update HQ on the Rex host."
                    );
                }
                let mut opened: OpenedTarget = decode(response, 64 * 1024)?;
                opened.target = servers::qualified_target(server, opened.target);
                return Ok(Some(opened));
            }
            Action::ReviewBranch { review, reply } => {
                let result = serde_json::to_value(review)
                    .context("Invalid branch review")
                    .and_then(|body| self.post_json("/v1/worktree/tuicr", Some(body)))
                    .map_err(|error| error.to_string());
                let _ = reply.send(result.map(|target| servers::qualified_target(server, target)));
                return Ok(None);
            }
            Action::OpenLazygit { anchor, reply } => {
                let result = (|| {
                    let response = self.post(
                        "/v1/worktree/lazygit",
                        Some(serde_json::to_value(anchor)?),
                        Duration::from_secs(12),
                    )?;
                    ensure!(
                        response.status().as_u16() != 404,
                        "Update HQ on the Rex host to open lazygit from Collie."
                    );
                    decode(response, 64 * 1024)
                })()
                .map_err(|error| error.to_string());
                let _ = reply.send(result.map(|target| servers::qualified_target(server, target)));
                return Ok(None);
            }
            Action::TaskLink { id, change, reply } => {
                let body = match change {
                    TaskLinkChange::Add { url, label } => {
                        serde_json::json!({"url": url, "label": label})
                    }
                    TaskLinkChange::Remove { link } => {
                        serde_json::json!({"id": link, "remove": true})
                    }
                };
                let result = self
                    .post_json::<serde_json::Value>(&format!("/v1/agents/{id}/links"), Some(body));
                let _ = reply.send(result.map(|_| ()).map_err(|error| error.to_string()));
                return Ok(None);
            }
            Action::LinkReview {
                id,
                pr,
                remove,
                reply,
            } => {
                let body = serde_json::json!({"pr": pr, "remove": remove});
                let result = self
                    .post_json::<serde_json::Value>(&format!("/v1/agents/{id}/pulls"), Some(body));
                if let Some(reply) = reply {
                    let _ = reply.send(result.map(|_| ()).map_err(|error| error.to_string()));
                } else {
                    result?;
                }
                return Ok(None);
            }
        };
        let mut response = self
            .post(&path, None, Duration::from_secs(3))
            .context(error)?;
        check_status(&mut response).context(error)?;
        Ok(None)
    }

    fn post_json<T: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T> {
        self.post_json_with_timeout(route, body, Duration::from_secs(12))
    }

    fn post_json_with_timeout<T: serde::de::DeserializeOwned>(
        &self,
        route: &str,
        body: Option<serde_json::Value>,
        timeout: Duration,
    ) -> Result<T> {
        decode(self.post(route, body, timeout)?, 64 * 1024)
    }

    fn post(
        &self,
        route: &str,
        body: Option<serde_json::Value>,
        timeout: Duration,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let request = self
            .agent
            .post(format!("{}{route}", self.origin))
            .config()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .build()
            .header("Authorization", &self.authorization);
        match body {
            Some(body) => request.send_json(body),
            None => request.send_empty(),
        }
        .context("Could not reach the HQ service")
    }
}
