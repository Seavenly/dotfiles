use rune::{Align, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Side, Tx, col, row, text};

use super::{
    Catalog, CommandView, Group, Questions, finder, inspector, leader, navigation, order,
    pane_sizes, pulls, rename, repositories, task_row,
};
use crate::{
    State, theme,
    ui::{anchored_menu, chrome_button, color, divider, dot, font, menu_item, with_availability},
};
use collie::backend::Target;
use collie::worker::Connection;

pub(super) const SPACES: &str = "command-spaces-scroll";
pub(super) const SPACES_DISCLOSURE: &str = "collapse-spaces";
const AGENTS_DISCLOSURE: &str = "collapse-agents";
pub(super) const SETTLED: &str = "fold-settled";
pub(super) const AGENTS: &str = "command-agents-scroll";
/// How much larger the sidebar's type and rows are than Collie's base sizes: its titles
/// read a little larger than the terminal's text, as Herdr's do, rather than smaller.
/// Every sidebar size goes through `pt`, so they grow together.
pub(in crate::command_ui) const SCALE: f32 = 1.125;

pub(in crate::command_ui) const fn pt(size: f32) -> f32 {
    size * SCALE
}

pub(super) const HEADER: f32 = pt(28.0);
pub(super) const FOOTER: f32 = 42.0;
pub(super) const SPACE_ROW: f32 = pt(28.0);
pub(super) const SHELL_ROW: f32 = pt(23.0);
pub(super) const GROUP_ROW: f32 = pt(23.0);
pub(super) const COMPACT_ROW: f32 = pt(34.0);
const INSET: f32 = 8.0;
pub(super) const MIN_AGENT_PANE_HEIGHT: f32 = HEADER + INSET * 2.0 + GROUP_ROW;
const WINDOW_LIMIT: usize = 32;
const FULL_SIDEBAR_MIN: f32 = 170.0;
const NEW: &str = "sidebar-new";
const OPTIONS: &str = "sidebar-options";

pub(super) use crate::ui::controls::target_size as touch_target;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    New,
    Options,
}

impl Menu {
    fn anchor(self) -> &'static str {
        match self {
            Self::New => NEW,
            Self::Options => OPTIONS,
        }
    }
}

fn creation_key(s: &State) -> &'static str {
    if s.hq_expected() { NEW } else { "new-session" }
}

pub(crate) fn focus_empty_workspace(s: &State, tx: &mut Tx) {
    let key = if s.today.open {
        s.today_primary_focus()
    } else if crate::terminal::shows_empty_workspace_action(s) {
        crate::terminal::EMPTY_WORKSPACE_ACTION
    } else if !s.command.sidebar_visible()
        || !matches!(s.snapshot.connection, Connection::Online(_))
    {
        "show-finder"
    } else if compact_mode(s) {
        "expand-sidebar"
    } else {
        creation_key(s)
    };
    tx.focus_when_shown(key, true);
}

pub(super) fn new_control(s: &State, touch: bool) -> El {
    let key = creation_key(s);
    if key != NEW {
        return chrome_button(key, "+ Space", false, |s, _| s.new_space())
            .press_on_return()
            .h(touch_target(touch, 28.0))
            .help("Create a Rex space with a shell");
    }
    let open = s.command.sidebar_menu == Some(Menu::New);
    chrome_button(key, "+ New", open, |s, tx| {
        s.command.sidebar_menu = Some(Menu::New);
        if tx.by_keys() {
            tx.focus_when_shown("new-session", true);
        }
    })
    .press_on_return()
    .h(touch_target(touch, 28.0))
    .label("New space, agent or shell")
    .expanded(open)
}

pub(super) fn options_button(s: &State, touch: bool) -> El {
    let open = s.command.sidebar_menu == Some(Menu::Options);
    chrome_button(OPTIONS, "⋯", open, |s, tx| {
        s.command.sidebar_menu = Some(Menu::Options);
        if tx.by_keys() {
            let first = if matches!(s.snapshot.connection, Connection::Online(_)) {
                "show-repos"
            } else {
                "group-agents"
            };
            tx.focus_when_shown(first, true);
        }
    })
    .press_on_return()
    .size(touch_target(touch, 28.0), touch_target(touch, 28.0))
    .px(4.0)
    .min_w(touch_target(s.compact_layout, 28.0))
    .label("Sidebar options")
    .expanded(open)
}

fn close_menu(s: &mut State, tx: &mut Tx) {
    if let Some(trigger) = take_focus_trigger(s) {
        tx.focus_when_shown(trigger, tx.by_keys());
    }
}

pub(crate) fn take_focus_trigger(s: &mut State) -> Option<&'static str> {
    s.command.sidebar_menu.take().map(Menu::anchor)
}

pub(crate) fn reset_menu(s: &mut State) {
    s.command.sidebar_menu = None;
}

