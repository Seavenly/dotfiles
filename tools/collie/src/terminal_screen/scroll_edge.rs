use anyhow::Result;
use ghostty_vt::{
    Terminal,
    render::Colors,
    screen::CellContentTag,
    style::{Style, StyleColor},
    terminal::{Point, PointCoordinate},
};

use super::{FrameRow, cell_width, painted_cell, record_text_links};

pub(super) fn row(
    terminal: &Terminal,
    row: usize,
    columns: u16,
    palette: &Colors,
) -> Result<FrameRow> {
    let y = u32::try_from(row)?;
    let first = terminal.grid_ref(Point::Screen(PointCoordinate { x: 0, y }))?;
    let wraps = first.row()?.is_wrapped()?;
    let mut cells = Vec::with_capacity(usize::from(columns));
    let mut graphemes = vec!['\0'; 16];
    for x in 0..columns {
        let reference = terminal.grid_ref(Point::Screen(PointCoordinate { x, y }))?;
        let raw = reference.cell()?;
        let style = if raw.has_styling()? {
            reference.style()?
        } else {
            Style::default()
        };
        let width = cell_width(raw.wide()?);
        let mut text = String::new();
        if width != 0 && !style.invisible && raw.has_text()? {
            let len = match reference.graphemes(&mut graphemes) {
                Ok(len) => len,
                Err(ghostty_vt::Error::OutOfSpace { required }) => {
                    graphemes.resize(required, '\0');
                    reference.graphemes(&mut graphemes)?
                }
                Err(error) => return Err(error.into()),
            };
            text.extend(&graphemes[..len]);
        }
        let background = match raw.content_tag()? {
            CellContentTag::BgColorPalette => {
                Some(palette.palette[usize::from(raw.bg_color_palette()?.0)])
            }
            CellContentTag::BgColorRgb => Some(raw.bg_color_rgb()?),
            _ => match style.bg_color {
                StyleColor::None => None,
                StyleColor::Palette(index) => Some(palette.palette[usize::from(index.0)]),
                StyleColor::Rgb(rgb) => Some(rgb),
            },
        };
        cells.push(painted_cell(
            text,
            width,
            style,
            background,
            palette,
            raw.has_hyperlink()?,
        ));
    }
    let mut links = Vec::new();
    record_text_links(&mut cells, &mut links, wraps);
    Ok(FrameRow {
        cells,
        selected: None,
        wraps,
        links,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backend::Target, terminal_screen::TerminalScreen};
    use ghostty_vt::TerminalOptions;

    #[test]
    fn leading_row_matches_the_normal_grid_when_it_scrolls_into_view() -> Result<()> {
        let terminal = Terminal::new(TerminalOptions {
            cols: 24,
            rows: 4,
            ..Default::default()
        })?;
        let mut screen = TerminalScreen::new(terminal, 0)?;
        screen.set_scroll_edge(true);
        for index in 0..12 {
            screen.feed(
                format!("\x1b[38;5;81;48;2;40;50;60m{index:02} 日本 é\x1b[7mZ\x1b[0m\r\n")
                    .as_bytes(),
            )?;
        }
        let target = Target {
            session: "session:edge".into(),
            block: "block:edge".into(),
        };
        let frame = screen.frame(&target)?;
        let preceding = frame.scroll_buffer.before.last().expect("history row before the viewport");
        screen.scroll(-1);
        let revealed = screen.frame(&target)?;
        assert_eq!(preceding.cells, revealed.rows[0].cells);
        Ok(())
    }
}
