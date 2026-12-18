use std::time::Duration;

use collie::{
    backend::{Axis, Target},
    worker::Connection,
};
use rune::{
    Chord, ChordKey, ChordMod, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text,
};

use super::{
    Group, finder, leader,
    navigation::{self, SearchOrigin},
    pane_sizes, rename, repositories, split,
};
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, label, search_overlay, terminal_for, theme_swatches},
};

const INPUT: &str = "palette-query";
const RESULTS: &str = "palette-results";
const ROW_HEIGHT: f32 = 32.0;

#[cfg(target_os = "macos")]
pub(super) const KEYS: &str = "⌘⇧P";
#[cfg(not(target_os = "macos"))]
pub(super) const KEYS: &str = "Ctrl+Shift+Space";

const CHORD: Chord = Chord::new(ChordKey::Char(if cfg!(target_os = "macos") {
    'p'
} else {
    ' '
}))
.with(ChordMod::Primary)
.with(ChordMod::Shift);

pub(super) struct Palette {
    viewport: crate::ui::controls::ListViewport,
    query: TextEdit,
    pub(super) task_query: TextEdit,
    active: Option<&'static str>,
    origin: SearchOrigin,
    visit: Visit,
}

pub(super) struct Activation {
    id: &'static str,
    visit: Visit,
    origin: Option<String>,
}

struct Visit {
    focus: navigation::FocusOrigin,
    terminal: Option<Target>,
    terminal_agent: Option<String>,
    review_agent: Option<(Target, u64)>,
    terminal_link: Option<crate::terminal::links::Visit>,
    archive: Option<(String, u64)>,
    workspace_revision: u64,
    #[cfg(collie_webview)]
    report: Option<crate::reports::Binding>,
    #[cfg(collie_webview)]
    agent_report: Option<crate::local_html::ReviewReport>,
}

impl Visit {
    fn capture(s: &State, origin: Option<&str>) -> Self {
        Self {
            focus: navigation::FocusOrigin::capture(s),
            terminal: s.snapshot.selected.clone(),
            terminal_agent: Self::terminal_agent(s).map(str::to_owned),
            review_agent: review_agent(s).map(|(target, serial)| (target.clone(), serial)),
            terminal_link: origin.and_then(|key| crate::terminal::links::Visit::capture(s, key)),
            archive: crate::notifications::undo_identity(s)
                .map(|(id, archived_at)| (id.to_owned(), archived_at)),
            workspace_revision: Self::revision(s),
            #[cfg(collie_webview)]
            report: s.review.report_origin().cloned(),
            #[cfg(collie_webview)]
            agent_report: crate::local_html::review_agent_report(s),
        }
    }

    fn revision(s: &State) -> u64 {
        match navigation::Layout::shown(s) {
            navigation::Layout::Review => s.review.selection_revision,
            navigation::Layout::Today => s.today.day_revision,
            _ => 0,
        }
    }

    fn terminal_agent(s: &State) -> Option<&str> {
        let terminal = s.snapshot.selected.as_ref()?;
        s.active_terminal_agent(terminal)
            .map(|agent| agent.id.as_str())
    }

    fn matches_workspace(&self, s: &State) -> bool {
        self.focus.matches_view(s)
            && self.terminal == s.snapshot.selected
            && self.terminal_agent.as_deref() == Self::terminal_agent(s)
            && self.workspace_revision == Self::revision(s)
    }

    fn matches_view(&self, s: &State) -> bool {
        self.matches_workspace(s)
            && self
                .review_agent
                .as_ref()
                .map(|(target, serial)| (target, *serial))
                == review_agent(s)
    }

    #[cfg(collie_webview)]
    fn matches_report(&self, s: &State) -> bool {
        self.matches_workspace(s)
            && self
                .report
                .as_ref()
                .is_some_and(|report| s.retains_parked_report(report))
    }

    #[cfg(collie_webview)]
    fn matches_agent_report(&self, s: &State) -> bool {
        self.matches_workspace(s)
            && self.agent_report.is_some()
            && self.agent_report == crate::local_html::review_agent_report(s)
    }

    fn permits(&self, s: &State, command: &str) -> bool {
        if !self.focus.is_current(s) {
            return false;
        }
        #[cfg(collie_webview)]
        match command {
            BACK_TO_REPORT => return self.matches_report(s),
            OPEN_AGENT_REPORT => return self.matches_agent_report(s),
            REPORT_OUTLINE => {
                return self.matches_workspace(s) && crate::local_html::outline::available(s);
            }
            _ => {}
        }
        if matches!(command, FIND_IN_PATCH | GO_TO_PATCH_FILE | REVIEW_DRAFTS)
            || command == crate::review_ui::detail_tools::Tool::Native.key()
        {
            return self.matches_workspace(s);
        }
        if command == ALL_REVIEW_DRAFTS {
            return crate::review_ui::drafts::library_available(s);
        }
        self.matches_view(s)
    }
}

#[cfg(collie_webview)]
const BACK_TO_REPORT: &str = "review-back-report";
#[cfg(collie_webview)]
const OPEN_AGENT_REPORT: &str = "review-agent-report";
#[cfg(collie_webview)]
const REPORT_OUTLINE: &str = "review-report-outline";
const FIND_IN_PATCH: &str = "review-find-patch";
const GO_TO_PATCH_FILE: &str = "review-go-file";
const REVIEW_DRAFTS: &str = "review-local-drafts";
const ALL_REVIEW_DRAFTS: &str = "all-review-drafts";
const OPEN_TERMINAL_LINK: &str = "open-last-terminal-link";
const COPY_TERMINAL_LINK: &str = "copy-last-terminal-link";

