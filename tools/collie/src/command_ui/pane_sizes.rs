use std::cell::Cell;

use rune::{Drag, El, Key, KeyEvent, Phase, Tx};

use super::{CommandView, showing_shell_workspace, terminal_tools};
use crate::{
    State,
    pane_resize::{self, DIVIDER_THICKNESS, Edge},
    ui::{Drawer, chrome_button},
};

pub(crate) const DOCK_WIDTH: u16 = 720;
const TERMINAL_MIN: u16 = 430;
const TERMINAL_COLUMNS: u16 = 80;
const MIN_FULL_WINDOW_WIDTH: u32 = 1100;
pub(super) const SIDEBAR_DEFAULT: u16 = 246;
pub(super) const INSPECTOR_DEFAULT: u16 = 266;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Sidebar,
    Inspector,
}

impl Pane {
    fn drawer(self, s: &State) -> Option<Drawer> {
        (s.compact_layout && !s.today.open && !s.review.open && !s.epic.open).then_some(
            match self {
                Self::Sidebar => Drawer::Sessions,
                Self::Inspector => Drawer::Details,
            },
        )
    }

    pub(crate) fn visible(self, s: &State) -> bool {
        if s.compact_layout {
            self.drawer(s).is_some_and(|drawer| s.compact_drawer == Some(drawer))
        } else {
            match self {
                Self::Sidebar => s.command.sidebar_visible(),
                Self::Inspector => s.command.inspector(),
            }
        }
    }

    /// The narrowest and widest each panel can be dragged. The widest leaves room on a wide
    /// screen; the window still decides, since the terminal keeps its columns first.
    const fn limits(self) -> (u16, u16) {
        match self {
            Self::Sidebar => (76, 640),
            Self::Inspector => (208, 720),
        }
    }

    const fn default_width(self) -> u16 {
        match self {
            Self::Sidebar => SIDEBAR_DEFAULT,
            Self::Inspector => INSPECTOR_DEFAULT,
        }
    }

    fn draft(self, s: &State) -> u16 {
        if let Some((pane, candidate)) = s.command.sizing.preview
            && pane == self
        {
            return candidate;
        }
        match self {
            Self::Sidebar => s.command.preferences.sidebar_width,
            Self::Inspector => s.command.preferences.inspector_width,
        }
    }

    fn save(self, s: &mut State, width: u16) {
        CommandView::change(s, move |prefs| match self {
            Self::Sidebar => prefs.sidebar_width = width,
            Self::Inspector => prefs.inspector_width = width,
        });
    }

    const fn direction(self) -> f32 {
        match self {
            Self::Sidebar => 1.0,
            Self::Inspector => -1.0,
        }
    }
}

pub(super) struct Sizing {
    window: u16,
    terminal_toolbar: u16,
    preview: Option<(Pane, u16)>,
    preferred_terminal: Cell<Option<(u8, u16)>>,
    compact_inspector_open: bool,
    pub(super) side_panels_hidden: bool,
}

impl Default for Sizing {
    fn default() -> Self {
        Self {
            window: 1360,
            terminal_toolbar: 0,
            preview: None,
            preferred_terminal: Cell::default(),
            compact_inspector_open: false,
            side_panels_hidden: false,
        }
    }
}

impl Sizing {
    fn terminal_width(&self, command: &CommandView) -> u16 {
        let font = command.terminal_font_size();
        if let Some((size, width)) = self.preferred_terminal.get()
            && size == font
        {
            return width;
        }
        // The workspace adds one point of framing on either side of the terminal.
        let width = crate::terminal::width_for_columns(font, TERMINAL_COLUMNS) + 2;
        self.preferred_terminal.set(Some((font, width)));
        width
    }

    fn compact(&self, command: &CommandView) -> bool {
        self.compact_at(command, self.window)
    }

    fn compact_at(&self, command: &CommandView, window: u16) -> bool {
        let window_width =
            u32::from(window) * u32::from(super::ui_scale::command_percent(command)) / 100;
        if window_width < MIN_FULL_WINDOW_WIDTH {
            return true;
        }
        let sidebar = if command.preferences.sidebar {
            let (min, max) = Pane::Sidebar.limits();
            command.preferences.sidebar_width.clamp(min, max) + DIVIDER_THICKNESS
        } else {
            0
        };
        window
            < self.terminal_width(command)
                + sidebar
                + Pane::Inspector.limits().0
                + DIVIDER_THICKNESS
    }

    pub(super) fn inspector(&self, command: &CommandView) -> bool {
        self.inspector_at(command, self.window)
    }

    fn inspector_at(&self, command: &CommandView, window: u16) -> bool {
        !self.side_panels_hidden
            && if self.compact_at(command, window) {
                self.compact_inspector_open
            } else {
                command.preferences.inspector
            }
    }
}

