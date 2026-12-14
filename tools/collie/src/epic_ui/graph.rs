use std::collections::HashMap;

use collie::epic::{Model, Status, Story};
use rune::{Color, El, LineCap, Path, Shape, canvas, col, el, row, text};

use crate::{
    State, theme,
    ui::{color, font, label},
};

const MIN_WIDTH: f32 = 192.0;
const MAX_WIDTH: f32 = 300.0;
const HEIGHT: f32 = 75.0;
const MIN_GAP: f32 = 36.0;
const MAX_GAP: f32 = 80.0;
const V_GAP: f32 = 10.0;
const PADDING: f32 = 16.0;
const TITLES: f32 = 28.0;
const SCROLL_TILE: f32 = 256.0;

pub(super) const VIRTUALIZE_ABOVE: usize = 64;

pub(super) struct Viewport {
    rect: [f32; 4],
    canvas: [f32; 2],
    region: [f32; 4],
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            rect: [0.0; 4],
            canvas: [0.0; 2],
            region: [0.0, 0.0, 1024.0, 768.0],
        }
    }
}

impl Viewport {
    pub(super) fn place(&mut self, rect: [f32; 4]) -> bool {
        self.rect = rect;
        self.update_region()
    }

    fn scroll(&mut self, canvas: [f32; 2]) -> bool {
        self.canvas = canvas;
        self.update_region()
    }

    fn update_region(&mut self) -> bool {
        let [x, y, width, height] = self.rect;
        let left = (x - self.canvas[0]).max(0.0);
        let top = (y - self.canvas[1]).max(0.0);
        // Keep a tile beyond each visible edge so scrolling within a tile needs no commit.
        let start = |point: f32| ((point / SCROLL_TILE).floor() - 1.0) * SCROLL_TILE;
        let end = |point: f32| ((point / SCROLL_TILE).ceil() + 1.0) * SCROLL_TILE;
        let region = [
            start(left),
            start(top),
            end(left + width),
            end(top + height),
        ];
        let changed = region != self.region;
        self.region = region;
        changed
    }

    fn intersects(&self, a: [f32; 2], b: [f32; 2]) -> bool {
        let [left, top, right, bottom] = self.region;
        a[0].min(b[0]) <= right
            && a[0].max(b[0]) >= left
            && a[1].min(b[1]) <= bottom
            && a[1].max(b[1]) >= top
    }
}

pub(super) struct Wave<'a> {
    number: usize,
    pub stories: Vec<&'a str>,
}

pub(super) fn waves(model: &Model, hide_done: bool) -> Vec<Wave<'_>> {
    model
        .waves
        .iter()
        .enumerate()
        .filter_map(|(index, keys)| {
            let stories = keys
                .iter()
                .filter_map(|key| {
                    let story = model.stories.get(key)?;
                    (!hide_done || story.status != Status::Done).then_some(key.as_str())
                })
                .collect::<Vec<_>>();
            (!stories.is_empty()).then_some(Wave {
                number: index + 1,
                stories,
            })
        })
        .collect()
}

fn horizontal_fit(available: f32, wave_count: usize) -> (f32, f32) {
    let gaps = wave_count.saturating_sub(1) as f32;
    let waves = wave_count.max(1) as f32;
    let inner = (available - 2.0 * PADDING).max(0.0);
    let width = ((inner - gaps * MIN_GAP) / waves).clamp(MIN_WIDTH, MAX_WIDTH);
    let gap = ((inner - waves * width) / gaps.max(1.0)).clamp(MIN_GAP, MAX_GAP);
    (width, gap)
}

fn tone(status: Status) -> Color {
    color(match status {
        Status::Done => theme::DONE,
        Status::Pr => theme::INFO,
        Status::Built => theme::LINK,
        Status::Building | Status::Jira => theme::WORKING,
        Status::Stuck => theme::BLOCKED,
        Status::You => theme::ACCENT,
        Status::Ready => theme::TEXT,
        Status::Blocked => theme::MUTED,
    })
}

pub(super) fn evidence_tone(story: &Story) -> Color {
    let problem = story.evidence_problem.unwrap_or_else(|| {
        story.status == Status::Built
            && story
                .review
                .as_ref()
                .is_some_and(|review| review.status == "changes_requested")
    });
    color(match (problem, story.status) {
        (true, _) | (_, Status::Stuck) => theme::ERROR_TEXT,
        (_, Status::You) => theme::ACCENT_TEXT,
        _ => theme::PROSE,
    })
}

