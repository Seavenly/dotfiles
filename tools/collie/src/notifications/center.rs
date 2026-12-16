use std::{collections::HashSet, rc::Rc};

use collie::{backend::Target, hq::Notification};
use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};

use super::notification_dot;
use crate::{
    State, theme,
    ui::{
        chrome_button, color, divider, font, label, search_overlay, terminal_for, with_availability,
    },
};

const LIST: &str = "notification-list";

const QUERY: &str = "notification-query";
const SEARCH: &str = "notification-search";

pub(super) fn begin_search(s: &mut State, tx: &mut Tx) {
    s.notification_search
        .get_or_insert_with(|| rune::TextEdit::new(""));
    tx.focus_when_shown(QUERY, tx.by_keys());
    tx.scroll_to_instant(LIST, 0., 0.);
}

fn end_search(s: &mut State, tx: &mut Tx) {
    s.notification_search = None;
    tx.focus_when_shown(SEARCH, tx.by_keys());
    tx.scroll_to_instant(LIST, 0., 0.);
}

fn search_bar(query: &rune::TextEdit, height: f32) -> El {
    let field = crate::ui::controls::search_input(
        query,
        QUERY,
        "Search notifications",
        LIST,
        "Search alerts…",
    )
    .align_y(rune::Align::Center)
    .h(height)
    .px(8.)
    .radius(5.)
    .fill(color(theme::FIELD))
    .on_edit(|s: &mut State| {
        s.notification_search
            .as_mut()
            .expect("search field is visible")
    })
    .on_input_change(|_: &mut State, tx| tx.scroll_to_instant(LIST, 0., 0.))
    .on_input_key(|s: &mut State, event, tx| {
        if matches!(event.key, Key::Down | Key::Enter) && event.mods == Default::default() {
            if !tx.key_repeat()
                && let Some(item) = visible(s).next()
            {
                focus_item(tx, &item.id);
            }
            return true;
        }
        false
    });
    row()
        .key("notification-search-bar")
        .w_full()
        .items_center()
        .gap(4.)
        .child(field)
        .children((!query.text.is_empty()).then(|| {
            chrome_button("notification-clear", "×", false, |s, tx| {
                s.notification_search = Some(rune::TextEdit::new(""));
                begin_search(s, tx);
            })
            .size(height, height)
            .preserve_focus_on_press(true)
            .label("Clear search")
        }))
        .child(chrome_button("notification-search-done", "Done", false, end_search).h(height))
}

fn matches_query(s: &State, query: &str, event: &Notification) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let title = event.title.to_lowercase();
    let body = event.body.to_lowercase();
    let server = super::server_name(s, event).unwrap_or_default().to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|term| title.contains(term) || body.contains(term) || event.source.contains(term) || server.contains(term))
}

pub(super) fn agent_request(event: &Notification) -> bool {
    event.source == "agent" && event.question.is_some()
}

fn matches_search(s: &State, event: &Notification) -> bool {
    s.notification_search
        .as_ref()
        .is_none_or(|query| matches_query(s, &query.text, event))
}

fn in_scope(s: &State, event: &Notification) -> bool {
    (s.show_dismissed || event.dismissed.is_none())
        && (!s.notification_needs_you || agent_request(event))
        && matches_search(s, event)
}

fn visible(s: &State) -> impl Iterator<Item = &Notification> {
    s.attention
        .notifications
        .iter()
        .filter(|event| in_scope(s, event))
}

fn row_key(id: &str) -> String {
    format!("notification-row/{id}")
}

pub(crate) fn focus_item(tx: &mut Tx, id: &str) {
    let key = row_key(id);
    tx.focus_when_shown(&key, true);
    tx.scroll_into_view_in(LIST, &key);
}

pub(crate) fn focus_first(s: &State, tx: &mut Tx) {
    if let Some(event) = visible(s).next() {
        focus_item(tx, &event.id);
    } else {
        tx.focus(
            if s.notification_search.is_some() {
                QUERY
            } else {
                "close-notifications"
            },
            false,
        );
    }
}

