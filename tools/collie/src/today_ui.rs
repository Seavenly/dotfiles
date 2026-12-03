//! Native Today panels sharing the active Rex terminal with Command.
use crate::{
    State,
    command_ui::{CommandView, navigation::FocusOrigin},
    pane_resize::{self, Edge, Limits, PaneSize},
    theme,
    ui::{chrome_button, color, font, label, primary_button, terminal_for},
};
use collie::{
    backend::Target,
    today::{
        self, Choice, Decision, EditorRequest, EditorSource, Item, Reference, ReferenceKind,
        SourceKind,
    },
};
use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text};
use tokio::sync::oneshot::{self, error::TryRecvError};

pub(crate) const DEFAULT_RAIL_WIDTH: u16 = 560;
const LIMITS: Limits = Limits {
    edge: Edge::Right,
    default: DEFAULT_RAIL_WIDTH,
    min: 360,
    max: 900,
    content_min: 460,
};
const BRIEF_MIN_HEIGHT: u16 = 120;
const TRIAGE_MIN_HEIGHT: u16 = 160;
const TRIAGE_DEFAULT_ROOM: u16 = 332;
const SKIM: &str = "today-skim";

#[derive(PartialEq, Eq)]
enum TriageRow<'a> {
    Item(&'a str),
    Skim,
}

#[derive(Default)]
pub(super) struct Today {
    pub open: bool,
    pub worker: Option<today::Worker>,
    pub snapshot: Option<today::Snapshot>,
    pub day: Option<String>,
    pub(crate) day_revision: u64,
    pub error: Option<String>,
    pub pending: bool,
    brief_actions_open: bool,
    pending_decision: Option<PendingDecision>,
    decision_error: Option<String>,
    rail: PaneSize,
    triage_size: PaneSize,
    request: u64,
    selected: Option<String>,
    updates_open: Option<String>,
    show_skim: bool,
    show_history: bool,
    source_request: u64,
    source: Option<SourceView>,
    editor_request: u64,
    editing: Option<TodayVisit>,
    terminal_focus: Option<TerminalFocus>,
    opening_conversation: Option<OpeningConversation>,
    undo_offer: Option<decision_toast::Offer>,
    standup: standup::View,
}

struct OpeningConversation {
    reply: oneshot::Receiver<Result<Target, String>>,
    visit: TodayVisit,
    conversation: String,
}

struct TodayVisit {
    focus: FocusOrigin,
    day_revision: u64,
    day: Option<String>,
    scope: Option<String>,
}

impl TodayVisit {
    fn capture(s: &State) -> Self {
        let snapshot = s.today.snapshot.as_ref();
        Self {
            focus: FocusOrigin::capture(s),
            day_revision: s.today.day_revision,
            day: snapshot.map(|snapshot| snapshot.day.clone()),
            scope: snapshot.and_then(|snapshot| snapshot.scope.clone()),
        }
    }

    fn is_current(&self, s: &State) -> bool {
        let snapshot = s.today.snapshot.as_ref();
        self.focus.is_current(s)
            && self.day_revision == s.today.day_revision
            && self.day.as_deref() == snapshot.map(|snapshot| snapshot.day.as_str())
            && self.scope.as_deref() == snapshot.and_then(|snapshot| snapshot.scope.as_deref())
    }
}

struct TerminalFocus {
    visit: TodayVisit,
    source: Option<String>,
}

struct PendingDecision {
    request: u64,
    item: Option<String>,
    restore_focus: Option<String>,
}

pub(super) struct ReviewReturn {
    day: Option<String>,
    shown_day: String,
    scope: Option<String>,
    focus: String,
    reference: Reference,
}

struct SourceView {
    item: String,
    kind: SourceKind,
    return_to: String,
    result: Option<std::result::Result<today::SourceNote, String>>,
}

pub(crate) fn triage_focus(key: &str) -> bool {
    matches!(key, "today-triage" | SKIM | "today-undo")
        || key.starts_with("triage/")
        || history_focus(key)
}

pub(crate) fn brief_focus(key: &str) -> bool {
    key.starts_with("brief/")
        || key.starts_with("today-source-")
        || matches!(
            key,
            "today-brief"
                | "today-previous"
                | "today-next"
                | "today-current"
                | "today-brief-actions"
                | "today-refresh"
                | "today-copy"
                | "today-edit-brief"
                | "today-generate"
        )
}

pub(crate) fn history_focus(key: &str) -> bool {
    key == "today-history" || key.starts_with("today-history/")
}

fn triage_row_id(key: &str) -> Option<&str> {
    key.strip_prefix("triage/")?.split('/').next()
}

fn triage_reference(key: &str) -> Option<(&str, usize)> {
    let (item, index) = key.strip_prefix("triage/")?.split_once("/ref/")?;
    Some((item, index.parse().ok()?))
}

impl State {
    pub(super) fn show_today(&mut self, tx: &mut Tx) {
        self.take_active_menu_trigger();
        if !self.today.open {
            self.terminal_drag = None;
        }
        self.epic.open = false;
        self.hide_report();
        if self.review.open {
            self.hide_review(tx);
        }
        self.today.open = true;
        self.today.read(self.today.day.clone());
        tx.focus("today-brief", false);
    }

