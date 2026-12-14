//! Unified Git diffs, with an index for both stacked and paired display.
use anyhow::{Context, Result, bail, ensure};
use std::{borrow::Cow, ops::Range as ByteRange};
use unicode_segmentation::UnicodeSegmentation;

const MAX_ROWS: usize = 200_000;
const MAX_FILES: usize = 3_000;
const MAX_INLINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hunk,
    Context,
    Added,
    Removed,
    Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetMatch {
    Unique(usize),
    Ambiguous,
    Missing,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    source: Option<Box<str>>,
    marked_whitespace: bool,
    inline: ByteRange<u16>,
}

impl Line {
    fn from_source(kind: Kind, old: Option<u32>, new: Option<u32>, raw: &str) -> Self {
        let text = printable(raw);
        let source = (raw != text).then(|| raw.into());
        Self {
            kind,
            old,
            new,
            text,
            source,
            marked_whitespace: false,
            inline: 0..0,
        }
    }

    pub fn unchanged(old: u32, new: u32, raw: &str) -> Self {
        Self::from_source(Kind::Context, Some(old), Some(new), raw)
    }

    pub fn source_text(&self) -> &str {
        self.source.as_deref().unwrap_or(&self.text)
    }

    /// Map source byte offsets through the display's tab and control-character escapes.
    pub fn display_range(&self, source: ByteRange<usize>) -> Option<ByteRange<usize>> {
        let raw = self.source_text();
        let matched = raw.get(source.clone())?;
        if self.source.is_none() {
            return Some(source);
        }
        let start = display(&raw[..source.start], self.marked_whitespace).len();
        Some(start..start + display(matched, self.marked_whitespace).len())
    }

    fn search_text(&self) -> Cow<'_, str> {
        if self.marked_whitespace {
            Cow::Owned(printable(self.source_text()))
        } else {
            Cow::Borrowed(&self.text)
        }
    }

    fn mark_whitespace(&mut self) {
        if let Some(source) = &self.source {
            self.text = display(source, true);
        } else if self.text.contains('\\') {
            self.source = Some(self.text.as_str().into());
            self.text = display(self.source_text(), true);
        } else {
            return;
        }
        self.marked_whitespace = true;
    }

    pub fn inline_change(&self) -> Option<ByteRange<usize>> {
        let range = usize::from(self.inline.start)..usize::from(self.inline.end);
        (!range.is_empty()).then_some(range)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitRow {
    Full(usize),
    Pair(Option<usize>, Option<usize>),
}

#[derive(Debug, Default)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub status: Status,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
    pub split: Vec<SplitRow>,
    split_row_by_line: Vec<u32>,
    pub hunks: Vec<usize>,
    pub gaps: Vec<Gap>,
    pub longest_line_chars: usize,
    pub binary: bool,
    old_mode: Option<u32>,
    new_mode: Option<u32>,
    pub signature: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    /// Insert the omitted lines immediately before this original patch line.
    pub before: usize,
    pub old_start: u32,
    pub new_start: u32,
    /// The last gap's length is known only after reading the file.
    pub len: Option<u32>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Status {
    Added,
    Deleted,
    Renamed,
    Copied,
    #[default]
    Modified,
}

impl Status {
    pub const fn letter(&self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Modified => "M",
        }
    }
}

