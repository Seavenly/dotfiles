use rune::{El, Tx};

use super::{FileRail, Layout, ReviewState, diff};
use crate::{
    State,
    command_ui::CommandView,
    pane_resize::{self, Edge, Limits},
};

pub(crate) const DEFAULT_QUEUE_WIDTH: u16 = 320;
const LIMITS: Limits = Limits {
    edge: Edge::Right,
    default: DEFAULT_QUEUE_WIDTH,
    min: 252,
    max: 480,
    content_min: 780,
};

pub(crate) const DEFAULT_COMPANION_HEIGHT: u16 = 200;
const COMPANION: Limits = Limits {
    edge: Edge::Top,
    default: DEFAULT_COMPANION_HEIGHT,
    min: 111,
    max: 500,
    content_min: 230,
};

pub(crate) const DEFAULT_AGENT_WIDTH: u16 = 340;
const AGENT: Limits = Limits {
    edge: Edge::Left,
    default: DEFAULT_AGENT_WIDTH,
    min: 280,
    max: 570,
    content_min: 520,
};
const MIN_SIDE_WORKSPACE: u16 = 850;
pub(super) const FILE_RAIL_DIVIDER: &str = "resize-review-files";
const FILE_RAIL_MIN: u16 = 158;
const FILE_RAIL_AUTO_MAX: u16 = 234;
const FILE_RAIL_MAX: u16 = 420;

fn file_rail_limits(r: &ReviewState, width: f32) -> Limits {
    let content_min = if r.display.file_rail() == FileRail::Auto {
        diff::minimum_reading_width(r.display.layout == Layout::Split) as u16
    } else {
        448
    };
    Limits {
        edge: Edge::Right,
        default: ((width * 0.27).round() as u16).clamp(FILE_RAIL_MIN, FILE_RAIL_AUTO_MAX),
        min: FILE_RAIL_MIN,
        max: FILE_RAIL_MAX,
        content_min,
    }
}

pub(super) fn file_rail_width(r: &ReviewState) -> f32 {
    let limits = file_rail_limits(r, r.patch_width());
    let saved = r.display.file_rail_width.unwrap_or(limits.default);
    r.file_rail_size.size(saved, limits)
}

pub(super) fn code_column_width(r: &ReviewState, width: f32, show_files: bool) -> f32 {
    if !show_files {
        return width;
    }
    // Use the committed size to keep automatic layout stable while dragging.
    let limits = file_rail_limits(r, width);
    let saved = r.display.file_rail_width.unwrap_or(limits.default);
    let rail = limits.clamp(f32::from(saved), width.round() as u16);
    (width - f32::from(rail + pane_resize::DIVIDER_THICKNESS)).max(0.0)
}

fn save_file_rail_width(s: &mut State, width: u16, default: u16, tx: &mut Tx) {
    let preference = (width != default).then_some(width);
    if s.review.display.file_rail_width != preference {
        s.review.display.file_rail_width = preference;
        CommandView::save_patch_display(s);
    }
    s.review.reveal(tx);
    tx.instant();
}