    pub(super) fn back_to_today(&mut self, tx: &mut Tx) {
        let origin = self.review.take_today_origin();
        if let Some(origin) = &origin {
            self.today.set_day(origin.day.clone());
        }
        self.show_today(tx);
        let Some(origin) = origin else {
            return;
        };
        if !self.today.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.day == origin.shown_day && snapshot.scope == origin.scope
        }) {
            return;
        }
        if origin.focus.starts_with("brief/") {
            brief_panel::reveal_reference(self, &origin, tx);
        } else if let Some((item, index)) = triage_reference(&origin.focus)
            && self.today.selected.as_deref() == Some(item)
            && self
                .today
                .visible_items()
                .into_iter()
                .any(|row| row.id == item && row.refs.get(index) == Some(&origin.reference))
        {
            let key = if can_open(self, &origin.reference) {
                origin.focus
            } else {
                format!("triage/{item}")
            };
            tx.scroll_into_view_in("today-triage-scroll", &key);
            tx.focus_when_shown(&key, true);
        }
    }

    pub(crate) fn today_primary_focus(&self) -> &'static str {
        if self.today.source.is_some() {
            "today-source-back"
        } else {
            "today-brief"
        }
    }

    pub(crate) fn focus_today_pane(&self, tx: &mut Tx) {
        let in_triage = tx.focused().is_some_and(triage_focus);
        tx.focus(
            if in_triage {
                self.today_primary_focus()
            } else {
                "today-triage"
            },
            false,
        );
    }

    pub(crate) fn cycle_today_focus(&self, tx: &mut Tx) {
        if self.snapshot.frame.is_some() && tx.focused().is_some_and(brief_focus) {
            tx.focus("terminal", false);
        } else {
            self.focus_today_pane(tx);
        }
    }

    pub(super) fn hide_today(&mut self) {
        self.terminal_drag = None;
        self.today.open = false;
        self.today.brief_actions_open = false;
        self.today.rail.cancel();
        self.today.triage_size.cancel();
        self.today.source = None;
        self.today.editing = None;
        self.today.terminal_focus = None;
        self.today.opening_conversation = None;
        self.today.standup.hide();
        if let Some(worker) = &self.today.worker {
            worker.hide();
        }
    }

    pub(super) fn poll_today(&mut self, tx: &mut Tx) -> bool {
        let mut changed = decision_toast::expire(self);
        let Some(worker) = &self.today.worker else {
            return changed | self.poll_opening_conversation(tx);
        };
        let updates: Vec<_> = worker.updates().collect();
        let sources: Vec<_> = worker.source_updates().collect();
        let editors: Vec<_> = worker.editor_updates().collect();
        for update in updates {
            let pending = self
                .today
                .pending_decision
                .take_if(|decision| decision.request == update.request);
            changed |= pending.is_some();
            let restore_focus = !self.show_notifications
                && pending
                    .as_ref()
                    .and_then(|decision| decision.restore_focus.as_deref())
                    .is_some_and(|focus| tx.focused() == Some(focus));
            let current = update.request == self.today.request;
            if current && self.today.pending {
                self.today.pending = false;
                changed = true;
            }
            let decision = update.decision;
            if decision.is_none() && (!current || !self.today.open) {
                continue;
            }
            match update.result {
                Ok(mut snapshot) => {
                    if let Some(decision) = decision {
                        decision_toast::acknowledge(self, decision, &snapshot, tx);
                        changed = true;
                    }
                    if !current {
                        continue;
                    }
                    if self.today.snapshot.as_ref().map(|old| &old.scope) != Some(&snapshot.scope) {
                        self.today.source = None;
                        self.today.show_history = false;
                        self.today.updates_open = None;
                        self.today.editing = None;
                        self.today.terminal_focus = None;
                        self.today.undo_offer = None;
                        self.today.pending_decision = None;
                        self.today.decision_error = None;
                    }
                    let old = self.today.selected.as_ref().and_then(|selected| {
                        self.today
                            .visible_items()
                            .iter()
                            .position(|item| &item.id == selected)
                    });
                    let focus_follows_selection = tx
                        .focused()
                        .and_then(triage_row_id)
                        .is_some_and(|id| self.today.selected.as_deref() == Some(id));
                    let restored = snapshot.restored_item.take();
                    if snapshot
                        .triage
                        .as_ref()
                        .is_none_or(|triage| triage.history.is_empty())
                    {
                        self.today.show_history = false;
                    }
                    if self.today.open {
                        brief_panel::sync(self, &snapshot, tx);
                    }
                    self.today.snapshot = Some(snapshot);
                    self.today.error = None;
                    if let Some(id) = restored {
                        if self.today.open {
                            self.today.reveal_restored(id, restore_focus, tx);
                        } else {
                            self.today.selected = Some(id);
                        }
                    } else if self.today.open
                        && let Some(index) = old
                        && !self
                            .today
                            .visible_items()
                            .iter()
                            .any(|item| Some(&item.id) == self.today.selected.as_ref())
                    {
                        let next = self.today.visible_items();
                        self.today.selected = next
                            .get(index)
                            .or_else(|| next.last())
                            .map(|item| item.id.clone());
                        if focus_follows_selection {
                            self.today.focus_selected(tx);
                        } else {
                            self.today.reveal_selected(tx);
                        }
                    }
                }
                Err(error) => {
                    if decision.is_some() {
                        if !self.today.open {
                            self.notice = error;
                        } else if current || pending.is_some() {
                            tx.announce(&error, rune::LiveRegion::Polite);
                            self.today.decision_error = Some(error);
                        }
                    } else if current {
                        self.today.error = Some(error);
                    }
                }
            }
            changed = true;
        }
        for update in sources {
            if self.today.open
                && update.request == self.today.source_request
                && let Some(source) = &mut self.today.source
            {
                if let Some(context) = update
                    .result
                    .as_ref()
                    .ok()
                    .and_then(|note| note.inbox.as_ref())
                {
                    tx.scroll_center_in_instant(
                        "today-source-scroll",
                        inbox_line_key(context.focus),
                    );
                }
                source.result = Some(update.result);
                changed = true;
            }
        }
        for update in editors {
            if self.today.open
                && update.request == self.today.editor_request
                && let Some(origin) = self.today.editing.take()
            {
                changed = true;
                if !origin.is_current(self) {
                    continue;
                }
                match update.result {
                    Ok(target) => {
                        self.today.source = None;
                        self.open_today_terminal(&target, tx);
                    }
                    Err(error) => self.today.error = Some(error),
                }
            }
        }
        if let Some(focus) = self.today.terminal_focus.take()
            && focus.visit.is_current(self)
            && (matches!(tx.focused(), None | Some("terminal"))
                || tx.focused() == focus.source.as_deref())
        {
            if self.snapshot.selection_ack == self.selection_request
                && let Some(frame) = &self.snapshot.frame
                && self.snapshot.selected.as_ref() == Some(&frame.target)
                && terminal_for(self, &frame.target).is_some()
            {
                // HQ creates the split before Rex's layout arrives. Focus the
                // terminal again once its final split has been mounted.
                tx.focus_when_shown("terminal", false);
                changed = true;
            } else {
                self.today.terminal_focus = Some(focus);
            }
        }
        changed | self.poll_standup(tx) | self.poll_opening_conversation(tx)
    }

    fn edit_notes(&mut self, source: EditorSource) -> bool {
        let Some(snapshot) = self
            .today
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.notes_editor)
        else {
            return false;
        };
        let (Some(worker), Some(root), Some(scope)) = (
            &self.today.worker,
            snapshot.notes_cwd.as_deref(),
            &snapshot.scope,
        ) else {
            return false;
        };
        if self.today.editing.is_some() {
            return true;
        }
        let is_notes = |directory: &str| std::path::Path::new(directory).starts_with(root);
        let anchor = self
            .snapshot
            .selected
            .as_ref()
            .filter(|target| self.working_directory(target).is_some_and(is_notes))
            .cloned()
            .or_else(|| {
                self.snapshot
                    .sessions
                    .iter()
                    .filter(|space| space.label.eq_ignore_ascii_case("notes"))
                    .find_map(|space| {
                        space
                            .blocks
                            .iter()
                            .find(|block| block.terminal() && is_notes(&block.cwd))
                            .map(|block| Target {
                                session: space.session_id.clone(),
                                block: block.block_id.clone(),
                            })
                    })
            });
        let request = self.today.editor_request.wrapping_add(1);
        let choice = EditorRequest {
            scope: scope.clone(),
            source,
            anchor,
        };
        match worker.open_editor(request, choice) {
            Ok(()) => {
                self.today.editor_request = request;
                self.today.editing = Some(TodayVisit::capture(self));
                self.today.terminal_focus = None;
                self.today.opening_conversation = None;
                self.pending_resume = None;
                self.today.error = None;
            }
            Err(error) => self.today.error = Some(error.to_string()),
        }
        true
    }

    fn today_ref(&mut self, reference: &Reference, focus: &str, tx: &mut Tx) {
        match (reference.kind, reference.value.as_deref()) {
            (ReferenceKind::Pr, Some(value)) if self.today.open && self.review.worker.is_some() => {
                let Some(snapshot) = &self.today.snapshot else {
                    return;
                };
                let origin = ReviewReturn {
                    day: self.today.day.clone(),
                    shown_day: snapshot.day.clone(),
                    scope: snapshot.scope.clone(),
                    focus: focus.to_owned(),
                    reference: reference.clone(),
                };
                self.open_today_review(value.to_owned(), origin, tx);
            }
            (ReferenceKind::Url, Some(value)) => {
                if !value.starts_with("https://") && !value.starts_with("http://") {
                    return;
                }
                if let Err(error) = tx.open_url(value) {
                    self.today.error = Some(error.to_string());
                }
            }
            (ReferenceKind::Session, agent) => self.open_brief_conversation(reference, agent, tx),
            _ => {}
        }
    }

    fn open_today_terminal(&mut self, target: &Target, tx: &mut Tx) -> bool {
        let source = tx.focused().map(str::to_owned);
        self.open_terminal(target, tx);
        if self.snapshot.selected.as_ref() != Some(target) {
            return false;
        }
        self.today.terminal_focus = Some(TerminalFocus {
            visit: TodayVisit::capture(self),
            source,
        });
        true
    }

    fn open_brief_conversation(
        &mut self,
        reference: &Reference,
        mapped: Option<&str>,
        tx: &mut Tx,
    ) {
        if self
            .today
            .opening_conversation
            .as_ref()
            .is_some_and(|open| {
                open.visit.is_current(self)
                    && reference.conversation.as_deref() == Some(open.conversation.as_str())
            })
        {
            return;
        }
        self.today.opening_conversation = None;
        self.pending_resume = None;
        self.today.editing = None;
        self.today.terminal_focus = None;
        let local = mapped.and_then(|id| self.tracked_agent(id));
        if let Some(target) = local
            .filter(|agent| {
                agent.archived_at.is_none() && terminal_for(self, &agent.target).is_some()
            })
            .map(|agent| agent.target.clone())
        {
            self.today.error = None;
            self.open_terminal(&target, tx);
            return;
        }
        let Some(worker) = &self.hq_worker else {
            self.today.error = Some("Connect to HQ to open this conversation.".into());
            return;
        };
        let Some(conversation) = &reference.conversation else {
            // Older HQ hosts send only the mapped Archive identity.
            if let Some((agent, at)) = local.and_then(|agent| Some((agent, agent.archived_at?))) {
                match worker.resume(&agent.id, at) {
                    Ok(reply) => self.follow_archive_resume(reply),
                    Err(error) => self.today.error = Some(error.to_string()),
                }
            } else {
                self.today.error = Some("That Rex terminal is unavailable.".into());
            }
            return;
        };
        match worker.open_conversation(
            conversation.clone(),
            reference.label.clone(),
            self.snapshot.selected.clone(),
        ) {
            Ok(reply) => {
                self.today.error = None;
                self.today.opening_conversation = Some(OpeningConversation {
                    reply,
                    visit: TodayVisit::capture(self),
                    conversation: conversation.clone(),
                });
                crate::command_ui::navigation::set_terminal_feedback(
                    self,
                    "Opening conversation…",
                    tx,
                );
            }
            Err(error) => self.today.error = Some(error.to_string()),
        }
    }

    fn poll_opening_conversation(&mut self, tx: &mut Tx) -> bool {
        let Some(mut open) = self.today.opening_conversation.take() else {
            return false;
        };
        if !self.today.open || self.show_notifications || !open.visit.is_current(self) {
            return false;
        }
        match open.reply.try_recv() {
            Ok(Ok(target)) => {
                self.today.error = None;
                if self.open_today_terminal(&target, tx) {
                    crate::command_ui::navigation::set_terminal_feedback(
                        self,
                        "Conversation opened",
                        tx,
                    );
                } else {
                    self.today.error =
                        Some("Rex could not select the conversation terminal.".into());
                }
            }
            Ok(Err(error)) => self.today.error = Some(error),
            Err(TryRecvError::Closed) => {
                self.today.error = Some("HQ disconnected while opening the conversation.".into());
            }
            Err(TryRecvError::Empty) => {
                self.today.opening_conversation = Some(open);
                return false;
            }
        }
        true
    }

    fn draft_triage_task(&mut self, id: &str, tx: &mut Tx) {
        if !self.today.open || self.launch.open || self.hq_worker.is_none() {
            return;
        }
        let Some(snapshot) = &self.today.snapshot else {
            return;
        };
        let Some(cwd) = snapshot.notes_cwd.as_deref() else {
            return;
        };
        let Some(item) = self
            .today
            .visible_items()
            .into_iter()
            .find(|item| item.id == id)
        else {
            return;
        };
        let session = snapshot
            .brief_run
            .as_ref()
            .and_then(|run| run.target.as_ref())
            .filter(|target| self.working_directory(target) == Some(cwd))
            .map(|target| target.session.clone())
            .or_else(|| {
                self.snapshot.sessions.iter().find_map(|space| {
                    (space.label.eq_ignore_ascii_case("notes")
                        && space.blocks.iter().any(|block| block.cwd == cwd))
                    .then(|| space.session_id.clone())
                })
            });
        let title: String = item.title.chars().take(60).collect();
        let prompt = triage_prompt(item);
        let cwd = cwd.to_owned();
        self.begin_launch_from(None, tx);
        self.launch.from_triage = true;
        self.launch.session = session;
        self.launch.title = TextEdit::new(title);
        self.launch.cwd = TextEdit::new(cwd);
        self.launch.prompt = TextEdit::new(prompt);
    }
}

