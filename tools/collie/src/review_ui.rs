use std::{
    borrow::Cow,
    collections::VecDeque,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

mod anchor_marks;
mod authoring;
mod context_gaps;
pub(crate) mod detail_tools;
mod diff;
pub(crate) mod drafts;
pub(crate) use diff::focus_find;
pub(crate) use agent::picker_back as agent_picker_back;
pub(crate) use questions::android_back as questions_back;
pub(crate) mod files;
mod focus;
mod labels;
mod local;
mod local_comments;
pub(crate) use focus::next as focus_next;
pub(crate) use questions::{owns_focus as question_focus, sync_focus as sync_question_focus};
mod overview;
mod patch_stream;
pub(crate) mod patch_toolbar;
pub(crate) mod progress;
#[cfg(feature = "desktop")]
pub(super) mod proof;
mod questions;
mod queue;
mod reading_position;
mod server_focus;
mod report_scope;
use report_scope::{DisplayRow, HunkFocus, PatchRows, ReportFile, ReportFiles};
mod sizing;
mod status;
mod syntax;
mod thread_marks;
pub(crate) use overview::inspector_view as inspector_overview;
pub(crate) use reading_position::{Bookmark, GitBookmark, GitPatch, ReviewPositions};
pub(crate) use sizing::{
    DEFAULT_AGENT_WIDTH, DEFAULT_COMPANION_HEIGHT, DEFAULT_QUEUE_WIDTH, DEFAULT_TUICR_WIDTH,
};
pub(crate) use status::PullStatus;
pub(crate) mod agent;
mod tuicr;
mod workspace;
mod worktree_actions;
mod worktree_editor;

use diff::{FILE_SCROLL, diff_key, file_key};
use local::PatchContext;
use queue::worktree_status;
pub(crate) use queue::{Sort, owns_focus as queue_owns_focus, picker as queue_picker};
pub(crate) use sizing::AgentPlacement;

use crate::{
    State,
    pane_resize::PaneSize,
    theme,
    ui::{button, chrome_button, color, divider, font, label},
};
use collie::{
    backend::Target,
    hq::{Agent, ReviewDepth, ReviewLaunch},
    review::{
        Action, AgentReview, Feed, FeedSource, Focus, Lane, Overview, PinnedRange, Pull, Snooze,
        Thread, TuicrSource, Update, Worker, pull_url,
    },
    review_diff::{Diff, FileDiff, SnippetMatch, escaped_path},
    terminal_screen::TerminalFrame,
    worker::{Command, Connection},
    worktree::{ConflictSide, DiffScope, ReportPatch},
};
use rune::{El, TextEdit, Tx, col, el, row, text};

pub(crate) fn take_menu_focus_trigger(s: &mut State) -> Option<&'static str> {
    let queue = s.review.picker.take().map(|picker| picker.button());
    let tools = std::mem::take(&mut s.review.tools_open).then_some(detail_tools::BUTTON);
    let patch = std::mem::take(&mut s.review.patch_options_open)
        .then_some(patch_toolbar::options_origin(&s.review));
    queue.or(tools).or(patch)
}

const LINE_HEIGHT: f32 = 23.0;
const COMPACT_PATCH_HEIGHT: f32 = 480.0;
const DIFF_ROWS: &str = "diff-rows";
pub(super) const TUICR_INPUT: &str = "review-tuicr-input";

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Team,
    Mine,
    Saved,
    Agents,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Selection {
    #[cfg(collie_webview)]
    Report(String),
    Pull(String),
    Saved {
        slug: String,
        key: String,
    },
    Worktree(String),
    Local {
        target: Target,
        root: String,
        scope: DiffScope,
    },
}

impl Selection {
    fn key(&self) -> Option<&str> {
        match self {
            Self::Pull(key) | Self::Saved { key, .. } => Some(key),
            Self::Worktree(_) | Self::Local { .. } => None,
            #[cfg(collie_webview)]
            Self::Report(_) => None,
        }
    }
}

