//! An HQ reader owns one endpoint and only ever receives native wire IDs.
//! A workspace owns its own read cursors, so changing membership can replay
//! the latest successful snapshots without reconnecting or waiting for a 200.
use super::*;
use crate::server_id::{local, qualify, server_of};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Latest {
    revision: u64,
    attention: Option<Arc<Attention>>,
    error: Option<String>,
}

impl Latest {
    pub(super) fn publish(&mut self, update: Update) {
        self.revision += 1;
        match update {
            Ok(value) => {
                self.attention = Some(Arc::new(value));
                self.error = None;
            }
            Err(message) => self.error = Some(message),
        }
    }
}

#[derive(Default)]
struct Cursor {
    revision: u64,
    attention: Option<Attention>,
    archive: Option<archive::Update>,
    archive_error: Option<String>,
}

#[derive(Default)]
pub(super) struct Combined {
    members: Vec<Cursor>,
    version: Option<String>,
    pending: Option<archive::Update>,
}

enum ArchiveStatus {
    Unavailable,
    Loading,
    Ready,
    Failed(String),
}

impl Cursor {
    fn archive_status(&self, member: &Member) -> ArchiveStatus {
        let latest = member.update.lock().expect("HQ update lock");
        let Some(attention) = latest.attention.as_ref().filter(|_| latest.error.is_none()) else {
            return ArchiveStatus::Unavailable;
        };
        // A network read completing before the UI sees the new attention must
        // not allow its task order to be pruned against an older catalog.
        if self.revision != latest.revision {
            return ArchiveStatus::Loading;
        }
        let Some(version) = attention.archive_version.as_ref() else {
            return ArchiveStatus::Ready;
        };
        if let Some(error) = &self.archive_error {
            return ArchiveStatus::Failed(error.clone());
        }
        if self
            .archive
            .as_ref()
            .is_some_and(|a| &a.version == version && a.result.is_ok())
        {
            ArchiveStatus::Ready
        } else {
            ArchiveStatus::Loading
        }
    }
}

impl Worker {
    pub(super) fn group(members: Vec<Member>, primary: &str) -> Self {
        let cursors = (0..members.len()).map(|_| Cursor::default()).collect();
        Self {
            members: members.into(),
            primary: primary.to_owned(),
            combined: Arc::new(Mutex::new(Combined {
                members: cursors,
                ..Combined::default()
            })),
        }
    }

    /// Reuse live connections. An absent primary never falls back to another
    /// host for actions that lack an explicit owner (Today, Review, etc).
    pub fn combine(servers: Vec<(String, Worker)>, primary: &str) -> Result<Self> {
        ensure!(!servers.is_empty(), "No HQ connections");
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        for (server, worker) in servers {
            ensure!(
                seen.insert(server.clone()) && !server.contains('~'),
                "Invalid or duplicate HQ server"
            );
            ensure!(
                worker.members.len() == 1,
                "Expected an individual HQ connection"
            );
            let mut member = worker.members[0].clone();
            ensure!(
                member.client.server.is_empty() || member.client.server == server,
                "HQ connection belongs to another server"
            );
            member.client.server = server;
            members.push(member);
        }
        Ok(Self::group(members, primary))
    }

    /// A connection can be replaced under the same ID, e.g. after reconnect.
    /// Only keep work-in-progress when its original reader is still live.
    pub fn same_primary(&self, other: &Worker) -> bool {
        self.primary == other.primary
            && matches!((self.member(&self.primary), other.member(&other.primary)),
                (Ok(a), Ok(b)) if Arc::ptr_eq(&a.update, &b.update))
    }

    pub(crate) fn review_members(&self) -> Vec<Client> {
        self.members.iter().map(|m| m.client.clone()).collect()
    }

    pub fn primary_server(&self) -> &str {
        &self.primary
    }

    pub fn has_server(&self, server: &str) -> bool {
        self.member(server).is_ok()
    }

    pub(super) fn member(&self, server: &str) -> Result<&Member> {
        self.members
            .iter()
            .find(|m| m.client.server == server)
            .context("This server has no connected HQ service")
    }

