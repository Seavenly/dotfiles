//! The authenticated Review connection runs independently of HQ attention.
use crate::{
    backend::Target,
    hq::Client,
    review_diff::Diff,
    server_id::{local, qualify, server_of},
    worktree::{DiffScope, ReportPatch},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use ureq::http::Response;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Focus {
    pub key: String,
    pub file: String,
    pub find: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Link {
    pub key: String,
    pub agent: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lane {
    Team,
    Mine,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pull {
    pub key: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub draft: bool,
    pub decision: String,
    pub updated: String,
    pub updated_at: Option<u64>,
    pub lane: Lane,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(flatten)]
    pub labels: Labels,
    pub snoozed_until: Option<String>,
    #[serde(default)]
    pub held_by_bot: bool,
    pub bot_note: Option<String>,
    pub review_gate_label: Option<String>,
    pub unanswered: Option<usize>,
    #[serde(default)]
    pub signals: PullSignals,
    #[serde(default)]
    pub has_seen_mark: bool,
    pub feedback_seen_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct PullSignals {
    pub conflicts: bool,
    pub checks: Option<PullChecks>,
    pub human_approval: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullChecks {
    Failing,
    Running,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Labels {
    #[serde(default, rename = "labels")]
    pub names: Vec<String>,
    #[serde(default, rename = "label_colors")]
    pub colors: BTreeMap<String, String>,
}

pub fn pull_url(key: &str) -> Option<String> {
    let (repo, number) = key.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    let number = pull_number(owner, name, number)?;
    Some(format!("https://github.com/{repo}/pull/{number}"))
}

pub fn pull_reference(input: &str) -> Option<String> {
    let input = input.trim();
    let (owner, repo, number) = if input.starts_with("https://") {
        let uri: ureq::http::Uri = input.split('#').next()?.parse().ok()?;
        if uri.scheme_str() != Some("https")
            || !uri.authority()?.as_str().eq_ignore_ascii_case("github.com")
        {
            return None;
        }
        let mut path = uri
            .path()
            .trim_end_matches('/')
            .strip_prefix('/')?
            .split('/');
        let owner = path.next()?;
        let repo = path.next()?;
        if path.next()? != "pull" {
            return None;
        }
        let number = path.next()?;
        if !matches!(path.next(), None | Some("files" | "commits" | "checks"))
            || path.next().is_some()
        {
            return None;
        }
        let number = pull_number(owner, repo, number)?;
        (
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase(),
            number,
        )
    } else {
        let (repo, number) = input.split_once('#')?;
        let (owner, repo) = repo.split_once('/')?;
        let number = pull_number(owner, repo, number)?;
        (
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase(),
            number,
        )
    };
    Some(format!("{owner}/{repo}#{number}"))
}

fn pull_number(owner: &str, repo: &str, digits: &str) -> Option<u64> {
    let valid_owner = (1..=100).contains(&owner.len())
        && owner.as_bytes()[0].is_ascii_alphanumeric()
        && owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-');
    let valid_repo = (1..=100).contains(&repo.len())
        && !matches!(repo, "." | "..")
        && repo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c));
    if !valid_owner
        || !valid_repo
        || digits.len() > 10
        || !digits.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok().filter(|number| *number > 0)
}

#[cfg(test)]
mod reference_tests {
    use super::pull_reference;

    #[test]
    fn canonicalizes_explicit_github_pr_references() {
        for input in [
            "Sample/Alpha#17",
            " https://github.com/Sample/Alpha/pull/17/ ",
            "https://GitHub.com/Sample/Alpha/pull/17/files?diff=split#abc",
        ] {
            assert_eq!(pull_reference(input).as_deref(), Some("sample/alpha#17"));
        }
        for input in [
            "https://github.com.example.test/sample/alpha/pull/17",
            "https://github.com@elsewhere.test/sample/alpha/pull/17",
            "https://github.com/sample/alpha/issues/17",
            "https://github.com/sample/alpha/pull/17/../18",
            "sample/alpha#0",
            "sample/alpha#+17",
            "sample/alpha#17171717171",
            "sample/../#17",
        ] {
            assert_eq!(pull_reference(input), None, "{input}");
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RegistryEntry {
    pub slug: String,
    pub key: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AgentReview {
    pub slug: String,
    pub title: String,
    pub branch: String,
    pub worktree: String,
    #[serde(default)]
    pub checkout_root: Option<String>,
    pub status: String,
    pub health: String,
    pub kind: Option<String>,
    pub revision: Option<String>,
    pub token: Option<String>,
    pub pinned_range: Option<PinnedRange>,
    pub session_slug: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PinnedRange {
    pub base: String,
    pub head: String,
}

impl PinnedRange {
    pub fn abbreviated(&self) -> String {
        let base = self.base.get(..8).unwrap_or(&self.base);
        let head = self.head.get(..8).unwrap_or(&self.head);
        format!("{base}…{head}")
    }
}

pub fn commit_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub struct LoadedPatch {
    pub diff: Diff,
    pub local_range: Option<PinnedRange>,
    pub context_source: Option<DiffContextSource>,
}

pub struct DiffContextSource {
    pub ticket: String,
    pub old: bool,
    pub revision: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextTake {
    First,
    Last,
    All,
}

#[derive(Debug)]
pub struct ContextRequest {
    pub ticket: String,
    pub path: String,
    pub old: bool,
    pub start: u32,
    pub end: Option<u32>,
    pub take: ContextTake,
}

#[derive(Debug, Deserialize)]
pub struct ContextLines {
    pub start: u32,
    pub total: u32,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentScope {
    pub slug: String,
    pub range: PinnedRange,
    pub session: String,
}

#[derive(Debug, Deserialize)]
pub struct PinnedComments {
    session: Option<String>,
    pub comments: Vec<LocalComment>,
    pub limited: bool,
}

#[derive(Debug, Deserialize)]
pub struct LocalComment {
    pub id: String,
    pub path: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub old: bool,
    pub kind: String,
    pub author: String,
    pub body: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct OpenDiff {
    pub key: String,
    #[serde(flatten)]
    pub target: Target,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Feed {
    pub repositories: Vec<String>,
    pub pulls: Vec<Pull>,
    /// Open pull requests that tasks link and the queue's searches don't return, such as one
    /// in a repository Review doesn't watch: only for how a task's PRs stand, never queued.
    #[serde(default)]
    pub linked_pulls: Vec<Pull>,
    pub registry: Vec<RegistryEntry>,
    #[serde(default)]
    pub agent_reviews: Vec<AgentReview>,
    #[serde(default)]
    pub open_diffs: Vec<OpenDiff>,
    #[serde(default)]
    pub review_terminals: Vec<Target>,
    pub errors: Vec<String>,
    #[serde(default)]
    pub sources: Option<FeedSources>,
    pub updated: Option<u64>,
    pub refreshing: bool,
    pub resumes_at: Option<String>,
    #[serde(default)]
    pub omitted_pulls: usize,
    #[serde(default)]
    pub search_limits: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FeedSource {
    GitHub,
    Saved,
    Agents,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct FeedSources {
    github: SourceStatus,
    saved: SourceStatus,
    agents: SourceStatus,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct SourceStatus {
    errors: Vec<String>,
    refreshing: bool,
}

impl Feed {
    /// How the pull request `key` stands, from the queue or the PRs tasks link.
    pub fn pull(&self, key: &str) -> Option<&Pull> {
        self.pulls
            .iter()
            .chain(&self.linked_pulls)
            .find(|pull| pull.key == key)
    }

    fn status(&self, source: FeedSource) -> Option<&SourceStatus> {
        let sources = self.sources.as_ref()?;
        Some(match source {
            FeedSource::GitHub => &sources.github,
            FeedSource::Saved => &sources.saved,
            FeedSource::Agents => &sources.agents,
        })
    }

    pub fn errors_for(&self, source: FeedSource) -> impl Iterator<Item = &str> {
        let status = self.status(source);
        let errors = status.map_or(self.errors.as_slice(), |status| status.errors.as_slice());
        errors.iter().map(String::as_str).filter(move |message| {
            if status.is_some() {
                return true;
            }
            // Older HQ versions combined these errors using stable source prefixes.
            let legacy_source = if message.starts_with("tuicr · ") {
                FeedSource::Saved
            } else if message.starts_with("Local reviews · ") {
                FeedSource::Agents
            } else {
                FeedSource::GitHub
            };
            source == legacy_source
        })
    }

    pub fn refreshing_for(&self, source: FeedSource) -> bool {
        self.status(source)
            .map_or(self.refreshing, |status| status.refreshing)
    }
}

#[derive(Debug, Deserialize)]
pub struct Overview {
    pub key: String,
    pub title: String,
    pub author: String,
    pub base: String,
    pub head: String,
    pub draft: bool,
    pub state: String,
    pub decision: String,
    pub mergeable: String,
    pub added: u64,
    pub removed: u64,
    pub files: u64,
    pub checks: Checks,
    #[serde(flatten)]
    pub labels: Labels,
    pub excerpt: String,
    /// The whole description as Markdown, without its HTML comments; an older HQ sends
    /// only `excerpt`.
    #[serde(default)]
    pub description: String,
    pub discussion: Option<Discussion>,
    pub discussion_error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Checks {
    pub passing: usize,
    pub pending: usize,
    pub failed: usize,
    pub failures: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Discussion {
    pub open_threads: usize,
    pub older_threads: bool,
    #[serde(default)]
    pub feedback_incomplete: bool,
    pub threads: Vec<Thread>,
    pub conversation: Vec<Note>,
}

#[derive(Debug, Deserialize)]
pub struct Thread {
    pub id: String,
    pub path: String,
    pub line: Option<u32>,
    pub old: bool,
    pub outdated: bool,
    #[serde(default)]
    pub context: Option<ThreadContext>,
    pub replies: u64,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub feedback_times: Vec<String>,
    #[serde(default)]
    pub feedback_notes: Vec<Note>,
    #[serde(flatten)]
    pub note: Note,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ThreadContext {
    pub text: Option<String>,
}

impl Thread {
    pub fn last_activity(&self) -> &str {
        if self.updated.is_empty() {
            &self.note.at
        } else {
            &self.updated
        }
    }

    pub fn displayed_note(&self, seen_at: Option<&str>) -> &Note {
        seen_at
            .and_then(|cutoff| {
                self.feedback_notes
                    .iter()
                    .find(|note| note.at.as_str() > cutoff)
            })
            .unwrap_or(&self.note)
    }

    pub fn new_feedback(&self, seen_at: Option<&str>) -> usize {
        seen_at.map_or(0, |cutoff| {
            self.feedback_times
                .iter()
                .filter(|time| time.as_str() > cutoff)
                .count()
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct Note {
    pub author: String,
    pub body: String,
    #[serde(default)]
    pub copy_body: Option<String>,
    #[serde(default)]
    pub copy_complete: bool,
    #[serde(default)]
    pub at: String,
    pub url: Option<String>,
    pub verdict: Option<String>,
    #[serde(default)]
    pub fresh: bool,
}

impl Note {
    pub fn is_new(&self, seen_at: Option<&str>) -> bool {
        self.fresh && seen_at.is_some_and(|cutoff| self.at.as_str() > cutoff)
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Snooze {
    NextWorkday,
    Week,
    Clear,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentReviewAction {
    Approve,
    Unapprove,
    Remove,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum TuicrSource {
    RestorePinned {
        slug: String,
        #[serde(flatten)]
        range: PinnedRange,
        expected: Target,
    },
    Pinned {
        slug: String,
        #[serde(flatten)]
        range: PinnedRange,
    },
    Saved {
        slug: String,
    },
    Pull {
        pr: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        agent: Option<Target>,
    },
}

impl TuicrSource {
    pub fn pin(&self) -> Option<&PinnedRange> {
        match self {
            Self::Pinned { range, .. } | Self::RestorePinned { range, .. } => Some(range),
            _ => None,
        }
    }
}

pub enum Action {
    Watch(Option<Duration>),
    Refresh,
    Snooze {
        key: String,
        duration: Snooze,
    },
    MarkSeen {
        key: String,
        clear: bool,
    },
    AgentReview {
        slug: String,
        revision: String,
        operation: AgentReviewAction,
    },
    Diff {
        request: u64,
        key: String,
    },
    Context(u64, ContextRequest),
    PinnedComments(CommentScope),
    PinnedDiff {
        request: u64,
        slug: String,
        range: PinnedRange,
    },
    LocalDiff {
        request: u64,
        target: Target,
        root: String,
        scope: DiffScope,
        context: Option<u8>,
        range: Option<PinnedRange>,
    },
    WorktreeEditor(u64, WorktreeLine),
    OpenTuicr {
        request: u64,
        source: TuicrSource,
    },
    Overview {
        key: String,
        refresh: bool,
    },
}

pub enum Update {
    Feed(Result<Feed, String>),
    AgentReview(String, Result<Feed, String>),
    Diff(u64, Result<LoadedPatch, String>),
    Context(u64, Result<ContextLines, String>),
    WorktreeEditor(u64, Result<Target, String>),
    PinnedComments(CommentScope, Result<PinnedComments, String>),
    Tuicr(u64, Result<Target, String>),
    Overview(String, Result<Box<Overview>, String>),
}

#[derive(Serialize)]
pub struct WorktreeLine {
    #[serde(flatten)]
    pub target: Target,
    pub root: String,
    pub file: String,
    pub line: u32,
    pub text: String,
}

// Hosted reviews use the primary. Worktree operations follow their terminal,
// and a context ticket follows the server that issued the diff.
#[derive(Clone)]
struct Owners(Arc<Mutex<Vec<Client>>>);
impl Owners {
    fn for_id(&self, id: &str) -> Result<Client> {
        // Never hold the membership lock during a network request.
        self.0
            .lock()
            .expect("Review owners lock")
            .iter()
            .find(|c| c.server == server_of(id))
            .cloned()
            .context("This server has no connected HQ service")
    }
}

pub struct Worker {
    primary: String,
    owners: Owners,
    feed: mpsc::SyncSender<Action>,
    patch: ReadRequests<Action>,
    context: ReadRequests<(u64, ContextRequest)>,
    launch: mpsc::SyncSender<Action>,
    comments: mpsc::SyncSender<Action>,
    overview: ReadRequests<OverviewRequest>,
    results: mpsc::Receiver<Update>,
}

struct OverviewRequest {
    key: String,
    refresh: bool,
}

struct ReadRequests<T> {
    latest: Arc<Mutex<Option<T>>>,
    signal: mpsc::SyncSender<()>,
}

impl<T: Send + 'static> ReadRequests<T> {
    fn start(
        name: &str,
        deliver: mpsc::Sender<Update>,
        wake: Arc<impl Fn() + Send + Sync + 'static>,
        read: impl Fn(T) -> Update + Send + 'static,
    ) -> Result<Self> {
        let (signal, pending) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new(None::<T>));
        let requests = latest.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                while pending.recv().is_ok() {
                    let request = requests.lock().expect("Review read queue").take();
                    let Some(request) = request else { continue };
                    if deliver.send(read(request)).is_err() {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self { latest, signal })
    }

    fn send(&self, replace: impl FnOnce(Option<T>) -> T) -> Result<()> {
        {
            let mut latest = self.latest.lock().expect("Review read queue");
            *latest = Some(replace(latest.take()));
        }
        match self.signal.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(())) => bail!("The Review details reader stopped"),
        }
    }

    fn clear(&self) {
        self.latest.lock().expect("Review read queue").take();
    }
}

impl Worker {
    pub(crate) fn refresh_members(&self, hq: &crate::hq::Worker) {
        if self.primary == hq.primary_server() {
            *self.owners.0.lock().expect("Review owners lock") = hq.review_members();
        }
    }

    pub fn primary_server(&self) -> &str {
        &self.primary
    }

    pub(crate) fn start(
        client: Client,
        members: Vec<Client>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let primary = client.server.clone();
        let owners = Owners(Arc::new(Mutex::new(members)));
        let (deliver, results) = mpsc::channel();
        let wake = Arc::new(wake);
        let (feed, feed_actions) = mpsc::sync_channel(8);
        let feed_client = client.clone();
        let feed_deliver = deliver.clone();
        let feed_wake = wake.clone();
        std::thread::Builder::new()
            .name("review-feed-client".into())
            .spawn(move || {
                let mut interval = None;
                let mut previous = None;
                let mut validator = crate::hq::SnapshotValidator::default();
                let mut retry = crate::polling::WorkspaceRetry::default();
                loop {
                    let action = if let Some(interval) = interval {
                        let delay = retry.delay(crate::polling::current().workspace(interval));
                        crate::hq::passive_read(&feed_actions, delay, None)
                    } else {
                        feed_actions
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    };
                    // Changing between the sidebar and Review only adjusts the
                    // polling interval. Keep validating the same visible feed.
                    if let Ok(request) = &action
                        && !matches!(request, Action::Watch(Some(_)))
                    {
                        validator.reset();
                    }
                    let result = match action {
                        Ok(Action::Watch(value)) => {
                            interval = value;
                            if interval.is_none() {
                                retry = Default::default();
                                previous = None;
                                continue;
                            }
                            poll_feed(&feed_client, &mut validator)
                        }
                        Ok(Action::Refresh) => refresh_feed(&feed_client).map(Some),
                        Ok(Action::Snooze { key, duration }) => mutate_feed(
                            &feed_client,
                            "snooze",
                            serde_json::json!({"key": key, "duration": duration}),
                        ).map(Some),
                        Ok(Action::MarkSeen { key, clear }) => mutate_feed(
                            &feed_client,
                            "seen",
                            serde_json::json!({"key": key, "clear": clear}),
                        ).map(Some),
                        Ok(Action::AgentReview {
                            slug,
                            revision,
                            operation,
                        }) => {
                            let result = mutate_feed(
                                &feed_client,
                                "agent-review",
                                serde_json::json!({"slug": slug, "revision": revision, "operation": operation}),
                            )
                            .map_err(message);
                            if let Ok(feed) = &result {
                                retry.record(true);
                                previous = Some(Ok(feed.clone()));
                            }
                            if feed_deliver.send(Update::AgentReview(slug, result)).is_err() {
                                break;
                            }
                            feed_wake();
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => poll_feed(&feed_client, &mut validator),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Ok(_) => continue,
                    };
                    retry.record(result.is_ok());
                    let Some(result) = result.transpose() else { continue; };
                    let result = result.map_err(message);
                    if previous.as_ref() != Some(&result) {
                        previous = Some(result.clone());
                        if feed_deliver.send(Update::Feed(result)).is_err() {
                            break;
                        }
                        feed_wake();
                    }
                }
            })?;

        let overview_client = client.clone();
        let overview = ReadRequests::start(
            "review-overview-client",
            deliver.clone(),
            wake.clone(),
            move |OverviewRequest { key, refresh }| {
                let result = fetch_overview(&overview_client, &key, refresh)
                    .map(Box::new)
                    .map_err(message);
                Update::Overview(key, result)
            },
        )?;

        let (comments, comment_actions) = mpsc::sync_channel(1);
        let comment_deliver = deliver.clone();
        let comment_client = client.clone();
        let comment_wake = wake.clone();
        std::thread::Builder::new()
            .name("review-comments-client".into())
            .spawn(move || {
                while let Ok(Action::PinnedComments(scope)) = comment_actions.recv() {
                    let result = fetch_pinned_comments(&comment_client, &scope).map_err(message);
                    if comment_deliver
                        .send(Update::PinnedComments(scope, result))
                        .is_err()
                    {
                        break;
                    }
                    comment_wake();
                }
            })?;
        let patch_client = client.clone();
        let patch_owners = owners.clone();
        let patch = ReadRequests::start(
            "review-patch-client",
            deliver.clone(),
            wake.clone(),
            move |action| fetch_patch(&patch_client, &patch_owners, action),
        )?;
        let context_clients = owners.clone();
        let context = ReadRequests::start(
            "review-context-client",
            deliver.clone(),
            wake.clone(),
            move |(request, context): (u64, ContextRequest)| {
                Update::Context(
                    request,
                    context_clients
                        .for_id(&context.ticket)
                        .and_then(|c| fetch_context(&c, &context))
                        .map_err(message),
                )
            },
        )?;
        let launch_clients = owners.clone();
        let (launch, launch_actions) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("review-launch-client".into())
            .spawn(move || {
                while let Ok(action) = launch_actions.recv() {
                    let result = match action {
                        Action::WorktreeEditor(request, line) => Update::WorktreeEditor(
                            request,
                            launch_clients
                                .for_id(&line.target.session)
                                .and_then(|c| open_worktree_editor(&c, line))
                                .map_err(message),
                        ),
                        Action::OpenTuicr { request, source } => {
                            Update::Tuicr(request, open_tuicr(&client, source).map_err(message))
                        }
                        _ => continue,
                    };
                    if deliver.send(result).is_err() {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self {
            primary,
            owners,
            feed,
            patch,
            context,
            launch,
            comments,
            overview,
            results,
        })
    }

    pub fn send(&self, action: Action) -> Result<()> {
        let sender = match action {
            Action::Watch(_)
            | Action::Refresh
            | Action::Snooze { .. }
            | Action::MarkSeen { .. }
            | Action::AgentReview { .. } => &self.feed,
            Action::Overview { key, refresh } => {
                return self.overview.send(|pending| {
                    let refresh = refresh
                        || pending.is_some_and(|pending| pending.key == key && pending.refresh);
                    OverviewRequest { key, refresh }
                });
            }
            Action::PinnedComments(_) => &self.comments,
            Action::WorktreeEditor(..) | Action::OpenTuicr { .. } => &self.launch,
            Action::Diff { .. } | Action::PinnedDiff { .. } | Action::LocalDiff { .. } => {
                return self.patch.send(|_| action);
            }
            Action::Context(id, context) => return self.context.send(|_| (id, context)),
        };
        sender
            .try_send(action)
            .context("Review is busy. Try again shortly.")
    }

    pub fn cancel_patch_reads(&self) {
        self.patch.clear();
        self.context.clear();
    }

    pub fn updates(&self) -> impl Iterator<Item = Update> + '_ {
        self.results.try_iter()
    }
}

fn fetch_patch(client: &Client, owners: &Owners, action: Action) -> Update {
    let (request, result) = match action {
        Action::Diff { request, key } => (request, fetch_diff(client, &key)),
        Action::PinnedDiff {
            request,
            slug,
            range,
        } => (request, fetch_pinned_diff(client, &slug, &range)),
        Action::LocalDiff {
            request,
            target,
            root,
            scope,
            context,
            range,
        } => (
            request,
            owners.for_id(&target.session).and_then(|c| {
                fetch_local_diff(&c, &target, &root, &scope, context, range.as_ref())
            }),
        ),
        _ => unreachable!("Only read-only patch requests enter the patch queue"),
    };
    Update::Diff(request, result.map_err(message))
}

fn message(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn checked(mut response: Response<ureq::Body>) -> Result<Response<ureq::Body>> {
    #[derive(Deserialize)]
    struct Failure {
        message: String,
    }
    if !response.status().is_success() {
        let status = response.status();
        let message = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_json::<Failure>()
            .map_or_else(
                |_| format!("HQ Review returned {status}."),
                |failure| failure.message,
            );
        bail!("{message}");
    }
    Ok(response)
}

fn poll_feed(
    client: &Client,
    validator: &mut crate::hq::SnapshotValidator,
) -> Result<Option<Feed>> {
    validator.read(client.workspace_request("/v1/review"), |response| {
        read_feed(client, response)
    })
}

fn refresh_feed(client: &Client) -> Result<Feed> {
    let response = client
        .agent
        .post(format!("{}/v1/review/refresh", client.origin))
        .config()
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .send_empty()
        .context("Could not reach HQ Review")?;
    read_feed(client, response)
}

fn read_feed(client: &Client, response: Response<ureq::Body>) -> Result<Feed> {
    let mut feed: Feed = checked(response)?
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_json()?;
    for target in feed
        .review_terminals
        .iter_mut()
        .chain(feed.open_diffs.iter_mut().map(|d| &mut d.target))
    {
        *target = client.qualify_target(target.clone());
    }
    Ok(feed)
}

fn mutate_feed(client: &Client, action: &str, body: serde_json::Value) -> Result<Feed> {
    let response = client
        .agent
        .post(format!("{}/v1/review/{action}", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .send_json(body)
        .context("Could not update the Review queue")?;
    read_feed(client, response)
}

fn query_key(key: &str) -> Result<String> {
    ensure!(
        key.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/#-._".contains(&c)),
        "Invalid pull request."
    );
    Ok(key.replace('#', "%23"))
}

fn fetch_overview(client: &Client, key: &str, refresh: bool) -> Result<Overview> {
    let query = query_key(key)?;
    let resource = if refresh {
        "/v1/review/pull/refresh"
    } else {
        "/v1/review/pull"
    };
    let response = client
        .agent
        .get(format!("{}{resource}?{query}", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(18)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not fetch PR details")?;
    let overview: Overview = checked(response)?
        .body_mut()
        .with_config()
        // HQ bounds each reply preview, the thread count, and the raw text kept for copy.
        .limit(5 * 1024 * 1024)
        .read_json()?;
    ensure!(
        overview.key == key,
        "HQ returned details for another pull request."
    );
    Ok(overview)
}

fn fetch_diff(client: &Client, key: &str) -> Result<LoadedPatch> {
    let query = query_key(key)?;
    let response = client
        .agent
        .get(format!("{}/v1/review/diff?{query}", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(65)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not fetch the pull request diff")?;
    read_patch(client, response).context("Could not read the pull request patch")
}

fn fetch_context(client: &Client, request: &ContextRequest) -> Result<ContextLines> {
    let mut query = vec![
        ("ticket", local(&request.ticket)),
        ("path", request.path.as_str()),
        ("side", if request.old { "old" } else { "new" }),
        (
            "take",
            match request.take {
                ContextTake::First => "first",
                ContextTake::Last => "last",
                ContextTake::All => "all",
            },
        ),
    ];
    let start = request.start.to_string();
    query.push(("start", &start));
    let end = request.end.map(|line| line.to_string());
    if let Some(end) = &end {
        query.push(("end", end));
    }
    let response = client
        .agent
        .get(format!("{}/v1/review/diff-context", client.origin))
        .query_pairs(query)
        .config()
        .timeout_global(Some(Duration::from_secs(9)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not load unchanged lines")?;
    let reply: ContextLines = checked(response)?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()?;
    let len = u32::try_from(reply.lines.len())?;
    let last = reply
        .start
        .checked_add(len)
        .and_then(|line| line.checked_sub(1));
    ensure!(
        len <= 8192
            && reply.total < 10_000_000
            && if len == 0 {
                reply.start == reply.total + 1 && request.start > reply.total
            } else {
                reply.start >= request.start
                    && last.is_some_and(|last| {
                        last <= reply.total.min(request.end.unwrap_or(u32::MAX))
                    })
                    && match request.take {
                        ContextTake::Last => {
                            len <= 20
                                && last == Some(reply.total.min(request.end.unwrap_or(u32::MAX)))
                        }
                        ContextTake::First => len <= 20 && reply.start == request.start,
                        ContextTake::All => reply.start == request.start,
                    }
            },
        "HQ returned unchanged lines for a different range."
    );
    Ok(reply)
}

fn fetch_pinned_diff(client: &Client, slug: &str, range: &PinnedRange) -> Result<LoadedPatch> {
    let response = client
        .agent
        .get(format!("{}/v1/review/agent-patch", client.origin))
        .query("slug", slug)
        .query("base", &range.base)
        .query("head", &range.head)
        .config()
        .timeout_global(Some(Duration::from_secs(18)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not fetch the pinned worktree diff")?;
    read_patch(client, response).context("Could not read the pinned worktree patch")
}

fn fetch_pinned_comments(client: &Client, scope: &CommentScope) -> Result<PinnedComments> {
    let response = client
        .agent
        .get(format!("{}/v1/review/agent-comments", client.origin))
        .query("slug", &scope.slug)
        .query("base", &scope.range.base)
        .query("head", &scope.range.head)
        .config()
        .timeout_global(Some(Duration::from_secs(16)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not fetch the saved tuicr comments")?;
    let result: PinnedComments = checked(response)?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()?;
    ensure!(
        result.session.as_deref() == Some(&scope.session),
        "The saved tuicr session changed. Refresh the review."
    );
    Ok(result)
}

fn fetch_local_diff(
    client: &Client,
    target: &Target,
    root: &str,
    scope: &DiffScope,
    context: Option<u8>,
    range: Option<&PinnedRange>,
) -> Result<LoadedPatch> {
    let target = client.local_target(target)?;
    let mut request = client
        .agent
        .get(format!("{}/v1/worktree/diff", client.origin))
        .query("session", &target.session)
        .query("block", &target.block)
        .query("root", root)
        .query("scope", scope.query());
    request = match scope {
        DiffScope::Branch(reference) => request.query("base", reference),
        DiffScope::BranchPair { base, topic } => request.query("base", base).query("topic", topic),
        DiffScope::CommittedFile { path, base, head } => request
            .query("path", path)
            .query("base", base)
            .query("head", head),
        DiffScope::ReportFiles { paths, patch } => {
            let request = paths
                .iter()
                .fold(request, |request, path| request.query("path", path));
            if let ReportPatch::Committed { base, head } = patch {
                request.query("base", base).query("head", head)
            } else {
                request
            }
        }
        DiffScope::Tracked { path, original, .. } => {
            let request = request.query("path", path);
            if let Some(original) = original {
                request.query("original", original)
            } else {
                request
            }
        }
        DiffScope::Untracked(path) => request.query("path", path),
        DiffScope::Conflict { path, side, .. } => {
            request.query("path", path).query("side", side.query())
        }
        _ => request,
    };
    let range = range.filter(|_| scope.is_branch_comparison());
    if let Some(range) = range {
        request = request
            .query("merge_base", &range.base)
            .query("head", &range.head);
    }
    if let Some(lines) = context {
        request = request.query("context", lines.to_string());
    }
    let response = request
        .config()
        .timeout_global(Some(Duration::from_secs(if scope.is_branch_comparison() {
            24
        } else {
            18
        })))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not fetch local changes")?;
    let mut patch = read_patch(client, response).context("Could not open the local patch")?;
    if matches!(scope, DiffScope::BranchPair { .. }) {
        ensure!(
            patch.local_range.is_some(),
            "Update HQ to read this branch comparison’s commits."
        );
    }
    ensure!(
        range.is_none() || range == patch.local_range.as_ref(),
        "HQ could not reproduce the loaded branch comparison."
    );
    if matches!(scope, DiffScope::Untracked(path) | DiffScope::Conflict { path, .. } if path == "-")
        && let Some(file) = patch
            .diff
            .files
            .first_mut()
            .filter(|file| file.path == "./-")
    {
        file.path = "-".into();
    }
    if let DiffScope::ReportFiles { paths, .. } = scope {
        for file in &mut patch.diff.files {
            if scope.is_untracked() && file.path == "./-" && paths.iter().any(|path| path == "-") {
                file.path = "-".into();
            }
        }
        patch.diff.files.retain(|file| {
            paths
                .iter()
                .any(|path| path == &file.path || file.old_path.as_ref() == Some(path))
        });
    }
    Ok(patch)
}

fn read_patch(client: &Client, response: Response<ureq::Body>) -> Result<LoadedPatch> {
    let mut response = checked(response)?;
    // HQ hosts from before the rename to Collie send only the X-Rune names.
    let header = |name: &str| {
        let headers = response.headers();
        headers
            .get(format!("x-collie-git-{name}"))
            .or_else(|| headers.get(format!("x-rune-git-{name}")))
    };
    let local_range = match (header("base"), header("head")) {
        (None, None) => None,
        (Some(base), Some(head)) => {
            let (base, head) = (base.to_str()?, head.to_str()?);
            ensure!(
                commit_id(base) && commit_id(head),
                "HQ returned an invalid Git commit range."
            );
            Some(PinnedRange {
                base: base.into(),
                head: head.into(),
            })
        }
        _ => bail!("HQ returned an incomplete Git commit range."),
    };
    let context_header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_owned)
    };
    let context_source = context_header("x-collie-diff-context")
        .map(|ticket| (ticket, false))
        .or_else(|| context_header("x-collie-diff-old-context").map(|ticket| (ticket, true)))
        .map(|(ticket, old)| DiffContextSource {
            ticket: qualify(&client.server, &ticket),
            old,
            revision: context_header("x-collie-diff-context-revision"),
        });
    let patch = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()?;
    Ok(LoadedPatch {
        diff: Diff::parse(&patch)?,
        local_range,
        context_source,
    })
}

fn open_worktree_editor(client: &Client, mut line: WorktreeLine) -> Result<Target> {
    line.target = client.local_target(&line.target)?;
    let response = client
        .agent
        .post(format!("{}/v1/worktree/editor", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .send_json(&line)
        .context("Could not open the working-copy editor")?;
    Ok(client.qualify_target(checked(response)?.body_mut().read_json()?))
}

fn open_tuicr(client: &Client, mut source: TuicrSource) -> Result<Target> {
    match &mut source {
        TuicrSource::RestorePinned { expected, .. }
        | TuicrSource::Pull {
            agent: Some(expected),
            ..
        } => *expected = client.local_target(expected)?,
        _ => {}
    }
    let path = match source {
        TuicrSource::RestorePinned { .. } => "/v1/review/tuicr-restore",
        TuicrSource::Pinned { .. } => "/v1/review/tuicr-pinned",
        _ => "/v1/review/tuicr",
    };
    let response = client
        .agent
        .post(format!("{}{path}", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .send_json(&source)
        .context("Could not open the tuicr terminal")?;
    let mut response = checked(response)?;
    if let Some(range) = source.pin() {
        #[derive(Deserialize)]
        struct Opened {
            #[serde(flatten)]
            target: Target,
            range: PinnedRange,
        }
        let opened: Opened = response.body_mut().read_json()?;
        if &opened.range != range {
            bail!("The tuicr terminal opened for a different commit range. Refresh the queue.")
        }
        if let TuicrSource::RestorePinned { expected, .. } = &source
            && &opened.target != expected
        {
            bail!("The saved tuicr terminal has changed.")
        }
        return Ok(client.qualify_target(opened.target));
    }
    Ok(client.qualify_target(response.body_mut().read_json()?))
}
