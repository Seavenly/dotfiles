use collie::{
    backend::Target,
    terminal_screen::TerminalFrame,
    worker::{
        Command, InputRequirement, ReviewAgentRoute, SearchAction, SelectionAction, Snapshot,
        TerminalInput, ViewportChange,
    },
};
use rune::Tx;

use super::{ReviewTerminal, TerminalVisit, viewport_command};
use crate::{State, command_ui, review_ui};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    Command,
    Review(ReviewTerminal),
}

pub(super) fn focused_surface(s: &State, tx: &Tx) -> Option<Surface> {
    if s.window_focused == Some(false) {
        return None;
    }
    if s.review.open {
        if s.review_overlay_open(tx) {
            return None;
        }
        if s.focused_review_agent(tx).is_some() {
            return Some(Surface::Review(ReviewTerminal::Agent));
        }
        return (tx.focused() == Some(review_ui::TUICR_INPUT)
            && s.review_tuicr_visit_ref().is_some())
        .then_some(Surface::Review(ReviewTerminal::Tuicr));
    }
    (tx.focused() == Some("terminal")
        && command_ui::showing_shell_workspace(s)
        && super::can_input(s)
        && s.snapshot.frame.is_some())
    .then_some(Surface::Command)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum RoutedTerminal {
    Main(TerminalVisit),
    Review(ReviewVisit),
}

pub(crate) fn agent_scrollbar_key(route: &ReviewAgentRoute) -> String {
    format!("terminal-scrollback/review-agent/{}", route.serial)
}

impl RoutedTerminal {
    pub(super) fn target(&self) -> &Target {
        match self {
            Self::Main(visit) => &visit.target,
            Self::Review(visit) => match &visit.target {
                ReviewTarget::Agent(route) => &route.target,
                ReviewTarget::Tuicr { target, .. } => target,
            },
        }
    }

    pub(super) fn selection(&self, action: SelectionAction) -> Command {
        match self {
            Self::Main(visit) => Command::Selection(visit.target.clone(), visit.epoch, action),
            Self::Review(visit) => visit.selection(action),
        }
    }

    pub(super) fn input(&self, s: &mut State, input: TerminalInput) -> bool {
        if !self.current(s) {
            return false;
        }
        match self {
            Self::Main(_) => s.send(self.input_command(input)),
            Self::Review(visit) => visit.input(s, input),
        }
    }

    pub(super) fn input_command(&self, input: TerminalInput) -> Command {
        match self {
            Self::Main(visit) => Command::Input(
                visit.target.clone(),
                input,
                visit.epoch,
                InputRequirement::Selection(visit.selection),
            ),
            Self::Review(visit) => visit.input_command(input),
        }
    }

    pub(super) fn search(&self, action: SearchAction) -> Command {
        match self {
            Self::Main(visit) => Command::TerminalSearch(visit.target.clone(), visit.epoch, action),
            Self::Review(visit) => match &visit.target {
                ReviewTarget::Agent(route) => Command::ReviewAgentSearch(route.clone(), action),
                ReviewTarget::Tuicr { target, .. } => {
                    Command::ReviewTuicrSearch(target.clone(), action)
                }
            },
        }
    }

    pub(super) fn viewport(&self, s: &State, change: ViewportChange) -> Command {
        match self {
            Self::Main(visit) => viewport_command(s, visit.target.clone(), change),
            Self::Review(visit) => match &visit.target {
                ReviewTarget::Agent(route) => Command::ReviewAgentViewport(route.clone(), change),
                ReviewTarget::Tuicr { target, .. } => {
                    Command::ReviewTuicrViewport(target.clone(), change)
                }
            },
        }
    }

    pub(super) fn scrollbar_key(&self) -> String {
        match self {
            Self::Main(visit) => format!(
                "terminal-scrollback/{}/{}",
                visit.target.block, visit.selection
            ),
            Self::Review(visit) => match &visit.target {
                ReviewTarget::Agent(route) => agent_scrollbar_key(route),
                ReviewTarget::Tuicr { serial, .. } => {
                    format!("terminal-scrollback/review-tuicr/{serial}")
                }
            },
        }
    }

    pub(super) fn current(&self, s: &State) -> bool {
        match self {
            Self::Main(visit) => visit.current(s),
            Self::Review(visit) => visit.current(s),
        }
    }

    pub(super) fn epoch(&self) -> u64 {
        match self {
            Self::Main(visit) => visit.epoch,
            Self::Review(visit) => visit.epoch,
        }
    }

    pub(super) fn focus(&self) -> &str {
        match self {
            Self::Main(_) => "terminal",
            Self::Review(visit) => &visit.focus,
        }
    }

    pub(super) fn preview(&self) -> Option<ReviewTerminal> {
        match self {
            Self::Main(_) => None,
            Self::Review(visit) => Some(visit.kind()),
        }
    }

    pub(super) fn frame<'a>(&self, s: &'a State) -> Option<&'a TerminalFrame> {
        if !self.current(s) {
            return None;
        }
        self.frame_in(&s.snapshot)
    }

    pub(super) fn frame_in<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a TerminalFrame> {
        if self.epoch() != snapshot.connection_epoch {
            return None;
        }
        let frame = match self.preview() {
            None => snapshot.frame.as_ref(),
            Some(ReviewTerminal::Agent) => snapshot.review.agent.as_ref()?.as_ref().ok(),
            Some(ReviewTerminal::Tuicr) => snapshot.review.tuicr.as_ref()?.as_ref().ok(),
        }?;
        (&frame.target == self.target()).then_some(frame)
    }
}

