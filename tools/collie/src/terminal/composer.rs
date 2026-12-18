use std::{collections::HashMap, time::Duration};

use collie::{backend::Target, worker::TerminalInput};
use rune::{Key, TextEdit, Tx};
use tokio::sync::oneshot;

use crate::{
    State,
    command_ui::{CommandView, navigation},
};

pub(crate) mod retry;

pub(crate) struct Submission {
    review: bool,
    target: Target,
    text: String,
    draft_edited: bool,
    receipt: oneshot::Receiver<bool>,
}

pub(crate) const RETRY_HELP: &str =
    "Send unconfirmed. Draft kept. Check the terminal before retrying.";

pub(crate) fn drafts_mut(s: &mut State, review: bool) -> &mut HashMap<Target, TextEdit> {
    if review {
        &mut s.compact_review_drafts
    } else {
        &mut s.compact_drafts
    }
}

pub(crate) fn attaching(s: &State, target: &Target) -> bool {
    super::file_upload::pending_for(s, target) || super::clipboard_image::pending_for(s, target)
}

pub(crate) fn sending(s: &State, review: bool, target: &Target) -> bool {
    s.compact_submissions
        .iter()
        .any(|send| send.review == review && &send.target == target)
}

pub(crate) fn retry_needed(s: &State, review: bool, target: &Target) -> bool {
    let handoff = if review {
        navigation::review_handoff_pending(s)
    } else {
        navigation::command_handoff_pending(s)
    };
    !handoff && !sending(s, review, target) && s.command.terminal_draft_unconfirmed(review, target)
}

pub(crate) fn draft_changed(s: &mut State, review: bool, target: &Target) {
    if let Some(send) = s
        .compact_submissions
        .iter_mut()
        .find(|send| send.review == review && &send.target == target)
    {
        send.draft_edited = true;
    }
    CommandView::save_terminal_draft(s, review, target);
}

pub(crate) struct Destination {
    pub review: bool,
    pub target: Target,
    pub focus: &'static str,
    pub valid: Box<dyn Fn(&State, &Target) -> bool>,
}

pub(crate) fn submit(s: &mut State, dest: Destination, tx: &mut Tx) {
    let review = dest.review;
    let target = &dest.target;
    if s.retry_send.is_some() || !(dest.valid)(s, target) {
        return;
    }
    if attaching(s, target) || sending(s, review, target) {
        return;
    }
    let text = drafts_mut(s, review)
        .get(target)
        .map_or_else(String::new, |draft| draft.text.clone());
    if text.is_empty() {
        super::compact_key(s, review, Key::Enter.into(), tx);
        return;
    }
    if retry_needed(s, review, target) {
        retry::Retry::ask(s, dest, text, tx);
        return;
    }
    send_text(s, review, target, text, tx);
}

fn send_text(s: &mut State, review: bool, target: &Target, text: String, tx: &mut Tx) {
    let (reply, receipt) = oneshot::channel();
    if super::compact_input(s, review, tx, TerminalInput::Submit(text.clone(), reply)) {
        CommandView::mark_terminal_draft_unconfirmed(s, review, target);
        s.compact_submissions.push(Submission {
            review,
            target: target.clone(),
            text,
            draft_edited: false,
            receipt,
        });
        tx.wake_after(Duration::from_millis(100));
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    for mut submission in std::mem::take(&mut s.compact_submissions) {
        match submission.receipt.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => s.compact_submissions.push(submission),
            Ok(true) => {
                if !submission.draft_edited
                    && let Some(draft) =
                        drafts_mut(s, submission.review).get_mut(&submission.target)
                    && draft.text == submission.text
                    && !draft.is_composing()
                {
                    draft.clear();
                    CommandView::save_terminal_draft(s, submission.review, &submission.target);
                }
                changed = true;
            }
            Ok(false) | Err(oneshot::error::TryRecvError::Closed) => {
                let active = match (submission.review, navigation::Layout::shown(s)) {
                    (true, navigation::Layout::Review) => {
                        s.review_agent_route().map(|route| &route.target)
                    }
                    (false, navigation::Layout::Command | navigation::Layout::Today) => {
                        s.snapshot.selected.as_ref()
                    }
                    _ => None,
                };
                if active == Some(&submission.target) {
                    let message = if submission.draft_edited {
                        "Previous send unconfirmed. Check the terminal."
                    } else {
                        RETRY_HELP
                    };
                    tx.announce(message, rune::LiveRegion::Polite);
                }
                changed = true;
            }
        }
    }
    // A discarded command closes its receipt without waking Rune.
    if !s.compact_submissions.is_empty() {
        tx.wake_after(Duration::from_millis(100));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, el};

    #[test]
    fn an_unconfirmed_send_keeps_the_draft_and_a_receipt_clears_only_the_original_text() {
        let target = Target {
            session: "session:fixture".into(),
            block: "block:fixture".into(),
        };
        let mut runtime = Runtime::new(
            crate::init(),
            |_, _| el(),
            (390.0, 680.0),
            Env::new(true, 1.0),
        );
        for (confirmation, current_text, expected) in [
            (None, "draft", "draft"),
            (Some(false), "draft", "draft"),
            (Some(true), "edited while sending", "edited while sending"),
            (Some(true), "draft", ""),
        ] {
            let (reply, receipt) = oneshot::channel();
            runtime.update(|s, tx| {
                drafts_mut(s, false).insert(target.clone(), TextEdit::new(current_text));
                s.compact_submissions.push(Submission {
                    review: false,
                    target: target.clone(),
                    text: "draft".into(),
                    draft_edited: false,
                    receipt,
                });
                assert!(!poll(s, tx));
                assert_eq!(s.compact_drafts[&target].text, current_text);
                assert!(sending(s, false, &target));
            });
            if let Some(confirmation) = confirmation {
                reply.send(confirmation).unwrap();
            } else {
                drop(reply);
            }
            runtime.update(|s, tx| {
                assert!(poll(s, tx));
                assert_eq!(s.compact_drafts[&target].text, expected);
                assert!(!sending(s, false, &target));
            });
        }
    }

    #[test]
    fn a_delayed_receipt_keeps_a_draft_retyped_in_the_composer() {
        let target = Target {
            session: "session:fixture".into(),
            block: "block:fixture".into(),
        };
        let mut state = crate::init();
        state
            .compact_drafts
            .insert(target.clone(), TextEdit::new("again"));
        let mut runtime = Runtime::new(
            state,
            |s, _| {
                let (target, draft) = s.compact_drafts.iter().next().unwrap();
                crate::ui::terminal_composer_field(
                    "input",
                    "Terminal input",
                    "",
                    draft,
                    target,
                    false,
                    |_, _| {},
                )
            },
            (390.0, 680.0),
            Env::new(true, 1.0),
        );
        let (reply, receipt) = oneshot::channel();
        runtime.update(|s, tx| {
            s.compact_submissions.push(Submission {
                review: false,
                target: target.clone(),
                text: "again".into(),
                draft_edited: false,
                receipt,
            });
            tx.focus_when_shown("input", true);
        });
        for replacement in ["edited", "again"] {
            runtime.update(|s, _| {
                let draft = s.compact_drafts.get_mut(&target).unwrap();
                draft.set_selection(0, draft.text.len());
            });
            runtime.frame(0.0);
            runtime.paste(replacement);
            runtime.frame(0.0);
            assert_eq!(runtime.state.compact_drafts[&target].text, replacement);
        }
        reply.send(true).unwrap();
        runtime.update(|s, tx| {
            assert!(poll(s, tx));
            assert_eq!(s.compact_drafts[&target].text, "again");
        });
    }
}
