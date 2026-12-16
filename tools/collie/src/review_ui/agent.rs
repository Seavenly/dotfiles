use std::time::Instant;

use collie::{
    backend::{Session, Target},
    hq::{Agent, Provider, ReviewLaunch},
    worker::{Command, Connection, ReviewAgentRoute, TerminalInput},
};
use rune::{El, Key, ScrollSpec, Tx, col, row, text};

use super::{Detail, empty, preview_card, questions, subhead, terminal_content};
use crate::{
    State, terminal, theme,
    ui::{chrome_button, color, font, label, terminal_for, terminal_in, with_availability},
};

const INPUT_PREFIX: &str = "review-agent-terminal/";
pub(super) const QUESTIONS_TOGGLE: &str = "review-agent-questions-toggle";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum HeaderWidth {
    #[default]
    Wide,
    Full,
    Compact,
    Tight,
}

impl HeaderWidth {
    pub(super) fn for_width(width: f32) -> Self {
        if width < 170.0 {
            Self::Tight
        } else if width < 290.0 {
            Self::Compact
        } else if width < 390.0 {
            Self::Full
        } else {
            Self::Wide
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) target: Target,
    owner: Option<String>,
}

impl Request {
    pub(super) fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    pub(super) fn continues(&self, next: &Self) -> bool {
        // A newly launched terminal can register its conversation in place.
        self.target == next.target && (self.owner.is_none() || self.owner == next.owner)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Companion<'a> {
    Tracked(&'a Agent),
    Starting(&'a ReviewLaunch, &'a collie::backend::Block),
}

impl<'a> Companion<'a> {
    pub(super) fn target(self) -> &'a Target {
        match self {
            Self::Tracked(agent) => &agent.target,
            Self::Starting(receipt, _) => &receipt.target,
        }
    }

    pub(super) fn owner(self) -> Option<&'a str> {
        match self {
            Self::Tracked(agent) => Some(&agent.id),
            Self::Starting(..) => None,
        }
    }

    pub(super) fn request(self) -> Request {
        Request {
            target: self.target().clone(),
            owner: self.owner().map(str::to_owned),
        }
    }

    pub(super) fn label(self) -> String {
        let title = match self {
            Self::Tracked(agent) => agent.title.as_str(),
            Self::Starting(_, terminal) => terminal.display_name(),
        };
        crate::ui::title_with_provider(title, self.provider().name())
    }

    pub(super) fn provider(self) -> Provider {
        match self {
            Self::Tracked(agent) => agent.provider,
            Self::Starting(receipt, _) => receipt.provider,
        }
    }

    pub(super) fn tracking_hint(self) -> Option<&'static str> {
        match self {
            Self::Tracked(_) => None,
            Self::Starting(receipt, _) => Some(match receipt.provider {
                Provider::Codex => {
                    "Tracking pending. To enable it, use /hooks in this terminal to review Collie’s hooks, then send a prompt."
                }
                Provider::Claude => {
                    "Tracking starts when Claude reports its conversation to Collie."
                }
            }),
        }
    }

    fn choice_key(self) -> String {
        match self {
            Self::Tracked(agent) => format!("review-agent/{}", agent.id),
            Self::Starting(receipt, _) => format!("review-agent/{}", receipt.target.block),
        }
    }
}

pub(crate) fn input_key(visit: &ReviewAgentRoute) -> String {
    format!("{INPUT_PREFIX}{}", visit.serial)
}

pub(super) fn owns_focus(key: &str) -> bool {
    key.starts_with(INPUT_PREFIX)
        || key.starts_with("review-agent/")
        || matches!(
            key,
            "review-open-agent" | "review-switch-agent" | QUESTIONS_TOGGLE
        )
}

fn focus_choices(s: &State, tx: &mut Tx) {
    let current = s.review_companion().map(Companion::target);
    if let Some(other) = s
        .review_companions()
        .into_iter()
        .find(|agent| Some(agent.target()) != current)
    {
        tx.focus_when_shown(other.choice_key(), true);
    }
}

fn dismiss_choices(s: &mut State, tx: &mut Tx) {
    s.review.show_agent_picker = false;
    if !tx.focus_within("compact-composer") {
        s.focus_review_agent(tx);
    }
}

