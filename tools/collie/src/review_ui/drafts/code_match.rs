use collie::review_diff::{Diff, FileDiff, Kind, Line, Status};

use super::Anchor;

pub(super) type Digest = [u8; 32];

fn line_digest(line: &Line) -> Option<Digest> {
    let source = line.source_text().trim_end();
    source
        .chars()
        .any(char::is_alphanumeric)
        .then(|| *blake3::hash(source.as_bytes()).as_bytes())
}

fn hunk_digest(file: &FileDiff, row: usize) -> Option<Digest> {
    let hunk = file.hunk_at(row)?;
    let mut changed = file.lines[hunk]
        .iter()
        .filter_map(|line| {
            let side = match line.kind {
                Kind::Added => b'+',
                Kind::Removed => b'-',
                _ => return None,
            };
            Some((side, line.source_text().as_bytes()))
        })
        .peekable();
    changed.peek()?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"review-draft-hunk-v1");
    for (side, source) in changed {
        hash.update(&[side]);
        hash.update(&(source.len() as u64).to_le_bytes());
        hash.update(source);
    }
    Some(*hash.finalize().as_bytes())
}

pub(super) fn digest(file: &FileDiff, row: usize, hunk: bool) -> Option<Digest> {
    if hunk {
        hunk_digest(file, row)
    } else {
        line_digest(file.lines.get(row)?)
    }
}

pub(super) fn exact(patch: &Diff, anchor: &Anchor) -> Option<(usize, usize)> {
    patch.files.iter().enumerate().find_map(|(index, file)| {
        if !anchor.matches(file) {
            return None;
        }
        let line = file.lines.iter().position(|line| {
            (if anchor.left { line.old } else { line.new }) == Some(anchor.line)
        })?;
        Some((
            index,
            if anchor.hunk {
                file.hunk_at(line)?.start
            } else {
                line
            },
        ))
    })
}

pub(super) fn relocated(patch: &Diff, anchor: &Anchor, expected: Digest) -> Option<(usize, usize)> {
    let mut candidates = patch
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| {
            file.path == anchor.path
                || (file.status == Status::Renamed
                    && file.old_path.as_deref() == Some(anchor.path.as_str()))
        })
        .flat_map(|(file, diff)| {
            let rows = (!anchor.hunk).then(|| {
                diff.lines
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, line)| {
                        let number = if anchor.left { line.old } else { line.new };
                        (number.is_some() && line_digest(line) == Some(expected)).then_some(index)
                    })
            });
            let hunks = anchor.hunk.then(|| {
                diff.hunks
                    .iter()
                    .copied()
                    .filter(move |row| hunk_digest(diff, *row) == Some(expected))
            });
            rows.into_iter()
                .flatten()
                .chain(hunks.into_iter().flatten())
                .map(move |row| (file, row))
        });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor() -> Anchor {
        Anchor {
            pr: "owner/repo#1".into(),
            signature: "earlier".into(),
            path: "old.rs".into(),
            left: false,
            line: 4,
            hunk: false,
            excerpt: None,
        }
    }

    #[test]
    fn a_moved_line_can_follow_a_rename_but_not_a_copy() {
        let patch = "diff --git a/old.rs b/new.rs\nrename from old.rs\nrename to new.rs\n\
                     @@ -8 +12 @@\n-previous value\n+unique value\n";
        let renamed = Diff::parse(patch).unwrap();
        let expected = line_digest(&renamed.files[0].lines[2]).unwrap();
        let anchor = anchor();
        assert_eq!(relocated(&renamed, &anchor, expected), Some((0, 2)));
        let copied = Diff::parse(&patch.replace("rename", "copy")).unwrap();
        assert_eq!(relocated(&copied, &anchor, expected), None);
    }

    #[test]
    fn competing_matches_and_the_wrong_side_are_ignored() {
        let patch = Diff::parse(
            "diff --git a/old.rs b/old.rs\n@@ -8 +12,2 @@\n\
                                 -old-only text\n+duplicated text\n+duplicated text\n",
        )
        .unwrap();
        let file = &patch.files[0];
        let anchor = anchor();
        assert_eq!(
            relocated(&patch, &anchor, line_digest(&file.lines[1]).unwrap()),
            None
        );
        assert_eq!(
            relocated(&patch, &anchor, line_digest(&file.lines[2]).unwrap()),
            None
        );
        assert_eq!(
            relocated(
                &patch,
                &Anchor {
                    left: true,
                    ..anchor
                },
                line_digest(&file.lines[1]).unwrap()
            ),
            Some((0, 1))
        );
    }

    #[test]
    fn a_hunk_matches_the_same_ordered_edits_across_context_and_position_changes() {
        let initial =
            Diff::parse("diff --git a/old.rs b/old.rs\n@@ -1 +1 @@\n-old\n+new\n").unwrap();
        let expected = hunk_digest(&initial.files[0], 0).unwrap();
        let anchor = Anchor {
            hunk: true,
            ..anchor()
        };
        let shifted = "diff --git a/old.rs b/old.rs\n@@ -16,2 +12,2 @@\n context\n-old\n+new\n";
        assert_eq!(
            relocated(&Diff::parse(shifted).unwrap(), &anchor, expected),
            Some((0, 0))
        );
        let duplicate = format!("{shifted}@@ -40 +40 @@\n-old\n+new\n");
        assert_eq!(
            relocated(&Diff::parse(&duplicate).unwrap(), &anchor, expected),
            None
        );
        let changed = shifted.replace("+new", "+different");
        assert_eq!(
            relocated(&Diff::parse(&changed).unwrap(), &anchor, expected),
            None
        );
    }
}
