use std::time::{Duration, Instant};

use collie::{
    backend::Target,
    worker::{Connection, ReviewAgentRoute},
};
use rune::{Align, Cx, El, Key, KeyEvent, Side, Tx, row, text};

use super::{Catalog, Group, Tab, inspector, pane_sizes, sidebar};
use crate::{
    State, theme,
    ui::{Drawer, color, font, label, terminal_for},
};

mod history;
pub(crate) use history::{History, Layout, observe};
pub(super) use history::{previous_space, previous_terminal, previous_view};

/// A reading point belongs to one document revision. The pixel offset is exact at its original width.
#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct ReportReadingPosition {
    pub(crate) revision: String,
    pub(crate) offset: u32,
    pub(crate) width: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) point: Option<crate::reports::Point>,
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WorkspaceResume {
    CommandReport {
        target: Target,
        link: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        section: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reading: Option<ReportReadingPosition>,
    },
    Today {
        day: Option<String>,
        terminal: bool,
        #[serde(default)]
        pane: crate::today_ui::ReadingPane,
    },
    Review {
        pane: crate::review_ui::CompactPane,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git: Option<crate::review_ui::GitPatch>,
    },
    Epic { pane: crate::epic_ui::CompactPane },
}

impl WorkspaceResume {
    fn capture(s: &State) -> Option<Self> {
        match Layout::shown(s) {
            Layout::Command => {
                #[cfg(collie_webview)]
                if let Some(bookmark) = crate::local_html::command_bookmark(s) {
                    return Some(Self::CommandReport {
                        target: bookmark.target,
                        link: bookmark.address,
                        section: bookmark.section,
                        reading: bookmark.reading,
                    });
                }
                None
            }
            Layout::Today => Some(Self::Today {
                day: s.today.day.clone(),
                terminal: s.compact_today_terminal,
                pane: s.today.reading_pane,
            }),
            Layout::Review => Some(Self::Review {
                pane: s.compact_review_pane,
                git: crate::review_ui::GitPatch::capture(&s.review),
            }),
            Layout::Epic => Some(Self::Epic {
                pane: s.compact_epic_pane,
            }),
        }
    }

    fn open(self, s: &mut State, tx: &mut Tx) -> bool {
        match self {
            #[cfg(collie_webview)]
            Self::CommandReport { target, link, section, reading } => {
                return crate::local_html::restore_command_bookmark(
                    s, &target, &link, section.as_deref(), reading.as_ref(), tx,
                );
            }
            Self::Today { day, terminal, pane } if s.today.worker.is_some() => {
                s.today.set_day(day);
                s.show_today(tx);
                s.compact_today_terminal = terminal;
                s.today.reading_pane = pane;
                let focus = if terminal { "terminal" } else { pane.focus_key(&s.today) };
                tx.focus_when_shown(focus, false);
            }
            Self::Review { pane, git } if s.review.worker.is_some() => {
                if let Some(patch) = git {
                    if !s.restore_git_workspace(&patch, tx) {
                        return false;
                    }
                } else {
                    s.show_review(tx);
                }
                s.compact_review_pane = pane;
            }
            Self::Epic { pane } if s.epic.worker.is_some() => {
                if let Some(key) = s.command.last_epic().map(str::to_owned) {
                    s.show_epic_at(&key, tx);
                } else {
                    s.show_epic(tx);
                }
                s.compact_epic_pane = pane;
            }
            _ => return false,
        }
        true
    }

    fn waiting_for_connection(&self, s: &State) -> bool {
        if crate::servers::multiple(s) {
            let owner = match self {
                Self::CommandReport { target, .. } => crate::server_id::server_of(&target.session),
                Self::Review { git: Some(patch), .. } => patch.server(),
                _ => crate::servers::primary(s),
            };
            return crate::servers::is_enabled(s, owner) && !crate::servers::ready(s, owner);
        }
        #[cfg(collie_webview)]
        if let Self::CommandReport { target, .. } = self {
            return crate::local_html::waiting_for_command_bookmark(s, target);
        }
        matches!(self, Self::Review { git: Some(_), .. })
            && s.hq_expected()
            && (!matches!(s.snapshot.connection, Connection::Online(_))
                || !s.snapshot.catalog_loaded
                || s.snapshot.catalog_error.is_some()
                || s.review.worker.is_none()
                || !s.attention_loaded
                || s.hq_error.is_some())
    }
}

