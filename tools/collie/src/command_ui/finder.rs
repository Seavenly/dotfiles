use std::collections::BTreeMap;
use std::{cmp::Reverse, path::Path, rc::Rc, sync::Arc, time::Duration};

use collie::backend::Target;
use collie::hq::{Agent, Provider, archive::Archive};
use rune::{El, GrowthSpec, Key, KeyEvent, Latest, ScrollSpec, TextEdit, Tx, col, el, row, text};

use super::{Catalog, Group, Tab, navigation::SearchOrigin};
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, label, relative_age, search_overlay, unix_time},
};

const INPUT: &str = "finder-input";
const RESULTS: &str = "finder-results";
const TRY_COMMANDS: &str = "finder-search-commands";
const RESULT_HEIGHT: f32 = 37.0;
const RESULT_GAP: f32 = 2.0;
const VISIBLE_ROWS: usize = 8;
const FOOTER_HEIGHT: f32 = 32.0;
const SYNCHRONOUS_ARCHIVE_LIMIT: usize = 512;

type Rank = (bool, bool, usize, usize, usize, Reverse<Option<u64>>);
type ArchivedHits = Vec<(Rank, usize)>;

#[derive(Clone, PartialEq, Eq)]
enum Choice {
    Open(Target),
    Resume(String, u64),
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Open(&'a Tab<'a>),
    Archived(usize, &'a Agent, u64),
}

impl<'a> Entry<'a> {
    fn title(self) -> &'a str {
        match self {
            Self::Open(tab) => tab.title(),
            Self::Archived(_, agent, _) => &agent.title,
        }
    }

    fn context(self, now: u64) -> String {
        match self {
            Self::Open(tab) => {
                let provider = tab.provider.map_or("Terminal", Provider::name);
                let space = &tab.space.label;
                match tab.group {
                    Some(group) => format!("{} · {provider} · {space}", group.name()),
                    None => format!("{provider} · {space}"),
                }
            }
            Self::Archived(_, agent, at) => {
                let mut detail = agent.provider_name().to_owned();
                if let Some(folder) = Path::new(&agent.cwd)
                    .file_name()
                    .and_then(|name| name.to_str())
                {
                    detail.push_str(&format!(" · {folder}"));
                }
                detail.push_str(" · Archived");
                if let Some(age) = relative_age(at, now) {
                    let when = if age == "now" {
                        "just now".to_owned()
                    } else {
                        format!("{age} ago")
                    };
                    detail.push_str(&format!(" {when}"));
                }
                detail
            }
        }
    }

