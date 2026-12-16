//! Combine consecutive samples before a slow transport can fill the input queue.
use super::{
    Command, SelectionAction::Pointer, SelectionEvent::Drag, TerminalInput, ViewportChange,
};
use crate::backend::MAX_SCROLL_BATCH;
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(super) struct Tail {
    epoch: u64,
    pending: Weak<Mutex<Option<Command>>>,
}

impl Tail {
    pub fn enqueue(&mut self, epoch: u64, command: Command) -> Option<Command> {
        use Command::*;
        use TerminalInput::{ScrollKeys, WheelNotches};
        if !matches!(
            &command,
            Selection(_, _, Pointer(Drag(_)))
                | ReviewAgentSelection(_, Pointer(Drag(_)))
                | ReviewTuicrSelection(_, Pointer(Drag(_)))
                | Resize(..)
                | ReviewAgentResize(..)
                | ReviewTuicrResize(..)
                | ReviewAgentViewport(_, ViewportChange::Scroll(_))
                | ReviewTuicrViewport(_, ViewportChange::Scroll(_))
                | ReviewAgentInput(_, WheelNotches { .. } | ScrollKeys { .. })
                | ReviewTuicrInput(_, WheelNotches { .. } | ScrollKeys { .. })
                | Input(_, WheelNotches { .. } | ScrollKeys { .. }, ..)
                | TerminalViewport {
                    change: ViewportChange::Scroll(_),
                    ..
                }
        ) {
            self.pending = Weak::new();
            return Some(command);
        }
        if self.epoch == epoch
            && let Some(slot) = self.pending.upgrade()
            && let Some(previous) = slot.lock().unwrap().as_mut()
            && merge(previous, &command)
        {
            return None;
        }
        let slot = Arc::new(Mutex::new(Some(command)));
        self.epoch = epoch;
        self.pending = Arc::downgrade(&slot);
        Some(QueuedMotion(slot))
    }
}

fn merge(previous: &mut Command, next: &Command) -> bool {
    use Command::*;
    use ViewportChange::Scroll;
    match (previous, next) {
        (Selection(t, visit, Pointer(Drag(a))), Selection(other, next_visit, Pointer(Drag(b))))
            if t == other && visit == next_visit =>
        {
            *a = b.clone();
        }
        (
            ReviewAgentSelection(t, Pointer(Drag(a))),
            ReviewAgentSelection(other, Pointer(Drag(b))),
        ) if t == other => {
            *a = b.clone();
        }
        (
            ReviewTuicrSelection(t, Pointer(Drag(a))),
            ReviewTuicrSelection(other, Pointer(Drag(b))),
        ) if t == other => {
            *a = b.clone();
        }
        (Resize(t, w, h), Resize(other, cols, rows))
        | (ReviewTuicrResize(t, w, h), ReviewTuicrResize(other, cols, rows))
            if t == other =>
        {
            (*w, *h) = (*cols, *rows);
        }
        (ReviewAgentResize(t, w, h), ReviewAgentResize(other, cols, rows)) if t == other => {
            (*w, *h) = (*cols, *rows);
        }
        (ReviewAgentViewport(t, Scroll(lines)), ReviewAgentViewport(other, Scroll(delta)))
            if t == other && lines.signum() == delta.signum() =>
        {
            *lines = lines.saturating_add(*delta);
        }
        (ReviewTuicrViewport(t, Scroll(lines)), ReviewTuicrViewport(other, Scroll(delta)))
            if t == other && lines.signum() == delta.signum() =>
        {
            *lines = lines.saturating_add(*delta);
        }
        (ReviewAgentInput(t, input), ReviewAgentInput(other, next)) if t == other => {
            return merge_wheel(input, next);
        }
        (ReviewTuicrInput(t, input), ReviewTuicrInput(other, next)) if t == other => {
            return merge_wheel(input, next);
        }
        (Input(t, input, e, req), Input(other, next, epoch, requirement))
            if t == other && e == epoch && req == requirement =>
        {
            return merge_wheel(input, next);
        }
        (
            TerminalViewport {
                target,
                connection,
                selection,
                change: Scroll(lines),
            },
            TerminalViewport {
                target: t,
                connection: c,
                selection: s,
                change: Scroll(delta),
            },
        ) if target == t
            && connection == c
            && selection == s
            && lines.signum() == delta.signum() =>
        {
            *lines = lines.saturating_add(*delta);
        }
        _ => return false,
    }
    true
}

