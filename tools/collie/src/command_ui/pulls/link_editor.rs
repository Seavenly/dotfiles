use collie::{
    backend::Target,
    hq::{Agent, BranchPulls},
    review::pull_reference,
    worker::Connection,
};
use rune::{El, Key, TextEdit, Tx, col, row, text};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::{
    State, theme,
    ui::{chrome_button, color, font, form_field, label, primary_button, controls::target_size, with_availability},
};

type Reply<T> = oneshot::Receiver<Result<T, String>>;

pub(crate) struct Draft {
    pub(crate) agent: String,
    target: Target,
    pub(super) value: TextEdit,
    lookup: Option<Reply<BranchPulls>>,
    save: Option<Reply<()>>,
    matches: Option<BranchPulls>,
    error: Option<String>,
}

impl Draft {
    fn new(agent: String, target: Target) -> Self {
        Self {
            agent,
            target,
            value: TextEdit::new(""),
            lookup: None,
            save: None,
            matches: None,
            error: None,
        }
    }

    fn owns_selection(&self, s: &State) -> bool {
        s.snapshot.selected.as_ref() == Some(&self.target)
            && s.attention.agents.iter().any(|agent| {
                agent.id == self.agent && agent.target == self.target && agent.archived_at.is_none()
            })
    }

    pub(crate) fn interrupted(&mut self) {
        if self.save.take().is_some() {
            self.error =
                Some("The connection was interrupted. Check the PR links before retrying.".into());
        } else if self.lookup.take().is_some() {
            self.error = Some("The connection was interrupted. Find by branch again.".into());
        }
    }
}

pub(crate) fn editing(s: &State) -> bool {
    if s.today.open
        || s.review.open
        || s.epic.open
        || s.show_notifications
        || !crate::command_ui::pane_sizes::Pane::Inspector.visible(s)
        || s.hq_worker.is_none()
        || s.review.worker.is_none()
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        return false;
    }
    let panel = &s.command.inspector;
    let visible = match panel.panel {
        super::Panel::Activity => true,
        super::Panel::Pulls => !panel.pulls.space_wide,
        super::Panel::Archive | super::Panel::Git => false,
    };
    visible
        && s.link_draft
            .as_ref()
            .is_some_and(|draft| draft.owns_selection(s))
}

fn lookup(s: &mut State, _: &mut Tx) {
    if !editing(s) {
        return;
    }
    let (Some(draft), Some(worker)) = (&mut s.link_draft, &s.hq_worker) else {
        return;
    };
    if draft.lookup.is_some() || draft.save.is_some() {
        return;
    }
    let (reply, response) = oneshot::channel();
    draft.matches = None;
    draft.error = match worker.find_branch_pulls(&draft.agent, reply) {
        Ok(()) => {
            draft.lookup = Some(response);
            None
        }
        Err(error) => Some(error.to_string()),
    };
}

fn save(s: &mut State, _: &mut Tx) {
    if !editing(s) {
        return;
    }
    let (Some(draft), Some(worker)) = (&mut s.link_draft, &s.hq_worker) else {
        return;
    };
    if draft.save.is_some() {
        return;
    }
    let (reply, response) = oneshot::channel();
    let typed = draft.value.text.trim();
    let pr = pull_reference(typed).unwrap_or_else(|| typed.to_owned());
    draft.error = match worker.save_review_link(&draft.agent, pr, reply) {
        Ok(()) => {
            draft.lookup = None;
            draft.save = Some(response);
            None
        }
        Err(error) => Some(error.to_string()),
    };
}

fn ready<T>(pending: &mut Option<Reply<T>>) -> Option<Result<T, String>> {
    let result = match pending.as_mut()?.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return None,
        Err(TryRecvError::Closed) => Err("The connection closed before HQ could answer.".into()),
    };
    *pending = None;
    Some(result)
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.hq_worker.is_some()
        && matches!(s.snapshot.connection, Connection::Online(_))
        && s.link_draft
            .as_ref()
            .is_some_and(|draft| !draft.owns_selection(s))
    {
        s.link_draft = None;
        return true;
    }
    let visible = editing(s);
    let Some(draft) = &mut s.link_draft else {
        return false;
    };
    if let Some(result) = ready(&mut draft.save) {
        match result {
            Ok(()) => {
                s.link_draft = None;
                if visible && matches!(tx.focused(), Some("terminal-pr-url" | "terminal-pr-save")) {
                    tx.focus_when_shown("terminal-link-pr", false);
                }
            }
            Err(error) => draft.error = Some(error),
        }
        return true;
    }
    let Some(result) = ready(&mut draft.lookup) else {
        return false;
    };
    match result {
        Ok(matches) => draft.matches = Some(matches),
        Err(error) => draft.error = Some(error),
    }
    true
}

/// Starts a link draft for the agent's task, unless one is open, and focuses its field.
pub(crate) fn start(s: &mut State, agent: &str, target: &Target, tx: &mut Tx) {
    if s.link_draft
        .as_ref()
        .is_none_or(|draft| draft.agent != agent)
    {
        s.link_draft = Some(Draft::new(agent.to_owned(), target.clone()));
    }
    tx.focus_when_shown("terminal-pr-url", false);
}

