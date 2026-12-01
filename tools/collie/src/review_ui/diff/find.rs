use collie::review_diff::Kind;
use rune::{El, Key, TextEdit, Tx, row};

use super::{FIND, SCROLL};
use crate::{
    State,
    review_ui::{Detail, ReviewState, chip, patch_toolbar},
    theme,
    ui::{color, form_field, label},
};

pub(in crate::review_ui) struct Finder {
    pub open: bool,
    return_focus: Option<&'static str>,
    all_files: bool,
    edit: TextEdit,
    applied: String,
    patch_revision: u64,
    file: Option<usize>,
    matches: Vec<(usize, usize)>,
    index: usize,
}

impl Default for Finder {
    fn default() -> Self {
        Self {
            open: false,
            return_focus: None,
            all_files: false,
            edit: TextEdit::new(""),
            applied: String::new(),
            patch_revision: 0,
            file: None,
            matches: Vec::new(),
            index: 0,
        }
    }
}

impl Finder {
    pub(in crate::review_ui) fn invalidate(&mut self) {
        self.applied.clear();
    }

    pub(in crate::review_ui) fn active_in_file(&self) -> bool {
        self.open && !self.all_files && !self.applied.is_empty()
    }

    fn status(&self, patch_revision: u64, file: usize, highlight: Option<usize>) -> String {
        if self.applied.is_empty()
            || self.applied != self.edit.text
            || self.patch_revision != patch_revision
            || self.file != (!self.all_files).then_some(file)
        {
            "↵ Find".into()
        } else if self.matches.is_empty() {
            "No matches".into()
        } else if self
            .matches
            .get(self.index)
            .is_some_and(|point| point.0 == file && Some(point.1) == highlight)
        {
            format!("{} of {}", self.index + 1, self.matches.len())
        } else {
            format!("{} matches", self.matches.len())
        }
    }
}

impl ReviewState {
    pub(in crate::review_ui) fn open_find(
        &mut self,
        tx: &mut Tx,
        return_focus: Option<&'static str>,
    ) {
        self.finder.open = true;
        self.finder.return_focus = return_focus;
        tx.focus(FIND, false);
    }

    pub(in crate::review_ui) fn close_find(&mut self, tx: &mut Tx, restore_origin: bool) {
        self.finder.open = false;
        let origin = self.finder.return_focus.take();
        if let Some(trigger) = origin.filter(|_| restore_origin) {
            tx.focus_when_shown(trigger, tx.by_keys());
        } else {
            let fallback = if !self.has_continuous_files()
                && self.file().is_some_and(|file| file.lines.is_empty())
            {
                patch_toolbar::OPTIONS
            } else {
                SCROLL
            };
            tx.focus(fallback, false);
        }
    }

    fn switch_search_scope(&mut self, tx: &mut Tx) {
        self.finder.all_files = !self.finder.all_files;
        self.finder.applied.clear();
        self.find_in_diff(false, tx);
        tx.focus(FIND, false);
    }

