use crate::{
    State,
    ui::{color, font},
};
use collie::{
    backend::Target,
    terminal_screen::{TerminalFrame, WheelBehavior},
    worker::{
        Command, Connection, InputRequirement, PassiveTerminal, TerminalInput, ViewportChange,
    },
};
use ghostty_vt::style::RgbColor;
use rune::{Color, El, Key, KeyEvent, TextStyle, Tx, WheelEvent, col, el, grid, text};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::HashMap};
use tokio::sync::oneshot;

pub(crate) mod clipboard_image;
pub(crate) mod composer;
mod context_menu;
pub(crate) mod cursor;
pub(crate) mod font_zoom;
pub(crate) mod file_upload;
mod grid_rows;
mod palette;
pub(crate) mod ime;
pub(crate) mod link_hover;
pub(crate) mod links;
mod routes;
mod scrollbar;
pub(crate) mod search;
pub(crate) mod selection;
pub(crate) mod touch_scroll;
use grid_rows::RowCache;
pub(crate) use routes::ReviewVisit;
use routes::Surface;
pub(crate) use selection::{CopyRequest, DragVisit, poll_copy};
use selection::{command_drag as selection_drag, copy_command as copy_selection};

#[derive(Default)]
pub(super) struct Grids {
    command: RowCache,
    agent: RowCache,
    tuicr: RowCache,
    companion: RowCache,
    panes: RefCell<HashMap<Target, RowCache>>,
}

pub const CELL_H: f32 = 19.0;
pub(crate) const DEFAULT_FONT_SIZE: u8 = 13;
pub(crate) const MIN_FONT_SIZE: u8 = 9;
pub(crate) const MAX_FONT_SIZE: u8 = 24;
const PADDING: f32 = 14.0;
const PREVIEW_PADDING: f32 = 8.0;
const CURSOR_ANCHOR: &str = "terminal-live-cursor";
const REVIEW_AGENT_GRID: &str = "review-agent-grid";
const REVIEW_AGENT_CARET: &str = "review-agent-caret";

#[derive(Clone, Copy)]
pub(super) struct CellSize {
    width: f32,
    height: f32,
}

impl CellSize {
    fn for_font(size: u8) -> Self {
        Self {
            width: rune::text::measure("M", &[], style(size), None).0.max(1.0),
            height: height_for_font(size),
        }
    }

    fn fit(self, width: f32, height: f32, padding: f32) -> (u16, u16) {
        self.fit_content(width - 2.0 * padding, height - 2.0 * padding)
    }

    fn fit_content(self, width: f32, height: f32) -> (u16, u16) {
        let cols = (width / self.width)
            .floor()
            .clamp(20.0, 500.0) as u16;
        let rows = (height / self.height)
            .floor()
            .clamp(4.0, 250.0) as u16;
        (cols, rows)
    }
}

fn height_for_font(size: u8) -> f32 {
    (CELL_H * f32::from(size) / f32::from(DEFAULT_FONT_SIZE)).round()
}

pub(crate) fn style(size: u8) -> TextStyle {
    font(f32::from(size), 400.0)
        .mono()
        .lh(height_for_font(size))
}

pub(crate) fn cell_height(s: &State) -> f32 {
    height_for_font(s.command.terminal_font_size())
}

pub(crate) fn width_for_columns(size: u8, columns: u16) -> u16 {
    (f32::from(columns) * CellSize::for_font(size).width + 2.0 * PADDING).ceil() as u16
}

fn preview_row_count(height: f32, row_height: f32) -> usize {
    if height <= 0.0 {
        6
    } else {
        ((height - 2.0 * PREVIEW_PADDING) / row_height)
            .floor()
            .clamp(1.0, 250.0) as usize
    }
}

pub(crate) fn preview_rows(s: &State, height: f32) -> usize {
    preview_row_count(height, cell_height(s))
}

pub(crate) fn measure_preview(height: &mut f32, measured: f32, row_height: f32, tx: &mut Tx) {
    let previous_rows = preview_row_count(*height, row_height);
    *height = measured;
    if preview_row_count(measured, row_height) == previous_rows {
        tx.live_only();
    } else {
        tx.instant();
    }
}

pub(crate) fn font_delta(event: &KeyEvent, tx: &Tx) -> Option<i16> {
    let key = ['+', '=', '-', '0']
        .into_iter()
        .find(|&key| event.is_command(key) || tx.key_base() == Some(key))?;
    Some(match key {
        '-' => -1,
        '0' => 0,
        _ => 1,
    })
}

pub(crate) fn font_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(delta) = font_delta(event, tx) else {
        return false;
    };
    #[cfg(collie_webview)]
    if s.html.open() {
        return false;
    }
    let current = s.command.terminal_font_size();
    let requested = if delta == 0 {
        DEFAULT_FONT_SIZE
    } else {
        (i16::from(current) + delta).clamp(i16::from(MIN_FONT_SIZE), i16::from(MAX_FONT_SIZE)) as u8
    };
    if requested != current && !tx.key_repeat() {
        font_zoom::apply_from_keyboard(s, requested, tx);
    }
    true
}

#[derive(Clone, PartialEq, Eq)]
struct TerminalVisit {
    target: Target,
    epoch: u64,
    selection: u64,
}

impl TerminalVisit {
    fn capture(s: &State, target: Target) -> Self {
        Self {
            target,
            epoch: s.snapshot.connection_epoch,
            selection: s.selection_request,
        }
    }

    fn current(&self, s: &State) -> bool {
        self.epoch == s.snapshot.connection_epoch
            && self.selection == s.selection_request
            && s.snapshot.selected.as_ref() == Some(&self.target)
            && can_input(s)
    }
}

fn terminal_color(c: RgbColor) -> Color {
    let linear = |value: u8| rune::color::srgb_decode(f32::from(value) / 255.0);
    Color {
        r: linear(c.r),
        g: linear(c.g),
        b: linear(c.b),
        a: 1.0,
    }
}

pub(super) fn shared_grid_needs_fit(s: &State) -> bool {
    s.snapshot.terminal_owned_elsewhere
        && s.snapshot.frame.as_ref().is_some_and(|frame| {
            s.snapshot.selected.as_ref() == Some(&frame.target)
                && frame.columns.abs_diff(s.terminal_size.0) > 2
        })
}

