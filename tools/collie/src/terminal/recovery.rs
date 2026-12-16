//! The last rendered grid is a visual aid during an outage. Only a fresh
//! frame can be used for input, links, selection or cursor positioning.
use super::{CellSize, palette};
use crate::{
    State, connection_ui, theme,
    ui::{button, color, controls::Feedback, type_scale},
};
use collie::{
    terminal_screen::TerminalFrame,
    worker::{Connection, Snapshot},
};
use rune::{El, col, grid, row, text};

/// Keep exactly one screen in memory for the same server and terminal.
/// Either the control socket or the catalog may recover before the picture.
pub(crate) fn remember_screen(
    previous: &mut Snapshot,
    next: &mut Snapshot,
    saved: &mut Option<TerminalFrame>,
) {
    // Keep frozen output out of every interactive path, including links,
    // selection, scroll gestures and input queued while switching workspaces.
    if let Some(frame) = next.frame.take_if(|frame| frame.paused) {
        *saved = (next.selected.as_ref() == Some(&frame.target)).then_some(frame);
    } else if previous.selected != next.selected || next.frame.is_some() {
        *saved = None;
    } else if let Some(frame) = previous.frame.take() {
        let interrupted = next.terminal_error.is_some()
            || previous.connection_epoch != next.connection_epoch
            || !matches!(next.connection, Connection::Online(_));
        *saved = (interrupted && next.selected.as_ref() == Some(&frame.target)).then_some(frame);
    }
}

pub(crate) fn transport_ready(s: &State) -> bool {
    matches!(s.snapshot.connection, Connection::Online(_))
        && s.snapshot.terminal_error.is_none()
        && last_screen(s).is_none()
}

pub(crate) fn last_screen(s: &State) -> Option<&TerminalFrame> {
    s.offline_screen.as_ref().filter(|frame| {
        s.snapshot.frame.is_none()
            && s.snapshot.selected.as_ref() == Some(&frame.target)
            && connection_ui::active_enabled(s)
    })
}

