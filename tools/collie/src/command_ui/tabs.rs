use std::collections::{HashMap, HashSet};

use collie::backend::{Session, Target, Window};
use rune::{Color, El, Tx, col, el, row, text};

use super::{Catalog, CommandView, Tab, navigation::PRIMARY};

pub(super) mod actions;
mod drag;
mod wheel;
use crate::{
    State, theme,
    ui::{browse_tabs, chrome_button, color, divider, dot, font},
};
pub(crate) use actions::{PendingMove, poll};
pub(crate) use drag::DraggingTab;
pub(crate) use wheel::WheelSwitch;

pub(super) struct WindowTab<'a> {
    pub(super) anchor: &'a str,
    pub(super) target: &'a Tab<'a>,
    window: Option<&'a Window>,
    pub(super) title: &'a str,
    status: &'a str,
    has_shell: bool,
}

impl WindowTab<'_> {
    fn key(&self) -> String {
        self.window.map_or_else(
            || format!("terminal-tab/{}", self.target.block.block_id),
            |window| format!("terminal-window/{}", window.window_id),
        )
    }

    fn with_actions(
        &self,
        element: El,
        s: &State,
        space: &Session,
        location: actions::Location,
    ) -> El {
        let Some(window) = self
            .target
            .block
            .window_id
            .as_ref()
            .filter(|window| space.windows.iter().any(|item| &item.window_id == *window))
        else {
            return element;
        };
        actions::bind(
            element,
            s,
            space,
            window,
            self.window.is_some() || self.target.agent.is_none(),
            location,
        )
    }

    pub(super) fn sidebar_actions(&self, element: El, s: &State, space: &Session) -> El {
        self.with_actions(element, s, space, actions::Location::Sidebar)
    }
}

fn window_tabs<'a>(
    s: &State,
    session: &'a Session,
    tabs: impl IntoIterator<Item = &'a Tab<'a>>,
) -> Vec<WindowTab<'a>> {
    fn individual<'a>(tab: &'a Tab<'a>) -> WindowTab<'a> {
        WindowTab {
            anchor: &tab.block.block_id,
            target: tab,
            window: None,
            title: tab.title(),
            status: tab.status(),
            has_shell: tab.provider.is_none(),
        }
    }
    let mut grouped = Vec::new();
    let known: HashSet<_> = session
        .windows
        .iter()
        .map(|window| window.window_id.as_str())
        .collect();
    let mut placed: HashMap<&str, Vec<_>> = HashMap::new();
    let mut unplaced = Vec::new();
    for tab in tabs {
        if let Some(window) = tab
            .block
            .window_id
            .as_deref()
            .filter(|id| known.contains(id))
        {
            placed.entry(window).or_default().push(tab);
        } else {
            unplaced.push(tab);
        }
    }
    for window in &session.windows {
        let Some(members) = placed.get(window.window_id.as_str()) else {
            continue;
        };
        let first = members[0];
        if members.len() == 1 {
            let mut tab = individual(first);
            if first.agent.is_none()
                && let Some(title) = window.custom_label()
            {
                tab.title = title;
            }
            grouped.push(tab);
            continue;
        }
        let target = preferred_visible_pane(s, window, members.iter().copied()).unwrap_or(first);
        let status = ["error", "blocked", "done", "working", "waiting", "idle"]
            .into_iter()
            .find(|status| members.iter().any(|tab| tab.status() == *status))
            .unwrap_or_else(|| target.status());
        grouped.push(WindowTab {
            anchor: &first.block.block_id,
            target,
            window: Some(window),
            title: window.custom_label().unwrap_or_else(|| first.title()),
            status,
            has_shell: members.iter().any(|member| member.provider.is_none()),
        });
    }
    grouped.extend(unplaced.into_iter().map(individual));
    grouped
}

pub(super) fn preferred_visible_pane<'a>(
    s: &State,
    window: &Window,
    members: impl Iterator<Item = &'a Tab<'a>> + Clone,
) -> Option<&'a Tab<'a>> {
    let visible = || {
        members
            .clone()
            .filter(|tab| !window.minimized(&tab.block.block_id))
    };
    let by_id = |id: &String| visible().find(|tab| &tab.block.block_id == id);
    visible()
        .find(|tab| tab.is_current(s))
        .or_else(|| {
            s.command
                .pane_history(&window.window_id)
                .iter()
                .find_map(by_id)
        })
        .or_else(|| window.focused_block_id.as_ref().and_then(by_id))
        .or_else(|| visible().next())
}

pub(super) fn plain_tabs<'a>(
    s: &State,
    session: &'a Session,
    tabs: &'a [Tab<'a>],
) -> Vec<WindowTab<'a>> {
    window_tabs(s, session, tabs.iter().filter(|tab| tab.group.is_none()))
}

