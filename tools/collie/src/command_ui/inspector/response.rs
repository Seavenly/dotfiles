//! A shortcut into the existing per-terminal draft. Never prefill a command,
//! infer consent from an option, or resolve the request as a side effect.
use collie::{backend::Target, hq::Question};
use rune::{El, Tx, col, row};

use super::attention::{OUTER_SCROLL, request_agent, tracks};
use crate::{
    State,
    command_ui::navigation,
    terminal::composer,
    ui::{self, chrome_button, with_availability},
};

const EDITOR: &str = "attention-response";

pub(super) fn eligible(s: &State, question: &Question) -> bool {
    question.kind != "approval"
        && request_agent(s, question).is_some()
        && ui::terminal_for(s, &question.target).is_some()
        && !s
            .attention
            .questions
            .iter()
            .any(|item| item.target == question.target && item.kind == "approval")
}

fn current<'a>(s: &'a State, id: &str, owner: &str, target: &Target) -> Option<&'a Question> {
    s.attention.questions.iter().find(|item| {
        item.id == id
            && item.agent.as_deref() == Some(owner)
            && &item.target == target
            && tracks(s, target)
            && eligible(s, item)
    })
}

pub(super) fn button(question: &Question, touch: bool) -> El {
    let id = question.id.clone();
    let owner = question.agent.clone().unwrap_or_default();
    let target = question.target.clone();
    chrome_button(
        &format!("question-reply/{id}"),
        "Reply",
        false,
        move |s, tx| {
            if current(s, &id, &owner, &target).is_none() {
                return;
            }
            s.open_terminal(&target, tx);
            if s.snapshot.selected.as_ref() != Some(&target) {
                return;
            }
            // An explicit Reply always goes to the terminal, even if a report was bookmarked.
            s.hide_report();
            if navigation::command_handoff_pending(s) {
                tx.focus_when_shown("terminal", false);
                return;
            }
            if touch {
                tx.focus_when_shown("compact-terminal-input", false);
            } else {
                s.command.inspector.expanded_question = Some(id.clone());
                s.command.inspector.reply = Some(id.clone());
                tx.focus_when_shown(EDITOR, false);
                tx.scroll_into_view_in(OUTER_SCROLL, "attention-reply");
            }
        },
    )
    .press_on_return()
    .label("Draft a reply in this terminal")
    .help("Open the task and edit its draft before sending")
    .h(ui::controls::target_size(touch, 20.0))
    .px(5.0)
}

fn ready(s: &State, target: &Target) -> bool {
    s.snapshot.selected.as_ref() == Some(target)
        && s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.live_for(target))
        && s.hq_error.is_none()
        && s.hq_worker.as_ref().is_some_and(|worker| {
            let owner = collie::server_id::server_of(&target.session);
            worker.has_server(owner) && worker.error_for(owner).is_none()
        })
        && crate::terminal::can_input(s)
        && !navigation::command_handoff_pending(s)
        && !composer::sending(s, false, target)
        && s.compact_drafts
            .get(target)
            .is_some_and(|draft| !draft.text.trim().is_empty() && !draft.is_composing())
}

pub(super) fn editor(s: &State, question: &Question) -> Option<El> {
    if s.command.inspector.reply.as_deref() != Some(&question.id)
        || s.snapshot.selected.as_ref() != Some(&question.target)
        || !eligible(s, question)
    {
        return None;
    }
    let target = question.target.clone();
    let owner = question.agent.clone()?;
    let id = question.id.clone();
    let empty = rune::TextEdit::default();
    let draft = s.compact_drafts.get(&target).unwrap_or(&empty);
    let enabled = ready(s, &target);
    let retry = composer::retry_needed(s, false, &target);
    let field = ui::terminal_composer_field(
        EDITOR,
        "Terminal draft",
        "Draft a reply…",
        draft,
        &target,
        false,
        |_, tx| tx.focus_when_shown("attention-send", true),
    );
    let close = id.clone();
    Some(
        col()
            .w_full()
            .key("attention-reply")
            .gap(4.0)
            .child(row().w_full().child(field))
            .children(retry.then(|| ui::label(composer::RETRY_HELP).wrap()))
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .child(with_availability(
                        chrome_button(
                            "attention-send",
                            if retry { "Retry send" } else { "Send draft" },
                            true,
                            move |s, tx| {
                                let (id, owner) = (id.clone(), owner.clone());
                                let dest = composer::Destination {
                                    review: false,
                                    target: target.clone(),
                                    focus: EDITOR,
                                    valid: Box::new(move |s, expected| {
                                        s.command.inspector.reply.as_deref() == Some(&id)
                                            && current(s, &id, &owner, expected).is_some()
                                            && ready(s, expected)
                                    }),
                                };
                                composer::submit(s, dest, tx);
                                if s.retry_send.is_none() {
                                    tx.focus_when_shown(EDITOR, false);
                                }
                            },
                        )
                        .press_on_return()
                        .h(25.0)
                        .px(6.0),
                        enabled,
                    ))
                    .child(
                        chrome_button(
                            "attention-reply-close",
                            "Close",
                            false,
                            move |s, tx: &mut Tx| {
                                s.command.inspector.reply = None;
                                tx.focus_when_shown(format!("question-card/{close}"), true);
                            },
                        )
                        .press_on_return()
                        .h(25.0)
                        .px(6.0)
                        .help("Keep this draft for the terminal"),
                    ),
            ),
    )
}
