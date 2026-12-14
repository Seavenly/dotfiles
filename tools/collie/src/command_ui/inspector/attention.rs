use std::{collections::HashMap, rc::Rc};

use collie::{
    backend::{Block, Target},
    hq::{Agent, Question, Wait},
};
use rune::{Anim, El, GrowthSpec, Key, KeyEvent, Tx, col, el, row, text};

use super::{archived_target, recent, standing};
use crate::{
    State,
    command_ui::{Catalog, CommandView, Tab, navigation, pane_sizes},
    theme,
    ui::{
        chrome_button, color, controls::target_size, font, label, relative_age, terminal_for,
        unix_time, with_availability,
    },
};

pub(super) const OUTER_SCROLL: &str = "inspector-activity-scroll";
pub(super) const PARKED_TOGGLE: &str = "attention-parked-toggle";
const COMPACT_REQUESTS_WIDTH: f32 = 248.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum HintFocus {
    #[default]
    Hidden,
    Browse,
    Request,
    Item,
    Parked,
    Disclosure,
}

impl HintFocus {
    pub(super) fn at(key: &str) -> Self {
        match key {
            "inspector-activity" | "attention-all" | "attention-current" | standing::ACTIVE => {
                Self::Browse
            }
            PARKED_TOGGLE => Self::Parked,
            recent::DISCLOSURE | recent::CLOSED => Self::Disclosure,
            key if key.starts_with("question-card/") => Self::Request,
            key if key.starts_with("wait-card/") || key.starts_with("standing-agent/") => {
                Self::Item
            }
            _ => Self::Hidden,
        }
    }

    pub(super) fn hints(self, s: &State, escape: &str) -> Option<El> {
        let mut actions = vec![("↑↓", "Items")];
        match self {
            Self::Hidden => return None,
            Self::Browse if !has_focus_rows(s) => return None,
            Self::Browse => {}
            Self::Request => actions.extend([("↵", "Show"), ("X", "Dismiss")]),
            Self::Item => actions.push(("↵", "Show")),
            Self::Parked => actions.push((
                "↵",
                if s.command.preferences.parked_waits_collapsed {
                    "Expand"
                } else {
                    "Collapse"
                },
            )),
            Self::Disclosure => actions.push(("↵", "Toggle")),
        }
        if s.snapshot.selected.is_some() || s.command.preferences.attention_this_task {
            actions.push(("A", "Scope"));
        }
        crate::ui::key_hints(s, "attention-key-hints", &actions, escape)
            .map(|hints| hints.padding(8.0))
    }
}

fn narrow_activity(s: &State) -> bool {
    pane_sizes::width(s, pane_sizes::Pane::Inspector) < 226.0
}

pub(super) fn tracks(s: &State, target: &Target) -> bool {
    (!s.command.preferences.attention_this_task || s.snapshot.selected.as_ref() == Some(target))
        && !archived_target(s, target)
}

fn question_positions(s: &State) -> Vec<usize> {
    let items = &s.attention.questions;
    let mut positions: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| tracks(s, &item.target).then_some(index))
        .collect();
    positions.sort_by_key(|&index| (items[index].created, items[index].id.as_str()));
    positions
}

fn questions(s: &State) -> Vec<&Question> {
    question_positions(s)
        .into_iter()
        .map(|index| &s.attention.questions[index])
        .collect()
}

fn wait_positions(s: &State) -> Vec<usize> {
    let items = &s.attention.waits;
    let mut positions: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(index, wait)| tracks(s, &wait.target).then_some(index))
        .collect();
    positions.sort_by_key(|&index| {
        let wait = &items[index];
        let deadline = if wait.until == 0 {
            u64::MAX
        } else {
            wait.until
        };
        (!wait.ready, deadline, wait.id.as_str())
    });
    positions
}

fn waits_before_catch_up(s: &State, positions: &[usize]) -> usize {
    if s.command.preferences.attention_this_task {
        positions.len()
    } else {
        positions.partition_point(|&index| s.attention.waits[index].ready)
    }
}

pub(super) fn scope(s: &mut State, tx: &mut Tx, this_task: bool) {
    if s.command.preferences.attention_this_task != this_task {
        CommandView::change(s, move |prefs| prefs.attention_this_task = this_task);
        s.command.inspector.expanded_question = None;
        tx.focus_when_shown(
            if this_task {
                "attention-current"
            } else {
                "attention-all"
            },
            tx.by_keys(),
        );
        tx.scroll_to_instant(OUTER_SCROLL, 0.0, 0.0);
    }
}

fn card_key(id: &str) -> String {
    format!("question-card/{id}")
}

fn wait_key(id: &str) -> String {
    format!("wait-card/{id}")
}

