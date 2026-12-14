use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use collie::{server_id::server_of, worker::Command};
use rune::{El, Key, LiveRegion, PopupItem, PopupMenu, Tx};
use tokio::sync::oneshot;

use super::SPACES;
use crate::{
    State,
    command_ui::{Catalog, navigation, rename},
};

const TIMEOUT: Duration = Duration::from_secs(15);

struct SpaceRow {
    epoch: u64,
    session: String,
}

impl SpaceRow {
    fn current(&self, s: &State) -> bool {
        self.epoch == s.snapshot.connection_epoch
            && crate::command_ui::tabs::actions::space_online(s, &self.session)
    }

    fn neighbors(&self, s: &State) -> (Option<String>, Option<String>) {
        let catalog = Catalog::new(s);
        let mut previous: Option<&String> = None;
        let mut ids = catalog
            .spaces
            .iter()
            .filter(|(space, tabs)| {
                server_of(&space.session_id) == server_of(&self.session)
                    && catalog.space_target(s, space, tabs).is_some()
            })
            .map(|(space, _)| &space.session_id);
        while let Some(id) = ids.next() {
            if id == &self.session {
                return (previous.cloned(), ids.next().cloned());
            }
            previous = Some(id);
        }
        (None, None)
    }

    fn move_one(&self, s: &mut State, after: bool, tx: &mut Tx) {
        if !self.current(s) || s.command.space_move.is_some() {
            return;
        }
        let (up, down) = self.neighbors(s);
        let Some(neighbor) = (if after { down } else { up }) else {
            return;
        };
        let (reply, receive) = oneshot::channel();
        let command = Command::MoveSession {
            session: self.session.clone(),
            neighbor: neighbor.clone(),
            after,
            reply,
        };
        let Some(worker) = &s.worker else { return };
        match worker.send_for(self.epoch, command) {
            Ok(()) => {
                s.command.space_move = Some(PendingMove {
                    epoch: self.epoch,
                    session: self.session.clone(),
                    neighbor,
                    after,
                    reply: Some(receive),
                    deadline: Instant::now() + TIMEOUT,
                });
                tx.wake_after(TIMEOUT);
            }
            Err(error) => navigation::set_feedback(s, error.to_string(), tx),
        }
    }
}

pub(in crate::command_ui) struct PendingMove {
    epoch: u64,
    session: String,
    neighbor: String,
    after: bool,
    reply: Option<oneshot::Receiver<Result<(), String>>>,
    deadline: Instant,
}

impl PendingMove {
    fn confirmed(&self, s: &State) -> bool {
        let mut ordered = s.snapshot.sessions.iter().map(|space| &space.session_id);
        let (before, after) = if self.after {
            (&self.neighbor, &self.session)
        } else {
            (&self.session, &self.neighbor)
        };
        ordered.by_ref().any(|id| id == before) && ordered.any(|id| id == after)
    }

    fn confirmation(&mut self, s: &State) -> Option<Result<(), String>> {
        if s.snapshot.connection_epoch != self.epoch {
            return Some(Err(
                "The Rex connection changed. Check the space order before retrying.".into(),
            ));
        }
        if let Some(reply) = &mut self.reply {
            match reply.try_recv() {
                Ok(Ok(())) => self.reply = None,
                Ok(Err(error)) => return Some(Err(error)),
                Err(oneshot::error::TryRecvError::Closed) => {
                    return Some(Err("Rex disconnected while moving the space.".into()));
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        if self.reply.is_none() && self.confirmed(s) {
            return Some(Ok(()));
        }
        (Instant::now() >= self.deadline)
            .then(|| Err("The updated Rex space order has not arrived.".into()))
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut pending) = s.command.space_move.take() else {
        return false;
    };
    match pending.confirmation(s) {
        Some(Ok(())) => {
            let key = format!("space/{}", pending.session);
            if tx.focused() == Some(key.as_str()) {
                tx.scroll_into_view_in(SPACES, &key);
            }
            tx.announce("Space moved", LiveRegion::Polite);
        }
        Some(Err(error)) => navigation::set_feedback(s, error, tx),
        None => {
            s.command.space_move = Some(pending);
            return false;
        }
    }
    true
}

pub(in crate::command_ui) fn bind(element: El, s: &State, session: &str) -> El {
    let row = Rc::new(SpaceRow {
        epoch: s.snapshot.connection_epoch,
        session: session.to_owned(),
    });
    let keyboard = row.clone();
    element
        .on_key(move |s: &mut State, event, tx| {
            let mods = event.mods;
            if !mods.shift || mods.alt || mods.cmd || mods.ctrl || mods.logo {
                return false;
            }
            let after = match event.key {
                Key::Up => false,
                Key::Down => true,
                _ => return false,
            };
            if !tx.key_repeat() {
                keyboard.move_one(s, after, tx);
            }
            true
        })
        .on_secondary_press(move |s: &mut State, press, tx| {
            if !row.current(s) {
                return;
            }
            let (up, down) = row.neighbors(s);
            let ready = s.command.space_move.is_none();
            let menu = PopupMenu::new()
                .item(PopupItem::new("rename-space", "Rename space"))
                .separator()
                .item(
                    PopupItem::new("move-space-up", "Move space up").enabled(ready && up.is_some()),
                )
                .item(
                    PopupItem::new("move-space-down", "Move space down")
                        .enabled(ready && down.is_some()),
                );
            let row = row.clone();
            let anchor = if s.compact_layout {
                rune::PopupAnchor::from(format!("space/{}", row.session))
            } else {
                press.into()
            };
            tx.popup_menu(menu, anchor, move |s: &mut State, item, tx| match item {
                Some("rename-space") if row.current(s) => rename::space(s, &row.session, tx),
                Some("move-space-up") => row.move_one(s, false, tx),
                Some("move-space-down") => row.move_one(s, true, tx),
                _ => (),
            });
        })
}
