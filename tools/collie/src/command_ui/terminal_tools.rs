use collie::{backend::Target, worker::Connection};
use rune::{El, Key, KeyEvent, Tx, row, text};

use super::{companion, pane_sizes, rename, split, tabs};
use crate::{
    State, theme,
    ui::{
        anchored_menu, chrome_button, color, font, label, menu_item, terminal_for,
        with_availability,
    },
};

pub(crate) const TRIGGER: &str = "terminal-actions";
pub(crate) const CLOSE_ACTION: &str = "close-terminal";
const MENU: &str = "terminal-action-strip";

pub(super) fn owns_focus(tx: &Tx) -> bool {
    tx.focus_within(MENU) || tx.focused() == Some(TRIGGER)
}

pub(crate) fn compact(s: &State) -> bool {
    if s.today.open {
        crate::today_ui::terminal_width(s) < 610.0
    } else {
        pane_sizes::compact_tools(s)
    }
}

pub(super) fn compact_identity(s: &State) -> bool {
    let width = if s.today.open {
        crate::today_ui::terminal_width(s)
    } else {
        pane_sizes::work_width(s)
    };
    width < 520.0
}

pub(crate) fn reset(s: &mut State) {
    s.command.terminal_tools = None;
}

pub(crate) fn take_focus_trigger(s: &mut State) -> Option<&'static str> {
    let open = expanded(s);
    reset(s);
    open.then_some(TRIGGER)
}

fn expanded(s: &State) -> bool {
    s.command
        .terminal_tools
        .as_ref()
        .is_some_and(|target| s.snapshot.selected.as_ref() == Some(target))
}

fn escape(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Default::default() || !expanded(s) {
        return false;
    }
    reset(s);
    tx.focus(TRIGGER, true);
    true
}

pub(crate) fn trigger(s: &State) -> El {
    chrome_button(TRIGGER, "⋯", expanded(s), |s, tx| {
        if expanded(s) {
            reset(s);
            return;
        }
        s.command.terminal_tools = s.snapshot.selected.clone();
        let first = if split::has_controls(s) {
            "split-right"
        } else if !s.today.open && !split::visible(s) {
            "pin-terminal"
        } else {
            CLOSE_ACTION
        };
        tx.focus_when_shown(first, tx.by_keys());
    })
    .press_on_return()
    .w(28.0)
    .h(26.0)
    .px(4.0)
    .label(if expanded(s) {
        "Hide terminal actions"
    } else {
        "Show terminal actions"
    })
    .help("Terminal actions")
    .expanded(expanded(s))
    .on_key(escape)
}

pub(super) fn close_label(s: &State, target: &Target) -> &'static str {
    match s.active_terminal_agent(target) {
        Some(agent) if agent.background_viewer => "Close viewer",
        Some(_) => "Archive task…",
        None if split::selected_in_group(s, target) => "Close pane",
        None => "Close terminal",
    }
}

fn current_directory(s: &State) -> Option<&str> {
    let target = s.snapshot.selected.as_ref()?;
    terminal_for(s, target)
        .map(|block| block.cwd.as_str())
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| {
            s.attention
                .agents
                .iter()
                .find(|agent| {
                    &agent.target == target && agent.archived_at.is_none() && !agent.cwd.is_empty()
                })
                .map(|agent| agent.cwd.as_str())
        })
}

fn task_is_current(s: &State, target: &Target, agent: Option<&str>) -> bool {
    expanded(s)
        && s.snapshot.selected.as_ref() == Some(target)
        && s.active_terminal_agent(target)
            .map(|entry| entry.id.as_str())
            == agent
}

pub(super) fn wait_title(s: &State, target: &Target) -> &'static str {
    if s.attention.waits.iter().any(|wait| &wait.target == target) {
        "Edit wait…"
    } else {
        "Park task…"
    }
}

