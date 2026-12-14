//! The shared workspace's browser and task report surface.

use collie::{
    backend::Target,
    report_link::ReportLink,
    server_id::{local, qualify, server_of},
    terminal_screen::WebLink,
    worker::{Connection, ReviewQuestionDestination},
};
#[cfg(target_os = "macos")]
use rune::WindowHandle;
use rune::{El, Key, KeyEvent, Tx, Waker, col, row, text};
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::path::Path;

use crate::{
    State,
    command_ui::navigation::ReportReadingPosition,
    reports::{self, Binding, PatchLinkError, PatchReturn, PatchWorkspace, Source},
    theme,
    ui::{chrome_button, color, font, label, menu_item, primary_button, with_availability},
};

mod find;
#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "android")]
#[path = "local_html/android.rs"]
mod native;
pub(crate) mod outline;
mod platform;
use native::{Shortcut, Status};
pub(crate) use platform::ReportSelection;

pub(super) fn setup(wake: Waker) {
    native::setup(wake);
}

#[derive(Default)]
pub(super) struct View {
    mode: Mode,
    placement: Placement,
    parked_report: Option<Report>,
    linked_patch_source: Option<PatchReturn>,
    status: Status,
    link_error: Option<PatchLinkError>,
    find: Option<find::Find>,
    outline: Option<outline::Outline>,
    toolbar_width: f32,
    folded_toolbar: bool,
    tools_open: bool,
    outline_memory: Option<outline::Memory>,
    focus_request: Option<FocusRequest>,
    selection_request: Option<ReportSelectionRequest>,
    quote_jump: Option<QuoteJump>,
    /// The page, drafts, and open comment the page's marks were last painted for.
    marked_drafts: Option<(u64, u64, Option<crate::review_ui::drafts::Anchor>)>,
    /// How many saved comments the page shows, for stepping between them.
    page_comments: usize,
    caption_epoch: Option<u64>,
    page_caption: Option<String>,
    incoming_report: Option<String>,
    link_deadline: Option<std::time::Instant>,
    /// The report location left open on each Command terminal during this connection.
    left_reports: HashMap<Target, reports::Bookmark>,
    /// The still of the page shown in its place while a dialog covers it.
    cover: rune::Pixels,
    cover_shown: bool,
    /// Where the page shows, in Collie's points: left, top, width and height.
    surface: [f32; 4],
}

struct FocusRequest {
    placeholder: &'static str,
    previous: Option<String>,
}

struct QuoteJump {
    path: String,
    span: reports::Span,
    quote: String,
    revision: Option<String>,
}

struct ReportSelectionRequest {
    binding: Binding,
    destination: CommentDestination,
    modified: Option<u64>,
    revision: Option<String>,
    page_revision: Option<String>,
    url: String,
    from_page: bool,
}

