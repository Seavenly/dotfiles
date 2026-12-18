use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::Path,
};

use collie::{
    backend::{Block, ProgramStatus, Session, Target, Window},
    hq::{self, Provider},
    review::Pull,
};
use rune::{El, KeyEvent, Tx, col, el, row, text};

use crate::{
    State,
    review_ui::PullStatus,
    theme,
    ui::{chrome_button, color, divider, dot, font, label},
};

pub(crate) mod companion;
pub(crate) mod finder;
pub(crate) use finder::match_words;
pub(crate) mod inspector;
pub(crate) mod launch;
mod layers;
pub(crate) mod leader;
pub(crate) mod navigation;
pub(crate) mod order;
pub(crate) mod palette;
pub(crate) mod pane_sizes;
mod preferences;
pub(crate) mod pulls;
#[cfg(target_os = "macos")]
mod recorder;
pub(crate) mod rename;
pub(crate) mod repositories;
pub(crate) mod session_ref;
pub(crate) mod shortcuts;
pub(crate) mod sidebar;
pub(crate) mod split;
pub(crate) mod tabs;
mod task_row;
pub(crate) mod terminal_tools;
pub(crate) mod traffic;
pub(crate) mod ui_scale;
pub(crate) mod worktrees;

#[derive(Default)]
pub(crate) struct CommandView {
    finder: Option<finder::Finder>,
    finder_waker: Option<rune::Waker>,
    rename: Option<rename::Editor>,
    tab_move: Option<tabs::PendingMove>,
    tab_drag: Option<tabs::DraggingTab>,
    space_move: Option<sidebar::PendingMove>,
    tab_wheel: tabs::WheelSwitch,
    tab_viewport_width: u16,
    inspector: inspector::Inspector,
    repositories: repositories::Repositories,
    palette: Option<palette::Palette>,
    palette_activation: Option<palette::Activation>,
    worktree: worktrees::WorktreeView,
    shortcuts: Option<shortcuts::Dialog>,
    traffic: traffic::Meter,
    shortcut_origin: Option<(String, bool)>,
    prefix: Option<leader::Prefix>,
    prefix_repeat: Option<leader::RepeatKey>,
    terminal_tools: Option<Target>,
    sidebar_menu: Option<sidebar::Menu>,
    companion: companion::Companion,
    #[cfg(target_os = "macos")]
    recorder: recorder::Recorder,
    split: split::SplitView,
    sizing: pane_sizes::Sizing,
    sidebar_height: f32,
    history: navigation::History,
    feedback: Option<navigation::Feedback>,
    // The receiving visit remains guarded after the visible cue expires.
    pending_handoff: Option<navigation::Handoff>,
    preferences: preferences::Preferences,
    connection_scope: Option<String>,
    restore_workspace: Option<u64>,
    restore_deadline: Option<std::time::Instant>,
    workspace_view: Option<navigation::WorkspaceResume>,
    review_checkpoint: Option<std::time::Instant>,
    path: Option<std::path::PathBuf>,
    settings: Option<preferences::Writer>,
    pub last_tab: HashMap<String, String>,
    pane_history: HashMap<String, Vec<String>>,
}

#[cfg(target_os = "macos")]
pub(crate) fn poll_recorder(s: &mut State, tx: &mut Tx) -> bool {
    recorder::poll(s, tx)
}

/// Whether the meeting recorder is installed for Command to start and stop.
#[cfg(target_os = "macos")]
pub(crate) fn recorder_ready() -> bool {
    recorder::installed()
}

/// Whether the meeting recorder's last run failed, with its card still up.
pub(crate) fn recorder_failed(s: &State) -> bool {
    #[cfg(target_os = "macos")]
    return recorder::has_failure(s);
    #[cfg(not(target_os = "macos"))]
    return {
        let _ = s;
        false
    };
}

/// The card for the meeting recorder's last failure, until it's dismissed.
pub(crate) fn recorder_failure(s: &State) -> Option<rune::El> {
    #[cfg(target_os = "macos")]
    return recorder::failure_card(s);
    #[cfg(not(target_os = "macos"))]
    return {
        let _ = s;
        None
    };
}

impl CommandView {
    pub(crate) fn reduce_motion(&self) -> bool { self.preferences.reduce_motion }

    pub(crate) fn data_saver(&self) -> bool {
        self.preferences.data_saver
    }

    pub(crate) fn saver_metered_only(&self) -> bool {
        self.preferences.saver_metered_only
    }

    fn apply_data_policy(&self) {
        #[cfg(all(target_os = "android", collie_webview))]
        crate::polling::set_saver(self.data_saver(), self.saver_metered_only());
    }

    pub(crate) fn sheet_key_order(&self) -> &[String] {
        &self.preferences.sheet_key_order
    }

    pub(crate) fn save_sheet_key_order(s: &mut State, order: Vec<String>) {
        Self::change(s, move |prefs| prefs.sheet_key_order.clone_from(&order));
    }

    #[cfg(collie_webview)]
    pub(crate) fn terminal_prefix_enabled(&self) -> bool {
        self.preferences.terminal_leader
    }

    #[cfg(collie_webview)]
    pub(crate) fn desktop_alerts(&self) -> bool {
        self.preferences.desktop_alerts
    }

    #[cfg(collie_webview)]
    pub(crate) fn save_desktop_alerts(s: &mut State, enabled: bool) {
        Self::change(s, move |prefs| prefs.desktop_alerts = enabled);
    }

    pub(crate) fn prefix_is_pending(&self) -> bool {
        self.prefix.is_some()
    }

    pub(crate) fn start_hq_readers(&mut self, hq: Option<&hq::Worker>, server: &str, wake: rune::Waker) {
        let repo_wake = wake.clone();
        self.repositories.bind(server, hq.and_then(|h| h.repos_for(server, move || repo_wake()).ok()));
        self.worktree.set_reader(hq.and_then(|h| h.worktree_for(server, move || wake()).ok()));
    }

    pub(crate) fn stop_hq_readers(&mut self) {
        self.repositories.worker = None;
        self.worktree.set_reader(None);
        self.inspector.disconnect();
    }

    pub(crate) fn load(&mut self, profile: Option<&str>) {
        self.path = preferences::path(profile);
        if let Some(path) = &self.path {
            self.preferences = preferences::Preferences::read(path).unwrap_or_default();
        }
        self.apply_data_policy();
        self.inspector.panel = self.preferences.inspector_panel;
    }

    pub(crate) fn setup(&mut self, wake: rune::Waker) -> std::io::Result<()> {
        self.finder_waker = Some(wake.clone());
        if let Some(path) = self.path.take() {
            self.settings = Some(preferences::Writer::start(path, wake)?);
        }
        Ok(())
    }

    pub(crate) fn close_settings(&mut self) {
        drop(self.settings.take());
    }

    pub(crate) fn poll_settings(s: &mut State, tx: &mut Tx) -> bool {
        let Some(report) = s
            .command
            .settings
            .as_ref()
            .and_then(preferences::Writer::take_progress)
        else {
            return false;
        };
        const PREFIX: &str = "Couldn't save Command settings yet. ";
        if let Some(error) = report.error {
            s.notice = format!("{PREFIX}Retrying: {error}");
            if report.pending_drafts > 0 {
                let message = "Draft save delayed. Collie will retry.";
                navigation::set_feedback(s, message.into(), tx);
                tx.announce(message, rune::LiveRegion::Polite);
            }
        } else {
            if s.notice.starts_with(PREFIX) {
                s.notice.clear();
            }
            if report.draft_saved {
                navigation::set_feedback(s, "Draft saved".into(), tx);
                tx.announce("Draft saved", rune::LiveRegion::Polite);
            }
        }
        true
    }

    pub(crate) fn wait_for_drafts_before_close(s: &mut State, tx: &mut Tx) -> bool {
        if crate::review_ui::drafts::hold_edited_draft_on_close(s, tx) {
            return true;
        }
        let pending = s
            .command
            .settings
            .as_ref()
            .is_some_and(|settings| settings.progress().pending_drafts > 0);
        if pending {
            let message = "Drafts are still saving. Try closing again after they save.";
            navigation::set_feedback(s, message.into(), tx);
            tx.announce(message, rune::LiveRegion::Polite);
        }
        pending
    }

    pub(crate) fn can_write_review_drafts(&self) -> bool {
        self.settings.is_some()
    }

    pub(crate) fn last_target(&self) -> Option<Target> {
        self.navigation().last_target.clone()
    }

    pub(crate) fn workspace_path(&self, session: &str) -> Option<&str> {
        self.preferences
            .repo_sessions
            .iter()
            .find(|(_, id)| id.as_str() == session)
            .map(|(path, _)| crate::server_id::local(path))
    }

    pub(crate) fn remember_workspace(s: &mut State, path: String, session: &str) {
        let path = crate::server_id::qualify(crate::server_id::server_of(session), &path);
        let session = session.to_owned();
        Self::change(s, move |prefs| {
            prefs.record_repository(&path);
            prefs.repo_sessions.insert(path.clone(), session.clone());
        });
    }

    pub(crate) fn remember_repository(s: &mut State, path: &str) {
        let path = crate::server_id::qualify(&crate::servers::active(s), path);
        if s.command
            .preferences
            .recent_repositories
            .first()
            .is_none_or(|saved| saved != &path)
        {
            Self::change(s, move |prefs| prefs.record_repository(&path));
        }
    }

    pub(crate) fn remember_target(s: &mut State, target: Target) {
        if let Some(window) =
            crate::ui::terminal_for(s, &target).and_then(|block| block.window_id.clone())
            && let Some(space) = s
                .snapshot
                .sessions
                .iter()
                .find(|space| space.session_id == target.session)
        {
            let panes = s.command.pane_history.entry(window.clone()).or_default();
            if panes.first() != Some(&target.block) {
                panes.retain(|id| {
                    *id != target.block
                        && space.blocks.iter().any(|block| {
                            block.block_id == *id
                                && block.terminal()
                                && block.window_id.as_ref() == Some(&window)
                        })
                });
                panes.insert(0, target.block.clone());
            }
        }
        if s.command.navigation().last_target.as_ref() == Some(&target) {
            return;
        }
        s.command
            .last_tab
            .insert(target.session.clone(), target.block.clone());
        Self::change_navigation(s, move |navigation| navigation.last_target = Some(target.clone()));
    }