pub(crate) fn menu(s: &State, touch: bool) -> Option<El> {
    if !pane_sizes::Pane::Sidebar.visible(s)
        || compact_mode(s)
        || !super::showing_shell_workspace(s)
        || s.today.open
    {
        return None;
    }
    let online = matches!(s.snapshot.connection, Connection::Online(_));
    match s.command.sidebar_menu? {
        Menu::New => online.then(|| creation_menu(s, touch)),
        Menu::Options => Some(options_menu(s, online, touch)),
    }
}

fn creation_menu(s: &State, touch: bool) -> El {
    anchored_menu("sidebar-new-menu", "New space, agent or shell", NEW)
        .anchored(NEW, Side::Top, Align::Start, 4.0)
        .modal_tx(true, close_menu)
        .w(190.0)
        .child(
            menu_item("new-session", "New space", false, |s, tx| {
                close_menu(s, tx);
                s.new_space();
            })
            .press_on_return()
            .min_h(touch_target(touch, 0.0))
            .help("Create a Rex space with a shell"),
        )
        .child(with_availability(
            menu_item("new-agent", "New agent…", false, |s, tx| {
                reset_menu(s);
                s.begin_launch(tx);
            })
            .press_on_return()
            .min_h(touch_target(touch, 0.0))
            .help(if s.hq_worker.is_some() {
                "Start Claude or Codex"
            } else {
                "Agent launches need the HQ connection"
            }),
            s.hq_worker.is_some(),
        ))
        .child(
            menu_item("new-shell", "New shell…", false, |s, tx| {
                reset_menu(s);
                s.begin_shell_launch(tx);
            })
            .press_on_return()
            .min_h(touch_target(touch, 0.0))
            .help("Choose a folder and space for a shell"),
        )
}

pub(super) fn can_group(s: &State) -> bool {
    show_agents(s, Catalog::new(s).agent_sections(s).len())
}

pub(super) fn group_caption(s: &State) -> &'static str {
    if s.command.preferences.by_space {
        "Group agents by status"
    } else {
        "Group agents by space"
    }
}

pub(super) fn toggle_grouping(s: &mut State, _: &mut Tx) {
    let by_space = !s.command.preferences.by_space;
    CommandView::change(s, move |prefs| prefs.by_space = by_space);
}

fn options_menu(s: &State, online: bool, touch: bool) -> El {
    anchored_menu("sidebar-options-menu", "Sidebar options", OPTIONS)
        .modal_tx(true, close_menu)
        .w(200.0)
        .child(with_availability(
            menu_item("show-repos", "Browse repositories", false, |s, tx| {
                reset_menu(s);
                repositories::from_sidebar(s, tx, OPTIONS);
            })
            .press_on_return()
            .min_h(touch_target(touch, 0.0)),
            online,
        ))
        .children(can_group(s).then(|| {
            menu_item("group-agents", group_caption(s), false, |s, tx| {
                close_menu(s, tx);
                toggle_grouping(s, tx);
            })
            .press_on_return()
            .min_h(touch_target(touch, 0.0))
        }))
}

mod archive;
mod space_order;
pub(crate) use space_order::poll;
pub(super) use space_order::{PendingMove, bind as bind_space};

fn compact_mode(s: &State) -> bool {
    s.compact_drawer != Some(crate::ui::Drawer::Sessions)
        && pane_sizes::width(s, pane_sizes::Pane::Sidebar) < FULL_SIDEBAR_MIN
}

pub(super) fn set_space_folded(s: &mut State, space: &str, folded: bool) {
    let space = space.to_owned();
    CommandView::change(s, move |prefs| {
        if folded {
            prefs.folded_spaces.insert(space.clone());
        } else {
            prefs.folded_spaces.remove(&space);
        }
    });
}

pub(super) fn with_archive(s: &State, width: f32, touch: bool, live: El) -> El {
    col().w_full().child(live).children(archive::view(s, width, touch))
}

pub(super) fn wanted_archive_height(s: &State, width: f32, touch: bool) -> f32 {
    archive::wanted_height(s, width, touch)
}

pub(super) fn show_agents(s: &State, group_rows: usize) -> bool {
    group_rows > 0 || archive::count(s) > 0
}

pub(super) fn showing_archive_ages(s: &State) -> bool {
    super::showing_shell_workspace(s)
        && !s.today.open
        && pane_sizes::Pane::Sidebar.visible(s)
        && !compact_mode(s)
        && !s.command.preferences.agents_collapsed
        && s.command.preferences.sidebar_archive_open
        && !s.archive.visible.is_empty()
}

pub(super) fn space_avatar(label: &str) -> El {
    let initial = label
        .chars()
        .next()
        .map_or_else(|| "·".to_owned(), |letter| letter.to_uppercase().collect());
    let index = label.bytes().fold(0, u8::wrapping_add) as usize % 4;
    let accent = [theme::PINE, theme::INFO, theme::IRIS, theme::GREEN][index];
    let fill = color(theme::CHROME).mix(color(accent), 0.22);
    let ink = crate::ui::readable_ink(color(theme::TEXT), fill, 4.5);
    row()
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .fill(fill)
        .child(
            text(initial)
                .font(font(pt(11.0), 500.0))
                .color(ink),
        )
}