pub fn view(s: &State, short_landscape: bool, tight: bool) -> El {
    let padding = if tight {
        1.0
    } else if short_landscape {
        6.0
    } else {
        PADDING
    };
    let size = font_zoom::size(s, Surface::Command);
    let cells = CellSize::for_font(size);
    let mut surface = col()
        .key("terminal")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .min_w(0.0)
        .fill(s.snapshot.frame.as_ref().map_or_else(
            || color(crate::theme::PANEL),
            |frame| palette::background(frame),
        ))
        .padding(padding)
        .focusable(true)
        .role("terminal")
        .label("Rex terminal")
        .on_press_tx(focus)
        .on_secondary_press(|s, press, tx| context_menu::open(s, press, None, tx))
        .on_key(key)
        .on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
            let content = (w - 2.0 * padding, h - 2.0 * padding);
            let cells = CellSize::for_font(s.command.terminal_font_size());
            // A keyboard or dialog can briefly leave the pane too small to draw a cell.
            if content.0 < cells.width || content.1 < cells.height {
                tx.live_only();
                return;
            }
            let needed_fit = shared_grid_needs_fit(s);
            s.terminal_content_bounds = Some(content);
            s.terminal_size = cells.fit_content(content.0, content.1);
            let focused_fit = cfg!(target_os = "android") && s.fit_on_focus(tx);
            let resized = s.fit_terminal(tx);
            if !focused_fit && !resized && needed_fit == shared_grid_needs_fit(s) {
                tx.live_only();
            }
            reveal_cursor(s, tx);
        });
    if s.today.open {
        surface = surface.focus_return("terminal");
    }
    // Keep the route to diagnostics in place while automatic retries cycle
    // between Connecting and Offline. Long transport errors belong in the
    // scrollable dialog, where they are selectable and can be copied.
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        use crate::ui::{button, controls::Feedback, type_scale};
        let (title, feedback) = if !crate::connection_ui::active_enabled(s) {
            ("Disconnected", Feedback::Empty)
        } else if crate::connection_ui::reconnecting(s) {
            ("Reconnecting to Rex…", Feedback::Loading)
        } else if matches!(s.snapshot.connection, Connection::Offline(_)) {
            ("Connection unavailable", Feedback::Error)
        } else {
            ("Connecting to Rex…", Feedback::Loading)
        };
        let button_title = "Servers";
        surface = surface.clip_rounded(0.).child(
            col()
                .key("terminal-connection-error")
                .w_full()
                .min_h(0.)
                .grow(1.)
                .center()
                .gap(10.)
                .child(
                    rune::row().gap(7.).items_center().role("status").label(title)
                        .child(feedback.mark())
                        .child(text(title).a11y_hidden().font(type_scale::section())
                            .color(color(crate::theme::TEXT)).min_w(0.).wrap()),
                )
                .child(
                    button("terminal-connection-details", button_title, |s, tx| {
                        if !matches!(s.snapshot.connection, Connection::Online(_)) {
                            crate::connection_ui::open(s, tx);
                        }
                    })
                    .press_on_return()
                    .focus_ring(1., 0., color(crate::theme::LINK))
                    .h(if s.compact_layout || cfg!(target_os = "android") { 44. } else { 32. }),
                ),
        );
    } else if let Some(frame) = &s.snapshot.frame {
        surface =
            surface.on_magnify(|s, event, tx| font_zoom::magnify(s, Surface::Command, event, tx));
        let highlight = search::highlight(s);
        let painted_cursor = cursor::visible(s, Surface::Command, frame.cursor);
        let mut content = grid(
            frame.columns,
            cells.width,
            cells.height,
            s.grids.command.rows(frame, painted_cursor, highlight, size),
        )
        .key("terminal-grid")
        .w_full()
        .h_full();
        let active_visit = TerminalVisit::capture(s, frame.target.clone());
        let touch_visit = routes::RoutedTerminal::Main(active_visit.clone());
        let selecting = selection::touch_active(s, &touch_visit);
        #[cfg(collie_webview)]
        let press_target = routes::RoutedTerminal::Main(active_visit.clone());
        let mut canvas = col()
            .w(frame.columns as f32 * cells.width)
            .h(frame.height() as f32 * cells.height)
            .on_press_tx(move |s, tx| {
                #[cfg(collie_webview)]
                if !selection::touch_active(s, &press_target)
                    && link_hover::open_touch_link(s, &press_target, cells, 0, tx)
                {
                    return;
                }
                focus(s, tx);
            })
            .on_any_press(|s: &mut State, _, _, _| s.touch_scroll.stop_coasting())
            .on_secondary_press_local({
                let frame = frame.clone();
                move |s: &mut State, event, tx| {
                    let x = (event.x / cells.width).floor() as u16;
                    let y = (event.y / cells.height).floor() as usize;
                    let link = (s.snapshot.selected.as_ref() == Some(&frame.target))
                        .then(|| frame.web_link_at(x, y))
                        .flatten()
                        .map(std::borrow::Cow::into_owned);
                    context_menu::open(s, event.window(), link, tx);
                }
            })
            .on_drag(move |s: &mut State, event, tx| {
                if event.touch() {
                    if !selection::touch_drag(s, &touch_visit, event, tx, cells, 0)
                        && touch_visit.current(s)
                    {
                        let routes::RoutedTerminal::Main(visit) = &touch_visit else { return };
                        touch_scroll::drag(s, visit, event, tx, cells);
                    }
                } else {
                    selection_drag(s, event, tx, cells);
                }
            })
            .on_wheel(move |s: &mut State, event, tx| wheel(s, event, tx, cells));
        canvas = if selecting {
            canvas.touch_drags_at_once()
        } else {
            canvas.touch_drag_axis(false)
        };
        canvas = link_hover::bind(s, routes::RoutedTerminal::Main(active_visit), cells, canvas);
        if let Some(caret) = frame.cursor {
            content = content.grid_caret(caret.x, caret.y);
            canvas = canvas.child(ime::cursor(
                s,
                Surface::Command,
                el().key(CURSOR_ANCHOR)
                    .absolute(
                        f32::from(caret.x) * cells.width,
                        f32::from(caret.y) * cells.height,
                    )
                    .size(cells.width, cells.height),
            ));
        }
        let caret_overlay = painted_cursor.and_then(|caret| cursor::styled(caret, cells, 0));
        if let Some(found) = highlight {
            canvas = canvas.child(search::anchor(
                found,
                cells,
                frame.columns,
                s.terminal_size.0,
            ));
        }
        let marked = frame.cursor.and_then(|caret| {
            let x = f32::from(caret.x) * cells.width;
            ime::marked(s, Surface::Command, size).map(|text| {
                text.absolute(x, f32::from(caret.y) * cells.height)
                    .max_w((f32::from(frame.columns) * cells.width - x).max(cells.width))
            })
        });
        let (before, after) = s.grids.command.scroll_buffer(&frame.scroll_buffer, size);
        let edge = |rows: Vec<std::rc::Rc<rune::GridRow>>, above| {
            (!rows.is_empty()).then(|| {
                let height = rows.len() as f32 * cells.height;
                let y = if above { -height } else { f32::from(frame.height()) * cells.height };
                grid(frame.columns, cells.width, cells.height, rows)
                    .a11y_hidden()
                    .absolute(0.0, y)
                    .size(frame.columns as f32 * cells.width, height)
            })
        };
        surface = surface
            .child(
                col()
                    .key("terminal-viewport")
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .min_w(0.0)
                    .scroll_xy()
                    .on_wheel(move |s: &mut State, event, tx| wheel(s, event, tx, cells))
                    .child(
                        canvas.child(
                            col()
                                .w_full()
                                .h_full()
                                .live_offset(&s.touch_scroll.offset)
                                .child(content)
                                .children(edge(before, true))
                                .children(edge(after, false))
                                .children(caret_overlay)
                                .children(marked),
                        ),
                    ),
            )
            .children(
                frame
                    .cursor
                    .is_none()
                    .then(|| ime::hidden_cursor(s, Surface::Command, size, cells, padding))
                    .flatten(),
            )
            .children(frame.scrollback.map(|history| {
                let visit = TerminalVisit::capture(s, frame.target.clone());
                scrollbar::view(
                    routes::RoutedTerminal::Main(visit),
                    history,
                    padding,
                    palette::background(frame),
                )
            }));
    } else if let Some(error) = &s.snapshot.terminal_error {
        surface = surface
            .child(
                text("Terminal preview disconnected")
                    .font(crate::ui::font(16.0, 600.0))
                    .color(color(crate::theme::TEXT)),
            )
            .child(
                text(error)
                    .font(crate::ui::font(12.0, 450.0))
                    .color(color(crate::theme::PROSE))
                    .wrap(),
            );
        if let Some(target) = s.snapshot.selected.clone() {
            surface = surface.child(rune::row().child(crate::ui::primary_button(
                "retry-terminal-preview",
                "Retry preview",
                move |s, tx| s.select(target.clone(), tx),
            )));
        }
    } else if s.snapshot.selected.is_none() {
        surface = surface.children(empty_content(s));
    }
    surface.children(font_zoom::confirmation(s, Surface::Command))
}

