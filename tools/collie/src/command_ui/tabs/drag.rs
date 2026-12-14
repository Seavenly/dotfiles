use std::rc::Rc;

use collie::backend::{Session, Target};
use rune::{Drag, El, Live, Phase, Tx, el};

use super::{WindowTab, actions::queue_move};
use crate::{State, command_ui::showing_shell_workspace, theme, ui::color};

type Rect = [f32; 4];
const SLOP: f32 = 6.0;

pub(super) struct Strip {
    slots: Vec<Option<Slot>>,
    pub(super) viewport: Live<Rect>,
    enabled: bool,
}

struct Slot {
    session: String,
    window: String,
    rect: Live<Rect>,
}

impl Strip {
    pub(super) fn new(s: &State, tabs: &[WindowTab<'_>]) -> Rc<Self> {
        Rc::new(Self {
            enabled: crate::servers::multiple(s)
                || matches!(s.snapshot.connection, collie::worker::Connection::Online(_)),
            slots: tabs
                .iter()
                .map(|tab| {
                    let window = tab.target.block.window_id.as_ref()?;
                    Some(Slot {
                        session: tab.target.space.session_id.clone(),
                        window: window.clone(),
                        rect: Live::new([0.0; 4]),
                    })
                })
                .collect(),
            viewport: Live::new([0.0; 4]),
        })
    }

    fn destination(&self, source: usize, event: &Drag) -> Option<Drop> {
        let [x, y] = event.window_point();
        let [left, top, width, height] = self.viewport.get();
        if event.dx.abs() < SLOP || x < left || x >= left + width || y < top || y >= top + height {
            return None;
        }
        let origin = self.slots.get(source)?.as_ref()?;
        let (index, slot) = self.slots.iter().enumerate().find_map(|(index, slot)| {
            let slot = slot.as_ref()?;
            let [left, _, width, _] = slot.rect.get();
            (x >= left && x < left + width).then_some((index, slot))
        })?;
        if index == source || origin.session != slot.session {
            return None;
        }
        let [left, _, width, _] = slot.rect.get();
        let after = index > source;
        ((x >= left + width / 2.0) == after).then(|| Drop {
            window: slot.window.clone(),
            after,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Drop {
    window: String,
    after: bool,
}

pub(crate) struct DraggingTab {
    epoch: u64,
    revision: u64,
    source: String,
    session: String,
    all_shells: bool,
    selected: Option<Target>,
    destination: Option<Drop>,
}

impl DraggingTab {
    fn visit<'a>(&self, s: &'a State) -> Option<&'a Session> {
        if self.epoch != s.snapshot.connection_epoch
            || self.all_shells != s.command.preferences.shell_tabs_all_spaces
            || self.selected != s.snapshot.selected
            || !showing_shell_workspace(s)
            || !super::actions::space_online(s, &self.session)
        {
            return None;
        }
        s.snapshot.sessions.iter().find(|space| {
            space.session_id == self.session
                && space
                    .windows
                    .iter()
                    .any(|window| window.window_id == self.source)
        })
    }

    fn current<'a>(&self, s: &'a State) -> Option<&'a Session> {
        self.visit(s)
            .filter(|space| space.layout_revision == self.revision)
    }
}

pub(super) fn clear_stale(s: &mut State) -> bool {
    let Some(drag) = &s.command.tab_drag else {
        return false;
    };
    let Some(space) = drag.visit(s) else {
        s.command.tab_drag = None;
        return true;
    };
    if space.layout_revision != drag.revision && drag.destination.is_some() {
        // Keep the gesture until release so Rune can restore terminal focus.
        s.command
            .tab_drag
            .as_mut()
            .expect("held tab drag")
            .destination = None;
        return true;
    }
    false
}

fn handle(s: &mut State, strip: &Strip, index: usize, event: &Drag, tx: &mut Tx) {
    let Some(slot) = strip.slots[index].as_ref() else {
        return;
    };
    match event.phase {
        Phase::Down => {
            if s.command.tab_move.is_none()
                && super::actions::space_online(s, &slot.session)
                && let Some(space) = s
                    .snapshot
                    .sessions
                    .iter()
                    .find(|space| space.session_id == slot.session)
                && space
                    .windows
                    .iter()
                    .any(|window| window.window_id == slot.window)
            {
                s.command.tab_drag = Some(DraggingTab {
                    epoch: s.snapshot.connection_epoch,
                    revision: space.layout_revision,
                    source: slot.window.clone(),
                    session: slot.session.clone(),
                    all_shells: s.command.preferences.shell_tabs_all_spaces,
                    selected: s.snapshot.selected.clone(),
                    destination: None,
                });
            }
            tx.live_only();
        }
        Phase::Move => {
            let revision = s
                .snapshot
                .sessions
                .iter()
                .find(|space| space.session_id == slot.session)
                .map(|space| space.layout_revision);
            let Some(drag) = s
                .command
                .tab_drag
                .as_mut()
                .filter(|drag| drag.source == slot.window && Some(drag.revision) == revision)
            else {
                tx.live_only();
                return;
            };
            let destination = strip.destination(index, event);
            if drag.destination == destination {
                tx.live_only();
            } else {
                drag.destination = destination;
                tx.instant();
            }
        }
        Phase::Up => {
            let Some(drag) = s
                .command
                .tab_drag
                .take()
                .filter(|drag| drag.source == slot.window)
            else {
                return;
            };
            if drag.visit(s).is_none() {
                return;
            }
            if !event.cancelled()
                && let Some(space) = drag.current(s)
                && let Some(drop) = strip.destination(index, event)
                && let Some(anchor) = space
                    .windows
                    .iter()
                    .position(|window| window.window_id == drop.window)
            {
                let before = if drop.after {
                    space.windows[anchor + 1..]
                        .iter()
                        .find(|window| window.window_id != drag.source)
                        .map(|window| window.window_id.clone())
                } else {
                    Some(drop.window)
                };
                queue_move(s, &drag.session, &drag.source, before, drag.epoch, tx);
            }
            if event.dx.abs() >= SLOP || event.dy.abs() >= SLOP {
                tx.focus_when_shown("terminal", false);
                crate::terminal::cursor::restart(s, tx);
            }
            tx.instant();
        }
    }
}

pub(super) fn bind(element: El, s: &State, strip: &Rc<Strip>, index: usize) -> El {
    let Some(slot) = strip.slots[index].as_ref().filter(|_| strip.enabled) else {
        return element;
    };
    let marker = s
        .command
        .tab_drag
        .as_ref()
        .filter(|drag| drag.current(s).is_some())
        .and_then(|drag| drag.destination.as_ref())
        .filter(|drop| drop.window == slot.window)
        .map(|drop| {
            let side = if drop.after { "after" } else { "before" };
            el().key(format!("tab-drop-{side}/{}", slot.window))
                .pin(
                    (!drop.after).then_some(0.0),
                    Some(2.0),
                    drop.after.then_some(0.0),
                    Some(2.0),
                )
                .w(2.0)
                .radius(1.0)
                .fill(color(theme::ACCENT))
        });
    let measured = slot.rect.clone();
    let strip = strip.clone();
    element
        .drawn_rect_into(&measured)
        .on_drag(move |s, event, tx| handle(s, &strip, index, event, tx))
        .children(marker)
}
