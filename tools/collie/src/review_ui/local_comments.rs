use std::collections::BTreeMap;

use collie::{
    review::{Action, CommentScope, LocalComment, PinnedComments, PinnedRange},
    review_diff::{FileDiff, escaped_path},
};
use rune::{El, Key, ScrollSpec, Tx, col, el, row, text};

use super::{Detail, ReviewState, chip};
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, label},
};

const PANEL: &str = "tuicr-comment-panel";
const BUTTON: &str = "tuicr-comments-toggle";

#[derive(Default)]
pub(super) struct Comments {
    scope: Option<CommentScope>,
    data: Option<PinnedComments>,
    error: Option<String>,
    pending: bool,
    pub(super) open: bool,
    anchor: Option<(usize, bool, u32)>,
}

impl Comments {
    pub(super) fn file_changed(&mut self) {
        self.anchor = None;
    }
}

fn source(r: &ReviewState) -> Option<(&str, &PinnedRange, &str)> {
    if !r.open || !matches!(r.detail, Detail::Diff(_)) {
        return None;
    }
    let review = r.worktree()?;
    Some((
        &review.slug,
        review.pinned_range.as_ref()?,
        review.session_slug.as_ref()?,
    ))
}

fn current(r: &ReviewState) -> bool {
    let Some((slug, range, session)) = source(r) else {
        return false;
    };
    r.local_comments.scope.as_ref().is_some_and(|scope| {
        scope.slug == slug && &scope.range == range && scope.session == session
    })
}

pub(super) fn sync(r: &mut ReviewState) -> bool {
    if current(r) {
        return false;
    }
    let next = source(r).map(|(slug, range, session)| CommentScope {
        slug: slug.to_owned(),
        range: range.clone(),
        session: session.to_owned(),
    });
    if next.is_none() && r.local_comments.scope.is_none() {
        return false;
    }
    r.local_comments = Comments {
        scope: next,
        ..Comments::default()
    };
    if r.local_comments.scope.is_some() {
        refresh(r);
    }
    true
}

fn refresh(r: &mut ReviewState) {
    if r.local_comments.pending {
        return;
    }
    let Some(scope) = r.local_comments.scope.clone() else {
        return;
    };
    let sent = r
        .worker
        .as_ref()
        .ok_or_else(|| "Reconnect HQ to read saved tuicr notes.".into())
        .and_then(|worker| {
            worker
                .send(Action::PinnedComments(scope))
                .map_err(|error| error.to_string())
        });
    r.local_comments.pending = sent.is_ok();
    r.local_comments.error = sent.err();
}

pub(super) fn receive(
    r: &mut ReviewState,
    scope: CommentScope,
    result: Result<PinnedComments, String>,
) {
    if current(r) && r.local_comments.scope.as_ref() == Some(&scope) {
        r.local_comments.pending = false;
        match result {
            Ok(notes) => {
                r.local_comments.data = Some(notes);
                r.local_comments.error = None;
            }
            Err(error) => r.local_comments.error = Some(error),
        }
    }
}

pub(super) fn interrupted(r: &mut ReviewState) {
    if r.local_comments.pending {
        r.local_comments.pending = false;
        r.local_comments.error = Some("Reconnect HQ, then refresh the saved notes.".into());
    }
}

fn notes(r: &ReviewState) -> Option<&PinnedComments> {
    current(r).then_some(r.local_comments.data.as_ref()?)
}

fn file_matches(file: &FileDiff, note: &LocalComment) -> bool {
    note.path.as_ref().is_some_and(|path| {
        file.path == *path || (note.old && file.old_path.as_ref() == Some(path))
    })
}

pub(super) type Marks = BTreeMap<(bool, u32), usize>;

pub(super) fn marks(r: &ReviewState, file: &FileDiff) -> Marks {
    let mut marks = Marks::new();
    if let Some(notes) = notes(r) {
        for note in &notes.comments {
            if let Some(line) = note.start
                && file_matches(file, note)
            {
                *marks.entry((note.old, line)).or_insert(0) += 1;
            }
        }
    }
    marks
}

