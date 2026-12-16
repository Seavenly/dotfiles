use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};

use collie::{
    backend::Target,
    hq::Agent,
    review::{Action, Lane, Overview, Pull, pull_url},
};
use rune::{El, Key, KeyEvent, Tx, col, row, text};

use crate::{
    State,
    review_ui::PullStatus,
    theme,
    ui::{
        chrome_button, color, font, label, primary_button, selected_terminal, controls::target_size, terminal_for,
        with_availability,
    },
};

use super::{
    inspector::{Panel, archived_target},
    navigation,
};

pub(crate) mod link_editor;

#[cfg(feature = "desktop")]
pub(crate) mod proof;
mod sidebar;
pub(super) use sidebar::{
    SIDEBAR_MORE, SIDEBAR_ROW, focus_first as focus_sidebar_first, sidebar_rows,
};

pub(super) const SCROLL: &str = "inspector-pr-scroll";
const DETAIL_AGE: Duration = Duration::from_secs(120);
const RETRY_AGE: Duration = Duration::from_secs(15);
const CACHE_LIMIT: usize = 32;

#[derive(PartialEq, Eq)]
enum Scope {
    Task(Target),
    Space(String),
}

impl Scope {
    fn current(s: &State) -> Option<Self> {
        let selected = s.snapshot.selected.as_ref()?;
        Some(if s.command.inspector.pulls.space_wide {
            Self::Space(selected.session.clone())
        } else {
            Self::Task(selected.clone())
        })
    }

    fn contains(&self, target: &Target) -> bool {
        match self {
            Self::Task(current) => current == target,
            Self::Space(session) => session == &target.session,
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    space_wide: bool,
    selected: Option<(Scope, String)>,
    preview_return: Option<Panel>,
    requested: Option<String>,
    overviews: VecDeque<Cached>,
    message: Option<(String, String)>,
    expanded_thread: Option<(String, String)>,
}

struct Cached {
    key: String,
    updated: Instant,
    refresh_at: Option<f64>,
    data: Option<Box<Overview>>,
    error: Option<String>,
}

impl View {
    pub(super) fn keep_tab(&mut self) {
        self.preview_return = None;
    }

    fn saved(&self, key: &str) -> Option<&Cached> {
        self.overviews.iter().find(|entry| entry.key == key)
    }

    pub(super) fn known_open(&self, key: &str) -> Option<bool> {
        let saved = self
            .saved(key)
            .filter(|saved| saved.updated.elapsed() < DETAIL_AGE)?;
        match saved.data.as_ref()?.state.as_str() {
            "OPEN" => Some(true),
            "CLOSED" | "MERGED" => Some(false),
            _ => None,
        }
    }

    pub(super) fn interrupted(&mut self) {
        self.requested = None;
    }

    pub(super) fn receive(&mut self, key: String, result: Result<Box<Overview>, String>) {
        if self.requested.as_deref() != Some(key.as_str()) {
            return;
        }
        self.requested = None;
        let saved = self
            .overviews
            .iter()
            .position(|entry| entry.key == key)
            .and_then(|index| self.overviews.remove(index));
        let (data, error) = match result {
            Ok(data) => (Some(data), None),
            Err(error) => (saved.and_then(|entry| entry.data), Some(error)),
        };
        self.overviews.push_front(Cached {
            key,
            updated: Instant::now(),
            refresh_at: None,
            data,
            error,
        });
        self.overviews.truncate(CACHE_LIMIT);
    }
}

struct Owner<'a> {
    target: &'a Target,
    title: &'a str,
    wait: Option<&'static str>,
}

type References<'a> = BTreeMap<&'a str, Vec<Owner<'a>>>;

fn references<'a>(s: &'a State, scope: &Scope) -> References<'a> {
    let agents: HashMap<_, _> = s
        .attention
        .agents
        .iter()
        .filter(|agent| {
            agent.archived_at.is_none()
                && scope.contains(&agent.target)
                && terminal_for(s, &agent.target).is_some()
        })
        .map(|agent| (agent.id.as_str(), agent))
        .collect();
    let mut references = References::new();
    for link in &s.attention.review_links {
        let Some(agent) = agents.get(link.agent.as_str()) else {
            continue;
        };
        let owners = references.entry(&link.key).or_default();
        if owners.iter().all(|owner| owner.target != &agent.target) {
            owners.push(Owner {
                target: &agent.target,
                title: &agent.title,
                wait: None,
            });
        }
    }
    for wait in &s.attention.waits {
        if !scope.contains(&wait.target) || archived_target(s, &wait.target) {
            continue;
        }
        let (Some(key), Some(block)) = (wait.pr.as_deref(), terminal_for(s, &wait.target)) else {
            continue;
        };
        let status = if wait.ready {
            "Ready to return"
        } else if wait.preparing {
            "Reading PR status"
        } else {
            "Waiting"
        };
        let owners = references.entry(key).or_default();
        if let Some(owner) = owners.iter_mut().find(|owner| owner.target == &wait.target) {
            owner.wait = Some(status);
        } else {
            owners.push(Owner {
                target: &wait.target,
                title: block.display_name(),
                wait: Some(status),
            });
        }
    }
    references
}

