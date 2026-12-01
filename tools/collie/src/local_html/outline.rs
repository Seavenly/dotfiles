use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text, text_input};
use serde::{Deserialize, Serialize};

use super::native;
use crate::{
    State, theme,
    ui::{button, color, font},
};

const INPUT: &str = "report-outline-query";
const LIST: &str = "report-outline-sections";

#[derive(Deserialize, Serialize)]
pub(super) struct Heading {
    index: u16,
    title: String,
    level: u8,
}

impl Heading {
    pub(super) fn valid(&self) -> bool {
        self.index < 2048
            && (1..=6).contains(&self.level)
            && !self.title.trim().is_empty()
            && self.title.encode_utf16().count() <= 160
    }

    fn key(&self) -> String {
        format!("report-outline-heading/{}", self.index)
    }
}

pub(super) struct Outline {
    epoch: u64,
    headings: Option<Vec<Heading>>,
    query: TextEdit,
    selected: usize,
    resume_heading: Option<u16>,
}

pub(super) struct Memory {
    epoch: u64,
    query: String,
    heading: Option<u16>,
}

impl Outline {
    pub(super) fn memory(&self, heading: Option<u16>) -> Memory {
        let query = if self.query.text.len() <= 4096 {
            self.query.text.clone()
        } else {
            String::new()
        };
        Memory {
            epoch: self.epoch,
            query,
            heading: heading
                .or_else(|| self.matches().nth(self.selected).map(|entry| entry.index))
                .or(self.resume_heading),
        }
    }

    fn parent(&self, heading: &Heading) -> Option<&str> {
        self.headings
            .as_ref()?
            .iter()
            .rev()
            .find(|entry| entry.index < heading.index && entry.level < heading.level)
            .map(|entry| entry.title.as_str())
    }

    fn matches(&self) -> impl Iterator<Item = &Heading> {
        let terms: Vec<_> = self
            .query
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.headings.iter().flatten().filter(move |entry| {
            if terms.is_empty() {
                return true;
            }
            let title = entry.title.to_lowercase();
            let parent = self.parent(entry).map(str::to_lowercase);
            terms.iter().all(|term| {
                title.contains(term) || parent.as_ref().is_some_and(|text| text.contains(term))
            })
        })
    }

    fn display_title(&self, heading: &Heading) -> String {
        let parent = self.parent(heading);
        let mut repeated = false;
        let mut same_parent = 0;
        let mut ordinal = 0;
        for entry in self
            .headings
            .iter()
            .flatten()
            .filter(|entry| entry.title == heading.title)
        {
            repeated |= entry.index != heading.index;
            if self.parent(entry) == parent {
                same_parent += 1;
                if entry.index <= heading.index {
                    ordinal += 1;
                }
            }
        }
        let mut title = heading.title.clone();
        if repeated && let Some(parent) = parent {
            title = format!("{title} · {parent}");
        }
        if same_parent > 1 {
            title = format!("{title} ({ordinal} of {same_parent})");
        }
        title
    }
}

pub(crate) fn available(s: &State) -> bool {
    s.html.in_review() && super::page_ready(s)
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if !available(s) {
        return;
    }
    if s.html
        .outline
        .as_ref()
        .is_some_and(|outline| outline.epoch == super::page_epoch())
    {
        tx.focus_when_shown(INPUT, true);
        return;
    }
    if !native::request_outline() {
        return;
    }
    super::find::close(s);
    let epoch = super::page_epoch();
    let memory = s
        .html
        .outline_memory
        .take()
        .filter(|saved| saved.epoch == epoch);
    let (query, resume_heading) = memory.map_or_else(
        || (TextEdit::new(""), None),
        |saved| (TextEdit::new(saved.query), saved.heading),
    );
    s.html.outline = Some(Outline {
        epoch,
        headings: None,
        query,
        selected: 0,
        resume_heading,
    });
    tx.focus_when_shown(INPUT, true);
}

pub(super) fn close(s: &mut State) -> bool {
    s.html.outline.take().is_some()
}

