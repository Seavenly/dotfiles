mod entry;

use super::{Filter, ReviewState, Selection, chip, subhead};
use crate::{
    State, theme,
    ui::{
        anchored_menu, chrome_button, color, divider, font, form_field, label, menu_item,
        relative_age, search_icon, unix_time,
    },
};
use collie::review::{Action, AgentReview, FeedSource, Lane, Pull, pull_reference};
use entry::{Entry, QueueSelection, RowTone};
use rune::{
    Align, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, el, memo, row, text,
};
use std::{
    cell::{OnceCell, RefCell},
    cmp::Reverse,
    num::NonZeroUsize,
    rc::Rc,
};

const SORT_BUTTON: &str = "review-sort";
const SCOPE_BUTTON: &str = "review-scope";
const SEARCH: &str = "review-search";
const SEARCH_BUTTON: &str = "review-search-toggle";
const NARROW_WIDTH: f32 = 205.0;

#[derive(PartialEq, Eq)]
pub(super) enum Picker {
    Scope { row: Option<String> },
    Sort,
}

impl Picker {
    pub(super) fn button(&self) -> &'static str {
        match self {
            Self::Scope { .. } => SCOPE_BUTTON,
            Self::Sort => SORT_BUTTON,
        }
    }
}

impl Filter {
    const ALL: [Self; 5] = [Self::All, Self::Team, Self::Mine, Self::Agents, Self::Saved];

    fn option(self) -> (&'static str, &'static str) {
        match self {
            Self::All => ("review-filter/all", "All"),
            Self::Team => ("review-filter/team", "Team"),
            Self::Mine => ("review-filter/mine", "Mine"),
            Self::Agents => ("review-filter/agents", "Agents"),
            Self::Saved => ("review-filter/saved", "Saved"),
        }
    }
}

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Sort {
    #[default]
    Repo,
    Newest,
    Oldest,
    Author,
}

impl Sort {
    const ALL: [Self; 4] = [Self::Repo, Self::Newest, Self::Oldest, Self::Author];

    fn option_key(self) -> &'static str {
        match self {
            Self::Repo => "review-sort/repository",
            Self::Newest => "review-sort/newest",
            Self::Oldest => "review-sort/oldest",
            Self::Author => "review-sort/author",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Repo => Self::Newest,
            Self::Newest => Self::Oldest,
            Self::Oldest => Self::Author,
            Self::Author => Self::Repo,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Repo => "By repository",
            Self::Newest => "Newest first",
            Self::Oldest => "Oldest first",
            Self::Author => "By author",
        }
    }

    fn short_label(self) -> &'static str {
        match self {
            Self::Repo => "Repo",
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Author => "Author",
        }
    }
}

enum QueueRow {
    Group(String, String, (usize, usize)),
    TeamGroup {
        key: String,
        title: String,
        count: usize,
        author: Option<String>,
    },
    Review(Rc<Entry>),
    Message(String),
}

#[derive(Clone, Copy)]
enum Move {
    Previous,
    Next,
    First,
    Last,
    Lane { forward: bool, wrap: bool },
}

impl Move {
    fn read(event: &KeyEvent, searching: bool) -> Option<Self> {
        if !searching && event.key == Key::Tab {
            if event.mods == Default::default() {
                return Some(Self::Lane {
                    forward: true,
                    wrap: false,
                });
            }
            if event.mods
                == (rune::Mods {
                    shift: true,
                    ..Default::default()
                })
            {
                return Some(Self::Lane {
                    forward: false,
                    wrap: false,
                });
            }
        }
        if event.mods != Default::default() {
            return None;
        }
        match &event.key {
            Key::Up => Some(Self::Previous),
            Key::Down => Some(Self::Next),
            Key::Home if !searching => Some(Self::First),
            Key::Enter if searching => Some(Self::First),
            Key::End if !searching => Some(Self::Last),
            Key::Left if !searching => Some(Self::Lane {
                forward: false,
                wrap: true,
            }),
            Key::Right if !searching => Some(Self::Lane {
                forward: true,
                wrap: true,
            }),
            Key::Text(text) if !searching && text == "j" => Some(Self::Next),
            Key::Text(text) if !searching && text == "k" => Some(Self::Previous),
            Key::Text(text) if !searching && text == "h" => Some(Self::Lane {
                forward: false,
                wrap: true,
            }),
            Key::Text(text) if !searching && text == "l" => Some(Self::Lane {
                forward: true,
                wrap: true,
            }),
            _ => None,
        }
    }
}

