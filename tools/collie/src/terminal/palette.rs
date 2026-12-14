use super::{color, terminal_color};
use crate::terminal_screen::{Cell, ColorRole, FrameCursor, TerminalFrame};
use crate::theme;
use ghostty_vt::style::RgbColor;
use rune::Color;

pub(super) fn background(frame: &TerminalFrame) -> Color {
    if frame.themed_background {
        color(theme::PANEL)
    } else {
        terminal_color(frame.background)
    }
}

pub(super) fn cursor(cursor: FrameCursor) -> Color {
    if cursor.themed {
        color(theme::TERMINAL_CURSOR)
    } else {
        terminal_color(cursor.color)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    text: Color,
    panel: Color,
    ansi: [Color; 16],
}

impl Palette {
    pub(super) fn active() -> Self {
        thread_local! {
            static CACHE: std::cell::Cell<Option<(theme::Theme, Palette)>> = const { std::cell::Cell::new(None) };
        }
        let current = theme::active();
        CACHE.with(|cache| {
            if let Some((key, palette)) = cache.get()
                && key == current
            {
                return palette;
            }
            let text = color(theme::TEXT);
            let panel = color(theme::PANEL);
            let ansi = theme::ANSI.map(color);
            let palette = Self { text, panel, ansi };
            cache.set(Some((current, palette)));
            palette
        })
    }

    fn resolve(&self, role: ColorRole, raw: RgbColor) -> Color {
        match role {
            ColorRole::Foreground => self.text,
            ColorRole::Background => self.panel,
            ColorRole::Ansi(i) => self.ansi[usize::from(i)],
            ColorRole::Explicit => terminal_color(raw),
        }
    }

    pub(super) fn cell(&self, cell: &Cell) -> (Color, Color) {
        let mut fg = self.resolve(cell.foreground_role, cell.foreground);
        let bg = self.resolve(cell.background_role, cell.background);
        // Preserve program-defined pairs. A theme change can otherwise leave
        // dark text on dark fills or light agent output on Paper.
        let mixed = match cell.background_role {
            ColorRole::Background => cell.foreground_role != ColorRole::Foreground,
            _ => cell.foreground_role != ColorRole::Explicit,
        };
        if mixed && cell.foreground != cell.background {
            fg = crate::ui::readable_ink(fg, bg, 4.5);
        }
        (fg, bg)
    }
}