#[derive(Clone, Copy)]
struct Command {
    id: &'static str,
    title: &'static str,
    terms: &'static str,
    action: Action,
}

#[derive(Clone, Copy)]
enum Action {
    Run(Handler),
    Theme(theme::Theme),
}

impl Command {
    fn appearance(self) -> Option<theme::Theme> {
        match self.action {
            Action::Theme(theme) => Some(theme),
            Action::Run(_) => None,
        }
    }
}

type Handler = fn(&mut State, &mut Tx);

fn command(id: &'static str, title: &'static str, terms: &'static str, run: Handler) -> Command {
    Command {
        id,
        title,
        terms,
        action: Action::Run(run),
    }
}

fn toggle_current_pin(s: &mut State, tx: &mut Tx) {
    if let Some(target) = s.snapshot.selected.clone() {
        super::order::toggle_pinned(s, &target.block, tx);
    }
}

fn available(s: &State, visit: &Visit) -> Vec<Command> {
    let mut commands = workspace_commands(s, visit);
    commands.push(command(
        "interface-settings",
        "Settings",
        "interface settings about collie notifications reduce motion appearance theme text size scale panel hints keyboard shortcuts",
        super::shortcuts::open_settings,
    ));
    if s.command.traffic.available() {
        commands.push(command(
            "data-usage",
            "Data usage",
            "settings data saver mobile network traffic bandwidth metered wifi measure bytes",
            super::shortcuts::open_data_usage,
        ));
    }
    commands.push(command(
        "connection",
        "Servers",
        "connection details server profile rex hq grid size reconnect version diagnostics",
        crate::connection_ui::open,
    ));
    #[cfg(all(target_os = "android", feature = "android-client"))]
    commands.push(command(
        "check-updates",
        "Check for updates",
        "android download install upgrade version",
        crate::connection_ui::check_updates,
    ));
    use crate::theme::Theme;
    commands.extend(Theme::ALL.map(|theme| {
        let (id, terms) = match theme {
            Theme::Moon => (
                "theme-moon",
                "interface theme appearance colors rose pine moon default",
            ),
            Theme::Graphite => (
                "theme-graphite",
                "interface theme appearance colors mint dark",
            ),
            Theme::Warm => ("theme-warm", "interface theme appearance colors warm cream"),
            Theme::Paper => (
                "theme-paper",
                "interface theme appearance colors light ivory",
            ),
            Theme::Rex => (
                "theme-rex",
                "interface theme appearance colors rex superlogical dark",
            ),
            Theme::Moshi => (
                "theme-moshi",
                "interface theme appearance colors moshi green dark",
            ),
            Theme::Midnight => ("theme-midnight", "interface theme appearance colors midnight navy cyan dark"),
            Theme::Ember => ("theme-ember", "interface theme appearance colors ember plum coral dark"),
            Theme::Porcelain => ("theme-porcelain", "interface theme appearance colors porcelain cool blue light"),
            Theme::Kanagawa => (
                "theme-kanagawa",
                "interface theme appearance colors kanagawa wave dark",
            ),
        };
        Command {
            id,
            title: theme.name(),
            terms,
            action: Action::Theme(theme),
        }
    }));
    commands
}