#[derive(PartialEq, Eq)]
enum CommentDestination {
    Review {
        selection: u64,
        owner: Option<String>,
    },
    Command {
        selection: u64,
        key: Option<String>,
        owner: Option<String>,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Placement {
    #[default]
    Command,
    Review,
}

#[derive(Default)]
enum Mode {
    #[default]
    Terminal,
    Local,
    ConfiguredReport,
    Web(WebLink),
    Task(Report),
}

const FIND_IN_ACTIONS_WIDTH: f32 = 160.0;

struct Report {
    binding: Binding,
    title: String,
    source: Source,
}

fn load(source: &Source) {
    if let Source::Published { url, .. } = source {
        native::open_report(url);
    } else {
        native::clear();
    }
}

impl View {
    pub(super) fn opening_report_or_document(&self) -> bool {
        self.open() || self.incoming_report.is_some()
    }

    #[cfg(target_os = "android")]
    pub(super) fn reset_connection(&mut self) {
        self.hide();
        native::clear();
        *self = Self::default();
    }

    pub(super) fn configured() -> Self {
        let mode = if collie::legacy::var_os("COLLIE_REPORT_URL").is_some() {
            Mode::ConfiguredReport
        } else if collie::legacy::var_os("COLLIE_HTML").is_some() {
            Mode::Local
        } else {
            Mode::Terminal
        };
        Self {
            mode,
            ..Self::default()
        }
    }

    pub(super) fn open(&self) -> bool {
        !matches!(self.mode, Mode::Terminal)
    }

    #[cfg(target_os = "android")]
    pub(super) fn showing_local(&self) -> bool {
        matches!(self.mode, Mode::Local)
    }

    /// The task report the page shows, beside its terminal or in Review.
    /// The web or file page the Browser view shows, if it shows one.
    pub(crate) fn web_link(&self) -> Option<&WebLink> {
        match &self.mode {
            Mode::Web(link) => Some(link),
            _ => None,
        }
    }

    pub(crate) fn shown_report(&self) -> Option<&Binding> {
        self.task_binding()
    }

    pub(crate) fn review_report_title(&self) -> Option<&str> {
        match &self.mode {
            Mode::Task(report) if self.in_review() => Some(&report.title),
            _ => None,
        }
    }

    /// Whether `binding`'s report shows in Command, where a comment opens over it.
    pub(crate) fn shows_in_command(&self, binding: &Binding) -> bool {
        self.placement == Placement::Command && self.task_binding() == Some(binding)
    }

    /// The terminal whose report shows in Command.
    pub(super) fn command_report_terminal(&self) -> Option<&Target> {
        self.task_binding()
            .filter(|_| self.placement == Placement::Command)
            .map(|binding| &binding.target)
    }

    pub(super) fn in_review(&self) -> bool {
        self.review_binding().is_some()
    }

    fn task_binding(&self) -> Option<&Binding> {
        if let Mode::Task(report) = &self.mode {
            Some(&report.binding)
        } else {
            None
        }
    }

    pub(super) fn review_binding(&self) -> Option<&Binding> {
        if self.placement == Placement::Review {
            self.task_binding()
        } else {
            None
        }
    }

    pub(super) fn hide(&mut self) {
        if self.open() {
            self.mode = Mode::Terminal;
            self.placement = Placement::Command;
            self.status = Status::Empty;
            self.link_error = None;
            self.find = None;
            self.outline = None;
            self.tools_open = false;
            self.outline_memory = None;
            self.focus_request = None;
            self.selection_request = None;
            self.quote_jump = None;
            native::review_keys(false, false);
            native::hide();
        }
    }

    pub(super) fn park_report(&mut self, binding: &Binding) {
        if self.status != Status::Ready {
            return;
        }
        let mode = std::mem::take(&mut self.mode);
        self.mode = match mode {
            Mode::Task(report) if &report.binding == binding => {
                self.parked_report = Some(report);
                self.link_error = None;
                self.find = None;
                self.tools_open = false;
                if let Some(outline) = self.outline.take() {
                    self.outline_memory = Some(outline.memory(None));
                }
                self.focus_request = None;
                self.selection_request = None;
                self.quote_jump = None;
                self.placement = Placement::Command;
                native::review_keys(false, false);
                native::park();
                Mode::Terminal
            }
            other => other,
        };
    }

    pub(super) fn discard_parked_report(&mut self) {
        if self.parked_report.take().is_some() {
            self.outline_memory = None;
            native::clear();
        }
    }

    pub(super) fn clear_linked_patch_source(&mut self) {
        self.linked_patch_source = None;
    }

    pub(super) fn patch_return(&self) -> Option<&PatchReturn> {
        self.linked_patch_source.as_ref()
    }

    pub(super) fn set_patch_return(&mut self, return_to: Option<PatchReturn>) {
        self.linked_patch_source = return_to;
    }

    pub(super) fn show_local(&mut self) {
        self.discard_parked_report();
        self.mode = Mode::Local;
        self.placement = Placement::Command;
        native::review_keys(false, false);
        self.find = None;
        self.tools_open = false;
        self.link_error = None;
        self.focus_request = None;
        native::show_local();
        self.status = native::status();
    }
}

pub(super) fn sync_cover(s: &State) {
    native::review_keys(s.html.in_review(), s.command.terminal_prefix_enabled());
    native::set_covered(native_cover(s));
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Cover {
    #[default]
    Uncovered,
    Replaced,
    Still,
}

impl Cover {
    fn covered(self) -> bool {
        self != Self::Uncovered
    }
}

fn native_cover(s: &State) -> Cover {
    if s.html.showing_tools() {
        Cover::Replaced
    } else if covered(s) {
        Cover::Still
    } else {
        Cover::Uncovered
    }
}

impl View {
    fn compact_toolbar(&self) -> bool {
        self.folded_toolbar
            || (self.toolbar_width > 0.0 && self.toolbar_width < 360.0 && matches!(self.mode, Mode::Task(_)))
    }

    fn find_in_actions(&self) -> bool {
        self.compact_toolbar() && self.toolbar_width < FIND_IN_ACTIONS_WIDTH
    }

    fn showing_tools(&self) -> bool {
        self.open()
            && self.compact_toolbar()
            && self.tools_open
            && self.find.is_none()
            && self.outline.is_none()
    }
}

fn close_tools(s: &mut State, tx: &mut Tx) {
    s.html.tools_open = false;
    tx.focus_when_shown("browser-more", tx.by_keys());
}

fn keep_report_in_view(s: &mut State) {
    if s.compact_layout && s.html.in_review() && s.review_detail_visible() {
        s.compact_review_pane = crate::review_ui::CompactPane::Detail;
    }
}

fn covered(s: &State) -> bool {
    let compact_overlay = s.compact_layout
        && (s.compact_drawer.is_some()
            || (s.html.in_review() && !s.review_detail_visible())
            || (s.today.open && !s.compact_today_terminal));
    #[cfg(target_os = "android")]
    let compact_overlay = compact_overlay || (s.android.editing && !s.html.showing_local());
    compact_overlay
        || crate::command_ui::workspace_overlay_open(s)
        || (s.html.in_review() && s.review_report_covered())
}

pub(super) fn cover_watch(s: &State) -> Option<El> {
    s.html.open().then(|| {
        // The native web view sits above Rune even when a modal leaves the layout intact.
        rune::el()
            .key(match native_cover(s) {
                Cover::Replaced => "browser-replaced",
                Cover::Still => "browser-covered",
                Cover::Uncovered => "browser-uncovered",
            })
            .pin(Some(0.0), None, Some(0.0), None)
            .size(0.0, 0.0)
            .on_mount(|s: &mut State, tx| {
                sync_cover(s);
                tx.live_only();
            })
    })
}

pub(super) fn return_to_terminal(s: &mut State, tx: &mut Tx) {
    if s.show_review_diff(tx) {
        return;
    }
    s.hide_report();
    #[cfg(target_os = "android")]
    if s.android.editing {
        return;
    }
    tx.focus_when_shown("terminal", tx.by_keys());
}

fn leave_page(s: &mut State, tx: &mut Tx, history_first: bool) {
    use crate::report_keyboard::{EscapeDestination, escape_destination};

    if s.html.showing_tools() {
        close_tools(s, tx);
        return;
    }
    if outline::dismiss(s, tx) || find::dismiss(s, tx) {
        return;
    }
    match escape_destination(
        history_first,
        can_go_back(&s.html),
        native::showing_subpage(),
    ) {
        EscapeDestination::History => go_back(s, tx),
        EscapeDestination::Overview => show_overview(s, tx),
        EscapeDestination::Workspace => return_to_terminal(s, tx),
    }
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.html.open() || covered(s) {
        return false;
    }
    let system_back = crate::system_back::is_back(event);
    if s.html.in_review() && !system_back && s.focused_review_agent(tx).is_some() {
        return false;
    }
    if event.key == Key::Escape && event.mods == Default::default() {
        if !tx.key_repeat() {
            leave_page(s, tx, system_back || cfg!(target_os = "android"));
        }
        return true;
    }
    let mods = event.mods;
    if !crate::report_keyboard::primary(mods, cfg!(target_os = "macos")) {
        return false;
    }
    let pressed = |key| event.is_command(key) || tx.key_base() == Some(key);
    if s.html.task_binding().is_some() && mods.shift {
        let action: Option<fn(&mut State, &mut Tx)> = if pressed('m') {
            Some(comment_selection)
        } else if pressed('d') {
            Some(open_report_drafts)
        } else if s.html.in_review() && pressed('o') {
            Some(outline::open)
        } else {
            None
        };
        if let Some(action) = action {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
    }
    if !mods.shift {
        let action: Option<fn(&mut State, &mut Tx)> = if pressed('[') && s.html.in_review() {
            Some(return_to_terminal)
        } else if pressed('[') && can_go_back(&s.html) {
            Some(go_back)
        } else if cfg!(target_os = "android") && pressed('w') {
            Some(|s, tx| leave_page(s, tx, false))
        } else if pressed('r') {
            Some(reload)
        } else if pressed('f') {
            Some(find::open)
        } else {
            None
        };
        if let Some(action) = action {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
    }
    false
}

fn browser_chord(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "Command-"
    } else {
        "Ctrl-"
    };
    format!("{modifier}{key}")
}

fn can_go_back(view: &View) -> bool {
    matches!(
        view.mode,
        Mode::Task(_) | Mode::ConfiguredReport | Mode::Web(_)
    ) && native::can_go_back()
}

fn go_back(s: &mut State, _tx: &mut Tx) {
    if can_go_back(&s.html) {
        native::go_back();
        s.html.status = native::status();
        s.html.link_error = None;
    }
}

fn show_overview(s: &mut State, _: &mut Tx) {
    native::show_overview();
    s.html.status = native::status();
    s.html.link_error = None;
}

fn can_reload(s: &State) -> bool {
    !matches!(s.html.mode, Mode::Task(_)) || s.hq_worker.is_some()
}

fn reload(s: &mut State, tx: &mut Tx) {
    if can_reload(s) {
        s.html.selection_request = None;
        s.html.quote_jump = None;
        if !refresh_task(s, tx) {
            native::reload();
        }
        s.html.status = native::status();
        s.html.link_error = None;
    }
}

fn comment_destination(s: &State, binding: &Binding) -> Option<CommentDestination> {
    if !binding.current(s) {
        return None;
    }
    let owner = reports::report_agent(s, &binding.target);
    if s.html.in_review() {
        return Some(CommentDestination::Review {
            selection: s.review.selection_revision,
            owner: owner.map(str::to_owned),
        });
    }
    let key = s
        .review
        .worker
        .as_ref()
        .and_then(|_| reports::sole_linked_review(s, owner?));
    Some(CommentDestination::Command {
        selection: s.selection_request,
        key: key.map(str::to_owned),
        owner: owner.map(str::to_owned),
    })
}

fn comment_selection(s: &mut State, tx: &mut Tx) {
    request_comment_selection(s, tx, false);
}

fn request_comment_selection(s: &mut State, tx: &mut Tx, from_page: bool) {
    let Some(binding) = s.html.task_binding().cloned() else {
        return;
    };
    let Some(destination) = comment_destination(s, &binding) else {
        return;
    };
    let Some((report, url)) = reports::published(s, &binding.target).zip(native::page_url()) else {
        return;
    };
    let request = ReportSelectionRequest {
        binding,
        destination,
        modified: report.modified,
        revision: report.revision.clone(),
        page_revision: native::page_revision(),
        url,
        from_page,
    };
    if native::capture_selection() {
        keep_report_in_view(s);
        s.html.selection_request = Some(request);
    } else {
        crate::command_ui::navigation::set_feedback(
            s,
            "Open the report before commenting.".into(),
            tx,
        );
    }
}

fn poll_selection(s: &mut State, tx: &mut Tx) -> bool {
    let Some(selection) = native::take_selection() else {
        return false;
    };
    let Some(request) = s.html.selection_request.take() else {
        return false;
    };
    if s.html.task_binding() != Some(&request.binding)
        || !request.binding.current(s)
        || comment_destination(s, &request.binding).as_ref() != Some(&request.destination)
        || native::page_url().as_ref() != Some(&request.url)
        || native::page_revision() != request.page_revision
        || !reports::published(s, &request.binding.target).is_some_and(|report| {
            report.modified == request.modified && report.revision == request.revision
        })
        || covered(s)
    {
        return false;
    }
    let Some(page) = report_page(&request.binding, &request.url) else {
        return false;
    };
    if selection.text.trim().is_empty() {
        crate::command_ui::navigation::set_feedback(
            s,
            "Select report text to comment on.".into(),
            tx,
        );
        return true;
    }
    // In Command the comment opens over the report, just below the selected text.
    let area = selection.rect.and_then(|rect| selection_area(s, rect));
    let opened = crate::review_ui::drafts::report_selection(
        s,
        &request.binding,
        page,
        selection,
        request.page_revision,
        area,
        tx,
    );
    if opened && (request.from_page || s.html.placement == Placement::Command) {
        crate::review_ui::drafts::return_to_report_on_close(s);
    }
    opened
}

/// The selected text's box on the page, `[left, top, width, height]` in the page's points,
/// as Collie's points in the window, kept to the part of the page that shows.
fn selection_area(s: &State, rect: [f32; 4]) -> Option<[f32; 4]> {
    let scale = crate::command_ui::ui_scale::factor(s).max(0.01);
    let [left, top, width, height] = s.html.surface;
    let x = (left + rect[0] / scale).clamp(left, left + width);
    let y = (top + rect[1] / scale).clamp(top, top + height);
    let right = (left + (rect[0] + rect[2]) / scale).clamp(left, left + width);
    let bottom = (top + (rect[1] + rect[3]) / scale).clamp(top, top + height);
    (rect.iter().all(|value| value.is_finite()) && width > 0.0 && height > 0.0).then_some([
        x,
        y,
        right - x,
        bottom - y,
    ])
}

fn report_page<'a>(binding: &Binding, url: &'a str) -> Option<&'a str> {
    let prefix = format!("/reports/{}/", local(&binding.id));
    let (_, page) = url.split_once(&prefix)?;
    page.split(['?', '#'])
        .next()
        .filter(|page| !page.is_empty())
}

fn bookmarked_section(url: Option<&str>) -> Option<&str> {
    url.and_then(|url| url.split_once('#'))
        .and_then(|(_, fragment)| reports::report_section(fragment))
}

pub(super) fn command_bookmark(s: &State) -> Option<reports::Bookmark> {
    let bookmark = report_bookmark(s, Placement::Command)?;
    (s.snapshot.selected.as_ref() == Some(&bookmark.target)).then_some(bookmark)
}

pub(super) fn review_bookmark(s: &State) -> Option<reports::Bookmark> {
    if !s.review_detail_visible() {
        return None;
    }
    let report = s.html.review_binding()?;
    if !s.displayed_review_agent_matches(&report.target) || !report.matches_review_owner(s) {
        return None;
    }
    report_bookmark(s, Placement::Review)
}

fn report_bookmark(s: &State, placement: Placement) -> Option<reports::Bookmark> {
    let Mode::Task(report) = &s.html.mode else {
        return None;
    };
    let binding = &report.binding;
    if s.html.placement != placement || !matches!(report.source, Source::Published { .. }) {
        return None;
    }
    let url = native::page_url();
    let page = url.as_deref().and_then(|url| report_page(binding, url));
    let link = ReportLink::for_document(local(&binding.id), page)?;
    let page = page.filter(|page| ReportLink::new(local(&binding.id), Some(page)).is_some());
    let section = page
        .and_then(|_| bookmarked_section(url.as_deref()))
        .map(str::to_owned);
    #[cfg(target_os = "android")]
    let reading = page.and(url.as_deref()).and_then(native::reading_position);
    #[cfg(not(target_os = "android"))]
    let reading = None;
    Some(reports::Bookmark {
        target: binding.target.clone(),
        address: link.address(),
        section,
        reading,
    })
}

pub(super) fn waiting_for_command_bookmark(s: &State, target: &Target) -> bool {
    s.snapshot.selected.as_ref() == Some(target)
        && s.hq_expected()
        && (!matches!(s.snapshot.connection, Connection::Online(_))
            || !s.snapshot.catalog_loaded
            || s.snapshot.catalog_error.is_some()
            || s.hq_error.is_some()
            || !s.attention_loaded)
}

pub(super) fn restore_command_bookmark(
    s: &mut State,
    target: &Target,
    address: &str,
    section: Option<&str>,
    reading: Option<&ReportReadingPosition>,
    tx: &mut Tx,
) -> bool {
    let Some(link) = ReportLink::parse(address) else {
        return false;
    };
    let id = qualify(server_of(&target.session), link.id);
    if s.snapshot.selected.as_ref() != Some(target)
        || reports::live_report_target(s, &id) != Some(target)
    {
        return false;
    }
    let binding = Binding { target: target.clone(), id };
    show_bound_report(s, binding.clone(), Placement::Command);
    revisit_report_location(s, &binding, link.page, section.or(link.section), reading);
    focus_returned_report(s, tx);
    true
}

pub(crate) fn displayed_report_page_revision(binding: &Binding, path: &str) -> Option<String> {
    let url = native::page_url()?;
    (report_page(binding, &url) == Some(path))
        .then(native::page_revision)
        .flatten()
}

pub(super) fn copy_link_title(s: &State) -> Option<&'static str> {
    match &s.html.mode {
        Mode::Task(report) if report.binding.current(s) => Some("Copy report link"),
        Mode::Web(_) => Some("Copy page address"),
        _ => None,
    }
}

pub(super) fn copy_link(s: &mut State, tx: &mut Tx) {
    match &s.html.mode {
        Mode::Task(report) if report.binding.current(s) => {
            let current_page = native::page_url();
            let page = current_page
                .as_ref()
                .and_then(|url| report_page(&report.binding, url));
            let id = local(&report.binding.id);
            if let Some(link) = ReportLink::for_document(id, page) {
                let link = page
                    .filter(|page| ReportLink::new(id, Some(page)).is_some())
                    .and_then(|_| bookmarked_section(current_page.as_deref()))
                    .and_then(|section| link.with_section(section))
                    .unwrap_or(link);
                tx.copy(link.address());
            }
        }
        Mode::Web(link) => {
            tx.copy(native::page_url().unwrap_or_else(|| link.url.clone()));
        }
        _ => {}
    }
}

pub(super) fn page_ready(s: &State) -> bool {
    s.html.open() && s.html.status == Status::Ready
}

pub(super) fn can_find(s: &State) -> bool {
    s.html.open() && matches!(s.html.status, Status::Loading | Status::Ready)
}

pub(super) fn find_in_page(s: &mut State, tx: &mut Tx) {
    find::open(s, tx);
}

pub(super) fn focus_page(s: &mut State, tx: &mut Tx) {
    if page_ready(s) && native::focus_page() {
        s.html.focus_request = None;
        tx.blur();
    }
}

pub(super) fn focus_returned_report(s: &mut State, tx: &mut Tx) {
    let placeholder = if s.html.compact_toolbar() {
        "show-terminal"
    } else if can_reload(s) {
        "reload-html"
    } else {
        "show-terminal"
    };
    s.html.focus_request = Some(FocusRequest {
        placeholder,
        previous: tx.focused().map(str::to_owned),
    });
    tx.focus_when_shown(placeholder, tx.by_keys());
}

fn finish_report_focus(s: &mut State, tx: &mut Tx) {
    let Some(request) = &s.html.focus_request else {
        return;
    };
    if !page_ready(s) || covered(s) || s.html.showing_tools() {
        return;
    }
    match tx.focused() {
        None => focus_page(s, tx),
        Some(key) if key == request.placeholder => focus_page(s, tx),
        // This can be the last focus before Rune commits our placeholder.
        focused if focused == request.previous.as_deref() => {}
        // The user has focused another control while the report was loading.
        _ => s.html.focus_request = None,
    }
}

pub(super) fn can_open_external(s: &State) -> bool {
    matches!(s.html.mode, Mode::Web(_))
}

pub(super) fn open_external(s: &mut State, tx: &mut Tx) {
    let Mode::Web(link) = &s.html.mode else {
        return;
    };
    // A file page can't navigate to another file; a web page opens where it now is.
    let opened = if link.is_file() {
        crate::terminal::links::open_outside(link, tx)
    } else {
        let page = native::page_url().unwrap_or_else(|| link.url.clone());
        tx.open_url(&page).map_err(|error| error.to_string())
    };
    if let Err(error) = opened {
        crate::command_ui::navigation::set_feedback(s, error, tx);
    }
}

#[cfg(target_os = "macos")]
pub(super) fn attach(window: &WindowHandle) {
    if !native::attach(window) {
        return;
    }
    if let Some(path) = collie::legacy::var_os("COLLIE_HTML") {
        native::open_local(Path::new(&path));
    }
    if let Some(url) = collie::legacy::var("COLLIE_REPORT_URL") {
        native::open_report(&url);
    }
}

/// Leaving `target` for another terminal: a report open beside it stays its view. The
/// report parks, so a quick return finds the page where it was, scrolled as it was.
pub(super) fn leave_terminal(s: &mut State, target: &Target) {
    let binding = match &s.html.mode {
        Mode::Task(report)
            if s.html.placement == Placement::Command
                && &report.binding.target == target
                && report.binding.current(s) =>
        {
            report.binding.clone()
        }
        _ => {
            s.html.left_reports.remove(target);
            return;
        }
    };
    if let Some(bookmark) = command_bookmark(s) {
        s.html.left_reports.insert(target.clone(), bookmark);
    } else {
        s.html.left_reports.remove(target);
    }
    s.html.park_report(&binding);
}

/// Shows the report a terminal was left on, once it is selected again, at the page it
/// showed. Whether it showed.
pub(super) fn reopen_left_report(s: &mut State, target: &Target, tx: &mut Tx) -> bool {
    let Some(bookmark) = s.html.left_reports.remove(target) else {
        return false;
    };
    let Some(id) = reports::published(s, target).map(|report| report.id.clone()) else {
        return false;
    };
    if s.snapshot.selected.as_ref() != Some(target) {
        return false;
    }
    let binding = Binding {
        target: target.clone(),
        id,
    };
    let source = Source::current(s, target, &binding.id);
    let parked = parked_matches(s, &binding, &source, Placement::Command);
    show_bound_report(s, binding.clone(), Placement::Command);
    if let Some(link) = bookmark.link_for(&binding) {
        if !parked {
            revisit_report_location(
                s,
                &binding,
                link.page,
                bookmark.section.as_deref(),
                bookmark.reading.as_ref(),
            );
        }
        #[cfg(target_os = "android")]
        if parked && let Some(reading) = bookmark.reading.as_ref() {
            native::restore_current_reading(reading);
        }
    }
    focus_returned_report(s, tx);
    true
}

pub(super) fn show_task(s: &mut State, target: &Target) {
    let Some(id) = reports::published(s, target).map(|report| report.id.clone()) else {
        return;
    };
    show_linked_report(s, target, &id);
}

#[derive(PartialEq, Eq)]
pub(crate) struct ReviewReport {
    binding: Binding,
    owner: String,
}

pub(crate) fn review_agent_report(s: &State) -> Option<ReviewReport> {
    s.hq_worker.as_ref()?;
    let (owner, target) = s.review_report_owner()?;
    let id = &reports::published(s, target)?.id;
    Some(ReviewReport {
        binding: Binding {
            target: target.clone(),
            id: id.clone(),
        },
        owner: owner.to_owned(),
    })
}

pub(super) fn open_review_report(s: &mut State, tx: &mut Tx) {
    let Some(ReviewReport { binding, .. }) = review_agent_report(s) else {
        return;
    };
    s.show_report_in_review(binding, tx);
}

pub(super) fn show_linked_report(s: &mut State, target: &Target, id: &str) {
    if s.snapshot.selected.as_ref() != Some(target) {
        return;
    }
    show_bound_report(
        s,
        Binding {
            target: target.clone(),
            id: id.to_owned(),
        },
        Placement::Command,
    );
}

pub(super) fn queue_report_link(s: &mut State, address: &str, tx: &mut Tx) {
    if ReportLink::parse(address).is_some() {
        s.html.incoming_report = Some(address.to_owned());
        s.html.link_deadline = Some(std::time::Instant::now() + std::time::Duration::from_secs(15));
        poll_report_link(s, tx);
    } else {
        tx.live_only();
    }
}

fn poll_report_link(s: &mut State, tx: &mut Tx) -> bool {
    if s.html.incoming_report.is_none()
        || crate::command_ui::workspace_dialog_open(s)
        || crate::review_ui::drafts::open(s)
    {
        return false;
    }
    #[cfg(target_os = "android")]
    if s.android.editing {
        return false;
    }
    if crate::servers::multiple(s) {
        if !crate::servers::portable_links_ready(s) {
            let now = std::time::Instant::now();
            if let Some(deadline) = s.html.link_deadline.filter(|deadline| *deadline > now) {
                tx.wake_after(deadline - now);
                return false;
            }
            s.html.incoming_report = None;
            crate::command_ui::navigation::set_feedback(s,
                "Could not verify the report owner. Reconnect or disconnect unavailable servers, then open the link again.".into(), tx);
            return true;
        }
    } else if !matches!(s.snapshot.connection, Connection::Online(_))
        || !s.snapshot.catalog_loaded
        || s.snapshot.catalog_error.is_some()
        || s.hq_error.is_some()
        || (s.hq_expected() && !s.attention_loaded)
    {
        return false;
    }
    let address = s
        .html
        .incoming_report
        .take()
        .expect("Queued report address");
    let link = ReportLink::parse(&address).expect("Validated report address");
    let Some(binding) = reports::resolve_link(s, link.id) else {
        let message = if s.hq_expected() {
            "This report is unavailable in the current connection."
        } else {
            "Connect Collie HQ to open report links."
        };
        crate::command_ui::navigation::set_feedback(s, message.into(), tx);
        return true;
    };
    s.show_command(tx);
    s.compact_drawer = None;
    if !s.preview_terminal(&binding.target, tx) {
        crate::command_ui::navigation::set_feedback(
            s,
            "Could not select this report’s Rex terminal.".into(),
            tx,
        );
        return true;
    }
    show_linked_report(s, &binding.target, &binding.id);
    revisit_report_location(s, &binding, link.page, link.section, None);
    tx.focus_when_shown("show-terminal", false);
    true
}

pub(super) fn show_review_binding(s: &mut State, binding: &Binding) -> bool {
    if !binding.matches_review_owner(s) || !can_return(s, binding) {
        return false;
    }
    show_bound_report(s, binding.clone(), Placement::Review);
    true
}

pub(super) fn back_to_patch_source(s: &mut State, tx: &mut Tx) -> bool {
    let Some(return_to) = s.html.patch_return().cloned() else {
        return false;
    };
    let Some(binding) = s
        .review
        .report_origin()
        .filter(|binding| s.retains_parked_report(binding))
        .cloned()
    else {
        return false;
    };
    let source = Source::current(s, &binding.target, &binding.id);
    let placement = if return_to.workspace == PatchWorkspace::Review {
        Placement::Review
    } else {
        Placement::Command
    };
    let parked = parked_matches(s, &binding, &source, placement);
    let landing_url = if parked {
        native::page_url()
    } else if let Source::Published { url, .. } = &source {
        Some(url.clone())
    } else {
        None
    };
    let landing_page = landing_url.as_deref().and_then(|url| report_page(&binding, url));
    let page = return_to.page.as_deref();
    let section = return_to.section.as_deref().and_then(reports::report_section);
    let needs_navigation = page.is_some_and(|page| landing_page != Some(page))
        || section.is_some_and(|section| bookmarked_section(landing_url.as_deref()) != Some(section));
    let reading = if !parked || needs_navigation {
        return_to.reading.as_ref()
    } else {
        None
    };
    let opened = match return_to.workspace {
        PatchWorkspace::Review => s.toggle_review_report(tx),
        PatchWorkspace::Command | PatchWorkspace::Today => {
            if s.snapshot.selected.as_ref() != Some(&binding.target)
                && (reports::live_report_target(s, &binding.id) != Some(&binding.target)
                    || !s.preview_terminal(&binding.target, tx))
            {
                return false;
            }
            if !binding.current(s) && !parked_matches(s, &binding, &source, Placement::Command) {
                crate::command_ui::navigation::set_feedback(
                    s,
                    "Reconnect HQ to return to this report.".into(),
                    tx,
                );
                return true;
            }
            if return_to.workspace == PatchWorkspace::Today {
                s.show_today(tx);
                s.compact_today_terminal = true;
            } else {
                s.show_command(tx);
            }
            show_bound_report(s, binding.clone(), Placement::Command);
            focus_returned_report(s, tx);
            true
        }
    };
    if opened
        && let Some(current) = s.html.task_binding().filter(|current| current.id == binding.id).cloned()
    {
        if needs_navigation || reading.is_some() {
            revisit_report_location(s, &current, page, section, reading);
        }
        #[cfg(target_os = "android")]
        if parked && !needs_navigation && let Some(reading) = return_to.reading.as_ref() {
            native::restore_current_reading(reading);
        }
    }
    opened
}

pub(crate) fn visit_linked_report_page(s: &mut State, binding: &Binding, path: &str) -> bool {
    s.html.task_binding() == Some(binding) && binding.current(s) && visit_report_page(s, path)
}

pub(super) fn revisit_report_location(
    s: &mut State,
    binding: &Binding,
    page: Option<&str>,
    section: Option<&str>,
    reading: Option<&ReportReadingPosition>,
) {
    let Some(link) = ReportLink::new(local(&binding.id), page) else {
        return;
    };
    let section_path = section.and_then(reports::report_section).map(|section| {
        let page = link.page.unwrap_or("index.html");
        format!("{page}#{section}")
    });
    let path = section_path.as_deref().or(link.page);
    #[cfg(target_os = "android")]
    if let Some(reading) = reading {
        if s.html.task_binding() == Some(binding) && binding.current(s) {
            let path = path.unwrap_or("index.html");
            finish_report_visit(s, native::visit_report_reading(path, reading));
        }
        return;
    }
    #[cfg(not(target_os = "android"))]
    let _ = reading;
    if let Some(path) = path {
        visit_linked_report_page(s, binding, path);
    }
}

/// The report that drafts act on: the one in Review, or the one beside its terminal.
pub(crate) fn commented_report(s: &State) -> Option<&Binding> {
    s.html.review_binding().or_else(|| {
        s.html
            .shown_report()
            .filter(|binding| !s.review.open && s.html.shows_in_command(binding))
    })
}

pub(crate) struct CommandReportPaste {
    binding: Binding,
    owner: Option<String>,
    source: Source,
    url: String,
    page_epoch: u64,
    page_revision: Option<String>,
    connection: u64,
    selection: u64,
}

impl CommandReportPaste {
    pub(crate) fn capture(s: &State, binding: &Binding) -> Option<Self> {
        let Mode::Task(report) = &s.html.mode else {
            return None;
        };
        let url = native::page_url()?;
        report_page(binding, &url)?;
        let paste = Self {
            binding: binding.clone(),
            owner: reports::report_agent(s, &binding.target).map(str::to_owned),
            source: Source::current(s, &binding.target, &binding.id),
            url,
            page_epoch: page_epoch(),
            page_revision: native::page_revision(),
            connection: s.snapshot.connection_epoch,
            selection: s.selection_request,
        };
        (report.source == paste.source && paste.current(s)).then_some(paste)
    }

