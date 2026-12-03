use std::fmt::Write as _;

use collie::review::pull_url;
use collie::review_diff::{FileDiff, Kind, Line, escaped_path};
use collie::worktree::{DiffScope, ReportPatch};
use rune::{El, PopupItem, PopupMenu, TextSelection, Tx};

use crate::{
    State,
    command_ui::navigation,
    review_ui::drafts::{self, Anchor},
};

use super::{Detail, ReviewState, Selection};

fn copied(s: &mut State, tx: &mut Tx, value: String, message: &'static str) {
    tx.copy(value);
    navigation::set_confirmation(s, message, message, tx);
}

pub(in crate::review_ui) fn line_context(
    source: &str,
    path: &str,
    number: u32,
    old: bool,
    text: &str,
) -> String {
    let side = if old { "old" } else { "new" };
    let end = text.floor_char_boundary(LINE_CONTEXT_BYTES);
    let suffix = if end < text.len() { "…" } else { "" };
    format!(
        "{source}\n{}:{number} ({side})\n\n    {}{suffix}",
        escaped_path(path),
        &text[..end]
    )
}

pub(in crate::review_ui) fn copy_for_agent(s: &mut State, tx: &mut Tx, value: String, about: &str) {
    tx.copy(value);
    let has_agent = !s.review_companions().is_empty();
    if has_agent {
        s.review.show_agent = true;
        s.sync_review_previews();
        s.focus_review_agent(tx);
    }
    let confirmation = format!("Copied {about}");
    let details = if has_agent {
        format!("{confirmation} for the agent")
    } else {
        confirmation.clone()
    };
    navigation::set_confirmation(s, &confirmation, &details, tx);
}

pub(super) fn copy_report_href(s: &mut State, tx: &mut Tx, (href, verified): (String, bool)) {
    let (caption, details) = if verified {
        (
            "Verified link copied",
            "Copied a report link with line verification",
        )
    } else {
        (
            "Line link copied",
            "Copied a line-number link for the report",
        )
    };
    tx.copy(href);
    navigation::set_confirmation(s, caption, details, tx);
}

pub(super) fn selection_report_href(
    s: &State,
    selection: &TextSelection,
) -> Option<(String, bool)> {
    let lines = drafts::selected_patch_hunks(s, selection)?;
    let review = &s.review;
    if let Some(pr) = review.selection_key() {
        return crate::reports::pull_lines_href(pr, &lines);
    }
    let Selection::Local { root, scope, .. } = review.selection.as_ref()? else {
        return None;
    };
    crate::reports::worktree_lines_href(root, scope, &lines)
}

fn patch_source(r: &ReviewState) -> Option<String> {
    match r.selection.as_ref()? {
        #[cfg(target_os = "macos")]
        Selection::Report(_) => None,
        Selection::Pull(key) | Selection::Saved { key, .. } => pull_url(key),
        Selection::Worktree(_) => {
            let worktree = r.worktree()?;
            let range = worktree.pinned_range.as_ref()?;
            Some(format!(
                "Worktree {}\n{}..{}",
                escaped_path(&worktree.worktree),
                range.base,
                range.head,
            ))
        }
        Selection::Local { root, scope, .. } => {
            let mut source = format!("{} in {}", scope.label(), escaped_path(root));
            match scope {
                DiffScope::Branch(base) => {
                    let _ = write!(source, "\nBase {}", escaped_path(base));
                }
                DiffScope::BranchPair { base, topic } => {
                    let _ = write!(
                        source,
                        "\nTopic {}\nBase {}",
                        escaped_path(topic),
                        escaped_path(base)
                    );
                }
                DiffScope::CommittedFile { base, head, .. }
                | DiffScope::ReportFiles {
                    patch: ReportPatch::Committed { base, head },
                    ..
                } => {
                    let _ = write!(source, "\n{base}..{head}");
                }
                DiffScope::Conflict { side, .. } => {
                    let _ = write!(source, "\nConflict side {}", side.label());
                }
                _ => {}
            }
            if let Some(range) = &r.local_range {
                let _ = write!(source, "\n{}..{}", range.base, range.head);
            }
            Some(source)
        }
    }
}