fn workspace_commands(s: &State, visit: &Visit) -> Vec<Command> {
    use crate::review_ui::{drafts, patch_toolbar};
    use pane_sizes::Pane;

    let terminal_commands = visit.matches_view(s);
    let shell = !s.review.open && !s.epic.open && !s.show_notifications;
    let online = matches!(s.snapshot.connection, Connection::Online(_));
    let mut commands = vec![command(
        "find",
        "Find a task",
        "search live archived resume",
        finder::toggle,
    )];
    commands.push(command(
        "agent-usage",
        "Agent usage",
        "Codex Claude quota limit reset",
        crate::usage_ui::open,
    ));
    if !s.show_notifications && crate::notifications::available(s) {
        commands.push(command(
            "notifications",
            "Open notifications",
            "alerts inbox requests waits",
            State::open_notifications,
        ));
        commands.push(command(
            "search-notifications",
            "Search notifications",
            "find alerts messages history",
            crate::notifications::open_search,
        ));
    }
    if s.hq_worker.is_some()
        && visit.archive.as_ref().is_some_and(|(id, archived_at)| {
            crate::notifications::undo_identity(s) == Some((id, *archived_at))
        })
    {
        commands.push(command(
            "undo-task-archive",
            "Undo task archive",
            "resume conversation archived agent",
            crate::notifications::undo_archive,
        ));
    }
    if terminal_commands
        && let Some(link) = visit.terminal_link.as_ref().filter(|link| link.current(s))
    {
        if link.can_open(s) {
            commands.push(command(
                OPEN_TERMINAL_LINK,
                "Open last terminal link",
                "web report url visible",
                crate::terminal::links::open,
            ));
        }
        commands.push(command(
            COPY_TERMINAL_LINK,
            "Copy last terminal link",
            "clipboard address report url visible",
            crate::terminal::links::copy,
        ));
    }
    #[cfg(collie_webview)]
    if !s.show_notifications
        && ((shell && !s.today.open) || (s.review.open && s.html.in_review()))
        && crate::local_html::can_find(s)
    {
        commands.push(command(
            "browser-find-page",
            "Find in page",
            "search web browser text report",
            crate::local_html::find_in_page,
        ));
    }
    #[cfg(collie_webview)]
    if shell && !s.today.open {
        if s.html.open() {
            commands.push(command(
                "browser-to-terminal",
                "Return to terminal",
                "close browser html preview report escape",
                crate::local_html::return_to_terminal,
            ));
            if crate::local_html::page_ready(s) {
                commands.push(command(
                    "browser-focus-page",
                    "Focus page",
                    "web browser report scroll links keyboard",
                    crate::local_html::focus_page,
                ));
            }
            if let Some(title) = crate::local_html::copy_link_title(s) {
                commands.push(command(
                    "browser-copy-link",
                    title,
                    "clipboard address url",
                    crate::local_html::copy_link,
                ));
            }
            if crate::local_html::can_open_external(s) {
                commands.push(command(
                    "browser-open-external",
                    "Open page in system browser",
                    "external safari firefox chrome",
                    crate::local_html::open_external,
                ));
            }
        } else {
            commands.push(command(
                "open-local-html",
                "Open local HTML",
                "browser preview webpage file",
                |s, tx| {
                    s.html.show_local();
                    tx.focus_when_shown("open-html-file", tx.by_keys());
                },
            ));
            if s.hq_worker.is_some()
                && s.snapshot
                    .selected
                    .as_ref()
                    .is_some_and(|target| crate::reports::published(s, target).is_some())
            {
                commands.push(command(
                    "open-task-report",
                    "Open task report",
                    "browser preview overview agent",
                    |s, tx| {
                        if let Some(target) = s.snapshot.selected.clone() {
                            crate::local_html::show_task(s, &target);
                            tx.focus_when_shown("reload-html", tx.by_keys());
                        }
                    },
                ));
            }
        }
    }
    if !shell || s.today.open {
        commands.push(command(
            "command",
            "Open Command",
            "workspace terminal shell",
            navigation::command,
        ));
    }
    if !s.today.open && s.today.worker.is_some() {
        commands.push(command(
            "today",
            "Open Today",
            "workspace brief triage",
            |s, tx| {
                s.set_notification_center_open(false);
                s.back_to_today(tx);
            },
        ));
    }
    if (!shell || terminal_commands) && !s.review.open && s.review.worker.is_some() {
        commands.push(command(
            "review",
            "Open Review",
            "workspace pr pull request",
            |s, tx| {
                let shell = !s.epic.open && !s.show_notifications;
                s.set_notification_center_open(false);
                if shell {
                    navigation::open_related_review(s, tx);
                } else {
                    s.show_review(tx);
                }
            },
        ));
    }
    if terminal_commands && !s.epic.open && s.epic.worker.is_some() {
        commands.push(command(
            "epic",
            "Open Epic",
            "workspace stories graph",
            |s, tx| {
                s.set_notification_center_open(false);
                let target = if s.review.open {
                    s.review_agent_route().map(|route| route.target.clone())
                } else {
                    s.snapshot.selected.clone()
                };
                s.show_epic_for(target.as_ref(), tx);
            },
        ));
    }
    if !s.attention.agents.is_empty() {
        commands.push(command(
            "next-input",
            "Go to the next agent who needs input",
            "approval question pending",
            |s, tx| {
                navigation::step_agent(s, true, Some(Group::NeedsYou), tx);
            },
        ));
    }
    if terminal_commands
        && shell
        && let Some(pinned) = super::Catalog::new(s)
            .all()
            .find(|tab| tab.group.is_some() && tab.is_current(s))
            .map(|tab| tab.pinned(s))
    {
        commands.push(if pinned {
            command(
                "unpin-task",
                "Unpin this task",
                "agents sidebar pinned top",
                toggle_current_pin,
            )
        } else {
            command(
                "pin-task",
                "Pin this task to the top",
                "agents sidebar pinned top keep",
                toggle_current_pin,
            )
        });
    }
    #[cfg(target_os = "macos")]
    if super::recorder::installed() {
        commands.push(if super::recorder::recording() {
            command(
                "stop-recording",
                "Stop and transcribe the recording",
                "recorder meeting rec audio transcript",
                super::recorder::toggle,
            )
        } else {
            command(
                "start-recording",
                "Start a meeting recording",
                "recorder meeting rec audio transcript",
                super::recorder::toggle,
            )
        });
    }
    if s.epic.open && !s.show_notifications {
        let (index_key, index_title) = crate::epic_ui::panel_index_action(s);
        commands.extend([
            command(
                index_key,
                index_title,
                "epic sidebar panel",
                State::toggle_epic_index,
            ),
            command(
                "epic-find",
                "Find an epic",
                "search epic list",
                State::find_epic,
            ),
            command(
                "epic-done",
                if s.command.epic_hide_done() {
                    "Show completed stories"
                } else {
                    "Hide completed stories"
                },
                "epic graph done filter",
                State::toggle_epic_done,
            ),
            command(
                "epic-refresh",
                "Refresh epic evidence",
                "epic jira github reload",
                State::refresh_epic_evidence,
            ),
        ]);
        if let Some(title) = crate::epic_ui::story_panel_action(s) {
            commands.push(command(
                "epic-story",
                title,
                "epic story panel inspector",
                State::toggle_epic_story,
            ));
        }
    }
    #[cfg(collie_webview)]
    if s.review.open && !s.show_notifications {
        if s.html.in_review() {
            commands.push(command(
                "review-close-report",
                if s.review.report_only() {
                    "Return to terminal"
                } else {
                    "Return to patch"
                },
                "close web report diff terminal",
                crate::local_html::return_to_terminal,
            ));
            if crate::local_html::page_ready(s) {
                commands.push(command(
                    "review-focus-report",
                    "Focus report",
                    "browser page keyboard",
                    crate::local_html::focus_page,
                ));
            }
        } else if visit.matches_report(s) && s.can_toggle_review_report() {
            commands.push(command(
                BACK_TO_REPORT,
                "Back to report",
                "browser task overview",
                |s, tx| {
                    s.toggle_review_report(tx);
                },
            ));
        } else if visit.matches_agent_report(s) {
            commands.push(command(
                OPEN_AGENT_REPORT,
                "Open agent report",
                "browser task overview",
                crate::local_html::open_review_report,
            ));
        }
    }
    if !s.show_notifications && visit.matches_workspace(s) && patch_toolbar::navigation_available(s)
    {
        commands.extend([
            command(
                FIND_IN_PATCH,
                "Find in patch",
                "search diff text change",
                patch_toolbar::find_in_patch,
            ),
            command(
                GO_TO_PATCH_FILE,
                "Go to file",
                "jump changed path diff filename",
                patch_toolbar::go_to_file,
            ),
        ]);
    }
    if s.review.open && !s.show_notifications && visit.matches_workspace(s) {
        commands.push(command(
            "review-queue-pane",
            crate::review_ui::queue_action(s),
            "review queue sidebar panel",
            crate::review_ui::toggle_queue,
        ));
        if let Some(title) = crate::review_ui::agent_action(s) {
            commands.push(command(
                "review-agent-pane",
                title,
                "review linked companion terminal panel",
                crate::review_ui::toggle_agent,
            ));
        }
    }
    #[cfg(collie_webview)]
    if !s.show_notifications
        && visit.matches_workspace(s)
        && crate::local_html::outline::available(s)
    {
        commands.push(command(
            REPORT_OUTLINE,
            "Open report outline",
            "find section heading overview appendix",
            crate::local_html::outline::open,
        ));
    }
    if s.review.open
        && !s.show_notifications
        && visit.matches_workspace(s)
        && (drafts::count(s) > 0 || drafts::can_undo_delete(s))
    {
        commands.push(command(
            REVIEW_DRAFTS,
            "Open Review drafts",
            "local comments notes selection patch report",
            drafts::list,
        ));
    }
    if !s.show_notifications && drafts::library_available(s) {
        commands.push(command(
            ALL_REVIEW_DRAFTS,
            "All review drafts",
            "local comments notes export recover manage",
            drafts::list_all,
        ));
    }
    // The patch belongs to the selected PR even if its companion terminal
    // finishes attaching while the palette is open.
    use crate::review_ui::detail_tools::Tool;
    if visit.matches_workspace(s)
        && let Some(title) = Tool::Native.command_label(s)
    {
        commands.push(command(Tool::Native.key(), title, "open git patch pull request", |s, tx| {
            Tool::Native.run(s, tx)
        }));
    }
    if terminal_commands && s.review.open && !s.show_notifications {
        let tools: [(Tool, &str, Handler); 9] = [
            (Tool::Tuicr, "open focus review terminal diff", |s, tx| {
                Tool::Tuicr.run(s, tx)
            }),
            (
                Tool::Overview,
                "return to pull request overview",
                |s, tx| Tool::Overview.run(s, tx),
            ),
            (Tool::Context, "show hide pull request details", |s, tx| {
                Tool::Context.run(s, tx)
            }),
            (Tool::GitHub, "pull request browser", |s, tx| {
                Tool::GitHub.run(s, tx);
            }),
            (Tool::SnoozeNext, "defer review tomorrow", |s, tx| {
                Tool::SnoozeNext.run(s, tx);
            }),
            (Tool::SnoozeWeek, "defer review next week", |s, tx| {
                Tool::SnoozeWeek.run(s, tx);
            }),
            (Tool::Unsnooze, "restore snoozed pull request", |s, tx| {
                Tool::Unsnooze.run(s, tx);
            }),
            (Tool::MarkSeen, "read review comments feedback", |s, tx| {
                Tool::MarkSeen.run(s, tx);
            }),
            (Tool::RestoreFeedback, "undo mark seen", |s, tx| {
                Tool::RestoreFeedback.run(s, tx);
            }),
        ];
        commands.extend(tools.into_iter().filter_map(|(tool, terms, run)| {
            tool.command_label(s)
                .map(|title| command(tool.key(), title, terms, run))
        }));
    }
    if terminal_commands && !s.show_notifications {
        use crate::today_ui::BriefAction;
        let actions: [(BriefAction, &str, Handler); 4] = [
            (BriefAction::Engineering, "today industry AI models news tools software career", |s, tx| {
                BriefAction::Engineering.run(s, tx)
            }),
            (BriefAction::Refresh, "today reload notes date", |s, tx| {
                BriefAction::Refresh.run(s, tx)
            }),
            (
                BriefAction::Copy,
                "today clipboard markdown notes date",
                |s, tx| BriefAction::Copy.run(s, tx),
            ),
            (
                BriefAction::Edit,
                "today notes document editor date",
                |s, tx| BriefAction::Edit.run(s, tx),
            ),
        ];
        commands.extend(actions.into_iter().filter_map(|(action, terms, run)| {
            action
                .command_label(s)
                .map(|title| command(action.key(), title, terms, run))
        }));
    }
    if !shell {
        return commands;
    }
    if online {
        commands.push(command(
            "repos",
            "Browse repositories",
            "repo project checkout folder",
            repositories::toggle,
        ));
        if !s.today.open {
            commands.push(command(
                "new-space",
                "New Rex space",
                "create workspace session",
                |s, _| s.new_space(),
            ));
        }
    }
    if online && terminal_commands {
        if s.snapshot.native_window_ops {
            commands.push(command(
                "undo-rex-close",
                "Undo terminal close",
                "reopen closed shell pane tab",
                |s, _| s.request_native_open(true, crate::Command::UndoClose),
            ));
        }
        if super::tabs::actions::can_transfer(s) && s.snapshot.selected.is_some() {
            commands.push(command(
                "transfer-rex-tab",
                "Move tab to Space…",
                "transfer window another workspace session",
                super::tabs::actions::open_transfer,
            ));
        }
        commands.push(command(
            "new-shell",
            "New terminal…",
            "shell tab space",
            State::begin_shell_launch,
        ));
        if s.hq_worker.is_some() {
            commands.push(command(
                "new-agent",
                "New agent…",
                "task claude codex launch",
                State::begin_launch,
            ));
        }
        if let Some(target) = s.snapshot.selected.as_ref()
            && terminal_for(s, target).is_some()
        {
            if let Some(title) = super::session_ref::label(s.active_terminal_agent(target).is_some(), target) {
                commands.push(command(
                    "copy-session-reference",
                    title,
                    "copy share session reference agent task link id",
                    |s, tx| {
                        if let Some(target) = s.snapshot.selected.clone() {
                            super::session_ref::copy(s, &target, tx);
                        }
                    },
                ));
            }
            if shell && s.hq_worker.is_some() {
                commands.push(command(
                    "park-task",
                    super::terminal_tools::wait_title(s, target),
                    "park task edit wait pause until",
                    |s, tx| {
                        if let Some(target) = s.snapshot.selected.clone() {
                            s.edit_wait(target, tx);
                        }
                    },
                ));
            }
            if shell && let Some(title) = super::tabs::scope_action(s) {
                commands.push(command(
                    "tab-scope",
                    title,
                    "tab scope all shells current space",
                    super::tabs::toggle_scope,
                ));
            }
            commands.push(command(
                "rename",
                "Rename the current task or tab…",
                "shell name label",
                |s, tx| {
                    if let Some(target) = s.snapshot.selected.clone() {
                        rename::exact_terminal(s, &target, tx);
                    }
                },
            ));
            commands.push(command(
                "close-task",
                super::terminal_tools::close_label(s, target),
                "archive close task shell terminal pane",
                |s, tx| {
                    if let Some(target) = s.snapshot.selected.clone() {
                        s.ask_terminal_close(target, tx);
                    }
                },
            ));
        }
        if split::has_controls(s) {
            if s.hq_worker.is_some() {
                commands.push(command(
                    "new-agent-split",
                    "New agent in a split…",
                    "task claude codex launch beside right",
                    State::begin_split_launch,
                ));
                commands.push(command(
                    "lazygit",
                    "Open lazygit in a split",
                    "git checkout worktree",
                    super::worktrees::open_lazygit,
                ));
            }
            commands.extend([
                command(
                    "split-right",
                    "Split terminal right",
                    "horizontal panes",
                    |s, _| split::create(s, Axis::Horizontal),
                ),
                command(
                    "split-down",
                    "Split terminal down",
                    "vertical panes",
                    |s, _| split::create(s, Axis::Vertical),
                ),
            ]);
            if split::visible(s) {
                commands.push(command(
                    "zoom",
                    "Toggle terminal pane zoom",
                    "maximize restore panes",
                    split::zoom,
                ));
            }
        }
    }
    if online && terminal_commands && s.snapshot.frame.is_some() {
        commands.push(command(
            "find-output",
            "Find in terminal output",
            "search scrollback",
            crate::terminal::search::open,
        ));
    }
    if !s.today.open {
        if terminal_commands && super::sidebar::can_group(s) {
            commands.push(command(
                "group-agents",
                super::sidebar::group_caption(s),
                "sidebar tasks group status space",
                super::sidebar::toggle_grouping,
            ));
        }
        commands.extend([
            command(
                "sidebar",
                "Toggle Spaces and Agents",
                "sidebar show hide",
                |s, tx| pane_sizes::toggle(s, Pane::Sidebar, tx),
            ),
            command(
                "inspector",
                "Toggle the Inspector",
                "activity task details show hide",
                |s, tx| pane_sizes::toggle(s, Pane::Inspector, tx),
            ),
        ]);
        if s.hq_expected() {
            use super::inspector::Panel;
            commands.extend([
                command(
                    "activity",
                    "Show agent activity",
                    "inspector questions waits",
                    |s, tx| Panel::Activity.open(s, tx),
                ),
                command("pulls", "Show pull requests", "inspector prs", |s, tx| {
                    Panel::Pulls.open(s, tx)
                }),
                command(
                    "archive",
                    "Browse archived tasks",
                    "inspector sessions conversations",
                    |s, tx| Panel::Archive.open(s, tx),
                ),
                command(
                    "git",
                    "Show Git worktrees",
                    "inspector branches changes",
                    |s, tx| Panel::Git.open(s, tx),
                ),
            ]);
        }
    }
    commands
}

