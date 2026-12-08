use std::{collections::BTreeMap, ops::Range, rc::Rc};

use collie::review_diff::{Diff, FileDiff};

use super::{Anchor, Detail, LineText, linked_file};
use crate::reports::HunkLink;

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) struct Bookmark {
    pub(super) target: collie::backend::Target,
    pub(super) id: String,
    pub(super) fragment: String,
    pub(super) show_all: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) return_to: Option<crate::reports::PatchReturn>,
}

impl Bookmark {
    pub(super) fn capture(s: &crate::State) -> Option<Self> {
        let review = &s.review;
        let binding = review.report_origin.as_ref()?;
        let group = review.report_files.as_ref()?;
        Some(Self {
            target: binding.target.clone(),
            id: binding.id.clone(),
            fragment: group.fragment.clone()?,
            show_all: group.show_all,
            #[cfg(collie_webview)]
            return_to: s.html.patch_return().cloned(),
            #[cfg(not(collie_webview))]
            return_to: None,
        })
    }

    #[cfg(any(collie_webview, test))]
    pub(super) fn group(self, patch: &crate::reports::Patch, detail: &Detail) -> Option<ReportFiles> {
        let link = crate::reports::PatchLink::parse(&self.fragment)?;
        if &link.patch != patch {
            return None;
        }
        let mut group = ReportFiles::from_link(
            Anchor::Line {
                file: link.file,
                number: link.line,
                old: link.old,
                line_text: link.line_text.map(LineText::Report),
            },
            link.also,
            link.hunks,
            detail,
        );
        group.fragment = Some(self.fragment);
        group.show_all = self.show_all;
        Some(group)
    }
}

#[cfg(test)]
mod tests {
    use super::{Bookmark, Detail, Diff};
    use crate::reports::Patch;
    use collie::worktree::{DiffScope, ReportPatch};
    use std::sync::Arc;

    #[test]
    fn saved_report_patch_keeps_its_source_workspace_and_subpage() {
        let record = serde_json::json!({
            "target": {"session": "session", "block": "block"},
            "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "fragment": "collie-review?pr=org/repo%2342&file=reviewed&line=20",
            "show_all": false,
            "return_to": {
                "workspace": "command",
                "page": "appendix/route%20notes.html",
                "section": "parser-%C3%A9"
            }
        });
        let saved: Bookmark = serde_json::from_value(record.clone()).unwrap();
        assert_eq!(serde_json::to_value(saved).unwrap(), record);
    }

    #[test]
    fn saved_report_scope_resolves_paths_and_hunks_on_the_same_pull() {
        let detail = Detail::Diff(Arc::new(
            Diff::parse(concat!(
                "diff --git a/unrelated b/unrelated\n@@ -1 +1 @@\n-before\n+after\n",
                "diff --git a/reviewed b/reviewed\n@@ -1 +1 @@\n-before\n+first\n",
                "@@ -20 +20 @@\n-before\n+selected\n",
                "diff --git a/companion b/companion\n@@ -1 +1 @@\n-before\n+after\n",
            )).unwrap(),
        ));
        let saved: Bookmark = serde_json::from_str(r#"{
            "target":{"session":"session","block":"block"},
            "id":"test-report",
            "fragment":"collie-review?pr=org/repo%2342&file=reviewed&line=20&also=companion",
            "show_all":false
        }"#).unwrap();
        let pull = Patch::Pull("org/repo#42".into());
        assert!(saved.clone().group(&Patch::Pull("org/repo#43".into()), &detail).is_none());
        let expanded = Bookmark { show_all: true, ..saved.clone() };
        assert!(expanded.group(&pull, &detail).unwrap().show_all);
        let group = saved.group(&pull, &detail).unwrap();
        assert_eq!(group.indices, [1, 2]);
        assert_eq!(group.file(1).unwrap().hunks.len(), 1);
        let Detail::Diff(diff) = &detail else { unreachable!() };
        assert_eq!(diff.files[1].lines[group.file(1).unwrap().first_line.unwrap()].new, Some(20));
        assert!(group.file(2).is_none());
        assert!(!group.show_all);
    }

    #[test]
    fn saved_worktree_scope_requires_the_same_checkout_and_git_scope() {
        let saved: Bookmark = serde_json::from_str(r#"{
            "target":{"session":"session","block":"block"},
            "id":"test-report",
            "fragment":"collie-review?root=%2Fcheckout&scope=staged&file=reviewed&line=20&also=companion",
            "show_all":false
        }"#).unwrap();
        let scope = DiffScope::ReportFiles {
            paths: vec!["reviewed".into(), "companion".into()],
            patch: ReportPatch::Staged,
        };
        let other_checkout = Patch::Worktree { root: "/other".into(), scope: scope.clone() };
        let other_scope = Patch::Worktree {
            root: "/checkout".into(),
            scope: DiffScope::ReportFiles {
                paths: vec!["reviewed".into(), "companion".into()],
                patch: ReportPatch::Unstaged,
            },
        };
        let expected = Patch::Worktree { root: "/checkout".into(), scope };
        assert!(saved.clone().group(&other_checkout, &Detail::Overview).is_none());
        assert!(saved.clone().group(&other_scope, &Detail::Overview).is_none());
        let restored = saved.group(&expected, &Detail::Overview).unwrap();
        assert_eq!(restored.paths, ["reviewed", "companion"]);
        assert!(!restored.show_all);
    }
}

pub(super) struct HunkFocus {
    pub(super) files: Rc<[usize]>,
    pub(super) hunk: Range<usize>,
}