fn merge_wheel(previous: &mut TerminalInput, next: &TerminalInput) -> bool {
    use TerminalInput::{ScrollKeys, WheelNotches};
    // Rex caps a single delivery. Start another batch before combining
    // samples would silently discard wheel notches or synthesized keys.
    match (previous, next) {
        (
            WheelNotches { cell, lines },
            WheelNotches {
                cell: at,
                lines: delta,
            },
        ) if lines.saturating_add(*delta).unsigned_abs() <= MAX_SCROLL_BATCH => {
            *cell = *at;
            *lines += *delta;
        }
        (
            ScrollKeys {
                lines,
                application_cursor,
            },
            ScrollKeys {
                lines: delta,
                application_cursor: mode,
            },
        ) if application_cursor == mode
            && lines.signum() == delta.signum()
            && lines.saturating_add(*delta).unsigned_abs() <= MAX_SCROLL_BATCH =>
        {
            *lines += *delta;
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::Target, worker::InputRequirement};

    #[test]
    fn review_motion_stays_in_its_visit_and_preserves_input_order() {
        use Command::*;
        use ViewportChange::Scroll;
        let target = Target {
            session: "s".into(),
            block: "b".into(),
        };
        let route = |serial| crate::worker::ReviewAgentRoute {
            target: target.clone(),
            serial,
        };
        let mut tail = Tail::default();
        let Some(QueuedMotion(size)) = tail.enqueue(1, ReviewAgentResize(route(1), 80, 20)) else {
            panic!()
        };
        assert!(
            tail.enqueue(1, ReviewAgentResize(route(1), 90, 24))
                .is_none()
        );
        let visit = tail
            .enqueue(1, ReviewAgentResize(route(2), 95, 33))
            .unwrap();
        assert!(matches!(
            size.lock().unwrap().take(),
            Some(ReviewAgentResize(_, 90, 24))
        ));
        let Some(QueuedMotion(scroll)) = tail.enqueue(1, ReviewAgentViewport(route(2), Scroll(5)))
        else {
            panic!()
        };
        assert!(
            tail.enqueue(1, ReviewAgentViewport(route(2), Scroll(3)))
                .is_none()
        );
        let reverse = tail
            .enqueue(1, ReviewAgentViewport(route(2), Scroll(-4)))
            .unwrap();
        assert!(matches!(
            scroll.lock().unwrap().take(),
            Some(ReviewAgentViewport(_, Scroll(8)))
        ));
        assert!(matches!(
            tail.enqueue(
                1,
                ReviewAgentInput(route(2), TerminalInput::Event("x".into()))
            ),
            Some(ReviewAgentInput(..))
        ));
        assert!(
            tail.enqueue(1, ReviewAgentViewport(route(2), Scroll(-1)))
                .is_some()
        );
        drop((visit, reverse));
    }

    #[test]
    fn scroll_batches_retain_every_step_and_cursor_mode() {
        let keys = |lines, application_cursor| TerminalInput::ScrollKeys {
            lines,
            application_cursor,
        };
        let mut pending = keys(20, false);
        assert!(!merge_wheel(&mut pending, &keys(-1, false)));
        assert!(!merge_wheel(&mut pending, &keys(1, true)));
        assert!(merge_wheel(&mut pending, &keys(4, false)));
        assert!(!merge_wheel(&mut pending, &keys(1, false)));
        assert!(matches!(
            pending,
            TerminalInput::ScrollKeys { lines: 24, .. }
        ));
        let mut tail = Tail::default();
        let batches: Vec<_> = (0..160)
            .filter_map(|_| tail.enqueue(4, wheel(1, 3)))
            .collect();
        assert_eq!(batches.len(), 7);
        let mut total = 0;
        for batch in batches {
            let Command::QueuedMotion(slot) = batch else {
                panic!()
            };
            let Some(Command::Input(_, TerminalInput::WheelNotches { lines, .. }, ..)) =
                slot.lock().unwrap().take()
            else {
                panic!()
            };
            assert!(lines.unsigned_abs() <= MAX_SCROLL_BATCH);
            total += lines;
        }
        assert_eq!(total, 160);
    }

    fn wheel(lines: isize, y: u16) -> Command {
        Command::Input(
            Target {
                session: "s".into(),
                block: "b".into(),
            },
            TerminalInput::WheelNotches {
                cell: (2, y),
                lines,
            },
            4,
            InputRequirement::Selection(1),
        )
    }

    #[test]
    fn reversals_fold_queued_wheel_samples_without_overtaking_input() {
        let mut tail = Tail::default();
        let Some(Command::QueuedMotion(slot)) = tail.enqueue(4, wheel(2, 6)) else {
            panic!()
        };
        assert!(tail.enqueue(4, wheel(6, 10)).is_none());
        assert!(tail.enqueue(4, wheel(-9, 12)).is_none());
        assert!(matches!(
            tail.enqueue(4, Command::Reconnect),
            Some(Command::Reconnect)
        ));
        let next = tail.enqueue(4, wheel(7, 9)).unwrap();
        assert!(tail.enqueue(5, wheel(1, 8)).is_some());
        assert!(matches!(
            slot.lock().unwrap().take(),
            Some(Command::Input(
                _,
                TerminalInput::WheelNotches {
                    cell: (2, 12),
                    lines: -1
                },
                _,
                _
            ))
        ));
        drop(next);
    }

    #[test]
    fn only_adjacent_drags_for_the_same_visit_share_a_queue_slot() {
        use crate::terminal_screen::{SelectionEvent, SelectionPointer};
        use crate::worker::SelectionAction::Pointer;
        let target = Target {
            session: "s".into(),
            block: "b".into(),
        };
        let drag = |visit, x| {
            Command::Selection(
                target.clone(),
                visit,
                Pointer(SelectionEvent::Drag(SelectionPointer {
                    x,
                    y: 1.,
                    cell_width: 10.,
                    cell_height: 20.,
                    at: std::time::Instant::now(),
                    rectangle: false,
                    clicks: 1,
                })),
            )
        };
        let mut tail = Tail::default();
        let Some(Command::QueuedMotion(first)) = tail.enqueue(8, drag(2, 0.)) else {
            panic!("first drag was not queued as motion")
        };
        for x in 1..=256 {
            assert!(tail.enqueue(8, drag(2, x as f32)).is_none());
        }
        assert!(tail.enqueue(8, drag(3, 2.)).is_some());
        assert!(tail.enqueue(9, drag(3, 3.)).is_some());
        assert!(
            tail.enqueue(
                9,
                Command::Selection(target.clone(), 3, Pointer(SelectionEvent::Release))
            )
            .is_some()
        );
        assert!(tail.enqueue(9, drag(3, 4.)).is_some());
        assert!(matches!(first.lock().unwrap().take(),
            Some(Command::Selection(_, 2, Pointer(SelectionEvent::Drag(pointer)))) if pointer.x == 256.
        ));
    }
}