pub(crate) fn task_has_review(s: &State, target: &Target, key: &str) -> bool {
    references(s, &Scope::Task(target.clone())).contains_key(key)
}

fn selected_reference<'a>(s: &State, scope: &Scope, refs: &References<'a>) -> Option<&'a str> {
    s.command
        .inspector
        .pulls
        .selected
        .as_ref()
        .filter(|(context, _)| context == scope)
        .and_then(|(_, wanted)| refs.get_key_value(wanted.as_str()).map(|(&key, _)| key))
}

fn prioritized_keys<'a>(s: &State, refs: &References<'a>) -> Vec<&'a str> {
    let mut keys: Vec<_> = refs.keys().copied().collect();
    if keys.len() > 1 {
        let feed = s.review.feed();
        let states: HashMap<_, _> = refs
            .keys()
            .filter_map(|&key| feed.pull(key).map(|pull| (key, pull)))
            .collect();
        keys.sort_by_cached_key(|key| {
            let state = states.get(key).copied();
            let open = s
                .command
                .inspector
                .pulls
                .known_open(key)
                .unwrap_or(state.is_some());
            Reverse(super::pull_rank(state, open))
        });
    }
    keys
}

fn picked<'a>(s: &State, scope: &Scope, refs: &References<'a>) -> Option<&'a str> {
    selected_reference(s, scope, refs).or_else(|| prioritized_keys(s, refs).first().copied())
}

fn select(s: &mut State, scope: Scope, key: &str) {
    let view = &mut s.command.inspector.pulls;
    if view
        .expanded_thread
        .as_ref()
        .is_some_and(|(pr, _)| pr != key)
    {
        view.expanded_thread = None;
    }
    view.selected = Some((scope, key.to_owned()));
    view.message = None;
}

pub(crate) fn toggle_thread(s: &mut State, pr: &str, id: &str, tx: &mut Tx) {
    let view = &mut s.command.inspector.pulls;
    if view
        .expanded_thread
        .as_ref()
        .is_some_and(|(current_pr, current_id)| current_pr == pr && current_id == id)
    {
        view.expanded_thread = None;
    } else {
        view.expanded_thread = Some((pr.to_owned(), id.to_owned()));
    }
    tx.scroll_into_view_in(
        "inspector-pr-scroll",
        format!("inspector-pr-thread-toggle/{id}"),
    );
}

fn request(s: &mut State, key: &str, refresh: bool) -> bool {
    if s.command.inspector.pulls.requested.as_deref() == Some(key) {
        return false;
    }
    let Some(worker) = &s.review.worker else {
        return false;
    };
    let result = worker.send(Action::Overview {
        key: key.to_owned(),
        refresh,
    });
    let view = &mut s.command.inspector.pulls;
    view.requested = Some(key.to_owned());
    if let Err(error) = result {
        view.receive(key.to_owned(), Err(error.to_string()));
    }
    true
}