    fn pane_history(&self, window: &str) -> &[String] {
        self.pane_history.get(window).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn last_epic(&self) -> Option<&str> {
        self.navigation().last_epic.as_deref()
    }

    pub(crate) fn save_epic(s: &mut State, key: &str) {
        if s.command.last_epic() != Some(key) {
            let key = key.to_owned();
            Self::change_navigation(s, move |prefs| prefs.last_epic = Some(key.clone()));
        }
    }

    pub(crate) fn last_epic_story(&self, epic: &str) -> Option<&str> {
        self.navigation().epic_stories.get(epic).map(String::as_str)
    }

    pub(crate) fn save_epic_story(s: &mut State, epic: String, story: &str) {
        if s.command.last_epic_story(&epic) != Some(story) {
            let story = story.to_owned();
            Self::change_navigation(s, move |prefs| {
                prefs.epic_stories.insert(epic.clone(), story.clone());
            });
        }
    }

    pub(crate) fn epic_hide_done(&self) -> bool {
        self.preferences.epic_hide_done
    }

    pub(crate) fn epic_hide_story(&self) -> bool {
        self.preferences.epic_hide_story
    }

    pub(crate) fn toggle_epic_story(s: &mut State) {
        let hidden = !s.command.epic_hide_story();
        Self::change(s, move |prefs| prefs.epic_hide_story = hidden);
    }

    pub(crate) fn epic_index_width(&self) -> Option<u16> {
        self.preferences.epic_index_width
    }

    pub(crate) fn epic_hide_index(&self) -> bool {
        self.preferences.epic_hide_index
    }

    pub(crate) fn set_epic_hide_index(s: &mut State, hidden: bool) {
        if s.command.epic_hide_index() != hidden {
            Self::change(s, move |prefs| prefs.epic_hide_index = hidden);
        }
    }

    pub(crate) fn save_epic_index_width(s: &mut State, width: Option<u16>) {
        if s.command.epic_index_width() != width {
            Self::change(s, move |prefs| prefs.epic_index_width = width);
        }
    }

    pub(crate) fn last_review(&self) -> Option<&crate::review_ui::Bookmark> {
        self.navigation().last_review.as_ref()
    }

    pub(crate) fn review_positions(&self) -> &crate::review_ui::ReviewPositions {
        &self.navigation().review_positions
    }

    pub(crate) fn save_review(s: &mut State, bookmark: crate::review_ui::Bookmark) {
        if s.command.last_review() != Some(&bookmark)
            || s.command.review_positions().needs_update(&bookmark)
        {
            Self::change_navigation(s, move |prefs| {
                prefs.review_positions.remember(&bookmark);
                prefs.last_review = Some(bookmark.clone());
            });
        }
    }

    pub(crate) fn git_patch(
        &self,
        target: &Target,
        root: &str,
        owner: Option<&str>,
    ) -> Option<&crate::review_ui::GitBookmark> {
        self.navigation().review_records.git_patch(target, root, owner)
    }

    pub(crate) fn save_git_patch(s: &mut State, bookmark: crate::review_ui::GitBookmark) {
        if s.command.navigation().review_records.git_patches.first() != Some(&bookmark) {
            Self::change_navigation(s, move |nav| nav.review_records.remember_git_patch(bookmark.clone()));
        }
    }

    pub(crate) fn patch_display(&self) -> crate::review_ui::PatchDisplay {
        self.preferences.patch_display
    }

    pub(crate) fn save_patch_display(s: &mut State) {
        let display = s.review.display;
        Self::change(s, move |prefs| prefs.patch_display = display);
    }

    pub(crate) fn review_sort(&self) -> crate::review_ui::Sort {
        self.preferences.review_sort
    }

    pub(crate) fn save_review_sort(s: &mut State, sort: crate::review_ui::Sort) {
        Self::change(s, move |prefs| prefs.review_sort = sort);
    }

    pub(crate) fn viewed_review_files(
        &self,
        key: &str,
    ) -> Option<&std::collections::BTreeSet<String>> {
        self.navigation().review_records.viewed_review_files.files(key)
    }

    pub(crate) fn mark_review_file(s: &mut State, key: String, file: String, viewed: bool) {
        Self::change_navigation(s, move |nav| {
            nav.review_records.viewed_review_files.set(&key, &file, viewed)
        });
    }

    pub(crate) fn review_drafts(&self) -> &crate::review_ui::drafts::Notes {
        &self.navigation().review_records.review_drafts
    }

    pub(crate) fn review_editor_buffer(
        &self,
        anchor: &crate::review_ui::drafts::Anchor,
    ) -> Option<&crate::review_ui::drafts::EditorBuffer> {
        self.connection_scope.as_ref()?;
        self.navigation()
            .review_records
            .review_editor_buffers
            .iter()
            .find(|buffer| &buffer.anchor == anchor)
    }

    pub(crate) fn write_review_editor_buffer(
        s: &mut State,
        anchor: crate::review_ui::drafts::Anchor,
        buffer: Option<crate::review_ui::drafts::EditorBuffer>,
    ) -> bool {
        if s.command.connection_scope.is_none()
            || s.command.review_editor_buffer(&anchor) == buffer.as_ref()
        {
            return true;
        }
        Self::change_review_records(s, preferences::EditKind::Draft, move |records| {
            records.review_editor_buffers.retain(|old| old.anchor != anchor);
            if let Some(buffer) = &buffer {
                records.review_editor_buffers.push(buffer.clone());
            }
        })
    }

    pub(crate) fn restore_connection_state(
        s: &mut State,
        scope: String,
        saved_profile: bool,
    ) -> Option<Target> {
        if saved_profile && s.command.preferences.needs_navigation_migration(&scope) {
            let scope = scope.clone();
            Self::change(s, move |prefs| prefs.migrate_navigation(&scope));
        }
        if s.command.connection_scope.as_deref() == Some(scope.as_str()) {
            return s.command.last_target();
        }
        s.command.last_tab.clear();
        s.command.pane_history.clear();
        s.command.history = Default::default();
        s.compact_submissions.clear();
        s.compact_drafts.clear();
        s.compact_review_drafts.clear();
        if let Some(drafts) = s.command.preferences.terminal_drafts.get(&scope) {
            for draft in drafts {
                if draft.text.is_empty() {
                    continue;
                }
                let surface = if draft.review {
                    &mut s.compact_review_drafts
                } else {
                    &mut s.compact_drafts
                };
                surface.insert(draft.target.clone(), rune::TextEdit::new(&draft.text));
            }
        }
        s.command.connection_scope = Some(scope);
        s.command.last_target()
    }

    pub(crate) fn save_terminal_draft(s: &mut State, review: bool, target: &Target) {
        let Some(scope) = s.command.connection_scope.clone() else {
            return;
        };
        let drafts = if review {
            &s.compact_review_drafts
        } else {
            &s.compact_drafts
        };
        let text = drafts.get(target).map_or("", |edit| edit.text.as_str());
        let saved = s
            .command
            .saved_terminal_draft(review, target)
            .map_or("", |entry| entry.text.as_str());
        if text == saved {
            return;
        }
        let draft = preferences::TerminalDraft {
            target: target.clone(),
            review,
            text: text.to_owned(),
            send_unconfirmed: false,
        };
        Self::change(s, move |prefs| prefs.set_terminal_draft(&scope, &draft));
    }

    pub(crate) fn mark_terminal_draft_unconfirmed(s: &mut State, review: bool, target: &Target) {
        Self::save_terminal_draft(s, review, target);
        let Some(scope) = s.command.connection_scope.clone() else {
            return;
        };
        let Some(draft) = s
            .command
            .saved_terminal_draft(review, target)
            .filter(|draft| !draft.send_unconfirmed)
            .cloned()
        else {
            return;
        };
        Self::change(s, move |prefs| {
            prefs.mark_terminal_send_unconfirmed(&scope, &draft)
        });
    }

    pub(crate) fn terminal_draft_unconfirmed(&self, review: bool, target: &Target) -> bool {
        self.saved_terminal_draft(review, target)
            .is_some_and(|draft| draft.send_unconfirmed)
    }

    fn saved_terminal_draft(
        &self,
        review: bool,
        target: &Target,
    ) -> Option<&preferences::TerminalDraft> {
        self.preferences
            .terminal_drafts
            .get(self.connection_scope.as_deref()?)?
            .iter()
            .find(|draft| draft.review == review && &draft.target == target)
    }

    pub(crate) fn write_review_draft(
        s: &mut State,
        anchor: crate::review_ui::drafts::Anchor,
        value: Option<crate::review_ui::drafts::Note>,
        announce_save: bool,
    ) -> bool {
        let kind = if announce_save {
            preferences::EditKind::SaveDraft
        } else {
            preferences::EditKind::Draft
        };
        Self::change_review_records(s, kind, move |records| {
            records.review_drafts.set(&anchor, value.clone());
            records.review_editor_buffers.retain(|buffer| buffer.anchor != anchor);
        })
    }

    /// Deletes or restores several drafts in one settings write.
    pub(crate) fn write_review_drafts(
        s: &mut State,
        changes: Vec<(
            crate::review_ui::drafts::Anchor,
            Option<crate::review_ui::drafts::Note>,
        )>,
    ) -> bool {
        Self::change_review_records(s, preferences::EditKind::Draft, move |records| {
            for (anchor, value) in &changes {
                records.review_drafts.set(anchor, value.clone());
                records.review_editor_buffers.retain(|buffer| &buffer.anchor != anchor);
            }
        })
    }

    pub(crate) fn move_review_draft(
        s: &mut State,
        source: crate::review_ui::drafts::Anchor,
        target: crate::review_ui::drafts::Anchor,
        fingerprint: Option<[u8; 32]>,
        local_patch: Option<crate::review_ui::GitPatch>,
        source_context: Option<String>,
    ) -> bool {
        Self::change_review_records(s, preferences::EditKind::Draft, move |records| {
            records.review_drafts.relocate(
                &source,
                &target,
                fingerprint,
                local_patch.clone(),
                source_context.clone(),
            )
        })
    }

    pub(crate) fn toggle_epic_done(s: &mut State) {
        let hide = !s.command.epic_hide_done();
        Self::change(s, move |prefs| prefs.epic_hide_done = hide);
    }

    pub(crate) fn inspector(&self) -> bool {
        self.sizing.inspector(self)
    }

    pub(crate) fn panel_hints(&self) -> bool {
        self.preferences.panel_hints
    }

    pub(crate) fn usage_journal(&self) -> bool {
        self.preferences.usage_journal
    }

    pub(crate) fn save_usage_journal(s: &mut State, enabled: bool) {
        Self::change(s, move |prefs| prefs.usage_journal = enabled);
    }

    pub(crate) fn shortcuts_open(&self) -> bool {
        self.shortcuts.is_some()
    }

    pub(crate) fn launch_provider(&self) -> hq::Provider {
        self.preferences.launch_provider
    }

    pub(crate) fn remember_launch_provider(s: &mut State, provider: hq::Provider) {
        if s.command.launch_provider() != provider {
            Self::change(s, move |prefs| prefs.launch_provider = provider);
        }
    }

    pub(crate) fn sidebar_visible(&self) -> bool {
        self.preferences.sidebar && !self.sizing.side_panels_hidden
    }

    pub(crate) fn interface_theme(&self) -> crate::theme::Theme {
        self.preferences.interface_theme
    }

    fn set_interface_theme(s: &mut State, theme: crate::theme::Theme, tx: &mut Tx) {
        if s.command.interface_theme() != theme {
            Self::change(s, move |prefs| prefs.interface_theme = theme);
            tx.announce(format!("{} theme", theme.name()), rune::LiveRegion::Polite);
            tx.instant();
        }
    }

    pub(crate) fn terminal_font_size(&self) -> u8 {
        self.preferences.terminal_font_size.clamp(
            crate::terminal::MIN_FONT_SIZE,
            crate::terminal::MAX_FONT_SIZE,
        )
    }

    pub(crate) fn review_queue_width(&self) -> u16 {
        self.preferences.review_queue_width
    }

    pub(crate) fn review_show_queue(&self) -> bool {
        self.preferences.review_show_queue
    }

    pub(crate) fn save_review_queue_visibility(s: &mut State, visible: bool) {
        Self::change(s, move |prefs| prefs.review_show_queue = visible);
    }

    pub(crate) fn review_show_agent(&self) -> bool {
        self.preferences.review_show_agent
    }

    pub(crate) fn save_review_agent_visibility(s: &mut State, visible: bool) {
        Self::change(s, move |prefs| prefs.review_show_agent = visible);
    }

    pub(crate) fn review_show_questions(&self) -> bool {
        self.preferences.review_show_questions
    }

    pub(crate) fn save_review_questions_visibility(s: &mut State, visible: bool) {
        Self::change(s, move |prefs| prefs.review_show_questions = visible);
    }

    pub(crate) fn save_review_queue_width(s: &mut State, width: u16) {
        if width != s.command.review_queue_width() {
            Self::change(s, move |prefs| prefs.review_queue_width = width);
        }
    }

    pub(crate) fn review_companion_height(&self) -> u16 {
        self.preferences.review_companion_height
    }

    pub(crate) fn save_review_companion_height(s: &mut State, height: u16) {
        if height != s.command.review_companion_height() {
            Self::change(s, move |prefs| prefs.review_companion_height = height);
        }
    }

    pub(crate) fn review_tuicr_width(&self) -> u16 {
        self.preferences.review_tuicr_width
    }

    pub(crate) fn review_agent_placement(&self) -> crate::review_ui::AgentPlacement {
        use crate::review_ui::AgentPlacement;
        self.preferences
            .review_agent_placement
            .unwrap_or(if self.preferences.review_agent_side {
                AgentPlacement::Beside
            } else {
                AgentPlacement::Auto
            })
    }

    pub(crate) fn set_review_agent_placement(
        s: &mut State,
        placement: crate::review_ui::AgentPlacement,
    ) {
        Self::change(s, move |prefs| {
            prefs.review_agent_side = placement == crate::review_ui::AgentPlacement::Beside;
            prefs.review_agent_placement = Some(placement);
        });
    }

    pub(crate) fn review_agent_width(&self) -> u16 {
        self.preferences.review_agent_width
    }

    pub(crate) fn save_review_agent_width(s: &mut State, width: u16) {
        if width != s.command.review_agent_width() {
            Self::change(s, move |prefs| prefs.review_agent_width = width);
        }
    }

    pub(crate) fn save_review_tuicr_width(s: &mut State, width: u16) {
        if width != s.command.review_tuicr_width() {
            Self::change(s, move |prefs| prefs.review_tuicr_width = width);
        }
    }

    pub(crate) fn today_rail_width(&self) -> u16 {
        self.preferences.today_rail_width
    }

    pub(crate) fn save_today_rail_width(s: &mut State, width: u16) {
        if width != s.command.today_rail_width() {
            Self::change(s, move |prefs| prefs.today_rail_width = width);
        }
    }

    pub(crate) fn today_triage_height(&self) -> Option<u16> {
        self.preferences.today_triage_height
    }

    pub(crate) fn save_today_triage_height(s: &mut State, height: Option<u16>) {
        if height != s.command.today_triage_height() {
            Self::change(s, move |prefs| prefs.today_triage_height = height);
        }
    }

    pub(crate) fn save_terminal_font_size(s: &mut State, size: u8) {
        Self::change(s, move |prefs| prefs.terminal_font_size = size);
    }

    fn navigation(&self) -> &preferences::Navigation {
        self.preferences
            .navigation(self.connection_scope.as_deref())
    }

    fn change_navigation(
        s: &mut State,
        update: impl Fn(&mut preferences::Navigation) + Send + 'static,
    ) {
        let scope = s.command.connection_scope.clone();
        Self::change(s, move |prefs| {
            update(prefs.navigation_mut(scope.as_deref()))
        });
    }

    fn change(s: &mut State, update: impl Fn(&mut preferences::Preferences) + Send + 'static) {
        update(&mut s.command.preferences);
        if let Some(writer) = &s.command.settings
            && !writer.enqueue(update, preferences::EditKind::Setting)
        {
            s.notice = "Couldn't save Command settings. The settings writer stopped.".into();
        }
    }

    fn change_review_records(
        s: &mut State,
        kind: preferences::EditKind,
        update: impl Fn(&mut preferences::ReviewRecords) + Clone + Send + 'static,
    ) -> bool {
        let scope = s.command.connection_scope.clone();
        let update = move |prefs: &mut preferences::Preferences| {
            update(&mut prefs.navigation_mut(scope.as_deref()).review_records);
        };
        if !s
            .command
            .settings
            .as_ref()
            .is_some_and(|writer| writer.enqueue(update.clone(), kind))
        {
            return false;
        }
        update(&mut s.command.preferences);
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Done,
    NeedsYou,
    Working,
    Waiting,
    Settled,
}

impl Group {
    const ALL: [Self; 5] = [
        Self::Done,
        Self::NeedsYou,
        Self::Working,
        Self::Waiting,
        Self::Settled,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Waiting => "Waiting on",
            Self::Settled => "Settled",
        }
    }

    fn tone(self) -> theme::Role {
        match self {
            Self::Done => crate::theme::DONE,
            Self::NeedsYou => crate::theme::BLOCKED,
            Self::Working => crate::theme::WORKING,
            Self::Waiting => theme::WAITING,
            Self::Settled => theme::MUTED,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AgentBadge {
    group: Group,
    pub(crate) shortcut: Option<usize>,
}

impl AgentBadge {
    pub(crate) fn glyph(self, key: &str) -> El {
        text(task_row::marker(Some(self.group)))
            .key(key)
            .w(14.0)
            .font(font(12.0, 650.0).mono())
            .color(color(self.group.tone()))
            .label(self.group.name())
            .help(self.group.name())
    }
}

#[derive(Clone, Copy, Default)]
struct Questions<'a> {
    oldest: Option<&'a hq::Question>,
    oldest_question: Option<&'a hq::Question>,
    latest_approval: Option<&'a hq::Question>,
    questions: usize,
    approvals: usize,
}

impl<'a> Questions<'a> {
    fn add(&mut self, question: &'a hq::Question) {
        if self
            .oldest
            .is_none_or(|oldest| question.created < oldest.created)
        {
            self.oldest = Some(question);
        }
        if question.kind == "approval" {
            if self
                .latest_approval
                .is_none_or(|latest| question.created >= latest.created)
            {
                self.latest_approval = Some(question);
            }
            self.approvals += 1;
        } else {
            if self
                .oldest_question
                .is_none_or(|oldest| question.created < oldest.created)
            {
                self.oldest_question = Some(question);
            }
            self.questions += 1;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LinkedPulls<'a> {
    first: Option<&'a str>,
    total: usize,
    state: Option<&'a Pull>,
    open_count: usize,
    marks: [Option<PullMark<'a>>; 4],
}

/// Whether a wait's note only names a PR wait that the row's PR marks already show: HQ's
/// own note, such as "Approval on #42", for a PR with a mark. The row then says nothing
/// under its title, as for a task waiting on its open pull requests, and the mark's
/// description says what the task waits for.
const READY: &str = "Ready to return";

/// What a finished wait was for, so returning to the task needn't start from scratch:
/// "Ready · Rollout sign-off", with a link it keeps shown by name. A PR wait HQ named itself
/// stays "Ready to return": the PR's mark on the row says how it stands.
fn ready_reason<'a>(s: &'a State, agent: Option<&hq::Agent>, wait: &'a hq::Wait) -> Cow<'a, str> {
    let note = wait.note.trim();
    let said = (!wait.default_note && !note.is_empty())
        .then(|| inspector::links::note_text(s, agent.map(|agent| agent.id.as_str()), note));
    match said {
        Some(said) => Cow::Owned(format!("Ready · {said}")),
        None => Cow::Borrowed(READY),
    }
}

fn restates_marks(wait: &hq::Wait, pulls: &LinkedPulls<'_>) -> bool {
    wait.default_note
        && wait.watch_error.is_none()
        && wait
            .pr
            .as_deref()
            .is_some_and(|pr| pulls.marks.iter().flatten().any(|mark| mark.key == pr))
}

#[derive(Clone, Copy)]
struct PullMark<'a> {
    key: &'a str,
    state: Option<&'a Pull>,
}

fn pull_rank(state: Option<&Pull>, open: bool) -> (bool, u8) {
    let priority = state
        .filter(|_| open)
        .map_or(0, |pull| PullStatus::new(pull).attention_priority());
    (open, priority)
}

impl<'a> LinkedPulls<'a> {
    fn add(&mut self, key: &'a str, state: Option<&'a Pull>, open: bool) {
        if self.first.is_none_or(|first| {
            (pull_rank(state, open), Reverse(key))
                > (pull_rank(self.state, self.open_count > 0), Reverse(first))
        }) {
            self.first = Some(key);
            self.state = state;
        }
        self.total += 1;
        if open {
            self.open_count += 1;
            let rank = (pull_rank(state, true), Reverse(key));
            if let Some(index) = self.marks.iter().position(|mark| {
                mark.is_none_or(|mark| rank > (pull_rank(mark.state, true), Reverse(mark.key)))
            }) {
                self.marks[index..].rotate_right(1);
                self.marks[index] = Some(PullMark { key, state });
            }
        }
    }
}

struct Tab<'a> {
    space: &'a Session,
    block: &'a Block,
    agent: Option<&'a hq::Agent>,
    provider: Option<Provider>,
    group: Option<Group>,
    /// The line under the title, such as why it waits or what a finished wait was for.
    reason: Cow<'a, str>,
    wait: Option<&'a hq::Wait>,
    /// What runs in the background while the agent's own turn is over.
    background: Option<Background<'a>>,
    questions: Questions<'a>,
    pulls: LinkedPulls<'a>,
    review_pr: Option<&'a str>,
}

impl Tab<'_> {
    fn order_id(&self) -> &str {
        self.agent
            .map_or(self.block.block_id.as_str(), |agent| agent.id.as_str())
    }

    fn id(&self) -> Target {
        Target {
            session: self.space.session_id.clone(),
            block: self.block.block_id.clone(),
        }
    }

    fn is_current(&self, s: &State) -> bool {
        s.snapshot.selected.as_ref().is_some_and(|target| {
            target.session == self.space.session_id && target.block == self.block.block_id
        })
    }

    fn window(&self) -> Option<&Window> {
        let id = self.block.window_id.as_deref()?;
        self.space
            .windows
            .iter()
            .find(|window| window.window_id == id)
    }

    /// Whether you pinned this task to the top of Agents. Its state still shows on its row.
    fn pinned(&self, s: &State) -> bool {
        self.group.is_some()
            && s.command
                .preferences
                .pinned_tasks
                .iter()
                .any(|id| id == self.order_id())
    }

    fn scheduled_hold(&self) -> bool {
        self.group == Some(Group::Waiting) && self.wait.is_some_and(|wait| wait.until > 0)
    }

    fn status(&self) -> &str {
        match self.group {
            Some(Group::NeedsYou) => "blocked",
            Some(Group::Done) => "done",
            Some(Group::Working) => "working",
            Some(Group::Waiting) => "waiting",
            Some(Group::Settled) => "idle",
            None => self.block.activity(),
        }
    }

    fn status_label(&self) -> &str {
        if !self.reason.is_empty() && self.group != Some(Group::Waiting) {
            return &self.reason;
        }
        match self.group {
            Some(Group::Settled) => "Idle",
            Some(group) => group.name(),
            None => self.block.activity(),
        }
    }

    fn title(&self) -> &str {
        self.agent
            .map(|agent| agent.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| tab_name(self.block))
    }

    fn folder(&self) -> &str {
        if !self.block.cwd.is_empty() {
            &self.block.cwd
        } else {
            self.agent.map_or("", |agent| agent.cwd.as_str())
        }
    }
}

pub(crate) struct Catalog<'a> {
    spaces: Vec<(&'a Session, Vec<Tab<'a>>)>,
}

/// The heading, and section id, of the tasks pinned to the top of Agents.
const PINNED: &str = "Pinned";

struct AgentSection<'a> {
    id: &'a str,
    title: &'a str,
    tone: theme::Role,
    needs_attention: usize,
    foldable: bool,
    folded: bool,
    tabs: Vec<&'a Tab<'a>>,
}

impl<'a> Catalog<'a> {
    pub(crate) fn new(s: &'a State) -> Self {
        Self::from_sessions(s, &s.snapshot.sessions)
    }

