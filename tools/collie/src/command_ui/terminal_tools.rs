use collie::{
    backend::Target,
    worker::{Command, Connection},
};
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, Tx, row, text};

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
    let width = if s.compact_layout {
        pane_sizes::terminal_toolbar_width(s)
    } else if s.today.open {
        crate::today_ui::terminal_width(s)
    } else {
        pane_sizes::work_width(s)
    };
    width < 520.0
}

pub(crate) fn layout_in_menu(s: &State) -> bool {
    s.compact_layout && pane_sizes::terminal_toolbar_width(s) < 550.0
}

pub(crate) fn narrow_touch_toolbar(s: &State) -> bool {
    s.compact_layout && pane_sizes::terminal_toolbar_width(s) < 280.0
}

pub(super) fn new_in_menu(s: &State) -> bool {
    s.compact_layout
        && s.snapshot.selected.is_some()
        && pane_sizes::terminal_toolbar_width(s) < 200.0
}

pub(crate) fn shared_size(s: &State) -> Option<String> {
    let frame = s.snapshot.frame.as_ref()?;
    (s.snapshot.terminal_owned_elsewhere && s.snapshot.selected.as_ref() == Some(&frame.target))
        .then(|| format!("{}×{}", frame.columns, frame.height()))
}

pub(crate) fn resize_help(s: &State) -> String {
    let current = shared_size(s).map_or(String::new(), |size| format!(" from {size}"));
    let (columns, rows) = s.terminal_size;
    format!("Resize the shared terminal{current} to {columns}×{rows} on all clients")
}

