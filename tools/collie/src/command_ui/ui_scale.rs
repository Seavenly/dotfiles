use rune::{El, KeyEvent, Tx, row};

use super::CommandView;
use crate::{
    State,
    ui::{chrome_button, label},
};

pub(super) const DEFAULT: u8 = 100;
const MIN: u8 = 80;
const MAX: u8 = 125;
const STEP: i16 = 5;

fn percent(s: &State) -> u8 {
    command_percent(&s.command)
}

pub(super) fn command_percent(command: &CommandView) -> u8 {
    command.preferences.interface_scale.clamp(MIN, MAX)
}

pub(crate) fn factor(s: &State) -> f32 {
    f32::from(percent(s)) / 100.0
}

fn adjust(s: &mut State, direction: i16, tx: &mut Tx) {
    let current = percent(s);
    let next = if direction == 0 {
        DEFAULT
    } else {
        (i16::from(current) + direction * STEP).clamp(i16::from(MIN), i16::from(MAX)) as u8
    };
    if next != current {
        CommandView::change(s, move |prefs| prefs.interface_scale = next);
        super::navigation::set_scale_feedback(s, next, tx);
        tx.instant();
    }
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if !mods.cmd
        || !mods.alt
        || if cfg!(target_os = "macos") {
            mods.ctrl
        } else {
            !mods.shift || mods.logo
        }
    {
        return false;
    }
    let Some(direction) = crate::terminal::font_delta(event, tx) else {
        return false;
    };
    if cfg!(target_os = "macos") && mods.shift && direction != 1 {
        return false;
    }
    if !tx.key_repeat() {
        adjust(s, direction, tx);
    }
    true
}

pub(super) fn controls(s: &State, touch: bool) -> El {
    let value = percent(s);
    let control_height = if touch { 44.0 } else { 28.0 };
    let step = |key, glyph, caption, direction, at_limit| {
        let control = chrome_button(key, glyph, false, move |s, tx| adjust(s, direction, tx))
            .h(control_height)
            .min_w(if touch { control_height } else { 0.0 })
            .press_on_return()
            .label(caption);
        if at_limit {
            // Keep consecutive Return presses on the size control at the bound.
            control.aria_disabled(true).on_press_tx_any(Tx::live_only)
        } else {
            control
        }
    };
    row()
        .role("group")
        .label("Interface size")
        .items_center()
        .gap(3.0)
        .child(label("Size"))
        .child(step(
            "ui-scale-down",
            "−",
            "Decrease interface size",
            -1,
            value == MIN,
        ))
        .child(
            chrome_button("ui-scale-reset", &format!("{value}%"), false, |s, tx| {
                adjust(s, 0, tx);
            })
            .press_on_return()
            .h(control_height)
            .w(49.0)
            .label(format!("Reset interface size. Currently {value} percent"))
            .help("Reset the interface size to 100%"),
        )
        .child(step(
            "ui-scale-up",
            "+",
            "Increase interface size",
            1,
            value == MAX,
        ))
}