pub(super) fn file_rail_handle() -> El {
    pane_resize::handle(FILE_RAIL_DIVIDER, "Resize changed files", Edge::Right)
        .on_drag(|s: &mut State, gesture, tx| {
            let limits = file_rail_limits(&s.review, s.review.patch_width());
            let saved = s.review.display.file_rail_width.unwrap_or(limits.default);
            if let Some(width) = s.review.file_rail_size.drag(saved, limits, gesture, tx) {
                save_file_rail_width(s, width, limits.default, tx);
            }
        })
        .on_key(|s: &mut State, event, tx| {
            let limits = file_rail_limits(&s.review, s.review.patch_width());
            let saved = s.review.display.file_rail_width.unwrap_or(limits.default);
            let Some(width) = s.review.file_rail_size.keyboard(saved, limits, event) else {
                return false;
            };
            save_file_rail_width(s, width, limits.default, tx);
            true
        })
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentPlacement {
    #[default]
    Auto,
    Beside,
    Below,
}

pub(crate) const DEFAULT_TUICR_WIDTH: u16 = 520;
const TUICR: Limits = Limits {
    edge: Edge::Right,
    default: DEFAULT_TUICR_WIDTH,
    min: 265,
    max: 880,
    content_min: 280,
};

pub(super) fn width(s: &State) -> f32 {
    s.review
        .queue_size
        .size(s.command.review_queue_width(), queue_limits(&s.review))
}

fn queue_limits(r: &ReviewState) -> Limits {
    let Some(viewport) = r.queue_size.viewport() else {
        return LIMITS;
    };
    // When both minimums cannot fit, leave most of the window to the active file.
    let compact_width = (f32::from(viewport) * 0.38).round() as u16;
    if compact_width < LIMITS.min {
        Limits {
            min: compact_width,
            ..LIMITS
        }
    } else {
        LIMITS
    }
}

pub(super) fn handle() -> El {
    pane_resize::gutter("resize-review-queue", "Resize Review queue", LIMITS.edge)
        .on_drag(|s: &mut State, gesture, tx| {
            let saved = s.command.review_queue_width();
            let limits = queue_limits(&s.review);
            if let Some(width) = s.review.queue_size.drag(saved, limits, gesture, tx)
                && (width == limits.default || f32::from(width) != gesture.data)
            {
                CommandView::save_review_queue_width(s, width);
            }
        })
        .on_key(|s: &mut State, event, tx| {
            let saved = s.command.review_queue_width();
            let limits = queue_limits(&s.review);
            let Some(width) = s.review.queue_size.keyboard(saved, limits, event) else {
                return false;
            };
            if event.key == rune::Key::Home
                || f32::from(width) != s.review.queue_size.size(saved, limits)
            {
                CommandView::save_review_queue_width(s, width);
            }
            tx.instant();
            true
        })
}

pub(super) fn companion_height(s: &State) -> f32 {
    s.review
        .companion_size
        .size(s.command.review_companion_height(), companion_limits(s))
}

fn companion_limits(s: &State) -> Limits {
    if s.review.compact_patch {
        Limits {
            min: 100,
            content_min: 309,
            ..COMPANION
        }
    } else {
        COMPANION
    }
}

pub(super) fn companion_handle() -> El {
    pane_resize::handle(
        "resize-review-companion",
        "Resize agent and questions",
        COMPANION.edge,
    )
    .on_drag(|s: &mut State, gesture, tx| {
        let saved = s.command.review_companion_height();
        let limits = companion_limits(s);
        if let Some(height) = s.review.companion_size.drag(saved, limits, gesture, tx) {
            CommandView::save_review_companion_height(s, height);
            s.review.reveal(tx);
        }
    })
    .on_key(|s: &mut State, event, tx| {
        let saved = s.command.review_companion_height();
        let limits = companion_limits(s);
        let Some(height) = s.review.companion_size.keyboard(saved, limits, event) else {
            return false;
        };
        CommandView::save_review_companion_height(s, height);
        s.review.reveal(tx);
        tx.instant();
        true
    })
}

pub(super) fn agent_beside_patch(s: &State) -> bool {
    let r = &s.review;
    let width = r.agent_split.viewport().unwrap_or_default();
    match s.command.review_agent_placement() {
        AgentPlacement::Auto => {
            // The divider stays mounted during a drag. Reflow after the user commits its width.
            let agent = r
                .agent_split
                .saved_size(s.command.review_agent_width(), AGENT);
            let width = f32::from(width);
            let patch = (width - agent - f32::from(pane_resize::DIVIDER_THICKNESS)).max(0.0);
            // If the full patch has room for its file rail, keep that rail when choosing placement.
            code_column_width(r, patch, r.show_file_rail_at(width))
                >= diff::minimum_reading_width(r.display.layout == Layout::Split)
        }
        AgentPlacement::Beside => width >= MIN_SIDE_WORKSPACE,
        AgentPlacement::Below => false,
    }
}

pub(super) fn set_agent_placement(s: &mut State, placement: AgentPlacement, tx: &mut Tx) {
    if s.command.review_agent_placement() == placement {
        return;
    }
    let top = s.review.top_patch_line();
    CommandView::set_review_agent_placement(s, placement);
    s.review.agent_split.cancel();
    s.review.companion_size.cancel();
    s.review.keep_patch_position(top, tx);
}

pub(super) fn agent_width(s: &State) -> f32 {
    s.review
        .agent_split
        .size(s.command.review_agent_width(), AGENT)
}

pub(super) fn agent_handle() -> El {
    pane_resize::handle(
        "resize-review-native-agent",
        "Resize linked agent beside patch",
        AGENT.edge,
    )
    .on_drag(|s: &mut State, gesture, tx| {
        let saved = s.command.review_agent_width();
        if let Some(width) = s.review.agent_split.drag(saved, AGENT, gesture, tx) {
            CommandView::save_review_agent_width(s, width);
            s.review.reveal(tx);
        }
    })
    .on_key(|s: &mut State, event, tx| {
        let saved = s.command.review_agent_width();
        let Some(width) = s.review.agent_split.keyboard(saved, AGENT, event) else {
            return false;
        };
        CommandView::save_review_agent_width(s, width);
        s.review.reveal(tx);
        tx.instant();
        true
    })
}

pub(super) fn tuicr_width(s: &State) -> f32 {
    s.review
        .tuicr_split
        .size(s.command.review_tuicr_width(), TUICR)
}

pub(super) fn tuicr_handle() -> El {
    pane_resize::handle(
        "resize-review-tuicr",
        "Resize tuicr and linked agent",
        TUICR.edge,
    )
    .on_drag(|s: &mut State, gesture, tx| {
        let saved = s.command.review_tuicr_width();
        if let Some(width) = s.review.tuicr_split.drag(saved, TUICR, gesture, tx) {
            CommandView::save_review_tuicr_width(s, width);
        }
    })
    .on_key(|s: &mut State, event, tx| {
        let saved = s.command.review_tuicr_width();
        let Some(width) = s.review.tuicr_split.keyboard(saved, TUICR, event) else {
            return false;
        };
        CommandView::save_review_tuicr_width(s, width);
        tx.instant();
        true
    })
}
