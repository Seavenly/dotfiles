#[cfg(collie_webview)]
use std::time::{SystemTime, UNIX_EPOCH};

use collie::{
    backend::Target,
    hq::Report,
    review::{commit_id, pull_reference},
    worker::Connection,
    worktree::{DiffScope, ReportPatch},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use rune::Tx;

use crate::State;

#[cfg(any(collie_webview, test))]
pub(super) use collie::report_link::report_section;

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Bookmark {
    pub(crate) target: Target,
    pub(crate) address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reading: Option<crate::command_ui::navigation::ReportReadingPosition>,
}

#[cfg(any(collie_webview, test))]
impl Bookmark {
    pub(super) fn link_for(&self, binding: &Binding) -> Option<collie::report_link::ReportLink<'_>> {
        if self.target != binding.target {
            return None;
        }
        collie::report_link::ReportLink::parse(&self.address).filter(|link| link.id == collie::server_id::local(&binding.id))
    }
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) struct PatchReturn {
    pub(super) workspace: PatchWorkspace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reading: Option<crate::command_ui::navigation::ReportReadingPosition>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatchWorkspace {
    Command,
    Today,
    Review,
}

/// A remote absolute path must never resolve to a same-named client file.
/// Report URLs are portable and are resolved separately against their owner.
pub(crate) fn local_files(s: &State, id: &str) -> bool {
    !cfg!(target_os = "android")
        && crate::servers::config(s, collie::server_id::server_of(id))
            .is_ok_and(|config| config.host.is_empty())
}

pub(super) fn published<'a>(s: &'a State, target: &Target) -> Option<&'a Report> {
    s.attention
        .reports
        .iter()
        .find(|report| &report.target == target)
}

#[cfg(collie_webview)]
pub(super) fn report_agent<'a>(s: &'a State, target: &Target) -> Option<&'a str> {
    let mut matching = s.attention.agents.iter().filter(|agent| {
        &agent.target == target && agent.archived_at.is_none() && !agent.background_viewer
    });
    let owner = &matching.next()?.id;
    matching.next().is_none().then_some(owner)
}

#[cfg(collie_webview)]
pub(super) fn sole_linked_review<'a>(s: &'a State, owner: &str) -> Option<&'a str> {
    let mut reviews = s
        .attention
        .review_links
        .iter()
        .filter(|link| link.agent == owner)
        .map(|link| link.key.as_str());
    let review = reviews.next()?;
    reviews.all(|key| key == review).then_some(review)
}

// Portable links carry only the host's report ID. Never guess between two
// servers publishing the same report, even when one is temporarily offline.
#[cfg(any(collie_webview, test))]
fn unique_report<'a>(reports: &'a [Report], id: &str) -> Option<&'a Report> {
    let mut matches = reports.iter().filter(|report| collie::server_id::local(&report.id) == id);
    let report = matches.next()?;
    matches.next().is_none().then_some(report)
}

#[cfg(collie_webview)]
pub(super) fn resolve_link(s: &State, id: &str) -> Option<Binding> {
    let report = unique_report(&s.attention.reports, id)?;
    let target = live_report_target(s, &report.id)?;
    Some(Binding { target: target.clone(), id: report.id.clone() })
}

#[cfg(collie_webview)]
pub(super) fn live_report_target<'a>(s: &'a State, id: &str) -> Option<&'a Target> {
    if s.hq_worker.is_none()
        || s.hq_error.is_some()
        || !s.attention_loaded
        || (!crate::servers::multiple(s) && !matches!(s.snapshot.connection, Connection::Online(_)))
    {
        return None;
    }
    let owner = collie::server_id::server_of(id);
    if crate::servers::multiple(s) && !crate::servers::ready(s, owner) {
        return None;
    }
    let worker = s.hq_worker.as_ref()?;
    if !worker.has_server(owner) || worker.error_for(owner).is_some() {
        return None;
    }
    let target = &s
        .attention
        .reports
        .iter()
        .find(|report| report.id == id)?
        .target;
    crate::ui::terminal_for(s, target)?;
    Some(target)
}

