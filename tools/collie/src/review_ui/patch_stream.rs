use std::{cell::RefCell, ops::Range, rc::Rc};

use collie::review_diff::Diff;

use super::{
    ReviewState,
    report_scope::{DisplayRow, PatchRows},
};

#[derive(Default)]
pub(super) struct Cache(RefCell<Option<Entry>>);

struct Entry {
    revision: (u64, u64, bool),
    scope: Option<Rc<[usize]>>,
    stream: Rc<Stream>,
}

pub(super) struct Stream {
    files: Vec<FileRows>,
    len: usize,
    pub longest: usize,
}

pub(super) struct Viewport {
    pub(super) stream: Rc<Stream>,
    pub(super) rows: Range<usize>,
    pub(super) split: bool,
    pub(super) revision: (u64, u64),
}

impl Viewport {
    pub(super) fn selection_visible(&self, review: &ReviewState) -> bool {
        if self.revision != (review.patch_revision, review.gaps.revision()) {
            return false;
        }
        let Some((offset, rows)) = self.stream.file_section(review.file) else {
            return false;
        };
        let position = if let Some((file, line)) = review.file().zip(review.highlight) {
            let row = file.row(line, self.split);
            let position = rows.before(row);
            (rows.row(position) == Some(row)).then_some(position)
        } else {
            review.context_position(rows)
        };
        position.is_some_and(|position| self.rows.contains(&(offset + position)))
    }
}

struct FileRows {
    file: usize,
    header: usize,
    rows: PatchRows,
}

impl Stream {
    fn new(r: &ReviewState, diff: &Diff, scope: Option<&[usize]>) -> Self {
        let mut files = Vec::new();
        let mut len = 0;
        let mut longest = 0;
        let count = scope.map_or(diff.files.len(), <[usize]>::len);
        for position in 0..count {
            let file = scope.map_or(position, |indices| indices[position]);
            let patch = &diff.files[file];
            let rows = r.file_patch_rows(file, patch);
            let header = len;
            len += rows.len() + 1;
            longest = longest
                .max(patch.longest_line_chars)
                .max(r.gaps.longest(file));
            files.push(FileRows { file, header, rows });
        }
        Self {
            files,
            len,
            longest,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn file_count(&self) -> usize {
        self.files.len()
    }

    pub(super) fn last_section_len(&self) -> usize {
        self.files.last().map_or(0, |file| self.len - file.header)
    }

    fn section(&self, row: usize) -> Option<&FileRows> {
        let index = self.files.partition_point(|file| file.header <= row);
        self.files.get(index.checked_sub(1)?)
    }

    /// The section header has no underlying diff row.
    pub(super) fn row(&self, index: usize) -> Option<(usize, Option<DisplayRow>)> {
        if index >= self.len {
            return None;
        }
        let section = self.section(index)?;
        let row = index
            .checked_sub(section.header + 1)
            .and_then(|row| section.rows.display(row));
        Some((section.file, row))
    }

    pub(super) fn visible(&self, range: Range<usize>) -> Option<(usize, Range<usize>)> {
        let section = self.section(range.start)?;
        Some((section.file, Self::visible_in(section, range)))
    }

    pub(super) fn file_section(&self, file: usize) -> Option<(usize, &PatchRows)> {
        let index = self
            .files
            .binary_search_by_key(&file, |section| section.file)
            .ok()?;
        let section = &self.files[index];
        Some((section.header + 1, &section.rows))
    }

    pub(super) fn visible_file(&self, file: usize, range: Range<usize>) -> Option<Range<usize>> {
        let index = self
            .files
            .binary_search_by_key(&file, |rows| rows.file)
            .ok()?;
        let section = &self.files[index];
        let next = self
            .files
            .get(index + 1)
            .map_or(self.len, |rows| rows.header);
        (range.start < next && section.header < range.end).then(|| Self::visible_in(section, range))
    }

    fn visible_in(section: &FileRows, range: Range<usize>) -> Range<usize> {
        let start = section.header + 1;
        let local = range.start.saturating_sub(start)..range.end.saturating_sub(start);
        section.rows.visible(local)
    }
}

pub(super) fn current(r: &ReviewState, diff: &Diff) -> Rc<Stream> {
    let revision = (r.patch_revision, r.gaps.revision(), r.split());
    let scope = r.patch_file_scope();
    let mut cache = r.patch_stream.0.borrow_mut();
    if let Some(entry) = cache.as_ref()
        && entry.revision == revision
        && match (&entry.scope, scope) {
            (None, None) => true,
            (Some(before), Some(now)) => Rc::ptr_eq(before, now),
            _ => false,
        }
    {
        return Rc::clone(&entry.stream);
    }
    let stream = Rc::new(Stream::new(r, diff, scope.map(|files| files.as_ref())));
    *cache = Some(Entry {
        revision,
        scope: scope.cloned(),
        stream: Rc::clone(&stream),
    });
    stream
}
