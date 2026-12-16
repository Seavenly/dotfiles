mod graph;
mod index;
#[cfg(feature = "desktop")]
pub(crate) mod proof;
mod story;

use std::{
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use collie::{
    backend::Target,
    epic::{self, Model, Status, Story, Update},
    hq::{Agent, Question},
    review::pull_url,
};
use rune::{El, Key, KeyEvent, Tx, col, el, row, text};

use crate::{
    State,
    command_ui::{Catalog, CommandView},
    pane_resize::PaneSize,
    review_ui::TodayReviewVisit,
    theme,
    ui::{
        anchored_menu, chrome_button, color,
        controls::{pane_tab, target_size},
        divider, font, label, menu_item, terminal_for, with_availability,
    },
};

const FOCUS: &str = "epic-graph";
const PANELS: &str = "epic-panels";
const STORY_SCROLL: &str = "epic-story-scroll";
const INDEX_TAB: &str = "compact-epic-index";
const GRAPH_TAB: &str = "compact-epic-graph";
const STORY_TAB: &str = "compact-epic-story";
const REFRESH: Duration = Duration::from_secs(15);
const COMMAND_REFRESH: Duration = Duration::from_secs(60);
const FEEDBACK_TIME: Duration = Duration::from_secs(4);

enum Origin {
    Command(Option<Target>),
    Today,
    Review(Option<Box<TodayReviewVisit>>),
}

impl Default for Origin {
    fn default() -> Self {
        Self::Command(None)
    }
}

pub(super) struct StoryReview {
    epic: String,
    story: String,
    pr: String,
    action: StoryReviewAction,
}

#[derive(Clone)]
enum StoryReviewAction {
    Pull,
    File(String),
    MoreFiles,
}

impl StoryReviewAction {
    fn shown(&self, story: &Story, pr: &str) -> bool {
        if story.pr_key.as_deref() != Some(pr) {
            return false;
        }
        match self {
            Self::Pull => true,
            Self::File(path) => story
                .pr
                .as_ref()
                .is_some_and(|pull| pull.changed.iter().any(|file| &file.path == path)),
            Self::MoreFiles => story.pr.as_ref().and_then(story::more_files).is_some(),
        }
    }

    fn control(&self) -> String {
        match self {
            Self::Pull => story::PR_REVIEW.to_owned(),
            Self::File(path) => story::patch_file_key(path),
            Self::MoreFiles => story::MORE_FILES.to_owned(),
        }
    }
}

#[derive(Default)]
pub(super) struct EpicView {
    pub worker: Option<epic::Worker>,
    pub open: bool,
    origin: Origin,
    index: Option<Arc<epic::Index>>,
    index_size: PaneSize,
    search: index::Search,
    chosen: Option<String>,
    selected: Option<String>,
    models: HashMap<String, Arc<Model>>,
    recency: VecDeque<String>,
    graph_width: f32,
    graph_viewport: graph::Viewport,
    focused_compact_tab: Option<CompactPane>,
    panels_open: bool,
    opening: Option<Opening>,
    request: u64,
    pending: bool,
    next_refresh: Option<f64>,
    index_error: Option<String>,
    detail_error: Option<String>,
    feedback: Option<(Instant, String)>,
}

enum Opening {
    Workspace,
    Terminal(Option<String>),
}

impl State {
    pub(super) fn show_epic(&mut self, tx: &mut Tx) {
        self.open_epic(None, Opening::Workspace, tx);
    }

    pub(super) fn show_epic_at(&mut self, key: &str, tx: &mut Tx) {
        self.open_epic(Some(key), Opening::Workspace, tx);
    }

    pub(super) fn show_epic_for(&mut self, target: Option<&Target>, tx: &mut Tx) {
        let holder = target
            .and_then(|target| self.active_terminal_agent(target))
            .map(|agent| agent.id.clone());
        self.open_epic(None, Opening::Terminal(holder), tx);
    }

    pub(crate) fn cycle_epic_focus(&mut self, tx: &mut Tx) {
        if self.compact_layout {
            let next = match self.compact_epic_pane {
                CompactPane::Index => CompactPane::Graph,
                CompactPane::Graph if selected_story(self).is_some() => CompactPane::Story,
                _ => CompactPane::Index,
            };
            self.focus_compact_epic_pane(next, tx);
            return;
        }
        let focus = tx.focused().unwrap_or_default();
        let graph = graph_has_focus(focus);
        if graph && !self.command.epic_hide_story() && selected_story(self).is_some() {
            tx.focus(STORY_SCROLL, true);
        } else if !self.command.epic_hide_index() && (graph || story::owns_focus(focus)) {
            index::focus_search(tx);
        } else {
            tx.focus(FOCUS, true);
        }
    }

    fn focus_compact_epic_pane(&mut self, pane: CompactPane, tx: &mut Tx) {
        self.compact_epic_pane = pane;
        match pane {
            CompactPane::Index => index::focus_search(tx),
            CompactPane::Graph => {
                tx.focus_when_shown(FOCUS, tx.by_keys());
                if let Some(key) = &self.epic.selected {
                    reveal_story(tx, key);
                }
            }
            CompactPane::Story => tx.focus_when_shown(STORY_SCROLL, tx.by_keys()),
        }
    }

    pub(crate) fn restore_epic_tab_focus(&mut self, tx: &mut Tx) {
        let Some(pane) = self.epic.focused_compact_tab.take().filter(|_| self.epic.open) else {
            return;
        };
        let key = match pane {
            CompactPane::Index if !self.command.epic_hide_index() => index::INPUT,
            CompactPane::Story if !self.command.epic_hide_story() && selected_story(self).is_some() => STORY_SCROLL,
            _ => FOCUS,
        };
        tx.focus_when_shown(key, tx.focus_visible());
    }

    fn open_epic(&mut self, key: Option<&str>, opening: Opening, tx: &mut Tx) {
        if !self.hq_expected() {
            return;
        }
        self.epic.panels_open = false;
        if self.epic.open {
            tx.focus(FOCUS, false);
            return;
        }
        self.take_active_menu_trigger();
        crate::command_ui::navigation::clear_epic_feedback(self);
        self.terminal_drag = None;
        self.epic.index_size.cancel();
        let holder = match &opening {
            Opening::Workspace => None,
            Opening::Terminal(holder) => holder.as_deref(),
        };
        if key.is_none()
            && self.review.came_from_epic()
            && holder
                .and_then(|agent| self.epic.held_by(agent))
                .is_none_or(|entry| self.epic.chosen.as_deref() == Some(entry.key.as_str()))
        {
            let review = self.review.take_epic_story();
            self.hide_review(tx);
            self.epic.open = true;
            self.epic.next_refresh = None;
            tx.focus(FOCUS, false);
            if let Some(key) = &self.epic.selected {
                reveal_story(tx, key);
            }
            if let Some(review) = review
                && self.epic.chosen.as_ref() == Some(&review.epic)
                && self.review.worker.is_some()
                && !self.command.epic_hide_story()
                && selected_story(self).is_some_and(|story| {
                    story.key == review.story && review.action.shown(story, &review.pr)
                })
            {
                let key = review.action.control();
                tx.scroll_into_view_in(STORY_SCROLL, &key);
                tx.focus_when_shown(key, true);
            }
            return;
        }
        self.hide_report();
        self.epic.origin = if self.review.open {
            let visit = self.take_today_review_visit().map(Box::new);
            self.hide_review(tx);
            Origin::Review(visit)
        } else if self.today.open {
            self.hide_today();
            Origin::Today
        } else {
            Origin::Command(self.snapshot.selected.clone())
        };
        let wait_for_holder = holder.is_some_and(|agent| self.epic.held_by(agent).is_none());
        self.epic.opening = Some(opening);
        self.epic.open = true;
        self.epic.feedback = None;
        self.epic.next_refresh = None;
        if let Some(key) = key {
            self.choose_epic(key, tx);
        } else if wait_for_holder {
            self.epic.chosen = None;
            self.epic.selected = None;
            self.epic.pending = false;
            self.epic.detail_error = None;
        } else {
            self.choose_initial_epic(tx);
        }
        tx.focus(FOCUS, false);
    }

    pub(super) fn back_in_epic(&mut self, tx: &mut Tx) {
        if self.compact_layout && self.compact_epic_pane == CompactPane::Index
            && index::clear_search(self, tx, true)
        {
            return;
        }
        match (self.compact_layout, self.compact_epic_pane) {
            (true, CompactPane::Story) => self.focus_compact_epic_pane(CompactPane::Graph, tx),
            (true, CompactPane::Graph) => self.focus_compact_epic_pane(CompactPane::Index, tx),
            _ => self.hide_epic(tx),
        }
    }

    pub(super) fn hide_epic(&mut self, tx: &mut Tx) {
        self.epic.panels_open = false;
        self.epic.open = false;
        self.epic.index_size.cancel();
        self.epic.feedback = None;
        self.epic.opening = None;
        crate::command_ui::navigation::clear_epic_feedback(self);
        match std::mem::take(&mut self.epic.origin) {
            Origin::Command(target) => {
                if let Some(target) = target
                    && terminal_for(self, &target).is_some()
                {
                    self.open_terminal(&target, tx);
                } else {
                    tx.focus("show-epic", false);
                }
            }
            Origin::Today => self.show_today(tx),
            Origin::Review(Some(visit)) => self.resume_today_review_visit(*visit, tx),
            Origin::Review(None) => self.show_review(tx),
        }
    }

    pub(crate) fn epic_feed_interval(&self) -> Option<Duration> {
        if self.show_notifications {
            None
        } else if self.epic.open {
            Some(crate::polling::current().workspace(REFRESH))
        } else if !self.review.open
            && !self.today.open
            && crate::command_ui::pane_sizes::Pane::Sidebar.visible(self)
            && self
                .attention
                .agents
                .iter()
                .any(|agent| agent.archived_at.is_none())
        {
            Some(COMMAND_REFRESH)
        } else {
            None
        }
    }

    pub(super) fn poll_epic(&mut self, tx: &mut Tx) -> bool {
        // Poll sees the mounted tab before Rune replaces it with the docked layout.
        self.epic.focused_compact_tab = if self.epic.open && self.compact_layout {
            match tx.focused() {
                Some(INDEX_TAB) => Some(CompactPane::Index),
                Some(GRAPH_TAB) => Some(CompactPane::Graph),
                Some(STORY_TAB) => Some(CompactPane::Story),
                _ => None,
            }
        } else {
            None
        };
        if self.epic.open && !self.compact_layout {
            if tx.focus_within("epic-graph-pane") {
                self.compact_epic_pane = CompactPane::Graph;
            } else if tx.focus_within("epic-index") {
                self.compact_epic_pane = CompactPane::Index;
            } else if tx.focus_within("epic-story-detail") {
                self.compact_epic_pane = CompactPane::Story;
            }
        }
        let expired = self
            .epic
            .feedback
            .as_ref()
            .is_some_and(|(until, _)| *until <= Instant::now());
        if expired {
            self.epic.feedback = None;
        }
        let Some(worker) = &self.epic.worker else {
            return expired;
        };
        let updates: Vec<_> = worker.updates().collect();
        let mut changed = expired || !updates.is_empty();
        let cadence = self.epic_feed_interval();
        if let Some(cadence) = cadence
            && self.epic.next_refresh.is_none_or(|next| next <= tx.clock())
        {
            if let Err(error) = worker.list() {
                let error = error.to_string();
                changed |= self.epic.index_error.as_ref() != Some(&error);
                self.epic.index_error = Some(error);
            }
            self.epic.schedule_refresh(cadence, tx);
        }
        for update in updates {
            match update {
                Update::Index(Ok(index)) => {
                    self.epic.index = Some(index);
                    self.epic.index_error = None;
                    if self.epic.open {
                        let previous = self.epic.chosen.clone();
                        self.choose_initial_epic(tx);
                        if self.epic.chosen == previous && !self.epic.pending {
                            self.epic.read_detail(false);
                        }
                    }
                }
                Update::Index(Err(error)) => self.epic.index_error = Some(error),
                Update::Detail {
                    request,
                    key,
                    result,
                } if request == self.epic.request && self.epic.chosen.as_ref() == Some(&key) => {
                    self.epic.pending = false;
                    match result {
                        Ok(model) => {
                            if model.sources_pending && self.epic.open {
                                self.epic.schedule_refresh(Duration::from_secs(1), tx);
                            }
                            self.epic.record(key, model);
                            self.epic.detail_error = None;
                            self.reconcile_epic_story(tx);
                        }
                        Err(error) => self.epic.detail_error = Some(error),
                    }
                }
                Update::Detail { .. } => {}
            }
        }
        changed
    }

    fn choose_epic(&mut self, key: &str, tx: &mut Tx) {
        crate::ui::Drawer::dismiss_sidebar(self);
        self.compact_epic_pane = CompactPane::Graph;
        self.epic.opening = None;
        self.epic.feedback = None;
        crate::command_ui::navigation::clear_epic_feedback(self);
        self.epic.choose(key.to_owned(), tx);
        CommandView::save_epic(self, key);
        tx.focus_when_shown(FOCUS, false);
        self.reconcile_epic_story(tx);
    }

    fn choose_initial_epic(&mut self, tx: &mut Tx) {
        if let Some(notice) =
            self.epic
                .choose_initial(selected_agent(self), self.command.last_epic(), tx)
        {
            crate::command_ui::navigation::set_epic_feedback(self, notice, tx);
        }
        self.reconcile_epic_story(tx);
    }

    fn reconcile_epic_story(&mut self, tx: &mut Tx) {
        let saved = self
            .epic
            .chosen
            .as_deref()
            .and_then(|epic| self.command.last_epic_story(epic));
        self.epic
            .reconcile_story(self.command.epic_hide_done(), saved, tx);
    }

    fn choose_story(&mut self, key: &str, tx: &mut Tx) {
        if self.select_story(key, tx) {
            if self.compact_layout {
                self.focus_compact_epic_pane(CompactPane::Story, tx);
            } else {
                tx.focus(FOCUS, false);
            }
        }
    }

    fn select_story(&mut self, key: &str, tx: &mut Tx) -> bool {
        let Some(story) = self.epic.model().and_then(|model| model.stories.get(key)) else {
            return false;
        };
        if self.command.epic_hide_done() && story.status == Status::Done {
            CommandView::toggle_epic_done(self);
        }
        if self.epic.selected.as_deref() != Some(key) {
            self.epic.selected = Some(key.to_owned());
            self.epic.feedback = None;
            tx.scroll_to_instant(STORY_SCROLL, 0.0, 0.0);
        }
        if let Some(epic) = self.epic.chosen.clone() {
            CommandView::save_epic_story(self, epic, key);
        }
        reveal_story(tx, key);
        true
    }

    pub(crate) fn toggle_epic_done(&mut self, tx: &mut Tx) {
        CommandView::toggle_epic_done(self);
        self.reconcile_epic_story(tx);
        tx.focus(FOCUS, false);
    }

    pub(crate) fn refresh_epic_evidence(&mut self, tx: &mut Tx) {
        if self.epic.chosen.is_some() {
            self.epic.read_detail(true);
        } else {
            self.epic.next_refresh = None;
        }
        tx.focus(FOCUS, false);
    }

    pub(crate) fn toggle_epic_story(&mut self, tx: &mut Tx) {
        self.epic.panels_open = false;
        if self.compact_layout {
            if selected_story(self).is_some() {
                let next = if self.compact_epic_pane == CompactPane::Story {
                    CompactPane::Graph
                } else {
                    CompactPane::Story
                };
                self.focus_compact_epic_pane(next, tx);
            }
            return;
        }
        CommandView::toggle_epic_story(self);
        tx.focus(FOCUS, false);
    }

    pub(crate) fn find_epic(&mut self, tx: &mut Tx) {
        self.epic.panels_open = false;
        if self.compact_layout {
            self.focus_compact_epic_pane(CompactPane::Index, tx);
        } else {
            CommandView::set_epic_hide_index(self, false);
            index::focus_search(tx);
        }
    }

    pub(crate) fn toggle_epic_index(&mut self, tx: &mut Tx) {
        self.epic.panels_open = false;
        if self.compact_layout {
            if self.compact_epic_pane == CompactPane::Index {
                self.focus_compact_epic_pane(CompactPane::Graph, tx);
            } else {
                self.find_epic(tx);
            }
        } else if self.command.epic_hide_index() {
            self.find_epic(tx);
        } else {
            self.epic.index_size.cancel();
            CommandView::set_epic_hide_index(self, true);
            tx.focus(FOCUS, false);
        }
    }

    fn displayed_driver(&self, agent: &str) -> Option<&Agent> {
        if !self.epic.open {
            return None;
        }
        self.epic
            .model()
            .and_then(|model| live_driver(self, &model.entry))
            .filter(|driver| driver.id == agent)
    }

    fn open_holder(&mut self, agent: &str, tx: &mut Tx) {
        if let Some(target) = self
            .displayed_driver(agent)
            .map(|driver| driver.target.clone())
        {
            self.epic.open = false;
            self.open_terminal(&target, tx);
        } else {
            self.epic.flash("The agent terminal is unavailable.", tx);
        }
    }

    fn open_holder_question(&mut self, agent: &str, id: &str, tx: &mut Tx) {
        let Some(driver) = self.displayed_driver(agent) else {
            self.epic.flash("The agent terminal is unavailable.", tx);
            return;
        };
        let present = holder_questions(self, driver).any(|question| question.id == id);
        let target = driver.target.clone();
        if !present || !crate::command_ui::inspector::show_question(self, tx, &target, id) {
            self.epic.flash("This request has closed.", tx);
        }
    }

    fn open_epic_pull(&mut self, key: &str, action: &StoryReviewAction, tx: &mut Tx) {
        if !self.epic.open || self.review.worker.is_none() {
            return;
        }
        if let Some(epic) = self.epic.chosen.clone()
            && let Some(story) = selected_story(self).filter(|story| action.shown(story, key))
        {
            let origin = StoryReview {
                epic,
                story: story.key.clone(),
                pr: key.to_owned(),
                action: action.clone(),
            };
            self.open_review_pr(key.to_owned(), tx);
            self.review.remember_epic_story(origin);
            match action {
                StoryReviewAction::Pull => {}
                StoryReviewAction::File(path) => {
                    self.focus_review_line(path.to_owned(), None, false, tx);
                }
                StoryReviewAction::MoreFiles => self.browse_review_files(tx),
            }
        }
    }
}

impl EpicView {
    fn schedule_refresh(&mut self, delay: Duration, tx: &mut Tx) {
        // Use the same clock as Rune's wake deadline, including in headless proofs.
        self.next_refresh = Some(tx.clock() + delay.as_secs_f64());
        tx.wake_after(delay);
    }

    fn flash(&mut self, message: impl Into<String>, tx: &mut Tx) {
        let text = message.into();
        tx.announce(&text, rune::LiveRegion::Polite);
        self.feedback = Some((Instant::now() + FEEDBACK_TIME, text));
        tx.wake_after(FEEDBACK_TIME);
    }

    pub(super) fn replace_reader(&mut self, worker: Option<epic::Worker>) {
        self.worker = worker;
        self.pending = false;
        self.next_refresh = None;
    }

    pub fn entries(&self) -> &[epic::Entry] {
        self.index
            .as_ref()
            .map_or(&[], |index| index.entries.as_slice())
    }

    pub(super) fn held_by(&self, agent: &str) -> Option<&epic::Entry> {
        self.entries().iter().find(|entry| {
            entry
                .holder
                .as_ref()
                .is_some_and(|holder| holder.agent.as_deref() == Some(agent))
        })
    }

    pub(super) fn task_progress(&self, entry: &epic::Entry) -> String {
        let heading = format!("Epic {}", entry.key);
        let Some(model) = self
            .models
            .get(&entry.key)
            .filter(|model| model.entry.updated >= entry.updated && !model.sources_pending)
        else {
            return format!("{heading} · {} stories", entry.total);
        };
        let mut parts = vec![
            heading,
            format!("{}/{} done", count(model, Status::Done), model.entry.total),
        ];
        for (status, noun) in [
            (Status::Pr, "PRs open"),
            (Status::Building, "building"),
            (Status::You, "need you"),
        ] {
            let total = count(model, status);
            if total > 0 {
                let noun = if status == Status::Pr && total == 1 {
                    "PR open"
                } else {
                    noun
                };
                parts.push(format!("{total} {noun}"));
            }
        }
        parts.join(" · ")
    }

    fn model(&self) -> Option<&Model> {
        self.models.get(self.chosen.as_ref()?).map(Arc::as_ref)
    }

    fn choose_initial(
        &mut self,
        agent: Option<String>,
        preferred: Option<&str>,
        tx: &mut Tx,
    ) -> Option<String> {
        self.index.as_ref()?;
        let (agent, terminal) = match self.opening.take() {
            Some(Opening::Workspace) => (agent, false),
            Some(Opening::Terminal(agent)) => (agent, true),
            None => (None, false),
        };
        let entries = self.entries();
        let held = agent.as_deref().and_then(|agent| self.held_by(agent));
        let key = held
            .or_else(|| {
                entries
                    .iter()
                    .find(|entry| Some(&entry.key) == self.chosen.as_ref())
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|entry| Some(entry.key.as_str()) == preferred)
            })
            .or_else(|| entries.first())
            .map(|entry| entry.key.clone());
        let notice = (terminal && held.is_none()).then(|| match key.as_deref() {
            Some(key) => format!("No linked epic. Showing {key}"),
            None => "No Epic runs found".into(),
        });
        if let Some(key) = key {
            self.choose(key, tx);
        } else {
            self.chosen = None;
            self.selected = None;
            self.pending = false;
            self.detail_error = None;
        }
        notice
    }

    fn choose(&mut self, key: String, tx: &mut Tx) {
        if self.chosen.as_ref() != Some(&key) {
            self.chosen = Some(key);
            self.selected = None;
            self.detail_error = None;
            tx.scroll_to_instant(FOCUS, 0.0, 0.0);
            tx.scroll_to_instant(STORY_SCROLL, 0.0, 0.0);
            self.read_detail(false);
        }
    }

    fn read_detail(&mut self, force: bool) {
        let (Some(worker), Some(key)) = (&self.worker, self.chosen.as_ref()) else {
            return;
        };
        self.request = self.request.wrapping_add(1);
        match worker.detail(self.request, key.clone(), force) {
            Ok(()) => self.pending = true,
            Err(error) => {
                self.pending = false;
                self.detail_error = Some(error.to_string());
            }
        }
    }

    fn record(&mut self, key: String, model: Arc<Model>) {
        self.recency.retain(|old| old != &key);
        self.recency.push_back(key.clone());
        self.models.insert(key, model);
        if self.recency.len() > 12
            && let Some(older) = self.recency.pop_front()
        {
            self.models.remove(&older);
        }
    }

    fn reconcile_story(&mut self, hide_done: bool, saved: Option<&str>, tx: &mut Tx) {
        let Some(model) = self.model() else { return };
        let visible = graph::waves(model, hide_done);
        let contains = |wanted: &str| {
            visible
                .iter()
                .flat_map(|wave| &wave.stories)
                .any(|key| *key == wanted)
        };
        if self.selected.as_deref().is_some_and(contains) {
            return;
        }
        self.selected = saved
            .filter(|key| contains(key))
            .or_else(|| visible.first()?.stories.first().copied())
            .map(str::to_owned);
        tx.scroll_to_instant(STORY_SCROLL, 0.0, 0.0);
        if let Some(key) = &self.selected {
            reveal_story(tx, key);
        }
    }

    fn move_story(&self, hide_done: bool, x: isize, y: isize) -> Option<String> {
        let model = self.model()?;
        let waves = graph::waves(model, hide_done);
        let (wave, row) = waves
            .iter()
            .enumerate()
            .find_map(|(index, wave)| {
                wave.stories
                    .iter()
                    .position(|key| Some(*key) == self.selected.as_deref())
                    .map(|row| (index, row))
            })
            .unwrap_or_default();
        let wave = wave
            .saturating_add_signed(x)
            .min(waves.len().saturating_sub(1));
        let rows = &waves.get(wave)?.stories;
        let row = row
            .saturating_add_signed(y)
            .min(rows.len().saturating_sub(1));
        let key = *rows.get(row)?;
        (self.selected.as_deref() != Some(key)).then(|| key.to_owned())
    }

    fn next_epic(&self, forward: bool) -> Option<String> {
        let entries = index::matches(self);
        if entries.is_empty() {
            return None;
        }
        let current = entries
            .iter()
            .position(|(_, entry)| Some(&entry.key) == self.chosen.as_ref());
        let next = match (current, forward) {
            (Some(index), true) => (index + 1) % entries.len(),
            (Some(index), false) => (index + entries.len() - 1) % entries.len(),
            (None, true) => 0,
            (None, false) => entries.len() - 1,
        };
        Some(entries[next].1.key.clone())
    }
}

