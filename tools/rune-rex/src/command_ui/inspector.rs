use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_rex_prototype::backend::{Block, Target};
use serde::{Deserialize, Serialize};

use super::{Catalog, CommandView, Tab, rename};

mod archive;
mod attention;
mod recent;
mod standing;
use crate::{
    State, theme,
    ui::{
        anchored_menu, button, chrome_button, color, divider, dot, font, label, menu_item,
        status_color, with_availability,
    },
};

pub(crate) fn owns_focus(key: &str) -> bool {
    [
        "inspector-",
        "attention-",
        "question-",
        "wait-card/",
        "wait-return/",
        "wait-review/",
        "standing-agent/",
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

fn section_heading(title: &str, count: usize, tone: &str, help: &str) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .role("heading")
        .label(format!("{title}, {count}"))
        .help(help)
        .child(
            text(title)
                .font(font(11.5, 650.0))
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
    pub(super) pulls: super::pulls::View,
    expanded_question: Option<String>,
    expanded_notes: Option<String>,
    expanded_closed_requests: Option<String>,
    terminal_details: Option<Target>,
    activity_hint: attention::HintFocus,
}

const PICKER: &str = "inspector-panel-picker";

fn panel_option_key(panel: Panel) -> String {
    format!("inspector-option/{}", panel.tab().0)
}

pub(crate) fn take_focus_trigger(s: &mut State) -> Option<&'static str> {
    std::mem::take(&mut s.command.inspector.picker_open).then_some(PICKER)
}

pub(crate) fn panel_options(s: &State) -> Option<El> {
    if !s.command.inspector.picker_open
        || !s.command.inspector()
        || !s.hq_expected()
        || s.today.open
        || !super::showing_shell_workspace(s)
    {
        return None;
    }
    let selected = active(s);
    Some(
        anchored_menu("inspector-panel-options", "Inspector panels", PICKER)
            .modal_tx(true, |s, tx| {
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

fn task_identity(s: &State, tab: &Tab<'_>, scoped: bool) -> El {
    let phase = tab.status();
    let request_summary = tab.questions.oldest.is_some().then(|| {
        match (tab.questions.questions, tab.questions.approvals) {
            (1, 0) => "1 question".to_owned(),
            (0, 1) => "1 approval".to_owned(),
            (questions, 0) => format!("{questions} questions"),
            (0, approvals) => format!("{approvals} approvals"),
            (questions, approvals) => format!("{} requests", questions + approvals),
        }
    });
    let status_label = request_summary
        .as_deref()
        .unwrap_or_else(|| tab.status_label());
    let summary = match tab.provider {
        Some(provider) if phase != "unreported" => format!("{} · {status_label}", provider.name()),
        Some(provider) => provider.name().to_owned(),
        None if phase == "unreported" => "Shell".to_owned(),
        None => status_label.to_owned(),
    };
    let visible_status = if scoped && tab.provider.is_some() && phase != "unreported" {
        status_label
    } else {
        summary.as_str()
    };
    let status = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(dot(phase))
        .child(
            text(visible_status)
                .key("agent-phase")
                .label(&summary)
                .font(font(11.0, 500.0))
                .color(status_color(phase))
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(&summary),
        );
    let title = text(tab.title())
        .key("inspector-active-title")
        .w_full()
        .min_w(0.0)
        .font(font(15.0, 650.0))
        .color(if scoped {
            crate::ui::heading_color(s, crate::journal::Panel::Inspector)
        } else {
            color(crate::theme::TEXT)
        })
        .truncate()
        .help_when_truncated(tab.title());
    col()
        .key("inspector-active-terminal")
        .w_full()
        .gap(3.0)
        .child(title)
        .child(status)
        .children(
            tab.agent
                .and_then(|agent| crate::task_cleanup_ui::recovery_button(s, agent)),
        )
}

fn activity(
    s: &State,
    catalog: &Catalog<'_>,
    online: bool,
    tab: Option<&Tab<'_>>,
    scoped: bool,
) -> El {
    let mut inspector = col().w_full().padding(12.0).gap(8.0);
    let shows_attention = s.hq_expected();
    if shows_attention {
        inspector = inspector.pt(8.0);
        if scoped {
            inspector = inspector.child(divider());
        }
        inspector = inspector.child(attention::view(s, catalog));
    }
    if let Some(tab) = tab {
        let (block, agent) = (tab.block, tab.agent);
        let target = tab.id();
        if !scoped {
            if shows_attention {
                inspector = inspector.child(divider());
            }
            inspector = inspector.child(task_identity(s, tab, false));
        }
        if let Some(report) = crate::reports::published(s, &target) {
            let update = crate::reports::updated(report.modified);
            inspector = inspector.child(divider()).child(
                col()
                    .key("task-report-status")
                    .w_full()
                    .gap(4.0)
                    .child(
                        text("Task report")
                            .font(font(12.0, 600.0))
                            .color(color(crate::theme::TEXT)),
                    )
                    .child(
                        label(update.as_deref().unwrap_or("Report available"))
                            .key("task-report-updated"),
                    ),
            );
        }
        if !block.warning.is_empty() {
            inspector = inspector.child(
                text(&block.warning)
                    .font(font(11.0, 400.0))
                    .color(color("#f0c77c")),
            );
        }
        if s.hq_expected()
            && online
            && block.terminal()
            && let Some(agent) = agent
        {
            inspector = inspector
                .child(divider())
                .child(super::pulls::activity_summary(s, agent));
        }
        if tab.provider.is_none()
            && let Some(reports) = program_reports(block)
        {
            inspector = inspector.child(divider()).child(reports);
        }
        inspector = inspector
            .child(divider())
            .child(terminal_details(s, tab, online));
    } else {
        inspector = inspector.child(label("Select a terminal to inspect its activity."));
    }
    inspector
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
                    .color(color("#e0e5ef")),
            )
            .child(
                text(if status.kind.is_empty() {
                    status.state.clone()
                } else {
                    format!("{} · {}", status.state, status.kind)
                })
                .font(font(11.0, 500.0))
                .color(status_color(&status.state)),
            );
        if !status.title.is_empty() {
            report = report.child(
                text(&status.title)
                    .font(font(12.0, 500.0))
                    .color(color("#cbd3e3")),
            );
        }
        if !status.msg.is_empty() {
            report = report.child(
                text(&status.msg)
                    .font(font(12.0, 400.0))
                    .color(color("#aeb8ca")),
            );
        }
        if let Some(progress) = status.progress {
            report = report.child(label(format!("{progress}%"))).child(
                row()
                    .h(4.0)
                    .w_full()
                    .radius(2.0)
                    .fill(color("#2d3544"))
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

fn terminal_details(s: &State, tab: &Tab<'_>, online: bool) -> El {
    const HEADING: &str = "inspector-terminal-details";
    const BODY: &str = "inspector-terminal-detail-body";
    let mut details = col().w_full().gap(7.0);
    let has_agent = tab.agent.is_some();
    if tab.provider.is_some() {
        let target = tab.id();
        let open = s.command.inspector.terminal_details.as_ref() == Some(&target);
        details = details.child(
            row().child(
                chrome_button(
                    HEADING,
                    if open {
                        "▾  Terminal details"
                    } else {
                        "›  Terminal details"
                    },
                    false,
                    move |s, tx| {
                        if s.snapshot.selected.as_ref() == Some(&target) {
                            s.command.inspector.terminal_details = (!open).then(|| target.clone());
                            if !open {
                                tx.scroll_into_view_in(attention::OUTER_SCROLL, BODY);
                            }
                        }
                    },
                )
                .h(23.0)
                .px(4.0)
                .label("Terminal details")
                .expanded(open),
            ),
        );
        if !open {
            return details;
        }
    } else {
        details = details.child(label("Terminal details").key(HEADING));
    }

    let session = tab.space;
    let mut space_row = row().w_full().gap(6.0).items_center().child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(5.0)
            .child(label("Space"))
            .child(
                text(&session.label)
                    .font(font(12.0, 500.0))
                    .color(color(crate::theme::TEXT))
                    .wrap(),
            ),
    );
    if online {
        let id = session.session_id.clone();
        space_row = space_row.child(
            button("rename-space", "Rename", move |s, tx| {
                rename::space(s, &id, tx)
            })
            .h(25.0)
            .px(8.0)
            .label("Rename space"),
        );
    }
    let mut content = col()
        .key(BODY)
        .w_full()
        .gap(8.0)
        .child(space_row)
        .child(working_directory(tab.folder()));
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
                    button("rename-tab", "Rename tab", move |s, tx| {
                        rename::window(s, &space, &id, tx)
                    })
                    .h(25.0)
                    .px(8.0),
                ),
        );
    }
    if tab.provider.is_some()
        && let Some(reports) = program_reports(tab.block)
    {
        content = content.child(divider()).child(reports);
    }
    details.child(content)
}

fn working_directory(path: &str) -> El {
    let heading = label("Working directory").grow(1.0);
    let mut details = col().w_full().gap(5.0);
    if path.is_empty() {
        return details.child(heading).child(label("Unavailable"));
    }
    let copied = path.to_owned();
    details = details.child(
        row().w_full().gap(6.0).items_center().child(heading).child(
            button("copy-working-directory", "Copy path", move |_, tx| {
                tx.copy(copied.clone());
                tx.announce("Working directory copied", rune::LiveRegion::Polite);
            })
            .h(25.0)
            .px(8.0),
        ),
    );
    details.child(
        text(path)
            .font(font(11.0, 450.0).mono())
            .wrap()
            .color(color(crate::theme::MUTED)),
    )
}

pub(crate) fn view(s: &State, catalog: &Catalog<'_>, online: bool) -> El {
    let active = active(s);
    let hq = s.hq_expected();
    let picking = hq && s.command.inspector.picker_open;
    let activity_header = hq && active == Panel::Activity;
    let width = super::pane_sizes::width(s, super::pane_sizes::Pane::Inspector);
    let mut header = row()
        .h(31.0)
        .px(7.0)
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
        .min_w(0.0)
        .h(24.0)
        .px(4.0)
        .help("Use Left and Right to switch inspector panels.")
        .on_key(move |s, event, tx| active.key(s, event, tx));
        choices = choices.child(if activity_header {
            control
                .grow(1.0)
                .justify_start()
                .label("From agents")
                .child(
                    text("From agents")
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
                .child(attention::scope_buttons(s, width < 274.0));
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
            .w(23.0)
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
        .child(header)
        .child(divider());
    if active == Panel::Archive {
        return pane.child(archive::view(s));
    }
    let tab = (active == Panel::Activity)
        .then(|| catalog.all().find(|tab| tab.is_current(s)))
        .flatten();
    let scoped = hq && s.command.preferences.attention_this_task && tab.is_some();
    let pane = pane.children(tab.filter(|_| scoped).map(|tab| {
        col()
            .w_full()
            .px(12.0)
            .pt(8.0)
            .child(task_identity(s, tab, true))
    }));
    let (key, content) = match active {
        Panel::Pulls => (super::pulls::SCROLL, super::pulls::view(s)),
        Panel::Git => (super::worktrees::SCROLL, super::worktrees::view(s)),
        _ => (
            "inspector-activity-scroll",
            activity(s, catalog, online, tab, scoped),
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
    } else if focused && active == Panel::Pulls {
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
            .unwrap_or_default()
    } else {
        attention::HintFocus::Hidden
    };
    std::mem::replace(&mut s.command.inspector.activity_hint, hint) != hint
}

pub(super) fn active_tab(s: &State) -> &'static str {
    active(s).tab().0
}

pub(crate) fn browsing_archive(s: &State) -> bool {
    s.command.inspector()
        && active(s) == Panel::Archive
        && !s.today.open
        && super::showing_shell_workspace(s)
}

pub(crate) fn sync_wait_focus(s: &State, next: &[rune_rex_prototype::hq::Wait], tx: &mut rune::Tx) {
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
    s.show_task(target, tx);
    if s.snapshot.selected.as_ref() != Some(target) {
        return false;
    }
    super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
    s.command.inspector.panel = Panel::Activity;
    attention::reveal(s, tx, id);
    true
}

pub(crate) fn terminal_requests(s: &State, target: &Target) -> Option<El> {
    if s.today.open || s.command.inspector() {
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
    let activate = open.clone();
    Some(with_availability(
        button("terminal-task-requests", &label, open)
            .h(25.0)
            .px(7.0)
            .label(description)
            .help("Open the oldest pending request for this conversation")
            .on_key(move |s, event, tx| {
                if event.key != Key::Enter || event.mods != Default::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    activate(s, tx);
                }
                true
            }),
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
    s.command.inspector()
        && active(s) == Panel::Git
        && !s.epic.open
        && !s.today.open
        && !s.review.open
        && !s.show_notifications
}