enum FocusRow<'a> {
    Question(&'a str),
    Wait(&'a str),
    Update(&'a str),
    Disclosure(&'static str),
}

impl FocusRow<'_> {
    fn key(&self) -> String {
        match self {
            Self::Question(id) => card_key(id),
            Self::Wait(id) => wait_key(id),
            Self::Update(id) => standing::entry_key(id),
            Self::Disclosure(key) => (*key).to_owned(),
        }
    }
}

pub(super) fn move_focus(
    s: &mut State,
    event: &KeyEvent,
    tx: &mut Tx,
    current: Option<&str>,
) -> bool {
    // System Back returns to the drawer launcher. A hardware Escape still
    // cycles panes, even when an Activity card owns focus.
    if crate::system_back::is_back(event) && s.compact_drawer == Some(crate::ui::Drawer::Details) {
        return false;
    }
    if event.mods != Default::default() {
        return false;
    }
    let next = match &event.key {
        Key::Down => true,
        Key::Up => false,
        Key::Left | Key::Escape => {
            navigation::cycle_focus(s, tx);
            return true;
        }
        Key::Text(key) if key == "j" || key == "k" => key == "j",
        Key::Text(key) if key == "h" => {
            navigation::cycle_focus(s, tx);
            return true;
        }
        Key::Text(key) if key == "a" => {
            let local = !s.command.preferences.attention_this_task;
            if !tx.key_repeat() && (!local || s.snapshot.selected.is_some()) {
                scope(s, tx, local);
            }
            return true;
        }
        _ => return false,
    };
    let mut rows: Vec<_> = questions(s)
        .into_iter()
        .map(|question| FocusRow::Question(&question.id))
        .collect();
    let positions = wait_positions(s);
    let (ready, parked) = positions.split_at(waits_before_catch_up(s, &positions));
    let wait_row = |&index: &usize| {
        let wait = &s.attention.waits[index];
        (!wait.id.is_empty()).then_some(FocusRow::Wait(wait.id.as_str()))
    };
    rows.extend(ready.iter().filter_map(wait_row));
    if !s.command.preferences.attention_this_task {
        rows.extend(
            standing::entries(s)
                .into_iter()
                .map(|(_, agent)| FocusRow::Update(&agent.id)),
        );
        if !parked.is_empty() {
            rows.push(FocusRow::Disclosure(PARKED_TOGGLE));
            if !s.command.preferences.parked_waits_collapsed {
                rows.extend(parked.iter().filter_map(wait_row));
            }
        }
    }
    rows.extend(super::footer_keys(s).into_iter().map(FocusRow::Disclosure));
    let index = current.and_then(|current| rows.iter().position(|row| row.key() == current));
    let following = match (index, next) {
        (Some(index), true) => rows.get(index + 1),
        (Some(index), false) => index.checked_sub(1).and_then(|index| rows.get(index)),
        (None, true) => rows.first(),
        (None, false) => rows.last(),
    };
    let navigable = !rows.is_empty();
    match following {
        Some(FocusRow::Question(id)) => {
            let id = id.to_string();
            reveal(s, tx, &id);
        }
        Some(row) => {
            let key = row.key();
            s.command.inspector.expanded_question = None;
            focus_row(tx, &key, true);
        }
        None => {}
    }
    navigable
}

pub(super) fn reveal(s: &mut State, tx: &mut Tx, id: &str) {
    s.command.inspector.expanded_question = Some(id.to_owned());
    // Tapping a preview keeps it focused for a paired keyboard without
    // opening the shortcut strip or forcing a keyboard ring.
    let drawer = s.compact_drawer == Some(crate::ui::Drawer::Details);
    let ring = tx.by_keys() || !(drawer || tx.touch_tap());
    // The new focus lands after layout. Set its cues on this frame as well
    // so the old item's footer cannot flash during the handoff.
    s.command.inspector.activity_hint = if ring { HintFocus::Request } else { HintFocus::Hidden };
    focus_row(tx, &card_key(id), ring);
}

pub(super) fn reveal_wait(tx: &mut Tx, id: &str) {
    focus_row(tx, &wait_key(id), true);
}

fn focus_row(tx: &mut Tx, key: &str, ring: bool) {
    tx.focus_when_shown(key, ring);
    tx.scroll_into_view_in(OUTER_SCROLL, key);
}

fn disclosure(
    key: &'static str,
    title: &str,
    open: bool,
    action: impl Fn(&mut State, &mut Tx) + Clone + 'static,
) -> El {
    chrome_button(key, title, false, action.clone())
        .expanded(open)
        .on_key(move |s, event, tx| {
            if event.key == Key::Enter && event.mods == Default::default() {
                if !tx.key_repeat() {
                    action(s, tx);
                }
                true
            } else {
                move_focus(s, event, tx, Some(key))
            }
        })
}

fn open_wait(s: &mut State, tx: &mut Tx, id: &str) {
    if let Some(target) = s
        .attention
        .waits
        .iter()
        .find(|wait| {
            wait.id == id && tracks(s, &wait.target) && terminal_for(s, &wait.target).is_some()
        })
        .map(|wait| wait.target.clone())
    {
        s.open_terminal(&target, tx);
    }
    reveal_wait(tx, id);
}

fn open(s: &mut State, tx: &mut Tx, id: &str) {
    let drawer = s.compact_drawer == Some(crate::ui::Drawer::Details);
    open_request_terminal(s, tx, id);
    // A successful drawer jump already moved focus into the receiving terminal.
    if !drawer || s.compact_drawer == Some(crate::ui::Drawer::Details) {
        reveal(s, tx, id);
    }
}

pub(super) fn request_agent<'a>(s: &'a State, question: &Question) -> Option<&'a Agent> {
    let owner = question.agent.as_deref()?;
    s.attention.agents.iter().find(|agent| {
        agent.id == owner && agent.archived_at.is_none() && agent.target == question.target
    })
}

