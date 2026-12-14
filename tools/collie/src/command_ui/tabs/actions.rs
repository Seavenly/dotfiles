use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use collie::{
    backend::{Session, Target, Window},
    server_id::server_of,
    worker::{Command, Connection, LayoutChange},
};
use rune::{El, Key, KeyEvent, PopupItem, PopupMenu, Tx};
use tokio::sync::oneshot;

use crate::{
    State,
    command_ui::{navigation, rename},
};

const MOVE_TIMEOUT: Duration = Duration::from_secs(15);

pub(in crate::command_ui) fn space_online(s: &State, session: &str) -> bool {
    if crate::servers::multiple(s)
        && let Some(worker) = &s.worker
    {
        worker
            .server_status(server_of(session))
            .is_some_and(|host| {
                matches!(host.connection, Connection::Online(_))
                    && host.catalog_loaded
                    && host.catalog_error.is_none()
            })
    } else {
        matches!(s.snapshot.connection, Connection::Online(_))
    }
}

fn same_server_destination(source: &str, destination: &str) -> bool {
    destination != source && server_of(destination) == server_of(source)
}

fn can_transfer_from(s: &State, source: &str) -> bool {
    if s.today.open
        || !s
            .snapshot
            .sessions
            .iter()
            .any(|space| same_server_destination(source, &space.session_id))
    {
        return false;
    }
    if crate::servers::multiple(s)
        && let Some(worker) = &s.worker
    {
        worker.server_status(server_of(source)).is_some_and(|host| {
            matches!(host.connection, Connection::Online(_))
                && host.native_window_ops
                && host.catalog_loaded
                && host.catalog_error.is_none()
        })
    } else {
        s.snapshot.native_window_ops
    }
}

pub(in crate::command_ui) fn can_transfer(s: &State) -> bool {
    s.snapshot
        .selected
        .as_ref()
        .is_some_and(|t| can_transfer_from(s, &t.session))
}

fn destinations(s: &State, source: &str) -> PopupMenu {
    PopupMenu::new().items(
        s.snapshot
            .sessions
            .iter()
            .filter(|space| same_server_destination(source, &space.session_id))
            .map(|space| PopupItem::new(format!("transfer/{}", space.session_id), &space.label)),
    )
}

pub(in crate::command_ui) fn open_transfer(s: &mut State, tx: &mut Tx) {
    if !can_transfer(s) {
        return;
    }
    let Some(target) = s.snapshot.selected.as_ref() else {
        return;
    };
    let Some(window) = crate::ui::terminal_for(s, target).and_then(|block| block.window_id.clone())
    else {
        return;
    };
    let actions = TabActions {
        session: target.session.clone(),
        window,
        epoch: s.snapshot.connection_epoch,
        all_shells: s.command.preferences.shell_tabs_all_spaces,
        rename: false,
    };
    let target = target.clone();
    tx.popup_menu(
        destinations(s, &target.session),
        "workspace-tabs",
        move |s: &mut State, item, _| {
            if s.snapshot.selected.as_ref() == Some(&target)
                && let Some(destination) = item.and_then(|item| item.strip_prefix("transfer/"))
            {
                actions.transfer(s, destination);
            }
        },
    );
}

pub(crate) struct PendingMove {
    session: String,
    epoch: u64,
    deadline: Instant,
    confirmation: Confirmation,
}

enum Confirmation {
    Response(oneshot::Receiver<Result<u64, String>>),
    Catalog(u64),
}

#[derive(Clone, Copy)]
enum Direction {
    Earlier,
    Later,
}

#[derive(Clone, Copy)]
pub(super) enum Location {
    Strip,
    Sidebar,
}

impl Location {
    fn direction(self, event: &KeyEvent) -> Option<Direction> {
        let mods = event.mods;
        if mods.cmd || mods.ctrl || mods.logo {
            return None;
        }
        match (self, &event.key, mods.alt, mods.shift) {
            (Self::Strip, Key::Left, true, false) | (Self::Sidebar, Key::Up, false, true) => {
                Some(Direction::Earlier)
            }
            (Self::Strip, Key::Right, true, false) | (Self::Sidebar, Key::Down, false, true) => {
                Some(Direction::Later)
            }
            _ => None,
        }
    }

    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Strip => ("Move tab left", "Move tab right"),
            Self::Sidebar => ("Move tab up", "Move tab down"),
        }
    }
}

