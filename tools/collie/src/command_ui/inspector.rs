use collie::backend::{Block, Target};
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};
use serde::{Deserialize, Serialize};

use super::{Catalog, CommandView, Tab, pane_sizes::Pane, rename};

mod archive;
mod away;
mod team;
mod response;
pub(crate) use away::{refreshed, window_focus};
mod attention;
pub(crate) mod links;
mod pages;
mod recent;
mod standing;
use crate::{
    State, theme,
    ui::{
        Drawer, anchored_menu, chrome_button, color, controls::target_size, divider, font, label,
        menu_item, status_color, with_availability,
    },
};

pub(crate) fn owns_focus(key: &str) -> bool {
    [
        "inspector-",
        "attention-",
        "question-",
        "wait-card/",
        "wait-return/",
        "wait-link/",
        "wait-review/",
        "wait-review/",
        "standing-agent/",
        "task-link",
        "task-page",
    ]
    .iter()
    .any(|prefix| key.starts_with(prefix))
        || [
            standing::ACTIVE,
            recent::DISCLOSURE,
            recent::CLOSED,
            recent::FOCUS_TERMINAL,
        ]
        .contains(&key)
}

fn section_heading(title: &str, count: usize, tone: theme::Role, help: &str) -> El {
    // Space above a heading sets one section off from the last, with no rule between them.
    row()
        .w_full()
        .pt(10.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .role("heading")
        .label(format!("{title}, {count}"))
        .help(help)
        .child(
            text(title)
                .font(font(11.0, 500.0))
                .color(color(tone))
                .truncate(),
        )
        .child(
            text(count.to_string())
                .font(font(10.5, 550.0).mono())
                .color(color(theme::MUTED)),
        )
}

pub(crate) fn has_visible_ages(s: &State) -> bool {
    attention::has_visible_ages(s) || archive::has_visible_ages(s)
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Panel {
    #[default]
    Activity,
    Pulls,
    Archive,
    Git,
}

impl Panel {
    const ALL: [Self; 4] = [Self::Activity, Self::Pulls, Self::Archive, Self::Git];

    fn tab(self) -> (&'static str, &'static str) {
        match self {
            Self::Activity => ("inspector-activity", "Activity"),
            Self::Pulls => ("inspector-pulls", "PRs"),
            Self::Archive => ("inspector-archive", "Archive"),
            Self::Git => ("inspector-git", "Git"),
        }
    }

    fn available(self, s: &State) -> bool {
        self == Self::Activity || s.hq_expected()
    }

    pub(super) fn open(self, s: &mut State, tx: &mut Tx) {
        super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
        self.select(s);
        tx.focus_when_shown(self.tab().0, true);
    }

    fn select(self, s: &mut State) {
        s.command.inspector.picker_open = false;
        s.command.inspector.pulls.keep_tab();
        s.command.inspector.panel = self;
        if self != s.command.preferences.inspector_panel {
            CommandView::change(s, move |prefs| prefs.inspector_panel = self);
        }
    }

    fn key(self, s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.mods != Default::default() {
            return false;
        }
        let visible = || Self::ALL.into_iter().filter(|panel| panel.available(s));
        let choice = match &event.key {
            Key::Home => visible().next(),
            Key::End => visible().next_back(),
            Key::Left => visible().rev().skip_while(|panel| *panel != self).nth(1),
            Key::Right => visible().skip_while(|panel| *panel != self).nth(1),
            _ => None,
        };
        if let Some(next) = choice {
            next.select(s);
            tx.focus(next.tab().0, true);
            return true;
        }
        self == Self::Activity
            && active(s) == Self::Activity
            && attention::move_focus(s, event, tx, None)
    }
}

#[derive(Default)]
pub(super) struct Inspector {
    pub panel: Panel,
    pub(super) picker_open: bool,
    archive: archive::View,
    away: away::Away,
    pub(super) pulls: super::pulls::View,
    expanded_question: Option<String>,
    reply: Option<String>,
    expanded_notes: Option<String>,
    expanded_closed_requests: Option<String>,
    links: links::Links,
    pages: pages::Pages,
    terminal_details: Option<(Target, bool)>,
    activity_hint: attention::HintFocus,
    pulls_keyboard: bool,
}

impl Inspector {
    pub(super) fn disconnect(&mut self) {
        self.pulls.interrupted();
        self.away = away::Away::default();
        self.reply = None;
    }
}

const PICKER: &str = "inspector-panel-picker";

fn panel_option_key(panel: Panel) -> String {
    format!("inspector-option/{}", panel.tab().0)
}

pub(crate) fn take_focus_trigger(s: &mut State) -> Option<&'static str> {
    std::mem::take(&mut s.command.inspector.picker_open).then_some(PICKER)
}

pub(crate) fn panel_options(s: &State, touch: bool) -> Option<El> {
    if !s.command.inspector.picker_open
        || !Pane::Inspector.visible(s)
        || !s.hq_expected()
        || s.today.open
        || !super::showing_shell_workspace(s)
    {
        return None;
    }
    let selected = active(s);
    let menu = anchored_menu("inspector-panel-options", "Inspector panels", PICKER);
    let menu = if touch {
        menu.anchored_fit(PICKER, Side::Bottom, Align::End, 4.0)
            .anchored_in("agent-inspector")
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
    } else {
        menu
    };
    Some(
        menu.modal_tx(true, |s, tx| {
                if let Some(trigger) = take_focus_trigger(s) {
                    tx.focus_when_shown(trigger, tx.by_keys());
                }
            })
            .w(156.0)
            .children(
                Panel::ALL
                    .into_iter()
                    .filter(|panel| panel.available(s))
                    .map(|panel| {
                        let (key, title) = panel.tab();
                        let caption = match panel {
                            Panel::Activity => "From agents",
                            Panel::Pulls => "Pull requests",
                            _ => title,
                        };
                        menu_item(
                            &panel_option_key(panel),
                            caption,
                            panel == selected,
                            move |s, tx| {
                                panel.select(s);
                                tx.focus_when_shown(key, tx.by_keys());
                            },
                        )
                        .h(target_size(touch, 28.0))
                    }),
            ),
    )
}

pub(super) fn archived_target(s: &State, target: &Target) -> bool {
    s.archive.contains_target(target)
        && !s
            .attention
            .agents
            .iter()
            .any(|agent| &agent.target == target)
}

/// A small muted heading, with an age after it when there is one: the inspector's one label
/// style.
fn muted_heading(title: &str, age: Option<String>) -> El {
    let caption = match age {
        Some(age) => format!("{title} · {age}"),
        None => title.to_owned(),
    };
    text(caption)
        .font(font(11.0, 500.0))
        .color(color(theme::MUTED))
        .min_w(0.0)
        .truncate()
}

/// One link in the Activity footer: quiet text that opens what it names.
pub(super) fn quiet_link(
    key: &str,
    title: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let focus = key.to_owned();
    let control = key.to_owned();
    let action = move |s: &mut State, tx: &mut Tx| {
        crate::journal::pressed(s, &control, tx);
        action(s, tx);
    };
    row()
        .key(key)
        .role("button")
        .label(title)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .h(22.0)
        .px(4.0)
        .center()
        .radius(4.0)
        .hover(color(theme::BORDER))
        .on_press_tx(action)
        .on_key(move |s, event, tx| attention::move_focus(s, event, tx, Some(&focus)))
        .child(
            text(title)
                .font(font(11.5, 500.0))
                .color(color(theme::MUTED))
                .truncate(),
        )
}

/// A footer link that shows or hides something below the footer.
fn footer_toggle(
    key: &'static str,
    title: &str,
    open: bool,
    action: impl Fn(&mut State, &mut Tx) + Clone + 'static,
) -> El {
    let press = action.clone();
    quiet_link(key, title, press)
        .expanded(open)
        .fill(if open {
            color(theme::SELECTED)
        } else {
            rune::Color::TRANSPARENT
        })
        .on_key(move |s, event, tx| {
            if event.key == Key::Enter && event.mods == Default::default() {
                if !tx.key_repeat() {
                    action(s, tx);
                }
                true
            } else {
                attention::move_focus(s, event, tx, Some(key))
            }
        })
}

const REPORT_LINK: &str = "task-report-status";
const DETAILS_LINK: &str = "inspector-terminal-details";

/// The footer links in the order they show, for Up and Down.
pub(super) fn footer_keys(s: &State) -> Vec<&'static str> {
    let catalog = Catalog::new(s);
    let Some(tab) = catalog.all().find(|tab| tab.is_current(s)) else {
        return Vec::new();
    };
    let mut keys: Vec<_> = recent::disclosures(s).collect();
    if cfg!(collie_webview) && crate::reports::published(s, &tab.id()).is_some() {
        keys.push(REPORT_LINK);
    }
    if s.hq_expected()
        && let Some(agent) = tab.agent
        && pages::any(s, agent)
    {
        keys.push(pages::PAGES);
    }
    if s.hq_expected()
        && tab.block.terminal()
        && let Some(agent) = tab.agent
    {
        keys.push(super::pulls::footer_key(s, agent));
    }
    if s.hq_expected() && tab.agent.is_some() {
        keys.push(links::LINK);
    }
    if tab.provider.is_some() {
        keys.push(DETAILS_LINK);
    }
    keys
}

