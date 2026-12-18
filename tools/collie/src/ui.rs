use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{State, theme};
use collie::{
    backend::{Block, Session, Target},
    hq,
    terminal_screen::TerminalScreen,
    worker::{Connection, Snapshot},
};
use rune::tok::TextStyle;
use rune::{Align, Color, Cx, El, Key, KeyEvent, Mods, Side, Tx, col, el, row, text, text_input};

pub(crate) mod brand;
pub(crate) mod controls;
pub(crate) mod motion;
pub(crate) mod type_scale;
pub(crate) mod question_details;
mod draft_sheet;
pub(crate) mod sheet_keys;
mod terminal_close;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawer {
    Sessions,
    Details,
}

impl Drawer {
    pub(crate) fn trigger(self) -> &'static str {
        match self {
            Self::Sessions => "mobile-sessions",
            Self::Details => "mobile-details",
        }
    }

    pub(crate) fn toggle(self, s: &mut State, tx: &mut Tx) {
        if s.compact_drawer == Some(self) {
            Self::dismiss(s);
            tx.focus_when_shown(self.trigger(), tx.by_keys());
        } else {
            self.show(s);
            tx.focus_when_shown("close-compact-drawer", tx.by_keys());
        }
    }

    pub(crate) fn show(self, s: &mut State) {
        if s.compact_drawer != Some(self) {
            Self::dismiss(s);
            s.compact_drawer = Some(self);
        }
    }

    pub(crate) fn dismiss(s: &mut State) -> Option<(Self, bool)> {
        s.drawer_drag = None;
        let drawer = s.compact_drawer.take()?;
        Some((drawer, drawer.close_menu(s)))
    }

    pub(crate) fn dismiss_sidebar(s: &mut State) -> bool {
        if s.compact_drawer == Some(Self::Sessions) {
            Self::dismiss(s);
            return true;
        }
        false
    }

    // Keep the gesture on the workspace until release. In particular, a
    // cancelled peek must not move keyboard focus or close the active IME.
    fn drag(self, s: &mut State, drag: &rune::Drag, tx: &mut Tx, closing: bool) {
        let inward = if self == Self::Sessions { drag.dx } else { -drag.dx };
        let travel = if closing { -inward } else { inward };
        let enabled = if closing { s.compact_drawer == Some(self) } else { drawer_swipes_available(s) };
        if drag.phase == rune::Phase::Up {
            s.drawer_drag = None;
            if !drag.cancelled() && travel > 48.0 && enabled {
                self.toggle(s, tx);
            }
            tx.animated();
        } else if drag.phase == rune::Phase::Move && enabled {
            s.drawer_drag = Some((self, travel.max(0.0)));
            tx.instant();
        } else {
            tx.live_only();
        }
    }

    fn close_menu(self, s: &mut State) -> bool {
        match self {
            Self::Sessions => crate::command_ui::sidebar::take_focus_trigger(s),
            Self::Details => crate::command_ui::inspector::take_focus_trigger(s),
        }
        .is_some()
    }
}

const DRAWER_SWIPE_EDGE: f32 = 24.0;

// Use the same release curve for the draft sheet and both drawers.
fn panel_settle() -> rune::Curve {
    motion::panel()
}

fn drawer_swipes_available(s: &State) -> bool {
    s.compact_drawer.is_none()
        && s.terminal_touch_selection.is_none()
        && !command_sheet_open(s)
        && s.sheet_key_edit == sheet_keys::Editing::Off
        && !s.today.open
        && crate::command_ui::showing_shell_workspace(s)
        && terminal_is_showing(s)
}

fn terminal_is_showing(s: &State) -> bool {
    #[cfg(collie_webview)]
    return !s.html.open();
    #[cfg(not(collie_webview))]
    { let _ = s; true }
}

#[cfg(target_os = "android")]
fn clear_drawer_gesture_region(_: &mut State, tx: &mut Tx) {
    crate::android_host::drawer_gesture_region(None);
    tx.live_only();
}

pub fn color(source: impl theme::ColorSource) -> Color {
    rune::color::hex(source.hex()).unwrap_or(Color::WHITE)
}

pub(super) fn selection_edge() -> El {
    el().pin(Some(0.0), Some(5.0), None, Some(5.0))
        .w(2.0)
        .radius(1.0)
        .fill(color(theme::ACCENT))
}

pub(super) fn theme_swatches(appearance: theme::Theme) -> El {
    row()
        .a11y_hidden()
        .gap(3.0)
        .children([theme::PANEL, theme::ACCENT, theme::LINK].map(|role| {
            el().size(12.0, 12.0)
                .radius(3.0)
                .border(1.0, color(theme::HIGHLIGHT_HIGH))
                .fill(color(role.in_theme(appearance)))
        }))
}

/// Keep the source hue when possible while meeting the target contrast on a known fill.
pub(crate) fn readable_ink(preferred: Color, surface: Color, ratio: f32) -> Color {
    let source = preferred.luminance();
    let surface = surface.luminance() + 0.05;
    let lighter = surface * ratio - 0.05;
    let darker = surface / ratio - 0.05;
    if source >= lighter || source <= darker {
        return preferred;
    }
    if lighter <= 1.0 && (darker < 0.0 || lighter - source <= source - darker) {
        preferred.mix(Color::WHITE, (lighter - source) / (1.0 - source))
    } else {
        preferred.mix(Color::BLACK, (source - darker.max(0.0)) / source)
    }
}
pub fn font(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}
pub fn mono() -> TextStyle {
    font(13.0, 400.0).mono().lh(crate::terminal::CELL_H)
}

pub(super) fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn relative_age(at: u64, now: u64) -> Option<String> {
    if at == 0 {
        return None;
    }
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const WEEK: u64 = 7 * DAY;
    const YEAR: u64 = 365 * DAY;
    const MONTH: u64 = YEAR / 12;

    let elapsed = now.saturating_sub(at);
    Some(match elapsed {
        0..=59 => "now".into(),
        _ if elapsed < HOUR => format!("{}m", elapsed / MINUTE),
        _ if elapsed < 2 * DAY => format!("{}h", elapsed / HOUR),
        _ if elapsed < 3 * WEEK => format!("{}d", elapsed / DAY),
        _ if elapsed < 2 * MONTH => format!("{}w", elapsed / WEEK),
        _ if elapsed < YEAR => format!("{}mo", elapsed / MONTH),
        _ => format!("{}y", elapsed / YEAR),
    })
}

#[test]
fn relative_age_keeps_short_units_until_the_display_boundary() {
    for (elapsed, expected) in [
        (59, "now"),
        (60, "1m"),
        (3_599, "59m"),
        (3_600, "1h"),
        (172_799, "47h"),
        (172_800, "2d"),
        (1_814_399, "20d"),
        (1_814_400, "3w"),
        (60 * 86_400, "8w"),
        (61 * 86_400, "2mo"),
        (364 * 86_400, "11mo"),
        (365 * 86_400, "1y"),
        (730 * 86_400, "2y"),
    ] {
        assert_eq!(relative_age(1, elapsed + 1).as_deref(), Some(expected));
    }
    assert!(relative_age(0, 0).is_none());
    assert_eq!(relative_age(2, 1).as_deref(), Some("now"));
}

pub(super) fn poll_heading_focus(s: &mut State, tx: &mut Tx) -> bool {
    use crate::journal::{Panel, current_panel};
    let command_inspector = !s.today.open
        && !s.review.open
        && !s.epic.open
        && crate::command_ui::pane_sizes::Pane::Inspector.visible(s)
        && crate::command_ui::showing_shell_workspace(s);
    let next = if s.window_focused == Some(false)
        || s.show_notifications
        || !(s.today.open || s.review.open || s.epic.open || command_inspector)
    {
        None
    } else {
        tx.focused()
            .map(|key| current_panel(s, key))
            .filter(|panel| match panel {
                Panel::Brief | Panel::Triage => s.today.open,
                Panel::Queue => s.review.open,
                Panel::Graph | Panel::Story | Panel::Sidebar => s.epic.open,
                Panel::Inspector => command_inspector,
                _ => false,
            })
    };
    let changed = std::mem::replace(&mut s.heading_focus, next) != next;
    if changed && next == Some(Panel::Brief) {
        crate::today_ui::reveal_focused_brief_link(tx);
    }
    changed
}

pub(super) fn heading_color(s: &State, panel: crate::journal::Panel) -> Color {
    color(if s.heading_focus == Some(panel) {
        theme::ACCENT
    } else {
        theme::TEXT
    })
}

pub(super) fn poll_age(s: &mut State, tx: &mut Tx) -> bool {
    let shown = if s.usage.is_some() {
        // Usage schedules its own tick at the next provider reset boundary.
        false
    } else if s.show_notifications {
        s.attention
            .notifications
            .iter()
            .any(|event| event.at > 0 && (event.dismissed.is_none() || s.show_dismissed))
    } else {
        crate::review_ui::has_visible_ages(s)
            || crate::command_ui::inspector::has_visible_ages(s)
            || crate::command_ui::showing_sidebar_archive_ages(s)
            || (crate::command_ui::showing_shell_workspace(s)
                && !s.today.open
                && s.command.sidebar_visible()
                && (s
                    .attention
                    .questions
                    .iter()
                    .any(|question| question.created > 0)
                    || s.attention.agents.iter().any(|agent| {
                        agent.archived_at.is_none()
                            && agent.phase_changed_at.is_some()
                            && matches!(agent.phase, hq::AgentPhase::Working | hq::AgentPhase::Done)
                    })))
    };
    if !shown {
        s.relative_age_minute = None;
        return false;
    }
    let now = unix_time();
    let minute = now / 60;
    if s.relative_age_minute == Some(minute) {
        return false;
    }
    s.relative_age_minute = Some(minute);
    tx.wake_after(Duration::from_secs(60 - now % 60));
    true
}
pub(super) fn label(content: impl Into<String>) -> El {
    text(content)
        .font(type_scale::control())
        .color(color(theme::MUTED))
}

pub(super) fn title_names_provider(title: &str, provider: &str) -> bool {
    let mut named = false;
    for word in title.split(|ch: char| !ch.is_alphanumeric()) {
        if word.eq_ignore_ascii_case(provider) {
            named = true;
        } else if [hq::Provider::Claude, hq::Provider::Codex]
            .iter()
            .any(|other| word.eq_ignore_ascii_case(other.name()))
        {
            return false;
        }
    }
    named
}

#[test]
fn provider_label_is_omitted_when_the_title_already_identifies_it() {
    assert_eq!(
        title_with_provider("Archive codex", "Codex"),
        "Archive codex"
    );
    assert_eq!(
        title_with_provider("Claude: launch", "Claude"),
        "Claude: launch"
    );
    assert_eq!(title_with_provider("", "Codex"), "Codex");
    assert_eq!(title_with_provider("mycodex", "Codex"), "Codex · mycodex");
    assert_eq!(
        title_with_provider("Claude or Codex", "Codex"),
        "Codex · Claude or Codex"
    );
}

pub(super) fn title_with_provider(title: &str, provider: &str) -> String {
    if title.trim().is_empty() {
        provider.to_owned()
    } else if title_names_provider(title, provider) {
        title.to_owned()
    } else {
        format!("{provider} · {title}")
    }
}

/// How a key reads on screen. A letter pressed on its own shows in lower case, as it is
/// typed, so `d` never reads as Shift-D. A letter after a modifier keeps its capital, the
/// way menus write it: `Shift-D`, `⇧S`, `⌘K`, `Ctrl-A`. Every hint and the Shortcuts panel
/// pass their keys through here, so bindings can be written either way.
pub(crate) fn keycap(keys: &str) -> std::borrow::Cow<'_, str> {
    let glyphs: Vec<char> = keys.chars().collect();
    let apart = |glyph: Option<&char>| glyph.is_none_or(|glyph| " /,()".contains(*glyph));
    let bare = |index: usize| {
        glyphs[index].is_ascii_uppercase()
            && apart(index.checked_sub(1).and_then(|before| glyphs.get(before)))
            && apart(glyphs.get(index + 1))
    };
    if !(0..glyphs.len()).any(bare) {
        return keys.into();
    }
    (0..glyphs.len())
        .map(|index| {
            if bare(index) {
                glyphs[index].to_ascii_lowercase()
            } else {
                glyphs[index]
            }
        })
        .collect::<String>()
        .into()
}