struct TabActions {
    session: String,
    window: String,
    epoch: u64,
    all_shells: bool,
    rename: bool,
}

impl TabActions {
    fn space<'a>(&self, s: &'a State) -> Option<&'a Session> {
        if self.epoch != s.snapshot.connection_epoch
            || !space_online(s, &self.session)
            || self.all_shells != s.command.preferences.shell_tabs_all_spaces
        {
            return None;
        }
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == self.session)
    }

    fn position(&self, s: &State, direction: Direction) -> Option<Option<String>> {
        let space = self.space(s)?;
        let windows = &space.windows;
        let addresses = super::visible_windows(s, &self.session);
        if !addresses.contains(&self.window) {
            return None;
        }
        let visible = |window: &Window| addresses.contains(&window.window_id);
        let index = windows
            .iter()
            .position(|window| window.window_id == self.window)?;
        match direction {
            Direction::Earlier => windows[..index]
                .iter()
                .rfind(|window| visible(window))
                .map(|window| Some(window.window_id.clone())),
            Direction::Later => {
                let neighbor = windows[index + 1..].iter().position(visible)? + index + 1;
                Some(
                    windows
                        .get(neighbor + 1)
                        .map(|window| window.window_id.clone()),
                )
            }
        }
    }

    fn move_tab(&self, s: &mut State, direction: Direction, tx: &mut Tx) {
        let Some(before) = self.position(s, direction) else {
            return;
        };
        queue_move(s, &self.session, &self.window, before, self.epoch, tx);
    }

    fn open_rename(&self, s: &mut State, tx: &mut Tx) -> bool {
        if !self.rename || self.space(s).is_none() {
            return false;
        }
        rename::window(s, &self.session, &self.window, tx);
        true
    }

    fn transfer(&self, s: &mut State, destination: &str) {
        let Some(space) = self.space(s) else { return };
        let active = s.snapshot.selected.as_ref().filter(|target| {
            target.session == self.session
                && space.blocks.iter().any(|block| {
                    block.block_id == target.block
                        && block.window_id.as_deref() == Some(&self.window)
                })
        });
        let follow = active.is_some();
        let source = active.cloned().or_else(|| {
            space
                .blocks
                .iter()
                .find(|block| block.terminal() && block.window_id.as_deref() == Some(&self.window))
                .map(|block| Target {
                    session: self.session.clone(),
                    block: block.block_id.clone(),
                })
        });
        if let Some(source) = source
            && same_server_destination(&self.session, destination)
            && can_transfer_from(s, &self.session)
            && s.snapshot
                .sessions
                .iter()
                .any(|space| space.session_id == destination)
        {
            s.request_native_open(follow, |reply| Command::TransferWindow {
                source,
                window: self.window.clone(),
                destination: destination.to_owned(),
                reply,
            });
        }
    }
}

