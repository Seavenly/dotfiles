use std::time::Duration;

use collie::worktree::Repository;
use rune::{El, Key, KeyEvent, TextEdit, Tx, row};

use super::{SCROLL, WorktreeView, file_diff, file_row_key};
use crate::{
    State, theme,
    ui::{chrome_button, color, form_field, search_icon},
};

const INPUT: &str = "git-file-search-input";
const OPEN: &str = "git-file-search-open";
pub(super) const DEBOUNCE: Duration = Duration::from_millis(180);

#[derive(Default)]
pub(super) struct Search {
    root: Option<String>,
    input: TextEdit,
    pub(super) requested: Option<String>,
    pub(super) loaded: Option<String>,
    pub(super) highlighted: Option<String>,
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
}

fn close(s: &mut State, tx: &mut Tx) {
    let files = &mut s.command.worktree.files;
    files.root = None;
    files.highlighted = None;
    tx.focus_when_shown(OPEN, false);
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
    let Some((target, repo)) = git.target.as_ref().and_then(|(epoch, target)| {
        let repo = git.value.as_ref()?.repository.as_ref()?;
        (*epoch == s.snapshot.connection_epoch
            && s.snapshot.selected.as_ref() == Some(target)
            && git.files.root.as_ref() == Some(&repo.root)
            && git.files.query().is_some()
            && git.files.message(repo, git.error.is_some()).is_none())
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
            let selected = if git.files.highlighted.is_some() {
                cursor.and_then(|index| repo.files.get(index))
            } else {
                repo.files.first()
            };
            if let Some(file) = selected {
                s.open_local_diff(
                    target.clone(),
                    repo.root.clone(),
                    file_diff(file),
                    Some(file.path.clone()),
                    tx,
                );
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

pub(super) fn open_button(git: &WorktreeView, repo: &Repository) -> Option<El> {
    if repo.total < 2 || git.files.root.as_ref() == Some(&repo.root) {
        return None;
    }
    let root = repo.root.clone();
    Some(
        chrome_button(OPEN, "", false, move |s, tx| {
            let files = &mut s.command.worktree.files;
            files.root = Some(root.clone());
            files.input = TextEdit::new("");
            files.highlighted = None;
            tx.focus_when_shown(INPUT, false);
        })
        .label("Find changed files")
        .help("Filter by file path or name")
        .press_on_return()
        .size(25.0, 25.0)
        .px(4.0)
        .child(search_icon().a11y_hidden()),
    )
}

pub(super) fn search_field(git: &WorktreeView, repo: &Repository) -> Option<El> {
    (git.files.root.as_ref() == Some(&repo.root)).then(|| {
        row()
            .key("git-file-search")
            .w_full()
            .gap(5.0)
            .items_center()
            .py(4.0)
            .fill(color(theme::PANEL))
            .sticky_top(0.0)
            .child(
                form_field(&git.files.input)
                    .key(INPUT)
                    .role("searchbox")
                    .label("Find changed files")
                    .help("Use Up and Down to select a matching file, then Return to open it")
                    .placeholder("File path or name…", color(theme::MUTED))
                    .grow(1.0)
                    .min_w(0.0)
                    .h(29.0)
                    .on_edit(|s: &mut State| &mut s.command.worktree.files.input)
                    .on_input_key(key),
            )
            .child(
                chrome_button("git-file-search-close", "Close", false, close)
                    .press_on_return()
                    .shortcut_hint("Escape")
                    .h(26.0)
                    .px(7.0),
            )
    })
}