#[test]
fn bare_letters_read_as_typed_and_shifted_letters_keep_their_capital() {
    for (keys, shown) in [
        ("D", "d"),
        ("S/⇧S", "s/⇧S"),
        ("⇧K", "⇧K"),
        ("X X", "x x"),
        ("↑ ↓ or J K", "↑ ↓ or j k"),
        ("Esc, ← or H", "Esc, ← or h"),
        (
            "R for quick · Shift-R for detailed",
            "r for quick · Shift-R for detailed",
        ),
        ("D in the Review queue", "d in the Review queue"),
        ("Ctrl-A then Z", "Ctrl-A then z"),
        ("Ctrl-A then Shift-C", "Ctrl-A then Shift-C"),
        ("⌘⌥U", "⌘⌥U"),
        ("Return", "Return"),
        ("Tab", "Tab"),
        ("1–9", "1–9"),
        ("↵", "↵"),
    ] {
        assert_eq!(keycap(keys), shown, "{keys}");
    }
    assert!(matches!(keycap("Esc"), std::borrow::Cow::Borrowed(_)));
}

pub(super) fn key_hints(
    s: &State,
    key: &str,
    commands: &[(&str, &str)],
    escape: &str,
) -> Option<El> {
    let chord = |keys: &str| {
        text(keycap(keys).into_owned())
            .font(font(11.0, 650.0).mono())
            .color(color(theme::TEXT))
    };
    const LINE: f32 = 18.0;
    s.command.panel_hints().then(|| {
        let help = commands
            .iter()
            .map(|(keys, caption)| {
                let keys = keycap(keys);
                if caption.is_empty() {
                    keys.into_owned()
                } else {
                    format!("{keys} {caption}")
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        // Keep each chord and caption together as space runs out, and
        // keep Escape outside the lane that wraps.
        let commands = row()
            .key(key)
            .shrink()
            .h(LINE)
            .min_w(0.0)
            .flex_wrap()
            .items_start()
            .gap(8.0)
            .clip_rounded(0.0)
            .children(commands.iter().enumerate().map(|(index, (keys, caption))| {
                row()
                    .key(format!("{key}/{index}"))
                    .h(LINE)
                    .items_center()
                    .gap(4.0)
                    .child(chord(keys))
                    .children(
                        (!caption.is_empty()).then(|| label(*caption).font(type_scale::metadata())),
                    )
            }));
        row()
            .key(format!("{key}/group"))
            .help(help)
            .shrink()
            .min_w(50.0)
            .gap(8.0)
            .items_center()
            .child(commands)
            .child(
                chord("Esc")
                    .key(format!("{key}/escape"))
                    .min_w(20.0)
                    .label(format!("Escape. {escape}"))
                    .help(escape),
            )
    })
}

pub(super) fn divider() -> El {
    el().h(1.0).w_full().fill(color(theme::BORDER))
}

const PANE_RADIUS: f32 = 6.0;

pub(super) fn workspace_pane(content: El) -> El {
    content
        .radius(PANE_RADIUS)
        .border(1.0, color(theme::PANE_EDGE))
}

/// The panels sit `inset` in from every window edge, the same as the gap between two
/// panels, so a frame of equal width goes all round the window, as in Herdr. A short
/// window's hairline inset stays top and bottom only, leaving its width to the panels.
fn inset_workspace(content: El, key: &str, drawers: DrawerLayout) -> El {
    let inset = drawers.inset;
    col()
        .key("workspace-inset")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(inset)
        .px(if inset >= 1.0 { inset } else { 0.0 })
        .child(motion::workspace(key, content, drawers.reduced_motion))
}

pub(crate) fn search_icon() -> El {
    let handle = rune::Shape::new().line(
        [9.5, 9.5],
        [13.5, 13.5],
        1.3,
        rune::LineCap::Round,
        color(theme::TEXT),
    );
    el().size(16.0, 15.0)
        .child(
            el().pin(Some(2.0), Some(2.0), None, None)
                .size(9.0, 9.0)
                .radius(4.5)
                .border(1.3, color(theme::TEXT)),
        )
        .child(rune::canvas(handle).size(16.0, 15.0))
}

pub(super) fn button(key: &str, title: &str, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let control = key.to_owned();
    // Every button, chip and menu item goes through here, so the journal hears each choice.
    let action = move |s: &mut State, tx: &mut Tx| {
        crate::journal::pressed(s, &control, tx);
        action(s, tx);
    };
    motion::press(row())
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .px(12.0)
        .h(32.0)
        .center()
        .radius(6.0)
        .fill(color(theme::BORDER))
        .hover(color(theme::SELECTED))
        .on_press_tx(action)
        .child(
            text(title)
                .font(type_scale::control())
                .color(color(theme::TEXT))
                .truncate(),
        )
}
fn filled_action(
    key: &str,
    title: &str,
    fill: theme::Role,
    hover: theme::Role,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    motion::action(button(key, title, action))
        .press_on_return()
        .h(30.0)
        .px(10.0)
        .radius(5.0)
        .fill(color(fill))
        .hover(color(hover))
}

pub(super) fn primary_button(
    key: &str,
    title: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    filled_action(key, title, theme::PRIMARY, theme::PRIMARY_HOVER, action)
}

pub(super) fn danger_button(
    key: &str,
    title: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    filled_action(key, title, theme::DANGER, theme::DANGER_HOVER, action)
}

pub(super) fn chrome_button(
    key: &str,
    title: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    button(key, title, action)
        .press_on_return()
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .h(28.0)
        .px(8.0)
        .radius(4.0)
        .fill(if selected {
            color(theme::SELECTED)
        } else {
            Color::TRANSPARENT
        })
        .hover(color(if selected {
            theme::SELECTED
        } else {
            theme::BORDER
        }))
}

pub(super) fn anchored_menu(key: &str, heading: &str, anchor: &str) -> El {
    col()
        .key(key)
        .role("menu")
        .label(heading)
        .anchored(anchor, Side::Bottom, Align::End, 4.0)
        .focus_group()
        .padding(5.0)
        .gap(2.0)
        .radius(6.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::PANEL))
}

pub(super) fn show_popup_menu(s: &mut State, request: rune::PopupMenuRequest, _: &mut Tx) {
    s.popup_menu = Some(request);
}

pub(super) fn resolve_popup_menu(s: &mut State, picked: Option<&str>, tx: &mut Tx) {
    s.popup_menu = None;
    tx.resolve_popup_menu(picked);
}

fn popup_menu(s: &State, appearance: theme::Theme, touch: bool, [x, y, w, h]: [f32; 4]) -> Vec<El> {
    let Some(request) = &s.popup_menu else { return Vec::new() };
    let mut kit = rune_kit::Kit::neutral(appearance.is_dark());
    kit.c.text_base = color(theme::TEXT);
    kit.c.text_muted = color(theme::MUTED);
    kit.c.hover = color(theme::CHROME);
    kit.c.border_focus = color(theme::LINK);
    kit.metrics.popup_row = Some(rune_kit::PopupRowMetrics {
        height: if touch { 44.0 } else { 28.0 },
        radius: 4.0,
    });
    let bounds = el().key("context-menu-bounds").absolute(x, y).size(w, h).a11y_hidden();
    let mut layer = vec![bounds];
    rune_kit::Menu::from_popup_menu("context-menu", request, resolve_popup_menu)
        .surface_fill(color(theme::PANEL))
        .boundary("context-menu-bounds")
        .build_overlay(&kit, &mut layer);
    layer
}

fn dialog_layer(key: &str, [left, top, width, height]: [f32; 4]) -> El {
    col()
        .key(key)
        .pin(Some(left), Some(top), None, None)
        .size(width, height)
}

const SEARCH_BOTTOM: f32 = 8.0;

fn search_top(height: f32) -> f32 {
    (height * 0.1).clamp(16.0, 76.0)
}

pub(super) fn search_height(height: f32) -> f32 {
    height - search_top(height) - SEARCH_BOTTOM
}

pub(super) fn search_overlay(key: &str, bounds: [f32; 4]) -> El {
    dialog_layer(key, bounds)
        .pt(search_top(bounds[3]))
        .pb(SEARCH_BOTTOM)
        .items_center()
}

pub(super) fn form_overlay(key: &str, bounds: [f32; 4]) -> El {
    dialog_layer(key, bounds).center()
}

// The dimmer belongs to the depth in the stack, not to the dialog. Keep it
// mounted when switching between Tasks and Commands. Only this inert layer
// fades, so an outgoing modal cannot retain input, focus or a stale hit area.
fn backdrop(key: &str, bounds: [f32; 4], alpha: f32, reduced: bool) -> El {
    let scrim = dialog_layer(key, bounds)
        .a11y_hidden()
        .inert()
        .fill(color(theme::SCRIM).alpha(alpha));
    if reduced { scrim } else { motion::feedback(scrim) }
}

fn dialog_layers(s: &State, bounds: [f32; 4], touch: bool, reduced: bool) -> Vec<El> {
    const DIM: f32 = 0.54;
    let mut layers = Vec::new();
    let mut push = |dialog: Option<El>, alpha| {
        if let Some(dialog) = dialog {
            let key = format!("dialog-backdrop-{}", layers.len() / 2);
            layers.push(backdrop(&key, bounds, alpha, reduced));
            layers.push(dialog);
        }
    };
    push(crate::command_ui::finder_view(s, bounds, touch), DIM);
    push(crate::command_ui::palette::view(s, bounds, touch), DIM);
    push(crate::command_ui::launch::view(s, bounds, touch), DIM);
    push(crate::command_ui::repositories::view(s, bounds, touch), DIM);
    push(crate::review_ui::files::view(s, bounds, touch), DIM);
    if let Some((draft, dim)) = crate::review_ui::drafts::view(s, bounds, touch) {
        push(Some(draft), dim);
    }
    push(crate::command_ui::rename::view(s, bounds, touch), DIM);
    push(crate::wait_editor_ui::view(s, bounds, touch), DIM);
    push(crate::command_ui::shortcuts::view(s, bounds, touch), DIM);
    push(terminal_close::dialog(s, bounds, touch), DIM);
    push(crate::connection_ui::dialog(s, bounds, touch), DIM);
    push(crate::task_cleanup_ui::view(s, bounds, touch), DIM);
    push(crate::rex_ui::view(s, bounds, touch), DIM);
    push(crate::archive_retention_ui::view(s, bounds, touch), DIM);
    push(crate::usage_ui::view(s, bounds, touch), DIM);
    push(crate::terminal::composer::retry::dialog(s, bounds, touch), DIM);
    layers
}

pub(super) fn menu_item(
    key: &str,
    title: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    menu_control(key, title, selected, action).w_full()
}

pub(super) fn menu_control(
    key: &str,
    title: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, title, selected, action)
        .role("menuitem")
        .justify_start()
        .focus_fill(color(theme::SELECTED))
}

pub(super) fn with_availability(control: El, available: bool) -> El {
    if available {
        control
    } else {
        control
            .disabled(true)
            .opacity(0.58)
            .on_press_tx(|_: &mut State, tx| tx.live_only())
    }
}

pub(super) fn status_color(state: &str) -> Color {
    color(match state {
        "working" => theme::WORKING,
        "blocked" | "error" => theme::BLOCKED,
        "done" => theme::DONE,
        "waiting" => theme::WAITING,
        _ => theme::MUTED,
    })
}
pub(super) fn dot(state: &str) -> El {
    el().size(6.0, 6.0).radius(3.0).fill(status_color(state))
}

pub(super) fn terminal_for<'a>(s: &'a State, target: &Target) -> Option<&'a Block> {
    terminal_in(&s.snapshot.sessions, target)
}

pub(super) fn terminal_in<'a>(sessions: &'a [Session], target: &Target) -> Option<&'a Block> {
    sessions
        .iter()
        .find(|session| session.session_id == target.session)?
        .blocks
        .iter()
        .find(|block| block.block_id == target.block && block.terminal())
}

pub(super) fn form_field(edit: &rune::TextEdit) -> El {
    text_input(edit, font(13.0, 400.0))
        .single_line()
        .align_y(rune::Align::Center)
        .h(34.0)
        .px(8.0)
        .fill(color(theme::FIELD))
        .color(color(theme::TEXT))
        .radius(4.0)
}

pub(super) fn selected_terminal(s: &State) -> Option<(&Session, &Block)> {
    s.snapshot.selected.as_ref().and_then(|target| {
        s.snapshot
            .sessions
            .iter()
            .find(|session| session.session_id == target.session)
            .and_then(|session| {
                session
                    .blocks
                    .iter()
                    .find(|block| block.block_id == target.block)
                    .map(|block| (session, block))
            })
    })
}