fn reveal_story(tx: &mut Tx, key: &str) {
    tx.scroll_into_view(format!("epic-story/{key}"));
}

fn graph_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    let movement = match &event.key {
        Key::Left => Some((-1, 0)),
        Key::Right => Some((1, 0)),
        Key::Up => Some((0, -1)),
        Key::Down => Some((0, 1)),
        Key::Text(text) => match text.as_str() {
            "h" => Some((-1, 0)),
            "l" => Some((1, 0)),
            "k" => Some((0, -1)),
            "j" => Some((0, 1)),
            _ => None,
        },
        _ => None,
    };
    if let Some((x, y)) = movement {
        if let Some(key) = s.epic.move_story(s.command.epic_hide_done(), x, y) {
            s.select_story(&key, tx);
            tx.focus(FOCUS, false);
        } else {
            tx.live_only();
        }
        return true;
    }
    let action: fn(&mut State, &mut Tx) = match &event.key {
        Key::Escape if crate::system_back::is_back(event) => State::back_in_epic,
        Key::Escape => State::hide_epic,
        Key::Enter => |s, tx| {
            if let Some(url) = selected_story_url(s) {
                story::open(s, tx, &url);
            }
        },
        Key::Text(text) => match text.as_str() {
            "g" => State::refresh_epic_evidence,
            "d" => State::toggle_epic_done,
            "i" => State::toggle_epic_story,
            "e" => State::toggle_epic_index,
            "/" => State::find_epic,
            "[" | "]" => {
                if let Some(key) = s.epic.next_epic(text == "]") {
                    s.choose_epic(&key, tx);
                } else {
                    tx.live_only();
                }
                return true;
            }
            "o" => |s, tx| {
                if let Some(url) = selected_story(s)
                    .and_then(|story| story::tracker_url(s.epic.model()?, &story.key))
                {
                    story::open(s, tx, &url);
                } else if selected_story(s).is_some() {
                    s.epic.flash("Tracker site unavailable", tx);
                }
            },
            "t" => |s, tx| {
                if let Some(story) = selected_story(s) {
                    if let Some((slug, range)) = story.local_review_target() {
                        if s.review.worker.is_some() {
                            s.open_epic_local_review(slug, range, tx);
                        } else {
                            s.epic.flash("HQ is reconnecting", tx);
                        }
                    } else {
                        let message = if story.review.is_some() {
                            format!("Local review for {} is unavailable", story.key)
                        } else {
                            format!("No local review for {}", story.key)
                        };
                        s.epic.flash(message, tx);
                    }
                }
            },
            "a" => |s, tx| {
                if let Some(agent) = s
                    .epic
                    .model()
                    .and_then(|model| model.entry.holder.as_ref())
                    .and_then(|holder| holder.agent.clone())
                {
                    s.open_holder(&agent, tx);
                } else {
                    s.epic.flash("No live agent drives this epic", tx);
                }
            },
            _ => return false,
        },
        _ => return false,
    };
    if tx.key_repeat() {
        tx.live_only();
    } else {
        action(s, tx);
    }
    true
}