fn triage_prompt(item: &Item) -> String {
    let origin = item.line.map_or_else(
        || {
            if item.source.is_empty() {
                "This morning’s brief".into()
            } else {
                format!("This morning’s brief ({})", item.source)
            }
        },
        |line| format!("wiki/inbox.md, line {line}"),
    );
    let context = format!("{origin}\n\n{}\n{}", item.title, item.text);
    // Bound the prefill by bytes while keeping valid Unicode and multiline notes.
    let context = context.trim_end();
    let limit = context.floor_char_boundary(7400);
    let excerpt = &context[..limit];
    let suffix = if limit < context.len() { "\n[…]" } else { "" };
    format!(
        "Help me decide the next step for this triage item. Summarize what’s needed, then ask before editing the notes.\n\n{excerpt}{suffix}"
    )
}

impl Today {
    pub(super) fn replace_worker(&mut self, worker: Option<today::Worker>) {
        self.terminal_focus = None;
        self.pending_decision = None;
        self.decision_error = None;
        if self.editing.take().is_some() {
            self.error = Some("The connection to the notes editor was interrupted.".into());
        }
        self.worker = worker;
    }

    fn open_source(&mut self, item: String, kind: SourceKind, tx: &mut Tx) {
        let (Some(worker), Some(scope)) = (
            &self.worker,
            self.snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.scope.as_ref()),
        ) else {
            return;
        };
        let id = self.source_request.wrapping_add(1);
        match worker.source(id, item.clone(), scope.clone(), kind) {
            Ok(()) => {
                let return_to = tx
                    .focused()
                    .filter(|focus| {
                        tx.by_keys()
                            && (*focus == "today-triage" || triage_row_id(focus) == Some(&item))
                    })
                    .map_or_else(
                        || {
                            let control = match kind {
                                SourceKind::InboxLine => "inbox-line",
                                SourceKind::LinkedNote => "source",
                            };
                            format!("triage/{item}/{control}")
                        },
                        str::to_owned,
                    );
                self.source_request = id;
                self.source = Some(SourceView {
                    item,
                    kind,
                    return_to,
                    result: None,
                });
                self.error = None;
                tx.focus_when_shown("today-source-back", tx.by_keys());
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn close_source(&mut self, tx: &mut Tx) {
        let origin = self.source.take();
        let key = origin
            .filter(|source| self.selected.as_ref() == Some(&source.item))
            .map(|source| source.return_to)
            .or_else(|| self.selected.as_ref().map(|id| format!("triage/{id}")));
        if let Some(key) = &key {
            tx.scroll_into_view_in("today-triage-scroll", key);
        }
        tx.focus_when_shown(key.as_deref().unwrap_or("today-triage"), tx.by_keys());
    }

    fn triage(&self) -> Option<&today::Triage> {
        self.snapshot.as_ref()?.triage.as_ref()
    }

    fn browsing_history(&self) -> bool {
        self.day.as_deref().is_some_and(|day| {
            self.snapshot
                .as_ref()
                .is_none_or(|snapshot| day < snapshot.today.as_str())
        })
    }

    fn visible_items(&self) -> Vec<&Item> {
        let Some(triage) = self.triage() else {
            return Vec::new();
        };
        let skim = if self.show_skim {
            triage.skim.as_slice()
        } else {
            &[]
        };
        triage
            .items
            .iter()
            .chain(&triage.brief)
            .chain(skim)
            .collect()
    }

    fn reveal_selected(&self, tx: &mut Tx) {
        if let Some(id) = &self.selected {
            tx.scroll_into_view_in("today-triage-scroll", format!("triage/{id}"));
        }
    }

    fn focus_selected(&self, tx: &mut Tx) {
        if let Some(id) = &self.selected {
            tx.focus_when_shown(format!("triage/{id}"), true);
            self.reveal_selected(tx);
        } else {
            tx.focus_when_shown("today-triage", true);
        }
    }

    fn action_item(&self, focus: &str) -> Option<String> {
        let id = if focus == "today-triage" {
            self.selected.as_deref()?
        } else {
            triage_row_id(focus)?
        };
        self.visible_items()
            .iter()
            .any(|item| item.id == id)
            .then(|| id.to_owned())
    }

    fn select_next(&mut self, forward: bool, tx: &mut Tx) {
        let Some(triage) = self.triage() else {
            return;
        };
        let mut rows: Vec<_> = self
            .visible_items()
            .into_iter()
            .map(|item| TriageRow::Item(item.id.as_str()))
            .collect();
        if triage.fyi > 0 {
            rows.insert(triage.items.len() + triage.brief.len(), TriageRow::Skim);
        }
        let selected = if tx.focused() == Some(SKIM) {
            Some(TriageRow::Skim)
        } else {
            tx.focused()
                .and_then(triage_row_id)
                .or(self.selected.as_deref())
                .map(TriageRow::Item)
        };
        let current = selected.and_then(|selected| rows.iter().position(|row| *row == selected));
        let index = match (current, forward) {
            (None, true) => 0,
            (None, false) => rows.len().saturating_sub(1),
            (Some(index), true) => (index + 1).min(rows.len().saturating_sub(1)),
            (Some(index), false) => index.saturating_sub(1),
        };
        match rows.get(index) {
            Some(TriageRow::Item(id)) => {
                self.selected = Some((*id).to_owned());
                self.focus_selected(tx);
            }
            Some(TriageRow::Skim) => {
                self.selected = None;
                tx.focus_when_shown(SKIM, true);
            }
            None => self.selected = None,
        }
    }

    fn toggle_skim(&mut self, tx: &mut Tx) {
        if self.triage().is_none_or(|triage| triage.fyi == 0) {
            return;
        }
        self.show_skim = !self.show_skim;
        let selected_was_hidden = self
            .selected
            .as_ref()
            .is_some_and(|id| !self.visible_items().iter().any(|item| &item.id == id));
        if selected_was_hidden || tx.focused() == Some(SKIM) {
            self.selected = None;
            tx.focus_when_shown(SKIM, tx.by_keys());
        }
    }

    fn toggle_history(&mut self, tx: &mut Tx) {
        if self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.triage.as_ref())
            .is_some_and(|triage| !triage.history.is_empty())
        {
            self.show_history = !self.show_history;
            if self.show_history {
                tx.scroll_to_instant("today-triage-scroll", 0.0, 0.0);
            } else {
                self.reveal_selected(tx);
            }
        }
    }

    fn reveal_restored(&mut self, id: String, focus: bool, tx: &mut Tx) {
        if self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.triage.as_ref())
            .is_some_and(|triage| triage.skim.iter().any(|item| item.id == id))
        {
            self.show_skim = true;
        }
        if self.visible_items().iter().any(|item| item.id == id) {
            self.selected = Some(id);
            if focus {
                self.focus_selected(tx);
            } else {
                self.reveal_selected(tx);
            }
        }
    }