/// The quiet line under the requests: closed requests, the task report, pull requests and
/// terminal details, each opening what it names, with whatever is open shown below it.
fn footer(s: &State, tab: &Tab<'_>, online: bool, touch: bool) -> El {
    let now = crate::ui::unix_time();
    let target = tab.id();
    let mut links: Vec<El> = recent::notes_link(s)
        .into_iter()
        .chain(recent::closed_link(s))
        .collect();
    #[cfg(collie_webview)]
    if let Some(report) = crate::reports::published(s, &target) {
        let owner = target.clone();
        let update = crate::reports::updated(report.modified);
        let accessible = update.as_deref().map_or_else(
            || "Task report".to_owned(),
            |update| format!("Task report, {}", update.to_lowercase()),
        );
        links.push(with_availability(
            quiet_link(REPORT_LINK, "Report", move |s, _| {
                crate::local_html::show_task(s, &owner);
            })
            .label(&accessible)
            .help(update.as_deref().unwrap_or("Open the task report")),
            s.hq_worker.is_some(),
        ));
    }
    if s.hq_expected()
        && let Some(agent) = tab.agent
    {
        links.extend(pages::footer_link(s, agent));
    }
    if s.hq_expected()
        && online
        && tab.block.terminal()
        && let Some(agent) = tab.agent
    {
        links.push(super::pulls::footer_link(s, agent));
    }
    if s.hq_expected()
        && let Some(agent) = tab.agent
    {
        links.push(self::links::footer_link(s, agent));
    }
    // With only Rex connected this may be the entire Details drawer.
    // Keep explicit choices scoped to the terminal that was toggled.
    let details_open = tab.provider.is_none() || s.command.inspector.terminal_details
        .as_ref()
        .filter(|(owner, _)| owner == &target)
        .map_or_else(|| !s.hq_expected() && links.is_empty(), |(_, open)| *open);
    if tab.provider.is_some() {
        let owner = target.clone();
        links.push(
            footer_toggle(DETAILS_LINK, "Terminal info", details_open, move |s, tx| {
                if s.snapshot.selected.as_ref() == Some(&owner) {
                    s.command.inspector.terminal_details = Some((owner.clone(), !details_open));
                    if !details_open {
                        tx.scroll_into_view_in(attention::OUTER_SCROLL, DETAILS_BODY);
                    }
                }
            })
            .label("Terminal details"),
        );
    }
    let mut line = row()
        .key("inspector-footer")
        .w_full()
        .min_w(0.0)
        // The links' own padding would indent the line; this keeps their text in line with
        // the headings above.
        .ml(if touch { 0.0 } else { -4.0 })
        .gap(if touch { 4.0 } else { 0.0 })
        .flex_wrap()
        .items_center();
    for (index, link) in links.into_iter().enumerate() {
        if touch {
            line = line.child(crate::ui::motion::press(link)
                .h(44.0)
                .min_w(44.0)
                .shrink()
                .px(9.0)
                .border(1.0, color(theme::BORDER)));
        } else {
            if index > 0 {
                line = line.child(text("·").font(font(11.5, 500.0)).color(color(theme::MUTED)));
            }
            line = line.child(link);
        }
    }
    col()
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(line)
        .children(recent::notes(s, now))
        .children(recent::closed_requests(s, now))
        .children(
            tab.agent
                .filter(|_| s.hq_expected())
                .and_then(|agent| pages::body(s, agent, touch)),
        )
        .children(
            tab.agent
                .filter(|_| s.hq_expected())
                .and_then(|agent| self::links::body(s, agent, touch)),
        )
        .children(details_open.then(|| terminal_details(tab, online, touch)))
}