#[cfg(collie_webview)]
pub(super) fn updated(modified: Option<u64>) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let elapsed = now.saturating_sub(modified? / 1000);
    Some(match elapsed {
        0..=59 => "Updated just now".into(),
        60..=3599 => format!("Updated {}m ago", elapsed / 60),
        3600..=86399 => format!("Updated {}h ago", elapsed / 3600),
        _ => format!("Updated {}d ago", elapsed / 86400),
    })
}

#[derive(PartialEq, Eq)]
pub(super) enum Source {
    Offline,
    Missing,
    Published {
        url: String,
        modified: Option<u64>,
        revision: Option<String>,
    },
}

impl Source {
    pub(super) fn current(s: &State, target: &Target, id: &str) -> Self {
        let Some(worker) = &s.hq_worker else {
            return Self::Offline;
        };
        let owner = collie::server_id::server_of(id);
        if !worker.has_server(owner) || worker.error_for(owner).is_some() {
            return Self::Offline;
        }
        let Some(report) = published(s, target).filter(|report| report.id == id) else {
            return Self::Missing;
        };
        let Some(url) = worker.report_url(report) else {
            return Self::Missing;
        };
        Self::Published {
            url,
            modified: report.modified,
            revision: report.revision.clone(),
        }
    }
}

pub(super) const PATCH_LINK_LIMIT: usize = 4096;
pub(super) const MAX_PATCH_REFERENCES: usize = 16;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Binding {
    pub target: Target,
    pub id: String,
}

impl Binding {
    pub(super) fn has_live_terminal(&self, s: &State) -> bool {
        matches!(s.snapshot.connection, Connection::Online(_))
            && crate::ui::terminal_for(s, &self.target).is_some()
    }

    fn matches_displayed_terminal(&self, s: &State) -> bool {
        !matches!(s.snapshot.connection, Connection::Online(_))
            || self.has_live_terminal(s)
            || (!s.snapshot.catalog_loaded
                && s.snapshot.cached_sessions.as_deref().is_some_and(|sessions| {
                    crate::ui::terminal_in(sessions, &self.target).is_some()
                }))
    }

    pub(super) fn matches_preview_owner(&self, s: &State) -> bool {
        s.attention_loaded
            && s.snapshot.selected.as_ref() == Some(&self.target)
            && published(s, &self.target).is_some_and(|report| report.id == self.id)
            && self.matches_displayed_terminal(s)
    }

    pub(super) fn current(&self, s: &State) -> bool {
        s.hq_worker.is_some()
            && self.has_live_terminal(s)
            && self.matches_surface_owner(s)
    }

    pub(super) fn can_open_patch(&self, s: &State) -> bool {
        self.current(s) && s.review.worker.is_some()
    }

    pub(super) fn keeps_loaded(&self, s: &State, loaded: &Source, next: &Source) -> bool {
        matches!(loaded, Source::Published { .. })
            && (loaded == next || matches!(next, Source::Offline))
            && self.matches_surface_owner(s)
    }

    fn matches_surface_owner(&self, s: &State) -> bool {
        #[cfg(collie_webview)]
        if s.html.review_binding() == Some(self) {
            return self.matches_review_owner(s);
        }
        self.matches_preview_owner(s)
    }

    #[cfg(collie_webview)]
    pub(super) fn matches_review_owner(&self, s: &State) -> bool {
        s.owns_review_report(self)
            && s.attention_loaded
            && published(s, &self.target).is_some_and(|report| report.id == self.id)
            && self.matches_displayed_terminal(s)
    }
}

#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Span {
    start: Point,
    end: Point,
}

#[cfg(collie_webview)]
#[derive(serde::Serialize)]
pub(crate) struct DraftMark<'a> {
    pub span: &'a Span,
    pub quote: &'a str,
    /// The comment open for writing, which the page shows more strongly.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
}

#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Point {
    path: Vec<u32>,
    offset: u32,
}

