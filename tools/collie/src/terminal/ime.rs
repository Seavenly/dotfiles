use rune::{El, Ime, Span, Tx, el, text};

use super::{
    CellSize, ReviewTerminal, TerminalVisit, follow_clipboard, input_target, paste_event,
    routes::{ReviewVisit, RoutedTerminal},
};
use crate::{State, command_ui, theme, ui::color};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    Command,
    Review(ReviewTerminal),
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

fn focus(s: &State, tx: &Tx) -> Option<Surface> {
    if s.window_focused == Some(false) {
        return None;
    }
    if s.review.open {
        if s.review_overlay_open(tx) {
            return None;
        }
        if s.focused_review_agent(tx).is_some() {
            return Some(Surface::Review(ReviewTerminal::Agent));
        }
        return (tx.focused() == Some(crate::review_ui::TUICR_INPUT)
            && s.review_tuicr_visit().is_some())
        .then_some(Surface::Review(ReviewTerminal::Tuicr));
    }
    if tx.focused() == Some("terminal")
        && command_ui::showing_shell_workspace(s)
        && super::can_input(s)
        && s.snapshot.frame.is_some()
    {
        return Some(Surface::Command);
    }
    None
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
    let focused = focus(s, tx);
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
            if !text.is_empty() && visit.input(s, paste_event(text).into()) {
                follow_clipboard(s, tx, visit.preview());
            }
            true
        }
        Ime::Disabled => s.terminal_ime.marked.take().is_some(),
        Ime::Enabled | Ime::Select(_) => false,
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