fn matches(s: &State, palette: &Palette) -> Vec<Command> {
    let commands = available(s, &palette.visit);
    let query = palette.query.text.to_lowercase();
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return commands;
    }
    let mut results: Vec<_> = commands
        .into_iter()
        .filter_map(|command| relevance(command, &query).map(|score| (score, command)))
        .collect();
    results.sort_by_key(|(score, _)| *score);
    results.into_iter().map(|(_, command)| command).collect()
}

fn relevance(command: Command, query: &str) -> Option<(u8, usize)> {
    let title = command.title.to_lowercase();
    if title == query {
        Some((0, 0))
    } else if title.starts_with(query) {
        Some((1, 0))
    } else if title.contains(query) {
        Some((2, 0))
    } else if query.split_whitespace().all(|part| title.contains(part)) {
        Some((3, 0))
    } else if query
        .split_whitespace()
        .all(|part| title.contains(part) || command.terms.contains(part))
    {
        Some((4, 0))
    } else {
        let words: Vec<_> = query.split_whitespace().collect();
        finder::match_words(&words, &[(&title, 0, true), (command.terms, 12, false)])
            .map(|score| (5, score))
    }
}

impl Palette {
    pub(super) fn has_query(&self) -> bool {
        !self.query.text.is_empty()
    }