fn replacement_spans(before: &str, after: &str, whitespace: bool) -> Option<[ByteRange<u16>; 2]> {
    if before == after || before.len().max(after.len()) > MAX_INLINE_BYTES {
        return None;
    }
    // In ASCII, only CRLF can join multiple bytes into one grapheme.
    // Keep Unicode segmentation for all other cases, including combining marks.
    let simple = |s: &str| s.is_ascii() && !s.contains('\r');
    let (prefix, suffix) = if simple(before) && simple(after) {
        let prefix = before
            .bytes()
            .zip(after.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before[prefix..]
            .bytes()
            .rev()
            .zip(after[prefix..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        (prefix, suffix)
    } else {
        let prefix: usize = before
            .graphemes(true)
            .zip(after.graphemes(true))
            .take_while(|(before, after)| before == after)
            .map(|(before, _)| before.len())
            .sum();
        let suffix: usize = before[prefix..]
            .graphemes(true)
            .rev()
            .zip(after[prefix..].graphemes(true).rev())
            .take_while(|(before, after)| before == after)
            .map(|(before, _)| before.len())
            .sum();
        (prefix, suffix)
    };
    let shared_text = before[..prefix]
        .chars()
        .chain(before[before.len() - suffix..].chars())
        .any(|ch| !ch.is_whitespace());
    (whitespace || shared_text).then(|| {
        let start = prefix as u16;
        [
            start..(before.len() - suffix) as u16,
            start..(after.len() - suffix) as u16,
        ]
    })
}

impl FileDiff {
    /// The hunk header and body that contain this patch line.
    pub fn hunk_at(&self, index: usize) -> Option<ByteRange<usize>> {
        let next = self.hunks.partition_point(|&start| start <= index);
        let start = *self.hunks.get(next.checked_sub(1)?)?;
        let end = self.hunks.get(next).copied().unwrap_or(self.lines.len());
        (index < end).then_some(start..end)
    }

    pub fn mode_change(&self) -> Option<String> {
        let (old, new) = self.old_mode.zip(self.new_mode)?;
        (old != new).then(|| format!("File mode {old:06o} → {new:06o}"))
    }

    pub fn patch_line_at(&self, row: usize, split: bool) -> Option<usize> {
        if split {
            match *self.split.get(row)? {
                SplitRow::Full(index) => Some(index),
                SplitRow::Pair(old, new) => old.or(new),
            }
        } else {
            self.lines.get(row).map(|_| row)
        }
    }

    fn index(&mut self) {
        let mut index = 0;
        while let Some(line) = self.lines.get(index) {
            match line.kind {
                Kind::Added | Kind::Removed => {
                    let start = index;
                    while self
                        .lines
                        .get(index)
                        .is_some_and(|line| line.kind == Kind::Removed)
                    {
                        index += 1;
                    }
                    let middle = index;
                    while self
                        .lines
                        .get(index)
                        .is_some_and(|line| line.kind == Kind::Added)
                    {
                        index += 1;
                    }
                    let removed = middle - start;
                    let added = index - middle;
                    for offset in 0..removed.min(added) {
                        let old = start + offset;
                        let new = middle + offset;
                        let indistinguishable = self.lines[old].text == self.lines[new].text
                            && self.lines[old].source_text() != self.lines[new].source_text();
                        if indistinguishable {
                            self.lines[old].mark_whitespace();
                            self.lines[new].mark_whitespace();
                        }
                        if let Some([old_span, new_span]) = replacement_spans(
                            &self.lines[old].text,
                            &self.lines[new].text,
                            indistinguishable,
                        ) {
                            self.lines[old].inline = old_span;
                            self.lines[new].inline = new_span;
                        }
                    }
                    self.split.extend((0..removed.max(added)).map(|offset| {
                        SplitRow::Pair(
                            (offset < removed).then_some(start + offset),
                            (offset < added).then_some(middle + offset),
                        )
                    }));
                }
                Kind::Context => {
                    self.split.push(SplitRow::Pair(Some(index), Some(index)));
                    index += 1;
                }
                Kind::Note | Kind::Hunk => {
                    self.split.push(SplitRow::Full(index));
                    index += 1;
                }
            }
        }
        self.split_row_by_line.resize(self.lines.len(), 0);
        for (row, display) in self.split.iter().enumerate() {
            match *display {
                SplitRow::Full(index) => self.split_row_by_line[index] = row as u32,
                SplitRow::Pair(old, new) => {
                    for index in [old, new].into_iter().flatten() {
                        self.split_row_by_line[index] = row as u32;
                    }
                }
            }
        }
    }

    pub fn row(&self, index: usize, split: bool) -> usize {
        if split {
            self.split_row_by_line
                .get(index)
                .copied()
                .unwrap_or_default() as usize
        } else {
            index
        }
    }

    pub fn code_line_at(&self, row: usize, split: bool) -> Option<usize> {
        let index = if split {
            match *self.split.get(row)? {
                SplitRow::Pair(old, new) => new.or(old)?,
                SplitRow::Full(_) => return None,
            }
        } else {
            row
        };
        self.lines
            .get(index)
            .filter(|line| !matches!(line.kind, Kind::Hunk | Kind::Note))
            .map(|_| index)
    }

    /// Compare unpadded text first so a repeated fragment can pick an exact changed line.
    pub fn find(&self, needle: &str) -> Option<usize> {
        match self.match_snippet(needle) {
            SnippetMatch::Unique(index) => Some(index),
            SnippetMatch::Ambiguous | SnippetMatch::Missing => None,
        }
    }

    pub fn match_snippet(&self, needle: &str) -> SnippetMatch {
        let needle = needle.trim().replace('\t', "    ");
        if needle.is_empty() {
            return SnippetMatch::Missing;
        }
        let mut best_rank = u8::MAX;
        let mut result = SnippetMatch::Missing;
        for (index, line) in self.lines.iter().enumerate() {
            let kind = match line.kind {
                Kind::Added => 0,
                Kind::Removed => 1,
                Kind::Context => 2,
                Kind::Hunk | Kind::Note => continue,
            };
            let source = line.search_text();
            let rank = if source.trim() == needle {
                kind
            } else if source.contains(&needle) {
                kind + 3
            } else {
                continue;
            };
            if rank < best_rank {
                best_rank = rank;
                result = SnippetMatch::Unique(index);
            } else if rank == best_rank {
                // No subsequent match can outrank two exact additions.
                if rank == 0 {
                    return SnippetMatch::Ambiguous;
                }
                result = SnippetMatch::Ambiguous;
            }
        }
        result
    }
}

#[derive(Debug, Default)]
pub struct Diff {
    pub files: Vec<FileDiff>,
}

impl Diff {
    pub fn parse(patch: &str) -> Result<Self> {
        let mut files: Vec<FileDiff> = Vec::new();
        let mut hunk = None;
        let mut rows = 0;
        let mut file_start = 0;
        let mut offset = 0;
        for chunk in patch.split_inclusive('\n') {
            let line_start = offset;
            offset += chunk.len();
            let raw = chunk.strip_suffix('\n').unwrap_or(chunk);
            if let Some(paths) = raw.strip_prefix("diff --git ") {
                finish(hunk.take())?;
                if let Some(file) = files.last_mut() {
                    file.signature = patch_signature(&patch[file_start..line_start]);
                }
                file_start = line_start;
                ensure!(
                    files.len() < MAX_FILES,
                    "The diff exceeds {MAX_FILES} files."
                );
                files.push(FileDiff {
                    path: header_path(paths)?,
                    ..FileDiff::default()
                });
                continue;
            }
            let Some(file) = files.last_mut() else {
                ensure!(raw.is_empty(), "Expected a Git patch.");
                continue;
            };
            if raw.starts_with("@@ ") {
                finish(hunk.take())?;
                hunk = Some(Hunk::parse(raw)?);
                file.hunks.push(file.lines.len());
                file.lines
                    .push(Line::from_source(Kind::Hunk, None, None, raw));
                rows += 1;
            } else if let Some(current) = &mut hunk {
                if raw.starts_with("\\ No newline at end of file") {
                    file.lines.push(Line {
                        kind: Kind::Note,
                        old: None,
                        new: None,
                        text: "No newline at end of file".into(),
                        source: None,
                        marked_whitespace: false,
                        inline: 0..0,
                    });
                    rows += 1;
                } else if !(current.complete() && raw.is_empty()) {
                    let line = current.line(raw)?;
                    file.added += usize::from(line.kind == Kind::Added);
                    file.removed += usize::from(line.kind == Kind::Removed);
                    file.lines.push(line);
                    rows += 1;
                }
            } else if let Some(path) = raw.strip_prefix("+++ ") {
                if path != "/dev/null" {
                    file.path = patch_path(path)?;
                }
            } else if let Some(path) = raw.strip_prefix("--- ") {
                if file.status == Status::Deleted && path != "/dev/null" {
                    file.path = patch_path(path)?;
                }
            } else if raw.starts_with("new file mode ") {
                file.status = Status::Added;
            } else if raw.starts_with("deleted file mode ") {
                file.status = Status::Deleted;
            } else if let Some(mode) = raw.strip_prefix("old mode ") {
                file.old_mode = git_mode(mode);
            } else if let Some(mode) = raw.strip_prefix("new mode ") {
                file.new_mode = git_mode(mode);
            } else if let Some(path) = raw.strip_prefix("rename from ") {
                file.status = Status::Renamed;
                file.old_path = Some(decode_path(path)?.0);
            } else if let Some(path) = raw.strip_prefix("copy from ") {
                file.status = Status::Copied;
                file.old_path = Some(decode_path(path)?.0);
            } else if let Some(path) = raw
                .strip_prefix("rename to ")
                .or_else(|| raw.strip_prefix("copy to "))
            {
                file.path = decode_path(path)?.0;
            } else if raw.starts_with("Binary files ") || raw == "GIT binary patch" {
                file.binary = true;
            }
            ensure!(rows <= MAX_ROWS, "The diff exceeds {MAX_ROWS} lines.");
        }
        finish(hunk)?;
        if let Some(file) = files.last_mut() {
            file.signature = patch_signature(&patch[file_start..]);
        }
        for file in &mut files {
            file.index();
            file.index_gaps();
            file.longest_line_chars = file
                .lines
                .iter()
                .map(|line| line.text.chars().take(8192).count())
                .max()
                .unwrap_or_default();
        }
        Ok(Self { files })
    }
}

impl FileDiff {
    fn index_gaps(&mut self) {
        if self.hunks.is_empty()
            || self.binary
            || matches!(self.status, Status::Added | Status::Deleted)
        {
            return;
        }
        let (mut old_start, mut new_start) = (1_u32, 1_u32);
        for &before in &self.hunks {
            let header =
                Hunk::parse(self.lines[before].source_text()).expect("a parsed hunk header");
            let len = header.old.first().checked_sub(old_start);
            if let Some(len) = len.filter(|&count| count > 0)
                && header.new.first().checked_sub(new_start) == Some(len)
            {
                self.gaps.push(Gap {
                    before,
                    old_start,
                    new_start,
                    len: Some(len),
                });
            }
            old_start = header.old.after();
            new_start = header.new.after();
        }
        self.gaps.push(Gap {
            before: self.lines.len(),
            old_start,
            new_start,
            len: None,
        });
    }
}

fn patch_signature(patch: &str) -> String {
    let hash = blake3::hash(patch.trim_end_matches('\n').as_bytes()).to_hex();
    hash.as_str()[..32].to_owned()
}

fn printable(value: &str) -> String {
    if value.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return value.to_owned();
    }
    display(value, false)
}

fn display(value: &str, mark_whitespace: bool) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\t' if mark_whitespace => output.push_str("⇥   "),
            '\t' => output.push_str("    "),
            '\\' if mark_whitespace => output.push_str("\\\\"),
            control if hidden_control(control) => output.extend(control.escape_default()),
            other => output.push(other),
        }
    }
    output
}