fn toggle_section(s: &mut State, tx: &mut Tx, section: Section) {
    let collapsed = !section.collapsed(s);
    CommandView::change(s, move |prefs| match section {
        Section::Spaces => prefs.spaces_collapsed = collapsed,
        Section::Agents => prefs.agents_collapsed = collapsed,
    });
    tx.focus_when_shown(section.disclosure_key(), tx.by_keys());
    if !collapsed && let Some(target) = &s.snapshot.selected {
        match section {
            Section::Spaces => tx.scroll_into_view_in(SPACES, format!("space/{}", target.session)),
            Section::Agents => tx.scroll_into_view_in(AGENTS, format!("block/{}", target.block)),
        }
    }
}

pub(super) fn spaces_disclosure(s: &State, count: usize, compact: bool, touch: bool) -> El {
    disclosure(s, Section::Spaces, count, compact, touch)
}

pub(super) fn agents_disclosure(s: &State, count: usize, compact: bool, touch: bool) -> El {
    disclosure(s, Section::Agents, count, compact, touch)
}

fn disclosure(s: &State, section: Section, count: usize, compact: bool, touch: bool) -> El {
    let collapsed = section.collapsed(s);
    let title = match section {
        Section::Spaces => "Spaces",
        Section::Agents => "Agents",
    };
    let action = if collapsed { "Show" } else { "Hide" };
    row()
        .key(section.disclosure_key())
        .role("button")
        .label(format!("{action} {title}"))
        .expanded(!collapsed)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .radius(4.0)
        .hover(color(theme::CHROME))
        .px(5.0)
        .h(touch_target(touch, 25.0))
        .gap(if compact { 4.0 } else { 6.0 })
        .items_center()
        .on_press_tx(crate::journal::press(
            match section { Section::Spaces => "spaces-toggle", Section::Agents => "agents-toggle" },
            move |s, tx| toggle_section(s, tx, section),
        ))
        .on_key(move |s: &mut State, event, tx| {
            let collapsed = section.collapsed(s);
            if event.mods == Default::default()
                && (event.key == Key::Enter
                    || (event.key == Key::Right && collapsed)
                    || (event.key == Key::Left && !collapsed))
            {
                if !tx.key_repeat() {
                    toggle_section(s, tx, section);
                }
                true
            } else {
                false
            }
        })
        .child(
            text(if collapsed { "▸" } else { "▾" })
                .font(font(pt(11.0), 500.0))
                .color(color(theme::MUTED)),
        )
        .child(
            text(title)
                .font(font(pt(if compact { 10.0 } else { 12.0 }), 500.0))
                .color(color(theme::TEXT)),
        )
        .children((!compact && (section == Section::Agents || !super::restoring_catalog(s))).then(|| {
            text(count.to_string())
                .font(font(pt(11.0), 500.0).mono())
                .color(color(theme::MUTED))
        }))
}

