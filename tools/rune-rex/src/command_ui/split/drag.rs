use std::rc::Rc;

use rune::{Cursor, Drag, El, Live, Phase, Tx, el, row, text};
use rune_rex_prototype::{
    backend::{Layout, Session, Target, Window},
    worker::Connection,
};

use super::{Direction, layers, selected_window};
use crate::{
    State,
    command_ui::showing_shell_workspace,
    theme,
    ui::{color, font},
};

const SLOP: f32 = 6.0;
const EDGE_MAX: f32 = 28.0;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Destination {
    slot: usize,
    edge: Option<Direction>,
}

#[derive(Clone, PartialEq)]
struct Visit {
    epoch: u64,
    active: Target,
    window: String,
    layout: Rc<Layout>,
}

impl Visit {
    fn current(&self, s: &State) -> bool {
        showing_shell_workspace(s)
            && matches!(s.snapshot.connection, Connection::Online(_))
            && s.snapshot.connection_epoch == self.epoch
            && s.command.split.zoomed.is_none()
            && selected_window(s).is_some_and(|(target, _, window)| {
                *target == self.active
                    && window.window_id == self.window
                    && window.tiled() == Some(self.layout.as_ref())
                    && window.floating().next().is_none()
            })
    }
}

pub(super) struct Plan {
    visit: Visit,
    slots: Vec<(String, Live<[f32; 4]>)>,
}

impl Plan {
    pub(super) fn new(
        s: &State,
        active: &Target,
        space: &Session,
        window: &Window,
    ) -> Option<Rc<Self>> {
        let layout = window.tiled()?;
        if layout.split.is_none()
            || !layout.contains(&active.block)
            || window.floating().next().is_some()
            || !matches!(s.snapshot.connection, Connection::Online(_))
        {
            return None;
        }
        let slots: Vec<_> = layout
            .panes()
            .into_iter()
            .filter(|(id, _)| {
                space
                    .blocks
                    .iter()
                    .any(|block| block.block_id == *id && block.terminal())
            })
            .map(|(id, _)| (id.to_owned(), Live::new([0.0; 4])))
            .collect();
        (slots.len() > 1).then(|| {
            Rc::new(Self {
                visit: Visit {
                    epoch: s.snapshot.connection_epoch,
                    active: active.clone(),
                    window: window.window_id.clone(),
                    layout: Rc::new(layout.clone()),
                },
                slots,
            })
        })
    }

    fn destination(&self, event: &Drag) -> Option<Destination> {
        if event.dx.hypot(event.dy) < SLOP {
            return None;
        }
        let [x, y] = event.window_point();
        self.slots
            .iter()
            .enumerate()
            .find_map(|(slot, (id, bounds))| {
                let [left, top, width, height] = bounds.get();
                let (right, bottom) = (left + width, top + height);
                if id == &self.visit.active.block
                    || !(left..right).contains(&x)
                    || !(top..bottom).contains(&y)
                {
                    return None;
                }
                let band = (width.min(height) * 0.2).min(EDGE_MAX);
                let edge = [
                    (Direction::Left, x - left),
                    (Direction::Right, right - x),
                    (Direction::Up, y - top),
                    (Direction::Down, bottom - y),
                ]
                .into_iter()
                .filter(|&(_, distance)| distance < band)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(edge, _)| edge);
                Some(Destination { slot, edge })
            })
    }

    pub(super) fn bind(&self, s: &State, block: &str, pane: El) -> El {
        let Some((slot, (_, geometry))) = self
            .slots
            .iter()
            .enumerate()
            .find(|(_, (id, _))| id == block)
        else {
            return pane;
        };
        let targeted = s
            .command
            .split
            .drag
            .as_ref()
            .filter(|drag| drag.visit == self.visit)
            .and_then(|drag| drag.destination)
            .filter(|destination| destination.slot == slot);
        pane.drawn_rect_into(geometry)
            .children(targeted.map(|destination| mark(block, destination.edge)))
    }
}

pub(super) struct Dragging {
    visit: Visit,
    destination: Option<Destination>,
}

fn mark(block: &str, edge: Option<Direction>) -> El {
    let highlight = color(theme::LINK);
    let zero = Some(0.0);
    let Some(edge) = edge else {
        return el()
            .key(format!("pane-swap-target/{block}"))
            .pin(zero, zero, zero, zero)
            .border(2.0, highlight);
    };
    let mark = el()
        .key(format!("pane-dock-target/{block}"))
        .fill(highlight);
    match edge {
        Direction::Left => mark.pin(zero, zero, None, zero).w(3.0),
        Direction::Right => mark.pin(None, zero, zero, zero).w(3.0),
        Direction::Up => mark.pin(zero, zero, zero, None).h(3.0),
        Direction::Down => mark.pin(zero, None, zero, zero).h(3.0),
    }
}

pub(super) fn clear_stale(s: &mut State) -> bool {
    if s.command
        .split
        .drag
        .as_ref()
        .is_some_and(|drag| !drag.visit.current(s))
    {
        s.command.split.drag = None;
        true
    } else {
        false
    }
}

fn handle(s: &mut State, plan: &Plan, event: &Drag, tx: &mut Tx) {
    if !plan.visit.current(s) {
        tx.live_only();
        return;
    }
    match event.phase {
        Phase::Down => {
            if layers::can_change(s) {
                s.command.split.drag = Some(Dragging {
                    visit: plan.visit.clone(),
                    destination: None,
                });
            }
            tx.live_only();
        }
        Phase::Move => {
            let destination = plan.destination(event);
            if let Some(drag) = s.command.split.drag.as_mut()
                && drag.visit == plan.visit
                && drag.destination != destination
            {
                drag.destination = destination;
                tx.instant();
            } else {
                tx.live_only();
            }
        }
        Phase::Up => {
            let Some(drag) = s.command.split.drag.take() else {
                tx.live_only();
                return;
            };
            if drag.visit == plan.visit
                && !event.cancelled()
                && let Some(destination) = plan.destination(event)
            {
                let (other, _) = &plan.slots[destination.slot];
                layers::reposition(s, other.clone(), destination.edge, tx);
            }
            tx.instant();
        }
    }
}

pub(super) fn grip(plan: &Rc<Plan>) -> El {
    let key = format!("swap-pane-grip/{}", plan.visit.active.block);
    let plan = Rc::clone(plan);
    row()
        .key(key)
        .label("Drag to move this pane")
        .help("Drag to the center of a pane to swap, or to an edge to dock")
        .w(22.0)
        .h(18.0)
        .center()
        .radius(3.0)
        .hover(color(theme::BORDER))
        .cursor(Cursor::Grab)
        .on_drag(move |s, event, tx| handle(s, &plan, event, tx))
        .child(
            text("⋮⋮")
                .font(font(10.0, 650.0))
                .color(color(theme::MUTED)),
        )
}