const RESTORE_PANELS: &str = "show-command-panels";

pub(crate) fn side_panels_hidden(s: &State) -> bool {
    s.command.sizing.side_panels_hidden
}

pub(crate) fn can_toggle_focus(s: &State) -> bool {
    !s.today.open
        && showing_shell_workspace(s)
        && (side_panels_hidden(s) || s.command.sidebar_visible() || s.command.inspector())
}

pub(crate) fn toggle_focus(s: &mut State, tx: &mut Tx) {
    if !can_toggle_focus(s) {
        return;
    }
    s.command.sizing.side_panels_hidden = !side_panels_hidden(s);
    s.command.sizing.preview = None;
    terminal_tools::reset(s);
    let show_terminal = s.snapshot.frame.is_some();
    #[cfg(collie_webview)]
    let show_terminal = show_terminal && !s.html.open();
    let focus = if show_terminal {
        "terminal"
    } else if side_panels_hidden(s) {
        RESTORE_PANELS
    } else if s.command.sidebar_visible() {
        "toggle-sidebar"
    } else {
        "toggle-inspector"
    };
    tx.focus_when_shown(focus, false);
    tx.instant();
}

pub(crate) fn restore_button() -> El {
    chrome_button(RESTORE_PANELS, "Show panels", true, toggle_focus)
        .press_on_return()
        .help("Restore the Spaces and Agents sidebar and inspector layout")
}

pub(super) fn show(s: &mut State, pane: Pane) {
    if let Some(drawer) = pane.drawer(s) {
        drawer.show(s);
        return;
    }
    s.command.sizing.side_panels_hidden = false;
    if pane == Pane::Inspector && s.command.sizing.compact(&s.command) {
        s.command.sizing.compact_inspector_open = true;
        return;
    }
    let shown = match pane {
        Pane::Sidebar => s.command.sidebar_visible(),
        Pane::Inspector => s.command.inspector(),
    };
    if !shown {
        CommandView::change(s, move |prefs| match pane {
            Pane::Sidebar => prefs.sidebar = true,
            Pane::Inspector => prefs.inspector = true,
        });
    }
}

pub(super) fn toggle(s: &mut State, pane: Pane, tx: &mut Tx) {
    if let Some(drawer) = pane.drawer(s) {
        drawer.toggle(s, tx);
        return;
    }
    if side_panels_hidden(s) {
        show(s, pane);
        tx.instant();
        return;
    }
    let hiding = match pane {
        Pane::Sidebar => s.command.sidebar_visible(),
        Pane::Inspector => s.command.inspector(),
    };
    if pane == Pane::Inspector && s.command.sizing.compact(&s.command) {
        s.command.sizing.compact_inspector_open = !hiding;
    } else {
        CommandView::change(s, move |prefs| match pane {
            Pane::Sidebar => prefs.sidebar = !hiding,
            Pane::Inspector => prefs.inspector = !hiding,
        });
    }
    if hiding {
        if pane == Pane::Inspector {
            s.command.inspector.picker_open = false;
        } else {
            s.command.sidebar_menu = None;
        }
        if s.command
            .sizing
            .preview
            .is_some_and(|(current, _)| current == pane)
        {
            s.command.sizing.preview = None;
        }
        let terminal_shown = s.snapshot.frame.is_some();
        #[cfg(collie_webview)]
        let terminal_shown = terminal_shown && !s.html.open();
        let next = if terminal_shown {
            "terminal"
        } else {
            match pane {
                Pane::Sidebar => "toggle-sidebar",
                Pane::Inspector => "toggle-inspector",
            }
        };
        tx.focus(next, false);
    }
    tx.instant();
}

pub(crate) fn layout(s: &mut State, [_, _, width, _]: [f32; 4], tx: &mut Tx) {
    let size = width.round() as u16;
    if s.command.sizing.window == size || size == 0 {
        tx.live_only();
    } else {
        // Moving between the cover and inner display is a new sizing
        // visit even if Android keeps the same window and focus.
        let previous = s.command.sizing.window;
        if previous > 0 && (previous < DOCK_WIDTH) != (size < DOCK_WIDTH) {
            s.foreground_fit = None;
        }
        s.command.sizing.window = size;
        if !s.command.sizing.compact(&s.command) {
            s.command.sizing.compact_inspector_open = false;
        }
        tx.instant();
    }
}

pub(crate) fn layout_terminal_toolbar(s: &mut State, [_, _, width, _]: [f32; 4], tx: &mut Tx) {
    let width = width.round() as u16;
    if width == 0 || s.command.sizing.terminal_toolbar == width {
        tx.live_only();
        return;
    }
    s.command.sizing.terminal_toolbar = width;
    tx.instant();
}

