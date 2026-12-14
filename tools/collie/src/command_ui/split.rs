use std::{collections::HashMap, rc::Rc, time::Duration};

use collie::{
    backend::{Axis, Layout, Session, Target, Window},
    terminal_screen::WheelBehavior,
    worker::{Command, Connection, MAX_PASSIVE_PANES, PassiveTerminal, ShellPlace},
};
use rune::{El, Key, KeyEvent, Tx, WheelEvent, col, row, text};

use super::{Catalog, Tab, tab_name};
use crate::{
    State, terminal, theme,
    ui::{chrome_button, color, font, label, menu_item, terminal_for},
};

mod drag;
pub(crate) mod layers;
mod navigation;
mod resize;

#[derive(Default)]
pub(super) struct SplitView {
    requested: Option<(u64, Target, Vec<Target>)>,
    surfaces: HashMap<Target, Surface>,
    zoomed: Option<Target>,
    resize: resize::Resize,
    layers: layers::View,
    drag: Option<drag::Dragging>,
}

#[derive(Default)]
struct Surface {
    height: f32,
    wheel: f32,
}

fn selected_window(s: &State) -> Option<(&Target, &Session, &Window)> {
    let target = s.snapshot.selected.as_ref()?;
    let (session, window) = terminal_window(s, target)?;
    Some((target, session, window))
}

fn terminal_window<'a>(s: &'a State, target: &Target) -> Option<(&'a Session, &'a Window)> {
    let session = s
        .snapshot
        .sessions
        .iter()
        .find(|session| session.session_id == target.session)?;
    let block = session
        .blocks
        .iter()
        .find(|block| block.block_id == target.block)?;
    let window = session
        .windows
        .iter()
        .find(|window| Some(&window.window_id) == block.window_id.as_ref())?;
    Some((session, window))
}

fn current(s: &State) -> Option<(&Target, &Session, &Window, &Layout)> {
    let (target, session, window) = selected_window(s)?;
    let layout = window.visible_layout_for(&target.block)?;
    Some((target, session, window, layout))
}

fn workspace_visible(s: &State) -> bool {
    if s.epic.open || s.review.open {
        return false;
    }
    #[cfg(collie_webview)]
    if s.html.open() {
        return false;
    }
    true
}

pub(crate) fn visible(s: &State) -> bool {
    workspace_visible(s)
        && current(s).is_some_and(|(_, _, window, layout)| {
            layout.split.is_some() || window.floating().next().is_some()
        })
}

pub(crate) fn selected_in_group(s: &State, target: &Target) -> bool {
    current(s).is_some_and(|(selected, _, window, layout)| {
        selected == target && (layout.split.is_some() || window.floating_layers().next().is_some())
    })
}

fn presentation(s: &State) -> Option<(&Target, &Session, &Window, &Layout)> {
    let current = current(s)?;
    let (target, _, window, layout) = current;
    (workspace_visible(s)
        && (layout.split.is_some() || window.floating().next().is_some())
        && s.command.split.zoomed.as_ref() != Some(target))
    .then_some(current)
}

pub(crate) fn terminal_focus_path(s: &State) -> Option<Vec<String>> {
    let (target, _, window, mut node) = presentation(s)?;
    let mut path = Vec::new();
    if let Some((id, _)) = window
        .floating()
        .find(|(_, layout)| std::ptr::eq(*layout, node))
    {
        path.push(id.to_owned());
    }
    while let Some(split) = &node.split {
        path.push(split.split_id.clone());
        node = if split.before.contains(&target.block) {
            &split.before
        } else {
            &split.after
        };
    }
    Some(path)
}

fn leave_minimized_pane(s: &mut State, tx: &mut Tx) -> bool {
    if !workspace_visible(s)
        || !super::showing_shell_workspace(s)
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        return false;
    }
    let Some((active, session, window)) = selected_window(s) else {
        return false;
    };
    if !window.minimized(&active.block) || layers::opening_terminal(s, active) {
        return false;
    }
    let candidate = window
        .focused_block_id
        .as_deref()
        .filter(|block| window.visible_layout_for(block).is_some())
        .into_iter()
        .chain(
            window
                .visible_layouts()
                .flat_map(Layout::panes)
                .map(|(block, _)| block),
        )
        .map(|block| Target {
            session: session.session_id.clone(),
            block: block.to_owned(),
        })
        .find(|target| terminal_for(s, target).is_some());
    if let Some(candidate) = candidate {
        s.open_terminal(&candidate, tx);
        return true;
    }
    false
}

