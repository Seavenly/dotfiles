use std::{borrow::Cow, collections::BTreeMap};

use collie::{
    review::pull_url,
    review_diff::{FileDiff, escaped_path},
    worker::{Command, ReviewAgentRoute, ReviewQuestionDestination},
};
use rune::{
    El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, auto_grow, col, el, row, text, text_input,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::{
    State,
    command_ui::CommandView,
    theme,
    ui::{chrome_button, color, divider, font, form_overlay, label, primary_button},
};

use super::{Detail, agent, diff};

mod batch;
mod code_match;
mod excerpt;
mod library;
mod list_view;
mod quote;
pub(crate) use excerpt::Excerpt;
#[cfg(collie_webview)]
pub(crate) use excerpt::report_selection;
pub(super) use excerpt::{
    code_line, code_selection, context_line, open_excerpt, selected_patch_hunks,
};
use list_view::listed_notes;
pub(super) use quote::CodeQuote;
pub(super) use quote::KEY as SAVED_CODE_QUOTE;

const MAX_DRAFTS: usize = 128;
const MAX_BODY: usize = 4096;
const DRAFTS_FULL: &str = "Draft limit reached. Remove a saved draft to make room.";
const COPIED_DRAFTS_FULL: &str = "Copied with context. Remove a saved draft to make room.";
const COPIED_SAVE_UNAVAILABLE: &str = "Copied with context. Draft storage is unavailable.";
const SAVE_BEFORE_CLOSE: &str = "Save or cancel this draft before closing Collie.";
const INPUT: &str = "review-draft-input";
const QUESTION_PREPARE: &str = "review-question-prepare";
const PREPARE_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Command-Shift-Enter"
} else {
    "Ctrl-Shift-Enter"
};
const LIST: &str = "review-draft-list";
const FILTER: &str = "review-draft-filter";
const SAVE_UNAVAILABLE: &str =
    "Draft storage is unavailable. Keep this editor open or copy your text.";

fn draft_action(key: &str, title: &str, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    chrome_button(key, title, false, action).press_on_return()
}

fn touch_action(control: El, touch: bool) -> El {
    if touch {
        control.h(44.0).min_w(44.0)
    } else {
        control
    }
}

fn save_action(title: &str, can_prepare: bool) -> El {
    let key = "review-draft-save";
    let control = if can_prepare {
        draft_action(key, title, save)
    } else {
        primary_button(key, title, save)
    };
    control.shortcut_hint(if cfg!(target_os = "macos") {
        "Command-S"
    } else {
        "Ctrl-S"
    })
}

#[derive(PartialEq, Eq)]
pub(super) struct Scope<'a> {
    pub(super) key: Cow<'a, str>,
    previous_key: Option<String>,
}

impl<'a> Scope<'a> {
    pub(super) fn new(key: Cow<'a, str>, previous_key: Option<String>) -> Self {
        Self { key, previous_key }
    }

    fn contains(&self, key: &str) -> bool {
        self.key == key || self.previous_key.as_deref() == Some(key)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Anchor {
    pub(crate) pr: String,
    pub(crate) signature: String,
    pub(crate) path: String,
    pub(crate) left: bool,
    pub(crate) line: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) hunk: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) excerpt: Option<Excerpt>,
}

impl Anchor {
    fn same_location(&self, other: &Self) -> bool {
        self.signature == other.signature
            && self.path == other.path
            && self.line == other.line
            && self.left == other.left
            && self.hunk == other.hunk
            && self.excerpt == other.excerpt
    }

    fn location(&self) -> String {
        if let Some(excerpt) = &self.excerpt {
            return excerpt.location(self);
        }
        self.code_location()
    }

    fn code_location(&self) -> String {
        let side = if self.left { "old" } else { "new" };
        let prefix = if self.hunk { "Hunk at " } else { "" };
        format!(
            "{prefix}{}:{} ({side})",
            escaped_path(&self.path),
            self.line
        )
    }

    fn matches(&self, file: &FileDiff) -> bool {
        self.signature == file.signature
            && if self.left {
                file.old_path.as_deref().unwrap_or(&file.path) == self.path
            } else {
                file.path == self.path
            }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Note {
    anchor: Anchor,
    body: String,
    #[serde(default, skip_serializing_if = "Kind::is_note")]
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation: Option<Conversation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code_fingerprint: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local_patch: Option<super::GitPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_context: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Conversation {
    owner: String,
    label: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    #[default]
    Note,
    Issue,
    Suggestion,
    Nit,
    Question,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Note,
        Self::Question,
        Self::Issue,
        Self::Suggestion,
        Self::Nit,
    ];

    fn is_note(&self) -> bool {
        *self == Self::Note
    }

    fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Issue => "Issue",
            Self::Suggestion => "Suggestion",
            Self::Nit => "Nit",
            Self::Question => "Question",
        }
    }

    fn tone(self) -> theme::Role {
        match self {
            Self::Note | Self::Question => theme::LINK,
            Self::Issue => theme::ERROR_TEXT,
            Self::Suggestion => theme::WORKING,
            Self::Nit => theme::PROSE,
        }
    }
}

impl Note {
    fn heading(&self) -> String {
        if self.kind.is_note() {
            self.anchor.location()
        } else {
            format!("{} · {}", self.kind.label(), self.anchor.location())
        }
    }

    fn body_with_source(&self) -> Cow<'_, str> {
        if let Some(excerpt) = &self.anchor.excerpt {
            Cow::Owned(format!(
                "{}\n\n{}",
                self.body,
                excerpt.context(&self.anchor)
            ))
        } else if let Some(context) = &self.source_context {
            Cow::Owned(format!("{}\n\n{context}", self.body))
        } else {
            Cow::Borrowed(&self.body)
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct Notes(Vec<Note>);

impl Notes {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn set(&mut self, anchor: &Anchor, value: Option<Note>) {
        if let Some(index) = self.0.iter().position(|note| &note.anchor == anchor) {
            self.0.remove(index);
        }
        if let Some(note) = value {
            if anchor != &note.anchor {
                self.0.retain(|existing| existing.anchor != note.anchor);
            }
            self.0.insert(0, note);
        }
    }

    pub(crate) fn relocate(
        &mut self,
        source: &Anchor,
        target: &Anchor,
        fingerprint: Option<[u8; 32]>,
        local_patch: Option<super::GitPatch>,
        source_context: Option<String>,
    ) {
        if source.pr == target.pr
            && self.get(target).is_none()
            && let Some(note) = self.0.iter_mut().find(|note| &note.anchor == source)
        {
            note.anchor = target.clone();
            note.code_fingerprint = fingerprint;
            note.source_context = source_context;
            if local_patch.is_some() {
                note.local_patch = local_patch;
            }
        }
    }

    fn get(&self, anchor: &Anchor) -> Option<&Note> {
        self.0.iter().find(|note| &note.anchor == anchor)
    }

    fn for_review<'a>(
        &'a self,
        scope: Option<Scope<'a>>,
        report: Option<&'a str>,
    ) -> impl Iterator<Item = &'a Note> + 'a {
        self.0.iter().filter(move |note| {
            matches_report(&note.anchor, report)
                || scope
                    .as_ref()
                    .is_some_and(|scope| scope.contains(&note.anchor.pr))
        })
    }
}

enum Page {
    List,
    Actions(Box<list_view::ActionPage>),
    Batch(batch::Preview),
    Editor(Box<Editor>),
    Move(Box<Relocation>),
}

struct Relocation {
    source: Anchor,
    target: Anchor,
    patch_revision: u64,
}

struct Editor {
    anchor: Anchor,
    value: TextEdit,
    kind: Kind,
    from_list: bool,
    error: Option<&'static str>,
    question: Option<Question>,
}

/// An interrupted editor's text, stored separately from a saved review note.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct EditorBuffer {
    pub(crate) anchor: Anchor,
    body: String,
    kind: Kind,
}

impl Editor {
    fn has_edits(&self, notes: &Notes) -> bool {
        if let Some(saved) = notes.get(&self.anchor) {
            self.value.text != saved.body || self.kind != saved.kind
        } else {
            !self.value.text.is_empty()
        }
    }
}

struct Question {
    context: String,
    recipient: Option<(agent::Request, String)>,
}

pub(super) struct Panel {
    page: Page,
    paused_editor: Option<Box<Editor>>,
    close_notice: bool,
    search: list_view::SearchCache,
    origin: Origin,
    selected: usize,
    filter: Option<TextEdit>,
    marked: Vec<Anchor>,
    preparing: Option<Preparation>,
    library: bool,
    /// A comment written over a report in Command, rather than in Review.
    in_place: Option<InPlace>,
}

/// Where a comment over a report in Command opens: just below the text it quotes.
pub(super) struct InPlace {
    #[cfg(collie_webview)]
    pub(super) report: String,
    /// The quoted text's box in the window, when the page reported it.
    #[cfg(collie_webview)]
    pub(super) area: Option<[f32; 4]>,
}

struct Preparation {
    destination: PasteDestination,
    reply: oneshot::Receiver<Result<(), &'static str>>,
    position: Option<SourcePosition>,
    focus_on_error: &'static str,
}

enum PasteDestination {
    Review(ReviewAgentRoute),
    #[cfg(collie_webview)]
    CommandReport(Box<crate::local_html::CommandReportPaste>),
}

enum Origin {
    Control(String),
    Conversation(String),
    #[cfg(collie_webview)]
    Report {
        id: String,
        page_epoch: u64,
    },
}

impl Origin {
    fn capture(s: &State, tx: &Tx) -> Self {
        let agent = s.focused_review_agent(tx);
        if agent.is_some()
            && let Some(owner) = s
                .review
                .requested_agent
                .as_ref()
                .and_then(agent::Request::owner)
        {
            return Self::Conversation(owner.to_owned());
        }
        #[cfg(collie_webview)]
        if s.html.in_review() && agent.is_none() {
            let key = tx
                .focused()
                .filter(|key| key.starts_with("report-"))
                .unwrap_or("report-comment");
            return Self::Control(key.to_owned());
        }
        let key = match tx.focused() {
            Some("diff-drafts") => super::patch_toolbar::options_origin(&s.review),
            Some(key) => key,
            None => super::patch_toolbar::OPTIONS,
        };
        Self::Control(key.to_owned())
    }

