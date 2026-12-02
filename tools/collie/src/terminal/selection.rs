use std::time::Instant;

use collie::{
    terminal_screen::{SelectionEvent, SelectionPointer, WheelBehavior},
    worker::{ClipboardText, ReservedCommand, SelectionAction, TerminalInput},
};
use rune::{Drag, Phase, Tx};
use serde_json::json;
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{
    CellSize, ReviewTerminal, TerminalVisit, input_target,
    routes::{ReviewVisit, RoutedTerminal},
};
use crate::{State, command_ui::leader};

pub(crate) struct CopyRequest {
    visit: RoutedTerminal,
    reply: oneshot::Receiver<ClipboardText>,
}

pub(crate) struct DragVisit {
    terminal: RoutedTerminal,
    mouse: Option<MouseDrag>,
    #[cfg(target_os = "macos")]
    link: Option<collie::terminal_screen::WebLink>,
}

impl DragVisit {
    pub(crate) fn in_review(&self) -> bool {
        self.terminal.preview().is_some()
    }
}

struct MouseDrag {
    cell: (u16, u16),
    ctrl: bool,
    release: ReservedCommand,
}

impl Drop for DragVisit {
    fn drop(&mut self) {
        if let Some(mouse) = self.mouse.take() {
            mouse.release.send(
                self.terminal
                    .input_command(mouse_input("release", mouse.cell, mouse.ctrl)),
            );
        }
    }
}

pub(super) fn review_drag(
    s: &mut State,
    visit: &ReviewVisit,
    event: &Drag,
    tx: &mut Tx,
    cells: CellSize,
) {
    if !visit.current(s) {
        return;
    }
    drag(s, RoutedTerminal::Review(visit.clone()), event, tx, cells);
    if event.phase == Phase::Up
        && !event.cancelled()
        && event.dx.abs() < 4.0
        && event.dy.abs() < 4.0
        && visit.kind() == ReviewTerminal::Tuicr
    {
        s.focus_tuicr(tx);
    }
}

pub(super) fn command_drag(s: &mut State, event: &Drag, tx: &mut Tx, cells: CellSize) {
    let Some(target) = input_target(s) else {
        if event.phase == Phase::Up {
            s.terminal_drag = None;
        }
        return;
    };
    drag(
        s,
        RoutedTerminal::Main(TerminalVisit::capture(s, target)),
        event,
        tx,
        cells,
    );
}

fn drag(s: &mut State, terminal: RoutedTerminal, event: &Drag, tx: &mut Tx, cells: CellSize) {
    let frame = terminal.frame(s);
    let mods = tx.mods();
    let cell = frame.map(|frame| {
        let x = (event.x / cells.width).floor().max(0.0) as u16;
        let y = (event.y / cells.height).floor().max(0.0) as u16;
        (
            x.min(frame.columns.saturating_sub(1)),
            y.min(frame.height().saturating_sub(1)),
        )
    });
    if event.phase == Phase::Down {
        let (Some(frame), Some(cell)) = (frame, cell) else {
            return;
        };
        let local_mouse_modifier =
            mods.shift || mods.alt || mods.logo || (cfg!(target_os = "macos") && mods.cmd);
        let report_mouse =
            frame.wheel == WheelBehavior::Mouse && !frame.reading_history && !local_mouse_modifier;
        #[cfg(target_os = "macos")]
        let link = if !report_mouse
            && event.clicks == 1
            && super::context_menu::can_preview(s, &terminal)
            && !mods.shift
            && !mods.alt
            && !mods.ctrl
        {
            link_at(frame, event, cells)
                .filter(|link| link.report_id().is_some() || mods.cmd || mods.logo)
                .map(std::borrow::Cow::into_owned)
        } else {
            None
        };
        leader::cancel(s);
        tx.focus(terminal.focus(), false);
        s.terminal_drag = None;
        let mouse = if report_mouse {
            // A burst of motion may fill the queue. Hold one slot for the matching release.
            let Some(release) = s
                .worker
                .as_ref()
                .and_then(|worker| worker.reserve_for(terminal.epoch()))
            else {
                return;
            };
            if !terminal.input(s, mouse_input("press", cell, mods.ctrl)) {
                return;
            }
            Some(MouseDrag {
                cell,
                ctrl: mods.ctrl,
                release,
            })
        } else {
            s.send(terminal.selection(SelectionAction::Pointer(pointer(event, tx, cells))));
            None
        };
        s.terminal_drag = Some(DragVisit {
            terminal,
            mouse,
            #[cfg(target_os = "macos")]
            link,
        });
        return;
    }
    let Some(mut visit) = s
        .terminal_drag
        .take()
        .filter(|visit| visit.terminal == terminal)
    else {
        return;
    };
    #[cfg(target_os = "macos")]
    let open = if event.dx.abs() >= 4.0 || event.dy.abs() >= 4.0 {
        visit.link = None;
        false
    } else {
        event.phase == Phase::Up
            && !event.cancelled()
            && visit.link.as_ref().is_some_and(|link| {
                terminal
                    .frame(s)
                    .and_then(|frame| link_at(frame, event, cells))
                    .as_deref()
                    == Some(link)
            })
    };
    if let Some(mouse) = &mut visit.mouse {
        if event.phase == Phase::Up {
            if !event.cancelled()
                && let Some(cell) = cell
            {
                mouse.cell = cell;
                mouse.ctrl = mods.ctrl;
            }
        } else if let Some(cell) = cell
            && cell != mouse.cell
            && s.worker.as_ref().is_some_and(|worker| {
                worker
                    .send_for(
                        terminal.epoch(),
                        terminal.input_command(mouse_input("motion", cell, mods.ctrl)),
                    )
                    .is_ok()
            })
        {
            mouse.cell = cell;
            mouse.ctrl = mods.ctrl;
        }
    } else {
        s.send(terminal.selection(SelectionAction::Pointer(pointer(event, tx, cells))));
    }
    // Local pages, such as a review's report, open inside Collie; any other link goes to
    // the browser. The context menu still offers Open in Collie for those.
    #[cfg(target_os = "macos")]
    if open && let Some(link) = visit.link.as_ref() {
        let local = link.is_local();
        crate::journal::pressed(
            s,
            if local {
                "terminal-link-inside"
            } else {
                "terminal-link-browser"
            },
            tx,
        );
        if local {
            super::context_menu::open_in_collie(s, &terminal, link, tx);
        } else if let Err(error) = tx.open_url(&link.url) {
            crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
        }
    }
    if event.phase != Phase::Up {
        s.terminal_drag = Some(visit);
    }
}