    pub(super) fn client_for(&self, server: &str) -> Result<Client> {
        Ok(self.member(server)?.client.clone())
    }

    pub fn last_read_for(&self, server: &str) -> Option<u64> {
        let at = self.member(server).ok()?.last_read.load(Ordering::Relaxed);
        (at != 0).then_some(at)
    }

    pub fn last_read(&self) -> Option<u64> {
        self.members
            .iter()
            .filter_map(|m| self.last_read_for(&m.client.server))
            .max()
    }

    pub fn retry_attention(&self, server: &str) {
        if let Ok(member) = self.member(server) {
            if self.archive_error_for(server).is_some() {
                // Preserve the manual request even if a foreground wake
                // or the next archive heartbeat has already been queued.
                member.retry_archive.store(true, Ordering::Relaxed);
            }
            let _ = member.refresh.try_send(());
        }
    }

    pub fn error_for(&self, server: &str) -> Option<String> {
        self.member(server)
            .ok()?
            .update
            .lock()
            .expect("HQ update lock")
            .error
            .clone()
    }

    fn archive_status(&self, server: &str) -> ArchiveStatus {
        let state = self.combined.lock().expect("HQ aggregate lock");
        self.members
            .iter()
            .zip(&state.members)
            .find(|(member, _)| member.client.server == server)
            .map_or(ArchiveStatus::Unavailable, |(member, cursor)| {
                cursor.archive_status(member)
            })
    }

    /// Only resolve links after this owner's first response has actually
    /// reached the combined catalog. A different member can finish first.
    pub fn attention_ready_for(&self, server: &str) -> bool {
        let state = self.combined.lock().expect("HQ aggregate lock");
        self.members
            .iter()
            .zip(&state.members)
            .any(|(member, cursor)| {
                if member.client.server != server {
                    return false;
                }
                let latest = member.update.lock().expect("HQ update lock");
                latest.attention.is_some()
                    && latest.error.is_none()
                    && cursor.revision == latest.revision
            })
    }

    pub fn archive_ready_for(&self, server: &str) -> bool {
        matches!(self.archive_status(server), ArchiveStatus::Ready)
    }

    pub fn archive_loading(&self) -> bool {
        let state = self.combined.lock().expect("HQ aggregate lock");
        self.members
            .iter()
            .zip(&state.members)
            .any(|(member, cursor)| matches!(cursor.archive_status(member), ArchiveStatus::Loading))
    }