pub(super) fn picker_visible(s: &State) -> bool {
    if !s.review.open
        || !s.review.show_agent
        || !s.review.show_agent_picker
        || (s.compact_layout && s.compact_review_pane != super::CompactPane::Agent)
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        return false;
    }
    let candidates = s.review_companions();
    candidates.len() > 1 && s.pick_review_companion(&candidates).is_some()
}

pub(crate) fn picker_back(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if !crate::system_back::is_back(event)
        || !picker_visible(s)
        || s.compact_drawer.is_some()
        || crate::command_ui::workspace_overlay_open(s)
        || super::drafts::open(s)
        || super::files::open(s)
    {
        return false;
    }
    dismiss_choices(s, tx);
    true
}

fn choices(candidates: &[Companion<'_>], current: Option<Companion<'_>>, touch: bool) -> El {
    col()
        .key("review-agent-choices")
        .role("listbox")
        .label("Linked agents")
        .focus_group()
        .w_full()
        .min_h(0.0)
        .max_h(124.0)
        .gap(4.0)
        .padding(5.0)
        .fill(color(theme::CHROME))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_key(|s: &mut State, key, tx| {
            if key.key == Key::Escape && s.review.show_agent_picker {
                dismiss_choices(s, tx);
                true
            } else {
                false
            }
        })
        .children(candidates.iter().map(|candidate| {
            let target = candidate.target().clone();
            let active = current.is_some_and(|agent| agent.target() == &target);
            let title = candidate.label();
            chrome_button(&candidate.choice_key(), &title, active, move |s, tx| {
                s.pick_review_agent(&target, tx);
            })
            .role("option")
            .press_on_return()
            .focus_selected(active)
            .focus_ring(1.0, -1.0, color(theme::LINK))
            .w_full()
            .h(crate::ui::controls::target_size(touch, 26.0))
            .justify_start()
            .help(title)
        }))
}

#[derive(Clone, Copy)]
pub(super) struct CompactLayout {
    pub(super) short_landscape: bool,
    pub(super) tight: bool,
    pub(super) phone_height: Option<f32>,
}

pub(super) fn view(s: &State, layout: Option<CompactLayout>) -> El {
    let touch_entry = layout.is_some() || cfg!(target_os = "android");
    let short_landscape = layout.is_some_and(|layout| layout.short_landscape);
    let tight = layout.is_some_and(|layout| layout.tight);
    let candidates = s.displayed_review_companions();
    if let Some(agent) = s.pick_review_companion(&candidates) {
        let live = matches!(s.snapshot.connection, Connection::Online(_))
            && terminal_for(s, agent.target()).is_some();
        let picker_open = live && candidates.len() > 1 && s.review.show_agent_picker;
        let action_height = crate::ui::controls::target_size(touch_entry && !tight, 27.0);
        let native_patch = matches!(s.review.detail, Detail::Diff(_));
        let compact = short_landscape || (s.review.compact_patch && native_patch);
        let narrow_header = matches!(
            s.review.agent_header_width,
            HeaderWidth::Compact | HeaderWidth::Tight
        );
        let title = agent.label();
        let short_caption = s.review.agent_header_width == HeaderWidth::Tight
            && candidates
                .iter()
                .filter(|other| other.provider() == agent.provider())
                .count()
                == 1;
        let caption = if short_caption {
            agent.provider().name()
        } else {
            &title
        };
        let title = if candidates.len() > 1 {
            let switch = chrome_button("review-switch-agent", caption, picker_open, |s, tx| {
                if s.review.show_agent_picker {
                    dismiss_choices(s, tx);
                } else {
                    s.review.show_agent_picker = true;
                    focus_choices(s, tx);
                }
            })
            .press_on_return()
            .expanded(picker_open)
            .label(format!("Switch linked agent. Current agent is {title}"))
            .help(format!("{title} · Switch linked agent"))
            .h(if touch_entry { action_height } else { 26.0 })
            .px(4.0)
            .gap(4.0)
            .justify_start()
            .child(
                text("▾")
                    .font(font(10.0, 550.0))
                    .color(color(theme::MUTED))
                    .a11y_hidden(),
            );
            with_availability(switch, live)
        } else {
            subhead(caption)
                .label(&title)
                .color(color(theme::TEXT))
                .help_when_truncated(&title)
        };
        let tracking_hint = agent.tracking_hint();
        let title = row()
            .items_center()
            .gap(if tight { 5.0 } else { 0.0 })
            .child(if short_landscape {
                title.max_w(165.0)
            } else {
                let min_width = if touch_entry && candidates.len() > 1 { 44.0 } else { 0.0 };
                title.w(0.0).grow(1.0).min_w(min_width)
            })
            .children(
                (short_landscape && (!tight || tracking_hint.is_none()))
                    .then(|| super::compact_agent_context(s))
                    .flatten(),
            )
            .children(tracking_hint.filter(|_| tight).map(|message| {
                label("Pending")
                    .role("status")
                    .label(message)
                    .help(message)
                    .min_w(0.0)
                    .truncate()
            }));
        let title = if tight && terminal::composer::retry_needed(s, true, agent.target()) {
            crate::ui::terminal_retry_status(true)
        } else {
            title
        };
        let target = agent.target().clone();
        let handoff = crate::command_ui::navigation::review_handoff_hint(
            s,
            s.review.agent_header_width != HeaderWidth::Wide,
        );
        let compact_command = narrow_header
            || (s.review.agent_header_width == HeaderWidth::Full && handoff.is_some());
        let caption = if compact_command { "↗" } else { "Command" };
        let open = chrome_button("review-open-agent", caption, false, move |s, tx| {
            s.hide_review(tx);
            s.open_terminal(&target, tx);
        })
        .press_on_return()
        .h(action_height)
        .label("Open linked agent in Command")
        .help("Open this agent in Command");
        let open = if compact_command {
            open.w(crate::ui::controls::target_size(touch_entry, 25.0)).px(0.0)
        } else {
            open
        };
        let actions = row()
            .gap(4.0)
            .items_center()
            .children(handoff)
            .children(if native_patch {
                questions::toggle(s, narrow_header, touch_entry).map(|action| action.h(action_height))
            } else {
                None
            })
            .child(with_availability(open, live));
        let content = if live {
            terminal_content(s.snapshot.review.agent.as_ref(), agent.target(), |frame| {
                terminal::review_agent(s, frame)
            })
        } else {
            crate::ui::controls::Feedback::Loading.panel("Reconnecting to the linked terminal…")
        };
        let content = col()
            .w_full()
            .min_w(0.0)
            .grow(1.0)
            .min_h(0.0)
            .children(tracking_hint.filter(|_| !tight).map(|message| {
                text(message)
                    .key("review-tracking-pending")
                    .font(crate::ui::type_scale::control())
                    .color(color(theme::WORKING))
                    .padding(8.0)
                    .wrap()
            }))
            .children(
                picker_open.then(|| choices(&candidates, Some(agent), touch_entry)),
            )
            .children(
                s.snapshot
                    .review
                    .agent_input_error
                    .as_ref()
                    .map(|error| label(error).wrap().padding(7.0)),
            )
            .child(content)
            .children(if touch_entry {
                Some(crate::ui::compact_composer(
                    s,
                    true,
                    agent.target(),
                    short_landscape,
                    tight,
                    layout.and_then(|layout| layout.phone_height),
                ))
            } else {
                terminal::search::bar(s, Some(terminal::ReviewTerminal::Agent), None)
            });
        return preview_card(
            "review-agent",
            title,
            (s.review.agent_header_width != HeaderWidth::Tight).then_some(theme::ACCENT),
            actions,
            content,
            compact,
            touch_entry && !tight,
        )
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            let size = HeaderWidth::for_width(width);
            if width > 0.0 && s.review.agent_header_width != size {
                s.review.agent_header_width = size;
            } else {
                tx.live_only();
            }
        });
    }
    if candidates.is_empty() {
        empty(if s.review.worktree().is_some() {
            "No live agent is running in this worktree."
        } else {
            "No live agent is linked to this pull request."
        })
    } else {
        col()
            .w_full()
            .min_w(0.0)
            .grow(1.0)
            .padding(14.0)
            .gap(7.0)
            .child(subhead("Choose a linked agent"))
            .child(choices(&candidates, None, touch_entry))
    }
}