    pub(crate) fn destination(&self) -> ReviewQuestionDestination {
        ReviewQuestionDestination::Terminal {
            target: self.binding.target.clone(),
            selection: self.selection,
        }
    }

    pub(crate) fn owns_page(&self, s: &State) -> bool {
        !s.review.open
            && s.html.shows_in_command(&self.binding)
            && self.selection == s.selection_request
            && page_epoch() == self.page_epoch
            && native::page_url().as_deref() == Some(self.url.as_str())
    }

    pub(crate) fn current(&self, s: &State) -> bool {
        self.owns_page(s)
            && page_ready(s)
            && self.binding.current(s)
            && self.connection == s.snapshot.connection_epoch
            && self.destination().accepts(&s.snapshot)
            && reports::report_agent(s, &self.binding.target) == self.owner.as_deref()
            && Source::current(s, &self.binding.target, &self.binding.id) == self.source
            && self
                .page_revision
                .as_ref()
                .is_none_or(|revision| native::page_revision().as_ref() == Some(revision))
    }

    pub(crate) fn reveal_terminal(self, s: &mut State, tx: &mut Tx) {
        s.html.park_report(&self.binding);
        s.follow_terminal_cursor = true;
        tx.focus_when_shown("terminal", true);
        crate::command_ui::navigation::set_command_handoff(
            s,
            self.binding.target,
            self.selection,
            tx,
        );
    }
}

/// Shows another page of the report that drafts act on.
pub(crate) fn visit_review_report_page(s: &mut State, path: &str) -> bool {
    commented_report(s).is_some() && visit_report_page(s, path)
}

fn visit_report_page(s: &mut State, path: &str) -> bool {
    finish_report_visit(s, native::visit_report_page(path))
}

fn finish_report_visit(s: &mut State, dispatched: bool) -> bool {
    if !dispatched {
        return false;
    }
    s.html.status = native::status();
    s.html.link_error = None;
    s.html.selection_request = None;
    s.html.quote_jump = None;
    find::close(s);
    true
}

pub(crate) fn find_in_review_page(s: &mut State, path: &str, query: &str, tx: &mut Tx) -> bool {
    if !visit_review_report_page(s, path) {
        return false;
    }
    find::open_query(s, query, tx);
    true
}

pub(crate) fn reveal_report_selection(
    s: &mut State,
    path: &str,
    span: &reports::Span,
    quote: &str,
    revision: Option<&str>,
) -> bool {
    if !visit_review_report_page(s, path) {
        return false;
    }
    s.html.quote_jump = Some(QuoteJump {
        path: path.to_owned(),
        span: span.clone(),
        quote: quote.to_owned(),
        revision: revision.map(str::to_owned),
    });
    true
}

fn poll_quote_jump(s: &mut State, tx: &mut Tx) -> bool {
    if s.html.status == Status::Loading || covered(s) {
        return false;
    }
    let Some(jump) = s.html.quote_jump.take() else {
        return false;
    };
    if s.html.status == Status::Ready
        && current_review_report_page(s).as_deref() == Some(&jump.path)
    {
        if jump.revision.is_none() || jump.revision == native::page_revision() {
            native::reveal_selection(&jump.span, &jump.quote);
        } else {
            crate::command_ui::navigation::set_feedback(
                s,
                "The report page changed. Your draft keeps the original quote.".into(),
                tx,
            );
            return true;
        }
    }
    false
}

pub(crate) fn current_review_report_page(s: &State) -> Option<String> {
    let url = native::page_url()?;
    report_page(commented_report(s)?, &url).map(str::to_owned)
}

fn show_bound_report(s: &mut State, binding: Binding, placement: Placement) {
    s.html.clear_linked_patch_source();
    let target = &binding.target;
    let source = Source::current(s, target, &binding.id);
    let title = s
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == target && agent.archived_at.is_none())
        .map(|agent| agent.title.as_str())
        .or_else(|| crate::ui::terminal_for(s, target).map(|block| block.display_name()))
        .unwrap_or("Rex task")
        .to_owned();
    let reuse = parked_matches(s, &binding, &source, placement);
    let parked = s.html.parked_report.take().filter(|_| reuse);
    let source = if let Some(parked) = parked {
        parked.source
    } else {
        s.html.page_caption = None;
        s.html.caption_epoch = None;
        load(&source);
        source
    };
    find::close(s);
    outline::close(s);
    s.html.mode = Mode::Task(Report {
        binding,
        title,
        source,
    });
    s.html.placement = placement;
    s.html.selection_request = None;
    s.html.quote_jump = None;
    native::review_keys(
        placement == Placement::Review,
        s.command.terminal_prefix_enabled(),
    );
    s.html.status = native::status();
    s.html.link_error = None;
    s.html.focus_request = None;
}

