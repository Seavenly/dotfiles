//! A pointing hand follows links the terminal would open from the same click.

use collie::terminal_screen::WheelBehavior;
use rune::{Cursor, El, Mods, PointerEvent, Tx};

use super::{CellSize, context_menu, routes::RoutedTerminal};
use crate::State;

#[derive(Default)]
pub(crate) struct LinkHover {
    over: Option<Over>,
    mods: Mods,
}

struct Over {
    terminal: RoutedTerminal,
    /// A report or file opens on a plain click while the program is not reading the mouse.
    plain: bool,
}

pub(super) fn permits_preview(mods: Mods) -> bool {
    !mods.shift && !mods.alt && !mods.ctrl
}

impl LinkHover {
    fn active(&self) -> Option<&RoutedTerminal> {
        self.over
            .as_ref()
            .filter(|over| {
                permits_preview(self.mods) && (over.plain || self.mods.cmd || self.mods.logo)
            })
            .map(|over| &over.terminal)
    }

    fn leave(&mut self, terminal: &RoutedTerminal) -> bool {
        if self
            .over
            .as_ref()
            .is_none_or(|over| over.terminal != *terminal)
        {
            return false;
        }
        let changed = self.active().is_some();
        self.over = None;
        changed
    }
}

/// Change the visible cursor when a modifier changes without pointer motion.
pub(crate) fn modifiers(s: &mut State, mods: Mods, tx: &mut Tx) {
    let was_active = s.link_hover.active().is_some();
    s.link_hover.mods = mods;
    if was_active == s.link_hover.active().is_some() {
        tx.live_only();
    }
}

fn track(
    s: &mut State,
    terminal: &RoutedTerminal,
    event: PointerEvent,
    cells: CellSize,
    tx: &mut Tx,
) {
    let over = (event.x >= 0.0 && event.y >= 0.0)
        .then(|| terminal.frame(s))
        .flatten()
        .and_then(|frame| {
            let link = frame.web_link_at(
                (event.x / cells.width) as u16,
                (event.y / cells.height) as usize,
            )?;
            if !super::links::can_open_on_client(&link) {
                return None;
            }
            let mouse = frame.wheel == WheelBehavior::Mouse && !frame.reading_history;
            Some(Over {
                terminal: terminal.clone(),
                plain: link.opens_on_click() && !mouse,
            })
        });
    let next = LinkHover {
        over,
        mods: tx.mods(),
    };
    if s.link_hover.active() == next.active() {
        tx.live_only();
    }
    s.link_hover = next;
}

pub(super) fn bind(s: &State, terminal: RoutedTerminal, cells: CellSize, grid: El) -> El {
    if !context_menu::can_preview(s, &terminal) {
        return grid;
    }
    let grid = if s.link_hover.active() == Some(&terminal) {
        grid.cursor(Cursor::Pointer)
    } else {
        grid
    };
    let tracked = terminal.clone();
    grid.on_pointer_move_local(move |s, event, tx| track(s, &tracked, event, cells, tx))
        .on_hover_change(move |s: &mut State, inside, tx| {
            if inside || !s.link_hover.leave(&terminal) {
                tx.live_only();
            }
        })
}

#[cfg(collie_webview)]
pub(super) fn open_touch_link(
    s: &mut State,
    terminal: &RoutedTerminal,
    cells: CellSize,
    first_row: usize,
    tx: &mut Tx,
) -> bool {
    if !tx.touch_tap() || !context_menu::can_preview(s, terminal) {
        return false;
    }
    let Some(point) = tx
        .press_point()
        .filter(|point| point.x >= 0.0 && point.y >= 0.0)
    else {
        return false;
    };
    let Some(link) = terminal.frame(s).and_then(|frame| {
        frame
            .web_link_at(
                (point.x / cells.width) as u16,
                (point.y / cells.height) as usize + first_row,
            )
            .filter(|link| super::links::previews_on_phone(link))
            .map(std::borrow::Cow::into_owned)
    }) else {
        return false;
    };
    crate::journal::pressed(s, "terminal-link-inside", tx);
    context_menu::open_in_collie(s, terminal, &link, tx);
    true
}
