use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use ghostty_vt::{
    Terminal,
    fmt::Format,
    screen::Screen,
    selection::{
        FormatOptions, Order, Selection,
        gesture::{DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent},
    },
    terminal::{Point, PointCoordinate, PointSpace},
};

#[derive(Debug)]
pub enum SelectionEvent {
    Press(Pointer),
    Drag(Pointer),
    Release,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Pointer {
    /// Position in points relative to the top-left cell of the grid.
    pub x: f32,
    pub y: f32,
    pub cell_width: f32,
    pub cell_height: f32,
    pub at: Instant,
    pub rectangle: bool,
    pub clicks: u32,
}

pub(super) struct SelectionGesture {
    gesture: Gesture,
    press: PressEvent,
    drag: DragEvent,
    release: ReleaseEvent,
    started: Instant,
    active: Option<Screen>,
}

impl SelectionGesture {
    pub fn new() -> Result<Self> {
        Ok(Self {
            gesture: Gesture::new()?,
            press: PressEvent::new()?,
            drag: DragEvent::new()?,
            release: ReleaseEvent::new()?,
            started: Instant::now(),
            active: None,
        })
    }

    pub(super) fn dragging(&self, terminal: &Terminal) -> bool {
        self.active.is_some() && self.active == terminal.active_screen().ok()
    }

    pub fn apply(&mut self, terminal: &Terminal, event: SelectionEvent) -> Result<()> {
        match event {
            SelectionEvent::Cancel => self.clear(terminal)?,
            SelectionEvent::Release => {
                if self.active.take() == Some(terminal.active_screen()?) {
                    self.release.apply(&mut self.gesture, terminal, None)?;
                } else {
                    self.gesture.reset(terminal);
                }
            }
            SelectionEvent::Press(pointer) => {
                if pointer.clicks == 1 {
                    self.gesture.reset(terminal);
                }
                self.active = Some(terminal.active_screen()?);
                let point = pointer.point(terminal.cols()?, terminal.rows()?);
                let grid = terminal.grid_ref(Point::Viewport(point))?;
                let at = pointer.at.saturating_duration_since(self.started);
                let pressed = self
                    .press
                    .set_time(at)?
                    .set_repeat_distance(4.0 * SCALE)?
                    .set_repeat_interval(Duration::from_secs(2))?
                    .set_position(f64::from(pointer.x) * SCALE, f64::from(pointer.y) * SCALE)?
                    .apply(&mut self.gesture, terminal, grid)?;
                terminal.set_selection(pressed.as_ref())?;
            }
            SelectionEvent::Drag(pointer) => {
                if self.active != Some(terminal.active_screen()?) {
                    self.gesture.reset(terminal);
                    self.active = None;
                    return Ok(());
                }
                let columns = terminal.cols()?;
                let rows = terminal.rows()?;
                let point = pointer.point(columns, rows);
                let grid = terminal.grid_ref(Point::Viewport(point))?;
                let geometry = Geometry {
                    columns: columns.into(),
                    cell_width: (f64::from(pointer.cell_width) * SCALE).round() as u32,
                    padding_left: 0,
                    screen_height: (f64::from(rows) * f64::from(pointer.cell_height) * SCALE)
                        .round() as u32,
                };
                let selection = self
                    .drag
                    .set_position(f64::from(pointer.x) * SCALE, f64::from(pointer.y) * SCALE)?
                    .set_rectangle(pointer.rectangle)?
                    .apply(&mut self.gesture, terminal, grid, geometry)?;
                terminal.set_selection(selection.as_ref())?;
            }
        }
        Ok(())
    }

    fn clear(&mut self, terminal: &Terminal) -> Result<()> {
        self.gesture.reset(terminal);
        self.active = None;
        terminal.set_selection(None)?;
        Ok(())
    }

    pub fn copy(terminal: &Terminal) -> Result<Option<String>> {
        let options = FormatOptions::new()
            .with_emit_format(Format::Plain)
            .with_unwrap(true)
            .with_trim(true);
        if let Some(bytes) = terminal.format_selection_alloc(options)? {
            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
        }
        let Some(selection) = terminal.selection()? else {
            return Ok(None);
        };
        // Restored previews can report a valid selection while the combined formatter
        // returns no bytes. Formatting each selected row preserves the snapshot's boundaries.
        let rectangle = selection.is_rectangle();
        let ordered = selection.to_ordered(terminal, Order::Forward)?;
        let start = terminal
            .point_from_grid_ref(&ordered.start(), PointSpace::Screen)?
            .context("Selection start is outside the terminal buffer")?;
        let end = terminal
            .point_from_grid_ref(&ordered.end(), PointSpace::Screen)?
            .context("Selection end is outside the terminal buffer")?;
        if start.y == end.y {
            return Ok(None);
        }
        ensure!(
            end.y.saturating_sub(start.y) <= 10_000,
            "Select a smaller range to copy"
        );
        let columns = terminal.cols()?;
        let mut result = String::new();
        for y in start.y..=end.y {
            let left = if rectangle {
                start.x.min(end.x)
            } else if y == start.y {
                start.x
            } else {
                0
            };
            let right = if rectangle {
                start.x.max(end.x)
            } else if y == end.y {
                end.x
            } else {
                columns.saturating_sub(1)
            };
            let first = terminal.grid_ref(Point::Screen(PointCoordinate { x: left, y }))?;
            let last = terminal.grid_ref(Point::Screen(PointCoordinate { x: right, y }))?;
            let wrapped = y < end.y && !rectangle && last.row()?.is_wrapped()?;
            let range = Selection::new(first, last, rectangle);
            let options = FormatOptions::new()
                .with_emit_format(Format::Plain)
                .with_trim(!wrapped)
                .with_selection(&range);
            if let Some(bytes) = terminal.format_selection_alloc(options)? {
                result.push_str(&String::from_utf8_lossy(&bytes));
            }
            if y < end.y && !wrapped {
                result.push('\n');
            }
        }
        Ok((!result.is_empty()).then_some(result))
    }
}

// The geometry fields use integer pixels. Scaling logical points keeps fractional glyph widths.
const SCALE: f64 = 1024.0;

impl Pointer {
    fn point(&self, columns: u16, rows: u16) -> PointCoordinate {
        PointCoordinate {
            x: ((self.x / self.cell_width).floor() as u16).min(columns.saturating_sub(1)),
            y: ((self.y / self.cell_height).floor() as u32).min(u32::from(rows.saturating_sub(1))),
        }
    }
}