fn graph_has_focus(key: &str) -> bool {
    key == FOCUS
        || key.starts_with("epic-story/")
        || matches!(
            key,
            PANELS
                | "epic-toggle-story"
                | "epic-index-hide"
                | "epic-index-show"
                | "epic-graph-driver"
        )
}

pub(crate) fn focus_panel(key: &str) -> Option<crate::journal::Panel> {
    use crate::journal::Panel;
    if graph_has_focus(key) {
        Some(Panel::Graph)
    } else if story::owns_focus(key) {
        Some(Panel::Story)
    } else if index::owns_focus(key) {
        Some(Panel::Sidebar)
    } else {
        None
    }
}

fn pane_title(s: &State, title: &str, panel: crate::journal::Panel) -> El {
    row()
        .w_full()
        .h(36.0)
        .px(10.0)
        .items_center()
        .fill(color(theme::CHROME))
        .child(
            text(title)
                .font(crate::ui::type_scale::section())
                .color(crate::ui::heading_color(s, panel)),
        )
}

fn count(model: &Model, status: Status) -> usize {
    model.counts.get(&status).copied().unwrap_or(0)
}

fn selected_agent(s: &State) -> Option<String> {
    let target = s.snapshot.selected.as_ref()?;
    s.attention
        .agents
        .iter()
        .find(|agent| agent.archived_at.is_none() && &agent.target == target)
        .map(|agent| agent.id.clone())
}