pub(crate) fn prepare_workspace_restore(s: &mut State, resume: bool) {
    let saved = resume.then(|| s.command.navigation().workspace.clone()).flatten();
    s.command.restore_deadline = None;
    s.command.restore_workspace = saved.as_ref().map(|_| s.terminal_interaction_revision);
    s.command.workspace_view = saved.or_else(|| WorkspaceResume::capture(s));
    s.command.review_checkpoint = None;
}

pub(crate) fn sync_workspace(s: &mut State, tx: &mut Tx) -> bool {
    if s.command.connection_scope.is_none() {
        return false;
    }
    let can_restore = s.command.restore_workspace == Some(s.terminal_interaction_revision)
        && Layout::shown(s) == Layout::Command;
    #[cfg(collie_webview)]
    let can_restore = can_restore && !s.html.opening_report_or_document();
    s.command.restore_workspace = None;
    if can_restore
        && let Some(saved) = s.command.navigation().workspace.clone()
    {
        if super::workspace_overlay_open(s) {
            s.command.restore_workspace = Some(s.terminal_interaction_revision);
            return false;
        }
        if saved.waiting_for_connection(s) {
            let now = Instant::now();
            let deadline = *s.command.restore_deadline.get_or_insert(now + Duration::from_secs(15));
            if now < deadline {
                tx.wake_after(deadline - now);
                s.command.restore_workspace = Some(s.terminal_interaction_revision);
                return false;
            }
        }
        if saved.open(s, tx) {
            return true;
        }
    }
    let shown = WorkspaceResume::capture(s);
    if s.command.workspace_view != shown {
        s.command.workspace_view = shown.clone();
        if s.command.navigation().workspace != shown {
            super::CommandView::change_navigation(s, move |nav| nav.workspace.clone_from(&shown));
        }
    }
    if s.review.open {
        let now = Instant::now();
        if s.command
            .review_checkpoint
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1))
        {
            s.command.review_checkpoint = Some(now);
            s.save_review_bookmark();
        }
    } else {
        s.command.review_checkpoint = None;
    }
    false
}

pub(crate) fn cancel_workspace_restore(s: &mut State) {
    s.command.restore_workspace = None;
}

#[derive(Clone)]
pub(super) enum SearchOrigin {
    Rune(Option<(String, bool)>),
    #[cfg(collie_webview)]
    Browser,
}

impl SearchOrigin {
    pub(super) fn key(&self) -> Option<&str> {
        match self {
            Self::Rune(origin) => origin.as_ref().map(|(key, _)| key.as_str()),
            #[cfg(collie_webview)]
            Self::Browser => None,
        }
    }

    #[cfg(collie_webview)]
    pub(super) fn restore_browser(&self, s: &mut State, tx: &mut Tx) {
        if matches!(self, Self::Browser) && s.html.open() {
            crate::local_html::focus_returned_report(s, tx);
        }
    }
}

pub(crate) struct FocusOrigin {
    connection: u64,
    selection: u64,
    terminal_interaction: u64,
    layout: Layout,
    notifications: bool,
}

impl FocusOrigin {
    pub(crate) fn capture(s: &State) -> Self {
        Self {
            connection: s.snapshot.connection_epoch,
            selection: s.selection_request,
            terminal_interaction: s.terminal_interaction_revision,
            layout: Layout::shown(s),
            notifications: s.show_notifications,
        }
    }

    pub(crate) fn is_current(&self, s: &State) -> bool {
        self.terminal_interaction == s.terminal_interaction_revision && self.matches_view(s)
    }