const HUNK_CONTEXT_BYTES: usize = 8 * 1024;
const HUNK_CONTEXT_ROWS: usize = 80;
const LINE_CONTEXT_BYTES: usize = 1200;
const LINKED_CONTEXT_BYTES: usize = 32 * 1024;
const LINKED_CONTEXT_HUNKS: usize = 16;

fn hunk_row_bytes(line: &Line) -> usize {
    line.source_text().len().min(LINE_CONTEXT_BYTES) + 8
}

fn append_hunk_row(output: &mut String, line: &Line) {
    let sign = match line.kind {
        Kind::Context => " ",
        Kind::Added => "+",
        Kind::Removed => "-",
        Kind::Hunk => "",
        Kind::Note => "\\ ",
    };
    let raw = line.source_text();
    let end = raw.floor_char_boundary(LINE_CONTEXT_BYTES);
    let _ = writeln!(
        output,
        "{sign}{}{}",
        &raw[..end],
        if end < raw.len() { "…" } else { "" }
    );
}

fn hunk_context(r: &ReviewState, file: &FileDiff, index: usize) -> Option<String> {
    let mut output = patch_source(r)?;
    append_hunk_context(&mut output, file, index, HUNK_CONTEXT_BYTES)?;
    Some(output)
}

pub(in crate::review_ui) fn question_context(
    r: &ReviewState,
    file: usize,
    line: usize,
    old: bool,
    hunk: bool,
) -> Option<String> {
    if hunk {
        hunk_context(r, r.patch_file(file)?, line)
    } else {
        FileAddress::for_file(r, file).line(line, old).context(r)
    }
}

