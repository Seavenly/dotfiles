use std::{collections::HashMap, rc::Rc};

use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text, text_input};
use serde::{Deserialize, Serialize};

use super::native;
use crate::{
    State, theme,
    ui::{button, color, font},
};

const INPUT: &str = "report-outline-query";
const CLOSE: &str = "report-outline-close";
const LIST: &str = "report-outline-sections";
const ROW_HEIGHT: f32 = 26.0;
const LIST_HEIGHT: f32 = 142.0;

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
    sections: Option<Rc<[Section]>>,
    query: TextEdit,
    selected: usize,
    resume_heading: Option<u16>,
}

struct Section {
    heading: Heading,
    caption: String,
    search_text: String,
}

fn sections(mut headings: Vec<Heading>) -> Rc<[Section]> {
    headings.sort_by_key(|heading| heading.index);
    headings.dedup_by_key(|heading| heading.index);
    let mut groups = HashMap::new();
    let mut repeated = HashMap::new();
    let mut ancestors = [None; 6];
    let parents: Vec<_> = headings
        .iter()
        .map(|heading| {
            let level = usize::from(heading.level - 1);
            let parent = ancestors[..level].iter().rev().copied().flatten().next();
            ancestors[level + 1..].fill(None);
            ancestors[level] = Some(heading.title.as_str());
            *groups.entry((heading.title.as_str(), parent)).or_insert(0) += 1;
            *repeated.entry(heading.title.as_str()).or_insert(0) += 1;
            parent
        })
        .collect();
    let mut shown = HashMap::new();
    let captions: Vec<_> = headings
        .iter()
        .zip(parents)
        .map(|(heading, parent)| {
            let title = heading.title.as_str();
            let group = (title, parent);
            let count = groups[&group];
            let mut caption = match parent {
                Some(parent) if repeated[title] > 1 => format!("{title} · {parent}"),
                _ => title.to_owned(),
            };
            if count > 1 {
                let ordinal = shown.entry(group).or_insert(0);
                *ordinal += 1;
                caption.push_str(&format!(" ({ordinal} of {count})"));
            }
            let search_text = format!(
                "{}\n{}",
                title.to_lowercase(),
                parent.unwrap_or("").to_lowercase()
            );
            (caption, search_text)
        })
        .collect();
    headings
        .into_iter()
        .zip(captions)
        .map(|(heading, (caption, search_text))| Section {
            heading,
            caption,
            search_text,
        })
        .collect()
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
                .or_else(|| {
                    self.matches()
                        .nth(self.selected)
                        .map(|(_, entry)| entry.heading.index)
                })
                .or(self.resume_heading),
        }
    }

    fn matches(&self) -> impl Iterator<Item = (usize, &Section)> {
        let terms: Vec<_> = self
            .query
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.sections
            .iter()
            .flat_map(|sections| sections.iter())
            .enumerate()
            .filter(move |(_, section)| terms.iter().all(|term| section.search_text.contains(term)))
    }
}

pub(crate) fn available(s: &State) -> bool {
    s.html.in_review() && super::page_ready(s)
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    show(s, tx, INPUT);
}

pub(super) fn open_from_toolbar(s: &mut State, tx: &mut Tx) {
    let focus = if tx.by_keys() { INPUT } else { CLOSE };
    show(s, tx, focus);
}

