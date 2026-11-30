use rune_rex_prototype::backend::{Layout, Window};

const EPSILON: f32 = 0.0001;
type Rect = [f32; 4];

fn overlap(first: Rect, second: Rect, axis: usize) -> f32 {
    (first[axis] + first[axis + 2]).min(second[axis] + second[axis + 2])
        - first[axis].max(second[axis])
}

pub(super) fn adjacent<'a>(
    window: &'a Window,
    current: &'a Layout,
    block: &str,
    axis: usize,
    forward: bool,
    recent: &[String],
    terminal: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    let panes = current.panes();
    let active = panes.iter().find(|(id, _)| *id == block)?.1;
    let across = 1 - axis;
    let recency = |block| {
        recent
            .iter()
            .position(|id| id == block)
            .unwrap_or(usize::MAX)
    };
    let same_layer = panes
        .into_iter()
        .filter_map(|(id, rect)| {
            let gap = if forward {
                rect[axis] - (active[axis] + active[axis + 2])
            } else {
                active[axis] - (rect[axis] + rect[axis + 2])
            };
            let overlap = overlap(active, rect, across);
            (id != block && gap >= -EPSILON && overlap > EPSILON && terminal(id)).then(|| {
                (
                    id,
                    if gap.abs() <= EPSILON { 0.0 } else { gap },
                    recency(id),
                    overlap,
                    rect[across],
                )
            })
        })
        .min_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| b.3.total_cmp(&a.3))
                .then_with(|| a.4.total_cmp(&b.4))
        });
    if let Some((id, ..)) = same_layer {
        return Some(id);
    }

    // Different layers can overlap. Their centers give a direction even
    // when none of their edges meet the active pane.
    let center = |rect: Rect, dim| rect[dim] + 0.5 * rect[dim + 2];
    let side = if forward { 1.0 } else { -1.0 };
    window
        .visible_layouts()
        .enumerate()
        .filter(|(_, layer)| !std::ptr::eq(*layer, current))
        .flat_map(|(layer, layout)| layout.panes().into_iter().map(move |pane| (layer, pane)))
        .filter_map(|(layer, (id, rect))| {
            let along = side * (center(rect, axis) - center(active, axis));
            if along <= EPSILON || !terminal(id) {
                return None;
            }
            let aligned = overlap(active, rect, across) > EPSILON;
            let perpendicular = (center(rect, across) - center(active, across)).abs();
            Some((id, !aligned, along, perpendicular, layer))
        })
        .min_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.3.total_cmp(&b.3))
                .then_with(|| b.4.cmp(&a.4))
        })
        .map(|(id, ..)| id)
}