fn git_mode(value: &str) -> Option<u32> {
    if value.len() != 6 || !value.bytes().all(|digit| (b'0'..=b'7').contains(&digit)) {
        return None;
    }
    u32::from_str_radix(value, 8).ok()
}

fn hidden_control(character: char) -> bool {
    character.is_control() || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub fn escaped_path(value: &str) -> Cow<'_, str> {
    if !value.chars().any(hidden_control) {
        return Cow::Borrowed(value);
    }
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        if hidden_control(character) {
            output.extend(character.escape_default());
        } else {
            output.push(character);
        }
    }
    Cow::Owned(output)
}

fn header_path(paths: &str) -> Result<String> {
    if paths.starts_with('"') {
        let (_, tail) = decode_path(paths)?;
        return patch_path(tail.trim_start());
    }
    // Unquoted Git paths may contain spaces, including the substring " b/".
    let paths = paths
        .strip_prefix("a/")
        .context("Invalid Git file header.")?;
    if let Some(index) = paths.rfind(" \"b/") {
        return patch_path(&paths[index + 1..]);
    }
    let mut candidates = paths.match_indices(" b/");
    let default = candidates.next().context("Invalid Git file header.")?.0;
    let index = std::iter::once(default)
        .chain(candidates.map(|(index, _)| index))
        .find(|&index| paths[..index] == paths[index + 3..])
        .unwrap_or(default);
    Ok(paths[index + 3..].to_owned())
}