pub(super) fn view(
    s: &State,
    mut surface: El,
    cells: CellSize,
    size: u8,
    offline: Option<&TerminalFrame>,
) -> El {
    let preview_failed = matches!(s.snapshot.connection, Connection::Online(_))
        && s.snapshot.terminal_error.is_some();
    let resuming = offline.is_some() && matches!(s.snapshot.connection, Connection::Online(_));
    let narrow = crate::command_ui::terminal_tools::narrow_touch_toolbar(s);
    let fit = |short, full| if narrow { short } else { full };
    let (title, feedback) = if !connection_ui::active_enabled(s) {
        ("Disconnected", Feedback::Empty)
    } else if preview_failed {
        (
            fit("Preview offline", "Terminal preview disconnected"),
            Feedback::Error,
        )
    } else if resuming {
        (fit("Restoring…", "Restoring terminal…"), Feedback::Loading)
    } else if connection_ui::reconnecting(s) {
        (
            fit("Reconnecting…", "Reconnecting to Rex…"),
            Feedback::Loading,
        )
    } else if matches!(s.snapshot.connection, Connection::Offline(_)) {
        (
            fit("Rex unavailable", "Connection unavailable"),
            Feedback::Error,
        )
    } else {
        (fit("Connecting…", "Connecting to Rex…"), Feedback::Loading)
    };
    let height = if s.compact_layout || cfg!(target_os = "android") {
        44.
    } else {
        32.
    };
    let padding = if narrow { 7. } else { 12. };
    let mut actions = row().gap(8.).items_center();
    if preview_failed {
        if let Some(target) = s.snapshot.selected.clone() {
            actions = actions.child(
                button("retry-terminal-preview", "Retry preview", move |s, tx| {
                    if s.snapshot.terminal_error.is_some()
                        && s.snapshot.selected.as_ref() == Some(&target)
                    {
                        s.select(target.clone(), tx);
                    }
                })
                .press_on_return()
                .focus_ring(1., 0., color(theme::LINK))
                .px(padding)
                .h(height),
            );
        }
    } else if connection_ui::active_enabled(s) {
        let waiting = matches!(s.snapshot.connection, Connection::Offline(_));
        let id = crate::servers::active(s);
        actions = actions.child(
            button("terminal-retry", "Retry now", move |s, tx| {
                connection_ui::retry_active(s, &id, tx);
            })
            .disabled(!waiting)
            .opacity(if waiting { 1. } else { 0.5 })
            .press_on_return()
            .focus_ring(1., 0., color(theme::LINK))
            .px(padding)
            .h(height),
        );
    }
    let mut notice = col()
        .key("terminal-connection-error")
        .w_full()
        .min_h(0.)
        .center()
        .gap(10.);
    if let Some(frame) = offline {
        // No caret or gesture handlers on stale contents. Clip the bottom
        // for the status strip so the remaining lines stay in place.
        surface = surface.child(
            col()
                .w_full()
                .grow(1.)
                .min_h(0.)
                .clip_rounded(0.)
                .fill(palette::background(frame))
                .child(
                    grid(
                        frame.columns,
                        cells.width,
                        cells.height,
                        s.grids.command.rows(frame, None, None, size),
                    )
                    .key("terminal-last-screen")
                    .label("Last terminal screen, read only")
                    .w(frame.columns as f32 * cells.width)
                    .h(frame.height() as f32 * cells.height)
                    .opacity(0.72),
                ),
        );
        notice = notice.fill(color(theme::PANEL)).gap(4.).py(4.);
    } else {
        notice = notice.grow(1.);
    }
    surface.clip_rounded(0.).child(
        notice
            .child(
                row()
                    .gap(7.)
                    .items_center()
                    .role("status")
                    .label(title)
                    .child(feedback.mark())
                    .child(
                        text(title)
                            .key("terminal-recovery-heading")
                            .a11y_hidden()
                            .font(type_scale::section())
                            .color(color(theme::TEXT))
                            .min_w(0.)
                            .wrap(),
                    ),
            )
            .child(
                actions.child(
                    if preview_failed {
                        button(
                            "terminal-preview-details",
                            "Details",
                            connection_ui::active_details,
                        )
                    } else {
                        button("terminal-connection-details", "Servers", |s, tx| {
                            if !matches!(s.snapshot.connection, Connection::Online(_))
                                || last_screen(s).is_some()
                            {
                                connection_ui::open(s, tx);
                            }
                        })
                    }
                    .press_on_return()
                    .focus_ring(1., 0., color(theme::LINK))
                    .px(padding)
                    .h(height),
                ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returning_control_keeps_the_screen_only_for_the_same_server_and_selection() {
        let mut live = crate::ui::demo();
        let mut waiting = Snapshot {
            selected: live.selected.clone(),
            connection: Connection::Offline("test".into()),
            ..Snapshot::default()
        };
        let mut saved = None;
        remember_screen(&mut live, &mut waiting, &mut saved);
        assert!(saved.is_some());

        let mut resumed = waiting.clone();
        resumed.connection = Connection::Online("test".into());
        resumed.connection_epoch += 1;
        remember_screen(&mut waiting, &mut resumed, &mut saved);
        assert!(saved.is_some());

        let mut other = resumed.clone();
        let target = other.selected.as_mut().unwrap();
        target.session = collie::server_id::qualify("work", &target.session);
        target.block = collie::server_id::qualify("work", &target.block);
        remember_screen(&mut resumed, &mut other, &mut saved);
        assert!(saved.is_none());
    }

    #[test]
    fn suspended_output_is_read_only_until_a_fresh_frame_arrives() {
        let mut live = crate::ui::demo();
        let mut next = live.clone();
        let mut fresh = live.clone();
        next.frame.as_mut().unwrap().paused = true;
        let mut saved = None;
        remember_screen(&mut live, &mut next, &mut saved);
        assert!(next.frame.is_none() && saved.as_ref().unwrap().paused);
        remember_screen(&mut next, &mut fresh, &mut saved);
        assert!(fresh.frame.is_some() && saved.is_none());
    }

    #[test]
    fn replacing_the_frame_or_clearing_a_healthy_view_discards_saved_output() {
        let mut live = crate::ui::demo();
        let mut paused = live.clone();
        paused.frame = None;
        let mut saved = None;
        remember_screen(&mut live.clone(), &mut paused, &mut saved);
        assert!(saved.is_none());

        paused.terminal_error = Some("output interrupted".into());
        remember_screen(&mut live.clone(), &mut paused, &mut saved);
        assert!(saved.is_some());
        remember_screen(&mut paused, &mut live, &mut saved);
        assert!(saved.is_none());

        let mut unrelated = live.clone();
        unrelated.selected = None;
        remember_screen(&mut live, &mut unrelated, &mut saved);
        assert!(saved.is_none());
    }
}