    fn restore(self, s: &mut State, tx: &mut Tx) {
        match self {
            Self::Control(key) => tx.focus_when_shown(key, tx.by_keys()),
            #[cfg(collie_webview)]
            Self::Report { id, page_epoch } => {
                if s.html
                    .shown_report()
                    .is_some_and(|binding| binding.id == id)
                    && crate::local_html::page_epoch() == page_epoch
                {
                    crate::local_html::focus_returned_report(s, tx);
                } else if s.html.in_review() {
                    tx.focus_when_shown("report-comment", tx.by_keys());
                } else {
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            }
            Self::Conversation(owner) => {
                if s.review
                    .requested_agent
                    .as_ref()
                    .and_then(agent::Request::owner)
                    == Some(owner.as_str())
                    && s.focus_review_agent(tx)
                {
                    return;
                }
                #[cfg(collie_webview)]
                if s.html.in_review() {
                    crate::local_html::focus_returned_report(s, tx);
                    return;
                }
                tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
            }
        }
    }
}

#[cfg(collie_webview)]
pub(crate) fn return_to_report_on_close(s: &mut State) {
    if let Some(binding) = s.html.shown_report()
        && let Some(panel) = &mut s.review.draft_panel
    {
        panel.origin = Origin::Report {
            id: binding.id.clone(),
            page_epoch: crate::local_html::page_epoch(),
        };
    }
}

enum SourceList {
    Review {
        scope: String,
        report: Option<String>,
    },
    Library,
}

pub(super) struct SourcePosition {
    list: SourceList,
    anchor: Anchor,
    filter: Option<String>,
    marked: Vec<Anchor>,
}

impl SourcePosition {
    fn capture(s: &State, anchor: &Anchor) -> Option<Self> {
        let panel = s.review.draft_panel.as_ref()?;
        match &panel.page {
            Page::List | Page::Batch(_) => {}
            Page::Editor(editor) if editor.from_list => {}
            _ => return None,
        }
        let list = if panel.library {
            SourceList::Library
        } else {
            SourceList::Review {
                scope: draft_scope(s)?.key.into_owned(),
                report: selected_report(s).map(str::to_owned),
            }
        };
        Some(Self {
            list,
            anchor: anchor.clone(),
            filter: panel
                .filter
                .as_ref()
                .filter(|input| !input.text.trim().is_empty())
                .map(|input| input.text.clone()),
            // Leaving the list to read a source keeps its marks. Preparing a
            // message leaves the editor or preview and clears that selection.
            marked: if matches!(panel.page, Page::List) {
                panel.marked.clone()
            } else {
                Vec::new()
            },
        })
    }

    fn close_panel(s: &mut State, position: Option<Self>) {
        if let Some(position) = position {
            let saved = match position.list {
                SourceList::Review { .. } => &mut s.review.draft_source_position,
                SourceList::Library => &mut s.review.draft_library_position,
            };
            *saved = Some(position);
        }
        s.review.draft_panel = None;
    }

    fn matches(&self, s: &State, library: bool) -> bool {
        match &self.list {
            SourceList::Library => library,
            SourceList::Review { scope, report } => {
                !library
                    && draft_scope(s).is_some_and(|current| current.key == *scope)
                    && selected_report(s) == report.as_deref()
            }
        }
    }
}

pub(super) fn report_scope(id: &str) -> String {
    format!("report/{id}")
}

/// The drafts the current view works with. A report open beside its terminal
/// keeps to its own drafts, whatever Review last showed.
pub(super) fn draft_scope(s: &State) -> Option<Scope<'_>> {
    #[cfg(collie_webview)]
    if !s.review.open
        && let Some(binding) = s
            .html
            .shown_report()
            .filter(|binding| s.html.shows_in_command(binding))
    {
        return Some(Scope::new(Cow::Owned(report_scope(&binding.id)), None));
    }
    s.review.draft_scope()
}

fn matches_report(anchor: &Anchor, report: Option<&str>) -> bool {
    report.is_some_and(|id| anchor.excerpt.as_ref().and_then(Excerpt::report_id) == Some(id))
}

fn selected_report(s: &State) -> Option<&str> {
    #[cfg(collie_webview)]
    {
        s.review
            .draft_report_id
            .as_deref()
            .or_else(|| {
                s.review
                    .report_origin
                    .as_ref()
                    .map(|report| report.id.as_str())
            })
            .or_else(|| {
                // A report open beside its terminal keeps its own drafts.
                (!s.review.open)
                    .then(|| s.html.shown_report())
                    .flatten()
                    .filter(|binding| s.html.shows_in_command(binding))
                    .map(|binding| binding.id.as_str())
            })
    }
    #[cfg(not(collie_webview))]
    {
        let _ = s;
        None
    }
}

#[cfg(collie_webview)]
pub(crate) fn has_report_notes(s: &State, id: &str) -> bool {
    s.command
        .review_drafts()
        .0
        .iter()
        .any(|note| matches_report(&note.anchor, Some(id)))
}

#[cfg(collie_webview)]
fn report_mark<'a>(
    anchor: &'a Anchor,
    report: &collie::hq::Report,
    page: &str,
    page_revision: &str,
) -> Option<crate::reports::DraftMark<'a>> {
    if anchor.path != page {
        return None;
    }
    let Excerpt::Report {
        id,
        text,
        page_revision: saved,
        modified,
        revision,
        span: Some(span),
    } = anchor.excerpt.as_ref()?
    else {
        return None;
    };
    (id == &report.id
        && saved.as_deref() == Some(page_revision)
        && *modified == report.modified
        && *revision == report.revision
        && text.len() <= excerpt::MAX_EXCERPT
        && span.bounded())
    .then_some(crate::reports::DraftMark {
        span,
        quote: text,
        active: false,
    })
}

#[cfg(collie_webview)]
fn report_notes_at<'a>(
    s: &'a State,
    report: &collie::hq::Report,
    page: &str,
    page_revision: &str,
) -> impl Iterator<Item = (&'a Note, crate::reports::DraftMark<'a>)> {
    s.command.review_drafts().0.iter().filter_map(move |note| {
        Some((
            note,
            report_mark(&note.anchor, report, page, page_revision)?,
        ))
    })
}

#[cfg(collie_webview)]
/// The report comment being written or edited, whose quote its page keeps in view.
pub(crate) fn active_report_anchor(s: &State) -> Option<&Anchor> {
    match &s.review.draft_panel.as_ref()?.page {
        Page::Editor(editor) if editor.anchor.excerpt.as_ref()?.report_id().is_some() => {
            Some(&editor.anchor)
        }
        _ => None,
    }
}

#[cfg(collie_webview)]
pub(crate) fn report_marks<'a>(
    s: &'a State,
    report: &collie::hq::Report,
    page: &str,
    page_revision: &str,
) -> Vec<crate::reports::DraftMark<'a>> {
    let active = active_report_anchor(s);
    let mut marks: Vec<_> = report_notes_at(s, report, page, page_revision)
        .map(|(note, mut mark)| {
            mark.active = Some(&note.anchor) == active;
            mark
        })
        .collect();
    // A new comment has no saved mark yet, so its quote joins after the saved ones.
    if let Some(anchor) = active
        && !marks.iter().any(|mark| mark.active)
        && let Some(mut mark) = report_mark(anchor, report, page, page_revision)
    {
        mark.active = true;
        marks.push(mark);
    }
    marks
}

#[cfg(collie_webview)]
pub(crate) fn report_mark_anchor(
    s: &State,
    report: &collie::hq::Report,
    page: &str,
    page_revision: &str,
    index: usize,
) -> Option<Anchor> {
    report_notes_at(s, report, page, page_revision)
        .nth(index)
        .map(|(note, _)| note.anchor.clone())
}

#[cfg(collie_webview)]
pub(crate) fn edit_report_mark(s: &mut State, anchor: Anchor, tx: &mut Tx) -> bool {
    if !current_source(s, &anchor) {
        return false;
    }
    edit(s, anchor, false, tx);
    open(s)
}

pub(crate) fn open(s: &State) -> bool {
    s.review.draft_panel.is_some()
}

pub(crate) fn count(s: &State) -> usize {
    s.command
        .review_drafts()
        .for_review(draft_scope(s), selected_report(s))
        .count()
}

pub(crate) fn library_available(s: &State) -> bool {
    !s.command.review_drafts().0.is_empty() || !s.review.deleted_drafts.is_empty()
}

/// Opens the comment over its report in Command, near the text it quotes.
#[cfg(collie_webview)]
pub(crate) fn place_over_report(
    s: &mut State,
    binding: &crate::reports::Binding,
    area: Option<[f32; 4]>,
) {
    if !s.html.shows_in_command(binding) {
        return;
    }
    if let Some(panel) = &mut s.review.draft_panel {
        panel.in_place = Some(InPlace {
            report: binding.id.clone(),
            area,
        });
    }
}

/// Whether a comment is open over a report in Command, which hides the page under it.
pub(crate) fn commenting_over_report(s: &State) -> bool {
    s.review
        .draft_panel
        .as_ref()
        .is_some_and(|panel| panel.in_place.is_some())
}

pub(crate) fn library_open(s: &State) -> bool {
    s.review
        .draft_panel
        .as_ref()
        .is_some_and(|panel| panel.library)
}

pub(crate) fn can_undo_delete(s: &State) -> bool {
    !s.review.deleted_drafts.is_empty()
        && s.review.deleted_drafts.iter().all(|note| {
            (library_open(s) || matches_draft(s, &note.anchor))
                && s.command.review_drafts().get(&note.anchor).is_none()
        })
}

pub(super) struct Preview {
    pub(super) anchor: Anchor,
    body: String,
    kind: Kind,
}

pub(super) type Marks = BTreeMap<(bool, u32), Preview>;

pub(super) fn marked_lines(s: &State, file: &FileDiff) -> Marks {
    let mut marks = Marks::new();
    for note in for_file(s, file).filter(|note| !note.anchor.hunk) {
        marks
            .entry((note.anchor.left, note.anchor.line))
            .or_insert_with(|| Preview {
                anchor: note.anchor.clone(),
                body: draft_preview(&note.body, 320),
                kind: note.kind,
            });
    }
    marks
}

pub(super) fn inline(draft: &Preview, old: bool, line: u32) -> El {
    let side = if old { "old" } else { "new" };
    let heading = if draft.kind.is_note() {
        "Draft".to_owned()
    } else {
        format!("{} · Draft", draft.kind.label())
    };
    let tone = color(draft.kind.tone());
    col().w_full().min_w(0.0).px(10.0).py(3.0).child(
        row()
            .role("group")
            .label(format!("Local draft on {side} line {line}"))
            .w_full()
            .min_w(0.0)
            .fill(color(theme::PANEL))
            .radius(4.0)
            .child(el().w(2.0).fill(tone))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .px(8.0)
                    .py(5.0)
                    .child(
                        text(heading)
                            .key(format!("diff-inline-draft-kind/{side}/{line}"))
                            .font(font(10.0, 650.0))
                            .color(tone),
                    )
                    .child(
                        text(&draft.body)
                            .key(format!("diff-inline-draft/{side}/{line}"))
                            .font(crate::ui::type_scale::control())
                            .color(color(theme::TEXT))
                            .wrap()
                            .max_lines(3)
                            .selectable(true)
                            .help_when_truncated(&draft.body),
                    ),
            ),
    )
}