struct Widths {
    usable: u16,
    available: u16,
    left: u16,
    right: u16,
}

// Layout callbacks run after the tree has been built. Use the current content
// bounds on the very first frame, before the terminal can resize a live PTY.
pub(crate) fn layout_widths(s: &State, width: f32) -> (f32, f32) {
    let panes = widths(s, width.round() as u16);
    (f32::from(panes.left), f32::from(panes.right))
}

fn widths(s: &State, window: u16) -> Widths {
    let sizing = &s.command.sizing;
    let inspector = sizing.inspector_at(&s.command, window);
    let dividers = u16::from(s.command.sidebar_visible()) + u16::from(inspector);
    let usable = window.saturating_sub(DIVIDER_THICKNESS * dividers);
    let terminal = if inspector && sizing.compact_at(&s.command, window) {
        TERMINAL_MIN
    } else {
        sizing.terminal_width(&s.command).max(TERMINAL_MIN)
    };
    let available = usable.saturating_sub(terminal);
    let (left_min, left_max) = Pane::Sidebar.limits();
    let (right_min, right_max) = Pane::Inspector.limits();
    let reserve = if inspector { right_min } else { 0 };
    let left = if s.command.sidebar_visible() {
        Pane::Sidebar
            .draft(s)
            .clamp(left_min, left_max)
            .min(available.saturating_sub(reserve).max(left_min))
    } else {
        0
    };
    let right = if inspector {
        Pane::Inspector
            .draft(s)
            .clamp(right_min, right_max)
            .min(available.saturating_sub(left).max(right_min))
    } else {
        0
    };
    Widths { usable, available, left, right }
}

pub(super) fn work_width(s: &State) -> f32 {
    let panes = widths(s, s.command.sizing.window);
    f32::from(panes.usable.saturating_sub(panes.left + panes.right))
}

pub(super) fn terminal_toolbar_width(s: &State) -> f32 {
    let width = s.command.sizing.terminal_toolbar;
    if width == 0 {
        work_width(s)
    } else {
        f32::from(width)
    }
}

pub(super) fn compact_tools(s: &State) -> bool {
    s.command.sizing.window < 1100 || work_width(s) < 610.0
}

pub(crate) fn width(s: &State, pane: Pane) -> f32 {
    let panes = widths(s, s.command.sizing.window);
    f32::from(match pane {
        Pane::Sidebar => panes.left,
        Pane::Inspector => panes.right,
    })
}

pub(super) fn reset_sidebar(s: &mut State, tx: &mut Tx) {
    Pane::Sidebar.save(s, SIDEBAR_DEFAULT);
    tx.focus_when_shown("resize-sidebar", true);
    tx.instant();
}

fn constrain(s: &State, pane: Pane, requested: f32) -> u16 {
    let panes = widths(s, s.command.sizing.window);
    let other = match pane {
        Pane::Sidebar => panes.right,
        Pane::Inspector => panes.left,
    };
    let (min, max) = pane.limits();
    let room = panes.available.saturating_sub(other).clamp(min, max);
    (requested.round() as u16).clamp(min, room)
}

fn drag(s: &mut State, pane: Pane, gesture: &mut Drag, tx: &mut Tx) {
    match gesture.phase {
        Phase::Down => gesture.data = width(s, pane),
        Phase::Move => {
            let candidate = constrain(s, pane, gesture.data + pane.direction() * gesture.dx);
            s.command.sizing.preview = Some((pane, candidate));
            tx.instant();
        }
        Phase::Up => {
            let preview = s.command.sizing.preview.take();
            if !gesture.cancelled() {
                if gesture.clicks == 2 && gesture.dx.abs() < 4.0 {
                    pane.save(s, pane.default_width());
                } else if let Some((_, width)) = preview {
                    pane.save(s, width);
                }
            }
            tx.instant();
        }
    }
}

fn key(s: &mut State, pane: Pane, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let adjust = match event.key {
        Key::Left => -12.0,
        Key::Right => 12.0,
        Key::Home => {
            pane.save(s, pane.default_width());
            tx.instant();
            return true;
        }
        _ => return false,
    };
    let width = constrain(s, pane, width(s, pane) + pane.direction() * adjust);
    pane.save(s, width);
    tx.instant();
    true
}

pub(crate) fn handle(pane: Pane) -> El {
    let (id, title) = match pane {
        Pane::Sidebar => ("resize-sidebar", "Resize Spaces and Agents"),
        Pane::Inspector => ("resize-inspector", "Resize Inspector"),
    };
    pane_resize::gutter(id, title, Edge::Right)
        .on_drag(move |s, gesture, tx| drag(s, pane, gesture, tx))
        .on_key(move |s, event, tx| key(s, pane, event, tx))
}
