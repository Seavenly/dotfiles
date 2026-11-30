use ghostty_vt::{
    Terminal,
    error::Result as VtResult,
    search::{Search, Status},
    terminal::{Point, PointCoordinate, PointSpace},
};
use std::ops::RangeInclusive;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchUpdate {
    pub revision: u64,
    pub result: Result<SearchResults, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResults {
    pub pending: bool,
    pub count: usize,
    pub index: Option<usize>,
    pub highlight: Option<ViewportMatch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportMatch {
    pub start: (u16, u16),
    end: (u16, u16),
}

impl ViewportMatch {
    pub fn columns(self, row: u16, width: u16) -> Option<RangeInclusive<u16>> {
        let (x, y) = self.start;
        let (end_x, end_y) = self.end;
        (y..=end_y).contains(&row).then(|| {
            let start = if row == y { x } else { 0 };
            let end = if row == end_y { end_x } else { width - 1 };
            start..=end
        })
    }
}

pub(super) struct TerminalSearch {
    pub revision: u64,
    engine: Search,
    need_feed: bool,
    movement: isize,
}

impl TerminalSearch {
    pub fn start(terminal: &Terminal, revision: u64, query: &str) -> VtResult<Self> {
        let mut engine = Search::new(terminal)?;
        engine.set_needle(terminal, Some(query))?;
        Ok(Self {
            revision,
            engine,
            need_feed: true,
            movement: 0,
        })
    }

    pub fn changed(&mut self) {
        self.need_feed = true;
    }

    pub fn navigate(&mut self, delta: isize) {
        self.movement = self.movement.saturating_add(delta).clamp(-32, 32);
    }

    pub fn advance(&mut self, terminal: &Terminal) -> VtResult<SearchResults> {
        if self.need_feed || self.engine.status()? == Status::FeedRequired {
            self.engine.feed(terminal)?;
            self.need_feed = false;
        }
        let status = self.engine.tick()?;
        let count = self.engine.total_matches()?;
        if count > 0 && self.engine.selected_index()?.is_none() {
            self.engine.select_next(terminal)?;
        }
        if count > 0 && status == Status::Complete {
            // Limit work per frame while the terminal may still be receiving output.
            for _ in 0..self.movement.unsigned_abs().min(4) {
                if self.movement > 0 {
                    self.engine.select_next(terminal)?;
                    self.movement -= 1;
                } else {
                    self.engine.select_prev(terminal)?;
                    self.movement += 1;
                }
            }
        } else if status == Status::Complete {
            self.movement = 0;
        }
        Ok(SearchResults {
            pending: status != Status::Complete || self.movement != 0,
            count,
            index: self.engine.selected_index()?,
            highlight: self.visible_match(terminal)?,
        })
    }

    fn visible_match(&self, terminal: &Terminal) -> VtResult<Option<ViewportMatch>> {
        let Some(selection) = self.engine.selected_match(terminal)? else {
            return Ok(None);
        };
        let in_screen = |reference| terminal.point_from_grid_ref(reference, PointSpace::Screen);
        let (Some(start), Some(end), Some(top)) = (
            in_screen(&selection.start())?,
            in_screen(&selection.end())?,
            in_screen(&terminal.grid_ref(Point::Viewport(PointCoordinate { x: 0, y: 0 }))?)?,
        ) else {
            return Ok(None);
        };
        let (start, end) = if (start.y, start.x) <= (end.y, end.x) {
            (start, end)
        } else {
            (end, start)
        };
        let bottom = top.y + u32::from(terminal.rows()?) - 1;
        if start.y > bottom || end.y < top.y {
            return Ok(None);
        }
        let start = (
            if start.y < top.y { 0 } else { start.x },
            start.y.saturating_sub(top.y) as u16,
        );
        let end = (
            if end.y > bottom {
                terminal.cols()? - 1
            } else {
                end.x
            },
            (end.y.min(bottom) - top.y) as u16,
        );
        Ok(Some(ViewportMatch { start, end }))
    }
}