pub(crate) const EMPTY_WORKSPACE_ACTION: &str = "terminal-empty-action";

pub(crate) fn shows_empty_workspace_action(s: &State) -> bool {
    !s.today.open
        && !s.hq_expected()
        && s.snapshot.selected.is_none()
        && s.snapshot.catalog_loaded
        && !s
            .snapshot
            .sessions
            .iter()
            .flat_map(|space| &space.blocks)
            .any(|block| block.terminal())
        && s.snapshot.cached_sessions.is_none()
        && s.snapshot.catalog_error.is_none()
        && matches!(s.snapshot.connection, Connection::Online(_))
}

fn empty_content(s: &State) -> Option<El> {
    let starting = shows_empty_workspace_action(s);
    let existing = s
        .snapshot
        .sessions
        .first()
        .filter(|_| s.snapshot.sessions.len() == 1);
    let title = match s.snapshot.connection {
        Connection::Offline(_) | Connection::Connecting => return None,
        Connection::Online(_) if s.snapshot.catalog_error.is_some() => "Waiting for spaces…",
        Connection::Online(_) if !s.snapshot.catalog_loaded => "Loading spaces…",
        Connection::Online(_) if starting || s.snapshot.sessions.is_empty() => "No open terminals",
        Connection::Online(_) => "Choose a terminal",
    };
    Some(
        col()
            .key("terminal-empty")
            .w_full()
            .grow(1.0)
            .center()
            .gap(10.0)
            .child(
                text(title)
                    .font(crate::ui::font(14.0, 520.0))
                    .color(color(crate::theme::MUTED))
                    .role("status"),
            )
            .children(starting.then(|| {
                let pending = s.pending_shell.is_some();
                let title = match (existing.is_some(), pending) {
                    (true, false) => "Open shell",
                    (true, true) => "Opening shell…",
                    (false, false) => "New space",
                    (false, true) => "Opening space…",
                };
                let (target, help) = if let Some(space) = existing {
                    (
                        Some(space.session_id.clone()),
                        format!("Open a shell in {}", space.label),
                    )
                } else {
                    (None, "Create a Rex space with a shell".into())
                };
                crate::ui::primary_button(EMPTY_WORKSPACE_ACTION, title, move |s, _| {
                    if let Some(session) = &target {
                        s.new_terminal(session);
                    } else {
                        s.new_space();
                    }
                })
                .w(125.0)
                .help(help)
            })),
    )
}

fn focus(s: &mut State, tx: &mut Tx) {
    crate::command_ui::leader::cancel(s);
    crate::command_ui::terminal_tools::reset(s);
    tx.focus("terminal", false);
    cursor::restart(s, tx);
    if let Some(target) = input_target(s) {
        s.request_terminal_size(&target);
        s.ack_agent_activity(&target);
    } else {
        prepare_input(s);
    }
}

pub(super) fn reveal_cursor(s: &State, tx: &mut Tx) {
    if s.follow_terminal_cursor
        && let Some(frame) = &s.snapshot.frame
        && frame.cursor.is_some()
        && (frame.columns > s.terminal_size.0 || frame.height() > s.terminal_size.1)
    {
        tx.scroll_into_view(CURSOR_ANCHOR);
    }
}

fn follow_cursor(s: &mut State, tx: &mut Tx) -> bool {
    s.touch_scroll.reset();
    s.follow_terminal_cursor = true;
    let revealed = cursor::restart(s, tx);
    reveal_cursor(s, tx);
    revealed
}

pub(crate) fn jump_live(s: &mut State, tx: &mut Tx) {
    if let Some(target) = input_target(s) {
        let visit = routes::RoutedTerminal::Main(TerminalVisit::capture(s, target));
        jump_to_live(s, tx, &visit);
    }
}

fn jump_to_live(s: &mut State, tx: &mut Tx, visit: &routes::RoutedTerminal) {
    if !visit.current(s) || !s.send(visit.viewport(s, ViewportChange::Live)) {
        return;
    }
    s.wheel_visit.0 = None;
    tx.focus(visit.focus(), false);
    match visit.preview() {
        None => {
            s.scroll_points = 0.0;
            follow_cursor(s, tx);
        }
        Some(ReviewTerminal::Agent) => {
            s.review.agent_scroll_points = 0.0;
            follow_review_agent(s, tx);
        }
        Some(ReviewTerminal::Tuicr) => s.review.tuicr_scroll_points = 0.0,
    }
}

fn viewport_command(s: &State, target: Target, change: ViewportChange) -> Command {
    Command::TerminalViewport {
        target,
        connection: s.snapshot.connection_epoch,
        selection: s.snapshot.selection_ack,
        change,
    }
}

#[derive(Default)]
pub(super) struct WheelVisit(Option<WheelOrigin>);

enum WheelOrigin {
    Active(routes::RoutedTerminal),
    Passive(PassiveVisit),
}

#[derive(Clone)]
struct PassiveVisit {
    surface: PassiveTerminal,
    target: Target,
    connection: u64,
    selection: u64,
}

impl PassiveVisit {
    fn capture(s: &State, surface: PassiveTerminal, target: Target) -> Self {
        Self {
            surface,
            target,
            connection: s.snapshot.connection_epoch,
            selection: s.selection_request,
        }
    }

    fn current(&self, s: &State) -> bool {
        self.connection == s.snapshot.connection_epoch && self.selection == s.selection_request
    }

    fn viewport(self, change: ViewportChange) -> Command {
        Command::PassiveViewport {
            surface: self.surface,
            target: self.target,
            connection: self.connection,
            selection: self.selection,
            change,
        }
    }
}

#[derive(Clone, Copy)]
enum WheelSurface<'a> {
    Active(Option<ReviewTerminal>),
    Passive(PassiveTerminal, &'a Target),
}

fn wheel_visit_matches(s: &mut State, event: WheelEvent, surface: WheelSurface<'_>) -> bool {
    if !event.precise && !event.momentum {
        return true;
    }
    let same_visit = match (&s.wheel_visit.0, surface) {
        (Some(WheelOrigin::Active(visit)), WheelSurface::Active(preview)) => {
            visit.preview() == preview && visit.current(s)
        }
        (Some(WheelOrigin::Passive(visit)), WheelSurface::Passive(surface, target)) => {
            visit.surface == surface && &visit.target == target && visit.current(s)
        }
        _ => false,
    };
    if event.momentum {
        return same_visit;
    }
    if !same_visit {
        s.wheel_visit.0 = match surface {
            WheelSurface::Active(Some(terminal)) => routes::ReviewVisit::capture(s, terminal)
                .map(|visit| WheelOrigin::Active(routes::RoutedTerminal::Review(visit))),
            WheelSurface::Active(None) => s.snapshot.selected.clone().map(|target| {
                WheelOrigin::Active(routes::RoutedTerminal::Main(TerminalVisit::capture(
                    s, target,
                )))
            }),
            WheelSurface::Passive(surface, target) => Some(WheelOrigin::Passive(
                PassiveVisit::capture(s, surface, target.clone()),
            )),
        };
    }
    true
}