    pub(super) fn search_task_query(&mut self) {
        self.query = TextEdit::new(&self.task_query.text);
        self.active = None;
    }

    fn index(&self, options: &[Command]) -> Option<usize> {
        match self.active {
            Some(active) => options.iter().position(|command| command.id == active),
            None => (!options.is_empty()).then_some(0),
        }
    }
}

fn review_agent(s: &State) -> Option<(&Target, u64)> {
    s.review_agent_route()
        .map(|route| (&route.target, route.serial))
}

fn tasks(s: &mut State, tx: &mut Tx) {
    let Some(mut palette) = s.command.palette.take() else {
        return;
    };
    let origin = palette.origin.clone();
    let query = std::mem::replace(&mut palette.task_query, TextEdit::new(""));
    finder::from_commands(s, tx, palette, origin, query);
}

pub(super) fn resume(s: &mut State, tx: &mut Tx, mut palette: Palette, query: TextEdit) {
    palette.task_query = query;
    s.command.palette = Some(palette);
    tx.focus(INPUT, false);
    tx.instant();
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(palette) = s.command.palette.take() {
        #[cfg(collie_webview)]
        crate::local_html::sync_cover(s);
        #[cfg(collie_webview)]
        palette.origin.restore_browser(s, tx);
        if let SearchOrigin::Rune(Some((key, ring))) = palette.origin {
            tx.return_focus(key, ring);
        }
        tx.animated();
    }
}

