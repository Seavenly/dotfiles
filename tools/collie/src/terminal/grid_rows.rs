use std::ops::RangeInclusive;
use std::{cell::RefCell, rc::Rc, sync::Arc};

use collie::terminal_screen::{FrameCursor, FrameRow, ScrollBuffer, TerminalFrame, ViewportMatch};
use ghostty_vt::render::CursorVisualStyle;
use rune::{Color, GridRow, Span, TextStyle};

use super::{color, style, terminal_color};

#[derive(Default)]
pub(super) struct RowCache(RefCell<CachedRows>);

#[derive(Default)]
struct CachedRows {
    size: u8,
    top: usize,
    rows: Vec<ShapedRow>,
    scroll_buffer: Vec<(Arc<FrameRow>, Rc<GridRow>)>,
}

struct ShapedRow {
    source: Arc<FrameRow>,
    cursor: Option<FrameCursor>,
    found: Option<RangeInclusive<u16>>,
    drawn: Rc<GridRow>,
}

impl ShapedRow {
    fn matches(
        &self,
        source: &Arc<FrameRow>,
        cursor: Option<FrameCursor>,
        found: &Option<RangeInclusive<u16>>,
    ) -> bool {
        Arc::ptr_eq(&self.source, source) && self.cursor == cursor && &self.found == found
    }
}

impl RowCache {
    pub(super) fn scroll_buffer(
        &self, buffer: &ScrollBuffer, size: u8,
    ) -> (Vec<Rc<GridRow>>, Vec<Rc<GridRow>>) {
        let mut cached = self.0.borrow_mut();
        let prior = std::mem::take(&mut cached.scroll_buffer);
        let mut shape_rows = |source: &[Arc<FrameRow>]| {
            source.iter().map(|row| {
                let drawn = prior.iter()
                    .find(|(prior, _)| Arc::ptr_eq(prior, row))
                    .map(|(_, drawn)| drawn.clone())
                    .unwrap_or_else(|| Rc::new(shape(row, None, None, style(size))));
                cached.scroll_buffer.push((row.clone(), drawn.clone()));
                drawn
            }).collect()
        };
        (shape_rows(&buffer.before), shape_rows(&buffer.after))
    }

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
            cached.scroll_buffer.clear();
            cached.size = size;
        }
        let top = frame.scrollback.map_or(0, |history| history.top);
        let prior_top = std::mem::replace(&mut cached.top, top);
        let distance = top.abs_diff(prior_top);
        let shifted = (distance > 0 && distance < cached.rows.len())
            .then(|| std::mem::take(&mut cached.rows));
        if shifted.is_some() {
            cached.rows.reserve(frame.rows.len());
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
                && old.matches(row, cursor, &found)
            {
                result.push(old.drawn.clone());
                continue;
            }
            let drawn = shifted
                .as_ref()
                .and_then(|prior| prior.get(top.checked_add(index)?.checked_sub(prior_top)?))
                .filter(|old| old.matches(row, cursor, &found))
                .map(|old| old.drawn.clone())
                .unwrap_or_else(|| Rc::new(shape(row, cursor, found.as_ref(), style)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use collie::{
        backend::Target,
        terminal_screen::{Scrollback, TerminalScreen},
    };

    #[test]
    fn scrolling_reuses_shaped_rows_except_where_the_cursor_changed() -> anyhow::Result<()> {
        let target = Target {
            session: "session:grid-scroll".into(),
            block: "block:grid-scroll".into(),
        };
        let mut first = TerminalScreen::from_vt(
            &target,
            12,
            4,
            b"One\r\nTwo\r\nThree\r\nFour\x1b[2;1H\x1b[2 q",
        )?;
        first.scrollback = Some(Scrollback {
            rows: 5,
            top: 0,
            visible: 4,
        });
        let mut second = first.clone();
        let extra = TerminalScreen::from_vt(&target, 12, 4, b"Five")?;
        second.rows = first
            .rows
            .iter()
            .skip(1)
            .chain(&extra.rows[..1])
            .cloned()
            .collect();
        second.scrollback.as_mut().unwrap().top = 1;
        second.cursor = None;
        let cache = RowCache::default();
        let before = cache.rows(&first, first.cursor, None, 14);
        let after = cache.rows(&second, None, None, 14);
        assert!(!Rc::ptr_eq(&before[1], &after[0]));
        assert!(Rc::ptr_eq(&before[2], &after[1]));
        assert!(Rc::ptr_eq(&before[3], &after[2]));
        let back = cache.rows(&first, first.cursor, None, 14);
        assert!(Rc::ptr_eq(&after[1], &back[2]));
        assert!(Rc::ptr_eq(&after[2], &back[3]));
        Ok(())
    }
}