pub(crate) fn sync_focus(s: &State, next: &[Notification], tx: &mut Tx) {
    if !s.show_notifications {
        return;
    }
    let Some((control, id)) = tx
        .focused()
        .filter(|key| key.starts_with("notification-"))
        .and_then(|key| key.split_once('/'))
    else {
        return;
    };
    let mut next = next.iter().filter(|event| in_scope(s, event));
    if let Some(current) = next.clone().find(|event| event.id == id) {
        if control == "notification-dismiss" && current.dismissed.is_some() {
            focus_item(tx, &current.id);
        }
        return;
    }
    let old: Vec<_> = visible(s).map(|event| event.id.as_str()).collect();
    let Some(index) = old.iter().position(|key| *key == id) else {
        return;
    };
    let remaining: HashSet<_> = next.clone().map(|event| event.id.as_str()).collect();
    let neighbor = old[index + 1..]
        .iter()
        .chain(old[..index].iter().rev())
        .copied()
        .find(|key| remaining.contains(key))
        .or_else(|| next.next().map(|event| event.id.as_str()));
    if let Some(neighbor) = neighbor {
        focus_item(tx, neighbor);
    } else {
        tx.focus(if s.notification_search.is_some() { QUERY } else { "notification-filter" }, false);
    }
}

#[derive(Clone, Copy)]
enum Route {
    Agent,
    Review,
    Today,
}

enum Destination {
    Resume(String, u64),
    Terminal(Target),
    Question(Target, String),
    Wait(Target, String),
    Pull(String, Option<Target>),
    Review,
    Today(Option<String>),
    Engineering,
}

impl Destination {
    fn available(&self, s: &State) -> bool {
        !matches!(self, Self::Resume(..)) || s.hq_worker.is_some()
    }

    fn is_current_review(&self, s: &State) -> bool {
        matches!(self, Self::Review) && s.review.open
    }

    fn button(&self) -> (&'static str, &'static str) {
        match self {
            Self::Resume(..) => ("notification-agent", "Resume agent"),
            Self::Terminal(_) => ("notification-agent", "Go to terminal"),
            Self::Question(..) => ("notification-agent", "Open request"),
            Self::Wait(..) => ("notification-agent", "Open wait"),
            Self::Pull(..) => ("notification-pr", "View PR"),
            Self::Review => ("notification-review", "Open Review"),
            Self::Engineering => ("notification-today", "Open Engineering brief"),
            Self::Today(_) => ("notification-today", "Open Today"),
        }
    }
}

fn live_terminal<'a>(s: &'a State, event: &'a Notification) -> Option<&'a Target> {
    let target = match event.agent.as_deref() {
        Some(id) => {
            &s.attention
                .agents
                .iter()
                .find(|agent| agent.id == id && agent.archived_at.is_none())?
                .target
        }
        None => event.target.as_ref()?,
    };
    terminal_for(s, target)?;
    Some(target)
}

// A day or edition belongs to its originating HQ. An explicit PR link
// includes enough information to open it in the primary Review workspace.
fn needs_primary(s: &State, event: &Notification) -> bool {
    collie::server_id::server_of(&event.id) != crate::servers::primary(s)
        && match event.source.as_str() {
            "engineering" => true,
            "today" => event.target.is_none(),
            "review" => event.pr.is_none(),
            _ => false,
        }
}

fn destination(s: &State, event: &Notification, route: Route) -> Option<Destination> {
    match route {
        Route::Today | Route::Review if needs_primary(s, event) => None,
        Route::Agent => {
            let Some(target) = live_terminal(s, event) else {
                return event
                    .agent
                    .clone()
                    .zip(event.agent_archived_at)
                    .map(|(agent, at)| Destination::Resume(agent, at));
            };
            if let Some(id) = &event.question
                && s.attention
                    .questions
                    .iter()
                    .any(|item| &item.id == id && &item.target == target)
            {
                Some(Destination::Question(target.clone(), id.clone()))
            } else {
                Some(Destination::Terminal(target.clone()))
            }
        }
        Route::Review if s.review.worker.is_some() => {
            if let Some(pr) = &event.pr {
                Some(Destination::Pull(
                    pr.clone(),
                    live_terminal(s, event).cloned(),
                ))
            } else {
                (event.source == "review").then_some(Destination::Review)
            }
        }
        Route::Review => None,
        Route::Today
            if s.today.worker.is_some() && event.source == "today" && event.target.is_none() =>
        {
            Some(Destination::Today(event.day.clone()))
        }
        Route::Today if event.source == "engineering" && s.today.worker.is_some() => {
            Some(Destination::Engineering)
        }
        Route::Today => None,
    }
}