    pub(in crate::review_ui) fn find_in_diff(&mut self, previous: bool, tx: &mut Tx) {
        let wanted = self.finder.edit.text.as_str();
        if wanted.trim().is_empty() {
            self.finder.applied.clear();
            self.finder.matches.clear();
            if self.hunk_focus.is_none() {
                self.highlight = None;
            }
            return;
        }
        let scope = (!self.finder.all_files).then_some(self.file);
        let rescanning = wanted != self.finder.applied
            || self.finder.file != scope
            || self.finder.patch_revision != self.patch_revision;
        if rescanning {
            let needle = wanted.to_lowercase();
            let Detail::Diff(diff) = &self.detail else {
                return;
            };
            let start = scope.unwrap_or(0);
            let end = scope.map_or(diff.files.len(), |file| file + 1);
            let Some(files) = diff.files.get(start..end) else {
                return;
            };
            let review = &*self;
            self.finder.matches = files
                .iter()
                .enumerate()
                .filter(|(file, _)| review.includes_patch_file(start + file))
                .flat_map(|(file, patch)| {
                    let needle = &needle;
                    patch
                        .lines
                        .iter()
                        .enumerate()
                        .filter_map(move |(line, change)| {
                            (review.includes_patch_line(start + file, line)
                                && !matches!(change.kind, Kind::Hunk | Kind::Note)
                                && change.source_text().to_lowercase().contains(needle))
                            .then_some((start + file, line))
                        })
                })
                .collect();
            self.finder.applied = wanted.to_owned();
            self.finder.patch_revision = self.patch_revision;
            self.finder.file = scope;
        }
        let matches = &self.finder.matches;
        if matches.is_empty() {
            if self.hunk_focus.is_none() {
                self.highlight = None;
            }
            return;
        }
        let count = matches.len();
        let from_selected_match = !rescanning
            && matches
                .get(self.finder.index)
                .is_some_and(|point| point.0 == self.file && Some(point.1) == self.highlight);
        self.finder.index = if from_selected_match {
            (self.finder.index + if previous { count - 1 } else { 1 }) % count
        } else if previous {
            (matches.partition_point(|point| point.0 <= self.file) + count - 1) % count
        } else {
            matches.partition_point(|point| point.0 < self.file) % count
        };
        let (file, line) = matches[self.finder.index];
        if file != self.file {
            self.select_file(file, tx);
        }
        self.highlight = Some(line);
        self.reveal(tx);
    }
}

pub(super) fn search_panel(r: &ReviewState) -> El {
    let focused = r.hunk_focus.is_some();
    let scope = if focused {
        "Find in focused hunk"
    } else if r.finder.all_files && r.scoped_report_files().is_some() {
        "Find in linked changes"
    } else if r.finder.all_files {
        "Find in all files"
    } else {
        "Find in this file"
    };
    row()
        .w_full()
        .items_center()
        .gap(7.0)
        .px(10.0)
        .py(5.0)
        .fill(color(theme::CHROME))
        .child(
            form_field(&r.finder.edit)
                .key(FIND)
                .label(scope)
                .placeholder(scope, color(theme::MUTED))
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut State| &mut s.review.finder.edit)
                .on_input_paste(|s: &mut State, clipboard, _| {
                    let source = clipboard.text();
                    if !source.contains('\t') {
                        return false;
                    }
                    // Let a pasted code line keep tabs in the single-line field.
                    let query: String = source
                        .chars()
                        .filter(|&ch| {
                            ch == '\t'
                                || (!ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}'))
                        })
                        .collect();
                    s.review.finder.edit.insert(&query);
                    true
                })
                .on_input_key(|s: &mut State, event, tx| {
                    match event.key {
                        Key::Enter => s.review.find_in_diff(event.mods.shift, tx),
                        Key::Escape => s.review.close_find(tx, true),
                        _ => return false,
                    }
                    true
                }),
        )
        .children((!focused).then(|| {
            chip(
                "diff-find-scope",
                if r.finder.all_files {
                    "All files"
                } else {
                    "This file"
                },
                r.finder.all_files,
                |s, tx| s.review.switch_search_scope(tx),
            )
            .label("Switch search scope")
        }))
        .child(
            label(r.finder.status(r.patch_revision, r.file, r.highlight))
                .role("status")
                .help("Press Return to search or visit the next match")
                .truncate(),
        )
        .child(
            row()
                .gap(3.0)
                .child(match_button(true))
                .child(match_button(false)),
        )
}

fn match_button(previous: bool) -> El {
    let (key, glyph, name, shortcut) = if previous {
        ("diff-find-previous", "↑", "Previous match", "Shift-Return")
    } else {
        ("diff-find-next", "↓", "Next match", "Return")
    };
    chip(key, glyph, false, move |s, tx| {
        s.review.find_in_diff(previous, tx)
    })
    .w(28.0)
    .px(0.0)
    .label(name)
    .help(format!("{name} ({shortcut})"))
}

pub(crate) fn focus_find(s: &mut State, tx: &mut Tx) -> bool {
    if !s.review.open || !matches!(s.review.detail, Detail::Diff(_)) {
        return false;
    }
    if !s.review.finder.open {
        s.review.open_find(tx, None);
    } else {
        tx.focus(FIND, false);
    }
    true
}
