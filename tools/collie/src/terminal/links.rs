use collie::terminal_screen::WebLink;
use rune::Tx;

use super::{
    ReviewTerminal, TerminalVisit, context_menu, input_target,
    routes::{ReviewVisit, RoutedTerminal},
};
use crate::{State, command_ui::navigation};

pub(super) const LOCAL_FILE_LINKS: bool = !cfg!(target_os = "android");
const REMOTE_FILE: &str = "This file path is on Rex. Copy the link address to use it there.";

pub(super) fn can_open_on_client(link: &WebLink) -> bool {
    LOCAL_FILE_LINKS || !link.is_file()
}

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
        can_open_on_client(&self.link)
            && (self.link.opens_outside() || context_menu::can_preview(s, &self.terminal))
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

#[cfg(collie_webview)]
pub(super) fn previews_on_phone(link: &WebLink) -> bool {
    // A server terminal's absolute file path doesn't identify a phone document.
    !link.is_file()
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(visit) = tx.focused().and_then(|focus| Visit::capture(s, focus)) else {
        return;
    };
    if !can_open_on_client(&visit.link) {
        navigation::set_feedback(s, REMOTE_FILE.into(), tx);
        return;
    }
    #[cfg(collie_webview)]
    {
        let preview = if cfg!(target_os = "android") {
            previews_on_phone(&visit.link)
        } else {
            visit.link.is_local()
        };
        if preview && context_menu::can_preview(s, &visit.terminal) {
            context_menu::open_in_collie(s, &visit.terminal, &visit.link, tx);
            return;
        }
    }
    if visit.link.opens_outside()
        && let Err(error) = open_outside(&visit.link, tx)
    {
        navigation::set_feedback(s, error, tx);
    }
}

/// Open a link outside Collie: a web page in the system browser, and a file, which the
/// browser opener refuses, in its default app, so a page that needs scripts can run them.
pub(crate) fn open_outside(link: &WebLink, tx: &mut Tx) -> Result<(), String> {
    if !can_open_on_client(link) {
        return Err(REMOTE_FILE.into());
    }
    match link.file_path() {
        Some(path) => tx.open_path(path).map_err(|error| error.to_string()),
        None => tx.open_url(&link.url).map_err(|error| error.to_string()),
    }
}