pub(crate) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let changed = layers::poll(s, tx)
        | leave_minimized_pane(s, tx)
        | resize::poll(s, tx)
        | drag::clear_stale(s);
    let view = &s.command.split;
    let request = if matches!(s.snapshot.connection, Connection::Online(_)) && visible(s) {
        current(s).and_then(|(active, session, window, layout)| {
            if view.zoomed.as_ref() == Some(active) {
                return None;
            }
            let peers = std::iter::once(layout)
                .chain(
                    window
                        .visible_layouts()
                        .filter(|other| !std::ptr::eq(layout, *other)),
                )
                .flat_map(Layout::panes)
                .filter(|(id, _)| {
                    *id != active.block
                        && session
                            .blocks
                            .iter()
                            .any(|block| block.block_id == *id && block.terminal())
                })
                .take(MAX_PASSIVE_PANES)
                .map(|(id, _)| Target {
                    session: session.session_id.clone(),
                    block: id.to_owned(),
                })
                .collect();
            Some((s.snapshot.connection_epoch, active.clone(), peers))
        })
    } else {
        None
    };
    if request == view.requested {
        return changed;
    }
    let targets = request
        .as_ref()
        .map_or(&[][..], |(_, _, targets)| targets.as_slice());
    if s.send(Command::ShowPanes {
        active: s.snapshot.selected.clone(),
        targets: targets.to_vec(),
    }) {
        terminal::retain_preview_panes(s, targets);
        s.command
            .split
            .surfaces
            .retain(|target, _| targets.contains(target));
        s.command.split.requested = request;
        return true;
    }
    tx.wake_after(Duration::from_millis(150));
    changed
}

pub(crate) fn dragging_pane_layout(s: &State) -> bool {
    resize::dragging(s) || layers::geometry::dragging(s)
}

pub(super) fn create(s: &mut State, axis: Axis) {
    if !matches!(s.snapshot.connection, Connection::Online(_))
        || !super::showing_shell_workspace(s)
        || !workspace_visible(s)
    {
        return;
    }
    if let Some((target, _, _, _)) = current(s) {
        let anchor = target.clone();
        let cwd = s.working_directory(&anchor).map(str::to_owned);
        s.command.split.zoomed = None;
        super::terminal_tools::reset(s);
        s.create_shell(ShellPlace::Split { anchor, axis }, cwd);
    }
}

pub(super) fn zoom(s: &mut State, tx: &mut Tx) {
    if visible(s) {
        let target = s.snapshot.selected.clone();
        let split = &mut s.command.split;
        split.zoomed = if split.zoomed == target { None } else { target };
        super::terminal_tools::reset(s);
        tx.focus("terminal", false);
        terminal::cursor::restart(s, tx);
    }
}

pub(super) fn has_controls(s: &State) -> bool {
    matches!(s.snapshot.connection, Connection::Online(_)) && current(s).is_some()
}

pub(super) fn zoomed(s: &State) -> bool {
    s.command
        .split
        .zoomed
        .as_ref()
        .is_some_and(|zoomed| s.snapshot.selected.as_ref() == Some(zoomed))
}

pub(crate) fn restore_control(s: &State) -> Option<El> {
    (zoomed(s) && has_controls(s) && visible(s)).then(|| {
        chrome_button("pane-zoom", "Show panes", false, zoom)
            .press_on_return()
            .h(26.0)
    })
}

fn split_button(key: &str, title: &str, axis: Axis, height: f32) -> El {
    menu_item(key, title, false, move |s, _| create(s, axis)).h(height)
}

pub(super) fn controls(s: &State, height: f32) -> Option<El> {
    if !has_controls(s) {
        return None;
    }
    let zoomed = zoomed(s);
    Some(
        col()
            .key("terminal-split-options")
            .w_full()
            .gap(2.0)
            .child(split_button("split-right", "Split right", Axis::Horizontal, height))
            .child(split_button("split-down", "Split down", Axis::Vertical, height))
            .children(
                (visible(s) && (!zoomed || super::terminal_tools::layout_in_menu(s))).then(|| {
                    let caption = if zoomed { "Show panes" } else { "Zoom pane" };
                    menu_item("pane-zoom", caption, false, zoom).h(height)
                }),
            ),
    )
}