/// The selected task's name, in All, where the requests above come from every task.
fn task_heading(tab: &Tab<'_>) -> El {
    muted_heading(tab.title(), None)
        .key("inspector-active-title")
        .help_when_truncated(tab.title())
}

fn activity(
    s: &State,
    catalog: &Catalog<'_>,
    online: bool,
    tab: Option<&Tab<'_>>,
    scoped: bool,
    touch: bool,
) -> El {
    let mut inspector = col().w_full().padding(12.0).pt(14.0).gap(18.0);
    if s.hq_expected() {
        inspector = inspector.child(attention::view(s, catalog, touch));
    }
    let Some(tab) = tab else {
        if super::restoring_catalog(s) {
            return inspector.child(label("Loading terminal details…").role("status"));
        }
        return inspector.child(label("Select a terminal to inspect its activity."));
    };
    let block = tab.block;
    let mut task = col()
        .key("inspector-active-terminal")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .children((!scoped).then(|| task_heading(tab)))
        .children(
            tab.agent
                .and_then(|agent| crate::task_cleanup_ui::recovery_button(s, agent, touch)),
        );
    if !block.warning.is_empty() {
        task = task.child(
            text(&block.warning)
                .font(font(11.0, 400.0))
                .color(color(theme::WORKING))
                .wrap(),
        );
    }
    if tab.provider.is_none()
        && let Some(reports) = program_reports(block)
    {
        task = task.child(reports);
    }
    inspector.child(task.child(footer(s, tab, online, touch)))
}

