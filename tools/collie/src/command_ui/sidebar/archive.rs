use std::{path::Path, sync::Arc};

use super::{pt, touch_target};
use collie::hq::Agent;
use rune::{El, GrowthSpec, Tx, col, el, row, text};

use super::{AGENTS, CommandView, GROUP_ROW};
use crate::command_ui::{
    Group, group_text,
    order::{GROUP_GAP, LINE_HEIGHT, ROW_GAP},
    task_row::{AGE_WIDTH, MARK_WIDTH, NUMBER_WIDTH},
};
use crate::{
    State, theme,
    ui::{color, font, relative_age, unix_time, with_availability},
};

pub(super) const TOGGLE: &str = "sidebar-archive-toggle";
pub(super) const ROW: &str = "sidebar-archive/";
// The archive reads as one more group under the agents: Settled's heading, one-line
// rows, and the agent list's spacing.
const HEIGHT: f32 = LINE_HEIGHT;

pub(super) fn wanted_height(s: &State, touch: bool) -> f32 {
    let count = count(s);
    if count == 0 {
        return 0.0;
    }
    let heading = GROUP_GAP + touch_target(touch, GROUP_ROW);
    if s.command.preferences.sidebar_archive_open {
        heading
            + ROW_GAP
            + count as f32 * touch_target(touch, HEIGHT)
            + (count - 1) as f32 * ROW_GAP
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

fn item(s: &State, agent: &Agent, now: u64, show_folder: bool, touch: bool) -> El {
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
    let note = if agent.archive_cleaning {
        Some("Finishing cleanup…")
    } else if agent.starting {
        Some("Resuming…")
    } else {
        location
    };
    let control = row()
        .role("button")
        .label(format!("Resume {}", agent.title))
        .help(format!("{} · {}", agent.provider_name(), agent.cwd))
        .focusable(true)
        .on_press_tx(crate::journal::press(
            "sidebar-archive",
            move |s: &mut State, _| {
                if let Some(at) = archived_at {
                    s.resume_agent(&id, at);
                }
            },
        ))
        .w_full()
        .h(touch_target(touch, HEIGHT))
        .pl(4.0)
        .pr(9.0)
        .gap(5.0)
        .radius(5.0)
        .items_center()
        .hover(color(theme::CHROME))
        .focus_ring(1.0, 0.0, color(theme::LINK));
    let available = agent.archive_ready() && s.hq_worker.is_some();
    if touch {
        // A drawer can be narrower than the desktop rail. Put metadata below
        // the title so similarly named tasks remain distinguishable.
        let details = [Some(agent.provider_name()), note, age.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let content = col()
            .min_w(0.0)
            .grow(1.0)
            .gap(2.0)
            .child(
                text(&agent.title)
                    .font(font(pt(12.0), 500.0))
                    .color(color(theme::TEXT))
                    .truncate(),
            )
            .child(
                text(&details)
                    .font(font(pt(10.5), 400.0))
                    .color(color(theme::MUTED))
                    .truncate(),
            );
        return with_availability(control.child(content), available);
    }
    let control = control
        // The agent rows' columns: no number, the mark, the title, then the age.
        .child(el().w(NUMBER_WIDTH))
        .child(
            text("▱")
                .w(MARK_WIDTH)
                .font(font(pt(12.0), 500.0).mono())
                .color(color(theme::MUTED)),
        )
        .child(
            text(&agent.title)
                .font(font(pt(12.0), 400.0))
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .color(color(theme::MUTED))
                .truncate()
                .help_when_truncated(&agent.title),
        )
        .children(note.map(|note| {
            text(note)
                .key(format!("archived-task-note/{}", agent.id))
                .font(font(pt(10.5), 400.0))
                .color(color(theme::secondary_text(false)))
                .help_when_truncated(note)
                .max_w(pt(96.0))
                .truncate()
        }))
        .child(row().w(AGE_WIDTH).justify_end().children(age.map(|age| {
            text(age)
                .font(font(pt(10.0), 450.0).mono())
                .color(color(theme::MUTED))
        })));
    with_availability(control, available)
}

pub(super) fn view(s: &State, width: f32, touch: bool) -> Option<El> {
    let count = count(s);
    if count == 0 {
        return None;
    }
    let open = s.command.preferences.sidebar_archive_open;
    let header = group_text(
        if open { "▾ Archived" } else { "▸ Archived" },
        Some(count),
        Group::Settled.tone(),
    )
    .key(TOGGLE)
    .h(touch_target(touch, GROUP_ROW))
    .role("button")
    .label(format!("Archived, {count}"))
    .expanded(open)
    .focusable(true)
    .on_press_tx(crate::journal::press(
        "archive-toggle",
        move |s: &mut State, tx| set_open(s, !open, tx),
    ));
    let mut section = col()
        .key("sidebar-archive-section")
        .w_full()
        .gap(ROW_GAP)
        .pt(GROUP_GAP)
        .child(header);
    if open {
        let now = unix_time();
        let show_folder = width >= 230.0;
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
                    touch_target(touch, HEIGHT),
                    move |s: &State, row| format!("{ROW}{}", s.archive.agents[keys[row]].id).into(),
                    move |s: &State, row| {
                        item(
                            s,
                            &s.archive.agents[positions[row]],
                            now,
                            show_folder,
                            touch,
                        )
                    },
                ),
        );
    }
    Some(section)
}