fn open_request_terminal(s: &mut State, tx: &mut Tx, id: &str) {
    let target = s
        .attention
        .questions
        .iter()
        .find(|question| {
            question.id == id
                && tracks(s, &question.target)
                && terminal_for(s, &question.target).is_some()
                && (question.agent.is_none() || request_agent(s, question).is_some())
        })
        .map(|question| question.target.clone());
    if let Some(target) = target {
        s.open_terminal(&target, tx);
        // An explicit prompt or terminal action outranks a saved report bookmark.
        #[cfg(collie_webview)]
        if s.html.open() && s.snapshot.selected.as_ref() == Some(&target) {
            s.hide_report();
            tx.focus_when_shown("terminal", false);
        }
    }
}

fn resolve(s: &mut State, tx: &mut Tx, id: &str) {
    let Some(worker) = &s.hq_worker else {
        return;
    };
    let items = questions(s);
    let Some(index) = items.iter().position(|item| item.id == id) else {
        return;
    };
    if let Err(error) = worker.resolve(id) {
        navigation::set_feedback(s, error.to_string(), tx);
        return;
    }
    if let Some(next) = items
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| items.get(i)))
    {
        let id = next.id.clone();
        reveal(s, tx, &id);
    } else {
        s.command.inspector.expanded_question = None;
        let key = if s.command.preferences.attention_this_task {
            "attention-current"
        } else {
            "attention-all"
        };
        tx.focus_when_shown(key, false);
    }
}

fn copy_request(s: &mut State, tx: &mut Tx, id: &str) {
    let Some(question) = questions(s).into_iter().find(|question| question.id == id) else {
        return;
    };
    tx.copy(crate::ui::question_details::clipboard_text(question));
    navigation::set_confirmation(s, "Request copied", "Request copied", tx);
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, id: &str) -> bool {
    if event.mods != Default::default() || tx.focused() == Some("attention-response") {
        return false;
    }
    let key = card_key(id);
    match &event.key {
        Key::Enter if tx.focused() == Some(key.as_str()) => {
            if !tx.key_repeat() {
                open(s, tx, id);
            }
            true
        }
        Key::Backspace | Key::Delete => {
            if !tx.key_repeat() {
                resolve(s, tx, id);
            }
            true
        }
        Key::Text(text) if text == "y" => {
            if !tx.key_repeat() {
                copy_request(s, tx, id);
            }
            true
        }
        Key::Text(text) if text == "x" => {
            if !tx.key_repeat() {
                resolve(s, tx, id);
            }
            true
        }
        _ => move_focus(s, event, tx, Some(&key)),
    }
}

pub(crate) fn has_visible_ages(s: &State) -> bool {
    let shows_next_wait =
        !s.command.preferences.attention_this_task && s.command.preferences.parked_waits_collapsed;
    super::Pane::Inspector.visible(s)
        && s.command.inspector.panel == super::Panel::Activity
        && crate::command_ui::showing_shell_workspace(s)
        && !s.today.open
        && (s.attention.questions.iter().any(|item| item.created > 0)
            || ((shows_next_wait || narrow_activity(s))
                && s.attention.waits.iter().any(|wait| {
                    let shown = if shows_next_wait {
                        wait.pr.is_none()
                    } else {
                        wait.deadline_label.is_some()
                    };
                    shown && wait.until > 0 && !wait.ready && tracks(s, &wait.target)
                }))
            || s.attention
                .agents
                .iter()
                .any(|agent| agent.archived_at.is_none() && agent.standing.is_some())
            || recent::has_visible_ages(s))
}

fn has_focus_rows(s: &State) -> bool {
    s.attention
        .questions
        .iter()
        .any(|item| tracks(s, &item.target))
        || s.attention
            .waits
            .iter()
            .any(|wait| !wait.id.is_empty() && tracks(s, &wait.target))
        || (!s.command.preferences.attention_this_task && !standing::entries(s).is_empty())
        || recent::disclosures(s).next().is_some()
}

fn origin_name<'a>(s: &'a State, target: &Target, origin: Option<&'a Block>) -> &'a str {
    s.active_terminal_agent(target)
        .map(|agent| agent.title.as_str())
        .or_else(|| origin.map(Block::display_name))
        .unwrap_or("Terminal unavailable")
}

/// One item on the inspector's flat surface: no fill or bar, only the space around it. Its
/// focus ring sits just outside the content so the text lines up with the section headings.
pub(super) fn card(content: El) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .radius(4.0)
        .child(content.grow(1.0).min_w(0.0))
}

/// The focus ring of a flat card, drawn a little outside its content.
pub(super) const CARD_RING: f32 = 4.0;