pub(crate) fn passive_wheel_matches(
    s: &mut State,
    event: WheelEvent,
    surface: PassiveTerminal,
    target: &Target,
) -> bool {
    wheel_visit_matches(s, event, WheelSurface::Passive(surface, target))
}

pub(crate) fn passive_scroll(
    s: &mut State,
    surface: PassiveTerminal,
    target: Target,
    lines: isize,
) -> bool {
    let command = PassiveVisit::capture(s, surface, target).viewport(ViewportChange::Scroll(lines));
    s.send(command)
}

pub(crate) fn passive_return_live(
    s: &State,
    key: &str,
    surface: PassiveTerminal,
    target: &Target,
) -> El {
    let visit = PassiveVisit::capture(s, surface, target.clone());
    let compact = s.compact_layout;
    let title = if compact { "Live" } else { "Back to live" };
    let action = crate::ui::button(key, title, move |s, tx| {
        if visit.current(s) && s.send(visit.clone().viewport(ViewportChange::Live)) {
            s.wheel_visit.0 = None;
            tx.focus_when_shown("terminal", tx.focus_visible());
        }
    })
    .press_on_return()
    .label("Back to live")
    .focus_ring(1.0, -1.0, crate::ui::color(crate::theme::LINK))
    .help("Show the latest output in this preview");
    if compact { action.min_w(44.0) } else { action }
}

fn wheel_has_delta(event: WheelEvent) -> bool {
    (event.dx.is_finite() && event.dx != 0.0) || (event.dy.is_finite() && event.dy != 0.0)
}

fn touch_delta(event: &mut rune::Drag) -> Option<WheelEvent> {
    if event.phase != rune::Phase::Move {
        return None;
    }
    let delta = event.dy - std::mem::replace(&mut event.data, event.dy);
    (delta.is_finite() && delta != 0.0)
        .then(|| WheelEvent::new(0.0, delta).at(event.x, event.y).touch(true))
}

pub(crate) fn passive_preview_gestures(
    s: &State,
    preview: El,
    frame: &TerminalFrame,
    surface: PassiveTerminal,
    scroll: fn(&mut State, &Target, WheelEvent, &mut Tx) -> bool,
) -> El {
    let wheel_target = frame.target.clone();
    let preview = preview.on_wheel(move |s, event, tx| scroll(s, &wheel_target, event, tx));
    if frame.wheel != WheelBehavior::History {
        return preview;
    }
    let visit = PassiveVisit::capture(s, surface, frame.target.clone());
    preview.touch_drag_axis(false).on_drag(move |s, drag, tx| {
        if drag.touch()
            && visit.current(s)
            && let Some(delta) = touch_delta(drag)
            && scroll(s, &visit.target, delta, tx)
        {
            return;
        }
        tx.live_only();
    })
}

