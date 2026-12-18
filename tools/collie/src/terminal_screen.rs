use crate::{backend::Target, report_link::ReportLink, terminal_stream::InitialSnapshot};
use anyhow::{Context, Result, ensure};
use ghostty_vt::{
    Terminal, TerminalOptions,
    render::{
        CellIterator, Colors, CursorVisualStyle, Dirty, RenderState, RowId, RowIteration,
        RowIterator,
    },
    screen::{CellWide, Screen},
    snapshot::Decoder,
    style::{RgbColor, Style, StyleColor, Underline},
    terminal::{Mode, Point, PointCoordinate, ScrollViewport},
};
use serde::Deserialize;
use std::{borrow::Cow, ops::Range, sync::Arc};

mod search;
mod selection;
mod scroll_edge;
use search::TerminalSearch;
pub use search::{SearchUpdate, ViewportMatch};
use selection::SelectionGesture;
pub use selection::{Pointer as SelectionPointer, SelectionEvent};

// Match the desktop's base surfaces when Rex has supplied no default colors.
const DEFAULT_BACKGROUND: RgbColor = RgbColor {
    r: 0x23,
    g: 0x21,
    b: 0x36,
};
const DEFAULT_FOREGROUND: RgbColor = RgbColor {
    r: 0xe0,
    g: 0xde,
    b: 0xf4,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalFrame {
    /// A retained Command screen while Data saver has stopped its output stream.
    pub paused: bool,
    pub target: Target,
    pub columns: u16,
    pub background: RgbColor,
    pub themed_background: bool,
    pub rows: Arc<[Arc<FrameRow>]>,
    pub cursor: Option<FrameCursor>,
    pub reading_history: bool,
    pub scrollback: Option<Scrollback>,
    pub(crate) scroll_buffer: ScrollBuffer,
    pub wheel: WheelBehavior,
    pub search: Option<SearchUpdate>,
}

// Enough rows for several batched fast touch samples before the next viewport frame.
const SCROLL_BUFFER_ROWS: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScrollBuffer {
    pub before: Arc<[Arc<FrameRow>]>,
    pub after: Arc<[Arc<FrameRow>]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrollback {
    pub rows: usize,
    pub top: usize,
    pub visible: usize,
}

impl Scrollback {
    pub fn end(self) -> usize {
        self.rows.saturating_sub(self.visible)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCursor {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub color: RgbColor,
    pub themed: bool,
    pub style: CursorVisualStyle,
    pub blinking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelBehavior {
    History,
    Mouse,
    Arrows { application_cursor: bool },
}

impl TerminalFrame {
    pub fn live_for(&self, target: &Target) -> bool {
        !self.paused && &self.target == target
    }

    pub fn height(&self) -> u16 {
        self.rows.len() as u16
    }

    pub fn last_screen_link(&self) -> Option<Cow<'_, WebLink>> {
        let width = usize::from(self.columns);
        if width == 0 {
            return None;
        }
        let mut end = self.rows.len();
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && self.rows[start - 1].wraps {
                start -= 1;
            }
            let rows = &self.rows[start..end];
            let reassemble = rows.len() > 1
                && rows.len() <= 4096 / width
                && rows.iter().all(|row| row.cells.len() == width);
            let known = rows.iter().enumerate().rev().find_map(|(row, item)| {
                item.links
                    .iter()
                    .filter(|link| !reassemble || link.explicit)
                    .max_by_key(|link| link.columns.start)
                    .map(|link| (row * width + usize::from(link.columns.start), &link.value))
            });
            if reassemble
                && let Some((span, link)) = wrapped_text_links(rows, width).last()
                && known.is_none_or(|(column, _)| span.start > column)
            {
                return Some(Cow::Owned(link));
            }
            if let Some((_, link)) = known {
                return Some(Cow::Borrowed(link));
            }
            end = start;
        }
        None
    }

    pub fn web_link_at(&self, column: u16, row: usize) -> Option<Cow<'_, WebLink>> {
        let line = self.rows.get(row)?;
        let local = line.link_span_at(column);
        let continues = line.wraps
            && row + 1 < self.rows.len()
            && local.is_some_and(|link| link.columns.end == self.columns);
        if let Some(link) = local
            && (link.explicit || (!continues && (row == 0 || !self.rows[row - 1].wraps)))
        {
            return Some(Cow::Borrowed(&link.value));
        }
        let width = usize::from(self.columns);
        if usize::from(column) >= width {
            return None;
        }
        // Reassemble soft-wrapped output during hit testing so the render path
        // can cache each physical row independently.
        let limit = 4096 / width;
        let mut first = row;
        let mut end = row + 1;
        while first > 0 && self.rows[first - 1].wraps && end - first < limit {
            first -= 1;
        }
        while end < self.rows.len() && self.rows[end - 1].wraps && end - first < limit {
            end += 1;
        }
        let lines = &self.rows[first..end];
        let fallback = local
            .filter(|_| !continues)
            .map(|link| Cow::Borrowed(&link.value));
        if lines.len() == 1 || lines.iter().any(|line| line.cells.len() != width) {
            return fallback;
        }
        let hit = (row - first) * width + usize::from(column);
        wrapped_text_links(lines, width)
            .find(|(span, _)| {
                let spans_rows = span.start / width != (span.end - 1) / width;
                span.contains(&hit) && (local.is_none() || spans_rows)
            })
            .map(|(_, link)| Cow::Owned(link))
            .or(fallback)
    }

    pub fn contents(&self) -> String {
        self.text(false)
    }

    /// Visible text with soft wraps joined, keeping hard line breaks.
    pub fn logical_contents(&self) -> String {
        self.text(true)
    }

    fn text(&self, join_soft_wraps: bool) -> String {
        let mut text = String::new();
        for row in &*self.rows {
            let start = text.len();
            for cell in &row.cells {
                text.push_str(&cell.text);
                if cell.text.is_empty() && cell.width != 0 {
                    text.push(' ');
                }
            }
            if !join_soft_wraps || !row.wraps {
                text.truncate(start + text[start..].trim_end().len());
                text.push('\n');
            }
        }
        text
    }
}

fn wrapped_text_links(
    lines: &[Arc<FrameRow>],
    width: usize,
) -> impl Iterator<Item = (Range<usize>, WebLink)> + '_ {
    let cell = move |index: usize| &lines[index / width].cells[index % width];
    text_links(
        lines.len() * width,
        lines.last().is_some_and(|row| row.wraps),
        cell,
    )
    .filter(move |(span, _)| {
        !lines.iter().enumerate().any(|(row, line)| {
            line.links.iter().any(|link| {
                let start = row * width + usize::from(link.columns.start);
                let end = row * width + usize::from(link.columns.end);
                link.explicit && start < span.end && span.start < end
            })
        })
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameRow {
    pub cells: Vec<Cell>,
    pub selected: Option<std::ops::RangeInclusive<u16>>,
    pub wraps: bool,
    links: Vec<LinkSpan>,
}

impl FrameRow {
    pub fn web_link_at(&self, column: u16) -> Option<&WebLink> {
        self.link_span_at(column).map(|link| &link.value)
    }

    fn link_span_at(&self, column: u16) -> Option<&LinkSpan> {
        self.links
            .iter()
            .find(|link| link.columns.contains(&column))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LinkSpan {
    columns: std::ops::Range<u16>,
    value: WebLink,
    explicit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebLink {
    pub url: String,
    pub authority: String,
}

const CURRENT_TERMINAL_REPORT_URL: &str = "http://collie.localhost/report";

/// IDs are local to Rex/HQ. Finder resolves them against connected servers
/// and leaves the choice to the user, including when a server was cloned.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionLink<'a> {
    Agent(&'a str),
    Terminal(&'a str, &'a str),
}

impl<'a> SessionLink<'a> {
    pub fn parse(url: &'a str) -> Option<Self> {
        if let Some(id) = url.strip_prefix("collie://agent/") {
            return (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                .then_some(Self::Agent(id));
        }
        let (session, block) = url.strip_prefix("collie://session/")?.split_once('/')?;
        let uuid = |id: &str| id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }
        });
        (uuid(session) && uuid(block)).then_some(Self::Terminal(session, block))
    }

    pub fn terminal_url(target: &Target) -> Option<String> {
        let session = crate::server_id::local(&target.session).strip_prefix("session:")?;
        let block = crate::server_id::local(&target.block).strip_prefix("block:")?;
        let url = format!("collie://session/{session}/{block}");
        SessionLink::parse(&url)?;
        Some(url)
    }
}

impl WebLink {
    pub fn is_session(&self) -> bool {
        SessionLink::parse(&self.url).is_some()
    }

    fn parse(url: &str) -> Option<Self> {
        if SessionLink::parse(url).is_some() {
            return Some(Self { url: url.to_owned(), authority: "Collie session".into() });
        }
        if url == CURRENT_TERMINAL_REPORT_URL || ReportLink::parse(url).is_some() {
            return Some(Self {
                url: url.to_owned(),
                authority: "Task report".into(),
            });
        }
        if let Some(name) = file_name(url) {
            return Some(Self {
                url: url.to_owned(),
                authority: percent_encoding::percent_decode_str(name)
                    .decode_utf8_lossy()
                    .into_owned(),
            });
        }
        let uri: ureq::http::Uri = url.parse().ok()?;
        let authority = uri.authority()?.as_str();
        (matches!(uri.scheme_str(), Some("http" | "https"))
            && !uri.host()?.is_empty()
            && !authority.contains('@'))
        .then(|| Self {
            url: url.to_owned(),
            authority: authority.to_owned(),
        })
    }

    /// The `file://` link for an absolute path on this machine, such as a page an agent wrote.
    pub fn file(path: &std::path::Path) -> Option<Self> {
        const PATH: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
            .add(b' ')
            .add(b'"')
            .add(b'#')
            .add(b'%')
            .add(b'?')
            .add(b'<')
            .add(b'>')
            .add(b'`')
            .add(b'{')
            .add(b'}');
        let path = path.to_str().filter(|path| path.starts_with('/'))?;
        Self::parse(&format!(
            "file://{}",
            percent_encoding::utf8_percent_encode(path, PATH)
        ))
    }

    /// Whether the link names a file on this Mac, such as an HTML overview an agent wrote.
    pub fn is_file(&self) -> bool {
        file_name(&self.url).is_some()
    }

    pub fn report(&self) -> Option<ReportLink<'_>> {
        ReportLink::parse(&self.url)
    }

    pub fn report_id(&self) -> Option<&str> {
        self.report().map(|report| report.id)
    }

    /// The report attached to the terminal displaying this link.
    pub fn is_current_terminal_report(&self) -> bool {
        self.url == CURRENT_TERMINAL_REPORT_URL
    }

    /// The file a `file:` link names, decoded, as `/Users/me/a page.html`.
    pub fn file_path(&self) -> Option<std::path::PathBuf> {
        let path = percent_encoding::percent_decode_str(file_location(&self.url)?).decode_utf8();
        Some(path.ok()?.into_owned().into())
    }

    /// Whether the link can open outside Collie: a web page in the browser, a file in its
    /// default app. A task report stays private to Collie.
    pub fn opens_outside(&self) -> bool {
        self.report_id().is_none() && !self.is_current_terminal_report() && !self.is_session()
    }

    /// Whether a plain click opens the link inside Collie, as it does a task report or a
    /// file. A web link needs Command, so a plain click still starts a text selection.
    pub fn opens_on_click(&self) -> bool {
        self.report_id().is_some() || self.is_current_terminal_report() || self.is_file() || self.is_session()
    }

    /// Whether the link is a page on this machine: a task report, a file, or a page a
    /// local server such as a review's overview serves. Command-click opens these inside Collie and
    /// sends the rest to the browser.
    pub fn is_local(&self) -> bool {
        if self.report_id().is_some() || self.is_file() {
            return true;
        }
        let Ok(uri) = self.url.parse::<ureq::http::Uri>() else {
            return false;
        };
        let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
        host.eq_ignore_ascii_case("localhost")
            || host.to_ascii_lowercase().ends_with(".localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    }
}

/// The still-encoded path of a `file:` URL for a file on this machine, written as
/// `file:///path` or `file://localhost/path`. A URL naming another host isn't a link.
fn file_location(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let name = path.strip_prefix('/')?.rsplit('/').next()?;
    (!name.is_empty() && !path.starts_with("//")).then_some(path)
}

fn file_name(url: &str) -> Option<&str> {
    file_location(url)?.rsplit('/').next()
}

// Retain VT color intent alongside resolved RGB. The UI theme belongs to
// the viewing client and may change without another byte arriving from Rex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRole {
    Foreground,
    Background,
    Ansi(u8),
    Explicit,
}

static STOCK_PALETTE: std::sync::OnceLock<[RgbColor; 256]> = std::sync::OnceLock::new();

fn follows_theme(colors: &Colors) -> bool {
    colors.background == DEFAULT_BACKGROUND && colors.foreground == DEFAULT_FOREGROUND
}

fn color_role(source: StyleColor, default: ColorRole, colors: &Colors) -> ColorRole {
    if !follows_theme(colors) {
        return ColorRole::Explicit;
    }
    match source {
        StyleColor::None => default,
        StyleColor::Palette(index) if index.0 < 16 && STOCK_PALETTE.get().is_some_and(|stock| {
            let i = usize::from(index.0);
            stock[i] == colors.palette[i]
        }) => ColorRole::Ansi(index.0),
        _ => ColorRole::Explicit,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub width: u8,
    pub foreground: RgbColor,
    pub foreground_role: ColorRole,
    pub background_role: ColorRole,
    pub background: RgbColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

pub struct TerminalScreen {
    terminal: Terminal,
    render_state: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    stream: StreamParser,
    selection: Option<SelectionGesture>,
    search: Option<TerminalSearch>,
    search_update: Option<SearchUpdate>,
    last_rows: Arc<[Arc<FrameRow>]>,
    capture_scroll_edge: bool,
    last_scroll_buffer: ScrollBuffer,
    last_row_ids: Vec<RowId>,
    last_top: Option<usize>,
    last_colors: Option<(RgbColor, RgbColor)>,
    rows_may_have_changed: bool,
}

impl TerminalScreen {
    pub fn restore(initial: InitialSnapshot, nonce: u64) -> Result<Self> {
        let mut decoder = Decoder::from_slice(&initial.snapshot);
        decoder.set_max_continuation_bytes(4 * 1024 * 1024)?;
        let terminal = decoder.decode().context("Restoring Ghostty snapshot")?;
        let mut screen = Self::new(terminal, nonce)?;
        screen.feed(&initial.trailing_output)?;
        Ok(screen)
    }

    pub fn from_vt(
        target: &Target,
        columns: u16,
        rows: u16,
        bytes: &[u8],
    ) -> Result<TerminalFrame> {
        let terminal = Terminal::new(TerminalOptions {
            cols: columns,
            rows,
            ..TerminalOptions::default()
        })?;
        let mut screen = Self::new(terminal, 0)?;
        screen.terminal.vt_write(bytes);
        screen.frame(target)
    }

    fn new(mut terminal: Terminal, nonce: u64) -> Result<Self> {
        if STOCK_PALETTE.get().is_none() {
            let _ = STOCK_PALETTE.set(terminal.default_color_palette()?.0);
        }
        if terminal.default_bg_color()?.is_none() {
            terminal.set_default_bg_color(Some(DEFAULT_BACKGROUND))?;
        }
        if terminal.default_fg_color()?.is_none() {
            terminal.set_default_fg_color(Some(DEFAULT_FOREGROUND))?;
        }
        Ok(Self {
            terminal,
            render_state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            stream: StreamParser::new(nonce),
            selection: None,
            search: None,
            search_update: None,
            last_rows: Arc::from([]),
            capture_scroll_edge: false,
            last_scroll_buffer: ScrollBuffer::default(),
            last_row_ids: Vec::new(),
            last_top: None,
            last_colors: None,
            rows_may_have_changed: false,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<()> {
        self.rows_may_have_changed = true;
        if let Some(search) = &mut self.search {
            search.changed();
        }
        self.stream.feed(&mut self.terminal, bytes)
    }

    pub fn scroll(&mut self, delta: isize) {
        self.set_viewport(ScrollViewport::Delta(delta));
    }

    pub(crate) fn set_scroll_edge(&mut self, capture: bool) {
        self.capture_scroll_edge = capture;
    }

    pub fn scroll_to_bottom(&mut self) {
        self.set_viewport(ScrollViewport::Bottom);
    }

    pub(crate) fn follow_live(&mut self) -> Result<bool> {
        let scrolled = !self.terminal.is_viewport_active()?;
        if scrolled {
            self.scroll_to_bottom();
        }
        let cleared = self.cancel_selection();
        Ok(scrolled || cleared)
    }

    pub fn scroll_to_row(&mut self, row: usize) {
        self.set_viewport(ScrollViewport::Row(row));
    }

    fn set_viewport(&mut self, viewport: ScrollViewport) {
        self.terminal.scroll_viewport(viewport);
        if let Some(search) = &mut self.search {
            search.changed();
        }
    }

    pub fn set_search(&mut self, query: Option<(u64, &str)>) {
        self.search = None;
        self.search_update = None;
        if let Some((revision, query)) = query {
            match TerminalSearch::start(&self.terminal, revision, query) {
                Ok(search) => self.search = Some(search),
                Err(error) => {
                    self.search_update = Some(SearchUpdate {
                        revision,
                        result: Err(error.to_string()),
                    });
                }
            }
        }
    }

    pub fn navigate_search(&mut self, delta: isize) {
        if let Some(search) = &mut self.search {
            search.navigate(delta);
        }
    }

    pub fn search_pending(&self) -> bool {
        self.search_update
            .as_ref()
            .is_some_and(|update| update.result.as_ref().is_ok_and(|result| result.pending))
    }

    pub fn update_search(&mut self) {
        if let Some(search) = &mut self.search {
            let result = search
                .advance(&self.terminal)
                .map_err(|error| error.to_string());
            let failed = result.is_err();
            self.search_update = Some(SearchUpdate {
                revision: search.revision,
                result,
            });
            if failed {
                self.search = None;
            }
        }
    }

    pub fn select(&mut self, event: SelectionEvent) -> Result<()> {
        self.rows_may_have_changed = true;
        if self.selection.is_none() {
            self.selection = Some(SelectionGesture::new()?);
        }
        self.selection
            .as_mut()
            .expect("selection was initialized")
            .apply(&self.terminal, event)
    }

    /// Extend a held drag in local scrollback only. A stale pointer must never
    /// scroll another screen, or keep a hidden terminal repainting indefinitely.
    pub(crate) fn extend_drag(&mut self, pointer: &SelectionPointer, frame: &TerminalFrame) -> bool {
        let Some(bar) = frame.scrollback else { return false };
        if pointer.at.elapsed().as_secs() >= 10 || pointer.cell_height <= 0.
            || !self.selection.as_ref().is_some_and(|s| s.dragging(&self.terminal))
        {
            return false;
        }
        let row = pointer.y / pointer.cell_height;
        let end = f32::from(frame.height());
        let distance = if row < 0.25 && bar.top > 0 {
            row - 0.25
        } else if row > end - 0.25 && bar.top < bar.end() {
            row - end + 0.25
        } else {
            return false;
        };
        self.scroll((distance.signum() * distance.abs().ceil().min(5.)) as isize);
        if self.select(SelectionEvent::Drag(pointer.clone())).is_err() {
            self.cancel_selection();
            return false;
        }
        true
    }

    pub fn cancel_selection(&mut self) -> bool {
        if let Some(selection) = &mut self.selection {
            let had_selection = !matches!(self.terminal.selection(), Ok(None));
            self.rows_may_have_changed |= had_selection;
            let _ = selection.apply(&self.terminal, SelectionEvent::Cancel);
            return had_selection;
        }
        false
    }

    pub fn copy_selection(&self) -> Result<Option<String>> {
        SelectionGesture::copy(&self.terminal)
    }

    pub fn frame(&mut self, target: &Target) -> Result<TerminalFrame> {
        let active = self.terminal.active_screen()?;
        let wheel = if self.terminal.is_mouse_tracking()? {
            WheelBehavior::Mouse
        } else if active == Screen::Alternate && self.terminal.mode(Mode::ALT_SCROLL)? {
            WheelBehavior::Arrows {
                application_cursor: self.terminal.mode(Mode::DECCKM)?,
            }
        } else {
            WheelBehavior::History
        };
        let snapshot = self.render_state.update(&self.terminal)?;
        let columns = snapshot.cols()?;
        let height = snapshot.rows()?;
        ensure!(
            columns <= 500 && height <= 250,
            "Rex terminal exceeds the 500 × 250 cell limit"
        );
        let caret = snapshot.cursor()?;
        let palette = snapshot.colors()?;
        let defaults = (palette.background, palette.foreground);
        let scrollbar = if active == Screen::Primary {
            self.terminal.scrollbar().ok().filter(|bar| bar.len > 0)
        } else {
            None
        };
        let top = scrollbar
            .as_ref()
            .map(|bar| bar.offset.min(bar.total.saturating_sub(bar.len)) as usize);
        let same_shape = self.last_rows.len() == usize::from(height)
            && self
                .last_rows
                .first()
                .is_some_and(|row| row.cells.len() == usize::from(columns))
            && self.last_colors == Some(defaults);
        let viewport_only = same_shape && !self.rows_may_have_changed;
        let scroll_buffer = match (top, scrollbar.as_ref()) {
            (Some(top), Some(bar)) if self.capture_scroll_edge && wheel == WheelBehavior::History => {
                let current_end = top + usize::from(height);
                if viewport_only && Some(top) == self.last_top {
                    self.last_scroll_buffer.clone()
                } else {
                    let lookup = |row: usize| {
                        if viewport_only && let Some(old_top) = self.last_top {
                            let old_end = old_top + self.last_rows.len();
                            if let Some(previous) = match row {
                                row if row < old_top => old_top
                                    .checked_sub(self.last_scroll_buffer.before.len())
                                    .and_then(|start| row.checked_sub(start))
                                    .and_then(|index| self.last_scroll_buffer.before.get(index)),
                                row if row < old_end => self.last_rows.get(row - old_top),
                                row => self.last_scroll_buffer.after.get(row - old_end),
                            } {
                                return Some(previous.clone());
                            }
                        }
                        scroll_edge::row(&self.terminal, row, columns, &palette).ok().map(Arc::new)
                    };
                    let mut before: Vec<_> = (top.saturating_sub(SCROLL_BUFFER_ROWS)..top)
                        .rev().map_while(&lookup).collect();
                    before.reverse();
                    let after: Vec<_> = (current_end..(current_end + SCROLL_BUFFER_ROWS).min(bar.total as usize))
                        .map_while(lookup).collect();
                    ScrollBuffer { before: before.into(), after: after.into() }
                }
            }
            _ => ScrollBuffer::default(),
        };
        let overlap = top.zip(self.last_top).filter(|(now, prior)| now != prior);
        let rebuild = !same_shape || top != self.last_top || snapshot.dirty()? == Dirty::Full;
        let mut iter = self.rows.update(&snapshot)?;
        if rebuild {
            let mut rows = Vec::with_capacity(height.into());
            let mut ids = Vec::with_capacity(height.into());
            while let Some(row) = iter.next() {
                let index = rows.len();
                let id = row.id()?;
                ids.push(id);
                let previous_index = overlap
                    .and_then(|(top, prior_top)| top.checked_add(index)?.checked_sub(prior_top));
                let overlapping = previous_index.and_then(|prior| self.last_rows.get(prior));
                // Ghostty marks the viewport dirty when it scrolls. A matching
                // row still has identical cells if only the viewport moved.
                if viewport_only
                    && !id.is_none()
                    && let Some(prior) = previous_index
                    && self.last_row_ids.get(prior) == Some(&id)
                    && let Some(shared) = overlapping
                {
                    rows.push(shared.clone());
                    continue;
                }
                let decoded = decode_row(
                    &mut self.cells,
                    row,
                    columns,
                    &palette,
                    (&self.terminal, index as u32),
                )?;
                let shared = overlapping
                    .filter(|old| ***old == decoded)
                    .or_else(|| self.last_rows.get(index).filter(|old| ***old == decoded));
                rows.push(shared.cloned().unwrap_or_else(|| Arc::new(decoded)));
            }
            ensure!(
                rows.len() == usize::from(height),
                "Ghostty returned incomplete terminal rows"
            );
            self.last_rows = rows.into();
            self.last_row_ids = ids;
        } else {
            while let Some((index, row)) = iter.next_dirty() {
                self.last_row_ids[usize::from(index)] = row.id()?;
                let decoded = decode_row(
                    &mut self.cells,
                    row,
                    columns,
                    &palette,
                    (&self.terminal, u32::from(index)),
                )?;
                let index = usize::from(index);
                if *self.last_rows[index] != decoded {
                    Arc::make_mut(&mut self.last_rows)[index] = Arc::new(decoded);
                }
            }
        }
        // Ghostty tracks which rows changed since the last published snapshot.
        snapshot.clean()?;
        self.last_colors = Some(defaults);
        self.last_top = top;
        self.last_scroll_buffer = scroll_buffer.clone();
        self.rows_may_have_changed = false;
        let cursor = caret.viewport.filter(|_| caret.visible).map(|point| {
            let x = point.x.saturating_sub(u16::from(point.at_wide_tail));
            let width = self
                .last_rows
                .get(usize::from(point.y))
                .and_then(|row| row.cells.get(usize::from(x)))
                .map_or(1, |cell| u16::from(cell.width.max(1)));
            FrameCursor {
                x,
                y: point.y,
                width,
                themed: palette.cursor.is_none() && follows_theme(&palette),
                color: palette.cursor.unwrap_or(palette.foreground),
                style: caret.visual_style,
                blinking: caret.blinking,
            }
        });
        let scrollback = scrollbar
            .filter(|bar| bar.total > bar.len)
            .zip(top)
            .map(|(bar, top)| Scrollback {
                rows: bar.total as usize,
                visible: bar.len as usize,
                top,
            });
        Ok(TerminalFrame {
            paused: false,
            wheel,
            target: target.clone(),
            columns,
            background: palette.background,
            themed_background: follows_theme(&palette),
            rows: self.last_rows.clone(),
            cursor,
            reading_history: !self.terminal.is_viewport_active()?,
            scrollback,
            scroll_buffer,
            search: self.search_update.clone(),
        })
    }
}

fn decode_row<'s>(
    cells: &'s mut CellIterator,
    row: &'s RowIteration<'s>,
    columns: u16,
    palette: &Colors,
    (terminal, y): (&Terminal, u32),
) -> Result<FrameRow> {
    let selected = row.selection()?.map(|range| range.start_x..=range.end_x);
    let flags = row.raw_row()?;
    let wraps = flags.is_wrapped()?;
    let mut link_buffer = flags.has_hyperlink()?.then(|| vec![0; 4096]);
    let mut links = Vec::new();
    let mut rendered = Vec::with_capacity(columns.into());
    let mut cells = cells.update(row)?;
    let default_style = Style::default();
    while let Some(cell) = cells.next() {
        let raw_cell = cell.raw_cell()?;
        let style = if raw_cell.has_styling()? {
            cell.style()?
        } else {
            default_style
        };
        let width = cell_width(raw_cell.wide()?);
        let mut text = String::new();
        if width != 0 && !style.invisible {
            cell.graphemes_utf8(&mut text)?;
        }
        let linked = if let Some(buffer) = &mut link_buffer
            && width != 0
            && !style.invisible
            && raw_cell.has_hyperlink()?
        {
            let x = rendered.len() as u16;
            record_web_link(
                terminal,
                PointCoordinate { x, y },
                width,
                buffer,
                &mut links,
            )
            .is_some()
        } else {
            false
        };
        rendered.push(painted_cell(text, width, style, cell.bg_color()?, palette, linked));
    }
    record_text_links(&mut rendered, &mut links, wraps);
    Ok(FrameRow {
        cells: rendered,
        selected,
        wraps,
        links,
    })
}

fn cell_width(wide: CellWide) -> u8 {
    match wide {
        CellWide::Narrow | CellWide::SpacerHead => 1,
        CellWide::Wide => 2,
        CellWide::SpacerTail => 0,
    }
}

fn painted_cell(
    text: String,
    width: u8,
    style: Style,
    background: Option<RgbColor>,
    palette: &Colors,
    linked: bool,
) -> Cell {
    let mut foreground = match style.fg_color {
        StyleColor::None => palette.foreground,
        StyleColor::Palette(index) => palette.palette[usize::from(index.0)],
        StyleColor::Rgb(rgb) => rgb,
    };
    let mut foreground_role = color_role(style.fg_color, ColorRole::Foreground, palette);
    // Erased cells can carry a fill independently of the text style.
    let fallback = if background.is_some() { ColorRole::Explicit } else { ColorRole::Background };
    let mut background_role = color_role(style.bg_color, fallback, palette);
    let mut background = background.unwrap_or(palette.background);
    if style.inverse {
        std::mem::swap(&mut foreground, &mut background);
        std::mem::swap(&mut foreground_role, &mut background_role);
    }
    Cell {
        text,
        width,
        foreground,
        background,
        foreground_role,
        background_role,
        bold: style.bold,
        italic: style.italic,
        underline: linked || style.underline != Underline::None,
    }
}

fn record_text_links(cells: &mut [Cell], links: &mut Vec<LinkSpan>, wraps: bool) {
    let added = links.len();
    for (span, value) in text_links(cells.len(), wraps, |index| &cells[index]) {
        let columns = span.start as u16..span.end as u16;
        if !links[..added]
            .iter()
            .any(|link| link.columns.start < columns.end && columns.start < link.columns.end)
        {
            links.push(LinkSpan {
                columns,
                value,
                explicit: false,
            });
        }
    }
    for link in &links[added..] {
        for cell in &mut cells[usize::from(link.columns.start)..usize::from(link.columns.end)] {
            cell.underline = true;
        }
    }
}

fn text_links<'a>(
    length: usize,
    wraps: bool,
    cell: impl Fn(usize) -> &'a Cell,
) -> impl Iterator<Item = (Range<usize>, WebLink)> {
    let mut offset = 0;
    std::iter::from_fn(move || {
        while offset < length {
            let start = offset;
            offset += 1;
            let prefixes: &[&[u8]] = match cell(start).text.as_str() {
                "h" => &[b"http://", b"https://"],
                "f" => &[b"file:///"],
                "/" if start == 0
                    || cell(start - 1)
                        .text
                        .ends_with(|c: char| c.is_whitespace() || matches!(c, '(' | '[')) =>
                {
                    &[b"/"]
                }
                "c" => &[b"collie://report/", b"collie://agent/", b"collie://session/"],
                "r" => &[b"rune-rex://report/"],
                _ => continue,
            };
            let boundary = start == 0
                || !cell(start - 1)
                    .text
                    .ends_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/'));
            if !boundary
                || !prefixes.iter().any(|prefix| {
                    start + prefix.len() <= length
                        && prefix
                            .iter()
                            .enumerate()
                            .all(|(index, byte)| cell(start + index).text.as_bytes() == [*byte])
                })
            {
                continue;
            }
            let mut url = String::new();
            for index in start..length {
                match cell(index).text.as_bytes() {
                    [byte]
                        if byte.is_ascii_graphic()
                            && !matches!(byte, b'<' | b'>' | b'"' | b'\'' | b'`' | b'\\') =>
                    {
                        url.push(char::from(*byte));
                    }
                    _ => break,
                }
            }
            if wraps && start + url.len() == length && ReportLink::parse(&url).is_none() && SessionLink::parse(&url).is_none() {
                offset = length;
                return None;
            }
            loop {
                match url.as_bytes().last() {
                    Some(b'.' | b',' | b';' | b'!') => {}
                    Some(b')') if unmatched_closing(&url, b'(', b')') => {}
                    Some(b']') if unmatched_closing(&url, b'[', b']') => {}
                    Some(b'}') if unmatched_closing(&url, b'{', b'}') => {}
                    _ => break,
                }
                url.pop();
            }
            let end = start + url.len();
            offset = end.max(offset);
            // Bare paths are common in agent output. Keep matching conservative
            // so shell switches, fractions and URL fragments stay plain text.
            if url.starts_with('/')
                && !url.starts_with("//")
                && url[1..].contains('/')
                && !url.contains(['?', '#'])
                && let Some((_, ext)) = url.rsplit_once('.')
                && matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png"
                        | "jpg"
                        | "jpeg"
                        | "txt"
                        | "log"
                        | "md"
                        | "patch"
                        | "diff"
                        | "json"
                        | "rs"
                        | "py"
                        | "toml"
                        | "csv"
                )
                && let Some(link) = WebLink::file(std::path::Path::new(&url))
            {
                return Some((start..end, link));
            }
            if let Some(link) = WebLink::parse(&url) {
                return Some((start..end, link));
            }
        }
        None
    })
}

fn unmatched_closing(url: &str, open: u8, close: u8) -> bool {
    url.bytes().filter(|&byte| byte == close).count()
        > url.bytes().filter(|&byte| byte == open).count()
}

fn record_web_link(
    terminal: &Terminal,
    point: PointCoordinate,
    width: u8,
    buffer: &mut [u8],
    spans: &mut Vec<LinkSpan>,
) -> Option<()> {
    let cell = terminal.grid_ref(Point::Viewport(point)).ok()?;
    let length = cell.hyperlink_uri(buffer).ok()?;
    let url = std::str::from_utf8(&buffer[..length]).ok()?;
    let end = point.x + u16::from(width);
    if let Some(last) = spans.last_mut()
        && last.columns.end == point.x
        && last.value.url == url
    {
        last.columns.end = end;
    } else {
        spans.push(LinkSpan {
            columns: point.x..end,
            value: WebLink::parse(url)?,
            explicit: true,
        });
    }
    Some(())
}

struct StreamParser {
    marker: Vec<u8>,
    bytes: Vec<u8>,
}

impl StreamParser {
    fn new(nonce: u64) -> Self {
        Self {
            marker: format!("\x1b_rex1;{nonce};").into_bytes(),
            bytes: Vec::new(),
        }
    }

    fn feed(&mut self, terminal: &mut Terminal, bytes: &[u8]) -> Result<()> {
        self.bytes.extend_from_slice(bytes);
        let mut pos = 0;
        while let Some(start) = self.bytes[pos..].iter().position(|&byte| byte == 0x1b) {
            let marker_start = pos + start;
            terminal.vt_write(&self.bytes[pos..marker_start]);
            pos = marker_start;
            let remainder = &self.bytes[pos..];
            if self.marker.starts_with(remainder) {
                break;
            }
            if let Some(payload) = remainder.strip_prefix(self.marker.as_slice()) {
                let end = payload.windows(2).position(|pair| pair == b"\x1b\\");
                ensure!(
                    end.unwrap_or(payload.len()) <= 1024 * 1024,
                    "Rex metadata exceeds 1 MiB"
                );
                let Some(end) = end else { break };
                apply_metadata(terminal, &payload[..end])?;
                pos += self.marker.len() + end + 2;
            } else {
                terminal.vt_write(&remainder[..1]);
                pos += 1;
            }
        }
        if !self.bytes[pos..].contains(&0x1b) {
            terminal.vt_write(&self.bytes[pos..]);
            self.bytes.clear();
        } else {
            self.bytes.drain(..pos);
        }
        Ok(())
    }
}

fn apply_metadata(terminal: &mut Terminal, payload: &[u8]) -> Result<()> {
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Metadata {
        Resize {
            cols: u16,
            rows: u16,
            #[serde(default)]
            cell_width_px: u32,
            #[serde(default)]
            cell_height_px: u32,
        },
        #[serde(other)]
        Other,
    }
    if let Metadata::Resize {
        cols,
        rows,
        cell_width_px,
        cell_height_px,
    } = serde_json::from_slice(payload).context("Parsing Rex terminal metadata")?
    {
        ensure!(
            (1..=500).contains(&cols) && (1..=250).contains(&rows),
            "Unsupported Rex resize to {cols} × {rows}"
        );
        terminal.resize(
            cols,
            rows,
            cell_width_px.min(4096),
            cell_height_px.min(4096),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_frames_keep_portable_reports_and_web_links_distinct() -> Result<()> {
        let target = Target {
            session: "session:links".into(),
            block: "block:links".into(),
        };
        let terminal = Terminal::new(TerminalOptions {
            cols: 100,
            rows: 5,
            ..TerminalOptions::default()
        })?;
        let mut screen = TerminalScreen::new(terminal, 0)?;
        let id = "a".repeat(48);
        let report = format!("rune-rex://report/{id}");
        let url = "http://127.0.0.1:8080/overview?a=1&b=2";
        let payload = format!(
            "\x1b]8;;{report}\x1b\\Open report\x1b]8;;\x1b\\\r\n\
             See ({url}).\r\n\
             \x1b]8;;https://example.test/elsewhere\x1b\\{url}\x1b]8;;\x1b\\\r\n\
             {report}"
        );
        screen.feed(payload.as_bytes())?;
        let frame = screen.frame(&target)?;
        assert_eq!(
            frame.rows[0].web_link_at(0).unwrap().report_id(),
            Some(id.as_str())
        );
        assert_eq!(frame.rows[1].web_link_at(5).unwrap().url, url);
        assert!(frame.rows[1].web_link_at(5 + url.len() as u16).is_none());
        assert_eq!(
            frame.rows[2].web_link_at(3).unwrap().url,
            "https://example.test/elsewhere"
        );
        assert_eq!(
            frame.rows[3].web_link_at(0).unwrap().report_id(),
            Some(id.as_str())
        );
        let page = WebLink::parse(&format!("{report}/index.html")).unwrap();
        assert_eq!(page.report().unwrap().page, Some("index.html"));
        for (url, local) in [
            (report.as_str(), true),
            (url, true),
            ("http://localhost:4000/review", true),
            ("http://review.localhost/page", true),
            ("http://[::1]:8080/", true),
            ("https://github.com/owner/repo/pull/7", false),
            ("https://example.test/elsewhere", false),
            ("http://127.0.0.1.example.test/", false),
        ] {
            assert_eq!(WebLink::parse(url).unwrap().is_local(), local, "{url}");
        }
        assert!(WebLink::parse("collie://report/123").is_none());
        for url in [
            "file:///Users/example/Documents/overviews/flow.html",
            "file://localhost/tmp/page.html#section",
        ] {
            let link = WebLink::parse(url).unwrap();
            assert!(link.is_file() && link.is_local(), "{url}");
        }
        let spaced = WebLink::parse("file:///tmp/a%20page.html?x=1").unwrap();
        assert_eq!(spaced.authority, "a page.html");
        assert_eq!(
            spaced.file_path().unwrap(),
            std::path::Path::new("/tmp/a page.html")
        );
        assert!(spaced.opens_outside());
        assert!(
            WebLink::parse("https://example.test/a")
                .unwrap()
                .file_path()
                .is_none()
        );
        for url in [
            "file://fileserver.example.test/share/page.html",
            "file:///tmp/folder/",
            "file:relative.html",
            "file:////double/slash.html",
        ] {
            assert!(WebLink::parse(url).is_none(), "{url}");
        }
        Ok(())
    }

    #[test]
    fn session_links_are_internal_and_only_contain_local_ids() {
        let id = "01a26ab1-691e-7695-bd5a-399161b94dfc";
        let target = Target {
            session: crate::server_id::qualify("mac", &format!("session:{id}")),
            block: crate::server_id::qualify("mac", &format!("block:{id}")),
        };
        let url = SessionLink::terminal_url(&target).unwrap();
        assert_eq!(url, format!("collie://session/{id}/{id}"));
        for path in [url, format!("collie://agent/{}", "a".repeat(32))] {
            let link = WebLink::parse(&path).unwrap();
            assert!(link.opens_on_click() && !link.opens_outside());
            assert!(WebLink::parse(&format!("{path}/extra")).is_none());
        }
        assert!(WebLink::parse("collie://session/../bad").is_none());
    }

    #[test]
    fn short_task_report_links_work_as_web_hyperlinks_and_visible_text() -> Result<()> {
        let target = Target {
            session: "session:test".into(),
            block: "block:test".into(),
        };
        let url = CURRENT_TERMINAL_REPORT_URL;
        let output = format!("\x1b]8;;{url}\x1b\\Icon study\x1b]8;;\x1b\\\r\n{url}");
        let frame = TerminalScreen::from_vt(&target, 32, 3, output.as_bytes())?;
        for row in 0..2 {
            let link = frame.web_link_at(3, row).expect("report link under the pointer");
            assert_eq!(link.url, url);
            assert!(link.is_current_terminal_report() && link.is_local());
            assert!(link.opens_on_click());
            assert!(!link.opens_outside());
        }
        Ok(())
    }

    #[test]
    fn collie_and_rune_rex_report_links_open_the_same_report() -> Result<()> {
        let target = Target {
            session: "session:scheme".into(),
            block: "block:scheme".into(),
        };
        let id = "c".repeat(48);
        let payload =
            format!("collie://report/{id}\r\nrune-rex://report/{id}\r\nnotcollie://report/{id}");
        let frame = TerminalScreen::from_vt(&target, 120, 4, payload.as_bytes())?;
        for row in 0..2 {
            assert_eq!(
                frame.rows[row].web_link_at(3).unwrap().report_id(),
                Some(id.as_str())
            );
        }
        assert!(frame.rows[2].web_link_at(6).is_none());
        Ok(())
    }

    #[test]
    fn logical_contents_preserves_spaces_at_soft_wraps_and_newlines_at_hard_breaks() -> Result<()> {
        let target = Target {
            session: "session:wrap".into(),
            block: "block:wrap".into(),
        };
        let frame = TerminalScreen::from_vt(&target, 5, 4, b"abc  def\r\nxyz")?;
        assert!(frame.rows[0].wraps);
        assert!(!frame.rows[1].wraps);
        assert!(frame.logical_contents().starts_with("abc  def\nxyz\n"));
        assert!(frame.contents().starts_with("abc\ndef\nxyz\n"));
        Ok(())
    }

    #[test]
    fn the_last_screen_link_preserves_wraps_and_visual_order() -> Result<()> {
        let target = Target {
            session: "session:screen-link".into(),
            block: "block:screen-link".into(),
        };
        let wrapped = "https://example.test/some/long/page?where=terminal";
        let frame = TerminalScreen::from_vt(&target, 24, 6, wrapped.as_bytes())?;
        assert!(frame.rows[0].wraps);
        assert_eq!(frame.last_screen_link().unwrap().url, wrapped);

        let latest = "https://example.test/last";
        let line = format!("https://example.test/first \x1b]8;;{latest}\x1b\\latest\x1b]8;;\x1b\\");
        let frame = TerminalScreen::from_vt(&target, 80, 2, line.as_bytes())?;
        assert_eq!(frame.last_screen_link().unwrap().url, latest);
        Ok(())
    }

    #[test]
    fn a_page_path_becomes_the_file_link_that_names_it() {
        let path = std::path::Path::new("/Users/example/Documents/overviews/a page #2?.html");
        let link = WebLink::file(path).expect("an absolute path is a file link");
        assert_eq!(
            link.url,
            "file:///Users/example/Documents/overviews/a%20page%20%232%3F.html"
        );
        assert_eq!(link.file_path().as_deref(), Some(path));
        assert_eq!(link.authority, "a page #2?.html");
        assert!(WebLink::file(std::path::Path::new("relative.html")).is_none());
    }

    #[test]
    fn terminal_artifacts_accept_absolute_paths_only() -> Result<()> {
        let target = Target {
            session: "s".into(),
            block: "b".into(),
        };
        let frame = TerminalScreen::from_vt(
            &target,
            100,
            3,
            b"Output (/tmp/example.png). See src/log.txt or //server/share.txt and /usr/bin/run",
        )?;
        let link = frame.last_screen_link().unwrap();
        assert_eq!(link.url, "file:///tmp/example.png");
        Ok(())
    }

    #[test]
    fn a_file_link_in_an_agent_reply_is_a_local_link() -> Result<()> {
        let target = Target {
            session: "session:file-link".into(),
            block: "block:file-link".into(),
        };
        let path = "file:///Users/example/Documents/overviews/flow.html";
        let line = format!("     main commits. Diagram: {path}.\r\nsrc/file:///not-a-link");
        let frame = TerminalScreen::from_vt(&target, 100, 3, line.as_bytes())?;
        let column = line.find("file:").unwrap() as u16 + 2;
        let link = frame.rows[0].web_link_at(column).unwrap();
        assert_eq!(link.url, path);
        assert!(link.is_local() && frame.rows[0].cells[usize::from(column)].underline);
        assert_eq!(frame.last_screen_link().unwrap().url, path);
        Ok(())
    }

    #[test]
    fn opening_a_wrapped_report_link_keeps_its_complete_page_path() -> Result<()> {
        let target = Target {
            session: "session:report-page".into(),
            block: "block:report-page".into(),
        };
        let id = "b".repeat(48);
        let root = format!("collie://report/{id}");
        let page = format!("{root}/appendix/route%20notes.html#parser-%C3%A9");
        // The ID fits the first row exactly, making it look like a root report link.
        let frame = TerminalScreen::from_vt(&target, root.len() as u16, 4, page.as_bytes())?;
        for (column, row) in [(2, 0), (8, 1)] {
            let link = frame
                .web_link_at(column, row)
                .expect("Report page under the pointer");
            assert_eq!(link.url, page);
            assert_eq!(link.report_id(), Some(id.as_str()));
            assert_eq!(link.report().unwrap().section, Some("parser-%C3%A9"));
        }
        assert_eq!(frame.last_screen_link().unwrap().url, page);
        Ok(())
    }

    #[test]
    fn hit_testing_follows_soft_wraps_for_printed_urls() -> Result<()> {
        let target = Target {
            session: "session:wrap".into(),
            block: "block:wrap".into(),
        };
        let id = "b".repeat(48);
        let report = format!("rune-rex://report/{id}");
        let address = "http://localhost:8080/project/overview?q=hello";
        let payload = format!(
            "Open: {report}\r\n{address}\r\nrune-rex://report/bbbbb\r\n{}",
            "b".repeat(43)
        );
        let frame = TerminalScreen::from_vt(&target, 24, 10, payload.as_bytes())?;
        assert!(frame.rows[0].wraps && frame.rows[1].wraps);
        for (column, row) in [(6, 0), (11, 1), (20, 2)] {
            let link = frame.web_link_at(column, row).unwrap();
            assert_eq!(link.report_id(), Some(id.as_str()));
        }
        assert!(frame.web_link_at(1, 0).is_none());
        assert_eq!(frame.web_link_at(9, 4).unwrap().url, address);
        assert!(frame.web_link_at(8, 5).is_none());
        let boundary = "https://example.test/a12";
        assert_eq!(boundary.len(), 24);
        let output = format!("{boundary} next");
        let frame = TerminalScreen::from_vt(&target, 24, 4, output.as_bytes())?;
        assert!(frame.rows[0].wraps);
        assert_eq!(
            frame.web_link_at(3, 0).map(|link| link.url.clone()),
            Some(boundary.to_owned()),
            "A complete URL followed by a delimiter on the next row should stay clickable"
        );
        assert!(frame.web_link_at(1, 1).is_none());
        let address = "https://repo.test/?next=https://fixture.test/a";
        let frame = TerminalScreen::from_vt(&target, 24, 4, address.as_bytes())?;
        assert_eq!(frame.web_link_at(2, 1).unwrap().url, address);
        Ok(())
    }

    #[test]
    fn preserves_colors_already_configured_in_a_restored_terminal() -> Result<()> {
        let color = RgbColor {
            r: 18,
            g: 20,
            b: 32,
        };
        let foreground = RgbColor {
            r: 230,
            g: 212,
            b: 211,
        };
        let mut terminal = Terminal::new(TerminalOptions::default())?;
        terminal.set_default_bg_color(Some(color))?;
        terminal.set_default_fg_color(Some(foreground))?;
        let screen = TerminalScreen::new(terminal, 0)?;
        assert_eq!(screen.terminal.bg_color()?, Some(color));
        assert_eq!(screen.terminal.fg_color()?, Some(foreground));
        Ok(())
    }

    #[test]
    fn terminal_cells_keep_wide_and_multi_codepoint_graphemes_intact() -> Result<()> {
        let target = Target {
            session: "session:graphemes".into(),
            block: "block:graphemes".into(),
        };
        let long = format!("e{}", "\u{301}".repeat(18));
        let line = format!("日 {long} ok");
        let frame = TerminalScreen::from_vt(&target, 24, 4, line.as_bytes())?;
        let row = &frame.rows[0];
        assert_eq!(row.cells[0].text.as_str(), "日");
        assert_eq!(row.cells[1].width, 0);
        assert_eq!(row.cells[3].text.as_str(), long);
        assert!(frame.contents().contains(&line));
        Ok(())
    }

    #[test]
    fn terminal_cells_apply_default_palette_inverse_and_erased_backgrounds() -> Result<()> {
        let target = Target {
            session: "session:color-fixture".into(),
            block: "block:color-fixture".into(),
        };
        let contents = concat!(
            "\x1b]10;rgb:10/20/30\x07\x1b]11;rgb:40/50/60\x07\x1b]4;1;rgb:aa/bb/cc\x07",
            "A\x1b[31;48;2;1;2;3;3;7mB\x1b[0m",
            "\x1b[2;1H\x1b[48;2;12;13;14m\x1b[2K"
        );
        let frame = TerminalScreen::from_vt(&target, 12, 4, contents.as_bytes())?;
        let rgb = |r, g, b| RgbColor { r, g, b };
        let plain = &frame.rows[0].cells[0];
        assert_eq!(
            (plain.foreground, plain.background),
            (rgb(16, 32, 48), rgb(64, 80, 96))
        );
        let inverse = &frame.rows[0].cells[1];
        assert_eq!(
            (inverse.foreground, inverse.background),
            (rgb(1, 2, 3), rgb(170, 187, 204))
        );
        assert!(inverse.italic);
        assert!(!frame.themed_background);
        assert_eq!(plain.foreground_role, ColorRole::Explicit);
        assert_eq!(plain.background_role, ColorRole::Explicit);
        let erased = &frame.rows[1].cells[0];
        assert!(erased.text.is_empty());
        assert_eq!(erased.background, rgb(12, 13, 14));
        Ok(())
    }

    #[test]
    fn an_edit_reuses_other_rows_and_a_palette_change_recolors_them() -> Result<()> {
        let target = Target {
            session: "session:cache".into(),
            block: "block:cache".into(),
        };
        let terminal = Terminal::new(TerminalOptions {
            cols: 16,
            rows: 4,
            ..TerminalOptions::default()
        })?;
        let mut screen = TerminalScreen::new(terminal, 0)?;
        screen.feed(b"\x1b[31mFirst\x1b[0m\r\nSecond\r\nThird")?;
        let before = screen.frame(&target)?;
        screen.feed(b"\x1b[2;1HChanged")?;
        let edited = screen.frame(&target)?;
        assert!(edited.contents().contains("Changed"));
        assert!(Arc::ptr_eq(&before.rows[0], &edited.rows[0]));
        assert!(!Arc::ptr_eq(&before.rows[1], &edited.rows[1]));
        assert!(Arc::ptr_eq(&before.rows[2], &edited.rows[2]));

        screen.feed(b"\x1b]4;1;rgb:40/e0/80\x07")?;
        let recolored = screen.frame(&target)?;
        assert_eq!(
            recolored.rows[0].cells[0].foreground,
            RgbColor {
                r: 0x40,
                g: 0xe0,
                b: 0x80
            }
        );
        assert_eq!(edited.rows[0].cells[0].foreground_role, ColorRole::Ansi(1));
        assert_eq!(recolored.rows[0].cells[0].foreground_role, ColorRole::Explicit);
        assert!(!Arc::ptr_eq(&edited.rows[0], &recolored.rows[0]));
        let still = screen.frame(&target)?;
        assert!(Arc::ptr_eq(&recolored.rows, &still.rows));
        Ok(())
    }

    #[test]
    fn scrolling_keeps_the_unchanged_rows_and_their_links() -> Result<()> {
        let target = Target {
            session: "session:scroll-cache".into(),
            block: "block:scroll-cache".into(),
        };
        let terminal = Terminal::new(TerminalOptions {
            cols: 36,
            rows: 6,
            ..TerminalOptions::default()
        })?;
        let mut screen = TerminalScreen::new(terminal, 0)?;
        for index in 0..24 {
            if index > 0 {
                screen.feed(b"\r\n")?;
            }
            screen.feed(
                format!("\x1b]8;;https://fixture.test/{index}\x1b\\Row {index:02}\x1b]8;;\x1b\\")
                    .as_bytes(),
            )?;
        }
        let live = screen.frame(&target)?;
        screen.scroll(-1);
        let history = screen.frame(&target)?;
        for (before, after) in live.rows.iter().zip(history.rows.iter().skip(1)) {
            assert_eq!(before, after);
            assert!(
                Arc::ptr_eq(before, after),
                "Scroll recreated an unchanged row"
            );
        }
        assert_eq!(
            history.web_link_at(2, 0).map(|link| link.url.clone()),
            Some("https://fixture.test/17".into())
        );

        screen.scroll_to_bottom();
        let live = screen.frame(&target)?;
        screen.feed(b"\r\nNext visible row")?;
        let advanced = screen.frame(&target)?;
        for (before, after) in live.rows.iter().skip(1).zip(advanced.rows.iter()) {
            assert_eq!(before, after);
            assert!(
                Arc::ptr_eq(before, after),
                "Live output recreated an unchanged row"
            );
        }
        assert!(advanced.contents().contains("Next visible row"));

        screen.feed(b"\x1b[3;1H\x1b]8;;https://fixture.test/edited\x1b\\Edited\x1b]8;;\x1b\\")?;
        screen.scroll(-1);
        let edited = screen.frame(&target)?;
        assert!(edited.contents().contains("Edited"));
        assert_eq!(
            edited.web_link_at(2, 3).map(|link| link.url.clone()),
            Some("https://fixture.test/edited".into())
        );
        assert!(!Arc::ptr_eq(&advanced.rows[2], &edited.rows[3]));
        Ok(())
    }

    #[test]
    fn held_drag_extends_into_history_and_stops_at_the_boundary_or_release() -> Result<()> {
        let target = Target { session: "test".into(), block: "test".into() };
        let mut screen = TerminalScreen::new(Terminal::new(TerminalOptions {
            cols: 30, rows: 3, ..TerminalOptions::default()
        })?, 0)?;
        screen.feed(b"one\r\ntwo\r\nthree\r\nfour")?;
        let mut pointer = SelectionPointer {
            x: 29., y: 32., cell_width: 10., cell_height: 20.,
            at: std::time::Instant::now(), rectangle: false, clicks: 1,
        };
        let frame = screen.frame(&target)?;
        screen.select(SelectionEvent::Press(pointer.clone()))?;
        assert!(!screen.extend_drag(&pointer, &frame));
        pointer.x = 0.;
        pointer.y = 0.;
        screen.select(SelectionEvent::Drag(pointer.clone()))?;
        assert!(screen.extend_drag(&pointer, &frame));
        let older = screen.frame(&target)?;
        assert!(screen.copy_selection()?.unwrap().contains("one"));
        assert!(!screen.extend_drag(&pointer, &older));
        screen.select(SelectionEvent::Release)?;
        pointer.y = 60.;
        assert!(!screen.extend_drag(&pointer, &older));
        Ok(())
    }

    #[test]
    fn following_live_reports_only_a_viewport_or_selection_change() -> Result<()> {
        let target = Target {
            session: "session:follow-live".into(),
            block: "block:follow-live".into(),
        };
        let terminal = Terminal::new(TerminalOptions {
            cols: 30,
            rows: 4,
            ..TerminalOptions::default()
        })?;
        let mut screen = TerminalScreen::new(terminal, 0)?;
        screen.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive")?;
        assert!(!screen.follow_live()?);
        screen.scroll(-1);
        assert!(screen.frame(&target)?.reading_history);
        assert!(screen.follow_live()?);
        let live = screen.frame(&target)?;
        assert!(!live.reading_history);
        assert!(!screen.follow_live()?);
        assert!(Arc::ptr_eq(&live.rows, &screen.frame(&target)?.rows));

        let pointer = |x| SelectionPointer {
            x,
            y: 5.0,
            cell_width: 10.0,
            cell_height: 20.0,
            at: std::time::Instant::now(),
            rectangle: false,
            clicks: 1,
        };
        screen.select(SelectionEvent::Press(pointer(2.0)))?;
        screen.select(SelectionEvent::Drag(pointer(27.0)))?;
        assert!(screen.copy_selection()?.is_some());
        assert!(screen.follow_live()?);
        assert!(screen.copy_selection()?.is_none());
        assert!(!screen.follow_live()?);
        Ok(())
    }
}
