use std::time::{Duration, Instant};

use collie::{
    backend::{Layout, PanePlacement, Target, Window},
    worker::{Command, Connection, PaneLayoutChange},
};
use rune::{Align, El, ScrollSpec, Side, Tx, col, row};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{Direction, selected_window, tab_name, terminal_window, workspace_visible};
use crate::{
    State,
    command_ui::{
        navigation::{self, FocusOrigin},
        showing_shell_workspace,
    },
    theme,
    ui::{button, color, label, terminal_for, with_availability},
};

const TRIGGER: &str = "terminal-floating-panes";
const TO_FLOAT: &str = "float-selected-pane";
const TO_TILE: &str = "tile-selected-pane";
const RESTORING: &str = "restore-requested-pane";
const TIMEOUT: Duration = Duration::from_secs(15);

pub(super) mod geometry;

#[derive(Default)]
pub(super) struct View {
    menu: Option<Visit>,
    pending: Option<Pending>,
    geometry: geometry::Geometry,
}

#[derive(Clone, PartialEq, Eq)]
struct Visit {
    epoch: u64,
    session: String,
    window: String,
}

impl Visit {
    fn current(s: &State) -> Option<Self> {
        let (_, session, window) = selected_window(s)?;
        Some(Self {
            epoch: s.snapshot.connection_epoch,
            session: session.session_id.clone(),
            window: window.window_id.clone(),
        })
    }

    fn is_current(&self, s: &State) -> bool {
        self.epoch == s.snapshot.connection_epoch
            && selected_window(s).is_some_and(|(_, session, window)| {
                self.session == session.session_id && self.window == window.window_id
            })
    }
}

struct Pending {
    visit: Visit,
    completion: Completion,
    origin: FocusOrigin,
    deadline: Instant,
    reply: Reply,
}

enum Completion {
    KeepTerminal,
    Restore {
        layer: String,
        target: Option<Target>,
    },
    Terminal(Target),
    Geometry(geometry::Adjustment),
}

pub(crate) fn restoring(s: &State) -> Option<El> {
    let pending = s.command.split.layers.pending.as_ref()?;
    (matches!(pending.completion, Completion::Restore { .. }) && pending.origin.is_current(s)).then(
        || {
            navigation::overlay_message("Restoring pane…")
                .key(RESTORING)
                .focusable(true)
        },
    )
}

pub(super) fn opening_terminal(s: &State, target: &Target) -> bool {
    s.command.split.layers.pending.as_ref().is_some_and(|pending| {
        matches!(&pending.completion, Completion::Restore { target: Some(current), .. } if current == target)
    })
}

pub(crate) fn restore_terminal(s: &mut State, target: &Target, tx: &mut Tx) -> bool {
    let Some((session, window)) = terminal_window(s, target) else {
        return false;
    };
    let Some((layer, _, _)) = window
        .floating_layers()
        .find(|(_, layout, minimized)| *minimized && layout.contains(&target.block))
    else {
        return false;
    };
    let visit = Visit {
        epoch: s.snapshot.connection_epoch,
        session: session.session_id.clone(),
        window: window.window_id.clone(),
    };
    let layer = layer.to_owned();
    let origin = FocusOrigin::capture(s);
    if let Some(pending) = &mut s.command.split.layers.pending {
        if matches!(&pending.completion, Completion::Restore { target: Some(current), .. } if current == target)
        {
            pending.origin = origin;
            tx.focus_when_shown(RESTORING, false);
        } else {
            navigation::set_feedback(s, "A pane update is already in progress.".into(), tx);
            tx.focus_when_shown("show-finder", false);
        }
        return true;
    }
    if !matches!(s.snapshot.connection, Connection::Online(_))
        || !submit(
            s,
            tx,
            &visit,
            Completion::Restore {
                layer: layer.clone(),
                target: Some(target.clone()),
            },
            PaneLayoutChange::SetFloatingMinimized {
                session: visit.session.clone(),
                layer,
                minimized: false,
            },
        )
    {
        navigation::set_feedback(s, "Could not request pane restore from Rex.".into(), tx);
        tx.focus_when_shown("show-finder", false);
    }
    true
}

