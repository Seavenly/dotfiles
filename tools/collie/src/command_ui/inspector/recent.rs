use collie::hq::{Agent, TaskNoteKind};
use rune::{El, Tx, col, row, text};

use super::attention::{OUTER_SCROLL, card};
use crate::{
    State, theme,
    ui::{chrome_button, color, font, label, relative_age, terminal_for},
};

pub(super) const DISCLOSURE: &str = "task-recent-notes";

pub(super) const CLOSED: &str = "task-closed-requests";
pub(super) const FOCUS_TERMINAL: &str = "task-notes-terminal";

fn selected_task(s: &State) -> Option<&Agent> {
    if !s.command.preferences.attention_this_task {
        return None;
    }
    let target = s.snapshot.selected.as_ref()?;
    s.attention
        .agents
        .iter()
        .find(|agent| agent.archived_at.is_none() && &agent.target == target)
}

fn agent(s: &State) -> Option<&Agent> {
    selected_task(s).filter(|agent| !agent.recent_notes.is_empty())
}

fn closed_agent(s: &State) -> Option<&Agent> {
    selected_task(s).filter(|agent| !agent.closed_requests.is_empty())
}

pub(super) fn disclosures(s: &State) -> impl Iterator<Item = &'static str> {
    [
        agent(s).map(|_| DISCLOSURE),
        closed_agent(s).map(|_| CLOSED),
    ]
    .into_iter()
    .flatten()
}

fn expanded(s: &State, agent: &Agent) -> bool {
    s.command.inspector.expanded_notes.as_deref() == Some(agent.id.as_str())
}

pub(super) fn has_visible_ages(s: &State) -> bool {
    agent(s).is_some_and(|agent| expanded(s, agent))
        || closed_agent(s).is_some_and(|agent| {
            s.command.inspector.expanded_closed_requests.as_deref() == Some(agent.id.as_str())
        })
}

/// The footer's notes link, which shows or hides this task's decisions and FYIs.
pub(super) fn notes_link(s: &State) -> Option<El> {
    let agent = agent(s)?;
    let open = expanded(s, agent);
    let id = agent.id.clone();
    let count = agent.recent_notes.len();
    Some(
        super::footer_toggle(
            DISCLOSURE,
            &format!("{count} {}", if count == 1 { "note" } else { "notes" }),
            open,
            move |s, tx| {
                if agent_for(s, &id).is_some() {
                    s.command.inspector.expanded_notes = (!open).then(|| id.clone());
                    tx.focus(DISCLOSURE, true);
                    if !open {
                        tx.scroll_into_view_in(OUTER_SCROLL, NOTES);
                    }
                }
            },
        )
        .label(format!("Decisions and FYIs, {count}")),
    )
}

const NOTES: &str = "task-recent-note-list";

pub(super) fn notes(s: &State, now: u64) -> Option<El> {
    let agent = agent(s).filter(|agent| expanded(s, agent))?;
    let mut entries = col().key(NOTES).w_full().min_w(0.0).gap(10.0);
    for note in &agent.recent_notes {
        let kind = match note.kind {
            TaskNoteKind::Decided => "Decided on its own",
            TaskNoteKind::Fyi => "FYI",
        };
        entries = entries.child(
            col()
                .key(format!("task-note/{}", note.id))
                .w_full()
                .min_w(0.0)
                .gap(3.0)
                .child(super::muted_heading(kind, relative_age(note.created, now)))
                .child(
                    text(&note.body)
                        .font(font(12.0, 400.0))
                        .color(color(theme::TEXT))
                        .wrap()
                        .selectable(true),
                ),
        );
    }
    let id = agent.id.clone();
    Some(card(
        entries.child(
            row().child(
                chrome_button(FOCUS_TERMINAL, "Focus terminal", false, move |s, tx| {
                    focus_terminal(s, tx, &id);
                })
                .h(22.0)
                .px(5.0)
                .disabled(terminal_for(s, &agent.target).is_none()),
            ),
        ),
    ))
}

fn agent_for<'a>(s: &'a State, id: &str) -> Option<&'a Agent> {
    agent(s).filter(|agent| agent.id == id)
}

fn focus_terminal(s: &mut State, tx: &mut Tx, id: &str) {
    let target = agent_for(s, id).map(|agent| agent.target.clone());
    if let Some(target) = target.filter(|target| terminal_for(s, target).is_some()) {
        s.open_terminal(&target, tx);
    }
}

fn closed_key(id: &str) -> String {
    format!("task-closed-request/{id}")
}

/// The footer's closed requests link, which shows or hides the conversation's recently closed
/// requests.
pub(super) fn closed_link(s: &State) -> Option<El> {
    let agent = closed_agent(s)?;
    let id = agent.id.clone();
    let open = closed_open(s, agent);
    let count = agent.closed_requests.len();
    Some(
        super::footer_toggle(CLOSED, &format!("{count} closed"), open, move |s, tx| {
            let Some(agent) = closed_agent(s).filter(|agent| agent.id == id) else {
                return;
            };
            let first = agent
                .closed_requests
                .first()
                .map(|request| closed_key(&request.id));
            s.command.inspector.expanded_closed_requests = (!open).then(|| id.clone());
            tx.focus(CLOSED, true);
            if !open && let Some(first) = first {
                tx.scroll_into_view_in(OUTER_SCROLL, first);
            }
        })
        .label(format!("Closed requests, {count}"))
        .help("Show up to six recently closed requests from this conversation"),
    )
}

fn closed_open(s: &State, agent: &Agent) -> bool {
    s.command.inspector.expanded_closed_requests.as_deref() == Some(agent.id.as_str())
}

pub(super) fn closed_requests(s: &State, now: u64) -> Option<El> {
    let agent = closed_agent(s).filter(|agent| closed_open(s, agent))?;
    let entries = agent.closed_requests.iter().map(|request| {
        let heading = match (&request.answer, request.kind.as_str()) {
            (Some(_), _) => "Answered",
            (None, "approval") => "Approval closed",
            _ => "Closed",
        };
        col()
            .key(closed_key(&request.id))
            .w_full()
            .min_w(0.0)
            .gap(3.0)
            .child(super::muted_heading(
                heading,
                relative_age(request.resolved, now),
            ))
            .child(
                label(&request.body)
                    .wrap()
                    .max_lines(3)
                    .selectable(true)
                    .help_when_truncated(&request.body),
            )
            .children(
                request
                    .answer
                    .as_ref()
                    .filter(|answer| !answer.is_empty())
                    .map(|answer| {
                        text(answer)
                            .font(font(12.0, 400.0))
                            .color(color(theme::TEXT))
                            .wrap()
                            .max_lines(3)
                            .selectable(true)
                            .help_when_truncated(answer)
                    }),
            )
    });
    Some(card(col().w_full().min_w(0.0).gap(10.0).children(entries)))
}