pub(super) fn compact(
    s: &State,
    catalog: &Catalog<'_>,
    sidebar_width: f32,
    touch: bool,
) -> Option<El> {
    // Only a docked desktop sidebar can be expanded. A narrow drawer
    // still needs the New menu, space controls and archived tasks.
    if s.compact_layout || sidebar_width >= FULL_SIDEBAR_MIN {
        return None;
    }
    let header_height = touch_target(touch, 28.0);
    let row_height = touch_target(touch, COMPACT_ROW);
    let spaces_collapsed = s.command.preferences.spaces_collapsed;
    let mut spaces = col().w_full().gap(2.0);
    for (space, tabs) in catalog.spaces.iter().filter(|_| !spaces_collapsed) {
        let current = tabs.iter().any(|tab| tab.is_current(s));
        let status = if tabs.iter().any(|tab| tab.group == Some(Group::NeedsYou)) {
            Some("blocked")
        } else if tabs.iter().any(|tab| tab.group == Some(Group::Done)) {
            Some("done")
        } else {
            None
        };
        let mut card = row()
            .key(format!("space/{}", space.session_id))
            .h(row_height)
            .w_full()
            .gap(4.0)
            .radius(4.0)
            .px(6.0)
            .items_center()
            .fill(color(if current {
                theme::SELECTED
            } else {
                theme::PANEL
            }))
            .hover(color(if current {
                theme::SELECTED
            } else {
                theme::CHROME
            }))
            .child(space_avatar(&space.label))
            .child(
                text(&space.label)
                    .font(font(pt(10.0), 500.0))
                    .color(color(theme::TEXT))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .children(status.map(dot));
        if let Some(target) = catalog.space_target(s, space, tabs) {
            let server = crate::servers::label(s, &target);
            let title = task_row::with_server(&space.label, server);
            card = card
                .children(server.map(|name| task_row::server_badge(name, true)))
                .role("button")
                .label(&title)
                .help(title)
                .focusable(true)
                .focus_ring(1.0, 0.0, color(theme::LINK))
                .on_press_tx(crate::journal::press(
                    "space-row",
                    move |s: &mut State, tx| s.open_terminal(&target, tx),
                ));
            card = bind_space(card, s, &space.session_id);
        }
        spaces = spaces.child(card);
    }
    let sections = catalog.agent_sections(s);
    let groups = sections.len();
    let show_agents = show_agents(s, groups);
    let agents_collapsed = s.command.preferences.agents_collapsed;
    let mut count = 0;
    let mut agents = col().w_full().gap(2.0);
    for (index, section) in sections.into_iter().filter(|_| !agents_collapsed).enumerate() {
        if index > 0 {
            agents = agents.child(divider().key(format!("agent-group-gap/{}", section.id)));
        }
        if section.foldable {
            let caption = if section.folded {
                "Expand Settled"
            } else {
                "Collapse Settled"
            };
            agents = agents.child(
                chrome_button(
                    SETTLED,
                    if section.folded { "▸" } else { "▾" },
                    false,
                    toggle_settled,
                )
                .w_full()
                .min_h(touch_target(touch, 0.0))
                .label(caption)
                .expanded(!section.folded)
                .help(caption),
            );
        }
        if !section.folded {
            let peers = order::Peers::new(s, &section.tabs);
            for tab in section.tabs {
                count += 1;
                agents = agents.child(task_row::compact(
                    s,
                    tab,
                    (count <= 9).then_some(count),
                    peers.of(s, tab),
                    touch,
                ));
            }
        }
    }
    let agents_pane = col()
        .key("command-agents-pane")
        .w_full()
        .child(row().w_full().h(header_height).center().child(agents_disclosure(
            s, count, true, touch,
        )));
    let agents_pane = if agents_collapsed {
        agents_pane.h(header_height)
    } else {
        agents_pane.grow(1.0).min_h(MIN_AGENT_PANE_HEIGHT).child(scroll(
            AGENTS, window_rows(agents, "command-agent-rows", groups + count, row_height),
        ))
    };
    let spaces_pane = col()
        .key("command-spaces-pane")
        .w_full()
        .min_h(header_height)
        .shrink();
    let spaces_pane = if spaces_collapsed {
        spaces_pane.h(header_height)
    } else if show_agents {
        spaces_pane.h(spaces_height(
            s,
            catalog.spaces.len(),
            0,
            groups,
            count,
            0.0,
            touch,
        ))
    } else {
        spaces_pane.grow(1.0)
    };
    Some(
        col()
            .key("command-sidebar")
            .w(sidebar_width)
            .h_full()
            .min_h(0.0)
            .fill(color(theme::PANEL))
            .padding(1.0)
            .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
            .on_layout_tx(layout)
            .on_key(key)
            .child(
                spaces_pane
                    .child(row().w_full().h(header_height).center().child(spaces_disclosure(
                        s,
                        catalog.spaces.len(),
                        true,
                        touch,
                    )))
                    .children((!spaces_collapsed).then(|| {
                        scroll(
                            SPACES,
                            window_rows(
                                spaces,
                                "command-space-rows",
                                catalog.spaces.len(),
                                row_height,
                            ),
                        )
                    })),
            )
            .children(
                show_agents
                    .then(|| {
                        [divider(), agents_pane]
                    })
                    .into_iter()
                    .flatten(),
            )
            .children(((spaces_collapsed && !show_agents) || (show_agents && agents_collapsed))
                .then(|| rune::el().grow(1.0)))
            .child(
                row().w_full().h(touch_target(touch, 34.0)).center().child(
                    chrome_button("expand-sidebar", "Expand", false, pane_sizes::reset_sidebar)
                        .press_on_return()
                        .h(header_height)
                        .label(if show_agents {
                            "Expand Spaces and Agents"
                        } else {
                            "Expand Spaces"
                        })
                        .help("Restore the default sidebar width"),
                ),
            ),
    )
}

pub(super) fn window_rows(list: El, key: &str, count: usize, estimate: f32) -> El {
    // Preserve identity as rows cross the virtualization threshold and
    // the archive appears alongside live agents.
    let list = list.key(key);
    if count > WINDOW_LIMIT {
        list.growth(GrowthSpec::default()).virtualize(estimate)
    } else {
        list
    }
}

pub(super) fn toggle_settled(s: &mut State, tx: &mut Tx) {
    set_settled(s, !s.command.preferences.fold_settled, tx);
}

fn set_settled(s: &mut State, folded: bool, tx: &mut Tx) {
    CommandView::change(s, move |prefs| prefs.fold_settled = folded);
    tx.focus(SETTLED, tx.by_keys());
    tx.scroll_into_view_in(AGENTS, SETTLED);
}

pub(super) fn reveal(key: &str, tx: &mut Tx) {
    let scroller = if key.starts_with("space/") {
        SPACES
    } else {
        AGENTS
    };
    tx.scroll_into_view_in(scroller, key);
}

pub(super) fn layout(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
    if !s.compact_layout && s.command.sidebar_menu.is_some() && width < FULL_SIDEBAR_MIN {
        reset_menu(s);
    }
    if (height - s.command.sidebar_height).abs() >= 0.5 {
        s.command.sidebar_height = height;
    } else {
        tx.live_only();
    }
}

pub(super) fn spaces_height(
    s: &State,
    spaces: usize,
    shells: usize,
    groups: usize,
    agents: usize,
    archive_height: f32,
    touch: bool,
) -> f32 {
    // Reserve space for both section headings and at least a few agent rows.
    let header = touch_target(touch, HEADER);
    let space_row = touch_target(touch, SPACE_ROW);
    let shell_row = touch_target(touch, SHELL_ROW);
    let agent_row = touch_target(touch, order::ROW_HEIGHT);
    let footer = touch_target(touch || s.compact_layout, FOOTER);
    let available = (s.command.sidebar_height - footer - 2.0).max(260.0);
    let wanted_spaces = header
        + INSET * 2.0
        + spaces as f32 * (space_row + 2.0)
        + shells as f32 * (shell_row + 2.0);
    let wanted_agents = header
        + INSET * 2.0
        + groups.max(1) as f32 * (GROUP_ROW + order::ROW_GAP + order::GROUP_GAP)
        + agents as f32 * (agent_row + order::ROW_GAP)
        + archive_height;
    let keep_agents = wanted_agents
        .min(header + INSET * 2.0 + GROUP_ROW + 3.0 * (agent_row + order::ROW_GAP));
    let cap = (available * 0.4)
        .max(available - wanted_agents)
        .min(available - keep_agents);
    let minimum = wanted_spaces.min(header + INSET * 2.0 + 2.0 * space_row);
    wanted_spaces.min(cap).max(minimum)
}

pub(super) fn scroll(key: &str, contents: El) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.0)
        .scroll_margin(10.0)
        .child(col().w_full().px(10.0).pb(INSET * 2.0).child(contents))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Spaces,
    Agents,
}