    pub(crate) fn from_sessions(s: &'a State, sessions: &'a [Session]) -> Self {
        let key = |target: &'a Target| (target.session.as_str(), target.block.as_str());
        let agents: HashMap<_, _> = s
            .attention
            .agents
            .iter()
            .filter(|agent| agent.archived_at.is_none())
            .map(|agent| (key(&agent.target), agent))
            .collect();
        let parked: HashSet<_> = s.review.parked_review_terminals().map(key).collect();
        let selected = s.snapshot.selected.as_ref().map(key);
        let waits: HashMap<_, _> = s
            .attention
            .waits
            .iter()
            .map(|wait| (key(&wait.target), wait))
            .collect();
        let review_launches: HashMap<_, _> = s
            .attention
            .review_launches
            .iter()
            .map(|launch| (key(&launch.target), launch))
            .collect();
        let mut questions = HashMap::<_, Questions>::new();
        for question in &s.attention.questions {
            questions
                .entry(key(&question.target))
                .or_default()
                .add(question);
        }
        let mut pulls = HashMap::<_, LinkedPulls>::new();
        if !s.attention.review_links.is_empty() {
            let feed = s.review.feed();
            let states: HashMap<_, _> = feed
                .linked_pulls
                .iter()
                .chain(&feed.pulls)
                .map(|pull| (pull.key.as_str(), pull))
                .collect();
            for link in &s.attention.review_links {
                let summary = pulls.entry(link.agent.as_str()).or_default();
                let state = states.get(link.key.as_str()).copied();
                let open = s
                    .command
                    .inspector
                    .pulls
                    .known_open(&link.key)
                    .unwrap_or(state.is_some());
                summary.add(&link.key, state, open);
            }
        }
        let mut spaces = Vec::new();
        for space in sessions {
            let mut tabs = Vec::new();
            for block in space.blocks.iter().filter(|block| block.terminal()) {
                let key = (space.session_id.as_str(), block.block_id.as_str());
                if Some(key) != selected && parked.contains(&key) {
                    continue;
                }
                let agent = agents.get(&key).copied();
                let pending_review = review_launches.get(&key);
                let review_pr = agent
                    .and_then(|agent| agent.review_pr.as_deref())
                    .or_else(|| pending_review.map(|launch| launch.key.as_str()));
                let wait = waits.get(&key).copied();
                let pulls = agent
                    .and_then(|agent| pulls.get(agent.id.as_str()).copied())
                    .unwrap_or_default();
                let questions = questions.get(&key).copied().unwrap_or_default();
                let provider = agent
                    .map(|agent| agent.provider)
                    .or_else(|| pending_review.map(|launch| launch.provider))
                    .or_else(|| reported_provider(block));
                let activity = task_activity(block, agent);
                let phase = agent.map_or(hq::AgentPhase::Idle, |agent| agent.phase);
                let background = agent.and_then(|agent| agent.background_phase);
                let background_work = background_work(block, agent);
                let watching = match background_work {
                    Some(Background::Shells { title }) => Some(title),
                    _ => None,
                };
                let (group, reason) = if let Some(question) = questions.oldest {
                    let reason = if question.kind == "approval" {
                        "Approval requested"
                    } else {
                        "Open question"
                    };
                    (Some(Group::NeedsYou), reason)
                } else if background == Some(hq::BackgroundPhase::Blocked) {
                    (Some(Group::NeedsYou), "Claude needs input")
                } else if matches!(activity, "error" | "blocked") {
                    let reason = if activity == "error" {
                        "Error reported"
                    } else {
                        block
                            .statuses
                            .iter()
                            .find(|status| status.state == "blocked" && !resolved(status, agent))
                            .map_or("Input requested", |status| waiting_label(&status.kind))
                    };
                    (Some(Group::NeedsYou), reason)
                } else if agent.is_some_and(|agent| agent.starting) || pending_review.is_some() {
                    (Some(Group::Working), "Starting")
                } else if background == Some(hq::BackgroundPhase::Working) {
                    (Some(Group::Working), "Working in background")
                } else if background != Some(hq::BackgroundPhase::Idle)
                    && watching.is_none()
                    && (phase == hq::AgentPhase::Working
                        || (activity == "working"
                            && !block
                                .statuses
                                .iter()
                                .any(|status| status.state == "working" && status.kind == "shell")))
                {
                    (Some(Group::Working), "")
                } else if wait.is_some_and(|wait| wait.ready) {
                    // A wait that came due says to return to the task. Once someone has and the
                    // agent works again, that work is what the row shows (above); the note
                    // comes back if the turn ends with the wait still set.
                    (Some(Group::Done), READY)
                } else if let Some(wait) = wait {
                    let reason = if wait.watch_error.is_some() {
                        "PR check unavailable"
                    } else if restates_marks(wait, &pulls) {
                        ""
                    } else {
                        wait.note.as_str()
                    };
                    (Some(Group::Waiting), reason)
                } else if let Some(watch) = watching {
                    (Some(Group::Waiting), watch)
                } else if background == Some(hq::BackgroundPhase::Idle) {
                    (Some(Group::Waiting), "Background idle")
                } else if phase == hq::AgentPhase::Done {
                    (Some(Group::Done), "New reply")
                } else {
                    // Rex keeps a terminal "done" after its reply has been read. HQ
                    // knows whether it has: a tracked agent is Done only while its
                    // phase says the reply is unread (above). Once read, it waits on
                    // its open pull requests or settles, as in Herdr.
                    match activity {
                        "done" if agent.is_none() => (Some(Group::Done), ""),
                        "working" => (Some(Group::Working), ""),
                        // Waiting on its open pull requests: their marks on the row say how
                        // they stand, so there is no line under the title, as in Herdr.
                        _ if pulls.open_count > 0 => (Some(Group::Waiting), ""),
                        _ if agent.is_some() || provider.is_some() => (Some(Group::Settled), ""),
                        _ => (None, ""),
                    }
                };
                // A finished wait keeps saying what it was for.
                let reason = match wait {
                    Some(wait) if reason == READY => ready_reason(s, agent, wait),
                    _ => Cow::Borrowed(reason),
                };
                tabs.push(Tab {
                    space,
                    block,
                    agent,
                    provider,
                    group,
                    reason,
                    wait,
                    background: background_work,
                    questions,
                    review_pr,
                    pulls,
                });
            }
            if !tabs.is_empty() || space.blocks.is_empty() {
                spaces.push((space, tabs));
            }
        }
        Self { spaces }
    }

