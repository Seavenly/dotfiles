//! The folded draft sheet's scrollable terminal key row.
use rune::{Color, El, Key, KeyEvent, Mods, Tx, col, row};

use super::{TerminalKeys, button, chrome_button, color};
use crate::{State, command_ui::CommandView, theme};

const ROW_HEIGHT: f32 = 44.0;
const EDIT_HEIGHT: f32 = ROW_HEIGHT;
const SCROLL: &str = "compact-keys-scroll";

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Editing {
    Off,
    Active {
        selected: Option<&'static str>,
        before_reset: Option<Vec<String>>,
    },
}

struct TerminalKey {
    id: &'static str,
    label: &'static str,
    key: Key,
    shift: bool,
    ctrl: bool,
}

const fn key(id: &'static str, label: &'static str, key: Key) -> TerminalKey {
    TerminalKey { id, label, key, shift: false, ctrl: false }
}

const fn shifted(id: &'static str, label: &'static str, event: Key) -> TerminalKey {
    TerminalKey { id, label, key: event, shift: true, ctrl: false }
}

const fn control(id: &'static str, label: &'static str, letter: char) -> TerminalKey {
    TerminalKey { id, label, key: Key::Command(letter), shift: false, ctrl: true }
}

static KEYS: [TerminalKey; 22] = [
    key("escape", "Esc", Key::Escape),
    key("tab", "Tab", Key::Tab),
    key("left", "←", Key::Left),
    key("up", "↑", Key::Up),
    key("down", "↓", Key::Down),
    key("right", "→", Key::Right),
    control("c", "Ctrl+C", 'c'),
    shifted("shift-tab", "⇧ Tab", Key::Tab),
    shifted("shift-enter", "⇧ ↵", Key::Enter),
    key("enter", "Enter", Key::Enter),
    key("home", "Home", Key::Home),
    key("end", "End", Key::End),
    key("page-up", "PgUp", Key::PageUp),
    key("page-down", "PgDn", Key::PageDown),
    control("a", "Ctrl+A", 'a'),
    control("d", "Ctrl+D", 'd'),
    control("e", "Ctrl+E", 'e'),
    control("l", "Ctrl+L", 'l'),
    control("r", "Ctrl+R", 'r'),
    control("u", "Ctrl+U", 'u'),
    control("w", "Ctrl+W", 'w'),
    control("z", "Ctrl+Z", 'z'),
];

fn order(saved: &[String]) -> Vec<&'static str> {
    // Ignore keys from newer clients and add any defaults missing from saved preferences.
    let mut order = Vec::with_capacity(KEYS.len());
    for id in saved.iter().map(String::as_str).chain(KEYS.iter().map(|key| key.id)) {
        if let Some(key) = KEYS.iter().find(|key| key.id == id)
            && !order.contains(&key.id)
        {
            order.push(key.id);
        }
    }
    order
}

fn spoken_name(key: &TerminalKey) -> &'static str {
    match key.id {
        "escape" => "Escape",
        "left" => "Left arrow",
        "up" => "Up arrow",
        "down" => "Down arrow",
        "right" => "Right arrow",
        "shift-tab" => "Shift+Tab",
        "shift-enter" => "Shift+Enter",
        "page-up" => "Page up",
        "page-down" => "Page down",
        _ => key.label,
    }
}

fn key_name(id: &str) -> String {
    format!("compact-special-key/{id}")
}

fn move_key(s: &mut State, id: &'static str, position: usize, tx: &mut Tx) {
    let mut keys = order(s.command.sheet_key_order());
    if let Some(index) = keys.iter().position(|key| *key == id) {
        keys.remove(index);
        keys.insert(position.min(keys.len()), id);
        s.sheet_key_edit = Editing::Active { selected: Some(id), before_reset: None };
        let new_position = position.min(keys.len() - 1) + 1;
        tx.announce(format!("Moved to position {new_position} of {}", keys.len()), rune::LiveRegion::Polite);
        CommandView::save_sheet_key_order(s, keys.into_iter().map(str::to_owned).collect());
        tx.scroll_into_view_in(SCROLL, key_name(id));
    }
}

fn action(key: &str, label: &str, perform: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    button(key, label, perform)
        .preserve_focus_on_press(true)
        .press_on_return()
        .h(44.0)
        .min_w(44.0)
        .px(8.0)
}

fn finish(s: &mut State, tx: &mut Tx) {
    s.sheet_key_edit = Editing::Off;
    tx.scroll_to_x(SCROLL, 0.0);
    if tx.focused() != Some("compact-terminal-input") {
        tx.focus_when_shown("compact-terminal-keys", tx.focus_visible());
    }
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    if s.sheet_key_edit != Editing::Off {
        finish(s, tx);
        return true;
    }
    if s.compact_terminal_keys != TerminalKeys::Closed {
        s.compact_terminal_keys = TerminalKeys::Closed;
        return true;
    }
    false
}

