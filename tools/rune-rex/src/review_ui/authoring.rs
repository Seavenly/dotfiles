use rune::{El, Key, ScrollSpec, Tx, col, el, row};
use rune_rex_prototype::{
    hq::{Agent, AuthoringAgent},
    worker::Connection,
};
use tokio::sync::oneshot;

use super::{Lane, Selection};
use crate::{
    State, theme,
    ui::{chrome_button, color, label, terminal_for},
};

const CHECKING: &str = "Checking for an agent on this pull request’s branch…";

#[derive(Default)]
pub(super) struct Lookup {
    pending: Option<Pending>,
    choices: Option<Choices>,
}

struct Origin {
    key: String,
    epoch: u64,
    request: u64,
}

impl Origin {
    fn row(&self) -> String {
        format!("review-pr/{}", self.key)
    }

    fn current(&self, s: &State) -> bool {
        s.review.open
            && s.review.selection_key() == Some(self.key.as_str())
            && s.review.request == self.request
            && s.snapshot.connection_epoch == self.epoch
            && matches!(s.snapshot.connection, Connection::Online(_))
    }
}

struct Pending {
    origin: Origin,
    reply: oneshot::Receiver<Result<Vec<AuthoringAgent>, String>>,
}

struct Choices {
    origin: Origin,
    agents: Vec<AuthoringAgent>,
}

fn live<'a>(s: &'a State, member: &AuthoringAgent) -> Option<&'a Agent> {
    let agent = s.active_terminal_agent(&member.target)?;
    (agent.id == member.id && terminal_for(s, &member.target).is_some()).then_some(agent)
}

pub(super) fn begin(s: &mut State) -> bool {
    let (Some(worker), Some(Selection::Pull(key))) = (&s.hq_worker, &s.review.selection) else {
        return false;
    };
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return false;
    }
    if s.review.authoring.pending.is_some() {
        return true;
    }
    let origin = Origin {
        key: key.clone(),
        epoch: s.snapshot.connection_epoch,
        request: s.review.request,
    };
    let (reply, result) = oneshot::channel();
    s.review.authoring.choices = None;
    match worker.find_authoring_agents(key, reply) {
        Ok(()) => {
            s.review.authoring.pending = Some(Pending {
                origin,
                reply: result,
            });
            s.review.message = Some(CHECKING.into());
        }
        Err(error) => s.review.message = Some(error.to_string()),
    }
    true
}

pub(super) fn cancel(s: &mut State) -> bool {
    let had_lookup = s.review.authoring.pending.is_some() || s.review.authoring.choices.is_some();
    s.review.authoring = Lookup::default();
    if s.review.message.as_deref() == Some(CHECKING) {
        s.review.message = None;
    }
    had_lookup
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut pending) = s.review.authoring.pending.take() else {
        return false;
    };
    if !pending.origin.current(s) || tx.focused() != Some(pending.origin.row().as_str()) {
        if s.review.message.as_deref() == Some(CHECKING) {
            s.review.message = None;
        }
        return true;
    }
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => {
            s.review.authoring.pending = Some(pending);
            return false;
        }
        Err(oneshot::error::TryRecvError::Closed) => {
            Err("The checkout lookup stopped. Press Enter to retry.".into())
        }
    };
    s.review.message = None;
    if s.show_notifications
        || s.command.shortcuts_open()
        || s.launch.open
        || s.review
            .selected_pull()
            .is_none_or(|pull| pull.lane != Lane::Mine)
    {
        return true;
    }
    match result {
        Ok(members) if members.is_empty() => {
            s.activate_my_pull(tx);
        }
        Ok(mut members) => {
            members.retain(|member| live(s, member).is_some());
            match members.as_slice() {
                [] => {
                    s.review.message =
                        Some("The matching task changed. Press Enter to check again.".into());
                }
                [member] => s.show_task(&member.target, tx),
                [first, ..] => {
                    tx.focus_when_shown(choice_key(first), true);
                    s.review.authoring.choices = Some(Choices {
                        origin: pending.origin,
                        agents: members,
                    });
                }
            }
        }
        Err(error) => s.review.message = Some(error),
    }
    true
}

fn choice_key(member: &AuthoringAgent) -> String {
    format!("review-authoring/{}", member.id)
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    if let Some(choices) = s.review.authoring.choices.take() {
        tx.focus_when_shown(choices.origin.row(), true);
    }
}

fn open(s: &mut State, tx: &mut Tx, member: &AuthoringAgent) {
    if s.review
        .authoring
        .choices
        .as_ref()
        .is_some_and(|choices| choices.origin.current(s))
        && live(s, member).is_some()
    {
        s.show_task(&member.target, tx);
    } else {
        dismiss(s, tx);
        s.review.message = Some("The matching task changed. Press Enter to check again.".into());
    }
}

pub(super) fn view(s: &State) -> Option<El> {
    let choices = s
        .review
        .authoring
        .choices
        .as_ref()
        .filter(|choices| choices.origin.current(s))?;
    let cards = choices.agents.iter().filter_map(|member| {
        let agent = live(s, member)?;
        let title = crate::ui::title_with_provider(&agent.title, agent.provider_name());
        let button = chrome_button(&choice_key(member), &title, false, {
            let member = member.clone();
            move |s, tx| open(s, tx, &member)
        });
        Some(
            button
                .w_full()
                .justify_start()
                .focus_ring(1.0, 0.0, color(theme::LINK))
                .help(&agent.cwd),
        )
    });
    Some(
        col()
            .key("review-authoring-choices")
            .role("group")
            .label("Agents on this branch")
            .w_full()
            .max_w(460.0)
            .gap(5.0)
            .padding(6.0)
            .radius(5.0)
            .fill(color(theme::FIELD))
            .on_key(|s: &mut State, event, tx| {
                if event.key == Key::Escape {
                    dismiss(s, tx);
                    true
                } else {
                    false
                }
            })
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(label("Agents on this branch"))
                    .child(el().grow(1.0))
                    .child(chrome_button(
                        "review-authoring-cancel",
                        "Cancel",
                        false,
                        dismiss,
                    )),
            )
            .child(
                col()
                    .max_h(108.0)
                    .gap(4.0)
                    .padding(1.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .children(cards),
            ),
    )
}