    fn all(&self) -> impl Iterator<Item = &Tab<'_>> {
        self.spaces.iter().flat_map(|(_, tabs)| tabs)
    }

    fn tab_for_target(&self, target: &Target) -> Option<&Tab<'_>> {
        self.spaces
            .iter()
            .find(|(space, _)| space.session_id == target.session)?
            .1
            .iter()
            .find(|tab| tab.block.block_id == target.block)
    }

    pub(crate) fn agent_badges(&self, s: &State) -> HashMap<Target, AgentBadge> {
        let mut badges = self
            .all()
            .filter_map(|tab| {
                tab.group.map(|group| {
                    (
                        tab.id(),
                        AgentBadge {
                            group,
                            shortcut: None,
                        },
                    )
                })
            })
            .collect::<HashMap<_, _>>();
        for (index, tab) in navigation::agents(s, self).take(9).enumerate() {
            if let Some(badge) = badges.get_mut(&tab.id()) {
                badge.shortcut = Some(index + 1);
            }
        }
        badges
    }

    fn agent_sections(&self, s: &State) -> Vec<AgentSection<'_>> {
        let prefs = &s.command.preferences;
        let ranks: HashMap<_, _> = prefs
            .task_order
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index + 1))
            .collect();
        let rank = |tab: &Tab<'_>| ranks.get(tab.order_id()).copied().unwrap_or_default();
        let needing = |tabs: &[&Tab<'_>]| {
            tabs.iter()
                .filter(|tab| tab.group == Some(Group::NeedsYou))
                .count()
        };
        if prefs.by_space {
            self.spaces
                .iter()
                .filter_map(|(space, tabs)| {
                    let mut tabs: Vec<_> = tabs.iter().filter(|tab| tab.group.is_some()).collect();
                    if tabs.is_empty() {
                        return None;
                    }
                    // A space lists its pinned tasks first, each in its own state.
                    tabs.sort_by_key(|tab| (!tab.pinned(s), rank(tab)));
                    Some(AgentSection {
                        id: &space.session_id,
                        title: &space.label,
                        tone: theme::MUTED,
                        needs_attention: needing(&tabs),
                        foldable: false,
                        folded: false,
                        tabs,
                    })
                })
                .collect()
        } else {
            // Pinned comes first and holds its tasks whatever their state, in your order;
            // each row's mark and line still say what its task is doing.
            let mut pinned: Vec<_> = self.all().filter(|tab| tab.pinned(s)).collect();
            pinned.sort_by_key(|tab| rank(tab));
            let pinned = (!pinned.is_empty()).then(|| AgentSection {
                id: PINNED,
                title: PINNED,
                tone: theme::TEXT,
                needs_attention: needing(&pinned),
                foldable: false,
                folded: false,
                tabs: pinned,
            });
            pinned
                .into_iter()
                .chain(Group::ALL.into_iter().filter_map(|group| {
                    let mut tabs: Vec<_> = self
                        .all()
                        .filter(|tab| tab.group == Some(group) && !tab.pinned(s))
                        .collect();
                    if tabs.is_empty() {
                        return None;
                    }
                    tabs.sort_by_key(|tab| {
                        (
                            if group == Group::Waiting {
                                tab.wait.map_or(0, |wait| wait.until)
                            } else {
                                0
                            },
                            rank(tab),
                        )
                    });
                    let foldable = group == Group::Settled;
                    Some(AgentSection {
                        id: group.name(),
                        title: group.name(),
                        tone: group.tone(),
                        needs_attention: 0,
                        foldable,
                        folded: foldable && prefs.fold_settled,
                        tabs,
                    })
                }))
                .collect()
        }
    }

    fn space_target(&self, s: &State, space: &Session, tabs: &[Tab<'_>]) -> Option<Target> {
        let last_tab = s.command.last_tab.get(&space.session_id);
        let preferred = tabs.iter().find(|tab| tab.is_current(s)).or_else(|| {
            tabs.iter()
                .find(|tab| Some(&tab.block.block_id) == last_tab)
        });
        let visible = |tab: &&Tab<'_>| {
            tab.window()
                .is_none_or(|window| !window.minimized(&tab.block.block_id))
        };
        preferred
            .filter(visible)
            .or_else(|| {
                let window = preferred?.window()?;
                let members = tabs
                    .iter()
                    .filter(|tab| tab.block.window_id.as_ref() == Some(&window.window_id));
                tabs::preferred_visible_pane(s, window, members)
            })
            .or_else(|| tabs.iter().find(visible))
            .or(preferred)
            .or_else(|| tabs.first())
            .map(Tab::id)
    }
}