pub(crate) fn resize_here(s: &mut State, target: &Target, tx: &mut Tx) {
    if s.snapshot.selected.as_ref() != Some(target) || !s.snapshot.terminal_owned_elsewhere {
        return;
    }
    reset(s);
    let (cols, rows) = s.terminal_size;
    if s.send(Command::TakeTerminalSize {
        target: target.clone(),
        cols,
        rows,
        selection: s.snapshot.selection_ack,
    }) {
        s.terminal_resize = Some(crate::TerminalResize::Queued(target.clone(), cols, rows));
    }
    tx.focus("terminal", false);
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

pub(crate) fn trigger(s: &State, folded: bool) -> El {
    chrome_button(TRIGGER, "⋯", expanded(s), move |s, tx| {
        if expanded(s) {
            reset(s);
            return;
        }
        s.command.terminal_tools = s.snapshot.selected.clone();
        let first = if folded || new_in_menu(s) {
            "new-terminal-from-actions"
        } else if s.snapshot.terminal_owned_elsewhere && layout_in_menu(s) {
            "take-control"
        } else if split::has_controls(s) {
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

fn task_actions(s: &State, target: &Target, height: f32) -> [Option<El>; 4] {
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
            .h(height),
            ready,
        )
    });
    // A reference to paste to another agent, which `collie-hq session` expands.
    let reference = super::session_ref::label(agent.is_some(), target).map(|title| {
        let target = target.clone();
        let owner = agent.clone();
        menu_item(
            "copy-session-reference",
            title,
            false,
            move |s, tx| {
                if task_is_current(s, &target, owner.as_deref()) {
                    super::session_ref::copy(s, &target, tx);
                }
            },
        )
        .h(height)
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
                .h(height),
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
            .h(height),
            s.hq_worker.is_some(),
        )
    });
    [rename, reference, park, restart]
}

fn report_action(s: &State, target: &Target, height: f32) -> Option<El> {
    #[cfg(collie_webview)]
    if crate::reports::published(s, target).is_some() {
        let owner = target.clone();
        return Some(with_availability(
            menu_item("terminal-menu-report", "Open task report", false, move |s, tx| {
                if expanded(s) && s.snapshot.selected.as_ref() == Some(&owner) {
                    reset(s);
                    crate::local_html::show_task(s, &owner);
                    if tx.by_keys() && s.html.open() {
                        crate::local_html::focus_returned_report(s, tx);
                    }
                }
            })
            .h(height),
            s.hq_worker.is_some(),
        ));
    }
    let _ = (s, target, height);
    None
}

pub(crate) fn popover(s: &State, touch: bool, folded: bool) -> Option<El> {
    let target = s.snapshot.selected.as_ref()?;
    #[cfg(collie_webview)]
    if s.html.open() {
        return None;
    }
    (super::showing_shell_workspace(s) && expanded(s)).then(|| {
        let close = target.clone();
        let find = target.clone();
        let resize = target.clone();
        let create = target.clone();
        let height = if touch { 44.0 } else { 26.0 };
        let menu = anchored_menu(MENU, "Terminal actions", TRIGGER);
        let menu = if touch {
            menu.anchored_fit(TRIGGER, Side::Bottom, Align::End, 4.0)
                .anchored_in("workspace-terminal-pane")
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
        } else {
            menu
        };
        let menu = menu.w(230.0)
            .on_key(escape)
            .children((folded || new_in_menu(s)).then(|| {
                menu_item(
                    "new-terminal-from-actions",
                    "New terminal",
                    false,
                    move |s, _| {
                        if expanded(s) && s.snapshot.selected.as_ref() == Some(&create) {
                            reset(s);
                            s.new_terminal(&create.session);
                        }
                    },
                )
                .h(height)
                .help("New terminal in this space")
            }));
        let menu = menu.children(folded.then(|| report_action(s, target, height)).flatten());
        let menu = menu.child(menu_item("rex-details", "Terminal details…", false, |s, tx| {
            reset(s);
            crate::rex_ui::open(s, tx);
        }).h(height));
        let menu = menu.children(crate::terminal::selection::touch_actions(s).into_iter().flatten());
        let menu = menu.child(
            menu_item("terminal-attach-file", "Attach file…", false, |s, tx| {
                reset(s);
                crate::terminal::file_upload::pick(s, tx);
            }).h(height)
        );
        let menu = menu.children((touch || s.compact_layout || cfg!(target_os = "android")).then(|| {
            menu_item(
                "terminal-attach-image",
                "Attach image…",
                false,
                |s, tx| {
                    reset(s);
                    crate::terminal::attach_image(s, tx);
                },
            )
            .h(44.0)
        }));
        #[cfg(all(target_os = "android", collie_webview))]
        let menu = menu.child(
            menu_item(
                "terminal-scroll-trace",
                if crate::terminal::touch_scroll::has_trace() {
                    "Attach scroll trace"
                } else {
                    "Record scroll trace"
                },
                false,
                |s, tx| {
                    reset(s);
                    crate::terminal::touch_scroll::trace_action(s, tx);
                },
            )
            .h(height),
        );
        menu
            .children(
                (s.snapshot.terminal_owned_elsewhere && (folded || layout_in_menu(s))).then(|| {
                    menu_item(
                        "take-control",
                        "Resize here",
                        false,
                        move |s, tx| {
                            resize_here(s, &resize, tx);
                        },
                    )
                    .h(height)
                    .help(resize_help(s))
                }),
            )
            .children(current_directory(s).map(|directory| {
                row()
                    .key("terminal-action-directory-row")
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
            .children(split::controls(s, height))
            .children(
                (folded || layout_in_menu(s))
                    .then(|| split::layers::actions(s, height))
                    .into_iter()
                    .flatten(),
            )
            .children(
                (!s.today.open && !split::visible(s)).then(|| companion::pin_button(s).h(height)),
            )
            .children(pane_sizes::can_toggle_focus(s).then(|| {
                menu_item(
                    "hide-command-panels",
                    "Hide side panels",
                    false,
                    pane_sizes::toggle_focus,
                )
                .h(height)
            }))
            .children(tabs::scope_action(s).map(|title| {
                menu_item("tab-scope", title, false, |s, tx| {
                    if expanded(s) {
                        reset(s);
                        tabs::toggle_scope(s, tx);
                        tx.focus_when_shown(TRIGGER, tx.by_keys());
                    }
                })
                .h(height)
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
                        .h(height)
                    }),
            )
            .children(task_actions(s, target, height).into_iter().flatten())
            .child(
                menu_item(CLOSE_ACTION, close_label(s, target), false, move |s, tx| {
                    if s.snapshot.selected.as_ref() == Some(&close) && expanded(s) {
                        reset(s);
                        s.ask_terminal_close(close.clone(), tx);
                    }
                })
                .h(height),
            )
    })
}
