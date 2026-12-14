use collie::{
    backend::Target,
    terminal_screen::{SearchUpdate, ViewportMatch},
    worker::{Connection, SearchAction, Snapshot},
};
use rune::{El, Key, KeyEvent, TextEdit, Tx, el, row, text};
use std::collections::VecDeque;

use super::{
    CellSize, ReviewTerminal, TerminalVisit,
    routes::{ReviewVisit, RoutedTerminal},
};

use crate::{
    State, theme,
    ui::{chrome_button, color, font},
};

const INPUT: &str = "terminal-search-input";
const NEWER: &str = "terminal-search-newer";
const OLDER: &str = "terminal-search-older";
const DONE: &str = "terminal-search-close";
const MAX_REMEMBERED_QUERIES: usize = 32;
const MAX_REMEMBERED_BYTES: usize = 4096;
pub(crate) const COMMAND_BAR_HEIGHT: f32 = 28.0;
const MATCH_ANCHOR: &str = "terminal-search-match";

#[derive(Default)]
pub(crate) struct Bar {
    edit: Option<Editor>,
    revision: u64,
    recent: VecDeque<(Target, String)>,
}

impl Bar {
    fn remember_editor(&mut self) -> Option<RoutedTerminal> {
        let Editor {
            target, mut query, ..
        } = self.edit.take()?;
        if let Some(index) = self
            .recent
            .iter()
            .position(|(saved, _)| saved == target.target())
        {
            self.recent.remove(index);
        }
        if !query.text.is_empty() && query.text.len() <= MAX_REMEMBERED_BYTES {
            self.recent
                .push_front((target.target().clone(), std::mem::take(&mut query.text)));
            self.recent.truncate(MAX_REMEMBERED_QUERIES);
        }
        Some(target)
    }

    fn last_query(&self, target: &Target) -> &str {
        self.recent
            .iter()
            .find(|(saved, _)| saved == target)
            .map_or("", |(_, text)| text.as_str())
    }
}

struct Editor {
    target: RoutedTerminal,
    query: TextEdit,
    sent: String,
}

fn focused_target<'a>(s: &'a State, key: &str) -> Option<&'a RoutedTerminal> {
    s.terminal_search
        .edit
        .as_ref()
        .filter(|edit| matches!(key, INPUT | NEWER | OLDER | DONE) && edit.target.current(s))
        .map(|edit| &edit.target)
}

pub(crate) fn in_command(s: &State) -> bool {
    s.terminal_search
        .edit
        .as_ref()
        .is_some_and(|edit| edit.target.preview().is_none())
}

pub(crate) fn focus_origin<'a>(s: &'a State, key: &str) -> Option<&'a str> {
    focused_target(s, key).map(RoutedTerminal::focus)
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if let Some(target) = super::input_target(s) {
        let visit = TerminalVisit::capture(s, target);
        open_target(s, tx, RoutedTerminal::Main(visit));
    }
}

pub(crate) fn open_review(s: &mut State, tx: &mut Tx) -> bool {
    let preview = if let Some(target) = tx.focused().and_then(|key| focused_target(s, key)) {
        target.preview()
    } else if s.focused_review_agent(tx).is_some() {
        Some(ReviewTerminal::Agent)
    } else if tx.focused() == Some(crate::review_ui::TUICR_INPUT) {
        Some(ReviewTerminal::Tuicr)
    } else {
        None
    };
    let Some(visit) = preview.and_then(|pane| ReviewVisit::capture(s, pane)) else {
        return false;
    };
    open_target(s, tx, RoutedTerminal::Review(visit));
    true
}

pub(super) fn open_target(s: &mut State, tx: &mut Tx, target: RoutedTerminal) {
    s.record_terminal_interaction();
    s.hide_report();
    if target.preview().is_none() {
        s.follow_terminal_cursor = false;
    }
    if let Some(editor) = &mut s.terminal_search.edit
        && editor.target == target
    {
        editor.query.set_selection(0, editor.query.text.len());
    } else {
        retire(s);
        let mut query = TextEdit::new(s.terminal_search.last_query(target.target()));
        query.set_selection(0, query.text.len());
        s.terminal_search.edit = Some(Editor {
            target,
            query,
            sent: String::new(),
        });
    }
    tx.focus(INPUT, false);
}

pub(crate) fn reset(s: &mut State) {
    s.terminal_search.remember_editor();
}