fn program_reports(block: &Block) -> Option<El> {
    if block.statuses.is_empty() {
        return None;
    }
    let mut reports = col()
        .key("terminal-program-reports")
        .w_full()
        .gap(10.0)
        .child(label("Program reports"));
    for status in &block.statuses {
        let app = status.application();
        let mut report = col()
            .w_full()
            .gap(7.0)
            .child(
                text(if app.is_empty() { "Program" } else { app })
                    .font(font(13.0, 600.0))
                    .color(color(theme::TEXT))
                    .wrap_anywhere(),
            )
            .child(
                text(if status.kind.is_empty() {
                    status.state.clone()
                } else {
                    format!("{} · {}", status.state, status.kind)
                })
                .font(font(11.0, 500.0))
                .color(status_color(&status.state))
                .wrap_anywhere(),
            );
        if !status.title.is_empty() {
            report = report.child(
                text(&status.title)
                    .font(font(12.0, 500.0))
                    .color(color(theme::PROSE))
                    .wrap_anywhere(),
            );
        }
        if !status.msg.is_empty() {
            report = report.child(
                text(&status.msg)
                    .font(font(12.0, 400.0))
                    .color(color(theme::MUTED))
                    .wrap_anywhere(),
            );
        }
        if let Some(progress) = status.progress {
            report = report.child(label(format!("{progress}%"))).child(
                row()
                    .h(4.0)
                    .w_full()
                    .radius(2.0)
                    .fill(color(theme::BORDER))
                    .child(
                        el().w_frac(progress.min(100) as f32 / 100.0)
                            .h(4.0)
                            .radius(2.0)
                            .fill(status_color(&status.state)),
                    ),
            );
        }
        reports = reports.child(report);
    }
    Some(reports)
}

