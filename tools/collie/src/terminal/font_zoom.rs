//! Preview terminal type locally during a pinch. Refit Rex when the gesture ends.
use super::routes::visible_target;
use super::{CellSize, MAX_FONT_SIZE, MIN_FONT_SIZE, PADDING, PREVIEW_PADDING, Surface};
use crate::{State, command_ui, review_ui};
use collie::backend::Target;
use rune::{GesturePhase, MagnifyEvent, Tx};

pub(crate) struct Pinch {
    surface: Surface,
    target: Target,
    connection: u64,
    selection: u64,
    saved: u8,
    points: f32,
}

impl Pinch {
    fn current(&self, s: &State) -> bool {
        self.connection == s.snapshot.connection_epoch
            && self.selection == s.selection_request
            && self.saved == s.command.terminal_font_size()
            && visible_target(s, self.surface) == Some(&self.target)
    }

    fn size(&self) -> u8 {
        self.points
            .round()
            .clamp(f32::from(MIN_FONT_SIZE), f32::from(MAX_FONT_SIZE)) as u8
    }
}

pub(super) fn size(s: &State, surface: Surface) -> u8 {
    s.terminal_font_pinch
        .as_ref()
        .filter(|pinch| pinch.surface == surface && pinch.current(s))
        .map_or_else(|| s.command.terminal_font_size(), Pinch::size)
}

pub(crate) fn cancel_hidden(s: &mut State) -> bool {
    if s.terminal_font_pinch
        .as_ref()
        .is_some_and(|pinch| !pinch.current(s))
    {
        s.terminal_font_pinch = None;
        return true;
    }
    false
}

pub(super) fn magnify(s: &mut State, surface: Surface, event: MagnifyEvent, tx: &mut Tx) -> bool {
    if event.wheel || s.terminal_touch_selection.is_some() {
        return false;
    }
    let previous = size(s, surface);
    match event.phase {
        GesturePhase::Began => {
            let Some(target) = visible_target(s, surface).cloned() else {
                return false;
            };
            let saved = s.command.terminal_font_size();
            s.terminal_font_pinch = Some(Pinch {
                surface,
                target,
                connection: s.snapshot.connection_epoch,
                selection: s.selection_request,
                saved,
                points: f32::from(saved),
            });
        }
        GesturePhase::Moved => {
            if !event.delta.is_finite() || event.delta <= -1.0 {
                tx.live_only();
                return true;
            }
            if !s
                .terminal_font_pinch
                .as_ref()
                .is_some_and(|pinch| pinch.surface == surface && pinch.current(s))
            {
                return false;
            }
            if let Some(pinch) = s.terminal_font_pinch.as_mut() {
                pinch.points = (pinch.points * (1.0 + event.delta)).clamp(0.5, 128.0);
            }
        }
        GesturePhase::Ended => {
            if !s
                .terminal_font_pinch
                .as_ref()
                .is_some_and(|pinch| pinch.surface == surface)
            {
                return false;
            }
            if let Some(pinch) = s.terminal_font_pinch.take()
                && pinch.current(s)
                && pinch.size() != pinch.saved
            {
                apply(s, pinch.size(), tx);
                return true;
            }
        }
    }
    if previous == size(s, surface) {
        tx.live_only();
    } else {
        tx.instant();
    }
    true
}

pub(super) fn apply(s: &mut State, requested: u8, tx: &mut Tx) {
    s.terminal_font_pinch = None;
    command_ui::CommandView::save_terminal_font_size(s, requested);
    s.scroll_points = 0.0;
    let cells = CellSize::for_font(requested);
    if s.review.open {
        if let Some(route) = s.review_agent_route().cloned() {
            let key = review_ui::agent::input_key(&route);
            tx.read_layout(key, move |s: &mut State, bounds, tx| {
                if let Some([_, _, w, h]) = bounds
                    && s.review_agent_route() == Some(&route)
                    && s.command.terminal_font_size() == requested
                {
                    s.fit_review_agent(cells.fit(w, h, PREVIEW_PADDING), tx);
                }
            });
        }
        if let Some(target) = s.review_tuicr_target() {
            tx.read_layout(review_ui::TUICR_INPUT, move |s: &mut State, bounds, tx| {
                if let Some([_, _, w, h]) = bounds
                    && s.review_tuicr_target().as_ref() == Some(&target)
                    && s.command.terminal_font_size() == requested
                {
                    s.fit_tuicr(cells.fit(w, h, PREVIEW_PADDING), tx);
                }
            });
        }
    } else {
        if let Some((w, h)) = s.terminal_bounds {
            s.terminal_size = cells.fit(w, h, PADDING);
            s.fit_terminal(tx);
        }
        super::reveal_cursor(s, tx);
    }
    command_ui::navigation::set_feedback(s, format!("Terminal text {requested} pt"), tx);
}