fn retire(s: &mut State) -> Option<RoutedTerminal> {
    let target = s.terminal_search.remember_editor()?;
    if target.epoch() == s.snapshot.connection_epoch
        && matches!(s.snapshot.connection, Connection::Online(_))
    {
        s.send(target.search(SearchAction::Close));
    }
    Some(target)
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(target) = retire(s) {
        s.record_terminal_interaction();
        tx.focus(target.focus(), false);
        super::cursor::restart(s, tx);
    }
}

pub(crate) fn poll(s: &mut State) -> bool {
    let Some(edit) = &s.terminal_search.edit else {
        return false;
    };
    if !edit.target.current(s) {
        retire(s);
        return true;
    }
    if edit.query.text == edit.sent {
        return false;
    }
    let next = edit.query.text.clone();
    let revision = s.terminal_search.revision.wrapping_add(1);
    if !s.send(edit.target.search(SearchAction::Query {
        revision,
        text: next.clone(),
    })) {
        return false;
    }
    s.record_terminal_interaction();
    s.terminal_search.revision = revision;
    s.terminal_search
        .edit
        .as_mut()
        .expect("terminal search is open")
        .sent = next;
    true
}

fn navigate(s: &mut State, delta: isize, tx: &mut Tx) {
    poll(s);
    if let Some(edit) = &s.terminal_search.edit
        && !edit.sent.is_empty()
    {
        let only_match = update(s, edit)
            .and_then(|update| update.result.as_ref().ok())
            .is_some_and(|result| !result.pending && result.count == 1);
        if edit.target.preview().is_none() {
            s.follow_terminal_cursor = false;
        }
        if s.send(edit.target.search(SearchAction::Move(delta))) {
            s.record_terminal_interaction();
            // Rex can return the same search state when navigation wraps to
            // the only match. Still reveal it after a deliberate key or click.
            if only_match {
                reveal(s, tx);
            }
        }
    }
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape if event.mods == Default::default() => close(s, tx),
        Key::Enter if !event.mods.cmd && !event.mods.alt && !event.mods.ctrl => {
            navigate(s, if event.mods.shift { -1 } else { 1 }, tx);
        }
        _ => return false,
    }
    true
}

fn update<'a>(s: &'a State, edit: &Editor) -> Option<&'a SearchUpdate> {
    if edit.query.text != edit.sent || edit.sent.is_empty() {
        return None;
    }
    edit.target
        .frame(s)?
        .search
        .as_ref()
        .filter(|update| update.revision == s.terminal_search.revision)
}

fn highlight_in(s: &State, preview: Option<ReviewTerminal>) -> Option<ViewportMatch> {
    let edit = s
        .terminal_search
        .edit
        .as_ref()
        .filter(|edit| edit.target.preview() == preview)?;
    update(s, edit)?.result.as_ref().ok()?.highlight
}

pub(super) fn highlight(s: &State) -> Option<ViewportMatch> {
    highlight_in(s, None)
}

pub(super) fn preview_highlight(s: &State, terminal: ReviewTerminal) -> Option<ViewportMatch> {
    highlight_in(s, Some(terminal))
}

pub(super) fn anchor(
    found: ViewportMatch,
    cells: CellSize,
    columns: u16,
    visible_columns: u16,
) -> El {
    let (x, y) = found.start;
    let span = found.columns(y, columns).map_or(1.0, |range| {
        f32::from(range.end().saturating_sub(*range.start())) + 1.0
    });
    // Reveal as much of the match's first row as fits, beginning at its start.
    el().key(MATCH_ANCHOR)
        .absolute(f32::from(x) * cells.width, f32::from(y) * cells.height)
        .size(
            span.min(f32::from(visible_columns.max(1))) * cells.width,
            cells.height,
        )
}

pub(crate) fn result_changed(s: &State, next: &Snapshot) -> bool {
    let Some(edit) = &s.terminal_search.edit else {
        return false;
    };
    let result = |snapshot| edit.target.frame_in(snapshot)?.search.as_ref();
    result(next).is_some_and(|new| Some(new) != result(&s.snapshot))
}

