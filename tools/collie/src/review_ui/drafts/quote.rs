use std::{collections::BTreeMap, ops::Range};

use collie::review_diff::Line;
use rune::TextHighlight;
use serde::{Deserialize, Serialize};

use super::{Anchor, Excerpt};
use crate::{review_ui::ReviewState, theme, ui::color};

pub(super) const MAX_SEGMENTS: usize = 128;
pub(in crate::review_ui) const KEY: &str = "saved-code-quote";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct CodeRange {
    old: bool,
    number: u32,
    bytes: [usize; 2],
    digest: [u8; 16],
}

impl CodeRange {
    pub(super) fn new(old: bool, number: u32, bytes: Range<usize>, text: &str) -> Self {
        Self {
            old,
            number,
            bytes: [bytes.start, bytes.end],
            digest: digest(text),
        }
    }

    fn in_line(&self, line: &Line) -> Option<Range<usize>> {
        let [start, end] = self.bytes;
        let range = start..end;
        (start < end && end <= 8192 && digest(line.text.get(range.clone())?) == self.digest)
            .then_some(range)
    }
}

fn digest(text: &str) -> [u8; 16] {
    let mut fingerprint = [0; 16];
    fingerprint.copy_from_slice(&blake3::hash(text.as_bytes()).as_bytes()[..16]);
    fingerprint
}

type Location = (usize, bool, u32);

#[derive(Default)]
pub(in crate::review_ui) struct CodeQuote {
    ranges: BTreeMap<Location, CodeRange>,
    primary: Option<Location>,
}

impl CodeQuote {
    pub(super) fn capture(review: &ReviewState, anchor: &Anchor) -> Self {
        let Some(Excerpt::Code {
            segments,
            bytes,
            end,
            text,
            ..
        }) = &anchor.excerpt
        else {
            return Self::default();
        };
        let crate::review_ui::Detail::Diff(patch) = &review.detail else {
            return Self::default();
        };
        if segments.values().map(Vec::len).sum::<usize>() > MAX_SEGMENTS {
            return Self::default();
        }
        let primary = patch
            .files
            .iter()
            .position(|file| anchor.matches(file))
            .map(|index| (index, anchor.left, anchor.line));
        if segments.is_empty()
            && end.is_none()
            && !text.ends_with('…')
            && let Some(key) = primary
        {
            let range = CodeRange::new(anchor.left, anchor.line, bytes[0]..bytes[1], text);
            return Self {
                ranges: BTreeMap::from([(key, range)]),
                primary,
            };
        }
        let ranges = patch
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| Some((index, segments.get(&file.path)?)))
            .flat_map(|(index, ranges)| {
                ranges
                    .iter()
                    .cloned()
                    .map(move |range| ((index, range.old, range.number), range))
            })
            .collect();
        Self { ranges, primary }
    }

    pub(in crate::review_ui) fn reset(&mut self) -> bool {
        self.primary = None;
        if self.ranges.is_empty() {
            return false;
        }
        self.ranges.clear();
        true
    }

    fn primary_range(&self, file: usize, line: &Line) -> Option<(Location, Range<usize>)> {
        let key @ (index, old, number) = self.primary?;
        let actual = if old { line.old } else { line.new };
        if file != index || actual != Some(number) {
            return None;
        }
        Some((key, self.ranges.get(&key)?.in_line(line)?))
    }

    pub(in crate::review_ui) fn primary_in(&self, file: usize, line: &Line) -> bool {
        self.primary_range(file, line).is_some()
    }

    fn locate(
        &self,
        file: usize,
        line: &Line,
        old: bool,
        both: bool,
    ) -> Option<(Location, Range<usize>)> {
        if self.ranges.is_empty() {
            return None;
        }
        let find = |old| {
            let number = if old { line.old? } else { line.new? };
            let key = (file, old, number);
            Some((key, self.ranges.get(&key)?.in_line(line)?))
        };
        find(old).or_else(|| both.then(|| find(!old)).flatten())
    }

    pub(in crate::review_ui) fn range_on(
        &self,
        file: usize,
        line: &Line,
        old: bool,
        both: bool,
    ) -> Option<Range<usize>> {
        self.locate(file, line, old, both).map(|(_, range)| range)
    }

    pub(in crate::review_ui) fn paint(
        &self,
        file: usize,
        line: &Line,
        old: bool,
        both: bool,
    ) -> Option<TextHighlight> {
        // A stacked context row may represent both sides. Prefer the quote's jump target.
        let (key, range) = if both {
            self.primary_range(file, line)
                .or_else(|| self.locate(file, line, old, true))?
        } else {
            self.locate(file, line, old, false)?
        };
        let mark = TextHighlight::new(range, color(theme::LINK).alpha(0.33))
            .pad(0.0)
            .radius(1.0);
        Some(if Some(key) == self.primary {
            mark.key(KEY)
        } else {
            mark
        })
    }
}

#[cfg(test)]
mod tests {
    use super::CodeRange;
    use collie::review_diff::Line;

    #[test]
    fn restored_range_checks_the_displayed_text_and_byte_boundaries() {
        let selected = CodeRange::new(false, 9, 2..7, "café");
        let unchanged = Line::unchanged(8, 9, "//café()");
        assert_eq!(selected.in_line(&unchanged), Some(2..7));
        let revised = Line::unchanged(8, 9, "//cafe()");
        assert_eq!(selected.in_line(&revised), None);
        let inside_codepoint = CodeRange::new(false, 9, 6..7, "é");
        assert_eq!(inside_codepoint.in_line(&unchanged), None);
    }
}