fn for_file<'a>(s: &'a State, file: &'a FileDiff) -> impl Iterator<Item = &'a Note> + 'a {
    s.command
        .review_drafts()
        .for_review(draft_scope(s), selected_report(s))
        .filter(move |note| note.anchor.matches(file))
}

pub(super) fn count_on_file(s: &State, file: &FileDiff) -> usize {
    for_file(s, file).count()
}

pub(crate) fn agent_shortcut(s: &mut State, tx: &mut Tx) -> bool {
    if s.focused_review_agent(tx).is_none()
        || s.review.draft_scope().is_none()
        || crate::command_ui::workspace_overlay_open(s)
    {
        return false;
    }
    if tx.key_repeat() {
        tx.live_only();
    } else {
        list(s, tx);
    }
    true
}

pub(crate) fn list(s: &mut State, tx: &mut Tx) {
    if draft_scope(s).is_some() {
        open_list(s, tx, false);
    }
}

/// Opens a report's drafts over it in Command, rather than in Review.
#[cfg(collie_webview)]
pub(crate) fn list_over_report(s: &mut State, binding: &crate::reports::Binding, tx: &mut Tx) {
    if s.review.open || !s.html.shows_in_command(binding) {
        return;
    }
    open_list(s, tx, false);
    place_over_report(s, binding, None);
}

pub(crate) fn list_all(s: &mut State, tx: &mut Tx) {
    open_list(s, tx, true);
}

fn open_list(s: &mut State, tx: &mut Tx, library: bool) {
    let position = if library {
        s.review.draft_library_position.take()
    } else {
        s.review.draft_source_position.take()
    };
    let mut panel = Panel {
        page: Page::List,
        paused_editor: None,
        close_notice: false,
        search: list_view::SearchCache::default(),
        origin: Origin::capture(s, tx),
        selected: 0,
        filter: None,
        marked: Vec::new(),
        preparing: None,
        library,
        in_place: None,
    };
    if let Some(position) = position.filter(|position| position.matches(s, library)) {
        panel.filter = position.filter.map(|text| TextEdit::new(&text));
        panel.selected = listed_notes(s, &panel)
            .position(|note| note.anchor == position.anchor)
            .unwrap_or(0);
        panel.marked = position
            .marked
            .into_iter()
            .filter(|anchor| {
                matches_draft(s, anchor) && s.command.review_drafts().get(anchor).is_some()
            })
            .collect();
        tx.scroll_into_view_in(LIST, list_view::row_key(panel.selected));
    }
    s.review.draft_panel = Some(panel);
    tx.focus_when_shown(LIST, tx.by_keys());
}

fn question_context(s: &State, anchor: &Anchor) -> Option<String> {
    if let Some(excerpt) = &anchor.excerpt {
        return Some(excerpt.context(anchor));
    }
    if s.command.review_drafts().get(anchor)?.kind != Kind::Question {
        return None;
    }
    code_context(s, anchor)
}

fn code_context(s: &State, anchor: &Anchor) -> Option<String> {
    let Detail::Diff(patch) = &s.review.detail else {
        return None;
    };
    let (file, line) = code_match::exact(patch, anchor)?;
    diff::question_context(&s.review, file, line, anchor.left, anchor.hunk)
}

pub(super) fn edit(s: &mut State, anchor: Anchor, from_list: bool, tx: &mut Tx) {
    if library_open(s) && from_list {
        if s.command.review_drafts().get(&anchor).is_some() {
            open_editor(s, anchor, true, None, tx);
        }
        return;
    }
    let anchor = matching_anchor(s, anchor);
    let question = question_context(s, &anchor).map(|context| question(s, &anchor, context));
    open_editor(s, anchor, from_list, question, tx);
}

pub(super) fn ask(s: &mut State, anchor: Anchor, context: String, tx: &mut Tx) {
    let anchor = matching_anchor(s, anchor);
    let question = question(s, &anchor, context);
    open_editor(s, anchor, false, Some(question), tx);
}

/// The conversation a report open beside its terminal belongs to, outside Review.
fn command_report_owner(s: &State) -> Option<&str> {
    #[cfg(collie_webview)]
    if !s.review.open
        && let Some(binding) = s.html.shown_report()
        && s.html.shows_in_command(binding)
    {
        return crate::reports::report_agent(s, &binding.target);
    }
    let _ = s;
    None
}

fn question(s: &State, anchor: &Anchor, context: String) -> Question {
    let saved = s
        .command
        .review_drafts()
        .get(anchor)
        .and_then(|note| note.conversation.as_ref());
    let companion = if let Some(saved) = saved {
        s.live_review_conversation(&saved.owner)
            .map(agent::Companion::Tracked)
    } else if let Some(owner) = command_report_owner(s) {
        s.live_review_conversation(owner)
            .map(agent::Companion::Tracked)
    } else {
        s.review_companion().filter(|candidate| {
            s.review.report_origin.as_ref().is_none_or(|report| {
                crate::reports::published(s, candidate.target())
                    .is_some_and(|current| report.id == current.id)
            })
        })
    };
    let recipient = companion
        .filter(|candidate| {
            anchor
                .excerpt
                .as_ref()
                .and_then(Excerpt::report_id)
                .is_none_or(|id| {
                    crate::reports::published(s, candidate.target())
                        .is_some_and(|report| report.id == id)
                })
        })
        .map(|candidate| (candidate.request(), candidate.label()));
    Question { context, recipient }
}

pub(super) fn has_draft(s: &State, anchor: &Anchor) -> bool {
    find_draft(s, anchor).is_some()
}

fn find_draft<'a>(s: &'a State, anchor: &Anchor) -> Option<&'a Note> {
    let notes = s.command.review_drafts();
    notes.get(anchor).or_else(|| {
        notes
            .for_review(draft_scope(s), selected_report(s))
            .find(|note| note.anchor.same_location(anchor))
    })
}

fn matching_anchor(s: &State, anchor: Anchor) -> Anchor {
    find_draft(s, &anchor).map_or(anchor, |note| note.anchor.clone())
}

fn open_editor(
    s: &mut State,
    anchor: Anchor,
    from_list: bool,
    question: Option<Question>,
    tx: &mut Tx,
) {
    let note = s.command.review_drafts().get(&anchor);
    if !(matches_draft(s, &anchor) || (library_open(s) && note.is_some())) {
        return;
    }
    let buffer = s.command.review_editor_buffer(&anchor);
    let value = TextEdit::new(buffer.map_or_else(
        || note.map_or("", |note| note.body.as_str()),
        |buffer| buffer.body.as_str(),
    ));
    let kind = if let Some(buffer) = buffer {
        buffer.kind
    } else if question.is_some() {
        Kind::Question
    } else {
        note.map_or(Kind::default(), |note| note.kind)
    };
    crate::command_ui::navigation::clear_review_editor_feedback(s);
    let page = Page::Editor(Box::new(Editor {
        anchor,
        value,
        kind,
        from_list,
        error: None,
        question,
    }));
    if let Some(panel) = &mut s.review.draft_panel {
        panel.page = page;
    } else {
        s.review.draft_panel = Some(Panel {
            page,
            paused_editor: None,
            close_notice: false,
            search: list_view::SearchCache::default(),
            origin: Origin::capture(s, tx),
            selected: 0,
            filter: None,
            marked: Vec::new(),
            preparing: None,
            library: false,
            in_place: None,
        });
    }
    tx.focus_when_shown(INPUT, false);
}

fn matches_scope(r: &super::ReviewState, anchor: &Anchor) -> bool {
    r.draft_scope()
        .is_some_and(|scope| scope.contains(&anchor.pr))
}

fn matches_draft(s: &State, anchor: &Anchor) -> bool {
    draft_scope(s).is_some_and(|scope| scope.contains(&anchor.pr))
        || matches_report(anchor, selected_report(s))
}

pub(crate) fn hold_edited_draft_on_close(s: &mut State, tx: &mut Tx) -> bool {
    let Some(panel) = &mut s.review.draft_panel else {
        return false;
    };
    let notes = s.command.review_drafts();
    let editing = matches!(&panel.page, Page::Editor(editor) if editor.has_edits(notes));
    if !editing
        && panel
            .paused_editor
            .as_ref()
            .is_none_or(|editor| !editor.has_edits(notes))
    {
        return false;
    }
    panel.close_notice = true;
    if editing {
        tx.focus_when_shown(INPUT, tx.by_keys());
    }
    tx.announce(SAVE_BEFORE_CLOSE, rune::LiveRegion::Polite);
    true
}

fn close(s: &mut State, tx: &mut Tx) {
    if s.review
        .draft_panel
        .as_ref()
        .is_some_and(|panel| panel.preparing.is_some())
    {
        return;
    }
    if list_view::back_from_actions(s, tx) {
        return;
    }
    if crate::system_back::in_progress() {
        if !remember_editor_buffer(s) {
            return;
        }
    } else if let Some(Panel { page: Page::Editor(editor), .. }) = &s.review.draft_panel
        && !CommandView::write_review_editor_buffer(s, editor.anchor.clone(), None)
    {
        set_editor_error(s, SAVE_UNAVAILABLE);
        return;
    }
    let Some(mut panel) = s.review.draft_panel.take() else {
        return;
    };
    if matches!(panel.page, Page::List)
        && let Some(mut editor) = panel.paused_editor.take()
    {
        editor.error = (s.command.review_drafts().0.len() >= MAX_DRAFTS).then_some(DRAFTS_FULL);
        panel.page = Page::Editor(editor);
        panel.library = false;
        panel.selected = 0;
        panel.filter = None;
        s.review.draft_panel = Some(panel);
        tx.focus_when_shown(INPUT, tx.by_keys());
        return;
    }
    let return_to_list = match &panel.page {
        Page::Editor(editor) => editor.from_list,
        Page::Move(_) | Page::Batch(_) => true,
        Page::List | Page::Actions(_) => false,
    };
    if return_to_list {
        panel.close_notice &= panel.paused_editor.is_some();
        panel.selected = panel
            .selected
            .min(listed_notes(s, &panel).count().saturating_sub(1));
        panel.page = Page::List;
        s.review.draft_panel = Some(panel);
        tx.focus_when_shown(LIST, tx.by_keys());
    } else {
        panel.origin.restore(s, tx);
    }
}

fn capacity_error(error: Option<&str>) -> bool {
    matches!(error, Some(DRAFTS_FULL | COPIED_DRAFTS_FULL))
}

fn manage_capacity(s: &mut State, tx: &mut Tx) {
    let Some(panel) = &mut s.review.draft_panel else {
        return;
    };
    if panel.paused_editor.is_some()
        || panel.preparing.is_some()
        || !matches!(&panel.page, Page::Editor(editor)
            if !editor.from_list && capacity_error(editor.error))
    {
        return;
    }
    if let Page::Editor(editor) = std::mem::replace(&mut panel.page, Page::List) {
        panel.paused_editor = Some(editor);
        panel.library = true;
        panel.selected = 0;
        panel.filter = None;
        panel.marked.clear();
        tx.scroll_to_instant(LIST, 0.0, 0.0);
        tx.focus_when_shown(LIST, tx.by_keys());
    }
}