const TIGHT_TERMINAL_HEIGHT: f32 = 160.0;

fn tall_terminal_toolbar(s: &State, short_landscape: bool, touch: bool, height: f32) -> bool {
    touch
        && (height > SHORT_WORKSPACE_HEIGHT
            || (!s.today.open
                && short_landscape
                && height >= TIGHT_TERMINAL_HEIGHT
                && s.compact_terminal_keys == TerminalKeys::Closed))
}

pub(super) fn tight_terminal(short_landscape: bool, height: f32) -> bool {
    short_landscape && height < TIGHT_TERMINAL_HEIGHT
}

fn command_sheet_open(s: &State) -> bool {
    s.expanded_terminal_draft.as_ref()
        .is_some_and(|(review, target)| !review && s.snapshot.selected.as_ref() == Some(target))
}

pub(super) fn sheet_notice(s: &State) -> Option<&str> {
    #[cfg(collie_webview)]
    if s.html.open() {
        return None;
    }
    (!s.notice.is_empty() && (command_sheet_open(s) || s.draft_drag < 0.0))
        .then_some(s.notice.as_str())
}

fn work_column(
    s: &State,
    catalog: &crate::command_ui::Catalog<'_>,
    inline_shell_actions: Option<El>,
    touch_entry: bool,
    short_landscape: bool,
    touch_controls: bool,
    height: f32,
    folded: bool,
) -> El {
    #[cfg(collie_webview)]
    if s.html.open() {
        return crate::local_html::view_with_toolbar(s, touch_controls, folded);
    }
    let tall_toolbar = tall_terminal_toolbar(s, short_landscape, touch_controls, height);
    let tight = tight_terminal(short_landscape, height);
    let narrow = touch_controls && crate::command_ui::terminal_tools::narrow_touch_toolbar(s);
    let action = |control: El| {
        let control = if touch_controls {
            control.min_w(44.0)
        } else {
            control
        };
        if tall_toolbar {
            control.min_h(44.0)
        } else {
            control
        }
    };
    let retry = tight
        && s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| crate::terminal::composer::retry_needed(s, false, target));
    let mut controls = row()
        .key(if folded { "app-header" } else { "terminal-context-toolbar" })
        .on_layout_tx(crate::command_ui::pane_sizes::layout_terminal_toolbar)
        .w_full()
        .h(if folded || tall_toolbar { 44.0 } else { 30.0 })
        .px(if folded || narrow { 4.0 } else { 12.0 })
        .gap(if folded || narrow { 3.0 } else { 6.0 })
        .items_center()
        .fill(color(theme::CHROME));
    if folded {
        controls = controls
            .child(compact_drawer_button(s, Drawer::Sessions, "mobile-sessions", "Sessions", true))
            .child(crate::command_ui::terminal_switcher(s, catalog, retry));
        let report = s.snapshot.selected.as_ref()
            .is_some_and(|target| cfg!(collie_webview) && crate::reports::published(s, target).is_some());
        // Keep the action menu and Details fixed as the report becomes available.
        if !report && crate::terminal::shared_grid_needs_fit(s)
            && let Some(target) = s.snapshot.selected.clone()
        {
            let help = crate::command_ui::terminal_tools::resize_help(s);
            controls = controls.child(
                chrome_button("resize-terminal-fit", "Resize here", false, move |s, tx| {
                    crate::command_ui::terminal_tools::resize_here(s, &target, tx);
                })
                .label(&help).help(&help).px(4.0).h(44.0),
            );
        }
    } else {
        let context = if retry {
            terminal_retry_status(true)
        } else {
            crate::command_ui::terminal_context(s, catalog)
        };
        controls = controls.child(if narrow {
            context.clip_rounded(0.0)
        } else {
            context
        });
    }
    if let Some(target) = s.snapshot.selected.clone() {
        if !folded {
            controls = controls.children(
                crate::command_ui::inspector::terminal_requests(s, &target, narrow).map(action),
            );
        }
        #[cfg(collie_webview)]
        if crate::reports::published(s, &target).is_some() {
            let owner = target.clone();
            controls = controls.child(with_availability(
                action(
                    chrome_button("open-task-report", "Report", false, move |s, tx| {
                        if s.snapshot.selected.as_ref() != Some(&owner) {
                            return;
                        }
                        crate::local_html::show_task(s, &owner);
                        if tx.by_keys() && s.html.open() {
                            crate::local_html::focus_returned_report(s, tx);
                        }
                    })
                    .label("Open task report")
                    .help("Open the selected task’s report")
                    .press_on_return()
                    .px(if narrow || folded { 4.0 } else { 8.0 })
                    .h(if folded { 44.0 } else { 26.0 }),
                ),
                s.hq_worker.is_some(),
            ));
        }
        let layout_in_menu = folded || crate::command_ui::terminal_tools::layout_in_menu(s);
        if !layout_in_menu {
            controls = controls.children(crate::command_ui::split::restore_control(s).map(action));
        }
        if folded {
            let details = crate::command_ui::inspector::folded_requests(s).unwrap_or_else(|| {
                compact_drawer_button(s, Drawer::Details, "mobile-details", "Details", true)
            });
            controls = controls.child(details);
        }
        let trigger = crate::command_ui::terminal_tools::trigger(s, folded);
        controls = controls.child(if folded { trigger.size(44.0, 44.0) } else { action(trigger) });
        if !layout_in_menu {
            controls = controls.children(crate::command_ui::split::layers::trigger(s).map(action));
        }
        if s.snapshot.terminal_owned_elsewhere && !layout_in_menu {
            let take = target.clone();
            controls = controls.child(action(
                chrome_button("take-control", "Resize here", false, move |s, tx| {
                    crate::command_ui::terminal_tools::resize_here(s, &take, tx);
                })
                .press_on_return()
                .help(crate::command_ui::terminal_tools::resize_help(s))
                .h(26.0),
            ));
        }
    }
    let center = col()
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(controls.children(inline_shell_actions));
    let terminal = crate::command_ui::split::layout(
        s,
        catalog,
        crate::terminal::view(s, short_landscape || folded, tight),
    );
    let sheet_open = folded && command_sheet_open(s);
    center
        .child(if sheet_open { terminal.opacity(0.5) } else { terminal })
        .children(terminal_footer(s, short_landscape || folded, touch_controls, touch_entry))
}

fn terminal_footer(s: &State, short_landscape: bool, touch: bool, touch_entry: bool) -> Option<El> {
    use crate::terminal::search;

    if search::in_command(s) {
        // Find owns the input slot. A second Scrollback row would hide
        // the highlighted line on short screens.
        return if touch_entry {
            None
        } else {
            search::bar(s, None, touch.then_some(48.0))
        };
    }
    let frame = s.snapshot.frame.as_ref();
    let reading_history = frame.is_some_and(|frame| frame.reading_history);
    let shared;
    let status = if reading_history {
        Some("Scrollback")
    } else if s.snapshot.terminal_owned_elsewhere {
        shared = crate::command_ui::terminal_tools::shared_size(s)
            .map_or_else(|| "Shared terminal".to_owned(), |size| format!("Shared {size}"));
        Some(shared.as_str())
    } else if frame.is_none()
        && crate::terminal::last_screen(s).is_none()
        && s.snapshot.selected.is_some()
        && matches!(s.snapshot.connection, Connection::Online(_))
        && s.snapshot.terminal_error.is_none()
    {
        Some("Opening terminal")
    } else {
        None
    };
    let feedback = crate::command_ui::navigation::terminal_feedback(s);
    // Touch Find already owns the composer slot. Only the desktop layout
    // needs a permanent empty footer to keep Find from resizing the PTY.
    if feedback.is_none() && ((short_landscape && !reading_history) || (touch_entry && status.is_none())) {
        return None;
    }
    Some(row()
        .key("terminal-footer")
        .w_full()
        .h(search::COMMAND_BAR_HEIGHT)
        .px(12.0)
        .items_center()
        .gap(8.0)
        .fill(color(theme::PANEL))
        .children(status.map(|message| label(message).role("status").min_w(0.0).truncate()))
        .child(
            row()
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .h(26.0)
                .center()
                .clip_rounded(0.0)
                .children(feedback),
        )
        .children(reading_history.then(|| {
            chrome_button(
                "terminal-jump-live",
                "Back to live",
                false,
                crate::terminal::jump_live,
            )
            .press_on_return()
            .h(25.0)
            .px(8.0)
        })))
}

// A cached catalog belongs to the reconnecting server only. Other live
// servers must remain reachable from both the sidebar and the shell strip.
fn cached_catalog(s: &State) -> Option<&[Session]> {
    s.snapshot.cached_sessions.as_deref().filter(|_| {
        !crate::servers::multiple(s) || s.snapshot.sessions.is_empty()
    })
}

fn terminal_workspace(
    s: &State,
    session: Option<&Session>,
    catalog: &crate::command_ui::Catalog<'_>,
    cached: Option<&crate::command_ui::Catalog<'_>>,
    touch_entry: bool,
    touch_controls: bool,
    (short_landscape, height, folded, phone_composer): (bool, f32, bool, bool),
) -> El {
    let remembered = || {
        let target = s.snapshot.selected.as_ref()?;
        s.snapshot
            .cached_sessions
            .as_ref()?
            .iter()
            .find(|space| space.session_id == target.session)
    };
    let tab_space = session.or_else(|| cached.and_then(|_| remembered()));
    let (mut shell_tabs, mut inline_shell_actions) = crate::command_ui::tabs::view(
        s,
        tab_space,
        cached.unwrap_or(catalog),
        // Collapse the strip without changing the column width when
        // the inner display has little height above the keyboard.
        !short_landscape && !folded && !(phone_composer && height <= 430.0),
        touch_controls,
        tall_terminal_toolbar(s, short_landscape, touch_controls, height),
    );
    if folded {
        inline_shell_actions = None;
    }
    if cached.is_some() {
        shell_tabs = shell_tabs.map(El::inert);
        inline_shell_actions = inline_shell_actions.map(El::inert);
    }
    // The tab strip can appear after the selected terminal is already receiving input.
    #[cfg(collie_webview)]
    let touch_entry = touch_entry && !s.html.open();
    let work = work_column(
        s,
        if folded { cached.unwrap_or(catalog) } else { catalog },
        inline_shell_actions,
        touch_entry,
        short_landscape,
        touch_controls,
        height,
        folded,
    )
    .key("terminal-work-column");
    let touch_target = s.snapshot.selected.as_ref().filter(|_| touch_entry);
    workspace_pane(
        col()
            .key("workspace-terminal-pane")
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .h_full()
            .padding(1.0)
            .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
            // The tab strip and terminal are clipped to the pane's rounded corners, a
            // point inside them, so their square corners don't cover the focus ring there.
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .w_full()
                    .clip_rounded(PANE_RADIUS - 1.0)
                    .children(shell_tabs)
                    .child(if s.today.open {
                        work
                    } else {
                        crate::command_ui::companion::layout(s, work)
                    })
                    .children(
                        touch_target
                            .map(|target| {
                                compact_composer(
                                    s,
                                    false,
                                    target,
                                    short_landscape,
                                    tight_terminal(short_landscape, height),
                                    phone_composer.then_some(height),
                                )
                            }),
                    ),
            ),
    )
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    #[cfg(all(target_os = "android", collie_webview))]
    cx.reduced_motion(cx.system_reduced_motion() || crate::android_host::reduced_motion());
    view_for_device(s, cx, cfg!(target_os = "android"))
}

