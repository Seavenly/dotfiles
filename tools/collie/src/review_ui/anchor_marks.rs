use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use collie::review_diff::FileDiff;
use rune::{El, Tx};

use super::{ReviewState, chip, review_questions};
use crate::{State, theme, ui::color};

pub(super) const QUESTION_LIST: &str = "review-question-list";

const MAX_MARKED_QUESTIONS: usize = 48;

#[derive(Default)]
pub(super) struct Cache {
    marked: RefCell<Option<Entry>>,
    empty: Rc<Marks>,
}

#[derive(PartialEq, Eq)]
struct Ask {
    id: String,
    body: String,
    needle: String,
}

pub(super) struct Mark {
    id: String,
    body: String,
    count: usize,
}

pub(super) type Marks = BTreeMap<usize, Mark>;

struct Entry {
    revision: u64,
    file: usize,
    asks: Vec<Ask>,
    marks: Rc<Marks>,
}

pub(super) fn for_file(s: &State, index: usize, file: &FileDiff) -> Rc<Marks> {
    let r = &s.review;
    let asks: Vec<_> = review_questions(s)
        .filter_map(|question| {
            let focus = question.review.as_ref()?;
            (focus.file == file.path || file.old_path.as_ref() == Some(&focus.file)).then(|| Ask {
                id: question.id.clone(),
                body: question.body.clone(),
                needle: focus.find.clone(),
            })
        })
        .take(MAX_MARKED_QUESTIONS)
        .collect();
    if asks.is_empty() {
        // A continuous patch commonly renders unmarked files beside the active one.
        return Rc::clone(&r.question_marks.empty);
    }
    let mut cached = r.question_marks.marked.borrow_mut();
    if let Some(entry) = cached.as_ref()
        && entry.revision == r.patch_revision
        && entry.file == index
        && entry.asks == asks
    {
        return Rc::clone(&entry.marks);
    }
    let mut marks = Marks::new();
    for ask in &asks {
        if let Some(line) = file.find(&ask.needle) {
            // The questions pane keeps all matches. A group on one line opens the first.
            marks
                .entry(line)
                .and_modify(|mark| mark.count += 1)
                .or_insert_with(|| Mark {
                    id: ask.id.clone(),
                    body: ask.body.clone(),
                    count: 1,
                });
        }
    }
    let marks = Rc::new(marks);
    *cached = Some(Entry {
        revision: r.patch_revision,
        file: index,
        asks,
        marks: Rc::clone(&marks),
    });
    marks
}

pub(super) fn card_key(id: &str) -> String {
    format!("review-ask/{id}")
}

pub(super) fn badge(review: &ReviewState, file: usize, mark: &Mark, line: usize) -> El {
    let id = mark.id.clone();
    let revision = review.patch_revision;
    let multiple = mark.count > 1;
    let text = if multiple {
        format!("? {}", mark.count)
    } else {
        "?".into()
    };
    let description = if multiple {
        format!("{} agent questions on this line", mark.count)
    } else {
        "Agent question on this line".into()
    };
    chip(
        &format!("diff-question/{id}"),
        &text,
        false,
        move |s, tx| {
            open(s, tx, revision, file, line, &id);
        },
    )
    .label(description)
    .help(&mark.body)
    .h(18.0)
    .px(5.0)
    .fill(color(theme::SELECTED))
    .hover(color(theme::BORDER))
}

fn open(s: &mut State, tx: &mut Tx, revision: u64, file: usize, line: usize, id: &str) {
    if s.review.patch_revision != revision
        || !s.review.includes_report_line(file, line)
        || s.review.patch_file(file).is_none()
        || !review_questions(s).any(|question| question.id == id)
    {
        return;
    }
    if s.review.file != file {
        s.review.select_file(file, tx);
    }
    s.review.show_agent = true;
    s.review.set_questions_visible(true);
    s.review.highlight = Some(line);
    s.review.reveal(tx);
    s.sync_review_previews();
    let key = card_key(id);
    tx.focus_when_shown(&key, true);
    tx.scroll_into_view_in(QUESTION_LIST, key);
}