impl Section {
    fn disclosure_key(self) -> &'static str {
        match self {
            Self::Spaces => SPACES_DISCLOSURE,
            Self::Agents => AGENTS_DISCLOSURE,
        }
    }

    fn collapsed(self, s: &State) -> bool {
        match self {
            Self::Spaces => s.command.preferences.spaces_collapsed,
            Self::Agents => s.command.preferences.agents_collapsed,
        }
    }
}

struct NavRow {
    key: String,
    section: Section,
    space: Option<String>,
    target: Option<Target>,
    can_fold: bool,
    active: bool,
}

impl NavRow {
    fn focus(&self, tx: &mut Tx) {
        self.reveal_focus(tx);
        tx.live_only();
    }

    fn reveal_focus(&self, tx: &mut Tx) {
        let scroller = match self.section {
            Section::Spaces => SPACES,
            Section::Agents => AGENTS,
        };
        tx.focus_when_shown(&self.key, true);
        if self.key != self.section.disclosure_key() {
            tx.scroll_into_view_in(scroller, &self.key);
        }
    }

    fn terminal(&self, s: &State) -> Option<Target> {
        let session = self.space.as_ref()?;
        if let Some(target) = &self.target {
            Some(target.clone())
        } else {
            let catalog = Catalog::new(s);
            let (space, tabs) = catalog
                .spaces
                .iter()
                .find(|(space, _)| &space.session_id == session)?;
            catalog.space_target(s, space, tabs)
        }
    }
}