#[derive(Clone, Copy)]
enum Save {
    Draft,
    CopyQuestion,
    PrepareQuestion,
}

fn save(s: &mut State, tx: &mut Tx) {
    save_with(s, tx, Save::Draft);
}

fn editor_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('s') && !event.mods.shift && !event.mods.alt {
        if tx.key_repeat() {
            tx.live_only();
        } else {
            save(s, tx);
        }
        return true;
    }
    if event.key != Key::Enter || !(event.mods.cmd || event.mods.ctrl) || event.mods.alt {
        return false;
    }
    if !tx.key_repeat() {
        let asking = matches!(&s.review.draft_panel, Some(Panel { page: Page::Editor(editor), .. })
            if editor.question.is_some());
        let mods = event.mods;
        let prepare = asking
            && mods.shift
            && if cfg!(target_os = "macos") {
                mods.cmd && !mods.ctrl
            } else {
                mods.ctrl && !mods.logo
            };
        save_with(
            s,
            tx,
            if prepare {
                Save::PrepareQuestion
            } else {
                Save::Draft
            },
        );
    }
    true
}

fn prepare_saved(s: &mut State, anchor: Anchor, tx: &mut Tx) {
    edit(s, anchor, true, tx);
    save_with(s, tx, Save::PrepareQuestion);
}

fn set_editor_error(s: &mut State, error: &'static str) {
    if let Some(Panel {
        page: Page::Editor(editor),
        ..
    }) = &mut s.review.draft_panel
    {
        editor.error = Some(error);
    }
}

fn remember_editor_buffer(s: &mut State) -> bool {
    let Some(Panel { page: Page::Editor(editor), .. }) = &s.review.draft_panel else {
        return true;
    };
    let anchor = editor.anchor.clone();
    let buffer = editor.has_edits(s.command.review_drafts()).then(|| EditorBuffer {
        anchor: anchor.clone(),
        body: editor.value.text.clone(),
        kind: editor.kind,
    });
    if !CommandView::write_review_editor_buffer(s, anchor, buffer) {
        set_editor_error(s, SAVE_UNAVAILABLE);
        return false;
    }
    true
}

fn save_with(s: &mut State, tx: &mut Tx, action: Save) {
    let Some(Panel {
        page: Page::Editor(editor),
        preparing: None,
        library,
        ..
    }) = &s.review.draft_panel
    else {
        return;
    };
    let copying = matches!(action, Save::CopyQuestion);
    let can_save = s.command.can_write_review_drafts();
    if !copying && !can_save {
        set_editor_error(s, SAVE_UNAVAILABLE);
        return;
    }
    let Editor {
        anchor,
        value,
        kind,
        ..
    } = editor.as_ref();
    let body = value.text.trim();
    let from_list = editor.from_list;
    let saved = s.command.review_drafts();
    let full = saved.get(anchor).is_none() && saved.0.len() >= MAX_DRAFTS;
    let error = if body.is_empty() {
        Some("Enter a note before saving.")
    } else if body.len() > MAX_BODY {
        Some("Use up to 4 KiB of text per draft.")
    } else if full && !copying {
        Some(DRAFTS_FULL)
    } else {
        None
    };
    if let Some(error) = error {
        set_editor_error(s, error);
        return;
    }
    let anchor = anchor.clone();
    let library = *library
        && matches!(action, Save::Draft)
        && s.command.review_drafts().get(&anchor).is_some();
    if !library && !matches_draft(s, &anchor) {
        return;
    }
    let scope_key = if library {
        anchor.pr.clone()
    } else if let Some(id) = anchor.excerpt.as_ref().and_then(Excerpt::report_id) {
        report_scope(id)
    } else if let Some(scope) = draft_scope(s) {
        scope.key.into_owned()
    } else {
        return;
    };
    let mut position = matches!(action, Save::PrepareQuestion)
        .then(|| SourcePosition::capture(s, &anchor))
        .flatten();
    let body = body.to_owned();
    let kind = *kind;
    let previous = saved.get(&anchor);
    let mut conversation = previous.and_then(|note| note.conversation.clone());
    let code_fingerprint = (!library)
        .then(|| capture_fingerprint(&s.review, &anchor))
        .flatten()
        .or_else(|| previous.and_then(|note| note.code_fingerprint));
    if let Some((recipient, label)) = editor
        .question
        .as_ref()
        .and_then(|question| question.recipient.as_ref())
        && let Some(owner) = recipient.owner()
    {
        conversation = Some(Conversation {
            owner: owner.to_owned(),
            label: label.clone(),
        });
    }
    let mut delivery = None;
    if !matches!(action, Save::Draft) {
        let Some(question) = &editor.question else {
            set_editor_error(
                s,
                "The original change is unavailable in the current patch.",
            );
            return;
        };
        let prompt = format!("{body}\n\n{}", question.context);
        let recipient = question
            .recipient
            .as_ref()
            .map(|(request, _)| request.clone());
        let report = anchor.excerpt.as_ref().and_then(Excerpt::report_id);
        let error = if !current_source(s, &anchor) || (report.is_none() && s.review.pending) {
            Some(if report.is_some() {
                "The report changed. Reopen the question on the current report."
            } else {
                "The patch changed. Reopen the question on the current code."
            })
        } else if matches!(action, Save::PrepareQuestion) {
            match recipient {
                Some(recipient) => {
                    delivery = Some((recipient, prompt));
                    None
                }
                None => Some("Select an agent before preparing a question."),
            }
        } else {
            tx.copy(prompt);
            if full || !can_save {
                let notice = if full {
                    COPIED_DRAFTS_FULL
                } else {
                    COPIED_SAVE_UNAVAILABLE
                };
                set_editor_error(s, notice);
                tx.announce(notice, rune::LiveRegion::Polite);
                return;
            }
            None
        };
        if let Some(error) = error {
            set_editor_error(s, error);
            return;
        }
    }
    let note = Note {
        anchor: Anchor {
            pr: scope_key,
            ..anchor.clone()
        },
        body,
        kind,
        conversation: (kind == Kind::Question).then_some(conversation).flatten(),
        code_fingerprint,
        local_patch: (!library && !s.review.pending && matches_scope(&s.review, &anchor))
            .then(|| super::GitPatch::capture(&s.review))
            .flatten()
            .or_else(|| previous.and_then(|note| note.local_patch.clone())),
        source_context: (kind == Kind::Question && anchor.excerpt.is_none())
            .then(|| {
                previous
                    .and_then(|note| note.source_context.clone())
                    .or_else(|| {
                        editor
                            .question
                            .as_ref()
                            .map(|question| question.context.clone())
                    })
            })
            .flatten(),
    };
    if let Some(position) = &mut position {
        position.anchor.pr.clone_from(&note.anchor.pr);
    }
    let explicit_save = matches!(action, Save::Draft);
    if !CommandView::write_review_draft(s, anchor, Some(note), explicit_save) {
        set_editor_error(s, SAVE_UNAVAILABLE);
        return;
    }
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    if let Some((recipient, prompt)) = delivery {
        if let Err(error) = prepare(s, &recipient, &prompt, position, tx) {
            set_editor_error(s, error);
        }
        return;
    }
    if from_list && let Some(panel) = &mut s.review.draft_panel {
        panel.selected = 0;
    }
    close(s, tx);
    if copying {
        crate::command_ui::navigation::set_confirmation(
            s,
            "Question copied",
            "Copied question and source context",
            tx,
        );
    }
}

fn terminal_prompt(prompt: &str) -> String {
    // Even a terminal without bracketed paste must receive one input line.
    // This also excludes embedded escape sequences in source or draft text.
    prompt
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.chars()
                .map(|character| match character {
                    '\t' => ' ',
                    '\u{2028}' | '\u{2029}' => ' ',
                    character if character.is_control() => '�',
                    character => character,
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn prepare(
    s: &mut State,
    recipient: &agent::Request,
    prompt: &str,
    position: Option<SourcePosition>,
    tx: &mut Tx,
) -> Result<(), &'static str> {
    #[cfg(collie_webview)]
    if let Some(binding) = s.html.shown_report().cloned()
        && !s.review.open
        && s.html.shows_in_command(&binding)
    {
        return prepare_beside_report(s, &binding, recipient, prompt, position, tx);
    }
    let target = if let Some(owner) = recipient.owner() {
        if !s.select_review_conversation(owner) {
            return Err(
                "The original conversation is disconnected. You can save this question as a draft.",
            );
        }
        s.review
            .requested_agent
            .as_ref()
            .filter(|request| request.owner() == Some(owner))
            .map(|request| &request.target)
    } else {
        if s.review_companion()
            .is_none_or(|candidate| !recipient.continues(&candidate.request()))
        {
            return Err("The linked agent changed. Reopen the question to choose a destination.");
        }
        s.review.show_agent = true;
        s.sync_review_previews();
        Some(&recipient.target)
    };
    let Some(route) = s
        .review_agent_route()
        .filter(|route| Some(&route.target) == target)
        .cloned()
    else {
        return Err(
            "The agent terminal is opening or reconnecting. Try again when it is connected.",
        );
    };
    queue_paste(s, PasteDestination::Review(route), prompt, position, tx)
}

fn queue_paste(
    s: &mut State,
    destination: PasteDestination,
    prompt: &str,
    position: Option<SourcePosition>,
    tx: &mut Tx,
) -> Result<(), &'static str> {
    let target = match &destination {
        PasteDestination::Review(route) => ReviewQuestionDestination::Review(route.clone()),
        #[cfg(collie_webview)]
        PasteDestination::CommandReport(visit) => visit.destination(),
    };
    let (reply, received) = oneshot::channel();
    if !s.send(Command::PrepareReviewQuestion {
        destination: target,
        text: terminal_prompt(prompt),
        reply,
    }) {
        s.notice.clear();
        return Err("Couldn't prepare the question. Try again when Rex is connected.");
    }
    if let Some(panel) = &mut s.review.draft_panel {
        let focus_on_error = match panel.page {
            Page::Batch(_) => batch::PREPARE,
            _ if tx.focused() == Some(QUESTION_PREPARE) => QUESTION_PREPARE,
            _ => INPUT,
        };
        panel.preparing = Some(Preparation {
            destination,
            reply: received,
            position,
            focus_on_error,
        });
        match &mut panel.page {
            Page::Editor(editor) => editor.error = None,
            Page::Batch(preview) => preview.error = None,
            _ => {}
        }
    }
    tx.announce("Preparing in the agent terminal", rune::LiveRegion::Polite);
    Ok(())
}

/// Prepares a comment on a report open beside its terminal in that terminal, and shows the
/// terminal with the prompt ready to send.
#[cfg(collie_webview)]
fn prepare_beside_report(
    s: &mut State,
    binding: &crate::reports::Binding,
    recipient: &agent::Request,
    prompt: &str,
    position: Option<SourcePosition>,
    tx: &mut Tx,
) -> Result<(), &'static str> {
    let target = &binding.target;
    if &recipient.target != target
        || recipient.owner().is_some_and(|owner| {
            s.live_review_conversation(owner)
                .is_none_or(|agent| &agent.target != target)
        })
    {
        return Err("The report's conversation moved. Reopen the comment on the current report.");
    }
    let visit = crate::local_html::CommandReportPaste::capture(s, binding)
        .ok_or("The report or terminal changed. Reopen the comment to try again.")?;
    queue_paste(
        s,
        PasteDestination::CommandReport(Box::new(visit)),
        prompt,
        position,
        tx,
    )
}