fn question_card(
    s: &State,
    question: &Question,
    now: u64,
    expanded: bool,
    number: Option<usize>,
    touch: bool,
) -> El {
    let target = &question.target;
    let origin = terminal_for(s, target);
    let approval = question.kind == "approval";
    let category = match question.kind.as_str() {
        "approval" => "Approval",
        "reply" => "Reply question",
        _ => "Question",
    };
    let id = &question.id;
    let current = s.snapshot.selected.as_ref() == Some(target);
    let owner = request_agent(s, question);
    // A live terminal may now belong to a different conversation.
    let unavailable = question.agent.is_some() && owner.is_none();
    let name = match owner {
        Some(agent) => agent.title.as_str(),
        None if unavailable => "Agent unavailable",
        None => origin_name(s, target, origin),
    };
    let number = number.filter(|_| !unavailable);
    let provider = owner.filter(|_| approval).map(Agent::provider_name);
    let grouped_body = expanded
        && question.details.as_ref().is_some_and(|details| {
            crate::ui::question_details::groups_are_body(details, &question.body)
        });
    let age = relative_age(question.created, now).map(|age| {
        text(age)
            .font(font(10.5, 500.0).mono())
            .color(color(theme::MUTED))
    });
    let drawer = s.compact_drawer == Some(crate::ui::Drawer::Details);
    let show_header = expanded || !current || unavailable || drawer;
    let show_name = unavailable
        || (!s.command.preferences.attention_this_task && (show_header || number.is_none()));
    let name_label = || {
        label(name)
            .key(format!("question-origin/{id}"))
            .min_w(0.0)
            .truncate()
            .help_when_truncated(name)
    };
    let header = row()
        .w_full()
        .min_w(0.0)
        .h(20.0)
        .gap(6.0)
        .items_center()
        .children(number.map(|number| {
            navigation::agent_number(number, name).key(format!("question-agent-number/{id}"))
        }));
    let body_text = provider
        .and_then(|provider| {
            let suffix = format!(" in the {provider} terminal.");
            question.body.strip_prefix("Approve ")?;
            question.body.strip_suffix(suffix.as_str())
        })
        .unwrap_or(&question.body);
    let body = text(body_text)
        .key(format!("question-body/{id}"))
        .help_when_truncated(&question.body)
        .font(font(12.0, 500.0))
        .color(color(theme::TEXT))
        .wrap();
    let mut actions = row()
        .gap(if touch { 6.0 } else { 2.0 })
        .min_w(0.0)
        .items_center();
    let mut has_actions = false;
    if expanded && origin.is_some() && (question.agent.is_none() || owner.is_some()) {
        let terminal_action = if current {
            "Focus terminal"
        } else {
            "Go to terminal"
        };
        let accessible = if approval {
            provider.map_or_else(
                || "Open prompt".to_owned(),
                |provider| format!("Open {provider} prompt"),
            )
        } else {
            terminal_action.to_owned()
        };
        let title = if approval {
            "Open prompt"
        } else if current {
            "Terminal"
        } else {
            "Open terminal"
        };
        let request = id.clone();
        has_actions = true;
        actions = actions.child(
            chrome_button(&format!("question-go/{id}"), title, false, move |s, tx| {
                open_request_terminal(s, tx, &request);
            })
            .press_on_return()
            .label(&accessible)
            .help(accessible)
            .h(target_size(touch, 20.0))
            .px(5.0),
        );
    }
    if question.review.is_some() && s.hq_expected() {
        let question_id = id.clone();
        has_actions = true;
        actions = actions.child(with_availability(
            chrome_button(
                &format!("question-review/{id}"),
                "View diff",
                false,
                move |s, tx| s.review_question(&question_id, tx),
            )
            .press_on_return()
            .h(target_size(touch, 20.0))
            .px(5.0),
            s.review.worker.is_some(),
        ));
    }
    if expanded && super::response::eligible(s, question) {
        actions = actions.child(super::response::button(question, touch));
    }
    if expanded
        && !approval
        && let Some(agent) = owner
        && origin.is_some()
    {
        #[cfg(collie_webview)]
        if let Some(report) = crate::reports::published(s, target) {
            let target = target.clone();
            let report_id = report.id.clone();
            let owner = agent.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("question-report/{id}"),
                    "Report",
                    false,
                    move |s, tx| {
                        if crate::reports::report_agent(s, &target) == Some(&owner)
                            && crate::reports::published(s, &target)
                                .is_some_and(|report| report.id == report_id)
                            && s.hq_worker.is_some()
                        {
                            s.show_task(&target, tx);
                            crate::local_html::show_linked_report(s, &target, &report_id);
                            crate::local_html::focus_returned_report(s, tx);
                        }
                    },
                )
                .press_on_return()
                .h(target_size(touch, 20.0))
                .px(5.0),
            );
        }
        if question.review.is_none()
            && let Some(link) = agent.review_pr.as_ref().or_else(|| {
                let mut links = s
                    .attention
                    .review_links
                    .iter()
                    .filter(|link| link.agent == agent.id);
                let key = &links.next()?.key;
                links.all(|link| link.key == *key).then_some(key)
            })
        {
            let target = target.clone();
            let owner = agent.id.clone();
            let pr = link.clone();
            actions = actions.child(with_availability(
                chrome_button(
                    &format!("question-changes/{id}"),
                    "Changes",
                    false,
                    move |s, tx| {
                        if s.active_terminal_agent(&target).is_some_and(|agent| {
                            agent.id == owner
                                && (agent.review_pr.as_ref() == Some(&pr)
                                    || s.attention
                                        .review_links
                                        .iter()
                                        .any(|link| link.agent == owner && link.key == pr))
                        }) && terminal_for(s, &target).is_some()
                        {
                            s.open_review_for(pr.clone(), target.clone(), tx);
                        }
                    },
                )
                .press_on_return()
                .help(link)
                .h(target_size(touch, 20.0))
                .px(5.0),
                s.review.worker.is_some(),
            ));
        }
    }
    if expanded && touch && !approval {
        let request = id.clone();
        actions = actions.child(
            chrome_button(
                &format!("question-copy/{id}"),
                "Copy",
                false,
                move |s, tx| {
                    copy_request(s, tx, &request);
                },
            )
            .label("Copy question and choices")
            .h(44.0)
            .min_w(44.0)
            .px(5.0),
        );
    }
    if expanded {
        let dismiss = id.clone();
        let dismiss_label = if approval {
            "Dismiss approval alert"
        } else {
            "Resolve question"
        };
        let dismiss_text = if approval { "Dismiss" } else { "Resolve" };
        has_actions = true;
        actions = actions.child(with_availability(
            chrome_button(
                &format!("question-resolve/{id}"),
                dismiss_text,
                false,
                move |s, tx| resolve(s, tx, &dismiss),
            )
            .press_on_return()
            .label(dismiss_label)
            .help(if approval {
                "Dismiss this alert only. The permission request stays in the terminal."
            } else {
                dismiss_label
            })
            .h(target_size(touch, 20.0))
            .px(5.0),
            s.hq_worker.is_some(),
        ));
    }
    let actions = has_actions.then(|| actions.key(format!("question-actions/{id}")));
    let (row_actions, header_actions) = if expanded || touch {
        (actions.map(|row| row.w_full().flex_wrap()), None)
    } else {
        let header_actions = actions.map(|actions| {
            actions
                .pin(None, Some(0.0), Some(0.0), None)
                .h(20.0)
                .pl(6.0)
                .fill(color(theme::PANEL))
                .group_opacity(0.0, 1.0)
        });
        (None, header_actions)
    };
    let mut content = col().w_full().min_w(0.0).gap(4.0);
    // In All, the sidebar number is a shortcut, not a substitute for the other task's name.
    if show_header {
        content = content
            .child(
                header
                    .child(
                        text(category)
                            .key(format!("question-category/{id}"))
                            .font(font(11.0, 550.0))
                            .color(color(if approval {
                                theme::WORKING
                            } else {
                                theme::MUTED
                            })),
                    )
                    .child(if show_name {
                        name_label().grow(1.0)
                    } else {
                        el().grow(1.0)
                    })
                    .children(age)
                    .children((touch && !expanded).then(|| {
                        text("▸")
                            .key(format!("question-expand/{id}"))
                            .font(font(13.0, 550.0))
                            .color(color(theme::MUTED))
                    }))
                    .children(header_actions),
            )
            .children((!grouped_body).then(|| {
                if expanded {
                    body
                } else {
                    body.key(format!("question-preview/{id}")).max_lines(2)
                }
            }));
    } else {
        let age = age
            .filter(|_| !narrow_activity(s))
            .map(|age| age.group_opacity(1.0, 0.0));
        content = content.child(
            header
                .gap(5.0)
                .child(
                    text(if approval { "!" } else { "?" })
                        .font(font(11.0, 600.0).mono())
                        .color(color(theme::MUTED)),
                )
                .children(show_name.then(|| name_label().max_w(68.0).shrink()))
                .child(
                    body.key(format!("question-preview/{id}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .max_lines(2)
                        .help_when_truncated(&question.body),
                )
                .children(age)
                .children(header_actions),
        );
    }
    if let Some(details) = &question.details {
        content = content.child(crate::ui::question_details::view(details, id, expanded));
    }
    let mut content = content.children(row_actions);
    if expanded && !touch {
        content = content.children(super::response::editor(s, question));
    }
    let local = id.clone();
    let keyboard = id.clone();
    let source = number.map_or_else(
        || name.to_owned(),
        |number| format!("agent {number}, {name}"),
    );
    card(content)
        .items_center()
        .min_h(target_size(touch, 0.0))
        .key(card_key(id))
        .role("button")
        .expanded(expanded)
        .label(format!("{category} from {source}. {}", question.body))
        .help(if touch && !expanded {
            "Preview this request and its actions without switching tasks"
        } else {
            "Up or Down to move. Return to show the task. Y to copy. X to resolve or dismiss."
        })
        .focus_ring(1.0, CARD_RING, color(theme::LINK))
        .focusable(true)
        .hover_group()
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .on_press_tx(crate::journal::press(
            "question-card",
            move |s: &mut State, tx| {
                // Browsing requests by touch must not acknowledge another agent's reply.
                if s.compact_drawer == Some(crate::ui::Drawer::Details) || tx.touch_tap() {
                    reveal(s, tx, &local);
                } else {
                    open(s, tx, &local);
                }
            },
        ))
        .on_key(move |s, event, tx| key(s, event, tx, &keyboard))
}

fn time_until(deadline: u64, now: u64) -> String {
    let remaining = deadline.saturating_sub(now);
    match remaining {
        0 => "Due now".into(),
        1..=3_599 => format!("in {}m", remaining.div_ceil(60)),
        3_600..=86_399 => {
            let (hours, minutes) = (remaining / 3_600, remaining % 3_600 / 60);
            if minutes == 0 {
                format!("in {hours}h")
            } else {
                format!("in {hours}h {minutes}m")
            }
        }
        _ => {
            let (days, hours) = (remaining / 86_400, remaining % 86_400 / 3_600);
            if hours == 0 {
                format!("in {days}d")
            } else {
                format!("in {days}d {hours}h")
            }
        }
    }
}

fn wait_deadline(wait: &Wait, deadline: &str, relative: bool, now: u64) -> El {
    let caption = if relative {
        time_until(wait.until, now)
    } else {
        deadline.to_owned()
    };
    text(&caption)
        .key(format!("wait-deadline/{}", wait.id))
        .font(font(11.0, 500.0))
        .color(color(theme::MUTED))
        .label(if relative {
            format!("{caption}. Until {deadline}")
        } else {
            format!("Until {deadline}")
        })
        .help(format!("Until {deadline}"))
}

fn repeats_timed_wait(wait: &Wait, result: &str) -> bool {
    wait.ready
        && wait.pr.is_none()
        && wait.deadline_label.is_some()
        && wait
            .local_time
            .as_deref()
            .and_then(|local| local.rsplit_once(' '))
            .is_some_and(|(_, clock)| {
                result
                    .strip_prefix(&wait.note)
                    .and_then(|rest| rest.strip_prefix(" · "))
                    == Some(clock)
            })
}

fn wait_card(s: &State, wait: &Wait, now: u64, touch: bool) -> El {
    let target = &wait.target;
    let origin = terminal_for(s, target);
    let owner = s
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == target && agent.archived_at.is_none())
        .map(|agent| agent.id.as_str());
    let shown = super::links::note_text(s, owner, &wait.note);
    // The link the wait is on, else one its note names (a wait saved before waits kept one).
    let linked = wait
        .link
        .as_deref()
        .map(|url| (url, wait.link_title.as_deref().unwrap_or(url)))
        .or_else(|| {
            super::links::in_note(s, owner, &wait.note)
                .map(|link| (link.url.as_str(), link.title.as_str()))
        });
    let name = origin_name(s, target, origin);
    let current = s.snapshot.selected.as_ref() == Some(target);
    let header_deadline = wait
        .deadline_label
        .as_deref()
        .filter(|_| !wait.ready && wait.pr.is_none() && wait.until != 0 && origin.is_some());
    let compact_note = !current && header_deadline.is_some();
    let emphasis = if wait.ready {
        theme::DONE
    } else {
        theme::MUTED
    };
    let heading = row()
        .min_w(0.0)
        .items_center()
        .gap(6.0)
        .child(
            text(name)
                .font(font(12.0, 600.0))
                .color(color(theme::TEXT))
                .min_w(0.0)
                .grow(1.0)
                .truncate()
                .help_when_truncated(name),
        )
        .children(header_deadline.map(|deadline| wait_deadline(wait, deadline, true, now)))
        .children(
            wait.ready
                .then(|| text("Ready").font(font(11.0, 650.0)).color(color(emphasis))),
        );
    let note = || {
        text(shown.as_ref())
            .font(font(12.0, 500.0))
            .color(color(theme::TEXT))
    };
    let mut entry = col().gap(5.0).min_w(0.0).child(heading);
    if !compact_note {
        let note = note().wrap();
        entry = entry.child(if current || wait.ready {
            note
        } else {
            note.max_lines(2).help_when_truncated(&wait.note)
        });
    }
    let status = wait
        .result
        .as_deref()
        .filter(|result| !repeats_timed_wait(wait, result))
        .or(wait.watch_error.as_deref())
        .or(wait.preparing.then_some("Reading GitHub status…"));
    if let Some(status) = status {
        let tone = if wait.watch_error.is_some() && !wait.ready {
            theme::WORKING
        } else {
            emphasis
        };
        entry = entry.child(
            text(status)
                .font(font(11.0, 500.0))
                .color(color(tone))
                .wrap(),
        );
    }

    let mut controls = row()
        .key(format!("wait-details/{}", wait.id))
        .min_w(0.0)
        .items_center()
        .flex_wrap()
        .gap(6.0);
    if let Some(pr) = &wait.pr {
        let key = pr.clone();
        let origin = target.clone();
        controls = controls.child(
            label(format!(
                "{pr} · {}",
                wait.condition.unwrap_or_default().label()
            ))
            .wrap(),
        );
        if s.hq_expected() {
            controls = controls.child(with_availability(
                chrome_button(
                    &format!("wait-review/{}", wait.id),
                    "View PR",
                    false,
                    move |s, tx| s.open_review_for(key.clone(), origin.clone(), tx),
                )
                .press_on_return()
                .h(target_size(touch, 25.0))
                .px(6.0),
                s.review.worker.is_some(),
            ));
        }
    } else if wait.until == 0 {
        controls = controls.child(label("Until cleared"));
    } else if let Some(deadline) = &wait.deadline_label {
        let summary = if compact_note {
            note()
                .key(format!("wait-note/{}", wait.id))
                .help_when_truncated(&wait.note)
                .truncate()
        } else if header_deadline.is_none() {
            wait_deadline(wait, deadline, narrow_activity(s) && !wait.ready, now).truncate()
        } else {
            el()
        };
        controls = controls.child(summary.w(0.0).min_w(0.0).grow(1.0));
    }
    if let Some((url, title)) = linked {
        let help = url.to_owned();
        let url = url.to_owned();
        controls = controls.child(
            chrome_button(
                &format!("wait-link/{}", wait.id),
                "Open link",
                false,
                move |s, tx| {
                    if let Err(error) = tx.open_url(&url) {
                        navigation::set_feedback(s, error.to_string(), tx);
                    }
                },
            )
            .press_on_return()
            .h(target_size(touch, 25.0))
            .px(6.0)
            .label(format!("Open {title}"))
            .help(help),
        );
    }
    if !wait.id.is_empty() {
        let id = wait.id.clone();
        let target = target.clone();
        let action = match (origin.is_some(), wait.ready) {
            (true, true) => "Return to task",
            (true, false) => "Return now",
            (false, _) => "Clear wait",
        };
        controls = controls.child(with_availability(
            chrome_button(&format!("wait-return/{id}"), action, false, move |s, tx| {
                s.return_from_wait(&id, &target, tx)
            })
            .press_on_return()
            .h(target_size(touch, 25.0))
            .px(6.0),
            s.hq_worker.is_some(),
        ));
    }
    entry = entry.child(controls);
    let card = card(entry);
    if wait.id.is_empty() {
        return card;
    }
    let key = wait_key(&wait.id);
    let id = wait.id.clone();
    let pressed = id.clone();
    card.key(&key)
        .role("button")
        .label(format!("Wait for {name} · {}", wait.note))
        .help("Show the waiting terminal")
        .focusable(true)
        .focus_ring(1.0, CARD_RING, color(theme::LINK))
        .on_press_tx(crate::journal::press(
            "wait-card",
            move |s: &mut State, tx| open_wait(s, tx, &pressed),
        ))
        .on_key(move |s: &mut State, event, tx| {
            if event.key == Key::Enter
                && event.mods == Default::default()
                && tx.focused() == Some(key.as_str())
            {
                if !tx.key_repeat() {
                    open_wait(s, tx, &id);
                }
                true
            } else {
                move_focus(s, event, tx, Some(&key))
            }
        })
}