#[cfg(collie_webview)]
impl Span {
    pub(super) fn bounded(&self) -> bool {
        self.start.path.len() <= 32 && self.end.path.len() <= 32 && self.start != self.end
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Patch {
    Pull(String),
    Worktree { root: String, scope: DiffScope },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct PatchLink {
    pub patch: Patch,
    pub file: String,
    pub line: Option<u32>,
    pub old: bool,
    pub line_text: Option<String>,
    pub also: Vec<String>,
    pub hunks: Vec<HunkLink>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct HunkLink {
    pub file: String,
    pub line: u32,
    pub old: bool,
    pub line_text: Option<String>,
}

fn patch_path(value: &str) -> bool {
    value.len() <= 1024
        && !value.chars().any(char::is_control)
        && !value.split('/').any(|part| matches!(part, "" | "." | ".."))
}

fn patch_root(value: &str) -> bool {
    value.len() <= 2048
        && !value.chars().any(char::is_control)
        && value.strip_prefix('/').is_some_and(|path| {
            path.is_empty() || !path.split('/').any(|part| matches!(part, "" | "." | ".."))
        })
}

fn valid_line_text(text: &str) -> bool {
    text.len() <= 320
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|character| character.is_control() && character != '\t')
}

const PATCH_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Clone, Copy)]
pub(super) struct PatchLine<'a> {
    pub file: &'a str,
    pub number: u32,
    pub old: bool,
    pub source: &'a str,
}

impl PatchLine<'_> {
    fn side(self) -> &'static str {
        if self.old { "old" } else { "new" }
    }

    fn hunk_param(self, text: &str) -> Option<String> {
        let tuple = serde_json::to_string(&(self.file, self.number, self.side(), text)).ok()?;
        Some(format!(
            "&hunk={}",
            utf8_percent_encode(&tuple, PATCH_COMPONENT)
        ))
    }
}

pub(super) fn pull_line_href(
    pr: &str,
    file: &str,
    line: u32,
    old: bool,
    source: &str,
) -> Option<(String, bool)> {
    pull_lines_href(
        pr,
        &[PatchLine {
            file,
            number: line,
            old,
            source,
        }],
    )
}