pub(super) fn show_web(s: &mut State, link: &WebLink) {
    s.html.discard_parked_report();
    if !native::open_web(&link.url) {
        return;
    }
    find::close(s);
    s.html.page_caption = None;
    s.html.caption_epoch = None;
    s.html.mode = Mode::Web(link.clone());
    s.html.placement = Placement::Command;
    native::review_keys(false, false);
    s.html.link_error = None;
    s.html.status = native::status();
    s.html.focus_request = None;
}

fn parked_matches(s: &State, binding: &Binding, source: &Source, placement: Placement) -> bool {
    s.html.parked_report.as_ref().is_some_and(|parked| {
        let equivalent = if placement == Placement::Review {
            parked.binding == *binding
                && binding.matches_review_owner(s)
                && (parked.source == *source || matches!(source, Source::Offline))
        } else {
            binding.keeps_loaded(s, &parked.source, source)
        };
        parked.binding.id == binding.id && equivalent && native::status() == Status::Ready
    })
}

pub(super) fn can_return(s: &State, binding: &Binding) -> bool {
    let source = Source::current(s, &binding.target, &binding.id);
    let placement = if s.owns_review_report(binding) {
        Placement::Review
    } else {
        Placement::Command
    };
    let live = match placement {
        Placement::Review => {
            binding.has_live_terminal(s)
                && binding.matches_review_owner(s)
                && matches!(source, Source::Published { .. })
        }
        Placement::Command => binding.current(s),
    };
    live || parked_matches(s, binding, &source, placement)
}