pub(super) fn bar(s: &State, review: bool, space: f32) -> (El, f32) {
    let editing = s.sheet_key_edit != Editing::Off;
    // With a tall keyboard the usual two rows would cover the draft.
    // Share a row until there is room for both, keeping Done within reach.
    let packed = editing && space < ROW_HEIGHT + EDIT_HEIGHT;
    let height = space.min(ROW_HEIGHT);
    let order = order(s.command.sheet_key_order());
    let selected = match s.sheet_key_edit {
        Editing::Active { selected: Some(id), .. } => order.iter().position(|key| *key == id).map(|index| (id, index)),
        _ => None,
    };
    let buttons = order.iter().filter_map(|id| KEYS.iter().find(|key| key.id == *id)).map(|key| {
        let id = key.id;
        let mut event = KeyEvent::from(key.key.clone());
        event.mods = Mods { shift: key.shift, ctrl: key.ctrl, ..Mods::default() };
        let button = action(&key_name(id), key.label, move |s, tx| {
            if s.sheet_key_edit == Editing::Off {
                crate::terminal::compact_key(s, review, event.clone(), tx);
            } else if let Editing::Active { selected, .. } = &mut s.sheet_key_edit {
                *selected = Some(id);
                tx.scroll_into_view_in(SCROLL, key_name(id));
            }
        });
        let button = button.label(spoken_name(key)).h(height);
        if !editing {
            return button;
        }
        let picked = selected.is_some_and(|(selected, _)| selected == id);
        let button = button.focus_selected(picked).description("Select this key to move it");
        if picked {
            button.fill(color(theme::SELECTED)).border(1.0, color(theme::LINK))
        } else {
            button
        }
    });
    let strip = row()
        .key(SCROLL)
        .role("group")
        .label(if editing { "Choose a key to reorder" } else { "Terminal shortcuts" })
        .scroll_x()
        .scroll_edge_fade(7.0)
        .h(height)
        .gap(4.0)
        .items_center()
        .children(buttons)
        .children((!editing).then(|| action("reorder-sheet-keys", "Reorder keys", |s, tx| {
            s.sheet_key_edit = Editing::Active { selected: None, before_reset: None };
            if tx.focused() != Some("compact-terminal-input") {
                tx.focus_when_shown(key_name("escape"), tx.focus_visible());
            }
        }).h(height)));
    let bar = if packed { row() } else { col() }
        .key("sheet-terminal-keys").w_full().fill(Color::TRANSPARENT);
    if !editing {
        return (bar.h(height).child(strip.w_full()), height);
    }
    let move_button = |key, caption, title, change: fn(usize) -> usize, enabled: bool| {
        action(key, caption, move |s, tx| {
            if let Some((id, index)) = selected {
                move_key(s, id, change(index), tx);
            }
        }).label(title).disabled(!enabled).h(height)
    };
    let mut tools = row().key("sheet-key-order-tools").h(height).gap(4.0).scroll_x();
    if !packed || selected.is_some() {
        tools = tools
            .child(move_button("sheet-key-first", if packed { "First" } else { "Move first" },
                "Move selected key first", |_| 0, selected.is_some_and(|(_, index)| index > 0)))
            .child(move_button("sheet-key-earlier", "←", "Move selected key earlier",
                |i| i.saturating_sub(1), selected.is_some_and(|(_, index)| index > 0)).w(44.0))
            .child(move_button("sheet-key-later", "→", "Move selected key later",
                |i| i + 1, selected.is_some_and(|(_, index)| index + 1 < order.len())).w(44.0));
    }
    let undo = matches!(s.sheet_key_edit, Editing::Active { before_reset: Some(_), .. });
    let (caption, hint) = if undo {
        ("Undo", "Undo terminal key reset")
    } else {
        ("Reset", "Reset terminal key order")
    };
    // Keep keyboard focus and the tap target stable as Reset becomes Undo.
    let tools = tools.child(action("sheet-key-reset", caption, |s, tx| {
        let Editing::Active { selected, before_reset } = &mut s.sheet_key_edit else {
            return;
        };
        *selected = None;
        let (keys, message) = if let Some(previous) = before_reset.take() {
            (previous, "Custom key order restored")
        } else {
            *before_reset = Some(s.command.sheet_key_order().to_vec());
            (Vec::new(), "Key order reset. Undo is available.")
        };
        CommandView::save_sheet_key_order(s, keys);
        tx.announce(message, rune::LiveRegion::Polite);
        tx.scroll_to_x(SCROLL, 0.0);
    }).label(hint).h(height).disabled(!undo && s.command.sheet_key_order().is_empty()));
    let done = chrome_button("sheet-key-done", "Done", false, finish)
        .label("Finish reordering terminal keys")
        .preserve_focus_on_press(true).press_on_return().h(height).min_w(44.0);
    if packed {
        let tools = tools.w(if selected.is_some() { 142.0 } else { 52.0 }).min_w(0.0).shrink();
        let strip = strip.w(0.0).min_w(48.0).grow(1.0);
        (bar.h(height).gap(4.0).child(tools).child(strip).child(done), height)
    } else {
        let tools = row().w_full().h(height).gap(4.0)
            .child(tools.w(0.0).grow(1.0)).child(done);
        (bar.h(height * 2.0).child(tools).child(strip.w_full()), height * 2.0)
    }
}