pub(super) fn queue_move(
    s: &mut State,
    session: &str,
    window: &str,
    before: Option<String>,
    epoch: u64,
    tx: &mut Tx,
) {
    if s.command.tab_move.is_some() {
        return;
    }
    let Some(worker) = &s.worker else { return };
    let (reply, response) = oneshot::channel();
    let command = Command::Layout(
        LayoutChange::ReorderTab {
            session: session.to_owned(),
            window: window.to_owned(),
            before,
        },
        reply,
    );
    match worker.send_for(epoch, command) {
        Ok(()) => {
            s.command.tab_move = Some(PendingMove {
                session: session.to_owned(),
                epoch,
                deadline: Instant::now() + MOVE_TIMEOUT,
                confirmation: Confirmation::Response(response),
            });
            tx.wake_after(MOVE_TIMEOUT);
        }
        Err(error) => navigation::set_feedback(s, error.to_string(), tx),
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let stale_drag = super::drag::clear_stale(s);
    let Some(pending) = &mut s.command.tab_move else {
        return stale_drag;
    };
    let disconnected = "The Rex connection changed. Check the tab order before retrying.";
    let result = match &mut pending.confirmation {
        _ if pending.epoch != s.snapshot.connection_epoch => Err(disconnected.to_owned()),
        _ if Instant::now() >= pending.deadline => {
            Err("The updated Rex tab order has not arrived.".into())
        }
        Confirmation::Response(response) => match response.try_recv() {
            Ok(Ok(revision)) => {
                pending.confirmation = Confirmation::Catalog(revision);
                return poll(s, tx) || stale_drag;
            }
            Ok(Err(error)) => Err(error),
            Err(oneshot::error::TryRecvError::Closed) => Err(disconnected.to_owned()),
            Err(oneshot::error::TryRecvError::Empty) => return stale_drag,
        },
        Confirmation::Catalog(revision) => {
            if s.snapshot
                .sessions
                .iter()
                .find(|space| space.session_id == pending.session)
                .is_some_and(|space| space.layout_revision < *revision)
            {
                return stale_drag;
            }
            Ok(())
        }
    };
    s.command.tab_move = None;
    if let Err(message) = result {
        navigation::set_feedback(s, message, tx);
    }
    true
}

pub(super) fn bind(
    element: El,
    s: &State,
    space: &Session,
    window: &str,
    rename: bool,
    location: Location,
) -> El {
    let actions = Rc::new(TabActions {
        session: space.session_id.clone(),
        window: window.to_owned(),
        epoch: s.snapshot.connection_epoch,
        all_shells: s.command.preferences.shell_tabs_all_spaces,
        rename,
    });
    let keyboard = actions.clone();
    let element = if rename && matches!(location, Location::Strip) {
        let pointer = actions.clone();
        element.on_double_press_tx(move |s, tx| {
            pointer.open_rename(s, tx);
        })
    } else {
        element
    };
    element
        .on_key(move |s: &mut State, event, tx| {
            if event.key == Key::Function(2) && event.mods == Default::default() {
                return keyboard.open_rename(s, tx);
            }
            let Some(direction) = location.direction(event) else {
                return false;
            };
            if matches!(location, Location::Strip) || !tx.key_repeat() {
                keyboard.move_tab(s, direction, tx);
            }
            true
        })
        .on_secondary_press(move |s: &mut State, press, tx| {
            if actions.space(s).is_none() {
                return;
            }
            let mut menu = PopupMenu::new();
            if actions.rename {
                menu = menu
                    .item(PopupItem::new("rename-tab", "Rename tab"))
                    .separator();
            }
            let ready = s.command.tab_move.is_none();
            let (earlier, later) = location.labels();
            let mut menu = menu
                .item(
                    PopupItem::new("move-left", earlier)
                        .enabled(ready && actions.position(s, Direction::Earlier).is_some()),
                )
                .item(
                    PopupItem::new("move-right", later)
                        .enabled(ready && actions.position(s, Direction::Later).is_some()),
                );
            if can_transfer_from(s, &actions.session) {
                menu = menu
                    .separator()
                    .submenu("Move tab to Space", destinations(s, &actions.session));
            }
            let actions = actions.clone();
            tx.popup_menu(menu, press, move |s: &mut State, item, tx| match item {
                Some("rename-tab") => {
                    actions.open_rename(s, tx);
                }
                Some("move-left") => actions.move_tab(s, Direction::Earlier, tx),
                Some("move-right") => actions.move_tab(s, Direction::Later, tx),
                Some(item) if item.starts_with("transfer/") => {
                    actions.transfer(s, &item["transfer/".len()..])
                }
                _ => (),
            });
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie::server_id::qualify;
    #[test]
    fn tab_transfers_stay_on_the_source_server() {
        let remote = qualify("work", "one");
        assert!(same_server_destination("one", "two"));
        assert!(same_server_destination(&remote, &qualify("work", "two")));
        assert!(!same_server_destination(&remote, &remote));
        assert!(!same_server_destination(&remote, "two"));
        assert!(!same_server_destination("two", &remote));
        assert!(!same_server_destination(&remote, &qualify("other", "two")));
    }
}