fn wheel(s: &mut State, event: WheelEvent, tx: &mut Tx, cells: CellSize) -> bool {
    let Some(target) = input_target(s) else {
        return false;
    };
    if wheel_has_delta(event) && !wheel_visit_matches(s, event, WheelSurface::Active(None)) {
        tx.live_only();
        return true;
    }
    let Some(frame) = &s.snapshot.frame else {
        return false;
    };
    let pan = event.mods.alt || (!event.mods.shift && event.dx.abs() > event.dy.abs());
    if pan && (frame.columns > s.terminal_size.0 || frame.height() > s.terminal_size.1) {
        s.follow_terminal_cursor = false;
        return false;
    }
    if !event.dy.is_finite() || event.dy == 0.0 {
        return false;
    }
    s.scroll_points -= event.dy;
    let lines = (s.scroll_points / cells.height) as isize;
    if lines == 0 {
        tx.live_only();
        return true;
    }
    s.scroll_points -= lines as f32 * cells.height;
    let behavior = if event.mods.shift {
        WheelBehavior::History
    } else {
        frame.wheel
    };
    let epoch = s.snapshot.connection_epoch;
    let command = match behavior {
        WheelBehavior::History => {
            s.follow_terminal_cursor = false;
            viewport_command(s, target, ViewportChange::Scroll(lines))
        }
        WheelBehavior::Arrows { application_cursor } => Command::Input(
            target,
            TerminalInput::ScrollKeys {
                lines,
                application_cursor,
            },
            epoch,
            InputRequirement::Frame,
        ),
        WheelBehavior::Mouse => {
            let x = (event.x / cells.width).floor().max(0.0) as u16;
            let y = (event.y / cells.height).floor().max(0.0) as u16;
            let cell = (x.min(frame.columns.saturating_sub(1)), y.min(frame.height().saturating_sub(1)));
            if event.touch {
                Command::Input(
                    target,
                    TerminalInput::TouchWheel { cell, lines },
                    epoch,
                    InputRequirement::Selection(s.snapshot.selection_ack),
                )
            } else {
                let wheel = json!({"type":"wheel","payload":{
                    "x": cell.0, "y": cell.1, "delta_x": 0, "delta_y": lines.clamp(-24,24)
                }});
                Command::Input(target, wheel.into(), epoch, InputRequirement::Frame)
            }
        }
    };
    let steady = s.notice.is_empty();
    if s.send(command) && steady {
        tx.live_only();
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReviewTerminal {
    Agent,
    Tuicr,
}

pub(super) fn review_caret_position(
    frame: Option<&Result<TerminalFrame, String>>,
) -> Option<(u16, u16)> {
    frame?.as_ref().ok()?.cursor.map(|caret| (caret.x, caret.y))
}

pub(super) fn reveal_review_caret(s: &State, tx: &mut Tx) {
    if s.review.agent_follow_cursor
        && s.focused_review_agent(tx).is_some()
        && review_caret_position(s.snapshot.review.agent.as_ref()).is_some()
    {
        tx.scroll_into_view(REVIEW_AGENT_CARET);
    }
}

fn follow_review_agent(s: &mut State, tx: &mut Tx) {
    if !s.review.agent_follow_cursor {
        s.review.agent_follow_cursor = true;
        reveal_review_caret(s, tx);
    }
}

fn review_grid_key(terminal: ReviewTerminal) -> &'static str {
    match terminal {
        ReviewTerminal::Agent => REVIEW_AGENT_GRID,
        ReviewTerminal::Tuicr => crate::review_ui::TUICR_INPUT,
    }
}

fn review_grid(s: &State, frame: &TerminalFrame, terminal: ReviewTerminal) -> El {
    let cache = match terminal {
        ReviewTerminal::Agent => &s.grids.agent,
        ReviewTerminal::Tuicr => &s.grids.tuicr,
    };
    preview_window(
        s,
        frame,
        review_grid_key(terminal),
        cache,
        0..frame.rows.len(),
        Some(terminal),
    )
}

pub(crate) fn companion(s: &State, frame: &TerminalFrame, visible_rows: usize) -> El {
    preview_window(
        s,
        frame,
        "companion-output",
        &s.grids.companion,
        visible_window(frame, visible_rows),
        None,
    )
}

pub(crate) fn pane_preview(s: &State, frame: &TerminalFrame, visible_rows: usize, key: &str) -> El {
    let mut panes = s.grids.panes.borrow_mut();
    let cache = panes.entry(frame.target.clone()).or_default();
    preview_window(
        s,
        frame,
        key,
        cache,
        visible_window(frame, visible_rows),
        None,
    )
}

pub(crate) fn retain_preview_panes(s: &State, targets: &[Target]) {
    s.grids
        .panes
        .borrow_mut()
        .retain(|target, _| targets.contains(target));
}

fn visible_window(frame: &TerminalFrame, visible_rows: usize) -> std::ops::Range<usize> {
    let total = frame.rows.len();
    if frame.wheel == WheelBehavior::History {
        let end = frame
            .cursor
            .map_or(total, |caret| (usize::from(caret.y) + 1).min(total));
        let start = end.saturating_sub(visible_rows);
        start..(start + visible_rows).min(total)
    } else {
        0..total
    }
}

fn preview_window(
    s: &State,
    frame: &TerminalFrame,
    key: &str,
    cache: &RowCache,
    window: std::ops::Range<usize>,
    interactive: Option<ReviewTerminal>,
) -> El {
    let size = interactive.map_or_else(
        || s.command.terminal_font_size(),
        |kind| font_zoom::size(s, Surface::Review(kind)),
    );
    let cells = CellSize::for_font(size);
    let highlight = interactive.and_then(|kind| search::preview_highlight(s, kind));
    let match_anchor = highlight.zip(interactive).map(|(found, kind)| {
        let visible_columns = match kind {
            ReviewTerminal::Agent => s.review.agent_size.map_or(frame.columns, |(cols, _)| cols),
            ReviewTerminal::Tuicr => s.review.tuicr_size.0,
        };
        search::anchor(found, cells, frame.columns, visible_columns)
    });
    let cursor = interactive.and(frame.cursor);
    let painted_cursor =
        interactive.and_then(|terminal| cursor::visible(s, Surface::Review(terminal), cursor));
    let mut rows = cache.rows(frame, painted_cursor, highlight, size);
    rows.truncate(window.end);
    rows.drain(..window.start);
    let height = rows.len() as f32 * cells.height;
    let width = frame.columns as f32 * cells.width;
    let caret = cursor.filter(|caret| window.contains(&usize::from(caret.y)));
    let caret_position = caret.map(|caret| {
        (
            f32::from(caret.x) * cells.width,
            (usize::from(caret.y) - window.start) as f32 * cells.height,
            f32::from(caret.width).max(1.0) * cells.width,
        )
    });
    let caret_anchor = interactive
        .zip(caret_position)
        .map(|(terminal, (x, y, width))| {
            ime::cursor(
                s,
                Surface::Review(terminal),
                el().key(match terminal {
                    ReviewTerminal::Agent => REVIEW_AGENT_CARET,
                    ReviewTerminal::Tuicr => "review-tuicr-caret",
                })
                .absolute(x, y)
                .size(width, cells.height),
            )
        });
    let marked = interactive
        .zip(caret_position)
        .and_then(|(terminal, (x, y, _))| {
            ime::marked(s, Surface::Review(terminal), size)
                .map(|text| text.absolute(x, y).max_w((width - x).max(cells.width)))
        });
    let mut viewport = col()
        .key(format!("{key}-viewport"))
        .fill(palette::background(frame))
        .padding(PREVIEW_PADDING)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .scroll_xy();
    let content = col()
        .key(format!("{key}-content"))
        .size(width, height)
        .child(grid(frame.columns, cells.width, cells.height, rows).size(width, height))
        .children(caret_anchor)
        .children(
            painted_cursor
                .filter(|caret| window.contains(&usize::from(caret.y)))
                .and_then(|caret| cursor::styled(caret, cells, window.start)),
        )
        .children(marked)
        .children(match_anchor);
    if let Some(terminal) = interactive {
        // The grid handler sees pointer coordinates even after the viewport pans.
        let mut content = content
            .on_wheel(move |s: &mut State, event, tx| review_wheel(s, terminal, event, tx, 0.0));
        let mut scrollbar = None;
        if let Some(visit) = routes::ReviewVisit::capture(s, terminal) {
            let grid_visit = visit.clone();
            let drag_visit = visit.clone();
            let touch_visit = routes::RoutedTerminal::Review(visit.clone());
            let selecting = selection::touch_active(s, &touch_visit);
            let first_row = window.start;
            scrollbar = frame.scrollback.map(|history| {
                scrollbar::view(
                    routes::RoutedTerminal::Review(visit.clone()),
                    history,
                    PREVIEW_PADDING,
                    palette::background(frame),
                )
            });
            content = link_hover::bind(
                s,
                routes::RoutedTerminal::Review(visit.clone()),
                cells,
                content,
            )
            .on_drag(move |s, event, tx| {
                if event.touch() {
                    if !selection::touch_drag(s, &touch_visit, event, tx, cells, first_row)
                        && drag_visit.current(s)
                        && let Some(delta) = touch_delta(event)
                    {
                        review_wheel(s, terminal, delta, tx, 0.0);
                    }
                } else {
                    selection::review_drag(s, &drag_visit, event, tx, cells);
                }
            })
            .on_secondary_press_local(move |s, event, tx| {
                let x = (event.x / cells.width).floor() as u16;
                let y = (event.y / cells.height).floor() as usize + first_row;
                context_menu::review(s, event.window(), &grid_visit, Some((x, y)), tx);
            });
            content = if selecting {
                content.touch_drags_at_once()
            } else {
                content.touch_drag_axis(false)
            };
            #[cfg(collie_webview)]
            {
                let press_target = routes::RoutedTerminal::Review(visit.clone());
                content = content.on_press_tx(move |s, tx| {
                    if selection::touch_active(s, &press_target)
                        || !link_hover::open_touch_link(s, &press_target, cells, first_row, tx)
                    {
                        tx.live_only();
                    }
                });
            }
            viewport = viewport.on_secondary_press(move |s, press, tx| {
                context_menu::review(s, press, &visit, None, tx);
            });
        }
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .min_w(0.0)
            .child(
                viewport
                    .on_wheel(move |s: &mut State, event, tx| {
                        review_wheel(s, terminal, event, tx, PREVIEW_PADDING)
                    })
                    .child(content),
            )
            .children(scrollbar)
            .children(
                caret
                    .is_none()
                    .then(|| {
                        ime::hidden_cursor(
                            s,
                            Surface::Review(terminal),
                            size,
                            cells,
                            PREVIEW_PADDING,
                        )
                    })
                    .flatten(),
            )
            .children(font_zoom::confirmation(s, Surface::Review(terminal)))
    } else {
        viewport.child(content)
    }
}

pub fn tuicr(s: &State, frame: &TerminalFrame) -> El {
    let key = crate::review_ui::TUICR_INPUT;
    let terminal = review_grid(s, frame, ReviewTerminal::Tuicr)
        .key(key)
        .role("terminal")
        .label("tuicr terminal")
        .focusable(true)
        .on_magnify(|s, event, tx| {
            font_zoom::magnify(s, Surface::Review(ReviewTerminal::Tuicr), event, tx)
        })
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            let size =
                CellSize::for_font(s.command.terminal_font_size()).fit(w, h, PREVIEW_PADDING);
            s.fit_tuicr(size, tx);
            tx.live_only();
        })
        .on_press_tx(|s: &mut State, tx| {
            crate::command_ui::leader::cancel(s);
            s.focus_tuicr(tx);
            cursor::restart_for(s, Surface::Review(ReviewTerminal::Tuicr), tx);
        })
        .on_key(|s: &mut State, event, tx| {
            if selection::touch_key(s, event, tx) {
                return true;
            }
            if crate::command_ui::leader::key(
                s,
                event,
                tx,
                crate::command_ui::leader::Terminal::Tuicr,
            ) || crate::command_ui::key(s, event, tx)
            {
                return true;
            }
            if clipboard_command(event, 'c') {
                selection::copy_review(s, ReviewTerminal::Tuicr);
                return true;
            }
            if clipboard_command(event, 'v') {
                return paste_review_clipboard(s, ReviewTerminal::Tuicr, tx);
            }
            forward_review_key(s, event, tx, ReviewTerminal::Tuicr)
        });
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .child(terminal)
}

