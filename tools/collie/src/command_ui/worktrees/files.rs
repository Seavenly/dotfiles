use std::time::Duration;

use collie::{
    backend::Target,
    worktree::{DiffScope, Repository},
};
use rune::{El, Key, KeyEvent, TextEdit, Tx, row};

use super::{SCROLL, WorktreeView, control_size, file_diff, file_row_key};
use crate::{
    State, theme,
    ui::{chrome_button, color, form_field, search_icon},
};

const INPUT: &str = "git-file-search-input";
const OPEN: &str = "git-file-search-open";
pub(super) const RESULTS: &str = "git-changed-files";
pub(super) const DEBOUNCE: Duration = Duration::from_millis(180);

#[derive(Default)]
pub(super) struct Search {
    root: Option<String>,
    input: TextEdit,
    pub(super) requested: Option<String>,
    pub(super) loaded: Option<String>,
    pub(super) highlighted: Option<String>,
    review_visit: Option<u64>,
}

impl Search {
    fn query(&self) -> Option<String> {
        self.root.as_ref()?;
        let query = self.input.text.trim();
        (!query.is_empty()).then(|| query.chars().take(160).collect())
    }

    pub(super) fn update_query(&mut self) -> bool {
        let query = self.query();
        if self.requested == query {
            return false;
        }
        self.requested = query;
        self.highlighted = None;
        self.review_visit = None;
        true
    }

    pub(super) fn clear_on_checkout_change(&mut self, repo: Option<&Repository>) -> bool {
        if self
            .root
            .as_ref()
            .is_some_and(|root| repo.is_none_or(|repo| &repo.root != root))
        {
            self.root = None;
            self.requested = None;
            self.highlighted = None;
            self.review_visit = None;
            return true;
        }
        false
    }

    pub(super) fn message(&self, repo: &Repository, failed: bool) -> Option<&'static str> {
        let query = self.query();
        if query != self.loaded {
            Some(if failed && query == self.requested {
                "Couldn't search the checkout."
            } else {
                "Searching changed files…"
            })
        } else if query.is_some() {
            match repo.file_matches {
                Some(0) => Some("No matching files"),
                None => Some("File search unavailable on this HQ host"),
                Some(_) => None,
            }
        } else {
            None
        }
    }

    pub(super) fn open_in(&self, repo: &Repository) -> bool {
        self.root.as_ref() == Some(&repo.root)
    }

    fn is_current(&self, repo: &Repository, failed: bool) -> bool {
        self.open_in(repo) && self.message(repo, failed).is_none()
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    let files = &mut s.command.worktree.files;
    files.root = None;
    files.highlighted = None;
    files.review_visit = None;
    tx.focus_when_shown(OPEN, tx.by_keys());
    tx.scroll_into_view_in(SCROLL, OPEN);
}

pub(super) fn open_file(
    s: &mut State,
    target: &Target,
    root: &str,
    scope: DiffScope,
    path: &str,
    tx: &mut Tx,
) {
    let git = &s.command.worktree;
    let from_search = git.is_current(s)
        && git
            .value
            .as_ref()
            .and_then(|value| value.repository.as_ref())
            .is_some_and(|repo| {
                repo.root == root && git.files.is_current(repo, git.error.is_some())
            });
    let revision = s.review.selection_revision;
    s.open_local_diff(
        target.clone(),
        root.to_owned(),
        scope,
        Some(path.to_owned()),
        tx,
    );
    if from_search && revision != s.review.selection_revision {
        let search = &mut s.command.worktree.files;
        search.highlighted = Some(path.to_owned());
        search.review_visit = Some(s.review.selection_revision);
    }
}

