use std::collections::HashMap;

use collie::{
    review::{Action, ContextLines, ContextRequest, ContextTake, DiffContextSource},
    review_diff::{FileDiff, Gap, Line},
};
use rune::Tx;

use super::{Detail, diff};
use crate::State;

const MAX_OPEN_BYTES: usize = 16 * 1024 * 1024;
const MAX_OPEN_LINES: usize = 64_000;

#[derive(Default)]
pub(super) struct ContextGaps {
    source: Option<DiffContextSource>,
    expanded: HashMap<(usize, usize), Expanded>,
    longest: HashMap<usize, usize>,
    pending: Option<Pending>,
    serial: u64,
    revision: u64,
    bytes: usize,
    lines: usize,
    pub(super) cursor: Option<Cursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Cursor {
    pub file: usize,
    pub gap: usize,
    pub number: u32,
}

impl Cursor {
    pub fn key(self) -> String {
        diff::context_line_key(self.file, self.gap, self.number)
    }
}

#[derive(Default)]
struct Expanded {
    front: Vec<Line>,
    back: Vec<Line>,
    len: Option<u32>,
}

struct Pending {
    patch: u64,
    file: usize,
    gap: usize,
    take: ContextTake,
    old: bool,
    reveal_line: Option<u32>,
    focus_expanded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Rows {
    pub gap: usize,
    pub front: usize,
    pub hidden: Option<u32>,
    pub back: usize,
}

impl ContextGaps {
    pub fn set_source(&mut self, source: Option<DiffContextSource>) {
        let same = match (&self.source, &source) {
            (Some(old), Some(new)) => old.old == new.old && old.revision == new.revision,
            (None, None) => true,
            _ => false,
        };
        if same {
            self.pending = None;
        } else {
            self.reset();
        }
        self.source = source;
    }

    pub fn interrupted(&mut self) {
        self.pending = None;
    }