enum Reply {
    Waiting(oneshot::Receiver<Result<u64, String>>),
    Revision(u64),
}

pub(crate) fn trigger(s: &State) -> Option<El> {
    let (target, _, window) = selected_window(s)?;
    if !workspace_visible(s)
        || (window.floating_layers().next().is_none() && placement(s, target, window).is_none())
    {
        return None;
    }
    let expanded = s
        .command
        .split
        .layers
        .menu
        .as_ref()
        .is_some_and(|visit| visit.is_current(s));
    Some(with_availability(
        button(TRIGGER, "Panes", |s, tx| {
            if s.command.split.layers.menu.is_some() {
                close(s, tx);
                return;
            }
            s.command.split.layers.menu = Visit::current(s);
            if let Some((target, _, window)) = selected_window(s) {
                if let Some((id, _, minimized)) = window.floating_layers().last() {
                    tx.focus_when_shown(item_key(id, minimized), tx.by_keys());
                } else if let Some(move_to) = placement(s, target, window) {
                    tx.focus_when_shown(move_key(&move_to), tx.by_keys());
                }
            }
        })
        .press_on_return()
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .h(26.0)
        .label("Manage panes")
        .expanded(expanded),
        matches!(s.snapshot.connection, Connection::Online(_))
            && s.command.split.layers.pending.is_none(),
    ))
}

fn placement(s: &State, target: &Target, window: &Window) -> Option<PanePlacement> {
    let tiled = window.tiled()?;
    let neighbor = terminal(
        s,
        &target.session,
        tiled
            .panes()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| *id != target.block)
            .map(str::to_owned),
    )?;
    if tiled.contains(&target.block) {
        Some(PanePlacement::Float)
    } else if window
        .floating()
        .any(|(_, layout)| layout.contains(&target.block))
    {
        Some(PanePlacement::Beside(neighbor.block))
    } else {
        None
    }
}

fn move_key(placement: &PanePlacement) -> &'static str {
    match placement {
        PanePlacement::Float => TO_FLOAT,
        PanePlacement::Beside(_) | PanePlacement::Dock { .. } => TO_TILE,
    }
}

fn move_action(s: &State, visit: &Visit, target: &Target, placement: PanePlacement) -> El {
    let key = move_key(&placement);
    let title = match &placement {
        PanePlacement::Float => "Float selected pane".into(),
        PanePlacement::Beside(anchor) | PanePlacement::Dock { anchor, .. } => {
            let neighbor = Target {
                session: visit.session.clone(),
                block: anchor.clone(),
            };
            let name = terminal_for(s, &neighbor).map_or("the tiled pane", tab_name);
            format!("Tile beside {name}")
        }
    };
    let target = target.clone();
    let visit = visit.clone();
    button(key, &title, move |s, tx| {
        if visit.is_current(s) && s.snapshot.selected.as_ref() == Some(&target) {
            submit(
                s,
                tx,
                &visit,
                Completion::Terminal(target.clone()),
                PaneLayoutChange::MovePane {
                    target: target.clone(),
                    window: visit.window.clone(),
                    placement: placement.clone(),
                },
            );
        } else {
            close(s, tx);
        }
    })
    .role("menuitem")
    .focus_ring(1.0, -1.0, color(theme::LINK))
    .w_full()
    .justify_start()
    .h(35.0)
    .px(8.0)
}

fn close(s: &mut State, tx: &mut Tx) {
    s.command.split.layers.menu = None;
    tx.focus_when_shown(TRIGGER, tx.by_keys());
}

fn item_key(id: &str, minimized: bool) -> String {
    let verb = if minimized { "restore" } else { "minimize" };
    format!("{verb}-floating/{id}")
}

fn terminal(s: &State, session: &str, blocks: impl Iterator<Item = String>) -> Option<Target> {
    blocks
        .map(|block| Target {
            session: session.to_owned(),
            block,
        })
        .find(|target| terminal_for(s, target).is_some())
}