fn task_actions(s: &State, target: &Target) -> [Option<El>; 4] {
    if terminal_for(s, target).is_none() {
        return [None, None, None, None];
    }
    let online = matches!(s.snapshot.connection, Connection::Online(_));
    let agent = s
        .active_terminal_agent(target)
        .map(|entry| entry.id.clone());
    let rename = (agent.is_some() || online).then(|| {
        let (key, caption, ready) = if agent.is_some() {
            ("rename-agent", "Rename task…", s.hq_worker.is_some())
        } else {
            ("rename-terminal", "Rename terminal…", online)
        };
        let target = target.clone();
        let owner = agent.clone();
        with_availability(
            menu_item(key, caption, false, move |s, tx| {
                if task_is_current(s, &target, owner.as_deref()) {
                    if let Some(id) = &owner {
                        rename::agent(s, id, tx);
                    } else {
                        rename::terminal(s, &target, tx);
                    }
                }
            })
            .h(26.0),
            ready,
        )
    });
    // A reference to paste to another agent, which `collie-hq session` expands.
    let reference = agent.is_some().then(|| {
        let target = target.clone();
        let owner = agent.clone();
        menu_item(
            "copy-session-reference",
            "Copy session reference",
            false,
            move |s, tx| {
                if task_is_current(s, &target, owner.as_deref()) {
                    super::session_ref::copy(s, &target, tx);
                }
            },
        )
        .h(26.0)
    });
    let restart = s
        .active_terminal_agent(target)
        .filter(|entry| !entry.background_viewer)
        .map(|entry| {
            let target = target.clone();
            let owner = entry.id.clone();
            // An outdated session lacks hooks HQ added since it launched, such as the one
            // that links the PRs it opens.
            let (caption, help) = if entry.outdated {
                (
                    "Restart to update",
                    "This session started before Collie's hooks changed. Restart it to pick them up, keeping its PRs, epics, questions and notes",
                )
            } else {
                (
                    "Restart session",
                    "Start the agent again in a new terminal here, keeping its PRs, epics, questions and notes",
                )
            };
            with_availability(
                menu_item("restart-agent", caption, false, move |s, tx| {
                    if task_is_current(s, &target, Some(&owner)) {
                        reset(s);
                        s.restart_agent(&owner, tx);
                    }
                })
                .help(help)
                .h(26.0),
                s.hq_worker.is_some(),
            )
        });
    let park = (s.hq_expected() && online).then(|| {
        let caption = wait_title(s, target);
        let target = target.clone();
        with_availability(
            menu_item("park-task", caption, false, move |s, tx| {
                if s.hq_worker.is_some() && task_is_current(s, &target, agent.as_deref()) {
                    s.edit_wait(target.clone(), tx);
                }
            })
            .h(26.0),
            s.hq_worker.is_some(),
        )
    });
    [rename, reference, park, restart]
}

pub(crate) fn popover(s: &State) -> Option<El> {
    let target = s.snapshot.selected.as_ref()?;
    #[cfg(collie_webview)]
    if s.html.open() {
        return None;
    }
    (super::showing_shell_workspace(s) && expanded(s)).then(|| {
        let close = target.clone();
        let find = target.clone();
        let menu = anchored_menu(MENU, "Terminal actions", TRIGGER);
        #[cfg(target_os = "android")]
        let menu = menu.children(s.hq_worker.is_some().then(|| {
            menu_item(
                "terminal-attach-image",
                "Attach PNG image…",
                false,
                |s, tx| {
                    reset(s);
                    crate::terminal::attach_image(s, tx);
                },
            )
            .h(44.0)
        }));
        menu.w(230.0)
            .on_key(escape)
            .children(current_directory(s).map(|directory| {
                row()
                    .min_w(0.0)
                    .gap(7.0)
                    .px(8.0)
                    .h(24.0)
                    .items_center()
                    .child(label("Folder"))
                    .child(
                        text(directory)
                            .key("terminal-action-directory")
                            .font(font(10.5, 450.0).mono())
                            .color(color(theme::MUTED))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate_head()
                            .help(directory),
                    )
            }))
            .children(split::controls(s))
            .children(
                (!s.today.open && !split::visible(s)).then(|| companion::pin_button(s).h(26.0)),
            )
            .children(pane_sizes::can_toggle_focus(s).then(|| {
                menu_item(
                    "hide-command-panels",
                    "Hide side panels",
                    false,
                    pane_sizes::toggle_focus,
                )
                .h(26.0)
            }))
            .children(tabs::scope_action(s).map(|title| {
                menu_item("tab-scope", title, false, |s, tx| {
                    if expanded(s) {
                        reset(s);
                        tabs::toggle_scope(s, tx);
                        tx.focus_when_shown(TRIGGER, tx.by_keys());
                    }
                })
                .h(26.0)
            }))
            .children(
                s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| &frame.target == target)
                    .then(|| {
                        menu_item(
                            "terminal-search-open",
                            "Find output",
                            false,
                            move |s, tx| {
                                if s.snapshot.selected.as_ref() == Some(&find) && expanded(s) {
                                    reset(s);
                                    crate::terminal::search::open(s, tx);
                                }
                            },
                        )
                        .help("Search the terminal buffer")
                        .h(26.0)
                    }),
            )
            .children(task_actions(s, target).into_iter().flatten())
            .child(
                menu_item(CLOSE_ACTION, close_label(s, target), false, move |s, tx| {
                    if s.snapshot.selected.as_ref() == Some(&close) && expanded(s) {
                        reset(s);
                        s.ask_terminal_close(close.clone(), tx);
                    }
                })
                .h(26.0),
            )
    })
}