pub(crate) fn poll_preparation(s: &mut State, tx: &mut Tx) -> bool {
    let Some(panel) = &mut s.review.draft_panel else {
        return false;
    };
    let Some(preparing) = &mut panel.preparing else {
        return false;
    };
    let result = match preparing.reply.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(oneshot::error::TryRecvError::Closed) => Err(
            "Rex disconnected before confirming the paste. Check the agent terminal before retrying.",
        ),
    };
    let Some(Preparation {
        destination,
        position,
        focus_on_error,
        ..
    }) = panel.preparing.take()
    else {
        return false;
    };
    #[cfg(collie_webview)]
    if let PasteDestination::CommandReport(visit) = &destination
        && !visit.owns_page(s)
    {
        SourcePosition::close_panel(s, position);
        let message = if result.is_ok() {
            "Comment pasted in the original terminal. Open that terminal to review it."
        } else {
            "Your comment is in Drafts. Rex could not confirm the paste."
        };
        tx.announce(message, rune::LiveRegion::Polite);
        return true;
    }
    let result = result.and_then(|()| {
        let current = match &destination {
            PasteDestination::Review(route) => s.review_agent_route() == Some(route),
            #[cfg(collie_webview)]
            PasteDestination::CommandReport(visit) => visit.current(s),
        };
        if current {
            Ok(())
        } else {
            Err("Question prepared in the original terminal. Check there before retrying.")
        }
    });
    if let Err(error) = result {
        if let Some(panel) = &mut s.review.draft_panel {
            match &mut panel.page {
                Page::Editor(editor) => editor.error = Some(error),
                Page::Batch(preview) => preview.error = Some(error),
                _ => {}
            }
        }
        tx.focus_when_shown(focus_on_error, true);
        tx.announce(error, rune::LiveRegion::Polite);
        return true;
    }
    SourcePosition::close_panel(s, position);
    match destination {
        PasteDestination::Review(route) => {
            s.review.agent_follow_cursor = true;
            if s.compact_layout {
                s.focus_review_agent(tx);
            } else {
                tx.focus_when_shown(agent::input_key(&route), false);
            }
            crate::command_ui::navigation::set_review_handoff(s, route, tx);
        }
        #[cfg(collie_webview)]
        PasteDestination::CommandReport(visit) => visit.reveal_terminal(s, tx),
    }
    true
}

fn delete(s: &mut State, tx: &mut Tx) {
    let Some(Panel {
        page: Page::Editor(editor),
        preparing: None,
        ..
    }) = &mut s.review.draft_panel
    else {
        return;
    };
    let anchor = editor.anchor.clone();
    if s.command.review_drafts().get(&anchor).is_none() {
        return;
    }
    let from_list = editor.from_list;
    if !remove_saved_draft(s, &anchor) {
        set_editor_error(s, SAVE_UNAVAILABLE);
        return;
    }
    let Some(panel) = &mut s.review.draft_panel else {
        return;
    };
    let origin = &mut panel.origin;
    let removed_marker =
        !from_list && matches!(origin, Origin::Control(key) if key.starts_with("diff-draft-"));
    if removed_marker {
        *origin = Origin::Control(diff::SCROLL.into());
    }
    close(s, tx);
    if removed_marker {
        s.review.reveal(tx);
    }
    let message = if from_list {
        "Draft deleted"
    } else {
        "Draft deleted. Open Drafts to undo."
    };
    if !from_list {
        crate::command_ui::navigation::set_feedback(s, message.into(), tx);
    }
    tx.announce(message, rune::LiveRegion::Polite);
}

fn remove_saved_draft(s: &mut State, anchor: &Anchor) -> bool {
    remove_saved_drafts(s, std::slice::from_ref(anchor))
}

/// Deletes these drafts in one write, so one Undo brings them all back.
fn remove_saved_drafts(s: &mut State, anchors: &[Anchor]) -> bool {
    let notes: Vec<Note> = anchors
        .iter()
        .filter_map(|anchor| s.command.review_drafts().get(anchor).cloned())
        .collect();
    if notes.is_empty() {
        return false;
    }
    let changes = notes
        .iter()
        .map(|note| (note.anchor.clone(), None))
        .collect();
    if !CommandView::write_review_drafts(s, changes) {
        return false;
    }
    if let Some(panel) = &mut s.review.draft_panel {
        panel
            .marked
            .retain(|marked| notes.iter().all(|note| &note.anchor != marked));
    }
    s.review.deleted_drafts = notes;
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    true
}

fn undo_delete(s: &mut State, tx: &mut Tx) {
    if !can_undo_delete(s)
        || !matches!(
            s.review.draft_panel,
            Some(Panel {
                page: Page::List,
                ..
            })
        )
    {
        return;
    }
    let notes = std::mem::take(&mut s.review.deleted_drafts);
    let anchor = notes[0].anchor.clone();
    // Each restored draft goes to the top, so restore the last one first.
    let changes = notes
        .iter()
        .rev()
        .map(|note| (note.anchor.clone(), Some(note.clone())))
        .collect();
    if !CommandView::write_review_drafts(s, changes) {
        s.review.deleted_drafts = notes;
        crate::command_ui::navigation::set_feedback(s, SAVE_UNAVAILABLE.into(), tx);
        return;
    }
    let restored = if notes.len() == 1 {
        "Draft restored".to_owned()
    } else {
        format!("{} drafts restored", notes.len())
    };
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    if let Some(panel) = &s.review.draft_panel {
        let position = listed_notes(s, panel).position(|note| note.anchor == anchor);
        if let Some(panel) = &mut s.review.draft_panel {
            if position.is_none() {
                panel.filter = None;
            }
            panel.selected = position.unwrap_or(0);
            tx.scroll_into_view_in(LIST, list_view::row_key(panel.selected));
        }
    }
    tx.focus_when_shown(LIST, tx.by_keys());
    tx.announce(restored, rune::LiveRegion::Polite);
}

fn capture_fingerprint(review: &super::ReviewState, anchor: &Anchor) -> Option<[u8; 32]> {
    if review.pending {
        return None;
    }
    let Detail::Diff(patch) = &review.detail else {
        return None;
    };
    let (file, row) = code_match::exact(patch, anchor)?;
    code_match::digest(&patch.files[file], row, anchor.hunk)
}

fn reveal_code(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    if !matches_scope(&s.review, anchor) || s.review.pending {
        return false;
    }
    let Detail::Diff(patch) = &s.review.detail else {
        return false;
    };
    let exact = code_match::exact(patch, anchor);
    if exact.is_none()
        && s.review.gaps.enabled()
        && matches!(anchor.excerpt, Some(Excerpt::Code { .. }))
        && current_source(s, anchor)
        && let Some((file, gap, number)) =
            patch.files.iter().enumerate().find_map(|(index, file)| {
                if !anchor.matches(file)
                    || !s.review.includes_report_file(index)
                    || s.review
                        .report_file(index)
                        .is_some_and(|selection| !selection.hunks.is_empty())
                {
                    return None;
                }
                super::context_gaps::containing_gap(file, anchor.line, anchor.left)
                    .map(|(gap, number)| (index, gap, number))
            })
    {
        s.review.clear_hunk_focus();
        s.review.select_file(file, tx);
        s.review.code_quote = CodeQuote::capture(&s.review, anchor);
        super::context_gaps::reveal(s, file, gap, number, tx);
        return true;
    }
    let destination = exact.or_else(|| {
        let expected = s.command.review_drafts().get(anchor)?.code_fingerprint?;
        code_match::relocated(patch, anchor, expected)
    });
    let Some((file, line)) = destination else {
        return false;
    };
    s.review.select_file(file, tx);
    s.review.reveal_report_line(line);
    s.review.highlight = Some(line);
    if exact.is_some() && current_source(s, anchor) {
        s.review.code_quote = CodeQuote::capture(&s.review, anchor);
    }
    if exact.is_none() {
        s.review.message = Some(
            if anchor.hunk {
                "Matching hunk for a draft from an earlier patch."
            } else {
                "Matching line for a draft from an earlier patch."
            }
            .into(),
        );
    }
    s.review.reveal(tx);
    true
}

pub(super) fn finish_source(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if !s.review.open
        || !matches_draft(s, anchor)
        || s.command.review_drafts().get(anchor).is_none()
    {
        return;
    }
    if reveal_code(s, anchor, tx) {
        if !s.review_overlay_open(tx) {
            tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
        }
    } else {
        let message =
            "The original draft location could not be matched. The text is in All review drafts.";
        s.review.message = Some(message.into());
        tx.announce(message, rune::LiveRegion::Polite);
    }
}

fn jump(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    let position = SourcePosition::capture(s, anchor);
    #[cfg(collie_webview)]
    if reveal_report(s, anchor, tx) {
        SourcePosition::close_panel(s, position);
        crate::local_html::focus_returned_report(s, tx);
        return true;
    }
    if !reveal_code(s, anchor, tx) {
        return false;
    }
    SourcePosition::close_panel(s, position);
    tx.focus_when_shown(diff::SCROLL, true);
    true
}

fn show_source(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if anchor
        .excerpt
        .as_ref()
        .and_then(Excerpt::report_id)
        .is_some()
    {
        #[cfg(collie_webview)]
        if reveal_report(s, anchor, tx) {
            return;
        }
        crate::command_ui::navigation::set_feedback(
            s,
            "The draft keeps a quote from an earlier report.".into(),
            tx,
        );
        return;
    }
    if !reveal_code(s, anchor, tx) && !s.review.pending {
        s.review.message = Some("The draft is anchored to an earlier patch.".into());
    }
}

#[cfg(collie_webview)]
fn reveal_report(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    let Some(excerpt) = &anchor.excerpt else {
        return false;
    };
    let Some(binding) = excerpt.report_binding(s, &anchor.path) else {
        return false;
    };
    (crate::local_html::commented_report(s) == Some(&binding)
        || s.show_report_in_review(binding, tx))
        && excerpt.reveal(s, &anchor.path)
}