impl State {
    pub(crate) fn inspecting_pulls(&self) -> bool {
        super::pane_sizes::Pane::Inspector.visible(self)
            && self.command.inspector.panel == Panel::Pulls
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.inspecting_pulls()
        || s.review.open
        || s.today.open
        || s.epic.open
        || s.show_notifications
        || s.launch.open
        || s.review.worker.is_none()
    {
        s.command.inspector.pulls.requested = None;
        return false;
    }
    if s.window_focused == Some(false) {
        return false;
    }
    let Some(scope) = Scope::current(s) else {
        return false;
    };
    let refs = references(s, &scope);
    let Some(key) = picked(s, &scope, &refs) else {
        return false;
    };
    let view = &s.command.inspector.pulls;
    if view.requested.as_deref() == Some(key) {
        return false;
    }
    if let Some(index) = view.overviews.iter().position(|cached| cached.key == key) {
        let saved = &view.overviews[index];
        let age = if saved.error.is_some() {
            RETRY_AGE
        } else {
            DETAIL_AGE
        };
        let remaining = age.saturating_sub(saved.updated.elapsed());
        let now = tx.clock();
        if !remaining.is_zero() && saved.refresh_at.is_none_or(|at| at > now) {
            if saved.refresh_at.is_none() {
                s.command.inspector.pulls.overviews[index].refresh_at =
                    Some(now + remaining.as_secs_f64());
                tx.wake_after(remaining);
            }
            return false;
        }
    }
    let key = key.to_owned();
    request(s, &key, false)
}

pub(crate) fn receive(s: &mut State, key: String, result: Result<Box<Overview>, String>) {
    s.command.inspector.pulls.receive(key, result);
}

pub(super) fn has_rows(s: &State) -> bool {
    Scope::current(s).is_some_and(|scope| !references(s, &scope).is_empty())
}

pub(super) fn open_task(s: &mut State, target: Target, tx: &mut Tx) {
    let scope = Scope::Task(target.clone());
    let refs = references(s, &scope);
    let key = picked(s, &scope, &refs).map(str::to_owned);
    let Some(key) = key else {
        navigation::set_feedback(s, "This task has no linked pull request".into(), tx);
        return;
    };
    if refs.len() == 1 {
        s.open_review_for(key, target, tx);
        return;
    }
    s.open_terminal(&target, tx);
    show_task_pr(s, target, &key, tx);
}

pub(super) fn preview_task(s: &mut State, target: Target, tx: &mut Tx) -> bool {
    let scope = Scope::Task(target.clone());
    let Some(key) = picked(s, &scope, &references(s, &scope)).map(str::to_owned) else {
        return false;
    };
    if s.snapshot.selected.as_ref() != Some(&target) {
        s.select(target.clone(), tx);
    }
    show_task_pr(s, target, &key, tx);
    true
}

const FOOTER_PRS: &str = "activity-task-prs";
const FOOTER_LINK: &str = "activity-link-pr";

pub(super) fn footer_key(s: &State, agent: &Agent) -> &'static str {
    if references(s, &Scope::Task(agent.target.clone())).is_empty() {
        FOOTER_LINK
    } else {
        FOOTER_PRS
    }
}

/// The Activity footer's pull request link: how many the task has, opening them in the pull
/// request view, or Link PR, opening that view ready to link one.
pub(super) fn footer_link(s: &State, agent: &Agent) -> El {
    let target = agent.target.clone();
    let count = references(s, &Scope::Task(target.clone())).len();
    if count > 0 {
        let title = format!("{count} PR{}", if count == 1 { "" } else { "s" });
        return super::inspector::quiet_link(FOOTER_PRS, &title, move |s, tx| {
            preview_task(s, target.clone(), tx);
        })
        .label(format!("Pull requests, {count}"))
        .help("Show pull requests for this task");
    }
    let id = agent.id.clone();
    with_availability(
        super::inspector::quiet_link(FOOTER_LINK, "Link PR", move |s, tx| {
            link_task(s, &id, &target, tx);
        })
        .help("Link a pull request to this task"),
        s.hq_worker.is_some(),
    )
}