    pub fn reset(&mut self) {
        self.expanded.clear();
        self.longest.clear();
        self.pending = None;
        self.bytes = 0;
        self.lines = 0;
        self.cursor = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn collapse(&mut self, file: usize, gap: usize) -> bool {
        let Some(removed) = self.expanded.remove(&(file, gap)) else {
            return false;
        };
        self.lines -= removed.front.len() + removed.back.len();
        self.bytes -= removed
            .front
            .iter()
            .chain(&removed.back)
            .map(|line| line.source_text().len())
            .sum::<usize>();
        if self.loading(file, gap) {
            self.pending = None;
        }
        if self
            .cursor
            .is_some_and(|cursor| cursor.file == file && cursor.gap == gap)
        {
            self.cursor = None;
        }
        let remaining = self
            .expanded
            .iter()
            .filter(|((index, _), _)| *index == file);
        let longest = remaining
            .flat_map(|(_, expanded)| expanded.front.iter().chain(&expanded.back))
            .map(|line| line.text.chars().take(8192).count())
            .max();
        if let Some(longest) = longest {
            self.longest.insert(file, longest);
        } else {
            self.longest.remove(&file);
        }
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn enabled(&self) -> bool {
        self.source.is_some()
    }

    pub fn source_revision(&self) -> Option<&str> {
        self.source.as_ref()?.revision.as_deref()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn loading(&self, file: usize, gap: usize) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.file == file && pending.gap == gap)
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn longest(&self, file: usize) -> usize {
        self.longest.get(&file).copied().unwrap_or_default()
    }

    pub fn rows(&self, file: usize, gap: usize, spec: Gap) -> Rows {
        let expanded = self.expanded.get(&(file, gap));
        let front = expanded.map_or(0, |gap| gap.front.len());
        let back = expanded.map_or(0, |gap| gap.back.len());
        let len = expanded.and_then(|gap| gap.len).or(spec.len);
        Rows {
            gap,
            front,
            hidden: len.map(|len| len.saturating_sub((front + back) as u32)),
            back,
        }
    }

    pub fn line(&self, file: usize, gap: usize, tail: bool, offset: usize) -> Option<&Line> {
        let gap = self.expanded.get(&(file, gap))?;
        (if tail { &gap.back } else { &gap.front }).get(offset)
    }

    pub(super) fn open_lines(
        &self,
        file: usize,
        gap: usize,
    ) -> Option<impl Iterator<Item = &Line>> {
        let gap = self.expanded.get(&(file, gap))?;
        Some(gap.front.iter().chain(&gap.back))
    }

    pub fn line_by_number(&self, file: usize, gap: usize, number: u32) -> Option<&Line> {
        let (tail, index) = self.locate(file, gap, number)?;
        self.line(file, gap, tail, index)
    }

    pub fn locate(&self, file: usize, index: usize, number: u32) -> Option<(bool, usize)> {
        let gap = self.expanded.get(&(file, index))?;
        [(false, &gap.front), (true, &gap.back)]
            .into_iter()
            .find_map(|(tail, lines)| {
                lines
                    .binary_search_by_key(&Some(number), |line| line.new)
                    .ok()
                    .map(|index| (tail, index))
            })
    }
}

pub(super) fn containing_gap(file: &FileDiff, number: u32, old: bool) -> Option<(usize, u32)> {
    file.gaps.iter().enumerate().find_map(|(index, gap)| {
        let start = if old { gap.old_start } else { gap.new_start };
        let offset = number.checked_sub(start)?;
        gap.len
            .is_none_or(|len| offset < len)
            .then_some((index, gap.new_start.checked_add(offset)?))
    })
}

pub(super) fn collapse(s: &mut State, file: usize, gap: usize, tx: &mut Tx) -> bool {
    let r = &mut s.review;
    if r.pending || !r.shows_patch_context(file) {
        return false;
    }
    let had_cursor = r
        .context_cursor()
        .is_some_and(|cursor| cursor.file == file && cursor.gap == gap);
    if !r.gaps.collapse(file, gap) {
        return false;
    }
    if had_cursor {
        r.code_quote.reset();
    }
    r.message = None;
    tx.clear_text_selection();
    let row = diff::gap_key(file, gap);
    tx.scroll_into_view_in(diff::SCROLL, &row);
    if r.gaps.busy() || r.worker.is_none() {
        tx.focus_when_shown(diff::SCROLL, tx.by_keys());
    } else {
        tx.focus_when_shown(format!("{row}/all"), tx.by_keys());
    }
    true
}

pub(super) fn request(
    s: &mut State,
    file_index: usize,
    gap: usize,
    take: ContextTake,
    focus_expanded: bool,
) {
    request_lines(s, file_index, gap, take, None, focus_expanded);
}

fn request_lines(
    s: &mut State,
    file_index: usize,
    gap: usize,
    take: ContextTake,
    reveal_line: Option<u32>,
    focus_expanded: bool,
) {
    let r = &mut s.review;
    if !r.shows_patch_context(file_index) {
        return;
    }
    let (Detail::Diff(diff), Some(worker), Some(source)) = (&r.detail, &r.worker, &r.gaps.source)
    else {
        return;
    };
    let Some(file) = diff.files.get(file_index).filter(|_| !r.pending) else {
        return;
    };
    let Some(&spec) = file.gaps.get(gap) else {
        return;
    };
    let rows = r.gaps.rows(file_index, gap, spec);
    if rows.hidden == Some(0) || r.gaps.pending.is_some() {
        return;
    }
    let old = source.old;
    let start = (if old { spec.old_start } else { spec.new_start }) + rows.front as u32;
    let end = rows.hidden.map(|count| start + count - 1);
    let serial = r.gaps.serial.wrapping_add(1);
    let result = worker.send(Action::Context(
        serial,
        ContextRequest {
            ticket: source.ticket.clone(),
            path: file.path.clone(),
            old,
            start,
            end,
            take,
        },
    ));
    match result {
        Ok(()) => {
            r.gaps.serial = serial;
            r.gaps.pending = Some(Pending {
                patch: r.patch_revision,
                file: file_index,
                gap,
                take,
                old,
                reveal_line,
                focus_expanded,
            });
            r.message = None;
        }
        Err(error) => r.message = Some(error.to_string()),
    }
}

fn align_revealed(r: &super::ReviewState, cursor: Cursor, tx: &mut Tx) {
    let row = cursor.key();
    if !r
        .gaps
        .line_by_number(cursor.file, cursor.gap, cursor.number)
        .is_some_and(|line| diff::reveal_code_quote(r, cursor.file, &row, line, tx))
    {
        tx.scroll_key_to(row, 0.0);
    }
}

pub(super) fn reveal(s: &mut State, file: usize, gap: usize, number: u32, tx: &mut Tx) {
    let r = &s.review;
    if r.gaps.line_by_number(file, gap, number).is_some() {
        let cursor = Cursor { file, gap, number };
        align_revealed(r, cursor, tx);
        s.review.gaps.cursor = Some(cursor);
        return;
    }
    let Some(spec) = r
        .patch_file(file)
        .and_then(|file| file.gaps.get(gap))
        .copied()
    else {
        return;
    };
    let rows = r.gaps.rows(file, gap, spec);
    let front = spec.new_start + rows.front as u32;
    let offset = number.saturating_sub(front);
    let take = if offset < 20 {
        ContextTake::First
    } else if rows
        .hidden
        .is_some_and(|count| count.saturating_sub(offset) <= 20)
    {
        ContextTake::Last
    } else {
        ContextTake::All
    };
    tx.scroll_key_to(diff::gap_key(file, gap), 0.0);
    request_lines(s, file, gap, take, Some(number), false);
}

pub(super) fn receive(
    s: &mut State,
    serial: u64,
    result: Result<ContextLines, String>,
    tx: &mut Tx,
) {
    let r = &mut s.review;
    if r.gaps.serial != serial {
        return;
    }
    let Some(Pending {
        patch,
        file,
        gap,
        take,
        old,
        reveal_line,
        focus_expanded,
    }) = r.gaps.pending.take()
    else {
        return;
    };
    let Detail::Diff(diff) = &r.detail else {
        return;
    };
    let Some(spec) = diff
        .files
        .get(file)
        .and_then(|f| f.gaps.get(gap))
        .copied()
        .filter(|_| patch == r.patch_revision)
    else {
        return;
    };
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            r.message = Some(error);
            return;
        }
    };
    let bytes: usize = reply.lines.iter().map(String::len).sum();
    if r.gaps.lines + reply.lines.len() > MAX_OPEN_LINES || r.gaps.bytes + bytes > MAX_OPEN_BYTES {
        r.message = Some("This patch has reached its limit for open unchanged lines.".into());
        return;
    }
    r.gaps.lines += reply.lines.len();
    r.gaps.bytes += bytes;
    r.gaps.revision = r.gaps.revision.wrapping_add(1);
    let expanded = r.gaps.expanded.entry((file, gap)).or_default();
    let source_start = if old { spec.old_start } else { spec.new_start };
    let start_offset = reply.start.saturating_sub(source_start);
    let new_start = spec.new_start + start_offset;
    expanded.len = Some(
        spec.len
            .unwrap_or_else(|| (reply.total + 1).saturating_sub(source_start)),
    );
    let old_front = expanded.front.len();
    let mut lines = reply
        .lines
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let new = new_start + index as u32;
            let old = spec.old_start + start_offset + index as u32;
            Line::unchanged(old, new, text)
        })
        .collect::<Vec<_>>();
    let widest = lines
        .iter()
        .map(|line| line.text.chars().take(8192).count())
        .max()
        .unwrap_or(0);
    let longest = r.gaps.longest.entry(file).or_default();
    *longest = (*longest).max(widest);
    let empties = lines.is_empty();
    if take == ContextTake::Last {
        lines.append(&mut expanded.back);
        expanded.back = lines;
    } else {
        expanded.front.append(&mut lines);
    }
    if r.open && r.file == file && r.shows_patch_context(file) {
        if let Some(number) = reveal_line {
            if r.gaps.line_by_number(file, gap, number).is_some() {
                let cursor = Cursor { file, gap, number };
                r.highlight = None;
                r.gaps.cursor = Some(cursor);
                align_revealed(r, cursor, tx);
            } else {
                r.message = Some("Expand more unchanged lines to see this draft’s source.".into());
            }
        } else if !empties {
            let number = if take == ContextTake::Last {
                new_start
            } else {
                spec.new_start + old_front as u32
            };
            let cursor = Cursor { file, gap, number };
            if focus_expanded && tx.focused() == Some(diff::SCROLL) {
                r.highlight = None;
                r.gaps.cursor = Some(cursor);
            }
            tx.scroll_into_view_in(diff::SCROLL, cursor.key());
        }
        let gap_key = diff::gap_key(file, gap);
        if tx.focused().is_some_and(|key| {
            key.strip_prefix(&gap_key)
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            tx.focus_when_shown(diff::SCROLL, tx.by_keys());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsing_a_gap_releases_only_its_context_budget() {
        let escaped = Line::unchanged(7, 7, "changed\u{0008}line");
        let retained = Line::unchanged(61, 61, "other gap");
        let mut gaps = ContextGaps {
            lines: 2,
            bytes: escaped.source_text().len() + retained.source_text().len(),
            cursor: Some(Cursor {
                file: 0,
                gap: 1,
                number: 7,
            }),
            pending: Some(Pending {
                patch: 0,
                file: 0,
                gap: 1,
                take: ContextTake::All,
                old: false,
                reveal_line: None,
                focus_expanded: false,
            }),
            ..ContextGaps::default()
        };
        gaps.longest.insert(0, escaped.text.chars().count());
        gaps.expanded.insert(
            (0, 1),
            Expanded {
                front: vec![escaped],
                ..Expanded::default()
            },
        );
        gaps.expanded.insert(
            (0, 2),
            Expanded {
                back: vec![retained],
                ..Expanded::default()
            },
        );
        assert!(gaps.collapse(0, 1));
        assert_eq!((gaps.lines, gaps.bytes, gaps.longest(0)), (1, 9, 9));
        assert_eq!(gaps.revision(), 1);
        assert!(!gaps.busy() && gaps.cursor.is_none());
        assert!(gaps.line_by_number(0, 2, 61).is_some());
        assert!(!gaps.collapse(0, 1));
    }
}
