use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path},
    rc::Rc,
    time::{Duration, Instant},
};

use collie::{
    backend::Target,
    repos,
    worker::{Command, Connection, ShellPlace},
};
use rune::{
    El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input,
};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{Catalog, CommandView, finder, inspector};
use crate::ui::controls::target_size;
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, form_overlay, label},
};

const INPUT: &str = "repo-picker-input";
const RESULTS: &str = "repo-picker-results";
const ROW_HEIGHT: f32 = 39.0;
const ROW_GAP: f32 = 3.0;

#[derive(Default)]
pub(super) struct Repositories {
    server: String,
    pub worker: Option<repos::Worker>,
    pub dialog: Option<Dialog>,
    paths: Vec<String>,
    home: Option<String>,
    next_read: Option<Instant>,
    loading: bool,
    warning: Option<String>,
    pending: Option<Pending>,
    generation: u64,
}

struct Pending {
    path: String,
    reply: oneshot::Receiver<Result<Target, String>>,
    from: OpenFrom,
}

enum OpenFrom {
    Picker(u64),
    Git {
        epoch: u64,
        target: Target,
        root: String,
    },
}

#[derive(Default)]
pub(super) struct Dialog {
    query: TextEdit,
    selected: Option<(String, String)>,
    error: Option<String>,
    for_launch: bool,
    return_focus: Option<&'static str>,
}

#[derive(Clone)]
struct Candidate {
    path: String,
    target: Option<Target>,
    typed: bool,
}

impl Candidate {
    fn name(&self) -> &str {
        Path::new(&self.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.path)
    }

    fn key(&self) -> String {
        format!("repo-picker-result/{}", self.path)
    }
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    if s.command.repositories.dialog.is_some() {
        close(s, tx);
        return;
    }
    show(s, tx, None);
}

pub(super) fn from_sidebar(s: &mut State, tx: &mut Tx, anchor: &'static str) {
    show(s, tx, Some(anchor));
}

fn show(s: &mut State, tx: &mut Tx, return_focus: Option<&'static str>) {
    if matches!(s.snapshot.connection, Connection::Online(_)) {
        s.hide_report();
        let return_focus = return_focus.or_else(|| s.take_active_menu_trigger());
        crate::journal::open_overlay(
            s,
            crate::journal::Overlay::Repositories,
            return_focus.or_else(|| tx.focused()),
        );
        s.command.repositories.open(false, return_focus);
        tx.focus(INPUT, false);
    }
}