    pub(crate) fn set_day(&mut self, day: Option<String>) {
        if self.day != day {
            self.brief_actions_open = false;
            self.day = day;
            self.day_revision = self.day_revision.wrapping_add(1);
        }
    }

    pub(super) fn read(&mut self, day: Option<String>) {
        let Some(worker) = &self.worker else {
            self.error = Some("Connect to the HQ service to open Today.".into());
            return;
        };
        let request = self.request.wrapping_add(1);
        match worker.read(request, day.clone()) {
            Ok(()) => {
                self.request = request;
                self.error = None;
                self.pending = true;
                self.set_day(day);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn change(&mut self, action: Decision, item: String) -> bool {
        let Some(snapshot) = &self.snapshot else {
            return false;
        };
        let Some(scope) = &snapshot.scope else {
            return false;
        };
        let action = if matches!(action, Decision::Done)
            && snapshot.inbox_revision.is_some()
            && item.starts_with('i')
        {
            Decision::DoneGit
        } else {
            action
        };
        let choice = Choice {
            action,
            item,
            day: snapshot.today.clone(),
            date: self.day.clone(),
            scope: scope.clone(),
            inbox_revision: snapshot.inbox_revision.clone(),
        };
        self.submit(choice)
    }

    fn undo(&mut self, token: String, follow_focus: bool, tx: &Tx) {
        if self.change(Decision::Undo, token)
            && follow_focus
            && let Some(pending) = self.pending_decision.as_mut()
        {
            pending.restore_focus = tx.focused().map(str::to_owned);
        }
    }

    fn submit(&mut self, choice: Choice) -> bool {
        let Some(worker) = &self.worker else {
            self.decision_error = Some("Connect to HQ to save the inbox action.".into());
            return false;
        };
        if self.pending || self.pending_decision.is_some() {
            return false;
        }
        let request = self.request.wrapping_add(1);
        let consumes_offer = matches!(choice.action, Decision::Undo)
            && self
                .undo_offer
                .as_ref()
                .is_some_and(|offer| offer.token == choice.item);
        let item = (!matches!(choice.action, Decision::Undo)).then(|| choice.item.clone());
        match worker.change(request, choice) {
            Ok(()) => {
                self.request = request;
                self.decision_error = None;
                self.pending = true;
                self.pending_decision = Some(PendingDecision {
                    request,
                    item,
                    restore_focus: None,
                });
                if consumes_offer {
                    self.undo_offer = None;
                }
                true
            }
            Err(error) => {
                self.decision_error = Some(error.to_string());
                false
            }
        }
    }

    fn adjacent(&self, forward: bool) -> Option<String> {
        let snapshot = self.snapshot.as_ref()?;
        let current = self.day.as_ref().unwrap_or(&snapshot.today);
        if forward {
            snapshot
                .days
                .iter()
                .find(|day| *day > current && *day <= &snapshot.today)
                .cloned()
        } else {
            snapshot
                .days
                .iter()
                .rev()
                .find(|day| *day < current)
                .cloned()
        }
    }

    fn go(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let Some(day) = self.adjacent(forward) else {
            return false;
        };
        let follows = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.today == day);
        self.read((!follows).then_some(day));
        brief_panel::reset(tx);
        true
    }
}

fn heading(title: &str) -> El {
    text(title)
        .font(font(17.0, 650.0))
        .color(color(theme::TEXT))
}

fn panel_heading(s: &State, title: &str, panel: crate::journal::Panel) -> El {
    text(title)
        .font(font(15.5, 650.0))
        .color(crate::ui::heading_color(s, panel))
}

fn section_heading(title: impl Into<String>) -> El {
    label(title).font(font(11.5, 650.0))
}

fn copy(content: &str) -> El {
    text(content)
        .font(font(12.0, 460.0))
        .wrap()
        .color(color(theme::TEXT))
}

fn warning(content: &str) -> El {
    text(content)
        .font(font(12.0, 500.0))
        .wrap()
        .color(color(theme::WORKING))
}
fn scroll(key: &str, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.0)
        .scroll_margin(10.0)
        .child(content)
}
fn surface() -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(6.0)
        .px(12.0)
        .py(8.0)
}

fn can_open(s: &State, reference: &Reference) -> bool {
    if reference.kind == ReferenceKind::Session {
        reference.value.is_some() || (reference.conversation.is_some() && s.hq_worker.is_some())
    } else {
        reference.value.is_some()
            && (reference.kind != ReferenceKind::Pr || s.review.worker.is_some())
    }
}