fn refresh_task(s: &mut State, tx: &mut Tx) -> bool {
    let Mode::Task(current) = &s.html.mode else {
        return false;
    };
    let owner = if s.html.in_review() {
        current.binding.matches_review_owner(s)
    } else {
        s.snapshot.selected.as_ref() == Some(&current.binding.target)
    };
    if !owner {
        if s.show_review_diff(tx) {
            s.html.discard_parked_report();
        } else {
            s.html.hide();
        }
        return true;
    }
    let source = Source::current(s, &current.binding.target, &current.binding.id);
    if source == current.source
        || (native::status() == Status::Ready
            && current.binding.keeps_loaded(s, &current.source, &source))
    {
        return false;
    }
    if let Mode::Task(current) = &mut s.html.mode {
        load(&source);
        current.source = source;
    }
    s.html.selection_request = None;
    s.html.quote_jump = None;
    s.html.link_error = None;
    true
}

pub(crate) fn page_epoch() -> u64 {
    native::page_epoch()
}

fn mark_report_drafts(s: &mut State) {
    if s.html.status != Status::Ready || s.html.task_binding().is_none() {
        return;
    }
    let revision = (
        page_epoch(),
        s.review.draft_revision(),
        crate::review_ui::drafts::active_report_anchor(s).cloned(),
    );
    if s.html.marked_drafts.as_ref() == Some(&revision) {
        return;
    }
    let Some(binding) = s.html.task_binding() else {
        return;
    };
    let Some(report) =
        reports::published(s, &binding.target).filter(|report| report.id == binding.id)
    else {
        return;
    };
    let (Some(url), Some(page_revision)) = (native::page_url(), native::page_revision()) else {
        s.html.marked_drafts = Some(revision);
        s.html.page_comments = 0;
        return;
    };
    let Some(page) = report_page(binding, &url) else {
        return;
    };
    let marks = crate::review_ui::drafts::report_marks(s, report, page, &page_revision);
    let comments = marks.iter().filter(|mark| !mark.active).count();
    native::mark_drafts(&marks);
    s.html.marked_drafts = Some(revision);
    s.html.page_comments = comments;
}

