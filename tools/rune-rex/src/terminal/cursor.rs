use ghostty_vt::render::CursorVisualStyle;
use rune::{El, Tx, el};
use rune_rex_prototype::terminal_screen::FrameCursor;

use crate::State;

const INTERVAL: f64 = 0.53;

#[derive(Default)]
pub(crate) struct Blink {
    hidden: bool,
    next: Option<f64>,
    scheduled: Option<f64>,
}

impl Blink {
    pub(crate) fn reset(&mut self) {
        self.hidden = false;
        self.next = None;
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

pub(crate) fn window_focus(s: &mut State, focused: bool, tx: &mut Tx) {
    if !focused {
        s.terminal_drag = None;
        crate::command_ui::leader::cancel(s);
    }
    restart(s, tx);
}

pub(crate) fn restart(s: &mut State, tx: &mut Tx) -> bool {
    let was_hidden = s.cursor_blink.hidden;
    s.cursor_blink.reset();
    if s.window_focused == Some(true)
        && s.snapshot
            .frame
            .as_ref()
            .and_then(|frame| frame.cursor)
            .is_some_and(|cursor| cursor.blinking)
    {
        s.cursor_blink.next = Some(tx.clock() + INTERVAL);
        s.cursor_blink.schedule(tx);
    }
    was_hidden
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let can_blink = s.window_focused == Some(true)
        && tx.focused() == Some("terminal")
        && crate::command_ui::showing_shell_workspace(s)
        && s.snapshot
            .frame
            .as_ref()
            .and_then(|frame| frame.cursor)
            .is_some_and(|cursor| cursor.blinking);
    #[cfg(target_os = "macos")]
    let can_blink = can_blink && !s.html.open();
    let blink = &mut s.cursor_blink;
    let was_hidden = blink.hidden;
    if can_blink {
        let now = tx.clock();
        let next = blink.next.get_or_insert(now + INTERVAL);
        if *next <= now {
            blink.hidden = !blink.hidden;
            *next = now + INTERVAL;
        }
        blink.schedule(tx);
    } else {
        blink.reset();
    }
    was_hidden != blink.hidden
}

pub(super) fn visible(s: &State, cursor: Option<FrameCursor>) -> Option<FrameCursor> {
    cursor.filter(|cursor| !cursor.blinking || !s.cursor_blink.hidden)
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