fn refs(s: &State, key: &str, refs: &[Reference]) -> Option<El> {
    if refs.is_empty() {
        return None;
    }
    let mut links = row().w_full().flex_wrap().gap(4.0).items_center();
    for (index, reference) in refs.iter().enumerate() {
        let title: String = reference.label.chars().take(42).collect();
        if can_open(s, reference) {
            let (kind, tint) = reference_kind(reference);
            let reference = reference.clone();
            let key = format!("{key}/ref/{index}");
            let focus = key.clone();
            links = links.child(
                row()
                    .key(&key)
                    .role("button")
                    .label(format!("{kind} {}", reference.label))
                    .focusable(true)
                    .h(23.0)
                    .px(7.0)
                    .gap(5.0)
                    .center()
                    .radius(4.0)
                    .fill(color(theme::CHROME))
                    .hover(color(theme::SELECTED))
                    .focus_fill(color(theme::SELECTED))
                    .on_press_tx(crate::journal::press(
                        "brief-link",
                        move |s: &mut State, tx: &mut Tx| s.today_ref(&reference, &focus, tx),
                    ))
                    .child(text(kind).font(font(11.0, 650.0)).color(color(tint)))
                    .child(
                        text(&title)
                            .font(font(12.0, 500.0))
                            .color(color(theme::PROSE))
                            .truncate(),
                    ),
            );
        } else {
            links = links.child(label(format!("{title} · unavailable")).font(font(11.0, 500.0)));
        }
    }
    Some(links)
}

/// The label and colour that say what a reference points at, as in "PR #42"
/// or "jira ABC-12".
fn reference_kind(reference: &Reference) -> (&'static str, theme::Role) {
    match (reference.kind, reference.source.as_deref()) {
        (ReferenceKind::Pr, _) => ("PR", theme::ACCENT_TEXT),
        (ReferenceKind::Session, _) => ("chat", theme::IRIS),
        (ReferenceKind::Url, Some("jira")) => ("jira", theme::DONE),
        (ReferenceKind::Url, Some("slack")) => ("slack", theme::WAITING),
        (ReferenceKind::Url, Some("meeting")) => ("cal", theme::WORKING),
        (ReferenceKind::Url, Some("doc")) => ("doc", theme::LINK),
        (ReferenceKind::Url, _) => ("web", theme::INFO),
    }
}

fn source_panel(s: &State, source: &SourceView) -> El {
    let inbox = source.kind == SourceKind::InboxLine;
    let (title, loading) = if inbox {
        ("Inbox context", "Reading the inbox line…")
    } else {
        ("Source note", "Reading source note…")
    };
    let mut body = match &source.result {
        None => label(loading).role("status"),
        Some(Err(error)) => warning(error),
        Some(Ok(note)) => {
            let content = if let Some(context) = &note.inbox {
                inbox_excerpt(context)
            } else {
                copy(&note.markdown)
            };
            col()
                .w_full()
                .gap(10.0)
                .child(label(&note.title).font(font(12.0, 550.0).mono()).wrap())
                .child(content)
        }
    };
    if let Some(error) = &s.today.error {
        body = col().w_full().gap(8.0).child(warning(error)).child(body);
    }
    let edit = s
        .today
        .snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.notes_editor)
        && matches!(source.result, Some(Ok(_)));
    surface()
        .key("today-source")
        .focusable(true)
        .on_key(|s: &mut State, event, tx| {
            if prefix_key(s, event, tx) {
                return true;
            }
            if event.mods == Default::default() && matches!(event.key, Key::PageUp | Key::PageDown)
            {
                tx.scroll_page(
                    "today-source-scroll",
                    if event.key == Key::PageUp { -1 } else { 1 },
                );
                tx.live_only();
                return true;
            }
            if event.key == Key::Escape {
                s.today.close_source(tx);
                true
            } else {
                false
            }
        })
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    heading(title).color(crate::ui::heading_color(s, crate::journal::Panel::Brief)),
                )
                .child(el().grow(1.0))
                .children(edit.then(|| {
                    let item = source.item.clone();
                    let label = if s.today.editing.is_some() {
                        "Opening editor…"
                    } else {
                        "Edit in terminal"
                    };
                    chrome_button("today-source-edit", label, false, move |s, _| {
                        let source = if inbox {
                            EditorSource::Inbox { item: item.clone() }
                        } else {
                            EditorSource::Linked { item: item.clone() }
                        };
                        s.edit_notes(source);
                    })
                    .press_on_return()
                    .disabled(s.today.editing.is_some() || s.today.worker.is_none())
                }))
                .child(
                    chrome_button("today-source-back", "Back to triage", false, |s, tx| {
                        s.today.close_source(tx)
                    })
                    .press_on_return()
                    .shortcut_hint("Escape"),
                ),
        )
        .child(scroll("today-source-scroll", body))
}

fn inbox_line_key(number: u64) -> String {
    format!("today-inbox-context-line/{number}")
}

