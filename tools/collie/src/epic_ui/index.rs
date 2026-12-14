use std::{collections::HashMap, rc::Rc};

use collie::{
    backend::Target,
    epic::{Entry, Status},
};
use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text};

use super::{CompactPane, EpicView, FOCUS, count, holder_questions, live_driver, pane_title};
use crate::{
    State,
    command_ui::{AgentBadge, CommandView, match_words},
    pane_resize::{self, Edge, Limits},
    theme,
    ui::{chrome_button, color, divider, font, form_field, label, relative_age, unix_time},
};

pub(super) const INPUT: &str = "epic-index-search";
const SCROLL: &str = "epic-index-list";

pub(super) fn owns_focus(key: &str) -> bool {
    matches!(
        key,
        INPUT | SCROLL | "epic-index-clear" | "resize-epic-index"
    ) || key.starts_with("epic-entry/")
}

pub(super) fn limits(compact: bool, story_width: u16) -> Limits {
    Limits {
        edge: Edge::Right,
        default: if compact { 148 } else { 212 },
        min: 120,
        max: 420,
        content_min: 360 + story_width,
    }
}

pub(super) fn width(s: &State, limits: Limits) -> f32 {
    let saved = s.command.epic_index_width().unwrap_or(limits.default);
    s.epic.index_size.size(saved, limits)
}

pub(super) fn divider_handle(limits: Limits) -> El {
    pane_resize::gutter("resize-epic-index", "Resize the epic list", limits.edge)
        .on_drag(move |s: &mut State, gesture, tx| {
            let saved = s.command.epic_index_width().unwrap_or(limits.default);
            if let Some(width) = s.epic.index_size.drag(saved, limits, gesture, tx) {
                CommandView::save_epic_index_width(s, (width != limits.default).then_some(width));
            }
        })
        .on_key(move |s: &mut State, event, tx| {
            let saved = s.command.epic_index_width().unwrap_or(limits.default);
            let Some(width) = s.epic.index_size.keyboard(saved, limits, event) else {
                return false;
            };
            CommandView::save_epic_index_width(s, (width != limits.default).then_some(width));
            tx.instant();
            true
        })
}

#[derive(Default)]
pub(super) struct Search {
    text: TextEdit,
    cursor: Option<String>,
}

fn title<'a>(epic: &'a EpicView, entry: &'a Entry) -> &'a str {
    epic.models
        .get(&entry.key)
        .map_or(entry.title.as_str(), |model| model.entry.title.as_str())
}

pub(super) fn matches(epic: &EpicView) -> Vec<(usize, &Entry)> {
    let query = epic.search.text.text.to_lowercase();
    let words = query.split_whitespace().collect::<Vec<_>>();
    if words.is_empty() {
        return epic.entries().iter().enumerate().collect();
    }
    let mut ranked = epic
        .entries()
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let key = entry.key.to_lowercase();
            let name = title(epic, entry).to_lowercase();
            let driver = entry.holder.as_ref().map_or_else(String::new, |holder| {
                format!("{} {}", holder.provider.name(), holder.title).to_lowercase()
            });
            match_words(
                &words,
                &[(&key, 0, true), (&name, 2, true), (&driver, 7, true)],
            )
            .map(|score| (score, (index, entry)))
        })
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(score, _)| *score);
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

fn key_for(entry: &str) -> String {
    format!("epic-entry/{entry}")
}

fn highlighted(search: &Search, entries: &[(usize, &Entry)]) -> Option<usize> {
    search
        .cursor
        .as_ref()
        .and_then(|key| entries.iter().position(|(_, entry)| &entry.key == key))
        .or_else(|| (!search.text.text.trim().is_empty() && !entries.is_empty()).then_some(0))
}

pub(super) fn focus_search(tx: &mut Tx) {
    tx.focus_when_shown(INPUT, false);
    tx.select_all_text(INPUT);
}

pub(super) fn clear_search(s: &mut State, tx: &mut Tx, only_if_filtered: bool) -> bool {
    if only_if_filtered && s.epic.search.text.text.is_empty() {
        return false;
    }
    s.epic.search = Search::default();
    if let Some(key) = &s.epic.chosen {
        tx.scroll_into_view_in(SCROLL, key_for(key));
    }
    true
}

fn search_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        if crate::system_back::is_back(event) {
            return clear_search(s, tx, true);
        }
        clear_search(s, tx, false);
        if s.compact_layout {
            s.focus_compact_epic_pane(CompactPane::Graph, tx);
        } else {
            tx.focus(FOCUS, false);
        }
        return true;
    }
    if !matches!(event.key, Key::Down | Key::Up | Key::Enter) {
        return false;
    }
    let entries = matches(&s.epic);
    if entries.is_empty() {
        return true;
    }
    let cursor = highlighted(&s.epic.search, &entries);
    if event.key == Key::Enter {
        if !tx.key_repeat() {
            let key = entries[cursor.unwrap_or(0)].1.key.clone();
            s.epic.search.cursor = None;
            s.choose_epic(&key, tx);
        }
    } else {
        let offset = match (cursor, event.key == Key::Down) {
            (Some(index), true) => (index + 1) % entries.len(),
            (Some(index), false) => (index + entries.len() - 1) % entries.len(),
            (None, true) => 0,
            (None, false) => entries.len() - 1,
        };
        let key = entries[offset].1.key.clone();
        tx.scroll_into_view_in(SCROLL, key_for(&key));
        s.epic.search.cursor = Some(key);
    }
    true
}