pub(super) fn for_launch(s: &mut State, tx: &mut Tx) {
    if !s.launch.pending {
        crate::journal::open_overlay(s, crate::journal::Overlay::Repositories, tx.focused());
        s.command.repositories.open(true, None);
        tx.focus(INPUT, false);
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.command.repositories.dialog.take() {
        crate::journal::close_overlay(s, crate::journal::Overlay::Repositories, false);
        if dialog.for_launch {
            tx.focus("launch-cwd", false);
        } else if let Some(key) = dialog.return_focus {
            tx.focus_when_shown(key, tx.by_keys());
        }
    }
}

pub(super) fn rescan(s: &mut State) {
    s.command.repositories.request(true);
}

impl Repositories {
    pub(super) fn bind(&mut self, server: &str, worker: Option<repos::Worker>) {
        if self.server != server {
            self.server = server.into();
            self.paths.clear();
            self.home = None;
            self.dialog = None;
            self.warning = None;
            self.generation += 1;
        }
        self.loading = false;
        self.next_read = None;
        self.worker = worker;
    }

    fn open(&mut self, for_launch: bool, return_focus: Option<&'static str>) {
        self.generation = self.generation.wrapping_add(1);
        self.dialog = Some(Dialog {
            for_launch,
            return_focus,
            ..Dialog::default()
        });
        self.request(false);
    }

    fn request(&mut self, force: bool) {
        if let Some(worker) = &self.worker {
            match worker.request(force) {
                Ok(()) => self.loading = true,
                Err(error) => {
                    self.loading = false;
                    self.warning = Some(error.to_string());
                }
            }
            self.next_read = None;
        }
    }

    fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(worker) = &self.worker {
            for listing in worker.drain() {
                changed = true;
                match listing {
                    Ok(listing) => {
                        self.paths = listing.paths;
                        self.home = listing.home;
                        self.warning = listing.warning;
                        self.loading = listing.scanning;
                        self.next_read = listing
                            .scanning
                            .then(|| Instant::now() + Duration::from_millis(350));
                    }
                    Err(error) => {
                        self.warning = Some(error);
                        self.loading = false;
                        self.next_read = None;
                    }
                }
            }
        }
        let now = Instant::now();
        if self.dialog.is_some()
            && let Some(next) = self.next_read
        {
            if next <= now {
                self.request(false);
            } else {
                tx.wake_after(next.saturating_duration_since(now));
            }
        }
        changed
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let changed = s.command.repositories.poll(tx);
    let Some(pending) = &mut s.command.repositories.pending else {
        return changed;
    };
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return changed,
        Err(TryRecvError::Closed) => {
            Err("The Rex connection closed while opening the project.".into())
        }
    };
    let pending = s
        .command
        .repositories
        .pending
        .take()
        .expect("Workspace request completed");
    let waiting_here = match &pending.from {
        OpenFrom::Picker(generation) => {
            s.command.repositories.dialog.is_some()
                && s.command.repositories.generation == *generation
        }
        OpenFrom::Git {
            epoch,
            target,
            root,
        } => {
            s.snapshot.connection_epoch == *epoch
                && s.snapshot.selected.as_ref() == Some(target)
                && inspector::showing_git(s)
                && s.command.worktree.listing_root() == Some(root)
                && super::showing_shell_workspace(s)
        }
    };
    match result {
        Ok(target) => {
            CommandView::remember_workspace(s, pending.path, &target.session);
            if waiting_here {
                if matches!(pending.from, OpenFrom::Picker(_)) {
                    s.command.repositories.dialog = None;
                    crate::journal::close_overlay(s, crate::journal::Overlay::Repositories, true);
                }
                s.open_terminal(&target, tx);
            }
        }
        Err(error) => {
            if waiting_here
                && matches!(pending.from, OpenFrom::Picker(_))
                && let Some(dialog) = &mut s.command.repositories.dialog
            {
                dialog.error = Some(error);
            } else {
                s.notice = error;
            }
        }
    }
    true
}

fn absolute(path: &str) -> Option<&str> {
    let path = path.trim_end_matches('/');
    let parts = Path::new(path);
    (parts.is_absolute()
        && !path.contains('\0')
        && !parts.components().any(|part| part == Component::ParentDir))
    .then_some(path)
}