fn inbox_excerpt(context: &today::InboxContext) -> El {
    col()
        .w_full()
        .gap(3.0)
        .children(context.lines.iter().enumerate().map(|(index, line)| {
            let number = context.first.saturating_add(index as u64);
            let focus = number == context.focus;
            row()
                .key(format!("today-inbox-context-row/{number}"))
                .gap(7.0)
                .w_full()
                .items_start()
                .px(7.0)
                .py(5.0)
                .radius(4.0)
                .fill(color(if focus { theme::SELECTED } else { theme::PANEL }))
                .child(
                    text(number.to_string())
                        .key(inbox_line_key(number))
                        .w(30.0)
                        .font(font(11.0, 550.0).mono())
                        .color(color(if focus {
                            theme::ACCENT_TEXT
                        } else {
                            theme::MUTED
                        })),
                )
                .child(
                    text(line)
                        .key(format!("today-inbox-line-text/{number}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .font(font(11.0, 480.0).mono())
                        .color(color(theme::TEXT))
                        .wrap()
                        .selectable(true),
                )
        }))
}

fn item_metadata(item: &Item, inbox_context: bool) -> String {
    let mut metadata = Vec::new();
    if !item.source.is_empty() {
        metadata.push(format!("From {}", item.source));
    }
    if let Some(raised) = &item.raised {
        metadata.push(format!("Raised {raised}"));
    }
    if let Some(due) = &item.due {
        metadata.push(format!("Due {due}"));
    }
    if let Some(line) = item.line.filter(|_| !inbox_context) {
        metadata.push(format!("Line {line}"));
    }
    metadata.join(" · ")
}

fn triage_item(s: &State, item: &Item) -> El {
    let saving = s
        .today
        .pending_decision
        .as_ref()
        .and_then(|decision| decision.item.as_ref())
        == Some(&item.id);
    let id = item.id.clone();
    let expanded = s.today.selected.as_ref() == Some(&id);
    let compact = rail_width(s) <= 410.0;
    let inbox_context = s
        .today
        .snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.inbox_context);
    let metadata = expanded
        .then(|| item_metadata(item, inbox_context))
        .filter(|metadata| !metadata.is_empty());
    let key = format!("triage/{id}");
    let mut accessible_title = if item.reason.is_empty() {
        item.title.clone()
    } else {
        format!("{}, {}", item.title, item.reason)
    };
    if compact && let Some(metadata) = &metadata {
        accessible_title.push_str(", ");
        accessible_title.push_str(metadata);
    }
    let title = text(&item.title)
        .key(format!("{key}/title"))
        .grow(1.0)
        .min_w(0.0)
        .font(font(12.5, if expanded { 630.0 } else { 510.0 }))
        .color(color(if item.tag == "fyi" && !expanded {
            theme::MUTED
        } else {
            theme::TEXT
        }));
    let mut head = row()
        .w_full()
        .gap(8.0)
        .px(8.0)
        .py(5.0)
        .min_h(27.0)
        .radius(4.0)
        .hover(color(theme::CHROME))
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .role("button")
        .label(accessible_title)
        .expanded(expanded)
        .key(&key)
        .focusable(true)
        .on_press_tx(crate::journal::press(
            "triage-item",
            move |s: &mut State, _| {
                s.today.selected = (s.today.selected.as_ref() != Some(&id)).then(|| id.clone());
            },
        ))
        .child(
            label(&item.tag)
                .w(46.0)
                .font(font(10.5, 570.0).mono())
                .color(color(match item.tag.as_str() {
                    "mine" => theme::ACCENT_TEXT,
                    "waiting" => theme::WORKING,
                    _ => theme::MUTED,
                })),
        )
        .child(if expanded {
            let title = title.wrap();
            if compact && let Some(metadata) = &metadata {
                title.help(metadata)
            } else {
                title
            }
        } else {
            title.truncate().help_when_truncated(&item.title)
        });
    if saving {
        head = head.child(
            label("Saving…")
                .font(font(11.0, 500.0))
                .color(color(theme::WORKING))
                .key(format!("{key}/saving"))
                .role("status"),
        );
    } else if !item.reason.is_empty() {
        head = head.child(
            label(&item.reason)
                .font(font(11.5, 500.0))
                .max_w(112.0)
                .truncate()
                .help_when_truncated(&item.reason)
                .color(color(
                    if item.reason == "Due today" || item.reason.starts_with("Overdue") {
                        theme::ERROR_TEXT
                    } else if item.reason.starts_with("Due") {
                        theme::WORKING
                    } else if item.reason == "New" {
                        theme::DONE
                    } else {
                        theme::MUTED
                    },
                )),
        );
    }
    head = if expanded {
        head.items_start()
    } else {
        head.items_center()
    };
    let mut card = col().w_full().radius(4.0).child(head);
    if expanded {
        card = card.fill(color(theme::CHROME)).child(
            el().pin(Some(0.0), Some(6.0), None, None)
                .size(2.0, 14.0)
                .radius(1.0)
                .fill(color(theme::ACCENT)),
        );
        let mut details = col().w_full().gap(4.0).px(8.0).pb(6.0);
        if !item.text.is_empty() {
            details = details.child(copy(&item.text).color(color(theme::MUTED)).max_lines(4));
        }
        let source_line = item.line.filter(|_| inbox_context).map(|line| {
            let id = item.id.clone();
            chrome_button(
                &format!("{key}/inbox-line"),
                &format!("Line {line}"),
                false,
                move |s, tx| {
                    s.today.open_source(id.clone(), SourceKind::InboxLine, tx);
                },
            )
            .h(22.0)
            .press_on_return()
            .help("Read this line in its original inbox context")
            .disabled(s.today.worker.is_none())
        });
        let mut actions = row().w_full().flex_wrap().gap(5.0);
        let can_commit = s
            .today
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.inbox_revision.is_some());
        let done = if can_commit && item.id.starts_with('i') {
            "Done & commit"
        } else {
            "Done today"
        };
        for (name, title, decision) in [
            ("done", done, Decision::Done),
            ("tomorrow", "Tomorrow", Decision::Tomorrow),
            ("week", "Next Monday", Decision::Week),
        ] {
            let id = item.id.clone();
            let click = move |s: &mut State, _: &mut Tx| {
                s.today.change(decision, id.clone());
            };
            let key = format!("{key}/{name}");
            let action = if matches!(decision, Decision::Done) {
                primary_button(&key, title, click).h(28.0)
            } else {
                chrome_button(&key, title, false, click).press_on_return()
            };
            actions = actions.child(action);
        }
        if can_commit && item.id.starts_with('b') {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/keep"),
                    "Keep in inbox",
                    false,
                    move |s, _| {
                        s.today.change(Decision::Keep, id.clone());
                    },
                )
                .press_on_return()
                .help("Add this brief item to the notes inbox and commit it (Shift-K)."),
            );
        }
        if item.id.starts_with('i') && !item.source.is_empty() {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/source"),
                    "View source",
                    false,
                    move |s, tx| {
                        s.today.open_source(id.clone(), SourceKind::LinkedNote, tx);
                    },
                )
                .press_on_return(),
            );
        }
        if s.today
            .snapshot
            .as_ref()
            .is_some_and(|s| s.notes_cwd.is_some())
        {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/draft-task"),
                    "Draft task…",
                    false,
                    move |s, tx| {
                        s.draft_triage_task(&id, tx);
                    },
                )
                .press_on_return()
                .disabled(s.hq_worker.is_none()),
            );
        }
        let source = if compact {
            actions = actions.children(source_line);
            None
        } else if metadata.is_some() || source_line.is_some() {
            Some(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .children(metadata.map(|metadata| {
                        label(&metadata)
                            .font(font(11.0, 500.0))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .help_when_truncated(metadata)
                    }))
                    .children(source_line),
            )
        } else {
            None
        };
        card = card.child(
            details
                .child(actions)
                .children(update_history(s, item, &key))
                .children(source)
                .children(refs(s, &key, &item.refs)),
        );
    }
    card
}

fn update_history(s: &State, item: &today::Item, key: &str) -> Option<El> {
    let updates = &item.updates;
    let latest = updates.iter().max_by(|a, b| a.date.cmp(&b.date))?;
    let id = item.id.clone();
    let open = s.today.updates_open.as_ref() == Some(&id);
    let toggle = format!("{key}/update-history");
    let title = if open {
        "Hide updates".into()
    } else if updates.len() == 1 {
        "Read update".into()
    } else {
        format!("{} updates", updates.len())
    };
    let control = chrome_button(&toggle, &title, false, move |s, tx| {
        if s.today.selected.as_ref() == Some(&id) {
            s.today.updates_open = (!open).then(|| id.clone());
            let control = format!("triage/{id}/update-history");
            tx.focus_when_shown(&control, tx.by_keys());
            tx.scroll_into_view_in("today-triage-scroll", &control);
        }
    })
    .press_on_return()
    .expanded(open)
    .controls(format!("{key}/updates"))
    .help(if open {
        "Show the latest update"
    } else {
        "Show the full update history"
    })
    .h(24.0)
    .px(6.0);
    let summary = if open {
        row().w_full().child(el().grow(1.0))
    } else {
        update_row(latest, Some(format!("{key}/update-preview")))
    };
    Some(
        col()
            .w_full()
            .gap(3.0)
            .child(summary.items_start().child(control))
            .children(open.then(|| item_updates(key, updates))),
    )
}

fn update_row(update: &today::NoteUpdate, preview: Option<String>) -> El {
    let body = if update.text.is_empty() {
        "(no text)"
    } else {
        &update.text
    };
    let content = copy(body).grow(1.0).min_w(0.0);
    let content = if let Some(key) = preview {
        content.key(key).max_lines(2).help_when_truncated(body)
    } else {
        content
    };
    row()
        .w_full()
        .gap(8.0)
        .child(
            label(&update.date)
                .font(font(10.5, 500.0).mono())
                .w(70.0)
                .truncate(),
        )
        .child(content)
}

fn item_updates(key: &str, updates: &[today::NoteUpdate]) -> El {
    let key = format!("{key}/updates");
    let details = col()
        .w_full()
        .gap(5.0)
        .children(updates.iter().map(|update| update_row(update, None)));
    col()
        .key(&key)
        .label("Inbox update history")
        .w_full()
        .min_h(0.0)
        .max_h(120.0)
        .focusable(true)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_key(move |_: &mut State, event, tx| {
            let amount = match event.key {
                Key::PageUp if plain_key(event) => -1,
                Key::PageDown if plain_key(event) => 1,
                _ => return false,
            };
            tx.scroll_page(&key, amount);
            tx.live_only();
            true
        })
        .child(details)
}

fn plain_key(event: &KeyEvent) -> bool {
    !event.mods.cmd && !event.mods.alt && !event.mods.ctrl && !event.mods.logo
}

fn prefix_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    crate::command_ui::leader::key(s, event, tx, crate::command_ui::leader::Terminal::Main)
}