fn live_driver<'a>(s: &'a State, entry: &epic::Entry) -> Option<&'a Agent> {
    let holder = entry.holder.as_ref()?;
    let id = holder.agent.as_deref()?;
    let driver = s.attention.agents.iter().find(|agent| {
        agent.id == id && agent.provider == holder.provider && agent.archived_at.is_none()
    })?;
    terminal_for(s, &driver.target)?;
    Some(driver)
}

fn holder_questions<'a>(s: &'a State, driver: &'a Agent) -> impl Iterator<Item = &'a Question> {
    s.attention.questions.iter().filter(move |question| {
        question.agent.as_deref() == Some(driver.id.as_str()) && question.target == driver.target
    })
}

fn selected_story(s: &State) -> Option<&Story> {
    s.epic.model()?.stories.get(s.epic.selected.as_ref()?)
}

fn selected_story_url(s: &State) -> Option<String> {
    let story = selected_story(s)?;
    story
        .pr_key
        .as_deref()
        .and_then(pull_url)
        .or_else(|| story::tracker_url(s.epic.model()?, &story.key))
}

fn graph_hints(s: &State, compact: bool) -> Option<El> {
    if s.heading_focus != Some(crate::journal::Panel::Graph) {
        return None;
    }
    let mut hints = Vec::new();
    if let Some(story) = selected_story(s) {
        hints.push(("↑↓←→", if compact { "" } else { "Stories" }));
        if !compact {
            if selected_story_url(s).is_some() {
                hints.push((
                    "↵",
                    if story.pr_key.as_deref().and_then(pull_url).is_some() {
                        "GitHub"
                    } else {
                        "Jira"
                    },
                ));
            }
            if s.review.worker.is_some() && story.local_review_target().is_some() {
                hints.push(("T", "Local review"));
            }
            if s.epic
                .model()
                .is_some_and(|model| live_driver(s, &model.entry).is_some())
            {
                hints.push(("A", "Driver"));
            }
            if s.epic.entries().len() > 1 {
                hints.push(("[ ]", "Epics"));
            }
        }
    }
    // Says what d does now: elsewhere "Done" marks an item done.
    hints.extend([("D", completed_action(s)), ("G", "Refresh")]);
    crate::ui::key_hints(
        s,
        "epic-key-hints",
        &hints,
        "Return to the previous workspace",
    )
}