#[cfg(collie_webview)]
fn find_in_current_report(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    let Some(excerpt) = anchor.excerpt.as_ref().filter(|_| matches_draft(s, anchor)) else {
        return false;
    };
    let Some(binding) = excerpt.latest_report(s) else {
        return false;
    };
    let query = excerpt
        .text()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() {
        return false;
    }
    let position = SourcePosition::capture(s, anchor);
    if (crate::local_html::commented_report(s) != Some(&binding)
        && !s.show_report_in_review(binding, tx))
        || !crate::local_html::find_in_review_page(s, &anchor.path, &query, tx)
    {
        return false;
    }
    SourcePosition::close_panel(s, position);
    true
}

fn open_conversation(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if !matches_draft(s, anchor) {
        return;
    }
    let Some(owner) = s
        .command
        .review_drafts()
        .get(anchor)
        .and_then(|note| note.conversation.as_ref())
        .map(|conversation| conversation.owner.clone())
    else {
        return;
    };
    let Some(target) = s
        .live_review_conversation(&owner)
        .map(|agent| agent.target.clone())
    else {
        return;
    };
    let position = SourcePosition::capture(s, anchor);
    s.rebind_local_review_conversation(&owner, &target);
    if !s.select_review_conversation(&owner) {
        return;
    }
    show_source(s, anchor, tx);
    SourcePosition::close_panel(s, position);
    if !s.compact_layout
        && let Some(route) = s.review_agent_route()
    {
        tx.focus_when_shown(agent::input_key(route), true);
    } else {
        s.focus_review_agent(tx);
    }
}

fn archived_conversation(s: &State, owner: &str) -> Option<u64> {
    let agent = s.tracked_agent(owner)?;
    if agent.archive_cleaning || agent.background_viewer {
        return None;
    }
    agent.archived_at
}

fn resume_conversation(s: &mut State, anchor: &Anchor, archived_at: u64, tx: &mut Tx) {
    if !matches_draft(s, anchor) {
        return;
    }
    let Some(owner) = s
        .command
        .review_drafts()
        .get(anchor)
        .and_then(|note| note.conversation.as_ref())
        .map(|conversation| conversation.owner.clone())
    else {
        return;
    };
    if archived_conversation(s, &owner) != Some(archived_at) {
        return;
    }
    let position = SourcePosition::capture(s, anchor);
    show_source(s, anchor, tx);
    if s.resume_review_agent(&owner, archived_at, tx) {
        SourcePosition::close_panel(s, position);
        tx.focus_when_shown(diff::SCROLL, true);
    }
}

fn current_anchor(r: &super::ReviewState, source: &Anchor) -> Option<Anchor> {
    if source.excerpt.is_some() {
        return None;
    }
    if r.pending || source.hunk || !matches_scope(r, source) {
        return None;
    }
    let file = r.file()?;
    if source.matches(file)
        || (source.path != file.path && file.old_path.as_ref() != Some(&source.path))
    {
        return None;
    }
    let line = file.lines.get(r.highlight?)?;
    let (left, number) = match (source.left, line.old, line.new) {
        (true, Some(old), _) => (true, old),
        (_, _, Some(new)) => (false, new),
        (_, Some(old), _) => (true, old),
        _ => return None,
    };
    Some(Anchor {
        pr: source.pr.clone(),
        signature: file.signature.clone(),
        path: if left {
            file.old_path.clone().unwrap_or_else(|| file.path.clone())
        } else {
            file.path.clone()
        },
        left,
        line: number,
        hunk: false,
        excerpt: None,
    })
}

fn move_draft(s: &mut State, source: &Anchor, tx: &mut Tx) {
    let Some(target) = current_anchor(&s.review, source) else {
        return;
    };
    if find_draft(s, &target).is_some() {
        return;
    }
    if let Some(panel) = &mut s.review.draft_panel {
        panel.page = Page::Move(Box::new(Relocation {
            source: source.clone(),
            target,
            patch_revision: s.review.patch_revision,
        }));
        tx.focus_when_shown("review-draft-move-cancel", false);
    }
}

fn can_confirm_move(s: &State, movement: &Relocation) -> bool {
    movement.patch_revision == s.review.patch_revision
        && current_anchor(&s.review, &movement.source).as_ref() == Some(&movement.target)
        && s.command.review_drafts().get(&movement.source).is_some()
        && find_draft(s, &movement.target).is_none()
}

fn confirm_move(s: &mut State, tx: &mut Tx) {
    let Some(Panel {
        page: Page::Move(movement),
        ..
    }) = &s.review.draft_panel
    else {
        return;
    };
    if !can_confirm_move(s, movement) {
        return;
    }
    let fingerprint = capture_fingerprint(&s.review, &movement.target);
    let local_patch = super::GitPatch::capture(&s.review);
    let source_context = s
        .command
        .review_drafts()
        .get(&movement.source)
        .filter(|note| note.kind == Kind::Question)
        .and_then(|_| code_context(s, &movement.target));
    if !CommandView::move_review_draft(
        s,
        movement.source.clone(),
        movement.target.clone(),
        fingerprint,
        local_patch,
        source_context,
    ) {
        crate::command_ui::navigation::set_feedback(s, SAVE_UNAVAILABLE.into(), tx);
        return;
    }
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    close(s, tx);
    tx.announce("Moved review draft", rune::LiveRegion::Polite);
}

fn copy_review_notes(s: &mut State, tx: &mut Tx) {
    if draft_scope(s).is_none() {
        return;
    }
    let mut markdown = "# Review drafts".to_owned();
    if let Some((key, url)) = s
        .review
        .selection_key()
        .and_then(|key| pull_url(key).map(|url| (key, url)))
    {
        markdown.push_str(&format!(" for {key}"));
        markdown.push_str(&format!("\n\n{url}"));
    }
    for note in s
        .command
        .review_drafts()
        .for_review(draft_scope(s), selected_report(s))
    {
        let current = current_source(s, &note.anchor);
        let heading = note.heading();
        let heading = if current {
            heading
        } else {
            format!("{heading} · {}", earlier_source(&note.anchor))
        };
        markdown.push_str(&format!("\n\n## {heading}\n\n{}", note.body_with_source()));
    }
    tx.copy(markdown);
    tx.announce("Copied review drafts", rune::LiveRegion::Polite);
}

fn earlier_source(anchor: &Anchor) -> &'static str {
    if anchor
        .excerpt
        .as_ref()
        .and_then(Excerpt::report_id)
        .is_some()
    {
        "Earlier report"
    } else {
        "Earlier patch"
    }
}

fn current_source(s: &State, anchor: &Anchor) -> bool {
    if let Some(excerpt) = &anchor.excerpt
        && excerpt.report_id().is_some()
    {
        return excerpt.current_report(s, &anchor.path);
    }
    matches!(&s.review.detail, Detail::Diff(diff) if diff.files.iter().any(|file| anchor.matches(file))
        && anchor.excerpt.as_ref().is_none_or(|excerpt| excerpt.current_code(diff, s.review.gaps.source_revision())))
}

fn draft_preview(value: &str, limit: usize) -> String {
    let mut preview: String = value.chars().take(limit).collect();
    if preview.len() < value.len() {
        preview.push('…');
    }
    preview
}

fn kind_picker(current: Kind, touch: bool) -> El {
    row()
        .role("group")
        .label("Draft type")
        .flex_wrap()
        .gap(5.0)
        .children(Kind::ALL.into_iter().map(|kind| {
            let caption = kind.label();
            let key = format!("review-draft-kind/{}", caption.to_ascii_lowercase());
            touch_action(
                chrome_button(&key, caption, kind == current, move |s, _| {
                    if let Some(Panel {
                        page: Page::Editor(editor),
                        ..
                    }) = &mut s.review.draft_panel
                    {
                        editor.kind = kind;
                    }
                    remember_editor_buffer(s);
                })
                .role("radio")
                .checked(kind == current)
                .press_on_return(),
                touch,
            )
        }))
}

/// Where a comment over a report in Command sits: below the quoted text when there is room,
/// otherwise above it. `left`, then `top` or `bottom`, the width and the height it may take.
#[derive(Debug, PartialEq)]
struct QuotePosition {
    left: f32,
    top: Option<f32>,
    bottom: Option<f32>,
    width: f32,
    room: f32,
}

fn near_quote(
    [x, y, quote_width, quote_height]: [f32; 4],
    [window_left, window_top, width, height]: [f32; 4],
) -> Option<QuotePosition> {
    const GAP: f32 = 10.0;
    const MARGIN: f32 = 12.0;
    const MIN_ROOM: f32 = 180.0;
    let x = x - window_left;
    let y = y - window_top;
    if x >= width || x + quote_width <= 0.0 || y < 0.0 || y + quote_height > height {
        return None;
    }
    let dialog = (width - 2.0 * MARGIN).clamp(0.0, 520.0);
    let left = x.clamp(MARGIN, (width - dialog - MARGIN).max(MARGIN));
    let below = height - (y + quote_height) - GAP - MARGIN;
    let above = y - GAP - MARGIN;
    let (top, bottom, room) = if below >= 240.0 || below >= above {
        (Some(y + quote_height + GAP), None, below)
    } else {
        (None, Some(height - y + GAP), above)
    };
    (room >= MIN_ROOM).then_some(QuotePosition { left, top, bottom, width: dialog, room })
}

fn in_place(s: &State, panel: &Panel) -> Option<Option<[f32; 4]>> {
    let place = panel.in_place.as_ref()?;
    #[cfg(collie_webview)]
    {
        s.html
            .shown_report()
            .filter(|binding| binding.id == place.report && s.html.shows_in_command(binding))
            .map(|_| place.area)
    }
    #[cfg(not(collie_webview))]
    {
        let _ = (s, place);
        None
    }
}