fn name(s: &State, visit: &Visit, layout: &Layout) -> String {
    let blocks = layout.panes();
    let first = terminal(
        s,
        &visit.session,
        blocks.iter().map(|(id, _)| (*id).to_owned()),
    );
    first.map_or_else(
        || "Floating panes".into(),
        |target| {
            let name = s
                .active_terminal_agent(&target)
                .map(|agent| agent.title.as_str())
                .or_else(|| terminal_for(s, &target).map(tab_name))
                .unwrap_or("Floating panes");
            if blocks.len() == 1 {
                name.to_owned()
            } else {
                format!("{name} +{}", blocks.len() - 1)
            }
        },
    )
}

pub(crate) fn popover(s: &State) -> Option<El> {
    if !showing_shell_workspace(s) || !workspace_visible(s) {
        return None;
    }
    let visit = s.command.split.layers.menu.as_ref()?;
    if !visit.is_current(s) {
        return None;
    }
    let (target, _, window) = selected_window(s)?;
    let items: Vec<_> = window.floating_layers().collect();
    let move_pane = placement(s, target, window);
    if items.is_empty() && move_pane.is_none() {
        return None;
    }
    let count = items.len() + usize::from(move_pane.is_some());
    let height = (count as f32 * 35.0 + 12.0).min(260.0);
    Some(
        col()
            .key("floating-pane-menu")
            .role("menu")
            .label("Panes in this tab")
            .anchored(TRIGGER, Side::Bottom, Align::End, 6.0)
            .modal_tx(true, close)
            .focus_group()
            .w(270.0)
            .h(height)
            .padding(6.0)
            .radius(6.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::PANEL))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(items.into_iter().rev().map(|(id, layout, minimized)| {
                let title = name(s, visit, layout);
                let visit = visit.clone();
                let action = if minimized { "Restore" } else { "Minimize" };
                let key = item_key(id, minimized);
                let id = id.to_owned();
                row()
                    .w_full()
                    .h(35.0)
                    .gap(7.0)
                    .items_center()
                    .child(
                        label(&title)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .help_when_truncated(&title),
                    )
                    .child(
                        button(&key, action, move |s, tx| {
                            change(s, tx, &visit, &id, !minimized)
                        })
                        .role("menuitem")
                        .focus_ring(1.0, -1.0, color(theme::LINK))
                        .label(format!("{action} {title}"))
                        .h(26.0)
                        .px(8.0),
                    )
            }))
            .children(move_pane.map(|placement| move_action(s, visit, target, placement))),
    )
}

fn change(s: &mut State, tx: &mut Tx, visit: &Visit, id: &str, minimize: bool) {
    if s.command.split.layers.pending.is_some() || !visit.is_current(s) {
        return;
    }
    if !selected_window(s).is_some_and(|(_, _, window)| {
        window
            .floating_layers()
            .any(|(existing, _, minimized)| existing == id && minimized != minimize)
    }) {
        close(s, tx);
        return;
    }
    let restore = if minimize {
        Completion::KeepTerminal
    } else {
        Completion::Restore {
            layer: id.to_owned(),
            target: None,
        }
    };
    submit(
        s,
        tx,
        visit,
        restore,
        PaneLayoutChange::SetFloatingMinimized {
            session: visit.session.clone(),
            layer: id.to_owned(),
            minimized: minimize,
        },
    );
}

fn submit(
    s: &mut State,
    tx: &mut Tx,
    visit: &Visit,
    completion: Completion,
    change: PaneLayoutChange,
) -> bool {
    if s.command.split.layers.pending.is_some() {
        return false;
    }
    let (reply, receive) = oneshot::channel();
    if s.send(Command::PaneLayout(change, reply)) {
        s.command.split.layers.menu = None;
        match &completion {
            Completion::Restore { .. } => tx.focus_when_shown(RESTORING, false),
            Completion::Geometry(_) => {}
            _ => tx.focus_when_shown("terminal", false),
        }
        s.command.split.layers.pending = Some(Pending {
            visit: visit.clone(),
            completion,
            origin: FocusOrigin::capture(s),
            deadline: Instant::now() + TIMEOUT,
            reply: Reply::Waiting(receive),
        });
        tx.wake_after(TIMEOUT);
        true
    } else {
        false
    }
}