fn graph_feedback(s: &State, model: &Model, compact: bool) -> Option<El> {
    let (message, help, tone) = if let Some((_, text)) = &s.epic.feedback {
        (text.as_str(), text.clone(), theme::WORKING)
    } else if let Some(error) = &s.epic.detail_error {
        ("Refresh failed", error.clone(), theme::WORKING)
    } else if s.epic.pending || model.sources_pending {
        // The Refresh button carries this status on a narrow graph. Keep
        // the epic title legible while background evidence arrives.
        if s.epic.graph_width < 340.0 {
            return None;
        }
        (
            "Refreshing evidence…",
            "Reading current tracker and pull request evidence".into(),
            theme::MUTED,
        )
    } else {
        let issue = model.issues.first()?;
        (issue.as_str(), model.issues.join("\n"), theme::WORKING)
    };
    Some(
        label(message)
            .key("epic-graph-status")
            .max_w(if compact { 164.0 } else { 210.0 })
            .min_w(0.0)
            .truncate()
            .color(color(tone))
            .help(help),
    )
}

fn graph_driver(s: &State, model: &Model, compact: bool, touch: bool) -> Option<El> {
    if !s.command.epic_hide_story() && selected_story(s).is_some() {
        return None;
    }
    let agent = live_driver(s, &model.entry)?;
    let provider = agent.provider.name();
    let caption = format!("{provider} · {}", agent.title);
    let id = agent.id.clone();
    Some(
        chrome_button("epic-graph-driver", &caption, false, move |s, tx| {
            s.open_holder(&id, tx);
        })
        .press_on_return()
        .h(target_size(touch, 27.0))
        .max_w(if compact { 152.0 } else { 220.0 })
        .min_w(0.0)
        .label(format!("Open {provider} driver {}", agent.title))
        .help(format!("Open {} in Command (A)", agent.title)),
    )
}