/// Opens the task's pull request view with the link editor ready.
fn link_task(s: &mut State, id: &str, target: &Target, tx: &mut Tx) {
    if s.snapshot.selected.as_ref() != Some(target) || s.hq_worker.is_none() {
        return;
    }
    let inspector = &mut s.command.inspector;
    if inspector.panel != Panel::Pulls {
        inspector.pulls.preview_return = Some(inspector.panel);
        inspector.panel = Panel::Pulls;
    }
    s.command.inspector.pulls.space_wide = false;
    super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
    link_editor::start(s, id, target, tx);
}

fn show_task_pr(s: &mut State, target: Target, key: &str, tx: &mut Tx) {
    if present_task_pr(s, target, key) {
        focus_row(tx, key);
    }
}

fn present_task_pr(s: &mut State, target: Target, key: &str) -> bool {
    if s.snapshot.selected.as_ref() != Some(&target) {
        return false;
    }
    let inspector = &mut s.command.inspector;
    if inspector.panel != Panel::Pulls {
        inspector.pulls.preview_return = Some(inspector.panel);
        inspector.panel = Panel::Pulls;
    }
    super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
    s.command.inspector.pulls.space_wide = false;
    select(s, Scope::Task(target), key);
    true
}

pub(super) fn restore_preview(s: &mut State) -> bool {
    let inspector = &mut s.command.inspector;
    if let Some(previous) = inspector.pulls.preview_return.take()
        && inspector.panel == Panel::Pulls
    {
        inspector.panel = previous;
        return true;
    }
    false
}

fn open(s: &mut State, key: &str, tx: &mut Tx) -> bool {
    let Some(scope) = Scope::current(s) else {
        return false;
    };
    let refs = references(s, &scope);
    let Some(owners) = refs.get(key) else {
        return false;
    };
    let target = owners
        .iter()
        .find(|owner| Some(owner.target) == s.snapshot.selected.as_ref())
        .or_else(|| (owners.len() == 1).then(|| &owners[0]))
        .map(|owner| owner.target.clone());
    if let Some(target) = target {
        s.open_review_for(key.to_owned(), target, tx);
    } else {
        s.open_review_pr(key.to_owned(), tx);
    }
    true
}

pub(crate) fn open_thread_patch(s: &mut State, key: &str, id: &str, tx: &mut Tx) {
    if s.review.open || !s.inspecting_pulls() {
        return;
    }
    let Some(scope) = Scope::current(s) else {
        return;
    };
    if picked(s, &scope, &references(s, &scope)) != Some(key) {
        return;
    }
    if s.review.worker.is_none() {
        s.command.inspector.pulls.message = Some((
            key.to_owned(),
            "The patch will be available when HQ reconnects.".into(),
        ));
        return;
    }
    let thread = s
        .command
        .inspector
        .pulls
        .saved(key)
        .and_then(|entry| entry.data.as_ref()?.discussion.as_ref())
        .and_then(|discussion| {
            discussion
                .threads
                .iter()
                .find(|thread| thread.id == id && !thread.outdated)
        });
    let Some(anchor) = thread.map(crate::review_ui::Anchor::for_thread) else {
        return;
    };
    if open(s, key, tx) {
        s.focus_diff(anchor, tx);
    }
}

fn github(s: &mut State, key: &str, tx: &mut Tx) -> bool {
    let Some(url) = pull_url(key) else {
        return false;
    };
    if let Err(error) = tx.open_url(&url) {
        s.command.inspector.pulls.message = Some((key.to_owned(), error.to_string()));
    }
    true
}

fn seen(s: &mut State, key: &str) -> bool {
    let Some(pull) = s
        .review
        .feed()
        .pulls
        .iter()
        .find(|pull| pull.key == key && pull.lane == Lane::Mine)
    else {
        return false;
    };
    let message = match pull.unanswered {
        Some(0) => Some("No new feedback to mark seen.".to_owned()),
        Some(_) => s.review.worker.as_ref().and_then(|worker| {
            worker
                .send(Action::MarkSeen {
                    key: key.to_owned(),
                    clear: false,
                })
                .err()
                .map(|error| error.to_string())
        }),
        None => Some("Feedback hasn’t loaded yet.".to_owned()),
    };
    s.command.inspector.pulls.message = message.map(|message| (key.to_owned(), message));
    true
}

