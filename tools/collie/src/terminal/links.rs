use collie::terminal_screen::WebLink;
use rune::Tx;

use super::{
    ReviewTerminal, TerminalVisit, context_menu, input_target,
    routes::{ReviewVisit, RoutedTerminal},
};
use crate::{State, command_ui::navigation};

const REMOTE_FILE: &str = "This file path is on Rex. Copy the link address to use it there.";

pub(super) fn can_open_on_client(s: &State, target: &collie::backend::Target, link: &WebLink) -> bool {
    !link.is_file() || crate::reports::local_files(s, &target.session) || link.file_path().is_some()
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
        can_open_on_client(s, self.terminal.target(), &self.link)
            && (self.link.is_session() || self.link.opens_outside() || context_menu::can_preview(s, &self.terminal))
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

#[cfg(any(collie_webview, test))]
pub(super) fn previews_on_phone(link: &WebLink) -> bool {
    // A server terminal's absolute file path doesn't identify a phone document.
    link.is_local() && !link.is_file()
}

#[cfg(test)]
#[test]
fn phone_previews_reports_and_loopback_links() {
    let link = |url: &str| WebLink {
        url: url.into(),
        authority: String::new(),
    };
    assert!(!previews_on_phone(&link(
        "https://www.royalkennelclub.com/breed-standards/pastoral/collie-rough/"
    )));
    assert!(previews_on_phone(&link("http://127.0.0.1:8080/preview")));
    assert!(previews_on_phone(&link(
        "collie://report/0123456789abcdef0123456789abcdef0123456789abcdef/preview.html"
    )));
    assert!(!previews_on_phone(&link(
        "file:///tmp/collie-icon-study.png"
    )));
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(visit) = tx.focused().and_then(|focus| Visit::capture(s, focus)) else {
        return;
    };
    if !can_open_on_client(s, visit.terminal.target(), &visit.link) {
        navigation::set_feedback(s, REMOTE_FILE.into(), tx);
        return;
    }
    open_default(s, &visit.terminal, &visit.link, tx);
}

pub(super) fn open_default(
    s: &mut State,
    terminal: &RoutedTerminal,
    link: &WebLink,
    tx: &mut Tx,
) -> bool {
    if !can_open_on_client(s, terminal.target(), link) || !terminal.current(s) {
        return false;
    }
    if link.is_session() {
        crate::command_ui::finder::open_session(s, &link.url, tx);
        return true;
    }
    if crate::rex_ui::web(s, terminal.target(), link, tx) {
        return true;
    }
    if link.is_file() && !crate::reports::local_files(s, &terminal.target().session) {
        crate::rex_ui::preview(s, terminal.target(), link, tx);
        return true;
    }
    #[cfg(collie_webview)]
    {
        let preview = if cfg!(target_os = "android") {
            previews_on_phone(link)
        } else {
            link.is_local()
        };
        if preview && context_menu::can_preview(s, terminal) {
            crate::journal::pressed(s, "terminal-link-inside", tx);
            context_menu::open_in_collie(s, terminal, link, tx);
            return true;
        }
    }
    if !link.opens_outside() {
        return false;
    }
    crate::journal::pressed(s, "terminal-link-browser", tx);
    if let Err(error) = open_outside(link, tx) {
        navigation::set_feedback(s, error, tx);
    }
    true
}

/// Open a link outside Collie: a web page in the system browser, and a file, which the
/// browser opener refuses, in its default app, so a page that needs scripts can run them.
pub(crate) fn open_outside(link: &WebLink, tx: &mut Tx) -> Result<(), String> {
    if cfg!(target_os = "android") && link.is_file() {
        return Err(REMOTE_FILE.into());
    }
    match link.file_path() {
        Some(path) => tx.open_path(path).map_err(|error| error.to_string()),
        None => tx.open_url(&link.url).map_err(|error| error.to_string()),
    }
}