pub fn review_agent(s: &State, frame: &TerminalFrame) -> El {
    let Some(visit) = s.review_agent_route() else {
        return crate::ui::label("Connecting to the agent terminal…").padding(12.0);
    };
    let key = crate::review_ui::agent::input_key(visit);
    let focus_key = key.clone();
    let terminal = review_grid(s, frame, ReviewTerminal::Agent)
        .key(key.clone())
        .focus_return(key)
        .role("terminal")
        .label("Linked agent terminal")
        .focusable(true)
        .on_magnify(|s, event, tx| {
            font_zoom::magnify(s, Surface::Review(ReviewTerminal::Agent), event, tx)
        })
        .on_layout_tx(|s: &mut State, [_, _, w, h], tx| {
            let size =
                CellSize::for_font(s.command.terminal_font_size()).fit(w, h, PREVIEW_PADDING);
            s.fit_review_agent(size, tx);
            tx.live_only();
        })
        .on_press_tx(move |s: &mut State, tx| {
            if s.review_agent_route()
                .is_some_and(|current| crate::review_ui::agent::input_key(current) == focus_key)
            {
                crate::command_ui::leader::cancel(s);
                s.refit_review_agent(tx);
                tx.focus(&focus_key, false);
                cursor::restart_for(s, Surface::Review(ReviewTerminal::Agent), tx);
            }
        })
        .on_key(|s: &mut State, event, tx| {
            if selection::touch_key(s, event, tx) {
                return true;
            }
            if crate::command_ui::leader::key(
                s,
                event,
                tx,
                crate::command_ui::leader::Terminal::ReviewAgent,
            ) || crate::command_ui::key(s, event, tx)
            {
                return true;
            }
            if clipboard_command(event, 'c') {
                selection::copy_review(s, ReviewTerminal::Agent);
                return true;
            }
            if clipboard_command(event, 'v') {
                return paste_review_clipboard(s, ReviewTerminal::Agent, tx);
            }
            forward_review_key(s, event, tx, ReviewTerminal::Agent)
        });
    col()
        .key("review-agent-input")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .child(terminal)
}

pub(crate) fn tuicr_touch_visit(s: &State, target: &Target) -> Option<ReviewVisit> {
    let (active, _) = s.review_tuicr_visit_ref()?;
    if active != target {
        return None;
    }
    ReviewVisit::capture(s, ReviewTerminal::Tuicr)
}

pub(crate) fn tuicr_touch_current(s: &State, visit: &ReviewVisit) -> bool {
    visit.current(s) && routes::visible_target(s, Surface::Review(ReviewTerminal::Tuicr)).is_some()
}

pub(crate) fn tuicr_touch_key(s: &mut State, visit: &ReviewVisit, key: Key, tx: &mut Tx) {
    if tuicr_touch_current(s, visit) {
        forward_review_key(s, &key.into(), tx, ReviewTerminal::Tuicr);
    }
}

pub(crate) fn paste_tuicr_text(s: &mut State, visit: &ReviewVisit, text: &str) -> bool {
    !text.is_empty() && tuicr_touch_current(s, visit) && visit.input(s, paste_event(text).into())
}

fn forward_review_key(
    s: &mut State,
    event: &KeyEvent,
    tx: &mut Tx,
    terminal: ReviewTerminal,
) -> bool {
    if terminal == ReviewTerminal::Agent
        && repeated_return(event, tx)
        && crate::command_ui::navigation::review_handoff_pending(s)
    {
        tx.live_only();
        return true;
    }
    let Some(input) = key_input(event, tx) else {
        return false;
    };
    if control_v(event, tx)
        && let Some(visit) = routes::ReviewVisit::capture(s, terminal)
        && tx.focused() == Some(visit.focus())
    {
        return request_clipboard(s, routes::RoutedTerminal::Review(visit), Some(input), tx);
    }
    let steady = s.notice.is_empty()
        && (terminal == ReviewTerminal::Agent || s.snapshot.review.tuicr_interactive);
    let handled = match terminal {
        ReviewTerminal::Agent => s.input_review_agent(tx, input.into()),
        ReviewTerminal::Tuicr => s.input_tuicr(input.into()),
    };
    if handled && terminal == ReviewTerminal::Agent {
        follow_review_agent(s, tx);
    }
    let revealed = handled && cursor::restart_for(s, Surface::Review(terminal), tx);
    let handoff_sent = handled
        && terminal == ReviewTerminal::Agent
        && event.key == Key::Enter
        && !event.mods.shift
        && !event.mods.alt
        && crate::command_ui::navigation::clear_review_handoff(s);
    if handled && steady && s.notice.is_empty() && !handoff_sent && !revealed {
        tx.live_only();
    }
    handled
}

enum ReviewScroll {
    History(isize),
    Program(TerminalInput),
    Pending,
}

fn review_scroll(
    frame: &TerminalFrame,
    points: &mut f32,
    event: WheelEvent,
    cells: CellSize,
    padding: f32,
) -> ReviewScroll {
    *points -= event.dy;
    let lines = (*points / cells.height) as isize;
    if lines == 0 {
        return ReviewScroll::Pending;
    }
    *points -= lines as f32 * cells.height;
    if event.mods.shift {
        return ReviewScroll::History(lines);
    }
    match frame.wheel {
        WheelBehavior::History => ReviewScroll::History(lines),
        WheelBehavior::Arrows { application_cursor } => {
            ReviewScroll::Program(TerminalInput::ScrollKeys {
                lines,
                application_cursor,
            })
        }
        WheelBehavior::Mouse => {
            let x = ((event.x - padding).max(0.0) / cells.width) as u16;
            let y = ((event.y - padding).max(0.0) / cells.height) as u16;
            ReviewScroll::Program(
                json!({"type":"wheel","payload":{
                    "x": x.min(frame.columns.saturating_sub(1)),
                    "y": y.min(frame.height().saturating_sub(1)),
                    "delta_x": 0, "delta_y": lines.clamp(-24,24)
                }})
                .into(),
            )
        }
    }
}