    pub(crate) fn matches_view(&self, s: &State) -> bool {
        self.connection == s.snapshot.connection_epoch
            && self.selection == s.selection_request
            && self.layout == Layout::shown(s)
            && self.notifications == s.show_notifications
    }
}

pub(crate) const PRIMARY: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+Shift+"
};
pub(super) const ALT: &str = if cfg!(target_os = "macos") {
    "⌥"
} else {
    "Alt+"
};

pub(super) fn agent_chord(number: usize) -> String {
    format!("{PRIMARY}{ALT}{number}")
}

pub(super) fn agent_number(number: usize, title: &str) -> El {
    text(number.to_string())
        .font(font(10.0, 550.0).mono())
        .color(color(theme::MUTED))
        .help(format!("Agent {number} · {title}"))
}

pub(super) fn digit(event: &KeyEvent, tx: &Tx) -> Option<usize> {
    let letter = match event.key {
        Key::Command(letter @ '1'..='9') => letter,
        _ => tx
            .key_base()
            .filter(|letter| ('1'..='9').contains(letter))?,
    };
    Some(letter as usize - '1' as usize)
}

pub(super) fn agent_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(index) = digit(event, tx) else {
        return false;
    };
    if !tx.key_repeat() {
        numbered_agent(s, index, tx);
    }
    true
}

pub(super) fn agents<'a>(s: &State, catalog: &'a Catalog<'a>) -> impl Iterator<Item = &'a Tab<'a>> {
    catalog
        .agent_sections(s)
        .into_iter()
        .filter(|section| !section.folded)
        .flat_map(|section| section.tabs)
}

pub(super) fn numbered_agent(s: &mut State, index: usize, tx: &mut Tx) {
    let catalog = Catalog::new(s);
    let target = agents(s, &catalog).nth(index).map(Tab::id);
    if let Some(target) = target {
        s.command.feedback = None;
        s.show_task(&target, tx);
        sidebar::reveal(&format!("block/{}", target.block), tx);
    } else {
        set_feedback(s, format!("No agent numbered {}", index + 1), tx);
    }
}

pub(super) fn cycle_agent(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let action = ['n', 'b', 'u', 'o']
        .into_iter()
        .find(|&key| event.is_command(key) || tx.key_base() == Some(key));
    let Some(action) = action else { return false };
    if tx.key_repeat() {
        return true;
    }
    let group = match action {
        'u' => Some(Group::NeedsYou),
        'o' => Some(Group::Done),
        _ => None,
    };
    step_agent(s, action != 'b', group, tx);
    true
}

pub(super) fn step_agent(s: &mut State, next: bool, group: Option<Group>, tx: &mut Tx) {
    let catalog = Catalog::new(s);
    let mut order: Vec<_> = agents(s, &catalog).collect();
    if !next {
        order.reverse();
    }
    if let Some(index) = order.iter().position(|tab| tab.is_current(s)) {
        order.rotate_left(index + 1);
    }
    let target = order
        .into_iter()
        .find(|tab| group.is_none() || group == tab.group)
        .map(Tab::id);
    if let Some(target) = target {
        s.command.feedback = None;
        if group.is_some() {
            s.command.inspector.panel = inspector::Panel::Activity;
        }
        s.show_task(&target, tx);
        sidebar::reveal(&format!("block/{}", target.block), tx);
    } else {
        let message = match group {
            Some(Group::NeedsYou) => "No agents need input",
            Some(Group::Done) => "No replies or waits ready",
            _ => "No agents are visible",
        };
        set_feedback(s, message.into(), tx);
    }
}

pub(super) struct Feedback {
    message: String,
    until: Instant,
    location: FeedbackLocation,
}

#[derive(PartialEq, Eq)]
enum FeedbackLocation {
    Overlay,
    Epic,
    Header,
    Confirmation(String),
    Terminal,
    TerminalFont(crate::terminal::font_zoom::Visit),
}