fn refresh_page_caption(s: &mut State) -> bool {
    if s.html.status != Status::Ready || !matches!(s.html.mode, Mode::Task(_) | Mode::Web(_)) {
        return false;
    }
    let epoch = page_epoch();
    if s.html.caption_epoch == Some(epoch) {
        return false;
    }
    s.html.caption_epoch = Some(epoch);
    let next = native::page_title()
        .map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|title| !title.is_empty())
        .or_else(|| {
            let url = native::page_url()?;
            let page = report_page(s.html.task_binding()?, &url)?;
            let name = page
                .rsplit('/')
                .next()
                .filter(|name| *name != "index.html")?;
            percent_encoding::percent_decode_str(name)
                .decode_utf8()
                .ok()
                .map(|name| name.into_owned())
        });
    if s.html.page_caption == next {
        return false;
    }
    s.html.page_caption = next;
    true
}

fn poll_cover(s: &mut State) -> bool {
    if let Some((width, height, pixels)) = native::take_cover() {
        s.html.cover.set(width, height, pixels);
        s.html.cover_shown = true;
        return true;
    }
    if s.html.cover_shown && !(s.html.open() && covered(s)) {
        s.html.cover_shown = false;
        s.html.cover.set(0, 0, Vec::new());
        return true;
    }
    false
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if poll_report_link(s, tx) {
        return true;
    }
    #[cfg(target_os = "android")]
    if !crate::command_ui::workspace_dialog_open(s)
        && !crate::review_ui::drafts::open(s)
        && let Some(document) = native::take_document()
    {
        s.show_command(tx);
        s.compact_drawer = None;
        s.html.hide();
        s.html.discard_parked_report();
        s.html.mode = Mode::Local;
        s.html.status = Status::Loading;
        native::open_document(&document);
        tx.focus_when_shown("show-terminal", false);
        return true;
    }
    if s.poll_review_report_bookmark(tx) {
        return true;
    }
    let cover = poll_cover(s);
    if s.html.parked_report.as_ref().is_some_and(|parked| {
        !parked.binding.matches_preview_owner(s) && !parked.binding.matches_review_owner(s)
    }) {
        s.html.discard_parked_report();
    }
    if !s.html.open() {
        return cover;
    }
    #[cfg(target_os = "android")]
    let workspace_shortcuts = !s.android.editing;
    #[cfg(not(target_os = "android"))]
    let workspace_shortcuts = true;
    match native::shortcut() {
        Some(Shortcut::Close) => {
            if !covered(s) {
                leave_page(s, tx, false);
            }
            return true;
        }
        #[cfg(target_os = "android")]
        Some(Shortcut::Escape) => {
            if !covered(s) {
                leave_page(s, tx, true);
            }
            return true;
        }
        #[cfg(target_os = "android")]
        Some(Shortcut::Workspace(shortcut)) => {
            if workspace_shortcuts && !covered(s) && shortcut.run(s, tx) {
                return true;
            }
        }
        Some(Shortcut::Back) => {
            go_back(s, tx);
            return true;
        }
        Some(Shortcut::ReviewDiff) => return s.show_review_diff(tx),
        Some(Shortcut::ReviewComment) => {
            request_comment_selection(s, tx, true);
            return true;
        }
        Some(Shortcut::ReviewFile) => return crate::review_ui::files::toggle(s, tx),
        Some(Shortcut::ReportDrafts) => {
            open_report_drafts(s, tx);
            crate::review_ui::drafts::return_to_report_on_close(s);
            return true;
        }
        Some(Shortcut::ReportOutline) => {
            outline::open(s, tx);
            return true;
        }
        Some(Shortcut::NextComment) => {
            native::step_comments(true);
            return false;
        }
        Some(Shortcut::PreviousComment) => {
            native::step_comments(false);
            return false;
        }
        Some(Shortcut::Shortcuts) if workspace_shortcuts => {
            crate::command_ui::shortcuts::toggle(s, tx);
            return true;
        }
        Some(Shortcut::Palette) if workspace_shortcuts => {
            return !covered(s) && crate::command_ui::palette::open_from_browser(s, tx);
        }
        Some(Shortcut::Reload) => {
            reload(s, tx);
            return true;
        }
        Some(Shortcut::Find) => {
            find::open(s, tx);
            return true;
        }
        Some(Shortcut::Shortcuts | Shortcut::Palette) | None => {}
    }
    let source_changed = refresh_task(s, tx);
    let status = native::status();
    let status_changed = s.html.status != status;
    s.html.status = status;
    let caption_changed = refresh_page_caption(s);
    if status_changed && status == Status::Loading {
        s.html.link_error = None;
    }
    if let Some(link) = native::take_review_link()
        && let Mode::Task(report) = &s.html.mode
    {
        let binding = report.binding.clone();
        let workspace = if s.html.in_review() {
            PatchWorkspace::Review
        } else if s.today.open {
            PatchWorkspace::Today
        } else {
            PatchWorkspace::Command
        };
        let url = native::page_url();
        let page = url
            .as_deref()
            .and_then(|url| report_page(&binding, url))
            .and_then(|page| ReportLink::new(local(&binding.id), Some(page)))
            .and_then(|link| link.page)
            .map(str::to_owned);
        let section = page.as_ref()
            .and_then(|_| bookmarked_section(url.as_deref()))
            .map(str::to_owned);
        #[cfg(target_os = "android")]
        let reading = page.as_ref().and(url.as_deref()).and_then(native::reading_position);
        #[cfg(not(target_os = "android"))]
        let reading = None;
        if let Err(error) = reports::open_patch_link(s, &binding, &link, tx) {
            s.html.link_error = Some(error);
        } else if s.retains_parked_report(&binding) {
            s.html.set_patch_return(Some(PatchReturn { workspace, page, section, reading }));
        }
        return true;
    }
    let link_available = s.html.link_error == Some(PatchLinkError::Disconnected)
        && matches!(&s.html.mode, Mode::Task(report) if report.binding.can_open_patch(s));
    if link_available {
        s.html.link_error = None;
    }
    let find_changed = find::poll(s);
    let outline_changed = outline::poll(s, tx);
    let marked_draft = poll_marked_draft(s, tx);
    let selected = poll_selection(s, tx);
    let jumped = poll_quote_jump(s, tx);
    mark_report_drafts(s);
    finish_report_focus(s, tx);
    cover
        || source_changed
        || status_changed
        || caption_changed
        || find_changed
        || outline_changed
        || link_available
        || selected
        || marked_draft
        || jumped
}