fn review_wheel(
    s: &mut State,
    terminal: ReviewTerminal,
    event: WheelEvent,
    tx: &mut Tx,
    padding: f32,
) -> bool {
    if wheel_has_delta(event) {
        if !wheel_visit_matches(s, event, WheelSurface::Active(Some(terminal))) {
            tx.live_only();
            return true;
        }
        if terminal == ReviewTerminal::Agent {
            s.review.agent_follow_cursor = false;
        }
    }
    if event.mods.alt
        || !event.dy.is_finite()
        || event.dy == 0.0
        || (!event.mods.shift && event.dx.abs() > event.dy.abs())
    {
        return false;
    }
    let cells = CellSize::for_font(s.command.terminal_font_size());
    let steady = s.notice.is_empty()
        && (terminal == ReviewTerminal::Agent || s.snapshot.review.tuicr_interactive);
    let handled = match terminal {
        ReviewTerminal::Agent => {
            let Some(visit) = s.review_agent_route().cloned() else {
                return false;
            };
            let Some(Ok(frame)) = &s.snapshot.review.agent else {
                return false;
            };
            match review_scroll(
                frame,
                &mut s.review.agent_scroll_points,
                event,
                cells,
                padding,
            ) {
                ReviewScroll::History(lines) => s.send(Command::ReviewAgentViewport(
                    visit,
                    ViewportChange::Scroll(lines),
                )),
                ReviewScroll::Program(input) => s.send(Command::ReviewAgentInput(visit, input)),
                ReviewScroll::Pending => {
                    tx.live_only();
                    return true;
                }
            }
        }
        ReviewTerminal::Tuicr => {
            let Some(target) = s.review_tuicr_target() else {
                return false;
            };
            let Some(Ok(frame)) = &s.snapshot.review.tuicr else {
                return false;
            };
            match review_scroll(
                frame,
                &mut s.review.tuicr_scroll_points,
                event,
                cells,
                padding,
            ) {
                ReviewScroll::History(lines) => s.send(Command::ReviewTuicrViewport(
                    target,
                    ViewportChange::Scroll(lines),
                )),
                ReviewScroll::Program(input) => s.input_tuicr(input),
                ReviewScroll::Pending => {
                    tx.live_only();
                    return true;
                }
            }
        }
    };
    if handled && steady {
        tx.live_only();
    }
    handled
}

// The proof driver can supply inline text. Desktop paste starts at the focused
// terminal's key or menu handler, which captures the session before reading.
pub(crate) fn paste_text(s: &mut State, content: &str, tx: &mut Tx) {
    if s.focused_review_agent(tx).is_some() {
        if !content.is_empty()
            && s.input_review_agent(
                tx,
                json!({"type":"paste","payload":{"text":content}}).into(),
            )
        {
            follow_review_agent(s, tx);
        }
        return;
    }
    if tx.focused() == Some(crate::review_ui::TUICR_INPUT) {
        s.input_tuicr(json!({"type":"paste","payload":{"text":content}}).into());
        return;
    }
    if tx.focused() == Some("terminal")
        && let Some((target, requirement)) = keyboard_target(s)
    {
        send_paste(s, tx, target, requirement, content);
    }
}

fn paste_review_clipboard(s: &mut State, terminal: ReviewTerminal, tx: &mut Tx) -> bool {
    let Some(visit) = routes::ReviewVisit::capture(s, terminal)
        .filter(|visit| tx.focused() == Some(visit.focus()))
    else {
        return false;
    };
    request_review_clipboard(s, visit, tx);
    true
}

fn request_review_clipboard(s: &mut State, visit: routes::ReviewVisit, tx: &mut Tx) {
    request_clipboard(s, routes::RoutedTerminal::Review(visit), None, tx);
}

fn request_clipboard(
    s: &mut State,
    visit: routes::RoutedTerminal,
    fallback_key: Option<Value>,
    tx: &mut Tx,
) -> bool {
    // Reserve the clipboard event before later keystrokes. An image releases this
    // reservation before the host transfer and rechecks the input visit on completion.
    let (clipboard, reply) = oneshot::channel();
    let input = TerminalInput::Clipboard(reply);
    let reserved = if visit.preview().is_none() {
        let Some((target, requirement)) = keyboard_target(s).filter(|_| visit.current(s)) else {
            return false;
        };
        s.send(Command::Input(target, input, visit.epoch(), requirement))
    } else {
        visit.input(s, input)
    };
    if !reserved {
        return false;
    }
    let revision = s.terminal_interaction_revision;
    tx.read_clipboard(move |s: &mut State, contents, tx| {
        if !visit.current(s) || tx.focused() != Some(visit.focus()) {
            return;
        }
        if let Some(image) = contents.image()
            && (fallback_key.is_some() || contents.text().is_empty())
        {
            drop(clipboard);
            clipboard_image::stage(s, visit, revision, image, tx);
            return;
        }
        let event = fallback_key.or_else(|| {
            let text = contents.text();
            (!text.is_empty()).then(|| paste_event(text))
        });
        if event.is_some_and(|event| clipboard.send(event).is_ok()) {
            follow_clipboard(s, tx, visit.preview());
        }
    });
    true
}

fn paste_event(text: &str) -> Value {
    json!({"type":"paste","payload":{"text":text}})
}

fn follow_clipboard(s: &mut State, tx: &mut Tx, preview: Option<ReviewTerminal>) {
    match preview {
        None => {
            follow_cursor(s, tx);
        }
        Some(terminal) => {
            if terminal == ReviewTerminal::Agent {
                follow_review_agent(s, tx);
            }
            cursor::restart_for(s, Surface::Review(terminal), tx);
        }
    }
}

fn send_paste(
    s: &mut State,
    tx: &mut Tx,
    target: Target,
    requirement: InputRequirement,
    text: &str,
) {
    if !text.is_empty() {
        follow_cursor(s, tx);
        s.send(Command::Input(
            target,
            paste_event(text).into(),
            s.snapshot.connection_epoch,
            requirement,
        ));
    }
}

pub(crate) fn compact_input(
    s: &mut State,
    review: bool,
    tx: &mut Tx,
    input: TerminalInput,
) -> bool {
    if review {
        let Some(route) = s.review_agent_route().cloned() else {
            return false;
        };
        let sent = s.send(Command::ReviewAgentInput(route, input));
        if sent {
            follow_review_agent(s, tx);
        }
        return sent;
    }
    let Some((target, requirement)) = keyboard_target(s) else {
        return false;
    };
    let sent = s.send(Command::Input(
        target,
        input,
        s.snapshot.connection_epoch,
        requirement,
    ));
    if sent {
        follow_cursor(s, tx);
    }
    sent
}