impl FeedbackLocation {
    fn animate_overlay(&self, tx: &mut Tx) {
        // Unprompted updates otherwise mount and unmount immediately.
        if matches!(self, Self::Overlay | Self::Epic) {
            tx.animated();
        }
    }
}

pub(super) enum Handoff {
    Review {
        route: ReviewAgentRoute,
        connection: u64,
    },
    Command {
        target: Target,
        connection: u64,
        selection: u64,
    },
}

impl Handoff {
    fn current(&self, s: &State) -> bool {
        match self {
            Self::Review { route, connection } => {
                *connection == s.snapshot.connection_epoch && s.review_agent_route() == Some(route)
            }
            Self::Command {
                target,
                connection,
                selection,
            } => {
                *connection == s.snapshot.connection_epoch
                    && *selection == s.snapshot.selection_ack
                    && *selection == s.selection_request
                    && s.snapshot.selected.as_ref() == Some(target)
            }
        }
    }
}

pub(crate) fn set_feedback(s: &mut State, message: String, tx: &mut Tx) {
    publish_feedback(s, message, FeedbackLocation::Overlay, tx);
}

pub(crate) fn set_confirmation(s: &mut State, caption: &str, details: &str, tx: &mut Tx) {
    tx.announce(details, rune::LiveRegion::Polite);
    publish_feedback(
        s,
        caption.to_owned(),
        FeedbackLocation::Confirmation(details.to_owned()),
        tx,
    );
}

pub(crate) fn set_epic_feedback(s: &mut State, message: String, tx: &mut Tx) {
    tx.announce(&message, rune::LiveRegion::Polite);
    publish_feedback(s, message, FeedbackLocation::Epic, tx);
}

pub(crate) fn clear_epic_feedback(s: &mut State) {
    if s.command
        .feedback
        .as_ref()
        .is_some_and(|feedback| feedback.location == FeedbackLocation::Epic)
    {
        s.command.feedback = None;
    }
}

pub(crate) fn set_terminal_feedback(s: &mut State, message: &str, tx: &mut Tx) {
    publish_feedback(s, message.to_owned(), FeedbackLocation::Terminal, tx);
    tx.announce(message, rune::LiveRegion::Polite);
}

pub(crate) fn set_terminal_font_feedback(
    s: &mut State,
    message: String,
    visit: crate::terminal::font_zoom::Visit,
    tx: &mut Tx,
) {
    publish_feedback(s, message, FeedbackLocation::TerminalFont(visit), tx);
}

pub(crate) fn terminal_font_feedback(s: &State) -> Option<(&crate::terminal::font_zoom::Visit, &str)> {
    let feedback = s.command.feedback.as_ref()?;
    match &feedback.location {
        FeedbackLocation::TerminalFont(visit) => Some((visit, &feedback.message)),
        _ => None,
    }
}

pub(crate) fn set_review_handoff(s: &mut State, route: ReviewAgentRoute, tx: &mut Tx) {
    s.command.pending_handoff = Some(Handoff::Review {
        route,
        connection: s.snapshot.connection_epoch,
    });
    tx.announce(HANDOFF_DETAILS, rune::LiveRegion::Polite);
}

pub(crate) fn set_command_handoff(s: &mut State, target: Target, selection: u64, tx: &mut Tx) {
    s.command.pending_handoff = Some(Handoff::Command {
        target,
        connection: s.snapshot.connection_epoch,
        selection,
    });
    tx.announce(HANDOFF_DETAILS, rune::LiveRegion::Polite);
}

pub(crate) fn clear_review_editor_feedback(s: &mut State) {
    if s.command.feedback.as_ref().is_some_and(|feedback| {
        matches!(feedback.location, FeedbackLocation::Confirmation(_))
    }) {
        s.command.feedback = None;
    }
}

pub(super) fn set_scale_feedback(s: &mut State, percent: u8, tx: &mut Tx) {
    publish_feedback(s, format!("{percent}%"), FeedbackLocation::Header, tx);
    tx.announce(
        format!("Interface size {percent} percent"),
        rune::LiveRegion::Polite,
    );
}