pub(super) fn marker(r: &ReviewState, file: usize, old: bool, line: u32, count: usize) -> El {
    let revision = r.patch_revision;
    let side = if old { "old" } else { "new" };
    let caption = if count == 1 {
        "Note".to_owned()
    } else {
        format!("{count} notes")
    };
    chip(
        &format!("tuicr-note/{side}/{line}"),
        &caption,
        r.local_comments.open && r.local_comments.anchor == Some((file, old, line)),
        move |s, tx| {
            if current(&s.review)
                && s.review.patch_revision == revision
                && s.review.includes_report_file(file)
            {
                if s.review.file != file && !s.review.select_file(file, tx) {
                    return;
                }
                show_anchor(s, tx, old, line);
            }
        },
    )
    .press_on_return()
    .label(format!("Saved tuicr {caption} on {side} line {line}"))
    .px(5.0)
    .h(20.0)
}

fn show_anchor(s: &mut State, tx: &mut Tx, old: bool, line: u32) {
    let review = &mut s.review;
    if let Some(index) = review.file().and_then(|file| {
        file.lines
            .iter()
            .position(|candidate| (if old { candidate.old } else { candidate.new }) == Some(line))
    }) {
        review.highlight = Some(index);
        review.reveal(tx);
    }
    review.local_comments.open = true;
    review.local_comments.anchor = Some((review.file, old, line));
    tx.focus_when_shown(PANEL, true);
}

pub(super) fn open_highlight(s: &mut State, tx: &mut Tx) -> bool {
    let r = &s.review;
    let selected = r.file().and_then(|file| {
        let line = file.lines.get(r.highlight?)?;
        let marks = marks(r, file);
        [(false, line.new), (true, line.old)]
            .into_iter()
            .find_map(|(old, number)| {
                let number = number?;
                marks.contains_key(&(old, number)).then_some((old, number))
            })
    });
    if let Some((old, line)) = selected {
        show_anchor(s, tx, old, line);
        return true;
    }
    false
}

pub(super) fn button(r: &ReviewState, touch_controls: bool) -> Option<El> {
    source(r)?;
    let count = notes(r).map_or(0, |notes| notes.comments.len());
    let title = if count == 0 {
        "Tuicr notes".to_owned()
    } else {
        format!("Tuicr notes ({count})")
    };
    Some(
        chrome_button(BUTTON, &title, r.local_comments.open, |s, tx| {
            s.review.local_comments.open = !s.review.local_comments.open;
            s.review.local_comments.anchor = None;
            if s.review.local_comments.open {
                tx.focus_when_shown(PANEL, true);
            }
        })
        .press_on_return()
        .expanded(r.local_comments.open)
        .h(crate::ui::controls::target_size(touch_controls, 25.0))
        .help("Read comments saved in the recorded tuicr session"),
    )
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    s.review.local_comments.open = false;
    tx.focus_when_shown(super::diff::SCROLL, true);
}

fn location(note: &LocalComment) -> String {
    let path = note.path.as_deref().map(escaped_path);
    match (path, note.start, note.end) {
        (Some(path), Some(start), Some(end)) if start != end => {
            format!(
                "{path}:{start}–{end} ({})",
                if note.old { "old" } else { "new" }
            )
        }
        (Some(path), Some(start), _) => {
            format!("{path}:{start} ({})", if note.old { "old" } else { "new" })
        }
        (Some(path), _, _) => path.into_owned(),
        _ => "Whole review".into(),
    }
}

fn jump(s: &mut State, id: &str, tx: &mut Tx) {
    let review = &s.review;
    let Detail::Diff(diff) = &review.detail else {
        return;
    };
    let Some(note) =
        notes(review).and_then(|notes| notes.comments.iter().find(|note| note.id == id))
    else {
        return;
    };
    let Some(path) = &note.path else {
        return;
    };
    let contains_line = |file: &FileDiff| {
        note.start.is_none_or(|start| {
            file.lines
                .iter()
                .any(|line| (if note.old { line.old } else { line.new }) == Some(start))
        })
    };
    let index = diff
        .files
        .iter()
        .position(|file| &file.path == path && contains_line(file))
        .or_else(|| {
            diff.files
                .iter()
                .position(|file| file_matches(file, note) && contains_line(file))
        });
    let Some(index) = index else {
        s.review.message = Some("This saved note points outside the displayed patch.".into());
        return;
    };
    let location = note.start.map(|start| (note.old, start));
    let empty = diff.files[index].lines.is_empty();
    s.review.set_file(index, tx);
    if let Some((old, start)) = location {
        show_anchor(s, tx, old, start);
    } else {
        s.review.local_comments.open = false;
        tx.focus_when_shown(
            if empty {
                super::patch_toolbar::OPTIONS
            } else {
                super::diff::SCROLL
            },
            false,
        );
    }
}