const DETAILS_BODY: &str = "inspector-terminal-detail-body";

fn terminal_details(tab: &Tab<'_>, online: bool, touch: bool) -> El {
    const BODY: &str = DETAILS_BODY;
    let has_agent = tab.agent.is_some();
    let session = tab.space;
    // Use the pane's own line breaks so a hinge or larger text can
    // move an action below its label without a separate device layout.
    let mut space_row = row().w_full().flex_wrap().gap(6.0).items_center().child(
        col()
            .grow(1.0)
            .w(0.0)
            .min_w(80.0)
            .gap(5.0)
            .child(label("Space"))
            .child(
                text(&session.label)
                    .font(font(12.0, 500.0))
                    .color(color(crate::theme::TEXT))
                    .wrap_anywhere(),
            ),
    );
    if online {
        let id = session.session_id.clone();
        space_row = space_row.child(
            chrome_button("rename-space", "Rename", false, move |s, tx| {
                rename::space(s, &id, tx)
            })
            .press_on_return()
            .h(target_size(touch, 25.0))
            .px(8.0)
            .label("Rename space"),
        );
    }
    let mut content = col()
        .key(BODY)
        .w_full()
        .gap(8.0)
        .children(
            tab.provider
                .is_none()
                .then(|| muted_heading("Terminal details", None).key(DETAILS_LINK)),
        )
        .child(space_row)
        .child(working_directory(tab.folder(), touch));
    if online
        && let Some(window) = session
            .windows
            .iter()
            .find(|item| Some(&item.window_id) == tab.block.window_id.as_ref())
        && (window.tiled().is_some_and(|layout| layout.split.is_some())
            || (!has_agent && window.custom_label().is_some()))
    {
        let space = session.session_id.clone();
        let id = window.window_id.clone();
        content = content.child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    label(window.custom_label().unwrap_or("Tab"))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    chrome_button("rename-tab", "Rename tab", false, move |s, tx| {
                        rename::window(s, &space, &id, tx)
                    })
                    .press_on_return()
                    .h(target_size(touch, 25.0))
                    .px(8.0),
                ),
        );
    }
    if tab.provider.is_some()
        && let Some(reports) = program_reports(tab.block)
    {
        content = content.child(reports);
    }
    content
}

fn working_directory(path: &str, touch: bool) -> El {
    let heading = label("Working directory").wrap();
    let mut details = col().w_full().gap(5.0);
    if path.is_empty() {
        return details.child(heading).child(label("Unavailable"));
    }
    let copied = path.to_owned();
    details = details.child(
        row()
            .w_full()
            .flex_wrap()
            .gap(6.0)
            .items_center()
            .child(heading.grow(1.0).w(0.0).min_w(86.0))
            .child(
                chrome_button(
                    "copy-working-directory",
                    "Copy path",
                    false,
                    move |_, tx| {
                        tx.copy(copied.clone());
                        tx.announce("Working directory copied", rune::LiveRegion::Polite);
                    },
                )
                .press_on_return()
                .h(target_size(touch, 25.0))
                .px(8.0),
            ),
    );
    details.child(
        text(path)
            .font(font(11.0, 450.0).mono())
            .wrap_anywhere()
            .color(color(crate::theme::MUTED)),
    )
}