fn focus_row(tx: &mut Tx, key: &str) {
    tx.focus_when_shown(format!("inspector-pr/{key}"), true);
    reveal_row(tx, key);
}

fn reveal_row(tx: &mut Tx, key: &str) {
    tx.scroll_into_view_in(SCROLL, format!("inspector-pr/{key}"));
}

fn leave_rail(s: &mut State, tx: &mut Tx) {
    let restored = restore_preview(s);
    if let Some(target) = s
        .snapshot
        .selected
        .as_ref()
        .filter(|_| s.command.sidebar_visible())
    {
        let task = format!("block/{}", target.block);
        tx.focus_when_shown(&task, true);
        super::sidebar::reveal(&task, tx);
    } else {
        tx.focus("terminal", false);
    }
    if !restored {
        tx.live_only();
    }
}

fn escape_rail(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Default::default() || link_editor::editing(s) {
        return false;
    }
    leave_rail(s, tx);
    true
}

fn row_key(s: &mut State, key: &str, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let direction = match &event.key {
        Key::Down => 1,
        Key::Up => -1,
        Key::Text(text) if text == "j" => 1,
        Key::Text(text) if text == "k" => -1,
        _ => 0,
    };
    let Some(scope) = Scope::current(s) else {
        return false;
    };
    let refs = references(s, &scope);
    if !refs.contains_key(key) {
        return false;
    }
    if direction != 0 {
        let keys = prioritized_keys(s, &refs);
        let Some(index) = keys.iter().position(|&current| current == key) else {
            return false;
        };
        let next = (index as isize + direction).rem_euclid(keys.len() as isize) as usize;
        let key = keys[next].to_owned();
        select(s, scope, &key);
        focus_row(tx, &key);
        return true;
    }
    if matches!(event.key, Key::Escape | Key::Left)
        || matches!(&event.key, Key::Text(text) if text == "h")
    {
        leave_rail(s, tx);
        return true;
    }
    match &event.key {
        Key::Enter => tx.key_repeat() || open(s, key, tx),
        Key::Text(text) if text == "d" => {
            if tx.key_repeat() {
                return true;
            }
            select(s, scope, key);
            seen(s, key)
        }
        Key::Text(text) if text == "o" => tx.key_repeat() || github(s, key, tx),
        Key::Text(text) if text == "g" => {
            if !tx.key_repeat() {
                select(s, scope, key);
                request(s, key, true);
            }
            true
        }
        _ => false,
    }
}

