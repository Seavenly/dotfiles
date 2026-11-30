use std::{collections::BTreeMap, ops::Range, rc::Rc};

use rune_rex_prototype::review_diff::{Diff, FileDiff};

use super::{Anchor, Detail, LineText, linked_file};
use crate::reports::HunkLink;

pub(super) struct ReportFiles {
    pub(super) primary: Anchor,
    pub(super) paths: Vec<String>,
    pub(super) indices: Vec<usize>,
    pub(super) rail: Rc<[usize]>,
    pub(super) missing: Vec<String>,
    pub(super) show_all: bool,
    pub(super) show_queue: bool,
    pub(super) show_questions: bool,
    whole_files: Vec<String>,
    extra: Vec<Anchor>,
    files: BTreeMap<usize, ReportFile>,
}

#[derive(Default)]
pub(super) struct ReportFile {
    pub(super) first_line: Option<usize>,
    pub(super) hunks: Vec<Range<usize>>,
    pub(super) missing_hunks: usize,
    hunk_lines: BTreeMap<usize, usize>,
}

impl ReportFiles {
    pub(super) fn from_link(
        primary: Anchor,
        related: Vec<String>,
        hunks: Vec<HunkLink>,
        detail: &Detail,
    ) -> Self {
        let mut paths = vec![primary.file().to_owned()];
        let extra: Vec<_> = hunks
            .into_iter()
            .map(|hunk| Anchor::Line {
                file: hunk.file,
                number: Some(hunk.line),
                old: hunk.old,
                line_text: hunk.line_text.map(LineText::Report),
            })
            .collect();
        for path in related
            .iter()
            .map(String::as_str)
            .chain(extra.iter().map(Anchor::file))
        {
            if !paths.iter().any(|existing| existing == path) {
                paths.push(path.to_owned());
            }
        }
        let mut whole_files = related;
        if matches!(primary, Anchor::Line { number: None, .. }) {
            whole_files.push(primary.file().to_owned());
        }
        let mut group = Self {
            primary,
            paths,
            indices: Vec::new(),
            rail: Rc::from([]),
            missing: Vec::new(),
            show_all: false,
            show_queue: false,
            show_questions: false,
            whole_files,
            extra,
            files: BTreeMap::new(),
        };
        if let Detail::Diff(diff) = detail {
            group.resolve(diff);
        }
        group
    }

    pub(super) fn resolve(&mut self, diff: &Diff) {
        self.indices.clear();
        self.missing.clear();
        self.files.clear();
        for path in &self.paths {
            if let Some(index) = linked_file(diff, path) {
                if !self.indices.contains(&index) {
                    self.indices.push(index);
                }
            } else {
                self.missing.push(path.clone());
            }
        }
        let mut rail = self.indices.clone();
        rail.sort_unstable();
        self.rail = rail.into();

        for anchor in std::iter::once(&self.primary).chain(&self.extra) {
            let Some(index) = linked_file(diff, anchor.file()) else {
                continue;
            };
            if self
                .whole_files
                .iter()
                .any(|path| linked_file(diff, path) == Some(index))
            {
                continue;
            }
            let file = &diff.files[index];
            let selected = self.files.entry(index).or_default();
            let resolved = anchor
                .row(file)
                .0
                .and_then(|line| Some((line, file.hunk_at(line)?)));
            if let Some((line, hunk)) = resolved {
                selected.first_line.get_or_insert(line);
                selected.hunk_lines.entry(hunk.start).or_insert(line);
                if !selected.hunks.contains(&hunk) {
                    selected.hunks.push(hunk);
                }
            } else {
                selected.missing_hunks += 1;
            }
        }
        for selection in self.files.values_mut() {
            selection.hunks.sort_unstable_by_key(|hunk| hunk.start);
        }
    }

    pub(super) fn file(&self, index: usize) -> Option<&ReportFile> {
        self.files.get(&index)
    }

    pub(super) fn linked_hunks<'a>(
        &'a self,
        diff: &'a Diff,
    ) -> impl Iterator<Item = (&'a FileDiff, usize)> + 'a {
        self.indices
            .iter()
            .filter_map(|&index| Some((diff.files.get(index)?, self.file(index))))
            .flat_map(|(file, selection)| {
                // A whole-file link has no selection entry. An unresolved hunk
                // has an entry with no matches and contributes no source text.
                let count = selection.map_or(file.hunks.len(), |selected| selected.hunks.len());
                (0..count).map(move |index| {
                    let row = if let Some(selected) = selection {
                        let start = selected.hunks[index].start;
                        selected.hunk_lines.get(&start).copied().unwrap_or(start)
                    } else {
                        file.hunks[index]
                    };
                    (file, row)
                })
            })
    }

    pub(super) fn has_missing_links(&self) -> bool {
        !self.missing.is_empty() || self.files.values().any(|file| file.missing_hunks > 0)
    }

    pub(super) fn narrows(&self, diff: &Diff) -> bool {
        self.indices.len() < diff.files.len()
            || self.files.iter().any(|(&index, selection)| {
                !selection.hunks.is_empty()
                    && diff
                        .files
                        .get(index)
                        .is_some_and(|file| selection.hunks.len() < file.hunks.len())
            })
    }
}

/// Maps virtual rows to stable diff row keys without allocating an entry per row.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct PatchRows {
    len: usize,
    ranges: Option<Rc<[Range<usize>]>>,
}

impl PatchRows {
    pub(super) fn new(file: &FileDiff, split: bool, hunks: Option<&[Range<usize>]>) -> Self {
        let Some(hunks) = hunks.filter(|hunks| !hunks.is_empty()) else {
            return Self {
                len: if split {
                    file.split.len()
                } else {
                    file.lines.len()
                },
                ranges: None,
            };
        };
        let ranges: Rc<[_]> = hunks
            .iter()
            .map(|hunk| file.row(hunk.start, split)..file.row(hunk.end - 1, split) + 1)
            .collect();
        Self {
            len: ranges.iter().map(Range::len).sum(),
            ranges: Some(ranges),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn row(&self, mut index: usize) -> Option<usize> {
        if let Some(ranges) = &self.ranges {
            for range in ranges.as_ref() {
                if index < range.len() {
                    return Some(range.start + index);
                }
                index -= range.len();
            }
            None
        } else {
            (index < self.len).then_some(index)
        }
    }

    pub(super) fn before(&self, row: usize) -> usize {
        self.ranges.as_ref().map_or(row.min(self.len), |ranges| {
            ranges
                .iter()
                .map(|range| row.clamp(range.start, range.end) - range.start)
                .sum()
        })
    }

    pub(super) fn visible(&self, range: Range<usize>) -> Range<usize> {
        if range.is_empty() {
            return 0..0;
        }
        self.row(range.start)
            .zip(
                range
                    .end
                    .min(self.len)
                    .checked_sub(1)
                    .and_then(|end| self.row(end)),
            )
            .map_or(0..0, |(first, last)| first..last + 1)
    }
}
