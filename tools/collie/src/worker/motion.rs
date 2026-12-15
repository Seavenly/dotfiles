//! Combine consecutive samples before a slow transport can fill the input queue.
use super::{Command, TerminalInput, ViewportChange};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(super) struct Tail {
    epoch: u64,
    pending: Weak<Mutex<Option<Command>>>,
}

impl Tail {
    pub fn enqueue(&mut self, epoch: u64, command: Command) -> Option<Command> {
        use Command::*;
        if !matches!(
            &command,
            Resize(..)
                | Input(_, TerminalInput::WheelNotches { .. }, ..)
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
    use TerminalInput::WheelNotches;
    use ViewportChange::Scroll;
    match (previous, next) {
        (Resize(t, w, h), Resize(other, cols, rows)) if t == other => {
            (*w, *h) = (*cols, *rows);
        }
        (
            Input(t, WheelNotches { cell, lines }, e, req),
            Input(
                other,
                WheelNotches {
                    cell: at,
                    lines: delta,
                },
                epoch,
                requirement,
            ),
        ) if t == other && e == epoch && req == requirement => {
            *cell = *at;
            *lines = lines.saturating_add(*delta);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::Target, worker::InputRequirement};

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
}