/// A comment written over its report: the page already highlights the quote, so the box
/// holds just the note and one row of actions. Copying with context stays in Drafts.
fn compact_editor(
    s: &State,
    editor: &Editor,
    away_from_quote: bool,
    preparing: bool,
    (width, height): (f32, f32),
    touch: bool,
) -> (&'static str, El, El) {
    let Editor {
        anchor,
        value,
        error,
        question,
        ..
    } = editor;
    let provider = question
        .as_ref()
        .and_then(|question| question.recipient.as_ref())
        .map(|(_, name)| name.split(" · ").next().unwrap_or(name));
    let placeholder = match provider {
        Some(provider) => format!("Ask {provider} about this…"),
        None if question.is_some() => "What would you like the agent to explain?".to_owned(),
        None => "Write a note about this passage".to_owned(),
    };
    // Opened from Drafts, the box may not sit by its passage, so it names it in a line.
    let quote = away_from_quote
        .then(|| anchor.excerpt.as_ref().map(Excerpt::text))
        .flatten();
    let narrow = touch && height < 230.0 && width < 300.0;
    let action = |control| touch_action(control, touch);
    let delete = s.command.review_drafts().get(anchor).map(|_| {
        let caption = if narrow { "Delete draft" } else { "Delete" };
        action(draft_action("review-draft-delete", caption, delete))
    });
    let manage = capacity_error(*error).then(|| {
        action(draft_action(
            "review-draft-manage-capacity",
            "Manage drafts",
            manage_capacity,
        ))
    });
    let (body_delete, body_manage, footer_delete, footer_manage) = if narrow {
        (delete, manage, None, None)
    } else {
        (None, None, delete, manage)
    };
    let content = col()
        .w_full()
        .gap(if narrow { 4.0 } else { 6.0 })
        .px(10.0)
        .py(if narrow { 4.0 } else { 10.0 })
        .children(quote.map(|quote| {
            label(draft_preview(quote, 160))
                .key("review-draft-quote")
                .truncate()
        }))
        .child(draft_input(
            value,
            preparing,
            &placeholder,
            if narrow {
                (2, 2)
            } else if touch && height < 230.0 {
                (3, 3)
            } else {
                (2, if height < 550.0 { 5 } else { 8 })
            },
        ))
        .children(body_delete)
        .children(body_manage);
    let actions = row()
        .items_center()
        .gap(if narrow { 4.0 } else { 6.0 })
        .children(footer_delete)
        .child(el().grow(1.0))
        .children(footer_manage)
        .child(action(
            draft_action("review-draft-cancel", "Cancel", close).shortcut_hint("Escape"),
        ))
        .child(action(save_action("Save", provider.is_some())))
        .children(provider.map(|provider| {
            let label = format!("Paste to {provider}");
            action(
                primary_button(
                    QUESTION_PREPARE,
                    if narrow { "Paste" } else { &label },
                    |s, tx| save_with(s, tx, Save::PrepareQuestion),
                )
                .label(label)
                .help("Paste the comment into the agent's terminal, ready for Enter")
                .shortcut_hint(PREPARE_SHORTCUT),
            )
        }));
    ("Comment on selection", content, actions)
}

