use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Window {
    pub window_id: String,
    #[serde(default)]
    pub label: String,
    pub focused_block_id: Option<String>,
    #[serde(default)]
    pub layers: Vec<Layer>,
}

impl Window {
    pub fn custom_label(&self) -> Option<&str> {
        (!self.label.is_empty()
            && !self
                .label
                .strip_prefix("Window ")
                .is_some_and(|suffix| suffix.len() == 8 && self.window_id.ends_with(suffix)))
        .then_some(self.label.as_str())
    }

    pub fn tiled(&self) -> Option<&Layout> {
        self.layers
            .iter()
            .find(|layer| layer.kind == "tiled")?
            .layout
            .as_ref()
    }

    pub fn floating(&self) -> impl Iterator<Item = (&str, &Layout)> {
        self.floating_layers()
            .filter_map(|(id, layout, minimized)| (!minimized).then_some((id, layout)))
    }

    pub fn floating_layers(&self) -> impl Iterator<Item = (&str, &Layout, bool)> {
        self.layers.iter().filter_map(|layer| {
            (layer.kind == "floating").then_some((
                layer.layer_id.as_str(),
                layer.layout.as_ref()?,
                layer.minimized(),
            ))
        })
    }

    pub fn visible_layouts(&self) -> impl Iterator<Item = &Layout> {
        self.tiled()
            .into_iter()
            .chain(self.floating().map(|(_, layout)| layout))
    }

    pub fn visible_layout_for(&self, block: &str) -> Option<&Layout> {
        self.visible_layouts().find(|layout| layout.contains(block))
    }

    pub fn minimized(&self, block: &str) -> bool {
        self.layers.iter().any(|layer| {
            layer.minimized()
                && layer
                    .layout
                    .as_ref()
                    .is_some_and(|layout| layout.contains(block))
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Layer {
    #[serde(default)]
    pub layer_id: String,
    pub kind: String,
    pub state: Option<String>,
    pub layout: Option<Layout>,
}

impl Layer {
    fn minimized(&self) -> bool {
        self.kind == "floating" && self.state.as_deref() == Some("minimized")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Layout {
    pub rect: [f32; 4],
    pub block_id: Option<String>,
    pub split: Option<Split>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Split {
    pub split_id: String,
    pub direction: Axis,
    pub ratio: f32,
    pub before: Box<Layout>,
    pub after: Box<Layout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitBoundary {
    pub id: String,
    pub session: String,
    pub direction: Axis,
    pub before: String,
    pub after: String,
}

impl Layout {
    pub(crate) fn nearest_sibling(
        &self,
        origin: &str,
        available: impl Fn(&str) -> bool + Copy,
    ) -> Option<&str> {
        let split = self.split.as_ref()?;
        let (branch, sibling) = if split.before.contains(origin) {
            (&split.before, &split.after)
        } else if split.after.contains(origin) {
            (&split.after, &split.before)
        } else {
            return None;
        };
        branch.nearest_sibling(origin, available).or_else(|| {
            sibling
                .panes()
                .into_iter()
                .find_map(|(id, _)| available(id).then_some(id))
        })
    }

    pub fn find_split(&self, id: &str) -> Option<&Split> {
        let split = self.split.as_ref()?;
        if split.split_id == id {
            Some(split)
        } else {
            split
                .before
                .find_split(id)
                .or_else(|| split.after.find_split(id))
        }
    }

    fn first_block(&self) -> Option<&str> {
        if let Some(split) = &self.split {
            split
                .before
                .first_block()
                .or_else(|| split.after.first_block())
        } else {
            self.block_id.as_deref()
        }
    }

    pub fn contains(&self, block: &str) -> bool {
        if let Some(split) = &self.split {
            split.before.contains(block) || split.after.contains(block)
        } else {
            self.block_id.as_deref() == Some(block)
        }
    }

    pub fn panes(&self) -> Vec<(&str, [f32; 4])> {
        let mut panes = Vec::new();
        self.collect(&mut panes);
        panes
    }

    fn collect<'a>(&'a self, panes: &mut Vec<(&'a str, [f32; 4])>) {
        if let Some(split) = &self.split {
            split.before.collect(panes);
            split.after.collect(panes);
        } else if let Some(block) = &self.block_id {
            panes.push((block, self.rect));
        }
    }
}

impl Split {
    pub fn boundary(&self, session: &str) -> Option<SplitBoundary> {
        Some(SplitBoundary {
            id: self.split_id.clone(),
            session: session.to_owned(),
            direction: self.direction,
            before: self.before.first_block()?.to_owned(),
            after: self.after.first_block()?.to_owned(),
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    Vertical,
    #[serde(other)]
    Horizontal,
}

impl Axis {
    pub const fn rpc(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}
