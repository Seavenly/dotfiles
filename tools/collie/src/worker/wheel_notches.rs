//! Collate wheel lines (touch drags and mouse wheels) already waiting behind a Rex control round trip.
use super::{Command, Envelope, TerminalInput};
use tokio::sync::mpsc;

pub(super) fn coalesce(
    first: &mut Envelope,
    rx: &mut mpsc::Receiver<Envelope>,
) -> Option<Envelope> {
    let Command::Input(target, TerminalInput::WheelNotches { cell, lines }, epoch, requirement) =
        &mut first.command
    else {
        return None;
    };

    // A drag can deliver Android's historical samples in one burst, and a fast wheel spin
    // outpaces the round trip. Accumulate only adjacent samples for this visit. Keys and selection changes remain in order.
    for _ in 1..super::COMMAND_CAPACITY {
        let Ok(next) = rx.try_recv() else { break };
        match &next.command {
            Command::Input(
                next_target,
                TerminalInput::WheelNotches {
                    cell: next_cell,
                    lines: next_lines,
                },
                next_epoch,
                next_requirement,
            ) if next.epoch == first.epoch
                && next_target == target
                && next_epoch == epoch
                && next_requirement == requirement =>
            {
                *lines = lines.saturating_add(*next_lines);
                *cell = *next_cell;
            }
            _ => return Some(next),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::Target, worker::InputRequirement};

    fn wheel(lines: isize, y: u16) -> Envelope {
        Envelope {
            epoch: 4,
            command: Command::Input(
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
            ),
        }
    }

    #[test]
    fn reversals_fold_queued_wheel_samples_without_overtaking_input() {
        let (tx, mut rx) = mpsc::channel(8);
        tx.try_send(wheel(6, 10)).unwrap();
        tx.try_send(wheel(-9, 12)).unwrap();
        tx.try_send(Envelope {
            epoch: 4,
            command: Command::Reconnect,
        })
        .unwrap();
        tx.try_send(wheel(7, 4)).unwrap();

        let mut first = wheel(2, 6);
        let next = coalesce(&mut first, &mut rx).unwrap();
        assert!(matches!(
            first.command,
            Command::Input(
                _,
                TerminalInput::WheelNotches {
                    cell: (2, 12),
                    lines: -1
                },
                _,
                _
            )
        ));
        assert!(matches!(next.command, Command::Reconnect));
        assert!(matches!(
            rx.try_recv().unwrap().command,
            Command::Input(_, TerminalInput::WheelNotches { lines: 7, .. }, _, _)
        ));
    }
}