/// The draft's text field, growing from `rows.0` lines to `rows.1` before it scrolls.
fn draft_input(value: &TextEdit, preparing: bool, placeholder: &str, rows: (usize, usize)) -> El {
    auto_grow(
        text_input(value, font(13.0, 450.0))
            .key(INPUT)
            .disabled(preparing)
            .w_full()
            .padding(9.0)
            .label("Local review draft")
            .color(color(theme::TEXT))
            .placeholder(placeholder, color(theme::MUTED))
            .on_edit(|s: &mut State| {
                let Some(Panel {
                    page: Page::Editor(editor),
                    ..
                }) = &mut s.review.draft_panel
                else {
                    unreachable!("A draft editor owns the visible input")
                };
                &mut editor.value
            })
            .on_input_change(|s: &mut State, _| {
                if let Some(Panel {
                    page: Page::Editor(editor),
                    ..
                }) = &mut s.review.draft_panel
                {
                    editor.error = None;
                }
                remember_editor_buffer(s);
            })
            .on_submit(|s: &mut State, _| {
                if let Some(Panel {
                    page: Page::Editor(editor),
                    preparing: None,
                    ..
                }) = &mut s.review.draft_panel
                {
                    editor.value.insert("\n");
                    editor.error = None;
                }
                remember_editor_buffer(s);
            })
            .on_input_key(editor_key),
        rows.0,
        rows.1,
    )
    .key("review-draft-field")
    .fill(color(theme::FIELD))
    .radius(5.0)
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<(El, f32)> {
    let panel = s.review.draft_panel.as_ref()?;
    let in_place = in_place(s, panel);
    let quote_position = in_place.flatten().and_then(|area| near_quote(area, bounds));
    if !panel.library && in_place.is_none() && (!s.review.open || s.review.draft_scope().is_none())
    {
        return None;
    }
    let preparing = panel.preparing.is_some();
    let error = match &panel.page {
        Page::Editor(editor) => editor.error,
        Page::Batch(preview) => preview.error,
        _ => None,
    };
    let remove_draft = match &panel.page {
        Page::Editor(editor) if !preparing && in_place.is_none() => {
            s.command.review_drafts().get(&editor.anchor).map(|_| {
                touch_action(
                    draft_action("review-draft-delete", "Remove draft", delete),
                    touch,
                )
            })
        }
        _ => None,
    };
    let short_editor = height < 440.0;
    let compact_actions = width < 440.0;
    let inline_filter = touch && matches!(panel.page, Page::List) && panel.filter.is_some();
    let short_touch = touch && height < 230.0;
    let short_question = touch
        && height <= 240.0
        && in_place.is_none()
        && !panel.library
        && remove_draft.is_none()
        && matches!(&panel.page, Page::Editor(editor) if editor.question.is_some());
    let compact_question = short_question && height < 180.0 && width < 300.0;
    let header_source = match &panel.page {
        Page::Editor(editor) if short_touch && in_place.is_none() && !short_question => {
            Some(editor.anchor.location())
        }
        _ => None,
    };
    let dismiss_on_click = !preparing
        && !matches!(&panel.page, Page::Editor(editor)
        if editor.has_edits(s.command.review_drafts()));
    let (title, content, actions) = match &panel.page {
        Page::List => (
            if panel.paused_editor.is_some() {
                "Make room for this draft"
            } else if panel.library {
                "All review drafts"
            } else {
                "Review drafts"
            },
            list_view::view(s, panel, inline_filter),
            list_view::footer(s, panel, touch),
        ),
        Page::Actions(actions) => list_view::actions_page(s, panel, actions, touch),
        Page::Batch(preview) => batch::view(preview),
        Page::Move(movement) => {
            let available = can_confirm_move(s, movement);
            let mut content = col()
                .w_full()
                .min_w(0.0)
                .padding(14.0)
                .gap(8.0)
                .child(label(format!("Earlier location · {}", movement.source.location())).wrap())
                .child(label(format!("New location · {}", movement.target.location())).wrap());
            if let Some((line, note)) = s
                .review
                .file()
                .and_then(|file| file.lines.get(s.review.highlight?))
                .zip(s.command.review_drafts().get(&movement.source))
                .filter(|_| available)
            {
                content = content
                    .child(
                        text(draft_preview(&line.text, 240))
                            .font(crate::ui::type_scale::control().mono())
                            .color(color(theme::TEXT))
                            .wrap(),
                    )
                    .child(label(draft_preview(&note.body, 320)).wrap());
            } else {
                content = content.child(
                    label("The selected line changed. Choose a current line and try again.").wrap(),
                );
            }
            (
                "Move review draft",
                content,
                row()
                    .gap(7.0)
                    .child(draft_action("review-draft-move-cancel", "Cancel", close))
                    .child(
                        primary_button("review-draft-move-confirm", "Move draft", confirm_move)
                            .disabled(!available),
                    ),
            )
        }
        Page::Editor(editor) => {
            let Editor {
                anchor,
                value,
                kind,
                error,
                question,
                ..
            } = editor.as_ref();
            if !panel.library && !matches_draft(s, anchor) {
                return None;
            }
            if in_place.is_some() {
                compact_editor(
                    s,
                    editor,
                    quote_position.is_none(),
                    preparing,
                    (width, height),
                    touch,
                )
            } else {
                let recipient = question
                    .as_ref()
                    .and_then(|question| question.recipient.as_ref())
                    .map(|(_, name)| name);
                // Give the linked editor one row of actions when the keyboard takes most of the pane.
                let tight_question = compact_question && recipient.is_some();
                let source = anchor.location();
                let source_line = |value: String| {
                    let line = label(&value).w_full().min_w(0.0);
                    if short_editor {
                        line.truncate_head().help_when_truncated(&value)
                    } else {
                        line.wrap()
                    }
                };
                let input_first = header_source.is_some();
                let field = draft_input(
                    value,
                    preparing,
                    if question.is_some() {
                        "What would you like the agent to explain?"
                    } else {
                        "Write a note about this code"
                    },
                    if tight_question {
                        (2, 2)
                    } else if short_touch {
                        (3, 3)
                    } else if short_editor {
                        (3, 5)
                    } else {
                        (4, if height < 550.0 { 7 } else { 11 })
                    },
                );
                let (first_field, last_field) = if input_first {
                    (Some(field), None)
                } else {
                    (None, Some(field))
                };
                let (gap, padding) = if short_question || input_first {
                    (4.0, 4.0)
                } else if short_editor {
                    (6.0, 10.0)
                } else {
                    (8.0, 14.0)
                };
                let source = (!input_first).then(|| source_line(source).key("review-draft-source"));
                let recipient_label = recipient.map(|name| {
                    let value = format!("To {name}");
                    let text = label(&value).w_full().min_w(0.0);
                    (if short_editor {
                        text.truncate().help_when_truncated(&value)
                    } else {
                        text.wrap()
                    })
                    .key("review-draft-recipient")
                });
                let (source, recipient_label) = if tight_question {
                    let context = row()
                        .key("review-draft-context")
                        .w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .children(source.map(|source| source.w(0.0).grow(1.0)))
                        .children(recipient_label.map(|recipient| recipient.w(0.0).grow(1.0)));
                    (Some(context), None)
                } else {
                    (source, recipient_label)
                };
                let quote = question.as_ref().map(|question| {
                    let code = question
                        .context
                        .split_once("\n\n")
                        .map_or(question.context.as_str(), |(_, code)| code);
                    let preview = text(draft_preview(code, 220))
                        .key("review-draft-quote")
                        .w_full()
                        .font(crate::ui::type_scale::control().mono())
                        .color(color(theme::MUTED))
                        .wrap();
                    if short_question {
                        preview.max_lines(1)
                    } else if short_editor {
                        preview.max_lines(2)
                    } else {
                        preview
                    }
                });
                let action = |control| touch_action(control, touch);
                let short_labels = compact_actions && touch;
                let copy = question.is_some().then(|| {
                    action(
                        draft_action(
                            "review-question-copy",
                            if compact_actions && !tight_question {
                                "Copy"
                            } else {
                                "Copy with context"
                            },
                            |s, tx| save_with(s, tx, Save::CopyQuestion),
                        )
                        .label("Copy question with source context")
                        .help("Copy the question and its source context"),
                    )
                });
                let (body_copy, footer_copy) = if tight_question {
                    (copy, None)
                } else {
                    (None, copy)
                };
                let capacity = capacity_error(*error).then(|| {
                    action(draft_action(
                        "review-draft-manage-capacity",
                        if compact_actions {
                            "Manage drafts"
                        } else {
                            "Manage saved drafts"
                        },
                        manage_capacity,
                    ))
                });
                let (body_capacity, footer_capacity) = if tight_question {
                    (capacity, None)
                } else {
                    (None, capacity)
                };
                let (before_field, after_field) = if tight_question {
                    (None, quote)
                } else {
                    (quote, None)
                };
                let content = col()
                    .w_full()
                    .gap(gap)
                    .px(if tight_question { 8.0 } else { 14.0 })
                    .py(padding)
                    .children(first_field)
                    .children(source)
                    .children(panel.library.then(|| source_line(library::context(anchor))))
                    .children(question.is_none().then(|| kind_picker(*kind, touch)))
                    .children(recipient_label)
                    .children(before_field)
                    .children(last_field)
                    .children(after_field)
                    .children(body_capacity)
                    .children(body_copy);
                let actions = row()
                    .items_center()
                    .gap(if tight_question { 4.0 } else { 7.0 })
                    .children(footer_capacity)
                    .child(action(draft_action("review-draft-cancel", "Cancel", close)))
                    .child(action(
                        save_action(
                            if short_labels { "Save" } else { "Save draft" },
                            recipient.is_some(),
                        )
                        .label("Save draft"),
                    ))
                    .children(footer_copy)
                    .children(recipient.is_some().then(|| {
                        action(
                            primary_button(
                                QUESTION_PREPARE,
                                if short_labels {
                                    "Paste"
                                } else {
                                    "Paste to agent"
                                },
                                |s, tx| save_with(s, tx, Save::PrepareQuestion),
                            )
                            .label("Paste to agent")
                            .help("Paste the question into the linked terminal, ready for Enter")
                            .shortcut_hint(PREPARE_SHORTCUT),
                        )
                    }));
                (
                    if anchor.excerpt.is_some() {
                        "Comment on selection"
                    } else if question.is_some() {
                        "Ask agent"
                    } else {
                        "Review draft"
                    },
                    content,
                    actions,
                )
            }
        }
    };
    let compact = in_place.is_some() && matches!(panel.page, Page::Editor(_));
    let actions = if preparing {
        actions.inert().opacity(0.6)
    } else {
        actions
    };
    let feedback = if preparing {
        Some((
            "review-draft-preparing",
            "status",
            "Pasting to the agent terminal…",
            theme::PROSE,
        ))
    } else {
        error.map(|message| ("review-draft-error", "alert", message, theme::WORKING))
    };
    let content = if matches!(panel.page, Page::List) {
        content
    } else {
        let body = col()
            .key("review-draft-body")
            .w_full()
            .min_h(0.0)
            .shrink()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(content);
        if touch && matches!(panel.page, Page::Editor(_)) {
            body.on_layout_tx(|_: &mut State, _, tx| {
                if tx.focused() == Some(INPUT) {
                    tx.scroll_center_unless_visible_in_instant(
                        "review-draft-body",
                        "review-draft-field",
                    );
                }
                tx.live_only();
            })
        } else {
            body
        }
    };
    let overlay = form_overlay("review-draft-overlay", bounds);
    let dialog = crate::ui::controls::dialog("review-draft-dialog", title, theme::CHROME);
    // Over a report, the page stays in view around the comment, which sits by its quote.
    let (overlay, dialog) = if let Some(position) = quote_position {
        (
            overlay,
            dialog
                .pin(Some(position.left), position.top, None, position.bottom)
                .w(position.width)
                .max_h(position.room),
        )
    } else {
        let max_width = if compact { 520.0 } else { 600.0 };
        let inset = if short_touch { 6.0 } else { 12.0 };
        (
            overlay.padding(inset),
            dialog
                .w_full()
                .max_w(max_width)
                .max_h((height - 2.0 * inset).max(0.0)),
        )
    };
    Some((
        overlay.child(
            dialog
                .modal_tx(dismiss_on_click, close)
                .children((!compact && !short_question).then(|| {
                    col()
                        .key("review-draft-heading")
                        .w_full()
                        .child(
                            row()
                                .h(44.0)
                                .px(14.0)
                                .gap(6.0)
                                .items_center()
                                .children((!inline_filter).then(|| {
                                    if let Some(source) = &header_source {
                                        text(source)
                                            .key("review-draft-source")
                                            .font(font(13.0, 550.0))
                                            .color(color(theme::PROSE))
                                            .grow(1.0)
                                            .min_w(0.0)
                                            .truncate_head()
                                            .help_when_truncated(source)
                                    } else {
                                        text(title)
                                            .key("review-draft-title")
                                            .font(font(16.0, 650.0))
                                            .color(color(theme::TEXT))
                                            .min_w(0.0)
                                            .truncate()
                                    }
                                }))
                                .children(
                                    (!inline_filter
                                        && header_source.is_none()
                                        && (matches!(panel.page, Page::List)
                                            || remove_draft.is_some()))
                                    .then(|| el().key("review-draft-heading-spacer").grow(1.0)),
                                )
                                .children(matches!(panel.page, Page::List).then(|| {
                                    list_view::header(s, panel, touch)
                                        .key("review-draft-heading-actions")
                                }))
                                .children(remove_draft),
                        )
                        .child(divider())
                }))
                .children(panel.close_notice.then(|| {
                    text(SAVE_BEFORE_CLOSE)
                        .key("review-draft-close-notice")
                        .font(crate::ui::type_scale::control())
                        .color(color(theme::WORKING))
                        .wrap()
                        .px(14.0)
                        .pt(9.0)
                }))
                .child(content)
                .children((!compact).then(|| divider().key("review-draft-footer-divider")))
                .children(feedback.map(|(key, role, message, tone)| {
                    text(message)
                        .key(key)
                        .role(role)
                        .font(crate::ui::type_scale::control())
                        .color(color(tone))
                        .w_full()
                        .min_w(0.0)
                        .px(if compact { 10.0 } else { 14.0 })
                        .pt(7.0)
                        .wrap()
                }))
                .child(if compact {
                    col()
                        .key("review-draft-footer")
                        .w_full()
                        .px(10.0)
                        .pb(10.0)
                        .child(
                            actions
                                .key("review-draft-footer-actions")
                                .w_full()
                                .min_w(0.0)
                                .flex_wrap()
                                .justify_end(),
                        )
                } else {
                    col()
                        .key("review-draft-footer")
                        .w_full()
                        .min_h(46.0)
                        .px(if short_question && width < 300.0 { 8.0 } else { 14.0 })
                        .py(if compact_question {
                            2.0
                        } else if short_touch {
                            4.0
                        } else {
                            7.0
                        })
                        .child(
                            actions
                                .key("review-draft-footer-actions")
                                .w_full()
                                .min_w(0.0)
                                .flex_wrap()
                                .justify_end(),
                        )
                }),
        ),
        if in_place.is_some() { 0.2 } else { 0.56 },
    ))
}
#[cfg(test)]
mod tests {
    use super::{Kind, Note, Notes, QuotePosition, near_quote, terminal_prompt};

    #[test]
    fn a_comment_opens_below_its_quote_or_above_it_near_the_bottom() {
        let bounds = [0.0, 0.0, 1360.0, 840.0];
        let below = near_quote([300.0, 200.0, 240.0, 18.0], bounds);
        assert_eq!(below, Some(QuotePosition {
            left: 300.0, top: Some(228.0), bottom: None, width: 520.0, room: 600.0,
        }));
        let above = near_quote([300.0, 700.0, 240.0, 18.0], bounds);
        assert_eq!(above, Some(QuotePosition {
            left: 300.0, top: None, bottom: Some(150.0), width: 520.0, room: 678.0,
        }));
        // Near the right edge the comment stays in the window.
        let edge = near_quote([1300.0, 200.0, 40.0, 18.0], bounds).unwrap();
        assert_eq!(edge.left, 1360.0 - 520.0 - 12.0);
    }

    #[test]
    fn a_comment_anchors_in_its_fold_region_or_centers_when_the_keyboard_covers_the_quote() {
        let bounds = [320.0, 20.0, 420.0, 280.0];
        let position = near_quote([350.0, 45.0, 140.0, 18.0], bounds).unwrap();
        assert_eq!((position.left, position.top), (12.0, Some(53.0)));
        assert!(near_quote([50.0, 45.0, 140.0, 18.0], bounds).is_none());
        assert!(near_quote([350.0, 280.0, 140.0, 40.0], bounds).is_none());
        assert!(near_quote([350.0, 146.0, 140.0, 18.0], bounds).is_none());
    }

    #[test]
    fn identical_pull_requests_keep_independent_drafts_per_primary() {
        use crate::review_ui::{ReviewState, Selection};
        let mut review = ReviewState {
            selection: Some(Selection::Pull("org/project#2".into())),
            ..ReviewState::default()
        };
        let original = review.draft_scope().unwrap().key.into_owned();
        assert_eq!(original, "org/project#2");
        review.primary = "lab".into();
        let second = review.draft_scope().unwrap();
        assert!(!second.contains(&original));
        assert_eq!(collie::server_id::local(&second.key), original);
    }

    #[test]
    fn an_existing_worktree_draft_can_move_from_the_terminal_to_its_conversation() {
        use crate::review_ui::{ReviewState, Selection};
        use collie::{backend::Target, worktree::DiffScope};
        let target = |block: &str| Target {
            session: "fixture".into(),
            block: block.into(),
        };
        let selection = |block: &str| Selection::Local {
            target: target(block),
            root: "/checkout".into(),
            scope: DiffScope::Unstaged,
        };
        let original: Note = serde_json::from_value(serde_json::json!({
            "anchor": {"pr": "worktree:block:old:/checkout", "signature": "patch", "path": "file.rs", "left": false, "line": 4},
            "body": "Preserve my comment"
        })).unwrap();
        let mut notes = Notes(vec![original.clone()]);
        let mut review = ReviewState {
            selection: Some(selection("block:old")),
            draft_owner: Some("conversation".into()),
            ..ReviewState::default()
        };
        assert_eq!(notes.for_review(review.draft_scope(), None).count(), 1);
        let mut migrated = original.clone();
        migrated.anchor.pr = review.draft_scope().unwrap().key.into_owned();
        notes.set(&original.anchor, Some(migrated));
        review.selection = Some(selection("block:new"));
        let current: Vec<_> = notes.for_review(review.draft_scope(), None).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].body, original.body);
        review.draft_owner = Some("replacement".into());
        assert_eq!(notes.for_review(review.draft_scope(), None).count(), 0);
    }

    #[test]
    fn preparing_a_question_does_not_paste_a_terminal_control_or_submit_key() {
        let prompt = terminal_prompt("Why?\r\nAnd here?\n\n    a\tb\x1b\x03\u{2028}c");
        assert_eq!(prompt, "Why? | And here? |     a b�� c");
        assert!(!prompt.chars().any(char::is_control));
    }

    #[test]
    fn drafts_without_a_kind_keep_their_plain_handoff() {
        let stored = serde_json::json!({
            "anchor": {"pr": "example/project#7", "signature": "old", "path": "src/main.rs", "left": false, "line": 8},
            "body": "Keep this note"
        });
        let note: Note = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(note.kind, Kind::Note);
        assert_eq!(note.heading(), "src/main.rs:8 (new)");
        assert_eq!(serde_json::to_value(note).unwrap(), stored);
    }
}
