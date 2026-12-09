use std::{collections::HashMap, time::Duration};

use collie::{backend::Target, worker::TerminalInput};
use rune::{Key, TextEdit, Tx};
use tokio::sync::oneshot;

use crate::{
    State,
    command_ui::{CommandView, navigation},
};

pub(crate) struct Submission {
    review: bool,
    target: Target,
    text: String,
    receipt: oneshot::Receiver<bool>,
}

pub(crate) const RETRY_HELP: &str = "Send unconfirmed. Draft kept. Check the terminal before retrying.";

pub(crate) fn drafts_mut(s: &mut State, review: bool) -> &mut HashMap<Target, TextEdit> {
    if review {
        &mut s.compact_review_drafts
    } else {
        &mut s.compact_drafts
    }
}

pub(crate) fn sending(s: &State, review: bool, target: &Target) -> bool {
    s.compact_submissions
        .iter()
        .any(|send| send.review == review && &send.target == target)
}

pub(crate) fn submit(s: &mut State, review: bool, target: &Target, tx: &mut Tx) {
    if sending(s, review, target) {
        return;
    }
    let text = drafts_mut(s, review)
        .get(target)
        .map_or_else(String::new, |draft| draft.text.clone());
    if text.is_empty() {
        super::compact_key(s, review, Key::Enter.into(), tx);
        return;
    }
    let (reply, receipt) = oneshot::channel();
    if super::compact_input(s, review, tx, TerminalInput::Submit(text.clone(), reply)) {
        CommandView::mark_terminal_draft_unconfirmed(s, review, target);
        s.compact_submissions.push(Submission {
            review,
            target: target.clone(),
            text,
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
                if let Some(draft) = drafts_mut(s, submission.review).get_mut(&submission.target)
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
                    navigation::set_feedback(s, "Send unconfirmed. Check the terminal.".into(), tx);
                    tx.announce(RETRY_HELP, rune::LiveRegion::Polite);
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
}