pub(crate) fn tab_name(block: &Block) -> &str {
    let name = if block.label.is_empty() || block.label == "shell" {
        block.display_name()
    } else {
        &block.label
    };
    if name.is_empty() { "Terminal" } else { name }
}

fn reported_provider(block: &Block) -> Option<Provider> {
    block
        .statuses
        .iter()
        .find_map(|report| match report.application() {
            "claude" | "claude-code" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
            _ => None,
        })
}

/// What keeps a Claude task working after its own turn ended (HQ heard its Stop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Background<'a> {
    /// Background agents it started (subagents, or workflows that run them) are still
    /// running: work, but not the main agent's. `title` is the first one's task, and
    /// `workflows` says whether every one of them is a workflow.
    Agents {
        count: usize,
        workflows: bool,
        title: &'a str,
    },
    /// Only background shells are running, such as one following a PR: watching, not work.
    Shells { title: &'a str },
}

/// What a background task ID says Claude Code delegated, as it reports them: a subagent is
/// `a` and 16 hex digits, and a workflow, which runs subagents of its own, is `w` and 8
/// lowercase letters or digits (`wkx62ztyj`). Its shells are `b` and 8 (`bkwhlfvgg`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Delegated {
    Subagent,
    Workflow,
}

fn delegated_task(id: &str) -> Option<Delegated> {
    let (prefix, rest) = id.split_at_checked(1)?;
    match prefix {
        "a" if rest.len() == 16 && rest.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            Some(Delegated::Subagent)
        }
        "w" if rest.len() == 8
            && rest
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()) =>
        {
            Some(Delegated::Workflow)
        }
        _ => None,
    }
}

/// What runs in the background of a Claude task whose turn is over but which Claude still
/// reports working. None while the turn runs, and for anything Claude doesn't say is a
/// background agent or shell.
fn background_work<'a>(block: &'a Block, agent: Option<&hq::Agent>) -> Option<Background<'a>> {
    let agent = agent?;
    if agent.provider != Provider::Claude
        || agent.phase == hq::AgentPhase::Working
        || agent.starting
        || agent.background_phase.is_some()
    {
        return None;
    }
    let working: Vec<_> = block
        .statuses
        .iter()
        .filter(|status| status.state == "working" && status.application().starts_with("claude"))
        .collect();
    let (tasks, reasons): (Vec<&ProgramStatus>, Vec<&ProgramStatus>) =
        working.iter().partition(|status| !status.id.is_empty());
    let agents: Vec<(&ProgramStatus, Delegated)> = tasks
        .iter()
        .filter_map(|status| Some((*status, delegated_task(&status.id)?)))
        .collect();
    if let Some((first, _)) = agents.first() {
        return Some(Background::Agents {
            count: agents.len(),
            workflows: agents.iter().all(|(_, kind)| *kind == Delegated::Workflow),
            title: first.title.as_str(),
        });
    }
    let says = |word: &str| {
        reasons
            .iter()
            .any(|status| status.msg.to_ascii_lowercase().contains(word))
    };
    // Prefer explicit kinds. Legacy reporters only supplied a message.
    let kind = working.iter().find_map(|s| match s.kind.as_str() {
        "agent" | "shell" => Some(s.kind.as_str()),
        _ => None,
    });
    if kind == Some("agent")
        || (kind.is_none() && (says("agent") || (tasks.is_empty() && !says("shell"))))
    {
        return None;
    }
    let title = tasks
        .iter()
        .find(|status| !status.title.is_empty())
        .map(|status| status.title.as_str())
        .or_else(|| {
            reasons
                .iter()
                .find(|status| !status.msg.is_empty())
                .map(|status| status.msg.as_str())
        })
        .unwrap_or("Background shell");
    Some(Background::Shells { title })
}

fn task_activity<'a>(block: &'a Block, agent: Option<&hq::Agent>) -> &'a str {
    // HQ can close a request before Rex refreshes the catalog.
    block.activity_matching(|status| !agent.is_some_and(|agent| closed_request_report(status, agent)))
}

pub(crate) fn waiting_label(kind: &str) -> &'static str {
    match kind {
        "permission" | "approval" => "Approval requested",
        "question" => "Open question",
        "auth" | "login" => "Sign-in requested",
        _ => "Input requested",
    }
}

pub(crate) fn resolved(status: &ProgramStatus, agent: Option<&hq::Agent>) -> bool {
    agent.is_some_and(|agent| closed_request_report(status, agent))
}

fn closed_request_report(status: &ProgramStatus, agent: &hq::Agent) -> bool {
    if status.state != "blocked" {
        return false;
    }
    let kind = match (agent.provider, status.application(), status.kind.as_str()) {
        (Provider::Codex, "codex", "permission") => "approval",
        (Provider::Claude, "claude" | "claude-code", "question") => "question",
        _ => return false,
    };
    let Some(reported) = status
        .updated_at
        .as_deref()
        .and_then(|value| {
            time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
                .ok()
                .and_then(|at| u64::try_from(at.unix_timestamp()).ok())
        })
    else {
        return false;
    };
    agent.closed_requests.iter().any(|request| {
        request.kind == kind
            && reported <= request.resolved
            && (kind == "approval"
                || status.msg.strip_prefix("answer: ").is_some_and(|message| {
                    message == request.body
                        || message.rsplit_once(" (").is_some_and(|(question, options)| {
                            question == request.body && options.ends_with(')')
                        })
                }))
    })
}

pub(crate) fn vertical_rule() -> El {
    el().w(1.0).h_full().fill(color(crate::theme::BORDER))
}

pub(crate) fn panel_button(s: &State, pane: pane_sizes::Pane, caption: bool) -> El {
    use pane_sizes::Pane;
    let (key, name, shown) = match pane {
        Pane::Sidebar => (
            "toggle-sidebar",
            "Spaces and Agents",
            s.command.sidebar_visible(),
        ),
        Pane::Inspector => ("toggle-inspector", "inspector", s.command.inspector()),
    };
    let title = if pane == Pane::Sidebar { "Sessions" } else { "Details" };
    let name = if caption { title } else { name };
    let label = format!("{} {name}", if shown { "Hide" } else { "Show" });
    let button = chrome_button(key, if caption { title } else { "" }, false, move |s, tx| {
        pane_sizes::toggle(s, pane, tx);
    })
    .press_on_return()
    .label(&label)
    .help(label)
    .expanded(shown);
    if caption {
        button.gap(6.0).px(7.0).child(panel_glyph(pane == Pane::Sidebar, shown))
    } else {
        panel_icon(button, pane == Pane::Sidebar, shown)
    }
}

pub(crate) fn panel_icon(button: El, left: bool, shown: bool) -> El {
    button.w(30.0).px(4.0).child(panel_glyph(left, shown))
}

fn panel_glyph(left: bool, shown: bool) -> El {
    let rail = if left { 5.5 } else { 10.5 };
    let tone = color(if shown { theme::TEXT } else { theme::MUTED });
    let frame = [
        [1.5, 2.5],
        [14.5, 2.5],
        [14.5, 12.5],
        [1.5, 12.5],
        [1.5, 2.5],
    ];
    let icon = frame
        .windows(2)
        .fold(rune::Shape::new(), |shape, pair| {
            shape.line(pair[0], pair[1], 1.1, rune::LineCap::Round, tone)
        })
        .line([rail, 2.5], [rail, 12.5], 1.1, rune::LineCap::Round, tone);
    rune::canvas(icon).size(16.0, 15.0)
}

use sidebar::pt;

pub(in crate::command_ui) fn group_text(
    title: &str,
    count: Option<usize>,
    tone: theme::Role,
) -> El {
    row()
        .h(sidebar::GROUP_ROW)
        .w_full()
        .px(8.0)
        .gap(9.0)
        .items_center()
        .child(
            text(title)
                .font(font(pt(11.0), 500.0))
                .color(color(tone))
                .min_w(0.0)
                .shrink()
                .truncate()
                .help_when_truncated(title),
        )
        .children(count.map(|count| {
            text(count.to_string())
                .font(font(pt(10.0), 500.0))
                .color(color(theme::MUTED))
        }))
}