fn publish_feedback(s: &mut State, message: String, location: FeedbackLocation, tx: &mut Tx) {
    location.animate_overlay(tx);
    let duration = Duration::from_secs(3);
    s.command.feedback = Some(Feedback {
        message,
        until: Instant::now() + duration,
        location,
    });
    tx.wake_after(duration);
}

/// End only the size confirmation after its proof. Unrelated messages still
/// participate in subsequent captures, including their normal expiration.
#[cfg(feature = "desktop")]
pub(crate) fn clear_size_confirmation(s: &mut State) {
    if s.command.feedback.as_ref().is_some_and(|feedback| {
        matches!(feedback.location, FeedbackLocation::Header | FeedbackLocation::TerminalFont(_))
    }) {
        s.command.feedback = None;
    }
}

pub(crate) fn poll_feedback(s: &mut State, now: Instant, tx: &mut Tx) -> bool {
    let Some(expired) = s.command.feedback.take_if(|feedback| now >= feedback.until) else {
        return false;
    };
    expired.location.animate_overlay(tx);
    true
}

pub(crate) const HEADER_STATUS_SLOT: &str = "header-status-slot";

pub(crate) fn header_confirmation<'a>(s: &'a State, cx: &mut Cx<State>) -> Option<&'a str> {
    let feedback = s.command.feedback.as_ref()?;
    let copied = match feedback.location {
        FeedbackLocation::Confirmation(_) => true,
        // Scale changes are also announced. If the full percentage cannot
        // fit, keep the slot clear without covering controls or the terminal.
        FeedbackLocation::Header => false,
        _ => return None,
    };
    let width = cx.layout_with(HEADER_STATUS_SLOT, |rect| rect[2].floor())?;
    [
        Some(feedback.message.as_str()),
        copied.then_some("Copied"),
        (copied && s.compact_layout).then_some("✓"),
    ]
    .into_iter()
    .flatten()
    .find(|caption| {
        let text_width = rune::text::measure(caption, &[], font(12.0, 500.0), None).0;
        text_width.ceil() + 14.0 <= width
    })
}

pub(crate) fn feedback(s: &State, confirmation_in_header: bool) -> Option<El> {
    let feedback = s.command.feedback.as_ref()?;
    match &feedback.location {
        FeedbackLocation::Overlay => Some(overlay_message(&feedback.message)),
        FeedbackLocation::Terminal if command_handoff_pending(s) => {
            Some(overlay_message(&feedback.message))
        }
        FeedbackLocation::Epic if s.epic.open => Some(overlay_message(&feedback.message)),
        FeedbackLocation::Confirmation(details) if !confirmation_in_header => {
            Some(overlay_message(details))
        }
        _ => None,
    }
}

/// A persistent warning can outlive its workspace. Defer it while a
/// drawer is open and leave enough room to read it without a hover device.
pub(crate) fn notice(s: &State, touch: bool) -> Option<El> {
    if s.notice.is_empty() || s.compact_drawer.is_some() || s.drawer_drag.is_some() {
        return None;
    }
    let expected = s.notice.clone();
    let dismiss = (expected != crate::SELECTION_PENDING_STATUS).then(|| {
        let size = crate::ui::controls::target_size(touch, 28.0);
        crate::ui::chrome_button("notice-dismiss", "×", false, move |s, tx| {
            if s.notice == expected {
                s.notice.clear();
                tx.animated();
            }
        })
        .label("Dismiss message")
        .help("Dismiss message")
        .size(size, size)
        .px(2.0)
        .preserve_focus_on_press(true)
    });
    Some(
        row()
            .key("collie-notice-overlay")
            .anchored("app-header", Side::Bottom, Align::Center, 6.0)
            .w_full()
            .items_center()
            .pl(10.0)
            .pr(if dismiss.is_some() { 3.0 } else { 10.0 })
            .py(3.0)
            .gap(6.0)
            .radius(5.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::PANEL))
            .child(
                rune::col()
                    .key("notice-scroll")
                    .min_w(0.0)
                    .grow(1.0)
                    .max_h(if touch { 72.0 } else { 60.0 })
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .scroll_edge_fade(6.0)
                    .child(
                        label(&s.notice)
                            .key("collie-notice")
                            .role("status")
                            .color(color(theme::WORKING))
                            .py(6.0)
                            .wrap_anywhere(),
                    ),
            )
            .children(dismiss),
    )
}

