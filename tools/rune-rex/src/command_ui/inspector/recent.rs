use rune::{El, Tx, col, row, text};
use rune_rex_prototype::hq::{Agent, TaskNoteKind};

use super::attention::{OUTER_SCROLL, card, disclosure};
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

pub(super) fn view(s: &State, now: u64) -> Option<El> {
    let agent = agent(s)?;
    let open = expanded(s, agent);
    let id = agent.id.clone();
    let count = agent.recent_notes.len();
    let title = format!(
        "{} Decisions & FYIs · {count}",
        if open { "▾" } else { "▸" }
    );
    let mut panel = col().w_full().min_w(0.0).gap(5.0).child(disclosure(
        DISCLOSURE,
        &title,
        open,
        move |s, tx| {
            if agent_for(s, &id).is_some() {
                s.command.inspector.expanded_notes = (!open).then(|| id.clone());
                tx.focus(DISCLOSURE, true);
                tx.scroll_into_view_in(OUTER_SCROLL, DISCLOSURE);
            }
        },
    ));
    if !open {
        return Some(panel);
    }
    let mut entries = col().w_full().min_w(0.0).gap(10.0);
    for note in &agent.recent_notes {
        let (kind, tone) = match note.kind {
            TaskNoteKind::Decided => ("Decision", theme::LINK),
            TaskNoteKind::Fyi => ("FYI", theme::MUTED),
        };
        entries = entries.child(
            col()
                .key(format!("task-note/{}", note.id))
                .w_full()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(7.0)
                        .items_center()
                        .child(text(kind).font(font(10.0, 650.0)).color(color(tone)))
                        .children(relative_age(note.created, now).map(label)),
                )
                .child(
                    text(&note.body)
                        .font(font(12.0, 500.0))
                        .color(color(theme::TEXT))
                        .wrap()
                        .selectable(true),
                ),
        );
    }
    let id = agent.id.clone();
    panel = panel.child(card(
        theme::BORDER,
        entries.child(
            chrome_button(FOCUS_TERMINAL, "Focus terminal", false, move |s, tx| {
                focus_terminal(s, tx, &id);
            })
            .h(24.0)
            .disabled(terminal_for(s, &agent.target).is_none()),
        ),
    ));
    Some(panel)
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

pub(super) fn closed_requests(s: &State, now: u64) -> Option<El> {
    let agent = closed_agent(s)?;
    let id = agent.id.clone();
    let open = s.command.inspector.expanded_closed_requests.as_deref() == Some(id.as_str());
    let title = format!(
        "{} Closed requests · {}",
        if open { "▾" } else { "▸" },
        agent.closed_requests.len()
    );
    let header = disclosure(CLOSED, &title, open, move |s, tx| {
        let Some(agent) = closed_agent(s).filter(|agent| agent.id == id) else {
            return;
        };
        let first = agent
            .closed_requests
            .first()
            .map(|request| closed_key(&request.id));
        s.command.inspector.expanded_closed_requests = (!open).then(|| id.clone());
        tx.focus(CLOSED, true);
        tx.scroll_into_view_in(OUTER_SCROLL, CLOSED);
        if !open && let Some(first) = first {
            tx.scroll_into_view_in(OUTER_SCROLL, first);
        }
    })
    .help("Show up to six recently closed requests from this conversation");
    let mut panel = col().w_full().min_w(0.0).gap(5.0).child(header);
    if !open {
        return Some(panel);
    }
    let entries = agent.closed_requests.iter().map(|request| {
        let (heading, tone) = match (&request.answer, request.kind.as_str()) {
            (Some(_), _) => ("Answered", theme::DONE),
            (None, "approval") => ("Approval closed", theme::MUTED),
            _ => ("Closed", theme::MUTED),
        };
        col()
            .key(closed_key(&request.id))
            .w_full()
            .min_w(0.0)
            .gap(3.0)
            .child(
                row()
                    .gap(7.0)
                    .items_center()
                    .child(text(heading).font(font(10.0, 650.0)).color(color(tone)))
                    .children(relative_age(request.resolved, now).map(label)),
            )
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
                            .font(font(12.0, 500.0))
                            .color(color(theme::TEXT))
                            .wrap()
                            .max_lines(3)
                            .selectable(true)
                            .help_when_truncated(answer)
                    }),
            )
    });
    panel = panel.child(card(
        theme::BORDER,
        col().w_full().min_w(0.0).gap(10.0).children(entries),
    ));
    Some(panel)
}