fn triage_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if prefix_key(s, event, tx) {
        return true;
    }
    if !plain_key(event) {
        return false;
    }
    if event.key == Key::Escape {
        let history = tx
            .focused()
            .and_then(|focus| focus.strip_prefix("triage/")?.split_once('/'))
            .filter(|(id, key)| {
                matches!(*key, "updates" | "update-history")
                    && s.today.updates_open.as_deref() == Some(*id)
            });
        if let Some((id, _)) = history {
            if !tx.key_repeat() {
                let toggle = format!("triage/{id}/update-history");
                s.today.updates_open = None;
                tx.focus_when_shown(&toggle, true);
                tx.scroll_into_view_in("today-triage-scroll", &toggle);
            }
        } else if !tx.key_repeat() {
            tx.focus("terminal", false);
        }
        return true;
    }
    if event.key == Key::Enter && tx.focused() == Some(SKIM) {
        if !tx.key_repeat() {
            s.today.toggle_skim(tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && let Some(focus) = tx.focused()
        && let Some((item, index)) = triage_reference(focus)
        && s.today.selected.as_deref() == Some(item)
        && let Some(reference) = s
            .today
            .visible_items()
            .into_iter()
            .find(|row| row.id == item)
            .and_then(|row| row.refs.get(index))
            .filter(|reference| can_open(s, reference))
    {
        if !tx.key_repeat() {
            let focus = focus.to_owned();
            s.today_ref(&reference.clone(), &focus, tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && let Some(focus) = tx.focused()
        && let Some(item) = s
            .today
            .action_item(focus)
            .filter(|item| item.starts_with('i'))
        && (focus == "today-triage" || focus.strip_prefix("triage/") == Some(item.as_str()))
    {
        if tx.key_repeat() {
            return true;
        }
        s.today.selected = Some(item.clone());
        return s.edit_notes(EditorSource::Inbox { item });
    }
    let letter = match &event.key {
        Key::Up => "k",
        Key::Down => "j",
        Key::Text(letter) if event.mods.shift && letter.eq_ignore_ascii_case("k") => "K",
        Key::Text(letter) if event.mods.shift && letter.eq_ignore_ascii_case("s") => "S",
        Key::Text(letter) => letter.as_str(),
        _ => return false,
    };
    if tx.key_repeat() && matches!(letter, "d" | "s" | "S" | "t" | "w" | "u" | "K" | "f" | "r") {
        return true;
    }
    let focus = tx.focused().unwrap_or_default();
    let item_focused = focus == "today-triage" || triage_row_id(focus).is_some();
    match letter {
        "j" | "k" => s.today.select_next(letter == "j", tx),
        "f" => s.today.toggle_skim(tx),
        "r" => s.today.toggle_history(tx),
        "a" if item_focused => {
            if let Some(id) = s.today.action_item(focus) {
                s.today.selected = Some(id.clone());
                s.draft_triage_task(&id, tx);
            }
        }
        "e" if item_focused => {
            if let Some(id) = s.today.action_item(focus).filter(|id| id.starts_with('i'))
                && s.today
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.inbox_context)
            {
                s.today.selected = Some(id.clone());
                s.today.open_source(id, SourceKind::InboxLine, tx);
            }
        }
        "u" if tx.focused() != Some(SKIM) => {
            let undo = s
                .today
                .snapshot
                .as_ref()
                .and_then(|s| s.triage.as_ref())
                .and_then(|triage| triage.undo.as_ref());
            if let Some(undo) = undo {
                s.today.undo(undo.token.clone(), item_focused, tx);
            }
        }
        "K" if item_focused
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.inbox_revision.is_some()) =>
        {
            if let Some(id) = s.today.action_item(focus).filter(|id| id.starts_with('b')) {
                s.today.selected = Some(id.clone());
                s.today.change(Decision::Keep, id);
            }
        }
        "d" | "s" | "S" | "t" | "w" if item_focused => {
            if let Some(id) = s.today.action_item(focus) {
                let action = match letter {
                    "d" => Decision::Done,
                    "s" | "t" => Decision::Tomorrow,
                    _ => Decision::Week,
                };
                s.today.selected = Some(id.clone());
                s.today.change(action, id);
            }
        }
        _ => return false,
    }
    true
}

fn triage_footer(s: &State) -> Option<El> {
    let today = &s.today;
    let selected = today.selected.as_deref().unwrap_or_default();
    let (keys, caption): (&str, &[(&str, &str)]) = match today.snapshot.as_ref() {
        Some(snapshot) if snapshot.notes_editor && selected.starts_with('i') => (
            "↑↓ Items  ·  D Done  ·  ↵ Edit  ·  S Tomorrow  ·  ⇧S Next Monday  ·  Esc Terminal",
            &[("↑↓", ""), ("D", "Done"), ("↵", "Edit"), ("S/⇧S", "Snooze")],
        ),
        Some(snapshot) if snapshot.inbox_revision.is_some() && selected.starts_with('b') => (
            "↑↓ Items  ·  D Done  ·  S Tomorrow  ·  ⇧S Next Monday  ·  ⇧K Keep  ·  Esc Terminal",
            &[
                ("↑↓", ""),
                ("D", "Done"),
                ("S/⇧S", "Snooze"),
                ("⇧K", "Keep"),
            ],
        ),
        _ => (
            "↑↓ Items  ·  D Done  ·  S Tomorrow  ·  ⇧S Next Monday  ·  Esc Terminal",
            &[("↑↓", ""), ("D", "Done"), ("S/⇧S", "Snooze")],
        ),
    };
    let hints = if s.heading_focus == Some(crate::journal::Panel::Triage) {
        crate::ui::key_hints(s, "today-key-hints", caption, "Focus the terminal")
            .map(|hint| hint.help(keys))
    } else {
        None
    };
    let Some((snapshot, triage)) = s
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref().map(|triage| (snapshot, triage)))
    else {
        return hints;
    };
    if triage.handled == 0 && triage.fyi == 0 && snapshot.inbox_receipt.is_none() {
        return hints;
    }
    let mut controls = row().flex_wrap().gap(5.0).items_center().justify_end();
    if !triage.history.is_empty() {
        let caption = if s.today.show_history {
            "Hide recent actions".to_owned()
        } else {
            format!("{} handled today", triage.handled)
        };
        controls = controls.child(
            chrome_button("today-history", &caption, false, |s, tx| {
                s.today.toggle_history(tx)
            })
            .press_on_return()
            .expanded(s.today.show_history)
            .help("Show recent triage actions and undo individual decisions")
            .h(25.0),
        );
    } else if triage.handled > 0 {
        controls = controls.child(label(format!("{} handled today", triage.handled)));
    }
    if let Some(undo) = &triage.undo
        && !s.today.show_history
    {
        let token = undo.token.clone();
        controls = controls.child(
            chrome_button("today-undo", "Undo", false, move |s, tx| {
                s.today.undo(token.clone(), tx.by_keys(), tx);
            })
            .press_on_return()
            .label(format!("Undo {}", undo.title))
            .h(25.0),
        );
    }
    if let Some(receipt) = &snapshot.inbox_receipt {
        let message = match receipt.action.as_str() {
            "keep" => "Kept in inbox",
            "undo" => "Inbox change undone",
            _ => "Inbox committed",
        };
        controls = controls.child(
            label(message)
                .key("today-inbox-commit")
                .color(color(theme::DONE))
                .help(format!("Commit {}", receipt.commit)),
        );
    }
    if triage.fyi > 0 {
        let (indicator, action) = if s.today.show_skim {
            ("▾", "Hide")
        } else {
            ("▸", "Show")
        };
        let caption = format!("{indicator} {} FYI", triage.fyi);
        controls = controls.child(
            chrome_button(SKIM, &caption, false, |s, tx| s.today.toggle_skim(tx))
                .label(format!("{action} {} informational items", triage.fyi))
                .help("Show or hide Skim (F from a triage row)")
                .expanded(s.today.show_skim)
                .h(25.0),
        );
    }
    Some(
        row()
            .key("today-triage-footer")
            .w_full()
            .flex_wrap()
            .gap(7.0)
            .items_center()
            .justify_end()
            .children(hints.map(|hint| hint.grow(1.0)))
            .child(controls),
    )
}

fn recent_actions(history: &[today::HistoryEntry]) -> El {
    let mut content = col()
        .key("today-recent-actions")
        .w_full()
        .gap(6.0)
        .child(section_heading("Recent actions"));
    for entry in history {
        let key = format!("today-history/{}", entry.item);
        let detail = if let Some(oid) = &entry.commit {
            let action = if entry.item.starts_with('b') {
                "Kept in inbox"
            } else {
                "Inbox committed"
            };
            format!("{action} · {}", oid.get(..8).unwrap_or(oid))
        } else {
            entry.snooze_until.as_ref().map_or_else(
                || "Done today".to_owned(),
                |date| format!("Snoozed until {date}"),
            )
        };
        let mut line = row()
            .w_full()
            .gap(8.0)
            .items_center()
            .padding(8.0)
            .radius(5.0)
            .fill(color(theme::CHROME))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(copy(&entry.title))
                    .child(label(detail).wrap()),
            );
        if let Some(token) = &entry.undo_token {
            let token = token.clone();
            line = line.child(
                chrome_button(&key, "Undo", false, move |s, tx| {
                    s.today.undo(token.clone(), tx.by_keys(), tx);
                })
                .press_on_return()
                .label(format!("Undo {}", entry.title))
                .h(27.0),
            );
        }
        content = content.child(line);
    }
    content
}

fn triage(s: &State) -> El {
    let mut header = row()
        .w_full()
        .min_h(28.0)
        .gap(8.0)
        .items_center()
        .child(panel_heading(
            s,
            if s.today.browsing_history() {
                "Triage today"
            } else {
                "Triage"
            },
            crate::journal::Panel::Triage,
        ));
    let mut content = col().w_full().gap(2.0).py(3.0);
    if let Some(triage) = s
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref())
    {
        let count = triage.items.len() + triage.brief.len();
        let summary = (triage.more > 0).then(|| format!("{} more open", triage.more));
        header = header
            .child(label(format!("{count} to look at")).font(font(11.5, 560.0)))
            .child(el().grow(1.0))
            .children(summary.map(|caption| {
                label(caption)
                    .font(font(11.0, 500.0))
                    .min_w(0.0)
                    .shrink()
                    .truncate()
            }));
        if let Some(issue) = &triage.issue {
            content = content.child(warning(issue));
        }
        if let Some(issue) = s
            .today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.inbox_write_issue.as_ref())
        {
            content = content.child(warning(issue));
        }
        if s.today.show_history && !triage.history.is_empty() {
            content = content.child(recent_actions(&triage.history));
        }
        if count == 0 && triage.issue.is_none() {
            content = content.child(copy(if triage.had_items {
                "All done for today."
            } else {
                "Nothing needs a look today."
            }));
        }
        for item in &triage.items {
            content = content.child(triage_item(s, item));
        }
        if !triage.brief.is_empty() {
            content = content.child(
                section_heading(format!("From the brief · {}", triage.brief.len()))
                    .px(8.0)
                    .pt(9.0)
                    .pb(4.0),
            );
            for item in &triage.brief {
                content = content.child(triage_item(s, item));
            }
        }
        if s.today.show_skim && triage.fyi > 0 {
            content = content.child(section_heading("Skim").px(8.0).pt(9.0).pb(4.0));
            for item in &triage.skim {
                content = content.child(triage_item(s, item));
            }
            if triage.fyi > triage.skim.len() {
                content = content.child(label(format!(
                    "{} more in the notes inbox",
                    triage.fyi - triage.skim.len()
                )));
            }
        }
    } else if s.today.pending {
        content = content.child(label("Reading the inbox…"));
    }
    surface()
        .key("today-triage")
        .focusable(true)
        .on_key(triage_key)
        .child(header)
        .child(crate::ui::divider())
        .children(s.today.decision_error.as_ref().map(|error| {
            warning(error)
                .key("today-triage-error")
                .role("status")
                .w_full()
                .max_lines(3)
                .help_when_truncated(error)
        }))
        .child(scroll("today-triage-scroll", content))
        .children(triage_footer(s))
}