    pub fn archive_error_for(&self, server: &str) -> Option<String> {
        match self.archive_status(server) {
            ArchiveStatus::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub fn take_action_error(&self) -> Option<String> {
        self.members
            .iter()
            .find_map(|m| m.action_error.lock().expect("HQ action error lock").take())
    }

    pub fn take_wait_result(&self) -> Option<WaitResult> {
        self.members
            .iter()
            .find_map(|m| m.wait_result.lock().expect("HQ wait lock").take())
    }

    pub fn take_opened(&self) -> Vec<LaunchResult> {
        self.members
            .iter()
            .flat_map(|m| std::mem::take(&mut *m.opened.lock().expect("HQ open lock")))
            .collect()
    }

    fn native(&self) -> bool {
        self.members.len() == 1
            && self.primary.is_empty()
            && self.members[0].client.server.is_empty()
    }

    pub fn take_update(&self) -> Option<Update> {
        let mut state = self.combined.lock().expect("HQ aggregate lock");
        if self.native() {
            let latest = self.members[0].update.lock().expect("HQ update lock");
            let cursor = &mut state.members[0];
            if cursor.revision == latest.revision {
                return None;
            }
            cursor.revision = latest.revision;
            if !cursor.archive.as_ref().is_some_and(|a| {
                latest
                    .attention
                    .as_ref()
                    .and_then(|v| v.archive_version.as_ref())
                    == Some(&a.version)
            }) {
                cursor.archive_error = None;
            }
            return Some(match &latest.error {
                Some(error) => Err(error.clone()),
                None => Ok(latest.attention.as_deref()?.clone()),
            });
        }
        let mut changed = false;
        let mut archives = false;
        let mut failures = Vec::new();
        for (member, cursor) in self.members.iter().zip(&mut state.members) {
            let server = &member.client.server;
            let latest = member.update.lock().expect("HQ update lock");
            if let Some(error) = &latest.error {
                failures.push(error.clone());
            }
            if cursor.revision != latest.revision {
                changed = true;
                cursor.revision = latest.revision;
                if let Some(attention) = &latest.attention {
                    let mut attention = (**attention).clone();
                    if attention.archive_version.is_none() {
                        let legacy = attention.take_legacy_archive();
                        if !cursor
                            .archive
                            .as_ref()
                            .and_then(|a| a.result.as_ref().ok())
                            .is_some_and(|old| {
                                old.agents == legacy.agents && old.waits == legacy.waits
                            })
                        {
                            cursor.archive = Some(archive::Update {
                                version: String::new(),
                                result: Ok(Arc::new(legacy)),
                            });
                            archives = true;
                        }
                    } else if let Some(old) = cursor.archive.as_ref()
                        && epoch(&old.version)
                            != epoch(attention.archive_version.as_deref().unwrap())
                    {
                        cursor.archive = None;
                        archives = true;
                    }
                    attention.qualify(server);
                    cursor.attention = Some(attention);
                }
            }
            drop(latest);
            if let Some(version) = cursor
                .attention
                .as_ref()
                .and_then(|a| a.archive_version.as_ref())
                && let Some(update) = member.archive.lock().expect("HQ archive lock").as_ref()
                && &update.version == version
            {
                let error = update.result.as_ref().err();
                if cursor.archive_error.as_ref() != error {
                    cursor.archive_error = error.cloned();
                    changed = true;
                }
                if update.result.is_ok()
                    && cursor
                        .archive
                        .as_ref()
                        .is_none_or(|old| old.version != *version)
                {
                    cursor.archive = Some(update.clone());
                    archives = true;
                }
            } else if cursor.archive_error.take().is_some() {
                changed = true;
            }
        }
        if !changed && !archives {
            return None;
        }
        if archives || state.version.is_none() {
            state.merge_archives(&self.members);
        }
        if failures.len() == self.members.len()
            || state.members.iter().all(|c| c.attention.is_none())
        {
            return failures.into_iter().next().map(Err);
        }
        let mut combined = Attention::default();
        for (member, cursor) in self.members.iter().zip(&state.members) {
            if let Some(attention) = &cursor.attention {
                combined.extend(attention, member.client.server == self.primary);
            }
        }
        combined
            .notifications
            .sort_by_key(|event| std::cmp::Reverse(event.at));
        combined.archive_version = state.version.clone();
        Some(Ok(combined))
    }

    pub fn take_archive_for(&self, version: Option<&str>) -> Option<archive::Update> {
        let version = version?;
        let mut state = self.combined.lock().expect("HQ aggregate lock");
        if self.native() {
            let archive = self.members[0].archive.lock().expect("HQ archive lock");
            let update = archive
                .as_ref()
                .filter(|update| update.version == version)?;
            let previous = &mut state.members[0].archive;
            if previous.as_ref().is_some_and(|old| {
                old.version == version && old.result.as_ref().err() == update.result.as_ref().err()
            }) {
                return None;
            }
            *previous = Some(update.clone());
            state.members[0].archive_error = update.result.as_ref().err().cloned();
            return Some(update.clone());
        }
        state.pending.take_if(|a| a.version == version)
    }
}

fn epoch(version: &str) -> &str {
    version.split_once(':').map_or(version, |(epoch, _)| epoch)
}

impl Combined {
    fn merge_archives(&mut self, members: &[Member]) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let version = format!("multi:{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut agents = Vec::new();
        let mut waits = HashMap::new();
        for (member, cursor) in members.iter().zip(&self.members) {
            if let Some(archive) = cursor.archive.as_ref().and_then(|a| a.result.as_ref().ok()) {
                let server = &member.client.server;
                agents.extend(archive.agents.iter().cloned().map(|mut a| {
                    a.qualify(server);
                    a
                }));
                waits.extend(
                    archive
                        .waits
                        .iter()
                        .map(|(id, w)| (qualify(server, id), w.clone())),
                );
            }
        }
        self.version = Some(version.clone());
        self.pending = Some(archive::Update {
            version,
            result: Ok(Arc::new(archive::Archive::new(agents, waits))),
        });
    }
}

pub(super) fn qualified_target(server: &str, mut target: Target) -> Target {
    qualify_target(server, &mut target);
    target
}

fn qualify_target(server: &str, target: &mut Target) {
    target.session = qualify(server, &target.session);
    target.block = qualify(server, &target.block);
}

impl Agent {
    fn qualify(&mut self, server: &str) {
        self.id = qualify(server, &self.id);
        qualify_target(server, &mut self.target);
        if let Some(entry) = &mut self.cleanup_recovery {
            entry.attempt = qualify(server, &entry.attempt);
        }
        if let Some(tree) = &mut self.delegation {
            for child in &mut tree.children {
                child.id = qualify(server, &child.id);
            }
        }
        for request in &mut self.closed_requests {
            request.id = qualify(server, &request.id);
        }
        for note in &mut self.recent_notes {
            note.id = qualify(server, &note.id);
        }
    }
}

impl Attention {
    pub fn qualify(&mut self, server: &str) {
        if server.is_empty() {
            return;
        }
        let q = |id: &mut String| *id = qualify(server, id);
        for agent in &mut self.agents {
            agent.qualify(server);
        }
        for question in &mut self.questions {
            q(&mut question.id);
            if let Some(id) = &mut question.agent {
                q(id);
            }
            qualify_target(server, &mut question.target);
        }
        for wait in &mut self.waits {
            q(&mut wait.id);
            qualify_target(server, &mut wait.target);
        }
        self.archived_waits = std::mem::take(&mut self.archived_waits)
            .into_iter()
            .map(|(k, v)| (qualify(server, &k), v))
            .collect();
        for report in &mut self.reports {
            q(&mut report.id);
            qualify_target(server, &mut report.target);
        }
        for link in &mut self.review_links {
            q(&mut link.agent);
        }
        for link in &mut self.task_links {
            q(&mut link.id);
            q(&mut link.agent);
        }
        for page in &mut self.task_pages {
            q(&mut page.agent);
        }
        for launch in &mut self.review_launches {
            qualify_target(server, &mut launch.target);
        }
        for event in &mut self.notifications {
            q(&mut event.id);
            if let Some(target) = &mut event.target {
                qualify_target(server, target);
            }
            if let Some(id) = &mut event.agent {
                q(id);
            }
            if let Some(id) = &mut event.question {
                q(id);
            }
        }
    }

    fn extend(&mut self, other: &Attention, primary: bool) {
        if primary {
            self.today_counts = other.today_counts.clone();
            self.exact_terminal_close = other.exact_terminal_close;
            self.terminal_close_preflight = other.terminal_close_preflight;
        }
        self.questions.extend_from_slice(&other.questions);
        self.waits.extend_from_slice(&other.waits);
        self.reports.extend_from_slice(&other.reports);
        self.agents.extend_from_slice(&other.agents);
        self.review_links.extend_from_slice(&other.review_links);
        self.review_launches
            .extend_from_slice(&other.review_launches);
        self.task_links.extend_from_slice(&other.task_links);
        self.task_pages.extend_from_slice(&other.task_pages);
        self.notifications.extend_from_slice(&other.notifications);
    }
}

pub(super) fn local_id(server: &str, id: &str) -> Result<String> {
    ensure!(
        server_of(id) == server,
        "HQ identifiers belong to different servers"
    );
    Ok(local(id).to_owned())
}

impl Client {
    pub(crate) fn local_target(&self, target: &Target) -> Result<Target> {
        Ok(Target {
            session: local_id(&self.server, &target.session)?,
            block: local_id(&self.server, &target.block)?,
        })
    }

    pub(crate) fn qualify_target(&self, target: Target) -> Target {
        qualified_target(&self.server, target)
    }
}

impl Worker {
    pub fn launch_on(&self, server: &str, launch: Launch) -> Result<()> {
        self.send_to(server, Action::Launch(launch))
    }

    pub fn exact_terminal_close_for(&self, server: &str) -> bool {
        self.member(server).ok().is_some_and(|member| {
            member
                .update
                .lock()
                .expect("HQ update lock")
                .attention
                .as_ref()
                .is_some_and(|a| a.exact_terminal_close)
        })
    }

    pub fn terminal_close_preflight_for(&self, server: &str) -> bool {
        self.member(server).ok().is_some_and(|member| {
            member
                .update
                .lock()
                .expect("HQ update lock")
                .attention
                .as_ref()
                .is_some_and(|a| a.terminal_close_preflight)
        })
    }

    pub(super) fn submit(&self, action: Action) -> Result<()> {
        use Action::*;
        let owner = match &action {
            Resolve(id)
            | ClearWait { id, .. }
            | Resume { id, .. }
            | Restart { id, .. }
            | Dismiss(Some(id))
            | AgentSeen(id, _)
            | SetArchiveVisibility { id, .. }
            | RenameAgent { id, .. }
            | LinkReview { id, .. }
            | TaskLink { id, .. } => server_of(id),
            CloseTerminal { target, .. }
            | SaveWait { target, .. }
            | OpenLazygit { anchor: target, .. } => server_of(&target.session),
            ReviewBranch { review, .. } => server_of(&review.terminal.session),
            OpenConversation { .. } => self.primary_server(),
            Launch(launch) => launch
                .session
                .as_deref()
                .or_else(|| launch.split_anchor.as_ref().map(|a| a.session.as_str()))
                .map(server_of)
                .unwrap_or(self.primary_server()),
            Dismiss(None) => {
                for member in self.members.iter() {
                    self.send_to(&member.client.server, Dismiss(None))?;
                }
                return Ok(());
            }
        }
        .to_owned();
        self.send_to(&owner, action)
    }

    fn send_to(&self, server: &str, mut action: Action) -> Result<()> {
        let member = self.member(server)?;
        action.localize(&member.client)?;
        member
            .commands
            .try_send((server.to_owned(), action))
            .context("HQ operation could not be queued")
    }
}

impl Action {
    /// Check every reference before queueing, including nested IDs. A mismatched
    /// session, block or expected wait must not mutate either server.
    fn localize(&mut self, client: &Client) -> Result<()> {
        use Action::*;
        let strip = |id: &mut String| -> Result<()> {
            *id = local_id(&client.server, id)?;
            Ok(())
        };
        match self {
            Resolve(id)
            | ClearWait { id, .. }
            | Resume { id, .. }
            | Restart { id, .. }
            | Dismiss(Some(id))
            | AgentSeen(id, _)
            | SetArchiveVisibility { id, .. }
            | RenameAgent { id, .. }
            | LinkReview { id, .. } => strip(id)?,
            TaskLink { id, change, .. } => {
                strip(id)?;
                if let TaskLinkChange::Remove { link } = change {
                    strip(link)?;
                }
            }
            SaveWait {
                target,
                agent,
                baseline,
                ..
            } => {
                *target = client.local_target(target)?;
                if let Some(id) = agent {
                    strip(id)?;
                }
                if let WaitBaseline::Observed(Some(id)) = baseline {
                    strip(id)?;
                }
            }
            CloseTerminal { target, agent, .. } => {
                *target = client.local_target(target)?;
                if let Some(id) = agent {
                    strip(id)?;
                }
            }
            OpenLazygit { anchor, .. } => *anchor = client.local_target(anchor)?,
            OpenConversation { anchor, .. } => {
                if let Some(target) = anchor {
                    *target = client.local_target(target)?;
                }
            }
            ReviewBranch { review, .. } => {
                review.terminal = client.local_target(&review.terminal)?
            }
            Launch(launch) => {
                if let Some(id) = &mut launch.session {
                    strip(id)?;
                }
                if let Some(target) = &mut launch.split_anchor {
                    *target = client.local_target(target)?;
                }
            }
            Dismiss(None) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