pub(crate) fn panel_index_action(s: &State) -> (&'static str, &'static str) {
    if s.compact_layout {
        if s.compact_epic_pane == CompactPane::Index {
            ("epic-index-hide", "Return to graph")
        } else {
            ("epic-index-show", "Open epic list")
        }
    } else if s.command.epic_hide_index() {
        ("epic-index-show", "Show epic list")
    } else {
        ("epic-index-hide", "Hide epic list")
    }
}

pub(crate) fn story_panel_action(s: &State) -> Option<&'static str> {
    selected_story(s)?;
    Some(if s.compact_layout {
        if s.compact_epic_pane == CompactPane::Story {
            "Return to graph"
        } else {
            "Open story details"
        }
    } else if s.command.epic_hide_story() {
        "Show story details"
    } else {
        "Hide story details"
    })
}

pub(super) fn panels_button(s: &State) -> El {
    chrome_button(PANELS, "Panels", s.epic.panels_open, |s, tx| {
        s.epic.panels_open = !s.epic.panels_open;
        if s.epic.panels_open && tx.by_keys() {
            tx.focus_when_shown(panel_index_action(s).0, true);
        }
    })
    .press_on_return()
    .label("Epic panels")
    .expanded(s.epic.panels_open)
}

pub(crate) fn take_menu_focus_trigger(s: &mut State) -> Option<&'static str> {
    std::mem::take(&mut s.epic.panels_open).then_some(PANELS)
}

pub(super) fn panels_menu(s: &State, touch: bool) -> Option<El> {
    if !s.epic.open || s.compact_layout || !s.epic.panels_open || s.show_notifications {
        return None;
    }
    let (index_key, index_label) = panel_index_action(s);
    let story_action = story_panel_action(s);
    Some(
        anchored_menu("epic-panels-menu", "Epic panels", PANELS)
            .modal_tx(true, |s: &mut State, tx| {
                if let Some(trigger) = take_menu_focus_trigger(s) {
                    tx.focus_when_shown(trigger, tx.by_keys());
                }
            })
            .w(176.0)
            .child(
                menu_item(index_key, index_label, false, State::toggle_epic_index)
                    .press_on_return()
                    .h(target_size(touch, 28.0))
                    .help("Toggle the epic list (E)"),
            )
            .child(with_availability(
                menu_item(
                    "epic-toggle-story",
                    story_action.unwrap_or("Story details"),
                    false,
                    State::toggle_epic_story,
                )
                .press_on_return()
                .h(target_size(touch, 28.0))
                .help("Toggle the selected story pane (I)"),
                story_action.is_some(),
            )),
    )
}

fn completed_action(s: &State) -> &'static str {
    if s.command.epic_hide_done() {
        "Show completed"
    } else {
        "Hide completed"
    }
}