pub(super) fn view_for_device(s: &State, cx: &mut Cx<State>, phone: bool) -> El {
    if s.command.reduce_motion() { cx.reduced_motion(true); }
    let appearance = s.command.interface_theme();
    theme::install(appearance);
    let zoom = crate::command_ui::ui_scale::factor(s);
    cx.zoom(zoom);
    cx.foreground(color(theme::TEXT));
    cx.focus_ring(1.0, -1.0, color(theme::LINK));
    let mut viewport = cx.window_size();
    if viewport.0 <= 0.0 || viewport.1 <= 0.0 {
        viewport = (1360.0, 840.0);
    }
    // Rune reports the keyboard, cutouts and hinges in window points.
    let insets = content_insets(
        (viewport.0 * zoom, viewport.1 * zoom),
        cx.safe_area(),
        cx.keyboard_inset(),
        cx.display_features(),
    )
    .map(|inset| inset / zoom);
    #[cfg(all(target_os = "android", feature = "android-client"))]
    if !s.demo && s.android.editing {
        let content = if s.html.showing_local() {
            crate::local_html::view(s, true).on_key_preview(crate::local_html::key)
        } else {
            crate::android_connection::view(s)
        };
        let [top, right, bottom, left] = insets;
        return col()
            .key("android-server-setup")
            .on_mount(clear_drawer_gesture_region)
            .w_full()
            .h_full()
            .pt(top)
            .pr(right)
            .pb(bottom)
            .pl(left)
            .fill(color(theme::CANVAS))
            .child(content);
    }
    cx.help_look(
        rune::HelpLook::system(appearance.is_dark())
            .fill(color(theme::CHROME))
            .ink(color(theme::TEXT))
            .ring(1.0, color(theme::SELECTED))
            .font(font(11.5, 450.0).lh(16.0))
            .max_width(Some(420.0))
            .keycaps(
                color(theme::FIELD),
                color(theme::PROSE),
                type_scale::metadata().mono(),
                false,
            ),
    );
    let [top, right, bottom, left] = insets;
    let (outer_width, outer_height) = viewport;
    let width = (outer_width - left - right).max(0.0);
    let height = (outer_height - top - bottom).max(0.0);
    let workspace_inset = if height >= 720.0 {
        f32::from(crate::pane_resize::DIVIDER_THICKNESS)
    } else {
        0.5
    };
    let confirmation = crate::command_ui::navigation::header_confirmation(s, cx);
    let keyboard_open = cx.keyboard_inset() > 0.0;
    let compact = width < f32::from(crate::command_ui::pane_sizes::DOCK_WIDTH)
        || (keyboard_open && height <= SHORT_WORKSPACE_HEIGHT);
    let touch_controls = compact || phone || cx.touch_controls();
    let folded = phone
        && compact
        && width >= 280.0
        && (width < 540.0 || (keyboard_open && height <= SHORT_WORKSPACE_HEIGHT))
        && !s.today.open
        && !s.review.open
        && !s.epic.open
        && s.snapshot.selected.is_some();
    let content_bounds = [left, top, width, height];
    let feedback_anchor = if !s.epic.open
        && pane_tabs_replace_header(keyboard_open && height <= SHORT_WORKSPACE_HEIGHT, width)
    {
        if s.today.open {
            Some("compact-today-tabs")
        } else if s.review.open {
            Some("compact-review-tabs")
        } else {
            None
        }
    } else {
        None
    };
    let view = motion::hover(app(
        s,
        (folded, phone),
        compact,
        touch_controls,
        DrawerLayout {
            width,
            height,
            inset: workspace_inset,
            keyboard_open,
            mobile_navigation: folded || (phone && compact && width < 540.0),
            reduced_motion: cx.is_reduced_motion(),
        },
        cx.titlebar_inset(),
        confirmation,
    ))
        // Workspace controls can take these keys before the focused surface.
        .on_key_preview(|s: &mut State, event, tx| {
            crate::review_ui::patch_toolbar::android_back(s, event, tx)
                || crate::review_ui::agent_picker_back(s, event, tx)
                || crate::review_ui::questions_back(s, event, tx)
                || (crate::system_back::is_back(event) && tx.focus_within("compact-composer")
                    && ((tx.focus_within("draft-sheet-dock") && sheet_keys::back(s, tx))
                        || close_expanded_terminal_draft(s, tx)))
                || crate::command_ui::leader::preview(s, event, tx)
        })
        .on_layout_tx(crate::command_ui::pane_sizes::layout)
        .child(
            el().key(if compact {
                "compact-layout"
            } else {
                "wide-layout"
            })
            .pin(Some(0.0), None, Some(0.0), None)
            .size(0.0, 0.0)
            .on_mount(move |s: &mut State, tx| {
                s.compact_layout = compact;
                let restore_focus = if compact {
                    crate::epic_ui::take_menu_focus_trigger(s);
                    let sessions_menu = Drawer::Sessions.close_menu(s);
                    let details_menu = Drawer::Details.close_menu(s);
                    sessions_menu || details_menu
                } else {
                    s.restore_epic_tab_focus(tx);
                    Drawer::dismiss(s).is_some_and(|(drawer, had_menu)| {
                        had_menu
                            || tx.focus_within("compact-drawer")
                            || tx.focused().is_none_or(|key| {
                                matches!(key, "close-compact-drawer" | "workspace-command")
                                    || key == drawer.trigger()
                            })
                    })
                };
                if restore_focus && !crate::command_ui::workspace_overlay_open(s) {
                    let key = if s.snapshot.frame.is_some() { "terminal" } else { "show-finder" };
                    tx.focus_when_shown(key, tx.focus_visible());
                }
                #[cfg(collie_webview)]
                if compact
                    && s.html.in_review()
                    && s.review_detail_visible()
                    && crate::review_ui::take_menu_focus_trigger(s).is_some()
                {
                    crate::local_html::focus_returned_report(s, tx);
                }
                tx.instant();
            }),
        )
        .on_window_focus(|s: &mut State, focused, tx| {
            crate::command_ui::inspector::window_focus(s, focused);
            s.window_focused = Some(focused);
            if !focused {
                s.foreground_fit = None;
                s.touch_scroll.reset();
            } else if cfg!(target_os = "android") {
                tx.request_poll();
            }
            crate::terminal::cursor::window_focus(s, focused, tx);
            if focused && s.inspecting_pulls() {
                tx.wake_after(Duration::ZERO);
            }
        })
        .children(crate::notifications::toasts(s, cx, (width, height), insets))
        .children(crate::notifications::center(s, content_bounds, touch_controls).into_iter().flat_map(|center| [
            backdrop("notification-backdrop", content_bounds, 0.54, cx.is_reduced_motion()),
            center,
        ]))
        .children(
            crate::command_ui::split::layers::restoring(s)
                .or_else(|| crate::command_ui::navigation::notice(s, touch_controls)
                    .filter(|_| !folded || sheet_notice(s).is_none()))
                .or_else(|| {
                    crate::command_ui::navigation::feedback(
                        s,
                        confirmation.is_some() && (feedback_anchor.is_none() || s.review.open || phone),
                    )
                })
                .or_else(|| {
                    crate::terminal::file_upload::uploading(s).then(|| {
                        crate::command_ui::navigation::overlay_message("Uploading file to Rex…")
                    })
                })
                .or_else(|| {
                    crate::terminal::clipboard_image::uploading_here(s).then(|| {
                        crate::command_ui::navigation::overlay_message("Saving image on Rex…")
                    })
                })
                .map(|overlay| {
                    let overlay = if cx.is_reduced_motion() {
                        overlay
                    } else {
                        motion::feedback(overlay)
                    };
                    let overlay = overlay
                        .max_w((width - 16.0).clamp(0.0, 420.0))
                        .anchored_in("workspace-inset");
                    match feedback_anchor {
                        Some(tabs) => overlay.anchored_fit(tabs, Side::Bottom, Align::Center, 4.0),
                        None => overlay,
                    }
                }),
        )
        .children(crate::command_ui::terminal_tools::popover(s, touch_controls, folded))
        .children(crate::command_ui::sidebar::menu(s, touch_controls))
        .children(crate::command_ui::inspector::panel_options(s, touch_controls))
        .children(crate::command_ui::split::layers::popover(s))
        .children(crate::review_ui::patch_toolbar::popover(s, cx, content_bounds, touch_controls))
        .children(crate::review_ui::queue_picker(s, height, touch_controls))
        .children(crate::review_ui::detail_tools::menu(s))
        .children(crate::today_ui::brief_actions_menu(s, touch_controls, height))
        .children(crate::command_ui::leader::hint(s, width))
        .children(dialog_layers(s, content_bounds, touch_controls, cx.is_reduced_motion()));
    let view = view.children(popup_menu(s, appearance, touch_controls, content_bounds));
    #[cfg(collie_webview)]
    let view = view.children(crate::local_html::cover_watch(s));
    #[cfg(target_os = "android")]
    let view = view.children((!compact || !drawer_swipes_available(s)).then(|| {
        el().key("reset-drawer-gesture-region")
            .pin(Some(0.0), Some(0.0), None, None)
            .size(0.0, 0.0)
            .on_mount(clear_drawer_gesture_region)
    }));
    if insets.iter().any(|inset| *inset > 0.0) {
        view.pt(top).pr(right).pb(bottom).pl(left)
    } else {
        view
    }
}

fn content_insets(
    (width, height): (f32, f32),
    [mut top, mut right, mut bottom, mut left]: [f32; 4],
    keyboard: f32,
    features: &[rune::DisplayFeature],
) -> [f32; 4] {
    fn avoid_hinge(start: f32, end: f32, hinge_start: f32, hinge_end: f32) -> (f32, f32) {
        if start >= end || hinge_start >= end || hinge_end <= start {
            return (start, end);
        }
        // An inset can hide part of a hinge while the rest still obscures the app.
        let before = hinge_start.max(start);
        let after = hinge_end.min(end);
        if before - start >= end - after {
            (start, before)
        } else {
            (after, end)
        }
    }

    bottom = bottom.max(keyboard);
    // A flat crease leaves one continuous canvas. A separating hinge needs
    // contiguous space for the terminal and the focused controls.
    for feature in features.iter().filter(|feature| feature.is_separating()) {
        let [x, y, w, h] = feature.bounds;
        match feature.orientation {
            rune::DisplayFeatureOrientation::Vertical => {
                let (start, end) = avoid_hinge(left, width - right, x, x + w);
                left = start;
                right = width - end;
            }
            rune::DisplayFeatureOrientation::Horizontal => {
                let (start, end) = avoid_hinge(top, height - bottom, y, y + h);
                top = start;
                bottom = height - end;
            }
            _ => {}
        }
    }
    [top, right, bottom, left]
}

const WORKSPACE_TAB_HEIGHT: f32 = 30.0;
const HEADER_HEIGHT: f32 = 40.0;
const CONNECTION_IN_DRAWER_WIDTH: f32 = 252.0;
const NOTIFICATIONS_IN_DRAWER_WIDTH: f32 = 200.0;
pub(super) const SHORT_WORKSPACE_HEIGHT: f32 = 260.0;

// Keep browsing separate from activation so a neighboring tab can retain keyboard
// focus while the current workspace or Rex terminal stays open.
pub(super) fn browse_tabs(
    keys: &[impl AsRef<str>],
    event: &KeyEvent,
    tx: &mut Tx,
    scroll: Option<&str>,
) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let Some(index) = keys
        .iter()
        .position(|key| tx.focused() == Some(key.as_ref()))
    else {
        return false;
    };
    let count = keys.len();
    let next = match event.key {
        Key::Left | Key::Up => (index + count - 1) % count,
        Key::Right | Key::Down => (index + 1) % count,
        Key::Home => 0,
        Key::End => count - 1,
        _ => return false,
    };
    let target = keys[next].as_ref();
    tx.focus(target, true);
    if let Some(scroll) = scroll {
        tx.scroll_into_view_in(scroll, target);
    }
    tx.live_only();
    true
}

pub(super) const COMPACT_PANE_NAV_WIDTH: f32 = 80.0;

pub(super) fn pane_tabs_replace_header(short_landscape: bool, width: f32) -> bool {
    // A vertical tab rail leaves the work area too narrow when the keyboard is open.
    short_landscape && width < 280.0
}

pub(super) fn compact_pane_tabs(
    key: &'static str,
    label: &str,
    keys: Vec<&'static str>,
    short_landscape: bool,
) -> El {
    let tabs = if short_landscape {
        col()
            .w(COMPACT_PANE_NAV_WIDTH)
            .h_full()
            .min_h(0.0)
            .gap(1.0)
            .orientation(rune::Orientation::Vertical)
            .fill(color(theme::CHROME))
            .scroll(rune::ScrollSpec { stick_bottom: false })
    } else {
        row()
            .w_full()
            .gap(4.0)
            .orientation(rune::Orientation::Horizontal)
    };
    tabs.key(key)
        .role("tablist")
        .label(label)
        .focus_group()
        .on_key(move |_: &mut State, event, tx| {
            browse_tabs(&keys, event, tx, short_landscape.then_some(key))
        })
        .px(6.0)
}

pub(super) fn compact_pane_layout(tabs: El, content: El, short_landscape: bool) -> El {
    let workspace = if short_landscape {
        row()
            .h_full()
            .child(tabs)
            .child(content.w(0.0).grow(1.0).min_w(0.0).h_full())
    } else {
        col().child(tabs).child(content)
    };
    workspace.w_full().min_h(0.0)
}

