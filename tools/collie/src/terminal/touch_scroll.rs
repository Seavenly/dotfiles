use collie::terminal_screen::{TerminalFrame, WheelBehavior};
use rune::{Drag, Live, Phase, Tx};

use super::{CellSize, State, TerminalVisit, ViewportChange, cell_height, viewport_command};

pub(crate) struct TouchScroll {
    pub(super) offset: Live<[f32; 2]>,
    drag: Option<DragPosition>,
}

struct DragPosition {
    visit: TerminalVisit,
    top: f64,
    requested: usize,
    columns: u16,
    rows: u16,
    line_height: f32,
    released: bool,
}

impl Default for TouchScroll {
    fn default() -> Self {
        Self {
            offset: Live::new([0.0; 2]),
            drag: None,
        }
    }
}

impl TouchScroll {
    pub(crate) fn settled(&self) -> bool {
        self.drag.is_none()
    }

    pub(crate) fn reset(&mut self) {
        self.drag = None;
        self.offset.set([0.0; 2]);
    }

    pub(crate) fn update_frame(&mut self, frame: Option<&TerminalFrame>, line_height: f32) {
        let Some(drag) = &self.drag else { return };
        let Some(frame) = frame.filter(|frame| {
            frame.target == drag.visit.target
                && frame.wheel == WheelBehavior::History
                && frame.columns == drag.columns
                && frame.height() == drag.rows
                && drag.line_height == line_height
        }) else {
            self.reset();
            return;
        };
        let Some(history) = frame.scrollback else {
            self.reset();
            return;
        };
        if drag.released && history.top == drag.requested {
            self.reset();
            return;
        }
        let offset = ((history.top as f64 - drag.top) as f32).clamp(
            -(frame.scroll_buffer.after.len() as f32),
            frame.scroll_buffer.before.len() as f32,
        ) * line_height;
        self.offset.set([0.0, offset]);
    }
}

pub(super) fn drag(
    s: &mut State,
    visit: &TerminalVisit,
    event: &mut Drag,
    tx: &mut Tx,
    cells: CellSize,
) -> bool {
    let Some(frame) = s
        .snapshot
        .frame
        .as_ref()
        .filter(|frame| frame.wheel == WheelBehavior::History)
    else {
        s.touch_scroll.reset();
        return false;
    };
    let Some(history) = frame.scrollback else {
        s.touch_scroll.reset();
        return false;
    };
    let matches = s
        .touch_scroll
        .drag
        .as_ref()
        .is_some_and(|drag| drag.visit == *visit);
    match event.phase {
        Phase::Down => s.touch_scroll.reset(),
        Phase::Move => {
            let Some(delta) = super::touch_delta(event) else {
                tx.live_only();
                return true;
            };
            if !matches {
                s.touch_scroll.drag = Some(DragPosition {
                    visit: visit.clone(),
                    top: history.top as f64,
                    requested: history.top,
                    columns: frame.columns,
                    rows: frame.height(),
                    line_height: cells.height,
                    released: false,
                });
            }
            let drag = s
                .touch_scroll
                .drag
                .as_mut()
                .expect("drag position was initialized");
            drag.top =
                (drag.top - f64::from(delta.dy / cells.height)).clamp(0.0, history.end() as f64);
            let row = drag.top.ceil() as usize;
            let moved = row != drag.requested;
            drag.requested = row;
            s.follow_terminal_cursor = false;
            s.touch_scroll
                .update_frame(s.snapshot.frame.as_ref(), cells.height);
            if moved
                && !s.send(viewport_command(
                    s,
                    visit.target.clone(),
                    ViewportChange::Row(row),
                ))
            {
                s.touch_scroll.reset();
                return true;
            }
        }
        Phase::Up => {
            if let Some(drag) = s.touch_scroll.drag.as_mut().filter(|_| matches) {
                let row = (drag.top.round() as usize).min(history.end());
                let needs_row = row != drag.requested;
                drag.top = row as f64;
                drag.requested = row;
                drag.released = true;
                s.touch_scroll
                    .update_frame(s.snapshot.frame.as_ref(), cells.height);
                if needs_row
                    && !s.send(viewport_command(
                        s,
                        visit.target.clone(),
                        ViewportChange::Row(row),
                    ))
                {
                    s.touch_scroll.reset();
                    return true;
                }
            }
        }
    }
    tx.live_only();
    true
}

pub(crate) fn update(s: &mut State) {
    let line_height = cell_height(s);
    s.touch_scroll
        .update_frame(s.snapshot.frame.as_ref(), line_height);
}