pub(super) fn progress(model: &Model, actions: Option<El>) -> El {
    let count = |status| super::count(model, status);
    let total = model.entry.total;
    let done = count(Status::Done);
    let summary = format!("{done}/{total} done");
    let breakdown = Status::ALL
        .into_iter()
        .filter(|&status| status != Status::Done && count(status) > 0)
        .map(|status| format!("{} {}", count(status), status.label().to_lowercase()))
        .collect::<Vec<_>>()
        .join(" · ");
    let track = row()
        .key("epic-completion")
        .role("progressbar")
        .label("Stories completed")
        .a11y_value(format!("{done} of {total} stories done"))
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(color(theme::BORDER));
    let track = if total == 0 {
        track
    } else {
        track.range_value(done.min(total) as f64, 0.0, total as f64)
    };
    let track = track.children((done > 0 && total > 0).then(|| {
        el().key("epic-completion-fill")
            .h_full()
            .w_frac(done.min(total) as f32 / total as f32)
            .fill(color(theme::LINK))
    }));
    let needs_you = count(Status::You);
    let stuck = count(Status::Stuck);
    let summary_row = row()
        .key("epic-progress-summary")
        .grow(1.0)
        .min_w(0.0)
        .items_center()
        .flex_wrap()
        .gap(9.0)
        .py(6.0)
        .child(
            text(summary)
                .font(crate::ui::type_scale::emphasis())
                .color(color(theme::TEXT)),
        )
        .children((needs_you > 0).then(|| {
            let verb = if needs_you == 1 { "needs" } else { "need" };
            label(format!("{needs_you} {verb} you")).color(color(theme::ACCENT_TEXT))
        }))
        .children(
            (stuck > 0).then(|| label(format!("{stuck} stuck")).color(color(theme::ERROR_TEXT))),
        );
    let summary_row = if breakdown.is_empty() {
        summary_row
    } else {
        summary_row.help(breakdown)
    };
    col()
        .w_full()
        .px(12.0)
        .pb(5.0)
        .child(row().w_full().items_center().gap(4.0).child(summary_row).children(actions))
        .child(track)
}

pub(super) fn legend() -> El {
    let edge = |name: &str, explanation: &str, stacked: bool| {
        let tone = color(if stacked { theme::DONE } else { theme::MUTED });
        let shape = if stacked {
            Shape::new().line([0.0, 5.0], [20.0, 5.0], 1.7, LineCap::Round, tone)
        } else {
            [0.0, 7.0, 14.0].into_iter().fold(Shape::new(), |shape, x| {
                shape.line([x, 5.0], [x + 4.0, 5.0], 1.2, LineCap::Round, tone)
            })
        };
        row()
            .gap(5.0)
            .items_center()
            .child(canvas(shape).size(21.0, 10.0))
            .child(label(name).truncate())
            .help(explanation)
    };
    row()
        .key("epic-edge-legend")
        .gap(10.0)
        .items_center()
        .child(edge(
            "Stacked",
            "The later story builds on this branch",
            true,
        ))
        .child(edge(
            "Waits",
            "The later story waits for this change to land",
            false,
        ))
}

fn mark(status: Status) -> &'static str {
    match status {
        Status::Done => "✓",
        Status::Pr => "◆",
        Status::Built => "●",
        Status::Building | Status::Jira => "◉",
        Status::Stuck => "×",
        Status::You => "!",
        Status::Ready | Status::Blocked => "○",
    }
}