pub(crate) fn close_report_label(s: &State) -> &'static str {
    #[cfg(target_os = "android")]
    if s.android.editing && s.html.showing_local() {
        return "Close HTML";
    }
    if s.html.in_review() && !s.review.report_only() {
        "Diff"
    } else {
        "Terminal"
    }
}

fn enter_report_for_drafts(s: &mut State, binding: &Binding, tx: &mut Tx) -> bool {
    match comment_destination(s, binding) {
        Some(CommentDestination::Review { .. }) => true,
        Some(CommentDestination::Command { key, owner, .. }) => {
            s.open_report_for_comment(binding, key, owner.as_deref(), tx)
        }
        None => false,
    }
}

fn open_report_drafts(s: &mut State, tx: &mut Tx) {
    // Beside its terminal, a report's drafts open over it, so Command stays put.
    if !s.review.open
        && let Some(binding) = s.html.shown_report().cloned()
        && s.html.shows_in_command(&binding)
    {
        crate::review_ui::drafts::list_over_report(s, &binding, tx);
        crate::review_ui::drafts::return_to_report_on_close(s);
        return;
    }
    if s.html.in_review()
        || s.html
            .task_binding()
            .cloned()
            .is_some_and(|binding| enter_report_for_drafts(s, &binding, tx))
    {
        crate::review_ui::drafts::list(s, tx);
    }
}

fn poll_marked_draft(s: &mut State, tx: &mut Tx) -> bool {
    let Some((mark, rect)) = native::take_marked_draft() else {
        return false;
    };
    if covered(s)
        || !page_ready(s)
        || !s
            .html
            .marked_drafts
            .as_ref()
            .is_some_and(|(epoch, drafts, _)| {
                (*epoch, *drafts) == (page_epoch(), s.review.draft_revision())
            })
    {
        return false;
    }
    let Some(binding) = s
        .html
        .task_binding()
        .filter(|binding| binding.current(s))
        .cloned()
    else {
        return false;
    };
    let (Some(report), Some(url), Some(revision)) = (
        reports::published(s, &binding.target),
        native::page_url(),
        native::page_revision(),
    ) else {
        return false;
    };
    let Some(page) = report_page(&binding, &url) else {
        return false;
    };
    let anchor =
        |index| crate::review_ui::drafts::report_mark_anchor(s, report, page, &revision, index);
    let picked = match mark {
        native::MarkedDraft::One(index) => anchor(index),
        native::MarkedDraft::Overlap => anchor(1),
    };
    let Some(picked) = picked else {
        return false;
    };
    // Beside its terminal, a comment opens right where it was clicked.
    if !s.review.open && s.html.shows_in_command(&binding) {
        s.html.selection_request = None;
        match mark {
            native::MarkedDraft::One(_) => {
                if !crate::review_ui::drafts::edit_report_mark(s, picked, tx) {
                    return false;
                }
                let area = rect.and_then(|rect| selection_area(s, rect));
                crate::review_ui::drafts::place_over_report(s, &binding, area);
            }
            native::MarkedDraft::Overlap => {
                crate::review_ui::drafts::list_over_report(s, &binding, tx);
            }
        }
        crate::review_ui::drafts::return_to_report_on_close(s);
        return crate::review_ui::drafts::open(s);
    }
    if !enter_report_for_drafts(s, &binding, tx) {
        return false;
    }
    s.html.selection_request = None;
    let opened = match mark {
        native::MarkedDraft::One(_) => crate::review_ui::drafts::edit_report_mark(s, picked, tx),
        native::MarkedDraft::Overlap => {
            crate::review_ui::drafts::list(s, tx);
            true
        }
    };
    if opened {
        crate::review_ui::drafts::return_to_report_on_close(s);
    }
    opened
}

fn size_toolbar_action(action: El, touch: bool) -> El {
    if touch {
        action.h(44.0).min_w(44.0)
    } else {
        action.h(28.0)
    }
}

pub(super) fn view(s: &State, touch: bool) -> El {
    view_with_toolbar(s, touch, false)
}

