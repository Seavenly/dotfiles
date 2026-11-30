use std::{path::Path, sync::Arc};

use super::pt;
use collie::hq::Agent;
use rune::{El, GrowthSpec, Tx, col, el, row, text};

use super::{AGENTS, CommandView, GROUP_ROW, pane_sizes};
use crate::{
    State, theme,
    ui::{color, font, label, relative_age, unix_time, with_availability},
};

pub(super) const TOGGLE: &str = "sidebar-archive-toggle";
pub(super) const ROW: &str = "sidebar-archive/";
const HEIGHT: f32 = 35.0;
const ROW_GAP: f32 = 2.0;
const SECTION_INSET: f32 = 6.0;
const LIST_GAP: f32 = 3.0;

pub(super) fn wanted_height(s: &State) -> f32 {
    let count = count(s);
    if count == 0 {
        return 0.0;
    }
    let heading = SECTION_INSET + GROUP_ROW;
    if s.command.preferences.sidebar_archive_open {
        heading + LIST_GAP + count as f32 * HEIGHT + (count - 1) as f32 * ROW_GAP
    } else {
        heading
    }
}

pub(super) fn count(s: &State) -> usize {
    s.archive.visible.len()
}

pub(super) fn entries(s: &State) -> impl Iterator<Item = &Agent> {
    s.archive
        .visible
        .iter()
        .map(|&index| &s.archive.agents[index])
}

pub(super) fn set_open(s: &mut State, open: bool, tx: &mut Tx) {
    CommandView::change(s, move |prefs| prefs.sidebar_archive_open = open);
    tx.focus(TOGGLE, false);
    if open {
        tx.scroll_center_in_instant(AGENTS, TOGGLE);
    } else {
        tx.scroll_into_view_in(AGENTS, TOGGLE);
    }
}

fn item(s: &State, agent: &Agent, now: u64, show_folder: bool) -> El {
    let id = agent.id.clone();
    let archived_at = agent.archived_at;
    let age = archived_at.and_then(|closed| relative_age(closed, now));
    let location = show_folder
        .then(|| {
            Path::new(&agent.cwd)
                .file_name()
                .and_then(|part| part.to_str())
        })
        .flatten();
    let detail = location.map_or_else(
        || agent.provider_name().to_owned(),
        |location| format!("{} · {location}", agent.provider_name()),
    );
    let control = row()
        .role("button")
        .label(format!("Resume {}", agent.title))
        .help(format!("{} · {}", agent.provider_name(), agent.cwd))
        .focusable(true)
        .on_press_tx(move |s: &mut State, _| {
            if let Some(at) = archived_at {
                s.resume_agent(&id, at);
            }
        })
        .w_full()
        .h(HEIGHT)
        .px(8.0)
        .gap(6.0)
        .radius(5.0)
        .items_center()
        .hover(color(theme::CHROME))
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .child(
            text("▱")
                .w(14.0)
                .font(font(pt(12.0), 500.0).mono())
                .color(color(theme::MUTED)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(&agent.title)
                        .font(font(pt(12.0), 400.0))
                        .min_w(0.0)
                        .color(color(theme::MUTED))
                        .truncate()
                        .help_when_truncated(&agent.title),
                )
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .items_center()
                        .child(
                            text(if agent.archive_cleaning {
                                "Finishing cleanup…"
                            } else if agent.starting {
                                "Resuming…"
                            } else {
                                &detail
                            })
                            .font(font(pt(10.0), 450.0))
                            .color(color(theme::MUTED))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                        )
                        .children(age.map(|age| {
                            text(age)
                                .font(font(pt(10.0), 500.0).mono())
                                .color(color(theme::MUTED))
                        })),
                ),
        );
    with_availability(control, agent.archive_ready() && s.hq_worker.is_some())
}

pub(super) fn view(s: &State) -> Option<El> {
    let count = count(s);
    if count == 0 {
        return None;
    }
    let open = s.command.preferences.sidebar_archive_open;
    let header = row()
        .key(TOGGLE)
        .role("button")
        .label(format!("Archived, {count}"))
        .expanded(open)
        .focusable(true)
        .on_press_tx(move |s: &mut State, tx| set_open(s, !open, tx))
        .w_full()
        .h(GROUP_ROW)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(5.0)
        .hover(color(theme::CHROME))
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .child(
            text(if open { "▾" } else { "▸" })
                .w(14.0)
                .font(font(pt(11.0), 500.0))
                .color(color(theme::MUTED)),
        )
        .child(label(format!("Archived · {count}")).min_w(0.0).truncate())
        .child(el().grow(1.0));
    let mut section = col().w_full().gap(LIST_GAP).pt(SECTION_INSET).child(header);
    if open {
        let now = unix_time();
        let show_folder = pane_sizes::width(s, pane_sizes::Pane::Sidebar) >= 230.0;
        let positions = Arc::clone(&s.archive.visible);
        let keys = Arc::clone(&positions);
        section = section.child(
            col()
                .key("sidebar-archive-rows")
                .w_full()
                .gap(ROW_GAP)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    positions.len(),
                    HEIGHT,
                    move |s: &State, row| format!("{ROW}{}", s.archive.agents[keys[row]].id).into(),
                    move |s: &State, row| {
                        item(s, &s.archive.agents[positions[row]], now, show_folder)
                    },
                ),
        );
    }
    Some(section)
}