fn primary(s: &State, event: &Notification) -> Option<Destination> {
    [Route::Review, Route::Agent, Route::Today]
        .into_iter()
        .filter_map(|route| destination(s, event, route))
        .find(|destination| destination.available(s))
}

pub(super) fn toast_action(s: &State, event: &Notification) -> &'static str {
    primary(s, event)
        .filter(|route| !route.is_current_review(s))
        .map_or("Open notifications", |route| route.button().1)
}

fn follow(s: &mut State, tx: &mut Tx, id: &str, route: Option<Route>) -> bool {
    let Some(event) = s.attention.notifications.iter().find(|item| item.id == id) else {
        return false;
    };
    let unread = event.dismissed.is_none();
    let Some(choice) =
        route.map_or_else(|| primary(s, event), |route| destination(s, event, route))
    else {
        return false;
    };
    if route.is_none() && !s.show_notifications && choice.is_current_review(s) {
        return false;
    }
    follow_destination(s, tx, id, choice, unread && route.is_none())
}

pub(super) fn open_activation(s: &mut State, tx: &mut Tx, id: &str) -> bool {
    if super::rex_completion::block_id(id).is_some() {
        let Some(target) = super::rex_completion::target(&s.snapshot.sessions, id) else {
            return false;
        };
        s.close_notifications(tx);
        s.reveal_terminal(&target, tx);
        return true;
    }
    if super::completion::agent_id(id).is_some() {
        let target = s
            .attention
            .agents
            .iter()
            .find(|agent| super::completion::matches(id, agent))
            .map(|agent| agent.target.clone());
        let Some(target) = target.filter(|target| crate::ui::terminal_for(s, target).is_some())
        else {
            return false;
        };
        s.close_notifications(tx);
        s.reveal_terminal(&target, tx);
        #[cfg(all(target_os = "android", collie_webview))]
        super::android::reply_draft(s, tx, id, &target);
        return true;
    }
    let Some(event) = s
        .attention
        .notifications
        .iter()
        .find(|event| event.id == id)
    else {
        return false;
    };
    let choice = match event.source.as_str() {
        "wait" => live_terminal(s, event).map(|target| {
            if s.attention
                .waits
                .iter()
                .any(|wait| wait.id == id && wait.ready && &wait.target == target)
            {
                Destination::Wait(target.clone(), id.to_owned())
            } else {
                Destination::Terminal(target.clone())
            }
        }),
        "agent" if agent_request(event) => destination(s, event, Route::Agent)
            .filter(|choice| !matches!(choice, Destination::Resume(..))),
        _ => primary(s, event),
    };
    let Some(choice) = choice else {
        return false;
    };
    let unread = event.dismissed.is_none();
    s.notification_needs_you = false;
    follow_destination(s, tx, id, choice, unread)
}

pub(super) fn show_activation_history(s: &mut State, tx: &mut Tx, id: &str) {
    s.notification_needs_you = false;
    let event = s
        .attention
        .notifications
        .iter()
        .find(|event| event.id == id);
    let found = event.is_some();
    if event.is_some_and(|event| event.dismissed.is_some()) {
        s.show_dismissed = true;
    }
    s.open_notifications(tx);
    if found {
        focus_item(tx, id);
    }
}