fn blocked(s: &State) -> bool {
    s.connection_details.open
        || s.launch.open
        || s.wait_target.is_some()
        || s.confirm_close.is_some()
        || s.task_cleanup.is_some()
        || s.rex_details.is_some()
        || s.archive_retention.is_some()
        || s.command.rename.is_some()
        || s.command.finder.is_some()
        || s.command.shortcuts.is_some()
        || s.command.repositories.dialog.is_some()
        || super::pulls::link_editor::editing(s)
        || super::inspector::links::editing(s)
        || crate::review_ui::drafts::open(s)
        || crate::review_ui::files::open(s)
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) -> bool {
    if s.command.palette.is_some() {
        close(s, tx);
        return true;
    }
    if blocked(s) {
        return false;
    }
    let origin = s
        .take_active_menu_trigger()
        .or_else(|| tx.focused())
        .map(|key| (key.to_owned(), tx.focus_visible()));
    open(s, tx, SearchOrigin::Rune(origin))
}

#[cfg(collie_webview)]
pub(crate) fn open_from_browser(s: &mut State, tx: &mut Tx) -> bool {
    open(s, tx, SearchOrigin::Browser)
}

pub(super) fn open(s: &mut State, tx: &mut Tx, origin: SearchOrigin) -> bool {
    if blocked(s) {
        return false;
    }
    s.command.palette_activation = None;
    let visit = Visit::capture(s, origin.key());
    s.command.palette = Some(Palette {
        viewport: Default::default(),
        query: TextEdit::new(""),
        task_query: TextEdit::new(""),
        active: None,
        origin,
        visit,
    });
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    tx.focus(INPUT, false);
    tx.instant();
    true
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    CHORD.matches_tx(event, tx) && (tx.key_repeat() || toggle(s, tx))
}