pub(crate) fn overlay_message(message: &str) -> El {
    rune::col()
        .key("navigation-feedback-overlay")
        .anchored("app-header", Side::Bottom, Align::Center, 6.0)
        .max_w(420.0)
        .px(10.0)
        .py(7.0)
        .radius(5.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::PANEL))
        .child(
            label(message)
                .key("navigation-feedback")
                .wrap_anywhere()
                .color(color(theme::MUTED))
                .role("status")
                .min_w(0.0)
                .help_when_truncated(message)
                .max_lines(3),
        )
}

pub(crate) fn header_feedback(s: &State, confirmation: Option<&str>) -> Option<El> {
    let feedback = s.command.feedback.as_ref()?;
    let (caption, details) = match &feedback.location {
        FeedbackLocation::Header => (confirmation?, None),
        FeedbackLocation::Confirmation(details) => (confirmation?, Some(details)),
        _ => return None,
    };
    let mut caption = label(caption)
        .key("navigation-feedback")
        .role("status")
        .min_w(0.0)
        .shrink()
        .truncate();
    if let Some(details) = details {
        caption = caption.label(details).help(details);
    }
    Some(
        row()
            .h(23.0)
            .min_w(0.0)
            .shrink()
            .px(7.0)
            .radius(4.0)
            .items_center()
            .fill(color(theme::FIELD))
            .child(caption),
    )
}

pub(crate) fn terminal_feedback(s: &State) -> Option<El> {
    if command_handoff_pending(s) {
        return Some(handoff_hint("command-handoff-ready", s.compact_layout));
    }
    let feedback = s.command.feedback.as_ref()?;
    (feedback.location == FeedbackLocation::Terminal).then(|| {
        label(&feedback.message)
            .key("navigation-feedback")
            .role("status")
            .min_w(0.0)
            .truncate()
            .help_when_truncated(&feedback.message)
    })
}

const HANDOFF_DETAILS: &str =
    "Draft ready in this agent terminal. Press Enter here to send.";

pub(crate) fn command_handoff_pending(s: &State) -> bool {
    matches!(&s.command.pending_handoff, Some(handoff @ Handoff::Command { .. }) if handoff.current(s))
}

pub(crate) fn review_handoff_pending(s: &State) -> bool {
    matches!(&s.command.pending_handoff, Some(handoff @ Handoff::Review { .. }) if handoff.current(s))
}

pub(crate) fn clear_command_handoff(s: &mut State) -> bool {
    command_handoff_pending(s) && s.command.pending_handoff.take().is_some()
}

pub(crate) fn clear_review_handoff(s: &mut State) -> bool {
    review_handoff_pending(s) && s.command.pending_handoff.take().is_some()
}

// A prepared prompt belongs to its receiving terminal, independently of transient feedback.
fn handoff_hint(key: &'static str, compact: bool) -> El {
    label(if compact { "↵ Send" } else { "Unsent · Enter to send" })
        .key(key)
        .role("status")
        .label(HANDOFF_DETAILS)
        .help(HANDOFF_DETAILS)
        .color(color(theme::PROSE))
        .min_w(0.0)
        .truncate()
}

pub(crate) fn review_handoff_hint(s: &State, compact: bool) -> Option<El> {
    review_handoff_pending(s).then(|| handoff_hint("review-agent-handoff-ready", compact))
}