fn show(s: &mut State, tx: &mut Tx, focus: &str) {
    if !available(s) {
        return;
    }
    super::keep_report_in_view(s);
    if s.html
        .outline
        .as_ref()
        .is_some_and(|outline| outline.epoch == super::page_epoch())
    {
        tx.focus_when_shown(focus, focus == INPUT);
        return;
    }
    if !native::request_outline() {
        return;
    }
    s.html.tools_open = false;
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
        sections: None,
        query,
        selected: 0,
        resume_heading,
    });
    tx.focus_when_shown(focus, focus == INPUT);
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
    if outline.sections.is_none()
        && let Some(headings) = native::take_outline()
    {
        outline.sections = Some(sections(headings));
        if let Some(index) = outline.resume_heading.take() {
            let position = outline
                .matches()
                .enumerate()
                .find(|(_, (_, section))| section.heading.index == index)
                .map(|(position, (_, section))| (position, section.heading.key()));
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
    let Some((_, section)) = outline
        .matches()
        .find(|(_, entry)| entry.heading.index == index)
    else {
        return;
    };
    native::show_section(&section.heading);
    s.html.outline_memory = Some(outline.memory(Some(index)));
    close(s);
    super::focus_returned_report(s, tx);
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx, row_height: f32) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        return dismiss(s, tx);
    }
    if !matches!(
        event.key,
        Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Enter
    ) {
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
        let index = visible[outline.selected.min(visible.len() - 1)]
            .1
            .heading
            .index;
        if tx.key_repeat() {
            tx.live_only();
        } else {
            jump(s, index, tx);
        }
        return true;
    }
    let page = (LIST_HEIGHT / row_height) as isize;
    let offset = match event.key {
        Key::Down => 1,
        Key::Up => -1,
        Key::PageDown => page,
        Key::PageUp => -page,
        _ => unreachable!("Only outline navigation keys reach this point"),
    };
    let selected = outline
        .selected
        .saturating_add_signed(offset)
        .min(visible.len() - 1);
    if selected != outline.selected {
        tx.scroll_into_view_in(LIST, visible[selected].1.heading.key());
        outline.selected = selected;
    } else {
        tx.live_only();
    }
    true
}

pub(super) fn view(outline: &Outline, touch: bool) -> El {
    let row_height = if touch { 44.0 } else { ROW_HEIGHT };
    let entries: Rc<[usize]> = outline.matches().map(|(index, _)| index).collect();
    let mut query = text_input(&outline.query, font(12.0, 500.0))
        .key(INPUT)
        .role("searchbox")
        .label("Find a report section")
        .controls(LIST)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .h(if touch { 44.0 } else { 27.0 })
        .align_y(rune::Align::Center)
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
        .on_input_key(move |s, event, tx| key(s, event, tx, row_height));
    let active = outline.selected.min(entries.len().saturating_sub(1));
    if let (Some(sections), Some(&index)) = (&outline.sections, entries.get(active)) {
        query = query.active_descendant(sections[index].heading.key());
    }
    let header = row()
        .h(if touch { 48.0 } else { 33.0 })
        .px(8.0)
        .gap(6.0)
        .items_center()
        .child(query)
        .child(
            button(CLOSE, "×", |s, tx| {
                dismiss(s, tx);
            })
            .press_on_return()
            .label("Close report outline")
            .shortcut_hint("Escape")
            .h(if touch { 44.0 } else { 25.0 })
            .min_w(if touch { 44.0 } else { 0.0 })
            .px(8.0),
        );
    let list = col()
        .key(LIST)
        .role("listbox")
        .label("Matching report sections")
        .min_h(0.0)
        .max_h(LIST_HEIGHT)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(7.0)
        .pb(4.0);
    let contents = if let Some(sections) = outline.sections.as_ref().filter(|_| !entries.is_empty())
    {
        let sections = Rc::clone(sections);
        let row_keys = (Rc::clone(&sections), Rc::clone(&entries));
        list.child(
            col()
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    entries.len(),
                    row_height,
                    move |_: &State, row| row_keys.0[row_keys.1[row]].heading.key().into(),
                    move |_: &State, row| {
                        let section = &sections[entries[row]];
                        let heading = &section.heading;
                        let index = heading.index;
                        let label =
                            format!("Heading level {} · {}", heading.level, section.caption);
                        button(&heading.key(), &section.caption, move |s, tx| {
                            jump(s, index, tx)
                        })
                        .press_on_return()
                        .role("option")
                        .label(label)
                        .help_when_truncated(&section.caption)
                        .focus_selected(row == active)
                        .fill(color(if row == active {
                            theme::SELECTED
                        } else {
                            theme::PANEL
                        }))
                        .h(row_height)
                        .w_full()
                        .min_w(0.0)
                        .px(6.0 + f32::from(heading.level - 1) * 10.0)
                        .justify_start()
                    },
                )
                .virtual_overscan(1.0, 0.5),
        )
    } else {
        let status = match &outline.sections {
            None => "Reading report sections…",
            Some(sections) if sections.is_empty() => "This page has no headings.",
            Some(_) => "No matching sections.",
        };
        list.child(
            text(status)
                .font(font(12.0, 500.0))
                .color(color(theme::MUTED))
                .px(7.0)
                .h(25.0),
        )
    };
    col()
        .w_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .child(header)
        .child(contents)
}