pub(super) fn create_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.is_command('d') && tx.key_base() != Some('d') {
        return false;
    }
    if !workspace_visible(s) || current(s).is_none() {
        return false;
    }
    if !tx.key_repeat() {
        create(
            s,
            if event.mods.alt || (cfg!(target_os = "macos") && event.mods.shift) {
                Axis::Vertical
            } else {
                Axis::Horizontal
            },
        );
    }
    true
}

pub(super) fn alternate_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.show_notifications {
        return false;
    }
    if event.key == Key::Enter && visible(s) {
        if !tx.key_repeat() {
            zoom(s, tx);
        }
        return true;
    }
    Direction::from_arrow(&event.key).is_some_and(|direction| focus(s, direction, tx))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub(super) fn from_arrow(key: &Key) -> Option<Self> {
        match key {
            Key::Left => Some(Self::Left),
            Key::Right => Some(Self::Right),
            Key::Up => Some(Self::Up),
            Key::Down => Some(Self::Down),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }

    pub(super) fn axis(self) -> Axis {
        if matches!(self, Self::Up | Self::Down) {
            Axis::Vertical
        } else {
            Axis::Horizontal
        }
    }

    pub(super) fn after(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

fn neighbor(s: &State, direction: Direction, use_history: bool) -> Option<(&Target, &str)> {
    let axis = usize::from(direction.axis() == Axis::Vertical);
    let after = direction.after();
    let (active, session, window, layout) = current(s)?;
    let history = if use_history {
        s.command.pane_history(&window.window_id)
    } else {
        &[]
    };
    let block = navigation::adjacent(window, layout, &active.block, axis, after, history, |id| {
        session
            .blocks
            .iter()
            .any(|block| block.block_id == id && block.terminal())
    })?;
    Some((active, block))
}

/// Moves to the split pane on `direction`'s side, returning false when there is none.
pub(super) fn focus(s: &mut State, direction: Direction, tx: &mut Tx) -> bool {
    if !visible(s) {
        return false;
    }
    let Some((active, block)) = neighbor(s, direction, true) else {
        return false;
    };
    let target = Target {
        session: active.session.clone(),
        block: block.to_owned(),
    };
    s.command.split.zoomed = None;
    s.open_terminal(&target, tx);
    true
}

pub(super) fn swap(s: &mut State, direction: Direction, tx: &mut Tx) {
    if !super::showing_shell_workspace(s) || !has_controls(s) || !workspace_visible(s) {
        return;
    }
    if let Some((_, other)) = neighbor(s, direction, false) {
        layers::reposition(s, other.to_owned(), None, tx);
    } else {
        super::navigation::set_terminal_feedback(s, "No pane on that side", tx);
    }
}

pub(crate) fn reset_zoom(s: &mut State) {
    s.command.split.zoomed = None;
}

fn scroll(s: &mut State, target: &Target, event: WheelEvent, tx: &mut Tx) -> bool {
    if event.mods.alt || !event.dy.is_finite() || event.dy == 0.0 || event.dx.abs() > event.dy.abs()
    {
        return false;
    }
    let history = s.snapshot.split_panes.get(target).is_some_and(|output| {
        output
            .as_ref()
            .is_ok_and(|frame| frame.wheel == WheelBehavior::History)
    });
    if !history {
        return false;
    }
    if !terminal::passive_wheel_matches(s, event, PassiveTerminal::Split, target) {
        tx.live_only();
        return true;
    }
    let cell_h = terminal::cell_height(s);
    let surface = s.command.split.surfaces.entry(target.clone()).or_default();
    surface.wheel -= event.dy;
    let lines = (surface.wheel / cell_h) as isize;
    if lines == 0 {
        tx.live_only();
        return true;
    }
    surface.wheel -= lines as f32 * cell_h;
    let steady = s.notice.is_empty();
    if terminal::passive_scroll(s, PassiveTerminal::Split, target.clone(), lines) && steady {
        tx.live_only();
    }
    true
}

fn pane(
    s: &State,
    catalog: &Catalog<'_>,
    session: &str,
    block: &str,
    active: Option<El>,
    drag: Option<&Rc<drag::Plan>>,
) -> El {
    let target = Target {
        session: session.to_owned(),
        block: block.to_owned(),
    };
    let is_active = active.is_some();
    let tab = catalog.tab_for_target(&target);
    let Some(terminal) = tab
        .map(|tab| tab.block)
        .or_else(|| terminal_for(s, &target))
    else {
        return col()
            .grow(1.0)
            .fill(color(theme::CHROME))
            .padding(8.0)
            .child(label("Pane unavailable"));
    };
    let name = tab.map_or_else(|| tab_name(terminal), Tab::title);
    let activity = tab.map_or_else(|| terminal.activity(), Tab::status);
    let reason = tab.map_or(activity, Tab::status_label);
    let attention = (!is_active && matches!(activity, "blocked" | "error")).then(|| {
        let caption = match tab.and_then(|tab| tab.questions.oldest) {
            Some(question) if question.kind == "approval" => "Approval",
            Some(_) => "Question",
            None => "Needs you",
        };
        text(caption)
            .key(format!("split-attention/{block}"))
            .font(font(10.0, 600.0))
            .color(crate::ui::status_color(activity))
            .max_w(62.0)
            .min_w(0.0)
            .truncate()
    });
    let key = format!("split-pane/{block}");
    let heading_height = if s.compact_layout { 44.0 } else { 24.0 };
    let mut heading = row()
        .w_full()
        .h(heading_height)
        .px(7.0)
        .gap(5.0)
        .items_center()
        .fill(color(if is_active {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .child(
            crate::ui::dot(activity)
                .key(format!("split-status/{block}"))
                .help(reason),
        )
        .child(
            text(name)
                .min_w(0.0)
                .grow(1.0)
                .font(font(11.0, 600.0))
                .color(color(theme::TEXT))
                .truncate()
                .help_when_truncated(name),
        )
        .children(attention)
        .children(drag.filter(|_| is_active).map(drag::grip));
    let mut return_live = None;
    let body = if let Some(active) = active {
        active
    } else {
        let focus = target.clone();
        heading = heading
            .key(format!("split-focus/{block}"))
            .role("button")
            .label(if activity == "idle" {
                format!("Focus {name}")
            } else {
                format!("Focus {name}, {reason}")
            })
            .focusable(true)
            .press_on_return()
            .focus_ring(1.0, -1.0, color(theme::LINK))
            .on_press_tx(crate::journal::press(
                "split-focus",
                move |s: &mut State, tx| s.open_terminal(&focus, tx),
            ));
        match s.snapshot.split_panes.get(&target) {
            Some(Ok(frame)) => {
                return_live = frame.reading_history.then(|| {
                    terminal::passive_return_live(
                        s,
                        &format!("split-return-live/{block}"),
                        PassiveTerminal::Split,
                        &target,
                    )
                    .h(if s.compact_layout { heading_height } else { 20.0 })
                    .px(6.0)
                });
                let height = s
                    .command
                    .split
                    .surfaces
                    .get(&target)
                    .map_or(0.0, |surface| surface.height);
                let rows = terminal::preview_rows(s, height);
                let open = target.clone();
                let preview = terminal::pane_preview(s, frame, rows, &format!("split-output/{block}"));
                terminal::passive_preview_gestures(s, preview, frame, PassiveTerminal::Split, scroll)
                    .on_press_tx(crate::journal::press(
                        "split-pane",
                        move |s: &mut State, tx| s.open_terminal(&open, tx),
                    ))
                    .on_layout_tx(move |s: &mut State, [_, _, _, height], tx| {
                        let row_height = terminal::cell_height(s);
                        let surface = s.command.split.surfaces.entry(target.clone()).or_default();
                        terminal::measure_preview(&mut surface.height, height, row_height, tx);
                    })
            }
            unavailable => {
                let message = unavailable
                    .and_then(|frame| frame.as_ref().err())
                    .map_or("Focus pane to open terminal", String::as_str);
                col()
                    .key("split-pane-placeholder")
                    .w_full()
                    .grow(1.0)
                    .padding(8.0)
                    .on_press_tx(crate::journal::press(
                        "split-pane",
                        move |s: &mut State, tx| s.open_terminal(&target, tx),
                    ))
                    .child(label(message).wrap())
            }
        }
    };
    let heading = if is_active {
        heading
    } else {
        row()
            .w_full()
            .h(heading_height)
            .pr(4.0)
            .items_center()
            .fill(color(theme::CHROME))
            .child(heading.w(0.0).min_w(0.0).grow(1.0))
            .children(return_live)
    }
    .key("split-pane-heading");
    let pane = col()
        .key(key)
        .min_w(0.0)
        .min_h(0.0)
        .w_full()
        .h_full()
        .border(
            1.0,
            color(if is_active {
                theme::ACCENT
            } else {
                theme::BORDER
            }),
        )
        .child(heading)
        .child(
            rune::el()
                .key("split-pane-divider")
                .w_full()
                .h(1.0)
                .fill(color(if is_active { theme::ACCENT } else { theme::BORDER })),
        )
        .child(body);
    if let Some(drag) = drag {
        drag.bind(s, block, pane)
    } else {
        pane
    }
}

fn tree(
    s: &State,
    catalog: &Catalog<'_>,
    target: &Target,
    node: &Layout,
    active: &mut Option<El>,
    drag: Option<&Rc<drag::Plan>>,
) -> El {
    if let Some(split) = &node.split {
        let axis = split.direction;
        let before = tree(s, catalog, target, &split.before, active, drag);
        let after = tree(s, catalog, target, &split.after, active, drag);
        let ratio = resize::ratio(s, split);
        let container = if axis == Axis::Horizontal {
            row()
        } else {
            col()
        };
        let id = split.split_id.clone();
        container
            .key(format!("rex-split/{}", split.split_id))
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .on_layout_tx(move |s: &mut State, rect, tx| {
                resize::measure(s, &id, axis, rect);
                tx.live_only();
            })
            .child(before.grow(ratio))
            .child(resize::handle(s, &target.session, split, ratio))
            .child(after.grow(1.0 - ratio))
    } else if let Some(block) = &node.block_id {
        let active = if block == &target.block {
            active.take()
        } else {
            None
        };
        pane(s, catalog, &target.session, block, active, drag)
    } else {
        col()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .fill(color(theme::CHROME))
    }
}

pub(crate) fn layout(s: &State, catalog: &Catalog<'_>, active: El) -> El {
    if let Some((target, space, window, _)) = presentation(s) {
        let mut active = Some(active);
        let drag = drag::Plan::new(s, target, space, window);
        col()
            .key("rex-window-panes")
            .grow(1.0)
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .on_layout_tx(layers::geometry::measure)
            .children(
                window
                    .tiled()
                    .map(|layout| tree(s, catalog, target, layout, &mut active, drag.as_ref())),
            )
            .children(window.floating().map(|(id, layout)| {
                place_floating(
                    s,
                    id,
                    layout.rect,
                    layout.contains(&target.block),
                    tree(s, catalog, target, layout, &mut active, None),
                )
            }))
    } else {
        active
    }
}

fn place_floating(s: &State, id: &str, bounds: [f32; 4], focused: bool, content: El) -> El {
    // The two flex axes place the server's fractional bounds in one layout pass.
    let [x, y, width, height] = layers::geometry::shown(s, id, bounds);
    col()
        .key(format!("floating-placement/{id}"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(rune::el().grow(y))
        .child(
            row()
                .grow(height)
                .w_full()
                .min_h(0.0)
                .child(rune::el().grow(x))
                .child(
                    col()
                        .key(format!("floating-layer/{id}"))
                        .grow(width)
                        .min_w(0.0)
                        .h_full()
                        .padding(1.0)
                        .radius(5.0)
                        .fill(color(if focused {
                            theme::PANE_FOCUS
                        } else {
                            theme::SELECTED
                        }))
                        .shadow(4.0, 14.0, color(theme::SCRIM).alpha(0.45))
                        .child(content.clip_rounded(4.0))
                        .children(
                            layers::geometry::controls(s, id, bounds)
                                .into_iter()
                                .flatten(),
                        ),
                )
                .child(rune::el().grow((1.0 - x - width).max(0.0))),
        )
        .child(rune::el().grow((1.0 - y - height).max(0.0)))
}