fn card(story: &Story, current: bool, focused: bool, [x, y]: [f32; 2], width: f32) -> El {
    let key = story.key.clone();
    let status = story.status;
    let badge = match story.label.as_deref() {
        Some("human-only") => Some("human"),
        Some("human-gate") => Some("gate"),
        _ => None,
    };
    let words = if status != Status::Done && status != Status::Pr {
        if let Some(pull) = &story.pr {
            format!("#{} · {}", pull.number, story.words)
        } else {
            story.words.clone()
        }
    } else {
        story.words.clone()
    };
    col()
        .key(format!("epic-story/{key}"))
        .absolute(x, y)
        .size(width, HEIGHT)
        .px(9.0)
        .py(6.0)
        .gap(3.0)
        .radius(6.0)
        .border(
            1.0,
            color(if current && focused {
                theme::LINK
            } else {
                theme::BORDER
            }),
        )
        .fill(color(if current {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .hover(color(if current {
            theme::SELECTED
        } else {
            theme::BORDER
        }))
        .role("button")
        .checked(current)
        .label(format!(
            "{} · {} · {}",
            story.key,
            story.title,
            status.label()
        ))
        .on_press_tx(crate::journal::press(
            "epic-story",
            move |s: &mut State, tx| s.choose_story(&key, tx),
        ))
        .children(current.then(|| {
            el().pin(Some(0.0), Some(9.0), None, None)
                .size(2.0, 14.0)
                .radius(1.0)
                .fill(color(theme::ACCENT))
        }))
        .child(
            row()
                .w_full()
                .gap(5.0)
                .items_center()
                .child(
                    text(&story.key)
                        .font(font(10.0, 600.0).mono())
                        .color(color(theme::PROSE))
                        .truncate(),
                )
                .child(
                    text(mark(status))
                        .font(crate::ui::type_scale::caption())
                        .color(tone(status))
                        .a11y_hidden(),
                )
                .child(
                    text(status.label().to_lowercase())
                        .font(font(10.0, 600.0))
                        .color(color(theme::PROSE))
                        .truncate(),
                )
                .child(el().grow(1.0))
                .children(badge.map(|badge| {
                    label(badge)
                        .font(font(10.0, 500.0))
                        .color(color(theme::PROSE))
                })),
        )
        .child(
            text(&story.title)
                .key(format!("epic-story-title/{}", story.key))
                .font(font(12.0, 600.0))
                .color(color(if status == Status::Done && !current {
                    theme::PROSE
                } else {
                    theme::TEXT
                }))
                .min_w(0.0)
                .max_lines(2)
                .help_when_truncated(&story.title),
        )
        .child(
            text(&words)
                .key(format!("epic-story-progress/{}", story.key))
                .font(font(10.0, 500.0))
                .color(evidence_tone(story))
                .truncate()
                .help_when_truncated(&words),
        )
}

pub(super) fn view(
    model: &Model,
    waves: &[Wave<'_>],
    selected: Option<&str>,
    focused: bool,
    available: f32,
    viewport: Option<&Viewport>,
) -> El {
    let (width, gap) = horizontal_fit(available, waves.len());
    let column_x = |column| PADDING + column as f32 * (width + gap);
    let mut layout = HashMap::new();
    let mut content = col().key("epic-canvas").size(
        column_x(waves.len().saturating_sub(1)) + width + PADDING,
        TITLES
            + PADDING
            + waves
                .iter()
                .map(|wave| wave.stories.len())
                .max()
                .unwrap_or(0) as f32
                * (HEIGHT + V_GAP),
    );
    if viewport.is_some() {
        content = content.on_layout_tx(|s: &mut State, [x, y, _, _], tx| {
            if !s.epic.graph_viewport.scroll([x, y]) {
                tx.live_only();
            }
        });
    }
    for (column, wave) in waves.iter().enumerate() {
        let x = column_x(column);
        for (line, key) in wave.stories.iter().enumerate() {
            let y = TITLES + line as f32 * (HEIGHT + V_GAP);
            layout.insert(*key, [x, y]);
        }
    }
    let mut links = Shape::new();
    for edge in &model.edges {
        let (Some(&from), Some(&to)) = (
            layout.get(edge.source.as_str()),
            layout.get(edge.target.as_str()),
        ) else {
            continue;
        };
        let a = [from[0] + width, from[1] + HEIGHT / 2.0];
        let b = [to[0], to[1] + HEIGHT / 2.0];
        if viewport.is_some_and(|viewport| !viewport.intersects(a, b)) {
            continue;
        }
        let active =
            selected == Some(edge.source.as_str()) || selected == Some(edge.target.as_str());
        let ink = color(if active {
            theme::ACCENT
        } else if edge.stacked {
            theme::DONE
        } else {
            theme::MUTED
        });
        let middle = (a[0] + b[0]) * 0.5;
        let path = Path::new()
            .move_to(a)
            .cubic_to([middle, a[1]], [middle, b[1]], b);
        if edge.stacked {
            links = links.stroke_path(&path, 1.7, LineCap::Round, ink);
        } else {
            links = dashed(links, a, b, middle, ink);
        }
    }
    content = content.child(canvas(links).absolute(0.0, 0.0).w_full().h_full());
    for (column, wave) in waves.iter().enumerate() {
        let x = column_x(column);
        if viewport.is_none_or(|viewport| viewport.intersects([x, 8.0], [x + width, TITLES])) {
            content = content.child(
                text(format!("Wave {} · {}", wave.number, wave.stories.len()))
                    .key(format!("epic-wave/{}", wave.number))
                    .absolute(x, 8.0)
                    .font(font(10.0, 600.0).mono())
                    .color(color(theme::MUTED)),
            );
        }
        for key in &wave.stories {
            let [x, y] = layout[key];
            // An offscreen keyboard selection needs a laid-out target for the scroll request.
            if selected != Some(*key)
                && viewport
                    .is_some_and(|viewport| !viewport.intersects([x, y], [x + width, y + HEIGHT]))
            {
                continue;
            }
            let story = &model.stories[*key];
            content = content.child(card(story, selected == Some(*key), focused, [x, y], width));
        }
    }
    content
}

fn dashed(mut shape: Shape, a: [f32; 2], b: [f32; 2], middle: f32, ink: Color) -> Shape {
    let steps = (((b[0] - a[0]).abs() + (b[1] - a[1]).abs()) / 9.0)
        .ceil()
        .clamp(5.0, 120.0) as usize;
    let point = |i: usize| {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        [
            u.powi(3) * a[0] + 3.0 * u * t * middle + t.powi(3) * b[0],
            u * u * (u + 3.0 * t) * a[1] + t * t * (t + 3.0 * u) * b[1],
        ]
    };
    for i in (0..steps).step_by(2) {
        shape = shape.line(point(i), point(i + 1), 1.1, LineCap::Round, ink);
    }
    shape
}
