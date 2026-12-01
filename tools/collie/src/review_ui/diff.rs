use super::{
    DIFF_ROWS, Detail, LINE_HEIGHT, ReviewState, Selection, chip, context_gaps, drafts, empty,
    local_comments, patch_stream,
    progress::{self, FileRows},
    report_scope::DisplayRow,
    sizing, subhead, thread_marks, vertical_rule,
};
use crate::{
    State, theme,
    ui::{color, divider, font, form_field, label},
};
use collie::review::ContextTake;
use collie::review_diff::{Diff, FileDiff, Kind, Line, SplitRow, Status, escaped_path};
use collie::worktree::DiffScope;
use rune::{
    El, GrowthSpec, Key, KeyEvent, PopupItem, PopupMenu, ScrollSpec, Span, TextEdit, Tx, col, el,
    row, text,
};
use std::{cell::RefCell, rc::Rc};

mod clipboard;
use clipboard::{FileAddress, LineAddress};
pub(super) use clipboard::{
    ask_highlight, can_copy_linked_changes, copy_for_agent, copy_highlight_context,
    copy_highlight_hunk, copy_highlight_report_link, copy_linked_changes, has_editor_line,
    highlight_report_href, line_context, open_highlight_editor, question_context,
};

pub(super) const FIND: &str = "diff-find-input";
pub(super) const SCROLL: &str = "diff-scroll";
pub(super) const METADATA: &str = "diff-metadata";
const FILE_ROWS: &str = "diff-file-rows";
pub(super) const FILE_SCROLL: &str = "diff-file-scroll";
pub(super) const REPORT_FILE_PICKER: &str = "report-patch-file-picker";
const LINE_NUMBER_WIDTH: f32 = 49.0;
const LINE_SIGN_WIDTH: f32 = 18.0;
const LINE_PADDING: f32 = 8.0;

pub(super) fn minimum_reading_width(split: bool) -> f32 {
    // A 13-point monospace glyph fits in an 8-point cell on our UI font stack.
    let code = 80.0 * 8.0;
    let gutter = LINE_SIGN_WIDTH + LINE_PADDING * 2.0;
    if split {
        (code + LINE_NUMBER_WIDTH + gutter) * 2.0 + 1.0
    } else {
        code + LINE_NUMBER_WIDTH * 2.0 + gutter
    }
}

pub(super) fn file_key(index: usize) -> String {
    format!("diff-file-{index}")
}

pub(super) struct Finder {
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
    pub(super) fn invalidate(&mut self) {
        self.applied.clear();
    }