pub(crate) fn sidebar(
    s: &State,
    catalog: &Catalog<'_>,
    online: bool,
    width: f32,
    touch: bool,
) -> El {
    if let Some(rail) = sidebar::compact(s, catalog, width, touch) {
        return rail;
    }
    let header_height = sidebar::touch_target(touch, sidebar::HEADER);
    let space_height = sidebar::touch_target(touch, sidebar::SPACE_ROW);
    let fold_width = sidebar::touch_target(touch, 22.0);
    // Preserve the familiar live row density while giving the drawer's
    // launch and resume actions full touch targets.
    let touch_actions = touch || s.compact_layout;
    let mut spaces = col().w_full().gap(2.0);
    let mut space_rows = 0;
    let mut shell_rows = 0;
    let spaces_collapsed = s.command.preferences.spaces_collapsed;
    for (space, tabs) in catalog.spaces.iter().filter(|_| !spaces_collapsed) {
        let plain = tabs::plain_tabs(s, space, tabs);
        let folded = s
            .command
            .preferences
            .folded_spaces
            .contains(&space.session_id);
        let current = tabs.iter().any(|tab| tab.is_current(s))
            && (folded || !plain.iter().any(|tab| tab.target.is_current(s)));
        space_rows += 1;
        let mut heading = row()
            .key(format!("space/{}", space.session_id))
            .help(&space.label)
            .h(space_height)
            .w_full()
            .min_w(0.0)
            .gap(2.0)
            .items_center();
        if !plain.is_empty() {
            let id = space.session_id.clone();
            let fold = if folded { "Expand" } else { "Collapse" };
            heading = heading.child(
                row()
                    .key(format!("fold-space/{id}"))
                    .role("button")
                    .label(format!("{fold} {}", space.label))
                    .expanded(!folded)
                    .focusable(true)
                    .press_on_return()
                    .w(fold_width)
                    .h(space_height)
                    .center()
                    .child(label(if folded { "▸" } else { "▾" }))
                    .on_press_tx(crate::journal::press(
                        "fold-space",
                        move |s: &mut State, _| {
                            sidebar::set_space_folded(s, &id, !folded);
                        },
                    )),
            );
        } else {
            heading = heading.child(el().w(22.0));
        }
        let mut space_row = row()
            .h_full()
            .px(6.0)
            .grow(1.0)
            .min_w(0.0)
            .gap(9.0)
            .radius(5.0)
            .items_center()
            .fill(color(if current {
                crate::theme::SELECTED
            } else {
                crate::theme::PANEL
            }))
            .child(sidebar::space_avatar(&space.label))
            .child(
                text(&space.label)
                    .color(color(if current { theme::TEXT } else { theme::PROSE }))
                    .font(font(pt(12.0), if current { 500.0 } else { 400.0 }))
                    .truncate()
                    .grow(1.0),
            );
        if tabs.iter().any(|tab| tab.group == Some(Group::NeedsYou)) {
            space_row = space_row.child(dot("blocked"));
        } else if tabs.iter().any(|tab| tab.group == Some(Group::Done)) {
            space_row = space_row.child(dot("done"));
        }
        if folded {
            space_row = space_row.child(label(plain.len().to_string()));
        }
        if let Some(target) = catalog.space_target(s, space, tabs) {
            let server = crate::servers::label(s, &target);
            space_row = space_row.children(server.map(|name| task_row::server_badge(name, false)));
            heading = heading
                .role("button")
                .label(task_row::with_server(&space.label, server))
                .focusable(true)
                .on_press_tx(crate::journal::press(
                    "space-row",
                    move |s: &mut State, tx| s.open_terminal(&target, tx),
                ));
            heading = sidebar::bind_space(heading, s, &space.session_id);
        }
        spaces = spaces.child(heading.child(space_row));
        if !folded {
            for tab in plain {
                shell_rows += 1;
                let element = task_row::view(s, tab.target, None, None, tab.title, false, touch)
                    .key(format!("block/{}", tab.anchor));
                spaces = spaces.child(tab.sidebar_actions(element, s, space));
            }
        }
    }

    let mut agents = col().w_full().gap(order::ROW_GAP);
    let agents_collapsed = s.command.preferences.agents_collapsed;
    let mut ordinal = 0;
    let sections = catalog.agent_sections(s);
    let group_rows = sections.len();
    let task_count: usize = sections.iter().map(|section| section.tabs.len()).sum();
    let show_agents = sidebar::show_agents(s, group_rows);
    for (group, section) in sections.into_iter().filter(|_| !agents_collapsed).enumerate() {
        let heading = if section.foldable {
            let title = if section.folded {
                "▸ Settled"
            } else {
                "▾ Settled"
            };
            group_text(title, Some(section.tabs.len()), section.tone)
                .key(sidebar::SETTLED)
                .h(sidebar::touch_target(touch, sidebar::GROUP_ROW))
                .role("button")
                .expanded(!section.folded)
                .label(if section.folded {
                    "Expand Settled"
                } else {
                    "Collapse Settled"
                })
                .focusable(true)
                .on_press_tx(crate::journal::press(
                    "sidebar-settled",
                    sidebar::toggle_settled,
                ))
        } else {
            let total = section.tabs.len();
            let needs = section.needs_attention;
            group_text(
                section.title,
                (total != needs).then_some(total),
                section.tone,
            )
            .key(format!("agent-group/{}", section.id))
            .children((needs > 0).then(|| {
                let verb = if needs == 1 { "needs" } else { "need" };
                text(format!("{needs} {verb} you"))
                    .font(font(pt(10.0), 500.0))
                    .color(color(Group::NeedsYou.tone()))
            }))
        };
        if group > 0 {
            agents = agents.child(
                el().key(format!("agent-group-gap/{}", section.id))
                    .h(order::GROUP_GAP),
            );
        }
        agents = agents.child(heading);
        if !section.folded {
            agents = task_rows(s, agents, section.tabs, &mut ordinal, touch);
        }
    }

    let space_heading = row()
        .h(header_height)
        .pl(9.0)
        .pr(14.0)
        .fill(color(theme::CHROME))
        .items_center()
        .child(sidebar::spaces_disclosure(s, catalog.spaces.len(), false, touch))
        .child(el().grow(1.0))
        .children((online || show_agents).then(|| sidebar::options_button(s, touch)));
    let spaces_pane = col()
        .key("command-spaces-pane")
        .w_full()
        .min_h(header_height)
        .shrink();
    let spaces_pane = if spaces_collapsed {
        spaces_pane.h(header_height)
    } else if show_agents {
        spaces_pane.h(sidebar::spaces_height(
            s,
            space_rows,
            shell_rows,
            group_rows,
            ordinal,
            sidebar::wanted_archive_height(s, width, touch_actions),
            touch,
        ))
    } else {
        spaces_pane.grow(1.0)
    };
    let spaces = spaces_pane
        .child(space_heading)
        .children((!spaces_collapsed).then(|| {
            sidebar::scroll(
                sidebar::SPACES,
                if catalog.spaces.is_empty() {
                    let caption = match s.snapshot.connection {
                        collie::worker::Connection::Offline(_) => "Spaces unavailable",
                        collie::worker::Connection::Connecting => "Loading spaces…",
                        collie::worker::Connection::Online(_)
                            if s.snapshot.catalog_error.is_some() =>
                        {
                            "Space list delayed"
                        }
                        collie::worker::Connection::Online(_) if !s.snapshot.catalog_loaded => {
                            "Loading spaces…"
                        }
                        collie::worker::Connection::Online(_) => "No spaces yet",
                    };
                    row().px(5.0).child(label(caption))
                } else {
                    sidebar::window_rows(
                        spaces,
                        "command-space-rows",
                        space_rows + shell_rows,
                        space_height,
                    )
                },
            )
        }));
    let heading = row()
        .h(header_height)
        .pl(9.0)
        .pr(14.0)
        .fill(color(theme::CHROME))
        .items_center()
        .child(sidebar::agents_disclosure(s, task_count, false, touch));
    let agents_pane = col()
        .key("command-agents-pane")
        .w_full()
        .child(heading);
    let agents = if agents_collapsed {
        agents_pane.h(header_height)
    } else {
        agents_pane.grow(1.0).min_h(sidebar::MIN_AGENT_PANE_HEIGHT).child(sidebar::scroll(
            sidebar::AGENTS,
            sidebar::with_archive(
                s,
                width,
                touch_actions,
                sidebar::window_rows(
                    agents,
                    "command-agent-rows",
                    group_rows + ordinal,
                    sidebar::touch_target(touch, order::ROW_HEIGHT),
                ),
            ),
        ))
    };

    let central_creation =
        crate::terminal::shows_empty_workspace_action(s) && s.snapshot.sessions.len() != 1;
    let actions = {
        let actions = row()
            .key("command-sidebar-actions")
            .h(sidebar::touch_target(touch_actions, sidebar::FOOTER))
            .px(10.0)
            .gap(6.0)
            .items_center();
        [
            divider().key("command-sidebar-actions-divider"),
            actions.children((!central_creation).then(|| if online {
                sidebar::new_control(s, touch_actions)
            } else if crate::servers::multiple(s) || !crate::connection_ui::active_enabled(s) {
                crate::ui::chrome_button("sidebar-servers", "Servers", false, crate::connection_ui::open)
                    .label("Servers")
                    .h(sidebar::touch_target(touch_actions, 32.))
            } else {
                label("Waiting for Rex").truncate().min_w(0.)
            })).child(el().grow(1.)).child(crate::ui::chrome_button("sidebar-settings","Settings",false,shortcuts::open_settings)
                 .h(sidebar::touch_target(touch_actions,28.)).px(5.)),
        ]
    };
    let sidebar = col()
        .key("command-sidebar")
        .w(width)
        .h_full()
        .min_h(0.0)
        .fill(color(crate::theme::PANEL))
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
        .on_layout_tx(sidebar::layout)
        .on_key(sidebar::key)
        .child(spaces)
        .children(
            show_agents
                .then(|| [divider().key("command-agents-divider"), agents])
                .into_iter()
                .flatten(),
        )
        .children(((spaces_collapsed && !show_agents) || (show_agents && agents_collapsed))
            .then(|| el().grow(1.0)))
        .children(actions);
    if !s.compact_layout {
        return sidebar;
    }
    // The keyboard belongs to the modal. Keep the obscured drawer's
    // existing viewport so its scroll position survives dismissal.
    let covered = s.launch.open || s.command.repositories.dialog.is_some();
    let min_height = if covered { s.command.sidebar_height } else { 0.0 };
    col().w_full().h_full().min_h(0.0).child(sidebar.min_h(min_height))
}

fn task_rows(
    s: &State,
    mut section: El,
    tabs: Vec<&Tab<'_>>,
    ordinal: &mut usize,
    touch: bool,
) -> El {
    // The status view keeps timed waits in deadline order after manually ordered holds.
    let peers = order::Peers::new(s, &tabs);
    for tab in tabs {
        *ordinal += 1;
        let shortcut = (*ordinal <= 9).then_some(*ordinal);
        let inline_pulls = if tab.is_current(s) {
            pulls::sidebar_rows(s, &tab.id())
        } else {
            None
        };
        let row = task_row::view(
            s,
            tab,
            peers.of(s, tab),
            shortcut,
            tab.title(),
            inline_pulls.is_some(),
            touch,
        );
        // The selected agent and the pull requests listed under it are one highlighted
        // block, so moving into one of its pull requests stays inside the task.
        section = section.child(match inline_pulls {
            Some(pulls) => col()
                .key(format!("task-group/{}", tab.block.block_id))
                .w_full()
                .gap(order::ROW_GAP)
                .pb(3.0)
                .radius(5.0)
                .fill(color(theme::SELECTED))
                .child(row)
                .child(pulls),
            None => row,
        });
    }
    section
}

fn restoring_catalog(s: &State) -> bool {
    !s.snapshot.catalog_loaded
        && s.snapshot.selected.is_some()
        && s.snapshot.catalog_error.is_none()
        && matches!(s.snapshot.connection, collie::worker::Connection::Online(_))
}

fn terminal_identity<'a>(tab: Option<&'a Tab<'_>>) -> &'a str {
    match tab.map(|tab| (tab.provider, tab.title())) {
        None => "Terminal",
        Some((None, "shell")) => "Shell",
        Some((_, title)) => title,
    }
}

fn terminal_status_mark(tab: &Tab<'_>) -> Option<El> {
    let group = tab.group?;
    Some(task_row::status_mark(tab, color(group.tone()), 10.0, el())
        .key("terminal-task-status")
        .w(12.0)
        .a11y_hidden())
}

fn terminal_server(s: &State) -> Option<&str> {
    if !crate::servers::multiple(s) {
        return None;
    }
    crate::servers::name(s, &crate::servers::active(s))
}

pub(crate) fn terminal_context(s: &State, catalog: &Catalog<'_>) -> El {
    let mut details = row().grow(1.0).min_w(0.0).gap(8.0).items_center();
    let server = terminal_server(s).map(|name| task_row::server_badge(name, false).key("terminal-server"));
    let Some(tab) = catalog.all().find(|tab| tab.is_current(s)) else {
        return details.child(label("Terminal").key("terminal-task-title")).children(server);
    };
    let directory = tab.folder();
    let folder = Path::new(directory)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(directory);
    let title = terminal_identity(Some(tab));
    details = details.children(terminal_status_mark(tab)).child(
        text(title)
            .key("terminal-task-title")
            .shrink()
            .font(font(12.0, 620.0))
            .color(color(theme::TEXT))
            .truncate()
            .help_when_truncated(title),
    ).children(server);
    if let Some(provider) = tab.provider {
        if !crate::ui::title_names_provider(title, provider.name()) {
            details = details.child(
                text(provider.name())
                    .font(font(10.0, 550.0))
                    .color(color(theme::MUTED)),
            );
        }
        if terminal_tools::compact_identity(s) {
            return details;
        }
    }
    let (location, full) = if directory.is_empty() {
        (tab.space.label.as_str(), tab.space.label.as_str())
    } else {
        (folder, directory)
    };
    details.child(
        text(location)
            .key("terminal-location")
            .max_w(124.0)
            .min_w(0.0)
            .font(font(10.5, 450.0).mono())
            .color(color(theme::MUTED))
            .truncate_head()
            .help(full),
    )
}