    fn request(self) -> Option<&'a str> {
        let Self::Open(tab) = self else { return None };
        let request = tab.questions.oldest?;
        if let Some(owner) = &request.agent
            && owner != &tab.agent?.id
        {
            return None;
        }
        Some(&request.body)
    }

    fn note(self, archive: &'a Archive) -> Option<&'a str> {
        match self {
            Self::Open(tab) => self
                .request()
                .or_else(|| {
                    tab.wait
                        .map(|wait| {
                            if wait.ready {
                                wait.result.as_deref().unwrap_or(&wait.note)
                            } else {
                                &wait.note
                            }
                        })
                        .filter(|note| !note.is_empty())
                })
                .or_else(|| (!tab.reason.is_empty()).then(|| tab.reason.as_ref()))
                .or_else(|| {
                    tab.agent?
                        .standing
                        .as_ref()
                        .map(|update| update.summary.as_str())
                }),
            Self::Archived(_, agent, _) => archive
                .waits
                .get(&agent.id)
                .map(|wait| wait.note.as_str())
                .filter(|note| !note.is_empty()),
        }
    }

    fn id(self) -> &'a str {
        match self {
            Self::Open(tab) => &tab.block.block_id,
            Self::Archived(_, agent, _) => &agent.id,
        }
    }

    fn key(self) -> String {
        match self {
            Self::Open(tab) => format!("finder-result/{}", tab.block.block_id),
            Self::Archived(_, agent, _) => format!("finder-archived/{}", agent.id),
        }
    }

    fn choice(self) -> Choice {
        match self {
            Self::Open(tab) => Choice::Open(tab.id()),
            Self::Archived(_, agent, at) => Choice::Resume(agent.id.clone(), at),
        }
    }

    fn selected(self, selection: &Choice) -> bool {
        match (self, selection) {
            (Self::Open(tab), Choice::Open(target)) => {
                tab.space.session_id == target.session && tab.block.block_id == target.block
            }
            (Self::Archived(_, agent, at), Choice::Resume(id, selected)) => {
                agent.id == *id && at == *selected
            }
            _ => false,
        }
    }

    fn tone(self) -> theme::Role {
        match self {
            Self::Open(tab) => tab.group.map_or(theme::MUTED, Group::tone),
            Self::Archived(..) => theme::IRIS,
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Scope {
    #[default]
    All,
    Inbox,
    Pinned,
    Working,
}

impl Scope {
    fn caption(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Inbox => "Inbox",
            Scope::Pinned => "Pinned",
            Scope::Working => "Working",
        }
    }

    fn includes(self, s: &State, tab: &Tab<'_>) -> bool {
        match self {
            Scope::All => true,
            Scope::Inbox => {
                matches!(tab.group, Some(Group::Done | Group::NeedsYou))
                    || tab
                        .agent
                        .is_some_and(|agent| agent.phase == collie::hq::AgentPhase::Done)
            }
            Scope::Pinned => tab.pinned(s),
            Scope::Working => tab.group == Some(Group::Working),
        }
    }

    fn select(self, s: &mut State, tx: &mut Tx) {
        let Some(finder) = &mut s.command.finder else {
            return;
        };
        finder.scope = self;
        finder.selected = None;
        finder.archive_search.submit_when_ready = false;
        finder.search_archive(&s.archive);
        tx.scroll_to_instant(RESULTS, 0.0, 0.0);
        tx.focus_when_shown(INPUT, tx.by_keys());
    }
}

fn filters(active: Scope, touch: bool, width: f32, inbox: usize) -> El {
    let mut filters = row()
        .key("finder-scopes")
        .role("group")
        .label("Filter tasks")
        .w_full()
        .px(7.0)
        .gap(2.0)
        .items_center();
    for (scope, key) in [
        (Scope::All, "finder-all"),
        (Scope::Inbox, "finder-inbox"),
        (Scope::Pinned, "finder-pinned"),
        (Scope::Working, "finder-working"),
    ] {
        let name = if scope == Scope::Inbox && width >= 310.0 {
            format!("Inbox {}", inbox)
        } else {
            scope.caption().to_owned()
        };
        filters = filters.child(
            chrome_button(key, &name, active == scope, move |s, tx| {
                scope.select(s, tx)
            })
            .press_on_return()
            .h(if touch { 44.0 } else { 27.0 })
            .px(if width < 310.0 { 4.0 } else { 8.0 })
            .min_w(if touch { 44.0 } else { 0.0 })
            .shrink()
            .help(match scope {
                Scope::Inbox => "Requests, ready waits and unread replies",
                Scope::All => "All tasks and archived sessions",
                Scope::Pinned => "Pinned agents",
                Scope::Working => "Agents at work",
            }),
        );
    }
    filters
}

pub(super) struct Finder {
    viewport: crate::ui::controls::ListViewport,
    scope: Scope,
    query: TextEdit,
    commands: Option<super::palette::Palette>,
    selected: Option<Choice>,
    previous: Option<Choice>,
    menu_trigger: Option<&'static str>,
    origin: SearchOrigin,
    archive_search: ArchiveSearch,
}

impl Finder {
    fn search_archive(&mut self, archive: &Arc<Archive>) -> bool {
        let query = if self.scope == Scope::All {
            &self.query.text[..]
        } else {
            ""
        };
        self.archive_search.sync(archive, query)
    }

    fn new(s: &State, menu_trigger: Option<&'static str>, origin: SearchOrigin) -> Self {
        let job = Latest::default().debounce(Duration::from_millis(45));
        if let Some(wake) = &s.command.finder_waker {
            job.set_waker(wake.clone());
        }
        // Fix the suggestion for this visit. Only an exact live result can
        // match it. Never use a saved title to resume an archived task.
        let previous = super::navigation::previous_terminal(s).map(Choice::Open);
        Self {
            viewport: Default::default(),
            query: TextEdit::new(""),
            scope: Scope::All,
            commands: None,
            selected: None,
            previous,
            menu_trigger,
            origin,
            archive_search: ArchiveSearch {
                names: Arc::new(crate::servers::search_names(s)),
                job,
                current: None,
                hits: None,
                submit_when_ready: false,
            },
        }
    }

    fn quick_return(&self, entry: Entry<'_>) -> bool {
        self.scope == Scope::All
            && self.query.text.trim().is_empty()
            && self
                .previous
                .as_ref()
                .is_some_and(|choice| entry.selected(choice))
    }

    fn active(&self, options: &[Entry<'_>]) -> usize {
        if let Some(target) = &self.selected
            && let Some(index) = options.iter().position(|entry| entry.selected(target))
        {
            return index;
        }
        0
    }
}

struct ArchiveSearch {
    names: Arc<BTreeMap<String, String>>,
    job: Latest<ArchivedHits>,
    current: Option<(Arc<Archive>, String)>,
    hits: Option<ArchivedHits>,
    submit_when_ready: bool,
}

impl ArchiveSearch {
    fn pending(&self) -> bool {
        self.current.is_some() && self.hits.is_none()
    }

    fn sync(&mut self, archive: &Arc<Archive>, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() || archive.resumable.len() <= SYNCHRONOUS_ARCHIVE_LIMIT {
            if self.current.take().is_none() {
                return false;
            }
            self.job.cancel();
            self.hits = None;
            self.submit_when_ready = false;
            return true;
        }
        let query = query.to_lowercase();
        if self
            .current
            .as_ref()
            .is_some_and(|(loaded, text)| Arc::ptr_eq(loaded, archive) && text == &query)
        {
            return false;
        }
        let request = (archive.clone(), query);
        let names = Arc::clone(&self.names);
        self.job.request(request.clone(), move |(archive, query)| {
            let words: Vec<_> = query.split_whitespace().collect();
            let mut hits = rank_archive(&archive, &query, &words, &names);
            hits.sort_by_key(|(rank, _)| *rank);
            hits
        });
        self.current = Some(request);
        self.hits = None;
        self.submit_when_ready = false;
        true
    }
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    if s.command.finder.is_some() {
        cancel(s, tx);
        return;
    }
    let menu_trigger = s.take_active_menu_trigger();
    let origin = SearchOrigin::Rune(
        menu_trigger
            .or_else(|| tx.focused())
            .map(|key| (key.to_owned(), tx.focus_visible())),
    );
    open(s, tx, menu_trigger, origin);
}

pub(super) fn open(
    s: &mut State,
    tx: &mut Tx,
    menu_trigger: Option<&'static str>,
    origin: SearchOrigin,
) {
    crate::journal::open_overlay(s, crate::journal::Overlay::Finder, origin.key());
    s.command.finder = Some(Finder::new(s, menu_trigger, origin));
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    tx.focus(INPUT, false);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(finder) = &mut s.command.finder else {
        return false;
    };
    let changed = finder.search_archive(&s.archive);
    let Some(hits) = finder.archive_search.job.take() else {
        return changed;
    };
    finder.archive_search.hits = Some(hits);
    if std::mem::take(&mut finder.archive_search.submit_when_ready) && tx.focused() == Some(INPUT) {
        let catalog = Catalog::new(s);
        let finder = s.command.finder.as_ref().expect("Finder is still open");
        let options = matches(s, &catalog, finder);
        if let Some(entry) = options.get(finder.active(&options)) {
            choose(s, tx, &entry.choice());
        }
    }
    true
}

fn cancel(s: &mut State, tx: &mut Tx) {
    let Some(finder) = s.command.finder.take() else {
        return;
    };
    crate::journal::close_overlay(s, crate::journal::Overlay::Finder, false);
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    if let Some(trigger) = finder.menu_trigger {
        tx.focus_when_shown(trigger, tx.by_keys());
    } else if finder.commands.is_some()
        && let SearchOrigin::Rune(Some((key, ring))) = &finder.origin
    {
        tx.return_focus(key.clone(), *ring);
    }
    #[cfg(collie_webview)]
    finder.origin.restore_browser(s, tx);
}

pub(super) fn from_commands(
    s: &mut State,
    tx: &mut Tx,
    palette: super::palette::Palette,
    origin: SearchOrigin,
    query: TextEdit,
) {
    open(s, tx, None, origin);
    let finder = s.command.finder.as_mut().expect("Finder was just opened");
    finder.query = query;
    finder.search_archive(&s.archive);
    finder.commands = Some(palette);
}

// Only offer a handoff after the archive has answered. A pending search
// can still resolve to a real terminal. Never overwrite an earlier command.
fn can_search_commands(s: &State, finder: &Finder) -> bool {
    finder.scope == Scope::All
        && !finder.query.text.trim().is_empty()
        && !finder.archive_search.pending()
        && s.archive_error.is_none()
        && !s.archive_loading()
        && finder.commands.as_ref().is_none_or(|palette| !palette.has_query())
}

fn search_commands(s: &mut State, tx: &mut Tx) {
    let Some(finder) = &s.command.finder else { return };
    if !can_search_commands(s, finder) {
        return;
    }
    commands(s, tx);
    if let Some(palette) = &mut s.command.palette {
        palette.search_task_query();
    }
}

fn commands(s: &mut State, tx: &mut Tx) {
    let Some(finder) = s.command.finder.take() else {
        return;
    };
    if let Some(palette) = finder.commands {
        // Preserve the original visit so a new connection cannot inherit its actions.
        super::palette::resume(s, tx, palette, finder.query);
    } else if super::palette::open(s, tx, finder.origin.clone()) {
        s.command.palette.as_mut().unwrap().task_query = finder.query;
    } else {
        s.command.finder = Some(finder);
        return;
    }
    crate::journal::close_overlay(s, crate::journal::Overlay::Finder, true);
}

fn choose(s: &mut State, tx: &mut Tx, choice: &Choice) {
    s.command.finder = None;
    crate::journal::close_overlay(s, crate::journal::Overlay::Finder, true);
    s.hide_report();
    s.show_command(tx);
    match choice {
        Choice::Open(target) => s.open_terminal(target, tx),
        Choice::Resume(id, at) => s.resume_agent(id, *at),
    }
}

fn fuzzy_score(word: &str, field: &str, fuzzy: bool) -> Option<usize> {
    if field == word {
        return Some(0);
    }
    if field.starts_with(word) {
        return Some(2);
    }
    let separator = |letter: char| {
        letter.is_whitespace() || matches!(letter, '/' | '.' | '_' | '-' | ':' | '#')
    };
    let mut literals = field.match_indices(word);
    let first = literals.next();
    if first
        .into_iter()
        .chain(literals)
        .any(|(index, _)| field[..index].chars().next_back().is_some_and(separator))
    {
        return Some(3);
    }
    let length = word.chars().count();
    let can_abbreviate =
        fuzzy && length >= 2 && !word.chars().any(|letter| letter.is_ascii_digit());
    if can_abbreviate
        && field
            .split(separator)
            .filter_map(|part| part.chars().next())
            .take(length)
            .eq(word.chars())
    {
        return Some(4);
    }
    if let Some((index, _)) = first {
        return Some(5 + index.min(14));
    }
    if !can_abbreviate {
        return None;
    }
    let mut chars = word.chars();
    let mut next = chars.next()?;
    let mut start = None;
    for (index, letter) in field.chars().enumerate() {
        if letter == next {
            let first = *start.get_or_insert(index);
            if let Some(letter) = chars.next() {
                next = letter;
            } else {
                let span = index - first + 1;
                return (span <= length * 3).then_some(24 + span + first.min(15));
            }
        }
    }
    None
}

pub(crate) fn match_words(words: &[&str], fields: &[(&str, usize, bool)]) -> Option<usize> {
    words.iter().try_fold(0, |score, word| {
        let mut best: Option<usize> = None;
        for &(text, weight, fuzzy) in fields {
            // Fuzzy matching adds a nonnegative cost. A field's weight is the
            // best it can possibly score, even on an exact match.
            if best.is_some_and(|cost| cost <= weight) {
                continue;
            }
            if let Some(cost) = fuzzy_score(word, text, fuzzy) {
                let cost = cost + weight;
                best = Some(best.map_or(cost, |best| best.min(cost)));
            }
        }
        best.map(|cost| score + cost)
    })
}

fn archive_entry(archive: &Archive, position: usize) -> Option<Entry<'_>> {
    let agent = archive.agents.get(position)?;
    Some(Entry::Archived(position, agent, agent.archived_at?))
}

fn server_name<'a>(s: &'a State, tab: &Tab<'_>) -> Option<&'a str> {
    if !crate::servers::multiple(s) {
        return None;
    }
    crate::servers::name(s, collie::server_id::server_of(&tab.space.session_id))
}

fn rank(entry: Entry<'_>, archive: &Archive, query: &str, words: &[&str], server: Option<&str>) -> Option<Rank> {
    use collie::{server_id::local, terminal_screen::SessionLink};
    // A copied reference ends in the link. Ignore names and shell commands in it.
    if let Some(url) = words.last().filter(|word| word.starts_with("collie://")) {
        let matches = match SessionLink::parse(url)? {
            SessionLink::Agent(id) => {
                let agent = match entry {
                    Entry::Open(tab) => tab.agent?,
                    Entry::Archived(_, agent, _) => agent,
                };
                local(&agent.id).eq_ignore_ascii_case(id)
            }
            SessionLink::Terminal(session, block) => {
                let Entry::Open(tab) = entry else { return None };
                local(&tab.space.session_id).strip_prefix("session:") == Some(session)
                    && local(&tab.block.block_id).strip_prefix("block:") == Some(block)
            }
        };
        return matches.then_some((false, false, 0, 0, 0, Reverse(None)));
    }
    let (folder, space, provider, subject, note, stage, archived_at) = match entry {
        Entry::Open(tab) => (
            tab.folder(),
            tab.space.label.as_str(),
            tab.provider.map_or("terminal", Provider::name),
            tab.group.map_or("", Group::name),
            tab.wait.map(|wait| wait.note.as_str()),
            stage(tab),
            None,
        ),
        Entry::Archived(_, agent, at) => (
            agent.cwd.as_str(),
            "",
            agent.provider_name(),
            "archived",
            archive.waits.get(&agent.id).map(|wait| wait.note.as_str()),
            Group::ALL.len() + 1,
            Some(at),
        ),
    };
    let title = entry.title().to_lowercase();
    let folder = folder.to_lowercase();
    let question = entry.request().map(str::to_lowercase);
    let fields = [
        (question.as_deref().unwrap_or(""), 9, false),
        (title.as_str(), 0, true),
        (
            folder
                .rsplit('/')
                .find(|part| !part.is_empty())
                .unwrap_or(""),
            8,
            true,
        ),
        (&space.to_lowercase(), 4, true),
        (&server.unwrap_or("").to_lowercase(), 4, false),
        (&provider.to_lowercase(), 4, false),
        (&subject.to_lowercase(), 6, false),
        (&note.unwrap_or("").to_lowercase(), 8, false),
        (folder.as_str(), 10, false),
    ];
    let score = match_words(words, &fields)?;
    Some((
        title != query,
        !title.starts_with(query),
        score / 12,
        stage,
        score,
        Reverse(archived_at),
    ))
}

fn stage(tab: &Tab<'_>) -> usize {
    Group::ALL
        .iter()
        .position(|stage| tab.group == Some(*stage))
        .unwrap_or(Group::ALL.len())
}

pub(crate) fn rank_archive(
    archive: &Archive,
    query: &str,
    words: &[&str],
    names: &BTreeMap<String, String>,
) -> ArchivedHits {
    archive
        .resumable
        .iter()
        .filter_map(|&position| {
            let entry = archive_entry(archive, position)?;
            let owner = collie::server_id::server_of(&archive.agents[position].id);
            let server = names.get(owner).map(String::as_str);
            Some((rank(entry, archive, query, words, server)?, position))
        })
        .collect()
}

fn matches<'a>(s: &'a State, catalog: &'a Catalog<'a>, finder: &Finder) -> Vec<Entry<'a>> {
    let archive = &s.archive;
    let query = finder.query.text.trim().to_lowercase();
    if finder.scope != Scope::All {
        let words = query.split_whitespace().collect::<Vec<_>>();
        let mut filtered: Vec<_> = catalog
            .all()
            .filter(|tab| finder.scope.includes(s, tab))
            .filter_map(|tab| {
                let entry = Entry::Open(tab);
                let rank = if query.is_empty() {
                    (false, false, 0, stage(tab), 0, Reverse(None))
                } else {
                    rank(entry, archive, &query, &words, server_name(s, tab))?
                };
                Some((rank, entry))
            })
            .collect();
        filtered.sort_by_key(|(rank, _)| *rank);
        return filtered.into_iter().map(|(_, entry)| entry).collect();
    }
    if query.is_empty() {
        let mut open: Vec<_> = catalog.all().collect();
        open.sort_by_key(|tab| (!finder.quick_return(Entry::Open(tab)), stage(tab)));
        return open
            .into_iter()
            .map(Entry::Open)
            .chain(
                archive
                    .resumable
                    .iter()
                    .filter_map(|&position| archive_entry(archive, position)),
            )
            .collect();
    }

    let words: Vec<_> = query.split_whitespace().collect();
    let local_hits;
    let archive_hits = if archive.resumable.len() <= SYNCHRONOUS_ARCHIVE_LIMIT {
        local_hits = rank_archive(archive, &query, &words, &finder.archive_search.names);
        local_hits.as_slice()
    } else if finder
        .archive_search
        .current
        .as_ref()
        .is_some_and(|(loaded, text)| Arc::ptr_eq(loaded, archive) && text == &query)
    {
        finder.archive_search.hits.as_deref().unwrap_or_default()
    } else {
        &[]
    };
    let mut matches: Vec<_> = catalog
        .all()
        .filter_map(|tab| {
            let entry = Entry::Open(tab);
            Some((rank(entry, archive, &query, &words, server_name(s, tab))?, entry))
        })
        .chain(
            archive_hits
                .iter()
                .filter_map(|&(rank, position)| Some((rank, archive_entry(archive, position)?))),
        )
        .collect();
    matches.sort_by_key(|(rank, _)| *rank);
    matches.into_iter().map(|(_, entry)| entry).collect()
}

