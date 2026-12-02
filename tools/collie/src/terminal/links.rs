use collie::terminal_screen::WebLink;
use rune::Tx;

use super::{
    ReviewTerminal, TerminalVisit, context_menu, input_target,
    routes::{ReviewVisit, RoutedTerminal},
};
use crate::{State, command_ui::navigation};

pub(crate) struct Visit {
    terminal: RoutedTerminal,
    link: WebLink,
}

impl Visit {
    pub(crate) fn capture(s: &State, focus: &str) -> Option<Self> {
        let terminal = if focus == "terminal" {
            RoutedTerminal::Main(TerminalVisit::capture(s, input_target(s)?))
        } else {
            [ReviewTerminal::Agent, ReviewTerminal::Tuicr]
                .into_iter()
                .filter_map(|kind| ReviewVisit::capture(s, kind))
                .find(|visit| visit.focus() == focus)
                .map(RoutedTerminal::Review)?
        };
        let link = terminal.frame(s)?.last_screen_link()?.into_owned();
        Some(Self { terminal, link })
    }

    pub(crate) fn current(&self, s: &State) -> bool {
        self.terminal
            .frame(s)
            .and_then(|frame| frame.last_screen_link())
            .is_some_and(|link| link.as_ref() == &self.link)
    }

    pub(crate) fn can_open(&self, s: &State) -> bool {
        self.link.opens_outside() || context_menu::can_preview(s, &self.terminal)
    }

    pub(crate) fn address(&self) -> &str {
        &self.link.url
    }
}

pub(crate) fn copy(s: &mut State, tx: &mut Tx) {
    if let Some(visit) = tx.focused().and_then(|focus| Visit::capture(s, focus)) {
        tx.copy(visit.link.url);
        tx.announce("Copied terminal link", rune::LiveRegion::Polite);
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(visit) = tx.focused().and_then(|focus| Visit::capture(s, focus)) else {
        return;
    };
    #[cfg(target_os = "macos")]
    if visit.link.is_local() && context_menu::can_preview(s, &visit.terminal) {
        context_menu::open_in_collie(s, &visit.terminal, &visit.link, tx);
        return;
    }
    if visit.link.opens_outside()
        && let Err(error) = crate::local_html::open_outside(&visit.link, tx)
    {
        navigation::set_feedback(s, error, tx);
    }
}