pub(super) struct TodayReviewVisit {
    selection: Selection,
    origin: crate::today_ui::ReviewReturn,
    native: bool,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Layout {
    #[default]
    Auto,
    Split,
    Stacked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum FileRail {
    Auto,
    Hidden,
    Visible,
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(crate) struct PatchDisplay {
    layout: Layout,
    wrap_lines: bool,
    // Older profiles only recorded whether the rail had been hidden.
    show_files: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_rail: Option<FileRail>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_rail_width: Option<u16>,
}

impl Default for PatchDisplay {
    fn default() -> Self {
        Self {
            layout: Layout::Auto,
            wrap_lines: false,
            show_files: true,
            file_rail: None,
            file_rail_width: None,
        }
    }
}

impl PatchDisplay {
    fn file_rail(self) -> FileRail {
        self.file_rail.unwrap_or(if self.show_files {
            FileRail::Auto
        } else {
            FileRail::Hidden
        })
    }

    fn set_file_rail(&mut self, mode: FileRail) {
        self.file_rail = Some(mode);
        self.show_files = mode != FileRail::Hidden;
    }
}

enum LineMatch {
    Exact(usize),
    Moved(usize),
    Ambiguous,
    Missing,
}

fn match_line(
    lines: &[collie::review_diff::Line],
    exact: Option<usize>,
    on_side: impl Fn(&collie::review_diff::Line) -> bool,
    matches: impl Fn(&collie::review_diff::Line) -> bool,
) -> LineMatch {
    if let Some(index) = exact
        && matches(&lines[index])
    {
        return LineMatch::Exact(index);
    }
    let mut found = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| (on_side(line) && matches(line)).then_some(index));
    match (found.next(), found.next()) {
        (Some(index), None) => LineMatch::Moved(index),
        (Some(_), Some(_)) => LineMatch::Ambiguous,
        _ => LineMatch::Missing,
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum LineText {
    Report(String),
    Discussion(Option<String>),
}

fn linked_file(diff: &Diff, path: &str) -> Option<usize> {
    diff.files
        .iter()
        .position(|file| file.path == path)
        .or_else(|| {
            diff.files
                .iter()
                .position(|file| file.old_path.as_deref() == Some(path))
        })
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Anchor {
    Text {
        file: String,
        find: String,
    },
    Line {
        file: String,
        number: Option<u32>,
        old: bool,
        line_text: Option<LineText>,
    },
}

impl Anchor {
    pub(super) fn for_thread(thread: &Thread) -> Self {
        Self::Line {
            file: thread.path.clone(),
            number: thread.line,
            old: thread.old,
            line_text: thread
                .context
                .as_ref()
                .map(|context| LineText::Discussion(context.text.clone())),
        }
    }

    fn file(&self) -> &str {
        match self {
            Self::Line { file, .. } | Self::Text { file, .. } => file,
        }
    }

    fn row(&self, file: &FileDiff) -> (Option<usize>, Option<&'static str>) {
        match self {
            Self::Text { find, .. } => match file.match_snippet(find) {
                SnippetMatch::Unique(row) => (Some(row), None),
                SnippetMatch::Ambiguous => (
                    None,
                    Some("The linked text has multiple matches. Showing the file."),
                ),
                SnippetMatch::Missing => (None, Some("The linked text changed. Showing the file.")),
            },
            Self::Line {
                number: Some(number),
                old,
                line_text,
                ..
            } => {
                let side = |line: &collie::review_diff::Line| {
                    if *old { line.old } else { line.new }
                };
                let row = file
                    .lines
                    .iter()
                    .position(|line| side(line) == Some(*number));
                let Some(line_text) = line_text else {
                    return (
                        row,
                        row.is_none()
                            .then_some("The linked line is outside this patch. Showing the file."),
                    );
                };
                let matches = |line: &collie::review_diff::Line| match line_text {
                    LineText::Report(expected) => line.source_text().trim() == expected,
                    LineText::Discussion(Some(expected)) => line.source_text() == expected,
                    LineText::Discussion(None) => false,
                };
                match match_line(&file.lines, row, |line| side(line).is_some(), matches) {
                    LineMatch::Exact(index) => (Some(index), None),
                    LineMatch::Moved(index) => (
                        Some(index),
                        Some("Linked line moved. Showing the matching text."),
                    ),
                    LineMatch::Ambiguous => (
                        None,
                        Some("Linked line text has multiple matches. Showing the file."),
                    ),
                    LineMatch::Missing => (
                        None,
                        Some("Linked line text is missing from this patch. Showing the file."),
                    ),
                }
            }
            Self::Line { number: None, .. } => (None, None),
        }
    }
}

#[derive(Default)]
enum Detail {
    #[default]
    Overview,
    Diff(Arc<Diff>),
    Tuicr(Target),
}

#[derive(Default)]
struct PreviewRequests {
    agent_pending: bool,
    tuicr_pending: bool,
    retry_at: Option<Instant>,
}

pub struct ReviewState {
    authoring: authoring::Lookup,
    pub worker: Option<Worker>,
    primary: String,
    server_visit: Option<server_focus::Visit>,
    pub open: bool,
    feed: Feed,
    feed_received: bool,
    feed_interval: Option<Duration>,
    feed_version: u64,
    queue_cache: queue::QueueCache,
    queue_hint_focus: Option<String>,
    feed_error: Option<String>,
    message: Option<String>,
    filter: Filter,
    pub(crate) sort: Sort,
    picker: Option<queue::Picker>,
    tools_open: bool,
    show_snoozed: bool,
    show_held_by_bot: bool,
    author_filter: Option<String>,
    query: TextEdit,
    query_open: bool,
    selection: Option<Selection>,
    pub(crate) selection_revision: u64,
    preview_requests: PreviewRequests,
    requested_agent: Option<agent::Request>,
    agent_serial: u64,
    pub(crate) agent_scroll_points: f32,
    pub(crate) agent_follow_cursor: bool,
    pub(crate) agent_size: Option<(u16, u16)>,
    sent_agent_size: Option<(u16, u16)>,
    agent_resize_retry: Option<Instant>,
    requested_tuicr: Option<Target>,
    parked_tuicr: Option<Target>,
    parked_tuicr_pin: Option<PinnedRange>,
    recent_review_terminals: VecDeque<Target>,
    tuicr_pin: Option<PinnedRange>,
    tuicr_serial: u64,
    pub(crate) tuicr_size: (u16, u16),
    sent_tuicr_size: Option<(u16, u16)>,
    tuicr_resize_retry: Option<Instant>,
    taking_tuicr: bool,
    tuicr_composer: Option<Target>,
    pub(crate) tuicr_scroll_points: f32,
    focus: Option<Anchor>,
    report_origin: Option<crate::reports::Binding>,
    #[cfg(collie_webview)]
    draft_report_id: Option<String>,
    #[cfg(collie_webview)]
    report_selection_request: Option<u64>,
    #[cfg(collie_webview)]
    report_patch_position: Option<reading_position::ReportPatchPosition>,
    #[cfg(collie_webview)]
    report_resume: Option<(crate::reports::Bookmark, u64)>,
    #[cfg(collie_webview)]
    report_scope_resume: Option<(report_scope::Bookmark, u64)>,
    report_files: Option<ReportFiles>,
    hunk_focus: Option<HunkFocus>,
    epic_origin: bool,
    epic_story: Option<crate::epic_ui::StoryReview>,
    today_origin: Option<crate::today_ui::ReviewReturn>,
    preferred_agent: Option<Target>,
    question_agent: Option<String>,
    expanded_question: Option<String>,
    parked_agent: Option<Target>,
    show_agent_picker: bool,
    launch_receipt: Option<ReviewLaunch>,
    request: u64,
    patch_revision: u64,
    syntax: syntax::Colorer,
    thread_preview: Option<thread_marks::Location>,
    thread_anchors: thread_marks::Anchors,
    local_comments: local_comments::Comments,
    gaps: context_gaps::ContextGaps,
    patch_stream: patch_stream::Cache,
    patch_scroll_height: f32,
    viewed_revision: u64,
    file_progress: progress::Cache,
    unviewed_only: bool,
    draft_revision: u64,
    code_quote: drafts::CodeQuote,
    draft_panel: Option<drafts::Panel>,
    deleted_drafts: Vec<drafts::Note>,
    draft_source_position: Option<drafts::SourcePosition>,
    draft_library_position: Option<drafts::SourcePosition>,
    pending_draft_source: Option<(u64, drafts::Anchor)>,
    draft_owner: Option<String>,
    recent_visits: reading_position::Recent,
    pinned_restore_position: Option<reading_position::Position>,
    question_marks: anchor_marks::Cache,
    pending: bool,
    pending_pinned_diff: bool,
    pending_tuicr: bool,
    worktree_actions: worktree_actions::Controls,
    editor: worktree_editor::Editor,
    local_context: PatchContext,
    pending_context: Option<PatchContext>,
    local_range: Option<PinnedRange>,
    detail: Detail,
    overview: Option<Result<Box<Overview>, String>>,
    overview_columns: bool,
    discussion_exposure: overview::Exposure,
    overview_thread: Option<String>,
    file: usize,
    file_epoch: u64,
    highlight: Option<usize>,
    visible_rows: std::ops::Range<usize>,
    visible_context: Option<context_gaps::Cursor>,
    visible_patch: Option<patch_stream::Viewport>,
    pub(crate) display: PatchDisplay,
    finder: diff::Finder,
    touch_code_selection: Option<(u64, u64)>,
    patch_options_open: bool,
    patch_options_from_patch: bool,
    patch_options_group: Option<patch_toolbar::Group>,
    patch_options_filter: Option<patch_toolbar::Filter>,
    file_picker: Option<files::Picker>,
    file_picker_request: Option<u64>,
    file_rail_size: PaneSize,
    file_rail_height: u16,
    compact_patch: bool,
    agent_header_width: agent::HeaderWidth,
    companion_size: PaneSize,
    agent_split: PaneSize,
    tuicr_split: PaneSize,
    pub(super) show_queue: bool,
    queue_size: PaneSize,
    show_local_queue: bool,
    #[cfg(collie_webview)]
    show_report_queue: bool,
    pub(super) show_agent: bool,
    pub(super) show_questions: bool,
    show_pr_context: bool,
}

impl Default for ReviewState {
    fn default() -> Self {
        Self {
            authoring: authoring::Lookup::default(),
            worker: None,
            primary: String::new(),
            server_visit: None,
            open: false,
            feed: Feed::default(),
            feed_received: false,
            feed_interval: None,
            feed_version: 0,
            queue_cache: queue::QueueCache::default(),
            queue_hint_focus: None,
            feed_error: None,
            message: None,
            filter: Filter::All,
            sort: Sort::default(),
            picker: None,
            tools_open: false,
            show_snoozed: false,
            show_held_by_bot: false,
            author_filter: None,
            query: TextEdit::new(""),
            query_open: false,
            selection: None,
            selection_revision: 0,
            preview_requests: PreviewRequests::default(),
            requested_agent: None,
            agent_serial: 0,
            agent_scroll_points: 0.0,
            agent_follow_cursor: false,
            agent_size: None,
            sent_agent_size: None,
            agent_resize_retry: None,
            requested_tuicr: None,
            parked_tuicr: None,
            parked_tuicr_pin: None,
            recent_review_terminals: VecDeque::new(),
            tuicr_pin: None,
            tuicr_serial: 0,
            tuicr_size: (80, 24),
            sent_tuicr_size: None,
            tuicr_resize_retry: None,
            taking_tuicr: false,
            tuicr_composer: None,
            tuicr_scroll_points: 0.0,
            focus: None,
            report_origin: None,
            #[cfg(collie_webview)]
            draft_report_id: None,
            #[cfg(collie_webview)]
            report_selection_request: None,
            #[cfg(collie_webview)]
            report_patch_position: None,
            #[cfg(collie_webview)]
            report_resume: None,
            #[cfg(collie_webview)]
            report_scope_resume: None,
            report_files: None,
            hunk_focus: None,
            epic_origin: false,
            epic_story: None,
            today_origin: None,
            preferred_agent: None,
            question_agent: None,
            expanded_question: None,
            parked_agent: None,
            show_agent_picker: false,
            launch_receipt: None,
            request: 0,
            patch_revision: 0,
            syntax: syntax::Colorer::default(),
            thread_preview: None,
            thread_anchors: thread_marks::Anchors::default(),
            local_comments: local_comments::Comments::default(),
            gaps: context_gaps::ContextGaps::default(),
            patch_stream: patch_stream::Cache::default(),
            patch_scroll_height: 0.0,
            viewed_revision: 0,
            file_progress: progress::Cache::default(),
            unviewed_only: false,
            draft_revision: 0,
            code_quote: drafts::CodeQuote::default(),
            draft_panel: None,
            deleted_drafts: Vec::new(),
            draft_source_position: None,
            draft_library_position: None,
            pending_draft_source: None,
            draft_owner: None,
            recent_visits: reading_position::Recent::default(),
            pinned_restore_position: None,
            question_marks: anchor_marks::Cache::default(),
            pending: false,
            pending_pinned_diff: false,
            pending_tuicr: false,
            worktree_actions: worktree_actions::Controls::default(),
            editor: worktree_editor::Editor::default(),
            local_context: PatchContext::default(),
            pending_context: None,
            local_range: None,
            detail: Detail::Overview,
            overview: None,
            overview_columns: false,
            discussion_exposure: overview::Exposure::default(),
            overview_thread: None,
            file: 0,
            file_epoch: 0,
            highlight: None,
            visible_rows: 0..0,
            visible_context: None,
            visible_patch: None,
            display: PatchDisplay::default(),
            finder: diff::Finder::default(),
            touch_code_selection: None,
            patch_options_open: false,
            patch_options_from_patch: false,
            patch_options_group: None,
            patch_options_filter: None,
            file_picker: None,
            file_picker_request: None,
            file_rail_size: PaneSize::default(),
            file_rail_height: 0,
            compact_patch: false,
            agent_header_width: agent::HeaderWidth::default(),
            companion_size: PaneSize::default(),
            agent_split: PaneSize::default(),
            tuicr_split: PaneSize::default(),
            show_queue: true,
            queue_size: PaneSize::default(),
            show_local_queue: false,
            #[cfg(collie_webview)]
            show_report_queue: false,
            show_agent: true,
            show_questions: false,
            show_pr_context: false,
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct PatchVisit {
    selection_revision: u64,
    patch_revision: u64,
    file: usize,
    highlight: Option<usize>,
}

impl ReviewState {
    pub(crate) fn patch_visit(&self) -> PatchVisit {
        PatchVisit {
            selection_revision: self.selection_revision,
            patch_revision: self.patch_revision,
            file: self.file,
            highlight: self.highlight,
        }
    }

    pub(super) fn came_from_epic(&self) -> bool {
        self.open && self.epic_origin
    }

    pub(super) fn remember_epic_story(&mut self, origin: crate::epic_ui::StoryReview) {
        self.epic_story = Some(origin);
    }

    pub(super) fn take_epic_story(&mut self) -> Option<crate::epic_ui::StoryReview> {
        self.epic_story.take()
    }

    pub(super) fn take_today_origin(&mut self) -> Option<crate::today_ui::ReviewReturn> {
        self.today_origin.take()
    }

    pub(super) fn start_syntax(&mut self, wake: impl Fn() + Send + 'static) {
        self.syntax.start(wake);
    }

    fn poll_syntax(&mut self) -> bool {
        let active = match &self.detail {
            Detail::Diff(diff) if self.open && self.file < diff.files.len() => {
                Some(((self.patch_revision, self.file), diff))
            }
            _ => None,
        };
        self.syntax.poll(active)
    }

    pub(crate) fn refresh_members(&mut self, hq: &collie::hq::Worker) {
        if let Some(reader) = &self.worker {
            reader.refresh_members(hq);
        }
    }

    pub(super) fn replace_reader(&mut self, worker: Option<Worker>) {
        local_comments::interrupted(self);
        self.gaps.interrupted();
        if let Some(connected) = &worker {
            self.primary = connected.primary_server().to_owned();
        }
        self.worker = worker;
        self.feed_interval = None;
        if self.pending && self.worker.is_none() {
            self.message = Some("The Review connection was interrupted.".into());
        }
        if self.pending {
            self.tuicr_pin = None;
        }
        self.pending = false;
        self.pending_pinned_diff = false;
        self.pending_tuicr = false;
        self.editor.reset();
        self.file_picker_request = None;
        self.pinned_restore_position = None;
        self.pending_context = None;
    }

    pub(super) fn feed(&self) -> &Feed {
        &self.feed
    }

    pub(super) fn parked_review_terminals(&self) -> impl Iterator<Item = &Target> {
        self.feed
            .review_terminals
            .iter()
            .chain(self.feed.open_diffs.iter().map(|item| &item.target))
            .chain(self.recent_review_terminals.iter())
    }

    pub(super) fn github_feed_delayed(&self) -> bool {
        self.github_feed_errors().next().is_some()
    }

    fn github_feed_errors(&self) -> impl Iterator<Item = &str> {
        self.feed_error
            .iter()
            .map(String::as_str)
            .chain(self.feed.errors_for(FeedSource::GitHub))
    }

    pub(super) fn file(&self) -> Option<&FileDiff> {
        self.patch_file(self.file)
    }

    fn patch_file(&self, index: usize) -> Option<&FileDiff> {
        match &self.detail {
            Detail::Diff(diff) => diff.files.get(index),
            _ => None,
        }
    }

    #[cfg(collie_webview)]
    pub(crate) fn draft_revision(&self) -> u64 {
        self.draft_revision
    }

    #[cfg(collie_webview)]
    pub(crate) fn report_origin(&self) -> Option<&crate::reports::Binding> {
        self.report_origin.as_ref()
    }

    fn report_file_missing(&self) -> bool {
        self.report_origin.is_some()
            && matches!(&self.detail, Detail::Diff(diff) if self.file >= diff.files.len())
    }

    fn can_pick_report_file(&self) -> bool {
        self.report_files.is_some()
            || matches!(&self.detail, Detail::Diff(diff) if !diff.files.is_empty())
    }

    fn scoped_report_files(&self) -> Option<&ReportFiles> {
        self.report_files.as_ref().filter(|group| !group.show_all)
    }

    fn linked_patch_expanded(&self) -> Option<bool> {
        let group = self.report_files.as_ref()?;
        let Detail::Diff(diff) = &self.detail else {
            return None;
        };
        (group.narrows(diff) && !group.indices.is_empty()).then_some(group.show_all)
    }

    fn includes_report_file(&self, index: usize) -> bool {
        self.scoped_report_files()
            .is_none_or(|group| group.rail.binary_search(&index).is_ok())
    }

    fn report_file(&self, index: usize) -> Option<&ReportFile> {
        self.scoped_report_files()?.file(index)
    }

    fn patch_file_scope(&self) -> Option<&Rc<[usize]>> {
        self.hunk_focus
            .as_ref()
            .map(|focus| &focus.files)
            .or_else(|| self.scoped_report_files().map(|group| &group.rail))
    }

    fn patch_hunk_scope(&self, file: usize) -> Option<&[Range<usize>]> {
        if let Some(focus) = &self.hunk_focus
            && focus.files[0] == file
        {
            return Some(std::slice::from_ref(&focus.hunk));
        }
        self.report_file(file)
            .map(|selection| selection.hunks.as_slice())
    }

    fn includes_patch_file(&self, index: usize) -> bool {
        self.patch_file_scope()
            .is_none_or(|scope| scope.binary_search(&index).is_ok())
    }

    fn includes_patch_line(&self, file: usize, line: usize) -> bool {
        self.hunk_focus.as_ref().map_or_else(
            || self.includes_report_line(file, line),
            |focus| focus.files[0] == file && focus.hunk.contains(&line),
        )
    }

    fn shows_patch_context(&self, file: usize) -> bool {
        self.includes_patch_file(file)
            && self
                .patch_hunk_scope(file)
                .is_none_or(<[Range<usize>]>::is_empty)
    }

    fn focusable_hunk(&self) -> Option<(usize, Range<usize>)> {
        let file = self.file().filter(|_| !self.pending)?;
        let line = self
            .highlight
            .or_else(|| self.top_patch_line())
            .filter(|&line| self.includes_report_line(self.file, line))
            .or_else(|| {
                file.hunks
                    .iter()
                    .copied()
                    .find(|&line| self.includes_report_line(self.file, line))
            })?;
        Some((line, file.hunk_at(line)?))
    }

    fn can_toggle_hunk_focus(&self) -> bool {
        self.hunk_focus.is_some() || self.focusable_hunk().is_some()
    }

    fn clear_hunk_focus(&mut self) -> bool {
        if self.hunk_focus.take().is_none() {
            return false;
        }
        self.finder.invalidate();
        true
    }

    fn toggle_hunk_focus(&mut self, tx: &mut Tx) -> bool {
        if self.clear_hunk_focus() {
            self.reveal_hunk_focus(tx);
            return true;
        }
        let Some((line, hunk)) = self.focusable_hunk() else {
            return false;
        };
        self.set_hunk_focus(self.file, line, hunk, tx);
        true
    }

    fn focus_hunk_at(&mut self, file: usize, header: usize, tx: &mut Tx) {
        if self.pending || self.hunk_focus.is_some() || !self.includes_patch_line(file, header) {
            return;
        }
        let Some(hunk) = self
            .patch_file(file)
            .and_then(|source| source.hunk_at(header))
        else {
            return;
        };
        let line = self
            .highlight
            .filter(|line| self.file == file && hunk.contains(line))
            .unwrap_or(header);
        self.set_hunk_focus(file, line, hunk, tx);
    }

    fn set_hunk_focus(&mut self, file: usize, line: usize, hunk: Range<usize>, tx: &mut Tx) {
        if self.file != file {
            self.select_file(file, tx);
        }
        self.hunk_focus = Some(HunkFocus {
            files: Rc::from([file]),
            hunk,
        });
        self.highlight = Some(line);
        self.gaps.cursor = None;
        self.thread_preview = None;
        self.finder.invalidate();
        self.reveal_hunk_focus(tx);
    }

    fn reveal_hunk_focus(&self, tx: &mut Tx) {
        tx.clear_text_selection();
        self.reveal_file(tx);
        self.reveal(tx);
        tx.focus_when_shown(self.patch_keyboard_target(), tx.by_keys());
    }

    fn includes_report_line(&self, file: usize, line: usize) -> bool {
        self.includes_report_file(file)
            && self.report_file(file).is_none_or(|selection| {
                selection.hunks.is_empty()
                    || selection.hunks.iter().any(|hunk| hunk.contains(&line))
            })
    }

    fn patch_rows(&self, file: &FileDiff) -> PatchRows {
        self.file_patch_rows(self.file, file)
    }

    fn file_patch_rows(&self, index: usize, file: &FileDiff) -> PatchRows {
        let gaps = if self.gaps.enabled() {
            file.gaps.as_slice()
        } else {
            &[]
        };
        PatchRows::new(
            file,
            self.split(),
            self.patch_hunk_scope(index),
            gaps.iter()
                .copied()
                .enumerate()
                .map(|(gap_index, gap)| self.gaps.rows(index, gap_index, gap)),
        )
    }

    fn report_position(&self, index: usize) -> (Option<usize>, Option<&'static str>) {
        let (Some(group), Detail::Diff(diff)) = (self.scoped_report_files(), &self.detail) else {
            return (None, None);
        };
        let fallback = group.file(index).and_then(|file| file.first_line);
        if linked_file(diff, group.primary.file()) == Some(index) {
            let (line, message) = group.primary.row(&diff.files[index]);
            if line.is_none() && message.is_some() && fallback.is_some() {
                return (
                    fallback,
                    Some("The linked line couldn't be matched. Showing the other linked hunks."),
                );
            }
            return (line, message);
        }
        (fallback, None)
    }

    fn toggle_report_scope(&mut self, tx: &mut Tx) {
        self.clear_hunk_focus();
        let Some(group) = &mut self.report_files else {
            return;
        };
        group.show_all = !group.show_all;
        self.finder.invalidate();
        let first = (!group.show_all)
            .then(|| group.indices.first().copied())
            .flatten();
        if let Some(index) = first
            && !self
                .highlight
                .is_some_and(|line| self.includes_report_line(self.file, line))
        {
            self.select_file(index, tx);
            let (line, message) = self.report_position(index);
            self.highlight = line;
            self.message = message.map(str::to_owned);
        }
        self.reveal_file(tx);
        if self.highlight.is_some() {
            self.reveal(tx);
        } else {
            self.align_file(tx);
        }
        tx.focus_when_shown(self.patch_keyboard_target(), tx.by_keys());
    }

    fn reveal_report_line(&mut self, line: usize) {
        if !self.includes_patch_line(self.file, line) {
            self.clear_hunk_focus();
        }
        if !self.includes_report_line(self.file, line)
            && let Some(group) = &mut self.report_files
        {
            group.show_all = true;
            self.finder.invalidate();
        }
    }

    fn scoped_file_rail(&self) -> Option<&Rc<[usize]>> {
        self.patch_file_scope().filter(|files| !files.is_empty())
    }

    fn show_open_file_in_rail(&mut self) {
        if let Some(group) = &mut self.report_files
            && !group.indices.contains(&self.file)
        {
            group.show_all = true;
            self.finder.invalidate();
        }
    }

    fn patch_keyboard_target(&self) -> &'static str {
        if self.report_file_missing() && self.can_pick_report_file() {
            diff::REPORT_FILE_PICKER
        } else {
            match self.file() {
                Some(file) if file.lines.is_empty() && !self.has_continuous_files() => {
                    diff::METADATA
                }
                Some(_) => diff::SCROLL,
                None => patch_toolbar::OPTIONS,
            }
        }
    }

    fn has_continuous_files(&self) -> bool {
        self.patch_file_scope().map_or_else(
            || matches!(&self.detail, Detail::Diff(diff) if diff.files.len() > 1),
            |files| files.len() > 1,
        )
    }

    fn split(&self) -> bool {
        self.display.layout == Layout::Split
            || (self.display.layout == Layout::Auto
                && sizing::code_column_width(self, self.patch_width(), self.show_file_rail())
                    >= diff::minimum_reading_width(true))
    }

    fn patch_width(&self) -> f32 {
        f32::from(self.file_rail_size.viewport().unwrap_or_default())
    }

    fn show_file_rail(&self) -> bool {
        self.show_file_rail_at(self.patch_width())
    }

    fn show_file_rail_at(&self, width: f32) -> bool {
        match self.display.file_rail() {
            FileRail::Auto => {
                matches!(&self.detail, Detail::Diff(diff) if diff.files.len() > 1)
                    && self.patch_file_scope().is_none_or(|files| files.len() > 1)
                    && sizing::code_column_width(self, width, true)
                        >= diff::minimum_reading_width(self.display.layout == Layout::Split)
            }
            FileRail::Hidden => false,
            FileRail::Visible => true,
        }
    }

    fn selection_key(&self) -> Option<&str> {
        self.selection.as_ref().and_then(Selection::key)
    }

    #[cfg(collie_webview)]
    pub(crate) fn report_only(&self) -> bool {
        matches!(self.selection, Some(Selection::Report(_)))
    }

    // Keep hosted navigation and notes local to their originating Review feed.
    // Local patches and reports already carry their terminal's qualified ID.
    fn hosted_key<'a>(&self, key: &'a str) -> Cow<'a, str> {
        if self.primary.is_empty() {
            Cow::Borrowed(key)
        } else {
            Cow::Owned(collie::server_id::qualify(&self.primary, key))
        }
    }

    fn draft_scope(&self) -> Option<drafts::Scope<'_>> {
        if let Some(key) = self.selection_key() {
            return Some(drafts::Scope::new(self.hosted_key(key), None));
        }
        match self.selection.as_ref()? {
            #[cfg(collie_webview)]
            Selection::Report(id) => Some(drafts::Scope::new(
                Cow::Owned(drafts::report_scope(id)),
                None,
            )),
            Selection::Local { target, root, .. } => {
                let terminal_key = format!("worktree:{}:{root}", target.block);
                if let Some(owner) = &self.draft_owner {
                    Some(drafts::Scope::new(
                        Cow::Owned(format!("worktree-agent:{owner}:{root}")),
                        Some(terminal_key),
                    ))
                } else {
                    Some(drafts::Scope::new(Cow::Owned(terminal_key), None))
                }
            }
            Selection::Worktree(slug) => {
                let pinned = self.worktree()?.pinned_range.as_ref()?;
                Some(drafts::Scope::new(
                    Cow::Owned(collie::server_id::qualify(&self.primary, &format!(
                        "review-worktree:{slug}:{}:{}",
                        pinned.base, pinned.head
                    ))),
                    None,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn is_local_diff(&self) -> bool {
        matches!(self.selection, Some(Selection::Local { .. }))
    }

    pub(crate) fn worktree_editor_target(&self) -> Option<(&Target, &str)> {
        match self.selection.as_ref()? {
            Selection::Local {
                target,
                root,
                scope:
                    DiffScope::Unstaged
                    | DiffScope::Untracked(_)
                    | DiffScope::Conflict { .. }
                    | DiffScope::Tracked { staged: false, .. }
                    | DiffScope::ReportFiles {
                        patch: ReportPatch::Unstaged | ReportPatch::Untracked,
                        ..
                    },
            } => Some((target, root)),
            _ => None,
        }
    }

    fn queue_visible(&self) -> bool {
        #[cfg(collie_webview)]
        if self.report_only() {
            return self.show_report_queue;
        }
        if let Some(group) = &self.report_files {
            group.show_queue
        } else if self.is_local_diff() {
            self.show_local_queue
        } else {
            self.show_queue
        }
    }

    fn questions_visible(&self) -> bool {
        self.report_files
            .as_ref()
            .map_or(self.show_questions, |group| group.show_questions)
    }

    fn set_questions_visible(&mut self, visible: bool) {
        if let Some(group) = &mut self.report_files {
            group.show_questions = visible;
        } else {
            self.show_questions = visible;
        }
    }

    fn selected_pull(&self) -> Option<&Pull> {
        let key = self.selection_key()?;
        self.feed.pulls.iter().find(|pull| pull.key == key)
    }

    fn local_checkout(&self) -> Option<(&str, &DiffScope)> {
        let Some(Selection::Local { root, scope, .. }) = self.selection.as_ref() else {
            return None;
        };
        let checkout = std::path::Path::new(root)
            .file_name()
            .and_then(|part| part.to_str())
            .unwrap_or(root);
        Some((checkout, scope))
    }

    fn source_title(&self) -> Cow<'_, str> {
        if let Some(title) = self
            .selected_pull()
            .map(|pull| pull.title.as_str())
            .or_else(|| {
                self.overview
                    .as_ref()?
                    .as_ref()
                    .ok()
                    .map(|pr| pr.title.as_str())
            })
            .or_else(|| self.worktree().map(|review| review.title.as_str()))
        {
            return Cow::Borrowed(title);
        }
        if let Some((checkout, scope)) = self.local_checkout() {
            if let Some(title) = scope.comparison_title() {
                return title.into();
            }
            return match scope {
                DiffScope::Tracked { path, .. }
                | DiffScope::CommittedFile { path, .. }
                | DiffScope::Untracked(path)
                | DiffScope::Conflict { path, .. } => escaped_path(path),
                _ => escaped_path(checkout),
            };
        }
        Cow::Borrowed(self.selection_key().unwrap_or("Saved review unavailable"))
    }

    pub(super) fn has_new_feedback(&self, key: &str) -> bool {
        self.feed.pulls.iter().any(|pull| {
            pull.key == key
                && pull.lane == Lane::Mine
                && pull.unanswered.is_some_and(|count| count > 0)
        })
    }

    fn worktree(&self) -> Option<&AgentReview> {
        let Selection::Worktree(slug) = self.selection.as_ref()? else {
            return None;
        };
        self.feed.agent_reviews.iter().find(|r| r.slug == *slug)
    }

    fn has_native_patch(&self) -> bool {
        self.selection_key().is_some()
            || self
                .worktree()
                .is_some_and(|entry| entry.pinned_range.is_some())
    }

    fn can_copy_line_context(&self) -> bool {
        self.is_local_diff() || self.has_native_patch()
    }

    fn saved_review(&self) -> Option<&str> {
        let selected = self.selection.as_ref()?;
        match selected {
            Selection::Saved { slug, .. } => self
                .feed
                .registry
                .iter()
                .find(|r| r.slug == *slug)
                .map(|r| r.slug.as_str()),
            Selection::Pull(key) => {
                let mut matches = self.feed.registry.iter().filter(|r| &r.key == key);
                let entry = matches.next()?;
                matches.next().is_none().then_some(entry.slug.as_str())
            }
            Selection::Worktree(_) => self
                .worktree()
                .filter(|row| row.health == "current")
                .map(|row| row.slug.as_str()),
            Selection::Local { .. } => None,
            #[cfg(collie_webview)]
            Selection::Report(_) => None,
        }
    }

    fn context_cursor(&self) -> Option<context_gaps::Cursor> {
        self.gaps.cursor.filter(|cursor| {
            self.highlight.is_none()
                && cursor.file == self.file
                && self.shows_patch_context(cursor.file)
                && self
                    .gaps
                    .line_by_number(cursor.file, cursor.gap, cursor.number)
                    .is_some()
        })
    }

    fn context_position(&self, rows: &PatchRows) -> Option<usize> {
        let cursor = self.context_cursor()?;
        let (tail, offset) = self.gaps.locate(cursor.file, cursor.gap, cursor.number)?;
        rows.context_position(cursor.gap, tail, offset)
    }

    fn reveal(&self, tx: &mut Tx) {
        if let (Some(file), Some(line)) = (self.file(), self.highlight) {
            let row = diff_key(self.file, file.row(line, self.split()));
            if self.finder.reveal_mark(self, &row, tx) {
                return;
            }
            if !file
                .lines
                .get(line)
                .is_some_and(|line| diff::reveal_code_quote(self, self.file, &row, line, tx))
            {
                self.align_line(file, line, tx);
            }
        } else if let Some(cursor) = self.context_cursor() {
            let row = cursor.key();
            if self.finder.reveal_mark(self, &row, tx) {
                return;
            }
            if !self
                .gaps
                .line_by_number(cursor.file, cursor.gap, cursor.number)
                .is_some_and(|line| diff::reveal_code_quote(self, cursor.file, &row, line, tx))
            {
                tx.scroll_into_view_in(diff::SCROLL, row);
            }
        }
    }

    fn align_line(&self, file: &FileDiff, line: usize, tx: &mut Tx) {
        let row = file.row(line, self.split());
        if self.has_continuous_files() {
            let preceding = self.patch_rows(file).before(row);
            let inset = ((preceding + 1) as f32 * diff::line_height(self))
                .min(self.patch_scroll_height / 3.0);
            tx.scroll_key_to(diff_key(self.file, row), inset);
        } else {
            tx.scroll_center_in_instant(diff::SCROLL, diff_key(self.file, row));
        }
    }

    fn align_file(&self, tx: &mut Tx) {
        let Some(file) = self.file() else {
            return;
        };
        let room_for_headers = 3.0 * diff::line_height(self) + 7.0;
        if self.has_continuous_files()
            && !self.show_file_rail()
            && self.patch_scroll_height > 0.0
            && self.patch_scroll_height < room_for_headers
        {
            let rows = self.patch_rows(file);
            let first_code = (0..rows.len()).find_map(|index| {
                let DisplayRow::Patch(row) = rows.display(index)? else {
                    return None;
                };
                let line = &file.lines[file.patch_line_at(row, self.split())?];
                (line.old.is_some() || line.new.is_some()).then_some(row)
            });
            if let Some(row) = first_code {
                // The sticky path already names the file above a short keyboard.
                tx.scroll_key_to(diff_key(self.file, row), 0.0);
                return;
            }
        }
        tx.scroll_key_to(diff::patch_header_key(self.file), 0.0);
    }

    fn top_patch_line(&self) -> Option<usize> {
        let row = self.visible_rows.start;
        (row > 0)
            .then(|| self.file()?.patch_line_at(row, self.split()))
            .flatten()
    }

    fn top_context(&self) -> Option<context_gaps::Cursor> {
        self.visible_context.filter(|cursor| {
            cursor.file == self.file
                && self.shows_patch_context(cursor.file)
                && self
                    .gaps
                    .line_by_number(cursor.file, cursor.gap, cursor.number)
                    .is_some()
        })
    }

    fn keep_patch_position(&self, line: Option<usize>, tx: &mut Tx) {
        let top = self.top_context();
        if (self.highlight.is_some() || self.context_cursor().is_some())
            && (self.selection_visible() || top.is_none())
        {
            self.reveal(tx);
        } else if let Some(cursor) = top {
            tx.scroll_key_to(cursor.key(), 0.0);
        } else if self.has_continuous_files() {
            if let Some((file, line)) = self.file().zip(line) {
                tx.scroll_key_to(diff_key(self.file, file.row(line, self.split())), 0.0);
            } else {
                self.align_file(tx);
            }
        }
    }

    fn selection_visible(&self) -> bool {
        self.visible_patch
            .as_ref()
            .is_some_and(|viewport| viewport.selection_visible(self))
    }

    fn reveal_file(&self, tx: &mut Tx) {
        if self.file().is_some() {
            tx.scroll_into_view_in(FILE_SCROLL, file_key(self.file));
        }
    }

    fn update_viewport_file(
        &mut self,
        index: usize,
        visible: std::ops::Range<usize>,
        context: Option<context_gaps::Cursor>,
    ) -> bool {
        let changed = self.file != index;
        if changed {
            self.file = index;
            self.file_epoch = self.file_epoch.wrapping_add(1);
            self.highlight = None;
            self.gaps.cursor = None;
            self.code_quote.reset();
            self.thread_preview = None;
            self.local_comments.file_changed();
            self.poll_syntax();
        }
        self.visible_rows = visible;
        self.visible_context = context.filter(|cursor| cursor.file == index);
        changed
    }

    fn select_file(&mut self, index: usize, tx: &mut Tx) -> bool {
        if let Detail::Diff(diff) = &self.detail
            && diff.files.get(index).is_some()
        {
            if self.file != index {
                self.clear_hunk_focus();
            }
            if self.touch_code_selection.take().is_some() {
                tx.clear_text_selection();
            }
            self.file = index;
            self.file_epoch = self.file_epoch.wrapping_add(1);
            self.show_open_file_in_rail();
            self.highlight = None;
            self.thread_preview = None;
            self.local_comments.file_changed();
            self.visible_rows = 0..0;
            self.visible_context = None;
            self.visible_patch = None;
            self.message = None;
            self.reveal_file(tx);
            self.poll_syntax();
            true
        } else {
            false
        }
    }

    fn set_file(&mut self, index: usize, tx: &mut Tx) {
        let previous = self.patch_keyboard_target();
        let focused =
            matches!(previous, diff::SCROLL | diff::METADATA) && tx.focused() == Some(previous);
        let changing_file = self.file != index;
        if self.select_file(index, tx) {
            if self.finder.active_in_file() {
                self.find_in_diff(false, tx);
            } else if changing_file {
                let (line, message) = self.report_position(index);
                self.highlight = line;
                self.message = message.map(str::to_owned);
                self.reveal(tx);
            }
            if self.highlight.is_none() {
                self.align_file(tx);
            }
            let next = self.patch_keyboard_target();
            if focused && previous != next {
                tx.focus_when_shown(next, tx.by_keys());
            }
        }
    }

    fn step_file(&mut self, next: bool, tx: &mut Tx) -> bool {
        let index = if let Some(scope) = self.patch_file_scope() {
            let mut files = scope.iter().copied();
            if next {
                files.find(|&index| index > self.file)
            } else {
                files.rfind(|&index| index < self.file)
            }
        } else if next {
            self.file.checked_add(1)
        } else {
            self.file.checked_sub(1)
        };
        let Some(index) = index.filter(|&index| self.patch_file(index).is_some()) else {
            return false;
        };
        self.set_file(index, tx);
        true
    }

    fn step_line(&mut self, next: bool, tx: &mut Tx) -> bool {
        enum LineCursor {
            Patch {
                file: usize,
                row: usize,
                line: usize,
            },
            Context(context_gaps::Cursor),
        }

        let Detail::Diff(diff) = &self.detail else {
            return false;
        };
        let Some(file) = diff.files.get(self.file) else {
            return false;
        };
        let stream = patch_stream::current(self, diff);
        let Some((offset, rows)) = stream.file_section(self.file) else {
            return false;
        };
        let split = self.split();
        let current = self.context_position(rows).or_else(|| {
            self.highlight
                .map(|line| rows.before(file.row(line, split)))
        });
        let start = match (current, next) {
            (Some(row), true) => Some(offset + row + 1),
            (Some(row), false) => (offset + row).checked_sub(1),
            (None, true) if self.visible_rows.start == 0 => Some(offset),
            (None, true) => Some(
                offset
                    + rows
                        .before(self.visible_rows.start)
                        .min(rows.len().saturating_sub(1)),
            ),
            (None, false) if rows.len() == 0 => offset.checked_sub(2),
            (None, false) => Some(offset + rows.before(self.visible_rows.end).saturating_sub(1)),
        };
        let Some(start) = start else {
            return false;
        };
        let code = |index| {
            let (file, row) = stream.row(index)?;
            match row? {
                DisplayRow::Patch(row) => Some(LineCursor::Patch {
                    file,
                    row,
                    line: diff.files[file].code_line_at(row, split)?,
                }),
                DisplayRow::Context { gap, tail, offset } => {
                    Some(LineCursor::Context(context_gaps::Cursor {
                        file,
                        gap,
                        number: self.gaps.line(file, gap, tail, offset)?.new?,
                    }))
                }
                DisplayRow::Gap(_) => None,
            }
        };
        let next_line = if next {
            (start..stream.len()).find_map(code)
        } else {
            (0..=start).rev().find_map(code)
        };
        match next_line {
            Some(LineCursor::Patch { file, row, line }) => {
                if file != self.file {
                    self.select_file(file, tx);
                }
                self.highlight = Some(line);
                self.gaps.cursor = None;
                tx.scroll_into_view_in(diff::SCROLL, diff_key(file, row));
            }
            Some(LineCursor::Context(cursor)) => {
                if cursor.file != self.file {
                    self.select_file(cursor.file, tx);
                }
                self.highlight = None;
                self.gaps.cursor = Some(cursor);
                tx.scroll_into_view_in(diff::SCROLL, cursor.key());
            }
            None => return false,
        }
        true
    }

    fn step_hunk(&mut self, next: bool, tx: &mut Tx) -> bool {
        let Some((file, line)) = self.hunk_destination(next) else {
            return false;
        };
        if self.hunk_focus.is_some() {
            let Some(hunk) = self.patch_file(file).and_then(|file| file.hunk_at(line)) else {
                return false;
            };
            self.set_hunk_focus(file, line, hunk, tx);
            return true;
        }
        if file != self.file {
            self.select_file(file, tx);
        }
        self.highlight = Some(line);
        self.gaps.cursor = None;
        self.reveal(tx);
        true
    }

    fn hunk_destination(&self, next: bool) -> Option<(usize, usize)> {
        let file = self.file()?;
        let current = self
            .hunk_focus
            .as_ref()
            .map(|focus| focus.hunk.start)
            .or(self.highlight)
            .or_else(|| file.patch_line_at(self.visible_rows.start, self.split()));
        let mut hunks = file
            .hunks
            .iter()
            .copied()
            .filter(|&line| self.includes_report_line(self.file, line));
        let target = if next {
            hunks.find(|&line| current.is_none_or(|start| line > start))
        } else {
            hunks.rfind(|&line| current.is_none_or(|start| line < start))
        };
        target
            .map(|line| (self.file, line))
            .or_else(|| self.neighboring_hunk(next))
    }

    fn neighboring_hunk(&self, next: bool) -> Option<(usize, usize)> {
        let Detail::Diff(diff) = &self.detail else {
            return None;
        };
        let linked_hunk = |index: usize| {
            if !self.includes_report_file(index) {
                return None;
            }
            let mut hunks = diff.files[index]
                .hunks
                .iter()
                .copied()
                .filter(|&line| self.includes_report_line(index, line));
            let line = if next {
                hunks.next()
            } else {
                hunks.next_back()
            };
            line.map(|line| (index, line))
        };
        if next {
            (self.file.saturating_add(1)..diff.files.len()).find_map(linked_hunk)
        } else {
            (0..self.file.min(diff.files.len()))
                .rev()
                .find_map(linked_hunk)
        }
    }
}

impl State {
    pub(super) fn reset_review_connection(&mut self) {
        self.release_review_server();
        self.review = ReviewState {
            syntax: std::mem::take(&mut self.review.syntax),
            patch_revision: self.review.patch_revision.wrapping_add(1),
            selection_revision: self.review.selection_revision.wrapping_add(1),
            display: self.command.patch_display(),
            sort: self.command.review_sort(),
            show_queue: self.command.review_show_queue(),
            show_agent: self.command.review_show_agent(),
            show_questions: self.command.review_show_questions(),
            ..ReviewState::default()
        };
    }

    pub(crate) fn review_feed_interval(&self) -> Option<Duration> {
        if self.show_notifications || self.epic.open || self.today.open {
            None
        } else if self.review.open || self.inspecting_pulls() {
            Some(Duration::from_secs(2))
        } else if !self.attention.review_links.is_empty()
            && crate::command_ui::pane_sizes::Pane::Sidebar.visible(self)
        {
            Some(Duration::from_secs(12))
        } else {
            None
        }
    }

    pub(super) fn sync_review_feed(&mut self) -> bool {
        let desired = self.review_feed_interval();
        if desired == self.review.feed_interval {
            return false;
        }
        let Some(worker) = &self.review.worker else {
            return false;
        };
        match worker.send(Action::Watch(desired)) {
            Ok(()) => self.review.feed_interval = desired,
            Err(error) => {
                let error = error.to_string();
                if self.review.feed_error.as_ref() != Some(&error) {
                    self.review.feed_error = Some(error);
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn show_review(&mut self, tx: &mut Tx) {
        self.enter_review(tx);
        self.restore_review_bookmark();
    }

    fn restore_review_bookmark(&mut self) {
        if !self.review.open
            || self.review.worker.is_none()
            || self.review.selection.is_some()
            || !self.review.query.text.trim().is_empty()
        {
            return;
        }
        let Some(mut bookmark) = self.command.last_review().cloned() else {
            return;
        };
        if collie::server_id::server_of(&bookmark.key) != self.review.primary {
            return;
        }
        bookmark.key = collie::server_id::local(&bookmark.key).to_owned();
        if let Some(pinned) = &bookmark.pinned {
            let Some(entry) = self
                .review
                .feed
                .agent_reviews
                .iter()
                .find(|entry| entry.slug == bookmark.key)
            else {
                // Local review registration can arrive after the first provider snapshot.
                return;
            };
            let same_range = entry.pinned_range.as_ref() == Some(pinned);
            self.select_review(Selection::Worktree(bookmark.key));
            if same_range && bookmark.native {
                self.request_review();
                if self.review.pending_pinned_diff {
                    self.review.pinned_restore_position = bookmark.position;
                }
            } else if same_range {
                bookmark.companions.park(&mut self.review);
                self.sync_review_previews();
            } else if bookmark.native {
                self.review.message = Some(
                    "The recorded commits changed. Open Native diff for the current range.".into(),
                );
            } else {
                self.review.message =
                    Some("The recorded commits changed. Open tuicr for the current range.".into());
            }
            #[cfg(collie_webview)]
            if same_range {
                self.review.report_resume = bookmark.report.map(|report| (report, self.terminal_interaction_revision));
            }
            return;
        }
        let selection = Selection::Pull(bookmark.key);
        if let Some(position) = bookmark.position {
            self.review
                .recent_visits
                .remember_position(&selection, position);
        }
        self.select_review(selection);
        bookmark.companions.park(&mut self.review);
        #[cfg(collie_webview)]
        {
            self.review.report_scope_resume = bookmark.report_scope
                .filter(|_| bookmark.native)
                .map(|scope| (scope, self.terminal_interaction_revision));
        }
        if bookmark.native {
            #[cfg(collie_webview)]
            let deferred = self.review.report_scope_resume.is_some();
            #[cfg(not(collie_webview))]
            let deferred = false;
            if !deferred {
                self.request_review();
            }
        }
        self.sync_review_previews();
        #[cfg(collie_webview)]
        {
            self.review.report_resume = bookmark.report.map(|report| (report, self.terminal_interaction_revision));
        }
    }

    #[cfg(collie_webview)]
    pub(super) fn poll_review_report_bookmark(&mut self, tx: &mut Tx) -> bool {
        if self.review.report_scope_resume.is_some() {
            return self.poll_review_report_scope();
        }
        let Some((_, interaction)) = self.review.report_resume.as_ref() else {
            return false;
        };
        if !self.review.open
            || self.html.opening_report_or_document()
            || !self.review_detail_visible()
            || self.terminal_interaction_revision != *interaction
        {
            self.review.report_resume = None;
            return false;
        }
        if self.review.pending
            || !self.attention_loaded
            || self.hq_error.is_some()
            || !self.snapshot.catalog_loaded
            || self.snapshot.catalog_error.is_some()
            || !matches!(self.snapshot.connection, Connection::Online(_))
            || crate::command_ui::workspace_overlay_open(self)
            || self.review_report_covered()
        {
            return false;
        }
        let (bookmark, _) = self.review.report_resume.take().expect("Checked pending report");
        let Some(link) = collie::report_link::ReportLink::parse(&bookmark.address) else {
            return false;
        };
        let Some(binding) = self.agent_report() else {
            return false;
        };
        if binding.target != bookmark.target
            || collie::server_id::local(&binding.id) != link.id
            || !self.show_report_in_review(binding.clone(), tx)
        {
            return false;
        }
        crate::local_html::revisit_report_location(
            self,
            &binding,
            link.page,
            bookmark.section.as_deref().or(link.section),
            bookmark.reading.as_ref(),
        );
        true
    }

    #[cfg(collie_webview)]
    fn poll_review_report_scope(&mut self) -> bool {
        let Some((_, interaction)) = self.review.report_scope_resume.as_ref() else {
            return false;
        };
        if !self.review.open {
            self.review.report_scope_resume = None;
            return false;
        }
        let resume = self.terminal_interaction_revision == *interaction
            && !self.html.opening_report_or_document();
        if resume && (!self.attention_loaded
            || self.hq_error.is_some()
            || !self.snapshot.catalog_loaded
            || self.snapshot.catalog_error.is_some()
            || !matches!(self.snapshot.connection, Connection::Online(_)))
        {
            return false;
        }
        let Some((saved, _)) = self.review.report_scope_resume.take() else {
            return false;
        };
        if resume
            && let Some(key) = self.review.selection_key()
            && crate::reports::live_report_target(self, &saved.id) == Some(&saved.target)
            && crate::command_ui::pulls::task_has_review(self, &saved.target, key)
        {
            let binding = crate::reports::Binding { target: saved.target.clone(), id: saved.id.clone() };
            let return_to = saved.return_to.clone();
            if let Some(group) = saved.group(&crate::reports::Patch::Pull(key.to_owned()), &self.review.detail) {
                self.html.set_patch_return(return_to);
                self.review.report_origin = Some(binding);
                self.review.report_files = Some(group);
                self.review.report_selection_request = Some(self.selection_request);
            }
        }
        self.request_review();
        true
    }

    fn enter_review(&mut self, tx: &mut Tx) {
        self.take_active_menu_trigger();
        if !self.review.open {
            self.terminal_drag = None;
            self.review.epic_origin = self.epic.open;
        }
        self.epic.open = false;
        self.hide_report();
        if self.today.open {
            self.hide_today();
        }
        self.review.open = true;
        self.review.reveal(tx);
        if self.review.queue_visible() {
            queue::focus_filter_control(self, tx, false);
        } else {
            tx.focus("review-queue-toggle", false);
        }
        self.sync_review_previews();
    }

    pub(super) fn back_in_review(&mut self, tx: &mut Tx) -> bool {
        if self.review_detail_visible() && diff::dismiss_touch_code_selection(self, tx) {
            return true;
        }
        if self.close_visible_patch_search(tx) {
            return true;
        }
        if self.compact_layout
            && self.active_compact_review_pane() == CompactPane::Agent
            && self.review.selection.is_some()
        {
            if questions::dismiss(self, tx) {
                return true;
            }
            self.compact_review_pane = CompactPane::Detail;
            #[cfg(collie_webview)]
            if self.html.in_review() {
                tx.focus_when_shown("compact-review-detail", false);
                return true;
            }
            let focus = if matches!(self.review.detail, Detail::Diff(_)) {
                self.review.patch_keyboard_target()
            } else {
                "compact-review-detail"
            };
            tx.focus_when_shown(focus, false);
            return true;
        }
        #[cfg(collie_webview)]
        if self.review_detail_visible() && crate::local_html::back_to_patch_source(self, tx) {
            return true;
        }
        if self.review.today_origin.is_some() {
            self.back_to_today(tx);
            return true;
        }
        if self.review.came_from_epic() {
            self.show_epic(tx);
            return true;
        }
        if self.compact_layout && self.active_compact_review_pane() != CompactPane::Queue {
            self.compact_review_pane = CompactPane::Queue;
            queue::focus_filter_control(self, tx, false);
            return true;
        }
        false
    }

    pub(crate) fn patch_search_visible(&self) -> bool {
        #[cfg(collie_webview)]
        if self.html.in_review() {
            return false;
        }
        self.review.open && self.review.finder.open && self.review.file().is_some() && self.review_detail_visible()
    }

    fn close_visible_patch_search(&mut self, tx: &mut Tx) -> bool {
        if !self.patch_search_visible() {
            return false;
        }
        self.review.close_find(tx, true);
        true
    }

    pub(super) fn hide_review(&mut self, tx: &mut Tx) {
        self.terminal_drag = None;
        authoring::cancel(self);
        self.save_review_bookmark();
        self.review.open = false;
        self.review.query_open = false;
        self.review.epic_origin = false;
        self.review.epic_story = None;
        self.review.today_origin = None;
        self.clear_review_report();
        #[cfg(collie_webview)]
        if self.review.report_only() {
            self.review.selection = None;
            self.review.question_agent = None;
            self.review.preferred_agent = None;
        }
        self.review.thread_preview = None;
        self.review.draft_panel = None;
        self.review.pending_draft_source = None;
        self.review.editor.reset();
        self.review.show_agent_picker = false;
        self.review.patch_options_open = false;
        self.review.touch_code_selection = None;
        self.review.picker = None;
        self.review.tools_open = false;
        self.review.worktree_actions.dismiss();
        self.review.queue_size.cancel();
        self.review.file_rail_size.cancel();
        self.review.patch_scroll_height = 0.0;
        self.review.companion_size.cancel();
        self.review.agent_split.cancel();
        self.review.tuicr_split.cancel();
        self.review.file_picker = None;
        self.review.file_picker_request = None;
        self.sync_review_previews();
        self.release_review_server();
        tx.focus("show-review", false);
    }

    pub(super) fn open_review_for(&mut self, key: String, target: Target, tx: &mut Tx) {
        self.open_review_pr(key, tx);
        self.review.question_agent = None;
        self.prefer_review_agent(target);
    }

    fn prefer_review_agent(&mut self, target: Target) {
        self.review.preferred_agent = Some(target);
        self.review.parked_agent = None;
        self.sync_review_previews();
    }

    pub(super) fn open_epic_local_review(
        &mut self,
        slug: String,
        pinned: Option<PinnedRange>,
        tx: &mut Tx,
    ) {
        self.enter_review(tx);
        self.select_review(Selection::Worktree(slug.clone()));
        let range = pinned.or_else(|| self.review.worktree()?.pinned_range.clone());
        self.request_tuicr(saved_tuicr_source(slug, range), tx);
    }

    pub(super) fn open_local_diff(
        &mut self,
        target: Target,
        root: String,
        scope: DiffScope,
        file: Option<String>,
        tx: &mut Tx,
    ) {
        let focus = file.map(|file| Anchor::Line {
            file,
            number: None,
            old: false,
            line_text: None,
        });
        self.open_local_diff_at(target, root, scope, focus, None, tx);
    }

    fn open_local_diff_at(
        &mut self,
        target: Target,
        root: String,
        scope: DiffScope,
        focus: Option<Anchor>,
        retained_owner: Option<String>,
        tx: &mut Tx,
    ) {
        if self.review.worker.is_none() {
            return;
        }
        if !self.review.open {
            self.enter_review(tx);
        }
        let selection = Selection::Local {
            target,
            root,
            scope,
        };
        let owner = retained_owner.or_else(|| self.local_draft_owner(&selection));
        self.select_review_with_owner(selection, owner);
        self.review.local_range = None;
        self.review.focus = focus;
        self.request_review();
        if !self.review.queue_visible() {
            tx.focus("review-queue-toggle", false);
        }
    }

    fn change_local_scope(&mut self, scope: DiffScope, tx: &mut Tx) {
        let Some(Selection::Local {
            target,
            root,
            scope: current,
        }) = &self.review.selection
        else {
            return;
        };
        if &scope != current {
            let report = self.review.report_origin.take();
            let owner = self.review.draft_owner.clone();
            self.open_local_diff_at(target.clone(), root.clone(), scope, None, owner, tx);
            self.review.report_origin = report;
        }
    }

    pub(crate) fn git_bookmark_owner(&self, target: &Target) -> Option<&str> {
        self.active_terminal_agent(target)
            .filter(|agent| !agent.background_viewer)
            .map(|agent| agent.id.as_str())
    }

    pub(crate) fn resume_git_patch(&mut self, bookmark: &GitBookmark, root: &str, tx: &mut Tx) {
        let Some(target) = self.snapshot.selected.clone() else {
            return;
        };
        if self.review.worker.is_none()
            || !bookmark.matches(&target, root, self.git_bookmark_owner(&target))
        {
            return;
        }
        self.reopen_bookmarked_git_patch(bookmark, target, tx);
    }

    pub(crate) fn restore_git_workspace(&mut self, patch: &GitPatch, tx: &mut Tx) -> bool {
        let Some(target) = patch.live_target(self).cloned() else {
            return false;
        };
        let bookmark = self.command
            .git_patch(&target, &patch.root, patch.owner.as_deref())
            .filter(|saved| &saved.patch == patch)
            .cloned();
        if let Some(bookmark) = bookmark {
            #[cfg(collie_webview)]
            let report = bookmark.report.as_ref().filter(|report| report.target == target);
            self.reopen_bookmarked_git_patch(&bookmark, target, tx);
            #[cfg(collie_webview)]
            {
                self.review.report_resume = report
                    .cloned()
                    .map(|report| (report, self.terminal_interaction_revision));
            }
        } else {
            self.reopen_git_patch(patch, target, None, tx);
        }
        true
    }

    fn reopen_bookmarked_git_patch(&mut self, bookmark: &GitBookmark, target: Target, tx: &mut Tx) {
        self.reopen_git_patch(&bookmark.patch, target.clone(), Some(&bookmark.position), tx);
        #[cfg(collie_webview)]
        if let Some(saved) = bookmark.report_scope.as_ref() {
            self.restore_git_report_scope(bookmark, saved, &target, tx);
        }
    }

    #[cfg(collie_webview)]
    fn restore_git_report_scope(
        &mut self,
        bookmark: &GitBookmark,
        saved: &report_scope::Bookmark,
        target: &Target,
        tx: &mut Tx,
    ) {
        self.clear_review_report();
        if &saved.target != target || crate::reports::live_report_target(self, &saved.id) != Some(target) {
            return;
        }
        let patch = crate::reports::Patch::Worktree {
            root: bookmark.patch.root.clone(),
            scope: bookmark.patch.scope.clone(),
        };
        if let Some(group) = saved.clone().group(&patch, &self.review.detail) {
            self.html.set_patch_return(saved.return_to.clone());
            self.review.report_origin = Some(crate::reports::Binding {
                target: target.clone(),
                id: saved.id.clone(),
            });
            self.review.report_files = Some(group);
            self.review.report_selection_request = Some(self.selection_request);
            if matches!(self.review.detail, Detail::Diff(_)) {
                bookmark.position.clone().restore(&mut self.review, tx);
            }
        }
    }

    fn reopen_git_patch(
        &mut self,
        patch: &GitPatch,
        target: Target,
        position: Option<&reading_position::Position>,
        tx: &mut Tx,
    ) {
        let selection = Selection::Local {
            target,
            root: patch.root.clone(),
            scope: patch.scope.clone(),
        };
        self.enter_review(tx);
        let owner = patch
            .owner
            .clone()
            .or_else(|| self.local_draft_owner(&selection));
        self.select_review_with_owner(selection.clone(), owner);
        self.review.local_context = patch.context;
        self.review.local_range.clone_from(&patch.range);
        self.review.focus = None;
        self.request_review();
        if let Some(position) = position {
            self.review
                .recent_visits
                .remember_position(&selection, position.clone());
        }
    }

    pub(super) fn open_today_review(
        &mut self,
        key: String,
        origin: crate::today_ui::ReviewReturn,
        tx: &mut Tx,
    ) {
        self.open_review_pr(key, tx);
        self.review.today_origin = Some(origin);
    }

    pub(super) fn take_today_review_visit(&mut self) -> Option<TodayReviewVisit> {
        Some(TodayReviewVisit {
            selection: self.review.selection.clone()?,
            origin: self.review.take_today_origin()?,
            native: matches!(self.review.detail, Detail::Diff(_)),
        })
    }

    pub(super) fn resume_today_review_visit(&mut self, visit: TodayReviewVisit, tx: &mut Tx) {
        self.enter_review(tx);
        self.select_review(visit.selection);
        self.review.today_origin = Some(visit.origin);
        if visit.native && !matches!(self.review.detail, Detail::Diff(_)) && !self.review.pending {
            self.request_review();
        }
    }

    pub(super) fn open_review_pr(&mut self, key: String, tx: &mut Tx) {
        self.enter_review(tx);
        self.select_review(Selection::Pull(key));
    }

    pub(super) fn browse_review_files(&mut self, tx: &mut Tx) {
        if matches!(self.review.detail, Detail::Diff(_)) {
            if !files::open(self) {
                files::toggle(self, tx);
            }
            return;
        }
        let previous = self.review.request;
        self.request_review();
        if self.review.request != previous && self.review.pending {
            self.review.file_picker_request = Some(self.review.request);
            tx.focus_when_shown("review-back-to-epic", false);
        }
    }

    pub(super) fn review_question(&mut self, id: &str, tx: &mut Tx) {
        let Some(question) = self
            .attention
            .questions
            .iter()
            .find(|question| question.id == id)
        else {
            return;
        };
        let Some(focus) = question.review.clone() else {
            return;
        };
        let owner = question.agent.clone();
        let target = question.target.clone();
        self.open_review_pr(focus.key.clone(), tx);
        self.review.question_agent = owner;
        self.prefer_review_agent(target);
        self.review.show_agent = true;
        self.review.set_questions_visible(true);
        self.focus_question(focus, tx);
    }

    pub(super) fn open_report_review(
        &mut self,
        binding: crate::reports::Binding,
        link: crate::reports::PatchLink,
        fragment: &str,
        tx: &mut Tx,
    ) {
        tx.clear_text_selection();
        #[cfg(collie_webview)]
        self.html.park_report(&binding);
        let anchor = Anchor::Line {
            file: link.file,
            number: link.line,
            old: link.old,
            line_text: link.line_text.map(LineText::Report),
        };
        match link.patch {
            crate::reports::Patch::Pull(pr) => {
                self.open_review_for(pr, binding.target.clone(), tx);
                self.review.report_origin = Some(binding);
                self.review.report_files = Some(ReportFiles::from_link(
                    anchor.clone(),
                    link.also,
                    link.hunks,
                    &self.review.detail,
                ));
                self.focus_diff(anchor, tx);
            }
            crate::reports::Patch::Worktree { root, scope } => {
                self.open_local_diff_at(
                    binding.target.clone(),
                    root,
                    scope,
                    Some(anchor.clone()),
                    None,
                    tx,
                );
                self.review.report_origin = Some(binding);
                self.review.report_files = Some(ReportFiles::from_link(
                    anchor,
                    link.also,
                    link.hunks,
                    &self.review.detail,
                ));
            }
        }
        if let Some(group) = &mut self.review.report_files {
            group.fragment = Some(fragment.to_owned());
        }
        #[cfg(collie_webview)]
        {
            self.review.report_selection_request = Some(self.selection_request);
        }
    }

    #[cfg(collie_webview)]
    pub(crate) fn retains_parked_report(&self, report: &crate::reports::Binding) -> bool {
        self.review.open
            && self.review.report_origin.as_ref() == Some(report)
            && self.review.report_selection_request == Some(self.selection_request)
    }

    #[cfg(collie_webview)]
    pub(super) fn rebase_report_selection(&mut self, next: &collie::worker::Snapshot) {
        self.review.report_selection_request = self.review.report_origin.as_ref()
            .filter(|binding| {
                self.retains_parked_report(binding) && self.snapshot.selected == next.selected
            })
            .map(|_| next.selection_ack);
    }

    #[cfg(collie_webview)]
    pub(crate) fn agent_report(&self) -> Option<crate::reports::Binding> {
        let target = self.review_companion()?.target().clone();
        crate::ui::terminal_for(self, &target)?;
        let id = crate::reports::published(self, &target)?.id.clone();
        Some(crate::reports::Binding { target, id })
    }

    #[cfg(collie_webview)]
    pub(crate) fn displayed_review_agent_matches(&self, target: &Target) -> bool {
        self.pick_review_companion(&self.displayed_review_companions())
            .is_some_and(|agent| agent.target() == target)
    }

    #[cfg(collie_webview)]
    pub(crate) fn owns_review_report(&self, report: &crate::reports::Binding) -> bool {
        if !self.review.open {
            return false;
        }
        self.displayed_review_agent_matches(&report.target)
            || self.review.report_origin.as_ref().is_some_and(|origin| {
                origin.id == report.id
                    && self.retains_parked_report(origin)
                    && (origin.target == report.target
                        || crate::reports::live_report_target(self, &report.id)
                            == Some(&report.target))
            })
    }

    #[cfg(collie_webview)]
    fn review_report(&self) -> Option<crate::reports::Binding> {
        if !self.review.open {
            return None;
        }
        if let Some(origin) = self.review.report_origin.as_ref()
            && self.retains_parked_report(origin)
        {
            let target =
                crate::reports::live_report_target(self, &origin.id).unwrap_or(&origin.target);
            return Some(crate::reports::Binding {
                target: target.clone(),
                id: origin.id.clone(),
            });
        }
        self.agent_report()
    }

    #[cfg(collie_webview)]
    pub(crate) fn can_toggle_review_report(&self) -> bool {
        self.html.in_review() || self.review_report().is_some()
    }

    #[cfg(collie_webview)]
    pub(crate) fn review_report_covered(&self) -> bool {
        self.review.picker.is_some()
            || self.review.tools_open
            || self.review.file_picker.is_some()
            || self.review.draft_panel.is_some()
            || agent::picker_visible(self)
    }

    #[cfg(collie_webview)]
    pub(crate) fn toggle_review_report(&mut self, tx: &mut Tx) -> bool {
        if self.html.in_review() {
            return self.show_review_diff(tx);
        }
        let Some(report) = self.review_report() else {
            return false;
        };
        if !self.show_report_in_review(report, tx) {
            self.review.message = Some("Reconnect HQ to open this task report.".into());
        }
        true
    }

    #[cfg(collie_webview)]
    pub(crate) fn show_report_in_review(
        &mut self,
        report: crate::reports::Binding,
        tx: &mut Tx,
    ) -> bool {
        if !self.owns_review_report(&report)
            || !crate::local_html::show_review_binding(self, &report)
        {
            return false;
        }
        self.take_active_menu_trigger();
        self.compact_review_pane = CompactPane::Detail;
        self.review.draft_report_id = Some(report.id);
        self.review.report_patch_position =
            reading_position::ReportPatchPosition::capture(&self.review);
        if !self.review.pending && matches!(self.review.detail, Detail::Overview) {
            self.request_review();
        }
        crate::local_html::focus_returned_report(self, tx);
        true
    }

    #[cfg(collie_webview)]
    pub(crate) fn open_report_for_comment(
        &mut self,
        report: &crate::reports::Binding,
        key: Option<String>,
        owner: Option<&str>,
        tx: &mut Tx,
    ) -> bool {
        if owner.is_some_and(|owner| {
            self.live_review_conversation(owner)
                .is_none_or(|agent| agent.target != report.target)
        }) {
            return false;
        }
        self.html.park_report(report);
        self.enter_review(tx);
        self.select_review(match key {
            Some(key) => Selection::Pull(key),
            None => Selection::Report(report.id.clone()),
        });
        self.review.report_origin = Some(report.clone());
        self.review.report_selection_request = Some(self.selection_request);
        self.review.show_report_queue = false;
        if let Some(owner) = owner {
            self.select_review_conversation(owner);
        }
        self.show_report_in_review(report.clone(), tx)
    }

    #[cfg(collie_webview)]
    pub(crate) fn show_review_diff(&mut self, tx: &mut Tx) -> bool {
        let Some(binding) = self.html.review_binding().cloned() else {
            return false;
        };
        if self.review.report_only() {
            self.hide_review(tx);
            tx.focus_when_shown("terminal", tx.by_keys());
            return true;
        }
        self.compact_review_pane = CompactPane::Detail;
        self.html.park_report(&binding);
        if self.html.in_review() {
            self.html.hide();
        }
        if let Some(position) = self.review.report_patch_position.take() {
            position.restore(&mut self.review, tx);
        }
        let focus = if matches!(self.review.detail, Detail::Diff(_)) {
            self.review.patch_keyboard_target()
        } else {
            detail_tools::BUTTON
        };
        tx.focus_when_shown(focus, tx.by_keys());
        true
    }

    fn clear_review_report(&mut self) {
        #[cfg(collie_webview)]
        {
            if self.html.in_review() {
                self.html.hide();
            }
            self.review.report_patch_position = None;
            self.review.report_resume = None;
            self.review.report_scope_resume = None;
            self.review.draft_report_id = None;
            self.html.clear_linked_patch_source();
        }
        self.review.report_origin = None;
        self.review.report_files = None;
    }

    pub(super) fn focus_review_line(
        &mut self,
        file: String,
        number: Option<u32>,
        old: bool,
        tx: &mut Tx,
    ) {
        self.focus_diff(
            Anchor::Line {
                file,
                number,
                old,
                line_text: None,
            },
            tx,
        );
    }

    fn open_review_thread(&mut self, id: &str, anchor: Anchor, tx: &mut Tx) {
        self.focus_diff(anchor, tx);
        if self.review.pending {
            self.review.overview_thread = Some(id.to_owned());
        }
    }

    fn focus_question(&mut self, focus: Focus, tx: &mut Tx) {
        self.focus_diff(
            Anchor::Text {
                file: focus.file,
                find: focus.find,
            },
            tx,
        );
    }

    pub(super) fn focus_diff(&mut self, anchor: Anchor, tx: &mut Tx) {
        self.compact_review_pane = CompactPane::Detail;
        self.review.focus = Some(anchor);
        self.review.thread_preview = None;
        if matches!(self.review.detail, Detail::Diff(_)) {
            self.apply_diff_focus(tx);
            tx.focus_when_shown(self.review.patch_keyboard_target(), tx.by_keys());
        } else {
            self.request_review();
        }
    }

    fn select_review(&mut self, selection: Selection) {
        let draft_owner = self.local_draft_owner(&selection);
        self.select_review_with_owner(selection, draft_owner);
    }

    fn select_review_with_owner(&mut self, selection: Selection, draft_owner: Option<String>) {
        self.compact_review_pane = CompactPane::Detail;
        if self.review.selection.as_ref() == Some(&selection) {
            if self.review.draft_owner != draft_owner {
                self.review.draft_panel = None;
                self.review.draft_owner = draft_owner;
                self.review.draft_revision = self.review.draft_revision.wrapping_add(1);
            }
            return;
        }
        authoring::cancel(self);
        if let Some(worker) = &self.review.worker {
            worker.cancel_patch_reads();
        }
        self.save_review_bookmark();
        if let Some(current) = &self.review.selection {
            let companions = reading_position::Companions::capture(&self.review);
            self.review
                .recent_visits
                .remember_companions(current, companions);
        }
        self.reset_review_detail();
        if self.review.recent_visits.position(&selection).is_none()
            && let Some(position) = selection
                .key()
                .and_then(|key| self.command.review_positions().get(&self.review.hosted_key(key)))
                .cloned()
        {
            self.review
                .recent_visits
                .remember_position(&selection, position);
        }
        self.review
            .recent_visits
            .companions(&selection)
            .park(&mut self.review);
        self.review.request = self.review.request.wrapping_add(1);
        self.review.selection_revision = self.review.selection_revision.wrapping_add(1);
        self.review.selection = Some(selection);
        self.review.draft_owner = draft_owner;
        self.review.editor.reset();
        self.review.unviewed_only = false;
        self.review.overview_thread = None;
        self.review.discussion_exposure = overview::Exposure::default();
        self.clear_review_report();
        self.review.draft_panel = None;
        self.review.question_agent = None;
        self.review.show_questions = self.command.review_show_questions();
        self.review.pending = false;
        self.review.expanded_question = None;
        self.review.pending_pinned_diff = false;
        self.review.pending_tuicr = false;
        self.review.focus = None;
        self.request_overview(false);
        self.sync_review_previews();
    }

    fn local_draft_owner(&self, selection: &Selection) -> Option<String> {
        let Selection::Local { target, root, .. } = selection else {
            return None;
        };
        let mut matching = self.attention.agents.iter().filter(|agent| {
            &agent.target == target && agent.archived_at.is_none() && !agent.background_viewer
        });
        match (matching.next(), matching.next()) {
            (Some(agent), None) => Some(agent.id.clone()),
            (None, None)
                if matches!(self.review.selection.as_ref(), Some(Selection::Local {
                target: previous, root: directory, ..
            }) if previous == target && directory == root) =>
            {
                self.review.draft_owner.clone()
            }
            _ => None,
        }
    }

    pub(crate) fn rebind_local_review_conversation(
        &mut self,
        owner: &str,
        target: &Target,
    ) -> bool {
        if self.review.draft_owner.as_deref() != Some(owner) {
            return false;
        }
        let checkout = self
            .live_review_conversation(owner)
            .and_then(|agent| agent.checkout_root.clone());
        if let Some(Selection::Local {
            target: previous,
            root,
            ..
        }) = &mut self.review.selection
            && checkout.as_ref() == Some(root)
            && previous != target
        {
            previous.clone_from(target);
            self.review.selection_revision = self.review.selection_revision.wrapping_add(1);
            self.review.request = self.review.request.wrapping_add(1);
            self.review.pending = false;
            self.review.editor.reset();
            if let Some(worker) = &self.review.worker {
                worker.cancel_patch_reads();
            }
            self.review.pending_context = None;
            return true;
        }
        false
    }

    fn follow_local_review_conversation(&mut self) {
        // A requested resume owns its focus handoff. Let an existing diff
        // request finish before switching the address used for future reads.
        if self.review.pending || self.pending_resume.is_some() {
            return;
        }
        let (Some(Selection::Local { target, .. }), Some(owner)) = (
            self.review.selection.as_ref(),
            self.review.draft_owner.as_deref(),
        ) else {
            return;
        };
        let Some(destination) = self
            .live_review_conversation(owner)
            .filter(|agent| &agent.target != target)
            .map(|agent| agent.target.clone())
        else {
            return;
        };
        let owner = owner.to_owned();
        if self.rebind_local_review_conversation(&owner, &destination)
            && matches!(self.review.detail, Detail::Overview)
            && self.review.message.is_some()
        {
            self.request_review();
        }
    }

    pub(super) fn save_review_bookmark(&mut self) {
        if self.review.pending {
            return;
        }
        #[cfg(collie_webview)]
        if self.review.report_resume.is_some() || self.review.report_scope_resume.is_some() {
            return;
        }
        if let Some(bookmark) = GitBookmark::capture(self) {
            crate::command_ui::CommandView::save_git_patch(self, bookmark);
        } else if let Some(bookmark) = Bookmark::capture(self)
            && (bookmark.native
                || self.review.message.is_none()
                || self
                    .command
                    .last_review()
                    .is_none_or(|previous| !previous.native || previous.key != bookmark.key))
        {
            #[cfg(collie_webview)]
            let bookmark = Bookmark {
                report: crate::local_html::review_bookmark(self),
                ..bookmark
            };
            crate::command_ui::CommandView::save_review(self, bookmark);
        }
    }

    fn close_review_detail(&mut self) {
        self.reset_review_detail();
        self.sync_review_previews();
    }

    fn return_to_review_overview(&mut self, tx: &mut Tx) {
        self.close_review_detail();
        let Some(id) = self.review.overview_thread.take() else {
            return;
        };
        if self.review.show_agent && !self.review_companions().is_empty() {
            self.review.show_pr_context = true;
        }
        overview::reveal_thread(&mut self.review, &id, tx);
    }

    fn reset_review_detail(&mut self) {
        if let Some(selection) = &self.review.selection
            && let Some(position) = reading_position::Position::capture(&self.review)
        {
            self.review
                .recent_visits
                .remember_position(selection, position);
        }
        self.review.clear_hunk_focus();
        self.review.detail = Detail::Overview;
        self.review.code_quote.reset();
        self.review.tuicr_pin = None;
        self.review.pinned_restore_position = None;
        self.review.thread_preview = None;
        self.review.thread_anchors.clear();
        self.review.parked_tuicr = None;
        self.review.parked_tuicr_pin = None;
        self.review.show_agent_picker = false;
        self.review.file_rail_size.cancel();
        self.review.patch_scroll_height = 0.0;
        self.review.companion_size.cancel();
        self.review.agent_split.cancel();
        self.review.tuicr_split.cancel();
        self.review.pending_context = None;
        self.review.pending_draft_source = None;
        self.review.local_range = None;
        self.review.finder = diff::Finder::default();
        self.review.patch_options_open = false;
        self.review.picker = None;
        self.review.tools_open = false;
        self.review.file_picker = None;
        self.review.file_picker_request = None;
        self.review.worktree_actions.dismiss();
        self.review.message = None;
    }

    fn tuicr_source(&self) -> Option<TuicrSource> {
        if let Some(slug) = self.review.saved_review() {
            let range = self
                .review
                .worktree()
                .and_then(|entry| entry.pinned_range.clone());
            return Some(saved_tuicr_source(slug.to_owned(), range));
        }
        let Some(Selection::Pull(key)) = self.review.selection.as_ref() else {
            return None;
        };
        let agent = self.review_companion()
            .filter(|candidate| collie::server_id::server_of(&candidate.target().session) == self.review.primary)
            .filter(|candidate| match candidate {
            agent::Companion::Tracked(agent) => self
                .attention
                .review_links
                .iter()
                .any(|link| link.key == *key && link.agent == agent.id),
            agent::Companion::Starting(launch, _) => self
                .attention
                .review_launches
                .iter()
                .any(|entry| entry == *launch),
        });
        let loaded = matches!(&self.review.overview, Some(Ok(overview)) if overview.key == *key);
        (self.review.selected_pull().is_some() || agent.is_some() || loaded).then(|| {
            TuicrSource::Pull {
                pr: key.clone(),
                agent: agent.map(|agent| agent.target().clone()),
            }
        })
    }

    fn open_review_tuicr(&mut self, tx: &mut Tx) -> bool {
        if matches!(self.review.detail, Detail::Tuicr(_)) && self.review_tuicr_target().is_some() {
            self.compact_review_pane = CompactPane::Detail;
            self.focus_tuicr(tx);
            return true;
        }
        if self.review.pending && self.review.pending_tuicr {
            return false;
        }
        let Some(source) = self.tuicr_source() else {
            return false;
        };
        self.request_tuicr(source, tx);
        true
    }

    fn request_tuicr(&mut self, source: TuicrSource, tx: &mut Tx) {
        if self.start_tuicr(source) {
            self.compact_review_pane = CompactPane::Detail;
            tx.focus_when_shown(TUICR_INPUT, false);
        }
    }

    fn start_tuicr(&mut self, source: TuicrSource) -> bool {
        let request = self.review.request.wrapping_add(1);
        let pinned = source.pin().cloned();
        if self.send_review_request(Action::OpenTuicr { request, source }, request, false) {
            self.review.tuicr_pin = pinned;
            true
        } else {
            false
        }
    }

    fn open_native_review(&mut self) -> bool {
        if !self.review.has_native_patch() {
            return false;
        }
        self.compact_review_pane = CompactPane::Detail;
        if !self.review.pending && !matches!(self.review.detail, Detail::Diff(_)) {
            self.request_review();
        }
        true
    }

    fn request_review(&mut self) {
        #[cfg(collie_webview)]
        {
            self.review.report_scope_resume = None;
        }
        self.review.parked_tuicr = None;
        self.review.parked_tuicr_pin = None;
        let request = self.review.request.wrapping_add(1);
        if let Some(action) = self
            .local_diff_action(
                request,
                self.review.local_context,
                self.review.local_range.clone(),
            )
            .or_else(|| self.hosted_diff_action(request))
        {
            self.send_review_request(action, request, false);
        }
    }

    fn refresh_patch(&mut self) -> bool {
        if !matches!(self.review.detail, Detail::Diff(_)) {
            return false;
        }
        if self.review.is_local_diff() {
            return self.reload_local_diff(self.review.local_context, false);
        }
        let request = self.review.request.wrapping_add(1);
        let Some(action) = self.hosted_diff_action(request) else {
            return false;
        };
        if !self.review.pending {
            self.send_review_request(action, request, true);
        }
        true
    }

    fn hosted_diff_action(&self, request: u64) -> Option<Action> {
        if let Some(entry) = self.review.worktree() {
            return Some(Action::PinnedDiff {
                request,
                slug: entry.slug.clone(),
                range: entry.pinned_range.clone()?,
            });
        }
        self.review.selection_key().map(|key| Action::Diff {
            request,
            key: key.to_owned(),
        })
    }

    fn local_diff_action(
        &self,
        request: u64,
        context: PatchContext,
        range: Option<PinnedRange>,
    ) -> Option<Action> {
        let Selection::Local {
            target,
            root,
            scope,
        } = self.review.selection.as_ref()?
        else {
            return None;
        };
        Some(Action::LocalDiff {
            request,
            target: target.clone(),
            root: root.clone(),
            scope: scope.clone(),
            context: context.lines(),
            range,
        })
    }

    fn reload_local_diff(&mut self, context: PatchContext, preserve_range: bool) -> bool {
        if self.review.pending {
            return false;
        }
        let request = self.review.request.wrapping_add(1);
        let range = self.review.local_range.clone().filter(|_| preserve_range);
        let Some(action) = self.local_diff_action(request, context, range) else {
            return false;
        };
        if self.send_review_request(action, request, true) {
            self.review.pending_context = Some(context);
            true
        } else {
            false
        }
    }

    fn send_review_request(&mut self, action: Action, request: u64, keep_detail: bool) -> bool {
        let pinned = matches!(&action, Action::PinnedDiff { .. });
        let tuicr = matches!(&action, Action::OpenTuicr { .. });
        let Some(worker) = &self.review.worker else {
            return false;
        };
        match worker.send(action) {
            Ok(()) => {
                if tuicr {
                    worker.cancel_patch_reads();
                }
                if keep_detail {
                    self.review.message = None;
                } else {
                    self.close_review_detail();
                }
                self.review.request = request;
                self.review.pending = true;
                self.review.pending_pinned_diff = pinned;
                self.review.pending_tuicr = tuicr;
                true
            }
            Err(error) => {
                self.review.message = Some(error.to_string());
                false
            }
        }
    }

    fn request_overview(&mut self, refresh: bool) {
        self.review.overview = None;
        self.review.thread_anchors.clear();
        if let Some(worker) = &self.review.worker
            && let Some(key) = self.review.selection_key()
            && let Err(error) = worker.send(Action::Overview {
                key: key.to_owned(),
                refresh,
            })
        {
            self.review.overview = Some(Err(error.to_string()));
        }
    }

    fn snooze_review(&mut self, duration: Snooze) {
        if let Some(worker) = &self.review.worker
            && let Some(key) = self.review.selection_key()
            && let Err(error) = worker.send(Action::Snooze {
                key: key.to_owned(),
                duration,
            })
        {
            self.review.message = Some(error.to_string());
        }
    }

    fn snooze_team_review(&mut self, duration: Snooze) -> bool {
        let Some(pull) = self
            .review
            .selected_pull()
            .filter(|pull| pull.lane == Lane::Team)
        else {
            return false;
        };
        if pull.held_by_bot {
            self.review.message = Some(format!("{} is held by the review bot.", pull.key));
            return true;
        }
        self.snooze_review(if pull.snoozed_until.is_some() {
            Snooze::Clear
        } else {
            duration
        });
        true
    }

    fn copy_review_reference(&mut self, tx: &mut Tx) -> bool {
        let value = match &self.review.selection {
            Some(Selection::Worktree(slug)) => Some(
                self.review
                    .worktree()
                    .and_then(|entry| entry.token.clone())
                    .unwrap_or_else(|| slug.clone()),
            ),
            _ => self.review.selection_key().and_then(pull_url),
        };
        let Some(value) = value else {
            return false;
        };
        tx.copy(value);
        self.review.message = Some("Copied review reference.".into());
        true
    }

    fn open_review_github(&mut self, tx: &mut Tx) -> bool {
        let Some(url) = self.review.selection_key().and_then(pull_url) else {
            return false;
        };
        if let Err(error) = tx.open_url(&url) {
            self.review.message = Some(error.to_string());
        }
        true
    }

    fn begin_review_launch(&mut self, depth: ReviewDepth, tx: &mut Tx) -> bool {
        let Some(pr) = self.review.selection_key().map(str::to_owned) else {
            return false;
        };
        if self.hq_worker.is_none()
            || !matches!(self.snapshot.connection, Connection::Online(_))
            || (depth == ReviewDepth::Feedback && !self.review.has_new_feedback(&pr))
        {
            return false;
        }
        if self.launch.open {
            tx.focus("launch-name", false);
            return true;
        }
        let (target, cwd) = match self.review_companion()
            .filter(|candidate| collie::server_id::server_of(&candidate.target().session) == self.review.primary) {
            Some(agent::Companion::Tracked(agent)) => {
                (Some(agent.target.clone()), agent.cwd.clone())
            }
            _ => (None, String::new()),
        };
        self.begin_launch_from(target.as_ref(), tx);
        self.launch.title = TextEdit::new(if depth == ReviewDepth::Feedback {
            format!("Draft feedback for {pr}")
        } else {
            format!("Review {pr}")
        });
        self.launch.cwd = TextEdit::new(cwd);
        self.launch.new_session = true;
        self.launch.server = crate::servers::primary(self).to_owned();
        self.launch.review = Some(pr);
        self.launch.review_depth = depth;
        self.launch.reuse_review = true;
        true
    }

    fn activate_review_row(&mut self, tx: &mut Tx) -> bool {
        if matches!(
            self.review.selection,
            Some(Selection::Worktree(_) | Selection::Saved { .. })
        ) {
            return self.open_review_tuicr(tx);
        }
        if !self.review_companions().is_empty() {
            self.review.show_agent = true;
            self.sync_review_previews();
            return self.focus_review_agent(tx);
        }
        match self.review.selected_pull().map(|pull| pull.lane) {
            Some(Lane::Team) => self.begin_review_launch(ReviewDepth::Walkthrough, tx),
            Some(Lane::Mine) => authoring::begin(self) || self.activate_my_pull(tx),
            _ => false,
        }
    }

    fn activate_my_pull(&mut self, tx: &mut Tx) -> bool {
        if self.begin_review_launch(ReviewDepth::Feedback, tx) {
            return true;
        }
        if self.open_native_review() {
            tx.focus_when_shown(diff::SCROLL, true);
            return true;
        }
        false
    }

    fn can_show_launched_review(&self, pr: &str) -> bool {
        self.review.open && self.review.selection_key() == Some(pr) && !self.show_notifications
    }

    pub(super) fn review_overlay_open(&self, tx: &Tx) -> bool {
        #[cfg(collie_webview)]
        if self.html.in_review() {
            return true;
        }
        crate::command_ui::workspace_overlay_open(self)
            || self.review.file_picker.is_some()
            || self.review.draft_panel.is_some()
            || self.review.patch_options_open
            || self.review.picker.is_some()
            || self.review.tools_open
            || tx.focused() == Some(diff::FIND)
    }

    pub(crate) fn can_focus_review_visit(&self, visit: &PatchVisit, tx: &Tx) -> bool {
        self.review.open
            && self.review.patch_visit() == *visit
            && !agent::picker_visible(self)
            && !self.review_overlay_open(tx)
    }

    pub(super) fn retain_review_agent_during_launch(&mut self) {
        if self
            .launch
            .review
            .as_deref()
            .is_some_and(|pr| self.can_show_launched_review(pr))
            && let Some(route) = self.review_agent_route()
        {
            self.review.preferred_agent = Some(route.target.clone());
        }
    }

    pub(super) fn record_review_launch(
        &mut self,
        receipt: ReviewLaunch,
        reused: bool,
        follow: bool,
        tx: &mut Tx,
    ) {
        if collie::server_id::server_of(&receipt.target.session) != self.review.primary {
            return;
        }
        let show =
            follow && self.can_show_launched_review(&receipt.key) && !self.review_overlay_open(tx);
        let target = receipt.target.clone();
        self.review.launch_receipt = Some(receipt);
        if show {
            self.review.show_agent = true;
            self.pick_review_agent(&target, tx);
            if reused {
                self.review.message = Some("Reopened the existing review agent.".into());
            }
        }
    }

    pub(super) fn review_launch_timeout(&mut self, pr: &str) {
        if self.can_show_launched_review(pr) {
            self.review.message =
                Some("The new agent terminal timed out while connecting to Rex.".into());
        }
    }

    fn mark_review_seen(&mut self, clear: bool) {
        if let Some(worker) = &self.review.worker
            && let Some(key) = self.review.selection_key()
            && let Err(error) = worker.send(Action::MarkSeen {
                key: key.to_owned(),
                clear,
            })
        {
            self.review.message = Some(error.to_string());
        }
    }

    fn mark_new_review_feedback_seen(&mut self) -> bool {
        let Some(pull) = self
            .review
            .selected_pull()
            .filter(|pull| pull.lane == Lane::Mine)
        else {
            return false;
        };
        match pull.unanswered {
            Some(1..) => self.mark_review_seen(false),
            Some(0) => self.review.message = Some("No new feedback to mark seen.".into()),
            None => self.review.message = Some("Feedback hasn’t loaded yet.".into()),
        }
        true
    }

    fn linked_agents(&self, sessions: &[collie::backend::Session]) -> Vec<&Agent> {
        let key = self.review.selection_key();
        let checkout = self
            .review
            .worktree()
            .map(|row| row.checkout_root.as_deref().unwrap_or(&row.worktree))
            .filter(|root| !root.is_empty());
        let local_target = match (&self.review.selection, &self.review.detail) {
            (Some(Selection::Local { target, .. }), Detail::Diff(_)) => Some(target),
            _ => None,
        };
        let local_owner = self.review.draft_owner.as_deref();
        self.attention
            .agents
            .iter()
            .filter(|agent| {
                collie::server_id::server_of(&agent.id) == self.review.preview_owner()
                    && agent.archived_at.is_none()
                    && crate::ui::terminal_in(sessions, &agent.target).is_some()
                    && (self.review.question_agent.as_deref() == Some(agent.id.as_str())
                        || (local_target == Some(&agent.target)
                            && local_owner.is_none_or(|owner| agent.id == owner))
                        || checkout.is_some_and(|root| {
                            agent.checkout_root.as_deref().unwrap_or(&agent.cwd) == root
                        })
                        || key.is_some_and(|key| {
                            self.attention
                                .review_links
                                .iter()
                                .any(|link| link.key == key && link.agent == agent.id)
                                || self.attention.waits.iter().any(|wait| {
                                    wait.pr.as_deref() == Some(key) && wait.target == agent.target
                                })
                        }))
            })
            .collect()
    }

    pub(super) fn sync_review_previews(&mut self) {
        let online = matches!(self.snapshot.connection, Connection::Online(_));
        if online && self.review.open {
            self.restore_parked_tuicr();
            self.restore_parked_review_agent();
            if self.review.draft_owner.is_none()
                && self.review.draft_panel.is_none()
                && let Some(owner) = self
                    .review
                    .selection
                    .as_ref()
                    .and_then(|selection| self.local_draft_owner(selection))
            {
                self.review.draft_owner = Some(owner);
                self.review.draft_revision = self.review.draft_revision.wrapping_add(1);
            }
            self.follow_local_review_conversation();
        }
        if self.review.launch_receipt.as_ref().is_some_and(|receipt| {
            self.attention
                .agents
                .iter()
                .any(|agent| agent.target == receipt.target)
        }) {
            self.review.launch_receipt = None;
        }
        // The notification workspace owns focus while it is visible. Keep the
        // same read-only stream there so closing it can restore agent focus.
        // A different owner is a routing boundary, not queue backpressure.
        // The new owner's snapshot will drive another sync after activation.
        let active = (self.review.open && crate::servers::multiple(self))
            .then(|| crate::servers::active(self));
        let routed = |target: &Target| active.as_deref()
            .is_none_or(|server| server_focus::matches(target, server));
        let wanted = if self.review.open && self.review.show_agent && online {
            self.review_companion().filter(|agent| routed(agent.target())).map(agent::Companion::request)
        } else {
            None
        };
        let changed = match (&self.review.requested_agent, &wanted) {
            (Some(old), Some(next)) => !old.continues(next),
            (None, None) => false,
            _ => true,
        };
        self.review.requested_agent = wanted;
        if changed {
            if self
                .terminal_drag
                .as_ref()
                .is_some_and(|drag| drag.in_review())
            {
                self.terminal_drag = None;
            }
            self.review.agent_serial = self.review.agent_serial.wrapping_add(1);
            self.review.agent_scroll_points = 0.0;
            self.review.agent_follow_cursor = false;
            self.review.sent_agent_size = None;
            self.review.agent_resize_retry = None;
            self.review.preview_requests.agent_pending = true;
        }
        let tuicr = match &self.review.detail {
            Detail::Tuicr(target) if self.review.open && online && routed(target) => Some(target.clone()),
            _ => None,
        };
        if tuicr != self.review.requested_tuicr {
            if self
                .terminal_drag
                .as_ref()
                .is_some_and(|drag| drag.in_review())
            {
                self.terminal_drag = None;
            }
            self.review.requested_tuicr = tuicr;
            self.review.tuicr_serial = self.review.tuicr_serial.wrapping_add(1);
            self.review.taking_tuicr = false;
            self.review.tuicr_scroll_points = 0.0;
            self.review.sent_tuicr_size = None;
            self.review.tuicr_resize_retry = None;
            self.review.preview_requests.tuicr_pending = true;
        }
        if online {
            self.send_review_preview_requests();
        } else {
            self.review.preview_requests = PreviewRequests::default();
        }
    }

    fn send_review_preview_requests(&mut self) {
        let requests = &self.review.preview_requests;
        if (!requests.agent_pending && !requests.tuicr_pending)
            || requests
                .retry_at
                .is_some_and(|retry| Instant::now() < retry)
        {
            return;
        }
        // Keep the current routes and prior input in the same ordered Rex queue.
        // A failed enqueue can be retried with the latest requested addresses.
        if self.review.preview_requests.agent_pending {
            let agent = self.review.requested_agent.as_ref().map(|request| {
                collie::worker::ReviewAgentRoute {
                    target: request.target.clone(),
                    serial: self.review.agent_serial,
                }
            });
            self.review.preview_requests.agent_pending = !self.send(Command::ReviewAgent(agent));
        }
        if self.review.preview_requests.tuicr_pending {
            let tuicr = self.review.requested_tuicr.clone();
            self.review.preview_requests.tuicr_pending = !self.send(Command::ReviewTuicr(tuicr));
        }
        let requests = &mut self.review.preview_requests;
        if self
            .worker
            .as_ref()
            .is_some_and(collie::worker::Worker::accepting_commands)
        {
            requests.retry_at = (requests.agent_pending || requests.tuicr_pending)
                .then(|| Instant::now() + Duration::from_millis(40));
        } else {
            *requests = PreviewRequests::default();
        }
    }

    pub(super) fn poll_review_previews(&mut self, tx: &mut Tx, refresh: bool) -> bool {
        if self.follow_review_server() {
            // Rex has invalidated the prior epoch and will wake us for a fresh one.
            return true;
        }
        if !refresh && self.review.preview_requests.retry_at.is_none() {
            return false;
        }
        let notice = self.notice.clone();
        self.sync_review_previews();
        let picker_closed = self.review.show_agent_picker && self.review_companions().len() <= 1;
        if picker_closed {
            self.review.show_agent_picker = false;
            if tx
                .focused()
                .is_some_and(|key| key.starts_with("review-agent/") || key == "review-switch-agent")
                && !self.focus_review_agent(tx)
            {
                tx.focus_when_shown("review-queue-toggle", tx.by_keys());
            }
        }
        if let Some(at) = self.review.preview_requests.retry_at {
            tx.wake_after(at.saturating_duration_since(Instant::now()));
        }
        picker_closed || self.notice != notice
    }

    pub(super) fn reset_review_routes(&mut self) {
        self.review.preview_requests = PreviewRequests::default();
        self.review.requested_agent = None;
        self.review.agent_serial = self.review.agent_serial.wrapping_add(1);
        self.review.agent_scroll_points = 0.0;
        self.review.agent_follow_cursor = false;
        self.review.sent_agent_size = None;
        self.review.agent_resize_retry = None;
        self.review.requested_tuicr = None;
        self.review.tuicr_serial = self.review.tuicr_serial.wrapping_add(1);
        self.review.taking_tuicr = false;
        self.review.tuicr_scroll_points = 0.0;
        self.review.sent_tuicr_size = None;
        self.review.tuicr_resize_retry = None;
    }

    fn update_review_feed(&mut self, feed: Feed, tx: &mut Tx, follow_selected: bool) {
        let tuicr_pin = self.review.tuicr_pin.as_ref();
        let diff_pin = self
            .review
            .worktree()
            .filter(|_| {
                self.review.pending_pinned_diff || matches!(self.review.detail, Detail::Diff(_))
            })
            .and_then(|entry| entry.pinned_range.as_ref());
        let mut changed_pin = None;
        if let Some(range) = tuicr_pin.or(diff_pin)
            && let Some(Selection::Worktree(slug)) = &self.review.selection
            && feed
                .agent_reviews
                .iter()
                .find(|entry| &entry.slug == slug)
                .and_then(|entry| entry.pinned_range.as_ref())
                != Some(range)
        {
            changed_pin = Some((slug.clone(), tuicr_pin.is_some()));
        }
        let previous = &self.review.feed;
        let contents_changed = feed.pulls != previous.pulls
            || feed.registry != previous.registry
            || feed.agent_reviews != previous.agent_reviews
            || feed.repositories != previous.repositories;
        let cursor = contents_changed
            .then(|| queue::Cursor::capture(self, tx, follow_selected))
            .flatten();
        let local_diagnostics_changed = [FeedSource::Saved, FeedSource::Agents]
            .into_iter()
            .any(|source| !feed.errors_for(source).eq(previous.errors_for(source)));
        if contents_changed || local_diagnostics_changed {
            self.review.feed_version = self.review.feed_version.wrapping_add(1);
        }
        self.review.feed = feed;
        self.review.feed_received = true;
        if let Some(cursor) = cursor {
            cursor.restore(self, tx);
        }
        if let Some((slug, was_tuicr)) = changed_pin
            && matches!(&self.review.selection, Some(Selection::Worktree(selected)) if selected == &slug)
        {
            self.review.request = self.review.request.wrapping_add(1);
            self.review.pending = false;
            self.review.pending_pinned_diff = false;
            self.close_review_detail();
            self.review.message = Some(if was_tuicr {
                "The recorded commits changed. Open tuicr for the current range.".into()
            } else {
                "The recorded commits changed. Open Native diff for the current range.".into()
            });
            if was_tuicr && tx.focused() == Some(TUICR_INPUT) {
                tx.focus_when_shown(detail_tools::BUTTON, false);
            }
        }
        self.restore_review_bookmark();
    }

    pub(super) fn poll_review(&mut self, tx: &mut Tx) -> bool {
        // Keep the selected compact pane aligned with the focused wide pane before
        // resizing can unmount that pane's controls.
        if self.review.open && !self.compact_layout {
            if tx.focus_within("review-agent") || tx.focus_within("review-agent-questions") {
                self.compact_review_pane = CompactPane::Agent;
            } else if tx.focus_within("review-queue") {
                self.compact_review_pane = CompactPane::Queue;
            } else if tx.focus_within("review-detail") || tx.focus_within("review-report-pane") {
                self.compact_review_pane = CompactPane::Detail;
            }
        }
        let updates: Vec<_> = self
            .review
            .worker
            .as_ref()
            .into_iter()
            .flat_map(Worker::updates)
            .collect();
        let changed = !updates.is_empty();
        let mut latest_feed = None;
        let mut worktree_notice = None;
        let mut worktree_removed = false;
        for update in updates {
            match update {
                Update::Feed(Ok(feed)) => {
                    self.review.feed_error = None;
                    latest_feed = Some(feed);
                }
                Update::Feed(Err(error)) => self.review.feed_error = Some(error),
                Update::AgentReview(slug, result) => {
                    let notice = worktree_actions::complete(&mut self.review, &slug, &result);
                    if let Ok(feed) = result {
                        worktree_removed |= notice.is_some()
                            && self.review.worktree().is_some_and(|selected| {
                                !feed
                                    .agent_reviews
                                    .iter()
                                    .any(|entry| entry.slug == selected.slug)
                            });
                        self.review.feed_error = None;
                        latest_feed = Some(feed);
                    }
                    worktree_notice = notice.or(worktree_notice);
                }
                Update::Diff(request, result) if request == self.review.request => {
                    let browse_files = self.review.file_picker_request.take() == Some(request)
                        && self.review.open
                        && !self.show_notifications
                        && !self.command.shortcuts_open()
                        && tx.focused() == Some("review-back-to-epic");
                    let draft_source = self
                        .review
                        .pending_draft_source
                        .take()
                        .filter(|(pending, _)| *pending == request);
                    self.review.pending = false;
                    self.review.pending_pinned_diff = false;
                    match result {
                        Ok(patch) => {
                            self.review.local_range = patch.local_range;
                            self.review.gaps.set_source(patch.context_source);
                            self.load_diff(patch.diff, tx);
                            if let Some((_, anchor)) = draft_source {
                                drafts::finish_source(self, &anchor, tx);
                            }
                            if browse_files && !files::open(self) {
                                files::toggle(self, tx);
                            }
                        }
                        Err(error) => {
                            if matches!(self.review.detail, Detail::Overview) {
                                self.review.overview_thread = None;
                            }
                            self.review.pinned_restore_position = None;
                            self.review.pending_context = None;
                            self.review.message =
                                Some(if matches!(self.review.detail, Detail::Diff(_)) {
                                    format!(
                                        "Refresh failed. Showing the last loaded patch. {error}"
                                    )
                                } else {
                                    error
                                });
                        }
                    }
                }
                Update::Context(serial, result) => context_gaps::receive(self, serial, result, tx),
                Update::WorktreeEditor(request, result) => {
                    worktree_editor::receive(self, request, result, tx)
                }
                Update::Tuicr(request, result) => {
                    if let Ok(target) = &result {
                        let terminals = &mut self.review.recent_review_terminals;
                        if !terminals.contains(target) {
                            terminals.push_front(target.clone());
                            terminals.truncate(32);
                        }
                    }
                    if request != self.review.request {
                        continue;
                    }
                    self.review.pending = false;
                    self.review.pending_tuicr = false;
                    self.review.parked_tuicr = None;
                    self.review.parked_tuicr_pin = None;
                    match result {
                        Ok(target) => {
                            self.review.detail = Detail::Tuicr(target);
                        }
                        Err(error) => {
                            self.review.tuicr_pin = None;
                            self.review.message = Some(error);
                        }
                    }
                }
                Update::PinnedComments(scope, result) => {
                    local_comments::receive(&mut self.review, scope, result);
                }
                Update::Overview(key, result) => {
                    if self.review.open && Some(key.as_str()) == self.review.selection_key() {
                        self.review.overview = Some(result);
                        thread_marks::sync(&mut self.review);
                    } else {
                        crate::command_ui::pulls::receive(self, key, result);
                    }
                }
                _ => {}
            }
        }
        if let Some(feed) = latest_feed {
            self.update_review_feed(feed, tx, worktree_removed);
        }
        if let Some(notice) = worktree_notice {
            self.review.message = Some(notice);
        }
        if self.review.taking_tuicr
            && (self.snapshot.review.tuicr_interactive
                || self.snapshot.review.tuicr_error.is_some())
        {
            self.review.taking_tuicr = false;
            return true;
        }
        changed
            | self.review.poll_syntax()
            | local_comments::sync(&mut self.review)
            | authoring::poll(self, tx)
            | queue::sync_hint_focus(self, tx)
    }

    fn load_diff(&mut self, diff: Diff, tx: &mut Tx) {
        if let Some(context) = self.review.pending_context.take() {
            self.review.local_context = context;
        }
        let same_surface = matches!(self.review.detail, Detail::Diff(_));
        if let Detail::Diff(previous) = &self.review.detail
            && previous
                .files
                .iter()
                .map(|file| &file.signature)
                .eq(diff.files.iter().map(|file| &file.signature))
        {
            if self.review.focus.is_some() {
                self.review.clear_hunk_focus();
                self.apply_diff_focus(tx);
            }
            return;
        }
        let position = self
            .review
            .pinned_restore_position
            .take()
            .or_else(|| reading_position::Position::capture(&self.review))
            .or_else(|| {
                self.review
                    .selection
                    .as_ref()
                    .and_then(|selection| self.review.recent_visits.position(selection))
            });
        if let Some(group) = &mut self.review.report_files {
            group.resolve(&diff);
        }
        self.review.clear_hunk_focus();
        self.review.detail = Detail::Diff(Arc::new(diff));
        self.review.code_quote.reset();
        self.review.gaps.reset();
        self.review.thread_preview = None;
        self.review.highlight = None;
        self.review.visible_rows = 0..0;
        self.review.visible_context = None;
        self.review.visible_patch = None;
        self.review.patch_revision = self.review.patch_revision.wrapping_add(1);
        thread_marks::sync(&mut self.review);
        if self.review.focus.is_none()
            && let Some(position) = position
        {
            position.restore(&mut self.review, tx);
        } else {
            self.apply_diff_focus(tx);
        }
        if !same_surface && self.review.open && !self.review_overlay_open(tx) {
            // The patch can arrive after the user has started reading the
            // agent's history. Keep Home/End on this exact visit's scrollbar.
            let scrollbar = self.review_agent_route()
                .map(crate::terminal::agent_scrollbar_key)
                .filter(|key| tx.focused() == Some(key.as_str()));
            if let Some(key) = scrollbar {
                tx.focus_when_shown(key, tx.focus_visible());
            } else if let Some(route) = self.focused_review_agent(tx) {
                tx.focus_when_shown(agent::input_key(route), tx.focus_visible());
            } else {
                tx.focus_when_shown(self.review.patch_keyboard_target(), tx.by_keys());
            }
        }
    }

    fn apply_diff_focus(&mut self, tx: &mut Tx) {
        let Detail::Diff(diff) = &self.review.detail else {
            return;
        };
        self.review.finder.invalidate();
        self.review.file_epoch = self.review.file_epoch.wrapping_add(1);
        self.review.file = self.review.scoped_report_files().map_or(0, |group| {
            group.indices.first().copied().unwrap_or(diff.files.len())
        });
        self.review.visible_rows = 0..0;
        self.review.visible_context = None;
        self.review.visible_patch = None;
        self.review.highlight = None;
        self.review.message = None;
        if let Some(focus) = self.review.focus.take() {
            let linked = linked_file(diff, focus.file());
            let related = self
                .review
                .scoped_report_files()
                .filter(|group| {
                    group.primary == focus
                        && linked.is_none_or(|index| !group.indices.contains(&index))
                })
                .and_then(ReportFiles::first_available);
            if let Some((index, line)) = related {
                self.review.file = index;
                self.review.highlight = line;
                self.review.message = Some(if linked.is_some() {
                    "The primary linked line is unavailable. Showing the remaining linked changes."
                        .into()
                } else {
                    format!(
                        "{} is unavailable in this patch. Showing the remaining linked changes.",
                        escaped_path(focus.file())
                    )
                });
            } else if let Some(index) = linked {
                let (mut line, mut message) = focus.row(&diff.files[index]);
                self.review.file = index;
                self.review.show_open_file_in_rail();
                if line.is_none()
                    && message.is_some()
                    && let Some(fallback) = self
                        .review
                        .report_file(index)
                        .and_then(|file| file.first_line)
                {
                    line = Some(fallback);
                    message = Some(
                        "The linked line couldn't be matched. Showing the other linked hunks.",
                    );
                }
                if let Some(line) = line {
                    self.review.reveal_report_line(line);
                }
                self.review.highlight = line;
                self.review.message = message.map(str::to_owned);
            } else if self.review.report_origin.is_some() {
                self.review.file = diff.files.len();
                self.review.message = Some(format!(
                    "This patch no longer contains {}.",
                    escaped_path(focus.file())
                ));
            } else {
                self.review.message = Some("The linked file is absent from this patch.".into());
            }
        } else if self.review.report_file_missing() {
            self.review.message = Some("The linked files are absent from this patch.".into());
        }
        self.review.reveal_file(tx);
        if self.review.highlight.is_some() {
            self.review.reveal(tx);
        } else {
            self.review.align_file(tx);
        }
    }
}

fn saved_tuicr_source(slug: String, range: Option<PinnedRange>) -> TuicrSource {
    match range {
        Some(range) => TuicrSource::Pinned { slug, range },
        None => TuicrSource::Saved { slug },
    }
}

fn heading(value: &str) -> El {
    text(value)
        .font(font(18.0, 650.0))
        .color(color(theme::TEXT))
        .help_when_truncated(value)
        .truncate()
}

fn subhead(value: &str) -> El {
    text(value)
        .font(crate::ui::type_scale::emphasis())
        .color(color(theme::MUTED))
        .truncate()
}

fn chip(key: &str, title: &str, active: bool, press: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    button(key, title, press).fill(color(if active {
        theme::SELECTED
    } else {
        theme::BORDER
    }))
}

fn vertical_rule() -> El {
    el().w(1.0).h_full().fill(color(theme::BORDER))
}

fn empty(message: &str) -> El {
    crate::ui::controls::Feedback::Empty.panel(message)
}

fn preview_card(
    key: &str,
    title: El,
    tone: Option<theme::Role>,
    actions: El,
    content: El,
    compact: bool,
    touch: bool,
) -> El {
    let height = if touch { 44.0 } else if compact { 30.0 } else { 37.0 };
    let bar = row()
        .w_full()
        .min_w(0.0)
        .h(height)
        .px(if compact { 7.0 } else { 12.0 })
        .gap(if compact { 5.0 } else { 8.0 })
        .items_center()
        .fill(color(theme::CHROME))
        .children(tone.map(|tone| el().size(6.0, 6.0).radius(3.0).fill(color(tone))))
        .child(title.w(0.0).grow(1.0).min_w(0.0))
        .child(actions);
    col()
        .key(key)
        .w(0.0)
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .fill(color(theme::PANEL))
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
        .child(bar)
        .child(divider())
        .child(content)
}

fn terminal_content(
    result: Option<&Result<TerminalFrame, String>>,
    target: &Target,
    draw: impl FnOnce(&TerminalFrame) -> El,
) -> El {
    match result {
        Some(Ok(frame)) if frame.live_for(target) => draw(frame),
        Some(Ok(frame)) if frame.paused && &frame.target == target => {
            crate::ui::controls::Feedback::Loading.panel("Refreshing terminal…")
        }
        Some(Err(error)) => crate::ui::controls::Feedback::Error.panel(error),
        _ => crate::ui::controls::Feedback::Loading.panel("Connecting to terminal…"),
    }
}

fn working_copy_scopes(
    r: &ReviewState,
    active: &DiffScope,
) -> Vec<(&'static str, &'static str, DiffScope)> {
    let mut choices = Vec::new();
    if let DiffScope::Tracked {
        path,
        original,
        staged,
    } = active
    {
        let patch = r
            .file()
            .filter(|file| file.path == *path || file.old_path.as_ref() == Some(path));
        let other = DiffScope::Tracked {
            path: patch.map_or(path, |file| &file.path).clone(),
            original: patch
                .and_then(|file| file.old_path.clone())
                .or_else(|| original.clone()),
            staged: !staged,
        };
        choices.push(("local-diff-file-other", other.label(), other));
    }
    choices.extend([
        ("local-diff-staged", "All staged", DiffScope::Staged),
        ("local-diff-unstaged", "All unstaged", DiffScope::Unstaged),
    ]);
    choices
}

#[derive(Default)]
struct PatchSpace {
    narrow_keyboard: bool,
    hide_summary: bool,
    options_in_tabs: bool,
}

fn detail(s: &State, touch_layout: bool, touch_controls: bool, space: PatchSpace) -> El {
    let narrow_keyboard = space.narrow_keyboard;
    let r = &s.review;
    if r.selection.is_none() {
        return empty("Select a pull request or a saved review.");
    }
    let key = r.selection_key();
    let displayed_companions = s.displayed_review_companions();
    #[cfg(collie_webview)]
    if (r.report_only() || touch_layout) && s.html.in_review() {
        return workspace::view(
            s,
            None,
            false,
            !touch_layout && r.show_agent && s.pick_review_companion(&displayed_companions).is_some(),
            touch_controls,
            diff::Header::Standard,
        );
    }
    let has_companion = !displayed_companions.is_empty();
    let linked = !touch_layout && r.show_agent && has_companion;
    let worktree = r.worktree();
    let local = r.local_checkout();
    let patch_loaded = matches!(r.detail, Detail::Diff(_));
    let report_patch = patch_loaded && r.report_origin.is_some();
    let compact_patch = r.compact_patch && patch_loaded;
    let pull = r.selected_pull();
    let info = r.overview.as_ref().and_then(|result| result.as_ref().ok());
    let source_title = r.source_title();
    let title = source_title.as_ref();
    let button_height = if compact_patch { 24.0 } else { 28.0 };
    let inline_local_actions = |scope: &DiffScope| {
        !report_patch
            && (!touch_controls || !patch_loaded || matches!(scope, DiffScope::Conflict { .. }))
    };
    let local_actions = local.filter(|(_, scope)| inline_local_actions(scope)).map(|(_, active)| {
        let size_action = |control: El| {
            if touch_controls {
                control.h(44.0).min_w(44.0)
            } else {
                control.h(button_height)
            }
        };
        let mut actions = row().min_w(0.0).flex_wrap().items_center().gap(4.0);
        if let DiffScope::Conflict {
            path,
            side: current,
            missing_stages,
        } = active
        {
            for side in [ConflictSide::Base, ConflictSide::Ours, ConflictSide::Theirs] {
                let scope = DiffScope::Conflict {
                    path: path.clone(),
                    side,
                    missing_stages: missing_stages.clone(),
                };
                let control = size_action(chrome_button(
                    &format!("local-conflict/{}", side.query()),
                    side.label(),
                    side == *current,
                    move |s, tx| s.change_local_scope(scope.clone(), tx),
                ));
                actions = actions.child(if missing_stages.contains(&side) {
                    control.label(side.absent()).help(side.absent())
                } else {
                    control
                });
            }
        } else if !active.is_branch_comparison() && !matches!(active, DiffScope::ReportFiles { .. })
        {
            for (key, label, scope) in working_copy_scopes(r, active) {
                actions = actions.child(
                    size_action(chrome_button(key, label, active == &scope, move |s, tx| {
                        s.change_local_scope(scope.clone(), tx)
                    })),
                );
            }
        }
        if !patch_loaded {
            actions = actions.child(
                size_action(chrome_button("local-diff-refresh", "Refresh", false, |s, _| {
                    s.reload_local_diff(s.review.local_context, false);
                }))
                .disabled(r.pending),
            );
        }
        actions
    });
    #[cfg(collie_webview)]
    let show_patch_tools = patch_loaded && !s.html.in_review();
    #[cfg(not(collie_webview))]
    let show_patch_tools = patch_loaded;
    let compact_report_tools =
        narrow_keyboard && show_patch_tools && (report_patch || r.hunk_focus.is_some());
    let mut buttons = row()
        .key("review-detail-actions")
        .min_w(0.0)
        .flex_wrap()
        .items_center()
        .gap(6.0)
        .children((r.pending && !patch_loaded).then(|| {
            label(if r.pending_tuicr {
                "Opening tuicr…"
            } else {
                "Loading review…"
            })
        }))
        .children(
            (!show_patch_tools)
                .then(|| detail_tools::trigger(s, button_height))
                .flatten(),
        );
    #[cfg(collie_webview)]
    if (touch_layout || cfg!(target_os = "android"))
        && !s.html.in_review()
        && let Some(report) = r
            .report_origin
            .as_ref()
            .filter(|report| s.retains_parked_report(report))
            .cloned()
    {
        buttons = buttons.child(
            chrome_button("review-return-to-report", "Report", false, move |s, tx| {
                if s.retains_parked_report(&report) && !s.html.in_review() {
                    if !crate::local_html::back_to_patch_source(s, tx) {
                        s.toggle_review_report(tx);
                    }
                } else {
                    tx.live_only();
                }
            })
            .label("Back to report")
            .h(44.0),
        );
    }
    let mut meta = if let Some(pull) = pull {
        let author = if pull.author.is_empty() {
            "Unknown author".into()
        } else {
            format!("@{}", pull.author)
        };
        format!("{}  ·  {author}", pull.key)
    } else if let Some(entry) = worktree {
        let mut summary = format!("{}  ·  {}", entry.branch, worktree_status(entry));
        if let Some(range) = r.tuicr_pin.as_ref().or(entry.pinned_range.as_ref()) {
            summary.push_str(&format!("  ·  Pinned {}", range.abbreviated()));
        }
        summary
    } else if let Some((checkout, scope)) = local {
        match scope {
            DiffScope::Branch(_) | DiffScope::BranchPair { .. } => {
                escaped_path(checkout).into_owned()
            }
            DiffScope::CommittedFile { base, head, .. }
            | DiffScope::ReportFiles {
                patch: ReportPatch::Committed { base, head },
                ..
            } => {
                let base = base.get(..8).unwrap_or(base);
                let head = head.get(..8).unwrap_or(head);
                format!("Pinned commits · {base}…{head}")
            }
            DiffScope::Untracked(_) => "Untracked file on the Rex host".into(),
            DiffScope::Conflict {
                side,
                missing_stages,
                ..
            } if missing_stages.contains(side) => {
                format!("{} · Comparing with an empty file", side.absent())
            }
            DiffScope::Conflict { side, .. } => {
                format!("Working tree compared with {}", side.query())
            }
            DiffScope::Tracked { .. } => {
                format!("{} · {checkout}", scope.label())
            }
            _ => format!("{} changes on the Rex host", scope.label()),
        }
    } else if let Some(info) = info {
        format!("{}  ·  @{}", info.key, info.author)
    } else {
        "Pull request".into()
    };
    if let Some(range) = &r.local_range {
        meta.push_str(&format!("  ·  {}", range.abbreviated()));
    }
    if let Some(pull) = pull
        && matches!(r.detail, Detail::Overview)
        && !pull.reasons.is_empty()
    {
        meta.push_str("  ·  ");
        meta.push_str(&pull.reasons.join("  ·  "));
    }
    if let Some(info) = info
        && !matches!(r.detail, Detail::Overview)
        && !info.head.is_empty()
        && !info.base.is_empty()
    {
        meta.push_str(&format!(
            "  ·  {} → {}",
            escaped_path(&info.head),
            escaped_path(&info.base)
        ));
    }
    if r.today_origin.is_some() {
        buttons = buttons.child(chrome_button(
            "review-back-to-today",
            "Back to Today",
            false,
            State::back_to_today,
        ));
    }
    if r.came_from_epic() {
        buttons = buttons.child(chrome_button(
            "review-back-to-epic",
            "Back to Epic",
            false,
            State::show_epic,
        ));
    }
    if let Some(Selection::Local { target, scope, .. }) = &r.selection
        && scope.is_branch_comparison()
        && crate::ui::terminal_for(s, target).is_some()
    {
        let target = target.clone();
        let focus = if matches!(scope, DiffScope::Branch(_)) {
            "git-compare"
        } else {
            "git-review-branch"
        };
        buttons = buttons.child(chrome_button(
            "review-back-to-git",
            "Back to Git",
            false,
            move |s, tx| {
                crate::command_ui::inspector::show_git(s, tx, &target, focus);
            },
        ));
    }
    if let Some(entry) = worktree
        && matches!(r.detail, Detail::Overview)
    {
        buttons = buttons.children(worktree_actions::button(r, entry));
    }
    buttons = buttons.children(worktree_editor::view(s));
    let mut patch_tools = show_patch_tools
        .then(|| patch_toolbar::view(s, touch_controls, compact_report_tools));
    if local_actions.is_none() {
        buttons = buttons.children(patch_tools.take());
    }
    let heading_file = diff::heading_file(r, title).filter(|_| !compact_report_tools);
    let mut caption = heading(title).key("review-detail-title");
    if compact_patch {
        caption = caption.help(format!("{title} · {meta}")).grow(1.0).min_w(0.0);
    }
    if let Some(file) = heading_file {
        caption = diff::file_heading(r, file, caption);
    }
    let identity = if compact_patch {
        row()
            .grow(1.0)
            .min_w(if touch_layout { 88.0 } else { 144.0 })
            .gap(8.0)
            .items_center()
            .child(caption)
            .children(key.filter(|key| *key != title).map(|key| {
                let compact_reference = r.agent_split.viewport().is_some_and(|width| width < 360);
                let caption = if compact_reference {
                    key.rfind('#').map_or(key, |start| &key[start..])
                } else {
                    key
                };
                text(caption)
                    .key("review-detail-pr-reference")
                    .label(key)
                    .font(crate::ui::type_scale::metadata().mono())
                    .color(color(theme::MUTED))
                    .min_w(0.0)
                    .max_w(138.0)
                    .truncate_head()
                    .help(key)
            }))
            .children(local.map(|_| {
                subhead(&meta)
                    .key("review-local-scope")
                    .min_w(0.0)
                    .max_w(196.0)
                    .help_when_truncated(&meta)
            }))
    } else {
        col()
            .grow(1.0)
            .min_w(if touch_layout && patch_loaded { 88.0 } else { 200.0 })
            .gap(3.0)
            .child(caption)
            .child(
                text(&meta)
                    .font(crate::ui::type_scale::metadata().mono())
                    .color(color(theme::MUTED))
                    .truncate()
                    .help_when_truncated(&meta),
            )
    }
    .key("review-detail-identity");
    let mut header = col()
        .key("review-detail-heading")
        .w_full()
        .min_w(0.0)
        .px(if compact_patch { 12.0 } else { 16.0 })
        .py(if compact_patch { 4.0 } else { 8.0 })
        .gap(if compact_patch { 3.0 } else { 6.0 })
        .child(
            row()
                .key("review-detail-primary-row")
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .items_center()
                .gap(8.0)
                .children((!compact_report_tools).then_some(identity))
                .child(buttons),
        );
    header = if show_patch_tools && local_actions.is_some() {
        header.child(
            row()
                .key("review-detail-patch-actions-row")
                .w_full()
                .min_w(0.0)
                .items_center()
                .flex_wrap()
                .gap(10.0)
                .children(local_actions)
                .children(patch_tools),
        )
    } else {
        header.children(local_actions).children(patch_tools)
    };
    header = header.children(worktree.and_then(|entry| worktree_actions::panel(r, entry)));
    header = header.children(authoring::view(s));
    if let Some(note) = pull.and_then(|pull| pull.bot_note.as_deref())
        && matches!(r.detail, Detail::Overview)
    {
        header = header.child(label(note).wrap());
    }
    if let Some(message) = &r.message
        && !r.report_file_missing()
    {
        header = header.child(
            text(message)
                .key("review-message")
                .font(crate::ui::type_scale::control())
                .color(color(theme::WORKING))
                .wrap(),
        );
    }
    let selection_actions = narrow_keyboard
        .then(|| diff::touch_selection_actions(s))
        .flatten();
    let (header, content) = match selection_actions {
        Some(actions) => (col().key("review-detail-heading").child(actions), diff::Header::Selection),
        // While editing on a phone, give this row to Find. At keyboard height
        // even the file footer would otherwise cover the active match.
        None if space.options_in_tabs || (touch_layout && s.patch_search_visible()) => (
            col().key("review-detail-heading").h(0.0),
            if space.hide_summary { diff::Header::Minimal } else { diff::Header::Standard },
        ),
        None if space.hide_summary => (header, diff::Header::Minimal),
        None if heading_file.is_some() => (header, diff::Header::File),
        None => (header, diff::Header::Standard),
    };
    let body = workspace::view(
        s,
        key,
        local.is_some(),
        linked,
        touch_controls,
        content,
    );
    let detail = col()
        .key("review-detail")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(header)
        .child(divider())
        .child(body);
    if compact_report_tools {
        detail.role("group").label(format!("{title} · {meta}"))
    } else {
        detail
    }
}

fn set_queue_visible(s: &mut State, visible: bool) {
    let review = &mut s.review;
    review.queue_size.cancel();
    review.picker = None;
    #[cfg(collie_webview)]
    if review.report_only() {
        review.show_report_queue = visible;
        return;
    }
    if let Some(group) = &mut review.report_files {
        group.show_queue = visible;
    } else if review.is_local_diff() {
        review.show_local_queue = visible;
    } else {
        review.show_queue = visible;
        crate::command_ui::CommandView::save_review_queue_visibility(s, visible);
    }
}

pub(crate) fn focus_queue(s: &mut State, tx: &mut Tx) {
    take_menu_focus_trigger(s);
    if !s.review.queue_visible() {
        set_queue_visible(s, true);
    }
    queue::focus(s, tx);
}

pub(crate) fn queue_action(s: &State) -> &'static str {
    if s.review.queue_visible() {
        "Hide Review queue"
    } else {
        "Show Review queue"
    }
}

pub(crate) fn agent_action(s: &State) -> Option<&'static str> {
    if s.review.is_local_diff() && s.review_companions().is_empty() {
        return None;
    }
    Some(if s.review.show_agent {
        "Hide Review agent"
    } else {
        "Show Review agent"
    })
}

pub(crate) fn toggle_queue(s: &mut State, tx: &mut Tx) {
    let visible = !s.review.queue_visible();
    set_queue_visible(s, visible);
    if visible {
        queue::reveal_selected(s, tx);
    } else if tx.focused().is_some_and(queue::owns_focus) {
        tx.focus_when_shown("review-queue-toggle", tx.focus_visible());
    }
}

pub(crate) fn toggle_agent(s: &mut State, tx: &mut Tx) {
    let owns_focus = tx.focused().is_some_and(|key| {
        let key = crate::terminal::search::focus_origin(s, key).unwrap_or(key);
        focus::agent_owns_focus(key)
            || matches!(
                key,
                "resize-review-companion" | "resize-review-native-agent" | "resize-review-tuicr"
            )
    });
    let visible = !s.review.show_agent;
    s.review.show_agent = visible;
    crate::command_ui::CommandView::save_review_agent_visibility(s, visible);
    s.review.show_agent_picker = false;
    s.review.companion_size.cancel();
    s.review.agent_split.cancel();
    s.review.tuicr_split.cancel();
    s.sync_review_previews();
    if !visible && owns_focus {
        tx.focus_when_shown("review-agent-toggle", tx.focus_visible());
    }
}

pub fn toolbar(s: &State, header: El) -> El {
    if !s.review.open {
        return header;
    }
    let queue_visible = s.review.queue_visible();
    let queue = chrome_button("review-queue-toggle", "", false, toggle_queue)
        .press_on_return()
        .label(queue_action(s))
        .help("Toggle Review queue visibility")
        .expanded(queue_visible);
    let header = header.child(crate::command_ui::panel_icon(queue, true, queue_visible));
    if let Some(label) = agent_action(s) {
        let agent_visible = s.review.show_agent;
        let agent = chrome_button("review-agent-toggle", "", false, toggle_agent)
            .press_on_return()
            .label(label)
            .help("Toggle Review agent visibility")
            .expanded(agent_visible);
        header.child(crate::command_ui::panel_icon(agent, false, agent_visible))
    } else {
        header
    }
}

pub(super) fn has_visible_ages(s: &State) -> bool {
    s.review.open
        && !s.epic.open
        && s.review.queue_visible()
        && (s.review.feed.updated.is_some()
            || s.review
                .feed
                .pulls
                .iter()
                .any(|pull| pull.updated_at.is_some()))
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompactPane {
    Queue,
    Detail,
    Agent,
}

impl CompactPane {
    fn resolve(self, selected: bool, has_agent: bool) -> Self {
        match self {
            Self::Agent if !has_agent && !selected => Self::Queue,
            Self::Agent if !has_agent => Self::Detail,
            Self::Detail if !selected => Self::Queue,
            pane => pane,
        }
    }
}

impl State {
    pub(crate) fn active_compact_review_pane(&self) -> CompactPane {
        let has_agent = self.compact_review_pane == CompactPane::Agent
            && !self.displayed_review_companions().is_empty();
        self.compact_review_pane
            .resolve(self.review.selection.is_some(), has_agent)
    }

    pub(crate) fn review_detail_visible(&self) -> bool {
        !self.compact_layout || self.active_compact_review_pane() == CompactPane::Detail
    }
}

fn compact_agent_context(s: &State) -> Option<El> {
    let review = &s.review;
    review.selection.as_ref()?;
    #[cfg(collie_webview)]
    let title = if review.report_only() {
        Cow::Borrowed(s.html.review_report_title()?)
    } else {
        review.source_title()
    };
    #[cfg(not(collie_webview))]
    let title = review.source_title();
    let reference = review.selection_key().filter(|key| *key != title.as_ref());
    Some(
        row()
            .key("compact-review-context")
            .grow(1.0)
            .min_w(0.0)
            .items_center()
            .gap(6.0)
            .px(6.0)
            .child(
                text(title.as_ref())
                    .key("review-detail-title")
                    .font(font(12.0, 600.0))
                    .color(color(theme::MUTED))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help_when_truncated(title.as_ref()),
            )
            .children(reference.map(|key| {
                let caption = key.rfind('#').map_or(key, |start| &key[start..]);
                text(caption)
                    .key("review-detail-pr-reference")
                    .label(key)
                    .help(key)
                    .font(crate::ui::type_scale::metadata().mono())
                    .color(color(theme::MUTED))
            })),
    )
}

pub(super) fn mobile_sidebar(s: &State, width: f32) -> El {
    queue::view(s, width, true, false)
}

pub fn view(
    s: &State,
    (width, height): (f32, f32),
    touch_layout: bool,
    touch_controls: bool,
    short_landscape: bool,
    mobile_navigation: bool,
    tab_status: Option<El>,
) -> El {
    let mut layout = row()
        .key("review")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .on_layout_tx(|s: &mut State, [_, _, width, height], tx| {
            let width_changed = s.review.queue_size.layout(width);
            let compact = height <= COMPACT_PATCH_HEIGHT;
            if height > 0.0 && s.review.compact_patch != compact {
                s.review.compact_patch = compact;
                s.review.reveal(tx);
                tx.instant();
            } else if !width_changed {
                tx.live_only();
            }
        });
    if touch_layout {
        let selected = s.review.selection.is_some();
        let has_agent = !s.displayed_review_companions().is_empty();
        let active = s.compact_review_pane.resolve(selected, has_agent);
        let vertical_tabs =
            short_landscape && !crate::ui::pane_tabs_replace_header(short_landscape, width);
        // The keyboard can leave room for only two navigation rows and
        // the code itself. Keep Options beside the tabs in that case.
        let two_bars = mobile_navigation && !vertical_tabs;
        let available = height - if two_bars { 88.0 } else { 44.0 };
        let searching = s.patch_search_visible();
        let space = PatchSpace {
            narrow_keyboard: short_landscape && width < 400.0,
            hide_summary: short_landscape && (searching || available < 124.0),
            options_in_tabs: short_landscape && two_bars && available < 80.0
                && active == CompactPane::Detail && s.review.file().is_some() && !searching,
        };
        let detail_caption = match s.review.detail {
            #[cfg(collie_webview)]
            _ if s.html.in_review() => "Report",
            Detail::Diff(_) => "Patch",
            Detail::Tuicr(_) => "tuicr",
            Detail::Overview => "Details",
        };
        let tab = |id: &'static str, title, pane| {
            crate::ui::controls::pane_tab(id, title, active == pane, move |s, tx| {
                s.compact_review_pane = pane;
                if pane != CompactPane::Agent {
                    s.review.show_agent_picker = false;
                } else if !s.review.show_agent {
                    s.review.show_agent = true;
                    s.sync_review_previews();
                }
                tx.instant();
            })
        };
        let mut keys = if mobile_navigation { Vec::new() } else { vec!["compact-review-queue"] };
        keys.extend(selected.then_some("compact-review-detail"));
        keys.extend(has_agent.then_some("compact-review-agent"));
        let controls = crate::ui::compact_pane_tabs(
            "compact-review-tabs",
            "Review panes",
            keys,
            vertical_tabs,
        )
            .children((!mobile_navigation).then(|| tab("compact-review-queue", "Queue", CompactPane::Queue)))
            .children(
                selected.then(|| tab("compact-review-detail", detail_caption, CompactPane::Detail)),
            )
            .children(has_agent.then(|| tab("compact-review-agent", "Agent", CompactPane::Agent)))
            .children(tab_status)
            .children(
                (active == CompactPane::Agent && !short_landscape)
                    .then(|| compact_agent_context(s))
                    .flatten(),
            );
        // In a short phone window, navigation can already occupy an entire
        // row above the tabs. Leave space for the result and Find's close button.
        let controls = if !vertical_tabs
            && short_landscape
            && (mobile_navigation || height < 160.0)
            && searching
        {
            el().key("compact-review-tabs").h(0.0)
        } else if space.options_in_tabs {
            row().w_full().items_center()
                .child(controls.w(0.0).grow(1.0).min_w(0.0))
                .child(patch_toolbar::options_button(s.review.patch_options_open, "Options", 44.0))
        } else {
            controls
        };
        let pane = match active {
            CompactPane::Queue if mobile_navigation && s.compact_drawer == Some(crate::ui::Drawer::Sessions) => el(),
            CompactPane::Queue => queue::view(
                s,
                if vertical_tabs { width - crate::ui::COMPACT_PANE_NAV_WIDTH } else { width },
                true,
                short_landscape,
            ).w_full(),
            CompactPane::Detail => {
                detail(s, true, touch_controls, space)
            }
            CompactPane::Agent => col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(
                    agent::view(s, Some(agent::CompactLayout {
                        short_landscape,
                        tight: crate::ui::tight_terminal(short_landscape, height),
                        phone_height: (mobile_navigation || (cfg!(target_os = "android") && width >= 280.0))
                            .then_some(height),
                    }))
                    .w_full(),
                )
                .children(questions::view(s).map(|view| view.w_full())),
        };
        return layout
            .clip_rounded(0.0)
            .child(if mobile_navigation && !selected && !has_agent {
                pane.w_full().grow(1.0)
            } else {
                crate::ui::compact_pane_layout(controls, pane, vertical_tabs)
            });
    }
    if s.review.queue_visible() {
        layout = layout
            .child(crate::ui::workspace_pane(queue::view(
                s,
                sizing::width(s),
                touch_controls,
                false,
            )))
            .child(sizing::handle());
    }
    layout.child(crate::ui::workspace_pane(detail(s, false, touch_controls, PatchSpace::default())))
}