fn rail_width(s: &State) -> f32 {
    s.today.rail.size(s.command.today_rail_width(), LIMITS)
}

pub(crate) fn terminal_width(s: &State) -> f32 {
    let available = s
        .today
        .rail
        .viewport()
        .unwrap_or(1360)
        .saturating_sub(pane_resize::DIVIDER_THICKNESS);
    (f32::from(available) - rail_width(s)).max(0.0)
}

fn resize_handle() -> El {
    pane_resize::gutter(
        "resize-today-rail",
        "Resize Today reading pane",
        LIMITS.edge,
    )
    .on_drag(|s: &mut State, gesture, tx| {
        let saved = s.command.today_rail_width();
        if let Some(width) = s.today.rail.drag(saved, LIMITS, gesture, tx) {
            CommandView::save_today_rail_width(s, width);
        }
    })
    .on_key(|s: &mut State, event, tx| {
        let saved = s.command.today_rail_width();
        let Some(width) = s.today.rail.keyboard(saved, LIMITS, event) else {
            return false;
        };
        CommandView::save_today_rail_width(s, width);
        tx.instant();
        true
    })
}

fn triage_limits(s: &State) -> Limits {
    let available = s
        .today
        .triage_size
        .viewport()
        .unwrap_or(760)
        .saturating_sub(pane_resize::DIVIDER_THICKNESS);
    let default = available
        .div_ceil(2)
        .max(TRIAGE_DEFAULT_ROOM.min(available.saturating_sub(BRIEF_MIN_HEIGHT)));
    Limits {
        edge: Edge::Top,
        default,
        min: TRIAGE_MIN_HEIGHT,
        max: u16::MAX,
        content_min: BRIEF_MIN_HEIGHT,
    }
}

fn triage_height(s: &State) -> f32 {
    let limits = triage_limits(s);
    s.today.triage_size.size(
        s.command.today_triage_height().unwrap_or(limits.default),
        limits,
    )
}

fn triage_divider() -> El {
    pane_resize::gutter("resize-today-triage", "Resize Brief and Triage", Edge::Top)
        .on_drag(|s: &mut State, gesture, tx| {
            let limits = triage_limits(s);
            let saved = s.command.today_triage_height().unwrap_or(limits.default);
            if let Some(height) = s.today.triage_size.drag(saved, limits, gesture, tx) {
                CommandView::save_today_triage_height(
                    s,
                    (height != limits.default).then_some(height),
                );
            }
        })
        .on_key(|s: &mut State, event, tx| {
            let limits = triage_limits(s);
            let saved = s.command.today_triage_height().unwrap_or(limits.default);
            let Some(height) = s.today.triage_size.keyboard(saved, limits, event) else {
                return false;
            };
            CommandView::save_today_triage_height(s, (height != limits.default).then_some(height));
            tx.instant();
            true
        })
}

pub(super) fn view(s: &State, terminal: El) -> El {
    row()
        .key("today-workspace")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_layout_tx(|s: &mut State, [_, _, width, height], tx| {
            let width_changed = s.today.rail.layout(width);
            let height_changed = s.today.triage_size.layout(height);
            if !width_changed && !height_changed {
                tx.live_only();
            }
        })
        .child(
            col()
                .key("today-rail")
                .w(rail_width(s))
                .h_full()
                .min_h(0.0)
                .child(crate::ui::workspace_pane(
                    brief_panel::view(s)
                        .min_h(f32::from(BRIEF_MIN_HEIGHT))
                        .fill(color(theme::PANEL))
                        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
                ))
                .child(triage_divider())
                .child(crate::ui::workspace_pane(
                    col()
                        .w_full()
                        .h(triage_height(s))
                        .child(triage(s))
                        .padding(1.0)
                        .fill(color(theme::PANEL))
                        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
                )),
        )
        .child(resize_handle())
        .child(terminal)
}

pub(super) mod proof;

mod standup;

mod brief_panel;
pub(crate) use brief_panel::{BriefAction, actions_menu as brief_actions_menu};

pub(crate) fn take_menu_focus_trigger(s: &mut State) -> Option<&'static str> {
    std::mem::take(&mut s.today.brief_actions_open).then_some(brief_panel::ACTIONS)
}

mod brief_prose;
mod decision_toast;
pub(crate) use decision_toast::{card as undo_toast, dismiss as dismiss_undo_toast};