fn follow_destination(
    s: &mut State,
    tx: &mut Tx,
    id: &str,
    choice: Destination,
    dismiss: bool,
) -> bool {
    match choice {
        Destination::Resume(agent, at) => {
            let Some(worker) = &s.hq_worker else {
                return false;
            };
            let reply = match worker.resume(&agent, at) {
                Ok(reply) => reply,
                Err(error) => {
                    crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
                    return false;
                }
            };
            s.close_notifications(tx);
            if s.epic.open || s.review.open {
                s.show_command(tx);
            }
            s.follow_archive_resume(reply);
        }
        Destination::Terminal(target) => {
            s.close_notifications(tx);
            s.reveal_terminal(&target, tx);
        }
        Destination::Question(target, question) => {
            s.close_notifications(tx);
            if !crate::command_ui::inspector::show_question(s, tx, &target, &question) {
                return false;
            }
        }
        Destination::Wait(target, wait) => {
            s.close_notifications(tx);
            if !crate::command_ui::inspector::show_ready_wait(s, tx, &target, &wait) {
                return false;
            }
        }
        Destination::Pull(pr, target) => {
            s.close_notifications(tx);
            if let Some(target) = target {
                s.open_review_for(pr, target, tx);
            } else {
                s.open_review_pr(pr, tx);
            }
        }
        Destination::Review => {
            s.close_notifications(tx);
            s.show_review(tx);
        }
        Destination::Engineering => {
            s.close_notifications(tx);
            s.show_today(tx);
            crate::today_ui::open_engineering(s, tx);
        }
        Destination::Today(day) => {
            s.close_notifications(tx);
            let day = day.filter(|date| {
                s.today
                    .snapshot
                    .as_ref()
                    .is_none_or(|snapshot| date != &snapshot.today)
            });
            s.today.set_day(day);
            s.show_today(tx);
        }
    }
    if dismiss {
        s.dismiss_notification(Some(id), tx);
    }
    true
}

pub(super) fn open_toast(s: &mut State, tx: &mut Tx, id: &str) {
    if !follow(s, tx, id, None) {
        s.notification_needs_you = false;
        s.open_notifications(tx);
        focus_item(tx, id);
    }
}

fn dismiss(s: &mut State, tx: &mut Tx, id: &str) {
    let items: Vec<_> = visible(s).collect();
    let Some(index) = items
        .iter()
        .position(|event| event.id == id && event.dismissed.is_none())
    else {
        return;
    };
    let neighbor = items
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| items.get(i)))
        .map(|event| event.id.clone());
    if !s.dismiss_notification(Some(id), tx) {
        return;
    }
    if let Some(neighbor) = neighbor {
        focus_item(tx, &neighbor);
    } else {
        tx.focus(if s.notification_search.is_some() { QUERY } else { "notification-filter" }, false);
    }
}

fn toggle_history(s: &mut State, tx: &mut Tx) {
    s.show_dismissed = !s.show_dismissed;
    focus_first(s, tx);
}

fn select_scope(s: &mut State, tx: &mut Tx, only_requests: bool) {
    s.notification_needs_you = only_requests;
    tx.scroll_to_instant(LIST, 0.0, 0.0);
    if let Some(event) = visible(s).next() {
        focus_item(tx, &event.id);
    } else {
        tx.focus(
            if only_requests {
                "notification-needs-you"
            } else {
                "notification-all"
            },
            false,
        );
    }
}

fn dismiss_all(s: &mut State, tx: &mut Tx) {
    if s.notification_search.is_none()
        && !s.notification_needs_you
        && s.dismiss_notification(None, tx)
    {
        tx.focus("notification-filter", false);
    }
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let m = event.mods;
    if !s.show_notifications || m.cmd || m.ctrl || m.alt || m.logo {
        return false;
    }
    if tx.focused() == Some(QUERY) {
        return false;
    }
    if matches!(&event.key, Key::Text(text) if text == "/") {
        if !tx.key_repeat() {
            begin_search(s, tx);
        }
        return true;
    }
    let key = match &event.key {
        Key::Up => "k",
        Key::Down => "j",
        Key::Home => "g",
        Key::End => "G",
        Key::Enter => "open",
        Key::Backspace | Key::Delete => "d",
        Key::Text(text)
            if matches!(text.as_str(), "a" | "u" | "d" | "D" | "j" | "k" | "g" | "G") =>
        {
            text.as_str()
        }
        _ => return false,
    };
    match key {
        "a" if !tx.key_repeat() => select_scope(s, tx, !s.notification_needs_you),
        "u" if !tx.key_repeat() => toggle_history(s, tx),
        "D" if !tx.key_repeat() => dismiss_all(s, tx),
        "open" | "d" | "j" | "k" | "g" | "G" => {
            let current = tx.focused().unwrap_or_default().to_owned();
            let items: Vec<_> = visible(s).collect();
            if items.is_empty() {
                return false;
            }
            let position = current
                .rsplit_once('/')
                .and_then(|(_, id)| items.iter().position(|event| event.id == id));
            match key {
                "open" | "d" => {
                    if tx.key_repeat() {
                        return true;
                    }
                    let Some(item) = position.map(|index| items[index]) else {
                        return false;
                    };
                    let id = item.id.clone();
                    if key == "d" || current.starts_with("notification-dismiss/") {
                        dismiss(s, tx, &id);
                    } else {
                        let route = match current.split_once('/').map(|(prefix, _)| prefix) {
                            Some("notification-agent") => Some(Route::Agent),
                            Some("notification-pr" | "notification-review") => Some(Route::Review),
                            Some("notification-today") => Some(Route::Today),
                            _ => None,
                        };
                        follow(s, tx, &id, route);
                    }
                }
                _ => {
                    let last = items.len() - 1;
                    let next = match key {
                        "j" => position.map_or(0, |index| index.saturating_add(1).min(last)),
                        "k" => position.map_or(last, |index| index.saturating_sub(1)),
                        "g" => 0,
                        _ => last,
                    };
                    focus_item(tx, &items[next].id);
                }
            }
        }
        _ => return false,
    }
    true
}