pub(super) fn dismiss(s: &mut State, tx: &mut Tx) -> bool {
    let Some(outline) = s.html.outline.take() else {
        return false;
    };
    s.html.outline_memory = Some(outline.memory(None));
    super::focus_returned_report(s, tx);
    true
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(outline) = &s.html.outline else {
        return false;
    };
    if !available(s) || outline.epoch != super::page_epoch() {
        return close(s);
    }
    let outline = s.html.outline.as_mut().expect("Outline is open");
    if outline.headings.is_none()
        && let Some(headings) = native::take_outline()
    {
        outline.headings = Some(headings);
        if let Some(index) = outline.resume_heading.take() {
            let position = outline
                .matches()
                .enumerate()
                .find(|(_, heading)| heading.index == index)
                .map(|(position, heading)| (position, heading.key()));
            if let Some((position, key)) = position {
                outline.selected = position;
                tx.scroll_into_view_in(LIST, key);
            }
        }
        return true;
    }
    false
}

fn jump(s: &mut State, index: u16, tx: &mut Tx) {
    let Some(outline) = s
        .html
        .outline
        .as_ref()
        .filter(|outline| outline.epoch == super::page_epoch() && available(s))
    else {
        return;
    };
    let Some(heading) = outline.matches().find(|entry| entry.index == index) else {
        return;
    };
    native::show_section(heading);
    s.html.outline_memory = Some(outline.memory(Some(index)));
    close(s);
    super::focus_returned_report(s, tx);
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        return dismiss(s, tx);
    }
    if !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(outline) = &mut s.html.outline else {
        return false;
    };
    let visible: Vec<_> = outline.matches().collect();
    if visible.is_empty() {
        tx.live_only();
        return true;
    }
    if event.key == Key::Enter {
        let index = visible[outline.selected.min(visible.len() - 1)].index;
        if tx.key_repeat() {
            tx.live_only();
        } else {
            jump(s, index, tx);
        }
        return true;
    }
    let selected = if event.key == Key::Down {
        (outline.selected + 1).min(visible.len() - 1)
    } else {
        outline.selected.saturating_sub(1)
    };
    if selected != outline.selected {
        tx.scroll_into_view_in(LIST, visible[selected].key());
        outline.selected = selected;
    } else {
        tx.live_only();
    }
    true
}

pub(super) fn view(outline: &Outline) -> El {
    let query = text_input(&outline.query, font(12.0, 500.0))
        .key(INPUT)
        .role("searchbox")
        .label("Find a report section")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(27.0)
        .px(7.0)
        .placeholder("Find a section…", color(theme::MUTED))
        .on_edit(|s: &mut State| &mut s.html.outline.as_mut().expect("Outline is open").query)
        .on_input_change(|s: &mut State, tx| {
            if let Some(outline) = &mut s.html.outline {
                outline.selected = 0;
                outline.resume_heading = None;
                tx.scroll_to_y(LIST, 0.0);
            }
        })
        .on_input_key(key);
    let header = row()
        .h(33.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .child(query)
        .child(
            button("report-outline-close", "×", |s, tx| {
                dismiss(s, tx);
            })
            .label("Close report outline")
            .shortcut_hint("Escape")
            .h(25.0)
            .px(8.0),
        );
    let list = col()
        .key(LIST)
        .min_h(0.0)
        .max_h(142.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(7.0)
        .pb(4.0);
    let entries: Vec<_> = outline.matches().collect();
    let contents = if entries.is_empty() {
        let status = match &outline.headings {
            None => "Reading report sections…",
            Some(headings) if headings.is_empty() => "This page has no headings.",
            Some(_) => "No matching sections.",
        };
        list.child(
            text(status)
                .font(font(12.0, 500.0))
                .color(color(theme::MUTED))
                .px(7.0)
                .h(25.0),
        )
    } else {
        entries
            .into_iter()
            .enumerate()
            .fold(list, |list, (row, heading)| {
                let index = heading.index;
                let selected = row == outline.selected;
                let title = outline.display_title(heading);
                let label = format!("Heading level {} · {title}", heading.level);
                list.child(
                    button(&heading.key(), &title, move |s, tx| jump(s, index, tx))
                        .label(label)
                        .help_when_truncated(&title)
                        .focus_selected(selected)
                        .fill(color(if selected {
                            theme::SELECTED
                        } else {
                            theme::PANEL
                        }))
                        .h(26.0)
                        .w_full()
                        .min_w(0.0)
                        .px(6.0 + f32::from(heading.level - 1) * 10.0)
                        .justify_start(),
                )
            })
    };
    col()
        .w_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .child(header)
        .child(contents)
}