pub(super) fn history_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let action = if event.is_command('l') || tx.key_base() == Some('l') {
        previous_view
    } else if event.is_command('p') || tx.key_base() == Some('p') {
        previous_space
    } else {
        return false;
    };
    if !tx.key_repeat() {
        action(s, tx);
    }
    true
}

pub(super) fn bracket(event: &KeyEvent, tx: &Tx) -> Option<bool> {
    let previous = ['[', '{']
        .into_iter()
        .any(|key| event.is_command(key) || tx.key_base() == Some(key));
    let next = [']', '}']
        .into_iter()
        .any(|key| event.is_command(key) || tx.key_base() == Some(key));
    (previous || next).then_some(next)
}

pub(super) fn step_space(s: &mut State, next: bool, tx: &mut Tx) {
    let catalog = Catalog::new(s);
    let mut spaces: Vec<_> = catalog
        .spaces
        .iter()
        .filter_map(|(space, tabs)| catalog.space_target(s, space, tabs))
        .collect();
    if !next {
        spaces.reverse();
    }
    if let Some(index) = spaces.iter().position(|target| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|selected| target.session == selected.session)
    }) {
        spaces.rotate_left(index + 1);
    }
    if let Some(target) = spaces.first() {
        s.show_task(target, tx);
    }
}

pub(super) const NEXT_WORKSPACE_KEYS: &str = if cfg!(target_os = "macos") {
    "⌘⇧L"
} else {
    "Ctrl+Shift+PageDown"
};

pub(super) fn is_workspace_cycle(event: &KeyEvent, tx: &Tx) -> bool {
    let mods = event.mods;
    mods.cmd
        && mods.shift
        && !mods.alt
        && if cfg!(target_os = "macos") {
            !mods.ctrl && (event.is_command('l') || tx.key_base() == Some('l'))
        } else {
            mods.ctrl && !mods.logo && event.key == Key::PageDown
        }
}

pub(super) fn cycle_workspace(s: &mut State, tx: &mut Tx) -> bool {
    !s.show_notifications && history::cycle_workspace(s, tx)
}

pub(super) fn layout_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let layout = if event.is_command('b') {
        Layout::Command
    } else if event.is_command('y') {
        Layout::Today
    } else if event.is_command('r') {
        Layout::Review
    } else if event.is_command('e') {
        Layout::Epic
    } else {
        return false;
    };
    layout_shortcut(s, layout, tx)
}

fn layout_shortcut(s: &mut State, layout: Layout, tx: &mut Tx) -> bool {
    let action = match layout {
        Layout::Command if s.epic.open || s.review.open || s.today.open || s.show_notifications => {
            command
        }
        Layout::Today if s.today.worker.is_some() => today,
        Layout::Review if s.review.worker.is_some() => review,
        Layout::Epic if s.epic.worker.is_some() => epic,
        _ => return false,
    };
    if !tx.key_repeat() {
        action(s, tx);
    }
    true
}

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) enum WorkspaceShortcut {
    Show(Layout),
    Next,
    Finder,
}

#[cfg(all(target_os = "android", collie_webview))]
impl WorkspaceShortcut {
    pub(crate) fn run(self, s: &mut State, tx: &mut Tx) -> bool {
        match self {
            Self::Show(layout) => layout_shortcut(s, layout, tx),
            Self::Next => cycle_workspace(s, tx),
            Self::Finder => {
                super::finder::open(s, tx, None, SearchOrigin::Browser);
                true
            }
        }
    }
}

pub(crate) fn command(s: &mut State, tx: &mut Tx) {
    if super::worktrees::return_to_search(s, tx) {
        return;
    }
    if let Some(target) = s
        .snapshot
        .selected
        .clone()
        .filter(|target| terminal_for(s, target).is_some())
    {
        s.show_task(&target, tx);
    } else {
        s.show_command(tx);
        tx.focus("show-finder", false);
    }
}

