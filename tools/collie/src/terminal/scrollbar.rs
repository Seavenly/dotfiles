use collie::{terminal_screen::Scrollback, worker::ViewportChange};
use rune::{Color, Drag, El, Key, KeyEvent, Phase, Tx, col, el};

use super::{ReviewTerminal, routes::RoutedTerminal};
use crate::{
    State, theme,
    ui::{color, readable_ink},
};

const TRACK_WIDTH: f32 = 11.0;
const MIN_THUMB: f32 = 18.0;

pub(super) fn view(
    visit: RoutedTerminal,
    history: Scrollback,
    inset: f32,
    background: Color,
) -> El {
    let drag_visit = visit.clone();
    let step_visit = visit.clone();
    let key = visit.scrollbar_key();
    let width = TRACK_WIDTH.min(inset);
    let thumb = readable_ink(color(theme::QUIET), background, 3.05);
    let track_tone = if thumb.luminance() > background.luminance() {
        Color::BLACK
    } else {
        Color::WHITE
    };
    let fraction = |rows: usize| (rows as f64 / history.rows as f64) as f32;
    col()
        .key(&key)
        .pin(
            None,
            Some(inset),
            Some((inset - width).min(2.0)),
            Some(inset),
        )
        .w(width)
        .items_center()
        .label("Terminal scrollback")
        .range_value(history.top as f64, 0.0, history.end() as f64)
        .range_step(1.0)
        .preserve_focus_on_press(true)
        .focus_ring(
            1.0,
            -1.0,
            readable_ink(color(theme::PANE_FOCUS), background, 3.05),
        )
        .hover(background.mix(track_tone, 0.18))
        .on_drag(move |s, drag, tx| drag_thumb(s, &drag_visit, drag, tx))
        .on_step(move |s, steps, tx| {
            scroll(s, &step_visit, ViewportChange::Scroll(steps as isize), tx);
        })
        .on_key(move |s, event, tx| key_press(s, &visit, event, tx))
        .child(el().grow(fraction(history.top)))
        .child(
            el().key(format!("{key}/thumb"))
                .w(4.0)
                .h(MIN_THUMB)
                .grow(fraction(history.visible))
                .radius(2.0)
                .fill(thumb)
                .a11y_hidden(),
        )
        .child(el().grow(fraction(history.end() - history.top)))
}

fn current(s: &State, visit: &RoutedTerminal) -> Option<Scrollback> {
    visit.frame(s)?.scrollback
}

fn key_press(s: &mut State, visit: &RoutedTerminal, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let Some(history) = current(s, visit) else {
        return false;
    };
    match event.key {
        Key::Home => seek(s, visit, 0, tx),
        Key::End => seek(s, visit, history.end(), tx),
        Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
            let lines = match event.key {
                Key::Up => -1,
                Key::Down => 1,
                Key::PageUp => -(history.visible as isize),
                _ => history.visible as isize,
            };
            scroll(s, visit, ViewportChange::Scroll(lines), tx);
        }
        Key::Escape => {
            tx.focus(visit.focus(), false);
            tx.live_only();
        }
        _ => return false,
    }
    true
}

fn seek(s: &mut State, visit: &RoutedTerminal, row: usize, tx: &mut Tx) {
    let Some(history) = current(s, visit) else {
        return;
    };
    let row = row.min(history.end());
    if row == history.top {
        tx.live_only();
        return;
    }
    let change = if row == history.end() {
        ViewportChange::Live
    } else {
        ViewportChange::Row(row)
    };
    scroll(s, visit, change, tx);
}

fn scroll(s: &mut State, visit: &RoutedTerminal, change: ViewportChange, tx: &mut Tx) {
    if !visit.current(s) {
        return;
    }
    match visit.preview() {
        None => {
            s.follow_terminal_cursor = false;
            s.scroll_points = 0.0;
        }
        Some(ReviewTerminal::Agent) => {
            s.review.agent_follow_cursor = false;
            s.review.agent_scroll_points = 0.0;
        }
        Some(ReviewTerminal::Tuicr) => s.review.tuicr_scroll_points = 0.0,
    }
    let steady = s.notice.is_empty();
    let live = matches!(change, ViewportChange::Live);
    if s.send(visit.viewport(s, change)) {
        if live {
            s.wheel_visit.0 = None;
        }
        if steady {
            tx.live_only();
        }
    }
}

fn drag_thumb(s: &mut State, visit: &RoutedTerminal, drag: &mut Drag, tx: &mut Tx) {
    let Some(history) = current(s, visit) else {
        return;
    };
    if drag.cancelled() || drag.h <= MIN_THUMB {
        tx.live_only();
        return;
    }
    let free = f64::from(drag.h - MIN_THUMB);
    let thumb_height = f64::from(MIN_THUMB) + free * history.visible as f64 / history.rows as f64;
    let travel = f64::from(drag.h) - thumb_height;
    if drag.phase == Phase::Down {
        let thumb_top = travel * history.top as f64 / history.end() as f64;
        let grab = f64::from(drag.y) - thumb_top;
        if (0.0..=thumb_height).contains(&grab) {
            drag.data = grab as f32;
            tx.live_only();
            return;
        }
        drag.data = (thumb_height / 2.0) as f32;
    }
    let progress = (f64::from(drag.y - drag.data) / travel).clamp(0.0, 1.0);
    seek(
        s,
        visit,
        (progress * history.end() as f64).round() as usize,
        tx,
    );
}
