use rune::{Curve, Easing, El, ScrollSpec, TextEdit, TextStyle, col, row};

use super::{color, font};
use crate::{State, theme};

const LINE_HEIGHT: f32 = 21.0;
const ACTION_HEIGHT: f32 = 44.0;
pub(super) const KEYS_WIDTH: f32 = 52.0;
pub(super) const SEND_WIDTH: f32 = 58.0;
const ACTION_WIDTH: f32 = KEYS_WIDTH + SEND_WIDTH + 4.0;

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
    field: El,
    handle: Option<El>,
    keys: El,
    send: El,
) -> El {
    // Leave room for Command's header and a line of terminal output above the sheet.
    let height = (available_height - 65.0).clamp(104.0, 470.0);
    let handle_height = if available_height < 220.0 { 34.0 } else { 44.0 };
    let body_height = height - handle_height - 4.0;
    let clearance = footer_clearance(draft, s.draft_sheet_width);
    col()
        .key("compact-composer")
        .w_full()
        .h(height)
        .px(6.0)
        .radius(12.0)
        .fill(color(theme::CHROME))
        .children(handle.map(|handle| handle.w_full().h(handle_height)))
        .child(
            col()
                .key("draft-sheet-body")
                .w_full()
                .h(body_height)
                .radius(8.0)
                .fill(color(theme::FIELD))
                .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
                    if (s.draft_sheet_width - width).abs() < 0.25 {
                        tx.live_only();
                    } else {
                        s.draft_sheet_width = width;
                    }
                })
                .child(
                    col()
                        .key("compact-terminal-input-viewport")
                        .w_full()
                        .h((body_height - clearance).max(1.0))
                        .scroll(ScrollSpec { stick_bottom: false })
                        .scroll_margin(4.0)
                        .clip_rounded(8.0)
                        .instant_changes()
                        .child(field),
                )
                .child(
                    row()
                        .key("compact-composer-actions")
                        .pin(None, None, Some(3.0), Some(0.0))
                        .gap(4.0)
                        .h(ACTION_HEIGHT)
                        .child(keys.w(KEYS_WIDTH).px(4.0))
                        .child(send.w(SEND_WIDTH)),
                ),
        )
}
