use std::collections::VecDeque;

use collie::{
    backend::Target,
    review::PinnedRange,
    review_diff::{Line, escaped_path},
    worktree::DiffScope,
};
use rune::Tx;
use serde::{Deserialize, Serialize};

use super::{Detail, LineMatch, PatchContext, ReviewState, Selection, match_line};

const RECENT_LIMIT: usize = 64;

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Bookmark {
    pub(super) key: String,
    pub(super) native: bool,
    pub(super) position: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pinned: Option<PinnedRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report: Option<crate::reports::Bookmark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report_scope: Option<super::report_scope::Bookmark>,
    #[serde(flatten)]
    pub(super) companions: Companions,
}

impl Bookmark {
    pub(super) fn capture(s: &crate::State) -> Option<Self> {
        let review = &s.review;
        let native = matches!(review.detail, Detail::Diff(_));
        if let Some(entry) = review.worktree()
            && let Some(range) = &entry.pinned_range
        {
            return Some(Self {
                key: review.hosted_key(&entry.slug).into_owned(),
                native,
                position: Position::capture(review),
                pinned: Some(range.clone()),
                report: None,
                report_scope: None,
                companions: if native {
                    Companions::default()
                } else {
                    Companions::capture(review)
                },
            });
        }
        Some(Self {
            key: review.hosted_key(review.selection_key()?).into_owned(),
            native,
            position: Position::capture(review),
            pinned: None,
            report: None,
            report_scope: native.then(|| super::report_scope::Bookmark::capture(s)).flatten(),
            companions: Companions::capture(review),
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct ReviewPositions(VecDeque<SavedPosition>);

#[derive(Deserialize, Serialize)]
struct SavedPosition {
    key: String,
    position: Position,
}

impl ReviewPositions {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn patch_position(bookmark: &Bookmark) -> Option<&Position> {
        if bookmark.native && bookmark.pinned.is_none() {
            bookmark.position.as_ref()
        } else {
            None
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<&Position> {
        self.0
            .iter()
            .find(|entry| entry.key == key)
            .map(|entry| &entry.position)
    }

    pub(crate) fn needs_update(&self, bookmark: &Bookmark) -> bool {
        Self::patch_position(bookmark)
            .is_some_and(|position| self.get(&bookmark.key) != Some(position))
    }

    pub(crate) fn remember(&mut self, bookmark: &Bookmark) {
        if let Some(position) = Self::patch_position(bookmark) {
            self.0.retain(|entry| entry.key != bookmark.key);
            self.0.push_front(SavedPosition {
                key: bookmark.key.clone(),
                position: position.clone(),
            });
            self.0.truncate(RECENT_LIMIT);
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct GitPatch {
    target: Target,
    pub(super) root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) owner: Option<String>,
    pub(super) scope: DiffScope,
    pub(super) context: PatchContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) range: Option<PinnedRange>,
}

impl GitPatch {
    pub(crate) fn server(&self) -> &str {
        crate::server_id::server_of(&self.target.session)
    }

    pub(crate) fn capture(review: &ReviewState) -> Option<Self> {
        let Selection::Local {
            target,
            root,
            scope,
        } = review.selection.as_ref()?
        else {
            return None;
        };
        Some(Self {
            target: target.clone(),
            root: root.clone(),
            owner: review.draft_owner.clone(),
            scope: scope.clone(),
            context: review.local_context,
            range: review.local_range.clone(),
        })
    }

    pub(super) fn live_target<'a>(&'a self, s: &'a crate::State) -> Option<&'a Target> {
        if let Some(owner) = &self.owner {
            return s.live_review_conversation(owner).map(|agent| &agent.target);
        }
        crate::ui::terminal_for(s, &self.target).map(|_| &self.target)
    }

    fn matches(&self, target: &Target, root: &str, owner: Option<&str>) -> bool {
        self.root == root
            && self
                .owner
                .as_deref()
                .map_or(&self.target == target, |saved| Some(saved) == owner)
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct GitBookmark {
    #[serde(flatten)]
    pub(super) patch: GitPatch,
    pub(super) position: Position,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report_scope: Option<super::report_scope::Bookmark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report: Option<crate::reports::Bookmark>,
}

impl GitBookmark {
    pub(super) fn capture(s: &crate::State) -> Option<Self> {
        let review = &s.review;
        Some(Self {
            patch: GitPatch::capture(review)?,
            position: Position::capture(review)?,
            report_scope: super::report_scope::Bookmark::capture(s),
            #[cfg(collie_webview)]
            report: crate::local_html::review_bookmark(s),
            #[cfg(not(collie_webview))]
            report: None,
        })
    }

    pub(crate) fn matches(&self, target: &Target, root: &str, owner: Option<&str>) -> bool {
        self.patch.matches(target, root, owner)
    }

    pub(crate) fn matches_bookmark(&self, other: &Self) -> bool {
        self.matches(
            &other.patch.target,
            &other.patch.root,
            other.patch.owner.as_deref(),
        )
    }

    pub(crate) fn caption(&self) -> String {
        let title = self
            .patch
            .scope
            .comparison_title()
            .unwrap_or_else(|| self.patch.scope.label().to_owned());
        let file = escaped_path(&self.position.path);
        if let Some(range) = &self.patch.range {
            format!("{title} · {} · {file}", range.abbreviated())
        } else {
            format!("{title} · {file}")
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Companions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tuicr: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tuicr_pin: Option<PinnedRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<Target>,
}

impl Companions {
    pub(super) fn capture(review: &ReviewState) -> Self {
        let (tuicr, tuicr_pin) = match &review.detail {
            Detail::Tuicr(target) => (Some(target.clone()), review.tuicr_pin.clone()),
            Detail::Overview => (review.parked_tuicr.clone(), review.parked_tuicr_pin.clone()),
            Detail::Diff(_) => (None, None),
        };
        if matches!(review.selection, Some(Selection::Worktree(_))) {
            return Self {
                tuicr: tuicr.filter(|_| tuicr_pin.is_some()),
                tuicr_pin,
                agent: None,
            };
        }
        let agent = review
            .preferred_agent
            .clone()
            .or_else(|| review.parked_agent.clone());
        Self {
            tuicr,
            tuicr_pin,
            agent,
        }
    }

    pub(super) fn park(self, review: &mut ReviewState) {
        review.preferred_agent = None;
        review.parked_agent = self.agent;
        review.parked_tuicr = self.tuicr;
        review.parked_tuicr_pin = self.tuicr_pin;
    }
}

#[derive(Default)]
struct Visit {
    position: Option<Position>,
    companions: Companions,
}

#[derive(Default)]
pub(super) struct Recent {
    visits: VecDeque<(Selection, Visit)>,
}

impl Recent {
    fn key(selection: &Selection) -> Selection {
        match selection {
            Selection::Saved { key, .. } => Selection::Pull(key.clone()),
            other => other.clone(),
        }
    }

    fn update(&mut self, selection: &Selection, change: impl FnOnce(&mut Visit)) {
        let key = Self::key(selection);
        let mut visit = self
            .visits
            .iter()
            .position(|(stored, _)| stored == &key)
            .and_then(|index| self.visits.remove(index))
            .map_or_else(Visit::default, |(_, visit)| visit);
        change(&mut visit);
        if visit.position.is_some() || visit.companions != Companions::default() {
            self.visits.push_front((key, visit));
            self.visits.truncate(RECENT_LIMIT);
        }
    }

    pub(super) fn remember_position(&mut self, selection: &Selection, position: Position) {
        if !matches!(selection, Selection::Worktree(_)) {
            self.update(selection, |visit| visit.position = Some(position));
        }
    }

    pub(super) fn remember_companions(&mut self, selection: &Selection, companions: Companions) {
        if selection.key().is_some() || matches!(selection, Selection::Worktree(_)) {
            self.update(selection, |visit| visit.companions = companions);
        }
    }

    fn known(&self, selection: &Selection) -> Option<&Visit> {
        let key = Self::key(selection);
        self.visits
            .iter()
            .find(|(stored, _)| *stored == key)
            .map(|(_, visit)| visit)
    }

    pub(super) fn position(&self, selection: &Selection) -> Option<Position> {
        self.known(selection)
            .and_then(|visit| visit.position.clone())
    }

    pub(super) fn companions(&self, selection: &Selection) -> Companions {
        self.known(selection)
            .map_or_else(Companions::default, |visit| visit.companions.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
enum Location {
    Old(u32),
    New(u32),
}

impl Location {
    fn of(line: &Line) -> Option<Self> {
        line.new.map(Self::New).or_else(|| line.old.map(Self::Old))
    }

    fn distance(self, line: &Line) -> Option<u32> {
        match self {
            Self::Old(number) => line.old.map(|other| other.abs_diff(number)),
            Self::New(number) => line.new.map(|other| other.abs_diff(number)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Position {
    path: String,
    location: Option<Location>,
    highlight: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line_digest: Option<[u8; 32]>,
}

#[cfg(collie_webview)]
pub(super) struct ReportPatchPosition {
    patch: Position,
    context: Option<ContextPosition>,
}

#[cfg(collie_webview)]
struct ContextPosition {
    cursor: super::context_gaps::Cursor,
    revision: (u64, u64),
    selected: bool,
}

#[cfg(collie_webview)]
impl ReportPatchPosition {
    pub(super) fn capture(r: &ReviewState) -> Option<Self> {
        let patch = Position::capture(r)?;
        let top = r.top_context();
        let selected = r
            .context_cursor()
            .filter(|_| r.selection_visible() || top.is_none());
        let cursor = selected.or_else(|| top.filter(|_| !patch.highlight));
        let context = cursor.map(|cursor| ContextPosition {
            cursor,
            revision: (r.patch_revision, r.gaps.revision()),
            selected: selected.is_some(),
        });
        Some(Self { patch, context })
    }

    pub(super) fn restore(self, r: &mut ReviewState, tx: &mut Tx) {
        let Some(context) = self.context.filter(|saved| {
            let cursor = saved.cursor;
            saved.revision == (r.patch_revision, r.gaps.revision())
                && r.shows_patch_context(cursor.file)
                && r.gaps
                    .line_by_number(cursor.file, cursor.gap, cursor.number)
                    .is_some()
        }) else {
            self.patch.restore(r, tx);
            return;
        };
        if r.file != context.cursor.file {
            r.select_file(context.cursor.file, tx);
        }
        r.highlight = None;
        r.gaps.cursor = context.selected.then_some(context.cursor);
        if context.selected {
            r.reveal(tx);
        } else {
            tx.scroll_key_to(context.cursor.key(), 0.0);
        }
    }
}

fn line_digest(line: &Line) -> [u8; 32] {
    *blake3::hash(line.text.trim().as_bytes()).as_bytes()
}

impl Position {
    pub(super) fn capture(r: &ReviewState) -> Option<Self> {
        let file = r.file()?;
        let split = r.split();
        let visible = &r.visible_rows;
        let highlight = r
            .highlight
            .filter(|&index| visible.is_empty() || visible.contains(&file.row(index, split)));
        let anchor = highlight.or_else(|| file.patch_line_at(visible.start, split));
        let location = anchor
            .and_then(|index| file.lines.get(index..))
            .and_then(|lines| lines.iter().find_map(Location::of));
        Some(Self {
            path: file.path.clone(),
            location,
            highlight: highlight.is_some(),
            line_digest: highlight
                .and_then(|index| file.lines.get(index))
                .filter(|line| Location::of(line).is_some())
                .map(line_digest),
        })
    }

    pub(super) fn restore(self, r: &mut ReviewState, tx: &mut Tx) {
        let Detail::Diff(diff) = &r.detail else {
            return;
        };
        let scope = r.scoped_report_files();
        let index =
            super::linked_file(diff, &self.path).filter(|&index| r.includes_report_file(index));
        let Some(index) = index else {
            let fallback = scope.map_or(Some(0), |group| group.indices.first().copied());
            let empty = diff.files.len();
            r.file = if let Some(index) = fallback {
                r.select_file(index, tx);
                index
            } else {
                empty
            };
            r.highlight = None;
            r.visible_rows = 0..0;
            r.visible_context = None;
            r.visible_patch = None;
            r.message = Some(if fallback.is_some() {
                "The previously viewed file has no changes in this patch.".into()
            } else {
                "The linked files are absent from this patch.".into()
            });
            r.align_file(tx);
            return;
        };
        r.select_file(index, tx);
        let Some(file) = r.file() else {
            return;
        };
        let nearest = self.location.and_then(|position| {
            file.lines
                .iter()
                .enumerate()
                .filter_map(|(index, line)| {
                    position.distance(line).map(|distance| (index, distance))
                })
                .min_by_key(|&(_, distance)| distance)
        });
        let matching = self
            .location
            .zip(self.line_digest)
            .and_then(|(location, expected)| {
                let exact = nearest
                    .filter(|(_, distance)| *distance == 0)
                    .map(|(index, _)| index);
                match match_line(
                    &file.lines,
                    exact,
                    |line| location.distance(line).is_some(),
                    |line| line_digest(line) == expected,
                ) {
                    LineMatch::Exact(index) | LineMatch::Moved(index) => Some((index, 0)),
                    LineMatch::Missing | LineMatch::Ambiguous => None,
                }
            });
        let verified = self.line_digest.is_none() || matching.is_some();
        if let Some((line, distance)) = matching
            .or(nearest)
            .filter(|(line, _)| r.includes_report_line(index, *line))
        {
            r.align_line(file, line, tx);
            if self.highlight && verified && distance == 0 {
                r.highlight = Some(line);
            }
        } else if let Some(hunk) = r
            .report_file(index)
            .and_then(|selection| selection.hunks.first())
        {
            r.align_line(file, hunk.start, tx);
        } else {
            r.align_file(tx);
        }
        if self.highlight && !verified {
            r.message = Some("Couldn't match the saved line in this patch.".into());
        }
    }
}
