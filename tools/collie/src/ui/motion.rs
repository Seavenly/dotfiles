//! Motion changes paint, never the terminal grid, panel layout or input targets.
//! Rune suppresses press transforms under Reduce Motion. Workspace changes also
//! skip the fade entirely so a keyboard or focus transfer is always immediate.
use rune::{Anim, Curve, Easing, El, Transition};

pub(super) fn panel() -> Curve {
    Curve::tween(0.22, Easing::EASE_OUT)
}

pub(super) fn panel_exit() -> Curve {
    Curve::tween(0.18, Easing::EASE_IN)
}

pub(super) fn response() -> Curve {
    Curve::tween(0.12, Easing::EASE_OUT)
}

/// Retire the previous selection immediately. Two simultaneous indicators would
/// suggest that a second tab is active, even during a quick fade.
pub(super) fn indicator(active: bool) -> Anim {
    if active {
        response().into()
    } else {
        Anim::INSTANT
    }
}

fn release() -> Curve {
    Curve::tween(0.10, Easing::EASE_IN)
}

/// The hover curve applies to descendants with a highlight, including list rows.
pub(crate) fn hover(root: El) -> El {
    root.hover_motion_within(Curve::tween(0.08, Easing::EASE_OUT), release())
}

/// Press tint is shared by buttons, options and tabs. Only compact actions
/// compress. Scaling long rows would move the label while reading a list.
pub(crate) fn press(control: El) -> El {
    control
        .press(super::color(crate::theme::TEXT).alpha(0.08))
        .press_motion(Anim::INSTANT, response())
}

pub(crate) fn action(control: El) -> El {
    control.press_scale(0.98)
}

/// A short fade for status overlays and non-interactive scrims.
pub(crate) fn feedback(surface: El) -> El {
    surface
        .animated_changes()
        .frame_motion(Anim::INSTANT)
        .transition(Transition::opacity())
        .transition_motion(response(), release())
        .enter_in_instant()
}

/// The workspace root keeps its identity through resizing and device changes.
/// Only an actual navigation replaces this layer. Leave the header, terminal
/// geometry, child mounts and text focus out of the transition.
pub(crate) fn workspace(key: &str, content: El, reduced: bool) -> El {
    let mut layer = rune::col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0);
    if !reduced {
        let mut entrance = Transition::opacity();
        entrance.insertion.opacity = 0.72;
        layer = layer
            .animated_changes()
            .frame_motion(Anim::INSTANT)
            .transition(entrance)
            .transition_motion(response(), Anim::INSTANT)
            .enter_in_instant();
    }
    layer.child(content.instant_changes().transition(Transition::none()))
}
