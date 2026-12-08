//! The links kept with a task's conversation, such as the Slack threads it waits on: a quiet
//! footer link that opens the list, each entry opening in the browser (which hands Slack links
//! to Slack), and a field to paste another. Agents add them with `collie-hq link`.

use std::borrow::Cow;

use collie::hq::{Agent, TaskLink, TaskLinkChange};
use rune::{El, Key, TextEdit, Tx, col, row, text};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::attention::{OUTER_SCROLL, card};
use crate::{
    State, theme,
    ui::{chrome_button, color, font, form_field, label, primary_button, with_availability},
};

pub(super) const LINK: &str = "task-links";
const LIST: &str = "task-link-list";
const URL_FIELD: &str = "task-link-url";
const LABEL_FIELD: &str = "task-link-label";

#[derive(Default)]
pub(crate) struct Links {
    /// The conversation whose list is open.
    open: Option<String>,
    draft: Option<Draft>,
    /// Which of its fields has the keyboard, if one does.
    typing: Option<&'static str>,
}

struct Draft {
    agent: String,
    url: TextEdit,
    label: TextEdit,
    pending: Option<oneshot::Receiver<Result<(), String>>>,
    error: Option<String>,
}

impl Draft {
    fn new(agent: &str) -> Self {
        Self {
            agent: agent.to_owned(),
            url: TextEdit::new(""),
            label: TextEdit::new(""),
            pending: None,
            error: None,
        }
    }
}

pub(crate) fn of_agent<'a>(s: &'a State, agent: &'a str) -> impl Iterator<Item = &'a TaskLink> {
    s.attention
        .task_links
        .iter()
        .filter(move |link| link.agent == agent)
}

/// `note` with any link the conversation keeps shown by its name, so a wait on a pasted
/// Slack thread reads "waiting on Slack thread · Dec 1" rather than a long URL.
pub(crate) fn note_text<'a>(s: &State, agent: Option<&str>, note: &'a str) -> Cow<'a, str> {
    let Some(agent) = agent else {
        return Cow::Borrowed(note);
    };
    let mut shown = Cow::Borrowed(note);
    for link in of_agent(s, agent) {
        if shown.contains(link.url.as_str()) {
            shown = Cow::Owned(shown.replace(link.url.as_str(), &link.title));
        }
    }
    shown
}

/// The kept link a wait's note names, for its Open action.
pub(crate) fn in_note<'a>(s: &'a State, agent: Option<&str>, note: &str) -> Option<&'a TaskLink> {
    let agent = agent?;
    s.attention
        .task_links
        .iter()
        .find(|link| link.agent == agent && note.contains(link.url.as_str()))
}

fn open(s: &State, agent: &Agent) -> bool {
    s.command.inspector.links.open.as_deref() == Some(agent.id.as_str())
}

/// Whether the add field has the keyboard, so app shortcuts leave its typing alone.
pub(crate) fn editing(s: &State) -> bool {
    let links = &s.command.inspector.links;
    links.typing.is_some()
        && links.draft.as_ref().is_some_and(|draft| {
            links.open.as_deref() == Some(draft.agent.as_str())
                && super::Pane::Inspector.visible(s)
                && s.attention.agents.iter().any(|agent| {
                    agent.id == draft.agent && Some(&agent.target) == s.snapshot.selected.as_ref()
                })
        })
}

fn typing(key: &'static str) -> impl Fn(&mut State, bool, &mut Tx) + 'static {
    move |s: &mut State, focused, _| {
        let links = &mut s.command.inspector.links;
        if focused {
            links.typing = Some(key);
        } else if links.typing == Some(key) {
            links.typing = None;
        }
    }
}

/// The footer's link: how many links the task keeps, or Add link.
pub(super) fn footer_link(s: &State, agent: &Agent) -> El {
    let count = of_agent(s, &agent.id).count();
    let is_open = open(s, agent);
    let id = agent.id.clone();
    let title = match count {
        0 => "Add link".to_owned(),
        1 => "1 link".to_owned(),
        count => format!("{count} links"),
    };
    super::footer_toggle(LINK, &title, is_open, move |s, tx| {
        let links = &mut s.command.inspector.links;
        if links.open.as_deref() == Some(id.as_str()) {
            links.open = None;
            links.draft = None;
            return;
        }
        links.open = Some(id.clone());
        links.draft = Some(Draft::new(&id));
        tx.scroll_into_view_in(OUTER_SCROLL, LIST);
        if count == 0 || tx.by_keys() {
            tx.focus_when_shown(URL_FIELD, false);
        }
    })
    .label(format!("Links kept with this task, {count}"))
    .help("Slack threads and other links this task refers to")
}

fn save(s: &mut State) {
    let (Some(draft), Some(worker)) = (&mut s.command.inspector.links.draft, &s.hq_worker) else {
        return;
    };
    if draft.pending.is_some() {
        return;
    }
    let (reply, response) = oneshot::channel();
    let change = TaskLinkChange::Add {
        url: draft.url.text.trim().to_owned(),
        label: draft.label.text.trim().to_owned(),
    };
    draft.error = match worker.change_task_link(&draft.agent, change, reply) {
        Ok(()) => {
            draft.pending = Some(response);
            None
        }
        Err(error) => Some(error.to_string()),
    };
}

fn remove(s: &mut State, agent: &str, link: &str) {
    let links = &mut s.command.inspector.links;
    let draft = links.draft.get_or_insert_with(|| Draft::new(agent));
    let Some(worker) = &s.hq_worker else {
        return;
    };
    if draft.agent != agent || draft.pending.is_some() {
        return;
    }
    let (reply, response) = oneshot::channel();
    let change = TaskLinkChange::Remove {
        link: link.to_owned(),
    };
    draft.error = match worker.change_task_link(agent, change, reply) {
        Ok(()) => {
            draft.pending = Some(response);
            None
        }
        Err(error) => Some(error.to_string()),
    };
}

/// Lands HQ's answer to an add or remove: a saved link clears the field for the next one.
pub(crate) fn poll(s: &mut State) -> bool {
    let Some(draft) = &mut s.command.inspector.links.draft else {
        return false;
    };
    let Some(pending) = &mut draft.pending else {
        return false;
    };
    let result = match pending.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Closed) => Err("The connection closed before HQ could answer.".into()),
    };
    draft.pending = None;
    match result {
        Ok(()) => {
            draft.url = TextEdit::new("");
            draft.label = TextEdit::new("");
            draft.error = None;
        }
        Err(error) => draft.error = Some(error),
    }
    true
}

