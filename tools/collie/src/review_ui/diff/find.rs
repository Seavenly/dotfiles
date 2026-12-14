use std::ops::Range;

use collie::review_diff::{FileDiff, Kind, Line};
use rune::{Color, El, Key, KeyEvent, TextEdit, TextHighlight, Tx, row};

use super::{FIND, LINE_RENDER_LIMIT, SCROLL};
use crate::{
    State,
    review_ui::{Detail, ReviewState, context_gaps::Cursor, patch_toolbar},
    theme,
    ui::{chrome_button, color, font, form_field, label},
};

pub(in crate::review_ui) struct Finder {
    pub open: bool,
    return_focus: Option<&'static str>,
    all_files: bool,
    edit: TextEdit,
    applied: String,
    revision: (u64, u64),
    file: Option<usize>,
    matches: Vec<Match>,
    index: usize,
    marked: Option<(Match, Range<usize>)>,
}

pub(in crate::review_ui) const MATCH_MARK: &str = "diff-find-match";

impl Default for Finder {
    fn default() -> Self {
        Self {
            open: false,
            return_focus: None,
            all_files: false,
            edit: TextEdit::new(""),
            applied: String::new(),
            revision: (0, 0),
            file: None,
            matches: Vec::new(),
            index: 0,
            marked: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Match {
    Patch { file: usize, line: usize },
    Context(Cursor),
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum AtPatchRow {
    Context(u32),
    Patch,
}

impl Match {
    fn line(self, review: &ReviewState) -> Option<&Line> {
        match self {
            Self::Patch { file, line } => review.patch_file(file)?.lines.get(line),
            Self::Context(cursor) => {
                review
                    .gaps
                    .line_by_number(cursor.file, cursor.gap, cursor.number)
            }
        }
    }

    fn file(self) -> usize {
        match self {
            Self::Patch { file, .. } => file,
            Self::Context(cursor) => cursor.file,
        }
    }

    fn selected(self, review: &ReviewState) -> bool {
        match self {
            Self::Patch { file, line } => review.file == file && review.highlight == Some(line),
            Self::Context(cursor) => review.context_cursor() == Some(cursor),
        }
    }

    fn highlight(review: &ReviewState) -> Option<Self> {
        review
            .highlight
            .map(|line| Self::Patch {
                file: review.file,
                line,
            })
            .or_else(|| review.context_cursor().map(Self::Context))
    }

    fn position(self, review: &ReviewState) -> Option<(usize, usize, AtPatchRow)> {
        match self {
            Self::Patch { file, line } => Some((file, line, AtPatchRow::Patch)),
            Self::Context(Cursor { file, gap, number }) => {
                // Expanded lines are inserted before their gap's next patch row.
                let before = review.patch_file(file)?.gaps.get(gap)?.before;
                Some((file, before, AtPatchRow::Context(number)))
            }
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

    fn current(&self, review: &ReviewState) -> bool {
        !self.applied.is_empty()
            && self.applied == self.edit.text
            && self.revision == (review.patch_revision, review.gaps.revision())
            && self.file == (!self.all_files).then_some(review.file)
    }

    pub(super) fn paint(&self, review: &ReviewState, point: Match) -> Option<TextHighlight> {
        let (shown, range) = self.marked.as_ref()?;
        if *shown != point || !point.selected(review) || !self.current(review) {
            return None;
        }
        Some(
            TextHighlight::new(range.clone(), Color::TRANSPARENT)
                .ring(color(theme::WORKING), 1.0)
                .pad(0.0)
                .radius(2.0)
                .vpad(0.0)
                .key(MATCH_MARK),
        )
    }

    pub(in crate::review_ui) fn reveal_mark(
        &self,
        review: &ReviewState,
        row: &str,
        tx: &mut Tx,
    ) -> bool {
        if self
            .marked
            .as_ref()
            .is_some_and(|(point, _)| point.selected(review))
            && self.current(review)
        {
            tx.scroll_into_view_in(SCROLL, row);
            tx.scroll_center_in_instant(SCROLL, MATCH_MARK);
            true
        } else {
            false
        }
    }

    fn status(&self, review: &ReviewState) -> String {
        if !self.current(review) {
            "↵ Find".into()
        } else if self.matches.is_empty() {
            "No matches".into()
        } else if self
            .matches
            .get(self.index)
            .is_some_and(|point| point.selected(review))
        {
            format!("{} of {}", self.index + 1, self.matches.len())
        } else {
            format!("{} matches", self.matches.len())
        }
    }
}

fn source_match_range(source: &str, lowercase: &str) -> Option<Range<usize>> {
    let start = source.to_lowercase().find(lowercase)?;
    let end = start + lowercase.len();
    if source.is_ascii() {
        return Some(start..end);
    }
    let mut lowered = 0;
    let mut source_start = None;
    for (byte, character) in source.char_indices() {
        lowered += character.to_lowercase().map(char::len_utf8).sum::<usize>();
        if lowered > start {
            let from = *source_start.get_or_insert(byte);
            if lowered >= end {
                return Some(from..byte + character.len_utf8());
            }
        }
    }
    None
}

struct Query {
    needle: String,
    needle_ascii: bool,
    ascii: String,
}

impl Query {
    fn new(text: &str) -> Self {
        let needle = text.to_lowercase();
        Self {
            needle_ascii: needle.is_ascii(),
            needle,
            ascii: String::new(),
        }
    }

    fn matches(&mut self, source: &str) -> bool {
        if !source.is_ascii() {
            return source.to_lowercase().contains(&self.needle);
        }
        if !self.needle_ascii {
            return false;
        }
        self.ascii.clear();
        self.ascii.push_str(source);
        self.ascii.make_ascii_lowercase();
        self.ascii.contains(&self.needle)
    }
}

fn append_patch_matches(
    matches: &mut Vec<Match>,
    file: usize,
    rows: &[Line],
    first: usize,
    query: &mut Query,
) {
    matches.extend(rows.iter().enumerate().filter_map(|(offset, change)| {
        (!matches!(change.kind, Kind::Hunk | Kind::Note) && query.matches(change.source_text()))
            .then_some(Match::Patch {
                file,
                line: first + offset,
            })
    }));
}

fn append_file_matches(
    matches: &mut Vec<Match>,
    review: &ReviewState,
    file: usize,
    patch: &FileDiff,
    query: &mut Query,
) {
    if let Some(hunks) = review
        .patch_hunk_scope(file)
        .filter(|hunks| !hunks.is_empty())
    {
        for hunk in hunks {
            append_patch_matches(matches, file, &patch.lines[hunk.clone()], hunk.start, query);
        }
        return;
    }
    let mut from = 0;
    if review.gaps.enabled() {
        for (gap, spec) in patch.gaps.iter().enumerate() {
            let Some(lines) = review.gaps.open_lines(file, gap) else {
                continue;
            };
            let before = spec.before;
            append_patch_matches(matches, file, &patch.lines[from..before], from, query);
            matches.extend(lines.filter_map(|line| {
                query
                    .matches(line.source_text())
                    .then_some(Match::Context(Cursor {
                        file,
                        gap,
                        number: line.new?,
                    }))
            }));
            from = before;
        }
    }
    append_patch_matches(matches, file, &patch.lines[from..], from, query);
}

impl ReviewState {
    pub(in crate::review_ui) fn open_find(
        &mut self,
        tx: &mut Tx,
        return_focus: Option<&'static str>,
    ) {
        self.finder.open = true;
        self.finder.return_focus = return_focus;
        tx.focus_when_shown(FIND, false);
    }

    pub(in crate::review_ui) fn close_find(&mut self, tx: &mut Tx, restore_origin: bool) {
        self.finder.open = false;
        self.finder.marked = None;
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
            self.finder.marked = None;
            return;
        }
        let scope = (!self.finder.all_files).then_some(self.file);
        let rescanning = !self.finder.current(self);
        if rescanning {
            let mut query = Query::new(wanted);
            let Detail::Diff(diff) = &self.detail else {
                return;
            };
            let start = scope.unwrap_or(0);
            let end = scope.map_or(diff.files.len(), |file| file + 1);
            let Some(files) = diff.files.get(start..end) else {
                return;
            };
            let mut matches = Vec::new();
            for (offset, patch) in files.iter().enumerate() {
                let file = start + offset;
                if self.includes_patch_file(file) {
                    append_file_matches(&mut matches, self, file, patch, &mut query);
                }
            }
            self.finder.matches = matches;
            self.finder.applied = wanted.to_owned();
            self.finder.revision = (self.patch_revision, self.gaps.revision());
            self.finder.file = scope;
        }
        let matches = &self.finder.matches;
        if matches.is_empty() {
            self.finder.marked = None;
            return;
        }
        let count = matches.len();
        let from_selected_match = !rescanning
            && matches
                .get(self.finder.index)
                .is_some_and(|point| point.selected(self));
        self.finder.index = if from_selected_match {
            (self.finder.index + if previous { count - 1 } else { 1 }) % count
        } else if let Some(highlight) =
            Match::highlight(self).and_then(|point| point.position(self))
        {
            // A new query can match the selected line. Repeating it steps past that line.
            let include_anchor = if previous { rescanning } else { !rescanning };
            let end = matches.partition_point(|point| {
                point.position(self).is_some_and(|point| {
                    point < highlight || (include_anchor && point == highlight)
                })
            });
            (end + if previous { count - 1 } else { 0 }) % count
        } else if previous {
            (matches.partition_point(|point| point.file() <= self.file) + count - 1) % count
        } else {
            matches.partition_point(|point| point.file() < self.file) % count
        };
        let found = matches[self.finder.index];
        self.finder.marked = found.line(self).and_then(|line| {
            let source =
                source_match_range(line.source_text(), &self.finder.applied.to_lowercase())?;
            let range = line.display_range(source)?;
            let end = range
                .end
                .min(line.text.floor_char_boundary(LINE_RENDER_LIMIT));
            (range.start < end).then_some((found, range.start..end))
        });
        let file = found.file();
        if file != self.file {
            self.select_file(file, tx);
        }
        match found {
            Match::Patch { line, .. } => {
                self.highlight = Some(line);
                self.gaps.cursor = None;
            }
            Match::Context(cursor) => {
                self.highlight = None;
                self.gaps.cursor = Some(cursor);
            }
        }
        self.reveal(tx);
    }
}

pub(super) fn search_panel(r: &ReviewState, touch: bool) -> El {
    let focused = r.hunk_focus.is_some();
    let linked = r.scoped_report_files().is_some();
    let files = if linked {
        "Linked changes"
    } else {
        "All files"
    };
    let scope = if focused {
        "Find in focused hunk"
    } else if r.finder.all_files && linked {
        "Find in linked changes"
    } else if r.finder.all_files {
        "Find in all files"
    } else if r
        .report_file(r.file)
        .is_some_and(|file| !file.hunks.is_empty())
    {
        "Find in this file's linked hunks"
    } else {
        "Find in this file"
    };
    let status = r.finder.status(r);
    let button_height = crate::ui::controls::target_size(touch, 28.0);
    let input = form_field(&r.finder.edit)
        .key(FIND)
        .h(crate::ui::controls::target_size(touch, 34.0))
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
                    ch == '\t' || (!ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}'))
                })
                .collect();
            s.review.finder.edit.insert(&query);
            true
        })
        .on_input_key(|s: &mut State, event, tx| {
            if repeat_key(s, event, tx) {
                return true;
            }
            match event.key {
                Key::Enter => s.review.find_in_diff(event.mods.shift, tx),
                Key::Escape => s.review.close_find(tx, true),
                _ => return false,
            }
            true
        });
    let scope_button = (!focused).then(|| {
        let (current, other, short) = if r.finder.all_files {
            (files, "This file", if linked { "Linked" } else { "All" })
        } else {
            ("This file", files, "File")
        };
        let title = if touch && r.patch_width() < super::COMPACT_SUMMARY_WIDTH {
            short
        } else {
            current
        };
        let button = chrome_button("diff-find-scope", title, r.finder.all_files, |s, tx| {
            s.review.switch_search_scope(tx)
        })
        .label(format!("Search scope. {current}"))
        .help(format!("Switch search scope to {other}"))
        .checked(r.finder.all_files)
        .border(1.0, color(theme::BORDER))
        .press_on_return();
        if touch {
            button.h(button_height).min_w(44.0).px(6.0)
        } else {
            button.px(4.0)
        }
    });
    let status = label(&status)
        .key("diff-find-status")
        .role("status")
        .font(font(11.5, 500.0))
        .help(format!(
            "{status} · Return searches or visits the next match"
        ))
        .truncate();
    let close = chrome_button("diff-find-close", "×", false, |s, tx| {
        s.review.close_find(tx, true);
    })
    .label("Close patch search")
    .help("Close patch search")
    .shortcut_hint("Escape")
    .px(0.0)
    .size(button_height, button_height);
    let matches = row()
        .gap(if touch { 0.0 } else { 3.0 })
        .child(match_button(true, button_height))
        .child(match_button(false, button_height));
    // A fold and the pane rail can leave just 200 points for the whole search bar.
    // Keep the editor and all actions reachable without horizontal scrolling.
    let panel = if touch {
        rune::col()
            .child(row().w_full().items_center().child(input).child(close))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(4.0)
                    .children(scope_button)
                    .child(status.grow(1.0).min_w(0.0))
                    .child(matches),
            )
    } else {
        row()
            .items_center()
            .gap(3.0)
            .py(5.0)
            .child(input)
            .children(scope_button)
            .child(status.w(68.0))
            .child(matches)
            .child(close)
    };
    panel
        .w_full()
        .px(4.0)
        .fill(color(theme::CHROME))
        .on_key(|s: &mut State, event, tx| {
            if event.key == Key::Escape && event.mods == Default::default() {
                s.review.close_find(tx, true);
                true
            } else {
                false
            }
        })
}