pub(crate) fn view(s: &State, catalog: &Catalog<'_>, online: bool, width: f32, height: f32, touch: bool) -> El {
    let active = active(s);
    let hq = s.hq_expected();
    let picking = hq && s.command.inspector.picker_open;
    let activity_header = hq && active == Panel::Activity;
    let narrow_touch = touch && width < 250.0;
    let mut header = row()
        .key("inspector-header")
        .h(target_size(touch, 31.0))
        .px(if narrow_touch { 4.0 } else { 7.0 })
        .gap(4.0)
        .items_center()
        .fill(color(theme::CHROME));
    if hq {
        let mut choices = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .items_center()
            .role("group")
            .label("Inspector panels");
        let (key, title) = active.tab();
        let control = chrome_button(
            key,
            if activity_header { "" } else { title },
            false,
            move |s, tx| {
                active.select(s);
                tx.focus_when_shown(key, tx.by_keys());
            },
        )
        .min_w(target_size(touch, 0.0))
        .h(target_size(touch, 24.0))
        .px(if narrow_touch { 2.0 } else { 4.0 })
        .help("Use Left and Right to switch inspector panels.")
        .on_key(move |s, event, tx| active.key(s, event, tx));
        choices = choices.child(if activity_header {
            control
                .grow(1.0)
                .justify_start()
                .label("From agents")
                .child(
                    text(if narrow_touch { "Agents" } else { "From agents" })
                        .font(font(12.0, 650.0))
                        .color(crate::ui::heading_color(
                            s,
                            crate::journal::Panel::Inspector,
                        ))
                        .truncate(),
                )
        } else {
            control
        });
        if activity_header {
            choices = choices
                .key("attention-heading")
                .child(attention::scope_buttons(s, width < 274.0, touch));
        }
        header = header.child(choices).child(
            chrome_button(PICKER, "⋯", picking, |s, tx| {
                s.take_active_menu_trigger();
                s.command.inspector.picker_open = true;
                if tx.by_keys() {
                    tx.focus_when_shown(panel_option_key(self::active(s)), true);
                }
            })
            .label("Choose inspector panel")
            .help("Choose inspector panel")
            .expanded(picking)
            .w(target_size(touch, 23.0))
            .h(target_size(touch, 28.0))
            .px(4.0),
        );
    } else {
        header = header.child(
            text("Inspector")
                .font(font(12.0, 650.0))
                .color(color(crate::theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    }
    let pane = col()
        .key("agent-inspector")
        .role("region")
        .label("Inspector")
        .w(width)
        .h_full()
        .min_h(0.0)
        .fill(color(crate::theme::PANEL))
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(crate::theme::PANE_FOCUS))
        .on_key(leave_archive_or_git)
        .children((touch && !s.compact_layout).then(|| {
            row().key("inspector-device-tools").h(44.0).items_center().px(8.0).fill(color(theme::CHROME))
                .child(label("Details").grow(1.0).min_w(0.0))
                .child(crate::usage_ui::button())
        }))
        .children((hq || !touch).then_some(header))
        .child(divider().key("inspector-rule"));
    if active == Panel::Archive {
        return pane.child(archive::view(s, height, touch));
    }
    let tab = (active == Panel::Activity)
        .then(|| catalog.all().find(|tab| tab.is_current(s)))
        .flatten();
    let scoped = hq && s.command.preferences.attention_this_task && tab.is_some();
    let (key, content) = match active {
        Panel::Pulls => (super::pulls::SCROLL, super::pulls::view(s, touch)),
        Panel::Git => (super::worktrees::SCROLL, super::worktrees::view(s, touch)),
        _ => (
            "inspector-activity-scroll",
            activity(s, catalog, online, tab, scoped, touch),
        ),
    };
    let escape = if s.command.sidebar_visible() {
        "Return focus to the sidebar"
    } else {
        "Return focus to the terminal"
    };
    let focused = s.heading_focus == Some(crate::journal::Panel::Inspector);
    let hints = if focused && active == Panel::Activity && hq {
        s.command.inspector.activity_hint.hints(s, escape)
    } else if focused && active == Panel::Pulls && (!touch || s.command.inspector.pulls_keyboard) {
        crate::ui::key_hints(
            s,
            "inspector-pr-hints",
            &[("↑↓", "PRs"), ("↵", "Review"), ("D", "Seen")],
            escape,
        )
        .filter(|_| super::pulls::has_rows(s))
        .map(|hints| hints.padding(8.0))
    } else {
        None
    };
    let scroll = col()
        .key(key)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content);
    let scroll = if active == Panel::Activity {
        let subject = s
            .snapshot
            .selected
            .as_ref()
            .map_or("empty", |target| target.block.as_str());
        col()
            .key(format!("activity-subject/{subject}"))
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .child(scroll)
    } else {
        scroll
    };
    pane.child(scroll).children(hints)
}

fn leave_archive_or_git(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape
        || event.mods != Default::default()
        || (crate::system_back::is_back(event)
            && s.compact_drawer == Some(Drawer::Details))
        || !matches!(active(s), Panel::Archive | Panel::Git)
    {
        return false;
    }
    if active(s) == Panel::Archive {
        s.pending_resume = None;
    }
    super::navigation::cycle_focus(s, tx);
    true
}

fn active(s: &State) -> Panel {
    let panel = s.command.inspector.panel;
    if panel.available(s) {
        panel
    } else {
        Panel::Activity
    }
}

pub(crate) fn sync_hint_focus(s: &mut State, tx: &Tx) -> bool {
    let hint = if s.heading_focus == Some(crate::journal::Panel::Inspector)
        && active(s) == Panel::Activity
        && !super::workspace_overlay_open(s)
    {
        tx.focused()
            .map(attention::HintFocus::at)
            .filter(|hint| *hint != attention::HintFocus::Request || tx.focus_visible())
            .unwrap_or_default()
    } else {
        attention::HintFocus::Hidden
    };
    let keyboard = active(s) == Panel::Pulls && tx.focus_visible()
        && s.heading_focus == Some(crate::journal::Panel::Inspector);
    let inspector = &mut s.command.inspector;
    let changed = inspector.activity_hint != hint || inspector.pulls_keyboard != keyboard;
    inspector.activity_hint = hint;
    inspector.pulls_keyboard = keyboard;
    changed
}

pub(super) fn active_tab(s: &State) -> &'static str {
    active(s).tab().0
}