pub(super) fn scope_buttons(s: &State, compact: bool, touch: bool) -> El {
    let this_task = s.command.preferences.attention_this_task;
    let mut buttons = row().gap(4.0).items_center();
    for (current, key, title) in [
        (false, "attention-all", "All"),
        (
            true,
            "attention-current",
            if compact { "Task" } else { "This task" },
        ),
    ] {
        let active = this_task == current;
        buttons = buttons.child(
            chrome_button(key, title, active, move |s, tx| scope(s, tx, current))
                .press_on_return()
                .on_key(|s, event, tx| move_focus(s, event, tx, None))
                .label(if current { "This task" } else { "All tasks" })
                .checked(active)
                .h(target_size(touch, 24.0))
                .min_w(target_size(touch, 0.0))
                .px(6.0)
                .disabled(current && s.snapshot.selected.is_none()),
        );
    }
    buttons
}

pub(super) fn view(s: &State, catalog: &Catalog<'_>, touch: bool) -> El {
    let this_task = s.command.preferences.attention_this_task;
    let now = unix_time();
    let mut panel = col().key("attention-queue").gap(6.0).w_full().min_w(0.0);
    let question_positions: Rc<[usize]> = question_positions(s).into();
    let questions: Vec<_> = question_positions
        .iter()
        .map(|&index| &s.attention.questions[index])
        .collect();
    let wait_positions = wait_positions(s);
    let numbers = if !this_task && s.command.sidebar_visible() {
        navigation::agents(s, catalog)
            .map(Tab::id)
            .take(9)
            .enumerate()
            .map(|(index, target)| (target, index + 1))
            .collect()
    } else {
        HashMap::new()
    };
    let mut active = standing::active(s, now);
    let updates = (!this_task)
        .then(|| standing::other_tasks(s, now, &questions, &numbers))
        .flatten();
    let team = super::team::active(s, catalog);
    let has_activity = active.is_some() || updates.is_some() || team.is_some();
    if !this_task {
        panel = panel.children(super::away::view(s, touch));
    }
    if this_task {
        panel = panel.children(active.take());
    }
    if !s.attention_loaded
        && let Some(error) = &s.hq_error
    {
        panel = panel.child(label(error).wrap());
    } else if questions.is_empty() && wait_positions.is_empty() && !has_activity {
        panel = panel.child(
            label(if this_task {
                "No questions or waits for this task."
            } else {
                "No open questions or waits."
            })
            .wrap(),
        );
    }
    if !questions.is_empty() {
        panel = panel.child(
            super::section_heading(
                "Waiting on you",
                questions.len(),
                theme::BLOCKED,
                "Oldest requests first",
            )
            .key("attention-requests-heading"),
        );
        let current = s.snapshot.selected.as_ref();
        let requested = s.command.inspector.expanded_question.as_deref();
        let expand_all_for_task = this_task
            && pane_sizes::width(s, pane_sizes::Pane::Inspector) >= COMPACT_REQUESTS_WIDTH;
        let expanded = requested
            .filter(|id| questions.iter().any(|item| item.id == *id))
            .or_else(|| {
                questions
                    .iter()
                    .find(|item| Some(&item.target) == current)
                    .map(|item| item.id.as_str())
            })
            .map(str::to_owned);
        let keys = Rc::clone(&question_positions);
        let shortcuts = numbers.clone();
        panel = panel.child(
            col()
                .key("attention-questions")
                .w_full()
                .gap(12.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    question_positions.len(),
                    32.0,
                    move |s: &State, row| card_key(&s.attention.questions[keys[row]].id).into(),
                    move |s: &State, row| {
                        let item = &s.attention.questions[question_positions[row]];
                        question_card(
                            s,
                            item,
                            now,
                            expand_all_for_task || expanded.as_deref() == Some(item.id.as_str()),
                            shortcuts.get(&item.target).copied(),
                            touch,
                        )
                    },
                )
                .virtual_overscan(1.0, 0.6),
        );
    }
    if !this_task {
        panel = panel.children(active);
    }
    let (ready, parked) = wait_positions.split_at(waits_before_catch_up(s, &wait_positions));
    let (heading, help) = if this_task {
        ("Waits", "Ready waits, then upcoming deadlines")
    } else {
        ("Ready waits", "Tasks ready to return to")
    };
    panel
        .children((!ready.is_empty()).then(|| {
            wait_section(
                "attention-waits",
                super::section_heading(heading, ready.len(), theme::MUTED, help),
                ready,
                now,
                true,
                touch,
            )
        }))
        .children(team)
        .children(updates)
        .children(parked_waits(s, parked, now, touch))
}