pub(super) struct ReportFiles {
    pub(super) fragment: Option<String>,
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
            fragment: None,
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
        if self.first_available().is_some() {
            // Keep whole files and resolved hunks in the finding. If every
            // linked hunk is unavailable, the file views are still a fallback.
            self.indices.retain(|index| {
                self.files
                    .get(index)
                    .is_none_or(|file| file.first_line.is_some())
            });
        }
        let mut rail = self.indices.clone();
        rail.sort_unstable();
        self.rail = rail.into();
    }

    pub(super) fn file(&self, index: usize) -> Option<&ReportFile> {
        self.files.get(&index)
    }

    pub(super) fn first_available(&self) -> Option<(usize, Option<usize>)> {
        self.indices
            .iter()
            .find_map(|&index| match self.file(index) {
                Some(file) => file.first_line.map(|line| (index, Some(line))),
                None => Some((index, None)),
            })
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
        !self.missing.is_empty() || self.missing_hunks() > 0
    }

    pub(super) fn missing_hunks(&self) -> usize {
        self.files.values().map(|file| file.missing_hunks).sum()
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
    gaps: Rc<[PlacedGap]>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct PlacedGap {
    patch: usize,
    start: usize,
    end: usize,
    rows: super::context_gaps::Rows,
}

#[derive(Clone, Copy)]
pub(super) enum DisplayRow {
    Patch(usize),
    Gap(usize),
    Context {
        gap: usize,
        tail: bool,
        offset: usize,
    },
}

impl PatchRows {
    pub(super) fn new(
        file: &FileDiff,
        split: bool,
        hunks: Option<&[Range<usize>]>,
        gaps: impl IntoIterator<Item = super::context_gaps::Rows>,
    ) -> Self {
        let Some(hunks) = hunks.filter(|hunks| !hunks.is_empty()) else {
            let count = if split {
                file.split.len()
            } else {
                file.lines.len()
            };
            let mut added = 0;
            let gaps = gaps
                .into_iter()
                .filter_map(|rows| {
                    let before = file.gaps[rows.gap].before;
                    let patch = if before == file.lines.len() {
                        count
                    } else {
                        file.row(before, split)
                    };
                    let start = patch + added;
                    let size = rows.front + rows.back + usize::from(rows.hidden != Some(0));
                    added += size;
                    (size > 0).then_some(PlacedGap {
                        patch,
                        start,
                        end: start + size,
                        rows,
                    })
                })
                .collect();
            return Self {
                len: count + added,
                ranges: None,
                gaps,
            };
        };
        let ranges: Rc<[_]> = hunks
            .iter()
            .map(|hunk| file.row(hunk.start, split)..file.row(hunk.end - 1, split) + 1)
            .collect();
        Self {
            len: ranges.iter().map(Range::len).sum(),
            ranges: Some(ranges),
            gaps: Rc::from([]),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn row(&self, index: usize) -> Option<usize> {
        match self.display(index)? {
            DisplayRow::Patch(row) => Some(row),
            _ => None,
        }
    }

    pub(super) fn display(&self, mut index: usize) -> Option<DisplayRow> {
        if index >= self.len {
            return None;
        }
        if let Some(ranges) = &self.ranges {
            for range in ranges.as_ref() {
                if index < range.len() {
                    return Some(DisplayRow::Patch(range.start + index));
                }
                index -= range.len();
            }
            return None;
        }
        let next = self.gaps.partition_point(|gap| gap.start <= index);
        let Some(gap) = next.checked_sub(1).and_then(|i| self.gaps.get(i)) else {
            return Some(DisplayRow::Patch(index));
        };
        if index >= gap.end {
            return Some(DisplayRow::Patch(index - (gap.end - gap.patch)));
        }
        let mut offset = index - gap.start;
        if offset < gap.rows.front {
            return Some(DisplayRow::Context {
                gap: gap.rows.gap,
                tail: false,
                offset,
            });
        }
        offset -= gap.rows.front;
        if gap.rows.hidden != Some(0) {
            if offset == 0 {
                return Some(DisplayRow::Gap(gap.rows.gap));
            }
            offset -= 1;
        }
        Some(DisplayRow::Context {
            gap: gap.rows.gap,
            tail: true,
            offset,
        })
    }

    pub(super) fn context_position(
        &self,
        index: usize,
        tail: bool,
        offset: usize,
    ) -> Option<usize> {
        let position = self
            .gaps
            .binary_search_by_key(&index, |gap| gap.rows.gap)
            .ok()?;
        let gap = &self.gaps[position];
        if tail {
            (offset < gap.rows.back).then_some(
                gap.start + gap.rows.front + usize::from(gap.rows.hidden != Some(0)) + offset,
            )
        } else {
            (offset < gap.rows.front).then_some(gap.start + offset)
        }
    }

    pub(super) fn before(&self, row: usize) -> usize {
        let next = self.gaps.partition_point(|gap| gap.patch <= row);
        let displacement = next
            .checked_sub(1)
            .map_or(0, |i| self.gaps[i].end - self.gaps[i].patch);
        self.ranges
            .as_ref()
            .map_or((row + displacement).min(self.len), |ranges| {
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
        let visible = range.start..range.end.min(self.len);
        let first = visible.clone().find_map(|i| self.row(i));
        let last = visible.rev().find_map(|i| self.row(i));
        first.zip(last).map_or_else(
            || {
                let next = self.gaps.partition_point(|gap| gap.start <= range.start);
                next.checked_sub(1)
                    .and_then(|i| self.gaps.get(i))
                    .map_or(0..0, |gap| gap.patch.saturating_sub(1)..gap.patch)
            },
            |(first, last)| first..last + 1,
        )
    }
}