fn is_row_key(key: &str) -> bool {
    ["review-pr/", "review-saved/", "review-worktree/"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

pub(crate) fn owns_focus(key: &str) -> bool {
    matches!(
        key,
        SEARCH
            | SEARCH_BUTTON
            | "review-sort"
            | SCOPE_BUTTON
            | "review-clear-author"
            | "review-refresh"
            | "review-show-snoozed"
            | "review-show-held-by-bot"
            | "resize-review-queue"
    ) || is_row_key(key)
        || key.starts_with("review-author/")
        || key.starts_with("review-group-author/")
        || key.starts_with("review-filter/")
}

pub(super) fn sync_hint_focus(s: &mut State, tx: &Tx) -> bool {
    let focused = tx.focused().filter(|key| {
        s.heading_focus == Some(crate::journal::Panel::Queue)
            && !crate::command_ui::workspace_overlay_open(s)
            && (*key == SEARCH || is_row_key(key))
    });
    if s.review.queue_hint_focus.as_deref() == focused {
        return false;
    }
    s.review.queue_hint_focus = focused.map(str::to_owned);
    true
}

#[derive(Default)]
pub(super) struct QueueCache(RefCell<CachedQueue>);

#[derive(Default)]
struct CachedQueue {
    plan: Option<Rc<Plan>>,
    pulls: Option<PullCache>,
}

struct PullCache {
    feed: u64,
    entries: Vec<CachedPull>,
}

#[derive(Default)]
struct CachedPull {
    search_fields: OnceCell<Vec<String>>,
    flat: OnceCell<Rc<Entry>>,
    grouped: OnceCell<Rc<Entry>>,
}

#[derive(Hash, PartialEq, Eq)]
struct PlanVersion {
    feed: u64,
    filter: Filter,
    sort: Sort,
    show_snoozed: bool,
    show_held_by_bot: bool,
    author: Option<String>,
    query: Search,
    empty_message: Option<&'static str>,
}

struct Plan {
    version: PlanVersion,
    rows: Vec<QueueRow>,
    selectable: Vec<usize>,
    lanes: Vec<usize>,
}

impl Plan {
    fn new(version: PlanVersion, rows: Vec<QueueRow>) -> Self {
        let mut selectable = Vec::new();
        let mut lanes = Vec::new();
        let mut previous = None;
        for (index, row) in rows.iter().enumerate() {
            if let QueueRow::Review(entry) = row {
                if previous != Some(entry.lane) {
                    lanes.push(selectable.len());
                    previous = Some(entry.lane);
                }
                selectable.push(index);
            }
        }
        Self {
            version,
            rows,
            selectable,
            lanes,
        }
    }

    fn entry(&self, index: usize) -> Option<&Entry> {
        self.rows[*self.selectable.get(index)?].entry()
    }

    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.selectable
            .iter()
            .filter_map(|&index| self.rows[index].entry())
    }

    fn adjacent_lane(&self, index: usize, forward: bool, wrap: bool) -> Option<usize> {
        let len = self.lanes.len();
        if len < 2 {
            return None;
        }
        let current = self
            .lanes
            .partition_point(|&start| start <= index)
            .checked_sub(1)?;
        let next = match (forward, wrap) {
            (true, true) => (current + 1) % len,
            (false, true) => (current + len - 1) % len,
            (true, false) => current + 1,
            (false, false) => current.checked_sub(1)?,
        };
        self.lanes.get(next).copied()
    }
}

fn projection(r: &ReviewState) -> Rc<Plan> {
    let query = Search::new(&r.query.text);
    let version = PlanVersion {
        feed: r.feed_version,
        filter: r.filter,
        sort: r.sort,
        show_snoozed: r.show_snoozed,
        show_held_by_bot: r.show_held_by_bot,
        author: r.author_filter.clone(),
        empty_message: empty_message(r, &query),
        query,
    };
    let mut cached = r.queue_cache.0.borrow_mut();
    if let Some(plan) = cached.plan.as_ref()
        && plan.version == version
    {
        return Rc::clone(plan);
    }
    let pulls = if matches!(r.filter, Filter::All | Filter::Team | Filter::Mine) {
        if cached
            .pulls
            .as_ref()
            .is_none_or(|terms| terms.feed != version.feed)
        {
            cached.pulls = Some(PullCache {
                feed: version.feed,
                entries: (0..r.feed.pulls.len())
                    .map(|_| CachedPull::default())
                    .collect(),
            });
        }
        cached.pulls.as_ref()
    } else {
        None
    };
    let rows = plan(r, &version, pulls);
    let plan = Rc::new(Plan::new(version, rows));
    cached.plan = Some(Rc::clone(&plan));
    plan
}

fn reveal(tx: &mut Tx, key: String, keyboard: bool) {
    tx.focus_when_shown(&key, keyboard);
    tx.scroll_into_view_in("review-list", key);
}

pub(super) struct Cursor {
    index: usize,
    key: String,
    keyboard: bool,
}

impl Cursor {
    pub(super) fn capture(s: &State, tx: &Tx, follow_selected: bool) -> Option<Self> {
        if !s.review.open || !s.review.queue_visible() || s.show_notifications || s.review.pending {
            return None;
        }
        let focused = tx.focused();
        if !follow_selected && !focused.is_some_and(is_row_key) {
            return None;
        }
        let selected = s.review.selection.as_ref()?;
        let plan = projection(&s.review);
        let (index, entry) = plan.entries().enumerate().find(|(_, entry)| {
            (follow_selected || focused == Some(entry.key.as_str()))
                && entry.selection.matches(selected)
        })?;
        Some(Self {
            key: entry.key.clone(),
            index,
            keyboard: tx.focus_visible(),
        })
    }

    pub(super) fn restore(self, s: &mut State, tx: &mut Tx) {
        let plan = projection(&s.review);
        if let Some(index) = plan.entries().position(|entry| entry.key == self.key) {
            if index != self.index {
                reveal(tx, self.key, self.keyboard);
            }
            return;
        }
        let next = plan.entry(self.index).or_else(|| plan.entries().last());
        if let Some(entry) = next {
            s.select_review(entry.selection.clone().into());
            reveal(tx, entry.key.clone(), self.keyboard);
        } else {
            focus_filter_control(s, tx, self.keyboard);
        }
    }
}

fn selected_row(s: &State) -> Option<String> {
    let selected = s.review.selection.as_ref()?;
    projection(&s.review)
        .entries()
        .find(|entry| entry.selection.matches(selected))
        .map(|entry| entry.key.clone())
}

pub(super) fn reveal_selected(s: &State, tx: &mut Tx) -> bool {
    if let Some(key) = selected_row(s) {
        tx.scroll_into_view_in("review-list", key);
        true
    } else {
        false
    }
}

pub(super) fn focus(s: &mut State, tx: &mut Tx) {
    if s.compact_layout {
        s.compact_review_pane = super::CompactPane::Queue;
    }
    if let Some(key) = selected_row(s) {
        reveal(tx, key, true);
    } else {
        focus_filter_control(s, tx, false);
    }
}

fn move_focus(s: &mut State, event: &KeyEvent, tx: &mut Tx, searching: bool) -> bool {
    let Some(direction) = Move::read(event, searching) else {
        return false;
    };
    let plan = projection(&s.review);
    let Some(last) = plan.selectable.len().checked_sub(1) else {
        return false;
    };
    let current = tx
        .focused()
        .and_then(|focused| plan.entries().position(|entry| entry.key == focused));
    let next = match direction {
        Move::First => 0,
        Move::Last => last,
        Move::Previous => current.map_or(last, |index| index.saturating_sub(1)),
        Move::Next => current.map_or(0, |index| (index + 1).min(last)),
        Move::Lane { forward, wrap } => {
            let Some(next) = current.and_then(|index| plan.adjacent_lane(index, forward, wrap))
            else {
                return false;
            };
            next
        }
    };
    let Some(entry) = plan.entry(next) else {
        return false;
    };
    if searching {
        s.review.query_open = false;
    }
    s.select_review(entry.selection.clone().into());
    if s.compact_layout {
        s.compact_review_pane = super::CompactPane::Queue;
    }
    reveal(tx, entry.key.clone(), true);
    true
}

impl QueueRow {
    fn entry(&self) -> Option<&Entry> {
        match self {
            Self::Review(entry) => Some(entry.as_ref()),
            _ => None,
        }
    }

    fn key(&self) -> &str {
        match self {
            Self::Group(key, ..) | Self::TeamGroup { key, .. } => key,
            Self::Review(entry) => &entry.key,
            Self::Message(_) => "review-list-empty",
        }
    }

    fn view(&self, s: &State, touch: bool) -> El {
        match self {
            Self::Group(key, title, count) if key == "review-group/team" => {
                let sort = s.review.sort;
                let narrow = super::sizing::width(s) < NARROW_WIDTH;
                let caption = if narrow {
                    sort.short_label()
                } else {
                    sort.label()
                };
                group(if narrow { "Team" } else { title }, *count)
                    .label(title)
                    .child(el().grow(1.0))
                    .child(
                        chrome_button(
                            SORT_BUTTON,
                            caption,
                            s.review.picker == Some(Picker::Sort),
                            |s, tx| {
                                s.review.picker = Some(Picker::Sort);
                                tx.focus_when_shown(s.review.sort.option_key(), tx.by_keys());
                            },
                        )
                        .label(format!("Sort Team pull requests. {}", sort.label()))
                        .help(format!("Sort Team pull requests · {}", sort.label()))
                        .h(crate::ui::controls::target_size(touch, 24.0))
                        .gap(4.0)
                        .expanded(s.review.picker == Some(Picker::Sort))
                        .press_on_return()
                        .shortcut_hint("b from a Team PR")
                        .child(text("▾").font(font(10.0, 500.0)).color(color(theme::MUTED))),
                    )
            }
            Self::Group(key, title, (matched, total))
                if matches!(
                    key.as_str(),
                    "review-group/snoozed" | "review-group/held-by-bot"
                ) =>
            {
                let held = key == "review-group/held-by-bot";
                let (control, shown) = if held {
                    ("review-show-held-by-bot", s.review.show_held_by_bot)
                } else {
                    ("review-show-snoozed", s.review.show_snoozed)
                };
                col().w_full().child(
                    group(title, (*matched, *total))
                        .key(control)
                        .role("button")
                        .label(if matched == total {
                            format!("{title}, {total}")
                        } else {
                            format!("{title}, {matched} of {total}")
                        })
                        .expanded(shown)
                        .focusable(true)
                        .focus_ring(1.0, 0.0, color(theme::LINK))
                        .w_full()
                        .h(crate::ui::controls::target_size(touch, 31.0))
                        .px(4.0)
                        .radius(4.0)
                        .hover(color(theme::BORDER))
                        .on_press_tx(crate::journal::press(
                            if held {
                                "review-held-toggle"
                            } else {
                                "review-snoozed-toggle"
                            },
                            move |s: &mut State, _| {
                                if held {
                                    s.review.show_held_by_bot = !s.review.show_held_by_bot;
                                } else {
                                    s.review.show_snoozed = !s.review.show_snoozed;
                                }
                            },
                        ))
                        .child(el().grow(1.0))
                        .child(
                            text(if shown { "▾" } else { "▸" })
                                .font(crate::ui::type_scale::metadata())
                                .color(color(theme::MUTED))
                                .a11y_hidden(),
                        ),
                )
            }
            Self::Group(key, title, count) => {
                let source = match key.as_str() {
                    "review-group/saved" => Some((FeedSource::Saved, "review-saved-feed-status")),
                    "review-group/agents" => Some((FeedSource::Agents, "review-agent-feed-status")),
                    _ => None,
                };
                group(title, *count).children(
                    source
                        .and_then(|(source, key)| local_feed_status(&s.review, source, key, title)),
                )
            }
            Self::TeamGroup {
                key,
                title,
                count,
                author,
            } => team_group_view(s, key, title, *count, author.as_deref(), touch),
            Self::Review(entry) => entry.view(s),
            Self::Message(value) => {
                use crate::ui::controls::Feedback;
                let kind = if s.review.feed_error.is_some() { Feedback::Error } else { Feedback::Empty };
                kind.row(value).py(8.0)
            }
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct Search(Vec<String>);

impl Search {
    fn new(query: &str) -> Self {
        Self(
            query
                .split_whitespace()
                .map(|word| word.trim_start_matches('@').to_lowercase())
                .filter(|word| !word.is_empty())
                .collect(),
        )
    }

    fn matches<'a>(&self, terms: impl IntoIterator<Item = &'a str>) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let terms: Vec<String> = terms.into_iter().map(str::to_lowercase).collect();
        self.matches_terms(&terms)
    }

    fn matches_terms(&self, terms: &[String]) -> bool {
        self.0
            .iter()
            .all(|word| terms.iter().any(|value| value.contains(word)))
    }
}

impl PullCache {
    fn matches(&self, search: &Search, index: usize, pull: &Pull) -> bool {
        search.0.is_empty()
            || search.matches_terms(
                self.entries[index]
                    .search_fields
                    .get_or_init(|| Self::normalize(pull)),
            )
    }

    fn row(&self, index: usize, pull: &Pull, grouped: bool) -> QueueRow {
        let item = &self.entries[index];
        let row = if grouped { &item.grouped } else { &item.flat };
        QueueRow::Review(Rc::clone(
            row.get_or_init(|| Rc::new(pr_entry(pull, grouped))),
        ))
    }

    fn normalize(pull: &Pull) -> Vec<String> {
        let status = super::status::PullStatus::new(pull).parts();
        [pull.key.as_str(), pull.title.as_str(), pull.author.as_str()]
            .into_iter()
            .chain(
                pull.labels
                    .names
                    .iter()
                    .chain(&pull.reasons)
                    .map(String::as_str),
            )
            .chain(pull.bot_note.as_deref())
            .chain(status.iter().flatten().map(|part| part.text.as_ref()))
            .map(str::to_lowercase)
            .collect()
    }
}

fn pr_entry(pull: &Pull, grouped_by_repo: bool) -> Entry {
    let split_status = super::status::PullStatus::new(pull);
    let (status, tone) = if pull.held_by_bot {
        (
            pull.bot_note
                .as_deref()
                .unwrap_or("Waiting for the review bot")
                .to_owned(),
            RowTone::Dimmed,
        )
    } else if let Some(until) = &pull.snoozed_until {
        (format!("Snoozed to {until}"), RowTone::Dimmed)
    } else if pull.lane == Lane::Team {
        let reasons = pull.reasons.iter().map(|reason| match reason.as_str() {
            "Assigned to you" => "Assigned".into(),
            "Review requested" => "Requested".into(),
            "New activity since your review" => "New since your review".into(),
            reason => reason.replace("Team request · ", "Team "),
        });
        let bot_note = pull
            .bot_note
            .as_deref()
            .filter(|note| !note.starts_with("Bot labels:"));
        let status = reasons
            .chain(bot_note.map(str::to_owned))
            .collect::<Vec<_>>();
        (status.join(" · "), RowTone::Team)
    } else if pull.unanswered == Some(0) && !split_status.described() {
        ("No new comments".into(), RowTone::Muted)
    } else if pull.draft && pull.decision == "CHANGES_REQUESTED" {
        ("Draft".into(), RowTone::Muted)
    } else {
        (String::new(), RowTone::Muted)
    };
    Entry {
        key: format!("review-pr/{}", pull.key),
        title: pull.title.clone(),
        reference: if grouped_by_repo {
            format!("#{}", pull.number)
        } else {
            pull.key.rsplit('/').next().unwrap_or(&pull.key).to_owned()
        },
        status,
        split_status: Some(split_status),
        labels: if pull.lane == Lane::Team {
            pull.labels.clone()
        } else {
            Default::default()
        },
        review_gate_label: pull
            .review_gate_label
            .as_ref()
            .and_then(|gate| pull.labels.names.iter().position(|name| name == gate))
            .and_then(|index| NonZeroUsize::new(index + 1)),
        byline: (pull.lane == Lane::Team && !pull.author.is_empty()).then(|| pull.author.clone()),
        updated: pull.updated_at,
        lane: if pull.lane == Lane::Team {
            Filter::Team
        } else {
            Filter::Mine
        },
        tone,
        selection: QueueSelection::Pull(pull.key.clone()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TeamSection {
    Active,
    Snoozed,
    Held,
}

impl TeamSection {
    fn of(pull: &Pull) -> Self {
        if pull.held_by_bot {
            Self::Held
        } else if pull.snoozed_until.is_some() {
            Self::Snoozed
        } else {
            Self::Active
        }
    }
}

fn pull_rows(
    r: &ReviewState,
    search: &Search,
    cache: &PullCache,
    lane: Lane,
    rows: &mut Vec<QueueRow>,
) -> usize {
    let (filter, key, title) = if lane == Lane::Team {
        (Filter::Team, "team", "Team PRs")
    } else {
        (Filter::Mine, "mine", "My PRs")
    };
    if r.filter != Filter::All && r.filter != filter {
        return 0;
    }
    let candidates = r
        .feed
        .pulls
        .iter()
        .enumerate()
        .filter(|(_, pull)| pull.lane == lane);
    let mut totals = [0; 3];
    for (_, pull) in candidates.clone() {
        totals[TeamSection::of(pull) as usize] += 1;
    }
    if totals == [0; 3] {
        return 0;
    }
    let author = r.author_filter.as_deref().filter(|_| lane == Lane::Team);
    let mut visible: Vec<_> = candidates
        .filter(|(_, pull)| author.is_none_or(|author| pull.author.eq_ignore_ascii_case(author)))
        .filter(|(index, pull)| cache.matches(search, *index, pull))
        .collect();
    let active = visible
        .iter()
        .filter(|(_, pull)| TeamSection::of(pull) == TeamSection::Active)
        .count();
    rows.push(QueueRow::Group(
        format!("review-group/{key}"),
        title.into(),
        (active, totals[TeamSection::Active as usize]),
    ));
    if lane == Lane::Mine {
        visible.sort_by_key(|(_, pull)| {
            let news = pull.unanswered.is_some_and(|count| count > 0)
                || matches!(pull.decision.as_str(), "APPROVED" | "CHANGES_REQUESTED");
            (Reverse(news), Reverse(pull.updated.as_str()))
        });
        let count = visible.len();
        rows.extend(
            visible
                .into_iter()
                .map(|(index, pull)| cache.row(index, pull, false)),
        );
        return count;
    }
    match r.sort {
        Sort::Repo => visible.sort_by_key(|(_, pull)| {
            let priority = r
                .feed
                .repositories
                .iter()
                .position(|repo| repo == &pull.repository);
            (
                priority.unwrap_or(usize::MAX),
                pull.repository.as_str(),
                Reverse(pull.updated.as_str()),
            )
        }),
        Sort::Author => visible.sort_by_cached_key(|(_, pull)| {
            (
                pull.author.is_empty(),
                pull.author.to_lowercase(),
                Reverse(pull.updated.as_str()),
            )
        }),
        Sort::Newest => visible.sort_by_key(|(_, pull)| Reverse(pull.updated.as_str())),
        Sort::Oldest => visible.sort_by_key(|(_, pull)| pull.updated.as_str()),
    }
    visible.sort_by_key(|(_, pull)| TeamSection::of(pull));
    let mut next = 0;
    let mut count = 0;
    for section in [TeamSection::Active, TeamSection::Snoozed, TeamSection::Held] {
        let start = next;
        next += visible[start..].partition_point(|(_, pull)| TeamSection::of(pull) == section);
        let section_rows = &visible[start..next];
        let (enabled, name) = match section {
            TeamSection::Active => (true, "team"),
            TeamSection::Snoozed => (r.show_snoozed, "snoozed"),
            TeamSection::Held => (r.show_held_by_bot, "held-by-bot"),
        };
        if section != TeamSection::Active && !section_rows.is_empty() {
            rows.push(QueueRow::Group(
                format!("review-group/{name}"),
                if section == TeamSection::Held {
                    "Held by bot"
                } else {
                    "Snoozed"
                }
                .into(),
                (section_rows.len(), totals[section as usize]),
            ));
        }
        count += section_rows.len();
        if enabled {
            grouped_team_rows(r.sort, name, section_rows, cache, rows);
        }
    }
    count
}

fn grouped_team_rows(
    sort: Sort,
    name: &str,
    pulls: &[(usize, &Pull)],
    cache: &PullCache,
    rows: &mut Vec<QueueRow>,
) {
    if matches!(sort, Sort::Newest | Sort::Oldest) {
        rows.extend(
            pulls
                .iter()
                .map(|&(index, pull)| cache.row(index, pull, false)),
        );
        return;
    }

    for group in pulls.chunk_by(|(_, left), (_, right)| match sort {
        Sort::Repo => left.repository == right.repository,
        _ => left.author.eq_ignore_ascii_case(&right.author),
    }) {
        let first = group[0].1;
        let (key, title, author) = match sort {
            Sort::Repo => (first.repository.clone(), first.repository.clone(), None),
            _ if first.author.is_empty() => (String::new(), "Unknown author".into(), None),
            _ => (
                first.author.to_ascii_lowercase(),
                format!("@{}", first.author),
                Some(first.author.clone()),
            ),
        };
        rows.push(QueueRow::TeamGroup {
            key: format!("review-{name}-group/{key}"),
            title,
            count: group.len(),
            author,
        });
        rows.extend(
            group
                .iter()
                .map(|&(index, pull)| cache.row(index, pull, sort == Sort::Repo)),
        );
    }
}

fn plan(r: &ReviewState, version: &PlanVersion, pulls: Option<&PullCache>) -> Vec<QueueRow> {
    let search = &version.query;
    let mut rows = Vec::new();
    let mut count = pulls.map_or(0, |cache| {
        pull_rows(r, search, cache, Lane::Team, &mut rows)
            + pull_rows(r, search, cache, Lane::Mine, &mut rows)
    });
    if matches!(r.filter, Filter::All | Filter::Agents)
        && (!r.feed.agent_reviews.is_empty()
            || r.feed.errors_for(FeedSource::Agents).next().is_some())
    {
        let total = r.feed.agent_reviews.len();
        let agents: Vec<_> = r
            .feed
            .agent_reviews
            .iter()
            .filter(|entry| search.matches([entry.title.as_str(), &entry.branch, &entry.worktree]))
            .collect();
        count += agents.len();
        rows.push(QueueRow::Group(
            "review-group/agents".into(),
            "Agent reviews".into(),
            (agents.len(), total),
        ));
        rows.extend(agents.into_iter().map(|entry| {
            QueueRow::Review(Rc::new(Entry {
                key: format!("review-worktree/{}", entry.slug),
                title: entry.title.clone(),
                reference: entry.branch.clone(),
                status: worktree_status(entry),
                split_status: None,
                labels: Default::default(),
                review_gate_label: None,
                byline: None,
                updated: None,
                lane: Filter::Agents,
                tone: if entry.health == "current" {
                    RowTone::Muted
                } else {
                    RowTone::Blocked
                },
                selection: QueueSelection::Worktree(entry.slug.clone()),
            }))
        }));
    }
    if matches!(r.filter, Filter::All | Filter::Saved)
        && (!r.feed.registry.is_empty() || r.feed.errors_for(FeedSource::Saved).next().is_some())
    {
        let total = r.feed.registry.len();
        let saved: Vec<_> = r
            .feed
            .registry
            .iter()
            .filter_map(|entry| {
                let title = r
                    .feed
                    .pulls
                    .iter()
                    .find(|p| p.key == entry.key)
                    .map_or(entry.key.as_str(), |pull| pull.title.as_str());
                search
                    .matches([&*entry.key, &*entry.slug, title])
                    .then_some((entry, title))
            })
            .collect();
        count += saved.len();
        rows.push(QueueRow::Group(
            "review-group/saved".into(),
            "Saved reviews".into(),
            (saved.len(), total),
        ));
        rows.extend(saved.into_iter().map(|(entry, title)| {
            QueueRow::Review(Rc::new(Entry {
                key: format!("review-saved/{}", entry.slug),
                title: title.into(),
                reference: entry.key.clone(),
                status: if entry.active { "Active" } else { "" }.into(),
                split_status: None,
                labels: Default::default(),
                review_gate_label: None,
                byline: None,
                updated: None,
                lane: Filter::Saved,
                tone: if entry.active {
                    RowTone::Done
                } else {
                    RowTone::Muted
                },
                selection: QueueSelection::Saved {
                    key: entry.key.clone(),
                    slug: entry.slug.clone(),
                },
            }))
        }));
    }
    if count == 0 && let Some(message) = version.empty_message {
        rows.push(QueueRow::Message(message.into()));
    }
    rows
}

fn empty_message(r: &ReviewState, search: &Search) -> Option<&'static str> {
    let source = match r.filter {
        Filter::All | Filter::Team | Filter::Mine => FeedSource::GitHub,
        Filter::Agents => FeedSource::Agents,
        Filter::Saved => FeedSource::Saved,
    };
    let refreshing = if r.filter == Filter::All {
        r.feed.refreshing
    } else {
        r.feed.refreshing_for(source)
    };
    if refreshing || pull_reference(&r.query.text).is_some() {
        return None;
    }
    if r.feed_error.is_some() {
        return Some("Couldn’t load reviews from Collie HQ.");
    }
    if !r.feed_received || r.feed.errors_for(source).next().is_some() {
        return None;
    }
    Some(if !search.0.is_empty() || r.author_filter.is_some() {
        "No reviews match this view."
    } else {
        match r.filter {
            Filter::Agents => "No agent reviews yet.",
            Filter::Saved => "No saved reviews yet.",
            _ if r.feed.repositories.is_empty() => {
                "Add repositories to review.json on the Collie HQ host."
            }
            _ => "No open pull requests in this scope.",
        }
    })
}

fn feed_list(s: &State, width: f32, touch: bool) -> El {
    let layout = projection(&s.review);
    let row_layout = (
        &layout.version,
        touch,
        width < entry::COMPACT_WIDTH,
        width < entry::AUTHOR_WIDTH,
        s.review.picker == Some(Picker::Sort),
    );
    memo(
        "review-list-content",
        (row_layout, s.command.interface_theme()),
        || {
            let keys = Rc::clone(&layout);
            let view = Rc::clone(&layout);
            col()
                .w_full()
                .gap(6.0)
                .padding(12.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    layout.rows.len(),
                    54.0,
                    move |_: &State, i| keys.rows[i].key().to_owned().into(),
                    move |s: &State, i| view.rows[i].view(s, touch),
                )
                .virtual_rows_version(row_layout)
        },
    )
}

fn filter_visible(r: &ReviewState) -> bool {
    r.query_open || !r.query.text.is_empty()
}

pub(super) fn focus_filter_control(s: &mut State, tx: &mut Tx, by_keys: bool) {
    if filter_visible(&s.review) {
        s.review.query_open = true;
        tx.focus_when_shown(SEARCH, by_keys);
    } else {
        tx.focus_when_shown(SEARCH_BUTTON, by_keys);
    }
}

fn show_filter(s: &mut State, tx: &mut Tx) {
    s.review.query_open = true;
    focus_filter_control(s, tx, true);
}

fn paste_search(s: &mut State, content: &str, tx: &mut Tx) -> bool {
    if tx.focused() != Some(SEARCH_BUTTON) || !s.review.open || !s.review.queue_visible() {
        return false;
    }
    let content = content.trim();
    if !content.is_empty() {
        s.review.query = TextEdit::new(content.replace(['\r', '\n'], " "));
        show_filter(s, tx);
    }
    true
}

fn search_button_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.edit_command() == Some('v') {
        tx.read_clipboard(|s: &mut State, clipboard, tx| {
            paste_search(s, clipboard.text(), tx);
        });
        return true;
    }
    if event.mods == Default::default() {
        match &event.key {
            Key::Text(key) if key == "/" => {
                show_filter(s, tx);
                return true;
            }
            Key::Text(text) if !text.trim().is_empty() => {
                s.review.query = TextEdit::new(text);
                show_filter(s, tx);
                return true;
            }
            Key::Escape => {
                return clear_filter(s, event, tx)
                    || (!crate::system_back::is_back(event) && super::focus_next(s, tx));
            }
            _ => {}
        }
    }
    move_focus(s, event, tx, false)
}

fn search_input(r: &ReviewState, touch: bool) -> El {
    form_field(&r.query)
        .h(crate::ui::controls::target_size(touch, 30.0))
        .w_full()
        .min_w(0.0)
        .key(SEARCH)
        .label("Filter reviews or open a GitHub pull request")
        .placeholder("Filter or paste PR link", color(theme::MUTED))
        .on_edit(|s: &mut State| &mut s.review.query)
        .on_input_key(|s: &mut State, event, tx| {
            if event.key == Key::Enter && event.mods == Default::default() {
                if tx.key_repeat() {
                    return false;
                }
                if open_reference(s, tx) {
                    return true;
                }
            }
            if event.key == Key::Escape && event.mods == Default::default() {
                clear_filter(s, event, tx);
                s.review.query_open = false;
                focus_filter_control(s, tx, true);
                return true;
            }
            move_focus(s, event, tx, true)
        })
}

pub(super) fn view(s: &State, queue_width: f32, touch: bool, short_landscape: bool) -> El {
    let r = &s.review;
    let compact = queue_width < entry::COMPACT_WIDTH;
    let action_size = crate::ui::controls::target_size(touch, 25.0);
    let (_, scope) = r.filter.option();
    let scope_open = matches!(r.picker, Some(Picker::Scope { .. }));
    let filtering = filter_visible(r);
    let inline_filter = short_landscape && filtering;
    let controls = row()
        .items_center()
        .gap(4.0)
        .child(
            text("Queue")
                .key("review-queue-heading")
                .label("Review queue")
                .font(crate::ui::type_scale::heading())
                .color(crate::ui::heading_color(s, crate::journal::Panel::Queue)),
        )
        .children((!inline_filter).then(|| el().grow(1.0)))
        .child(
            chrome_button(SCOPE_BUTTON, scope, scope_open, open_scope)
                .label(format!("Review scope. {scope}"))
                .expanded(scope_open)
                .press_on_return()
                .shortcut_hint("f from a review row")
                .h(action_size)
                .min_w(if touch { action_size } else { 0.0 })
                .px(4.0)
                .gap(3.0)
                .child(text("▾").font(font(10.0, 500.0)).color(color(theme::MUTED))),
        )
        .child(
            chrome_button(SEARCH_BUTTON, "", filtering, show_filter)
                .size(action_size, action_size)
                .px(4.0)
                .label("Filter reviews or open a GitHub pull request")
                .help("Filter reviews or paste a pull request link")
                .expanded(filtering)
                .shortcut_hint("/")
                .press_on_return()
                .on_key(search_button_key)
                .child(search_icon()),
        )
        .child(refresh_control(
            r,
            compact,
            queue_width < NARROW_WIDTH,
            touch,
        ));
    let header_fields = if inline_filter {
        row().items_center()
    } else {
        col()
    };
    let mut header = col()
        .key("review-queue-header")
        .px(if compact { 10.0 } else { 12.0 })
        .py(8.0)
        .gap(6.0)
        .child(header_fields.key("review-queue-header-fields").gap(6.0).child(controls).children(filtering.then(|| {
            let field = search_input(r, touch);
            if inline_filter { field.w(0.0).grow(1.0) } else { field }
        })))
        .children(pull_reference(&r.query.text).map(|key| {
            row().key("review-queue-reference").w_full().child(chip(
                "review-open-reference",
                &format!("Open {key}"),
                false,
                |s, tx| {
                    open_reference(s, tx);
                },
            ))
        }));
    if matches!(r.filter, Filter::All | Filter::Team) {
        let mut options = row().key("review-queue-author-options").min_w(0.0).flex_wrap().gap(6.0).items_center();
        if let Some(author) = &r.author_filter {
            options = options.child(
                chrome_button(
                    "review-clear-author",
                    &format!("@{author} ×"),
                    true,
                    |s, tx| set_author(s, None, tx),
                )
                .label(format!("Clear @{author} filter"))
                .help_when_truncated(author),
            );
        }
        if r.author_filter.is_some() {
            header = header.child(options);
        }
    }
    let loaded = r.feed.updated.is_some()
        || !r.feed.pulls.is_empty()
        || !r.feed.agent_reviews.is_empty()
        || !r.feed.registry.is_empty();
    // Keep cached rows readable during refresh. A local HQ error already
    // occupies a message row and should never be described as a GitHub error.
    let initial = if loaded || r.feed_error.is_some() {
        None
    } else if r.github_feed_delayed()
        && matches!(r.filter, Filter::All | Filter::Team | Filter::Mine)
    {
        Some(crate::ui::controls::Feedback::Error
            .row("Couldn’t load GitHub reviews. Use Refresh to retry."))
    } else if !r.feed_received && pull_reference(&r.query.text).is_none() {
        use crate::ui::controls::Feedback;
        Some(if r.worker.is_some() {
            Feedback::Loading.row("Loading reviews…").key("review-queue-loading")
        } else {
            Feedback::Empty.row("Connect to Collie HQ to see reviews.").key("review-queue-offline")
        })
    } else {
        None
    };
    let contents = col().w_full().children(initial.map(|message| message.px(12.0).pt(10.0)));
    col()
        .key("review-queue")
        .w(queue_width)
        .h_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .padding(1.0)
        .focus_within_ring(1.0, -1.0, color(theme::PANE_FOCUS))
        .child(header)
        .child(divider().key("review-queue-divider"))
        .child(
            col()
                .key("review-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(10.0)
                .scroll_margin(10.0)
                .child(contents.child(feed_list(s, queue_width, touch))),
        )
        .children(footer(s, short_landscape))
}

fn open_reference(s: &mut State, tx: &mut Tx) -> bool {
    let Some(key) = pull_reference(&s.review.query.text) else {
        return false;
    };
    s.review.query = TextEdit::new("");
    s.review.query_open = false;
    crate::ui::Drawer::dismiss_sidebar(s);
    s.open_review_pr(key, tx);
    tx.focus_when_shown(super::detail_tools::BUTTON, true);
    true
}

fn group(title: &str, (shown, total): (usize, usize)) -> El {
    let count = if shown == total {
        total.to_string()
    } else {
        format!("{shown} of {total}")
    };
    row()
        .gap(6.0)
        .items_center()
        .pt(7.0)
        .pb(2.0)
        .min_w(0.0)
        .child(subhead(title).color(color(theme::TEXT)))
        .child(
            text(count)
                .font(font(10.0, 500.0).mono())
                .color(color(theme::MUTED)),
        )
}

fn team_group_view(s: &State, key: &str, title: &str, count: usize, author: Option<&str>, touch: bool) -> El {
    let heading = if let Some(author) = author {
        let selected = s
            .review
            .author_filter
            .as_ref()
            .is_some_and(|active| active.eq_ignore_ascii_case(author));
        let account = author.to_owned();
        chrome_button(
            &format!("review-group-author/{key}"),
            title,
            selected,
            move |s, tx| {
                set_author(s, (!selected).then_some(account.as_str()), tx);
            },
        )
        .label(if selected {
            format!("Clear {title} filter")
        } else {
            format!("Filter Team PRs by {title}")
        })
        .h(crate::ui::controls::target_size(touch, 22.0))
    } else {
        text(title)
            .font(font(11.0, 550.0).mono())
            .color(color(theme::MUTED))
            .min_w(0.0)
            .truncate()
    };
    row()
        .items_center()
        .min_w(0.0)
        .gap(7.0)
        .pt(8.0)
        .pb(1.0)
        .child(heading.help_when_truncated(title))
        .child(
            text(count.to_string())
                .font(font(10.0, 500.0).mono())
                .color(color(theme::MUTED)),
        )
        .child(el().grow(1.0).min_w(12.0).h(1.0).fill(color(theme::BORDER)))
}

pub(super) fn worktree_status(entry: &AgentReview) -> String {
    if entry.health == "current" {
        entry.status.replace('_', " ")
    } else {
        entry.health.replace('_', " ")
    }
}

fn set_author(s: &mut State, author: Option<&str>, tx: &mut Tx) {
    s.review.author_filter = author.map(str::to_owned);
    tx.scroll_to_y("review-list", 0.0);
    show_filter(s, tx);
}

fn toggle_author(s: &mut State, tx: &mut Tx) -> bool {
    let Some(author) = s
        .review
        .selected_pull()
        .filter(|pull| pull.lane == Lane::Team && !pull.author.is_empty())
        .map(|pull| pull.author.clone())
    else {
        return false;
    };
    let already_filtered = s
        .review
        .author_filter
        .as_ref()
        .is_some_and(|active| active.eq_ignore_ascii_case(&author));
    s.review.author_filter = (!already_filtered).then_some(author);
    focus(s, tx);
    true
}

fn clear_filter(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Default::default() {
        return false;
    }
    if !s.review.query.text.is_empty() {
        s.review.query = TextEdit::new("");
        s.review.query_open = false;
        tx.scroll_to_y("review-list", 0.0);
        true
    } else if s.review.author_filter.is_some() {
        set_author(s, None, tx);
        true
    } else {
        false
    }
}

fn refresh(s: &mut State) -> bool {
    let Some(worker) = &s.review.worker else {
        return false;
    };
    if let Err(error) = worker.send(Action::Refresh) {
        s.review.feed_error = Some(error.to_string());
    }
    true
}

fn cycle_sort(s: &mut State, tx: &mut Tx) {
    let from_button = tx.focused() == Some(SORT_BUTTON);
    let sort = s.review.sort.next();
    apply_sort(s, sort);
    if !from_button {
        focus(s, tx);
    } else {
        tx.scroll_to_y("review-list", 0.0);
    }
}

fn apply_sort(s: &mut State, sort: Sort) {
    if s.review.sort != sort {
        s.review.sort = sort;
        crate::command_ui::CommandView::save_review_sort(s, sort);
    }
}

fn open_scope(s: &mut State, tx: &mut Tx) {
    s.review.picker = Some(Picker::Scope {
        row: tx
            .focused()
            .filter(|key| is_row_key(key))
            .map(str::to_owned),
    });
    tx.focus_when_shown(s.review.filter.option().0, tx.by_keys());
}

fn close_picker(s: &mut State, tx: &mut Tx) {
    if let Some(picker) = s.review.picker.take() {
        tx.focus_when_shown(picker.button(), tx.by_keys());
    }
}

fn dismiss_picker(s: &mut State, tx: &mut Tx) {
    let Some(picker) = s.review.picker.take() else {
        return;
    };
    if let Picker::Scope { row: Some(key) } = &picker
        && tx.by_keys()
        && projection(&s.review)
            .entries()
            .any(|entry| &entry.key == key)
    {
        reveal(tx, key.clone(), true);
    } else {
        tx.focus_when_shown(picker.button(), tx.by_keys());
    }
}

pub(crate) fn picker(s: &State, content_height: f32, touch: bool) -> Option<El> {
    let review = &s.review;
    let picker = review.picker.as_ref()?;
    if !review.open
        || !review.queue_visible()
        || (*picker == Picker::Sort && !matches!(review.filter, Filter::All | Filter::Team))
        || s.show_notifications
        || s.epic.open
        || s.today.open
    {
        return None;
    }
    let (key, heading) = match picker {
        Picker::Scope { .. } => ("review-scope-options", "Review scope"),
        Picker::Sort => ("review-sort-options", "Sort Team pull requests"),
    };
    let menu = anchored_menu(key, heading, picker.button());
    let menu = if touch {
        let (side, align) = if content_height <= crate::ui::SHORT_WORKSPACE_HEIGHT {
            (Side::Left, Align::Start)
        } else {
            (Side::Bottom, Align::End)
        };
        menu.anchored_fit(picker.button(), side, align, 4.0)
            .anchored_in("review-queue")
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .scroll_edge_fade(8.0)
    } else {
        menu
    };
    let row_height = crate::ui::controls::target_size(touch, 28.0);
    let menu = menu
        .modal_tx(true, dismiss_picker)
        .w(150.0);
    Some(match picker {
        Picker::Scope { .. } => menu.children(Filter::ALL.map(|filter| {
            let (key, title) = filter.option();
            let selected = review.filter == filter;
            menu_item(key, title, selected, move |s, tx| {
                if s.review.filter != filter {
                    s.review.filter = filter;
                    if !reveal_selected(s, tx) {
                        tx.scroll_to_y("review-list", 0.0);
                    }
                }
                close_picker(s, tx);
            })
            .h(row_height)
            .focus_selected(selected)
        })),
        Picker::Sort => menu.children(Sort::ALL.map(|sort| {
            let selected = review.sort == sort;
            menu_item(sort.option_key(), sort.label(), selected, move |s, tx| {
                apply_sort(s, sort);
                tx.scroll_to_y("review-list", 0.0);
                close_picker(s, tx);
            })
            .h(row_height)
            .focus_selected(selected)
        })),
    })
}

fn status_details(item: El, status: &str, details: String) -> El {
    item.role("status")
        .label(format!("{status}. {details}"))
        .help(details)
}

fn local_feed_status(r: &ReviewState, source: FeedSource, key: &str, title: &str) -> Option<El> {
    let details = r.feed.errors_for(source).collect::<Vec<_>>().join("\n");
    if details.is_empty() {
        return None;
    }
    Some(status_details(
        text("Delayed")
            .key(key)
            .font(font(10.5, 500.0))
            .color(color(theme::WORKING)),
        &format!("{title} delayed"),
        details,
    ))
}

fn feed_status(r: &ReviewState) -> Option<(String, theme::Role)> {
    let local = match r.filter {
        Filter::Saved => Some(FeedSource::Saved),
        Filter::Agents => Some(FeedSource::Agents),
        Filter::All | Filter::Team | Filter::Mine => None,
    };
    if let Some(source) = local {
        return r
            .feed
            .refreshing_for(source)
            .then(|| ("Checking…".into(), theme::MUTED));
    }
    Some(if r.feed_error.is_some() {
        ("HQ delayed".into(), theme::BLOCKED)
    } else if r.github_feed_delayed() {
        ("GitHub delayed".into(), theme::BLOCKED)
    } else if r.feed.refreshing_for(FeedSource::GitHub) {
        ("Checking…".into(), theme::MUTED)
    } else if let Some(time) = &r.feed.resumes_at {
        (format!("Paused until {time}"), theme::WORKING)
    } else if r.feed.repositories.is_empty() && r.feed.sources.is_some() {
        ("No repositories".into(), theme::MUTED)
    } else if let Some(age) = r
        .feed
        .updated
        .and_then(|updated| relative_age(updated, unix_time()))
    {
        let status = if age == "now" {
            "Just updated".into()
        } else {
            format!("Updated {age}")
        };
        (status, theme::MUTED)
    } else if r.worker.is_none() && !r.feed_received {
        ("Offline".into(), theme::MUTED)
    } else {
        ("Waiting for feed".into(), theme::MUTED)
    })
}

fn queue_freshness(r: &ReviewState, status: &str, tone: theme::Role) -> El {
    let item = text(status)
        .key("review-feed-status")
        .font(font(10.5, 500.0))
        .color(color(tone))
        .min_w(0.0)
        .truncate();
    if tone == theme::BLOCKED {
        let details = r.github_feed_errors().collect::<Vec<_>>().join("\n");
        status_details(item, status, details)
    } else {
        item.help_when_truncated(status)
    }
}

fn refresh_control(r: &ReviewState, compact: bool, narrow: bool, touch: bool) -> El {
    let status = feed_status(r);
    let icon_only = narrow || (compact && (touch || status.is_none()));
    let min_width = crate::ui::controls::target_size(touch, 25.0);
    let mut control = row()
        .key("review-refresh")
        .role("button")
        .label("Refresh review queue")
        .shortcut_hint("g from a review row")
        .focusable(true)
        .press_on_return()
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .w(if icon_only { min_width } else { 110.0 })
        .min_w(min_width)
        .shrink()
        .h(crate::ui::controls::target_size(touch, 24.0))
        .px(6.0)
        .gap(6.0)
        .items_center()
        .radius(4.0)
        .hover(color(theme::BORDER))
        .on_press_tx(crate::journal::press("review-refresh", |s, _| {
            refresh(s);
        }));
    control = if touch && icon_only {
        control.justify_center()
    } else {
        control.justify_end()
    };
    if icon_only {
        if let Some((status, tone)) = &status {
            let label = format!("Refresh review queue. {status}");
            let help = if *tone == theme::BLOCKED {
                format!(
                    "{label}\n{}",
                    r.github_feed_errors().collect::<Vec<_>>().join("\n")
                )
            } else {
                label.clone()
            };
            control = control.label(label).help(help);
        }
    } else {
        let label = status.as_ref().map_or_else(
            || label("Refresh"),
            |(status, tone)| queue_freshness(r, status, *tone),
        );
        control = control.child(label.min_w(0.0).shrink());
    }
    if r.worker.is_none() {
        control = control
            .disabled(true)
            .label("Refresh unavailable while disconnected")
            .help("Connect to Collie HQ to refresh reviews.");
    }
    control.child(
        text("↻")
            .font(font(13.0, 600.0))
            .opacity(if r.worker.is_none() { 0.45 } else { 1.0 })
            .color(color(
                status.as_ref().map_or(theme::MUTED, |(_, tone)| *tone),
            ))
            .a11y_hidden(),
    )
}

fn contextual_hints(s: &State) -> Option<El> {
    let r = &s.review;
    let focused = r.queue_hint_focus.as_deref()?;
    let plan = projection(r);
    let has_rows = !plan.selectable.is_empty();
    let mut commands = Vec::with_capacity(5);
    if focused == SEARCH {
        if pull_reference(&r.query.text).is_some() {
            commands.push(("↵", "Open PR"));
        } else if has_rows {
            commands.push(("↵", "First match"));
        }
        if has_rows {
            commands.push(("↑↓", "Rows"));
        }
    } else {
        let focused = plan.entries().find(|entry| entry.key == focused)?;
        commands.push(("↵", "Open"));
        if plan.selectable.len() > 1 {
            commands.push(("↑↓", "Rows"));
        }
        let worktree = match &focused.selection {
            QueueSelection::Worktree(slug) => r.feed.agent_reviews.iter().find(|r| &r.slug == slug),
            _ => None,
        };
        match worktree.filter(|entry| entry.revision.is_some()) {
            Some(entry) => {
                if entry.kind.as_deref() == Some("legacy") {
                    commands.push(("A", "Approve"));
                }
                commands.push(("X X", "Remove"));
            }
            None => commands.push(("T", "tuicr")),
        }
        if plan.lanes.len() > 1 {
            commands.push(("←→", "Lanes"));
        }
    }
    let escape = if !r.query.text.is_empty() || r.author_filter.is_some() {
        "Clear the filter"
    } else if focused == SEARCH {
        "Close the filter"
    } else {
        "Move focus to the next Review pane"
    };
    crate::ui::key_hints(s, "review-key-hints", &commands, escape)
}

fn footer(s: &State, short_landscape: bool) -> Option<El> {
    let hints = (!short_landscape).then(|| contextual_hints(s)).flatten();
    let github = !matches!(s.review.filter, Filter::Saved | Filter::Agents);
    let omitted = if github {
        s.review.feed.omitted_pulls
    } else {
        0
    };
    let coverage = (github && !s.review.feed.search_limits.is_empty()).then(|| {
        let summary = "Partial GitHub search results";
        status_details(
            label(summary)
                .key("review-search-coverage")
                .color(color(theme::WORKING)),
            summary,
            s.review.feed.search_limits.join("\n"),
        )
    });
    if hints.is_none() && omitted == 0 && coverage.is_none() {
        return None;
    }
    Some(
        col()
            .key("review-queue-footer")
            .px(12.0)
            .py(7.0)
            .gap(4.0)
            .fill(color(theme::CHROME))
            .children(hints)
            .children(coverage)
            .children((omitted > 0).then(|| label(format!("{omitted} older results omitted")))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_queue_waits_for_hq_before_suggesting_repository_setup() {
        let mut review = ReviewState::default();
        let message = |review: &ReviewState| {
            projection(review).rows.iter().find_map(|row| match row {
                QueueRow::Message(message) => Some(message.clone()),
                _ => None,
            })
        };
        assert_eq!(message(&review), None);

        review.feed_error = Some("Connection refused".into());
        assert_eq!(
            message(&review).as_deref(),
            Some("Couldn’t load reviews from Collie HQ.")
        );

        review.feed_error = None;
        review.feed_received = true;
        assert_eq!(
            message(&review).as_deref(),
            Some("Add repositories to review.json on the Collie HQ host.")
        );

        review.filter = Filter::Agents;
        assert_eq!(message(&review).as_deref(), Some("No agent reviews yet."));

        review.feed.refreshing = true;
        assert_eq!(message(&review), None);
        review.feed.refreshing = false;
        assert_eq!(message(&review).as_deref(), Some("No agent reviews yet."));
    }

    #[test]
    fn keyboard_and_rendering_share_the_queue_until_its_data_or_filter_changes() {
        let mut review = ReviewState::default();
        let first = projection(&review);
        assert!(Rc::ptr_eq(&first, &projection(&review)));

        review.query.text = "failed checks".into();
        let filtered = projection(&review);
        assert!(!Rc::ptr_eq(&first, &filtered));
        assert!(Rc::ptr_eq(&filtered, &projection(&review)));

        review.feed_version += 1;
        assert!(!Rc::ptr_eq(&filtered, &projection(&review)));
    }

    #[test]
    fn queue_search_reuses_fields_until_the_feed_changes() -> anyhow::Result<()> {
        let mut review = ReviewState::default();
        review
            .feed
            .pulls
            .push(serde_json::from_value(serde_json::json!({
                "key": "fixture/tool#17", "repository": "fixture/tool", "number": 17,
                "title": "Café parser", "author": "Alvaréz", "draft": false,
                "decision": "", "updated": "", "lane": "team", "labels": ["Perf"],
                "reasons": ["Review requested"],
                "signals": {"conflicts": false, "checks": "failing"}
            }))?);
        review.sort = Sort::Repo;
        review.query.text = "@ALVARÉZ CAFÉ failing perf".into();
        let initial = projection(&review);
        let grouped = initial.entry(0).expect("Matched PR");
        assert_eq!(grouped.reference, "#17");
        review.query.text = "alvaréz requested fixture/tool".into();
        assert!(std::ptr::eq(
            grouped,
            projection(&review).entry(0).expect("Matched PR")
        ));
        review.sort = Sort::Newest;
        let flat = projection(&review);
        assert_eq!(flat.entry(0).expect("Matched PR").reference, "tool#17");
        review.sort = Sort::Repo;
        assert!(std::ptr::eq(
            grouped,
            projection(&review).entry(0).expect("Matched PR")
        ));
        review.feed.pulls[0].signals.checks = Some(collie::review::PullChecks::Running);
        review.feed_version += 1;
        review.query.text = "café failing".into();
        assert_eq!(projection(&review).entries().count(), 0);
        review.query.text = "café running".into();
        assert!(!std::ptr::eq(
            grouped,
            projection(&review).entry(0).expect("Updated PR")
        ));
        Ok(())
    }
}