pub(super) fn can_change(s: &State) -> bool {
    s.command.split.layers.pending.is_none()
}

pub(super) fn reposition(s: &mut State, other: String, dock: Option<Direction>, tx: &mut Tx) {
    let (Some(visit), Some(target)) = (Visit::current(s), s.snapshot.selected.clone()) else {
        return;
    };
    submit(
        s,
        tx,
        &visit,
        Completion::Terminal(target.clone()),
        match dock {
            Some(edge) => PaneLayoutChange::MovePane {
                target,
                window: visit.window.clone(),
                placement: PanePlacement::Dock {
                    anchor: other,
                    axis: edge.axis(),
                    after: edge.after(),
                },
            },
            None => PaneLayoutChange::SwapPanes {
                target,
                window: visit.window.clone(),
                other,
            },
        },
    );
}

fn restored_terminal(s: &State, visit: &Visit, window: &Window, id: &str) -> Option<Target> {
    let (_, layout, _) = window
        .floating_layers()
        .find(|(current, _, minimized)| *current == id && !minimized)?;
    let focused = window
        .focused_block_id
        .as_deref()
        .filter(|id| layout.contains(id));
    terminal(
        s,
        &visit.session,
        focused
            .into_iter()
            .map(str::to_owned)
            .chain(layout.panes().into_iter().map(|(id, _)| id.to_owned())),
    )
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = geometry::clear_stale(s);
    if let Some(visit) = &s.command.split.layers.menu
        && (!visit.is_current(s)
            || !showing_shell_workspace(s)
            || !matches!(s.snapshot.connection, Connection::Online(_)))
    {
        s.command.split.layers.menu = None;
        changed = true;
    }
    let Some(mut pending) = s.command.split.layers.pending.take() else {
        return changed;
    };
    if pending.visit.epoch != s.snapshot.connection_epoch {
        return true;
    }
    if let Reply::Waiting(receive) = &mut pending.reply {
        match receive.try_recv() {
            Ok(Ok(revision)) => pending.reply = Reply::Revision(revision),
            Ok(Err(error)) => {
                navigation::set_feedback(s, error, tx);
                return true;
            }
            Err(TryRecvError::Closed) => {
                navigation::set_feedback(s, "Rex disconnected while updating the pane.".into(), tx);
                return true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    if let Reply::Revision(revision) = pending.reply
        && let Some(session) = s.snapshot.sessions.iter().find(|session| {
            session.session_id == pending.visit.session && session.layout_revision >= revision
        })
    {
        if showing_shell_workspace(s) {
            match &pending.completion {
                Completion::Restore { layer, target }
                    if pending.origin.is_current(s)
                        && matches!(tx.focused(), None | Some(RESTORING)) =>
                {
                    let destination = session
                        .windows
                        .iter()
                        .find(|window| window.window_id == pending.visit.window)
                        .and_then(|window| {
                            if let Some(target) = target {
                                (window.visible_layout_for(&target.block).is_some()
                                    && terminal_for(s, target).is_some())
                                .then(|| target.clone())
                            } else {
                                restored_terminal(s, &pending.visit, window, layer)
                            }
                        });
                    if let Some(target) = destination {
                        s.open_terminal(&target, tx);
                    } else {
                        navigation::set_feedback(
                            s,
                            "The requested pane is no longer available.".into(),
                            tx,
                        );
                    }
                }
                Completion::Terminal(target)
                    if pending.origin.matches_view(s)
                        && s.snapshot.selected.as_ref() == Some(target)
                        && matches!(tx.focused(), None | Some("terminal")) =>
                {
                    // Reparenting the terminal replaces Rune's focused element even
                    // though the Rex block and its input route stay the same.
                    tx.focus_when_shown("terminal", false);
                    crate::terminal::cursor::restart(s, tx);
                }
                _ => {}
            }
        }
        return true;
    }
    if Instant::now() >= pending.deadline {
        navigation::set_feedback(s, "The updated Rex pane layout has not arrived.".into(), tx);
        return true;
    }
    s.command.split.layers.pending = Some(pending);
    changed
}
