use collie::terminal_screen::{TerminalFrame, WheelBehavior};
use rune::{Drag, Live, Phase, Tx, WheelEvent};
use std::time::Duration;

use super::{CellSize, State, TerminalVisit, ViewportChange, cell_height, viewport_command};

#[cfg(all(target_os = "android", collie_webview))]
mod android;

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) use android::{has_trace, trace_action};

pub(crate) struct TouchScroll {
    pub(super) offset: Live<[f32; 2]>,
    drag: Option<DragPosition>,
    motion: Option<Motion>,
}

struct DragPosition {
    visit: TerminalVisit,
    top: f64,
    requested: usize,
    columns: u16,
    rows: u16,
    line_height: f32,
    released: bool,
}

impl Default for TouchScroll {
    fn default() -> Self {
        Self {
            offset: Live::new([0.0; 2]),
            drag: None,
            motion: None,
        }
    }
}

impl TouchScroll {
    pub(crate) fn settled(&self) -> bool {
        self.drag.is_none()
    }

    pub(crate) fn reset(&mut self) {
        self.motion = None;
        self.clear_drag();
    }

    fn clear_drag(&mut self) {
        self.drag = None;
        self.offset.set([0.0; 2]);
    }

    pub(crate) fn update_frame(&mut self, frame: Option<&TerminalFrame>, line_height: f32) {
        let Some(drag) = &self.drag else { return };
        let Some(frame) = frame.filter(|frame| {
            frame.target == drag.visit.target
                && frame.wheel == WheelBehavior::History
                && frame.columns == drag.columns
                && frame.height() == drag.rows
                && drag.line_height == line_height
        }) else {
            self.clear_drag();
            return;
        };
        let Some(history) = frame.scrollback else {
            self.clear_drag();
            return;
        };
        if drag.released && history.top == drag.requested {
            self.clear_drag();
            return;
        }
        let offset = ((history.top as f64 - drag.top) as f32).clamp(
            -(frame.scroll_buffer.after.len() as f32),
            frame.scroll_buffer.before.len() as f32,
        ) * line_height;
        #[cfg(all(target_os = "android", collie_webview))]
        android::trace(format_args!(
            "viewport published_row={} wanted_row={:.2} offset_pt={offset:.2} buffer_before={} buffer_after={}",
            history.top,
            drag.top,
            frame.scroll_buffer.before.len(),
            frame.scroll_buffer.after.len()
        ));
        self.offset.set([0.0, offset]);
    }
}

const FRICTION: f32 = 4.7;
const COAST_LIMIT_SECONDS: f64 = 1.0;

struct Motion {
    visit: TerminalVisit,
    sample_at: f64,
    sample_y: f32,
    latest_y: f32,
    last_move: f64,
    velocity: f32,
    anchor: (f32, f32),
    coast: Option<(f64, f64)>,
}

impl Motion {
    fn sample(&mut self, clock: f64, dy: f32) {
        self.last_move = clock;
        self.latest_y = dy;
        let elapsed = clock - self.sample_at;
        if elapsed < 0.006 {
            return;
        }
        self.velocity = if elapsed <= 0.1 {
            let speed = ((dy - self.sample_y) / elapsed as f32).clamp(-2400.0, 2400.0);
            if speed.signum() == self.velocity.signum() {
                speed * 0.75 + self.velocity * 0.25
            } else {
                speed
            }
        } else {
            0.0
        };
        self.sample_at = clock;
        self.sample_y = dy;
    }

    fn release(&mut self, clock: f64, native_velocity: Option<f32>) -> bool {
        if let Some(velocity) = native_velocity {
            self.velocity = velocity.clamp(-2400.0, 2400.0);
        } else {
            if clock - self.last_move > 0.09 {
                return false;
            }
            if self.last_move == clock && self.latest_y != self.sample_y {
                // Several drag events can be handled on one frame clock tick.
                let unsampled = self.latest_y - self.sample_y;
                self.velocity = (unsampled / 0.032).clamp(-2400.0, 2400.0);
            }
        }
        if self.velocity.abs() < 200.0 {
            return false;
        }
        self.coast = Some((clock, clock));
        true
    }