fn candidates(s: &State, query: &str) -> Vec<Candidate> {
    let catalog = Catalog::new(s);
    let prefs = &s.command.preferences;
    let server = &s.command.repositories.server;
    let owned = |key: &str| crate::server_id::server_of(key) == server;
    let opened = &prefs.repo_sessions;
    let pinned: HashMap<_, _> = prefs
        .pinned_repositories
        .iter()
        .enumerate()
        .filter_map(|(index, path)| owned(path).then(|| absolute(crate::server_id::local(path))).flatten().map(|path| (path, index)))
        .collect();
    let recents: HashMap<_, _> = prefs
        .recent_repositories
        .iter()
        .enumerate()
        .filter_map(|(index, path)| owned(path).then(|| absolute(crate::server_id::local(path))).flatten().map(|path| (path, index)))
        .collect();
    let mut roots: BTreeMap<_, Option<Target>> = pinned
        .keys()
        .chain(recents.keys())
        .map(|&path| (path, None))
        .collect();
    for path in &s.command.repositories.paths {
        if let Some(path) = absolute(path) {
            roots.insert(path, None);
        }
    }
    for (path, session) in opened {
        if owned(path) && owned(session) && let Some(path) = absolute(crate::server_id::local(path))
            && let Some((space, tabs)) = catalog
                .spaces
                .iter()
                .find(|(space, _)| &space.session_id == session)
        {
            roots.insert(path, catalog.space_target(s, space, tabs));
        }
    }

    // A terminal several directories below a discovered repo belongs to that repo.
    let known: Vec<_> = roots.keys().copied().collect();
    let mut locations = HashMap::new();
    for (space, tabs) in &catalog.spaces {
        if !owned(&space.session_id) { continue; }
        let mut matches: HashMap<_, (usize, Target)> = HashMap::new();
        for tab in tabs {
            let Some(folder) = absolute(tab.folder()) else {
                continue;
            };
            if Some(folder) == s.command.repositories.home.as_deref() {
                continue;
            }
            let repo = known
                .iter()
                .copied()
                .filter(|root| Path::new(folder).starts_with(root))
                .max_by_key(|root| root.len());
            let path = repo.unwrap_or(folder);
            let choice = matches.entry(path).or_insert_with(|| (0, tab.id()));
            choice.0 += 1;
            if tab.is_current(s)
                || s.command.last_tab.get(&space.session_id) == Some(&tab.block.block_id)
            {
                choice.1 = tab.id();
            }
        }
        for (path, (count, target)) in matches {
            let best = locations.entry(path).or_insert((count, target.clone()));
            if count > best.0 {
                *best = (count, target);
            }
        }
    }
    for (path, (_, target)) in locations {
        roots.entry(path).or_default().get_or_insert(target);
    }

    let lower = query.trim().to_lowercase();
    let words: Vec<_> = lower.split_whitespace().collect();
    let typed_path = absolute(query.trim());
    let mut ranked = Vec::new();
    for (path, target) in roots {
        let candidate = Candidate {
            path: path.to_owned(),
            target,
            typed: false,
        };
        let name = candidate.name().to_lowercase();
        if let Some(score) = finder::match_words(
            &words,
            &[(&name, 0, true), (&path.to_lowercase(), 8, false)],
        ) {
            ranked.push((
                (
                    score,
                    pinned.get(path).copied().unwrap_or(usize::MAX),
                    recents.get(path).copied().unwrap_or(usize::MAX),
                    candidate.target.is_none(),
                    name,
                ),
                candidate,
            ));
        }
    }
    ranked.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut results: Vec<_> = ranked.into_iter().map(|(_, candidate)| candidate).collect();
    if let Some(path) = typed_path {
        if let Some(index) = results.iter().position(|item| item.path == path) {
            results[..=index].rotate_right(1);
        } else {
            results.insert(
                0,
                Candidate {
                    path: path.to_owned(),
                    target: None,
                    typed: true,
                },
            );
        }
    }
    results
}

fn choose(s: &mut State, candidate: Candidate, tx: &mut Tx) {
    if s.command
        .repositories
        .dialog
        .as_ref()
        .is_some_and(|dialog| dialog.for_launch)
    {
        let label = candidate.name().to_owned();
        s.launch.cwd.replace_text(&candidate.path);
        if s.launch.split.is_none() {
            s.launch.session = candidate.target.map(|target| target.session);
            s.launch.new_session = s.launch.session.is_none();
        }
        s.launch.repo = Some((candidate.path, label));
        s.command.repositories.dialog = None;
        crate::journal::close_overlay(s, crate::journal::Overlay::Repositories, true);
        s.launch.error = None;
        s.focus_launch_input(tx);
        return;
    }
    if s.command.repositories.pending.is_some() {
        return;
    }
    if let Some(target) = candidate.target {
        CommandView::remember_repository(s, &candidate.path);
        s.command.repositories.dialog = None;
        crate::journal::close_overlay(s, crate::journal::Overlay::Repositories, true);
        s.open_terminal(&target, tx);
    } else {
        if let Some(dialog) = &mut s.command.repositories.dialog {
            dialog.error = None;
        }
        create_workspace(
            s,
            candidate,
            OpenFrom::Picker(s.command.repositories.generation),
        );
    }
}

