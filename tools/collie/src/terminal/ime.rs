use rune::{El, Ime, Span, Tx, el, text};

use super::{
    CellSize, TerminalVisit, follow_clipboard, input_target, paste_event,
    routes::{ReviewVisit, RoutedTerminal, Surface, focused_surface},
};
use crate::{State, theme, ui::color};

#[cfg(any(target_os = "android", test))]
fn android_commit(text: &str) -> serde_json::Value {
    use rune::{Key, KeyEvent};

    let key = match text {
        "\n" | "\r" | "\r\n" => Key::Enter,
        "\t" => Key::Tab,
        text if text.chars().count() == 1 && !text.starts_with(char::is_control) => {
            Key::Text(text.to_owned())
        }
        _ => return paste_event(text),
    };
    // A soft keyboard's Return and printable keystrokes are terminal keys. Keep longer
    // commits as one paste, including any embedded newlines in the committed text.
    super::key_payload(&KeyEvent::from(key), None, false).unwrap_or_else(|| paste_event(text))
}

#[derive(Default)]
pub(crate) struct Composition {
    focused: Option<Surface>,
    marked: Option<Marked>,
}

struct Marked {
    visit: RoutedTerminal,
    text: String,
    cancelled: bool,
}

fn capture(s: &State, focus: Surface) -> Option<RoutedTerminal> {
    match focus {
        Surface::Command => Some(RoutedTerminal::Main(TerminalVisit::capture(
            s,
            input_target(s)?,
        ))),
        Surface::Review(kind) => Some(RoutedTerminal::Review(ReviewVisit::capture(s, kind)?)),
    }
}

pub(crate) fn poll(s: &mut State, tx: &Tx) -> bool {
    let focused = focused_surface(s, tx);
    let changed = s.terminal_ime.focused != focused;
    s.terminal_ime.focused = focused;
    let cancel = s.terminal_ime.marked.as_ref().is_some_and(|marked| {
        !marked.cancelled
            && (focused.is_none()
                || tx.focused() != Some(marked.visit.focus())
                || !marked.visit.current(s))
    });
    if cancel && let Some(marked) = &mut s.terminal_ime.marked {
        marked.cancelled = true;
        marked.text.clear();
    }
    changed || cancel
}

pub(crate) fn event(s: &mut State, event: &Ime, tx: &mut Tx) -> bool {
    match event {
        Ime::Preedit(text, ..) => {
            let changed = poll(s, tx);
            if let Some(marked) = &mut s.terminal_ime.marked {
                if !marked.cancelled {
                    // Cocoa can clear the visible preedit immediately before
                    // committing. Keep the original visit through that pair.
                    marked.text.clone_from(text);
                }
                true
            } else if !text.is_empty()
                && let Some(visit) = s
                    .terminal_ime
                    .focused
                    .and_then(|focused| capture(s, focused))
            {
                s.terminal_ime.marked = Some(Marked {
                    visit,
                    text: text.clone(),
                    cancelled: false,
                });
                true
            } else {
                changed
            }
        }
        Ime::Commit(text) => {
            let changed = poll(s, tx);
            let marked = s.terminal_ime.marked.take();
            let visit = match marked {
                Some(marked) if marked.cancelled => return true,
                Some(marked) => Some(marked.visit),
                None => s
                    .terminal_ime
                    .focused
                    .and_then(|focused| capture(s, focused)),
            };
            let Some(visit) = visit else { return changed };
            if !text.is_empty() {
                #[cfg(target_os = "android")]
                let input = android_commit(text);
                #[cfg(not(target_os = "android"))]
                let input = paste_event(text);
                if visit.input(s, input.into()) {
                    follow_clipboard(s, tx, visit.preview());
                }
            }
            true
        }
        Ime::Disabled => s.terminal_ime.marked.take().is_some(),
        Ime::Enabled | Ime::Select(_) => false,
    }
}

#[cfg(test)]
#[test]
fn android_ime_uses_keys_for_terminal_actions_and_paste_for_composed_phrases() {
    for newline in ["\n", "\r", "\r\n"] {
        let enter = android_commit(newline);
        assert_eq!(enter["type"], "key");
        assert_eq!(enter["payload"]["key"], "enter");
    }
    let letter = android_commit("i");
    assert_eq!(letter["payload"]["key"], "key_i");
    assert_eq!(letter["payload"]["text"], "i");
    assert_eq!(android_commit("\t")["payload"]["key"], "tab");
    for phrase in ["日本語", "line one\nline two"] {
        let input = android_commit(phrase);
        assert_eq!(input["type"], "paste");
        assert_eq!(input["payload"]["text"], phrase);
    }
}

pub(super) fn cursor(s: &State, surface: Surface, anchor: El) -> El {
    if s.terminal_ime.focused == Some(surface) {
        anchor.ime_cursor().ime_option_as_alt(true)
    } else {
        anchor
    }
}

pub(super) fn marked(s: &State, surface: Surface, size: u8) -> Option<El> {
    let marked = s.terminal_ime.marked.as_ref()?;
    if s.terminal_ime.focused != Some(surface) || marked.text.is_empty() {
        return None;
    }
    Some(
        text(&marked.text)
            .key("terminal-ime-preedit")
            .font(super::style(size))
            .color(color(theme::TEXT))
            .fill(color(theme::SELECTED))
            .spans(vec![
                Span::new(0, marked.text.len()).underline(color(theme::ACCENT)),
            ])
            .truncate(),
    )
}

pub(super) fn hidden_cursor(
    s: &State,
    surface: Surface,
    size: u8,
    cells: CellSize,
    padding: f32,
) -> Option<El> {
    if s.terminal_ime.focused != Some(surface) {
        return None;
    }
    Some(
        el().key("terminal-ime-fallback")
            .pin(Some(padding), None, Some(padding), Some(padding))
            .h(cells.height)
            .child(cursor(
                s,
                surface,
                el().absolute(0.0, 0.0).size(cells.width, cells.height),
            ))
            .children(marked(s, surface, size)),
    )
}