#[derive(Clone, Copy, PartialEq)]
enum TabSpace {
    Regular,
    Tight,
    Paired,
    Scroll,
}

impl TabSpace {
    fn drawer(width: f32, height: f32) -> Self {
        if width >= 255.0 {
            Self::Regular
        } else if width >= 208.0 {
            Self::Tight
        } else if height > SHORT_WORKSPACE_HEIGHT && width >= 132.0 {
            Self::Paired
        } else {
            Self::Scroll
        }
    }
}

fn workspace_tabs(s: &State, compact: bool, touch: bool, space: TabSpace) -> El {
    let tight = space != TabSpace::Regular;
    let paired = space == TabSpace::Paired && s.hq_expected();
    let height = controls::target_size(touch, WORKSPACE_TAB_HEIGHT);
    let tab = |key: &str, title: &str, current: bool, action: fn(&mut State, &mut Tx)| {
        let today = key == "show-today";
        let counts = s.attention.today_counts.as_ref().filter(|_| today);
        let pending = counts
            .filter(|data| data.error.is_none() && data.slice > 0)
            .map(|data| data.slice);
        let mut control = motion::press(col())
            .key(key)
            .role("tab")
            .label(pending.map_or_else(
                || title.to_owned(),
                |count| format!("{title}, {count} to triage"),
            ))
            .focusable(true)
            .focus_selected(current)
            .press_on_return()
            .on_press_tx(crate::journal::press("workspace-tab", action))
            .h(height)
            .min_w(if touch { 44.0 } else { 0.0 })
            .radius(4.0)
            .fill(if current {
                color(theme::PANEL)
            } else {
                Color::TRANSPARENT
            })
            .hover(color(theme::BORDER))
            .child(
                row()
                    .grow(1.0)
                    .px(if tight {
                        2.0
                    } else if compact {
                        8.0
                    } else {
                        11.0
                    })
                    .items_center()
                    .justify_center()
                    .gap(4.0)
                    .child(
                        // As wide as the bold, selected label, so selecting a tab never
                        // moves the tabs after it.
                        text(title)
                            .w(rune::text::measure(title, &[], font(12.0, 650.0), None)
                                .0
                                .ceil())
                            .align(Align::Center)
                            .font(font(12.0, if current { 650.0 } else { 500.0 }))
                            .color(color(if current { theme::TEXT } else { theme::MUTED })),
                    )
                    // The count shows whether or not its tab is selected, so clicking
                    // doesn't resize the tab; with no count the label stays centred.
                    .children(pending.filter(|_| !tight).map(|count| {
                        text(if count > 99 {
                            "99+".into()
                        } else {
                            count.to_string()
                        })
                        .key("today-remaining-count")
                        .font(font(10.0, 550.0).mono())
                        .color(color(theme::MUTED))
                    })),
            )
            .child(
                el().key(format!("{key}/underline"))
                    .w_full()
                    .h(2.0)
                    .fill(color(theme::ACCENT))
                    .animated_changes()
                    .opacity(if current { 1.0 } else { 0.0 })
                    .opacity_motion(motion::indicator(current)),
            );
        if let Some(counts) = counts {
            control = control.help(counts.error.clone().unwrap_or_else(|| {
                format!(
                    "{} to triage · {} from the brief · {} open inbox items · {} FYIs",
                    counts.slice, counts.brief, counts.open, counts.fyi,
                )
            }));
        }
        if paired { control.w_frac(0.5) } else { control }
    };
    let command = !s.today.open && !s.review.open && !s.epic.open;
    let command_key = if s.today.open {
        "today-command"
    } else if s.review.open {
        "review-back"
    } else {
        "workspace-command"
    };
    let keys = [command_key, "show-today", "show-review", "show-epic"];
    let count = if s.hq_expected() { keys.len() } else { 1 };
    let mut tabs = row()
        .key("workspace-tabs")
        .role("tablist")
        .label("Workspaces")
        .focus_group()
        .on_key(move |_: &mut State, event, tx| {
            if paired && matches!(event.key, Key::Up | Key::Down) {
                let column = usize::from(matches!(tx.focused(), Some("show-today" | "show-epic")));
                return browse_tabs(&[keys[column], keys[column + 2]], event, tx, None);
            }
            browse_tabs(&keys[..count], event, tx, (space == TabSpace::Scroll).then_some("workspace-tabs"))
        })
        .h(height)
        .gap(if tight { 1.0 } else { 3.0 })
        .child(tab(
            command_key,
            "Command",
            command,
            |s, tx| {
                Drawer::dismiss(s);
                crate::command_ui::navigation::command(s, tx);
            },
        ));
    if s.hq_expected() {
        tabs = tabs
            .child(tab("show-today", "Today", s.today.open, |s, tx| {
                Drawer::dismiss(s);
                s.set_notification_center_open(false);
                if !s.today.open {
                    s.back_to_today(tx);
                }
            }))
            .child(tab("show-review", "Review", s.review.open, |s, tx| {
                Drawer::dismiss(s);
                s.set_notification_center_open(false);
                if !s.review.open {
                    s.show_review(tx);
                }
            }))
            .child(tab("show-epic", "Epic", s.epic.open, |s, tx| {
                Drawer::dismiss(s);
                s.set_notification_center_open(false);
                s.show_epic(tx);
            }));
    }
    // Keep labels and touch targets inside a narrow folded drawer. With
    // the keyboard up, preserve a full row of content beneath the switcher.
    if paired {
        tabs.w_full().h(height * 2.0).gap(0.0).flex_wrap()
    } else if space == TabSpace::Scroll {
        tabs.w_full().scroll_x().scroll_edge_fade(8.0).scroll_margin(8.0)
    } else {
        tabs
    }
}

#[derive(Clone, Copy)]
struct DrawerLayout {
    width: f32,
    height: f32,
    inset: f32,
    keyboard_open: bool,
    mobile_navigation: bool,
    reduced_motion: bool,
}

/// The window's top row also holds the window buttons (`main`'s `Chrome` places them in
/// its middle) and moves the window, as a titlebar would, so there is no title strip above
/// it. `titlebar` is how far the buttons reach in from the leading edge: 0 in full screen.
fn app(
    s: &State,
    (folded, phone): (bool, bool),
    touch_layout: bool,
    touch_controls: bool,
    drawers: DrawerLayout,
    titlebar: f32,
    confirmation: Option<&str>,
) -> El {
    // Review has no Sessions or Details drawer buttons in this row.
    let review = s.review.open && !s.today.open && !s.epic.open;
    let DrawerLayout { width, height, keyboard_open, mobile_navigation, .. } = drawers;
    let short_review = review && height <= SHORT_WORKSPACE_HEIGHT;
    let inline_width = if review { 400.0 } else { 540.0 };
    let narrow_keyboard =
        keyboard_open && height <= SHORT_WORKSPACE_HEIGHT && width < inline_width;
    let landscape_header = touch_layout
        && ((width >= 540.0 && height <= 430.0)
            || (short_review && width >= 400.0)
            || narrow_keyboard);
    let short_landscape = landscape_header && height <= SHORT_WORKSPACE_HEIGHT;
    let short_dialog = touch_layout && height < 220.0
        && crate::command_ui::workspace_dialog_open(s);
    let terminal_touch_entry = (phone || touch_layout) && !short_dialog;
    // Unfolding mid-draft must not turn Return from a newline into Send,
    // or turn a key being reordered into a live terminal keystroke.
    // Below the single-bar breakpoint, the second header needs the
    // height occupied by the sheet handle. Keep the inline keyboard.
    let phone_composer = phone && (width >= 280.0
        || command_sheet_open(s) || s.sheet_key_edit != sheet_keys::Editing::Off);
    let short_terminal = short_landscape || short_dialog;
    let compact_header = width
        < if cfg!(target_os = "macos") {
            1060.0
        } else {
            960.0
        };
    let narrow_header = width < 600.0 || (touch_controls && width < 850.0);
    let online = matches!(s.snapshot.connection, Connection::Online(_));
    let padding = if compact_header { 10.0 } else { 12.0 };
    let header_action = |button: El| {
        if touch_controls {
            button.min_w(44.0).min_h(44.0)
        } else {
            button
        }
    };
    let mut header = row()
        .key("app-header")
        .h(if touch_controls { 48.0 } else { HEADER_HEIGHT })
        .w_full()
        .px(padding)
        .gap(if compact_header { 3.0 } else { 4.0 })
        .fill(color(theme::CHROME))
        .items_center()
        .window_drag()
        .children((titlebar > 0.0).then(|| el().w(titlebar + 16.0 - padding)))
        .children(s.logo.view())
        .children((!narrow_header).then(|| {
            text("Collie")
                .font(type_scale::title())
                .color(color(theme::TEXT))
                .pl(5.0)
        }));
    if let Some(profile) = s.profile.as_ref().filter(|_| !narrow_header) {
        header = header.child(
            row()
                .key("active-profile")
                .role("status")
                .label(format!("Profile {profile}"))
                .h(23.0)
                .max_w(if compact_header { 76.0 } else { 100.0 })
                .px(7.0)
                .items_center()
                .radius(4.0)
                .fill(color(theme::FIELD))
                .child(
                    text(profile)
                        .font(font(11.0, 550.0))
                        .color(color(theme::PROSE))
                        .truncate()
                        .help_when_truncated(profile),
                ),
        );
    }
    let header = header
        .child(el().w(if compact_header { 8.0 } else { 16.0 }))
        .child(workspace_tabs(s, compact_header, touch_controls, TabSpace::Regular))
        .child(header_status(s, confirmation))
        .child(header_action(crate::connection_ui::status_button(
            s,
            compact_header,
            narrow_header,
        )))
        .children((!touch_controls && !compact_header).then(|| {
            crate::usage_ui::button().h(28.0).help("Check agent account limits")
        }))
        .child(header_action(
            crate::command_ui::finder_button().preserve_focus_on_press(cfg!(target_os = "android")),
        ))
        .child(header_action(crate::command_ui::shortcuts::toolbar_button()))
        .children(crate::notifications::toolbar(s, touch_controls));
    let header = if touch_layout {
        compact_header_view(s, landscape_header, narrow_keyboard, width, confirmation, mobile_navigation)
    } else {
        header
    };
    let panes_in_header = pane_tabs_replace_header(short_landscape, width);
    if s.epic.open {
        let header = if touch_layout {
            header
        } else {
            header.child(header_action(crate::epic_ui::panels_button(s)))
        };
        return workspace_page(
            s, Some(header),
            crate::epic_ui::view(
                s, compact_header, touch_layout, touch_controls,
                crate::epic_ui::GraphLayout::fit(width, height, short_landscape, mobile_navigation),
                mobile_navigation,
            ),
            drawers,
        )
            .children(crate::epic_ui::panels_menu(s, touch_controls));
    }
    if s.today.open {
        return workspace_page(
            s, (mobile_navigation || !panes_in_header).then_some(header),
            crate::today_ui::view(
                s,
                || terminal_workspace(
                    s,
                    selected_terminal(s).map(|(session, _)| session),
                    &crate::command_ui::Catalog::new(s),
                    None,
                    terminal_touch_entry,
                    touch_controls,
                    (short_terminal, height, false, phone_composer),
                ),
                touch_layout,
                touch_controls,
                short_landscape && !panes_in_header,
                (width, height),
                mobile_navigation,
            ),
            drawers,
        );
    }
    let header = if touch_layout {
        header
    } else {
        crate::review_ui::toolbar(s, header)
    };
    if s.review.open {
        // At high zoom two rows of Find controls and a code row must still
        // fit above the IME. Close or Back restores both navigation surfaces.
        let hide_for_find = keyboard_open && height < 160.0 && s.patch_search_visible();
        return workspace_page(
            s, ((mobile_navigation || !panes_in_header) && !hide_for_find).then_some(header),
            crate::review_ui::view(
                s,
                (width, height),
                touch_layout,
                touch_controls,
                short_landscape,
                mobile_navigation,
                (panes_in_header && !mobile_navigation).then(|| header_status(s, confirmation).h(44.0)),
            ),
            drawers,
        );
    }

    let selected = selected_terminal(s);
    let model = crate::command_ui::Catalog::new(s);
    let cached = cached_catalog(s)
        .map(|sessions| crate::command_ui::Catalog::from_sessions(s, sessions));
    let header = if touch_layout {
        header
    } else if crate::command_ui::pane_sizes::side_panels_hidden(s) {
        header.child(header_action(crate::command_ui::pane_sizes::restore_button()))
    } else {
        use crate::command_ui::{pane_sizes::Pane, panel_button};
        header
            .child(header_action(panel_button(s, Pane::Sidebar, touch_controls && width >= 900.0)))
            .child(header_action(panel_button(s, Pane::Inspector, touch_controls)))
    };
    let center = terminal_workspace(
        s,
        selected.map(|(session, _)| session),
        &model,
        cached.as_ref(),
        terminal_touch_entry,
        touch_controls,
        (short_terminal, height, folded, phone_composer),
    );
    let sidebar_touch_targets = touch_controls && !phone && !touch_layout;
    let sidebar = |width| {
        let view = if let Some(cached) = &cached {
            crate::command_ui::sidebar(s, cached, online, width, sidebar_touch_targets).inert()
        } else {
            crate::command_ui::sidebar(s, &model, online, width, sidebar_touch_targets)
        };
        workspace_pane(view)
    };
    if touch_layout {
        return col()
            .key("root")
            .instant_changes()
            .w_full()
            .h_full()
            .fill(color(theme::CANVAS))
            .children((!folded).then_some(header))
            .child(inset_workspace(
                touch_workspace(s, center, "command-workspace", drawers),
                "command-content", drawers,
            ));
    }
    let (sidebar_width, inspector_width) = crate::command_ui::pane_sizes::layout_widths(s, width);
    let mut workspace = row()
        .key("command-workspace")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .children((sidebar_width > 0.0).then(|| sidebar(sidebar_width)))
        .children((sidebar_width > 0.0).then(|| {
            crate::command_ui::pane_sizes::handle(crate::command_ui::pane_sizes::Pane::Sidebar)
        }))
        .child(center);
    if inspector_width > 0.0 {
        workspace = workspace
            .child(crate::command_ui::pane_sizes::handle(
                crate::command_ui::pane_sizes::Pane::Inspector,
            ))
            .child(workspace_pane(crate::command_ui::inspector::view(
                s,
                &model,
                online,
                inspector_width,
                height,
                touch_controls,
            )));
    }
    col()
        .key("root")
        .instant_changes()
        .w_full()
        .h_full()
        .fill(color(theme::CANVAS))
        .child(header)
        .child(inset_workspace(workspace, "command-content", drawers))
}

