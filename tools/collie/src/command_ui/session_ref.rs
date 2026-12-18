//! A reference to an agent session that can be pasted to another agent: its name, and the
//! `collie-hq session` command that says everything HQ knows about it (its conversation and
//! transcript, folder, terminal, pull requests, links, wait, epic, and where it stands).

use collie::{backend::Target, hq::Agent};
use collie::{server_id::local, terminal_screen::SessionLink};
use rune::Tx;

use crate::State;

pub(crate) fn text(agent: &Agent) -> String {
    let id = local(&agent.id);
    let mut reference = format!("Collie session \"{}\"\ncollie-hq session {id}", agent.title);
    let link = format!("collie://agent/{id}");
    if SessionLink::parse(&link).is_some() {
        reference.push('\n');
        reference.push_str(&link);
    }
    reference
}

pub(crate) fn label(agent: bool, target: &Target) -> Option<&'static str> {
    if agent {
        Some("Copy session reference")
    } else {
        SessionLink::terminal_url(target).map(|_| "Copy session link")
    }
}

pub(crate) fn copy(s: &mut State, target: &Target, tx: &mut Tx) {
    let Some(reference) = s
        .active_terminal_agent(target)
        .map(text)
        .or_else(|| SessionLink::terminal_url(target))
    else {
        super::navigation::set_feedback(s, "Session link unavailable".into(), tx);
        return;
    };
    tx.copy(reference);
    super::navigation::set_confirmation(s, "Copied session", "Session reference copied", tx);
}