pub(crate) fn key_for(s: &State, target: &Target) -> String {
    let catalog = Catalog::new(s);
    catalog
        .spaces
        .iter()
        .find(|(session, _)| session.session_id == target.session)
        .and_then(|(session, tabs)| {
            window_tabs(s, session, tabs)
                .iter()
                .find(|tab| tab.target.block.block_id == target.block)
                .map(WindowTab::key)
        })
        .unwrap_or_else(|| format!("terminal-tab/{}", target.block))
}

fn visible_tabs<'a>(
    s: &State,
    catalog: &'a Catalog<'a>,
    current_space: Option<&str>,
) -> Vec<WindowTab<'a>> {
    let all_shells = s.command.preferences.shell_tabs_all_spaces;
    catalog
        .spaces
        .iter()
        .filter(|(space, _)| all_shells || current_space == Some(space.session_id.as_str()))
        .flat_map(|(space, tabs)| window_tabs(s, space, tabs))
        .filter(|tab| tab.has_shell)
        .collect()
}

fn visible_windows(s: &State, session: &str) -> HashSet<String> {
    let catalog = Catalog::new(s);
    let Some((space, tabs)) = catalog
        .spaces
        .iter()
        .find(|(space, _)| space.session_id == session)
    else {
        return HashSet::new();
    };
    window_tabs(s, space, tabs)
        .into_iter()
        .filter(|tab| tab.has_shell)
        .filter_map(|tab| tab.target.block.window_id.clone())
        .collect()
}

pub(super) fn scope_action(s: &State) -> Option<&'static str> {
    let current = &s.snapshot.selected.as_ref()?.session;
    Catalog::new(s)
        .spaces
        .iter()
        .any(|(space, members)| {
            &space.session_id != current && members.iter().any(|tab| tab.provider.is_none())
        })
        .then_some(if s.command.preferences.shell_tabs_all_spaces {
            "Show shells in this space"
        } else {
            "Show shells across all spaces"
        })
}

pub(super) fn toggle_scope(s: &mut State, tx: &mut Tx) {
    let all_spaces = !s.command.preferences.shell_tabs_all_spaces;
    CommandView::change(s, move |prefs| prefs.shell_tabs_all_spaces = all_spaces);
    s.command.tab_wheel = WheelSwitch::default();
    if let Some(target) = &s.snapshot.selected {
        tx.scroll_into_view(key_for(s, target));
    }
    tx.instant();
}

fn reveal_on_resize(s: &mut State, [_, _, width, _]: [f32; 4], tx: &mut Tx) {
    tx.live_only();
    let width = width.round() as u16;
    if width == s.command.tab_viewport_width || width == 0 {
        return;
    }
    s.command.tab_viewport_width = width;
    if let Some(target) = &s.snapshot.selected {
        tx.scroll_into_view(key_for(s, target));
        tx.instant();
    }
}