pub(crate) fn browsing_archive(s: &State) -> bool {
    Pane::Inspector.visible(s)
        && active(s) == Panel::Archive
        && !s.today.open
        && super::showing_shell_workspace(s)
}

pub(crate) fn sync_wait_focus(s: &State, next: &[collie::hq::Wait], tx: &mut rune::Tx) {
    if s.command.preferences.attention_this_task || active(s) != Panel::Activity {
        return;
    }
    let Some(key) = tx.focused() else { return };
    if key == attention::PARKED_TOGGLE
        && !next
            .iter()
            .any(|wait| !wait.ready && attention::tracks(s, &wait.target))
    {
        tx.focus_when_shown("attention-all", tx.focus_visible());
        tx.scroll_to_instant(attention::OUTER_SCROLL, 0.0, 0.0);
        return;
    }
    let Some(id) = ["wait-card/", "wait-return/", "wait-review/"]
        .into_iter()
        .find_map(|prefix| key.strip_prefix(prefix))
    else {
        return;
    };
    let before = s.attention.waits.iter().find(|wait| wait.id == id);
    let after = next.iter().find(|wait| wait.id == id);
    if let Some((before, after)) = before.zip(after)
        && before.target == after.target
        && before.ready != after.ready
    {
        let key = key.to_owned();
        tx.focus_when_shown(&key, tx.focus_visible());
        tx.scroll_into_view_in(attention::OUTER_SCROLL, key);
    }
}

pub(crate) fn show_question(s: &mut State, tx: &mut rune::Tx, target: &Target, id: &str) -> bool {
    if !s
        .attention
        .questions
        .iter()
        .any(|item| item.id == id && &item.target == target)
    {
        return false;
    }
    if !show_terminal_activity(s, tx, target) {
        return false;
    }
    attention::reveal(s, tx, id);
    true
}

pub(crate) fn show_ready_wait(s: &mut State, tx: &mut rune::Tx, target: &Target, id: &str) -> bool {
    if !s
        .attention
        .waits
        .iter()
        .any(|wait| wait.id == id && wait.ready && &wait.target == target)
        || !show_terminal_activity(s, tx, target)
    {
        return false;
    }
    attention::reveal_wait(tx, id);
    true
}

fn show_terminal_activity(s: &mut State, tx: &mut rune::Tx, target: &Target) -> bool {
    s.show_task(target, tx);
    if s.snapshot.selected.as_ref() != Some(target) {
        return false;
    }
    super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
    s.command.inspector.panel = Panel::Activity;
    true
}

