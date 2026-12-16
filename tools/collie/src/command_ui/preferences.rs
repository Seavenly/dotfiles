#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use collie::{backend::Target, hq::Provider};
use serde::{Deserialize, Serialize};

use crate::{command_ui::navigation::WorkspaceResume, review_ui::GitBookmark};

const GIT_PATCH_LIMIT: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditKind {
    Setting,
    Draft,
    SaveDraft,
}

struct Edit {
    apply: Box<dyn Fn(&mut Preferences) + Send>,
    kind: EditKind,
}

#[derive(Clone, Default)]
pub(super) struct Progress {
    pub pending_drafts: usize,
    pub draft_saved: bool,
    pub error: Option<String>,
    updated: bool,
}

pub(super) struct Writer {
    worker: Option<(mpsc::Sender<Edit>, JoinHandle<()>)>,
    progress: Arc<Mutex<Progress>>,
    closing: Arc<AtomicBool>,
}

impl Writer {
    pub(super) fn start(path: PathBuf, wake: rune::Waker) -> io::Result<Self> {
        let (edits, pending) = mpsc::channel::<Edit>();
        let progress = Arc::new(Mutex::new(Progress::default()));
        let reported = progress.clone();
        let closing = Arc::new(AtomicBool::new(false));
        let shutdown = closing.clone();
        let thread = thread::Builder::new()
            .name("command-settings".into())
            .spawn(move || {
                while let Ok(first) = pending.recv() {
                    let batch: Vec<_> = std::iter::once(first)
                        .chain(pending.try_iter().take(127))
                        .collect();
                    let drafts = batch
                        .iter()
                        .filter(|edit| edit.kind != EditKind::Setting)
                        .count();
                    let explicit_save = batch.iter().any(|edit| edit.kind == EditKind::SaveDraft);
                    loop {
                        let final_attempt = shutdown.load(Ordering::Acquire);
                        match Preferences::edit(&path, |prefs| {
                            for change in &batch {
                                (change.apply)(prefs);
                            }
                        }) {
                            Ok(()) => {
                                let mut report = reported.lock().expect("Settings progress lock");
                                report.pending_drafts -= drafts;
                                report.draft_saved |= explicit_save;
                                if report.error.take().is_some() || drafts > 0 {
                                    report.updated = true;
                                    drop(report);
                                    wake();
                                }
                                break;
                            }
                            Err(error) => {
                                let mut report = reported.lock().expect("Settings progress lock");
                                let message = error.to_string();
                                if report.error.as_deref() != Some(&message) {
                                    report.error = Some(message);
                                    report.updated = true;
                                    drop(report);
                                    wake();
                                }
                                if final_attempt {
                                    return;
                                }
                                // Keep these edits ahead of later ones, and merge into the
                                // latest on-disk settings when the file is writable again.
                                thread::park_timeout(Duration::from_secs(1));
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            worker: Some((edits, thread)),
            progress,
            closing,
        })
    }

    pub(super) fn enqueue(
        &self,
        update: impl Fn(&mut Preferences) + Send + 'static,
        kind: EditKind,
    ) -> bool {
        let Some((edits, _)) = &self.worker else {
            return false;
        };
        let mut progress = self.progress.lock().expect("Settings progress lock");
        let queued = edits
            .send(Edit {
                kind,
                apply: Box::new(update),
            })
            .is_ok();
        if queued && kind != EditKind::Setting {
            progress.pending_drafts += 1;
        }
        queued
    }

    pub(super) fn progress(&self) -> Progress {
        self.progress
            .lock()
            .expect("Settings progress lock")
            .clone()
    }

    pub(super) fn take_progress(&self) -> Option<Progress> {
        let mut progress = self.progress.lock().expect("Settings progress lock");
        if !std::mem::take(&mut progress.updated) {
            return None;
        }
        let mut report = progress.clone();
        report.draft_saved =
            progress.pending_drafts == 0 && std::mem::take(&mut progress.draft_saved);
        Some(report)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some((edits, thread)) = self.worker.take() {
            self.closing.store(true, Ordering::Release);
            drop(edits);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub sidebar: bool,
    pub inspector: bool,
    pub inspector_panel: super::inspector::Panel,
    pub attention_this_task: bool,
    pub parked_waits_collapsed: bool,
    pub shell_tabs_all_spaces: bool,
    pub sidebar_width: u16,
    pub inspector_width: u16,
    pub terminal_font_size: u8,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sheet_key_order: Vec<String>,
    pub by_space: bool,
    pub fold_settled: bool,
    pub sidebar_archive_open: bool,
    pub spaces_collapsed: bool,
    pub agents_collapsed: bool,
    pub folded_spaces: BTreeSet<String>,
    pub task_order: Vec<String>,
    /// Agent tasks kept in Pinned at the top of Agents, by the ids `task_order` uses.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned_tasks: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub terminal_drafts: BTreeMap<String, Vec<TerminalDraft>>,
    pub repo_sessions: BTreeMap<String, String>,
    pub pinned_repositories: Vec<String>,
    pub recent_repositories: Vec<String>,
    #[serde(flatten)]
    navigation: Navigation,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    connections: BTreeMap<String, Navigation>,
    pub epic_hide_done: bool,
    pub epic_hide_story: bool,
    pub epic_hide_index: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epic_index_width: Option<u16>,
    pub patch_display: crate::review_ui::PatchDisplay,
    pub review_sort: crate::review_ui::Sort,
    pub review_queue_width: u16,
    pub review_show_queue: bool,
    pub review_show_agent: bool,
    pub review_show_questions: bool,
    pub review_companion_height: u16,
    pub review_agent_side: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_agent_placement: Option<crate::review_ui::AgentPlacement>,
    pub review_agent_width: u16,
    pub review_tuicr_width: u16,
    pub today_rail_width: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today_triage_height: Option<u16>,
    pub terminal_leader: bool,
    pub launch_provider: Provider,
    pub panel_hints: bool,
    pub interface_scale: u8,
    pub interface_theme: crate::theme::Theme,
    pub usage_journal: bool,
    pub desktop_alerts: bool,
    pub data_saver: bool,
    pub saver_metered_only: bool,
    pub reduce_motion: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar: true,
            inspector: true,
            inspector_panel: super::inspector::Panel::default(),
            attention_this_task: false,
            parked_waits_collapsed: false,
            shell_tabs_all_spaces: true,
            sidebar_width: super::pane_sizes::SIDEBAR_DEFAULT,
            inspector_width: super::pane_sizes::INSPECTOR_DEFAULT,
            terminal_font_size: crate::terminal::DEFAULT_FONT_SIZE,
            sheet_key_order: Vec::new(),
            by_space: false,
            fold_settled: false,
            sidebar_archive_open: false,
            spaces_collapsed: false,
            agents_collapsed: false,
            folded_spaces: BTreeSet::new(),
            task_order: Vec::new(),
            pinned_tasks: Vec::new(),
            terminal_drafts: BTreeMap::new(),
            repo_sessions: BTreeMap::new(),
            pinned_repositories: Vec::new(),
            recent_repositories: Vec::new(),
            navigation: Navigation::default(),
            connections: BTreeMap::new(),
            epic_hide_done: false,
            epic_hide_story: false,
            epic_hide_index: false,
            epic_index_width: None,
            patch_display: crate::review_ui::PatchDisplay::default(),
            review_sort: crate::review_ui::Sort::default(),
            review_queue_width: crate::review_ui::DEFAULT_QUEUE_WIDTH,
            review_show_queue: true,
            review_show_agent: true,
            review_show_questions: false,
            review_companion_height: crate::review_ui::DEFAULT_COMPANION_HEIGHT,
            review_agent_side: false,
            review_agent_placement: None,
            review_agent_width: crate::review_ui::DEFAULT_AGENT_WIDTH,
            review_tuicr_width: crate::review_ui::DEFAULT_TUICR_WIDTH,
            today_rail_width: crate::today_ui::DEFAULT_RAIL_WIDTH,
            today_triage_height: None,
            terminal_leader: false,
            launch_provider: Provider::Claude,
            panel_hints: true,
            interface_scale: super::ui_scale::DEFAULT,
            interface_theme: crate::theme::Theme::default(),
            usage_journal: false,
            desktop_alerts: false,
            data_saver: false,
            saver_metered_only: false,
            reduce_motion: false,
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Navigation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_target: Option<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_terminal: Option<Target>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceResume>,
    pub last_epic: Option<String>,
    pub epic_stories: BTreeMap<String, String>,
    pub last_review: Option<crate::review_ui::Bookmark>,
    #[serde(skip_serializing_if = "crate::review_ui::ReviewPositions::is_empty")]
    pub review_positions: crate::review_ui::ReviewPositions,
    #[serde(flatten)]
    pub review_records: ReviewRecords,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct ReviewRecords {
    #[serde(skip_serializing_if = "Option::is_none")]
    last_git_patch: Option<GitBookmark>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub git_patches: Vec<GitBookmark>,
    #[serde(skip_serializing_if = "crate::review_ui::progress::Viewed::is_empty")]
    pub viewed_review_files: crate::review_ui::progress::Viewed,
    #[serde(skip_serializing_if = "crate::review_ui::drafts::Notes::is_empty")]
    pub review_drafts: crate::review_ui::drafts::Notes,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub review_editor_buffers: Vec<crate::review_ui::drafts::EditorBuffer>,
}

pub(super) fn path(profile: Option<&str>) -> Option<PathBuf> {
    let config = collie::legacy::config_root()?;
    let config = match profile {
        Some(name) => config.join("profiles").join(name),
        None => config,
    };
    Some(config.join("command.json"))
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct TerminalDraft {
    pub target: Target,
    pub review: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub send_unconfirmed: bool,
}

impl TerminalDraft {
    fn matches(&self, other: &Self) -> bool {
        self.target == other.target && self.review == other.review
    }
}

impl Preferences {
    pub(super) fn navigation(&self, scope: Option<&str>) -> &Navigation {
        static EMPTY: std::sync::LazyLock<Navigation> =
            std::sync::LazyLock::new(Navigation::default);
        match scope {
            Some(scope) => self.connections.get(scope).unwrap_or(&EMPTY),
            None => &self.navigation,
        }
    }

    pub(super) fn navigation_mut(&mut self, scope: Option<&str>) -> &mut Navigation {
        match scope {
            Some(scope) => self.connections.entry(scope.to_owned()).or_default(),
            None => &mut self.navigation,
        }
    }

    pub(super) fn migrate_navigation(&mut self, scope: &str) {
        if self.connections.is_empty() {
            let navigation = std::mem::take(&mut self.navigation);
            self.connections.insert(scope.to_owned(), navigation);
            return;
        }
        // The last terminal belonged to the saved connection. Old pins survived
        // switches, so only a single known endpoint can claim a legacy pin.
        let target = self.navigation.last_target.take();
        let pin = self.navigation.pinned_terminal.take()
            .filter(|_| self.connections.len() == 1 && self.connections.contains_key(scope));
        // Legacy Review records lacked an endpoint. Only move them when
        // there is one known owner and it has no scoped Review records yet.
        let review = self.legacy_review_has_owner(scope)
            .then(|| std::mem::take(&mut self.navigation.review_records));
        if target.is_none() && pin.is_none() && review.is_none() {
            return;
        }
        let navigation = self.connections.entry(scope.to_owned()).or_default();
        if navigation.last_target.is_none() {
            navigation.last_target = target;
        }
        if navigation.pinned_terminal.is_none() {
            navigation.pinned_terminal = pin;
        }
        if let Some(review) = review {
            navigation.review_records = review;
        }
    }

    fn legacy_review_has_owner(&self, scope: &str) -> bool {
        !self.navigation.review_records.is_empty()
            && self.connections.len() == 1
            && self.connections.get(scope).is_some_and(|nav| nav.review_records.is_empty())
    }

    pub(super) fn needs_navigation_migration(&self, scope: &str) -> bool {
        self.connections.is_empty()
            || self.navigation.last_target.is_some()
            || self.navigation.pinned_terminal.is_some()
            || self.legacy_review_has_owner(scope)
    }

    pub(super) fn set_terminal_draft(&mut self, scope: &str, draft: &TerminalDraft) {
        if !draft.text.is_empty() {
            let entries = self.terminal_drafts.entry(scope.to_owned()).or_default();
            if let Some(entry) = entries.iter_mut().find(|entry| entry.matches(draft)) {
                entry.clone_from(draft);
            } else {
                entries.push(draft.clone());
            }
        } else if let Some(entries) = self.terminal_drafts.get_mut(scope) {
            entries.retain(|entry| !entry.matches(draft));
            if entries.is_empty() {
                self.terminal_drafts.remove(scope);
            }
        }
    }

    pub(super) fn mark_terminal_send_unconfirmed(&mut self, scope: &str, draft: &TerminalDraft) {
        if let Some(saved) = self.terminal_drafts.get_mut(scope).and_then(|entries| {
            entries
                .iter_mut()
                .find(|entry| entry.matches(draft) && entry.text == draft.text)
        }) {
            saved.send_unconfirmed = true;
        }
    }

    pub(super) fn record_repository(&mut self, path: &str) {
        self.recent_repositories.retain(|saved| saved != path);
        self.recent_repositories.insert(0, path.to_owned());
        self.recent_repositories.truncate(12);
    }
}

impl ReviewRecords {
    fn is_empty(&self) -> bool {
        self.last_git_patch.is_none()
            && self.git_patches.is_empty()
            && self.viewed_review_files.is_empty()
            && self.review_drafts.is_empty()
            && self.review_editor_buffers.is_empty()
    }

    pub(super) fn git_patch(
        &self,
        target: &Target,
        root: &str,
        owner: Option<&str>,
    ) -> Option<&GitBookmark> {
        self.git_patches
            .iter()
            .chain(self.last_git_patch.iter())
            .find(|bookmark| bookmark.matches(target, root, owner))
    }

    pub(super) fn remember_git_patch(&mut self, bookmark: GitBookmark) {
        if let Some(previous) = self.last_git_patch.take() {
            self.git_patches.push(previous);
        }
        self.git_patches
            .retain(|saved| !saved.matches_bookmark(&bookmark));
        self.git_patches.insert(0, bookmark);
        self.git_patches.truncate(GIT_PATCH_LIMIT);
    }

}

impl Preferences {
    pub fn read(path: &Path) -> io::Result<Self> {
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn edit(path: &Path, update: impl FnOnce(&mut Self)) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Missing settings directory"))?;
        fs::create_dir_all(parent)?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let lock = options.open(parent.join(".command.lock"))?;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Settings are busy in another window",
                    ));
                }
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
        let mut latest = match Self::read(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            result => result?,
        };
        update(&mut latest);
        latest.write(path, parent)
    }

    fn write(&self, path: &Path, parent: &Path) -> io::Result<()> {
        let temporary = parent.join(format!(".command.{}.pending", std::process::id()));
        let request = || {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            options.open(&temporary)
        };
        let mut file = match request() {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                // Only this process writes this PID-specific path.
                fs::remove_file(&temporary)?;
                request()?
            }
            result => result?,
        };
        let result = (|| {
            serde_json::to_writer(&mut file, self)?;
            file.write_all(b"\n")?;
            // Later settings writes also carry the saved review drafts.
            // Keep the previous profile in place if the new data cannot be flushed.
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie::worktree::DiffScope;
    use serde_json::json;

    #[test]
    fn report_workspaces_read_old_bookmarks_and_persist_exact_reading_positions() {
        let legacy = json!({
            "kind": "command_report",
            "target": target("block:report"),
            "link": "collie://report/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/notes.html",
            "section": "summary"
        });
        let old: WorkspaceResume = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), legacy);

        let mut current = legacy;
        current["reading"] = json!({"revision": "fixture-revision", "offset": 984, "width": 420});
        let saved: WorkspaceResume = serde_json::from_value(current.clone()).unwrap();
        assert_eq!(serde_json::to_value(saved).unwrap(), current);
    }

    #[test]
    fn legacy_pins_only_migrate_to_the_one_known_connection() {
        let target = Target {
            session: "session".into(),
            block: "block".into(),
        };
        for (connections, expected) in [
            (json!({"current": {}}), Some(&target)),
            (json!({"current": {}, "previous": {}}), None),
            (json!({"previous": {}}), None),
        ] {
            let mut settings: Preferences = serde_json::from_value(json!({
                "connections": connections,
                "pinned_terminal": target,
            }))
            .unwrap();
            settings.migrate_navigation("current");
            assert_eq!(settings.navigation(Some("current")).pinned_terminal.as_ref(), expected);
            assert!(settings.navigation(None).pinned_terminal.is_none());
        }
    }

    #[test]
    fn review_records_survive_endpoint_switches_and_keep_ambiguous_legacy_data() {
        let anchor = json!({"pr": "owner/repo#1", "signature": "fixture",
            "path": "src/main.rs", "left": false, "line": 12});
        let draft = |body| json!({"anchor": anchor, "body": body});
        let target = target("block:shell");
        for (connections, migrate) in [(json!({"one": {}}), true),
                                       (json!({"one": {}, "two": {}}), false)] {
            let mut prefs: Preferences = serde_json::from_value(json!({
                "connections": connections, "review_drafts": [draft("Legacy")],
                "last_git_patch": patch(&target.block, "/checkout", None, "legacy.rs"),
            })).unwrap();
            assert_eq!(prefs.needs_navigation_migration("one"), migrate);
            prefs.migrate_navigation("one");
            assert_eq!(prefs.navigation(Some("one")).review_records.review_drafts.is_empty(), !migrate);
            assert_eq!(prefs.navigation(None).review_records.review_drafts.is_empty(), migrate);
            assert!(prefs.navigation(Some("two")).review_records.is_empty());
            for scope in ["one", "two"] {
                let records = &mut prefs.navigation_mut(Some(scope)).review_records;
                records.review_drafts.set(&serde_json::from_value(anchor.clone()).unwrap(),
                    Some(serde_json::from_value(draft(scope)).unwrap()));
                records.remember_git_patch(patch(&target.block, "/checkout", None, scope));
                records.viewed_review_files.set("owner/repo#1", scope, true);
            }
            let prefs: Preferences = serde_json::from_value(serde_json::to_value(prefs).unwrap()).unwrap();
            for scope in ["one", "two"] {
                let records = &prefs.navigation(Some(scope)).review_records;
                assert_eq!(serde_json::to_value(&records.review_drafts).unwrap()[0]["body"], scope);
                assert_eq!(records.git_patch(&target, "/checkout", None).unwrap().caption(),
                    format!("Unstaged · {scope}"));
                assert!(records.viewed_review_files.files("owner/repo#1").unwrap()
                    .iter().map(String::as_str).eq([scope]));
            }
        }
    }

    #[test]
    fn old_and_unknown_theme_preferences_keep_the_rest_of_the_profile() {
        for value in [
            json!({}),
            json!({"interface_theme": "future"}),
            json!({"interface_theme": null}),
        ] {
            let mut value = value;
            value["sidebar"] = false.into();
            value["interface_scale"] = 120.into();
            let settings: Preferences = serde_json::from_value(value).unwrap();
            assert!(!settings.sidebar);
            assert_eq!(settings.interface_scale, 120);
            assert_eq!(settings.interface_theme, crate::theme::Theme::Moon);
        }
    }

    #[test]
    fn draft_edits_survive_a_busy_settings_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("command.json");
        let lock = fs::File::create(directory.path().join(".command.lock")).unwrap();
        lock.lock().unwrap();
        let (awakened, wake) = mpsc::channel();
        let writer = Writer::start(
            path.clone(),
            Arc::new(move || {
                let _ = awakened.send(());
            }),
        )
        .unwrap();
        let anchor: crate::review_ui::drafts::Anchor = serde_json::from_value(json!({
            "pr": "owner/repo#1", "signature": "fixture", "path": "src/main.rs",
            "left": false, "line": 12
        }))
        .unwrap();
        let note: crate::review_ui::drafts::Note =
            serde_json::from_value(json!({"anchor": anchor, "body": "Check the new branch."}))
                .unwrap();
        assert!(writer.enqueue(
            move |prefs| prefs.navigation.review_records.review_drafts.set(&anchor, Some(note.clone())),
            EditKind::SaveDraft,
        ));
        wake.recv_timeout(Duration::from_secs(5)).unwrap();
        let blocked = writer.take_progress().unwrap();
        assert!(blocked.error.is_some_and(|error| error.contains("busy")));
        assert_eq!(blocked.pending_drafts, 1);
        assert!(!blocked.draft_saved);
        drop(lock);
        Preferences::edit(&path, |prefs| prefs.terminal_font_size = 19).unwrap();
        assert!(writer.enqueue(|prefs| prefs.inspector = false, EditKind::Setting));
        wake.recv_timeout(Duration::from_secs(5)).unwrap();
        let confirmed = writer.take_progress().unwrap();
        assert!(confirmed.error.is_none());
        assert!(confirmed.draft_saved);
        assert_eq!(confirmed.pending_drafts, 0);
        drop(writer);

        let saved = Preferences::read(&path).unwrap();
        assert_eq!(saved.terminal_font_size, 19);
        assert!(!saved.inspector);
        assert_eq!(
            serde_json::to_value(saved).unwrap()["review_drafts"][0]["body"],
            "Check the new branch."
        );
    }

    fn target(block: &str) -> Target {
        Target {
            session: "session:fixture".into(),
            block: block.into(),
        }
    }

    fn patch(block: &str, root: &str, owner: Option<&str>, file: &str) -> GitBookmark {
        let mut saved = json!({
            "target": target(block), "root": root, "scope": DiffScope::Unstaged,
            "position": {"path": file, "location": null, "highlight": false},
            "context": "git_default"
        });
        if let Some(owner) = owner {
            saved["owner"] = json!(owner);
        }
        serde_json::from_value(saved).unwrap()
    }

    #[test]
    fn a_git_bookmark_follows_its_owner_and_keeps_earlier_checkouts() {
        let old = target("block:old");
        let moved = target("block:moved");
        let mut prefs = ReviewRecords {
            last_git_patch: Some(patch("block:shell", "/plain", None, "shell.rs")),
            ..ReviewRecords::default()
        };
        assert_eq!(
            prefs
                .git_patch(&target("block:shell"), "/plain", None)
                .unwrap()
                .caption(),
            "Unstaged · shell.rs"
        );
        let initial = patch(&old.block, "/checkout", Some("claude"), "before.rs");
        let other = patch(&old.block, "/checkout", Some("codex"), "other.rs");
        let fork = patch(&moved.block, "/fork", Some("claude"), "fork.rs");
        for bookmark in [&initial, &other, &fork] {
            prefs.remember_git_patch(bookmark.clone());
        }
        assert!(prefs.last_git_patch.is_none());
        assert!(prefs.git_patch(&moved, "/checkout", Some("claude")) == Some(&initial));
        assert!(prefs.git_patch(&old, "/checkout", Some("codex")) == Some(&other));
        assert!(prefs.git_patch(&moved, "/fork", Some("claude")) == Some(&fork));
        assert!(
            prefs
                .git_patch(&old, "/checkout", Some("replacement"))
                .is_none()
        );
        let updated = patch(&moved.block, "/checkout", Some("claude"), "after.rs");
        prefs.remember_git_patch(updated.clone());
        assert!(prefs.git_patch(&moved, "/checkout", Some("claude")) == Some(&updated));
        assert_eq!(prefs.git_patches.len(), 4);
    }
}
