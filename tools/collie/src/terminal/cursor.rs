use collie::{
    terminal_screen::{FrameCursor, TerminalFrame},
    worker::Snapshot,
};
use ghostty_vt::render::CursorVisualStyle;
use rune::{El, Tx, el};

use super::{
    ReviewTerminal,
    routes::{Surface, focused_surface},
};
use crate::State;

const INTERVAL: f64 = 0.53;

#[derive(Default)]
pub(crate) struct Blink {
    visit: Option<Visit>,
    hidden: bool,
    next: Option<f64>,
    scheduled: Option<f64>,
}

impl Blink {
    fn restart(&mut self, visit: Option<Visit>, tx: &mut Tx) -> bool {
        let revealed = self.hidden;
        self.visit = visit;
        self.hidden = false;
        self.next = visit.map(|_| tx.clock() + INTERVAL);
        self.schedule(tx);
        revealed
    }

    fn schedule(&mut self, tx: &mut Tx) {
        // An earlier wake can re-arm the blink after activity postpones it.
        if let Some(next) = self.next
            && self
                .scheduled
                .is_none_or(|wake| wake <= tx.clock() || next < wake)
        {
            self.scheduled = Some(next);
            tx.wake_at(next);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Visit {
    surface: Surface,
    epoch: u64,
    serial: u64,
}

impl Visit {
    fn capture(s: &State, surface: Surface) -> Option<Self> {
        let serial = match surface {
            Surface::Command => {
                let frame = s.snapshot.frame.as_ref()?;
                (s.snapshot.selected.as_ref() == Some(&frame.target))
                    .then_some(s.selection_request)?
            }
            Surface::Review(ReviewTerminal::Agent) => s.review_agent_route()?.serial,
            Surface::Review(ReviewTerminal::Tuicr) => s.review_tuicr_visit_ref()?.1,
        };
        Some(Self {
            surface,
            epoch: s.snapshot.connection_epoch,
            serial,
        })
    }

    fn frame(self, snapshot: &Snapshot) -> Option<&TerminalFrame> {
        if snapshot.connection_epoch != self.epoch {
            return None;
        }
        match self.surface {
            Surface::Command => snapshot.frame.as_ref(),
            Surface::Review(ReviewTerminal::Agent) => snapshot.review.agent.as_ref()?.as_ref().ok(),
            Surface::Review(ReviewTerminal::Tuicr) => snapshot.review.tuicr.as_ref()?.as_ref().ok(),
        }
    }
}

fn active(s: &State, tx: &Tx) -> Option<Visit> {
    if s.window_focused != Some(true) {
        return None;
    }
    let surface = focused_surface(s, tx)?;
    if surface == Surface::Review(ReviewTerminal::Tuicr) && !s.snapshot.review.tuicr_interactive {
        return None;
    }
    let visit = Visit::capture(s, surface)?;
    let frame = visit.frame(&s.snapshot)?;
    (!frame.reading_history && frame.cursor.is_some_and(|cursor| cursor.blinking)).then_some(visit)
}

pub(crate) fn frame_changed(s: &State, next: &Snapshot) -> bool {
    s.cursor_blink.visit.is_some_and(|visit| {
        let caret = |snapshot| {
            visit
                .frame(snapshot)
                .map(|frame| (frame.columns, frame.height(), frame.cursor))
        };
        caret(&s.snapshot) != caret(next)
    })
}

pub(crate) fn window_focus(s: &mut State, focused: bool, tx: &mut Tx) {
    if !focused {
        s.terminal_drag = None;
        crate::command_ui::leader::cancel(s);
    }
    restart(s, tx);
}

pub(crate) fn restart(s: &mut State, tx: &mut Tx) -> bool {
    let visit = active(s, tx);
    s.cursor_blink.restart(visit, tx)
}

pub(super) fn restart_for(s: &mut State, surface: Surface, tx: &mut Tx) -> bool {
    active(s, tx)
        .filter(|visit| visit.surface == surface)
        .is_some_and(|visit| s.cursor_blink.restart(Some(visit), tx))
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let visit = active(s, tx);
    let blink = &mut s.cursor_blink;
    if visit != blink.visit {
        return blink.restart(visit, tx);
    }
    let Some(next) = blink.next.as_mut() else {
        return false;
    };
    let now = tx.clock();
    let changed = *next <= now;
    if changed {
        blink.hidden = !blink.hidden;
        *next = now + INTERVAL;
    }
    blink.schedule(tx);
    changed
}

pub(super) fn visible(
    s: &State,
    surface: Surface,
    cursor: Option<FrameCursor>,
) -> Option<FrameCursor> {
    cursor.filter(|cursor| {
        !cursor.blinking
            || !s.cursor_blink.hidden
            || s.cursor_blink.visit != Visit::capture(s, surface)
    })
}

pub(super) fn styled(cursor: FrameCursor, cells: super::CellSize, first_row: usize) -> Option<El> {
    let x = f32::from(cursor.x) * cells.width;
    let y = usize::from(cursor.y).checked_sub(first_row)? as f32 * cells.height;
    let width = f32::from(cursor.width) * cells.width;
    let color = super::terminal_color(cursor.color);
    let rect = el().key("terminal-cursor-shape");
    match cursor.style {
        CursorVisualStyle::Bar => Some(rect.absolute(x, y).size(2.0, cells.height).fill(color)),
        CursorVisualStyle::Underline => Some(
            rect.absolute(x, y + cells.height - 2.0)
                .size(width, 2.0)
                .fill(color),
        ),
        CursorVisualStyle::BlockHollow => Some(
            rect.absolute(x, y)
                .size(width, cells.height)
                .border(1.0, color),
        ),
        _ => None,
    }
}
