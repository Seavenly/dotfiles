//! Reading and opening the current Review companion's requests.
use collie::hq::Question;
use rune::{El, ScrollSpec, Tx, col, row, text};

use super::{Detail, agent, subhead};
use crate::{
    State, theme,
    ui::{chrome_button, color, divider},
};

pub(super) const QUESTION_LIST: &str = "review-question-list";

pub(super) fn card_key(id: &str) -> String {
    format!("review-ask/{id}")
}

pub(crate) fn owns_focus(key: &str) -> bool {
    key == QUESTION_LIST
        || key.starts_with("review-ask/")
        || key.starts_with("review-question/")
        || key.starts_with("review-question-details/")
}

pub(crate) fn sync_focus(s: &mut State, tx: &mut Tx) {
    if !s.review.open {
        return;
    }
    if s.review
        .expanded_question
        .as_deref()
        .is_some_and(|id| !has_details(s, id))
    {
        s.review.expanded_question = None;
    }
    let Some(focused) = tx.focused().filter(|key| owns_focus(key)) else {
        return;
    };
    if for_companion(s).next().is_some() {
        if let Some((action, id)) = focused.split_once('/')
            && !for_companion(s).any(|question| {
                question.id == id
                    && match action {
                        "review-question" => question.review.is_some(),
                        "review-question-details" => question.details.is_some(),
                        _ => true,
                    }
            })
        {
            tx.focus_when_shown(QUESTION_LIST, tx.focus_visible());
        }
        return;
    }

    #[cfg(collie_webview)]
    if s.html.in_review() {
        crate::local_html::focus_returned_report(s, tx);
        return;
    }
    let fallback = if matches!(s.review.detail, Detail::Diff(_)) {
        s.review.patch_keyboard_target()
    } else {
        "review-queue-toggle"
    };
    tx.focus_when_shown(fallback, tx.focus_visible());
}

pub(super) fn toggle(s: &State, compact: bool, touch: bool) -> Option<El> {
    let count = for_companion(s).count();
    if count == 0 {
        return None;
    }
    let open = s.review.questions_visible();
    let title = if compact {
        format!("? {count}")
    } else {
        format!("Questions {count}")
    };
    let verb = if open { "Hide" } else { "Show" };
    let description = format!("{verb} agent questions ({count})");
    let help = if open {
        description.clone()
    } else {
        "Open questions and read with Page Up and Page Down".into()
    };
    Some(
        chrome_button(agent::QUESTIONS_TOGGLE, &title, open, |s, tx| {
            s.toggle_review_questions(tx);
        })
        .press_on_return()
        .h(crate::ui::controls::target_size(touch, 27.0))
        .min_w(crate::ui::controls::target_size(touch, 0.0))
        .label(&description)
        .help(help)
        .shortcut_hint("q in diff")
        .expanded(open),
    )
}

impl State {
    pub(super) fn toggle_review_questions(&mut self, tx: &mut Tx) -> bool {
        if for_companion(self).next().is_none() {
            return false;
        }
        if tx.key_repeat() {
            tx.live_only();
        } else {
            let visible = !(self.review.show_agent && self.review.questions_visible());
            self.review.set_questions_visible(visible);
            if self.review.report_files.is_none() {
                crate::command_ui::CommandView::save_review_questions_visibility(self, visible);
            }
            if visible && !self.review.show_agent {
                self.review.show_agent = true;
                self.sync_review_previews();
            }
            if visible && tx.by_keys() {
                tx.focus_when_shown(QUESTION_LIST, true);
            }
            tx.announce(
                if visible {
                    "Agent questions shown"
                } else {
                    "Agent questions hidden"
                },
                rune::LiveRegion::Polite,
            );
        }
        true
    }
}

pub(super) fn for_companion(s: &State) -> impl Iterator<Item = &Question> {
    let target = s.review_companion().map(agent::Companion::target);
    let key = s.review.selection_key();
    s.attention.questions.iter().filter(move |question| {
        Some(&question.target) == target
            && question
                .review
                .as_ref()
                .is_none_or(|focus| Some(focus.key.as_str()) == key)
    })
}

fn has_details(s: &State, id: &str) -> bool {
    for_companion(s).any(|question| question.id == id && question.details.is_some())
}