pub(super) fn pull_lines_href(pr: &str, lines: &[PatchLine<'_>]) -> Option<(String, bool)> {
    let pr = pull_reference(pr)?;
    let prefix = format!(
        "collie-review?pr={}",
        utf8_percent_encode(&pr, PATCH_COMPONENT)
    );
    lines_href(&prefix, lines)
}

pub(super) fn worktree_line_href(
    root: &str,
    scope: &DiffScope,
    file: &str,
    line: u32,
    old: bool,
    source: &str,
) -> Option<(String, bool)> {
    worktree_lines_href(
        root,
        scope,
        &[PatchLine {
            file,
            number: line,
            old,
            source,
        }],
    )
}

pub(super) fn worktree_lines_href(
    root: &str,
    scope: &DiffScope,
    lines: &[PatchLine<'_>],
) -> Option<(String, bool)> {
    if !patch_root(root) {
        return None;
    }
    let (scope, commits) = match scope {
        DiffScope::Staged
        | DiffScope::Tracked { staged: true, .. }
        | DiffScope::ReportFiles {
            patch: ReportPatch::Staged,
            ..
        } => ("staged", None),
        DiffScope::Unstaged
        | DiffScope::Tracked { staged: false, .. }
        | DiffScope::ReportFiles {
            patch: ReportPatch::Unstaged,
            ..
        } => ("unstaged", None),
        DiffScope::Untracked(_)
        | DiffScope::ReportFiles {
            patch: ReportPatch::Untracked,
            ..
        } if lines.iter().all(|line| !line.old) => ("untracked", None),
        DiffScope::CommittedFile { base, head, .. }
        | DiffScope::ReportFiles {
            patch: ReportPatch::Committed { base, head },
            ..
        } if commit_id(base) && commit_id(head) => ("committed", Some((base, head))),
        _ => return None,
    };
    let mut prefix = format!(
        "collie-review?root={}&scope={scope}",
        utf8_percent_encode(root, PATCH_COMPONENT),
    );
    if let Some((base, head)) = commits {
        prefix.push_str(&format!("&base={base}&head={head}"));
    }
    lines_href(&prefix, lines)
}

fn lines_href(prefix: &str, lines: &[PatchLine<'_>]) -> Option<(String, bool)> {
    if lines.len() > MAX_PATCH_REFERENCES
        || lines
            .iter()
            .any(|line| line.number == 0 || !patch_path(line.file))
    {
        return None;
    }
    let (&primary, extras) = lines.split_first()?;
    let mut fragment = format!(
        "{prefix}&file={}&line={}&side={}",
        utf8_percent_encode(primary.file, PATCH_COMPONENT),
        primary.number,
        primary.side(),
    );
    let mut hunks = Vec::with_capacity(extras.len());
    let mut required = fragment.len();
    for &line in extras {
        let location = line.hunk_param("")?;
        required += location.len();
        let text = line.source.trim();
        let verified = valid_line_text(text)
            .then(|| line.hunk_param(text))
            .flatten();
        hunks.push((location, verified));
    }
    let mut room = PATCH_LINK_LIMIT.checked_sub(required)?;
    let source = primary.source.trim();
    let verification = valid_line_text(source)
        .then(|| format!("&text={}", utf8_percent_encode(source, PATCH_COMPONENT)))
        .filter(|text| text.len() <= room);
    let mut verified = verification.is_some();
    if let Some(text) = verification {
        fragment.push_str(&text);
        room -= text.len();
    }
    for (location, detail) in hunks {
        if let Some(detail) = detail.filter(|detail| detail.len() - location.len() <= room) {
            room -= detail.len() - location.len();
            fragment.push_str(&detail);
        } else {
            verified = false;
            fragment.push_str(&location);
        }
    }
    PatchLink::parse(&fragment)?;
    // The browser decodes the attribute's separators before parsing the fragment.
    Some((format!("#{}", fragment.replace('&', "&amp;")), verified))
}

impl HunkLink {
    fn parse(value: &str) -> Option<Self> {
        let (file, line, side, text) =
            serde_json::from_str::<(String, u32, String, String)>(value).ok()?;
        if !patch_path(&file) || line == 0 || !(text.is_empty() || valid_line_text(&text)) {
            return None;
        }
        let old = match side.as_str() {
            "old" => true,
            "new" => false,
            _ => return None,
        };
        let line_text = (!text.is_empty()).then(|| text.trim().to_owned());
        Some(Self {
            file,
            line,
            old,
            line_text,
        })
    }
}

impl PatchLink {
    pub(super) fn parse(fragment: &str) -> Option<Self> {
        if fragment.len() > PATCH_LINK_LIMIT {
            return None;
        }
        let mut pr = None;
        let mut root = None;
        let mut scope = None;
        let mut base = None;
        let mut head = None;
        let mut file = None;
        let mut line = None;
        let mut side = None;
        let mut line_text = None;
        let mut also = Vec::new();
        let mut hunks = Vec::new();
        for pair in fragment
            .strip_prefix("collie-review?")
            // Reports written before the rename to Collie link with rune-review.
            .or_else(|| fragment.strip_prefix("rune-review?"))?
            .split('&')
        {
            let (key, value) = pair.split_once('=')?;
            let value = percent_decode_str(value).decode_utf8().ok()?;
            match key {
                "pr" if pr.is_none() && !value.contains("://") => {
                    pr = Some(pull_reference(&value)?)
                }
                "root" if root.is_none() => root = Some(value.into_owned()),
                "scope" if scope.is_none() => scope = Some(value.into_owned()),
                "base" if base.is_none() && commit_id(&value) => base = Some(value.into_owned()),
                "head" if head.is_none() && commit_id(&value) => head = Some(value.into_owned()),
                "file" if file.is_none() && patch_path(&value) => file = Some(value.into_owned()),
                "also"
                    if also.len() + hunks.len() < MAX_PATCH_REFERENCES - 1
                        && patch_path(&value) =>
                {
                    also.push(value.into_owned())
                }
                "hunk" if also.len() + hunks.len() < MAX_PATCH_REFERENCES - 1 => {
                    hunks.push(HunkLink::parse(&value)?)
                }
                "line" if line.is_none() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
                    line = Some(value.parse::<u32>().ok().filter(|number| *number > 0)?);
                }
                "text" if line_text.is_none() && valid_line_text(&value) => {
                    line_text = Some(value.trim().to_owned());
                }
                "side" if side.is_none() => {
                    side = Some(match value.as_ref() {
                        "old" => true,
                        "new" => false,
                        _ => return None,
                    });
                }
                _ => return None,
            }
        }
        let file = file?;
        if also
            .iter()
            .enumerate()
            .any(|(index, path)| path == &file || also[..index].contains(path))
            || ((side.is_some() || line_text.is_some()) && line.is_none())
        {
            return None;
        }
        let old = side.unwrap_or(false);
        if hunks.iter().enumerate().any(|(index, hunk)| {
            (hunk.file == file && (line.is_none() || (line == Some(hunk.line) && old == hunk.old)))
                || also.contains(&hunk.file)
                || hunks[..index].iter().any(|prior| {
                    prior.file == hunk.file && prior.line == hunk.line && prior.old == hunk.old
                })
        }) {
            return None;
        }
        let patch = match (pr, root, scope.as_deref()) {
            (Some(pr), None, None) if base.is_none() && head.is_none() => Patch::Pull(pr),
            (None, Some(root), Some(scope)) if patch_root(&root) => {
                let patch = match (scope, base, head) {
                    ("staged", None, None) => ReportPatch::Staged,
                    ("unstaged", None, None) => ReportPatch::Unstaged,
                    ("untracked", None, None) if !old && hunks.iter().all(|hunk| !hunk.old) => {
                        ReportPatch::Untracked
                    }
                    ("committed", Some(base), Some(head)) => ReportPatch::Committed { base, head },
                    _ => return None,
                };
                let mut paths = vec![file.clone()];
                for path in also.iter().chain(hunks.iter().map(|hunk| &hunk.file)) {
                    if !paths.contains(path) {
                        paths.push(path.clone());
                    }
                }
                let scope = if paths.len() == 1 {
                    match patch {
                        ReportPatch::Staged | ReportPatch::Unstaged => DiffScope::Tracked {
                            path: file.clone(),
                            original: None,
                            staged: patch == ReportPatch::Staged,
                        },
                        ReportPatch::Untracked => DiffScope::Untracked(file.clone()),
                        ReportPatch::Committed { base, head } => DiffScope::CommittedFile {
                            path: file.clone(),
                            base,
                            head,
                        },
                    }
                } else {
                    DiffScope::ReportFiles { paths, patch }
                };
                Patch::Worktree { root, scope }
            }
            _ => return None,
        };
        Some(Self {
            patch,
            file,
            line,
            old,
            line_text,
            also,
            hunks,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PatchLinkError {
    TaskChanged,
    Disconnected,
    InvalidLocation,
    UnlinkedPull,
}

#[cfg(collie_webview)]
impl PatchLinkError {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::TaskChanged => "Open this report from its Rex task to see the change.",
            Self::Disconnected => "Review links are available when Rex and HQ reconnect.",
            Self::InvalidLocation => "This report link has an invalid patch location.",
            Self::UnlinkedPull => "Link this pull request to the report’s task first.",
        }
    }
}

pub(super) fn open_patch_link(
    s: &mut State,
    binding: &Binding,
    fragment: &str,
    tx: &mut Tx,
) -> Result<(), PatchLinkError> {
    if !binding.can_open_patch(s) {
        return Err(if binding.matches_surface_owner(s) {
            PatchLinkError::Disconnected
        } else {
            PatchLinkError::TaskChanged
        });
    }
    let link = PatchLink::parse(fragment).ok_or(PatchLinkError::InvalidLocation)?;
    if let Patch::Pull(pr) = &link.patch
        && !crate::command_ui::pulls::task_has_review(s, &binding.target, pr)
    {
        return Err(PatchLinkError::UnlinkedPull);
    }
    s.open_report_review(binding.clone(), link, fragment, tx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Binding, Bookmark, Patch, PatchLink, report_section};
    use crate::command_ui::navigation::ReportReadingPosition;
    use collie::backend::Target;
    use collie::worktree::DiffScope;

    #[test]
    fn only_ordinary_report_heading_fragments_can_resume() {
        assert_eq!(report_section("parser-%C3%A9"), Some("parser-%C3%A9"));
        for rejected in [
            "",
            "heading%0D",
            "heading%XZ",
            "first#second",
            "collie-review?file=example.rs",
            "rune-review?file=example.rs",
            "%63ollie-review%3Ffile=example.rs",
        ] {
            assert_eq!(report_section(rejected), None, "{rejected}");
        }
    }

    #[test]
    fn a_report_bookmark_keeps_its_subpage_and_belongs_to_one_terminal_and_report() {
        let mut binding = Binding {
            target: Target {
                session: "session:notes".into(),
                block: "block:notes".into(),
            },
            id: "a".repeat(48),
        };
        let bookmark = Bookmark {
            target: binding.target.clone(),
            address: format!("collie://report/{}/appendix/build%20notes.html", binding.id),
            section: Some("findings".into()),
            reading: Some(ReportReadingPosition {
                revision: "revision-a".into(),
                offset: 940,
                width: 420,
                point: None,
            }),
        };
        assert_eq!(
            bookmark.link_for(&binding).unwrap().page,
            Some("appendix/build%20notes.html")
        );
        binding.target.block = "block:other".into();
        assert!(bookmark.link_for(&binding).is_none());
        binding.target = bookmark.target.clone();
        binding.id = "b".repeat(48);
        assert!(bookmark.link_for(&binding).is_none());
    }

    #[test]
    fn a_patch_link_preserves_encoded_paths_and_line_side() {
        let link = PatchLink::parse(
            "collie-review?pr=Org%2FRepo%2342&file=docs%2Fcaf%C3%A9%20%26%20v%2B%25.md&line=9&side=old",
        ).unwrap();
        assert_eq!(link.patch, Patch::Pull("org/repo#42".into()));
        assert_eq!(link.file, "docs/café & v+%.md");
        assert_eq!(link.line, Some(9));
        assert!(link.old);
        let guarded = PatchLink::parse(
            "collie-review?pr=org/repo%2342&file=src/a&line=3&text=%09a%20%26%20b",
        )
        .unwrap();
        assert_eq!(guarded.line_text.as_deref(), Some("a & b"));
    }

    #[test]
    fn copied_pull_line_href_round_trips_through_the_report_parser() {
        let (attribute, verified) =
            super::pull_line_href("Org/Repo#42", "docs/café & v+%.md", 9, true, "\t a & b")
                .unwrap();
        assert!(verified);
        assert!(attribute.contains("&amp;file=docs%2Fcaf%C3%A9%20%26%20v%2B%25.md"));
        let fragment = attribute.trim_start_matches('#').replace("&amp;", "&");
        let target = PatchLink::parse(&fragment).unwrap();
        assert_eq!(target.patch, Patch::Pull("org/repo#42".into()));
        assert_eq!(target.file, "docs/café & v+%.md");
        assert_eq!(target.line, Some(9));
        assert!(target.old);
        assert_eq!(target.line_text.as_deref(), Some("a & b"));
        let (long_line, verified) =
            super::pull_line_href("org/repo#42", "src/example.rs", 1, false, &"x".repeat(321))
                .unwrap();
        assert!(!verified && !long_line.contains("&amp;text="));
        assert!(super::pull_line_href("org/repo#42", "../outside", 1, false, "text").is_none());
    }

    #[test]
    fn copied_worktree_line_href_keeps_the_snapshot_kind_and_pinned_commits() {
        let root = "/work/café & notes";
        let file = "src/line.rs";
        let tracked = |staged| DiffScope::Tracked {
            path: file.into(),
            original: None,
            staged,
        };
        let untracked = DiffScope::Untracked(file.into());
        let base = "a".repeat(40);
        let head = "b".repeat(40);
        let group = DiffScope::ReportFiles {
            paths: vec![file.into(), "src/other.rs".into()],
            patch: super::ReportPatch::Committed {
                base: base.clone(),
                head: head.clone(),
            },
        };
        let pinned = DiffScope::CommittedFile {
            path: file.into(),
            base,
            head,
        };
        for (scope, expected, old) in [
            (DiffScope::Staged, tracked(true), true),
            (tracked(false), tracked(false), false),
            (untracked.clone(), untracked, false),
            (group, pinned, true),
        ] {
            let (href, verified) =
                super::worktree_line_href(root, &scope, file, 8, old, "a && b").unwrap();
            assert!(verified);
            let fragment = href.trim_start_matches('#').replace("&amp;", "&");
            let link = PatchLink::parse(&fragment).unwrap();
            assert_eq!(
                link.patch,
                Patch::Worktree {
                    root: root.into(),
                    scope: expected
                }
            );
            assert_eq!(link.line, Some(8));
            assert_eq!(link.old, old);
        }
        assert!(
            super::worktree_line_href(
                root,
                &DiffScope::Untracked(file.into()),
                file,
                1,
                true,
                "old"
            )
            .is_none()
        );
        assert!(
            super::worktree_line_href(
                "/work/../elsewhere",
                &DiffScope::Staged,
                file,
                1,
                false,
                "text"
            )
            .is_none()
        );
        assert!(
            super::worktree_line_href(
                root,
                &DiffScope::Branch("main".into()),
                file,
                1,
                false,
                "text"
            )
            .is_none()
        );
    }

    #[test]
    fn long_report_links_keep_every_selected_location() {
        use super::{MAX_PATCH_REFERENCES, PATCH_LINK_LIMIT, PatchLine};

        let source = "🚲".repeat(80);
        let root = "/work/café notes";
        let primary = "src/a space.rs";
        let related = "src/café & %.rs";
        let mut lines: Vec<_> = (1..=MAX_PATCH_REFERENCES as u32)
            .map(|number| PatchLine {
                file: if number == 1 { primary } else { related },
                number,
                old: number % 2 == 0,
                source: &source,
            })
            .collect();
        let (href, verified) =
            super::worktree_lines_href(root, &DiffScope::Staged, &lines).unwrap();
        let fragment = href.trim_start_matches('#').replace("&amp;", "&");
        let link = PatchLink::parse(&fragment).unwrap();
        assert!(!verified && fragment.len() <= PATCH_LINK_LIMIT);
        assert_eq!(
            link.patch,
            Patch::Worktree {
                root: root.into(),
                scope: DiffScope::ReportFiles {
                    patch: super::ReportPatch::Staged,
                    paths: vec![primary.into(), related.into()],
                },
            }
        );
        assert_eq!(link.line_text.as_deref(), Some(source.as_str()));
        assert_eq!(link.hunks.len(), MAX_PATCH_REFERENCES - 1);
        assert!(link.hunks.iter().any(|hunk| hunk.line_text.is_some()));
        assert!(link.hunks.iter().any(|hunk| hunk.line_text.is_none()));
        for (hunk, line) in link.hunks.iter().zip(&lines[1..]) {
            assert_eq!(
                (hunk.file.as_str(), hunk.line, hunk.old),
                (line.file, line.number, line.old)
            );
        }
        let last = lines[MAX_PATCH_REFERENCES - 1];
        lines[MAX_PATCH_REFERENCES - 1] = lines[0];
        assert!(super::pull_lines_href("org/repo#42", &lines).is_none());
        lines[MAX_PATCH_REFERENCES - 1] = last;
        lines.push(PatchLine {
            number: last.number + 1,
            ..last
        });
        assert!(super::pull_lines_href("org/repo#42", &lines).is_none());
    }

    #[test]
    fn reports_from_before_the_rename_keep_working_links() {
        let link = PatchLink::parse("rune-review?pr=org/repo%2342&file=src/a.rs&line=3").unwrap();
        assert_eq!(link.patch, Patch::Pull("org/repo#42".into()));
        assert_eq!(link.file, "src/a.rs");
        assert_eq!(link.line, Some(3));
        assert!(PatchLink::parse("other-review?pr=org/repo%2342&file=src/a.rs").is_none());
    }

    #[test]
    fn patch_links_require_one_relative_location_and_canonical_pr() {
        for fields in [
            "file=src/file.rs",
            "pr=org/repo%2342&file=src/a&file=src/b",
            "pr=org/repo%2342&file=src/a&also=src/a",
            "pr=org/repo%2342&file=src/a&also=src/b&also=src/b",
            "pr=org/repo%2342&file=src/%2E%2E/file.rs",
            "pr=org/repo%2342&file=%2Fetc/file",
            "pr=org/repo%2342&file=%00file",
            "pr=org/repo%2342&file=%FFfile",
            "pr=org/repo%2342&file=src/file.rs&line=0",
            "pr=org/repo%2342&file=src/file.rs&line=99999999999",
            "pr=org/repo%2342&file=src/file.rs&side=new",
            "pr=org/repo%2342&file=src/file.rs&text=code",
            "pr=org/repo%2342&file=src/file.rs&line=1&text=%20",
            "pr=org/repo%2342&file=src/file.rs&line=1&text=a%0Ab",
            "pr=org/repo%2342&file=src/file.rs&line=1&text=a&text=b",
            "pr=https%3A%2F%2Fgithub.com%2Forg%2Frepo%2Fpull%2F42&file=src/file.rs",
        ] {
            assert!(
                PatchLink::parse(&format!("collie-review?{fields}")).is_none(),
                "{fields}"
            );
        }
        assert!(PatchLink::parse("ordinary-section").is_none());
    }

    #[test]
    fn pull_links_keep_an_ordered_group_of_distinct_paths() {
        let route = "collie-review?pr=org/repo%2342&file=src/a&also=docs/caf%C3%A9&also=src/c";
        let link = PatchLink::parse(route).unwrap();
        assert_eq!(link.file, "src/a");
        assert_eq!(link.also, ["docs/café", "src/c"]);
        let too_many = (0..16).fold(
            "collie-review?pr=org/repo%2342&file=src/a".to_owned(),
            |route, index| format!("{route}&also=src/{index}"),
        );
        assert!(PatchLink::parse(&too_many).is_none());
    }

    #[test]
    fn a_worktree_link_uses_an_exact_checkout_and_patch_scope() {
        let link = PatchLink::parse(
            "collie-review?root=%2Fwork%2Fcaf%C3%A9&scope=untracked&file=src%2Fnew.rs&line=2",
        )
        .unwrap();
        assert_eq!(
            link.patch,
            Patch::Worktree {
                root: "/work/café".into(),
                scope: DiffScope::Untracked("src/new.rs".into()),
            }
        );
        for fields in [
            "root=%2Fwork&scope=unstaged&pr=org%2Frepo%2342",
            "root=%2Fwork&scope=branch",
            "root=%2Fwork&scope=untracked&line=2&side=old",
            "root=%2Fwork",
            "scope=staged",
            "root=work&scope=staged",
            "root=%2Fwork%2F..%2Fother&scope=staged",
            "root=%2Fwork%00&scope=staged",
        ] {
            assert!(
                PatchLink::parse(&format!("collie-review?{fields}&file=src/new.rs")).is_none(),
                "{fields}"
            );
        }
    }

    #[test]
    fn committed_links_require_two_full_object_ids() {
        let base = "a".repeat(40);
        let head = "b".repeat(40);
        let link = PatchLink::parse(&format!(
            "collie-review?root=%2Fwork&scope=committed&file=src/lib.rs&base={base}&head={head}"
        ))
        .unwrap();
        assert_eq!(
            link.patch,
            Patch::Worktree {
                root: "/work".into(),
                scope: DiffScope::CommittedFile {
                    path: "src/lib.rs".into(),
                    base: base.clone(),
                    head,
                },
            }
        );
        for fields in [
            format!("scope=committed&base={base}"),
            format!("scope=committed&base={base}&head=HEAD"),
            format!("scope=staged&base={base}&head={base}"),
        ] {
            assert!(
                PatchLink::parse(&format!(
                    "collie-review?root=%2Fwork&file=src/lib.rs&{fields}"
                ))
                .is_none()
            );
        }
    }
}

#[test]
fn portable_report_links_require_unique_owners() {
    let id = "b".repeat(48);
    let report = |server: &str| Report {
        target: Target {
            session: collie::server_id::qualify(server, "s"),
            block: collie::server_id::qualify(server, "b"),
        },
        id: collie::server_id::qualify(server, &id),
        modified: None,
        revision: None,
    };
    let reports = [report("lab"), report("")];
    assert!(unique_report(&reports, &id).is_none());
    let lab = unique_report(&reports[..1], &id).unwrap();
    assert_eq!(lab.id, reports[0].id);
    let bookmark = Bookmark {
        target: lab.target.clone(), address: format!("collie://report/{id}"),
        section: None, reading: None,
    };
    for item in &reports {
        let binding = Binding { target: item.target.clone(), id: item.id.clone() };
        assert_eq!(bookmark.link_for(&binding).is_some(), item == lab);
    }
}