#[derive(Clone, Copy)]
pub(super) enum Layout {
    Docked { width: f32 },
    Tab { short: bool },
    Drawer { width: f32, tight: bool },
}

impl Layout {
    fn narrow(self) -> bool {
        match self {
            Self::Docked { width } | Self::Drawer { width, .. } => width < 168.0,
            Self::Tab { .. } => false,
        }
    }

    fn tight(self) -> bool {
        matches!(self, Self::Drawer { tight: true, .. })
    }
}

fn card(
    s: &State,
    badges: &HashMap<Target, AgentBadge>,
    entry: &Entry,
    layout: Layout,
    previewed: bool,
) -> El {
    let narrow = layout.narrow();
    let current = Some(&entry.key) == s.epic.chosen.as_ref();
    let emphasized = current || previewed;
    let metadata = color(theme::secondary_text(emphasized));
    let title = title(&s.epic, entry);
    let title_text = || {
        text(title)
            .key(format!("epic-list-title/{}", entry.key))
            .font(font(12.0, if current { 600.0 } else { 500.0 }))
            .color(if current {
                color(theme::TEXT)
            } else {
                metadata
            })
            .min_w(0.0)
            .truncate()
            .help_when_truncated(title)
    };
    let key_text = text(&entry.key)
        .key(format!("epic-list-key/{}", entry.key))
        .font(crate::ui::type_scale::caption().mono())
        .color(color(theme::LINK))
        .truncate()
        .help_when_truncated(&entry.key);
    let key_text = if narrow {
        key_text.grow(1.0)
    } else {
        key_text.max_w(70.0)
    };
    let key = entry.key.clone();
    let counts = s
        .epic
        .models
        .get(&key)
        .map(|model| (count(model, Status::Done), model.entry.total));
    let (done, total) = counts.map_or((None, entry.total), |(done, total)| (Some(done), total));
    let progress = done.map_or_else(|| total.to_string(), |done| format!("{done}/{total}"));
    let age = relative_age(entry.updated, unix_time());
    let driver = live_driver(s, entry);
    let asks = driver.map_or(0, |agent| holder_questions(s, agent).count());
    crate::ui::controls::list_item(col(), emphasized, theme::PANEL)
        .key(key_for(&entry.key))
        .w_full()
        .gap(4.0)
        .px(7.0)
        .py(if layout.tight() { 3.0 } else { 6.0 })
        .role("option")
        .label(if current {
            format!("{title} · Current epic")
        } else {
            title.to_owned()
        })
        .focus_selected(previewed)
        .children(current.then(crate::ui::selection_edge))
        .border(
            1.0,
            if previewed {
                color(theme::LINK)
            } else {
                rune::Color::TRANSPARENT
            },
        )
        .press_on_return()
        .on_press_tx(crate::journal::press(
            "epic-choice",
            move |s: &mut State, tx| {
                s.epic.search.cursor = None;
                s.choose_epic(&key, tx);
            },
        ))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(key_text)
                .children((!narrow).then(|| title_text().grow(1.0)))
                .child(
                    label(progress)
                        .font(font(10.5, 500.0).mono())
                        .color(metadata),
                ),
        )
        .children(narrow.then(title_text))
        .child({
            let progress_label = match done {
                Some(done) => format!("{done} of {total} stories done"),
                None if total == 1 => "Progress pending for 1 story".to_owned(),
                None => format!("Progress pending for {total} stories"),
            };
            let track = el()
                .key(format!("epic-run-progress/{}", entry.key))
                .w_full()
                .h(3.0)
                .radius(2.0)
                .fill(color(if current { theme::FIELD } else { theme::BORDER }))
                .label(progress_label);
            track.children(done.filter(|&done| done > 0 && total > 0).map(|done| {
                el().w_frac((done as f32 / total as f32).min(1.0))
                    .h_full()
                    .radius(2.0)
                    .fill(color(theme::LINK))
            }))
        })
        // A narrow drawer needs a second line for the title. While typing,
        // reserve that line for the match instead of its timestamp.
        .children((!narrow || !layout.tight()).then(|| {
            row()
                .key(format!("epic-list-metadata/{}", entry.key))
                .w_full()
                .h(15.0)
                .gap(5.0)
                .items_center()
                .children(
                    driver
                        .and_then(|holder| badges.get(&holder.target))
                        .map(|badge| {
                            badge.glyph(&format!("epic-index-driver-status/{}", entry.key))
                        }),
                )
                .child(driver.map_or_else(
                    || el().grow(1.0),
                    |agent| {
                        label(&agent.title)
                            .font(crate::ui::type_scale::metadata())
                            .color(metadata)
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0)
                            .help(format!("{} · {}", agent.provider.name(), agent.title))
                    },
                ))
                .children((asks > 0).then(|| {
                    label(if asks == 1 {
                        "1 ask".to_owned()
                    } else {
                        format!("{asks} asks")
                    })
                    .font(font(11.0, 550.0))
                    .color(color(theme::ERROR_TEXT))
                }))
                .children(age.map(|age| {
                    let help = if age == "now" {
                        "Updated just now".into()
                    } else {
                        format!("Updated {age} ago")
                    };
                    label(age)
                        .font(font(10.5, 500.0).mono())
                        .color(metadata)
                        .help(help)
                }))
        }))
}