#[derive(Clone, PartialEq, Eq)]
enum ReviewTarget {
    Agent(ReviewAgentRoute),
    Tuicr { target: Target, serial: u64 },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReviewVisit {
    epoch: u64,
    target: ReviewTarget,
    focus: String,
}

impl ReviewVisit {
    pub(super) fn capture(s: &State, terminal: ReviewTerminal) -> Option<Self> {
        let (target, focus) = match terminal {
            ReviewTerminal::Agent => {
                let route = s.review_agent_route()?;
                (
                    ReviewTarget::Agent(route.clone()),
                    review_ui::agent::input_key(route),
                )
            }
            ReviewTerminal::Tuicr => {
                let (target, serial) = s.review_tuicr_visit()?;
                (
                    ReviewTarget::Tuicr { target, serial },
                    review_ui::TUICR_INPUT.to_owned(),
                )
            }
        };
        Some(Self {
            epoch: s.snapshot.connection_epoch,
            target,
            focus,
        })
    }

    pub(super) fn current(&self, s: &State) -> bool {
        self.epoch == s.snapshot.connection_epoch
            && match &self.target {
                ReviewTarget::Agent(route) => s.review_agent_route() == Some(route),
                ReviewTarget::Tuicr { target, serial } => {
                    s.review_tuicr_visit()
                        .is_some_and(|(current, current_serial)| {
                            current == *target && current_serial == *serial
                        })
                }
            }
    }

    pub(super) fn focus(&self) -> &str {
        &self.focus
    }

    pub(super) fn kind(&self) -> ReviewTerminal {
        match self.target {
            ReviewTarget::Agent(_) => ReviewTerminal::Agent,
            ReviewTarget::Tuicr { .. } => ReviewTerminal::Tuicr,
        }
    }

    pub(super) fn selection(&self, action: SelectionAction) -> Command {
        match &self.target {
            ReviewTarget::Agent(route) => Command::ReviewAgentSelection(route.clone(), action),
            ReviewTarget::Tuicr { target, .. } => {
                Command::ReviewTuicrSelection(target.clone(), action)
            }
        }
    }

    pub(super) fn input(&self, s: &mut State, input: TerminalInput) -> bool {
        if !self.current(s) {
            return false;
        }
        match &self.target {
            ReviewTarget::Agent(_) => s.send(self.input_command(input)),
            ReviewTarget::Tuicr { .. } => s.input_tuicr(input),
        }
    }

    fn input_command(&self, input: TerminalInput) -> Command {
        match &self.target {
            ReviewTarget::Agent(route) => Command::ReviewAgentInput(route.clone(), input),
            ReviewTarget::Tuicr { target, .. } => Command::ReviewTuicrInput(target.clone(), input),
        }
    }
}

pub(super) fn visible_target(s: &State, surface: Surface) -> Option<&Target> {
    if s.window_focused == Some(false) || command_ui::workspace_overlay_open(s) {
        return None;
    }
    match surface {
        Surface::Command
            if command_ui::showing_shell_workspace(s)
                && s.compact_drawer.is_none()
                && (!s.today.open || !s.compact_layout || s.compact_today_terminal) =>
        {
            #[cfg(collie_webview)]
            if s.html.open() {
                return None;
            }
            s.snapshot.selected.as_ref()
        }
        Surface::Review(kind)
            if s.review.open
                && (!s.compact_layout
                    || s.active_compact_review_pane()
                        == match kind {
                            ReviewTerminal::Agent => review_ui::CompactPane::Agent,
                            ReviewTerminal::Tuicr => review_ui::CompactPane::Detail,
                        }) =>
        {
            let preview = match kind {
                ReviewTerminal::Agent => &s.snapshot.review.agent,
                ReviewTerminal::Tuicr => &s.snapshot.review.tuicr,
            };
            Some(&preview.as_ref()?.as_ref().ok()?.target)
        }
        _ => None,
    }
}
