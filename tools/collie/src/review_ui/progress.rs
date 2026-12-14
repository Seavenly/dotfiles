use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use collie::review_diff::Diff;
use rune::Tx;
use serde::{Deserialize, Serialize};

use crate::{
    State,
    command_ui::{CommandView, navigation},
};

use super::Detail;

const MAX_PULLS: usize = 24;
const MAX_FILES: usize = 8_192;

#[derive(Default)]
pub(super) struct Cache(RefCell<Option<Projection>>);

struct Projection {
    revision: (u64, u64),
    unviewed: Rc<[usize]>,
}

fn unviewed(s: &State, diff: &Diff) -> Option<Rc<[usize]>> {
    let marks = current(s)?;
    let revision = (s.review.patch_revision, s.review.viewed_revision);
    let mut cached = s.review.file_progress.0.borrow_mut();
    if let Some(plan) = &*cached
        && plan.revision == revision
    {
        return Some(Rc::clone(&plan.unviewed));
    }
    let unviewed: Rc<[_]> = diff
        .files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| (!marks.contains(&file.signature)).then_some(index))
        .collect();
    *cached = Some(Projection {
        revision,
        unviewed: Rc::clone(&unviewed),
    });
    Some(unviewed)
}

fn unviewed_in_scope(s: &State, diff: &Diff) -> Option<Rc<[usize]>> {
    let unviewed = unviewed(s, diff);
    match (s.review.scoped_file_rail(), unviewed) {
        (None, files) => files,
        (Some(linked), None) => Some(Rc::clone(linked)),
        (Some(linked), Some(unviewed)) => Some(
            linked
                .iter()
                .copied()
                .filter(|index| unviewed.binary_search(index).is_ok())
                .collect::<Vec<_>>()
                .into(),
        ),
    }
}

pub(super) fn file_count(s: &State, diff: &Diff) -> usize {
    s.review
        .scoped_file_rail()
        .map_or(diff.files.len(), |files| files.len())
}

pub(super) fn viewed_count(s: &State, diff: &Diff) -> usize {
    unviewed_in_scope(s, diff).map_or(0, |files| file_count(s, diff) - files.len())
}

pub(super) struct FileRows {
    total: usize,
    filtered: Option<Rc<[usize]>>,
    open: Option<(usize, usize)>,
}

impl FileRows {
    pub(super) fn new(s: &State, diff: &Diff) -> Self {
        let filtered = if s.review.unviewed_only {
            unviewed_in_scope(s, diff)
        } else {
            s.review.scoped_file_rail().map(Rc::clone)
        };
        // Keep an explicitly opened viewed file in the rail, in patch order.
        let index = s.review.file;
        let open = filtered
            .as_ref()
            .filter(|_| index < diff.files.len())
            .and_then(|files| files.binary_search(&index).err())
            .map(|position| (position, index));
        Self {
            total: diff.files.len(),
            filtered,
            open,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.filtered.as_ref().map_or(self.total, |files| {
            files.len() + usize::from(self.open.is_some())
        })
    }

    pub(super) fn filter_key(&self) -> (bool, Option<usize>) {
        (self.filtered.is_some(), self.open.map(|(_, index)| index))
    }

    pub(super) fn index(&self, row: usize) -> usize {
        let Some(files) = &self.filtered else {
            return row;
        };
        if let Some((position, index)) = self.open {
            if row == position {
                return index;
            }
            return files[row - usize::from(row > position)];
        }
        files[row]
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Viewed(Vec<Pull>);

#[derive(Serialize, Deserialize)]
struct Pull {
    key: String,
    files: BTreeSet<String>,
}

impl Viewed {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn files(&self, key: &str) -> Option<&BTreeSet<String>> {
        self.0
            .iter()
            .find(|pull| pull.key == key)
            .map(|pull| &pull.files)
    }

    pub(crate) fn set(&mut self, key: &str, signature: &str, value: bool) {
        let mut pull = self.0.iter().position(|pull| pull.key == key).map_or_else(
            || Pull {
                key: key.into(),
                files: BTreeSet::new(),
            },
            |index| self.0.remove(index),
        );
        if value {
            if pull.files.len() >= MAX_FILES && !pull.files.contains(signature) {
                pull.files.pop_first();
            }
            pull.files.insert(signature.into());
        } else {
            pull.files.remove(signature);
        }
        if !pull.files.is_empty() {
            self.0.insert(0, pull);
        }
        let mut remaining = MAX_FILES;
        let mut keep = 0;
        for pull in self.0.iter().take(MAX_PULLS) {
            if pull.files.len() > remaining {
                break;
            }
            remaining -= pull.files.len();
            keep += 1;
        }
        self.0.truncate(keep);
    }
}

pub(super) fn current(s: &State) -> Option<&BTreeSet<String>> {
    s.review
        .selection_key()
        .and_then(|key| s.command.viewed_review_files(&s.review.hosted_key(key)))
}

pub(super) fn toggle(s: &mut State, index: usize) -> bool {
    let (Some(pr), Detail::Diff(diff)) = (s.review.selection_key(), &s.review.detail) else {
        return false;
    };
    let Some(file) = diff.files.get(index).filter(|_| !s.review.pending) else {
        return false;
    };
    let signature = file.signature.clone();
    let viewed = current(s).is_none_or(|files| !files.contains(&signature));
    let key = s.review.hosted_key(pr).into_owned();
    CommandView::mark_review_file(s, key, signature, viewed);
    s.review.viewed_revision = s.review.viewed_revision.wrapping_add(1);
    true
}

pub(super) fn next_unviewed(s: &mut State, tx: &mut Tx) -> bool {
    let (Some(_), Detail::Diff(diff)) = (s.review.selection_key(), &s.review.detail) else {
        return false;
    };
    if s.review.pending || diff.files.is_empty() {
        return false;
    }
    let total = diff.files.len();
    let selected = s.review.file.min(total - 1);
    let next = unviewed_in_scope(s, diff).map_or_else(
        || Some((selected + 1) % total),
        |files| {
            files
                .get(files.partition_point(|&index| index <= selected))
                .or_else(|| files.first())
                .copied()
        },
    );
    match next {
        Some(index) if index != selected => {
            s.review.set_file(index, tx);
            let focus = if !s.review.has_continuous_files()
                && s.review.file().is_some_and(|file| file.lines.is_empty())
            {
                "diff-mark-viewed"
            } else {
                s.review.patch_keyboard_target()
            };
            tx.focus_when_shown(focus, true);
        }
        Some(_) => navigation::set_feedback(s, "This is the remaining unviewed file".into(), tx),
        None => navigation::set_feedback(s, "All files viewed".into(), tx),
    }
    true
}
