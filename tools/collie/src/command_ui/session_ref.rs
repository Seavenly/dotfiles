//! A reference to an agent session that can be pasted to another agent: its name, and the
//! `collie-hq session` command that says everything HQ knows about it (its conversation and
//! transcript, folder, terminal, pull requests, links, wait, epic, and where it stands).

use collie::{backend::Target, hq::Agent};
use rune::Tx;

use crate::State;

pub(crate) fn text(agent: &Agent) -> String {
    format!(
        "Collie session \"{}\"\ncollie-hq session {}",
        agent.title, agent.id
    )
}

/// Copies the reference of the agent session in `target`'s terminal.
pub(crate) fn copy(s: &mut State, target: &Target, tx: &mut Tx) {
    let Some(reference) = s.active_terminal_agent(target).map(text) else {
        super::navigation::set_feedback(
            s,
            "Only Claude and Codex sessions have a reference".into(),
            tx,
        );
        return;
    };
    tx.copy(reference);
    tx.announce("Session reference copied", rune::LiveRegion::Polite);
    super::navigation::set_feedback(s, "Copied the session reference".into(), tx);
}