pub(crate) fn open_session(s: &mut State, url: &str, tx: &mut Tx) {
    open(s, tx, None, SearchOrigin::Rune(None));
    if let Some(finder) = &mut s.command.finder {
        finder.query = TextEdit::new(url);
        query_changed(s, tx);
    }
}

fn query_changed(s: &mut State, tx: &mut Tx) {
    if let Some(finder) = &mut s.command.finder {
        finder.selected = None;
        finder.archive_search.submit_when_ready = false;
        finder.search_archive(&s.archive);
    }
    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let step = if event.mods.ctrl && !event.mods.alt && !event.mods.logo && !event.mods.shift {
        match event.key {
            Key::Command('n') => Some(true),
            Key::Command('p') => Some(false),
            _ => return false,
        }
    } else if event.mods == Default::default() {
        match event.key {
            Key::Down | Key::PageDown => Some(true),
            Key::Up | Key::PageUp => Some(false),
            Key::Enter => None,
            _ => return false,
        }
    } else {
        return false;
    };
    let Some(finder) = &s.command.finder else {
        return false;
    };
    if step.is_none() && finder.archive_search.pending() {
        if !tx.key_repeat() {
            s.command
                .finder
                .as_mut()
                .expect("Finder is open")
                .archive_search
                .submit_when_ready = true;
        }
        tx.live_only();
        return true;
    }
    let catalog = Catalog::new(s);
    let options = matches(s, &catalog, finder);
    if options.is_empty() {
        if step.is_none() && !tx.key_repeat() && can_search_commands(s, finder) {
            search_commands(s, tx);
        }
        return true;
    }
    let current = finder.active(&options);
    if let Some(down) = step {
        let next = finder.viewport.next(&event.key, down, current, options.len());
        let choice = options[next].choice();
        tx.scroll_into_view_in(RESULTS, options[next].key());
        let finder = s.command.finder.as_mut().expect("Finder is open");
        finder.selected = Some(choice);
        finder.archive_search.submit_when_ready = false;
    } else if !tx.key_repeat() {
        let choice = options[current].choice();
        choose(s, tx, &choice);
    }
    true
}