fn item(note: &LocalComment) -> El {
    let (title, tone) = match note.kind.as_str() {
        "issue" => ("Issue", theme::ERROR_TEXT),
        "suggestion" => ("Suggestion", theme::LINK),
        "praise" => ("Praise", theme::DONE),
        _ => ("Note", theme::TEXT),
    };
    let id = note.id.clone();
    col()
        .key(format!("tuicr-note-body/{}", note.id))
        .w_full()
        .gap(4.0)
        .padding(8.0)
        .radius(4.0)
        .fill(color(theme::PANEL))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(text(title).font(crate::ui::type_scale::caption()).color(color(tone)))
                .children((!note.author.is_empty()).then(|| label(&note.author).truncate()))
                .child(el().grow(1.0))
                .child(label(location(note)).min_w(0.0).truncate_head())
                .children(note.path.as_ref().map(|_| {
                    let caption = if note.start.is_some() {
                        "Jump to line"
                    } else {
                        "Open file"
                    };
                    chrome_button(
                        &format!("tuicr-note-jump/{id}"),
                        caption,
                        false,
                        move |s, tx| jump(s, &id, tx),
                    )
                    .h(22.0)
                    .press_on_return()
                })),
        )
        .child(
            text(&note.body)
                .font(crate::ui::type_scale::control())
                .color(color(theme::TEXT))
                .wrap()
                .selectable(true),
        )
        .children(
            note.truncated
                .then(|| label("Open tuicr for the full note.")),
        )
}

pub(super) fn view(r: &ReviewState) -> Option<El> {
    if !current(r) || !r.local_comments.open {
        return None;
    }
    let mut heading = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text("Saved tuicr notes")
                .font(crate::ui::type_scale::emphasis())
                .color(color(theme::TEXT)),
        )
        .child(el().grow(1.0));
    if r.local_comments.anchor.is_some() {
        heading = heading.child(
            chrome_button("tuicr-comments-all", "All notes", false, |s, _| {
                s.review.local_comments.anchor = None;
            })
            .h(25.0)
            .press_on_return(),
        );
    }
    heading = heading
        .child(
            chrome_button("tuicr-comments-refresh", "Refresh", false, |s, _| {
                refresh(&mut s.review)
            })
            .h(25.0)
            .press_on_return(),
        )
        .child(
            chrome_button("tuicr-comments-close", "Close", false, close)
                .h(25.0)
                .press_on_return(),
        );
    let mut content = col().w_full().gap(5.0).pr(4.0);
    if let Some(error) = &r.local_comments.error {
        content = content.child(label(error).color(color(theme::WORKING)).wrap());
    }
    if r.local_comments.pending {
        content = content.child(label("Reading saved notes…"));
    }
    if let Some(notes) = &r.local_comments.data {
        let mut shown = 0;
        for note in &notes.comments {
            if let Some((file, old, line)) = r.local_comments.anchor
                && (r.file != file
                    || note.old != old
                    || note.start != Some(line)
                    || r.file().is_none_or(|file| !file_matches(file, note)))
            {
                continue;
            }
            content = content.child(item(note));
            shown += 1;
        }
        if shown == 0 {
            content = content.child(label("No saved notes at this location."));
        }
        if notes.limited {
            content = content.child(label("Open tuicr to read the remaining notes."));
        }
    }
    Some(
        col()
            .key(PANEL)
            .w_full()
            .gap(5.0)
            .padding(8.0)
            .fill(color(theme::CHROME))
            .focusable(true)
            .label("Saved tuicr notes")
            .on_key(|s: &mut State, key, tx| {
                if key.key == Key::Escape && key.mods == Default::default() {
                    close(s, tx);
                    true
                } else {
                    false
                }
            })
            .child(heading)
            .child(divider())
            .child(
                col()
                    .w_full()
                    .max_h(125.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(content),
            ),
    )
}
