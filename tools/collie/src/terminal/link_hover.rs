//! The pointing hand over a terminal link that a click would open, as a browser shows one: a
//! task report at once, any other link while Command is held. It follows the click's own rule
//! in `selection::drag`, so the hand never promises a click that does something else.

use collie::{backend::Target, terminal_screen::WheelBehavior};
use rune::{Cursor, El, Mods, PointerEvent, Tx};

use super::{CellSize, context_menu, routes::RoutedTerminal};
use crate::State;

#[derive(Default)]
pub(crate) struct LinkHover {
    over: Option<Over>,
    command: bool,
}

#[derive(PartialEq, Eq)]
struct Over {
    target: Target,
    /// A plain click opens it: a task report, while the program isn't reading the mouse.
    plain: bool,
}

fn command_held(mods: Mods) -> bool {
    mods.cmd || mods.logo
}

/// Hears Command go down or up, so the hand shows or goes without the pointer moving.
pub(crate) fn modifiers(s: &mut State, mods: Mods, tx: &mut Tx) {
    let command = command_held(mods);
    if s.link_hover.command == command {
        tx.live_only();
    } else {
        s.link_hover.command = command;
    }
}

/// Follows the pointer over a terminal grid whose cells are `cells` big.
pub(super) fn track(
    s: &mut State,
    terminal: &RoutedTerminal,
    event: PointerEvent,
    cells: CellSize,
    tx: &mut Tx,
) {
    let over = (event.x >= 0.0 && event.y >= 0.0 && context_menu::can_preview(s, terminal))
        .then(|| terminal.frame(s))
        .flatten()
        .and_then(|frame| {
            let link = frame.web_link_at(
                (event.x / cells.width) as u16,
                (event.y / cells.height) as usize,
            )?;
            let mouse = frame.wheel == WheelBehavior::Mouse && !frame.reading_history;
            Some(Over {
                target: terminal.target().clone(),
                plain: link.report_id().is_some() && !mouse,
            })
        });
    let command = command_held(tx.mods());
    if s.link_hover.over == over && s.link_hover.command == command {
        tx.live_only();
        return;
    }
    s.link_hover.over = over;
    s.link_hover.command = command;
}

/// The pointer left the grid of `target`.
pub(super) fn leave(s: &mut State, target: &Target) {
    if s.link_hover
        .over
        .as_ref()
        .is_some_and(|over| &over.target == target)
    {
        s.link_hover.over = None;
    }
}

/// `grid` with the pointing hand while it is over a link of `target` that a click opens.
pub(super) fn cursor(s: &State, target: &Target, grid: El) -> El {
    let opens = cfg!(target_os = "macos")
        && s.link_hover
            .over
            .as_ref()
            .is_some_and(|over| &over.target == target && (over.plain || s.link_hover.command));
    if opens {
        grid.cursor(Cursor::Pointer)
    } else {
        grid
    }
}