    fn advance(&mut self, clock: f64) -> Option<f32> {
        let (start, last) = self.coast?;
        if clock - start > COAST_LIMIT_SECONDS || self.velocity.abs() < 45.0 {
            return None;
        }
        let elapsed = (clock - last).clamp(0.0, 0.045) as f32;
        let new_velocity = self.velocity * (-FRICTION * elapsed).exp();
        let distance = (self.velocity - new_velocity) / FRICTION;
        self.coast = Some((start, clock));
        self.velocity = new_velocity;
        Some(distance)
    }
}

impl TouchScroll {
    pub(crate) fn stop_coasting(&mut self) {
        if self
            .motion
            .as_ref()
            .is_some_and(|motion| motion.coast.is_some())
        {
            self.reset();
        }
    }
}

pub(super) fn drag(
    s: &mut State,
    visit: &TerminalVisit,
    event: &mut Drag,
    tx: &mut Tx,
    cells: CellSize,
) {
    let clock = tx.clock();
    #[cfg(all(target_os = "android", collie_webview))]
    android::trace(format_args!(
        "drag phase={:?} clock={clock:.4} dx_pt={:.2} dy_pt={:.2} cancelled={}",
        event.phase,
        event.dx,
        event.dy,
        event.cancelled()
    ));
    match event.phase {
        Phase::Down => {
            s.touch_scroll.reset();
            s.touch_scroll.motion = Some(Motion {
                visit: visit.clone(),
                sample_at: clock,
                sample_y: 0.0,
                latest_y: 0.0,
                last_move: clock,
                velocity: 0.0,
                anchor: (event.x, event.y),
                coast: None,
            });
        }
        Phase::Move => {
            if let Some(mut delta) = super::touch_delta(event) {
                if let Some(motion) = &mut s.touch_scroll.motion {
                    motion.sample(clock, event.dy);
                    // Mouse-reporting TUIs can route each wheel step by cell. Keep the
                    // touch gesture over its original region when it crosses a footer.
                    delta = delta.at(motion.anchor.0, motion.anchor.1);
                }
                let _ = apply_delta(s, visit, delta, tx, cells);
                return;
            }
        }
        Phase::Up => {
            #[cfg(all(target_os = "android", collie_webview))]
            let native_velocity = if event.cancelled() {
                None
            } else {
                android::take_velocity(event, tx.scale())
            };
            #[cfg(not(all(target_os = "android", collie_webview)))]
            let native_velocity = None;
            let coast = !event.cancelled()
                && s.touch_scroll
                    .motion
                    .as_mut()
                    .is_some_and(|motion| motion.release(clock, native_velocity));
            #[cfg(all(target_os = "android", collie_webview))]
            android::trace(format_args!(
                "decision native_pt_s={native_velocity:?} velocity_pt_s={:?} coast={coast}",
                s.touch_scroll.motion.as_ref().map(|motion| motion.velocity)
            ));
            if coast {
                tx.wake_after(Duration::ZERO);
            } else {
                finish(s, tx, cells);
            }
        }
    }
    tx.live_only();
}

fn apply_delta(
    s: &mut State,
    visit: &TerminalVisit,
    event: WheelEvent,
    tx: &mut Tx,
    cells: CellSize,
) -> bool {
    let history = s
        .snapshot
        .frame
        .as_ref()
        .filter(|frame| frame.wheel == WheelBehavior::History)
        .and_then(|frame| {
            frame
                .scrollback
                .map(|history| (history, frame.columns, frame.height()))
        });
    let Some((history, columns, rows)) = history else {
        #[cfg(all(target_os = "android", collie_webview))]
        android::trace(format_args!(
            "program delta_pt={:.2} wheel={:?}",
            event.dy,
            s.snapshot.frame.as_ref().map(|frame| frame.wheel)
        ));
        return super::wheel(s, event, tx, cells);
    };
    let drag = s.touch_scroll.drag.get_or_insert_with(|| DragPosition {
        visit: visit.clone(),
        top: history.top as f64,
        requested: history.top,
        columns,
        rows,
        line_height: cells.height,
        released: false,
    });
    let previous = drag.top;
    drag.top = (drag.top - f64::from(event.dy / cells.height)).clamp(0.0, history.end() as f64);
    let row = drag.top.ceil() as usize;
    let moved = row != drag.requested;
    let at_edge = previous == drag.top && event.dy != 0.0;
    #[cfg(all(target_os = "android", collie_webview))]
    android::trace(format_args!(
        "history delta_pt={:.2} requested_row={row} last_row={} at_edge={at_edge}",
        event.dy,
        history.end()
    ));
    drag.requested = row;
    s.follow_terminal_cursor = false;
    s.touch_scroll
        .update_frame(s.snapshot.frame.as_ref(), cells.height);
    if moved
        && !s.send(viewport_command(
            s,
            visit.target.clone(),
            ViewportChange::Row(row),
        ))
    {
        s.touch_scroll.reset();
        return false;
    }
    tx.live_only();
    !at_edge
}