fn action(s: &mut State, row: &NavRow, key: &str, tx: &mut Tx) -> bool {
    if tx.key_repeat() {
        return true;
    }
    if key == "r" && row.key.starts_with("space/") {
        if let Some(space) = &row.space {
            rename::space(s, space, tx);
        }
        return true;
    }
    let target = row.terminal(s);
    if key == "c" {
        if s.hq_worker.is_some() {
            s.begin_launch_from(target.as_ref(), tx);
        } else {
            navigation::set_feedback(s, "Agent launches need the HQ connection".into(), tx);
        }
        return true;
    }
    let Some(target) = target else { return false };
    if row.key.starts_with("space/") && key != "t" {
        return false;
    }
    match key {
        "r" => rename::task(s, &target, tx),
        "t" => {
            s.open_terminal(&target, tx);
            if s.snapshot.selected.as_ref() == Some(&target) {
                s.new_terminal(&target.session);
            }
        }
        "w" if s.hq_worker.is_some() => s.edit_wait(target, tx),
        "u" if s.hq_worker.is_some() => {
            let wait = s
                .attention
                .waits
                .iter()
                .find(|wait| wait.target == target && !wait.id.is_empty())
                .map(|wait| wait.id.clone());
            if let Some(id) = wait {
                s.return_from_wait(&id, &target, tx);
            } else {
                navigation::set_feedback(s, "This task has no wait".into(), tx);
            }
        }
        "a" => {
            let mut questions = Questions::default();
            for question in s
                .attention
                .questions
                .iter()
                .filter(|question| question.target == target)
            {
                questions.add(question);
            }
            let Some(id) = questions
                .latest_approval
                .or(questions.oldest_question)
                .map(|question| question.id.clone())
            else {
                return false;
            };
            return inspector::show_question(s, tx, &target, &id);
        }
        "p" if s.review.worker.is_some() => pulls::open_task(s, target, tx),
        "e" if row.section == Section::Agents && s.hq_expected() => {
            s.show_epic_for(Some(&target), tx);
        }
        "R" if row.section == Section::Agents && s.review.worker.is_some() => {
            let pr = Catalog::new(s)
                .all()
                .find(|tab| {
                    tab.space.session_id == target.session && tab.block.block_id == target.block
                })
                .and_then(|tab| tab.review_pr.map(str::to_owned));
            if let Some(pr) = pr {
                s.open_review_for(pr, target, tx);
            } else {
                navigation::set_feedback(s, "This agent has no linked review".into(), tx);
            }
        }
        "x" => {
            s.open_terminal(&target, tx);
            if s.snapshot.selected.as_ref() == Some(&target) {
                s.ask_terminal_close(target, tx);
            }
        }
        "X" => crate::task_cleanup_ui::open(s, &target, tx),
        "y" if row.section == Section::Agents => super::session_ref::copy(s, &target, tx),
        "P" if row.section == Section::Agents && row.key.starts_with("block/") => {
            order::toggle_pinned(s, &target.block, tx);
        }
        _ => return false,
    }
    true
}

fn rows(s: &State) -> Vec<NavRow> {
    let model = Catalog::new(s);
    let compact = compact_mode(s);
    let mut rows = Vec::new();
    let spaces_collapsed = s.command.preferences.spaces_collapsed;
    if spaces_collapsed {
        rows.push(NavRow {
            key: SPACES_DISCLOSURE.into(),
            section: Section::Spaces,
            space: None,
            target: None,
            can_fold: false,
            active: false,
        });
    }
    for (space, tabs) in model.spaces.iter().filter(|_| !spaces_collapsed) {
        let id = &space.session_id;
        if model.space_target(s, space, tabs).is_some() {
            rows.push(NavRow {
                key: format!("space/{id}"),
                section: Section::Spaces,
                space: Some(id.clone()),
                target: None,
                can_fold: !compact && tabs.iter().any(|tab| tab.group.is_none()),
                active: s
                    .snapshot
                    .selected
                    .as_ref()
                    .is_some_and(|target| target.session == *id),
            });
        }
        if !compact && !s.command.preferences.folded_spaces.contains(id) {
            rows.extend(
                super::tabs::plain_tabs(s, space, tabs)
                    .into_iter()
                    .map(|tab| NavRow {
                        key: format!("block/{}", tab.anchor),
                        section: Section::Spaces,
                        space: Some(id.clone()),
                        target: Some(tab.target.id()),
                        can_fold: false,
                        active: tab.target.is_current(s),
                    }),
            );
        }
    }
    let sections = model.agent_sections(s);
    if s.command.preferences.agents_collapsed {
        if show_agents(s, sections.len()) {
            rows.push(NavRow {
                key: AGENTS_DISCLOSURE.into(),
                section: Section::Agents,
                space: None,
                target: None,
                can_fold: false,
                active: false,
            });
        }
        return rows;
    }
    for section in sections {
        if section.foldable {
            rows.push(NavRow {
                key: SETTLED.into(),
                section: Section::Agents,
                space: None,
                target: None,
                can_fold: false,
                active: section.folded && section.tabs.iter().any(|tab| tab.is_current(s)),
            });
        }
        if !section.folded {
            rows.extend(section.tabs.into_iter().map(|tab| NavRow {
                key: format!("block/{}", tab.block.block_id),
                section: Section::Agents,
                space: Some(tab.space.session_id.clone()),
                target: Some(tab.id()),
                can_fold: false,
                active: tab.is_current(s),
            }));
        }
    }
    if !compact && archive::count(s) > 0 {
        rows.push(NavRow {
            key: archive::TOGGLE.into(),
            section: Section::Agents,
            space: None,
            target: None,
            can_fold: true,
            active: false,
        });
        if s.command.preferences.sidebar_archive_open && s.hq_worker.is_some() {
            rows.extend(
                archive::entries(s)
                    .filter(|agent| agent.archive_ready())
                    .map(|agent| NavRow {
                        key: format!("{}{}", archive::ROW, agent.id),
                        section: Section::Agents,
                        space: None,
                        target: None,
                        can_fold: false,
                        active: false,
                    }),
            );
        }
    }
    rows
}

