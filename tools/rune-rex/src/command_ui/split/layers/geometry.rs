use std::rc::Rc;

use rune::{Cursor, Drag, El, Key, KeyEvent, Phase, Tx, el};
use rune_rex_prototype::worker::{Command, Connection};

use super::{Completion, Visit, selected_window, showing_shell_workspace, submit};
use crate::{
    State, theme,
    ui::{color, font},
};

type Rect = [f32; 4];

#[derive(Default)]
pub(super) struct Geometry {
    span: [f32; 2],
    draft: Option<Draft>,
}

#[derive(Clone, PartialEq)]
struct Anchor {
    visit: Visit,
    layer: String,
    original: Rect,
}

impl Anchor {
    fn current(&self, s: &State) -> bool {
        self.visit.is_current(s)
            && showing_shell_workspace(s)
            && s.command.split.zoomed.as_ref() != s.snapshot.selected.as_ref()
            && matches!(s.snapshot.connection, Connection::Online(_))
            && selected_window(s).is_some_and(|(_, _, window)| {
                window
                    .floating()
                    .any(|(id, layout)| id == self.layer && layout.rect == self.original)
            })
    }
}

struct Draft {
    anchor: Rc<Anchor>,
    size: [f32; 2],
    bounds: Rect,
}

pub(super) struct Adjustment {
    layer: String,
    bounds: Rect,
}

#[derive(Clone, Copy)]
enum Handle {
    Move,
    Resize,
}

impl Handle {
    fn adjust(self, [x, y, width, height]: Rect, [dx, dy]: [f32; 2], [w, h]: [f32; 2]) -> Rect {
        let shift = |value: f32, amount: f32, min: f32, max: f32| {
            if amount == 0.0 {
                value
            } else {
                (value + amount).clamp(min, max)
            }
        };
        // Leave room for roundoff when serialized fractions meet a window edge.
        const EDGE: f32 = 0.9999;
        match self {
            Self::Move => [
                shift(x, dx, 0.0, (EDGE - width).max(0.0)),
                shift(y, dy, 0.0, (EDGE - height).max(0.0)),
                width,
                height,
            ],
            Self::Resize => {
                let max_w = (EDGE - x).max(f32::EPSILON);
                let max_h = (EDGE - y).max(f32::EPSILON);
                [
                    x,
                    y,
                    shift(width, dx, (155.0 / w).min(width).min(max_w), max_w),
                    shift(height, dy, (94.0 / h).min(height).min(max_h), max_h),
                ]
            }
        }
    }
}

pub(in crate::command_ui::split) fn measure(s: &mut State, rect: Rect, tx: &mut Tx) {
    s.command.split.layers.geometry.span = [rect[2], rect[3]];
    tx.live_only();
}

pub(in crate::command_ui::split) fn dragging(s: &State) -> bool {
    s.command.split.layers.geometry.draft.is_some()
}

pub(super) fn clear_stale(s: &mut State) -> bool {
    let stale = s
        .command
        .split
        .layers
        .geometry
        .draft
        .as_ref()
        .is_some_and(|draft| !draft.anchor.current(s));
    if stale {
        s.command.split.layers.geometry.draft = None;
    }
    stale
}

pub(in crate::command_ui::split) fn shown(s: &State, layer: &str, bounds: Rect) -> Rect {
    let layers = &s.command.split.layers;
    if let Some(draft) = &layers.geometry.draft
        && draft.anchor.layer == layer
        && draft.anchor.current(s)
    {
        return draft.bounds;
    }
    if let Some(pending) = &layers.pending
        && pending.visit.is_current(s)
        && let Completion::Geometry(change) = &pending.completion
        && change.layer == layer
    {
        return change.bounds;
    }
    bounds
}