fn patch_path(path: &str) -> Result<String> {
    let (path, _) = decode_path(path.split('\t').next().unwrap_or(path))?;
    let (_, name) = path.split_once('/').context("Invalid path in patch.")?;
    ensure!(!name.is_empty(), "Invalid path in patch.");
    Ok(name.to_owned())
}

fn decode_path(path: &str) -> Result<(String, &str)> {
    let Some(quoted) = path.strip_prefix('"') else {
        return Ok((path.to_owned(), ""));
    };
    let mut bytes = Vec::new();
    let mut characters = quoted.bytes().enumerate();
    while let Some((index, byte)) = characters.next() {
        match byte {
            b'"' => {
                return Ok((
                    String::from_utf8_lossy(&bytes).into_owned(),
                    &quoted[index + 1..],
                ));
            }
            b'\\' => {
                let (_, escaped) = characters.next().context("Incomplete path escape.")?;
                bytes.push(match escaped {
                    b'0'..=b'3' => {
                        let (_, middle) = characters.next().context("Incomplete path escape.")?;
                        let (_, last) = characters.next().context("Incomplete path escape.")?;
                        ensure!(
                            (b'0'..=b'7').contains(&middle) && (b'0'..=b'7').contains(&last),
                            "Invalid path escape."
                        );
                        (escaped - b'0') * 64 + (middle - b'0') * 8 + (last - b'0')
                    }
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b'a' => 7,
                    b'b' => 8,
                    b'v' => 11,
                    b'f' => 12,
                    b'"' | b'\\' => escaped,
                    _ => bail!("Invalid path escape."),
                });
            }
            other => bytes.push(other),
        }
    }
    bail!("Unterminated path in patch.")
}

