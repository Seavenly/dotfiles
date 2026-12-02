use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use collie::{
    backend::{Axis, Split, SplitBoundary},
    worker::{Command, Connection, PaneLayoutChange},
};
use rune::{Cursor, Drag, El, Key, KeyEvent, Phase, Tx, el};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::current;
use crate::{State, theme, ui::color};

const HANDLE: f32 = 5.0;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Resize {
    view: Option<(u64, String)>,
    spans: HashMap<String, f32>,
    draft: Option<(String, f32)>,
    pending: Option<Pending>,
}

struct Pending {
    epoch: u64,
    boundary: SplitBoundary,
    ratio: f32,
    deadline: Instant,
    waiting: Waiting,
}

enum Waiting {
    Response(oneshot::Receiver<Result<u64, String>>),
    Revision(u64),
}

pub(super) fn dragging(s: &State) -> bool {
    s.command.split.resize.draft.is_some()
}

pub(super) fn measure(s: &mut State, split: &str, axis: Axis, rect: [f32; 4]) {
    let span = match axis {
        Axis::Horizontal => rect[2],
        Axis::Vertical => rect[3],
    };
    if span > HANDLE {
        s.command
            .split
            .resize
            .spans
            .insert(split.to_owned(), span - HANDLE);
    }
}

pub(super) fn ratio(s: &State, split: &Split) -> f32 {
    let resize = &s.command.split.resize;
    if let Some((id, ratio)) = &resize.draft
        && id == &split.split_id
    {
        *ratio
    } else if let Some(pending) = &resize.pending
        && pending.boundary.id == split.split_id
    {
        pending.ratio
    } else {
        split.ratio.clamp(0.03, 0.97)
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let identity = current(s)
        .filter(|_| super::visible(s))
        .map(|(_, _, window, _)| (s.snapshot.connection_epoch, window.window_id.clone()));
    let resize = &mut s.command.split.resize;
    let mut changed = false;
    if resize.view != identity {
        resize.view = identity;
        resize.spans.clear();
        changed |= resize.draft.take().is_some();
    }
    let Some(pending) = &mut resize.pending else {
        return changed;
    };
    let now = Instant::now();
    let outcome = if pending.epoch != s.snapshot.connection_epoch {
        Some(Err("Rex reconnected while resizing the split.".to_owned()))
    } else if now >= pending.deadline {
        Some(Err(
            "The updated Rex layout did not arrive. Refresh before resizing again.".to_owned(),
        ))
    } else {
        if let Waiting::Response(reply) = &mut pending.waiting {
            match reply.try_recv() {
                Ok(Ok(revision)) => pending.waiting = Waiting::Revision(revision),
                Ok(Err(error)) => {
                    resize.pending = None;
                    s.notice = error;
                    return true;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Closed) => {
                    resize.pending = None;
                    s.notice = "The Rex connection closed while resizing the split.".into();
                    return true;
                }
            }
        }
        if let Waiting::Revision(revision) = pending.waiting
            && s.snapshot.sessions.iter().any(|session| {
                session.session_id == pending.boundary.session
                    && session.layout_revision >= revision
            })
        {
            Some(Ok(()))
        } else {
            tx.wake_after(pending.deadline.saturating_duration_since(now));
            None
        }
    };
    if let Some(result) = outcome {
        resize.pending = None;
        if let Err(error) = result {
            s.notice = error;
        }
        true
    } else {
        changed
    }
}

fn send(s: &mut State, boundary: &SplitBoundary, ratio: f32, tx: &mut Tx) {
    if s.command.split.resize.pending.is_some()
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        return;
    }
    let available = current(s).and_then(|(_, session, window, _)| {
        if session.session_id != boundary.session {
            return None;
        }
        let split = window
            .visible_layouts()
            .find_map(|layout| layout.find_split(&boundary.id))?;
        (split.direction == boundary.direction
            && split.before.contains(&boundary.before)
            && split.after.contains(&boundary.after))
        .then_some(split.ratio)
    });
    let Some(previous) = available else { return };
    let ratio = ratio.clamp(0.08, 0.92);
    if (previous - ratio).abs() < 0.0001 {
        return;
    }
    let (reply, response) = oneshot::channel();
    if s.send(Command::PaneLayout(
        PaneLayoutChange::ResizeSplit {
            boundary: boundary.clone(),
            ratio,
        },
        reply,
    )) {
        s.command.split.resize.pending = Some(Pending {
            epoch: s.snapshot.connection_epoch,
            boundary: boundary.clone(),
            ratio,
            deadline: Instant::now() + TIMEOUT,
            waiting: Waiting::Response(response),
        });
        tx.wake_after(TIMEOUT);
    }
}

fn drag(s: &mut State, boundary: &SplitBoundary, original: f32, gesture: &mut Drag, tx: &mut Tx) {
    let points = match boundary.direction {
        Axis::Horizontal => gesture.dx,
        Axis::Vertical => gesture.dy,
    };
    match gesture.phase {
        Phase::Down => gesture.data = original,
        Phase::Move => {
            let resize = &mut s.command.split.resize;
            if resize.pending.is_none()
                && let Some(span) = resize.spans.get(&boundary.id)
            {
                resize.draft = Some((
                    boundary.id.clone(),
                    (gesture.data + points / span).clamp(0.08, 0.92),
                ));
                tx.instant();
            }
        }
        Phase::Up => {
            let draft = s.command.split.resize.draft.take();
            if !gesture.cancelled() {
                if gesture.clicks == 2 && points.abs() < 4.0 {
                    send(s, boundary, 0.5, tx);
                } else if let Some((id, ratio)) = draft
                    && id == boundary.id
                {
                    send(s, boundary, ratio, tx);
                }
            }
            tx.instant();
        }
    }
}

fn key(s: &mut State, boundary: &SplitBoundary, ratio: f32, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let next = match (boundary.direction, &event.key) {
        (Axis::Horizontal, Key::Left) | (Axis::Vertical, Key::Up) => ratio - 0.04,
        (Axis::Horizontal, Key::Right) | (Axis::Vertical, Key::Down) => ratio + 0.04,
        (_, Key::Home) => 0.5,
        _ => return false,
    };
    send(s, boundary, next, tx);
    true
}

pub(super) fn handle(s: &State, session: &str, split: &Split, ratio: f32) -> El {
    let outer = el().center().fill(color(theme::CANVAS));
    let bar = el().fill(color(theme::BORDER));
    let (outer, bar, cursor, arrows) = match split.direction {
        Axis::Horizontal => (
            outer.w(HANDLE).h_full(),
            bar.w(1.0).h_full(),
            Cursor::ResizeColumn,
            "Left or Right",
        ),
        Axis::Vertical => (
            outer.w_full().h(HANDLE),
            bar.w_full().h(1.0),
            Cursor::ResizeRow,
            "Up or Down",
        ),
    };
    let handle = outer.child(bar);
    let Some(boundary) = split.boundary(session) else {
        return handle;
    };
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return handle;
    }
    let keyboard = boundary.clone();
    handle
        .key(format!("resize-split/{}", boundary.id))
        .role("separator")
        .label("Resize terminal split")
        .shortcut_hint(format!("{arrows} to resize, Home to reset"))
        .focusable(true)
        .cursor(cursor)
        .hover(color(theme::SELECTED))
        .on_drag(move |s, gesture, tx| drag(s, &boundary, ratio, gesture, tx))
        .on_key(move |s, event, tx| key(s, &keyboard, ratio, event, tx))
}