pub(crate) fn return_to_search(s: &mut State, tx: &mut Tx) -> bool {
    if !s.review.open {
        return false;
    }
    let visit = s.command.worktree.files.review_visit.take();
    let git = &s.command.worktree;
    if visit != Some(s.review.selection_revision) || !git.is_current(s) {
        return false;
    }
    let key = git
        .value
        .as_ref()
        .and_then(|value| value.repository.as_ref())
        .filter(|repo| git.files.is_current(repo, git.error.is_some()))
        .and_then(|repo| {
            let path = git.files.highlighted.as_deref()?;
            repo.files.iter().find(|file| file.path == path)
        })
        .map(file_row_key);
    let Some(key) = key else {
        return false;
    };
    s.show_command(tx);
    crate::command_ui::pane_sizes::show(s, crate::command_ui::pane_sizes::Pane::Inspector);
    s.command.inspector.panel = crate::command_ui::inspector::Panel::Git;
    tx.focus_when_shown(INPUT, tx.by_keys());
    tx.scroll_center_in_instant(SCROLL, key);
    true
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        close(s, tx);
        return true;
    }
    if !matches!(event.key, Key::Enter | Key::Up | Key::Down) {
        return false;
    }
    let git = &s.command.worktree;
    let Some((target, repo)) = git.target.as_ref().and_then(|(_, target)| {
        let repo = git.value.as_ref()?.repository.as_ref()?;
        (git.is_current(s) && git.files.is_current(repo, git.error.is_some()))
            .then_some((target, repo))
    }) else {
        return true;
    };
    let cursor = git
        .files
        .highlighted
        .as_deref()
        .and_then(|path| repo.files.iter().position(|file| file.path == path));
    if event.key == Key::Enter {
        if !tx.key_repeat() {
            let selected = if git.files.highlighted.is_none() && git.files.query().is_some() {
                repo.files.first()
            } else {
                cursor.and_then(|index| repo.files.get(index))
            };
            if let Some(file) = selected {
                let (target, root, scope, path) = (
                    target.clone(),
                    repo.root.clone(),
                    file_diff(file),
                    file.path.clone(),
                );
                open_file(s, &target, &root, scope, &path, tx);
            }
        }
    } else {
        let last = repo.files.len().saturating_sub(1);
        let index = match (cursor, event.key == Key::Down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(index), true) => (index + 1).min(last),
            (Some(index), false) => index.saturating_sub(1),
        };
        if cursor != Some(index)
            && let Some(file) = repo.files.get(index)
        {
            let key = file_row_key(file);
            s.command.worktree.files.highlighted = Some(file.path.clone());
            tx.scroll_center_in_instant(SCROLL, key);
            tx.instant();
        } else {
            tx.live_only();
        }
    }
    true
}

pub(super) fn open_button(git: &WorktreeView, repo: &Repository, touch: bool) -> Option<El> {
    if repo.total < 2 || git.files.open_in(repo) {
        return None;
    }
    let root = repo.root.clone();
    Some(
        chrome_button(OPEN, "", false, move |s, tx| {
            let files = &mut s.command.worktree.files;
            files.root = Some(root.clone());
            files.input = TextEdit::new("");
            files.highlighted = None;
            files.review_visit = None;
            if crate::command_ui::pane_sizes::compact_tools(s) {
                tx.scroll_to_instant(SCROLL, 0.0, 0.0);
            }
            tx.focus_when_shown(INPUT, tx.by_keys());
        })
        .label("Find changed files")
        .help("Filter by file path or name")
        .press_on_return()
        .size(control_size(touch, 25.0), control_size(touch, 25.0))
        .px(4.0)
        .child(search_icon().a11y_hidden()),
    )
}

pub(super) fn search_field(git: &WorktreeView, repo: &Repository, touch: bool) -> Option<El> {
    git.files.open_in(repo).then(|| {
        let mut input = form_field(&git.files.input)
            .key(INPUT)
            .role("searchbox")
            .label("Find changed files")
            .controls(RESULTS)
            .help("Use Up and Down to select a matching file, then Return to open it")
            .placeholder("File path or name…", color(theme::MUTED))
            .grow(1.0)
            .min_w(0.0)
            .h(control_size(touch, 29.0))
            .on_edit(|s: &mut State| &mut s.command.worktree.files.input)
            .on_input_key(key);
        if git.files.message(repo, git.error.is_some()).is_none()
            && let Some(path) = git.files.highlighted.as_deref()
            && let Some(file) = repo.files.iter().find(|file| file.path == path)
        {
            input = input.active_descendant(file_row_key(file));
        }
        row()
            .key("git-file-search")
            .w_full()
            .gap(5.0)
            .items_center()
            .py(4.0)
            .fill(color(theme::PANEL))
            .sticky_top(0.0)
            .child(input)
            .child(
                chrome_button("git-file-search-close", "Close", false, close)
                    .press_on_return()
                    .shortcut_hint("Escape")
                    .h(control_size(touch, 26.0))
                    .px(7.0),
            )
    })
}
