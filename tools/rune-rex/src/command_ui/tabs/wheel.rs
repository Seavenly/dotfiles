use std::time::{Duration, Instant};

use rune::{GesturePhase, Tx, WheelEvent};

use crate::State;

const POINTS_PER_TAB: f32 = 30.0;
const PAUSE: Duration = Duration::from_millis(250);
const INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(crate) struct WheelSwitch {
    points: f32,
    last_input: Option<Instant>,
    last_switch: Option<Instant>,
}

impl WheelSwitch {
    fn advance(&mut self, event: WheelEvent, now: Instant) -> bool {
        let delta = event.dy;
        if event.phase == GesturePhase::Began
            || self
                .last_input
                .is_none_or(|last| now.duration_since(last) >= PAUSE)
            || (self.points != 0.0 && self.points.is_sign_negative() != delta.is_sign_negative())
        {
            self.points = 0.0;
        }
        self.last_input = Some(now);
        self.points = (self.points + delta).clamp(-POINTS_PER_TAB, POINTS_PER_TAB);
        if self.points.abs() < POINTS_PER_TAB
            || self
                .last_switch
                .is_some_and(|last| now.duration_since(last) < INTERVAL)
        {
            return false;
        }
        self.points = 0.0;
        self.last_switch = Some(now);
        true
    }
}

pub(super) fn handle(s: &mut State, event: WheelEvent, tx: &mut Tx) -> bool {
    if event.phase == GesturePhase::Ended {
        s.command.tab_wheel.points = 0.0;
        return false;
    }
    if event.mods != Default::default()
        || !event.dx.is_finite()
        || !event.dy.is_finite()
        || event.dy.abs() <= event.dx.abs()
    {
        return false;
    }
    if !event.momentum
        && (!event.precise || event.notch || s.command.tab_wheel.advance(event, Instant::now()))
    {
        super::step(s, event.dy.is_sign_negative(), tx);
    }
    true
}
