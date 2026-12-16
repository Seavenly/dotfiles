//! Native Today panels sharing the active Rex terminal with Command.
use crate::{
    State,
    command_ui::{CommandView, navigation::FocusOrigin},
    pane_resize::{self, Edge, Limits, PaneSize},
    theme,
    ui::{
        chrome_button, color,
        controls::{pane_tab, target_size},
        font, label, terminal_for,
    },
};
use collie::{
    backend::Target,
    today::{
        self, Choice, Decision, EditorRequest, EditorSource, Item, Reference, ReferenceKind,
        SourceKind,
    },
};
use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text};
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
const LANDSCAPE_PANE_MIN_WIDTH: f32 = 260.0;
const LANDSCAPE_MAX_HEIGHT: f32 = 430.0;
// Below this height there is too little room for both reading panes and the compact headers.
const COMPACT_SPLIT_MIN_HEIGHT: f32 = 430.0;
const SKIM: &str = "today-skim";

#[derive(PartialEq, Eq)]
enum TriageRow<'a> {
    Item(&'a str),
    Skim,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadingPane {
    #[default]
    Brief,
    Triage,
}

impl ReadingPane {
    pub(super) fn focus_key(self, today: &Today) -> &'static str {
        match self {
            Self::Brief if today.source.is_some() => "today-source-back",
            Self::Brief => "today-brief",
            Self::Triage => "today-triage",
        }
    }

    fn track_focus(self, pane: El) -> El {
        pane.on_focus_within_change(move |s: &mut State, focused, tx| {
            if focused && s.today.reading_pane != self {
                s.today.reading_pane = self;
            } else {
                tx.live_only();
            }
        })
    }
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
    engineering: engineering::Reader,
    brief_actions_open: bool,
    choosing_brief: bool,
    pending_decision: Option<PendingDecision>,
    decision_error: Option<String>,
    rail: PaneSize,
    triage_size: PaneSize,
    pub(super) reading_pane: ReadingPane,
    request: u64,
    selected: Option<String>,
    updates_open: Option<String>,
    more_open: Option<String>,
    show_skim: bool,
    show_history: bool,
    triage_hint: triage_panel::HintFocus,
    keyboard_driven: bool,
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
    key.starts_with("engineering/")
        || key.starts_with("brief/")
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryFocus {
    Toggle,
    Undo,
}

impl HistoryFocus {
    fn at(focus: &str) -> Option<Self> {
        if focus == "today-history" {
            Some(Self::Toggle)
        } else if focus.starts_with("today-history/") {
            Some(Self::Undo)
        } else {
            None
        }
    }
}

pub(crate) fn history_focus(key: &str) -> bool {
    HistoryFocus::at(key).is_some()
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
        self.today.reading_pane = ReadingPane::Brief;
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
        self.compact_today_terminal = false;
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
            self.today.reading_pane = ReadingPane::Triage;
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
        let pane = if self.compact_layout { self.today.reading_pane } else { ReadingPane::Brief };
        pane.focus_key(&self.today)
    }

    pub(crate) fn focus_today_pane(&mut self, tx: &mut Tx) {
        self.compact_today_terminal = false;
        let in_triage = tx.focused().is_some_and(|key| key == "compact-today-triage" || triage_focus(key));
        self.today.reading_pane = if in_triage { ReadingPane::Brief } else { ReadingPane::Triage };
        tx.focus_when_shown(self.today.reading_pane.focus_key(&self.today), false);
    }

    pub(crate) fn cycle_today_focus(&mut self, tx: &mut Tx) {
        if self.snapshot.frame.is_some()
            && tx.focused().is_some_and(|key| key == "compact-today-brief" || brief_focus(key))
        {
            self.compact_today_terminal = true;
            tx.focus_when_shown("terminal", false);
        } else {
            self.focus_today_pane(tx);
        }
    }

    pub(super) fn back_in_today(&mut self, tx: &mut Tx) -> bool {
        if self.compact_layout && self.compact_today_terminal {
            self.compact_today_terminal = false;
            tx.focus_when_shown(self.today.reading_pane.focus_key(&self.today), false);
            return true;
        }
        if self.today.source.is_some() {
            self.today.close_source(tx, self.compact_layout);
            return true;
        }
        if self.today.engineering.open && self.today.reading_pane == ReadingPane::Brief {
            engineering::close(self, tx);
            return true;
        }
        self.today.close_more(tx)
    }

    pub(super) fn hide_today(&mut self) {
        self.terminal_drag = None;
        self.today.open = false;
        self.today.engineering = Default::default();
        self.today.more_open = None;
        self.today.brief_actions_open = false;
        self.today.choosing_brief = false;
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
        if self.today.open && !self.compact_layout {
            if tx.focus_within("workspace-terminal-pane") {
                self.compact_today_terminal = true;
            } else if tx.focus_within("today-rail") {
                self.compact_today_terminal = false;
            }
        }
        let mut changed = decision_toast::expire(self, tx) | engineering::poll(self, tx);
        if self.today.open && self.compact_layout {
            let keyboard = tx.focus_visible();
            changed |= std::mem::replace(&mut self.today.keyboard_driven, keyboard) != keyboard;
        }
        let hint = tx
            .focused()
            .filter(|_| self.heading_focus == Some(crate::journal::Panel::Triage))
            .map_or_else(triage_panel::HintFocus::default, |key| {
                triage_panel::HintFocus::at(&self.today, key)
            });
        changed |= std::mem::replace(&mut self.today.triage_hint, hint) != hint;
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
                        self.today.more_open = None;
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
                        if focus_follows_selection && tx.focus_visible() {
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
        let primary = crate::servers::primary(self);
        let anchor = self
            .snapshot
            .selected
            .as_ref()
            .filter(|target| collie::server_id::server_of(&target.session) == primary)
            .filter(|target| self.working_directory(target).is_some_and(is_notes))
            .cloned()
            .or_else(|| {
                self.snapshot
                    .sessions
                    .iter()
                    .filter(|space| collie::server_id::server_of(&space.session_id) == primary)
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
        self.compact_today_terminal = true;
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
        let primary = crate::servers::primary(self);
        let local = mapped.and_then(|id| self.tracked_agent(&collie::server_id::qualify(primary, id)));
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
            self.snapshot.selected.clone().filter(|target| collie::server_id::server_of(&target.session) == primary),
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
                    (collie::server_id::server_of(&space.session_id) == crate::servers::primary(self)
                        && space.label.eq_ignore_ascii_case("notes")
                        && space.blocks.iter().any(|block| block.cwd == cwd))
                    .then(|| space.session_id.clone())
                })
            });
        let title: String = item.title.chars().take(60).collect();
        let prompt = triage_prompt(item);
        let cwd = cwd.to_owned();
        self.begin_launch_from(None, tx);
        self.launch.server = crate::servers::primary(self).to_owned();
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
        self.engineering = Default::default();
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
                self.reading_pane = ReadingPane::Brief;
                self.error = None;
                tx.focus_when_shown("today-source-back", tx.by_keys());
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn close_source(&mut self, tx: &mut Tx, compact: bool) {
        let origin = self.source.take();
        self.reading_pane = ReadingPane::Triage;
        let key = origin
            .filter(|source| self.selected.as_ref() == Some(&source.item))
            .map(|source| source.return_to)
            .or_else(|| self.selected.as_ref().map(|id| format!("triage/{id}")));
        if let Some(key) = &key {
            // A source can open in a docked pane and return after folding the phone.
            if compact && (key.ends_with("/source") || key.ends_with("/inbox-line")) {
                self.more_open = self.selected.clone();
            }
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

    fn item_at_focus<'a>(&'a self, focus: &'a str) -> Option<&'a str> {
        if focus == "today-triage" {
            self.selected.as_deref()
        } else {
            triage_row_id(focus)
        }
    }

    fn action_item(&self, focus: &str) -> Option<String> {
        let id = self.item_at_focus(focus)?;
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

    pub(crate) fn recent_actions_open(&self) -> bool {
        self.show_history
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
            self.choosing_brief = false;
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
        .font(crate::ui::type_scale::heading())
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
    crate::ui::controls::Feedback::Warning.text(content).wrap()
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
// On a cover display a 44pt header also holds the touch targets. Trade
// padding for that extra height so all three reading panes start together.
fn surface(compact: bool) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(if compact { 1.0 } else { 6.0 })
        .px(12.0)
        .pt(if compact { 2.0 } else { 8.0 })
        .pb(8.0)
}

fn can_open(s: &State, reference: &Reference) -> bool {
    if reference.kind == ReferenceKind::Session {
        reference.value.is_some() || (reference.conversation.is_some() && s.hq_worker.is_some())
    } else {
        reference.value.is_some()
            && (reference.kind != ReferenceKind::Pr || s.review.worker.is_some())
    }
}

fn refs(s: &State, key: &str, refs: &[Reference], touch: bool) -> Option<El> {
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
                    .h(target_size(touch, 23.0))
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
                    .child(text(kind).font(crate::ui::type_scale::caption()).color(color(tint)))
                    .child(
                        text(&title)
                            .font(crate::ui::type_scale::control())
                            .color(color(theme::PROSE))
                            .truncate(),
                    ),
            );
        } else {
            links = links.child(label(format!("{title} · unavailable")).font(crate::ui::type_scale::metadata()));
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

fn source_panel(s: &State, source: &SourceView, touch: bool, width: f32) -> El {
    // Keep both actions beside the title above the IME. Long captions can
    // otherwise wrap onto three lines and consume the entire reading area.
    let condensed = touch && width < 380.0;
    let inbox = source.kind == SourceKind::InboxLine;
    let (title, loading) = if inbox {
        ("Inbox context", "Reading the inbox line…")
    } else {
        ("Source note", "Reading source note…")
    };
    let mut body = match &source.result {
        None => crate::ui::controls::Feedback::Loading.row(loading),
        Some(Err(error)) => crate::ui::controls::Feedback::Error.row(error),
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
    surface(s.compact_layout)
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
                s.today.close_source(tx, s.compact_layout);
                true
            } else {
                false
            }
        })
        .child(
            row()
                .w_full()
                .gap(if condensed { 4.0 } else { 8.0 })
                .items_center()
                .child(
                    heading(if touch && width < 248.0 {
                        if inbox { "Inbox" } else { "Note" }
                    } else {
                        title
                    })
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .label(title)
                    .color(crate::ui::heading_color(s, crate::journal::Panel::Brief)),
                )
                .children(edit.then(|| {
                    let item = source.item.clone();
                    let label = if s.today.editing.is_some() {
                        "Opening editor…"
                    } else {
                        "Edit in terminal"
                    };
                    chrome_button(
                        "today-source-edit",
                        if condensed { "Edit" } else { label },
                        false,
                        move |s, _| {
                            let source = if inbox {
                                EditorSource::Inbox { item: item.clone() }
                            } else {
                                EditorSource::Linked { item: item.clone() }
                            };
                            s.edit_notes(source);
                        },
                    )
                    .label(label)
                    .help(label)
                    .min_w(target_size(touch, 0.0))
                    .h(target_size(touch, 28.0))
                    .disabled(s.today.editing.is_some() || s.today.worker.is_none())
                }))
                .child(
                    chrome_button(
                        "today-source-back",
                        if condensed { "Back" } else { "Back to triage" },
                        false,
                        |s, tx| s.today.close_source(tx, s.compact_layout),
                    )
                    .label("Back to triage")
                    .help("Back to triage")
                    .min_w(target_size(touch, 0.0))
                    .h(target_size(touch, 28.0))
                    .shortcut_hint("Escape"),
                ),
        )
        .children(s.compact_layout.then(crate::ui::divider))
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

fn plain_key(event: &KeyEvent) -> bool {
    !event.mods.cmd && !event.mods.alt && !event.mods.ctrl && !event.mods.logo
}

fn prefix_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    crate::command_ui::leader::key(s, event, tx, crate::command_ui::leader::Terminal::Main)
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

fn open_mobile_pane(s: &mut State, reading: Option<ReadingPane>, tx: &mut Tx) {
    crate::ui::Drawer::dismiss_sidebar(s);
    s.compact_today_terminal = reading.is_none();
    if let Some(pane) = reading {
        s.today.reading_pane = pane;
        tx.focus_when_shown(pane.focus_key(&s.today), tx.by_keys());
        if pane == ReadingPane::Triage {
            s.today.reveal_selected(tx);
        }
    } else {
        tx.focus_when_shown("terminal", tx.by_keys());
    }
}

fn mobile_pane(s: &State, key: &str, caption: &str, pane: Option<ReadingPane>) -> El {
    let selected = (!s.compact_today_terminal).then_some(s.today.reading_pane);
    pane_tab(key, caption, pane == selected, move |s, tx| {
        open_mobile_pane(s, pane, tx)
    })
}

// Use the existing toolbar height on the cover display. Keep each target
// fixed as the triage count changes or a confirmation arrives.
pub(super) fn mobile_tabs(s: &State, width: f32) -> El {
    const BRIEF: &str = "today-cover-brief";
    const TRIAGE: &str = "today-cover-triage";
    const TERMINAL: &str = "today-cover-terminal";
    // On a 360pt phone, keep the direct terminal tab by giving the
    // count to the accessible label and the Triage heading.
    let terminal = width >= 360.0;
    let show_count = width >= 320.0 && (!terminal || width >= 390.0);
    let terminal_width = if show_count { 66.0 } else { 58.0 };
    let mut keys = vec![BRIEF, TRIAGE];
    if terminal {
        keys.push(TERMINAL);
    }
    let count = s
        .today
        .triage()
        .map(|triage| triage.items.len() + triage.brief.len());
    let caption = count
        .filter(|&n| n > 0 && show_count)
        .map_or_else(|| "Triage".to_owned(), |n| format!("Triage {n}"));
    let triage_width = if show_count { 66.0 } else { 46.0 };
    crate::ui::compact_pane_tabs("today-cover-tabs", "Today panes", keys, false)
        .px(0.0)
        .gap(2.0)
        .w(46.0 + triage_width + if terminal { 2.0 + terminal_width } else { 0.0 })
        .child(
            mobile_pane(s, BRIEF, "Brief", Some(ReadingPane::Brief))
                .px(2.0)
                .w(44.0),
        )
        .child(
            mobile_pane(s, TRIAGE, &caption, Some(ReadingPane::Triage))
                .px(2.0)
                .w(triage_width)
                .label(count.map_or_else(
                    || "Triage".to_owned(),
                    |n| format!("Triage, {n} to look at"),
                )),
        )
        .children(terminal.then(|| {
            mobile_pane(s, TERMINAL, "Terminal", None)
                .px(2.0)
                .w(terminal_width)
        }))
}

pub(super) fn mobile_sidebar(s: &State) -> El {
    crate::ui::compact_pane_tabs(
        "mobile-today-sidebar",
        "Today panes",
        vec![
            "compact-today-brief",
            "compact-today-triage",
            "compact-today-terminal",
        ],
        true,
    )
    .w_full()
    .padding(8.0)
    .gap(4.0)
    .child(mobile_pane(s, "compact-today-brief", "Brief", Some(ReadingPane::Brief)).w_full())
    .child(
        mobile_pane(
            s,
            "compact-today-triage",
            "Triage",
            Some(ReadingPane::Triage),
        )
        .w_full(),
    )
    .child(mobile_pane(s, "compact-today-terminal", "Terminal", None).w_full())
}

pub(super) fn view(
    s: &State,
    terminal: impl FnOnce() -> El,
    touch_layout: bool,
    touch_controls: bool,
    short_landscape: bool,
    (width, height): (f32, f32),
    mobile_navigation: bool,
) -> El {
    let short_landscape = short_landscape && !mobile_navigation;
    let workspace = row()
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
        });
    let gap = f32::from(pane_resize::DIVIDER_THICKNESS);
    let sideways = touch_layout && !mobile_navigation && !s.today.engineering.open
        && !short_landscape
        && width >= 2.0 * LANDSCAPE_PANE_MIN_WIDTH + gap
        && height <= LANDSCAPE_MAX_HEIGHT;
    let single_reading = touch_layout && !sideways
        && (s.today.engineering.open || mobile_navigation || height < COMPACT_SPLIT_MIN_HEIGHT);
    // Avoid constructing offscreen panes on every keystroke or terminal frame.
    let rail = || {
        let rail_width = if short_landscape {
            width - crate::ui::COMPACT_PANE_NAV_WIDTH
        } else if touch_layout {
            width
        } else {
            rail_width(s)
        };
        let pane_width = if sideways {
            (rail_width - gap) * 0.5
        } else {
            rail_width
        };
        // On the cover display, reserve footer space for keyboard hints only
        // while the keyboard is driving focus. Touch actions remain available.
        let show_hints = !mobile_navigation || s.today.keyboard_driven;
        let brief = || ReadingPane::Brief.track_focus(crate::ui::workspace_pane(
            brief_panel::view(s, pane_width, touch_controls, show_hints)
                .fill(color(theme::PANEL))
                .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
        ));
        // The saved split still reflects the previous frame while the keyboard opens.
        let scroll_footer = if single_reading || sideways {
            height <= crate::ui::SHORT_WORKSPACE_HEIGHT
        } else {
            triage_height(s) < 210.0
        };
        let triage = || ReadingPane::Triage.track_focus(crate::ui::workspace_pane(
            col()
                .key("today-triage-pane")
                .min_w(0.0)
                .min_h(0.0)
                .child(triage_panel::view(s, pane_width, touch_controls, scroll_footer, show_hints))
                .padding(1.0)
                .fill(color(theme::PANEL))
                .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
        ));
        if sideways {
            row()
                .gap(gap)
                .child(brief().w(0.0).grow(1.0).h_full())
                .child(triage().w(0.0).grow(1.0).h_full())
        } else if single_reading {
            let pane = match s.today.reading_pane {
                ReadingPane::Brief => brief(),
                ReadingPane::Triage => triage(),
            };
            col().child(pane.w_full().grow(1.0).min_h(0.0))
        } else {
            col()
                .child(brief().min_h(f32::from(BRIEF_MIN_HEIGHT)))
                .child(triage_divider())
                .child(triage().w_full().h(triage_height(s)))
        }
        .key("today-rail")
        .w(rail_width)
        .h_full()
        .min_h(0.0)
    };
    if mobile_navigation {
        let pane = if s.compact_today_terminal { terminal() } else { rail() };
        return workspace.child(pane.w_full().grow(1.0));
    }
    if touch_layout {
        let showing_terminal = s.compact_today_terminal;
        let showing_brief = !showing_terminal
            && (!single_reading || s.today.reading_pane == ReadingPane::Brief);
        let mut keys = vec!["compact-today-brief"];
        keys.extend(single_reading.then_some("compact-today-triage"));
        keys.push("compact-today-terminal");
        let controls = crate::ui::compact_pane_tabs(
            "compact-today-tabs",
            "Today panes",
            keys,
            short_landscape,
        )
            .child(
                pane_tab(
                    "compact-today-brief",
                    "Brief",
                    showing_brief,
                    |s, _| {
                        s.compact_today_terminal = false;
                        s.today.reading_pane = ReadingPane::Brief;
                    },
                ),
            )
            .children(single_reading.then(|| {
                let selected = !showing_terminal && s.today.reading_pane == ReadingPane::Triage;
                pane_tab("compact-today-triage", "Triage", selected, |s, _| {
                    s.compact_today_terminal = false;
                    s.today.reading_pane = ReadingPane::Triage;
                })
            }))
            .child(
                pane_tab(
                    "compact-today-terminal",
                    "Terminal",
                    showing_terminal,
                    |s, tx| {
                        s.compact_today_terminal = true;
                        tx.focus_when_shown("terminal", false);
                    },
                ),
            );
        let content = if showing_terminal {
            terminal()
        } else {
            rail().w_full()
        };
        return workspace.child(crate::ui::compact_pane_layout(
            controls,
            content.grow(1.0),
            short_landscape,
        ));
    }
    workspace.child(rail()).child(resize_handle()).child(terminal())
}

#[cfg(feature = "desktop")]
pub(super) mod proof;

mod standup;

mod brief_panel;
pub(crate) use brief_panel::reveal_focused_link as reveal_focused_brief_link;
mod triage_panel;
pub(crate) use brief_panel::{BriefAction, actions_menu as brief_actions_menu};

pub(crate) fn take_menu_focus_trigger(s: &mut State) -> Option<&'static str> {
    if std::mem::take(&mut s.today.choosing_brief) {
        return Some("engineering/switch");
    }
    std::mem::take(&mut s.today.brief_actions_open).then_some(brief_panel::ACTIONS)
}

mod brief_prose;
mod engineering;
pub(crate) use engineering::open as open_engineering;
mod decision_toast;
pub(crate) use decision_toast::{card as undo_toast, dismiss as dismiss_undo_toast};
