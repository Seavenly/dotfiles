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
    ui::{
        chrome_button, color, controls::target_size, danger_button, font, form_field, label,
        primary_button, with_availability,
    },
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
    pending: Option<Pending>,
    confirming: Option<TaskLink>,
    error: Option<String>,
}

struct Pending {
    reply: oneshot::Receiver<Result<(), String>>,
    // Removing a saved link must leave an unrelated draft intact.
    submitted: Option<(String, String)>,
}

impl Draft {
    fn new(agent: &str) -> Self {
        Self {
            agent: agent.to_owned(),
            url: TextEdit::new(""),
            label: TextEdit::new(""),
            pending: None,
            confirming: None,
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
            if let Some(draft) = &mut links.draft {
                draft.confirming = None;
            }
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
    if draft.pending.is_some() || draft.url.text.trim().is_empty() {
        return;
    }
    let (reply, response) = oneshot::channel();
    let change = TaskLinkChange::Add {
        url: draft.url.text.trim().to_owned(),
        label: draft.label.text.trim().to_owned(),
    };
    draft.error = match worker.change_task_link(&draft.agent, change, reply) {
        Ok(()) => {
            draft.confirming = None;
            draft.pending = Some(Pending {
                reply: response,
                submitted: Some((draft.url.text.clone(), draft.label.text.clone())),
            });
            None
        }
        Err(error) => Some(error.to_string()),
    };
}

fn remove(s: &mut State, agent: &str, link: &str) {
    let (Some(draft), Some(worker)) = (&mut s.command.inspector.links.draft, &s.hq_worker) else {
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
            draft.confirming = None;
            draft.pending = Some(Pending {
                reply: response,
                submitted: None,
            });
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
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Closed) => Err("The connection closed before HQ could answer.".into()),
    };
    let clear = pending
        .submitted
        .as_ref()
        .is_some_and(|(url, label)| *url == draft.url.text && *label == draft.label.text);
    draft.pending = None;
    match result {
        Ok(()) => {
            if clear {
                draft.url = TextEdit::new("");
                draft.label = TextEdit::new("");
            }
            draft.error = None;
        }
        Err(error) => draft.error = Some(error),
    }
    true
}

/// A saved page and a saved URL share a title, destination and actions.
/// Touch keeps the full title above a persistent row of controls.
pub(super) fn resource(
    key: String,
    title: &str,
    detail: &str,
    address: &str,
    touch: bool,
    open: impl Fn(&mut State, &mut Tx) + 'static,
    actions: impl IntoIterator<Item = El>,
) -> El {
    let title_text = text(title)
        .font(if touch {
            font(13.0, 500.0)
        } else {
            font(12.0, 400.0)
        })
        .color(color(theme::LINK));
    let detail = label(detail);
    let link = col()
        .key(format!("{key}/open"))
        .min_w(0.0)
        .gap(if touch { 3.0 } else { 1.0 })
        .role("link")
        .label(title)
        .help(address)
        .focusable(true)
        .press_on_return()
        .focus_ring(1.0, 3.0, color(theme::LINK))
        .on_press_tx(open);
    let actions = row()
        .items_center()
        .children(actions.into_iter().map(|button| {
            if touch {
                button
                    .h(44.0)
                    .min_w(44.0)
                    .px(10.0)
                    .border(1.0, color(theme::BORDER))
            } else {
                button.h(20.0).px(5.0)
            }
        }));
    if touch {
        // A fold or a new confirmation can move an entire action row.
        // Its hit targets must always follow the current layout.
        col()
            .instant_changes()
            .key(key)
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .child(
                link.w_full()
                    .min_h(44.0)
                    .justify_center()
                    .child(title_text.wrap_anywhere())
                    .child(detail.wrap_anywhere()),
            )
            .child(actions.w_full().flex_wrap().gap(8.0))
    } else {
        row()
            .key(key)
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .items_center()
            .hover_group()
            .child(
                link.grow(1.0)
                    .child(title_text.truncate())
                    .child(detail.truncate()),
            )
            .child(actions.gap(2.0).group_opacity(0.0, 1.0))
    }
}

fn entry(link: &TaskLink, draft: Option<&Draft>, online: bool, touch: bool) -> El {
    let url = link.url.clone();
    let copied = link.url.clone();
    let selected = link.clone();
    let available = online && draft.is_some_and(|d| d.pending.is_none());
    let confirming = touch && draft.and_then(|d| d.confirming.as_ref()) == Some(link);
    let copy = chrome_button(
        &format!("task-link-copy/{}", link.id),
        if touch { "Copy link" } else { "Copy" },
        false,
        move |s, tx| {
            tx.copy(copied.clone());
            crate::command_ui::navigation::set_confirmation(s, "Copied", "Link copied", tx);
        },
    )
    .label("Copy link address");
    let return_key = format!("task-link-remove/{}", link.id);
    let remove_link = if confirming {
        chrome_button("task-link-cancel", "Cancel", false, move |s, tx| {
            if let Some(draft) = &mut s.command.inspector.links.draft {
                draft.confirming = None;
            }
            tx.focus_when_shown(&return_key, tx.by_keys());
        })
    } else {
        with_availability(
            chrome_button(&return_key, "Remove", false, move |s, tx| {
                if !touch {
                    remove(s, &selected.agent, &selected.id);
                } else if let Some(draft) = &mut s.command.inspector.links.draft
                    && draft.agent == selected.agent
                    && draft.pending.is_none()
                {
                    draft.confirming = Some(selected.clone());
                    tx.focus_when_shown("task-link-cancel", tx.by_keys());
                }
            })
            .label("Remove link from this task"),
            available,
        )
    };
    // Keep Remove and Cancel at the same width. Otherwise Cancel can fit
    // one line earlier, moving the confirmation under a repeated tap.
    let remove_link = if touch {
        remove_link.w(72.0)
    } else {
        remove_link
    };
    let entry = resource(
        format!("task-link/{}", link.id),
        &link.title,
        url::host(&link.url),
        &link.url,
        touch,
        crate::journal::press("task-link-open", move |s, tx| {
            if let Err(error) = tx.open_url(&url) {
                crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
            }
        }),
        [copy, remove_link],
    );
    if !confirming {
        return entry;
    }
    let selected = link.clone();
    entry.child(with_availability(
        danger_button("task-link-confirm", "Remove from task", move |s, _| {
            let draft = s.command.inspector.links.draft.as_ref();
            if draft.and_then(|d| d.confirming.as_ref()) == Some(&selected)
                && s.attention.task_links.contains(&selected)
            {
                remove(s, &selected.agent, &selected.id);
            }
        })
        .w_full()
        .h(44.0),
        available,
    ))
}

/// The open list for the task: its links, then a field to paste another.
pub(super) fn body(s: &State, agent: &Agent, touch: bool) -> Option<El> {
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
    list = list.children(
        of_agent(s, &agent.id).map(|link| entry(link, draft, s.hq_worker.is_some(), touch)),
    );
    if let Some(draft) = draft {
        let saving = draft
            .pending
            .as_ref()
            .is_some_and(|p| p.submitted.is_some());
        let title = if saving {
            "Adding…"
        } else if touch {
            "Add link"
        } else {
            "Add"
        };
        let add = primary_button("task-link-add", title, |s, _| save(s));
        let field = form_field(&draft.label);
        let (line, field, add) = if touch {
            (col(), field.w_full(), add.w_full().h(44.0))
        } else {
            (row().items_center(), field.grow(1.0), add)
        };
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
                        .h(target_size(touch, 34.0))
                        .key(URL_FIELD)
                        .w_full()
                        .label("Link to keep with this task")
                        .placeholder(
                            if touch {
                                "Paste a link"
                            } else {
                                "Paste a Slack thread or other link"
                            },
                            color(theme::MUTED),
                        )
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
                    line.w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .child(
                            field
                                .h(target_size(touch, 34.0))
                                .key(LABEL_FIELD)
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
                            add,
                            s.hq_worker.is_some()
                                && draft.pending.is_none()
                                && !draft.url.text.trim().is_empty(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_clears_only_the_link_it_added() {
        let mut s = crate::init();
        for (submitted, clear) in [
            (None, false),
            (Some("earlier"), false),
            (Some("draft"), true),
        ] {
            let mut draft = Draft::new("task");
            draft.url = TextEdit::new("https://example.org");
            draft.label = TextEdit::new("draft");
            let (reply, response) = oneshot::channel();
            draft.pending = Some(Pending {
                reply: response,
                submitted: submitted.map(|label| (draft.url.text.clone(), label.to_string())),
            });
            s.command.inspector.links.draft = Some(draft);
            reply.send(Ok(())).unwrap();
            assert!(poll(&mut s));
            let draft = s.command.inspector.links.draft.as_ref().unwrap();
            assert_eq!(draft.url.text.is_empty(), clear);
            assert_eq!(draft.label.text.is_empty(), clear);
        }
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn touch_removal_requires_a_separate_target_and_desktop_copy_accepts_return() {
        use crate::proof::{return_on, step, tap};
        use rune::{Env, Runtime};
        let mut state = crate::init();
        state.command.inspector.links.draft = Some(Draft::new("task"));
        state.attention.task_links.push(TaskLink {
            agent: "task".into(),
            id: "doc".into(),
            url: "https://example.org".into(),
            title: "Project notes".into(),
        });
        let mut rt = Runtime::new(
            state,
            |s, cx| {
                let draft = s.command.inspector.links.draft.as_ref();
                col().w_full().child(entry(
                    &s.attention.task_links[0],
                    draft,
                    true,
                    cx.window_size().0 < 300.0,
                ))
            },
            (176.0, 300.0),
            Env::new(true, 1.0),
        );
        rune::render::cpu_boot::attach_text(&mut rt.text.atlas);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        for width in [142.0, 176.0, 294.0] {
            rt.set_viewport((width, 300.0), 1.0);
            step(&mut rt);
            let key = "task-link-remove/doc";
            let (x, y) = rt.find(key).unwrap();
            tap(&mut rt, key).unwrap();
            let confirm = rt.presented("task-link-confirm").unwrap().0;
            assert!(
                confirm[3] >= 44.0 && confirm[1] > y,
                "Unsafe confirmation at width {width}, y {y}, bounds {confirm:?}"
            );
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            step(&mut rt);
            assert!(rt.find("task-link-confirm").is_none());
            assert_eq!(rt.state.attention.task_links.len(), 1);
        }
        rt.set_viewport((320.0, 300.0), 1.0);
        step(&mut rt);
        rt.frame(1.0);
        let copy = "task-link-copy/doc";
        assert_eq!(rt.presented(copy).unwrap().0[3], 20.0);
        return_on(&mut rt, copy).unwrap();
        assert_eq!(clipboard.text().unwrap().as_str(), "https://example.org");
    }
}
