use std::fmt::Write as _;

use rune::{El, Tx, col, row, text};

use super::{
    Anchor, Kind, LIST, MAX_BODY, Note, Page, Panel, SourcePosition, agent, close, current_source,
    draft_action, excerpt::MAX_EXCERPT, matches_draft, prepare, question, question_context,
    terminal_prompt,
};
use crate::{
    State,
    command_ui::navigation,
    theme,
    ui::{color, font, label, primary_button},
};

const PREPARE: &str = "review-draft-batch-prepare";
// Keep a combined paste within the existing body and excerpt budgets.
const MAX_PROMPT: usize = MAX_BODY + MAX_EXCERPT;

pub(super) struct Preview {
    owner: String,
    recipient: String,
    prompt: String,
    count: usize,
    pub(super) error: Option<&'static str>,
}

struct Plan {
    owner: String,
    request: agent::Request,
    recipient: String,
    prompt: String,
}

fn saved_owner(note: &Note) -> Option<&str> {
    if note.kind != Kind::Question {
        return None;
    }
    Some(note.conversation.as_ref()?.owner.as_str())
}

pub(super) fn can_mark(s: &State, note: &Note) -> bool {
    saved_owner(note).is_some_and(|owner| s.live_review_conversation(owner).is_some())
        && current_source(s, &note.anchor)
}

fn feedback(s: &mut State, tx: &mut Tx, message: &'static str) {
    navigation::set_feedback(s, message.into(), tx);
    tx.announce(message, rune::LiveRegion::Polite);
}

pub(super) fn toggle(s: &mut State, anchor: &Anchor, tx: &mut Tx) -> bool {
    let Some(panel) = &s.review.draft_panel else {
        return false;
    };
    if let Some(index) = panel.marked.iter().position(|marked| marked == anchor) {
        if let Some(panel) = &mut s.review.draft_panel {
            panel.marked.remove(index);
        }
        return true;
    }
    let notes = s.command.review_drafts();
    let Some(note) = notes.get(anchor).filter(|note| can_mark(s, note)) else {
        tx.live_only();
        return true;
    };
    if panel
        .marked
        .first()
        .and_then(|first| notes.get(first))
        .and_then(saved_owner)
        .is_some_and(|owner| Some(owner) != saved_owner(note))
    {
        feedback(s, tx, "Select questions for the same conversation.");
        return true;
    }
    if let Some(panel) = &mut s.review.draft_panel {
        panel.marked.push(anchor.clone());
    }
    true
}

pub(super) fn clear(s: &mut State, tx: &mut Tx) {
    if let Some(panel) = &mut s.review.draft_panel {
        panel.marked.clear();
        tx.focus_when_shown(LIST, tx.by_keys());
    }
}

fn plan(s: &State, marked: &[Anchor]) -> Result<Plan, &'static str> {
    let mut destination: Option<(String, agent::Request, String)> = None;
    let mut prompt = "Review questions\n\n".to_owned();
    for (index, anchor) in marked.iter().enumerate() {
        let note = s
            .command
            .review_drafts()
            .get(anchor)
            .filter(|_| matches_draft(s, anchor))
            .ok_or("A selected question is no longer available.")?;
        let owner = saved_owner(note).ok_or("A selected draft has no saved conversation.")?;
        if !current_source(s, anchor)
            || (anchor
                .excerpt
                .as_ref()
                .and_then(super::Excerpt::report_id)
                .is_none()
                && s.review.pending)
        {
            return Err("A selected question has an earlier source. Open its draft to review it.");
        }
        let context = question_context(s, anchor)
            .ok_or("The original source of a selected question is unavailable.")?;
        let resolved = question(s, anchor, context);
        let (request, recipient) = resolved
            .recipient
            .filter(|(request, _)| request.owner() == Some(owner))
            .ok_or("A selected conversation is disconnected.")?;
        if let Some((first, first_request, _)) = &destination {
            if first != owner || first_request.target != request.target {
                return Err("Select questions for the same conversation.");
            }
        } else {
            destination = Some((owner.to_owned(), request, recipient));
        }
        let _ = write!(
            prompt,
            "{}. {}\n\n{}\n\n",
            index + 1,
            note.body,
            resolved.context
        );
        if terminal_prompt(&prompt).len() > MAX_PROMPT {
            return Err("These questions are too long for one message. Prepare fewer at a time.");
        }
    }
    let (owner, request, recipient) = destination.ok_or("Select a saved question first.")?;
    Ok(Plan {
        owner,
        request,
        recipient,
        prompt,
    })
}

pub(super) fn preview(s: &mut State, tx: &mut Tx) -> bool {
    let Some(panel) = &s.review.draft_panel else {
        return false;
    };
    if panel.marked.is_empty() {
        return false;
    }
    let marked = panel.marked.clone();
    let plan = match plan(s, &marked) {
        Ok(plan) => plan,
        Err(error) => {
            feedback(s, tx, error);
            return true;
        }
    };
    if let Some(panel) = &mut s.review.draft_panel {
        panel.page = Page::Batch(Preview {
            owner: plan.owner,
            recipient: plan.recipient,
            prompt: plan.prompt,
            count: marked.len(),
            error: None,
        });
        tx.focus_when_shown(PREPARE, true);
    }
    true
}

fn confirm(s: &mut State, tx: &mut Tx) {
    let Some(Panel {
        marked,
        page: Page::Batch(preview),
        preparing: None,
        ..
    }) = &s.review.draft_panel
    else {
        return;
    };
    let position = marked
        .first()
        .and_then(|anchor| SourcePosition::capture(s, anchor));
    let error = match plan(s, marked) {
        Ok(plan) if plan.owner == preview.owner && plan.prompt == preview.prompt => {
            prepare(s, &plan.request, &plan.prompt, position, tx).err()
        }
        Ok(_) => Some("A selected question changed. Return to Drafts to review it."),
        Err(error) => Some(error),
    };
    if let Some(error) = error {
        tx.announce(error, rune::LiveRegion::Polite);
        if let Some(Panel {
            page: Page::Batch(preview),
            ..
        }) = &mut s.review.draft_panel
        {
            preview.error = Some(error);
        }
    }
}

pub(super) fn view(preview: &Preview) -> (&'static str, El, El) {
    let summary = if preview.count == 1 {
        format!("One question for {}", preview.recipient)
    } else {
        format!("{} questions for {}", preview.count, preview.recipient)
    };
    (
        "Prepare review questions",
        col()
            .w_full()
            .min_w(0.0)
            .padding(14.0)
            .gap(10.0)
            .child(label(summary).wrap())
            .child(label("Press Enter in the agent terminal when you're ready to send.").wrap())
            .child(
                text(preview.prompt.trim())
                    .font(font(13.0, 450.0))
                    .color(color(theme::TEXT))
                    .selectable(true)
                    .wrap(),
            ),
        row()
            .items_center()
            .flex_wrap()
            .gap(7.0)
            .children(
                preview
                    .error
                    .map(|error| label(error).wrap().color(color(theme::WORKING))),
            )
            .child(draft_action("review-draft-batch-back", "Back", close))
            .child(primary_button(PREPARE, "Prepare in agent", confirm)),
    )
}