fn row_view(
    key: &str,
    pull: Option<&Pull>,
    cached: Option<&Overview>,
    selected: bool,
    owners: &[Owner<'_>],
) -> El {
    let title = pull
        .map(|pull| pull.title.as_str())
        .or_else(|| cached.map(|overview| overview.title.as_str()))
        .filter(|title| !title.is_empty())
        .unwrap_or(key);
    let owned = key.to_owned();
    let on_key = owned.clone();
    let mut heading = row().min_w(0.0).gap(6.0).items_center();
    let status = pull.map(PullStatus::new);
    if let Some(status) = &status {
        heading = heading.child(status.mark(&format!("inspector-mark/{key}"), false));
    }
    let title_text = text(title)
        .font(font(13.0, 600.0))
        .color(color(theme::TEXT))
        .grow(1.0)
        .min_w(0.0);
    heading = heading.child(if selected {
        title_text.wrap()
    } else {
        title_text.truncate()
    });
    let mut caption = row().min_w(0.0).gap(5.0).flex_wrap().items_center();
    if title != key {
        caption = caption.child(
            text(key)
                .font(font(10.0, 550.0).mono())
                .color(color(theme::LINK)),
        );
    }
    if let Some(status) = &status {
        let [news, verdict] = status.parts();
        let review_required =
            verdict.is_none() && pull.is_some_and(|pull| pull.decision == "REVIEW_REQUIRED");
        caption = caption.children([news, verdict].into_iter().flatten().map(|part| {
            text(part.text.as_ref())
                .font(font(10.0, 500.0))
                .color(color(part.tone))
        }));
        if review_required {
            caption = caption.child(label("Review required"));
        }
    }
    if let Some(waiting) = owners.iter().find_map(|owner| owner.wait) {
        caption = caption.child(label(waiting));
    }
    col()
        .key(format!("inspector-pr/{key}"))
        .role("button")
        .label(if title == key {
            key.to_owned()
        } else {
            format!("{key} {title}")
        })
        .help(title)
        .expanded(selected)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press(
            "inspector-pr",
            move |s: &mut State, tx| {
                if let Some(scope) = Scope::current(s) {
                    select(s, scope, &owned);
                    reveal_row(tx, &owned);
                }
            },
        ))
        .on_key(move |s, event, tx| row_key(s, &on_key, event, tx))
        .w_full()
        .gap(4.0)
        .padding(8.0)
        .radius(4.0)
        .fill(color(if selected {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .hover(color(if selected {
            theme::SELECTED
        } else {
            theme::BORDER
        }))
        .child(heading)
        .child(caption)
}

fn details(
    s: &State,
    key: &str,
    owners: &[Owner<'_>],
    pull: Option<&Pull>,
    agent: Option<&Agent>,
    touch: bool,
) -> El {
    let open_key = key.to_owned();
    let github_key = key.to_owned();
    let mut actions = row()
        .min_w(0.0)
        .gap(5.0)
        .flex_wrap()
        .items_center()
        .child(
            primary_button("inspector-pr-open", "Review", move |s, tx| {
                open(s, &open_key, tx);
            })
            .h(target_size(touch, 25.0)),
        )
        .child(
            chrome_button("inspector-pr-github", "GitHub", false, move |s, tx| {
                github(s, &github_key, tx);
            })
            .press_on_return()
            .help("Open this pull request in the browser")
            .h(target_size(touch, 25.0)),
        );
    if pull.is_some_and(|pull| {
        pull.lane == Lane::Mine && pull.unanswered.is_some_and(|count| count > 0)
    }) {
        let key = key.to_owned();
        actions = actions.child(
            chrome_button("inspector-pr-seen", "Mark seen", false, move |s, _| {
                seen(s, &key);
            })
            .press_on_return()
            .h(target_size(touch, 25.0)),
        );
    }
    let state = &s.command.inspector.pulls;
    if !state.space_wide
        && let Some(agent) = agent
        && s.attention
            .review_links
            .iter()
            .any(|link| link.agent == agent.id && link.key == key)
    {
        let id = agent.id.clone();
        let target = agent.target.clone();
        let pull = key.to_owned();
        actions = actions.child(with_availability(
            chrome_button(
                &format!("inspector-pr-unlink/{key}"),
                "Unlink",
                false,
                move |s, tx| {
                    if s.snapshot.selected.as_ref() == Some(&target)
                        && !s.command.inspector.pulls.space_wide
                        && let Some(worker) = &s.hq_worker
                    {
                        match worker.link_review(&id, pull.clone(), true) {
                            Ok(()) => tx.focus_when_shown("inspector-pulls", true),
                            Err(error) => navigation::set_feedback(s, error.to_string(), tx),
                        }
                    }
                },
            )
            .press_on_return()
            .label(format!("Unlink {key} from {}", agent.title))
            .h(target_size(touch, 25.0)),
            s.hq_worker.is_some(),
        ));
    }
    let mut detail = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(8.0)
        .child(actions)
        .children(
            owners
                .iter()
                .filter(|owner| state.space_wide || owner.wait.is_some())
                .map(|owner| {
                    row()
                        .min_w(0.0)
                        .gap(7.0)
                        .items_center()
                        .child(
                            label(owner.title)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .help(owner.title),
                        )
                        .children(owner.wait.map(label))
                }),
        );
    if let Some((_, message)) = state.message.as_ref().filter(|(for_key, _)| for_key == key) {
        detail = detail.child(label(message).wrap());
    }
    if let Some(saved) = state.saved(key) {
        if let Some(data) = &saved.data {
            let expanded_thread = state
                .expanded_thread
                .as_ref()
                .filter(|(pr, _)| pr == key)
                .map(|(_, id)| id.as_str());
            detail = detail.child(crate::review_ui::inspector_overview(
                data,
                pull,
                key,
                expanded_thread,
                touch,
            ));
        }
        if let Some(error) = &saved.error {
            let key = key.to_owned();
            let prefix = if saved.data.is_some() {
                "Last read failed"
            } else {
                "Couldn’t load details"
            };
            detail = detail
                .child(label(format!("{prefix}. {error}")).wrap())
                .child(
                    row().child(
                        chrome_button("inspector-pr-retry", "Retry", false, move |s, _| {
                            request(s, &key, true);
                        })
                        .press_on_return()
                        .h(target_size(touch, 25.0)),
                    ),
                );
        }
    } else {
        detail = detail.child(label(if s.review.worker.is_some() {
            "Reading from GitHub…"
        } else {
            "Waiting for HQ to reconnect…"
        }));
    }
    detail
}

pub(super) fn view(s: &State, touch: bool) -> El {
    let mut rail = col()
        .w_full()
        .min_w(0.0)
        .gap(7.0)
        .padding(10.0)
        .on_key(escape_rail);
    let (Some((session, block)), Some(scope)) = (selected_terminal(s), Scope::current(s)) else {
        return rail.child(label("Show a task to see its pull requests.").wrap());
    };
    let view = &s.command.inspector.pulls;
    let refs = references(s, &scope);
    let keys = prioritized_keys(s, &refs);
    let selected = selected_reference(s, &scope, &refs).or_else(|| keys.first().copied());
    let agent = s.attention.agents.iter().find(|agent| {
        agent.archived_at.is_none() && Some(&agent.target) == s.snapshot.selected.as_ref()
    });
    let title = if view.space_wide {
        session.label.as_str()
    } else {
        agent.map_or(block.display_name(), |agent| agent.title.as_str())
    };
    let mut scope_controls = row().min_w(0.0).gap(5.0).items_center();
    for (wide, key, title) in [
        (false, "inspector-pr-scope-task", "Task"),
        (true, "inspector-pr-scope-space", "Space"),
    ] {
        scope_controls = scope_controls.child(
            chrome_button(key, title, view.space_wide == wide, move |s, tx| {
                let state = &mut s.command.inspector.pulls;
                state.space_wide = wide;
                state.message = None;
                tx.scroll_to_y(SCROLL, 0.0);
            })
            .press_on_return()
            .h(target_size(touch, 28.0))
            .min_w(target_size(touch, 0.0)),
        );
    }
    let heading = if refs.is_empty() {
        title.to_owned()
    } else {
        format!("{title} · {}", refs.len())
    };
    rail = rail.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .items_center()
            .child(label(heading).grow(1.0).min_w(0.0).truncate().help(title))
            .child(scope_controls),
    );
    if !view.space_wide
        && let Some(agent) = agent
    {
        rail = rail.child(link_editor::view(s, agent, refs.is_empty(), touch));
    }
    if refs.is_empty() {
        if link_editor::editing(s) {
            return rail;
        }
        return rail.child(
            label(if view.space_wide {
                "No pull requests linked to this space."
            } else {
                "No pull requests linked to this task."
            })
            .wrap(),
        );
    }
    let feed = s.review.feed();
    for key in keys {
        let owners = &refs[key];
        let pull = feed.pull(key);
        let cached = view.saved(key).and_then(|entry| entry.data.as_deref());
        let expanded = selected == Some(key);
        let card = col()
            .key(format!("inspector-pr-card/{key}"))
            .w_full()
            .min_w(0.0)
            .radius(5.0)
            .border(1.0, color(theme::BORDER))
            .child(row_view(key, pull, cached, expanded, owners))
            .children(expanded.then(|| details(s, key, owners, pull, agent, touch)));
        rail = rail.child(card);
    }
    if s.review.github_feed_delayed() {
        rail = rail.child(label("Queue status temporarily unavailable").wrap());
    }
    rail
}