pub(super) fn view_with_toolbar(s: &State, touch: bool, folded: bool) -> El {
    let view = &s.html;
    let placement = view.placement;
    let compact = touch && (folded || view.compact_toolbar());
    let find_in_actions = touch && (folded || view.find_in_actions());
    let tight_padding = compact && view.toolbar_width < 220.0;
    let showing_tools = compact && view.showing_tools();
    let action = |key, label, handler: fn(&mut State, &mut Tx)| {
        size_toolbar_action(chrome_button(key, label, false, handler), touch)
    };
    let secondary = |key, label, handler: fn(&mut State, &mut Tx)| {
        if showing_tools {
            menu_item(key, label, false, move |s, tx| {
                close_tools(s, tx);
                handler(s, tx);
            })
            .h(44.0)
        } else {
            action(key, label, handler)
        }
    };
    let (heading, updated) = match &view.mode {
        Mode::Task(report) => {
            let modified = match &report.source {
                Source::Published { modified, .. } => *modified,
                _ => None,
            };
            (
                view.page_caption
                    .clone()
                    .unwrap_or_else(|| {
                        if compact {
                            report.title.clone()
                        } else {
                            format!("Task report · {}", report.title)
                        }
                    }),
                reports::updated(modified),
            )
        }
        Mode::ConfiguredReport => ("Remote HTML preview".into(), None),
        Mode::Web(link) => view.page_caption.clone().map_or_else(
            || {
                let kind = if link.is_file() { "File" } else { "Browser" };
                (format!("{kind} · {}", link.authority), None)
            },
            |title| (title, Some(link.authority.clone())),
        ),
        _ => ("Local HTML preview".into(), None),
    };
    let issue = match &view.mode {
        Mode::Task(Report {
            source: Source::Offline,
            ..
        }) => Some("Report connection interrupted. Reconnect, then retry."),
        Mode::Task(Report {
            source: Source::Missing,
            ..
        }) => Some("This report isn’t available for the current task."),
        _ => match view.status {
            Status::Empty if matches!(view.mode, Mode::Local) => Some("Choose a local HTML file."),
            Status::Loading | Status::Empty => None,
            Status::Missing => Some("The HTML document is unavailable."),
            Status::Failed => Some("Couldn’t load this HTML document."),
            #[cfg(target_os = "android")]
            Status::TimedOut => Some("This page took too long to load."),
            Status::Ready => None,
        },
    };
    let loading = issue.is_none() && matches!(view.status, Status::Loading | Status::Empty);
    let page_heading = if folded && loading { "Loading page…" } else { &heading };
    let title = col()
        .min_w(if compact { 0.0 } else { 108.0 })
        .grow(1.0)
        .gap(if folded { 0.0 } else { 2.0 })
        .children(folded.then(|| crate::ui::workspace_title("Command")))
        .child(
            text(page_heading)
                .key("browser-page-title")
                .font(font(14.0, 650.0))
                .color(color(theme::TEXT))
                .truncate()
                .help_when_truncated(&heading),
        )
        .children(if loading && !folded {
            Some(label("Loading page…").key("browser-loading").role("status"))
        } else {
            updated.filter(|_| !folded).map(label)
        });
    let mut controls = Vec::new();
    if matches!(view.mode, Mode::Local) {
        controls.extend([
            size_toolbar_action(
                primary_button("open-html-file", "Open HTML…", |_, _| {
                    native::choose_file()
                }),
                touch,
            ),
            action("open-html-example", "Open example", |_, _| open_example()),
        ]);
    }
    if can_go_back(view) {
        let back = if showing_tools {
            secondary("browser-back", "Back one page", go_back)
        } else {
            action("browser-back", "‹", go_back)
                .label("Back")
                .px(4.0)
                .w(if touch { 44.0 } else { 31.0 })
        }
        .help("Go back one page");
        controls.push(if view.in_review() {
            back
        } else {
            back.shortcut_hint(browser_chord("["))
        });
    } else if native::showing_subpage() {
        controls.push(secondary("report-overview", "Overview", show_overview));
    }
    let load_error = issue.is_some() && !matches!(view.status, Status::Loading | Status::Empty)
        || matches!(
            view.mode,
            Mode::Task(Report {
                source: Source::Offline | Source::Missing,
                ..
            })
        );
    let mut retry = None;
    if !matches!(view.mode, Mode::Local) || view.status != Status::Empty {
        let reload_button = if load_error {
            size_toolbar_action(primary_button("reload-html", "Retry", reload), touch)
                .label("Retry loading page")
        } else if showing_tools {
            secondary("reload-html", "Reload page", reload)
        } else {
            action("reload-html", "↻", reload)
                .label("Reload page")
                .help("Reload the page")
                .px(4.0)
                .w(if touch { 44.0 } else { 31.0 })
        };
        let reload_button = with_availability(
            reload_button.shortcut_hint(browser_chord("R")),
            can_reload(s),
        );
        if compact && !folded && load_error {
            retry = Some(reload_button);
        } else {
            controls.push(reload_button);
        }
    }
    let find = || {
        (touch && can_find(s)).then(|| {
            chrome_button("browser-find", "", view.find.is_some(), find_in_page)
                .label("Find in page")
                .help("Find text in the current page")
                .shortcut_hint(browser_chord("F"))
                .size(44.0, 44.0)
                .child(crate::ui::search_icon().a11y_hidden())
        })
    };
    if !compact {
        controls.extend(find());
    } else if find_in_actions && can_find(s) {
        controls.insert(
            0,
            secondary("browser-find", "Find in page", find_in_page)
                .shortcut_hint(browser_chord("F")),
        );
    }
    if touch && outline::available(s) {
        controls.push(
            secondary(
                "report-outline-open",
                "Sections",
                outline::open_from_toolbar,
            )
            .label("Open report outline")
            .help("Jump to a section in the report")
            .shortcut_hint(browser_chord("Shift-O")),
        );
    }
    if view
        .task_binding()
        .is_some_and(|binding| comment_destination(s, binding).is_some())
    {
        controls.push(
            secondary("report-comment", "Comment", comment_selection)
                .shortcut_hint(browser_chord("Shift-M"))
                .help("Comment on selected report text")
                .disabled(!page_ready(s)),
        );
    }
    if view.task_binding().is_some_and(|binding| {
        if view.in_review() {
            crate::review_ui::drafts::count(s) > 0 || crate::review_ui::drafts::can_undo_delete(s)
        } else {
            binding.current(s) && crate::review_ui::drafts::has_report_notes(s, &binding.id)
        }
    }) {
        if view.page_comments > 0 && page_ready(s) {
            controls.push(
                secondary("report-next-comment", "Next comment", |_, _| {
                    native::step_comments(true);
                })
                .help(format!(
                    "{} goes to the previous comment",
                    browser_chord("Shift-Up")
                ))
                .shortcut_hint(browser_chord("Shift-Down")),
            );
        }
        controls.push(
            secondary("report-notes", "Drafts", open_report_drafts)
                .help("Click a marked passage to open its saved draft")
                .shortcut_hint(browser_chord("Shift-D")),
        );
    }
    let copy = compact.then(|| copy_link_title(s)).flatten();
    if let Some(label) = copy.filter(|_| showing_tools) {
        controls.push(secondary("browser-copy-link", label, copy_link));
    }
    let return_button = action("show-terminal", close_report_label(s), return_to_terminal)
        .shortcut_hint(if view.in_review() {
            browser_chord(if cfg!(target_os = "android") {
                "["
            } else {
                "[ or Escape"
            })
        } else if cfg!(target_os = "android") {
            browser_chord("W")
        } else {
            "Escape".into()
        });
    let more = || {
        (!controls.is_empty() || copy.is_some()).then(|| {
            action("browser-more", "⋯", |s, tx| {
                keep_report_in_view(s);
                s.html.tools_open = true;
                tx.focus_when_shown("browser-close-more", tx.by_keys());
            })
            .label("Page actions")
            .help("Show more page actions")
            .size(44.0, 44.0)
        })
    };
    let (toolbar, menu) = if showing_tools {
        (
            row()
                .h(44.0)
                .items_center()
                .child(label("Page actions").grow(1.0))
                .child(action("browser-close-more", "Close", close_tools)),
            Some(
                col()
                    .key("browser-page-actions")
                    .role("menu")
                    .label("Page actions")
                    .focus_group()
                    .w_full()
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0)
                    .px(5.0)
                    .gap(2.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .children(controls),
            ),
        )
    } else if folded {
        (
            row().h(44.0).gap(3.0).items_center()
                .child(title)
                .children(more())
                .child(return_button),
            None,
        )
    } else if compact {
        (
            col().child(title).child(
                row()
                    .h(44.0)
                    .w_full()
                    .gap(4.0)
                    .items_center()
                    .children(retry.or_else(|| if find_in_actions { None } else { find() }))
                    .children(more())
                    .child(rune::el().grow(1.0))
                    .child(return_button),
            ),
            None,
        )
    } else {
        (
            row()
                .gap(7.0)
                .items_center()
                .flex_wrap()
                .child(title)
                .child(
                    row()
                        .min_w(0.0)
                        .shrink()
                        .flex_wrap()
                        .gap(5.0)
                        .items_center()
                        .children(controls)
                        .child(return_button),
                ),
            None,
        )
    };
    let toolbar = if folded {
        use crate::ui::{Drawer, compact_drawer_button};
        row().key("app-header").w_full().h(44.0).min_w(0.0)
            .px(4.0).gap(3.0).items_center().fill(color(theme::CHROME))
            .child(compact_drawer_button(s, Drawer::Sessions, "mobile-sessions", "Sessions", true))
            .child(toolbar.key("browser-toolbar").grow(1.0).min_w(0.0))
            .child(compact_drawer_button(s, Drawer::Details, "mobile-details", "Details", true))
    } else {
        toolbar.key("browser-toolbar").w_full().min_w(0.0).min_h(44.0)
            .px(if compact { 5.0 } else { 10.0 })
            .py(if tight_padding { 0.0 } else if touch { 2.0 } else { 5.0 })
            .fill(color(theme::CHROME))
    };
    col()
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
            if !s.html.open() || s.html.placement != placement
                || (s.html.toolbar_width == width && s.html.folded_toolbar == folded) {
                tx.live_only();
                return;
            }
            s.html.toolbar_width = width;
            s.html.folded_toolbar = folded;
            if !s.html.compact_toolbar() {
                s.html.tools_open = false;
            }
        })
        .children(
            (!touch || (view.find.is_none() && view.outline.is_none())).then_some(toolbar),
        )
        .children(menu)
        .children(
            view.find
                .as_ref()
                .map(|find| find::bar(find, touch, view.toolbar_width)),
        )
        .children(
            view.outline
                .as_ref()
                .map(|outline| outline::view(outline, touch)),
        )
        .children(view.link_error.map(|error| {
            text(error.message())
                .font(font(12.0, 500.0))
                .color(color(theme::WORKING))
                .px(14.0)
                .py(7.0)
                .wrap()
        }))
        .children((!showing_tools).then(|| {
            col()
                .key("local-html-surface")
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .center()
                .children(issue.map(|issue| label(issue).wrap().padding(18.0)))
                .children((view.cover_shown && covered(s)).then(|| {
                    // The page itself hides under a dialog, so its still stands in.
                    rune::el()
                        .key("browser-cover")
                        .role("image")
                        .label("Page behind the dialog")
                        .w_full()
                        .grow(1.0)
                        .pixels_fit(&view.cover, rune::SurfaceFit::Fill)
                }))
                .on_layout_tx(move |s: &mut State, bounds, tx| {
                    if !s.html.open() || s.html.placement != placement {
                        tx.live_only();
                        return;
                    }
                    let scale = f64::from(crate::command_ui::ui_scale::factor(s));
                    s.html.surface = bounds;
                    native::layout(bounds.map(|value| f64::from(value) * scale));
                    finish_report_focus(s, tx);
                    tx.live_only();
                })
        }))
}

#[cfg(target_os = "android")]
fn open_example() {
    native::open_example();
}

#[cfg(not(target_os = "android"))]
fn open_example() {
    let fallback =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/pr-overview.html");
    let example = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.parent()?.join("examples/pr-overview.html")))
        .filter(|path| path.is_file())
        .unwrap_or(fallback);
    native::open_local(&example);
}