fn create_workspace(s: &mut State, candidate: Candidate, from: OpenFrom) {
    let (reply, response) = oneshot::channel();
    let label = candidate.name().chars().take(128).collect();
    s.command.repositories.pending = Some(Pending {
        path: candidate.path.clone(),
        reply: response,
        from,
    });
    s.send(Command::CreateShell {
        place: ShellPlace::NewSpace(Some(label)),
        directory: s.exact_shell_directory(Some(candidate.path)),
        epoch: s.snapshot.connection_epoch,
        reply,
    });
}

pub(super) fn opening_workspace(s: &State) -> bool {
    s.command.repositories.pending.is_some()
}

pub(super) fn open_checkout(s: &mut State, origin: &Target, root: &str, path: &str, tx: &mut Tx) {
    if opening_workspace(s)
        || !matches!(s.snapshot.connection, Connection::Online(_))
        || s.snapshot.selected.as_ref() != Some(origin)
        || !s
            .command
            .worktree
            .has_checkout(s.snapshot.connection_epoch, origin, root, path)
    {
        return;
    }
    let Some(path) = absolute(path) else { return };
    let catalog = Catalog::new(s);
    let existing = catalog
        .all()
        .find(|tab| absolute(tab.folder()) == Some(path))
        .map(|tab| tab.id());
    if let Some(target) = existing {
        s.open_terminal(&target, tx);
        return;
    }
    let from = OpenFrom::Git {
        epoch: s.snapshot.connection_epoch,
        target: origin.clone(),
        root: root.to_owned(),
    };
    create_workspace(
        s,
        Candidate {
            path: path.to_owned(),
            target: None,
            typed: false,
        },
        from,
    );
}

fn toggle_pin(s: &mut State, path: &str, tx: &mut Tx) {
    let Some(dialog) = s.command.repositories.dialog.as_mut() else {
        return;
    };
    dialog.selected = Some((dialog.query.text.clone(), path.to_owned()));
    let saved_path = crate::server_id::qualify(&s.command.repositories.server, path);
    let unpin = s
        .command
        .preferences
        .pinned_repositories
        .iter()
        .any(|saved| saved == &saved_path);
    CommandView::change(s, move |prefs| {
        let index = prefs
            .pinned_repositories
            .iter()
            .position(|saved| saved == &saved_path);
        match (unpin, index) {
            (true, Some(index)) => {
                prefs.pinned_repositories.remove(index);
            }
            (false, None) => prefs.pinned_repositories.push(saved_path.clone()),
            _ => {}
        }
    });
    tx.focus(INPUT, false);
    tx.scroll_into_view_in(RESULTS, format!("repo-picker-result/{path}"));
}

fn active(dialog: &Dialog, results: &[Candidate]) -> usize {
    dialog
        .selected
        .as_ref()
        .filter(|(query, _)| query == &dialog.query.text)
        .and_then(|(_, path)| results.iter().position(|candidate| &candidate.path == path))
        .unwrap_or(0)
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods == Default::default() && matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        let Some(dialog) = &s.command.repositories.dialog else {
            return false;
        };
        let mut items = candidates(s, &dialog.query.text);
        if !items.is_empty() {
            let index = active(dialog, &items);
            if matches!(event.key, Key::Enter) {
                if !tx.key_repeat() {
                    choose(s, items.swap_remove(index), tx);
                }
            } else {
                let next = if matches!(event.key, Key::Down) {
                    (index + 1) % items.len()
                } else {
                    (index + items.len() - 1) % items.len()
                };
                let item = &items[next];
                tx.scroll_into_view_in(RESULTS, item.key());
                let dialog = s
                    .command
                    .repositories
                    .dialog
                    .as_mut()
                    .expect("Repo picker is open");
                dialog.selected = Some((dialog.query.text.clone(), item.path.clone()));
            }
        }
        return true;
    }
    false
}