fn finish(s: &mut State, tx: &mut Tx, cells: CellSize) {
    s.touch_scroll.motion = None;
    let Some(history) = s.snapshot.frame.as_ref().and_then(|frame| frame.scrollback) else {
        s.touch_scroll.clear_drag();
        return;
    };
    if let Some(drag) = &mut s.touch_scroll.drag {
        let row = (drag.top.round() as usize).min(history.end());
        let needs_row = row != drag.requested;
        let target = drag.visit.target.clone();
        drag.top = row as f64;
        drag.requested = row;
        drag.released = true;
        s.touch_scroll
            .update_frame(s.snapshot.frame.as_ref(), cells.height);
        if needs_row && !s.send(viewport_command(s, target, ViewportChange::Row(row))) {
            s.touch_scroll.reset();
            return;
        }
    }
    tx.live_only();
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) {
    let Some(motion) = s
        .touch_scroll
        .motion
        .as_ref()
        .filter(|motion| motion.coast.is_some())
    else {
        return;
    };
    if !motion.visit.current(s)
        || s.window_focused == Some(false)
        || !crate::command_ui::showing_shell_workspace(s)
    {
        #[cfg(all(target_os = "android", collie_webview))]
        android::trace(format_args!(
            "coast interrupted by terminal or focus change"
        ));
        s.touch_scroll.reset();
        return;
    }
    let visit = motion.visit.clone();
    let (x, y) = motion.anchor;
    let clock = tx.clock();
    let cells = CellSize::for_font(s.command.terminal_font_size());
    let delta = s
        .touch_scroll
        .motion
        .as_mut()
        .and_then(|motion| motion.advance(clock));
    #[cfg(all(target_os = "android", collie_webview))]
    android::trace(format_args!("coast clock={clock:.4} delta_pt={delta:?}"));
    if let Some(delta) = delta
        && (delta == 0.0
            || apply_delta(
                s,
                &visit,
                WheelEvent::new(0.0, delta).at(x, y).touch(true),
                tx,
                cells,
            ))
    {
        tx.wake_after(Duration::ZERO);
    } else {
        finish(s, tx, cells);
    }
}

pub(crate) fn update(s: &mut State) {
    let line_height = cell_height(s);
    s.touch_scroll
        .update_frame(s.snapshot.frame.as_ref(), line_height);
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie::backend::Target;

    #[test]
    fn a_flick_coasts_with_decreasing_steps_but_a_hold_does_not() {
        let mut motion = Motion {
            visit: TerminalVisit {
                target: Target {
                    session: "s".into(),
                    block: "b".into(),
                },
                epoch: 1,
                selection: 1,
            },
            sample_at: 0.0,
            sample_y: 0.0,
            latest_y: 0.0,
            last_move: 0.0,
            velocity: 0.0,
            anchor: (0.0, 0.0),
            coast: None,
        };
        motion.sample(0.02, 35.0);
        motion.sample(0.04, 75.0);
        assert!(!motion.release(0.2, None));
        assert!(motion.release(0.05, None));
        let first = motion.advance(0.066).unwrap();
        let second = motion.advance(0.082).unwrap();
        assert!(first > second && second > 0.0);
        assert!(motion.advance(1.06).is_none());
    }
}