struct Range {
    start: u32,
    remaining: u32,
}

impl Range {
    fn parse(raw: &str) -> Result<Self> {
        let (start, count) = raw.split_once(',').unwrap_or((raw, "1"));
        let start: u32 = start.parse().context("Invalid Git hunk start.")?;
        let remaining = count.parse().context("Invalid Git hunk length.")?;
        ensure!(
            start.checked_add(remaining).is_some(),
            "Git hunk line numbers overflow."
        );
        Ok(Self { start, remaining })
    }

    fn next(&mut self) -> Result<u32> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .context("Git hunk has extra lines.")?;
        let line = self.start;
        self.start += 1;
        Ok(line)
    }

    // At a zero-width edit, Git gives the number of the preceding line.
    fn first(&self) -> u32 {
        self.start.saturating_add(u32::from(self.remaining == 0))
    }

    fn after(&self) -> u32 {
        self.start.saturating_add(self.remaining.max(1))
    }
}

struct Hunk {
    old: Range,
    new: Range,
}

impl Hunk {
    fn parse(raw: &str) -> Result<Self> {
        let (coordinates, _) = raw[3..]
            .split_once(" @@")
            .context("Invalid Git hunk header.")?;
        let (removed, added) = coordinates
            .split_once(' ')
            .context("Invalid Git hunk coordinates.")?;
        Ok(Self {
            old: Range::parse(
                removed
                    .strip_prefix('-')
                    .context("Expected an old hunk range.")?,
            )?,
            new: Range::parse(
                added
                    .strip_prefix('+')
                    .context("Expected a new hunk range.")?,
            )?,
        })
    }

    fn complete(&self) -> bool {
        self.old.remaining == 0 && self.new.remaining == 0
    }

    fn line(&mut self, raw: &str) -> Result<Line> {
        // Git can omit the context prefix on a blank line.
        let raw = if raw.is_empty() { " " } else { raw };
        let (kind, old, new) = match raw.as_bytes().first() {
            Some(b' ') => (
                Kind::Context,
                Some(self.old.next()?),
                Some(self.new.next()?),
            ),
            Some(b'+') => (Kind::Added, None, Some(self.new.next()?)),
            Some(b'-') => (Kind::Removed, Some(self.old.next()?), None),
            _ => bail!("Unexpected line in a Git hunk."),
        };
        Ok(Line::from_source(kind, old, new, &raw[1..]))
    }
}

