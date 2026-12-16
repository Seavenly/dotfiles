use std::{collections::BTreeMap, fmt::Write};

use collie::{
    review::{Discussion, pull_url},
    review_diff::FileDiff,
};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, row};

use super::{Anchor, Detail, ReviewState, chip, diff, linked_file, overview};
use crate::{
    State, theme,
    ui::{color, divider, label},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Location {
    revision: u64,
    file: usize,
    index: usize,
    old: bool,
    number: u32,
}

fn current_discussion(r: &ReviewState) -> Option<&Discussion> {
    let overview = r.overview.as_ref()?.as_ref().ok()?;
    (Some(overview.key.as_str()) == r.selection_key()).then_some(overview.discussion.as_ref()?)
}

fn seen_mark(r: &ReviewState) -> Option<&str> {
    r.selected_pull()
        .map(|pull| pull.feedback_seen_at.as_deref().unwrap_or(""))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Position {
    file: usize,
    index: usize,
    old: bool,
    number: u32,
}

impl Position {
    fn order(self) -> (usize, usize, bool) {
        (self.file, self.index, !self.old)
    }
}

pub(super) type Anchors = BTreeMap<String, Position>;

pub(super) fn sync(r: &mut ReviewState) {
    r.thread_anchors = match (&r.detail, current_discussion(r)) {
        (Detail::Diff(diff), Some(discussion)) => discussion
            .threads
            .iter()
            .filter_map(|thread| {
                if thread.outdated {
                    return None;
                }
                let index = linked_file(diff, &thread.path)?;
                let file = &diff.files[index];
                let (row, _) = Anchor::for_thread(thread).row(file);
                let row = row?;
                let line = file.lines.get(row)?;
                let number = if thread.old { line.old } else { line.new }?;
                Some((
                    thread.id.clone(),
                    Position {
                        file: index,
                        index: row,
                        old: thread.old,
                        number,
                    },
                ))
            })
            .collect(),
        _ => Anchors::new(),
    };
}

fn anchor(r: &ReviewState, id: &str) -> Option<(bool, u32)> {
    anchor_in(r, r.file, id)
}

fn anchor_in(r: &ReviewState, file: usize, id: &str) -> Option<(bool, u32)> {
    let position = r.thread_anchors.get(id)?;
    (position.file == file).then_some((position.old, position.number))
}

pub(super) fn file_counts(r: &ReviewState) -> BTreeMap<usize, usize> {
    let mut counts = BTreeMap::new();
    for position in r.thread_anchors.values() {
        *counts.entry(position.file).or_default() += 1;
    }
    counts
}

pub(super) fn available(r: &ReviewState) -> bool {
    if r.patch_file_scope().is_some() {
        r.thread_anchors
            .values()
            .any(|position| r.includes_patch_line(position.file, position.index))
    } else {
        !r.thread_anchors.is_empty()
    }
}

pub(super) fn navigate(s: &mut State, tx: &mut Tx, forward: bool) -> bool {
    let r = &s.review;
    if !r.open || r.pending || r.thread_anchors.is_empty() {
        return false;
    }
    let current = r.thread_preview;
    let origin = current.map_or_else(
        || {
            let index = r.highlight.unwrap_or(if forward { 0 } else { usize::MAX });
            (r.file, index, !forward)
        },
        |location| (location.file, location.index, !location.old),
    );
    let mut positions: Vec<_> = r
        .thread_anchors
        .values()
        .copied()
        .filter(|position| r.includes_patch_line(position.file, position.index))
        .collect();
    positions.sort_unstable_by_key(|position| position.order());
    if !forward {
        positions.reverse();
    }
    let Some(&position) = positions
        .iter()
        .find(|position| {
            let order = position.order().cmp(&origin);
            order.is_eq() && current.is_none()
                || if forward {
                    order.is_gt()
                } else {
                    order.is_lt()
                }
        })
        .or_else(|| positions.first())
    else {
        return false;
    };
    let location = Location {
        revision: r.patch_revision,
        file: position.file,
        index: position.index,
        old: position.old,
        number: position.number,
    };
    if position.file != r.file {
        s.review.select_file(position.file, tx);
    }
    location.open(s, tx);
    true
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match &event.key {
        Key::Text(key) if key == "[" || key == "]" => {
            if tx.key_repeat() {
                available(&s.review)
            } else {
                navigate(s, tx, key == "]")
            }
        }
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct Mark {
    count: usize,
    unseen: usize,
}

pub(super) type Marks = BTreeMap<(bool, u32), Mark>;

pub(super) fn for_file(r: &ReviewState, file: usize) -> Marks {
    let mut marks = Marks::new();
    if let Some(discussion) = current_discussion(r) {
        let seen = seen_mark(r);
        for thread in &discussion.threads {
            if let Some(anchor) = anchor_in(r, file, &thread.id) {
                let mark = marks.entry(anchor).or_default();
                mark.count += 1;
                mark.unseen += thread.new_feedback(seen);
            }
        }
    }
    marks
}

pub(super) fn button(
    r: &ReviewState,
    file: usize,
    index: usize,
    old: bool,
    number: u32,
    mark: &Mark,
) -> El {
    let location = Location {
        revision: r.patch_revision,
        file,
        index,
        old,
        number,
    };
    let side = if old { "old" } else { "new" };
    let caption = match (mark.count, mark.unseen) {
        (1, 0) => "Thread".into(),
        (1, _) => "New thread".into(),
        (count, 0) => format!("{count} threads"),
        (count, _) => format!("{count} threads · new"),
    };
    chip(
        &format!("diff-thread/{side}/{number}"),
        &caption,
        r.thread_preview == Some(location),
        move |s, tx| location.open(s, tx),
    )
    .press_on_return()
    .label(format!("{caption} on {side} line {number}"))
    .h(20.0)
    .px(5.0)
}

impl Location {
    fn file(self, r: &ReviewState) -> Option<&FileDiff> {
        if self.revision != r.patch_revision || !r.includes_patch_line(self.file, self.index) {
            return None;
        }
        let file = r.patch_file(self.file)?;
        let line = file.lines.get(self.index)?;
        let current = if self.old { line.old } else { line.new };
        (current == Some(self.number)).then_some(file)
    }

    fn open(self, s: &mut State, tx: &mut Tx) {
        if !s.review.open || self.file(&s.review).is_none() {
            return;
        }
        if s.review.file != self.file {
            s.review.select_file(self.file, tx);
        }
        s.review.thread_preview = Some(self);
        s.review.highlight = Some(self.index);
        s.review.reveal(tx);
        tx.focus_when_shown("diff-discussion-close", true);
    }
}

pub(super) fn open_highlight(s: &mut State, tx: &mut Tx) -> bool {
    let r = &s.review;
    let Some((file, index)) = r.file().zip(r.highlight) else {
        return false;
    };
    let Some(line) = file.lines.get(index) else {
        return false;
    };
    let marks = for_file(r, r.file);
    let location = [(false, line.new), (true, line.old)]
        .into_iter()
        .filter_map(|(old, number)| Some((old, number?)))
        .find(|side| marks.contains_key(side));
    let Some((old, number)) = location else {
        return false;
    };
    Location {
        revision: r.patch_revision,
        file: r.file,
        index,
        old,
        number,
    }
    .open(s, tx);
    true
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    s.review.thread_preview = None;
    s.review.reveal(tx);
    tx.focus(diff::SCROLL, true);
}

pub(super) fn copy_feedback(s: &mut State, id: &str, tx: &mut Tx) {
    let r = &s.review;
    if !r.open || r.pending {
        return;
    }
    let Some(location) = r.thread_preview else {
        return;
    };
    let Some((file, url)) = location.file(r).zip(r.selection_key().and_then(pull_url)) else {
        return;
    };
    let Some(thread) = current_discussion(r).and_then(|discussion| {
        discussion.threads.iter().find(|thread| {
            thread.id == id && anchor(r, &thread.id) == Some((location.old, location.number))
        })
    }) else {
        return;
    };
    let note = thread.displayed_note(seen_mark(r));
    let path = if location.old {
        file.old_path.as_deref().unwrap_or(&file.path)
    } else {
        &file.path
    };
    let mut context = diff::line_context(
        &url,
        path,
        location.number,
        location.old,
        &file.lines[location.index].text,
    );
    let _ = write!(
        context,
        "\n\nGitHub feedback from {}\n{}",
        note.author,
        note.copy_body.as_deref().unwrap_or(&note.body)
    );
    if !note.copy_complete {
        context.push_str("\n\n[Comment excerpt. The full comment is on GitHub.]");
    }
    if let Some(url) = note.url.as_deref() {
        let _ = write!(context, "\n\n{url}");
    }
    diff::copy_for_agent(s, tx, context, "feedback");
}

pub(super) fn view(r: &ReviewState, touch: bool) -> Option<El> {
    let location = r.thread_preview?;
    location.file(r)?;
    let threads: Vec<_> = current_discussion(r)
        .into_iter()
        .flat_map(|discussion| &discussion.threads)
        .filter(|thread| anchor(r, &thread.id) == Some((location.old, location.number)))
        .collect();
    let seen = seen_mark(r);
    let side = if location.old { "old" } else { "new" };
    let mut content = col().w_full().gap(6.0).px(10.0).py(6.0);
    if threads.is_empty() {
        content = content.child(label("There are no open threads at this line.").wrap());
    }
    for thread in threads {
        content = content.child(overview::patch_thread(thread, seen, touch));
    }
    Some(
        col()
            .key("diff-discussion-preview")
            .w_full()
            .min_w(0.0)
            .fill(color(theme::PANEL))
            .on_key(|s: &mut State, event, tx| {
                if event.key == Key::Escape && event.mods == Default::default() {
                    close(s, tx);
                    true
                } else {
                    false
                }
            })
            .child(divider())
            .child(
                row()
                    .px(10.0)
                    .py(4.0)
                    .gap(6.0)
                    .items_center()
                    .child(
                        label(format!("Discussion · {side} line {}", location.number))
                            .grow(1.0)
                            .truncate(),
                    )
                    .child(chip("diff-discussion-close", "Close discussion", false, close).h(crate::ui::controls::target_size(touch, 24.0))),
            )
            .child(
                col()
                    .key("diff-discussion-scroll")
                    .max_h(130.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(content),
            ),
    )
}