pub(crate) fn finder_button() -> El {
    chrome_button("show-finder", "", false, finder::toggle)
        .press_on_return()
        .label("Find tasks or terminals")
        .help("Find tasks or terminals")
        .shortcut_hint(format!("{}K", navigation::PRIMARY))
        .w(30.0)
        .px(4.0)
        .child(crate::ui::search_icon())
}

/// The folded title carries the destination even when a retry or shared-size
/// warning takes over the quieter second line.
pub(crate) fn terminal_switcher(s: &State, catalog: &Catalog<'_>, retry: bool) -> El {
    let tab = catalog.all().find(|tab| tab.is_current(s));
    let title = terminal_identity(tab);
    let server = terminal_server(s);
    let group = tab.and_then(|tab| tab.group);
    let space = tab.map_or("", |tab| tab.space.label.as_str());
    let state = group.map_or("", Group::name);
    let shared = terminal_tools::shared_size(s);
    let notice = crate::ui::sheet_notice(s);
    let subtitle = match (notice, retry, shared.as_deref()) {
        (Some(message), _, _) => row().w_full().items_center()
            .scroll_x().scroll_edge_fade(10.0)
            // Let the scroll view claim a swipe before a tap reaches Finder.
            .child(text(message).key("collie-notice").role("status")
                .on_background_press_tx(finder::toggle).preserve_focus_on_press(true)
                .font(crate::ui::type_scale::metadata()).color(color(theme::WORKING))
                .help(message)),
        (_, true, _) => crate::ui::terminal_retry_status(true),
        (_, _, Some(size)) => label(format!("Shared {size}")).truncate(),
        _ if tab.is_none() && server.is_some() => label(server.unwrap_or_default())
            .key("terminal-server").truncate().min_w(0.),
        _ => row().w_full().gap(5.0).items_center()
            .children(tab.and_then(terminal_status_mark))
            .child(text(if group.is_some() { format!("{state} · {space}") } else { space.to_owned() })
                .font(crate::ui::type_scale::metadata()).color(color(theme::MUTED)).truncate().min_w(0.0).grow(1.0))
            .children(server.map(|name| task_row::server_badge(name, true).key("terminal-server"))),
    };
    let shared = shared.map(|size| format!("Shared terminal size {size}"));
    let retry = retry.then_some(crate::terminal::composer::RETRY_HELP);
    let label = [title, server.unwrap_or_default(), state, space, notice.unwrap_or_default(), retry.unwrap_or_default(),
        shared.as_deref().unwrap_or_default(), "Switch tasks or terminals"]
        .into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(". ");
    chrome_button("show-finder", "", false, finder::toggle)
        .label(label)
        .help("Find tasks or terminals")
        .press_on_return()
        .preserve_focus_on_press(true)
        .grow(1.0)
        .min_w(0.0)
        .h(44.0)
        .px(2.0)
        .justify_start()
        .clip_rounded(0.0)
        .child(col().grow(1.0).min_w(0.0)
            .child(row().key("workspace-title").w_full().h(18.0).items_center().gap(4.0)
                .child(text(title).key("terminal-task-title").font(crate::ui::type_scale::title())
                    .color(color(theme::TEXT)).shrink().min_w(0.0).truncate().help_when_truncated(title))
                .child(text("▾").font(font(10.0, 550.0)).color(color(theme::MUTED)).a11y_hidden()))
            .child(subtitle.h(15.0)))
}

pub(crate) fn finder_view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    finder::view(s, bounds, touch)
}

pub(crate) fn showing_shell_workspace(s: &State) -> bool {
    !s.epic.open && !s.review.open && !workspace_overlay_open(s)
}

pub(crate) fn workspace_overlay_open(s: &State) -> bool {
    s.show_notifications || workspace_dialog_open(s)
}

pub(crate) fn workspace_dialog_open(s: &State) -> bool {
    s.connection_details.open
        || s.launch.open
        || s.command.palette.is_some()
        || s.command.shortcuts.is_some()
        || s.command.rename.is_some()
        || s.command.finder.is_some()
        || s.command.repositories.dialog.is_some()
        || s.wait_target.is_some()
        || s.confirm_close.is_some()
        || s.retry_send.is_some()
        || s.task_cleanup.is_some()
        || s.rex_details.is_some()
        || s.archive_retention.is_some()
        || s.usage.is_some()
        || pulls::link_editor::editing(s)
        || inspector::links::editing(s)
        || crate::review_ui::drafts::library_open(s)
        || crate::review_ui::drafts::commenting_over_report(s)
}

