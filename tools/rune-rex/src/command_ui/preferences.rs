#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rune_rex_prototype::{backend::Target, hq::Provider};
use serde::{Deserialize, Serialize};

use crate::review_ui::GitBookmark;

const GIT_PATCH_LIMIT: usize = 32;

type Edit = Box<dyn FnOnce(&mut Preferences) + Send>;

pub(super) struct Writer {
    worker: Option<(mpsc::Sender<Edit>, JoinHandle<()>)>,
    failure: Arc<Mutex<Option<String>>>,
}

impl Writer {
    pub(super) fn start(path: PathBuf, wake: rune::Waker) -> io::Result<Self> {
        let (edits, pending) = mpsc::channel::<Edit>();
        let failure = Arc::new(Mutex::new(None));
        let reported = failure.clone();
        let thread = thread::Builder::new()
            .name("command-settings".into())
            .spawn(move || {
                while let Ok(first) = pending.recv() {
                    let batch: Vec<_> = std::iter::once(first)
                        .chain(pending.try_iter().take(127))
                        .collect();
                    if let Err(error) = Preferences::edit(&path, move |prefs| {
                        for change in batch {
                            change(prefs);
                        }
                    }) {
                        *reported.lock().expect("Settings error lock") = Some(error.to_string());
                        wake();
                    }
                }
            })?;
        Ok(Self {
            worker: Some((edits, thread)),
            failure,
        })
    }

    pub(super) fn enqueue(&self, update: impl FnOnce(&mut Preferences) + Send + 'static) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|(edits, _)| edits.send(Box::new(update)).is_ok())
    }

    pub(super) fn take_error(&self) -> Option<String> {
        self.failure.lock().expect("Settings error lock").take()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some((edits, thread)) = self.worker.take() {
            drop(edits);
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
    pub by_space: bool,
    pub fold_settled: bool,
    pub sidebar_archive_open: bool,
    pub spaces_collapsed: bool,
    pub folded_spaces: BTreeSet<String>,
    pub task_order: Vec<String>,
    pub last_target: Option<Target>,
    pub pinned_terminal: Option<Target>,
    pub repo_sessions: BTreeMap<String, String>,
    pub pinned_repositories: Vec<String>,
    pub recent_repositories: Vec<String>,
    pub last_epic: Option<String>,
    pub epic_stories: BTreeMap<String, String>,
    pub epic_hide_done: bool,
    pub epic_hide_story: bool,
    pub epic_hide_index: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epic_index_width: Option<u16>,
    pub last_review: Option<crate::review_ui::Bookmark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_git_patch: Option<GitBookmark>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub git_patches: Vec<GitBookmark>,
    pub patch_display: crate::review_ui::PatchDisplay,
    pub review_sort: crate::review_ui::Sort,
    pub viewed_review_files: crate::review_ui::progress::Viewed,
    pub review_drafts: crate::review_ui::drafts::Notes,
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
    pub usage_journal: bool,
    pub desktop_alerts: bool,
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
            by_space: false,
            fold_settled: false,
            sidebar_archive_open: false,
            spaces_collapsed: false,
            folded_spaces: BTreeSet::new(),
            task_order: Vec::new(),
            last_target: None,
            pinned_terminal: None,
            repo_sessions: BTreeMap::new(),
            pinned_repositories: Vec::new(),
            recent_repositories: Vec::new(),
            last_epic: None,
            epic_stories: BTreeMap::new(),
            epic_hide_done: false,
            epic_hide_story: false,
            epic_hide_index: false,
            epic_index_width: None,
            last_review: None,
            last_git_patch: None,
            git_patches: Vec::new(),
            patch_display: crate::review_ui::PatchDisplay::default(),
            review_sort: crate::review_ui::Sort::default(),
            viewed_review_files: crate::review_ui::progress::Viewed::default(),
            review_drafts: crate::review_ui::drafts::Notes::default(),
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
            usage_journal: false,
            desktop_alerts: false,
        }
    }
}

pub(super) fn path(profile: Option<&str>) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let config = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/Rune Rex")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Rune Rex")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| home().map(|home| home.join(".config")))?
            .join("rune-rex")
    };
    let config = match profile {
        Some(name) => config.join("profiles").join(name),
        None => config,
    };
    Some(config.join("command.json"))
}

impl Preferences {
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

    pub(super) fn record_repository(&mut self, path: &str) {
        self.recent_repositories.retain(|saved| saved != path);
        self.recent_repositories.insert(0, path.to_owned());
        self.recent_repositories.truncate(12);
    }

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
    use rune_rex_prototype::worktree::DiffScope;
    use serde_json::json;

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
        let mut prefs = Preferences {
            last_git_patch: Some(patch("block:shell", "/plain", None, "shell.rs")),
            ..Preferences::default()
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