fn today(s: &mut State, tx: &mut Tx) {
    s.set_notification_center_open(false);
    if s.today.open {
        command(s, tx);
    } else {
        s.back_to_today(tx);
    }
}

fn review(s: &mut State, tx: &mut Tx) {
    s.set_notification_center_open(false);
    if s.review.open {
        command(s, tx);
    } else {
        s.show_review(tx);
    }
}

fn epic(s: &mut State, tx: &mut Tx) {
    s.set_notification_center_open(false);
    if s.epic.open {
        s.hide_epic(tx);
    } else {
        s.show_epic(tx);
    }
}

pub(super) fn open_related_review(s: &mut State, tx: &mut Tx) {
    let linked = Catalog::new(s)
        .all()
        .find(|tab| tab.is_current(s))
        .and_then(|tab| Some((tab.review_pr?.to_owned(), tab.id())));
    if let Some((pr, target)) = linked {
        s.open_review_for(pr, target, tx);
    } else {
        s.show_review(tx);
    }
}

pub(super) fn cycle_workspace_focus(s: &mut State, tx: &mut Tx) -> bool {
    if s.review.open {
        return crate::review_ui::focus_next(s, tx);
    }
    if s.epic.open {
        s.cycle_epic_focus(tx);
    } else if s.today.open {
        super::terminal_tools::reset(s);
        s.cycle_today_focus(tx);
    } else {
        cycle_focus(s, tx);
    }
    true
}

pub(super) fn cycle_focus(s: &mut State, tx: &mut Tx) {
    let from_terminal_actions = super::terminal_tools::owns_focus(tx);
    super::terminal_tools::reset(s);
    if s.compact_layout {
        match s.compact_drawer {
            Some(Drawer::Sessions) => {
                Drawer::dismiss(s);
                let key = if s.snapshot.frame.is_some() {
                    "terminal"
                } else {
                    "show-finder"
                };
                tx.focus_when_shown(key, false);
            }
            None if from_terminal_actions || tx.focused() == Some("terminal") => {
                pane_sizes::show(s, pane_sizes::Pane::Inspector);
                tx.focus_when_shown(inspector::active_tab(s), false);
            }
            _ => sidebar::focus_main(s, tx),
        }
        return;
    }
    let sidebar = if s.command.sidebar_visible() {
        let catalog = Catalog::new(s);
        catalog
            .agent_sections(s)
            .into_iter()
            .filter(|section| !section.folded)
            .flat_map(|section| section.tabs)
            .find(|tab| tab.is_current(s))
            .map(|tab| format!("block/{}", tab.block.block_id))
            .or_else(|| {
                if s.command.preferences.spaces_collapsed {
                    return Some(sidebar::SPACES_DISCLOSURE.into());
                }
                catalog
                    .spaces
                    .iter()
                    .find(|(_, tabs)| tabs.iter().any(|tab| tab.is_current(s)))
                    .or(catalog.spaces.first())
                    .map(|(space, _)| format!("space/{}", space.session_id))
            })
    } else {
        None
    };
    let terminal = s.snapshot.frame.as_ref().map(|_| "terminal");
    let inspector = (s.command.inspector() && s.hq_expected()).then(|| inspector::active_tab(s));
    let focused = tx.focused().unwrap_or_default();
    let focused = crate::terminal::search::focus_origin(s, focused).unwrap_or(focused);
    let next = if sidebar::includes_focus(focused) {
        terminal.or(inspector)
    } else if from_terminal_actions
        || matches!(focused, "terminal" | "terminal-jump-live")
        || focused.starts_with("terminal-scrollback/")
    {
        inspector.or(sidebar.as_deref()).or(terminal)
    } else {
        sidebar.as_deref().or(terminal).or(inspector)
    }
    .unwrap_or("show-finder");
    if sidebar.as_deref() == Some(next) {
        tx.focus_when_shown(next, false);
        if next != sidebar::SPACES_DISCLOSURE {
            sidebar::reveal(next, tx);
        }
    } else {
        tx.focus(next, false);
    }
}