fn question_pane_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.key != rune::Key::Escape || event.mods != Default::default() {
        return false;
    }
    if tx.key_repeat() {
        tx.live_only();
        return true;
    }
    dismiss(s, tx)
}

pub(super) fn dismiss(s: &mut State, tx: &mut Tx) -> bool {
    if !s.review.questions_visible() || for_companion(s).next().is_none() {
        return false;
    }
    let keep_composer_focus = tx.focus_within("compact-composer");
    if let Some(id) = s.review.expanded_question.take()
        && has_details(s, &id)
    {
        if !keep_composer_focus {
            tx.focus_when_shown(format!("review-question-details/{id}"), true);
        }
    } else if s.toggle_review_questions(tx) && !keep_composer_focus {
        if matches!(s.review.detail, Detail::Diff(_)) {
            tx.focus_when_shown(agent::QUESTIONS_TOGGLE, true);
        } else {
            s.focus_review_agent(tx);
        }
    }
    true
}

pub(crate) fn android_back(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    crate::system_back::is_back(event)
        && s.review.open
        && s.review.show_agent
        && s.compact_layout
        && s.active_compact_review_pane() == super::CompactPane::Agent
        && !crate::command_ui::workspace_overlay_open(s)
        && !super::drafts::open(s)
        && !super::files::open(s)
        && dismiss(s, tx)
}

pub(super) fn view(s: &State) -> Option<El> {
    if !s.review.questions_visible() {
        return None;
    }
    let mut questions = for_companion(s).peekable();
    questions.peek()?;
    let mut cards = col().w_full().min_w(0.0).gap(6.0).padding(8.0);
    for (index, question) in questions.enumerate() {
        if index > 0 {
            cards = cards.child(divider());
        }
        let expanded = s.review.expanded_question.as_ref() == Some(&question.id);
        let has_actions = question.review.is_some() || question.details.is_some();
        let mut card = col()
            .key(card_key(&question.id))
            .focusable(true)
            .tab_index(if has_actions { -1 } else { 0 })
            .focus_ring(1.0, 0.0, color(theme::LINK))
            .label(&question.body)
            .w_full()
            .gap(5.0)
            .child(
                text(&question.body)
                    .font(crate::ui::type_scale::control())
                    .color(color(theme::TEXT))
                    .wrap(),
            );
        let mut actions = row().items_center().gap(4.0).flex_wrap();
        if let Some(focus) = &question.review {
            let focus = focus.clone();
            actions = actions.child(
                chrome_button(
                    &format!("review-question/{}", question.id),
                    "Jump to change",
                    false,
                    move |s, tx| s.focus_question(focus.clone(), tx),
                )
                .h(25.0)
                .press_on_return(),
            );
        }
        if question.details.is_some() {
            let id = question.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("review-question-details/{}", question.id),
                    if expanded { "Hide details" } else { "Details" },
                    expanded,
                    move |s, _| {
                        if has_details(s, &id) {
                            let visible = &mut s.review.expanded_question;
                            *visible = (visible.as_ref() != Some(&id)).then(|| id.clone());
                        }
                    },
                )
                .h(25.0)
                .press_on_return()
                .expanded(expanded),
            );
        }
        if has_actions {
            card = card.child(actions);
        }
        if let Some(details) = &question.details {
            card = card.child(crate::ui::question_details::view(
                details,
                &question.id,
                expanded,
            ));
        }
        cards = cards.child(card);
    }
    Some(
        col()
            .key("review-agent-questions")
            .role("group")
            .label("Agent questions")
            .on_key(question_pane_key)
            .w(0.0)
            .grow(0.7)
            .min_w(0.0)
            .min_h(0.0)
            .fill(color(theme::PANEL))
            .child(
                row()
                    .h(if s.review.compact_patch { 30.0 } else { 37.0 })
                    .px(12.0)
                    .items_center()
                    .fill(color(theme::CHROME))
                    .child(
                        subhead(
                            if s.review.agent_header_width == agent::HeaderWidth::Tight {
                                "Questions"
                            } else {
                                "Agent questions"
                            },
                        )
                        .color(color(theme::PROSE)),
                    ),
            )
            .child(divider())
            .child(
                col()
                    .key(QUESTION_LIST)
                    .role("region")
                    .label("Read agent questions")
                    .focusable(true)
                    .focus_ring(1.0, -1.0, color(theme::PANE_FOCUS))
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(cards),
            ),
    )
}
