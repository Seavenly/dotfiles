use std::{cell::RefCell, rc::Rc};

use collie::review_diff::{Diff, FileDiff, escaped_path};
use rune::{Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text};

use super::{Detail, ReviewState, empty};
use crate::{
    State,
    command_ui::match_words,
    theme,
    ui::{browse_tabs, chrome_button, color, divider, font, form_field, form_overlay, label},
};

const INPUT: &str = "diff-file-query";
const CLOSE: &str = "diff-file-picker-close";
const RESULTS: &str = "diff-file-picker-results";

pub(super) struct Picker {
    query: TextEdit,
    selected: Option<usize>,
    scope: Scope,
    return_focus: Option<(String, bool)>,
    files: RefCell<Option<FileMatches>>,
}

struct FileMatches {
    revision: u64,
    query: String,
    indices: Rc<[usize]>,
    names: Option<Box<[SearchName]>>,
}

struct SearchName {
    path: String,
    previous: String,
}

impl From<&FileDiff> for SearchName {
    fn from(file: &FileDiff) -> Self {
        Self {
            path: file.path.to_lowercase(),
            previous: file.old_path.as_deref().unwrap_or_default().to_lowercase(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Scope {
    Files,
    Report,
    Hunks,
}

impl Picker {
    fn options(&self, review: &ReviewState) -> Rc<[usize]> {
        let query = &self.query.text;
        if self.scope != Scope::Files {
            return self.scope.options(review, query, None).into();
        }
        let revision = review.patch_revision;
        let mut cached = self.files.borrow_mut();
        if let Some(matches) = cached.as_ref()
            && matches.revision == revision
            && matches.query == *query
        {
            return Rc::clone(&matches.indices);
        }
        let mut names = cached
            .take()
            .filter(|matches| matches.revision == revision)
            .and_then(|matches| matches.names);
        if names.is_none()
            && !query.trim().is_empty()
            && let Detail::Diff(diff) = &review.detail
        {
            names = Some(diff.files.iter().map(SearchName::from).collect());
        }
        let indices: Rc<[usize]> = self.scope.options(review, query, names.as_deref()).into();
        *cached = Some(FileMatches {
            revision,
            query: query.clone(),
            indices: Rc::clone(&indices),
            names,
        });
        indices
    }

    fn active(&self, options: &[usize], current: usize) -> usize {
        if let Some(selected) = self.selected {
            selected.min(options.len().saturating_sub(1))
        } else if self.query.text.trim().is_empty() {
            options
                .iter()
                .position(|&file| file == current)
                .unwrap_or_default()
        } else {
            0
        }
    }
}

pub(crate) fn open(s: &State) -> bool {
    s.review.file_picker.is_some()
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) -> bool {
    if !s.review.open || !matches!(s.review.detail, Detail::Diff(_)) {
        return false;
    }
    if s.review.file_picker.is_some() {
        close(s, tx);
    } else {
        let revealed = super::patch_toolbar::reveal_patch(s, tx);
        let scope = if s.review.scoped_report_files().is_some_and(|group| {
            s.review.is_local_diff() || !group.indices.is_empty() || group.paths.len() > 1
        }) {
            Scope::Report
        } else {
            Scope::Files
        };
        show(s, tx, scope, revealed);
    }
    true
}

fn show(s: &mut State, tx: &mut Tx, scope: Scope, return_to_patch: bool) {
    let review = &mut s.review;
    let current = scope.current(review);
    let return_focus = if let Some(picker) = review.file_picker.take() {
        picker.return_focus
    } else if return_to_patch {
        None
    } else {
        tx.focused().map(|key| {
            let key = if key == "diff-file-picker" {
                super::patch_toolbar::options_origin(review)
            } else {
                key
            };
            (key.to_owned(), tx.focus_visible())
        })
    };
    review.file_picker = Some(Picker {
        query: TextEdit::new(""),
        selected: None,
        scope,
        return_focus,
        files: RefCell::default(),
    });
    if scope.only_missing(review).is_some() {
        tx.focus(CLOSE, tx.by_keys());
    } else {
        // A touch can browse files first. Keep the keyboard when changing scope during a search.
        let focus = if tx.touch_tap() && tx.focused() != Some(INPUT) {
            CLOSE
        } else {
            INPUT
        };
        tx.focus(focus, false);
        tx.scroll_into_view_in(RESULTS, key(scope, current));
    }
}

fn scope_tab(scope: Scope, active: Scope, button_height: f32) -> El {
    let name = match scope {
        Scope::Files => "Files",
        Scope::Report => "Linked",
        Scope::Hunks => "Hunks",
    };
    chrome_button(scope.tab_key(), name, scope == active, move |s, tx| {
        if s.review
            .file_picker
            .as_ref()
            .is_some_and(|picker| picker.scope != scope)
        {
            show(s, tx, scope, false);
        }
    })
    .h(button_height)
    .min_w(button_height)
    .preserve_focus_on_press(true)
    .role("tab")
    .focus_selected(scope == active)
    .press_on_return()
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some((key, visible)) = s
        .review
        .file_picker
        .take()
        .and_then(|picker| picker.return_focus)
    {
        tx.focus_when_shown(key, visible || tx.by_keys());
    } else {
        focus_patch(&s.review, tx);
    }
}

fn focus_patch(review: &ReviewState, tx: &mut Tx) {
    tx.focus_when_shown(review.patch_keyboard_target(), tx.by_keys());
}

fn key(scope: Scope, position: usize) -> String {
    match scope {
        Scope::Files | Scope::Report => format!("diff-file-pick/{position}"),
        Scope::Hunks => format!("diff-hunk-pick/{position}"),
    }
}

impl Scope {
    fn tab_key(self) -> &'static str {
        match self {
            Self::Files => "diff-pick-files",
            Self::Report => "diff-pick-report",
            Self::Hunks => "diff-pick-hunks",
        }
    }

    fn only_missing(self, review: &ReviewState) -> Option<&[String]> {
        review
            .report_files
            .as_ref()
            .filter(|group| {
                self == Self::Report && group.indices.is_empty() && !group.missing.is_empty()
            })
            .map(|group| group.missing.as_slice())
    }

    fn current(self, review: &ReviewState) -> usize {
        match self {
            Self::Files | Self::Report => review.file,
            Self::Hunks => review.file().map_or(0, |file| {
                let visible = file.patch_line_at(review.visible_rows.start, review.split());
                let line = review.highlight.or(visible).unwrap_or_default();
                let before = file.hunks.partition_point(|&hunk| hunk <= line);
                file.hunks
                    .get(before.saturating_sub(1))
                    .copied()
                    .unwrap_or_default()
            }),
        }
    }

    fn options(
        self,
        review: &ReviewState,
        query: &str,
        names: Option<&[SearchName]>,
    ) -> Vec<usize> {
        match self {
            Self::Files => match &review.detail {
                Detail::Diff(diff) => matching_files(diff, query, 0..diff.files.len(), names),
                _ => Vec::new(),
            },
            Self::Report => match (&review.detail, &review.report_files) {
                (Detail::Diff(diff), Some(group)) => {
                    matching_files(diff, query, group.indices.iter().copied(), None)
                }
                _ => Vec::new(),
            },
            Self::Hunks => review.file().map_or_else(Vec::new, |file| {
                matching_hunks(
                    file,
                    query,
                    review
                        .report_file(review.file)
                        .map(|selection| selection.hunks.as_slice()),
                )
            }),
        }
    }
}

fn matching_files(
    diff: &Diff,
    query: &str,
    files: impl Iterator<Item = usize>,
    names: Option<&[SearchName]>,
) -> Vec<usize> {
    let lower = query.to_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    if words.is_empty() {
        return files.collect();
    }
    let mut matches: Vec<_> = files
        .filter_map(|index| {
            let uncached;
            let name = if let Some(names) = names {
                names.get(index)?
            } else {
                uncached = SearchName::from(diff.files.get(index)?);
                &uncached
            };
            let leaf = name.path.rsplit('/').next().unwrap_or(&name.path);
            match_words(
                &words,
                &[
                    (leaf, 0, true),
                    (&name.path, 5, true),
                    (&name.previous, 10, true),
                ],
            )
            .map(|rank| (rank, index))
        })
        .collect();
    matches.sort_unstable();
    matches.into_iter().map(|(_, index)| index).collect()
}

fn matching_hunks(
    file: &FileDiff,
    query: &str,
    scope: Option<&[std::ops::Range<usize>]>,
) -> Vec<usize> {
    let lower = query.to_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    let hunks = file.hunks.iter().copied().filter(|line| {
        scope.is_none_or(|ranges| {
            ranges.is_empty() || ranges.iter().any(|range| range.contains(line))
        })
    });
    if words.is_empty() {
        return hunks.collect();
    }
    let mut matches: Vec<_> = hunks
        .filter_map(|line| {
            let header = file.lines[line].text.to_lowercase();
            match_words(&words, &[(&header, 0, true)]).map(|rank| (rank, line))
        })
        .collect();
    matches.sort_unstable();
    matches.into_iter().map(|(_, line)| line).collect()
}

#[derive(Clone, Copy)]
struct Choice {
    scope: Scope,
    revision: u64,
    file: usize,
}

impl Choice {
    fn current(review: &ReviewState, scope: Scope) -> Self {
        Self {
            scope,
            revision: review.patch_revision,
            file: review.file,
        }
    }

    fn open(self, s: &mut State, selection: usize, tx: &mut Tx) {
        let review = &mut s.review;
        if review.patch_revision != self.revision
            || review
                .file_picker
                .as_ref()
                .is_none_or(|picker| picker.scope != self.scope)
        {
            return;
        }
        match self.scope {
            Scope::Files | Scope::Report
                if self.scope == Scope::Files
                    || review
                        .report_files
                        .as_ref()
                        .is_some_and(|group| group.indices.contains(&selection)) =>
            {
                review.clear_hunk_focus();
                review.set_file(selection, tx);
            }
            Scope::Files | Scope::Report => return,
            Scope::Hunks
                if review.file == self.file
                    && review.includes_report_line(self.file, selection)
                    && review
                        .file()
                        .is_some_and(|file| file.hunks.binary_search(&selection).is_ok()) =>
            {
                review.reveal_report_line(selection);
                review.highlight = Some(selection);
                review.thread_preview = None;
                review.reveal(tx);
            }
            Scope::Hunks => return,
        }
        review.file_picker = None;
        focus_patch(review, tx);
    }
}

fn input(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        close(s, tx);
        return true;
    }
    if event.mods != Default::default() || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(picker) = &s.review.file_picker else {
        return false;
    };
    let choice = Choice::current(&s.review, picker.scope);
    let items = picker.options(&s.review);
    if !items.is_empty() {
        let position = picker.active(&items, picker.scope.current(&s.review));
        if event.key == Key::Enter {
            if !tx.key_repeat() {
                choice.open(s, items[position], tx);
            }
        } else {
            let offset = if event.key == Key::Up {
                items.len() - 1
            } else {
                1
            };
            let next = (position + offset) % items.len();
            let picker = s.review.file_picker.as_mut().expect("Picker is open");
            picker.selected = Some(next);
            tx.scroll_into_view_in(RESULTS, key(picker.scope, items[next]));
        }
    }
    true
}

fn file_result(s: &State, file: usize, choice: Choice, active: bool, height: f32) -> El {
    let Detail::Diff(diff) = &s.review.detail else {
        return el();
    };
    let Some(patch) = diff.files.get(file) else {
        return el();
    };
    let path = escaped_path(&patch.path);
    let full_path = patch
        .old_path
        .as_deref()
        .filter(|&old| old != patch.path)
        .map(|old| format!("{} → {path}", escaped_path(old)));
    let full_path = full_path.as_deref().unwrap_or(path.as_ref());
    option_row(full_path, active, choice, file, height)
        .child(
            label(patch.status.letter())
                .font(font(11.0, 600.0).mono())
                .color(color(theme::PROSE)),
        )
        .child(
            text(path.as_ref())
                .grow(1.0)
                .min_w(0.0)
                .truncate_head()
                .help_when_truncated(full_path)
                .font(font(12.0, 500.0))
                .color(color(theme::TEXT)),
        )
        .children(super::diff::line_counts(patch))
}

fn option_row(title: &str, active: bool, choice: Choice, position: usize, height: f32) -> El {
    row()
        .role("option")
        .focusable(true)
        .focus_selected(active)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .press_on_return()
        .label(title)
        .w_full()
        .h(height)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(4.0)
        .fill(if active {
            color(theme::SELECTED)
        } else {
            Color::TRANSPARENT
        })
        .hover(color(theme::option_hover(active)))
        .child(el().w(2.0).h(17.0).radius(1.0).fill(if active {
            color(theme::ACCENT)
        } else {
            Color::TRANSPARENT
        }))
        .on_press_tx(crate::journal::press("file-choice", move |s, tx| {
            choice.open(s, position, tx)
        }))
}

fn result(s: &State, selection: usize, choice: Choice, active: bool, height: f32) -> El {
    if choice.scope != Scope::Hunks {
        return file_result(s, selection, choice, active, height);
    }
    let Some(line) = s.review.file().and_then(|file| file.lines.get(selection)) else {
        return el();
    };
    let header = &line.text;
    let (range, context) = header
        .strip_prefix("@@")
        .and_then(|start| start.split_once("@@"))
        .unwrap_or((header, ""));
    let range = range.trim();
    let context = context.trim();
    option_row(header, active, choice, selection, height)
        .child(label(range).color(color(theme::PROSE)).truncate())
        .children((!context.is_empty()).then(|| {
            text(context)
                .font(font(12.0, 500.0).mono())
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(header)
        }))
}

pub(crate) fn view(
    s: &State,
    bounds @ [_, _, width, viewport_height]: [f32; 4],
    touch: bool,
) -> Option<El> {
    let ReviewState {
        file_picker: Some(picker),
        detail: Detail::Diff(diff),
        ..
    } = &s.review
    else {
        return None;
    };
    let scope = picker.scope;
    let current_file = s.review.file();
    let (title, prompt, empty_message, unit, total) = match scope {
        Scope::Files => (
            "Go to changed file",
            "Search file names and paths…",
            "No changed files match your search.",
            "files",
            diff.files.len(),
        ),
        Scope::Report => (
            "Files from report",
            "Search the linked file names…",
            "No linked files match this patch or search.",
            "linked files",
            s.review
                .report_files
                .as_ref()
                .map_or(0, |group| group.indices.len()),
        ),
        Scope::Hunks => (
            "Go to hunk in this file",
            "Search function names and line ranges…",
            "No hunks in this file match your search.",
            "hunks",
            current_file.map_or(0, |file| {
                s.review
                    .report_file(s.review.file)
                    .filter(|selection| !selection.hunks.is_empty())
                    .map_or(file.hunks.len(), |selection| selection.hunks.len())
            }),
        ),
    };
    let options = picker.options(&s.review);
    let active = picker.active(&options, scope.current(&s.review));
    let count = options.len();
    let selected_key = options.get(active).map(|&index| key(scope, index));
    let keys = options.clone();
    let choice = Choice::current(&s.review, scope);
    let missing_files = scope.only_missing(&s.review);
    let title = if missing_files.is_some() {
        "Missing report files"
    } else {
        title
    };
    let short = s.compact_layout && viewport_height <= 200.0;
    let button_height: f32 = if touch || width < 520.0 { 44.0 } else { 28.0 };
    let result_height = if touch { 44.0 } else { 32.0 };
    let scopes = picker_scopes(s, scope, button_height);
    let title_in_header = missing_files.is_some() || scopes.is_none() || !s.compact_layout;
    let results = if let Some(paths) = missing_files {
        col()
            .w_full()
            .px(14.0)
            .py(8.0)
            .gap(5.0)
            .role("list")
            .label(title)
            .children(paths.iter().map(|path| {
                let path = escaped_path(path);
                label(path.as_ref())
                    .role("listitem")
                    .truncate_head()
                    .help(path.as_ref())
            }))
    } else if count == 0 {
        empty(empty_message)
    } else {
        col()
            .w_full()
            .px(8.0)
            .py(if short { 2.0 } else { 4.0 })
            .gap(3.0)
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                result_height,
                move |_: &State, index| key(scope, keys[index]).into(),
                move |s: &State, index| {
                    result(s, options[index], choice, index == active, result_height)
                },
            )
            .virtual_rows_version((
                choice.revision,
                choice.file,
                scope,
                picker.query.text.clone(),
                touch,
            ))
    };
    let search = missing_files.is_none().then(|| {
        let field = form_field(&picker.query)
            .key(INPUT)
            .role("searchbox")
            .label(title)
            .controls(RESULTS)
            .placeholder(prompt, color(theme::MUTED))
            .w_full()
            .min_w(0.0)
            .h(if touch { 44.0 } else { 34.0 })
            .on_edit(|s: &mut State| {
                &mut s
                    .review
                    .file_picker
                    .as_mut()
                    .expect("File picker open")
                    .query
            })
            .on_input_change(|s: &mut State, tx| {
                let picker = s.review.file_picker.as_mut().expect("File picker open");
                picker.selected = None;
                let scope = picker.scope;
                if picker.query.text.trim().is_empty() {
                    tx.scroll_into_view_in(RESULTS, key(scope, scope.current(&s.review)));
                } else {
                    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
                }
            })
            .on_input_key(input);
        if let Some(key) = &selected_key {
            field.active_descendant(key)
        } else {
            field
        }
    });
    let height = missing_files.map_or_else(
        || 126.0 + (result_height + 3.0) * count.clamp(1, 8) as f32,
        |paths| 92.0 + 20.0 * paths.len().min(8) as f32,
    );
    Some(
        form_overlay("diff-file-picker-layer", bounds)
            .py(if short { 4.0 } else { 10.0 })
            .child(
                col()
                    .key("diff-file-picker-dialog")
                    .w_frac(0.93)
                    .max_w(540.0)
                    .h_full()
                    .max_h(height)
                    .min_h(0.0)
                    .radius(8.0)
                    .role("dialog")
                    .label(title)
                    .modal_tx(true, close)
                    .fill(color(theme::CHROME))
                    .border(1.0, color(theme::BORDER))
                    .child(
                        row()
                            .h(42.0_f32.max(button_height))
                            .px(12.0)
                            .gap(8.0)
                            .items_center()
                            .children(title_in_header.then(|| {
                                text(title)
                                    .key("diff-file-picker-heading")
                                    .font(font(15.0, 650.0))
                                    .color(color(theme::TEXT))
                                    .min_w(0.0)
                                    .truncate()
                                    .grow(1.0)
                            }))
                            .children(scopes)
                            .children((!title_in_header).then(|| {
                                el().key("diff-file-picker-scope-gap").grow(1.0)
                            }))
                            .child(
                                chrome_button(CLOSE, "Close", false, close)
                                    .h(button_height)
                                    .min_w(44.0),
                            ),
                    )
                    .children(search.map(|search| {
                        col()
                            .w_full()
                            .px(10.0)
                            .pb(if short { 2.0 } else { 8.0 })
                            .child(search)
                    }))
                    .child(divider())
                    .child(
                        col()
                            .key(RESULTS)
                            .role(if missing_files.is_none() {
                                "listbox"
                            } else {
                                "group"
                            })
                            .label(if missing_files.is_none() {
                                "Matching changes"
                            } else {
                                "Missing files"
                            })
                            .w_full()
                            .grow(1.0)
                            .min_h(0.0)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .on_layout_tx(move |_: &mut State, _, tx| {
                                if let Some(key) = &selected_key {
                                    tx.scroll_into_view_in(RESULTS, key);
                                }
                                tx.live_only();
                            })
                            .child(results),
                    )
                    .child(divider())
                    .child(
                        row()
                            .w_full()
                            .h(28.0)
                            .px(12.0)
                            .gap(12.0)
                            .items_center()
                            .children(missing_files.is_none().then(|| {
                                label(format!("{count} of {total} {unit}"))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate()
                            }))
                            .children(
                                s.review
                                    .report_files
                                    .as_ref()
                                    .filter(|group| {
                                        scope == Scope::Report && !group.missing.is_empty()
                                    })
                                    .map(|group| {
                                        label(format!("{} missing", group.missing.len()))
                                            .key("report-missing-related")
                                            .color(color(theme::WORKING))
                                            .help(group.missing.join("\n"))
                                    }),
                            )
                            .children(
                                (missing_files.is_none() && (!touch || width >= 300.0))
                                    .then(|| label("↑ ↓ Select   ↵ Open").truncate()),
                            ),
                    ),
            ),
    )
}

fn picker_scopes(s: &State, scope: Scope, button_height: f32) -> Option<El> {
    let show_hunks =
        scope == Scope::Hunks || s.review.file().is_some_and(|file| !file.hunks.is_empty());
    let show_report = s.review.report_files.is_some();
    let show_all = !show_report || !s.review.is_local_diff();
    let scopes: Vec<_> = [
        show_report.then_some(Scope::Report),
        show_all.then_some(Scope::Files),
        show_hunks.then_some(Scope::Hunks),
    ]
    .into_iter()
    .flatten()
    .collect();
    (scopes.len() > 1).then(|| {
        let keys: Vec<_> = scopes.iter().copied().map(Scope::tab_key).collect();
        row()
            .key("diff-file-picker-scopes")
            .role("tablist")
            .label("Change scope")
            .focus_group()
            .on_key(move |_: &mut State, event, tx| browse_tabs(&keys, event, tx, None))
            .gap(4.0)
            .children(
                scopes
                    .into_iter()
                    .map(|item| scope_tab(item, scope, button_height)),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_queries_follow_renames_and_the_current_patch_order() -> anyhow::Result<()> {
        let rename = concat!(
            "diff --git a/src/Café.rs b/src/Updated.rs\n",
            "similarity index 100%\n",
            "rename from src/Café.rs\n",
            "rename to src/Updated.rs\n"
        );
        let added = concat!(
            "diff --git a/src/Handler.rs b/src/Handler.rs\n",
            "new file mode 100644\n",
            "--- /dev/null\n+++ b/src/Handler.rs\n",
            "@@ -0,0 +1 @@\n+new handler\n"
        );
        let mut review = ReviewState {
            detail: Detail::Diff(Diff::parse(&format!("{rename}{added}"))?.into()),
            ..Default::default()
        };
        let mut picker = Picker {
            query: TextEdit::new("CAFÉ"),
            selected: None,
            scope: Scope::Files,
            return_focus: None,
            files: RefCell::default(),
        };
        assert_eq!(picker.options(&review).as_ref(), [0]);
        picker.query = TextEdit::new("HANDLER");
        assert_eq!(picker.options(&review).as_ref(), [1]);
        picker.query = TextEdit::new("CAFÉ");
        assert_eq!(picker.options(&review).as_ref(), [0]);

        review.detail = Detail::Diff(Diff::parse(&format!("{added}{rename}"))?.into());
        review.patch_revision += 1;
        assert_eq!(picker.options(&review).as_ref(), [1]);
        picker.query = TextEdit::new("");
        assert_eq!(picker.options(&review).as_ref(), [0, 1]);
        Ok(())
    }
}
