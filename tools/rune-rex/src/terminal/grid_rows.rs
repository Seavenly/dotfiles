use std::ops::RangeInclusive;
use std::{cell::RefCell, rc::Rc, sync::Arc};

use ghostty_vt::render::CursorVisualStyle;
use rune::{Color, GridRow, Span, TextStyle};
use rune_rex_prototype::terminal_screen::{FrameCursor, FrameRow, TerminalFrame, ViewportMatch};

use super::{color, style, terminal_color};

#[derive(Default)]
pub(super) struct RowCache(RefCell<CachedRows>);

#[derive(Default)]
struct CachedRows {
    size: u8,
    rows: Vec<ShapedRow>,
}

struct ShapedRow {
    source: Arc<FrameRow>,
    cursor: Option<FrameCursor>,
    found: Option<RangeInclusive<u16>>,
    drawn: Rc<GridRow>,
}

impl RowCache {
    pub fn rows(
        &self,
        frame: &TerminalFrame,
        cursor: Option<FrameCursor>,
        highlight: Option<ViewportMatch>,
        size: u8,
    ) -> Vec<Rc<GridRow>> {
        let mut cached = self.0.borrow_mut();
        if cached.size != size {
            cached.rows.clear();
            cached.size = size;
        }
        let cached = &mut cached.rows;
        let style = style(size);
        cached.truncate(frame.rows.len());
        let mut result = Vec::with_capacity(frame.rows.len());
        for (index, row) in frame.rows.iter().enumerate() {
            let cursor =
                cursor.filter(|c| c.style == CursorVisualStyle::Block && usize::from(c.y) == index);
            let found = highlight.and_then(|found| found.columns(index as u16, frame.columns));
            if let Some(old) = cached.get(index)
                && Arc::ptr_eq(&old.source, row)
                && old.cursor == cursor
                && old.found == found
            {
                result.push(old.drawn.clone());
                continue;
            }
            let drawn = Rc::new(shape(row, cursor, found.as_ref(), style));
            result.push(drawn.clone());
            let shaped = ShapedRow {
                source: row.clone(),
                cursor,
                found,
                drawn,
            };
            if index < cached.len() {
                cached[index] = shaped;
            } else {
                cached.push(shaped);
            }
        }
        result
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Ink {
    color: Color,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Ink {
    fn span(self, start: usize, end: usize) -> Span {
        let mut span = Span::new(start, end).color(self.color);
        if self.bold {
            span = span.bold();
        }
        if self.italic {
            span = span.italic();
        }
        if self.underline {
            span = span.underline(self.color);
        }
        span
    }
}

fn shape(
    row: &FrameRow,
    cursor: Option<FrameCursor>,
    found: Option<&RangeInclusive<u16>>,
    style: TextStyle,
) -> GridRow {
    let selection_bg = color("#3b5879");
    let selection_fg = color("#f4f7fc");
    let match_bg = color("#eabd83");
    let match_fg = color("#242132");
    let mut line = String::new();
    let mut ink_runs: Vec<(usize, usize, Ink)> = Vec::new();
    let mut fills: Vec<(u16, u16, Color)> = Vec::new();
    let mut special = Vec::new();
    for (x, cell) in row.cells.iter().enumerate() {
        let x = x as u16;
        let mut foreground = terminal_color(cell.foreground);
        let mut background = terminal_color(cell.background);
        if row
            .selected
            .as_ref()
            .is_some_and(|range| range.contains(&x))
        {
            background = selection_bg;
            foreground = selection_fg;
        } else if found.is_some_and(|range| range.contains(&x)) {
            background = match_bg;
            foreground = match_fg;
        } else if let Some(cursor) =
            cursor.filter(|cursor| (cursor.x..cursor.x + cursor.width).contains(&x))
        {
            foreground = background;
            background = terminal_color(cursor.color);
        }
        if let Some((_, end, color)) = fills.last_mut()
            && *color == background
        {
            *end = x + 1;
        } else {
            fills.push((x, x + 1, background));
        }

        let content = if cell.text.is_empty() {
            " "
        } else {
            &cell.text
        };
        if cell.width == 0 {
            line.push(' ');
        } else if cell.width == 2 || content.chars().count() > 1 {
            line.push(' ');
            special.push((x, u16::from(cell.width), content, foreground));
        } else {
            let start = line.len();
            line.push_str(content);
            let ink = Ink {
                color: foreground,
                bold: cell.bold,
                italic: cell.italic,
                underline: cell.underline,
            };
            if let Some((_, end, style)) = ink_runs.last_mut()
                && *end == start
                && *style == ink
            {
                *end = line.len();
            } else {
                ink_runs.push((start, line.len(), ink));
            }
        }
    }
    let spans = ink_runs
        .into_iter()
        .map(|(start, end, ink)| ink.span(start, end))
        .collect();
    let mut shaped = GridRow::new(line, spans, style).wraps(row.wraps);
    for (start, end, bg) in fills {
        shaped = shaped.fill(start, end, bg);
    }
    for (x, width, content, foreground) in special {
        shaped = shaped.cell(x, width, content, style, foreground);
    }
    shaped
}