/// Match Activity's All scope. Opening it must leave the terminal and its
/// unsent draft alone, even when the first request belongs to another task.
pub(crate) fn folded_requests(s: &State) -> Option<El> {
    let count = s.attention.questions.iter()
        .filter(|question| !archived_target(s, &question.target)).count();
    if count == 0 {
        return None;
    }
    let caption = if count == 1 { "1 request".into() } else { format!("{count} requests") };
    let title = format!("Details. {caption} across all tasks");
    Some(chrome_button("mobile-details", "", false, |s, tx| {
        Drawer::Details.toggle(s, tx);
        if s.compact_drawer != Some(Drawer::Details) {
            return;
        }
        s.command.inspector.panel = Panel::Activity;
        attention::scope(s, tx, false);
        if let Some(id) = s.attention.questions.iter()
            .filter(|question| !archived_target(s, &question.target))
            .min_by_key(|q| (q.created, &q.id)).map(|q| q.id.clone())
        {
            attention::reveal(s, tx, &id);
        }
    })
    .label(&title).help(&title).expanded(s.compact_drawer == Some(Drawer::Details))
    .size(44.0, 44.0).px(2.0)
    .child(row().key("all-task-request-count").center().min_w(22.0).h(22.0)
        .radius(11.0).px(5.0).fill(color(theme::BLOCKED).alpha(0.16))
        .child(text(if count > 99 { "99+".into() } else { count.to_string() })
            .font(font(12.0, 650.0)).color(color(theme::BLOCKED)))))
}

pub(crate) fn terminal_requests(s: &State, target: &Target, narrow: bool) -> Option<El> {
    if s.today.open || Pane::Inspector.visible(s) {
        return None;
    }
    let agent = s
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == target && agent.archived_at.is_none())?;
    let requests = s.attention.questions.iter().filter(|question| {
        &question.target == target && question.agent.as_deref() == Some(agent.id.as_str())
    });
    let first = requests
        .clone()
        .min_by(|left, right| (left.created, &left.id).cmp(&(right.created, &right.id)))?;
    let count = requests.count();
    let label = if count == 1 {
        "1 request".into()
    } else {
        format!("{count} requests")
    };
    let description = format!("{label} for {}", agent.title);
    let caption = if count > 99 {
        if narrow { "? 99+" } else { "99+ requests" }.into()
    } else if !narrow {
        label
    } else {
        format!("? {count}")
    };
    let (target, owner, request) = (target.clone(), agent.id.clone(), first.id.clone());
    let open = move |s: &mut State, tx: &mut rune::Tx| {
        if s.hq_worker.is_some()
            && s.snapshot.selected.as_ref() == Some(&target)
            && s.attention.agents.iter().any(|agent| {
                agent.id == owner && agent.target == target && agent.archived_at.is_none()
            })
            && s.attention.questions.iter().any(|question| {
                question.id == request && question.agent.as_deref() == Some(owner.as_str())
            })
        {
            show_question(s, tx, &target, &request);
        }
    };
    Some(with_availability(
        chrome_button("terminal-task-requests", &caption, false, open)
            .press_on_return()
            .h(25.0)
            .px(if narrow { 3.0 } else { 7.0 })
            .label(description)
            .help("Open the oldest pending request for this conversation"),
        s.hq_worker.is_some(),
    ))
}

pub(crate) fn show_git(s: &mut State, tx: &mut rune::Tx, target: &Target, focus: &str) {
    s.show_task(target, tx);
    if s.snapshot.selected.as_ref() == Some(target) && s.hq_worker.is_some() {
        super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
        s.command.inspector.panel = Panel::Git;
        tx.focus_when_shown(focus, false);
    }
}

pub(super) fn showing_git(s: &State) -> bool {
    Pane::Inspector.visible(s)
        && active(s) == Panel::Git
        && !s.epic.open
        && !s.today.open
        && !s.review.open
        && !s.show_notifications
}