// Timer notifications may repeat the generated title as the default note.
// Keep custom notes intact, including clock times that belong to the note.
fn event_detail<'a>(source: &str, title: &str, body: &'a str) -> Option<&'a str> {
    let body = body.trim();
    if body.is_empty() || body == title {
        return None;
    }
    if source == "wait"
        && let Some(name) = title.strip_suffix(" is ready")
        && let Some((note, clock)) = body.rsplit_once(" · ")
        && note.strip_suffix(" ready") == Some(name)
        && let Some((hour, minute)) = clock.split_once(':')
        && clock.len() == 5
        && hour.parse::<u8>().is_ok_and(|h| h < 24)
        && minute.parse::<u8>().is_ok_and(|m| m < 60)
    {
        return None;
    }
    Some(body)
}

#[test]
fn notification_detail_preserves_custom_wait_notes() {
    let title = "Build is ready";
    assert_eq!(event_detail("wait", title, "Build ready · 14:30"), None);
    for note in ["Inspect artifacts · 14:30", "Build ready · retry"] {
        assert_eq!(event_detail("wait", title, note), Some(note));
    }
    assert_eq!(event_detail("agent", title, title), None);
}

fn event_row(s: &State, event: &Notification, now: u64, control_height: f32) -> El {
    let mut actions = row().gap(3.0).items_center();
    for route in [Route::Agent, Route::Review, Route::Today] {
        if let Some(destination) = destination(s, event, route) {
            let (prefix, action) = destination.button();
            let id = event.id.clone();
            let available = destination.available(s);
            let button = chrome_button(&format!("{prefix}/{id}"), action, false, move |s, tx| {
                follow(s, tx, &id, Some(route));
            })
            .h(control_height);
            actions = actions.child(if available {
                button
            } else {
                with_availability(button.help("Available when HQ reconnects"), false)
            });
        }
    }
    let unread = event.dismissed.is_none();
    if unread {
        let id = event.id.clone();
        actions = actions.child(
            chrome_button(
                &format!("notification-dismiss/{id}"),
                "Dismiss",
                false,
                move |s, tx| {
                    dismiss(s, tx, &id);
                },
            )
            .h(control_height),
        );
    }
    let source = match event.source.as_str() {
        "review" => "Review",
        "wait" => "Task wait",
        "agent" => "Agent",
        "engineering" => "Engineering",
        "today" => "Today",
        _ => "HQ",
    };
    let can_open = primary(s, event).is_some();
    let host = super::server_name(s, event);
    let mut status = host.map_or_else(|| source.to_owned(), |name| format!("{name} · {source}"));
    if needs_primary(s, event) {
        status.push_str(" · Make this server primary to open");
    } else if event.agent_archived_at.is_some() {
        status.push_str(" · Archived");
    } else if !can_open {
        status.push_str(" · No action");
    }
    if !unread {
        status.push_str(" · Dismissed");
    }
    let metadata = label(&status)
        .font(crate::ui::type_scale::metadata())
        .help_when_truncated(&status);
    let footer = if host.is_some() && control_height >= 44.0 {
        col().w_full().gap(2.0)
            .child(metadata.wrap())
            .child(actions.w_full().flex_wrap())
    } else {
        row().w_full().min_w(0.0).gap(6.0).items_center()
            .child(metadata.truncate().grow(1.0).min_w(0.0))
            .child(actions)
    };
    let row = col()
        .key(row_key(&event.id))
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .px(10.0)
        .py(7.0)
        .radius(6.0)
        .focusable(true)
        .label(host.map_or_else(|| event.title.clone(), |name| format!("{} · {name}", event.title)))
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .fill(color(if unread { theme::PANEL } else { theme::FIELD }))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .items_center()
                .child(notification_dot(if unread { &event.level } else { "idle" }))
                .child(
                    text(&event.title)
                        .font(crate::ui::type_scale::title())
                        .color(color(if unread { theme::TEXT } else { theme::MUTED }))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .help_when_truncated(&event.title),
                )
                .children(
                    (unread && !s.notification_needs_you && agent_request(event)).then(|| {
                        label("Needs you")
                            .color(color(theme::WORKING))
                            .px(6.0)
                            .radius(4.0)
                            .fill(color(theme::CHROME))
                    }),
                )
                .children(crate::ui::relative_age(event.at, now).map(|age| {
                    let stamp = label(age).font(crate::ui::type_scale::metadata().mono());
                    match time::OffsetDateTime::from_unix_timestamp(event.at as i64) {
                        Ok(t) => stamp.help(format!(
                            "{} {:02}:{:02}:{:02} UTC",
                            t.date(),
                            t.hour(),
                            t.minute(),
                            t.second()
                        )),
                        Err(_) => stamp,
                    }
                })),
        )
        .children(
            event_detail(&event.source, &event.title, &event.body)
                .map(|body| label(body).wrap().max_lines(2).help_when_truncated(body)),
        )
        .child(footer);
    if can_open {
        let id = event.id.clone();
        row.role("button")
            .hover(color(theme::CHROME))
            .on_press_tx(crate::journal::press("notification-event", move |s, tx| {
                follow(s, tx, &id, None);
            }))
    } else {
        row.role("group")
    }
}

