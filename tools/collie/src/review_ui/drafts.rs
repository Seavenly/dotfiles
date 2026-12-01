use std::{borrow::Cow, collections::BTreeMap};

use collie::{
    review::pull_url,
    review_diff::{FileDiff, escaped_path},
    worker::Command,
};
use rune::{
    Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, auto_grow, col, el, row, text, text_input,
};
use serde::{Deserialize, Serialize};

use crate::{
    State,
    command_ui::CommandView,
    theme,
    ui::{button, chrome_button, color, divider, font, label},
};

use super::{Detail, agent, diff};

mod code_match;
mod excerpt;
pub(crate) use excerpt::Excerpt;
#[cfg(target_os = "macos")]
pub(crate) use excerpt::report_selection;
pub(super) use excerpt::{code_at, code_selection, open_excerpt};

const MAX_DRAFTS: usize = 128;
const MAX_BODY: usize = 4096;
const INPUT: &str = "review-draft-input";
const LIST: &str = "review-draft-list";
const FILTER: &str = "review-draft-filter";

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

    fn tone(self) -> &'static str {
        match self {
            Self::Note | Self::Question => theme::LINK,
            Self::Issue => theme::BLOCKED,
            Self::Suggestion => theme::WORKING,
            Self::Nit => theme::MUTED,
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
        self.anchor.excerpt.as_ref().map_or_else(
            || Cow::Borrowed(self.body.as_str()),
            |excerpt| {
                Cow::Owned(format!(
                    "{}\n\n{}",
                    self.body,
                    excerpt.context(&self.anchor)
                ))
            },
        )
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct Notes(Vec<Note>);

impl Notes {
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
    ) {
        if source.pr == target.pr
            && self.get(target).is_none()
            && let Some(note) = self.0.iter_mut().find(|note| &note.anchor == source)
        {
            note.anchor = target.clone();
            note.code_fingerprint = fingerprint;
        }
    }

    fn get(&self, anchor: &Anchor) -> Option<&Note> {
        self.0.iter().find(|note| &note.anchor == anchor)
    }

    fn for_review<'a>(
        &'a self,
        review: &'a super::ReviewState,
        report: Option<&'a str>,
    ) -> impl Iterator<Item = &'a Note> + 'a {
        let scope = review.draft_scope();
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

struct Question {
    context: String,
    recipient: Option<(agent::Request, String)>,
}

pub(super) struct Panel {
    page: Page,
    origin: String,
    selected: usize,
    filter: Option<TextEdit>,
}

pub(super) fn report_scope(id: &str) -> String {
    format!("report/{id}")
}

fn matches_report(anchor: &Anchor, report: Option<&str>) -> bool {
    report.is_some_and(|id| anchor.excerpt.as_ref().and_then(Excerpt::report_id) == Some(id))
}

fn selected_report(s: &State) -> Option<&str> {
    #[cfg(target_os = "macos")]
    {
        s.review.draft_report_id.as_deref().or_else(|| {
            s.review
                .report_origin
                .as_ref()
                .map(|report| report.id.as_str())
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = s;
        None
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn has_report_notes(s: &State, id: &str) -> bool {
    s.command
        .review_drafts()
        .0
        .iter()
        .any(|note| matches_report(&note.anchor, Some(id)))
}

pub(crate) fn open(s: &State) -> bool {
    s.review.draft_panel.is_some()
}

pub(crate) fn count(s: &State) -> usize {
    s.command
        .review_drafts()
        .for_review(&s.review, selected_report(s))
        .count()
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
                            .font(font(12.0, 500.0))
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
        .for_review(&s.review, selected_report(s))
        .filter(move |note| note.anchor.matches(file))
}

pub(super) fn count_on_file(s: &State, file: &FileDiff) -> usize {
    for_file(s, file).count()
}

fn origin(s: &State, tx: &Tx) -> String {
    #[cfg(target_os = "macos")]
    if s.html.in_review() {
        return tx
            .focused()
            .filter(|key| key.starts_with("report-"))
            .unwrap_or("report-comment")
            .to_owned();
    }
    let _ = s;
    match tx.focused() {
        Some(key) if key != "diff-drafts" => key.to_owned(),
        _ => super::patch_toolbar::OPTIONS.to_owned(),
    }
}

pub(crate) fn list(s: &mut State, tx: &mut Tx) {
    if s.review.draft_scope().is_none() {
        return;
    }
    s.review.draft_panel = Some(Panel {
        page: Page::List,
        origin: origin(s, tx),
        selected: 0,
        filter: None,
    });
    tx.focus_when_shown(LIST, false);
}

pub(super) fn edit(s: &mut State, anchor: Anchor, from_list: bool, tx: &mut Tx) {
    let question = anchor
        .excerpt
        .as_ref()
        .map(|excerpt| question(s, &anchor, excerpt.context(&anchor)));
    open_editor(s, anchor, from_list, question, tx);
}

pub(super) fn ask(s: &mut State, anchor: Anchor, context: String, tx: &mut Tx) {
    let anchor = matching_anchor(s, anchor);
    let question = question(s, &anchor, context);
    open_editor(s, anchor, false, Some(question), tx);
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
            .for_review(&s.review, selected_report(s))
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
    if !matches_draft(s, &anchor) {
        return;
    }
    let anchor = matching_anchor(s, anchor);
    let note = s.command.review_drafts().get(&anchor);
    let value = TextEdit::new(note.map_or("", |note| &note.body));
    let kind = if question.is_some() {
        Kind::Question
    } else {
        note.map_or(Kind::default(), |note| note.kind)
    };
    let (origin, selected, filter) = s.review.draft_panel.take().map_or_else(
        || (origin(s, tx), 0, None),
        |panel| (panel.origin, panel.selected, panel.filter),
    );
    s.review.draft_panel = Some(Panel {
        page: Page::Editor(Box::new(Editor {
            anchor,
            value,
            kind,
            from_list,
            error: None,
            question,
        })),
        origin,
        selected,
        filter,
    });
    tx.focus_when_shown(INPUT, false);
}

fn matches_scope(r: &super::ReviewState, anchor: &Anchor) -> bool {
    r.draft_scope()
        .is_some_and(|scope| scope.contains(&anchor.pr))
}

fn matches_draft(s: &State, anchor: &Anchor) -> bool {
    matches_scope(&s.review, anchor) || matches_report(anchor, selected_report(s))
}

fn close(s: &mut State, tx: &mut Tx) {
    let Some(panel) = s.review.draft_panel.take() else {
        return;
    };
    let return_to_list = match &panel.page {
        Page::Editor(editor) => editor.from_list,
        Page::Move(_) => true,
        Page::List => false,
    };
    if return_to_list {
        let selected = panel
            .selected
            .min(listed_notes(s, &panel).count().saturating_sub(1));
        s.review.draft_panel = Some(Panel {
            page: Page::List,
            origin: panel.origin,
            selected,
            filter: panel.filter,
        });
        tx.focus_when_shown(LIST, false);
    } else {
        tx.focus_when_shown(panel.origin, false);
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
    if event.key != Key::Enter || !(event.mods.cmd || event.mods.ctrl) || event.mods.alt {
        return false;
    }
    if !tx.key_repeat() {
        let asking = matches!(&s.review.draft_panel, Some(Panel { page: Page::Editor(editor), .. })
            if editor.question.is_some());
        let prepare = cfg!(target_os = "macos")
            && event.mods.cmd
            && event.mods.shift
            && !event.mods.ctrl
            && asking;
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

fn set_editor_error(s: &mut State, error: &'static str) {
    if let Some(Panel {
        page: Page::Editor(editor),
        ..
    }) = &mut s.review.draft_panel
    {
        editor.error = Some(error);
    }
}

fn save_with(s: &mut State, tx: &mut Tx, action: Save) {
    let Some(Panel {
        page: Page::Editor(editor),
        ..
    }) = &s.review.draft_panel
    else {
        return;
    };
    let Editor {
        anchor,
        value,
        kind,
        ..
    } = editor.as_ref();
    let body = value.text.trim();
    let saved = s.command.review_drafts();
    let error = if body.is_empty() {
        Some("Enter a note before saving.")
    } else if body.len() > MAX_BODY {
        Some("Use up to 4 KiB of text per draft.")
    } else if saved.get(anchor).is_none() && saved.0.len() >= MAX_DRAFTS {
        Some("Remove a draft before adding another.")
    } else {
        None
    };
    if let Some(error) = error {
        set_editor_error(s, error);
        return;
    }
    let anchor = anchor.clone();
    if !matches_draft(s, &anchor) {
        return;
    }
    let scope_key = if let Some(id) = anchor.excerpt.as_ref().and_then(Excerpt::report_id) {
        report_scope(id)
    } else if let Some(scope) = s.review.draft_scope() {
        scope.key.into_owned()
    } else {
        return;
    };
    let body = body.to_owned();
    let kind = *kind;
    let previous = saved.get(&anchor);
    let mut conversation = previous.and_then(|note| note.conversation.clone());
    let code_fingerprint = capture_fingerprint(&s.review, &anchor)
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
    if !matches!(action, Save::Draft) {
        let Some(question) = &editor.question else {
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
            match recipient.as_ref() {
                Some(recipient) => prepare(s, tx, recipient, &prompt),
                None => Some("Select an agent before preparing a question."),
            }
        } else {
            tx.copy(prompt);
            tx.announce(
                "Copied question and source context",
                rune::LiveRegion::Polite,
            );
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
    };
    CommandView::write_review_draft(s, anchor, Some(note));
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    if matches!(action, Save::PrepareQuestion) {
        s.review.draft_panel = None;
    } else {
        close(s, tx);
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
    tx: &mut Tx,
    recipient: &agent::Request,
    prompt: &str,
) -> Option<&'static str> {
    if let Some(owner) = recipient.owner() {
        if !s
            .live_review_conversation(owner)
            .is_some_and(|agent| agent.target == recipient.target)
            || !s.select_review_conversation(owner)
        {
            return Some(
                "The conversation moved or disconnected. Reopen the question to reconnect.",
            );
        }
    } else {
        if s.review_companion()
            .is_none_or(|candidate| !recipient.continues(&candidate.request()))
        {
            return Some("The linked agent changed. Reopen the question to choose a destination.");
        }
        s.review.show_agent = true;
        s.sync_review_previews();
    }
    let Some(route) = s
        .review_agent_route()
        .filter(|route| route.target == recipient.target)
        .cloned()
    else {
        return Some(
            "The agent terminal is opening or reconnecting. Try again when it is connected.",
        );
    };
    let input = serde_json::json!({"type":"paste","payload":{"text":terminal_prompt(prompt)}});
    if !s.send(Command::ReviewAgentInput(route.clone(), input.into())) {
        return Some("Couldn't prepare the question. Try again when Rex is connected.");
    }
    s.review.agent_follow_cursor = true;
    tx.focus_when_shown(agent::input_key(&route), false);
    crate::command_ui::navigation::set_feedback(
        s,
        "Question ready in the agent terminal. Press Enter there to send.".into(),
        tx,
    );
    None
}

fn delete(s: &mut State, tx: &mut Tx) {
    let Some(Panel {
        page: Page::Editor(editor),
        origin,
        ..
    }) = &mut s.review.draft_panel
    else {
        return;
    };
    let anchor = editor.anchor.clone();
    let removed_marker = !editor.from_list && origin.starts_with("diff-draft-");
    if removed_marker {
        *origin = diff::SCROLL.into();
    }
    CommandView::write_review_draft(s, anchor, None);
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    close(s, tx);
    if removed_marker {
        s.review.reveal(tx);
    }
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
        s.review.select_file(file, tx);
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

fn jump(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    #[cfg(target_os = "macos")]
    if reveal_report(s, anchor, tx) {
        s.review.draft_panel = None;
        crate::local_html::focus_returned_report(s, tx);
        return true;
    }
    if !reveal_code(s, anchor, tx) {
        return false;
    }
    s.review.draft_panel = None;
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
        #[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
fn reveal_report(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    let Some(binding) = anchor
        .excerpt
        .as_ref()
        .and_then(|excerpt| excerpt.report_binding(s, &anchor.path))
    else {
        return false;
    };
    (s.html.review_binding() == Some(&binding) || s.show_report_in_review(binding, tx))
        && crate::local_html::visit_review_report_page(s, &anchor.path)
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
    s.rebind_local_review_conversation(&owner, &target);
    if !s.select_review_conversation(&owner) {
        return;
    }
    show_source(s, anchor, tx);
    s.review.draft_panel = None;
    if let Some(route) = s.review_agent_route() {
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
    show_source(s, anchor, tx);
    if s.resume_review_agent(&owner, archived_at, tx) {
        s.review.draft_panel = None;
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
    CommandView::move_review_draft(
        s,
        movement.source.clone(),
        movement.target.clone(),
        fingerprint,
    );
    s.review.draft_revision = s.review.draft_revision.wrapping_add(1);
    close(s, tx);
    tx.announce("Moved review draft", rune::LiveRegion::Polite);
}

fn copy_review_notes(s: &mut State, tx: &mut Tx) {
    if s.review.draft_scope().is_none() {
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
        .for_review(&s.review, selected_report(s))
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

fn kind_picker(current: Kind) -> El {
    row()
        .role("group")
        .label("Draft type")
        .flex_wrap()
        .gap(5.0)
        .children(Kind::ALL.into_iter().map(|kind| {
            let caption = kind.label();
            let key = format!("review-draft-kind/{}", caption.to_ascii_lowercase());
            chrome_button(&key, caption, kind == current, move |s, _| {
                if let Some(Panel {
                    page: Page::Editor(editor),
                    ..
                }) = &mut s.review.draft_panel
                {
                    editor.kind = kind;
                }
            })
        }))
}

fn row_key(index: usize) -> String {
    format!("review-draft-row/{index}")
}

fn listed_notes<'a>(s: &'a State, panel: &Panel) -> impl Iterator<Item = &'a Note> + use<'a> {
    let terms = panel.filter.as_ref().map_or_else(Vec::new, |input| {
        input
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect()
    });
    s.command
        .review_drafts()
        .for_review(&s.review, selected_report(s))
        .filter(move |note| {
            if terms.is_empty() {
                return true;
            }
            let contents = format!(
                "{} {} {} {}",
                note.heading(),
                note.conversation
                    .as_ref()
                    .map_or("", |conversation| conversation.label.as_str()),
                note.body,
                note.anchor.excerpt.as_ref().map_or("", Excerpt::text),
            )
            .to_lowercase();
            terms.iter().all(|term| contents.contains(term))
        })
}

fn list_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.focused() != Some(LIST) || event.mods != Default::default() {
        return false;
    }
    if matches!(&event.key, Key::Text(key) if key == "/")
        && count(s) > 0
        && let Some(panel) = &mut s.review.draft_panel
    {
        panel.filter.get_or_insert_with(|| TextEdit::new(""));
        tx.focus_when_shown(FILTER, true);
        return true;
    }
    navigate_list(s, event, tx)
}

fn navigate_list(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let resume = tx.focused() == Some(LIST) && matches!(&event.key, Key::Text(key) if key == "r");
    if event.mods != Default::default()
        || (!resume && !matches!(event.key, Key::Up | Key::Down | Key::Enter))
    {
        return false;
    }
    let Some(panel) = &s.review.draft_panel else {
        return false;
    };
    let notes: Vec<_> = listed_notes(s, panel).collect();
    let Some(last) = notes.len().checked_sub(1) else {
        return true;
    };
    let index = panel.selected.min(last);
    match event.key {
        Key::Up | Key::Down => {
            let next = if event.key == Key::Up {
                index.saturating_sub(1)
            } else {
                (index + 1).min(last)
            };
            if let Some(panel) = &mut s.review.draft_panel {
                panel.selected = next;
            }
            tx.scroll_into_view_in(LIST, row_key(next));
        }
        Key::Enter if !tx.key_repeat() => {
            let note = notes[index];
            let anchor = note.anchor.clone();
            if note.conversation.as_ref().is_some_and(|conversation| {
                s.live_review_conversation(&conversation.owner).is_some()
            }) {
                open_conversation(s, &anchor, tx);
            } else if !jump(s, &anchor, tx) {
                edit(s, anchor, true, tx);
            }
        }
        Key::Enter => (),
        Key::Text(_) if resume => {
            let note = notes[index];
            let Some(archived_at) = note
                .conversation
                .as_ref()
                .and_then(|conversation| archived_conversation(s, &conversation.owner))
            else {
                return false;
            };
            if !tx.key_repeat() {
                let anchor = note.anchor.clone();
                resume_conversation(s, &anchor, archived_at, tx);
            }
        }
        _ => return false,
    }
    true
}

fn filter_field(value: &TextEdit) -> El {
    text_input(value, font(13.0, 500.0))
        .key(FILTER)
        .label("Filter review drafts")
        .placeholder("Filter drafts…", color(theme::MUTED))
        .w_full()
        .h(32.0)
        .px(9.0)
        .py(7.0)
        .fill(color(theme::FIELD))
        .radius(4.0)
        .on_edit(|s: &mut State| {
            s.review
                .draft_panel
                .as_mut()
                .and_then(|panel| panel.filter.as_mut())
                .expect("The draft list owns its filter input")
        })
        .on_input_change(|s: &mut State, tx| {
            if let Some(panel) = &mut s.review.draft_panel {
                panel.selected = 0;
            }
            tx.scroll_to_y(LIST, 0.0);
        })
        .on_input_key(|s: &mut State, event, tx| {
            if event.key == Key::Escape && event.mods == Default::default() {
                if let Some(panel) = &mut s.review.draft_panel {
                    panel.filter = None;
                    panel.selected = 0;
                }
                tx.focus_when_shown(LIST, true);
                tx.scroll_to_y(LIST, 0.0);
                true
            } else {
                navigate_list(s, event, tx)
            }
        })
}

fn list_view(s: &State, panel: &Panel) -> El {
    let mut list = col()
        .key(LIST)
        .role("region")
        .label("Review drafts")
        .focusable(true)
        .on_key(list_key)
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(8.0)
        .padding(14.0);
    let mut any = false;
    for (index, note) in listed_notes(s, panel).enumerate() {
        any = true;
        let anchor = note.anchor.clone();
        let jump_anchor = anchor.clone();
        let heading = note.heading();
        let clipboard = format!("{heading}\n\n{}", note.body_with_source());
        let excerpt = draft_preview(&note.body, 320);
        let current = current_source(s, &note.anchor);
        let move_target = (!current)
            .then(|| current_anchor(&s.review, &note.anchor))
            .flatten();
        let show_move = move_target
            .as_ref()
            .is_some_and(|target| find_draft(s, target).is_none());
        let mut controls = row()
            .flex_wrap()
            .gap(6.0)
            .items_center()
            .child(button(&format!("review-draft-edit/{index}"), "Edit", {
                let anchor = anchor.clone();
                move |s, tx| edit(s, anchor.clone(), true, tx)
            }))
            .child(button(
                &format!("review-draft-copy/{index}"),
                "Copy",
                move |_, tx| {
                    tx.copy(&clipboard);
                    tx.announce("Copied review draft", rune::LiveRegion::Polite);
                },
            ));
        if current {
            controls = controls.child(button(
                &format!("review-draft-jump/{index}"),
                if anchor
                    .excerpt
                    .as_ref()
                    .and_then(Excerpt::report_id)
                    .is_some()
                {
                    "Open report"
                } else if anchor.hunk {
                    "Go to hunk"
                } else {
                    "Go to line"
                },
                move |s, tx| {
                    jump(s, &jump_anchor, tx);
                },
            ));
        } else {
            controls = controls.child(label(earlier_source(&anchor)).wrap());
            if note.code_fingerprint.is_some() {
                let (action, title, failure) = if anchor.hunk {
                    (
                        "find-hunk",
                        "Find current hunk",
                        "No unique match for this hunk in the current patch.",
                    )
                } else {
                    (
                        "find-line",
                        "Find current line",
                        "No unique match for this line in the current patch.",
                    )
                };
                controls = controls.child(
                    button(
                        &format!("review-draft-{action}/{index}"),
                        title,
                        move |s, tx| {
                            if !jump(s, &jump_anchor, tx) {
                                crate::command_ui::navigation::set_feedback(s, failure.into(), tx);
                                tx.announce(failure, rune::LiveRegion::Polite);
                            }
                        },
                    )
                    .disabled(s.review.pending),
                );
            }
            if show_move {
                controls = controls.child(button(
                    &format!("review-draft-move/{index}"),
                    "Move to selected line…",
                    move |s, tx| move_draft(s, &anchor, tx),
                ));
            }
        }
        let destination = if let Some(conversation) = &note.conversation {
            if s.live_review_conversation(&conversation.owner).is_some() {
                let anchor = note.anchor.clone();
                controls = controls.child(button(
                    &format!("review-draft-conversation/{index}"),
                    "Open conversation",
                    move |s, tx| open_conversation(s, &anchor, tx),
                ));
                Some(conversation.label.clone())
            } else if let Some(archived_at) = archived_conversation(s, &conversation.owner) {
                let anchor = note.anchor.clone();
                controls = controls.child(
                    button(
                        &format!("review-draft-resume/{index}"),
                        "Resume conversation",
                        move |s, tx| resume_conversation(s, &anchor, archived_at, tx),
                    )
                    .shortcut_hint("R in drafts")
                    .disabled(s.hq_worker.is_none()),
                );
                Some(format!("{} · Archived", conversation.label))
            } else {
                Some(format!("{} · Conversation unavailable", conversation.label))
            }
        } else {
            None
        };
        list = list.child(
            col()
                .key(row_key(index))
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .padding(10.0)
                .radius(5.0)
                .border(
                    1.0,
                    color(if index == panel.selected {
                        theme::LINK
                    } else {
                        theme::FIELD
                    }),
                )
                .fill(color(theme::FIELD))
                .child(
                    text(heading)
                        .font(font(12.0, 500.0).mono())
                        .color(color(note.kind.tone()))
                        .wrap(),
                )
                .child(
                    text(excerpt)
                        .key(format!("review-draft-body/{index}"))
                        .font(font(13.0, 450.0))
                        .color(color(theme::TEXT))
                        .wrap(),
                )
                .children(destination.map(|name| {
                    label(name)
                        .key(format!("review-draft-destination/{index}"))
                        .wrap()
                }))
                .child(controls),
        );
    }
    if !any {
        let message = if panel.filter.is_some() && count(s) > 0 {
            "No drafts match."
        } else {
            "Select a code line and press C to draft a note."
        };
        list = list.child(label(message).wrap());
    }
    let list = list.max_h(450.0).scroll(ScrollSpec {
        stick_bottom: false,
    });
    col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .children(
            panel
                .filter
                .as_ref()
                .map(|value| col().px(14.0).pt(10.0).child(filter_field(value))),
        )
        .child(list)
}

pub(crate) fn view(s: &State, height: f32) -> Option<El> {
    s.review.draft_scope()?;
    let panel = s.review.draft_panel.as_ref()?;
    if !s.review.open {
        return None;
    }
    let (title, content, actions) = match &panel.page {
        Page::List => (
            "Review drafts",
            list_view(s, panel),
            row()
                .gap(7.0)
                .children((count(s) > 0).then(|| {
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(label("/ Filter   ↑ ↓ Select   Enter Open"))
                        .child(button(
                            "review-draft-copy-all",
                            "Copy all",
                            copy_review_notes,
                        ))
                }))
                .child(button("review-draft-close", "Done", close)),
        ),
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
                            .font(font(12.0, 500.0).mono())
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
                    .child(button("review-draft-move-cancel", "Cancel", close))
                    .child(
                        button("review-draft-move-confirm", "Move draft", confirm_move)
                            .fill(color("#34507b"))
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
            if !matches_draft(s, anchor) {
                return None;
            }
            let delete_button = s
                .command
                .review_drafts()
                .get(anchor)
                .map(|_| button("review-draft-delete", "Remove draft", delete));
            let recipient = question
                .as_ref()
                .and_then(|question| question.recipient.as_ref())
                .map(|(_, name)| name);
            let content = col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .child(label(anchor.location()).wrap())
                .children(question.is_none().then(|| kind_picker(*kind)))
                .children(recipient.map(|name| label(format!("To {name}")).wrap()))
                .children(question.as_ref().map(|question| {
                    let code = question
                        .context
                        .split_once("\n\n")
                        .map_or(question.context.as_str(), |(_, code)| code);
                    text(draft_preview(code, 220))
                        .font(font(12.0, 500.0).mono())
                        .color(color(theme::MUTED))
                        .wrap()
                }))
                .child(
                    auto_grow(
                        text_input(value, font(13.0, 450.0))
                            .key(INPUT)
                            .w_full()
                            .padding(9.0)
                            .label("Local review draft")
                            .color(color(theme::TEXT))
                            .placeholder(
                                if question.is_some() {
                                    "What would you like the agent to explain?"
                                } else {
                                    "Write a note about this code"
                                },
                                color(theme::MUTED),
                            )
                            .on_edit(|s: &mut State| {
                                let Some(Panel {
                                    page: Page::Editor(editor),
                                    ..
                                }) = &mut s.review.draft_panel
                                else {
                                    unreachable!("A draft editor owns the visible input")
                                };
                                editor.error = None;
                                &mut editor.value
                            })
                            .on_input_key(editor_key),
                        4,
                        if height < 550.0 { 7 } else { 11 },
                    )
                    .fill(color(theme::FIELD))
                    .radius(5.0),
                )
                .children(error.map(|error| {
                    text(error)
                        .font(font(12.0, 500.0))
                        .color(color(theme::WORKING))
                        .wrap()
                }));
            let actions = row()
                .gap(7.0)
                .children(delete_button)
                .child(button("review-draft-cancel", "Cancel", close))
                .child(button("review-draft-save", "Save draft", save))
                .children(question.is_some().then(|| {
                    button("review-question-copy", "Copy with context", |s, tx| {
                        save_with(s, tx, Save::CopyQuestion)
                    })
                }))
                .children(recipient.is_some().then(|| {
                    let button = button("review-question-prepare", "Prepare for agent", |s, tx| {
                        save_with(s, tx, Save::PrepareQuestion)
                    })
                    .fill(color("#34507b"));
                    if cfg!(target_os = "macos") {
                        button.shortcut_hint("Command-Shift-Enter")
                    } else {
                        button
                    }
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
    };
    let content = if matches!(panel.page, Page::List) {
        content
    } else {
        col()
            .key("review-draft-body")
            .w_full()
            .min_h(0.0)
            .shrink()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(content)
    };
    Some(
        el().key("review-draft-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.56))
            .padding(12.0)
            .center()
            .child(
                col()
                    .key("review-draft-dialog")
                    .w_full()
                    .max_w(600.0)
                    .max_h((height - 24.0).max(0.0))
                    .min_h(0.0)
                    .role("dialog")
                    .label(title)
                    .modal_tx(true, close)
                    .radius(10.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::CHROME))
                    .child(
                        row().h(44.0).px(14.0).items_center().child(
                            text(title)
                                .font(font(16.0, 650.0))
                                .color(color(theme::TEXT)),
                        ),
                    )
                    .child(divider())
                    .child(content)
                    .child(divider())
                    .child(
                        col()
                            .w_full()
                            .min_h(46.0)
                            .px(14.0)
                            .py(7.0)
                            .child(actions.w_full().min_w(0.0).flex_wrap().justify_end()),
                    ),
            ),
    )
}
#[cfg(test)]
mod tests {
    use super::{Kind, Note, Notes, terminal_prompt};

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
        assert_eq!(notes.for_review(&review, None).count(), 1);
        let mut migrated = original.clone();
        migrated.anchor.pr = review.draft_scope().unwrap().key.into_owned();
        notes.set(&original.anchor, Some(migrated));
        review.selection = Some(selection("block:new"));
        let current: Vec<_> = notes.for_review(&review, None).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].body, original.body);
        review.draft_owner = Some("replacement".into());
        assert_eq!(notes.for_review(&review, None).count(), 0);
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