impl State {
    pub(crate) fn live_review_conversation(&self, owner: &str) -> Option<&Agent> {
        self.tracked_agent(owner).filter(|agent| {
            agent.archived_at.is_none()
                && !agent.background_viewer
                && terminal_for(self, &agent.target).is_some()
        })
    }

    pub(crate) fn select_review_conversation(&mut self, owner: &str) -> bool {
        let Some(target) = self
            .live_review_conversation(owner)
            .map(|agent| agent.target.clone())
        else {
            return false;
        };
        self.review.question_agent = Some(owner.to_owned());
        self.review.preferred_agent = Some(target);
        self.review.parked_agent = None;
        self.review.show_agent_picker = false;
        self.review.show_agent = true;
        self.sync_review_previews();
        true
    }

    pub(super) fn restore_parked_review_agent(&mut self) {
        if self.review.parked_agent.as_ref().is_some_and(|target| {
            self.review_companions()
                .iter()
                .any(|agent| agent.target() == target)
        }) {
            self.review.preferred_agent = self.review.parked_agent.take();
        }
    }

    pub(super) fn review_companions(&self) -> Vec<Companion<'_>> {
        self.review_companions_in(&self.snapshot.sessions)
    }

    pub(super) fn displayed_review_companions(&self) -> Vec<Companion<'_>> {
        if self.snapshot.sessions.is_empty()
            && !self.snapshot.catalog_loaded
            && let Some(sessions) = self.snapshot.cached_sessions.as_deref()
        {
            // Keep the pane and draft in view until Rex can resolve the live route again.
            return self.review_companions_in(sessions);
        }
        self.review_companions()
    }

    fn review_companions_in<'a>(&'a self, sessions: &'a [Session]) -> Vec<Companion<'a>> {
        let mut agents: Vec<_> = self
            .linked_agents(sessions)
            .into_iter()
            .map(Companion::Tracked)
            .collect();
        for launch in self
            .attention
            .review_launches
            .iter()
            .chain(self.review.launch_receipt.iter())
        {
            if collie::server_id::server_of(&launch.target.session) == self.review.preview_owner()
                && self.review.selection_key() == Some(launch.key.as_str())
                && agents.iter().all(|agent| agent.target() != &launch.target)
                && let Some(terminal) = terminal_in(sessions, &launch.target)
            {
                agents.push(Companion::Starting(launch, terminal));
            }
        }
        agents
    }

    pub(super) fn review_companion(&self) -> Option<Companion<'_>> {
        self.pick_review_companion(&self.review_companions())
    }

    pub(super) fn pick_review_companion<'a>(&self, agents: &[Companion<'a>]) -> Option<Companion<'a>> {
        if let Some(owner) = self.review.question_agent.as_deref() {
            return agents.iter().copied().find(|agent| agent.owner() == Some(owner));
        }
        match agents {
            [only] => Some(*only),
            candidates => candidates
                .iter()
                .copied()
                .find(|agent| self.review.preferred_agent.as_ref() == Some(agent.target())),
        }
    }

    pub(super) fn pick_review_agent(&mut self, target: &Target, tx: &mut Tx) -> bool {
        let candidate = self
            .review_companions()
            .into_iter()
            .find(|agent| agent.target() == target);
        if let Some(candidate) = candidate {
            if candidate.owner() != self.review.question_agent.as_deref() {
                self.review.question_agent = None;
            }
            self.review.preferred_agent = Some(target.clone());
            self.review.parked_agent = None;
            self.review.show_agent_picker = false;
            self.sync_review_previews();
            self.focus_review_agent(tx)
        } else {
            false
        }
    }

    pub(crate) fn focus_review_agent(&mut self, tx: &mut Tx) -> bool {
        if self.compact_layout && !self.review_companions().is_empty() {
            self.compact_review_pane = super::CompactPane::Agent;
            if !self.review.show_agent {
                self.review.show_agent = true;
                self.sync_review_previews();
            }
        }
        if let Some(visit) = self.review_agent_route() {
            if self.compact_layout {
                tx.focus_when_shown(input_key(visit), false);
            } else {
                tx.focus(input_key(visit), false);
            }
            true
        } else if self.review.requested_agent.is_some() {
            let serial = self.review.agent_serial;
            tx.focus_when_shown(format!("{INPUT_PREFIX}{serial}"), false);
            true
        } else if self.review.show_agent
            && self.review_companion().is_none()
            && let Some(agent) = self.review_companions().first()
        {
            tx.focus_when_shown(agent.choice_key(), true);
            true
        } else {
            false
        }
    }

    pub(crate) fn review_agent_route(&self) -> Option<&ReviewAgentRoute> {
        if !self.review.open
            || !self.review.show_agent
            || self.show_notifications
            || !matches!(self.snapshot.connection, Connection::Online(_))
        {
            return None;
        }
        let route = self.snapshot.review.agent_route.as_ref()?;
        let frame = self.snapshot.review.agent.as_ref()?.as_ref().ok()?;
        (route.serial == self.review.agent_serial
            && self
                .review
                .requested_agent
                .as_ref()
                .is_some_and(|request| request.target == route.target)
            && frame.live_for(&route.target))
            .then_some(route)
    }

    #[cfg(collie_webview)]
    pub(crate) fn review_report_owner(&self) -> Option<(&str, &Target)> {
        if !self.review.open
            || !self.review.show_agent
            || self.show_notifications
            || !matches!(self.snapshot.connection, Connection::Online(_))
        {
            return None;
        }
        let companion = self.review_companion()?;
        Some((companion.owner()?, companion.target()))
    }

    pub(crate) fn focused_review_agent(&self, tx: &Tx) -> Option<&ReviewAgentRoute> {
        let serial = tx
            .focused()?
            .strip_prefix(INPUT_PREFIX)?
            .parse::<u64>()
            .ok()?;
        let route = self.review_agent_route()?;
        (serial == route.serial).then_some(route)
    }

    /// Size the agent terminal to the Review panel. Collie only asks: Rex grants the size
    /// while no other client (Rex itself, or another Collie) holds it, so a refused request
    /// is tried again when the panel changes size or someone clicks into it.
    pub(crate) fn fit_review_agent(&mut self, size: (u16, u16), tx: &mut Tx) {
        self.review.agent_size = Some(size);
        if self
            .review
            .agent_resize_retry
            .is_some_and(|retry| Instant::now() < retry)
        {
            return;
        }
        self.review.agent_resize_retry = None;
        let Some(visit) = self.review_agent_route().cloned() else {
            return;
        };
        if self.review.sent_agent_size == Some(size) {
            return;
        }
        let sent = if self.review_shows_selected_terminal() {
            // Command, hidden behind Review, holds this terminal: size it through Command's
            // connection, and Command fits it to its own grid again when it shows.
            self.terminal_resize = None;
            self.send(Command::RequestTerminalSize(
                visit.target,
                size.0,
                size.1,
                self.snapshot.connection_epoch,
            ))
        } else {
            self.send(Command::ReviewAgentResize(visit, size.0, size.1))
        };
        if sent {
            self.review.sent_agent_size = Some(size);
        } else {
            self.review.agent_resize_retry = self.schedule_rex_retry(tx);
        }
    }

    pub(crate) fn poll_review_agent_size(&mut self, tx: &mut Tx) -> bool {
        if self
            .review
            .agent_resize_retry
            .is_none_or(|retry| Instant::now() < retry)
        {
            return false;
        }
        self.review.agent_resize_retry = None;
        let previous = self.notice.clone();
        if let Some(size) = self.review.agent_size {
            self.fit_review_agent(size, tx);
        }
        self.notice != previous
    }

    /// Review shows the terminal Command has selected, so Review decides its size.
    pub(crate) fn review_shows_selected_terminal(&self) -> bool {
        self.review_agent_route()
            .is_some_and(|visit| self.snapshot.selected.as_ref() == Some(&visit.target))
    }

    /// Ask again on a click: another client may have taken the size since, or let it go.
    pub(crate) fn refit_review_agent(&mut self, tx: &mut Tx) {
        if let Some(size) = self.review.agent_size {
            self.review.sent_agent_size = None;
            self.fit_review_agent(size, tx);
        }
    }

    pub(crate) fn input_review_agent(&mut self, tx: &Tx, input: TerminalInput) -> bool {
        if let Some(visit) = self.focused_review_agent(tx).cloned() {
            self.send(Command::ReviewAgentInput(visit, input))
        } else {
            false
        }
    }
}