fn send(s: &mut State, anchor: &Anchor, bounds: Rect, tx: &mut Tx) {
    if anchor.current(s) && bounds != anchor.original {
        let adjustment = Adjustment {
            layer: anchor.layer.clone(),
            bounds,
        };
        submit(
            s,
            tx,
            &anchor.visit,
            Completion::Geometry(adjustment),
            |reply| Command::ResizeFloating {
                session: anchor.visit.session.clone(),
                window: anchor.visit.window.clone(),
                layer: anchor.layer.clone(),
                previous: anchor.original,
                bounds,
                reply,
            },
        );
    }
}

fn drag(s: &mut State, anchor: &Rc<Anchor>, mode: Handle, event: &Drag, tx: &mut Tx) {
    match event.phase {
        Phase::Down => {
            let layers = &mut s.command.split.layers;
            let size = layers.geometry.span;
            if size.into_iter().all(|v| v.is_finite() && v > 1.0)
                && layers.pending.is_none()
                && anchor.current(s)
            {
                s.command.split.layers.geometry.draft = Some(Draft {
                    anchor: anchor.clone(),
                    size,
                    bounds: anchor.original,
                });
            }
        }
        Phase::Move => {
            if let Some(draft) = &mut s.command.split.layers.geometry.draft
                && &draft.anchor == anchor
            {
                let [w, h] = draft.size;
                draft.bounds =
                    mode.adjust(anchor.original, [event.dx / w, event.dy / h], draft.size);
                tx.instant();
            }
        }
        Phase::Up => {
            let Some(draft) = s.command.split.layers.geometry.draft.take() else {
                return;
            };
            if !event.cancelled() && &draft.anchor == anchor && anchor.current(s) {
                send(s, anchor, draft.bounds, tx);
                tx.focus_when_shown("terminal", false);
                crate::terminal::cursor::restart(s, tx);
            }
            tx.instant();
        }
    }
}

fn key(s: &mut State, anchor: &Anchor, mode: Handle, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let delta = match event.key {
        Key::Left => [-0.035, 0.0],
        Key::Right => [0.035, 0.0],
        Key::Up => [0.0, -0.035],
        Key::Down => [0.0, 0.035],
        Key::Escape => {
            tx.focus("terminal", false);
            crate::terminal::cursor::restart(s, tx);
            return true;
        }
        _ => return false,
    };
    let size = s.command.split.layers.geometry.span;
    if size.into_iter().all(|v| v > 1.0) {
        send(s, anchor, mode.adjust(anchor.original, delta, size), tx);
    }
    true
}

fn handle(anchor: &Rc<Anchor>, mode: Handle) -> El {
    let (id, name, cursor) = match mode {
        Handle::Move => ("move-floating-layer", "Move floating pane", Cursor::Grab),
        Handle::Resize => (
            "resize-floating-layer",
            "Resize floating pane",
            Cursor::ResizeColumn,
        ),
    };
    let gesture = anchor.clone();
    let keyboard = anchor.clone();
    el().key(format!("{id}/{}", anchor.layer))
        .role("separator")
        .label(name)
        .help(name)
        .shortcut_hint("Arrow keys to adjust, Escape to return to the terminal")
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .cursor(cursor)
        .radius(3.0)
        .hover(color(theme::SELECTED))
        .center()
        .on_drag(move |s, event, tx| drag(s, &gesture, mode, event, tx))
        .on_key(move |s, event, tx| key(s, &keyboard, mode, event, tx))
}

pub(in crate::command_ui::split) fn controls(
    s: &State,
    layer: &str,
    original: Rect,
) -> Option<[El; 2]> {
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return None;
    }
    let anchor = Rc::new(Anchor {
        visit: Visit::current(s)?,
        layer: layer.to_owned(),
        original,
    });
    let top = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(10.0)
        .center()
        .child(
            handle(&anchor, Handle::Move)
                .size(32.0, 10.0)
                .child(el().size(16.0, 2.0).radius(1.0).fill(color(theme::MUTED))),
        );
    let corner = handle(&anchor, Handle::Resize)
        .pin(None, None, Some(2.0), Some(2.0))
        .size(15.0, 15.0)
        .child(
            rune::text("◢")
                .font(font(9.0, 550.0))
                .color(color(theme::MUTED)),
        );
    Some([top, corner])
}