pub(crate) fn showing_sidebar_archive_ages(s: &State) -> bool {
    sidebar::showing_archive_ages(s)
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.connection_details.open
        || crate::review_ui::drafts::open(s)
        || s.task_cleanup.is_some()
        || s.rex_details.is_some()
        || s.archive_retention.is_some()
        || s.usage.is_some()
    {
        return false;
    }
    if ui_scale::key(s, event, tx) {
        return true;
    }
    if s.wait_target.is_some() || s.confirm_close.is_some() || s.retry_send.is_some() {
        return false;
    }
    // With nothing focused, no element previews the key: the prefix starts here instead.
    if tx.focused().is_none() && leader::preview(s, event, tx) {
        return true;
    }
    let mods = event.mods;
    if s.launch.open && s.command.repositories.dialog.is_none() {
        return launch::key(s, event, tx);
    }
    if s.command.palette.is_some() {
        return palette::key(s, event, tx);
    }
    #[cfg(collie_webview)]
    if crate::local_html::key(s, event, tx) {
        return true;
    }
    if palette::key(s, event, tx) {
        return true;
    }
    if event.key == rune::Key::Tab
        && mods.ctrl
        && !(cfg!(target_os = "macos") && mods.cmd)
        && !mods.alt
        && !mods.logo
        && showing_shell_workspace(s)
    {
        if !tx.key_repeat() {
            tabs::step(s, !mods.shift, tx);
        }
        return true;
    }
    let primary_modifiers = if cfg!(target_os = "macos") {
        !mods.ctrl
    } else {
        !mods.logo
    };
    let shifted_d = mods.cmd
        && mods.shift
        && !mods.alt
        && primary_modifiers
        && (event.is_command('d') || tx.key_base() == Some('d'));
    if shifted_d && crate::review_ui::drafts::agent_shortcut(s, tx) {
        return true;
    }
    let shifted_split = cfg!(target_os = "macos") && shifted_d;
    let shifted_font = cfg!(target_os = "macos")
        && mods.cmd
        && mods.shift
        && !mods.ctrl
        && !mods.alt
        && crate::terminal::font_delta(event, tx) == Some(1);
    let bracket = navigation::bracket(event, tx);
    let shifted_tab = cfg!(target_os = "macos")
        && mods.cmd
        && mods.shift
        && !mods.ctrl
        && !mods.alt
        && bracket.is_some();
    let workspace_cycle = navigation::is_workspace_cycle(event, tx);
    let swap_pane = if cfg!(target_os = "macos") && mods.cmd && mods.alt && mods.shift && !mods.ctrl
    {
        split::Direction::from_arrow(&event.key)
    } else {
        None
    };
    let accelerator = workspace_cycle
        || swap_pane.is_some()
        || shifted_split
        || shifted_font
        || shifted_tab
        || mods.cmd
            && if cfg!(target_os = "macos") {
                !mods.ctrl && !mods.shift
            } else {
                mods.shift && !mods.logo
            };
    if !accelerator {
        return false;
    }
    if crate::review_ui::files::open(s) {
        return !mods.alt
            && event.is_command('p')
            && (tx.key_repeat() || crate::review_ui::files::toggle(s, tx));
    }
    if s.command.shortcuts.is_some() {
        return !mods.alt && shortcuts::key(s, event, tx);
    }
    if s.command.rename.is_some() {
        return false;
    }
    if s.command.repositories.dialog.is_some() {
        if !mods.alt {
            if event.is_command('p') && !tx.key_repeat() {
                repositories::toggle(s, tx);
                return true;
            }
            if event.is_command('r') && !tx.key_repeat() {
                repositories::rescan(s);
                return true;
            }
        }
        return false;
    }
    if !mods.alt && event.is_command('k') {
        if !tx.key_repeat() {
            finder::toggle(s, tx);
        }
        return true;
    }
    if s.command.finder.is_some() || pulls::link_editor::editing(s) || inspector::links::editing(s)
    {
        return false;
    }
    if workspace_cycle {
        return navigation::cycle_workspace(s, tx);
    }
    if let Some(direction) = swap_pane {
        if !showing_shell_workspace(s) {
            return false;
        }
        if !tx.key_repeat() {
            split::swap(s, direction, tx);
        }
        return true;
    }
    if shifted_split {
        return showing_shell_workspace(s) && split::create_key(s, event, tx);
    }
    if !mods.alt && showing_shell_workspace(s) && crate::terminal::font_key(s, event, tx) {
        return true;
    }
    if let Some(next) = bracket {
        if mods.alt {
            if !tx.key_repeat() {
                navigation::step_space(s, next, tx);
            }
            return true;
        }
        if (shifted_tab || !cfg!(target_os = "macos")) && showing_shell_workspace(s) {
            if !tx.key_repeat() {
                tabs::step(s, next, tx);
            }
            return true;
        }
    }
    if mods.alt {
        if (event.is_command('\\') || tx.key_base() == Some('\\'))
            && pane_sizes::can_toggle_focus(s)
        {
            if !tx.key_repeat() {
                pane_sizes::toggle_focus(s, tx);
            }
            return true;
        }
        if (event.is_command('t') || tx.key_base() == Some('t'))
            && showing_shell_workspace(s)
            && !s.snapshot.sessions.is_empty()
        {
            if !tx.key_repeat() {
                tabs::toggle_scope(s, tx);
            }
            return true;
        }
        if (event.is_command('a') || tx.key_base() == Some('a'))
            && (s.hq_worker.is_some() || s.show_notifications)
        {
            if !tx.key_repeat() {
                if s.show_notifications {
                    s.close_notifications(tx);
                } else {
                    s.open_notifications(tx);
                }
            }
            return true;
        }
        if (event.is_command('s') || tx.key_base() == Some('s'))
            && !s.today.open
            && showing_shell_workspace(s)
        {
            if !tx.key_repeat() {
                pane_sizes::toggle(s, pane_sizes::Pane::Sidebar, tx);
            }
            return true;
        }
        if (event.is_command('j') || tx.key_base() == Some('j'))
            && !s.today.open
            && showing_shell_workspace(s)
            && s.snapshot.selected.is_some()
            && !split::visible(s)
        {
            if !tx.key_repeat() {
                companion::toggle(s, tx);
            }
            return true;
        }
        return split::alternate_key(s, event, tx)
            || (showing_shell_workspace(s) && split::create_key(s, event, tx))
            || navigation::history_key(s, event, tx)
            || navigation::cycle_agent(s, event, tx)
            || navigation::agent_key(s, event, tx);
    }
    if shortcuts::key(s, event, tx) || navigation::layout_key(s, event, tx) {
        return true;
    }
    #[cfg(collie_webview)]
    if bracket == Some(false) && !workspace_overlay_open(s) && s.can_toggle_review_report() {
        if !tx.key_repeat() {
            s.toggle_review_report(tx);
        }
        return true;
    }
    if !s.show_notifications && (event.is_command('\\') || tx.key_base() == Some('\\')) {
        return tx.key_repeat() || navigation::cycle_workspace_focus(s, tx);
    }
    if event.is_command('p')
        && s.review.open
        && !tx.key_repeat()
        && crate::review_ui::files::toggle(s, tx)
    {
        return true;
    }
    if event.is_command('f') {
        if s.review.open
            && (crate::terminal::search::open_review(s, tx) || crate::review_ui::focus_find(s, tx))
        {
            return true;
        }
        if showing_shell_workspace(s) && s.snapshot.frame.is_some() {
            if !tx.key_repeat() {
                crate::terminal::search::open(s, tx);
            }
            return true;
        }
    }
    if s.epic.open || s.review.open || s.show_notifications {
        return false;
    }
    if event.is_command('t') || (!s.today.open && event.is_command('n')) {
        if !tx.key_repeat()
            && matches!(s.snapshot.connection, collie::worker::Connection::Online(_))
        {
            if event.is_command('n') {
                s.new_space();
            } else if let Some(session) = s
                .snapshot
                .selected
                .as_ref()
                .map(|target| target.session.clone())
            {
                s.new_terminal(&session);
            }
        }
        return true;
    }
    if let Some(index) = navigation::digit(event, tx) {
        if let Some(target) = tabs::numbered_target(s, index) {
            s.open_terminal(&target, tx);
        }
        return true;
    }
    if split::create_key(s, event, tx) {
        return true;
    }
    if s.today.open {
        return false;
    }
    if event.is_command('p') {
        if !tx.key_repeat() {
            repositories::toggle(s, tx);
        }
        return true;
    }
    if event.is_command('l') && s.hq_worker.is_some() {
        if !tx.key_repeat() {
            s.begin_launch(tx);
        }
        return true;
    }
    if event.is_command('i') {
        if !tx.key_repeat() {
            pane_sizes::toggle(s, pane_sizes::Pane::Inspector, tx);
        }
        return true;
    }
    if event.is_command('d') && s.snapshot.selected.is_some() {
        if !tx.key_repeat() {
            companion::toggle(s, tx);
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(phase: &str) -> hq::Agent {
        serde_json::from_value(serde_json::json!({
            "id": "a".repeat(32), "provider": "claude", "title": "Task",
            "session": "session:s", "block": "block:b", "starting": false, "phase": phase,
        }))
        .unwrap()
    }

    fn watched<'a>(block: &'a Block, agent: Option<&hq::Agent>) -> Option<&'a str> {
        match background_work(block, agent) {
            Some(Background::Shells { title }) => Some(title),
            _ => None,
        }
    }

    fn block(statuses: serde_json::Value) -> Block {
        serde_json::from_value(serde_json::json!({"block_id": "block:b", "statuses": statuses}))
            .unwrap()
    }

    #[test]
    fn structured_status_precedes_free_text() {
        let reports = block(serde_json::json!([
            {"state":"working","app":"claude-code","kind":"shell","msg":"Agent tests"}
        ]));
        assert_eq!(
            watched(&reports, Some(&claude("done"))),
            Some("Agent tests")
        );
        assert_eq!(waiting_label("permission"), "Approval requested");
        assert_eq!(waiting_label("question"), "Open question");
        assert_eq!(waiting_label("other"), "Input requested");
    }

    #[test]
    fn background_work_after_the_turn_is_agents_or_shells() {
        let shells = block(serde_json::json!([
            {"state": "working", "app": "claude-code", "msg": "1 shell still running"},
            {"state": "working", "app": "claude-code", "id": "b2a0ct3ak",
             "title": "Keep watching PR 42 for reviews or changes"},
        ]));
        assert_eq!(
            watched(&shells, Some(&claude("idle"))),
            Some("Keep watching PR 42 for reviews or changes")
        );
        assert!(watched(&shells, Some(&claude("done"))).is_some());
        // The turn still runs, so the shell is part of the work.
        assert_eq!(watched(&shells, Some(&claude("working"))), None);
        // An untracked terminal has no turn to have finished.
        assert_eq!(watched(&shells, None), None);
        let untitled = block(serde_json::json!([
            {"state": "working", "app": "claude-code", "msg": "2 shells still running"},
        ]));
        assert_eq!(
            watched(&untitled, Some(&claude("idle"))),
            Some("2 shells still running")
        );
        // Background agents are work, whatever else runs beside them.
        let agents = block(serde_json::json!([
            {"state": "working", "app": "claude-code", "msg": "1 agent still running"},
            {"state": "working", "app": "claude-code", "id": "x1", "title": "Watch CI"},
        ]));
        assert_eq!(watched(&agents, Some(&claude("idle"))), None);
        // Background agents after the turn are still work, by their task IDs.
        let delegated = block(serde_json::json!([
            {"state": "working", "app": "claude-code"},
            {"state": "working", "app": "claude-code", "id": "a0d6bfb770a7e66ae", "title": "Research ABC-1 brief"},
            {"state": "working", "app": "claude-code", "id": "ab23897f0f2274f59", "title": "Research ABC-2 brief"},
            {"state": "working", "app": "claude-code", "id": "bkwhlfvgg", "title": "Wait for the gates"},
        ]));
        assert_eq!(
            background_work(&delegated, Some(&claude("idle"))),
            Some(Background::Agents {
                count: 2,
                workflows: false,
                title: "Research ABC-1 brief"
            })
        );
        assert_eq!(background_work(&delegated, Some(&claude("working"))), None);
        // A workflow runs subagents of its own, so it is work too, not a watching shell.
        let workflow = block(serde_json::json!([
            {"state": "working", "app": "claude-code"},
            {"state": "working", "app": "claude-code", "id": "wkx62ztyj", "title": "Review PR 42"},
            {"state": "working", "app": "claude-code", "id": "bkwhlfvgg", "title": "Wait for the gates"},
        ]));
        assert_eq!(
            background_work(&workflow, Some(&claude("idle"))),
            Some(Background::Agents {
                count: 1,
                workflows: true,
                title: "Review PR 42"
            })
        );
        let both = block(serde_json::json!([
            {"state": "working", "app": "claude-code", "id": "wkx62ztyj", "title": "Review PR 42"},
            {"state": "working", "app": "claude-code", "id": "a0d6bfb770a7e66ae", "title": "Explain PR 42"},
        ]));
        assert!(matches!(
            background_work(&both, Some(&claude("idle"))),
            Some(Background::Agents {
                count: 2,
                workflows: false,
                ..
            })
        ));
        for id in ["wKX62ZTYJ", "wkx62zty", "wkx62ztyj0", "akx62ztyj"] {
            let other = block(serde_json::json!([
                {"state": "working", "app": "claude-code", "id": id, "title": "Poll CI"},
            ]));
            assert_eq!(
                watched(&other, Some(&claude("idle"))),
                Some("Poll CI"),
                "{id}"
            );
        }
        let shells_only = block(serde_json::json!([
            {"state": "working", "app": "claude-code"},
            {"state": "working", "app": "claude-code", "id": "bup83h51w", "title": "Poll CI"},
        ]));
        assert_eq!(
            watched(&shells_only, Some(&claude("idle"))),
            Some("Poll CI")
        );
        let quiet = block(serde_json::json!([{"state": "idle", "app": "claude-code"}]));
        assert_eq!(watched(&quiet, Some(&claude("idle"))), None);
    }

    #[test]
    fn a_pr_wait_in_hqs_words_leaves_its_mark_to_say_it() {
        let wait = |note: &str, default_note: bool, pr: &str| -> hq::Wait {
            serde_json::from_value(serde_json::json!({
                "session": "session:s", "block": "block:b", "note": note, "until": 0,
                "ready": false, "pr": pr, "condition": "approval", "result": null,
                "watch_error": null, "default_note": default_note,
            }))
            .unwrap()
        };
        let marked = LinkedPulls {
            open_count: 2,
            marks: [
                Some(PullMark {
                    key: "sample/alpha#7",
                    state: None,
                }),
                Some(PullMark {
                    key: "sample/alpha#9",
                    state: None,
                }),
                None,
                None,
            ],
            ..LinkedPulls::default()
        };
        assert!(restates_marks(
            &wait("Approval on #9", true, "sample/alpha#9"),
            &marked
        ));
        // The agent's own note says more than the mark, so it stays.
        assert!(!restates_marks(
            &wait("Approval from the data team", false, "sample/alpha#9"),
            &marked
        ));
        // Without a mark for that PR, the note is the only place the row names it.
        assert!(!restates_marks(
            &wait("Approval on #4", true, "sample/alpha#4"),
            &LinkedPulls::default()
        ));
        assert!(!restates_marks(
            &wait("Approval on #4", true, "sample/alpha#4"),
            &marked
        ));
        // An older HQ says nothing of whose note it is, so the note stays.
        let older: hq::Wait = serde_json::from_value(serde_json::json!({
            "session": "session:s", "block": "block:b", "note": "Approval on #9", "until": 0,
            "ready": false, "pr": "sample/alpha#9", "condition": "approval", "result": null,
            "watch_error": null,
        }))
        .unwrap();
        assert!(!restates_marks(&older, &marked));
    }

    #[test]
    fn only_known_closed_provider_requests_supersede_older_rex_reports() {
        let mut codex = claude("done");
        codex.provider = Provider::Codex;
        codex.closed_requests.push(hq::ClosedRequest {
            id: "approval".into(),
            kind: "approval".into(),
            body: "Approve Bash".into(),
            resolved: 1,
            answer: None,
        });
        let mut report: ProgramStatus = serde_json::from_value(serde_json::json!({
            "state": "blocked",
            "kind": "permission",
            "effective_app": "codex",
            "updated_at": "1970-01-01T01:00:01.123456789+01:00",
        }))
        .unwrap();
        assert!(closed_request_report(&report, &codex));
        codex.closed_requests[0].resolved = 0;
        assert!(!closed_request_report(&report, &codex));
        codex.closed_requests[0].resolved = 1;
        report.kind = "ask".into();
        assert!(!closed_request_report(&report, &codex));
        report.kind = "permission".into();
        report.updated_at = None;
        assert!(!closed_request_report(&report, &codex));

        let mut claude = claude("done");
        claude.closed_requests.push(hq::ClosedRequest {
            id: "question".into(),
            kind: "question".into(),
            body: "Keep the patch?".into(),
            resolved: 1,
            answer: None,
        });
        report.effective_app = "claude-code".into();
        report.kind = "question".into();
        report.updated_at = Some("1970-01-01T00:00:01Z".into());
        report.msg = "answer: Keep the patch? (Keep · Replace)".into();
        assert!(closed_request_report(&report, &claude));
        assert!(!closed_request_report(&report, &codex));
        report.msg = "answer: Keep the new patch? (Keep · Replace)".into();
        assert!(!closed_request_report(&report, &claude));
        report.msg = "answer: Keep the patch? (Keep · Replace)".into();
        report.updated_at = Some("1970-01-01T00:00:02Z".into());
        assert!(!closed_request_report(&report, &claude));
    }
}
