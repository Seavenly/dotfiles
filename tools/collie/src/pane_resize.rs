use rune::{Cursor, Drag, El, Key, KeyEvent, Phase, Tx, col, el, row};

use crate::{theme, ui::color};

pub(crate) const DIVIDER_THICKNESS: u16 = 5;

#[derive(Clone, Copy)]
pub(crate) enum Edge {
    Left,
    Right,
    Top,
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub edge: Edge,
    pub default: u16,
    pub min: u16,
    pub max: u16,
    pub content_min: u16,
}

impl Limits {
    pub(crate) fn clamp(self, extent: f32, viewport: u16) -> u16 {
        let room = if viewport == 0 {
            self.max
        } else {
            viewport
                .saturating_sub(self.content_min + DIVIDER_THICKNESS)
                .clamp(self.min, self.max)
        };
        (extent.round() as u16).clamp(self.min, room)
    }
}

#[derive(Default)]
pub(crate) struct PaneSize {
    viewport: u16,
    preview: Option<u16>,
}

impl PaneSize {
    pub(crate) fn layout(&mut self, extent: f32) -> bool {
        let extent = extent.round() as u16;
        if extent == 0 || extent == self.viewport {
            return false;
        }
        self.viewport = extent;
        true
    }

    pub(crate) fn viewport(&self) -> Option<u16> {
        (self.viewport != 0).then_some(self.viewport)
    }

    pub(crate) fn cancel(&mut self) {
        self.preview = None;
    }

    fn clamp(&self, extent: f32, limits: Limits) -> u16 {
        limits.clamp(extent, self.viewport)
    }

    pub(crate) fn size(&self, saved: u16, limits: Limits) -> f32 {
        self.saved_size(self.preview.unwrap_or(saved), limits)
    }

    pub(crate) fn saved_size(&self, saved: u16, limits: Limits) -> f32 {
        f32::from(self.clamp(f32::from(saved), limits))
    }

    pub(crate) fn drag(
        &mut self,
        saved: u16,
        limits: Limits,
        gesture: &mut Drag,
        tx: &mut Tx,
    ) -> Option<u16> {
        let delta = match limits.edge {
            Edge::Left => -gesture.dx,
            Edge::Right => gesture.dx,
            Edge::Top => -gesture.dy,
        };
        match gesture.phase {
            Phase::Down => gesture.data = self.size(saved, limits),
            Phase::Move => {
                self.preview = Some(self.clamp(gesture.data + delta, limits));
                tx.instant();
            }
            Phase::Up => {
                let preview = self.preview.take();
                tx.instant();
                if gesture.cancelled() {
                    return None;
                }
                if gesture.clicks == 2 && delta.abs() < 4.0 {
                    return Some(limits.default);
                }
                return preview;
            }
        }
        None
    }

    pub(crate) fn keyboard(&self, saved: u16, limits: Limits, key: &KeyEvent) -> Option<u16> {
        if key.mods != Default::default() {
            return None;
        }
        let delta = match (limits.edge, &key.key) {
            (Edge::Left, Key::Right) | (Edge::Right, Key::Left) | (Edge::Top, Key::Down) => -12.0,
            (Edge::Left, Key::Left) | (Edge::Right, Key::Right) | (Edge::Top, Key::Up) => 12.0,
            (_, Key::Home) => return Some(limits.default),
            _ => return None,
        };
        Some(self.clamp(self.size(saved, limits) + delta, limits))
    }
}

pub(crate) fn handle(key: &str, title: &str, edge: Edge) -> El {
    separator(key, title, edge, true)
}

pub(crate) fn gutter(key: &str, title: &str, edge: Edge) -> El {
    separator(key, title, edge, false)
}

fn separator(key: &str, title: &str, edge: Edge, show_rule: bool) -> El {
    let thickness = f32::from(DIVIDER_THICKNESS);
    let (region, rule, cursor, keys) = match edge {
        Edge::Left | Edge::Right => (
            row().w(thickness).h_full(),
            el().w(1.0).h_full(),
            Cursor::ResizeColumn,
            "Left, Right, or Home",
        ),
        Edge::Top => (
            col().h(thickness).w_full(),
            el().h(1.0).w_full(),
            Cursor::ResizeRow,
            "Up, Down, or Home",
        ),
    };
    region
        .key(key)
        .role("separator")
        .label(title)
        .shortcut_hint(keys)
        .center()
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .cursor(cursor)
        .fill(color(theme::CANVAS))
        .hover(color(theme::SELECTED))
        .children(show_rule.then(|| rule.fill(color(theme::BORDER))))
}