pub(crate) fn reveal(s: &State, tx: &mut Tx) {
    let Some(edit) = &s.terminal_search.edit else {
        return;
    };
    if highlight_in(s, edit.target.preview()).is_none() {
        return;
    }
    if let Some(terminal) = edit.target.preview() {
        let viewport = format!("{}-viewport", super::review_grid_key(terminal));
        tx.scroll_into_view_in(viewport, MATCH_ANCHOR);
    } else if let Some(frame) = &s.snapshot.frame
        && (frame.columns > s.terminal_size.0 || frame.height() > s.terminal_size.1)
    {
        tx.scroll_into_view_in("terminal-viewport", MATCH_ANCHOR);
    }
}

/// Touch layouts put Find in the input deck. The desktop keeps its
/// reserved footer, so opening Find does not resize a remote PTY.
pub(crate) fn bar(
    s: &State,
    preview: Option<ReviewTerminal>,
    touch_height: Option<f32>,
) -> Option<El> {
    let touch = touch_height.is_some();
    let edit = s
        .terminal_search
        .edit
        .as_ref()
        .filter(|edit| edit.target.preview() == preview)?;
    let result = update(s, edit).map(|update| update.result.as_ref());
    // Keep a complete accessible description even where only the
    // counter fits between the phone field and the navigation buttons.
    let (status, counter): (String, String) = match result {
        _ if edit.query.text.is_empty() => (String::new(), String::new()),
        Some(Err(_)) => ("Search unavailable".into(), "Error".into()),
        Some(Ok(found)) if !found.pending => match found.index {
            Some(index) => (
                format!("{} of {}", index + 1, found.count),
                format!("{}/{}", index + 1, found.count),
            ),
            None if found.count == 0 => ("No matches".into(), "0".into()),
            None => (format!("{} matches", found.count), found.count.to_string()),
        },
        _ => ("Searching…".into(), "…".into()),
    };
    let caption = if touch { counter } else { status.clone() };
    let search = crate::ui::controls::search_input(
        &edit.query,
        INPUT,
        "Find in terminal output",
        edit.target.focus(),
        if touch {
            "Find…"
        } else {
            "Find in terminal output…"
        },
    )
    .align_y(rune::Align::Center)
    .px(7.0)
    .h(crate::ui::controls::target_size(touch, 26.0))
    .on_edit(|s: &mut State| {
        &mut s
            .terminal_search
            .edit
            .as_mut()
            .expect("terminal search is open")
            .query
    })
    .on_input_key(input_key);
    let search = if touch {
        search
            .font(crate::ui::type_scale::body())
            .min_w(44.0)
            .radius(5.0)
            .fill(color(theme::FIELD))
            .border(1.0, color(theme::BORDER))
            .focus_ring(1.0, -1.0, color(theme::LINK))
    } else {
        search.font(font(12.0, 500.0))
    };
    let action = |button: El| {
        if touch {
            button
                .size(44.0, 44.0)
                .px(2.0)
                .preserve_focus_on_press(true)
        } else {
            button.h(25.0).px(8.0)
        }
    };
    let arrow = |key, title, name, direction| {
        action(
            chrome_button(key, title, false, move |s, tx| {
                navigate(s, direction, tx);
                tx.focus(INPUT, false);
            })
            .press_on_return()
            .label(name),
        )
    };
    Some(
        row()
            .key("terminal-search")
            .w_full()
            .h(touch_height.unwrap_or(if preview.is_some() {
                33.0
            } else {
                COMMAND_BAR_HEIGHT
            }))
            .items_center()
            .gap(if touch { 3.0 } else { 6.0 })
            .px(if touch { 5.0 } else { 8.0 })
            .fill(color(theme::PANEL))
            .on_key(|s, event, tx| {
                if event.key == Key::Escape && event.mods == Default::default() {
                    close(s, tx);
                    true
                } else {
                    false
                }
            })
            .child(search)
            .child(
                text(caption)
                    .key("terminal-search-status")
                    .pl(if touch { 3.0 } else { 0.0 })
                    .role("status")
                    .label(&status)
                    .help_when_truncated(&status)
                    .shrink()
                    .min_w(0.0)
                    .font(font(11.0, 500.0))
                    .color(color(theme::MUTED))
                    .truncate(),
            )
            .child(arrow(OLDER, "↑", "Older match", 1))
            .child(arrow(NEWER, "↓", "Newer match", -1))
            .child(action(
                chrome_button(DONE, "Done", false, close)
                    .press_on_return()
                    .shortcut_hint("Escape"),
            )),
    )
}