fn append_hunk_context(
    output: &mut String,
    file: &FileDiff,
    index: usize,
    budget: usize,
) -> Option<()> {
    let hunk = file.hunk_at(index)?;
    if let Some(old) = &file.old_path {
        let _ = write!(
            output,
            "\n{} → {}",
            escaped_path(old),
            escaped_path(&file.path)
        );
    } else {
        let _ = write!(output, "\n{}", escaped_path(&file.path));
    }
    if let Some(mode) = file.mode_change() {
        let _ = write!(output, "\n{mode}");
    }
    output.push_str("\n\n");
    append_hunk_row(output, &file.lines[hunk.start]);

    let first = hunk.start + 1;
    if first == hunk.end {
        return Some(());
    }
    let mut start = index.max(first);
    let mut end = start + 1;
    let mut bytes = hunk_row_bytes(&file.lines[start]);
    while end - start < HUNK_CONTEXT_ROWS {
        let mut grew = false;
        // Grow out from the selected line so a long hunk always retains it.
        if start > first {
            let previous = hunk_row_bytes(&file.lines[start - 1]);
            if bytes + previous <= budget {
                start -= 1;
                bytes += previous;
                grew = true;
            }
        }
        if end < hunk.end && end - start < HUNK_CONTEXT_ROWS {
            let next = hunk_row_bytes(&file.lines[end]);
            if bytes + next <= budget {
                end += 1;
                bytes += next;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    if start > first {
        let _ = writeln!(output, "[… {} earlier hunk rows omitted]", start - first);
    }
    for line in &file.lines[start..end] {
        append_hunk_row(output, line);
    }
    if end < hunk.end {
        let _ = writeln!(output, "[… {} later hunk rows omitted]", hunk.end - end);
    }
    Some(())
}

fn linked_hunks(review: &ReviewState) -> Option<impl Iterator<Item = (&FileDiff, usize)>> {
    if review.pending {
        return None;
    }
    let Detail::Diff(diff) = &review.detail else {
        return None;
    };
    Some(review.scoped_report_files()?.linked_hunks(diff))
}

pub(in crate::review_ui) fn can_copy_linked_changes(review: &ReviewState) -> bool {
    linked_hunks(review).is_some_and(|mut hunks| hunks.nth(1).is_some())
}

fn linked_context(review: &ReviewState) -> Option<String> {
    let hunks: Vec<_> = linked_hunks(review)?
        .take(LINKED_CONTEXT_HUNKS + 1)
        .collect();
    let count = hunks.len().min(LINKED_CONTEXT_HUNKS);
    if count < 2 {
        return None;
    }
    let budget = HUNK_CONTEXT_BYTES.min(LINKED_CONTEXT_BYTES / count);
    let mut output = patch_source(review)?;
    output.push_str("\n\nLinked changes");
    for (file, row) in hunks.iter().take(count) {
        output.push('\n');
        append_hunk_context(&mut output, file, *row, budget)?;
    }
    if count < hunks.len() {
        output.push_str("\n[Additional linked hunks omitted]\n");
    }
    if review.scoped_report_files()?.has_missing_links() {
        output.push_str("\n[Some linked references are unavailable in the current patch]\n");
    }
    Some(output)
}

pub(in crate::review_ui) fn copy_linked_changes(s: &mut State, tx: &mut Tx) -> bool {
    let Some(value) = linked_context(&s.review) else {
        return false;
    };
    copied(s, tx, value, "Copied linked changes");
    true
}

#[derive(Clone, Copy)]
pub(super) struct FileAddress {
    patch_revision: u64,
    file_epoch: u64,
    index: usize,
}

impl FileAddress {
    pub(super) fn current(r: &ReviewState) -> Self {
        Self::for_file(r, r.file)
    }

    pub(super) fn for_file(r: &ReviewState, index: usize) -> Self {
        Self {
            patch_revision: r.patch_revision,
            file_epoch: r.file_epoch,
            index,
        }
    }

    pub(super) fn index(self) -> usize {
        self.index
    }

    fn file(self, r: &ReviewState) -> Option<&FileDiff> {
        if r.pending {
            return None;
        }
        self.displayed_file(r)
    }

    fn displayed_file(self, r: &ReviewState) -> Option<&FileDiff> {
        if self.patch_revision != r.patch_revision
            || self.file_epoch != r.file_epoch
            || !r.includes_report_file(self.index)
        {
            return None;
        }
        r.patch_file(self.index)
    }

    pub(super) fn copy_path(self, s: &mut State, tx: &mut Tx) -> bool {
        let Some(file) = self.file(&s.review) else {
            return false;
        };
        let path = file.path.clone();
        copied(s, tx, path, "Copied path");
        true
    }

    pub(super) fn bind_caption(self, element: El) -> El {
        element.on_secondary_press(move |s: &mut State, press, tx| {
            let Some(file) = self.file(&s.review) else {
                return;
            };
            let mut menu = PopupMenu::new().item(PopupItem::new("copy-file-path", "Copy path"));
            if s.review.selection_key().is_some() {
                let viewed = super::progress::current(s)
                    .is_some_and(|files| files.contains(&file.signature));
                menu = menu.item(PopupItem::new(
                    "toggle-file-viewed",
                    if viewed {
                        "Mark unviewed"
                    } else {
                        "Mark viewed"
                    },
                ));
            }
            tx.popup_menu(menu, press, move |s, item, tx| match item {
                Some("copy-file-path") => {
                    self.copy_path(s, tx);
                }
                Some("toggle-file-viewed") if self.file(&s.review).is_some() => {
                    super::progress::toggle(s, self.index);
                }
                _ => (),
            });
        })
    }

    fn copy_hunk(self, index: usize, s: &mut State, tx: &mut Tx) -> bool {
        if !s.review.open || s.show_notifications {
            return false;
        }
        if let Some(context) = self
            .file(&s.review)
            .and_then(|file| hunk_context(&s.review, file, index))
        {
            copy_for_agent(s, tx, context, "hunk context");
            return true;
        }
        false
    }

    pub(super) fn bind_hunk(self, index: usize, element: El) -> El {
        element
            .help("Right-click to focus this hunk, ask the agent, or copy a reference.")
            .on_secondary_press(move |s: &mut State, press, tx| {
                if self.file(&s.review).is_none() {
                    return;
                }
                let mut menu =
                    PopupMenu::new().item(PopupItem::new("hunk-context", "Copy hunk for agent"));
                if s.review.hunk_focus.is_none() {
                    menu = menu.item(PopupItem::new("focus-hunk", "Focus this hunk"));
                }
                if self.hunk_report_href(index, &s.review).is_some() {
                    menu = menu.item(PopupItem::new(
                        "copy-hunk-report-link",
                        "Copy link for report",
                    ));
                }
                if s.review.draft_scope().is_some() {
                    menu = menu.item(PopupItem::new("ask-hunk", "Ask agent about this hunk"));
                }
                tx.popup_menu(menu, press, move |s, item, tx| match item {
                    Some("hunk-context") => {
                        self.copy_hunk(index, s, tx);
                    }
                    Some("focus-hunk") if self.file(&s.review).is_some() => {
                        s.review.focus_hunk_at(self.index, index, tx);
                    }
                    Some("copy-hunk-report-link") => {
                        if let Some(link) = self.hunk_report_href(index, &s.review) {
                            copy_report_href(s, tx, link);
                        }
                    }
                    Some("ask-hunk") => {
                        self.ask_hunk(index, s, tx);
                    }
                    _ => (),
                });
            })
    }

    fn first_change(self, r: &ReviewState, index: usize) -> Option<LineAddress> {
        let file = self.file(r)?;
        let hunk = file.hunk_at(index)?;
        let index = (hunk.start + 1..hunk.end)
            .find(|&i| matches!(file.lines[i].kind, Kind::Added | Kind::Removed))?;
        Some(self.line(index, file.lines[index].new.is_none()))
    }

    fn hunk_report_href(self, index: usize, r: &ReviewState) -> Option<(String, bool)> {
        self.first_change(r, index)?.report_href(r)
    }

    fn hunk_anchor(self, r: &ReviewState, index: usize) -> Option<Anchor> {
        let mut anchor = self.first_change(r, index)?.draft_anchor(r)?;
        anchor.hunk = true;
        Some(anchor)
    }

    pub(super) fn has_hunk_draft(self, s: &State, index: usize) -> bool {
        self.hunk_anchor(&s.review, index)
            .is_some_and(|anchor| drafts::has_draft(s, &anchor))
    }

    pub(super) fn ask_hunk(self, index: usize, s: &mut State, tx: &mut Tx) -> bool {
        let Some(anchor) = self.hunk_anchor(&s.review, index) else {
            return false;
        };
        let Some(context) = self
            .file(&s.review)
            .and_then(|file| hunk_context(&s.review, file, index))
        else {
            return false;
        };
        if s.review.file != self.index {
            s.review.select_file(self.index, tx);
        }
        drafts::ask(s, anchor, context, tx);
        true
    }

    pub(super) fn line(self, index: usize, old: bool) -> LineAddress {
        LineAddress {
            file: self,
            index,
            old,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct LineAddress {
    file: FileAddress,
    index: usize,
    old: bool,
}

impl LineAddress {
    fn line(self, r: &ReviewState) -> Option<(&str, u32, &Line)> {
        self.line_in(self.file.file(r)?)
    }

    fn line_in(self, file: &FileDiff) -> Option<(&str, u32, &Line)> {
        let line = file.lines.get(self.index)?;
        let (path, number) = if self.old {
            (file.old_path.as_deref().unwrap_or(&file.path), line.old?)
        } else {
            (file.path.as_str(), line.new?)
        };
        Some((path, number, line))
    }

    fn copy_location(self, s: &mut State, tx: &mut Tx) -> bool {
        let Some((path, number, _)) = self.line(&s.review) else {
            return false;
        };
        let location = format!("{}:{number}", escaped_path(path));
        copied(s, tx, location, "Copied location");
        true
    }

    fn copy_text(self, s: &mut State, tx: &mut Tx) {
        if let Some((_, _, line)) = self.line(&s.review) {
            let text = line.source_text().to_owned();
            copied(s, tx, text, "Copied line");
        }
    }

    fn report_href(self, r: &ReviewState) -> Option<(String, bool)> {
        let (path, number, line) = self.line(r)?;
        let source = line.source_text();
        if let Some(pr) = r.selection_key() {
            return crate::reports::pull_line_href(pr, path, number, self.old, source);
        }
        let Selection::Local { root, scope, .. } = r.selection.as_ref()? else {
            return None;
        };
        crate::reports::worktree_line_href(root, scope, path, number, self.old, source)
    }

    fn worktree_line(self, r: &ReviewState) -> Option<(&str, u32, &str)> {
        if self.old || r.worktree_editor_target().is_none() {
            return None;
        }
        // HQ checks the supplied line against the current worktree before opening it.
        let (path, number, line) = self.line_in(self.file.displayed_file(r)?)?;
        let text = line.source_text();
        (text.len() <= 16384 && !text.contains('\0')).then_some((path, number, text))
    }

    fn open_in_editor(self, s: &mut State) -> bool {
        let Some((path, number, text)) = self.worktree_line(&s.review) else {
            return false;
        };
        crate::review_ui::worktree_editor::request(s, path.to_owned(), number, text.to_owned())
    }

    fn draft_anchor(self, r: &ReviewState) -> Option<Anchor> {
        let pr = r.draft_scope()?.key.into_owned();
        let (path, line, _) = self.line(r)?;
        let file = self.file.file(r)?;
        Some(Anchor {
            pr,
            signature: file.signature.clone(),
            path: path.to_owned(),
            left: self.old,
            line,
            hunk: false,
            excerpt: None,
        })
    }

    pub(super) fn edit_draft(self, s: &mut State, tx: &mut Tx) -> bool {
        let Some(anchor) = self.draft_anchor(&s.review) else {
            return false;
        };
        self.open_draft(s, tx, anchor);
        true
    }

    pub(super) fn edit_saved_draft(self, s: &mut State, tx: &mut Tx, anchor: Anchor) {
        if self.draft_anchor(&s.review).is_some() {
            self.open_draft(s, tx, anchor);
        }
    }

    fn open_draft(self, s: &mut State, tx: &mut Tx, anchor: Anchor) {
        if s.review.file != self.file.index {
            s.review.select_file(self.file.index, tx);
        }
        if s.review.highlight != Some(self.index) {
            s.review.highlight = Some(self.index);
            s.review.reveal(tx);
        }
        drafts::edit(s, anchor, false, tx);
    }

    fn ask(self, s: &mut State, tx: &mut Tx) -> bool {
        let Some(anchor) = self.draft_anchor(&s.review) else {
            return false;
        };
        let Some(context) = self.context(&s.review) else {
            return false;
        };
        if s.review.file != self.file.index {
            s.review.select_file(self.file.index, tx);
        }
        s.review.highlight = Some(self.index);
        s.review.reveal(tx);
        drafts::ask(s, anchor, context, tx);
        true
    }

    fn context(self, r: &ReviewState) -> Option<String> {
        let source = patch_source(r)?;
        let (path, number, line) = self.line(r)?;
        Some(line_context(
            &source,
            path,
            number,
            self.old,
            line.source_text(),
        ))
    }

    fn copy_context(self, s: &mut State, tx: &mut Tx) -> bool {
        let Some(context) = self.context(&s.review) else {
            return false;
        };
        copy_for_agent(s, tx, context, "line context");
        true
    }

    pub(super) fn bind(self, number: u32, element: El) -> El {
        let side = if self.old { "old" } else { "new" };
        element
            .key(format!("diff-{side}-line/{number}"))
            .role("button")
            .label(format!("Copy location for {side} line {number}"))
            .help("Copy path and line number. Right-click for line actions.")
            .on_press_tx(crate::journal::press(
                "diff-line",
                move |s: &mut State, tx| {
                    self.copy_location(s, tx);
                },
            ))
            .on_secondary_press(move |s: &mut State, press, tx| {
                if self.line(&s.review).is_none() {
                    return;
                }
                let mut menu = PopupMenu::new()
                    .item(PopupItem::new("location", "Copy path and line number"))
                    .item(PopupItem::new("line-text", "Copy line text"))
                    .item(PopupItem::new("hunk-context", "Copy hunk for agent"));
                if s.review.draft_scope().is_some() {
                    menu = menu
                        .item(PopupItem::new("ask", "Ask agent about this line"))
                        .item(PopupItem::new("draft", "Edit review draft"));
                }
                if s.review.can_copy_line_context() {
                    menu = menu.item(PopupItem::new("agent-context", "Copy line for agent"));
                }
                if self.report_href(&s.review).is_some() {
                    menu = menu.item(PopupItem::new("copy-report-link", "Copy link for report"));
                }
                if self.worktree_line(&s.review).is_some() {
                    menu = menu.item(PopupItem::new("open-editor", "Open in editor"));
                }
                tx.popup_menu(menu, press, move |s: &mut State, item, tx| match item {
                    Some("location") => {
                        self.copy_location(s, tx);
                    }
                    Some("line-text") => self.copy_text(s, tx),
                    Some("hunk-context") => {
                        self.file.copy_hunk(self.index, s, tx);
                    }
                    Some("draft") => {
                        self.edit_draft(s, tx);
                    }
                    Some("ask") => {
                        self.ask(s, tx);
                    }
                    Some("agent-context") => {
                        self.copy_context(s, tx);
                    }
                    Some("copy-report-link") => {
                        if let Some(link) = self.report_href(&s.review) {
                            copy_report_href(s, tx, link);
                        }
                    }
                    Some("open-editor") => {
                        self.open_in_editor(s);
                    }
                    _ => (),
                });
            })
    }
}

pub(in crate::review_ui) fn ask_highlight(s: &mut State, tx: &mut Tx) {
    let address = FileAddress::current(&s.review);
    if !s.review.highlight.is_some_and(|index| {
        address.line(index, false).ask(s, tx)
            || address.line(index, true).ask(s, tx)
            || address.ask_hunk(index, s, tx)
    }) {
        navigation::set_feedback(
            s,
            "Select a line with ↑ or ↓, or a hunk with J or K.".into(),
            tx,
        );
    }
}

pub(in crate::review_ui) fn has_editor_line(r: &ReviewState) -> bool {
    r.highlight.is_some_and(|index| {
        FileAddress::current(r)
            .line(index, false)
            .worktree_line(r)
            .is_some()
    })
}

pub(in crate::review_ui) fn open_highlight_editor(s: &mut State) -> bool {
    let address = FileAddress::current(&s.review);
    s.review
        .highlight
        .is_some_and(|index| address.line(index, false).open_in_editor(s))
}

pub(in crate::review_ui) fn highlight_report_href(r: &ReviewState) -> Option<(String, bool)> {
    let row = r.highlight?;
    let file = FileAddress::current(r);
    if file.file(r)?.lines.get(row)?.kind == Kind::Hunk {
        return file.hunk_report_href(row, r);
    }
    file.line(row, false)
        .report_href(r)
        .or_else(|| file.line(row, true).report_href(r))
}

pub(in crate::review_ui) fn copy_highlight_report_link(s: &mut State, tx: &mut Tx) -> bool {
    let Some(link) = highlight_report_href(&s.review) else {
        return false;
    };
    copy_report_href(s, tx, link);
    true
}

pub(in crate::review_ui) fn copy_highlight_hunk(s: &mut State, tx: &mut Tx) {
    let file = FileAddress::current(&s.review);
    if !s
        .review
        .highlight
        .is_some_and(|index| file.copy_hunk(index, s, tx))
    {
        navigation::set_feedback(s, "Choose a hunk with J or K".into(), tx);
    }
}

pub(in crate::review_ui) fn copy_highlight_context(s: &mut State, tx: &mut Tx) {
    let file = FileAddress::current(&s.review);
    if !s.review.highlight.is_some_and(|index| {
        file.line(index, false).copy_context(s, tx) || file.line(index, true).copy_context(s, tx)
    }) {
        navigation::set_feedback(s, "Select a code line with ↑ or ↓".into(), tx);
    }
}

pub(super) fn copy_highlight(s: &mut State, tx: &mut Tx) {
    let file = FileAddress::current(&s.review);
    if let Some(index) = s.review.highlight
        && (file.line(index, false).copy_location(s, tx)
            || file.line(index, true).copy_location(s, tx))
    {
        return;
    }
    file.copy_path(s, tx);
}