fn parked_waits(s: &State, positions: &[usize], now: u64, touch: bool) -> Option<El> {
    if positions.is_empty() {
        return None;
    }
    let open = !s.command.preferences.parked_waits_collapsed;
    let count = positions.len();
    let chevron = if open { "▾" } else { "▸" };
    let toggle = disclosure(
        PARKED_TOGGLE,
        &format!("{chevron} Parked waits · {count}"),
        open,
        |s, _| {
            CommandView::change(s, |prefs| {
                prefs.parked_waits_collapsed = !prefs.parked_waits_collapsed;
            });
            s.command.inspector.expanded_question = None;
        },
    )
    .h(target_size(touch, 23.0))
    .px(5.0)
    .label(format!("Parked waits ({count})"))
    .help("Upcoming deadlines, then waits without a deadline");
    let mut heading = row().w_full().gap(5.0).items_center().child(toggle);
    if !open
        && let Some(next) = positions
            .iter()
            .map(|&index| &s.attention.waits[index])
            .find(|wait| wait.until > 0 && wait.pr.is_none())
    {
        let time = time_until(next.until, now);
        let caption = if narrow_activity(s) || next.until <= now {
            time
        } else {
            format!("Next {time}")
        };
        let help = next.deadline_label.as_deref().map_or_else(
            || "Next timed wait".to_owned(),
            |deadline| format!("Next timed wait due {deadline}"),
        );
        heading = heading.child(el().grow(1.0)).child(
            text(caption)
                .key("attention-next-parked-deadline")
                .font(font(11.0, 500.0))
                .color(color(theme::MUTED))
                .min_w(0.0)
                .truncate()
                .help(help),
        );
    }
    Some(wait_section(
        "attention-parked-waits",
        heading,
        positions,
        now,
        open,
        touch,
    ))
}

fn wait_section(
    key: &'static str,
    heading: El,
    positions: &[usize],
    now: u64,
    open: bool,
    touch: bool,
) -> El {
    col()
        .key(format!("{key}-section"))
        .w_full()
        .gap(8.0)
        .child(heading)
        .children(open.then(|| {
            let positions: Rc<[usize]> = positions.into();
            let keys = Rc::clone(&positions);
            col()
                .key(key)
                .w_full()
                .gap(12.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    positions.len(),
                    65.0,
                    move |s: &State, row| {
                        let wait = &s.attention.waits[keys[row]];
                        if wait.id.is_empty() {
                            format!(
                                "wait-terminal/{}/{}",
                                wait.target.session, wait.target.block
                            )
                            .into()
                        } else {
                            wait_key(&wait.id).into()
                        }
                    },
                    move |s: &State, row| {
                        wait_card(s, &s.attention.waits[positions[row]], now, touch)
                    },
                )
                .virtual_overscan(1.0, 0.6)
        }))
}