fn task_control_owner(key: &str) -> Option<&str> {
    [
        "task-attention/",
        "task-questions/",
        "task-pulls/",
        "task-epic/",
        "task-review/",
    ]
    .into_iter()
    .find_map(|prefix| key.strip_prefix(prefix))
}

pub(super) fn focus_main(s: &mut State, tx: &mut Tx) {
    let rows = rows(s);
    let current = tx.focused().and_then(|key| {
        rows.iter()
            .find(|row| row.key == key)
            .map(|row| row.section)
            .or_else(|| {
                includes_focus(key).then(|| {
                    if task_control_owner(key).is_some()
                        || key.starts_with(pulls::SIDEBAR_ROW)
                        || key.starts_with(pulls::SIDEBAR_MORE)
                        || matches!(key, "group-agents" | NEW | "new-agent")
                    {
                        Section::Agents
                    } else {
                        Section::Spaces
                    }
                })
            })
    });
    let in_section = |section| {
        let mut available = rows.iter().filter(move |row| row.section == section);
        available
            .clone()
            .find(|row| row.active)
            .or_else(|| available.next())
    };
    let agents = in_section(Section::Agents);
    let spaces = in_section(Section::Spaces);
    let destination = match current {
        Some(Section::Spaces) => agents.or(spaces),
        Some(Section::Agents) => spaces.or(agents),
        None if agents.is_some_and(|row| row.active) => agents,
        None => spaces.or(agents),
    };
    pane_sizes::show(s, pane_sizes::Pane::Sidebar);
    if let Some(destination) = destination {
        destination.reveal_focus(tx);
    } else {
        focus_empty_workspace(s, tx);
    }
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.today.open || !super::showing_shell_workspace(s) {
        return false;
    }
    if leader::key(s, event, tx, leader::Terminal::Main) {
        return true;
    }
    let mods = event.mods;
    let shifted_action =
        matches!(&event.key, Key::Text(key) if matches!(key.as_str(), "R" | "X" | "P"));
    if mods.alt
        || mods.cmd
        || mods.ctrl
        || mods.logo
        || (mods.shift && event.key != Key::Tab && !shifted_action)
    {
        return false;
    }
    let Some(focus) = tx.focused() else {
        return false;
    };
    let inline = if event.key == Key::Tab {
        focus
            .strip_prefix(pulls::SIDEBAR_ROW)
            .and_then(|row| row.split_once('/').map(|(block, _)| block))
            .or_else(|| focus.strip_prefix(pulls::SIDEBAR_MORE))
    } else {
        None
    };
    let parent = task_control_owner(focus)
        .or(inline)
        .map(|block| format!("block/{block}"));
    let key = parent.as_deref().unwrap_or(focus);
    if !key.starts_with("space/")
        && !key.starts_with("block/")
        && key != SPACES_DISCLOSURE
        && key != AGENTS_DISCLOSURE
        && key != SETTLED
        && !key.starts_with(archive::ROW)
        && key != archive::TOGGLE
    {
        return false;
    }
    if parent.is_none()
        && let Key::Text(text) = &event.key
    {
        match text.as_bytes() {
            [digit @ b'1'..=b'9'] => {
                if !tx.key_repeat() {
                    navigation::numbered_agent(s, usize::from(digit - b'1'), tx);
                }
                return true;
            }
            b"/" => {
                if !tx.key_repeat() {
                    finder::toggle(s, tx);
                }
                return true;
            }
            b"v" => {
                if !tx.key_repeat() {
                    toggle_grouping(s, tx);
                }
                return true;
            }
            _ => {}
        }
    }
    let requested = match &event.key {
        Key::Text(key) if key == "j" => Key::Down,
        Key::Text(key) if key == "k" => Key::Up,
        Key::Text(key) if key == "h" => Key::Left,
        Key::Text(key) if key == "l" => Key::Right,
        Key::Text(key)
            if matches!(
                key.as_str(),
                "r" | "c" | "t" | "w" | "u" | "a" | "p" | "P" | "e" | "R" | "x" | "X" | "y"
            ) =>
        {
            event.key.clone()
        }
        Key::Down | Key::Up | Key::Left | Key::Right | Key::Tab | Key::Escape | Key::Enter => {
            event.key.clone()
        }
        _ => return false,
    };
    if parent.is_some()
        && !matches!(
            requested,
            Key::Up | Key::Down | Key::Left | Key::Tab | Key::Escape
        )
    {
        return false;
    }
    let rows = rows(s);
    let Some(index) = rows.iter().position(|row| row.key == key) else {
        return false;
    };
    let current = &rows[index];
    match requested {
        Key::Left if parent.is_some() => current.focus(tx),
        Key::Text(key) => return action(s, current, &key, tx),
        Key::Enter | Key::Left | Key::Right if current.key == SETTLED => {
            if tx.key_repeat() {
                tx.live_only();
                return true;
            }
            let was_folded = s.command.preferences.fold_settled;
            let folded = if requested == Key::Enter {
                !was_folded
            } else {
                requested == Key::Left
            };
            if folded != was_folded {
                set_settled(s, folded, tx);
            } else if !folded
                && let Some(row) = rows
                    .get(index + 1)
                    .filter(|row| row.key.starts_with("block/"))
            {
                row.focus(tx);
            } else {
                tx.live_only();
            }
        }
        Key::Enter if current.key == archive::TOGGLE => {
            if !tx.key_repeat() {
                archive::set_open(s, !s.command.preferences.sidebar_archive_open, tx);
            }
        }
        Key::Enter if current.key.starts_with(archive::ROW) => {
            let id = &current.key[archive::ROW.len()..];
            let archived_at = s
                .archive
                .find_agent(id)
                .filter(|agent| agent.visible_in_archive() && agent.archive_ready())
                .and_then(|agent| agent.archived_at);
            if !tx.key_repeat()
                && let Some(at) = archived_at
            {
                s.resume_agent(id, at);
            }
        }
        Key::Enter
            if current.can_fold
                && current.key.starts_with("space/")
                && !compact_mode(s)
                && let Some(space) = &current.space =>
        {
            if tx.key_repeat() {
                tx.live_only();
            } else {
                let folded = s.command.preferences.folded_spaces.contains(space);
                set_space_folded(s, space, !folded);
            }
        }
        Key::Enter if let Some(target) = current.terminal(s) => {
            if !tx.key_repeat() {
                open_terminal(s, &target, tx);
            }
        }
        Key::Escape
            if crate::system_back::is_back(event)
                && s.compact_drawer == Some(crate::ui::Drawer::Sessions) =>
        {
            return false;
        }
        Key::Escape => tx.focus("terminal", false),
        Key::Up => rows[(index + rows.len() - 1) % rows.len()].focus(tx),
        Key::Down => rows[(index + 1) % rows.len()].focus(tx),
        Key::Tab => {
            let other = || rows.iter().filter(|row| row.section != current.section);
            if let Some(row) = other()
                .find(|row| row.active && row.key.starts_with("block/"))
                .or_else(|| other().find(|row| row.active))
                .or_else(|| other().next())
            {
                if inline.is_some() && pulls::restore_preview(s) {
                    row.reveal_focus(tx);
                } else {
                    row.focus(tx);
                }
            } else {
                return false;
            }
        }
        Key::Left | Key::Right if current.key == archive::TOGGLE => {
            let open = requested == Key::Right;
            if s.command.preferences.sidebar_archive_open != open {
                archive::set_open(s, open, tx);
            } else if open
                && let Some(row) = rows
                    .get(index + 1)
                    .filter(|row| row.key.starts_with(archive::ROW))
            {
                row.focus(tx);
            }
        }
        Key::Left if current.key.starts_with(archive::ROW) => {
            tx.focus(archive::TOGGLE, true);
            tx.scroll_into_view_in(AGENTS, archive::TOGGLE);
            tx.live_only();
        }
        Key::Right if current.section == Section::Agents && current.key.starts_with("block/") => {
            let Some(target) = current.terminal(s) else {
                return false;
            };
            return (!compact_mode(s) && pulls::focus_sidebar_first(s, &target, tx))
                || pulls::preview_task(s, target.clone(), tx)
                || s.preview_terminal(&target, tx);
        }
        Key::Left | Key::Right if current.section == Section::Spaces => {
            let Some(space) = &current.space else {
                return false;
            };
            let fold = requested == Key::Left;
            let folded = s.command.preferences.folded_spaces.contains(space);
            if current.key.starts_with("space/") {
                if !current.can_fold {
                    return false;
                }
                if folded != fold {
                    set_space_folded(s, space, fold);
                } else if !fold
                    && let Some(first) = rows.get(index + 1).filter(|row| {
                        row.space.as_ref() == Some(space)
                            && row.section == Section::Spaces
                            && row.key.starts_with("block/")
                    })
                {
                    first.focus(tx);
                }
            } else if fold
                && let Some(parent) = rows[..index]
                    .iter()
                    .rev()
                    .find(|row| row.key.starts_with("space/"))
            {
                parent.focus(tx);
            }
        }
        _ => return false,
    }
    true
}

pub(super) fn open_terminal(s: &mut State, target: &Target, tx: &mut Tx) {
    pulls::restore_preview(s);
    s.open_terminal(target, tx);
}

pub(super) fn includes_focus(key: &str) -> bool {
    task_control_owner(key).is_some()
        || [
            "block/",
            "space/",
            "fold-space/",
            pulls::SIDEBAR_ROW,
            pulls::SIDEBAR_MORE,
            archive::ROW,
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
        || matches!(
            key,
            SETTLED
                | SPACES_DISCLOSURE
                | AGENTS_DISCLOSURE
                | OPTIONS
                | archive::TOGGLE
                | "group-agents"
                | "show-repos"
                | "new-agent"
                | "new-shell"
                | NEW
                | "new-session"
                | "resize-sidebar"
                | "expand-sidebar"
        )
}