fn choose(s: &mut State, id: &'static str, tx: &mut Tx) {
    if let Some(palette) = s.command.palette.as_ref()
        && matches(s, palette).iter().any(|command| command.id == id)
    {
        // Which commands are reached through the palette, by pointer or Return.
        crate::journal::pressed(s, &format!("palette-{id}"), tx);
        let origin = palette.origin.key().map(str::to_owned);
        s.command.palette_activation = Some(Activation {
            id,
            visit: Visit::capture(s, origin.as_deref()),
            origin,
        });
        // Let Rune restore the original focus before the next dialog records its opener.
        close(s, tx);
        tx.wake_after(Duration::ZERO);
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.command.palette_activation.is_none() {
        return false;
    }
    if tx
        .focused()
        .is_some_and(|key| key == INPUT || key.starts_with("palette-command/"))
    {
        tx.wake_after(Duration::ZERO);
        return false;
    }
    let Some(activation) = s.command.palette_activation.take() else {
        return false;
    };
    if blocked(s)
        || !activation.visit.permits(s, activation.id)
        || activation
            .origin
            .as_deref()
            .is_some_and(|origin| Some(origin) != tx.focused())
    {
        return false;
    }
    let Some(command) = available(s, &activation.visit)
        .into_iter()
        .find(|command| command.id == activation.id)
    else {
        return false;
    };
    match command.action {
        Action::Run(run) => run(s, tx),
        Action::Theme(theme) => super::CommandView::set_interface_theme(s, theme, tx),
    }
    true
}

fn result_key(id: &str) -> String {
    format!("palette-command/{id}")
}

fn query_changed(s: &mut State, tx: &mut Tx) {
    if let Some(palette) = &mut s.command.palette {
        palette.active = None;
    }
    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if key(s, event, tx) || leader::consume_text_repeat(s, event, tx, b':') {
        return true;
    }
    if event.mods != Default::default() || !matches!(event.key, Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Enter) {
        return false;
    }
    let Some(palette) = s.command.palette.as_ref() else {
        return false;
    };
    let options = matches(s, palette);
    if !options.is_empty() {
        let current = palette.index(&options);
        match event.key {
            Key::Enter if !tx.key_repeat() => {
                if let Some(current) = current {
                    choose(s, options[current].id, tx);
                }
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                let down = matches!(event.key, Key::Down | Key::PageDown);
                let next = current.map_or_else(
                    || if down { 0 } else { options.len() - 1 },
                    |index| palette.viewport.next(&event.key, down, index, options.len()),
                );
                let next = options[next].id;
                if let Some(palette) = &mut s.command.palette {
                    palette.active = Some(next);
                }
                tx.scroll_into_view_in(RESULTS, result_key(next));
            }
            _ => {}
        }
    }
    true
}

fn shortcut(s: &State, id: &str, origin: Option<&str>) -> Option<String> {
    use navigation::{ALT, Layout, PRIMARY};

    let command = Layout::shown(s) == Layout::Command;
    let terminal = origin == Some("terminal");
    let review_agent = origin.is_some_and(|key| key.starts_with("review-agent-terminal/"));
    let review_row = origin.is_some_and(|key| {
        ["review-pr/", "review-saved/", "review-worktree/"]
            .iter()
            .any(|prefix| key.starts_with(prefix))
    });
    let leader = s.command.preferences.terminal_leader && (terminal || review_agent);
    let primary = |key| Some(format!("{PRIMARY}{key}"));
    let alternate = |key| Some(format!("{PRIMARY}{ALT}{key}"));
    let prefix = |key| Some(format!("Ctrl-A then {key}"));
    #[cfg(collie_webview)]
    let report = s.html.in_review();
    #[cfg(not(collie_webview))]
    let report = false;
    match id {
        "find" => primary("K"),
        "today" => primary("Y"),
        "review" => primary("R"),
        "epic" => primary("E"),
        "command" if leader => prefix("A"),
        "next-input" => alternate("U"),
        "new-space" if command => primary("N"),
        "new-shell" if leader && terminal => prefix("Shift-C"),
        "new-agent" if command => primary("L"),
        "new-agent-split" if leader && command => prefix("Shift-A"),
        "lazygit" if leader && command => prefix("G"),
        "park-task" if leader && command => prefix("W"),
        "rename" if leader && command => prefix(","),
        "repos" if command => primary("P"),
        "repos" if leader => prefix("F"),
        "sidebar" if command => alternate("S"),
        "inspector" if command => primary("I"),
        "tab-scope" if command => alternate("T"),
        "find-output" if terminal => primary("F"),
        "split-right" if terminal => primary("D"),
        "split-down" if terminal => alternate("D"),
        "zoom" if terminal => alternate("Return"),
        "review-native" if review_row => Some("Shift-D".into()),
        "review-tuicr" if review_row => Some("T".into()),
        GO_TO_PATCH_FILE => primary("P"),
        FIND_IN_PATCH if !report && !review_agent && origin != Some("review-tuicr-input") => {
            primary("F")
        }
        REVIEW_DRAFTS if origin == Some("diff-scroll") => Some("D".into()),
        REVIEW_DRAFTS if report || review_agent => primary(if cfg!(target_os = "macos") {
            "⇧D"
        } else {
            "D"
        }),
        #[cfg(collie_webview)]
        REPORT_OUTLINE => primary(if cfg!(target_os = "macos") {
            "⇧O"
        } else {
            "O"
        }),
        #[cfg(collie_webview)]
        BACK_TO_REPORT => primary("["),
        #[cfg(collie_webview)]
        "review-close-report" if cfg!(target_os = "android") => Some("Ctrl+[".into()),
        #[cfg(collie_webview)]
        "review-close-report" => primary("["),
        _ => None,
    }
}

fn result(
    command: Command,
    selected: bool,
    binding: Option<String>,
    destination: Option<(&str, f32)>,
    current_appearance: bool,
    height: f32,
    compact: bool,
) -> El {
    let row = crate::ui::controls::search_result(selected, height)
        .key(result_key(command.id))
        .label(if current_appearance {
            format!("{}, current theme", command.title)
        } else {
            command.title.to_owned()
        })
        .on_press_tx(move |s, tx| choose(s, command.id, tx))
        .child(
            text(command.title)
                .key(format!("palette-title/{}", command.id))
                .font(crate::ui::type_scale::result_title())
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .help_when_truncated(command.title)
                .truncate(),
        )
        .children(command.appearance().map(|appearance| {
            theme_swatches(appearance).key(format!("palette-swatches/{}", command.id))
        }))
        .children(
            destination
                .or(current_appearance.then_some(("Current", 290.0)))
                .map(|(address, max_width)| {
                    text(address)
                        .font(crate::ui::type_scale::metadata().mono())
                        .color(color(theme::secondary_text(selected)))
                        .min_w(0.0)
                        .max_w(max_width)
                        .truncate()
                        .help_when_truncated(address)
                }),
        );
    if let Some(binding) = binding {
        let row = row.shortcut_hint(&binding);
        if compact {
            return row;
        }
        row.child(
            text(&binding)
                .key(format!("palette-hint/{}", command.id))
                .font(crate::ui::type_scale::metadata())
                .color(color(theme::secondary_text(true)))
                .a11y_hidden(),
        )
    } else {
        row
    }
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let palette = s.command.palette.as_ref()?;
    let dialog_width = (width - 24.0).clamp(0.0, 610.0);
    // A long link can give up space to the action that opens or copies it.
    let destination_width = (dialog_width - 210.0).clamp(0.0, 290.0);
    let options = matches(s, palette);
    let active = palette.index(&options);
    let row_height = if touch { 44.0 } else { ROW_HEIGHT };
    let compact = touch && dialog_width < 360.0;
    let mut query = crate::ui::controls::search_input(
        &palette.query,
        INPUT,
        "Search commands",
        RESULTS,
        if compact { "Commands…" } else { "Search commands…" },
    )
    .on_edit(|s: &mut State| &mut s.command.palette.as_mut().expect("palette is open").query)
    .on_input_key(input_key)
    .on_input_change(query_changed);
    if let Some(active) = active {
        query = query.active_descendant(result_key(options[active].id));
    }
    let clear = (!palette.query.text.is_empty()).then(|| {
        crate::ui::controls::clear_search("palette-clear", INPUT, touch, |s, tx| {
            if let Some(palette) = &mut s.command.palette {
                palette.query.clear();
                query_changed(s, tx);
            }
        })
    });
    let search = crate::ui::controls::search_bar(
        query,
        clear,
        chrome_button("palette-tasks", "Tasks", false, tasks),
        chrome_button("palette-close", "Close", false, close),
        touch,
        dialog_width,
    );
    let origin_changed = !palette.visit.matches_view(s);
    let rows = if touch && !origin_changed {
        // Leave room for the search bar, divider and list padding. Avoid a
        // sliver of a third row when the keyboard leaves room for two.
        ((crate::ui::search_height(height) - 50.0 - 1.0 - 12.0) / row_height)
            .clamp(1.0, 8.0) as usize
    } else {
        ((height - if origin_changed { 224.0 } else { 188.0 }) / row_height)
            .clamp(3.0, 8.0) as usize
    };
    let mut results = col().w_full().padding(6.0);
    if options.is_empty() {
        results = results.child(
            row()
                .h(36.0)
                .px(9.0)
                .items_center()
                .child(label("No matching commands")),
        );
    } else {
        let current_theme = Some(s.command.interface_theme());
        results = results.children(options.iter().enumerate().map(|(index, &command)| {
            let origin = palette.origin.key();
            let destination = palette
                .visit
                .terminal_link
                .as_ref()
                .filter(|_| matches!(command.id, OPEN_TERMINAL_LINK | COPY_TERMINAL_LINK))
                .map(|link| (link.address(), destination_width));
            result(
                command,
                active == Some(index),
                shortcut(s, command.id, origin),
                destination,
                command.appearance() == current_theme,
                row_height,
                compact,
            )
        }));
    }
    Some(
        search_overlay("palette-overlay", bounds)
            .child(
                crate::ui::controls::dialog("command-palette", "Command palette", theme::CHROME)
                    .modal_tx(true, close)
                    .w(dialog_width)
                    .shrink()
                    .child(search)
                    .child(divider())
                    .children(origin_changed.then(|| {
                        row()
                            .key("palette-origin-status")
                            .role("status")
                            .w_full()
                            .px(14.0)
                            .py(8.0)
                            .child(label("The terminal or its connection changed. Reopen the palette for terminal commands.")
                                .color(color(theme::WORKING))
                                .wrap())
                    }))
                    .children((!origin_changed || !options.is_empty()).then(|| {
                        col()
                            .key(RESULTS)
                            .on_scroll_offset(palette.viewport.observe())
                            .role("listbox")
                            .label("Available commands")
                            .focus_group()
                            .w_full()
                            .h((12.0 + row_height * options.len().min(rows) as f32).max(48.0))
                            .min_h(0.0)
                            .shrink()
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(results)
                    }))
                    .children(
                        (!touch)
                            .then(|| {
                                [
                                    divider(),
                                    row()
                                        .h(32.0)
                                        .px(14.0)
                                        .items_center()
                                        .child(label(if options.is_empty() {
                                            "Esc Close"
                                        } else {
                                            "↑ ↓ Move     Return Run     Esc Close"
                                        })),
                                ]
                            })
                            .into_iter()
                            .flatten(),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_command_labels_rank_above_synonyms() {
        let direct = command("native", "Native diff", "patch", |_, _| {});
        let related = command("tools", "Open Review tools", "native diff patch", |_, _| {});
        assert!(relevance(direct, "native diff") < relevance(related, "native diff"));
        assert!(relevance(direct, "native") < relevance(related, "native"));
        assert_eq!(relevance(direct, "diff native"), Some((3, 0)));
        assert_eq!(relevance(related, "native terminal"), None);
    }

    #[test]
    fn abbreviated_words_match_with_finder_ranking() {
        let direct = command("find", "Find a task", "search live archived", |_, _| {});
        let alias = command("other", "Review session", "find task", |_, _| {});
        assert!(relevance(direct, "fn tsk").is_some());
        assert!(relevance(alias, "fn tsk").is_none());
        assert!(relevance(direct, "search archived") < relevance(direct, "fn tsk"));
    }
}