fn candidate_row(
    s: &State,
    item: &Candidate,
    active: bool,
    touch: bool,
    row_height: f32,
    narrow: bool,
) -> El {
    let pinned = s
        .command
        .preferences
        .pinned_repositories
        .iter()
        .any(|path| path == &crate::server_id::qualify(&s.command.repositories.server, &item.path));
    let pin_path = item.path.clone();
    let pin = chrome_button(
        &format!("repo-picker-pin/{pin_path}"),
        if pinned { "Unpin" } else { "Pin" },
        pinned,
        move |s, tx| toggle_pin(s, &pin_path, tx),
    )
    .press_on_return()
    .label(format!(
        "{} {}",
        if pinned { "Unpin" } else { "Pin" },
        item.name()
    ))
    .checked(pinned)
    .h(target_size(touch, 25.0))
    .min_w(target_size(touch, 0.0))
    .px(7.0);
    let detail = if s
        .command
        .repositories
        .dialog
        .as_ref()
        .is_some_and(|dialog| dialog.for_launch)
    {
        "Use directory"
    } else if item.target.is_some() {
        "Open space"
    } else if item.typed {
        "Open folder"
    } else {
        "New space"
    };
    let choice = item.clone();
    row()
        .key(item.key())
        .role("button")
        .label(format!("{} · {}", item.name(), detail))
        .w_full()
        .h(row_height)
        .px(if narrow { 4.0 } else { 9.0 })
        .gap(if narrow { 4.0 } else { 12.0 })
        .items_center()
        .radius(5.0)
        .focusable(true)
        .press_on_return()
        .fill(color(if active {
            crate::theme::SELECTED
        } else {
            crate::theme::CHROME
        }))
        .hover(color(crate::theme::SELECTED))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(item.name())
                        .font(font(12.0, 650.0))
                        .color(color(theme::TEXT))
                        .truncate(),
                )
                .child(
                    text(&item.path)
                        .font(font(10.0, 450.0).mono())
                        .color(color(theme::PROSE))
                        .truncate_head(),
                ),
        )
        .children((!narrow && (active || item.target.is_some())).then(|| label(detail)))
        .child(pin)
        .on_press_tx(crate::journal::press("repo-choice", move |s, tx| {
            choose(s, choice.clone(), tx)
        }))
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let repos = &s.command.repositories;
    let dialog = repos.dialog.as_ref()?;
    let results: Rc<[Candidate]> = candidates(s, &dialog.query.text).into();
    let active = active(dialog, &results);
    let active_key = results.get(active).map(Candidate::key);
    let count = results.len();
    let row_height = target_size(touch, ROW_HEIGHT);
    let narrow = touch && width < 320.0;
    let inline = touch && height < 180.0;
    let inset = if touch && height < 200.0 { 6.0 } else { 12.0 };
    let rows = if count == 0 {
        row()
            .h(46.0)
            .px(8.0)
            .items_center()
            .child(label(if repos.loading {
                if narrow {
                    "Finding repositories…"
                } else {
                    "Looking for repositories on the Rex host…"
                }
            } else if dialog.query.text.trim().is_empty() {
                if narrow {
                    "Enter a folder path"
                } else {
                    "Enter a folder on the Rex host"
                }
            } else {
                if narrow {
                    "No matches"
                } else {
                    "No matching repositories"
                }
            }))
    } else {
        let keys = Rc::clone(&results);
        col()
            .key("repo-picker-rows")
            .w_full()
            .gap(ROW_GAP)
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                row_height,
                move |_: &State, index| keys[index].key().into(),
                move |s: &State, index| {
                    candidate_row(
                        s,
                        &results[index],
                        index == active,
                        touch,
                        row_height,
                        narrow,
                    )
                },
            )
            .virtual_overscan(1.0, 0.6)
    };
    let list = col().w_full().px(8.0).py(6.0).child(rows);
    let opening = repos.pending.as_ref().is_some_and(
        |pending| matches!(pending.from, OpenFrom::Picker(id) if id == repos.generation),
    );
    let status = if opening {
        Some("Opening workspace…")
    } else {
        (!touch).then_some("↑ ↓ Move     Return Go     Esc Close")
    };
    let mut controls = row()
        .h(if touch { 47.0 } else { 43.0 })
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(
            status
                .map_or_else(el, |message| label(message).truncate())
                .min_w(0.0)
                .grow(1.0),
        );
    let refresh = || {
        chrome_button(
            "repo-picker-refresh",
            if inline { "↻" } else { "Rescan" },
            false,
            |s, _| s.command.repositories.request(true),
        )
        .press_on_return()
        .min_w(target_size(touch, 0.0))
        .label("Rescan repositories")
        .help("Rescan repositories")
        .h(target_size(touch, 27.0))
    };
    if !inline && repos.worker.is_some() {
        controls = controls.child(refresh());
    }
    let mut query = text_input(&dialog.query, font(15.0, 500.0))
        .key(INPUT)
        .role("searchbox")
        .label("Go to a repo")
        .controls(RESULTS)
        .single_line()
        .align_y(rune::Align::Center)
        .grow(1.0)
        .min_w(0.0)
        .color(color(theme::TEXT))
        .placeholder(
            if narrow {
                "Find repo"
            } else {
                "Repository name or absolute path…"
            },
            color(theme::MUTED),
        )
        .on_edit(|s: &mut State| {
            &mut s
                .command
                .repositories
                .dialog
                .as_mut()
                .expect("Repo picker is open")
                .query
        })
        .on_input_change(|s: &mut State, tx| {
            if let Some(dialog) = &mut s.command.repositories.dialog {
                dialog.selected = None;
            }
            tx.scroll_to_instant(RESULTS, 0.0, 0.0);
        })
        .on_input_key(input_key);
    if touch {
        query = query.h(row_height);
    }
    if let Some(active_key) = active_key {
        query = query.active_descendant(active_key);
    }
    let title = if dialog.for_launch {
        "Choose the task repository"
    } else {
        "Go to a repo"
    };
    let mut modal = crate::ui::controls::dialog("repo-picker", title, crate::theme::CHROME)
        .w((width - 2.0 * inset).clamp(0.0, 610.0))
        .max_h((height - 2.0 * inset).max(0.0))
        .modal_tx(true, close)
        .child(
            row()
                .h(47.0)
                .px(if narrow { 6.0 } else { 12.0 })
                .gap(if narrow { 2.0 } else { 8.0 })
                .items_center()
                .child(query)
                .children((inline && repos.worker.is_some()).then(refresh))
                .child(
                    chrome_button(
                        "repo-picker-close",
                        if narrow { "×" } else { "Close" },
                        false,
                        close,
                    )
                    .label("Close repository picker")
                    .min_w(target_size(touch, 0.0))
                    .h(target_size(touch, 28.0))
                    .press_on_return(),
                ),
        )
        .child(divider())
        .child(
            col()
                .key(RESULTS)
                .role("group")
                .label("Repository results")
                .w_full()
                .h(if count == 0 {
                    58.0
                } else {
                    12.0 + count.min(8) as f32 * (row_height + ROW_GAP)
                })
                .min_h(0.0)
                .shrink()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        );
    if let Some(error) = dialog.error.as_ref().or(repos.warning.as_ref()) {
        modal = modal.child(
            row().key("repo-picker-error").px(12.0).py(6.0).child(
                text(error)
                    .font(font(11.0, 500.0))
                    .color(color(theme::WORKING))
                    .wrap(),
            ),
        );
    }
    if !inline {
        modal = modal
            .child(divider().key("repo-picker-actions-divider"))
            .child(controls.key("repo-picker-actions"));
    }
    Some(form_overlay("repo-picker-overlay", bounds).child(modal))
}