#[cfg(target_os = "macos")]
fn link_at<'a>(
    frame: &'a collie::terminal_screen::TerminalFrame,
    event: &Drag,
    cells: CellSize,
) -> Option<std::borrow::Cow<'a, collie::terminal_screen::WebLink>> {
    if event.x < 0.0 || event.y < 0.0 {
        return None;
    }
    frame.web_link_at(
        (event.x / cells.width) as u16,
        (event.y / cells.height) as usize,
    )
}

fn mouse_input(action: &str, (x, y): (u16, u16), ctrl: bool) -> TerminalInput {
    json!({"type": "mouse", "payload": {
        "action": action, "button": "left", "x": x, "y": y, "mods": if ctrl { "ctrl" } else { "" }
    }})
    .into()
}

fn pointer(event: &Drag, tx: &Tx, cells: CellSize) -> SelectionEvent {
    let pointer = || SelectionPointer {
        x: event.x,
        y: event.y,
        cell_width: cells.width,
        cell_height: cells.height,
        at: Instant::now(),
        rectangle: tx.mods().alt,
        clicks: event.clicks,
    };
    match event.phase {
        Phase::Down => SelectionEvent::Press(pointer()),
        Phase::Move => SelectionEvent::Drag(pointer()),
        Phase::Up if event.cancelled() => SelectionEvent::Cancel,
        Phase::Up => SelectionEvent::Release,
    }
}

fn copy(s: &mut State, visit: RoutedTerminal) {
    let (reply, response) = oneshot::channel();
    if s.send(visit.selection(SelectionAction::Copy(reply))) {
        s.terminal_copy = Some(CopyRequest {
            visit,
            reply: response,
        });
    }
}

pub(super) fn copy_command(s: &mut State, visit: TerminalVisit) {
    copy(s, RoutedTerminal::Main(visit));
}

pub(super) fn copy_review(s: &mut State, kind: ReviewTerminal) {
    if let Some(visit) = ReviewVisit::capture(s, kind) {
        copy(s, RoutedTerminal::Review(visit));
    }
}

pub(crate) fn poll_copy(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut copy) = s.terminal_copy.take() else {
        return false;
    };
    if !copy.visit.current(s)
        || (copy.visit.preview().is_some() && tx.focused() != Some(copy.visit.focus()))
    {
        return false;
    }
    match copy.reply.try_recv() {
        Ok(Ok(Some(text))) => tx.copy(text),
        Ok(Ok(None)) | Err(TryRecvError::Closed) => return false,
        Ok(Err(error)) => s.notice = format!("Couldn't copy terminal selection: {error}"),
        Err(TryRecvError::Empty) => {
            s.terminal_copy = Some(copy);
            return false;
        }
    }
    true
}