fn finish(hunk: Option<Hunk>) -> Result<()> {
    ensure!(
        hunk.is_none_or(|hunk| hunk.complete()),
        "The patch ends before a hunk is complete."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_spans_keep_graphemes_whole_and_skip_unrelated_pairs() {
        let patch = concat!(
            "diff --git a/example b/example\n",
            "@@ -1,5 +1,5 @@\n",
            "-    label = e\u{301};\n",
            "+    label = e\u{302};\n",
            " unchanged code\n",
            "-  before\n",
            "+  after\n",
            " unchanged setting\n",
            "-flag=enabled\n",
            "+flag=enabled+new\n",
        );
        let diff = Diff::parse(patch).unwrap();
        let marked: Vec<_> = diff.files[0]
            .lines
            .iter()
            .filter_map(|line| {
                line.inline_change()
                    .map(|range| (line.kind, &line.text[range]))
            })
            .collect();
        assert_eq!(
            marked,
            [
                (Kind::Removed, "e\u{301}"),
                (Kind::Added, "e\u{302}"),
                (Kind::Added, "+new"),
            ]
        );
    }

    #[test]
    fn rename_with_mixed_quoted_paths_retains_both_names() {
        let patch = r#"diff --git a/beige.txt "b/caf\303\251.txt"
similarity index 100%
rename from beige.txt
rename to "caf\303\251.txt"
"#;
        let diff = Diff::parse(patch).unwrap();
        let renamed = &diff.files[0];
        assert_eq!(renamed.status, Status::Renamed);
        assert_eq!(renamed.path, "café.txt");
        assert_eq!(renamed.old_path.as_deref(), Some("beige.txt"));
        assert!(renamed.lines.is_empty());
    }

    #[test]
    fn unequal_replacements_pair_in_order_and_keep_end_of_file_note() {
        let patch = "diff --git a/entry b/entry\n@@ -4,2 +4,3 @@\n-old\n+first\n+\tsecond\n same\n\\ No newline at end of file\n";
        let diff = Diff::parse(patch).unwrap();
        let file = &diff.files[0];
        assert_eq!(
            file.split,
            [
                SplitRow::Full(0),
                SplitRow::Pair(Some(1), Some(2)),
                SplitRow::Pair(None, Some(3)),
                SplitRow::Pair(Some(4), Some(4)),
                SplitRow::Full(5),
            ]
        );
        assert_eq!((file.lines[3].new, file.lines[4].old), (Some(5), Some(5)));
        assert_eq!(file.find("\tsecond"), Some(3));
        assert_eq!(file.lines[5].kind, Kind::Note);
    }

    #[test]
    fn review_snippets_prefer_exact_changes_and_reject_ties() {
        let patch = "diff --git a/f b/f\n@@ -1,3 +1,4 @@\n repeated\n repeated\n-value()\n+value()\n+keep(value())\n";
        let diff = Diff::parse(patch).unwrap();
        let file = &diff.files[0];
        let SnippetMatch::Unique(index) = file.match_snippet("value()") else {
            panic!("Expected one exact added line");
        };
        assert_eq!(file.lines[index].kind, Kind::Added);
        assert_eq!(file.match_snippet("repeated"), SnippetMatch::Ambiguous);
        assert_eq!(file.match_snippet("   "), SnippetMatch::Missing);
    }

    #[test]
    fn accepts_git_hunks_with_an_unprefixed_empty_context_line() {
        for blank in [" ", ""] {
            let patch =
                format!("diff --git a/f b/f\n@@ -1,3 +1,3 @@\n start\n{blank}\n-before\n+after\n");
            let diff = Diff::parse(&patch).unwrap();
            let lines = &diff.files[0].lines;
            assert_eq!(
                (lines[2].old, lines[2].new, lines[2].source_text()),
                (Some(2), Some(2), "")
            );
            assert_eq!(lines[3].old, Some(3));
            assert_eq!(lines[4].new, Some(3));
        }
        assert!(Diff::parse("diff --git a/f b/f\n@@ -0,0 +1 @@\n\n").is_err());
    }

    #[test]
    fn rejects_truncated_and_overfilled_hunks() {
        assert!(Diff::parse("diff --git a/f b/f\n@@ -1,2 +0,0 @@\n-first\n").is_err());
        assert!(Diff::parse("diff --git a/f b/f\n@@ -0,0 +1 @@\n+first\n+extra\n").is_err());
    }

    #[test]
    fn control_characters_are_visible_instead_of_reordering_the_code() {
        assert_eq!(printable("a\u{202e}b\n"), r"a\u{202e}b\n");
        assert_eq!(escaped_path("src/column\tfile"), r"src/column\tfile");
        assert_eq!(escaped_path("src/café"), "src/café");
    }

    #[test]
    #[ignore = "explicit large patch performance check"]
    fn large_patch_round_trip() {
        use std::{fmt::Write, time::Instant};
        let lines = 32_000;
        let mut patch = format!(
            "diff --git a/app.rs b/app.rs\n--- a/app.rs\n+++ b/app.rs\n@@ -1,{lines} +1,{lines} @@\n"
        );
        for (prefix, value) in [('-', "old"), ('+', "new")] {
            for index in 0..lines {
                writeln!(
                    patch,
                    "{prefix}let item_{index} = catalog.get(\"{value}\")?;"
                )
                .unwrap();
            }
        }
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = Instant::now();
            let diff = Diff::parse(&patch).unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let file = &diff.files[0];
            assert_eq!(file.added, lines);
            assert_eq!(file.removed, lines);
            let last = file
                .find("let item_31999 = catalog.get(\"new\")?;")
                .unwrap();
            assert_eq!(file.row(last, true), lines);
            assert!(file.lines[last].inline_change().is_some());
            times.push(elapsed);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "64,000 changed lines · median parse and index {:.2} ms · 7 passes",
            times[3]
        );
    }
}