pub(crate) fn view(s: &State, agent: &Agent, find_branch: bool, touch: bool) -> El {
    let edit = s
        .link_draft
        .as_ref()
        .filter(|draft| draft.agent == agent.id);
    let id = agent.id.clone();
    let target = agent.target.clone();
    let branch = (find_branch && edit.is_none()).then(|| {
        let id = id.clone();
        let target = target.clone();
        chrome_button("find-unlinked-pr", "Find by branch", false, move |s, tx| {
            if s.snapshot.selected.as_ref() == Some(&target) {
                s.link_draft = Some(Draft::new(id.clone(), target.clone()));
                lookup(s, tx);
                tx.focus_when_shown("terminal-pr-url", false);
            }
        })
        .press_on_return()
        .h(target_size(touch, 26.0))
    });
    let mut panel = col().key("terminal-pr-editor").w_full().gap(6.0).child(
        row()
            .items_center()
            .flex_wrap()
            .min_w(0.0)
            .gap(6.0)
            .children(branch)
            .child(with_availability(
                chrome_button(
                    "terminal-link-pr",
                    if edit.is_some() { "Cancel" } else { "Link PR" },
                    false,
                    move |s, tx| {
                        if s.snapshot.selected.as_ref() != Some(&target) {
                            return;
                        }
                        if s.link_draft.as_ref().is_some_and(|draft| draft.agent == id) {
                            s.link_draft = None;
                        } else {
                            s.link_draft = Some(Draft::new(id.clone(), target.clone()));
                            tx.focus_when_shown("terminal-pr-url", false);
                        }
                    },
                )
                .press_on_return()
                .h(target_size(touch, 26.0)),
                edit.map_or_else(|| s.hq_worker.is_some(), |draft| draft.save.is_none()),
            )),
    );
    let Some(draft) = edit else {
        return panel;
    };
    let saving = draft.save.is_some();
    panel = panel
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    form_field(&draft.value)
                        .h(target_size(touch, 34.0))
                        .key("terminal-pr-url")
                        .grow(1.0)
                        .min_w(0.0)
                        .label("GitHub pull request")
                        .placeholder(if touch { "GitHub PR URL" } else { "GitHub URL or owner/repo#N" }, color(theme::MUTED))
                        .help("GitHub URL or owner/repo#N")
                        .on_edit(|s: &mut State| {
                            &mut s.link_draft.as_mut().expect("Link editor is visible").value
                        })
                        .on_input_key(|s: &mut State, event, tx| {
                            match event.key {
                                Key::Enter => save(s, tx),
                                Key::Escape => {
                                    if s.link_draft
                                        .as_ref()
                                        .is_none_or(|draft| draft.save.is_none())
                                    {
                                        s.link_draft = None;
                                        tx.focus_when_shown("terminal-link-pr", false);
                                    }
                                }
                                _ => return false,
                            }
                            true
                        }),
                )
                .child(with_availability(
                    primary_button(
                        "terminal-pr-save",
                        if saving { "Linking…" } else { "Link" },
                        save,
                    )
                    .h(target_size(touch, 30.0))
                    .min_w(target_size(touch, 0.0)),
                    s.hq_worker.is_some() && !saving,
                )),
        )
        .child(
            row().w_full().child(with_availability(
                chrome_button(
                    "terminal-pr-branch",
                    if draft.lookup.is_some() {
                        "Finding PRs…"
                    } else {
                        "Find by branch"
                    },
                    false,
                    lookup,
                )
                .press_on_return()
                .h(target_size(touch, 26.0)),
                s.hq_worker.is_some() && !saving && draft.lookup.is_none(),
            )),
        );
    if let Some(error) = &draft.error {
        panel = panel.child(
            text(error)
                .key("terminal-pr-error")
                .font(font(12.0, 450.0))
                .color(color(theme::WORKING))
                .wrap(),
        );
    }
    if let Some(matches) = &draft.matches {
        panel = panel.child(
            label(format!("Open PRs for {}", matches.branch))
                .key("terminal-pr-branch-name")
                .wrap(),
        );
        let mut available = false;
        for pull in &matches.pulls {
            if s.attention
                .review_links
                .iter()
                .any(|link| link.agent == agent.id && link.key == pull.key)
            {
                continue;
            }
            available = true;
            let key = pull.key.clone();
            let owner = agent.id.clone();
            panel = panel.child(
                col()
                    .key(format!("terminal-pr-candidate/{}", pull.key))
                    .role("button")
                    .label(format!("{} · {}", pull.key, pull.title))
                    .help(&pull.title)
                    .w_full()
                    .min_w(0.0)
                    .focusable(true)
                    .padding(8.0)
                    .gap(3.0)
                    .radius(5.0)
                    .fill(color(theme::CHROME))
                    .hover(color(theme::SELECTED))
                    .on_press_tx(crate::journal::press(
                        "pr-candidate",
                        move |s: &mut State, tx| {
                            if let Some(draft) = &mut s.link_draft
                                && draft.agent == owner
                                && draft.save.is_none()
                            {
                                draft.value = TextEdit::new(&key);
                                draft.error = None;
                                tx.focus_when_shown("terminal-pr-url", false);
                            }
                        },
                    ))
                    .press_on_return()
                    .child(
                        text(&pull.title)
                            .font(font(12.0, 550.0))
                            .color(color(theme::TEXT))
                            .wrap(),
                    )
                    .child(
                        text(&pull.key)
                            .font(font(10.0, 500.0).mono())
                            .color(color(theme::LINK))
                            .truncate(),
                    ),
            );
        }
        if !available {
            panel = panel.child(label("No unlinked open PRs found.").wrap());
        }
        if matches.partial {
            panel = panel
                .child(label("Showing available results. You can also paste the PR URL.").wrap());
        }
    }
    panel
}