fn workspace_page(
    s: &State,
    header: Option<El>,
    content: El,
    drawers: DrawerLayout,
) -> El {
    let root = col().key("root").instant_changes().w_full().h_full().fill(color(theme::CANVAS));
    let page = if s.epic.open {
        "epic-content"
    } else if s.today.open {
        "today-content"
    } else {
        "review-content"
    };
    let content = inset_workspace(content, page, drawers);
    if drawers.mobile_navigation {
        let page = col().w_full().min_h(0.0).grow(1.0).children(header).child(content);
        root.child(touch_workspace(s, page, "mobile-navigation-workspace", DrawerLayout { inset: 0.0, ..drawers }))
    } else {
        root.children(header).child(content)
    }
}

fn touch_workspace(
    s: &State,
    center: El,
    key: &str,
    drawers: DrawerLayout,
) -> El {
    let DrawerLayout { width, height, inset: workspace_inset, keyboard_open, mobile_navigation: navigation_in_drawer, reduced_motion } = drawers;
    let online = matches!(s.snapshot.connection, Connection::Online(_));
    let peek = s.drawer_drag.filter(|_| drawer_swipes_available(s));
    let drawer = s.compact_drawer.or(peek.map(|(side, _)| side)).map(|drawer| {
        let close_size = 44.0;
        let inset = if workspace_inset >= 1.0 { 2.0 * workspace_inset } else { 0.0 };
        let connection_in_drawer =
            (navigation_in_drawer || width < CONNECTION_IN_DRAWER_WIDTH) && drawer == Drawer::Details;
        let notifications_in_drawer =
            (navigation_in_drawer || width < NOTIFICATIONS_IN_DRAWER_WIDTH) && drawer == Drawer::Details;
        let width = (width - inset - close_size).clamp(0.0, 320.0);
        let edges = |near, far| match drawer {
            Drawer::Sessions => (near, far),
            Drawer::Details => (far, near),
        };
        // A folded pane above the keyboard needs room for a full search
        // result. The workspace switcher returns as soon as the IME closes.
        let tight_epic_search = s.epic.open && keyboard_open && height < 224.0;
        let panel = match drawer {
            Drawer::Sessions if navigation_in_drawer && s.epic.open => crate::epic_ui::mobile_sidebar(s, width, tight_epic_search),
            Drawer::Sessions if navigation_in_drawer && s.today.open => crate::today_ui::mobile_sidebar(s),
            Drawer::Sessions if navigation_in_drawer && s.review.open => crate::review_ui::mobile_sidebar(s, width),
            Drawer::Sessions => {
                let cached = cached_catalog(s);
                let model = cached.map_or_else(
                    || crate::command_ui::Catalog::new(s),
                    |sessions| crate::command_ui::Catalog::from_sessions(s, sessions),
                );
                let sidebar = crate::command_ui::sidebar(s, &model, online, width, false);
                workspace_pane(if cached.is_some() { sidebar.inert() } else { sidebar })
            }
            Drawer::Details => workspace_pane(crate::command_ui::inspector::view(
                s, &crate::command_ui::Catalog::new(s), online, width, height, true,
            )),
        };
        let visible = match s.drawer_drag {
            Some((side, travel)) if side == drawer && peek.is_some() => travel.min(width),
            Some((side, travel)) if side == drawer => (width - travel).max(0.0),
            _ => width,
        };
        let (left, right) = edges(Some(visible - width), None);
        let (title, caption) = match drawer {
            Drawer::Sessions if navigation_in_drawer && s.epic.open => ("Epics", "Close epic index"),
            Drawer::Sessions if navigation_in_drawer && s.today.open => ("Today", "Close Today sidebar"),
            Drawer::Sessions if navigation_in_drawer && s.review.open => ("Review queue", "Close review queue"),
            Drawer::Sessions => ("Sessions", "Close Sessions"),
            Drawer::Details => ("Details", "Close Details"),
        };
        // Keep Close outside the scroll area even when a hinge and interface
        // scaling leave fewer than four touch targets across the drawer.
        let usage = drawer == Drawer::Details;
        let actions = [connection_in_drawer, notifications_in_drawer, usage]
            .into_iter().filter(|show| *show).count();
        let tight = width < 116.0 + 48.0 * actions as f32;
        let header = row()
            .key("compact-drawer-header")
            // Keep list and inspector gestures local. The header yields to
            // its inner toolbar scroller on particularly narrow screens.
            .claims_drag_axis(true)
            .on_drag(move |s: &mut State, drag, tx| drawer.drag(s, drag, tx, true))
            .w_full()
            .h(close_size)
            .gap(if tight { 0.0 } else { 4.0 })
            .pl(if tight { 0.0 } else { 12.0 })
            .pr(if tight { 0.0 } else { 4.0 })
            .items_center()
            .fill(color(theme::CHROME))
            .children((!tight || actions == 0).then(|| label(title).key("compact-drawer-title").grow(1.0).min_w(0.0).truncate()))
            .children((actions > 0).then(|| {
                let tools = row().key("compact-drawer-tools").items_center()
                    .children(connection_in_drawer.then(|| {
                        crate::connection_ui::status_button(s, true, true).size(44.0, 44.0)
                    }))
                    .children(notifications_in_drawer.then(|| crate::notifications::toolbar(s, true)).flatten())
                    .children(usage.then(|| {
                        crate::usage_ui::button().h(close_size).min_w(close_size)
                    }));
                if tight {
                    tools.grow(1.0).min_w(0.0).w(0.0).scroll_x()
                } else {
                    tools.gap(4.0)
                }
            }))
            .child(
                chrome_button("close-compact-drawer", "×", false, move |s, tx| {
                    drawer.toggle(s, tx)
                })
                .size(close_size, close_size)
                .label(caption)
                .help(caption),
            );
        let edge = if drawer == Drawer::Sessions { -1.0 } else { 1.0 };
        let slide = edge * visible;
        // Rune otherwise reduces a slide to an in-place crossfade, leaving
        // both the outgoing drawer and incoming workspace text readable.
        let (settle, leave): (rune::Anim, rune::Anim) = if reduced_motion {
            (rune::Anim::INSTANT, rune::Anim::INSTANT)
        } else {
            (
                panel_settle().into(),
                motion::panel_exit().into(),
            )
        };
        let panel = col()
            .key("compact-drawer")
            .pin(left, Some(0.0), right, Some(0.0))
            .w(width)
            .fill(color(theme::PANEL))
            .animated_changes()
            .frame_motion(settle)
            .transition(rune::Transition::offset(slide, 0.0).fade_last(0.01))
            .transition_motion(settle, leave)
            .child(
                // The drawer owns the slide. instant_changes covers descendants,
                // but this wrapper would still get Rune's own entrance fade.
                col().w_full().grow(1.0).min_h(0.0).instant_changes()
                    .transition(rune::Transition::none())
                    .child(header)
                    .child(divider())
                    .children((navigation_in_drawer && drawer == Drawer::Sessions && !tight_epic_search)
                        .then(|| workspace_tabs(s, true, true, TabSpace::drawer(width, height))))
                    .child(panel.w_full().grow(1.0).min_h(0.0)),
            );
        let scrim = el()
            .key("compact-drawer-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .a11y_hidden()
            .inert()
            .fill(color(theme::SCRIM).alpha(0.48))
            .animated_changes()
            .opacity(visible / width.max(1.0))
            .opacity_motion(settle)
            .transition(rune::Transition::opacity())
            .transition_motion(settle, leave);
        let (left, right) = edges(Some(width), Some(0.0));
        let dismiss = el()
            .key("compact-drawer-dismiss")
            .pin(left, Some(0.0), right, Some(0.0))
            .a11y_hidden()
            .on_press_tx(move |s: &mut State, tx| drawer.toggle(s, tx));
        if peek.is_some() {
            [scrim, dismiss.inert(), panel.inert().a11y_hidden()]
        } else {
            // Leaving a focused workspace heading can trigger an instant poll
            // in the same frame as the tap. Keep only the entrance animated.
            // A drag peek above must still track the finger immediately.
            [scrim.enter_in_instant(), dismiss, panel.enter_in_instant()]
        }
    });
    let center = if s.compact_drawer.is_some() {
        center.inert()
    } else {
        center
    };
    let workspace = col()
        .key(key)
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .child(center)
        .child(col()
            .key("compact-drawer-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .clip_rounded(0.0)
            .children(drawer.into_iter().flatten()));
    if drawer_swipes_available(s) {
        let workspace = workspace
            .on_edge_drag(rune::SwipeEdge::Left, DRAWER_SWIPE_EDGE, |s, drag, tx| {
                Drawer::Sessions.drag(s, drag, tx, false)
            })
            .on_edge_drag(rune::SwipeEdge::Right, DRAWER_SWIPE_EDGE, |s, drag, tx| {
                Drawer::Details.drag(s, drag, tx, false)
            });
        #[cfg(target_os = "android")]
        let workspace = workspace.child(
            el().key("drawer-gesture-region")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .inert()
                .on_layout_tx(|s: &mut State, bounds, tx| {
                    let scale = crate::command_ui::ui_scale::factor(s);
                    let [x, y, w, h] = bounds.map(|dim| dim * scale);
                    crate::android_host::drawer_gesture_region(Some([
                        x,
                        y,
                        w,
                        h,
                        DRAWER_SWIPE_EDGE * scale,
                    ]));
                    tx.live_only();
                }),
        );
        workspace
    } else {
        workspace
    }
}

fn header_status(s: &State, confirmation: Option<&str>) -> El {
    row()
        .key(crate::command_ui::navigation::HEADER_STATUS_SLOT)
        .w(0.0)
        .min_w(0.0)
        .grow(1.0)
        .h(32.0)
        .center()
        .clip_rounded(0.0)
        .children(crate::command_ui::navigation::header_feedback(s, confirmation))
}

pub(super) fn workspace_title(workspace: &str) -> El {
    text(workspace)
        .key("workspace-title")
        .font(font(13.0, 600.0))
        .color(color(theme::TEXT))
        .truncate()
}

fn compact_header_view(
    s: &State,
    single_row: bool,
    narrow_keyboard: bool,
    width: f32,
    confirmation: Option<&str>,
    mobile_navigation: bool,
) -> El {
    let command = !s.today.open && !s.review.open && !s.epic.open;
    let icon_drawers = mobile_navigation || width < 300.0;
    let connection_in_drawer = mobile_navigation || (command && width < CONNECTION_IN_DRAWER_WIDTH);
    let notifications_in_drawer = mobile_navigation || (command && width < NOTIFICATIONS_IN_DRAWER_WIDTH);
    let mut navigation = row()
        .key("compact-actions")
        .w_full()
        .h(if single_row { 44.0 } else { 48.0 })
        .px(if connection_in_drawer { 4.0 } else { 6.0 })
        .gap(if connection_in_drawer { 2.0 } else { 4.0 })
        .items_center();
    if command || mobile_navigation {
        let caption = if s.epic.open {
            "Epic index"
        } else if s.today.open {
            "Today sidebar"
        } else if s.review.open {
            "Review queue"
        } else {
            "Sessions"
        };
        navigation = navigation.child(compact_drawer_button(
            s,
            Drawer::Sessions,
            "mobile-sessions",
            caption,
            icon_drawers,
        ));
    }
    // A hinge and 125% scaling can leave room for just the three
    // navigation targets. The terminal context still shows the task.
    if (mobile_navigation && (!command || width >= 224.0)) || (narrow_keyboard && !command) {
        let workspace = if s.epic.open {
            "Epic"
        } else if s.today.open {
            "Today"
        } else if s.review.open {
            "Review"
        } else {
            "Command"
        };
        let today_tabs = mobile_navigation && s.today.open && width >= 280.0;
        let padding = if today_tabs && width < 320.0 {
            navigation = navigation.gap(1.0);
            0.0
        } else {
            8.0
        };
        navigation = navigation.child(workspace_title(workspace).px(padding));
        if today_tabs {
            navigation = navigation.child(crate::today_ui::mobile_tabs(s, width));
        }
    }
    navigation = navigation
        .child(header_status(s, confirmation))
        .children((!connection_in_drawer).then(|| {
            crate::connection_ui::status_button(s, true, true)
                .h(44.0)
                .w(44.0)
        }))
        .child(
            crate::command_ui::finder_button()
                .preserve_focus_on_press(true)
                .h(44.0)
                .w(44.0),
        )
        .children(
            (!notifications_in_drawer)
                .then(|| crate::notifications::toolbar(s, true))
                .flatten(),
        );
    if command || mobile_navigation {
        navigation = navigation.child(compact_drawer_button(
            s,
            Drawer::Details,
            "mobile-details",
            "Details",
            icon_drawers,
        ));
    }
    let tabs = || workspace_tabs(s, true, true, if width < 280.0 { TabSpace::Tight } else { TabSpace::Regular });
    let header = match (narrow_keyboard || mobile_navigation, single_row) {
        (true, _) => navigation,
        (false, true) => row()
            .h(44.0)
            .pl(6.0)
            .items_center()
            .child(tabs())
            .child(navigation.w(0.0).min_w(0.0).grow(1.0)),
        (false, false) => col().child(navigation).child(tabs()),
    };
    header.key("app-header").w_full().fill(color(theme::CHROME))
}

pub(super) fn compact_drawer_button(
    s: &State,
    drawer: Drawer,
    key: &'static str,
    caption: &str,
    icon_only: bool,
) -> El {
    let shown = s.compact_drawer == Some(drawer);
    let drawer_button = chrome_button(
        key,
        if icon_only { "" } else { caption },
        shown,
        move |s, tx| drawer.toggle(s, tx),
    )
    .h(44.0)
    .min_w(44.0)
    .label(caption)
    .expanded(shown);
    if icon_only && drawer == Drawer::Sessions {
        let lines = [3.0, 8.0, 13.0].into_iter().fold(rune::Shape::new(), |shape, y| {
            shape.line([1.0, y], [15.0, y], 1.5, rune::LineCap::Round, color(theme::TEXT))
        });
        drawer_button.w(44.0).help(caption).child(rune::canvas(lines).size(16.0, 16.0))
    } else if icon_only {
        crate::command_ui::panel_icon(drawer_button, drawer == Drawer::Sessions, shown)
            .w(44.0)
            .help(caption)
    } else {
        drawer_button
    }
}

fn terminal_draft_field(
    key: &str,
    name: &str,
    placeholder: &str,
    draft: &rune::TextEdit,
    target: &Target,
    review: bool,
    submit: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let input_target = target.clone();
    let changed_target = target.clone();
    text_input(draft, draft_sheet::draft_font())
        .key(key)
        .label(name)
        .placeholder(placeholder, color(theme::MUTED))
        .align_y(Align::Center)
        .w_full()
        .min_w(0.0)
        .min_h(44.0)
        .px(10.0)
        .py(5.0)
        .wrap_anywhere()
        .reveal_caret_on_focus(true)
        .color(color(theme::TEXT))
        .on_edit(move |s: &mut State| {
            crate::terminal::composer::drafts_mut(s, review)
                .entry(input_target.clone())
                .or_default()
        })
        .on_submit(submit)
        .on_input_change(move |s: &mut State, _| {
            crate::terminal::composer::draft_changed(s, review, &changed_target);
        })
}

fn composer_viewport(field: El, key: &str, lines: Option<(usize, f32)>) -> El {
    let viewport = if let Some((lines, max_height)) = lines {
        rune::auto_grow(field, 1, lines).min_h(44.0).max_h(max_height)
    } else {
        col()
            .h(44.0)
            .scroll(rune::ScrollSpec { stick_bottom: false })
            .child(field)
    };
    viewport
        .key(format!("{key}-viewport"))
        .min_w(0.0)
        .grow(1.0)
        .fill(color(theme::FIELD))
        .radius(6.0)
        .clip_rounded(6.0)
        .scroll_edge_fade(6.0)
}

pub(crate) fn terminal_composer_field(
    key: &str,
    name: &str,
    placeholder: &str,
    draft: &rune::TextEdit,
    target: &Target,
    review: bool,
    submit: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    composer_viewport(
        terminal_draft_field(key, name, placeholder, draft, target, review, submit),
        key,
        None,
    )
}

pub(crate) fn terminal_composer_row(key: &str) -> El {
    row()
        .key(key)
        .w_full()
        .h(50.0)
        .gap(6.0)
        .px(6.0)
        .items_center()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalKeys {
    Closed,
    Basic,
    Control,
    Navigation,
}

pub(super) fn terminal_retry_status(tight: bool) -> El {
    let caption = if tight {
        "Unconfirmed"
    } else {
        "Send unconfirmed. Check the terminal first."
    };
    let message = label(caption)
        .key("compact-send-unconfirmed")
        .role("status")
        .label(crate::terminal::composer::RETRY_HELP)
        .color(color(theme::WORKING))
        .truncate()
        .help(crate::terminal::composer::RETRY_HELP);
    if tight {
        message.min_w(0.0).grow(1.0)
    } else {
        message.w_full().px(8.0).py(2.0)
    }
}

pub(crate) fn close_expanded_terminal_draft(s: &mut State, tx: &mut Tx) -> bool {
    if s.expanded_terminal_draft.take().is_none() {
        return false;
    }
    s.draft_drag = 0.0;
    if tx.focused() != Some("compact-terminal-input") {
        tx.focus_when_shown("compact-terminal-input", tx.by_keys());
    }
    tx.animated();
    true
}

pub(crate) fn compact_composer(
    s: &State,
    review: bool,
    target: &Target,
    inline_keys: bool,
    tight: bool,
    phone_height: Option<f32>,
) -> El {
    use crate::{command_ui::navigation, terminal};

    // Reserve the same input row before and after inline shortcuts open.
    let input_height = if tight { 46.0 } else if inline_keys { 48.0 } else { 50.0 };
    let preview = review.then_some(terminal::ReviewTerminal::Agent);
    if let Some(bar) = terminal::selection::touch_bar(s, preview) {
        return bar;
    }

    let drafts = if review {
        &s.compact_review_drafts
    } else {
        &s.compact_drafts
    };
    let empty = rune::TextEdit::default();
    let draft = drafts.get(target).unwrap_or(&empty);
    let ready = if review {
        navigation::review_handoff_pending(s)
    } else {
        navigation::command_handoff_pending(s)
    };
    let keys_open = s.compact_terminal_keys != TerminalKeys::Closed;
    let sheet = phone_height.is_some() && !ready;
    let height = if sheet { draft_sheet::COMPACT_HEIGHT } else { input_height };
    if let Some(bar) = terminal::search::bar(s, preview, Some(height)) {
        return bar;
    }
    let expanded = sheet
        && s.expanded_terminal_draft
            .as_ref()
            .is_some_and(|(draft_review, draft_target)| *draft_review == review && draft_target == target);
    let input_key = "compact-terminal-input";
    let submit_target = target.clone();
    let question_ready = move |s: &State| {
        if review {
            navigation::review_handoff_pending(s)
        } else {
            navigation::command_handoff_pending(s)
        }
    };
    let submit = move |s: &mut State, tx: &mut Tx| {
        let active = if review {
            s.review_agent_route().map(|route| &route.target)
        } else {
            s.snapshot.selected.as_ref()
        };
        if active != Some(&submit_target) {
            return;
        }
        if question_ready(s) {
            terminal::compact_key(s, review, Key::Enter.into(), tx);
            return;
        }
        let serial = s.review_agent_route().map(|route| route.serial);
        let selection = s.snapshot.selection_ack;
        let dest = terminal::composer::Destination {
            review,
            target: submit_target.clone(),
            focus: input_key,
            valid: Box::new(move |s, expected| {
                if review {
                    s.review_agent_route().is_some_and(|route| {
                        &route.target == expected && Some(route.serial) == serial
                    })
                } else {
                    s.snapshot.selected.as_ref() == Some(expected)
                        && s.snapshot.selection_ack == selection
                }
            }),
        };
        terminal::composer::submit(s, dest, tx);
        if s.retry_send.is_some() {
            return;
        }
        if expanded && terminal::composer::sending(s, review, &submit_target) {
            close_expanded_terminal_draft(s, tx);
        }
        if tx.focused() == Some("compact-terminal-send") {
            tx.focus_when_shown(input_key, false);
        }
    };
    let attaching = !ready && terminal::composer::attaching(s, target);
    let sending = attaching || (!ready && terminal::composer::sending(s, review, target));
    let retry = terminal::composer::retry_needed(s, review, target);
    let empty = draft.text.is_empty() && !draft.is_composing();
    // The smallest split panes can leave a one-character-wide text box
    // between two labeled actions. Reuse the folded controls at full size.
    let inline_icons = tight && !ready && !review && crate::command_ui::terminal_tools::narrow_touch_toolbar(s);
    let icons = sheet || inline_icons;
    let compact_actions = icons || (tight && keys_open);
    let send_title = if ready && compact_actions {
        "Send"
    } else if ready {
        "Send question"
    } else if sending && compact_actions {
        "…"
    } else if attaching {
        "Attaching"
    } else if sending {
        "Sending"
    } else if retry {
        "Retry"
    } else if empty && !expanded {
        "Enter"
    } else {
        "Send"
    };
    let send = button("compact-terminal-send", if icons { "" } else { send_title }, submit.clone())
        // Let Rune finish an active composition on focus loss before submitting.
        .preserve_focus_on_press(ready || !draft.is_composing())
        .press_on_return()
        .disabled(sending || (expanded && empty))
        .h(44.0);
    let send = if compact_actions {
        send.w(44.0).px(4.0)
    } else if ready {
        send.min_w(58.0)
    } else {
        send.w(58.0).px(5.0)
    };
    let send = if ready && compact_actions {
        send.label("Send question")
    } else if retry {
        send.label("Retry unconfirmed send")
            .help(terminal::composer::RETRY_HELP)
    } else if sending {
        send.label("Sending to terminal")
    } else if empty && !ready && !expanded {
        send.label("Enter in terminal").help("Send Return to the terminal")
    } else {
        send
    };
    let send = if icons {
        let name = if attaching { "Waiting for attachment" } else if retry { "Retry unconfirmed send" } else if sending { "Sending to terminal" }
            else if empty && !expanded { "Enter in terminal" } else { "Send draft" };
        let icon = if sending || retry {
            text(if sending { "…" } else { "↻" })
                .font(font(21.0, 650.0)).color(color(theme::CANVAS)).a11y_hidden()
        } else {
            draft_sheet::send_icon(empty && !expanded)
        };
        send.label(name).px(0.0).radius(9.0).fill(color(theme::LINK)).hover(color(theme::LINK))
            .child(icon)
    } else {
        send
    };
    let can_send = if review {
        s.review_agent_route().is_some_and(|route| &route.target == target)
    } else {
        terminal::transport_ready(s)
    };
    let send = with_availability(send, can_send);
    let grow = phone_height.filter(|height| *height >= 200.0 && !keys_open && !ready);
    let entry = if ready {
        label("Question ready in terminal")
            .key("compact-question-ready")
            .grow(1.0)
            .min_w(0.0)
            .truncate()
    } else {
        let edit_target = target.clone();
        let field = terminal_draft_field(
            input_key, "Terminal input", "Type…", draft, target, review,
            move |s, tx| {
                if expanded {
                    terminal::composer::drafts_mut(s, review)
                        .entry(edit_target.clone()).or_default().insert("\n");
                    terminal::composer::draft_changed(s, review, &edit_target);
                } else {
                    submit(s, tx);
                }
            },
        );
        let field = if inline_icons && !sheet { field.px(4.0) } else { field };
        if expanded {
            field.align_y(Align::Start)
        } else if sheet {
            field
        } else {
            composer_viewport(
                field, input_key, grow.map(|height| (4, (height - 176.0).clamp(44.0, 88.0))),
            )
        }
    };
    let expand = sheet.then(|| {
        let target = target.clone();
        let ink = color(theme::MUTED);
        let (key, label) = if expanded {
            ("collapse-terminal-draft", "Collapse draft")
        } else {
            ("expand-terminal-draft", "Expand draft")
        };
        let toggle = move |s: &mut State, tx: &mut Tx| {
            if expanded {
                close_expanded_terminal_draft(s, tx);
            } else {
                s.expanded_terminal_draft = Some((review, target.clone()));
                if tx.focused() != Some(input_key) {
                    tx.focus_when_shown(input_key, false);
                }
                tx.animated();
            }
        };
        let on_press = toggle.clone();
        chrome_button(key, "", false, on_press)
        .claims_drag_axis(false)
        .on_drag(move |s: &mut State, drag, tx| {
            match drag.phase {
                rune::Phase::Move => {
                    s.draft_drag = drag.dy;
                    tx.instant();
                }
                rune::Phase::Up => {
                    s.draft_drag = 0.0;
                    if !drag.cancelled() && (if expanded { drag.dy > 18.0 } else { drag.dy < -18.0 }) {
                        toggle(s, tx);
                    }
                    tx.animated();
                }
                rune::Phase::Down => tx.live_only(),
            }
        })
        .label(label)
        .help(label)
        .preserve_focus_on_press(true)
        .press_on_return()
        .min_w(44.0)
        .h(44.0)
        .child(el().size(34.0, 4.0).radius(2.0).fill(ink).a11y_hidden())
    });
    let key_toggle = button("compact-terminal-keys", if icons { "" } else { "Keys" }, move |s, tx| {
        s.sheet_key_edit = sheet_keys::Editing::Off;
        if sheet {
            tx.animated();
        }
        s.compact_terminal_keys = match s.compact_terminal_keys {
            TerminalKeys::Closed => TerminalKeys::Basic,
            _ => TerminalKeys::Closed,
        };
    })
    .preserve_focus_on_press(true)
    .press_on_return()
    .expanded(keys_open)
    .h(44.0);
    let key_toggle = if icons {
        key_toggle.label("Terminal keys").help("Terminal keys")
            .w(44.0).px(0.0).fill(rune::Color::TRANSPARENT)
            .child(text("⌨").font(font(17.0, 500.0)).color(color(theme::LINK)).a11y_hidden())
    } else if compact_actions {
        key_toggle.w(44.0).px(4.0)
    } else {
        key_toggle
    };
    let input = if let Some(handle) = expand {
        draft_sheet::view(s, draft, phone_height.unwrap_or_default(), expanded, entry, handle,
            draft_sheet::actions(key_toggle, send),
            |space| keys_open.then(|| sheet_keys::bar(s, review, space)))
    } else {
        terminal_composer_row("compact-composer").h(input_height)
            .px(if tight { 4.0 } else { 6.0 })
            .gap(if tight { 4.0 } else { 6.0 })
            .child(entry)
            .child(key_toggle)
            .child(send)
    };
    let keys = (keys_open && !sheet).then(|| {
        let plain = Mods::default();
        let shifted = Mods {
            shift: true,
            ..plain
        };
        let control = Mods {
            ctrl: true,
            ..plain
        };
        let key_button = |caption: &str, name: &str, id: &str, key: Key, mods| {
            button(
                &format!("compact-special-key/{id}"),
                caption,
                move |s, tx| {
                    let mut event = KeyEvent::from(key.clone());
                    event.mods = mods;
                    crate::terminal::compact_key(s, review, event, tx);
                },
            )
            .label(name)
            .preserve_focus_on_press(true)
            .press_on_return()
            .h(44.0)
            .px(6.0)
            .min_w(44.0)
        };
        let control_open = s.compact_terminal_keys == TerminalKeys::Control;
        let control_toggle = button(
            "compact-terminal-control-keys",
            if control_open { "Basic" } else { "Ctrl" },
            move |s, _| {
                s.compact_terminal_keys = if control_open {
                    TerminalKeys::Basic
                } else {
                    TerminalKeys::Control
                };
            },
        )
        .label(if control_open {
            "Show basic terminal keys"
        } else {
            "Show terminal Ctrl keys"
        })
        .preserve_focus_on_press(true)
        .press_on_return()
        .expanded(control_open)
        .h(44.0)
        .min_w(44.0);
        let navigation_open = s.compact_terminal_keys == TerminalKeys::Navigation;
        let navigation_toggle = button(
            "compact-terminal-navigation-keys",
            if navigation_open { "Basic" } else { "Nav" },
            move |s, _| {
                s.compact_terminal_keys = if navigation_open {
                    TerminalKeys::Basic
                } else {
                    TerminalKeys::Navigation
                };
            },
        )
        .label(if navigation_open {
            "Show basic terminal keys"
        } else {
            "Show terminal navigation keys"
        })
        .preserve_focus_on_press(true)
        .press_on_return()
        .expanded(navigation_open)
        .h(44.0)
        .min_w(44.0);
        let panel = row()
            .key("compact-special-keys")
            .min_h(46.0)
            .gap(4.0)
            .px(6.0)
            .key_layer(move |s: &mut State, event, tx| {
                let terminal_pane = if review {
                    "review-agent"
                } else {
                    "workspace-terminal-pane"
                };
                if !crate::system_back::is_back(event)
                    || crate::command_ui::workspace_overlay_open(s)
                    || crate::review_ui::drafts::open(s)
                    || crate::review_ui::files::open(s)
                    || (tx.focused().is_some() && !tx.focus_within(terminal_pane))
                {
                    return false;
                }
                if tx.focus_within("compact-special-keys") {
                    tx.focus_when_shown("compact-terminal-keys", tx.focus_visible());
                }
                s.compact_terminal_keys = TerminalKeys::Closed;
                true
            });
        let panel = if inline_keys {
            panel.h(input_height).items_center()
        } else {
            panel.w_full().flex_wrap()
        };
        if control_open {
            return panel.child(control_toggle).children(
                ['a', 'c', 'd', 'e', 'l', 'r', 'u', 'w', 'z']
                    .into_iter()
                    .map(|key| {
                        let caption = format!("Ctrl+{}", key.to_ascii_uppercase());
                        key_button(&caption, &caption, &key.to_string(), Key::Command(key), control)
                    }),
            );
        }
        if navigation_open {
            return panel
                .child(navigation_toggle)
                .child(key_button("Home", "Home", "home", Key::Home, plain))
                .child(key_button("End", "End", "end", Key::End, plain))
                .child(key_button("PgUp", "Page Up", "page-up", Key::PageUp, plain))
                .child(key_button("PgDn", "Page Down", "page-down", Key::PageDown, plain));
        }
        let arrows = row()
            .gap(4.0)
            .child(key_button("↑", "Up arrow", "up", Key::Up, plain))
            .child(key_button("↓", "Down arrow", "down", Key::Down, plain))
            .child(key_button("←", "Left arrow", "left", Key::Left, plain))
            .child(key_button("→", "Right arrow", "right", Key::Right, plain));
        let interrupt = key_button("Ctrl-C", "Ctrl+C", "c", Key::Command('c'), control);
        let (panel, trailing_interrupt, trailing_toggles) = if inline_keys {
            (
                panel.child(control_toggle).child(interrupt).child(navigation_toggle),
                None,
                None,
            )
        } else {
            let toggles = row().gap(4.0).child(control_toggle).child(navigation_toggle);
            (panel, Some(interrupt), Some(toggles))
        };
        panel
            .child(key_button("Esc", "Escape", "escape", Key::Escape, plain))
            .child(key_button("Tab", "Tab", "tab", Key::Tab, plain))
            .child(key_button(
                "⇧ Tab",
                "Shift+Tab",
                "shift-tab",
                Key::Tab,
                shifted,
            ))
            .child(key_button("↵", "Enter", "enter", Key::Enter, plain))
            .child(key_button(
                "⇧ ↵",
                "Shift+Enter",
                "shift-enter",
                Key::Enter,
                shifted,
            ))
            .children(trailing_interrupt)
            .child(arrows)
            .children(trailing_toggles)
    });
    let deck = match keys {
        Some(keys) if inline_keys => row()
            .h(input_height)
            .items_center()
            .child(
                row()
                    .key("compact-keys-scroll")
                    .h_full()
                    .w(0.0)
                    // Keep one complete key and the strip's leading padding visible.
                    .min_w(50.0)
                    .grow(1.0)
                    .scroll_x()
                    .scroll_edge_fade(8.0)
                    .child(keys),
            )
            .child(
                input
                    .w(300.0)
                    .min_w(0.0)
                    .shrink()
                    .gap(4.0)
                    .h(input_height),
            ),
        keys => col().children(keys).child(input),
    };
    col()
        .key(format!(
            "compact-input-deck/{}/{}/{}",
            if review { "review" } else { "command" },
            target.session,
            target.block
        ))
        .w_full()
        .fill(color(theme::CHROME))
        .children((retry && !tight).then(|| terminal_retry_status(false)))
        .child(deck.key("compact-composer-controls").w_full())
}

pub fn demo() -> Snapshot {
    let block=Block {block_id:"block:demo".into(),label:"Claude Code".into(),creator_name:"com.superlogical.terminal".into(),title:"Claude Code".into(),cwd:"~/projects/native-workspace".into(),
        statuses:serde_json::from_value(serde_json::json!([{"app":"claude-code","state":"working","title":"Explore the integration","msg":"Inspecting the Rex session API","progress":42}])).unwrap(),..Default::default()};
    let second=Block{block_id:"block:review".into(),label:"Codex · review".into(),creator_name:"com.superlogical.terminal".into(),title:"Codex · review".into(),statuses:serde_json::from_value(serde_json::json!([{"app":"codex","state":"blocked","kind":"question","msg":"Ready for your next instruction."}])).unwrap(),..Default::default()};
    let target = Target {
        session: "session:demo".into(),
        block: block.block_id.clone(),
    };
    Snapshot {connection:Connection::Online("demo".into()),catalog_loaded:true,catalog_error:None,connection_epoch:0,selection_ack:0,native_window_ops:false,sessions:vec![Session{session_id:target.session.clone(),label:"native-workspace".into(),blocks:vec![block,second],windows:vec![],layout_revision:0}].into(),cached_sessions:None, selected:Some(target.clone()),interactive:false,terminal_owned_elsewhere:false,terminal_error:None,companion:None,split_panes:Default::default(),review:Default::default(),
        frame:Some(TerminalScreen::from_vt(&target, 86, 32, "\x1b[2J\x1b[H\x1b[38;2;170;199;255mCollie\x1b[0m\r\n\r\nNative desktop client integration prototype\r\n\r\n\x1b[32m✓\x1b[0m Rex owns the sessions and processes\r\n\x1b[32m✓\x1b[0m Rune draws the interface and terminal grid\r\n\x1b[32m✓\x1b[0m Agent status comes from program reports\r\n\r\n\x1b[90mThis is a demo scene. Connect to Rex for live data.\x1b[0m\r\n\r\n$ ".as_bytes()).expect("valid demo terminal"))}
}