pub(super) fn view(
    s: &State,
    badges: Rc<HashMap<Target, AgentBadge>>,
    layout: Layout,
    touch: bool,
) -> El {
    let show_heading = matches!(layout, Layout::Docked { .. } | Layout::Tab { short: false });
    let tight = layout.tight();
    let pad = if tight { 2.0 } else { 6.0 };
    let cards = col().w_full().gap(2.0).px(5.0).py(pad);
    let entries = matches(&s.epic);
    let filtered = !s.epic.search.text.text.is_empty();
    let total = s.epic.entries().len();
    let heading = if filtered {
        format!("Epics · {}/{total}", entries.len())
    } else {
        format!("Epics · {total}")
    };
    let size = crate::ui::controls::target_size(touch, 27.0);
    let selected = highlighted(&s.epic.search, &entries);
    let mut query = form_field(&s.epic.search.text)
        .key(INPUT)
        .focus_return(INPUT)
        .role("searchbox")
        .label("Find an epic")
        .controls(SCROLL)
        .placeholder("Find an epic…", color(theme::MUTED))
        .h(size)
        .on_edit(|s: &mut State| &mut s.epic.search.text)
        .on_input_change(|s: &mut State, tx| {
            s.epic.search.cursor = None;
            tx.scroll_to_instant(SCROLL, 0.0, 0.0);
        })
        .on_input_key(search_key);
    if let Some(index) = selected {
        query = query.active_descendant(key_for(&entries[index].1.key));
    }
    let cards = if !entries.is_empty() {
        let indices: Rc<[usize]> = entries.into_iter().map(|(index, _)| index).collect();
        let keys = indices.clone();
        cards
            .growth(GrowthSpec::default())
            .virtual_rows(
                indices.len(),
                if tight {
                    46.0
                } else if layout.narrow() {
                    69.0
                } else {
                    52.0
                },
                move |s: &State, row| key_for(&s.epic.entries()[keys[row]].key).into(),
                move |s: &State, row| {
                    card(
                        s,
                        &badges,
                        &s.epic.entries()[indices[row]],
                        layout,
                        selected == Some(row),
                    )
                },
            )
            .virtual_overscan(1.0, 0.5)
    } else if s.epic.index.is_some() || s.epic.index_error.is_none() {
        use crate::ui::controls::Feedback;
        let message = if s.epic.index.is_none() && s.epic.worker.is_none() {
            Feedback::Empty
                .row("Connect to Collie HQ to see runs.")
                .key("epic-index-offline")
        } else if s.epic.index.is_none() {
            Feedback::Loading.row("Reading runs…")
        } else if s.epic.entries().is_empty() {
            Feedback::Empty.row("No active epic-flow runs")
        } else {
            Feedback::Empty.row("No matching epics")
        };
        cards.child(message)
    } else {
        cards
    };
    col()
        .key("epic-index")
        .h_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .children(show_heading.then(|| {
            pane_title(s, &heading, crate::journal::Panel::Sidebar).key("epic-index-heading")
        }))
        .child(
            row()
                .key("epic-index-filter")
                .px(8.0)
                .py(pad)
                .gap(3.0)
                .child(query.grow(1.0).min_w(0.0))
                .children(filtered.then(|| {
                    chrome_button("epic-index-clear", "×", false, |s, tx| {
                        clear_search(s, tx, false);
                        focus_search(tx);
                    })
                    .size(size, size)
                    // Escape already clears the query. Keep Tab on the first result.
                    .tab_index(-1)
                    .preserve_focus_on_press(true)
                    .label("Clear epic search")
                    .help("Clear epic search")
                })),
        )
        .children(s.epic.index_error.as_deref().map(|error| {
            label("Run list delayed")
                .key("epic-index-status")
                .role("status")
                .label(format!("Run list delayed. {error}"))
                .color(color(theme::WORKING))
                .help(error)
                .px(8.0)
                .pb(6.0)
        }))
        .child(divider())
        .child(
            col()
                .key(SCROLL)
                .role("listbox")
                .label("Matching epics")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(cards),
        )
}