pub(crate) fn compact_key(s: &mut State, review: bool, event: KeyEvent, tx: &mut Tx) {
    if let Some(input) = key_payload(&event, None, false)
        && compact_input(s, review, tx, input.into())
        && event.key == Key::Enter
        && event.mods == Default::default()
    {
        if review {
            crate::command_ui::navigation::clear_review_handoff(s);
        } else {
            crate::command_ui::navigation::clear_command_handoff(s);
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) fn attach_image(s: &mut State, tx: &mut Tx) {
    if let Some((target, _)) = keyboard_target(s) {
        let visit = routes::RoutedTerminal::Main(TerminalVisit::capture(s, target));
        clipboard_image::pick(s, visit, tx);
    }
}

fn paste_clipboard(s: &mut State, visit: TerminalVisit, tx: &mut Tx) {
    request_clipboard(s, routes::RoutedTerminal::Main(visit), None, tx);
}

pub(super) fn can_input(s: &State) -> bool {
    #[cfg(collie_webview)]
    if s.html.open() {
        return false;
    }
    !s.demo
        && !s.review.open
        && s.task_cleanup.is_none()
        && s.archive_retention.is_none()
        && matches!(s.snapshot.connection, Connection::Online(_))
}

fn input_target(s: &State) -> Option<Target> {
    let target = s.snapshot.selected.as_ref().filter(|_| can_input(s))?;
    s.snapshot
        .frame
        .as_ref()
        .filter(|frame| &frame.target == target)?;
    Some(target.clone())
}

/// An explicit click or shortcut can open the input lane before the new frame.
/// The worker still requires the exact selection in its ordered command queue.
pub(super) fn prepare_input(s: &mut State) {
    if !can_input(s) || s.snapshot.frame.is_some() || s.snapshot.terminal_error.is_some() {
        return;
    }
    let Some(target) = &s.snapshot.selected else {
        return;
    };
    let epoch = s.snapshot.connection_epoch;
    let current = s
        .selecting
        .filter(|visit| visit.epoch == epoch)
        .map(|visit| (visit.epoch, visit.request))
        .or_else(|| crate::ui::terminal_for(s, target).map(|_| (epoch, s.snapshot.selection_ack)));
    s.focused_input = current;
}

fn keyboard_target(s: &State) -> Option<(Target, InputRequirement)> {
    if s.selecting.is_some_and(|visit| visit.retry_at.is_some()) {
        return None;
    }
    if let Some(target) = input_target(s) {
        return Some((target, InputRequirement::Frame));
    }
    let (epoch, serial) = s.focused_input?;
    (can_input(s) && epoch == s.snapshot.connection_epoch).then_some((
        s.snapshot.selected.clone()?,
        InputRequirement::Selection(serial),
    ))
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if selection::touch_key(s, event, tx) {
        return true;
    }
    if crate::command_ui::leader::key(s, event, tx, crate::command_ui::leader::Terminal::Main) {
        return true;
    }
    if crate::command_ui::key(s, event, tx) {
        return true;
    }
    let Some((target, requirement)) = keyboard_target(s) else {
        return false;
    };
    if repeated_return(event, tx) && crate::command_ui::navigation::command_handoff_pending(s) {
        tx.live_only();
        return true;
    }
    if clipboard_command(event, 'c') {
        if requirement == InputRequirement::Frame {
            let visit = TerminalVisit::capture(s, target);
            copy_selection(s, visit);
        }
        return true;
    }
    if clipboard_command(event, 'v') {
        let visit = TerminalVisit::capture(s, target);
        paste_clipboard(s, visit, tx);
        return true;
    }
    let Some(wire) = key_input(event, tx) else {
        return false;
    };
    if control_v(event, tx) {
        let visit = TerminalVisit::capture(s, target);
        return request_clipboard(s, routes::RoutedTerminal::Main(visit), Some(wire), tx);
    }
    let repaint = follow_cursor(s, tx) || !s.notice.is_empty();
    if s.send(Command::Input(
        target,
        wire.into(),
        s.snapshot.connection_epoch,
        requirement,
    )) {
        let handoff_sent = event.key == Key::Enter
            && !event.mods.shift
            && !event.mods.alt
            && crate::command_ui::navigation::clear_command_handoff(s);
        if !repaint && !handoff_sent {
            tx.live_only();
        }
    }
    true
}

fn repeated_return(event: &KeyEvent, tx: &Tx) -> bool {
    tx.key_repeat() && event.key == Key::Enter
}

fn clipboard_command(event: &KeyEvent, letter: char) -> bool {
    event.is_command(letter)
        && event.mods.cmd
        && !event.mods.alt
        && if cfg!(target_os = "macos") {
            !event.mods.ctrl && !event.mods.shift
        } else {
            event.mods.shift && !event.mods.logo
        }
}

fn control_v(event: &KeyEvent, tx: &Tx) -> bool {
    let mods = event.mods;
    mods.ctrl
        && (!cfg!(target_os = "macos") || !mods.cmd)
        && !mods.alt
        && !mods.shift
        && !mods.logo
        && (tx.key_base() == Some('v')
            || matches!(&event.key, Key::Command('v') | Key::Command('V'))
            || matches!(&event.key, Key::Text(text) if text.eq_ignore_ascii_case("v") || text == "\u{16}"))
}

fn key_input(event: &KeyEvent, tx: &mut Tx) -> Option<Value> {
    // Leave other macOS Command chords to the window.
    if cfg!(target_os = "macos") && event.mods.cmd {
        return None;
    }
    key_payload(event, tx.key_base(), tx.key_repeat())
}

fn key_payload(event: &KeyEvent, unshifted: Option<char>, repeat: bool) -> Option<Value> {
    let (physical, text, base) = match &event.key {
        Key::Text(t) => (
            "unidentified".to_string(),
            t.clone(),
            unshifted
                .or_else(|| t.chars().next())
                .map(u32::from)
                .unwrap_or(0),
        ),
        Key::Command(c) => (
            format!("key_{}", c.to_ascii_lowercase()),
            String::new(),
            u32::from(*c),
        ),
        Key::Enter => ("enter".into(), "\r".into(), 13),
        Key::Backspace => ("backspace".into(), String::new(), 0),
        Key::Tab => ("tab".into(), "\t".into(), 9),
        Key::Escape if crate::system_back::is_back(event) => return None,
        Key::Escape => ("escape".into(), String::new(), 0),
        Key::Delete => ("delete".into(), String::new(), 0),
        Key::Left => ("arrow_left".into(), String::new(), 0),
        Key::Right => ("arrow_right".into(), String::new(), 0),
        Key::Up => ("arrow_up".into(), String::new(), 0),
        Key::Down => ("arrow_down".into(), String::new(), 0),
        Key::Home => ("home".into(), String::new(), 0),
        Key::End => ("end".into(), String::new(), 0),
        Key::PageUp => ("page_up".into(), String::new(), 0),
        Key::PageDown => ("page_down".into(), String::new(), 0),
        Key::Function(n) => (format!("f{n}"), String::new(), 0),
        _ => return None,
    };
    let physical = if physical == "unidentified"
        && char::from_u32(base).is_some_and(|c| c.is_ascii_alphabetic())
    {
        format!("key_{}", char::from_u32(base).unwrap().to_ascii_lowercase())
    } else {
        physical
    };
    // Shift is used up by a key whose text it changed ("A" for a). Enter and Tab send the
    // same text either way, so a shifted one keeps Shift, which a program that asked for the
    // kitty keyboard protocol reads as Shift-Enter (Claude Code's newline) or Shift-Tab.
    let consumed_shift =
        event.mods.shift && !text.is_empty() && !matches!(event.key, Key::Enter | Key::Tab);
    let mods = [
        (event.mods.shift, "shift"),
        (event.mods.ctrl, "ctrl"),
        (event.mods.alt, "alt"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect::<Vec<_>>()
    .join("+");
    Some(
        json!({"type":"key","payload":{"key":physical,"mods":mods,"consumed_mods":if consumed_shift {"shift"} else {""},"text":text,"unshifted_codepoint":base,"composing":false,"action":if repeat {"repeat"} else {"press"}}}),
    )
}

#[cfg(test)]
#[test]
fn android_back_has_no_rex_escape_payload() {
    let escape = Key::Escape.into();
    assert!(key_payload(&escape, None, false).is_some());
    crate::system_back::dispatching(true);
    let system_payload = key_payload(&escape, None, false);
    crate::system_back::dispatching(false);
    assert!(system_payload.is_none());
    assert!(key_payload(&escape, None, false).is_some());
}