struct ResultRow {
    key: String,
    id: String,
    choice: Choice,
    title: String,
    context: String,
    note: Option<String>,
    tone: theme::Role,
}

impl ResultRow {
    fn from_entry(archive: &Archive, entry: Entry<'_>, now: u64) -> Self {
        Self {
            key: entry.key(),
            id: entry.id().to_owned(),
            choice: entry.choice(),
            title: entry.title().to_owned(),
            context: entry.context(now),
            note: entry.note(archive).map(str::to_owned),
            tone: entry.tone(),
        }
    }

    fn view(&self, active: bool, note_width: f32, height: f32) -> El {
        let choice = self.choice.clone();
        let secondary = theme::secondary_text(active);
        let mut accessible = format!("{} · {}", self.title, self.context);
        if let Some(note) = &self.note {
            accessible.push_str(&format!(" · {note}"));
        }
        crate::ui::controls::search_result(active, height)
            .label(&accessible)
            .help(&accessible)
            .on_press_tx(move |s: &mut State, tx| choose(s, tx, &choice))
            .child(el().size(6.0, 6.0).radius(3.0).fill(color(self.tone)))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(&self.title)
                            .font(crate::ui::type_scale::result_title())
                            .color(color(theme::TEXT))
                            .truncate(),
                    )
                    .child(
                        text(&self.context)
                            .key(format!("finder-context/{}", self.id))
                            .font(font(10.0, 450.0))
                            .color(color(secondary))
                            .truncate(),
                    ),
            )
            .children(self.note.as_ref().map(|note| {
                text(note)
                    .key(format!("finder-note/{}", self.id))
                    .font(font(11.0, 450.0))
                    .color(color(secondary))
                    .max_w(note_width)
                    .min_w(0.0)
                    .truncate()
            }))
    }
}