/// Use the same graph commands as D and G, including focus restoration.
/// On touch devices the controls replace the keyboard hints below the graph.
fn graph_actions(s: &State, touch: bool, beside_progress: bool) -> El {
    let size = target_size(touch, 25.0);
    let hidden = s.command.epic_hide_done();
    let completed = completed_action(s);
    let width = s.epic.graph_width;
    let locate = width >= if beside_progress { 540.0 } else { 272.0 };
    let icon_only = width < if beside_progress { 400.0 } else { 190.0 };
    let connected = s.epic.worker.is_some();
    let reading = width < 340.0
        && (s.epic.pending || s.epic.model().is_some_and(|model| model.sources_pending));
    let refresh = match (icon_only, reading) {
        (true, true) => "…",
        (true, false) => "↻",
        (false, true) => "Updating",
        (false, false) => "Refresh",
    };
    row()
        .key("epic-graph-actions")
        .items_center()
        .gap(4.0)
        .child(
            chrome_button(
                "epic-filter-done",
                completed,
                hidden,
                State::toggle_epic_done,
            )
            .h(size)
            .shortcut_hint("D in graph")
            .help(format!("{completed} stories (D)")),
        )
        .children(s.epic.selected.as_ref().filter(|_| locate).map(|key| {
            let caption = if width >= 335.0 {
                format!("Locate {key}")
            } else {
                "Locate".into()
            };
            chrome_button("epic-locate", &caption, false, |s, tx| {
                if let Some(key) = &s.epic.selected {
                    reveal_story(tx, key);
                    tx.focus(FOCUS, false);
                }
            })
            .h(size)
            .max_w(128.0)
            .label(format!("Locate selected story {key}"))
            .help(format!("Scroll to {key}"))
        }))
        .child(
            chrome_button("epic-refresh", refresh, false, State::refresh_epic_evidence)
                .h(size)
                .w(if icon_only { size } else { 66.0 })
                .px(4.0)
                .disabled(!connected)
                .shortcut_hint("G in graph")
                .label(if reading {
                    "Refreshing epic evidence"
                } else {
                    "Refresh epic evidence"
                })
                .help(if connected {
                    "Refresh epic evidence (G)"
                } else {
                    "Connect to Collie HQ to refresh"
                }),
        )
}