fn entry(s: &State, link: &TaskLink) -> El {
    let url = link.url.clone();
    let copied = link.url.clone();
    let agent = link.agent.clone();
    let id = link.id.clone();
    let host = url::host(&link.url);
    let actions = row()
        .gap(2.0)
        .items_center()
        .group_opacity(0.0, 1.0)
        .child(
            chrome_button(
                &format!("task-link-copy/{}", link.id),
                "Copy",
                false,
                move |_, tx| {
                    tx.copy(copied.clone());
                    tx.announce("Link copied", rune::LiveRegion::Polite);
                },
            )
            .h(20.0)
            .px(5.0)
            .label("Copy link address"),
        )
        .child(with_availability(
            chrome_button(
                &format!("task-link-remove/{}", link.id),
                "Remove",
                false,
                move |s, _| {
                    remove(s, &agent, &id);
                },
            )
            .h(20.0)
            .px(5.0)
            .label("Remove link from this task"),
            s.hq_worker.is_some(),
        ));
    row()
        .key(format!("task-link/{}", link.id))
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .hover_group()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .role("link")
                .label(&link.title)
                .help(&link.url)
                .focusable(true)
                .focus_ring(1.0, 3.0, color(theme::LINK))
                .on_press_tx(crate::journal::press(
                    "task-link-open",
                    move |s: &mut State, tx| {
                        if let Err(error) = tx.open_url(&url) {
                            crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
                        }
                    },
                ))
                .child(
                    text(&link.title)
                        .font(font(12.0, 400.0))
                        .color(color(theme::LINK))
                        .truncate(),
                )
                .child(label(host).truncate()),
        )
        .child(actions)
}

/// The open list for the task: its links, then a field to paste another.
pub(super) fn body(s: &State, agent: &Agent) -> Option<El> {
    if !open(s, agent) {
        return None;
    }
    let draft = s
        .command
        .inspector
        .links
        .draft
        .as_ref()
        .filter(|draft| draft.agent == agent.id);
    let mut list = col().key(LIST).w_full().min_w(0.0).gap(10.0);
    list = list.children(of_agent(s, &agent.id).map(|link| entry(s, link)));
    if let Some(draft) = draft {
        let saving = draft.pending.is_some();
        let keys = |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| match event.key {
            Key::Enter => {
                save(s);
                true
            }
            Key::Escape => {
                s.command.inspector.links.open = None;
                s.command.inspector.links.draft = None;
                tx.focus_when_shown(LINK, true);
                true
            }
            _ => false,
        };
        list = list.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .child(
                    form_field(&draft.url)
                        .key(URL_FIELD)
                        .w_full()
                        .label("Link to keep with this task")
                        .placeholder("Paste a Slack thread or other link", color(theme::MUTED))
                        .on_edit(|s: &mut State| {
                            &mut s
                                .command
                                .inspector
                                .links
                                .draft
                                .as_mut()
                                .expect("Link draft is open")
                                .url
                        })
                        .on_input_key(keys)
                        .on_focus_change(typing(URL_FIELD)),
                )
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .items_center()
                        .child(
                            form_field(&draft.label)
                                .key(LABEL_FIELD)
                                .grow(1.0)
                                .min_w(0.0)
                                .label("Label for the link")
                                .placeholder("Label (optional)", color(theme::MUTED))
                                .on_edit(|s: &mut State| {
                                    &mut s
                                        .command
                                        .inspector
                                        .links
                                        .draft
                                        .as_mut()
                                        .expect("Link draft is open")
                                        .label
                                })
                                .on_input_key(keys)
                                .on_focus_change(typing(LABEL_FIELD)),
                        )
                        .child(with_availability(
                            primary_button(
                                "task-link-add",
                                if saving { "Adding…" } else { "Add" },
                                |s, _| {
                                    save(s);
                                },
                            )
                            .h(30.0),
                            s.hq_worker.is_some() && !saving && !draft.url.text.trim().is_empty(),
                        )),
                )
                .children(draft.error.as_ref().map(|error| {
                    text(error)
                        .key("task-link-error")
                        .font(font(12.0, 450.0))
                        .color(color(theme::WORKING))
                        .wrap()
                })),
        );
    }
    Some(card(list))
}

mod url {
    /// The host a link points at, for the line under its name.
    pub(super) fn host(url: &str) -> &str {
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        rest.split(['/', '?', '#']).next().unwrap_or(rest)
    }
}
