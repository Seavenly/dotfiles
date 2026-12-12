use rune::{Curve, Easing, El, ScrollSpec, TextEdit, TextStyle, col, el, row};

use super::{color, font};
use crate::{State, theme};

const LINE_HEIGHT: f32 = 21.0;
const ACTION_HEIGHT: f32 = 44.0;
const COMPACT_HEIGHT: f32 = 74.0;
const HANDLE_HEIGHT: f32 = 22.0;
const ACTION_WIDTH: f32 = 2.0 * ACTION_HEIGHT + 2.0;

pub(super) fn draft_font() -> TextStyle {
    font(15.0, 450.0).lh(LINE_HEIGHT)
}

fn footer_clearance(draft: &TextEdit, width: f32) -> f32 {
    let available = width - 20.0;
    let beside_actions = available - ACTION_WIDTH - 4.0;
    if beside_actions <= 0.0 {
        return ACTION_HEIGHT;
    }
    let display = draft.is_composing().then(|| draft.display().0);
    let text = display.as_deref().unwrap_or(&draft.text);
    let last_paragraph = text.rsplit('\n').next().unwrap_or_default();
    if last_paragraph.len() > 4096
        || rune::text::Direction::of(last_paragraph).is_some_and(rune::text::Direction::is_rtl)
    {
        return ACTION_HEIGHT;
    }
    let lines = rune::text::measure_lines_with(
        last_paragraph,
        draft_font(),
        Some(available),
        rune::text::RichLayoutOptions::new().wrap_anywhere(),
    );
    let last_range = lines.last().map(|(range, _)| range.clone()).unwrap_or_default();
    if !draft.is_composing() && draft.focus < text.len() - last_paragraph.len() + last_range.start {
        return ACTION_HEIGHT;
    }
    let last_line = &last_paragraph[last_range];
    if rune::text::advance(last_line, draft_font()) <= beside_actions {
        ACTION_HEIGHT - LINE_HEIGHT
    } else {
        ACTION_HEIGHT
    }
}

pub(super) fn motion() -> Curve {
    Curve::tween(0.22, Easing::EASE_OUT)
}

pub(super) fn view(
    s: &State,
    draft: &TextEdit,
    available_height: f32,
    expanded: bool,
    field: El,
    handle: El,
    actions: El,
    key_bar: Option<(El, f32)>,
) -> El {
    let terminal_height = (available_height - 47.0).max(COMPACT_HEIGHT);
    let fraction = if available_height < 460.0 { 0.93 } else { 0.85 };
    let bar_height = key_bar.as_ref().map_or(0.0, |(_, height)| *height);
    let height = if expanded {
        (terminal_height * fraction).max(240.0).min(terminal_height)
    } else {
        (COMPACT_HEIGHT + bar_height).min(terminal_height)
    };
    let body_height = (height - HANDLE_HEIGHT - bar_height - 6.0).max(1.0);
    let clearance = if expanded { footer_clearance(draft, s.draft_sheet_width) } else { 0.0 };
    let viewport = col()
        .key("compact-terminal-input-viewport")
        .min_w(0.0)
        .h((body_height - clearance).max(1.0))
        .scroll(ScrollSpec { stick_bottom: false })
        .scroll_margin(4.0)
        .clip_rounded(10.0)
        .child(field);
    let body = if expanded {
        col().w_full()
            .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
                if (s.draft_sheet_width - width).abs() < 0.25 {
                    tx.live_only();
                } else {
                    s.draft_sheet_width = width;
                }
            })
            .child(viewport.w_full())
            .child(actions.pin(None, None, Some(2.0), Some(1.0)))
    } else {
        row().w_full().items_center()
            .child(viewport.w(0.0).grow(1.0))
            .child(actions)
    };
    let sheet = col()
        .key("compact-composer")
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(height)
        .px(6.0)
        .corners(if expanded { [15.0, 15.0, 0.0, 0.0] } else { [0.0; 4] })
        .fill(color(theme::CHROME))
        .shadow(if expanded { -5.0 } else { 0.0 }, if expanded { 16.0 } else { 0.0 }, rune::Color::BLACK.alpha(0.42))
        .animated_changes()
        .frame_motion(motion())
        .child(
            col().w_full().instant_changes()
                .child(handle.w_full().h(HANDLE_HEIGHT))
                .children(key_bar.map(|(bar, _)| bar))
                .child(body.key("draft-sheet-body").h(body_height).radius(11.0).fill(color(theme::FIELD))),
        );
    el().key("draft-sheet-dock").w_full().h(COMPACT_HEIGHT).child(sheet)
}

pub(super) fn actions(keys: El, send: El) -> El {
    row().key("compact-composer-actions").h(ACTION_HEIGHT).gap(2.0)
        .child(keys.size(ACTION_HEIGHT, ACTION_HEIGHT).px(0.0))
        .child(send.size(ACTION_HEIGHT, ACTION_HEIGHT).px(0.0))
}

pub(super) fn send_icon(return_key: bool) -> El {
    let ink = color(theme::CANVAS);
    let stroke = rune::LineCap::Round;
    let shape = if return_key {
        rune::Shape::new()
            .line([14.0, 4.0], [14.0, 10.0], 1.8, stroke, ink)
            .line([14.0, 10.0], [4.0, 10.0], 1.8, stroke, ink)
            .line([4.0, 10.0], [8.0, 6.0], 1.8, stroke, ink)
            .line([4.0, 10.0], [8.0, 14.0], 1.8, stroke, ink)
    } else {
        rune::Shape::new()
            .line([9.0, 3.5], [9.0, 14.5], 1.8, stroke, ink)
            .line([4.5, 8.0], [9.0, 3.5], 1.8, stroke, ink)
            .line([9.0, 3.5], [13.5, 8.0], 1.8, stroke, ink)
    };
    let size = 18.0;
    let inset = (ACTION_HEIGHT - size) / 2.0;
    rune::canvas(shape)
        .key("draft-sheet-send-icon")
        .pin(Some(inset), Some(inset), None, None)
        .size(size, size)
        .a11y_hidden()
}