pub(super) fn repeat_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.is_command('g') || event.mods.alt || s.review.finder.edit.text.trim().is_empty() {
        return false;
    }
    if tx.key_repeat() {
        tx.live_only();
        return true;
    }
    s.review.find_in_diff(event.mods.shift, tx);
    if !s.review.finder.open {
        let status = s.review.finder.status(&s.review);
        tx.announce(&status, rune::LiveRegion::Polite);
        if s.review.finder.matches.is_empty() {
            crate::command_ui::navigation::set_feedback(s, status, tx);
        }
    }
    true
}

fn match_button(previous: bool, size: f32) -> El {
    let (key, glyph, name, shortcut) = if previous {
        ("diff-find-previous", "↑", "Previous match", "Shift-Return")
    } else {
        ("diff-find-next", "↓", "Next match", "Return")
    };
    chrome_button(key, glyph, false, move |s, tx| {
        s.review.find_in_diff(previous, tx)
    })
    .size(size, size)
    .px(0.0)
    .label(name)
    .help(name)
    .shortcut_hint(shortcut)
    .preserve_focus_on_press(true)
    .press_on_return()
}

pub(crate) fn focus_find(s: &mut State, tx: &mut Tx) -> bool {
    if !s.review.open || !matches!(s.review.detail, Detail::Diff(_)) {
        return false;
    }
    let revealed = patch_toolbar::reveal_patch(s, tx);
    if !s.review.finder.open || revealed {
        s.review.open_find(tx, None);
    } else {
        tx.focus(FIND, false);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Line, Query, source_match_range};

    #[test]
    fn patch_find_keeps_unicode_case_matching_without_copying_ascii_misses() {
        let mut accented = Query::new("CAFÉ");
        assert!(!accented.matches("cafe"));
        assert!(accented.ascii.is_empty());
        assert!(accented.matches("served in the café"));
        assert!(Query::new("K").matches("K changes"));
        assert!(Query::new("patch").matches("PATCH 01"));
    }

    #[test]
    fn active_match_maps_lowercase_expansion_to_its_displayed_bytes() {
        let source = "let\tİzmir = café;";
        let line = Line::unchanged(4, 4, source);
        let range = source_match_range(source, "i\u{307}z").unwrap();
        assert_eq!(&source[range.clone()], "İz");
        assert_eq!(&line.text[line.display_range(range).unwrap()], "İz");
        assert_eq!(&source[source_match_range(source, "café").unwrap()], "café");
        assert_eq!(source_match_range("ΟΣ", "ος"), Some(0..4));
    }

    #[test]
    fn reused_search_buffer_preserves_case_folding_and_literal_whitespace() {
        for pattern in ["token_", "τελος", "İST", "résumé", "  a", "\t"] {
            let mut query = Query::new(pattern);
            for source in [
                "TOKEN_42",
                "ΤΕΛΟΣ",
                "İstanbul",
                "SYS Résumé",
                "   a",
                "\ta",
                "empty",
            ] {
                assert_eq!(
                    query.matches(source),
                    source.to_lowercase().contains(&pattern.to_lowercase()),
                    "{pattern:?} in {source:?}"
                );
            }
        }
    }
}