pub(crate) fn view(
    s: &State,
    bounds @ [_, _, width, available]: [f32; 4],
    touch: bool,
) -> Option<El> {
    if !s.show_notifications {
        return None;
    }
    let touch = touch || s.compact_layout;
    let searching = s.notification_search.is_some();
    let short = touch && available <= 300.0;
    let control_height = if touch { 44.0 } else { 28.0 };
    // Count both scopes against the current search and History selection.
    // Keep the unread count separate for the bulk action.
    let mut indices = Vec::new();
    let (mut unread, mut dismissed, mut all, mut requests) = (0, 0, 0, 0usize);
    for (index, event) in s.attention.notifications.iter().enumerate() {
        if !matches_search(s, event) {
            continue;
        }
        if event.dismissed.is_some() {
            dismissed += 1;
            if !s.show_dismissed {
                continue;
            }
        } else {
            unread += 1;
        }
        all += 1;
        let request = agent_request(event);
        requests += usize::from(request);
        if !s.notification_needs_you || request {
            indices.push(index);
        }
    }
    let scopes = row()
        .key("notification-scopes")
        .w_full()
        .gap(6.0)
        .items_center()
        .flex_wrap()
        .child(
            chrome_button(
                "notification-all",
                &format!("All · {all}"),
                !s.notification_needs_you,
                |s, tx| select_scope(s, tx, false),
            )
            .h(control_height)
            .press_on_return()
            .checked(!s.notification_needs_you),
        )
        .child(
            chrome_button(
                "notification-needs-you",
                &format!("Needs you · {requests}"),
                s.notification_needs_you,
                |s, tx| select_scope(s, tx, true),
            )
            .h(control_height)
            .press_on_return()
            .checked(s.notification_needs_you)
            .help("Show questions and approvals from agents. Press A to switch back to All."),
        )
        .child(el().grow(1.0))
        .child(
            chrome_button(
                "notification-filter",
                "History",
                s.show_dismissed,
                toggle_history,
            )
            .h(control_height)
            .press_on_return()
            .checked(s.show_dismissed)
            .label("Include dismissed notifications")
            .help(format!(
                "Include {dismissed} dismissed notifications"
            )),
        )
        .children(
            (unread > 0 && !s.notification_needs_you && !searching).then(|| {
                chrome_button(
                    "notification-dismiss-all",
                    "Dismiss unread",
                    false,
                    dismiss_all,
                )
                .h(control_height)
                .press_on_return()
                .label("Dismiss all unread notifications")
                .help("Dismiss all unread notifications")
            }),
        );
    let mut controls = row().w_full().gap(6.0).items_center().child(
        text("Notifications")
            .key("notification-heading")
            .font(font(17.0, 650.0))
            .color(color(theme::TEXT))
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    #[cfg(collie_webview)]
    let scopes = match super::system::controls(s) {
        Some(alerts) if width < 390. => scopes.child(alerts),
        Some(alerts) => {
            controls = controls.child(alerts);
            scopes
        }
        None => scopes,
    };
    controls = controls
        .child(
            chrome_button(SEARCH, "", false, begin_search)
                .size(control_height, control_height)
                .px(0.)
                .label("Search notifications")
                .help("Search notifications (/)")
                .child(crate::ui::search_icon().a11y_hidden()),
        )
        .child(
            chrome_button(
                "close-notifications",
                "Close",
                false,
                State::close_notifications,
            )
            .h(control_height)
            .press_on_return(),
        );
    let now = crate::ui::unix_time();
    let mut events = col().key("notification-rows").w_full().gap(5.0);
    let no_results = indices.is_empty();
    if no_results {
        events = events.child(
            col().w_full().min_h(58.0).center().child(label(
                if s.notification_search
                    .as_ref()
                    .is_some_and(|query| !query.text.trim().is_empty())
                {
                    if s.show_dismissed {
                        "No matching notifications."
                    } else {
                        "No unread matches."
                    }
                } else {
                    match (s.notification_needs_you, s.show_dismissed) {
                        (true, true) => "No agent requests yet.",
                        (true, false) => "No unread agent requests.",
                        (false, true) => "No notifications yet.",
                        (false, false) => "Nothing unread.",
                    }
                },
            )),
        );
    } else if indices.len() > 24 {
        let rows: Rc<[_]> = indices.into();
        let keys = Rc::clone(&rows);
        events = events
            .growth(GrowthSpec::default())
            .virtual_rows(
                rows.len(),
                86.0 + control_height - 28.0,
                move |s: &State, index| row_key(&s.attention.notifications[keys[index]].id).into(),
                move |s, index| {
                    event_row(
                        s,
                        &s.attention.notifications[rows[index]],
                        now,
                        control_height,
                    )
                },
            )
            .virtual_overscan(1.0, 0.5);
    } else {
        events = events.children(
            indices
                .into_iter()
                .map(|index| event_row(s, &s.attention.notifications[index], now, control_height)),
        );
    }
    let max_height = if short { available } else { available * 0.80 };
    let mut dialog =
        crate::ui::controls::dialog("notification-dialog", "Notifications", theme::CHROME)
            .modal_tx(true, |s: &mut State, tx| {
                if s.notification_search.is_some() {
                    end_search(s, tx);
                } else {
                    s.close_notifications(tx);
                }
            })
            .on_key(key)
            .w_full()
            .max_w(650.0)
            .max_h(max_height.min(620.0))
            .shrink()
            .padding(if short { 8.0 } else { 13.0 })
            .gap(if short { 6.0 } else { 9.0 })
            .child(match &s.notification_search {
                Some(query) => search_bar(query, control_height),
                None => controls,
            });
    let mut list = col()
        .key(LIST)
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if !searching {
        list = list.children(super::channel_settings(s));
    }
    let divider = divider().key("notification-divider");
    let warning = s.hq_error.as_ref().map(|error| {
        label(error)
            .key("notification-load-error")
            .color(color(theme::ERROR_TEXT))
            .wrap()
            .max_lines(2)
            .help_when_truncated(error)
    });
    if short {
        list = list.gap(9.).children(warning);
        // With barely a card of space, prioritize the match. History remains
        // available on an empty search and when the keyboard retreats.
        if !searching || available >= 250. {
            list = list.child(scopes).child(divider).child(events);
        } else if no_results {
            list = list.child(events).child(divider).child(scopes);
        } else {
            list = list.child(events);
        }
    } else {
        dialog = dialog.child(scopes).child(divider).children(warning);
        list = list.child(events);
    }
    let overlay =
        search_overlay("notification-overlay", bounds).px(if width < 330. { 6. } else { 18. });
    let overlay = if short {
        overlay.pt(8.0).pb(6.0)
    } else {
        overlay
    };
    Some(overlay.child(dialog.child(list)))
}