fn graph_status(s: &State, model: &Model, compact: bool, touch: bool, short: bool) -> El {
    let key_tone = crate::ui::heading_color(s, crate::journal::Panel::Graph);
    let mut header = col()
        .w_full()
        .child(
            row()
                .h(target_size(touch, 36.0))
                .w_full()
                .items_center()
                .gap(8.0)
                .px(10.0)
                .fill(color(theme::CHROME))
                .child(
                    text(&model.entry.key)
                        .font(crate::ui::type_scale::emphasis().mono())
                        .color(key_tone),
                )
                .child(
                    text(&model.entry.title)
                        .font(font(13.0, 600.0))
                        .color(color(theme::TEXT))
                        .truncate()
                        .help_when_truncated(&model.entry.title)
                        .min_w(0.0)
                        .grow(1.0),
                )
                .children(graph_feedback(s, model, compact))
                .children(graph_driver(s, model, compact, touch)),
        )
        .child(divider())
        .child(graph::progress(
            model,
            (!touch || short).then(|| graph_actions(s, touch, true)),
        ));
    if model.cycle {
        header = header.child(
            label("Some stories have circular dependencies")
                .px(12.0)
                .py(6.0)
                .color(color(theme::WORKING)),
        );
    }
    header
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum GraphLayout {
    Full,
    Landscape,
    Keyboard,
}

impl GraphLayout {
    pub(super) fn fit(width: f32, height: f32, short: bool, mobile_navigation: bool) -> Self {
        // In the mobile drawer, wait for the keyboard to finish closing
        // before restoring the graph chrome, even after choosing a result.
        if short && mobile_navigation {
            Self::Keyboard
        } else if short || (width >= 420.0 && height <= 340.0) {
            Self::Landscape
        } else {
            Self::Full
        }
    }
}

fn graph_pane(s: &State, compact: bool, touch: bool, layout: GraphLayout) -> El {
    let short = layout != GraphLayout::Full;
    let model = s.epic.model();
    let hide_done = s.command.epic_hide_done();
    let large = model.is_some_and(|model| model.stories.len() > graph::VIRTUALIZE_ABOVE);
    let mut pane = col()
        .key("epic-graph-pane")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(color(theme::PANEL));
    let behind_drawer = layout == GraphLayout::Keyboard || (short && s.compact_drawer.is_some());
    if !behind_drawer && let Some(model) = model {
        pane = pane.child(graph_status(s, model, compact, touch, short).key("epic-graph-header"));
    }
    let mut body = col()
        .key(FOCUS)
        .focus_return(FOCUS)
        .grow(1.0)
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .focusable(true)
        .no_focus_ring()
        .label("Epic dependency graph")
        .on_key(graph_key)
        .on_layout_tx(move |s: &mut State, rect, tx| {
            let clip_changed = s.epic.graph_viewport.place(rect);
            let width = rect[2].round();
            if width == s.epic.graph_width {
                if !large || !clip_changed {
                    tx.live_only();
                }
                return;
            }
            s.epic.graph_width = width;
            if let Some(key) = &s.epic.selected {
                reveal_story(tx, key);
            }
        })
        .scroll_xy()
        .scroll_margin(16.0)
        .scroll_edge_fade(if short { 5.0 } else { 13.0 });
    if let Some(model) = model {
        let visible = graph::waves(model, hide_done);
        if visible.is_empty() {
            body = body.child(
                label(if hide_done {
                    "All stories are done"
                } else {
                    "No stories in this epic"
                })
                .padding(15.0),
            );
        } else {
            body = body.child(graph::view(
                model,
                &visible,
                s.epic.selected.as_deref(),
                s.heading_focus == Some(crate::journal::Panel::Graph),
                s.epic.graph_width,
                large.then_some(&s.epic.graph_viewport),
            ));
        }
    } else {
        let error = s.epic.detail_error.as_deref().or(s
            .epic
            .index_error
            .as_deref()
            .filter(|_| s.epic.chosen.is_none()));
        use crate::ui::controls::Feedback;
        let explanation = if let Some(error) = error {
            Feedback::Error.row(error)
        } else if s.epic.index.is_some() && s.epic.entries().is_empty() {
            Feedback::Empty.row("Epic looks for recent epic-flow runs on the Rex host.")
        } else if s.epic.worker.is_none() {
            Feedback::Empty
                .row("Connect to Collie HQ to view the epic graph.")
                .key("epic-graph-offline")
        } else {
            Feedback::Loading.row("Reading epic evidence…")
        };
        body = body.child(explanation.padding(16.0));
    }
    pane = pane.child(body);
    // Keep the selected card mounted behind a compact search drawer without
    // pushing status and footer controls beyond the hinge or keyboard.
    if behind_drawer {
        return pane;
    }
    let has_edges = model.is_some_and(|model| !model.edges.is_empty());
    let mut blockers = None;
    if let Some(model) = model {
        let outside: Vec<_> = model
            .outside
            .iter()
            .filter(|entry| !entry.done)
            .map(|entry| entry.key.as_str())
            .collect();
        if !outside.is_empty() {
            let message = format!("Waiting on other epics · {}", outside.join(", "));
            blockers = Some(
                label(&message)
                    .key("epic-graph-blockers")
                    .font(crate::ui::type_scale::metadata())
                    .px(10.0)
                    .py(4.0)
                    .truncate()
                    .help_when_truncated(message),
            );
        }
    }
    if short {
        // Landscape uses the desktop progress toolbar. Keep the legend and
        // outside dependencies on one line so the first card stays readable.
        return pane.child(
            row()
                .key("epic-landscape-legend")
                .w_full()
                .items_center()
                .children(has_edges.then(|| graph::legend().pl(8.0)))
                .children(blockers.map(|label| label.min_w(0.0).grow(1.0))),
        );
    }
    pane = pane.children(blockers);
    let actions = touch && model.is_some();
    let legend_width = if actions {
        476.0
    } else if compact {
        370.0
    } else {
        680.0
    };
    let legend_inline = s.epic.graph_width >= legend_width;
    if has_edges && !legend_inline {
        pane = pane.child(graph::legend().px(10.0).pb(5.0));
    }
    if !(actions || s.command.panel_hints() || has_edges && legend_inline) {
        return pane;
    }
    pane = pane.child(divider().key("epic-graph-divider"));
    pane.child(
        row()
            .key("epic-graph-footer")
            .w_full()
            .h(target_size(actions, 34.0))
            .px(if actions { 4.0 } else { 8.0 })
            .gap(4.0)
            .items_center()
            .children((has_edges && legend_inline).then(graph::legend))
            .child(el().grow(1.0))
            .children(if actions {
                Some(graph_actions(s, true, false))
            } else {
                graph_hints(s, compact)
            })
            .children((actions && !legend_inline).then(|| el().grow(1.0))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompactPane {
    Index,
    Graph,
    Story,
}

pub(super) fn mobile_sidebar(s: &State, width: f32, tight: bool) -> El {
    index::view(
        s,
        Rc::new(Catalog::new(s).agent_badges(s)),
        index::Layout::Drawer { width, tight },
        true,
    )
}

pub(super) fn view(
    s: &State,
    compact: bool,
    touch_layout: bool,
    touch_controls: bool,
    layout: GraphLayout,
    mobile_navigation: bool,
) -> El {
    let short_landscape = layout != GraphLayout::Full;
    let detail = s.epic.model().zip(selected_story(s));
    let story_width = if compact { 224 } else { 320 };
    let badges = Rc::new(Catalog::new(s).agent_badges(s));
    if touch_layout {
        let active = if s.compact_epic_pane == CompactPane::Story && detail.is_none() {
            CompactPane::Graph
        } else {
            s.compact_epic_pane
        };
        let tab = |id: &'static str, title, pane| {
            pane_tab(id, title, active == pane, move |s, _| {
                s.compact_epic_pane = pane
            })
        };
        let mut keys = if mobile_navigation {
            vec![GRAPH_TAB]
        } else {
            vec![INDEX_TAB, GRAPH_TAB]
        };
        keys.extend(detail.is_some().then_some(STORY_TAB));
        let control =
            crate::ui::compact_pane_tabs("compact-epic-tabs", "Epic panes", keys, short_landscape)
                .children((!mobile_navigation).then(|| tab(INDEX_TAB, "Epics", CompactPane::Index)))
                .child(tab(GRAPH_TAB, "Graph", CompactPane::Graph))
                .children(
                    detail
                        .is_some()
                        .then(|| tab(STORY_TAB, "Story", CompactPane::Story)),
                );
        let content = match (active, detail) {
            (CompactPane::Index, _)
                if mobile_navigation && s.compact_drawer == Some(crate::ui::Drawer::Sessions) =>
            {
                el()
            }
            (CompactPane::Index, _) => index::view(
                s,
                badges,
                index::Layout::Tab {
                    short: short_landscape,
                },
                touch_controls,
            )
            .w_full(),
            (CompactPane::Story, Some((model, selected))) => {
                story::view(s, model, selected, &badges, touch_controls).w_full()
            }
            _ => graph_pane(s, true, touch_controls, layout),
        };
        return crate::ui::compact_pane_layout(
            control,
            crate::ui::workspace_pane(content.min_h(0.0).grow(1.0)),
            short_landscape,
        )
        .key("epic-workspace")
        .grow(1.0);
    }
    let detail = detail.filter(|_| !s.command.epic_hide_story());
    let limits = index::limits(compact, if detail.is_some() { story_width + 5 } else { 0 });
    let mut body = row()
        .key("epic-workspace")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            if !s.epic.index_size.layout(width) {
                tx.live_only();
            }
        });
    if !s.command.epic_hide_index() {
        let width = index::width(s, limits);
        body = body
            .child(crate::ui::workspace_pane(
                index::view(
                    s,
                    Rc::clone(&badges),
                    index::Layout::Docked { width },
                    touch_controls,
                )
                .w(width)
                .padding(1.0)
                .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
            ))
            .child(index::divider_handle(limits));
    }
    body = body.child(crate::ui::workspace_pane(
        graph_pane(s, compact, touch_controls, GraphLayout::Full)
            .padding(1.0)
            .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
    ));
    if let Some((model, story)) = detail {
        body = body.child(el().w(5.0)).child(crate::ui::workspace_pane(
            story::view(s, model, story, &badges, touch_controls)
                .w(f32::from(story_width))
                .padding(1.0)
                .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS)),
        ));
    }
    body
}