enum VisibleRow {
    Open(Box<ResultRow>),
    Archived(usize),
}

pub(super) fn view(s: &State, bounds @ [_, _, width, _]: [f32; 4], touch: bool) -> Option<El> {
    let finder = s.command.finder.as_ref()?;
    let dialog_width = (width - 24.0).clamp(0.0, 610.0);
    let note_width = dialog_width / 3.0;
    let catalog = Catalog::new(s);
    let options = matches(s, &catalog, finder);
    let active = finder.active(&options);
    let row_height = if touch { 44.0 } else { RESULT_HEIGHT };
    let verb = match options.get(active) {
        Some(Entry::Archived(..)) => "Resume",
        _ => "Open",
    };
    let try_commands = options.is_empty() && can_search_commands(s, finder);
    let footer = if try_commands {
        "Return Search commands     Esc Close".to_owned()
    } else if options.is_empty() {
        "Esc Close".to_owned()
    } else {
        format!("↑ ↓ Move     Return {verb}     Esc Close")
    };
    // With a tall keyboard, reserve one complete actionable result. Filters
    // take priority over the passive count, particularly to get back to All.
    let short = touch && bounds[3] < 235.0;
    let show_filters = bounds[3] >= if touch { 180.0 } else { 235.0 }
        && (finder.scope != Scope::All || catalog.all().any(|tab| tab.group.is_some()));
    let count = if finder.archive_search.pending() {
        "Searching archive…".to_owned()
    } else if finder.scope == Scope::All && finder.query.text.trim().is_empty() {
        let archived = options
            .iter()
            .filter(|entry| matches!(entry, Entry::Archived(..)))
            .count();
        format!("{} open · {archived} archived", options.len() - archived)
    } else {
        format!("{} matching", options.len())
    };
    let viewport_height =
        |count: usize| 12.0 + count.min(VISIBLE_ROWS) as f32 * (row_height + RESULT_GAP);
    let result_height = if options.is_empty() {
        60.0
    } else {
        viewport_height(options.len())
    };
    let mut results = col().w_full().px(7.0).py(6.0);
    if try_commands {
        results = results.child(
            crate::ui::controls::search_result(true, row_height)
                .key(TRY_COMMANDS)
                .label("No matching tasks. Search commands with this query")
                .on_press_tx(search_commands)
                .preserve_focus_on_press(true)
                .child(
                    col().min_w(0.).gap(1.)
                        .child(text("Search commands").font(crate::ui::type_scale::result_title())
                            .color(color(theme::TEXT)).truncate())
                        .child(label("No matching tasks").font(crate::ui::type_scale::metadata())
                            .color(color(theme::secondary_text(true))).truncate()),
                ),
        );
    } else if options.is_empty() {
        results = results.child(row().h(48.0).px(9.0).items_center().child(label(
            if finder.archive_search.pending() {
                if short { count.as_str() } else { "" }
            } else if finder.scope != Scope::All {
                match finder.scope {
                    _ if !finder.query.text.trim().is_empty() => "No matching tasks in this filter",
                    Scope::Inbox => "You’re caught up",
                    Scope::Pinned => "Pin a task in Sessions to keep it here",
                    _ => "No agents working",
                }
            } else if let Some(error) = s.archive_error.as_deref() {
                error
            } else if s.archive_loading() {
                "Loading archived conversations…"
            } else if finder.query.text.trim().is_empty() {
                "No live terminals or archived sessions"
            } else {
                "No matching tasks"
            },
        )));
    } else {
        let now = unix_time();
        let open_positions: Vec<_> = options
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry {
                Entry::Open(tab) => Some((index, tab.block.block_id.as_str())),
                Entry::Archived(..) => None,
            })
            .collect();
        // An immutable archive snapshot and query fix the order of archived matches.
        // Live terminals can interleave with them as questions and waits change.
        let row_version = (
            Arc::as_ptr(&s.archive),
            finder.query.text.trim().to_lowercase(),
            finder.archive_search.hits.is_some(),
            open_positions,
            touch,
        );
        let rows: Rc<[VisibleRow]> = options
            .iter()
            .map(|&entry| match entry {
                Entry::Open(tab) => {
                    let mut row = ResultRow::from_entry(&s.archive, entry, now);
                    if let Some(server) = server_name(s, tab) {
                        row.context.insert_str(0, &format!("{server} · "));
                    }
                    if finder.quick_return(entry) {
                        row.context.insert_str(0, "Previous · ");
                    }
                    VisibleRow::Open(Box::new(row))
                }
                Entry::Archived(position, ..) => VisibleRow::Archived(position),
            })
            .collect();
        let keys = Rc::clone(&rows);
        let archive = Arc::clone(&s.archive);
        let mounted_archive = Arc::clone(&archive);
        results = results.child(
            col()
                .key("finder-rows")
                .w_full()
                .gap(RESULT_GAP)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    rows.len(),
                    row_height,
                    move |_: &State, index| match &keys[index] {
                        VisibleRow::Open(row) => row.key.clone().into(),
                        VisibleRow::Archived(position) => {
                            format!("finder-archived/{}", archive.agents[*position].id).into()
                        }
                    },
                    move |s: &State, index| match &rows[index] {
                        VisibleRow::Open(row) => row.view(index == active, note_width, row_height),
                        VisibleRow::Archived(position) => {
                            let entry = archive_entry(&mounted_archive, *position)
                                .expect("An archive search row has a saved identity");
                            let mut row = ResultRow::from_entry(&mounted_archive, entry, now);
                            let target = &mounted_archive.agents[*position].target;
                            if let Some(server) = crate::servers::label(s, target) {
                                row.context.insert_str(0, &format!("{server} · "));
                            }
                            row.view(index == active, note_width, row_height)
                        }
                    },
                )
                // Keep one screen of matches on either side for paging,
                // even after an asynchronous archive search completes.
                .virtual_overscan(1.0, 0.5)
                .virtual_rows_version(row_version),
        );
    }
    let mut query = crate::ui::controls::search_input(
        &finder.query,
        INPUT,
        "Search open tasks and archived sessions",
        RESULTS,
        if touch {
            "Search tasks…"
        } else {
            "Task, space, folder, or wait note…"
        },
    )
    .on_edit(|s: &mut State| &mut s.command.finder.as_mut().expect("finder is open").query)
    .on_input_change(query_changed)
    .on_input_key(input_key);
    if let Some(&active) = options.get(active) {
        query = query.active_descendant(active.key());
    } else if try_commands {
        query = query.active_descendant(TRY_COMMANDS);
    }
    // A keyboard or hinge can hide the strip after a filter was chosen.
    // Keep that filter visible and removable without discarding the query.
    let switch = if !show_filters && finder.scope != Scope::All {
        let caption = finder.scope.caption();
        chrome_button("finder-clear-scope", &format!("{caption} ×"), true, |s, tx| {
            Scope::All.select(s, tx);
        })
        .label(format!("Clear {caption} filter and search all tasks"))
        .press_on_return()
    } else {
        chrome_button("finder-commands", "Commands", false, commands)
    };
    let clear = (!finder.query.text.is_empty()).then(|| {
        crate::ui::controls::clear_search("finder-clear", INPUT, touch, |s, tx| {
            if let Some(finder) = &mut s.command.finder {
                finder.query.clear();
                query_changed(s, tx);
            }
        })
    });
    let search = crate::ui::controls::search_bar(
        query,
        clear,
        switch,
        chrome_button("finder-close", "Close", false, cancel),
        touch,
        dialog_width,
    );
    let dialog =
        crate::ui::controls::dialog("terminal-finder", "Find a task", crate::theme::CHROME)
            .w(dialog_width)
            .shrink()
            .modal_tx(true, cancel)
            .child(search)
            .children(show_filters.then(|| {
                let inbox = catalog
                    .all()
                    .filter(|tab| Scope::Inbox.includes(s, tab))
                    .count();
                filters(finder.scope, touch, dialog_width, inbox)
            }))
            .child(divider())
            .child(
                col()
                    .key(RESULTS)
                    .on_scroll_offset(finder.viewport.observe())
                    .role("listbox")
                    .label("Matching tasks")
                    .w_full()
                    .h(result_height)
                    .min_h(0.0)
                    .shrink()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(results),
            )
            .children((!short).then(divider))
            .children((!short).then(|| {
                row()
                    .h(FOOTER_HEIGHT)
                    .px(14.0)
                    .items_center()
                    .child(
                        label(count)
                            .key("finder-result-count")
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .children((!touch).then(|| label(footer)))
            }));
    Some(search_overlay("finder-overlay", bounds).child(dialog))
}

#[cfg(test)]
mod tests {
    use super::match_words;

    #[test]
    fn abbreviations_rank_word_initials_above_a_match_inside_a_word() {
        let score = |field| match_words(&["fl"], &[(field, 0, true)]).unwrap();
        assert!(score("fix login") < score("conflict"));
        assert!(score("test flow") < score("fix login"));
        assert!(score("flow tests") < score("test flow"));
        assert_eq!(match_words(&["42"], &[("feature-4-fix-2", 0, true)]), None);
    }

    #[test]
    fn lower_weight_fields_still_compete_after_a_more_expensive_match() {
        let fields = [
            ("work queue", 4, true),
            ("queue", 8, false),
            ("queue tools", 0, true),
        ];
        assert_eq!(match_words(&["queue", "work"], &fields), Some(8));
    }
}