    pub(super) fn active_in_file(&self) -> bool {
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
    pub(super) fn open_find(&mut self, tx: &mut Tx, return_focus: Option<&'static str>) {
        self.finder.open = true;
        self.finder.return_focus = return_focus;
        tx.focus(FIND, false);
    }

    pub(super) fn close_find(&mut self, tx: &mut Tx, restore_origin: bool) {
        self.finder.open = false;
        let origin = self.finder.return_focus.take();
        if let Some(trigger) = origin.filter(|_| restore_origin) {
            tx.focus_when_shown(trigger, tx.by_keys());
        } else {
            let fallback = if !self.has_continuous_files()
                && self.file().is_some_and(|file| file.lines.is_empty())
            {
                super::patch_toolbar::OPTIONS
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

    pub(super) fn find_in_diff(&mut self, previous: bool, tx: &mut Tx) {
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

fn search_panel(r: &ReviewState) -> El {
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

fn old_new(line: &Line, old: bool) -> Option<u32> {
    if old { line.old } else { line.new }
}

pub(super) fn line_height(review: &ReviewState) -> f32 {
    if review.compact_patch {
        21.0
    } else {
        LINE_HEIGHT
    }
}

fn line_number(number: Option<u32>, address: LineAddress, height: f32) -> El {
    let gutter = row().w(LINE_NUMBER_WIDTH).h(height - 4.0).radius(3.0);
    let Some(number) = number else {
        return gutter;
    };
    address.bind(
        number,
        gutter.hover(color(theme::SELECTED)).child(
            text(number.to_string())
                .font(crate::ui::mono())
                .color(color(theme::MUTED)),
        ),
    )
}

/// How a line's text meets the edge of its row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// Wrapping is on: long lines wrap.
    Wrap,
    /// Split layout: each side ends its long lines with "…".
    Clip,
    /// Stacked layout without wrapping: lines keep their whole width and the diff scrolls
    /// sideways to them.
    Scroll,
}

fn fit(r: &ReviewState) -> Fit {
    if r.display.wrap_lines {
        Fit::Wrap
    } else if r.split() {
        Fit::Clip
    } else {
        Fit::Scroll
    }
}

/// How wide the stacked rows are when the diff scrolls sideways: the file's longest line in
/// the monospace font, plus the gutters before it.
fn scroll_width(longest_chars: usize, cell: f32) -> f32 {
    const GUTTERS: f32 = 160.0;
    longest_chars as f32 * cell + GUTTERS
}

/// The diff's scroll area, scrolling both ways when `on` (`Fit::Scroll`). Its content then
/// takes its natural width, which wrapping and "…" need bounded, so only then.
fn scrolls_sideways(area: El, on: bool) -> El {
    if on { area.scroll_xy() } else { area }
}

fn line_content(
    line: &Line,
    ink: &str,
    fit: Fit,
    syntax: impl Iterator<Item = Span>,
    quote: Option<rune::TextHighlight>,
) -> El {
    let end = line.text.floor_char_boundary(8192);
    let content = if end < line.text.len() {
        format!("{}…", &line.text[..end])
    } else {
        line.text.clone()
    };
    let mut spans: Vec<_> = syntax.collect();
    let text = text(content)
        .font(crate::ui::mono())
        .color(color(ink))
        .grow(1.0)
        .min_w(0.0)
        .selectable(true);
    if let Some(change) = line.inline_change()
        && change.start < end
    {
        let tint = match line.kind {
            Kind::Added => theme::DIFF_ADDED_INLINE,
            _ => theme::DIFF_REMOVED_INLINE,
        };
        spans.push(Span::new(change.start, change.end.min(end)).bg(color(tint), 0.5));
    }
    let text = text.spans(spans).text_highlights(quote);
    match fit {
        Fit::Wrap => text.wrap(),
        Fit::Clip => text.truncate(),
        Fit::Scroll => text,
    }
}

pub(super) fn code_text_key(r: &ReviewState, file: usize, index: usize, old: bool) -> String {
    let side = if old { "old" } else { "new" };
    format!("diff-code/{}/{file}/{index}/{side}", r.patch_revision)
}

fn code_cell(
    line: &Line,
    fit: Fit,
    syntax: impl Iterator<Item = Span>,
    quote: Option<rune::TextHighlight>,
    key: String,
    gap: Option<(usize, usize)>,
) -> El {
    // Pan only the quoted split cell. Give it a code-sized child so Rune can
    // measure its scrollable extent without changing the surrounding row.
    let pan = fit == Fit::Clip && quote.is_some();
    let fit = if pan { Fit::Scroll } else { fit };
    let code = code_menu(
        line_content(line, theme::TEXT, fit, syntax, quote),
        key,
        gap,
    );
    if !pan {
        return code;
    }
    let end = line.text.floor_char_boundary(8192);
    let (width, height) = rune::text::measure(&line.text[..end], &[], crate::ui::mono(), None);
    col()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .scroll_x()
        .scroll_margin(8.0)
        .child(row().size(width + 16.0, height).child(code.w_full()))
}

fn code_menu(element: El, key: String, gap: Option<(usize, usize)>) -> El {
    element
        .key(&key)
        .on_secondary_press(move |s: &mut State, press, tx| {
            let selection = tx.text_selection().and_then(|selection| {
                Some((
                    drafts::code_selection(s, selection)?,
                    selection.text().to_owned(),
                ))
            });
            let (mut menu, anchor, copied) = if let Some((anchor, copied)) = selection {
                (
                    PopupMenu::new()
                        .item(PopupItem::new("comment-selection", "Comment on selection"))
                        .item(PopupItem::new("copy-selection", "Copy selection")),
                    Some(anchor),
                    copied,
                )
            } else {
                let Some(line) = drafts::code_at(s, &key).map(str::to_owned) else {
                    return;
                };
                (
                    PopupMenu::new().item(PopupItem::new("copy-line", "Copy line text")),
                    None,
                    line,
                )
            };
            if gap.is_some() {
                menu = menu.item(PopupItem::new(
                    "collapse-context",
                    "Collapse unchanged lines",
                ));
            }
            let revision = s.review.patch_revision;
            tx.popup_menu(menu, press, move |s: &mut State, item, tx| match item {
                Some("comment-selection") if s.review.patch_revision == revision => {
                    if let Some(anchor) = anchor {
                        drafts::open_excerpt(s, anchor, tx);
                    }
                }
                Some("copy-selection" | "copy-line") => tx.copy(copied),
                Some("collapse-context") if s.review.patch_revision == revision => {
                    if let Some((file, gap)) = gap {
                        context_gaps::collapse(s, file, gap, tx);
                    }
                }
                _ => (),
            });
        })
}

fn line_background(kind: Kind, highlight: bool) -> &'static str {
    match (kind, highlight) {
        (Kind::Hunk, false) => theme::CHROME,
        (Kind::Added, false) => theme::DIFF_ADDED,
        (Kind::Removed, false) => theme::DIFF_REMOVED,
        (Kind::Context | Kind::Note, false) => theme::FIELD,
        (Kind::Hunk | Kind::Context | Kind::Note, true) => theme::SELECTED,
        (Kind::Added, true) => theme::DIFF_ADDED_FOCUS,
        (Kind::Removed, true) => theme::DIFF_REMOVED_FOCUS,
    }
}

fn sign(kind: Kind) -> &'static str {
    match kind {
        Kind::Added => "+",
        Kind::Removed => "−",
        _ => "",
    }
}

fn split_cell(
    file: &FileDiff,
    index: Option<usize>,
    old: bool,
    address: FileAddress,
    r: &ReviewState,
    marks: [Option<El>; 3],
) -> El {
    let base = row()
        .grow(1.0)
        .w(0.0)
        .min_w(0.0)
        .min_h(line_height(r))
        .items_start()
        .py(if r.compact_patch { 1.0 } else { 2.0 })
        .px(LINE_PADDING);
    let Some(index) = index else {
        return base.fill(color(theme::PANEL));
    };
    let line = &file.lines[index];
    base.fill(color(line_background(
        line.kind,
        r.file == address.index() && r.highlight == Some(index),
    )))
    .child(line_number(
        old_new(line, old),
        address.line(index, old),
        line_height(r),
    ))
    .child(
        text(sign(line.kind))
            .font(crate::ui::mono())
            .color(color(theme::MUTED))
            .w(LINE_SIGN_WIDTH),
    )
    .child(code_cell(
        line,
        fit(r),
        r.syntax.spans((r.patch_revision, address.index()), index),
        r.code_quote.paint(address.index(), line, old, false),
        code_text_key(r, address.index(), index, old),
        None,
    ))
    .children(marks.into_iter().flatten())
}

struct Decorations {
    marks: Rc<super::anchor_marks::Marks>,
    drafts: drafts::Marks,
    threads: thread_marks::Marks,
    notes: local_comments::Marks,
}

impl Decorations {
    fn new(s: &State, file_index: usize, file: &FileDiff) -> Self {
        Self {
            marks: super::anchor_marks::for_file(s, file_index, file),
            drafts: drafts::marked_lines(s, file),
            threads: thread_marks::for_file(&s.review, file_index),
            notes: local_comments::marks(&s.review, file),
        }
    }
}

fn line_row(s: &State, file_index: usize, index: usize, decorations: &Decorations) -> El {
    let r = &s.review;
    let file = r.patch_file(file_index).expect("visible file has a diff");
    let address = FileAddress::for_file(r, file_index);
    let question = |line: usize| {
        decorations
            .marks
            .get(&line)
            .map(|mark| super::anchor_marks::badge(r, file_index, mark, line))
    };
    let draft = |line: usize, old: bool| {
        let number = old_new(&file.lines[line], old)?;
        let anchor = decorations.drafts.get(&(old, number))?.anchor.clone();
        let side = if old { "old" } else { "new" };
        let location = address.line(line, old);
        Some(
            chip(
                &format!("diff-draft-{side}/{number}"),
                "✎",
                false,
                move |s, tx| {
                    location.edit_saved_draft(s, tx, anchor.clone());
                },
            )
            .h(20.0)
            .px(5.0)
            .label(format!("Edit draft for {side} line {number}")),
        )
    };
    let draft_preview = |line: usize, old: bool| {
        let number = old_new(&file.lines[line], old)?;
        let draft = decorations.drafts.get(&(old, number))?;
        Some(drafts::inline(draft, old, number))
    };
    let thread = |line: usize, old: bool| {
        let number = old_new(&file.lines[line], old)?;
        if let Some(mark) = decorations.threads.get(&(old, number)) {
            Some(thread_marks::button(r, file_index, line, old, number, mark))
        } else {
            decorations
                .notes
                .get(&(old, number))
                .map(|&count| local_comments::marker(r, file_index, old, number, count))
        }
    };
    if r.split()
        && let SplitRow::Pair(old, new) = file.split[index]
    {
        let left = split_cell(
            file,
            old,
            true,
            address,
            r,
            [
                old.filter(|_| old != new).and_then(question),
                old.and_then(|i| draft(i, true)),
                old.and_then(|i| thread(i, true)),
            ],
        );
        let right = split_cell(
            file,
            new,
            false,
            address,
            r,
            [
                new.and_then(question),
                new.and_then(|i| draft(i, false)),
                new.and_then(|i| thread(i, false)),
            ],
        );
        let left_note = old.and_then(|i| draft_preview(i, true));
        let right_note = new.and_then(|i| draft_preview(i, false));
        let (left, right) = if left_note.is_some() || right_note.is_some() {
            let column = |code: El, note: Option<El>| {
                col()
                    .w(0.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .child(code.w_full().grow(0.0))
                    .children(note)
            };
            (column(left, left_note), column(right, right_note))
        } else {
            (left, right)
        };
        return row()
            .min_h(line_height(r))
            .w_full()
            .items_stretch()
            .child(left)
            .child(vertical_rule())
            .child(right);
    }
    let i = if r.split() {
        match file.split[index] {
            SplitRow::Full(i) => i,
            SplitRow::Pair(..) => unreachable!(),
        }
    } else {
        index
    };
    let line = &file.lines[i];
    let base = row()
        .w_full()
        .min_h(line_height(r))
        .items_start()
        .py(if r.compact_patch { 1.0 } else { 2.0 })
        .px(LINE_PADDING)
        .fill(color(line_background(
            line.kind,
            r.file == file_index && r.highlight == Some(i),
        )));
    if matches!(line.kind, Kind::Hunk | Kind::Note) {
        let base = if line.kind == Kind::Hunk {
            address.bind_hunk(i, base)
        } else {
            base
        };
        base.child(line_content(
            line,
            theme::LINK,
            fit(r),
            std::iter::empty(),
            None,
        ))
        .children(
            (line.kind == Kind::Hunk && address.has_hunk_draft(s, i)).then(|| {
                chip(
                    &format!("diff-draft-hunk/{i}"),
                    "✎",
                    false,
                    move |s, tx| {
                        address.ask_hunk(i, s, tx);
                    },
                )
                .h(20.0)
                .label("Edit question on this hunk")
            }),
        )
    } else {
        let code = base
            .child(line_number(line.old, address.line(i, true), line_height(r)))
            .child(line_number(
                line.new,
                address.line(i, false),
                line_height(r),
            ))
            .child(
                text(sign(line.kind))
                    .font(crate::ui::mono())
                    .color(color(theme::MUTED))
                    .w(LINE_SIGN_WIDTH),
            )
            .child(code_cell(
                line,
                fit(r),
                r.syntax.spans((r.patch_revision, file_index), i),
                r.code_quote
                    .paint(file_index, line, line.new.is_none(), true),
                code_text_key(r, file_index, i, line.new.is_none()),
                None,
            ))
            .children(question(i))
            .children(draft(i, true))
            .children(draft(i, false))
            .children(thread(i, true))
            .children(thread(i, false));
        let old_note = draft_preview(i, true);
        let new_note = draft_preview(i, false);
        if old_note.is_none() && new_note.is_none() {
            code
        } else {
            col()
                .w_full()
                .child(code)
                .children(old_note)
                .children(new_note)
        }
    }
}

pub(super) fn reveal_code_quote(
    r: &ReviewState,
    file: usize,
    row: &str,
    line: &Line,
    tx: &mut Tx,
) -> bool {
    if !r.code_quote.primary_in(file, line) {
        return false;
    }
    // Mount the virtual row before Rune looks for the mark inside its code cell.
    tx.scroll_into_view_in(SCROLL, row);
    tx.scroll_center_in_instant(SCROLL, drafts::SAVED_CODE_QUOTE);
    true
}

pub(super) fn diff_key(file: usize, index: usize) -> String {
    format!("review-line-{file}-{index}")
}

pub(super) fn patch_header_key(file: usize) -> String {
    format!("review-patch-file-{file}")
}

pub(super) fn context_line_key(file: usize, gap: usize, number: u32) -> String {
    format!("review-context-{file}-{gap}-{number}")
}

pub(super) fn gap_key(file: usize, index: usize) -> String {
    format!("review-gap/{file}/{index}")
}

fn expand_context(
    s: &mut State,
    tx: &mut Tx,
    file: usize,
    gap: usize,
    take: ContextTake,
    keyboard: bool,
) {
    context_gaps::request(s, file, gap, take, keyboard);
    if keyboard && s.review.gaps.loading(file, gap) {
        tx.focus_when_shown(SCROLL, true);
    }
}

fn gap_row(s: &State, file_index: usize, index: usize) -> El {
    let r = &s.review;
    let Some(file) = r.patch_file(file_index) else {
        return el();
    };
    let Some(&gap) = file.gaps.get(index) else {
        return el();
    };
    let rows = r.gaps.rows(file_index, index, gap);
    let loading = r.gaps.loading(file_index, index);
    let ready = !r.gaps.busy() && !r.pending && r.worker.is_some();
    let control = |suffix: &str, title: &str, help: &str, take| {
        chip(
            &format!("{}/{suffix}", gap_key(file_index, index)),
            title,
            false,
            move |s, tx| expand_context(s, tx, file_index, index, take, tx.by_keys()),
        )
        .press_on_return()
        .h(line_height(r) - 2.0)
        .label(help)
        .help(help)
        .disabled(!ready)
    };
    let title = if loading {
        "Loading context…".to_owned()
    } else {
        rows.hidden.map_or_else(
            || "Show remaining lines".to_owned(),
            |n| {
                if n == 1 {
                    "Show 1 unchanged line".to_owned()
                } else {
                    format!("Show {n} unchanged lines")
                }
            },
        )
    };
    let many = rows.hidden.is_none_or(|count| count > 20);
    row()
        .min_h(line_height(r))
        .w_full()
        .items_center()
        .flex_wrap()
        .px(LINE_PADDING)
        .gap(4.0)
        .fill(color(theme::CHROME))
        .children((many && gap.len.is_some()).then(|| {
            control(
                "up",
                "↑ 20",
                "Show 20 lines above the next hunk",
                ContextTake::Last,
            )
        }))
        .child(control("all", &title, &title, ContextTake::All))
        .children((many && gap.before > 0).then(|| {
            control(
                "down",
                "↓ 20",
                "Show 20 lines below the previous hunk",
                ContextTake::First,
            )
        }))
        .children((rows.front + rows.back > 0).then(|| {
            chip(
                &format!("{}/collapse", gap_key(file_index, index)),
                "Collapse",
                false,
                move |s, tx| {
                    context_gaps::collapse(s, file_index, index, tx);
                },
            )
            .press_on_return()
            .h(line_height(r) - 2.0)
            .label("Collapse unchanged lines")
            .help("Collapse the expanded lines in this gap")
        }))
}

fn focus_context_gap(s: &State, tx: &mut Tx) -> bool {
    let r = &s.review;
    let Some(file) = r
        .file()
        .filter(|_| r.gaps.enabled() && !r.gaps.busy() && !r.pending)
    else {
        return false;
    };
    if !r.shows_patch_context(r.file) {
        return false;
    }
    let prefix = format!("review-gap/{}/", r.file);
    let focused = tx.focused().and_then(|key| {
        key.strip_prefix(&prefix)?
            .split_once('/')?
            .0
            .parse::<usize>()
            .ok()
    });
    let cursor = r.context_cursor();
    let gaps = || {
        file.gaps
            .iter()
            .enumerate()
            .filter(|(index, gap)| r.gaps.rows(r.file, *index, **gap).hidden != Some(0))
    };
    let next = gaps()
        .find(|(index, gap)| {
            if let Some(focused) = focused {
                *index > focused
            } else if let Some(cursor) = cursor {
                *index >= cursor.gap
            } else {
                r.highlight.is_none_or(|line| gap.before > line)
            }
        })
        .or_else(|| gaps().next());
    let Some((index, _)) = next else {
        return false;
    };
    let key = gap_key(r.file, index);
    tx.scroll_into_view_in(SCROLL, &key);
    tx.focus_when_shown(format!("{key}/all"), true);
    true
}

fn focused_context_key(r: &ReviewState) -> Option<String> {
    let cursor = r.context_cursor()?;
    Some(context_code_key(
        r,
        cursor.file,
        cursor.gap,
        cursor.number,
        false,
    ))
}

pub(super) fn context_code_key(
    r: &ReviewState,
    file: usize,
    gap: usize,
    number: u32,
    old: bool,
) -> String {
    let side = if old { "old" } else { "new" };
    format!(
        "diff-context-code/{}/{file}/{gap}/{number}/{side}",
        r.patch_revision
    )
}

fn context_row(s: &State, file: usize, gap: usize, line: &Line, decorations: &Decorations) -> El {
    let r = &s.review;
    let new_number = line.new.expect("unchanged code has a new line number");
    let highlighted = r.context_cursor()
        == Some(context_gaps::Cursor {
            file,
            gap,
            number: new_number,
        });
    let gutter = |number: Option<u32>| {
        text(number.map_or_else(String::new, |line| line.to_string()))
            .font(crate::ui::mono())
            .color(color(theme::MUTED))
            .w(LINE_NUMBER_WIDTH)
    };
    let cell = |split: bool| {
        let cell = row()
            .min_h(line_height(r))
            .items_start()
            .py(if r.compact_patch { 1.0 } else { 2.0 })
            .px(LINE_PADDING)
            .fill(color(if highlighted {
                theme::SELECTED
            } else {
                theme::FIELD
            }));
        if split {
            cell.w(0.0).min_w(0.0).grow(1.0)
        } else {
            cell.w_full()
        }
    };
    let code = |old| {
        code_cell(
            line,
            fit(r),
            std::iter::empty(),
            r.code_quote.paint(file, line, old, !r.split()),
            context_code_key(r, file, gap, new_number, old),
            Some((file, gap)),
        )
    };
    let draft = |old: bool| {
        let number = old_new(line, old)?;
        let preview = decorations.drafts.get(&(old, number))?;
        let anchor = preview.anchor.clone();
        let key = context_code_key(r, file, gap, new_number, old);
        let side = if old { "old" } else { "new" };
        Some(
            chip(
                &format!("diff-draft-context/{file}/{side}/{number}"),
                "✎",
                false,
                move |s, tx| {
                    if drafts::code_at(s, &key).is_some() {
                        drafts::edit(s, anchor.clone(), false, tx);
                    }
                },
            )
            .h(20.0)
            .px(5.0)
            .label(format!("Edit draft for unchanged {side} line {number}")),
        )
    };
    let sign = || el().w(LINE_SIGN_WIDTH);
    if r.split() {
        row()
            .w_full()
            .items_stretch()
            .child(
                cell(true)
                    .child(gutter(line.old))
                    .child(sign())
                    .child(code(true))
                    .children(draft(true)),
            )
            .child(vertical_rule())
            .child(
                cell(true)
                    .child(gutter(line.new))
                    .child(sign())
                    .child(code(false))
                    .children(draft(false)),
            )
    } else {
        cell(false)
            .child(gutter(line.old))
            .child(gutter(line.new))
            .child(sign())
            .child(code(false))
            .children(draft(true))
            .children(draft(false))
    }
}

fn focus_file_row(index: usize, tx: &mut Tx) {
    let key = file_key(index);
    tx.scroll_into_view_in(FILE_SCROLL, &key);
    tx.focus_when_shown(key, true);
}

fn parent_path_span(path: &str, offset: usize) -> Option<Span> {
    let end = path.rfind('/')? + 1;
    Some(Span::new(offset, offset + end).color(color(theme::MUTED)))
}

fn file_row(s: &State, index: usize, position: usize, threads: usize, show_counts: bool) -> El {
    let Detail::Diff(diff) = &s.review.detail else {
        return el();
    };
    let file = &diff.files[index];
    let viewed = progress::current(s).is_some_and(|files| files.contains(&file.signature));
    let drafts = super::drafts::count_on_file(s, file);
    let path = escaped_path(&file.path);
    let (status, tone) = match file.status {
        Status::Added => ("added", theme::DONE),
        Status::Deleted => ("deleted", theme::BLOCKED),
        Status::Renamed => ("renamed", theme::LINK),
        Status::Copied => ("copied", theme::LINK),
        Status::Modified => ("modified", theme::MUTED),
    };
    let mut description = format!("{path}, {status}");
    if viewed {
        description.push_str(", viewed");
    }
    if drafts > 0 {
        description.push_str(&format!(", {drafts} review drafts"));
    }
    let stats = format!("{} added, {} removed", file.added, file.removed);
    let show_counts = show_counts && (file.added > 0 || file.removed > 0);
    if show_counts {
        description.push_str(&format!(", {stats}"));
    }
    let mut help = format!("{path} · {stats}");
    if threads > 0 {
        let noun = if threads == 1 { "thread" } else { "threads" };
        description.push_str(&format!(", {threads} open review {noun}"));
        help.push_str(&format!(" · {threads} open review {noun} on this patch"));
    }
    row()
        .role("button")
        .focusable(true)
        .focus_selected(index == s.review.file)
        .label(description)
        .help(help)
        .on_press_tx(move |s: &mut State, tx| s.review.set_file(index, tx))
        .on_key(move |s: &mut State, event, tx| {
            if event.mods != Default::default() {
                return false;
            }
            match &event.key {
                Key::Enter => {
                    if !tx.key_repeat() {
                        s.review.set_file(index, tx);
                    }
                    true
                }
                Key::Up | Key::Down | Key::Home | Key::End => {
                    let Detail::Diff(diff) = &s.review.detail else {
                        return false;
                    };
                    let rows = FileRows::new(s, diff);
                    let last = rows.len() - 1;
                    let destination = match event.key {
                        Key::Up => position.saturating_sub(1),
                        Key::Down => (position + 1).min(last),
                        Key::Home => 0,
                        _ => last,
                    };
                    focus_file_row(rows.index(destination), tx);
                    tx.live_only();
                    true
                }
                Key::Text(key) if key == "v" => {
                    if tx.key_repeat() {
                        return true;
                    }
                    if !progress::toggle(s, index) {
                        return false;
                    }
                    if s.review.unviewed_only
                        && let Detail::Diff(diff) = &s.review.detail
                    {
                        let rows = FileRows::new(s, diff);
                        focus_file_row(rows.index(position.min(rows.len() - 1)), tx);
                    }
                    true
                }
                Key::Text(key) if key == "u" => {
                    tx.key_repeat() || super::progress::next_unviewed(s, tx)
                }
                _ => false,
            }
        })
        .min_w(0.0)
        .w_full()
        .items_center()
        .px(6.0)
        .gap(6.0)
        .h(32.0)
        .radius(4.0)
        .fill(color(if index == s.review.file {
            theme::SELECTED
        } else {
            theme::PANEL
        }))
        .child(
            text(file.status.letter())
                .font(font(11.0, 600.0).mono())
                .color(color(tone)),
        )
        .child(
            text(path.as_ref())
                .font(font(12.0, 500.0))
                .color(color(theme::TEXT))
                .spans(parent_path_span(&path, 0).into_iter().collect::<Vec<_>>())
                .grow(1.0)
                .min_w(0.0)
                .truncate_head(),
        )
        .children(viewed.then(|| text("✓").color(color(theme::DONE)).font(font(12.0, 600.0))))
        .children((threads > 0).then(|| {
            let noun = if threads == 1 { "thread" } else { "threads" };
            text(format!("{threads} {noun}"))
                .key(format!("diff-file-threads/{index}"))
                .font(font(10.0, 550.0))
                .color(color(theme::WORKING))
        }))
        .children((drafts > 0).then(|| {
            text(format!("✎{drafts}"))
                .key(format!("diff-file-drafts/{index}"))
                .font(font(10.0, 550.0))
                .color(color(theme::LINK))
                .help(format!("{drafts} review drafts in this file"))
        }))
        .children(show_counts.then(|| {
            row().gap(4.0).items_center().children(
                [
                    ("added", "+", file.added, theme::DONE),
                    ("removed", "−", file.removed, theme::BLOCKED),
                ]
                .into_iter()
                .filter(|(_, _, count, _)| *count > 0)
                .map(|(kind, sign, count, tone)| {
                    text(format!("{sign}{count}"))
                        .key(format!("diff-file-{kind}/{index}"))
                        .font(font(10.0, 500.0).mono())
                        .color(color(tone))
                }),
            )
        }))
}

pub(super) fn copy_path_action(r: &ReviewState) -> Option<El> {
    r.file()?;
    let address = FileAddress::current(r);
    Some(
        crate::ui::menu_control("diff-copy-path", "Copy path", false, move |s, tx| {
            if address.copy_path(s, tx) {
                s.review.patch_options_open = false;
                tx.focus_when_shown(super::patch_toolbar::OPTIONS, tx.by_keys());
            }
        })
        .disabled(r.pending),
    )
}

fn file_progress(s: &State, diff: &Diff) -> Option<El> {
    s.review.selection_key()?;
    let count = progress::file_count(s, diff);
    if count == 1 && s.review.patch_file_scope().is_some() {
        return None;
    }
    let viewed = progress::viewed_count(s, diff);
    Some(
        row()
            .items_center()
            .gap(6.0)
            .child(
                label(format!("{viewed}/{count} viewed"))
                    .key("diff-viewed-count")
                    .truncate(),
            )
            .children((count > 1).then(|| {
                chip("diff-next-unviewed", "›", false, |s, tx| {
                    super::progress::next_unviewed(s, tx);
                })
                .h(23.0)
                .px(6.0)
                .label("Next unviewed file")
                .help("Next unviewed file (U)")
                .disabled(viewed == count || s.review.pending)
            })),
    )
}

fn linked_file_picker(r: &ReviewState) -> Option<El> {
    if r.hunk_focus.is_some() {
        return None;
    }
    let group = r.scoped_report_files()?;
    let count = group.indices.len();
    if count == 1 && group.missing.is_empty() {
        return None;
    }
    Some(
        chip(
            "diff-report-files",
            &format!("Linked files · {count}"),
            false,
            |s, tx| {
                super::files::toggle(s, tx);
            },
        )
        .px(7.0)
        .h(if r.compact_patch { 23.0 } else { 25.0 }),
    )
}

fn diff_files(s: &State, diff: &Diff) -> El {
    let count = progress::file_count(s, diff);
    let width = sizing::file_rail_width(&s.review);
    let show_counts = width >= 210.0;
    let rows = Rc::new(FileRows::new(s, diff));
    let row_keys = Rc::clone(&rows);
    let threads = thread_marks::file_counts(&s.review);
    let version = (
        s.review.patch_revision,
        s.review.unviewed_only.then_some(s.review.viewed_revision),
        rows.filter_key(),
        s.review.scoped_file_rail().map(Rc::clone),
        show_counts,
    );
    let title = if s.review.unviewed_only {
        "Unviewed".to_owned()
    } else if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    };
    let linked_picker = (!s.review.unviewed_only && s.review.scoped_file_rail().is_some())
        .then(|| linked_file_picker(&s.review))
        .flatten();
    let heading = linked_picker.map_or_else(
        || subhead(&title).grow(1.0).min_w(0.0).truncate(),
        |picker| row().grow(1.0).min_w(0.0).child(picker),
    );
    let files = col()
        .key(FILE_ROWS)
        .role("list")
        .label("Changed files")
        .focus_group()
        .reveal_selected(true)
        .virtual_selected_row(Some(&file_key(s.review.file)))
        .w_full()
        .gap(3.0)
        .padding(8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            32.0,
            move |_: &State, i| file_key(row_keys.index(i)).into(),
            move |s, position| {
                let index = rows.index(position);
                file_row(
                    s,
                    index,
                    position,
                    threads.get(&index).copied().unwrap_or_default(),
                    show_counts,
                )
            },
        )
        .virtual_rows_version(version);
    col()
        .key("diff-files")
        .w(width)
        .h_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .child(
            row()
                .h(if s.review.compact_patch { 28.0 } else { 34.0 })
                .px(12.0)
                .gap(6.0)
                .items_center()
                .child(heading)
                .children(file_progress(s, diff)),
        )
        .child(
            col()
                .key(FILE_SCROLL)
                .grow(1.0)
                .min_h(0.0)
                .on_mount(|s: &mut State, tx| {
                    s.review.reveal_file(tx);
                    tx.live_only();
                })
                .on_layout_tx(|s: &mut State, [_, _, _, height], tx| {
                    let height = height.round() as u16;
                    if height > 0 && height != s.review.file_rail_height {
                        // The agent pane can appear after the patch has already been laid out.
                        s.review.file_rail_height = height;
                        s.review.reveal_file(tx);
                    }
                    tx.live_only();
                })
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(files),
        )
}

fn path_caption(file: &FileDiff) -> El {
    let current_name = escaped_path(&file.path);
    let (name, offset) = if let Some(old) = &file.old_path {
        let prefix = format!("{} → ", escaped_path(old));
        let offset = prefix.len();
        (format!("{prefix}{current_name}").into(), offset)
    } else {
        (current_name.clone(), 0)
    };
    text(name.as_ref())
        .color(color(theme::TEXT))
        .font(crate::ui::mono())
        .spans(
            (offset > 0)
                .then(|| Span::new(0, offset).color(color(theme::MUTED)))
                .into_iter()
                .chain(parent_path_span(&current_name, offset))
                .collect::<Vec<_>>(),
        )
        .grow(1.0)
        .min_w(0.0)
        .help_when_truncated(name.as_ref())
        .truncate_head()
}

fn viewed_button(s: &State, key: &str, index: usize, file: &FileDiff) -> El {
    let viewed = progress::current(s).is_some_and(|files| files.contains(&file.signature));
    chip(
        key,
        if viewed { "Viewed ✓" } else { "Mark viewed" },
        viewed,
        move |s, _| {
            progress::toggle(s, index);
        },
    )
    .h(if s.review.compact_patch { 21.0 } else { 23.0 })
    .disabled(s.review.pending)
    .help(if viewed {
        "Mark this file unviewed (V)"
    } else {
        "Mark this file viewed (V)"
    })
}

fn file_header(s: &State, index: usize) -> El {
    let r = &s.review;
    let file = r.patch_file(index).expect("stream header has a diff");
    if !r.has_continuous_files() {
        return el().h(0.0);
    }
    let stats = (file.added > 0 || file.removed > 0)
        .then(|| label(format!("+{} −{}", file.added, file.removed)));
    let metadata = file.mode_change().or_else(|| {
        file.lines.is_empty().then(|| {
            if file.binary {
                "Binary file".into()
            } else {
                "Metadata change".into()
            }
        })
    });
    row()
        .role("heading")
        .label(escaped_path(&file.path).as_ref())
        .min_h(line_height(r) + 7.0)
        .w_full()
        .px(10.0)
        .gap(8.0)
        .items_center()
        .fill(color(theme::PANEL))
        .child(path_caption(file))
        .children(metadata.map(label))
        .children(stats)
        .children(
            r.selection_key()
                .map(|_| viewed_button(s, &format!("diff-file-viewed/{index}"), index, file)),
        )
}

fn patch_stream_view(s: &State, stream: Rc<patch_stream::Stream>) -> El {
    let r = &s.review;
    let revision = r.patch_revision;
    let split = r.split();
    let sideways = fit(r) == Fit::Scroll;
    let cell = if sideways {
        rune::text::measure("M", &[], crate::ui::mono(), None).0
    } else {
        0.0
    };
    let viewport_width = sizing::code_column_width(r, r.patch_width(), r.show_file_rail());
    let width = if sideways {
        scroll_width(stream.longest, cell).max(viewport_width)
    } else {
        0.0
    };
    let tail = if stream.file_count() > 1 {
        // A short last file can still put its own heading at the top.
        (r.patch_scroll_height - stream.last_section_len() as f32 * line_height(r)).max(0.0)
    } else {
        0.0
    };
    let decorations = RefCell::new(None);
    let row_keys = Rc::clone(&stream);
    let visibility = Rc::clone(&stream);
    let count = stream.len();
    let version = Rc::as_ptr(&stream);
    scrolls_sideways(
        col()
            .key(SCROLL)
            .focusable(true)
            .label("Diff text")
            .scroll_margin(8.0)
            .selection_group(true)
            .on_selection_change(|s: &mut State, change, tx| {
                if !change.started() || !s.review.code_quote.reset() {
                    tx.live_only();
                }
            })
            .on_key(patch_key)
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .on_layout_tx(|s: &mut State, [_, _, _, height], tx| {
                let previous = s.review.patch_scroll_height;
                if height <= 0.0 || (previous - height).abs() < 1.0 {
                    tx.live_only();
                } else {
                    s.review.patch_scroll_height = height;
                    if !s.review.has_continuous_files() {
                        tx.live_only();
                    } else if previous == 0.0 {
                        // A jump near the end may have been clamped before the tail was sized.
                        let top = s.review.top_patch_line();
                        s.review.keep_patch_position(top, tx);
                    }
                }
            })
            .scroll(ScrollSpec {
                stick_bottom: false,
            }),
        sideways,
    )
    .child(
        col().min_w(width).w_full().child(
            col()
                .key(DIFF_ROWS)
                .w_full()
                .pb(tail)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    line_height(r),
                    move |s: &State, i| {
                        let (file, row) = row_keys.row(i).expect("virtual patch row is in bounds");
                        match row {
                            None => patch_header_key(file),
                            Some(DisplayRow::Patch(index)) => diff_key(file, index),
                            Some(DisplayRow::Gap(gap)) => gap_key(file, gap),
                            Some(DisplayRow::Context { gap, tail, offset }) => {
                                let line = s
                                    .review
                                    .gaps
                                    .line(file, gap, tail, offset)
                                    .expect("expanded context is in bounds");
                                context_line_key(file, gap, line.new.expect("context line number"))
                            }
                        }
                        .into()
                    },
                    move |s: &State, i| {
                        let (file, row) = stream.row(i).expect("virtual patch row is in bounds");
                        let section = s.review.patch_file(file).expect("mounted file has a patch");
                        let mut stored = decorations.borrow_mut();
                        if matches!(row, Some(DisplayRow::Patch(_) | DisplayRow::Context { .. }))
                            && stored.as_ref().is_none_or(|(current, _)| *current != file)
                        {
                            *stored = Some((file, Decorations::new(s, file, section)));
                        }
                        let marks = || &stored.as_ref().expect("row decorations").1;
                        let mut line_chars = 0;
                        let element = match row {
                            None => file_header(s, file),
                            Some(DisplayRow::Patch(index)) => {
                                if sideways {
                                    line_chars =
                                        section.lines[index].text.chars().take(8192).count();
                                }
                                line_row(s, file, index, marks())
                            }
                            Some(DisplayRow::Gap(gap)) => gap_row(s, file, gap),
                            Some(DisplayRow::Context { gap, tail, offset }) => {
                                let line = s
                                    .review
                                    .gaps
                                    .line(file, gap, tail, offset)
                                    .expect("expanded context is in bounds");
                                if sideways {
                                    line_chars = line.text.chars().take(8192).count();
                                }
                                context_row(s, file, gap, line, marks())
                            }
                        };
                        if sideways {
                            element.w(scroll_width(line_chars, cell).max(viewport_width))
                        } else {
                            element
                        }
                    },
                )
                .virtual_rows_version(version)
                .on_visible_rows(move |s: &mut State, rows| {
                    let r = &mut s.review;
                    if r.patch_revision != revision
                        || r.patch_scroll_height == 0.0
                        || r.split() != split
                    {
                        return false;
                    }
                    // A resize can put the preceding file just above the highlighted line.
                    if let Some((file, line)) = r.file().zip(r.highlight)
                        && let Some(visible) = visibility.visible_file(r.file, rows.clone())
                        && visible.contains(&file.row(line, split))
                    {
                        return r.update_viewport_file(r.file, visible);
                    }
                    if let Some(file) = r.file()
                        && let Some(row) = r.context_position(&r.patch_rows(file))
                        && visibility.contains_row(r.file, row, &rows)
                        && let Some(visible) = visibility.visible_file(r.file, rows.clone())
                    {
                        return r.update_viewport_file(r.file, visible);
                    }
                    let Some((file, visible)) = visibility.visible(rows) else {
                        return false;
                    };
                    r.update_viewport_file(file, visible)
                }),
        ),
    )
}

fn patch_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default()
        && matches!(&event.key, Key::Text(key) if key == "c" || key == "a")
        && let Some(selection) = tx.text_selection()
        && let Some(anchor) = drafts::code_selection(s, selection)
    {
        if !tx.key_repeat() {
            drafts::open_excerpt(s, anchor, tx);
        }
        return true;
    }
    if event.mods.shift
        && !event.mods.cmd
        && !event.mods.ctrl
        && !event.mods.alt
        && !event.mods.logo
        && matches!(&event.key, Key::Text(key) if key.eq_ignore_ascii_case("c"))
        && can_copy_linked_changes(&s.review)
    {
        return tx.key_repeat() || copy_linked_changes(s, tx);
    }

    if matches!(&event.key, Key::Text(key) if key == "!" || key == "?")
        && !event.mods.cmd
        && !event.mods.ctrl
        && !event.mods.alt
        && !event.mods.logo
    {
        let hunk = matches!(&event.key, Key::Text(key) if key == "!");
        if hunk || s.review.can_copy_line_context() {
            if !tx.key_repeat() {
                if hunk {
                    copy_highlight_hunk(s, tx);
                } else if let Some(anchor) =
                    focused_context_key(&s.review).and_then(|key| drafts::context_line(s, &key))
                {
                    let quote = anchor
                        .excerpt
                        .as_ref()
                        .map(|excerpt| excerpt.context(&anchor));
                    if let Some(quote) = quote {
                        clipboard::copy_for_agent(s, tx, quote, "line context");
                    }
                } else {
                    copy_highlight_context(s, tx);
                }
            }
            return true;
        }
    }
    if event.mods != Default::default() {
        return false;
    }
    match &event.key {
        Key::Escape if s.review.thread_preview.is_some() => thread_marks::close(s, tx),
        Key::Escape if s.review.local_comments.open => local_comments::close(s, tx),
        Key::Escape if s.review.hunk_focus.is_some() => {
            if tx.key_repeat() {
                tx.live_only();
            } else {
                s.review.toggle_hunk_focus(tx);
            }
        }
        Key::Enter if !tx.key_repeat() => {
            return thread_marks::open_highlight(s, tx) || local_comments::open_highlight(s, tx);
        }
        Key::Down | Key::Up => {
            if !s.review.step_line(event.key == Key::Down, tx) {
                tx.live_only();
            }
        }
        Key::Text(key) => match key.as_str() {
            "n" | "p" => {
                if !s.review.step_file(key == "n", tx) {
                    tx.live_only();
                }
            }
            "j" | "k" => {
                if !s.review.step_hunk(key == "j", tx) {
                    tx.live_only();
                }
            }
            "l" if s.review.linked_patch_expanded().is_some() => {
                if !tx.key_repeat() {
                    s.review.toggle_report_scope(tx);
                }
            }
            "h" if s.review.can_toggle_hunk_focus() => {
                if tx.key_repeat() {
                    tx.live_only();
                } else {
                    s.review.toggle_hunk_focus(tx);
                }
            }
            "z" => {
                let Some(cursor) = s.review.context_cursor() else {
                    return false;
                };
                if tx.key_repeat() || !context_gaps::collapse(s, cursor.file, cursor.gap, tx) {
                    tx.live_only();
                }
            }
            "q" => return s.toggle_review_questions(tx),
            "s" if !tx.key_repeat() => super::patch_toolbar::cycle_layout(s, tx),
            "w" if !tx.key_repeat() => super::patch_toolbar::toggle_wrap(s, tx),
            "s" | "w" => (),
            "o" => {
                if tx.key_repeat() {
                    tx.live_only();
                } else {
                    super::patch_toolbar::toggle_options(s, tx, true);
                }
            }
            "x" if !tx.key_repeat() && focus_context_gap(s, tx) => {}
            "y" => {
                if let Some(cursor) = s.review.context_cursor()
                    && let Some(file) = s.review.file()
                {
                    tx.copy(format!("{}:{}", file.path, cursor.number));
                    tx.announce("Copied line location", rune::LiveRegion::Polite);
                } else {
                    clipboard::copy_highlight(s, tx);
                }
            }
            "g" => return tx.key_repeat() || s.refresh_patch(),
            "u" => return tx.key_repeat() || super::progress::next_unviewed(s, tx),
            "v" => {
                return tx.key_repeat() || super::progress::toggle(s, s.review.file);
            }
            "e" if s.review.worktree_editor_target().is_some() => {
                if !tx.key_repeat()
                    && !s.review.pending
                    && !clipboard::open_highlight_editor(s)
                    && s.review.message.is_none()
                {
                    s.review.message = Some("Select a working-copy line with Up or Down.".into());
                }
                return true;
            }
            "a" | "c"
                if s.review.context_cursor().is_some() && s.review.draft_scope().is_some() =>
            {
                if !tx.key_repeat()
                    && let Some(anchor) =
                        focused_context_key(&s.review).and_then(|key| drafts::context_line(s, &key))
                {
                    drafts::open_excerpt(s, anchor, tx);
                }
            }
            "a" if s.review.draft_scope().is_some() => {
                if !tx.key_repeat() {
                    ask_highlight(s, tx);
                }
            }
            "d" if s.review.draft_scope().is_some() => {
                if !tx.key_repeat() {
                    drafts::list(s, tx);
                }
            }
            "c" => {
                if s.review.draft_scope().is_none() {
                    return false;
                }
                if !tx.key_repeat() {
                    let address = FileAddress::current(&s.review);
                    if !s.review.highlight.is_some_and(|line| {
                        address.line(line, false).edit_draft(s, tx)
                            || address.line(line, true).edit_draft(s, tx)
                    }) {
                        s.review.message =
                            Some("Select a code line with ↑ or ↓ to draft a note.".into());
                    }
                }
                return true;
            }
            _ => return false,
        },
        _ => return false,
    }
    true
}

pub(super) fn view(s: &State, diff: &Diff) -> El {
    let r = &s.review;
    let Some(file) = r.file() else {
        if r.pending {
            return empty("Refreshing patch…")
                .key("diff-refresh-status")
                .role("status");
        }
        if r.report_file_missing() {
            return col()
                .key("report-file-unavailable")
                .grow(1.0)
                .min_h(0.0)
                .min_w(0.0)
                .center()
                .child(
                    col()
                        .padding(16.0)
                        .gap(10.0)
                        .items_center()
                        .children(r.message.as_deref().map(|message| {
                            text(message)
                                .key("review-message")
                                .role("status")
                                .font(font(13.0, 500.0))
                                .color(color(theme::WORKING))
                                .wrap()
                        }))
                        .children(r.can_pick_report_file().then(|| {
                            let title = if r
                                .report_files
                                .as_ref()
                                .is_some_and(|group| r.is_local_diff() || group.paths.len() > 1)
                            {
                                "Linked files"
                            } else {
                                "Choose a file"
                            };
                            chip(REPORT_FILE_PICKER, title, false, |s, tx| {
                                super::files::toggle(s, tx);
                            })
                        })),
                );
        }
        if let Some(Selection::Local {
            scope:
                DiffScope::Conflict {
                    side,
                    missing_stages,
                    ..
                },
            ..
        }) = &r.selection
        {
            return empty(if missing_stages.contains(side) {
                "The working copy is also absent."
            } else {
                "The working copy matches this side."
            })
            .key("diff-empty-conflict");
        }
        return empty("No patch to display.");
    };
    let show_file_rail = r.show_file_rail();
    let picker_in_rail = show_file_rail && !r.unviewed_only && r.scoped_file_rail().is_some();
    let stream = patch_stream::current(r, diff);
    let continuous = stream.file_count() > 1;
    let selection = r.report_file(r.file);
    let refresh = r.pending.then(|| {
        label("Refreshing…")
            .key("diff-refresh-status")
            .role("status")
            .help("Refreshing the patch while showing the last loaded version")
    });
    let picker = (!picker_in_rail).then(|| linked_file_picker(r)).flatten();
    let hunks = selection
        .filter(|_| r.hunk_focus.is_none())
        .filter(|selection| !selection.hunks.is_empty() && selection.hunks.len() < file.hunks.len())
        .map(|selection| {
            let count = selection.hunks.len();
            label(if count == 1 {
                "Linked hunk".into()
            } else {
                format!("{count} linked hunks")
            })
            .key("diff-linked-hunk")
        });
    let missing = selection
        .filter(|_| r.hunk_focus.is_none())
        .filter(|selection| selection.missing_hunks > 0)
        .map(|selection| {
            label(format!("{} unavailable", selection.missing_hunks))
                .key("diff-unavailable-hunks")
                .help("A linked hunk could not be matched to this patch.")
                .color(color(theme::WORKING))
        });
    let progress = (!show_file_rail).then(|| file_progress(s, diff)).flatten();
    let linked = (continuous
        && r.scoped_report_files().is_some()
        && picker.is_none()
        && hunks.is_none()
        && missing.is_none())
    .then(|| label("Linked changes"));
    let focused = r.hunk_focus.is_some().then(|| label("Focused hunk"));
    let status = [refresh, picker, hunks, missing, linked, focused];
    let header =
        (!continuous || progress.is_some() || status.iter().any(Option::is_some)).then(|| {
            row()
                .key("diff-patch-summary")
                .h(if r.compact_patch { 26.0 } else { 34.0 })
                .px(12.0)
                .gap(8.0)
                .items_center()
                .children((!continuous).then(|| path_caption(file)))
                .children(status.into_iter().flatten())
                .children(
                    (!continuous && r.hunk_focus.is_none() && (file.added > 0 || file.removed > 0))
                        .then(|| label(format!("+{} −{}", file.added, file.removed))),
                )
                .children(
                    (!continuous && r.hunk_focus.is_none() && r.selection_key().is_some())
                        .then(|| viewed_button(s, "diff-mark-viewed", r.file, file)),
                )
                .children(progress)
        });
    let mut detail = col()
        .on_key(thread_marks::key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .fill(color(theme::FIELD))
        .children(header)
        .children(
            (!continuous)
                .then(|| file.mode_change())
                .flatten()
                .map(|change| {
                    row()
                        .h(25.0)
                        .px(12.0)
                        .items_center()
                        .child(label(change).key("diff-file-mode"))
                }),
        )
        .children(thread_marks::view(r))
        .children(local_comments::view(r));
    if file.lines.is_empty() && !continuous {
        let message = if file.binary {
            "Binary file. No text diff."
        } else if matches!(r.selection, Some(Selection::Local { ref scope, .. }) if scope.is_untracked())
        {
            "Empty file."
        } else {
            "Metadata change. No changed lines."
        };
        detail = detail.child(
            empty(message)
                .key(METADATA)
                .focusable(true)
                .label(message)
                .on_key(patch_key),
        );
    } else {
        detail = detail.child(divider()).child(patch_stream_view(s, stream));
    }
    let mut layout = row()
        .key("review-patch-layout")
        .min_h(0.0)
        .min_w(0.0)
        .grow(1.0)
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            let rail_before = s.review.show_file_rail();
            let split_before = s.review.split();
            let top = s.review.top_patch_line();
            let files_before = sizing::file_rail_width(&s.review);
            if !s.review.file_rail_size.layout(width) {
                tx.live_only();
                return;
            }
            let rail_after = s.review.show_file_rail();
            let split_changed = split_before != s.review.split();
            if rail_after && !rail_before {
                s.review.reveal_file(tx);
            }
            if rail_before != rail_after
                || split_changed
                || (rail_after && files_before != sizing::file_rail_width(&s.review))
            {
                if !rail_after
                    && tx.focused().is_some_and(|key| {
                        key == sizing::FILE_RAIL_DIVIDER
                            || key
                                .strip_prefix("diff-file-")
                                .is_some_and(|index| index.parse::<usize>().is_ok())
                    })
                {
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.focus_visible());
                }
                if split_changed {
                    s.review.keep_patch_position(top, tx);
                } else {
                    s.review.reveal(tx);
                }
            } else {
                tx.live_only();
            }
        });
    if show_file_rail {
        layout = layout
            .child(diff_files(s, diff))
            .child(sizing::file_rail_handle());
    }
    let mut surface = col().grow(1.0).min_h(0.0).w_full();
    if r.finder.open {
        surface = surface.child(search_panel(r)).child(divider());
    }
    surface
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
        .child(layout.child(detail))
}