fn item(s: &State, tab: WindowTab<'_>, key: &str, index: usize, all_shells: bool, touch: bool) -> El {
    let current = tab.target.is_current(s);
    let zoomed = current && super::split::zoomed(s);
    let name = if zoomed {
        format!("{}, pane zoomed", tab.title)
    } else {
        tab.title.to_owned()
    };
    let target = tab.target.id();
    let server = crate::servers::label(s, &target);
    let space = tab.target.space;
    let title = if all_shells {
        format!("{} · {}", tab.title, space.label)
    } else {
        tab.title.to_owned()
    };
    let title = super::task_row::with_server(&title, server);
    let directory = tab.target.folder();
    let tooltip = if directory.is_empty() {
        title.clone()
    } else {
        format!("{title}\n{directory}")
    };
    let indicator = match tab.status {
        "working" | "waiting" | "blocked" | "error" | "done" => dot(tab.status),
        _ => text("›_")
            .font(font(10.0, 600.0).mono())
            .color(color(theme::secondary_text(current))),
    };
    let mut element = row()
        .key(key)
        .role("tab")
        .label(super::task_row::with_server(&name, server))
        .help(tooltip)
        .focusable(true)
        .focus_selected(current)
        .press_on_return()
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press(
            "terminal-tab",
            move |s: &mut State, tx| s.open_terminal(&target, tx),
        ))
        .h(if touch { 44.0 } else { 27.0 })
        .min_w(76.0)
        .max_w(176.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(5.0)
        .fill(if current {
            color(theme::SELECTED)
        } else {
            Color::TRANSPARENT
        })
        .hover(color(if current {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .child(indicator)
        .child(
            text(tab.title)
                .font(font(11.0, if current { 650.0 } else { 550.0 }))
                .color(color(if current { theme::TEXT } else { theme::MUTED }))
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .children(server.filter(|_| all_shells).map(|name| super::task_row::server_badge(name, true)))
        .children(zoomed.then(|| {
            text("Z")
                .key("shell-tab-zoom")
                .font(font(9.0, 650.0).mono())
                .color(color(theme::LINK))
                .a11y_hidden()
        }))
        .children((index < 9).then(|| {
            let mark = if cfg!(target_os = "macos") { "⌘" } else { "" };
            text(format!("{mark}{}", index + 1))
                .font(font(9.0, 500.0).mono())
                .color(color(theme::MUTED))
        }));
    if index < 9 {
        element = element.shortcut_hint(format!("{PRIMARY}{}", index + 1));
    }
    tab.with_actions(element, s, space, actions::Location::Strip)
}

pub(crate) fn view(
    s: &State,
    space: Option<&Session>,
    catalog: &Catalog<'_>,
    show_strip: bool,
    touch: bool,
    touch_toolbar: bool,
) -> (Option<El>, Option<El>) {
    let current = space.map(|space| space.session_id.as_str());
    // On touch, Sessions already lists shells. Check the focused pane because
    // a split window can contain both an agent and a shell.
    let show_strip = show_strip
        && !(touch && catalog.all().any(|tab| tab.is_current(s) && tab.provider.is_some()));
    let tall = touch_toolbar || (show_strip && touch);
    let narrow = !show_strip && touch && super::terminal_tools::narrow_touch_toolbar(s);
    let tools = current.map(|session| new_terminal(session, tall, narrow));
    if !show_strip {
        let inline = if super::terminal_tools::new_in_menu(s) {
            None
        } else {
            tools
        };
        return (None, inline);
    }
    let all_shells = s.command.preferences.shell_tabs_all_spaces;
    let tabs = visible_tabs(s, catalog, current);
    if tabs.is_empty() {
        return (None, tools);
    }
    let agent_active = !tabs.iter().any(|tab| tab.target.is_current(s));
    let keys: Vec<_> = tabs.iter().map(WindowTab::key).collect();
    let geometry = drag::Strip::new(s, &tabs);
    let mut items = row().h_full().px(7.0).gap(3.0).items_center();
    let mut previous = None;
    for (index, tab) in tabs.into_iter().enumerate() {
        let session = tab.target.space.session_id.as_str();
        if previous.is_some_and(|id| id != session) {
            items = items.child(el().w(5.0));
        }
        previous = Some(session);
        items = items.child(drag::bind(
            item(s, tab, &keys[index], index, all_shells, touch),
            s,
            &geometry,
            index,
        ));
    }

    let scroll = if all_shells {
        "terminal-tab-scroll/all-shells".into()
    } else {
        format!("terminal-tab-scroll/{}", current.unwrap_or("none"))
    };
    let focus_scroll = scroll.clone();
    let mut strip = row()
        .h(if touch { 48.0 } else { 37.0 })
        .w_full()
        .min_w(0.0)
        .fill(color(theme::CHROME))
        .children(agent_active.then(|| {
            row()
                .h_full()
                .items_center()
                .px(9.0)
                .child(crate::ui::label("Shells"))
        }))
        .child(
            row()
                .key(scroll)
                .role("tablist")
                .label("Shell tabs")
                .focus_group()
                .on_key(move |_: &mut State, event, tx| {
                    browse_tabs(&keys, event, tx, Some(&focus_scroll))
                })
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .scroll_x()
                .scroll_edge_fade(8.0)
                .scroll_margin(8.0)
                .drawn_rect_into(&geometry.viewport)
                .on_layout_tx(reveal_on_resize)
                .on_wheel(wheel::handle)
                .child(items),
        );
    if let Some(tools) = tools {
        strip = strip.child(tools);
    }
    (
        Some(col().w_full().min_w(0.0).child(strip).child(divider())),
        None,
    )
}

fn new_terminal(session: &str, tall: bool, narrow: bool) -> El {
    let session = session.to_owned();
    let width = if tall || narrow { 44.0 } else { 26.0 };
    let height = if tall { 44.0 } else { 26.0 };
    row()
        .px(if narrow { 0.0 } else { 5.0 })
        .h_full()
        .items_center()
        .child(
            chrome_button("new-terminal", "+", false, move |s, _| {
                s.new_terminal(&session)
            })
            .press_on_return()
            .size(width, height)
            .center()
            .label("New terminal in this space")
            .help("New terminal in this space"),
        )
}

pub(super) fn numbered_target(s: &State, index: usize) -> Option<Target> {
    let current = s
        .snapshot
        .selected
        .as_ref()
        .map(|target| target.session.as_str());
    let catalog = Catalog::new(s);
    visible_tabs(s, &catalog, current)
        .get(index)
        .map(|tab| tab.target.id())
}

pub(super) fn step(s: &mut State, next: bool, tx: &mut Tx) {
    let current_space = s
        .snapshot
        .selected
        .as_ref()
        .map(|target| target.session.as_str());
    let catalog = Catalog::new(s);
    let tabs = visible_tabs(s, &catalog, current_space);
    if tabs.is_empty() {
        return;
    }
    let current = tabs.iter().position(|tab| tab.target.is_current(s));
    let index = match (current, next) {
        (Some(index), true) => (index + 1) % tabs.len(),
        (Some(index), false) => (index + tabs.len() - 1) % tabs.len(),
        (None, true) => 0,
        (None, false) => tabs.len() - 1,
    };
    if current != Some(index) {
        let target = tabs[index].target.id();
        s.open_terminal(&target, tx);
    }
}
