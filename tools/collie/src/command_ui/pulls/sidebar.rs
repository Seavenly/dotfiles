use crate::command_ui::sidebar::pt;
use collie::{
    backend::Target,
    review::{Overview, Pull},
};
use rune::{El, Key, KeyEvent, Tx, col, el, row, text};

use crate::{
    State,
    review_ui::PullStatus,
    theme,
    ui::{chrome_button, color, font, label},
};

use super::{
    Scope, github, present_task_pr, preview_task, prioritized_keys, references, restore_preview,
    reveal_row, show_task_pr,
};

pub(in crate::command_ui) const SIDEBAR_ROW: &str = "sidebar-pr/";
pub(in crate::command_ui) const SIDEBAR_MORE: &str = "sidebar-pr-more/";
const SIDEBAR_LIMIT: usize = 4;
const ROW_HEIGHT: f32 = pt(23.0);
const ROW_GAP: f32 = 1.0;

struct Entry<'a> {
    key: &'a str,
    pull: Option<&'a Pull>,
    cached: Option<&'a Overview>,
}

fn entries<'a>(s: &'a State, target: &Target) -> Vec<Entry<'a>> {
    let scope = Scope::Task(target.clone());
    let refs = references(s, &scope);
    let view = &s.command.inspector.pulls;
    let feed = s.review.feed();
    prioritized_keys(s, &refs)
        .into_iter()
        .filter_map(|key| {
            let pull = feed.pulls.iter().find(|pull| pull.key == key);
            view.known_open(key)
                .unwrap_or(pull.is_some())
                .then_some(Entry {
                    key,
                    pull,
                    cached: view.saved(key).and_then(|entry| entry.data.as_deref()),
                })
        })
        .collect()
}

fn row_key(target: &Target, key: &str) -> String {
    format!("{SIDEBAR_ROW}{}/{key}", target.block)
}

pub(in crate::command_ui) fn sidebar_rows(s: &State, target: &Target) -> Option<El> {
    let open = entries(s, target);
    if open.is_empty() {
        return None;
    }
    let selected = s
        .command
        .inspecting_pulls()
        .then(|| {
            s.command
                .inspector
                .pulls
                .selected
                .as_ref()
                .and_then(|(scope, key)| {
                    matches!(scope, Scope::Task(owner) if owner == target).then_some(key.as_str())
                })
        })
        .flatten();
    let mut rows = col().grow(1.0).min_w(0.0).gap(ROW_GAP);
    for &Entry { key, pull, cached } in open.iter().take(SIDEBAR_LIMIT) {
        let wait = s
            .attention
            .waits
            .iter()
            .find(|wait| &wait.target == target && wait.pr.as_deref() == Some(key));
        let title = pull
            .map(|pull| pull.title.as_str())
            .or_else(|| cached.map(|cached| cached.title.as_str()))
            .unwrap_or(key);
        let reference = key.rsplit_once('#').map_or(key, |(_, number)| number);
        let status = pull.map(PullStatus::new);
        let summary = status.as_ref().map(|status| {
            status
                .command_attention()
                .map_or_else(|| status.compact_verdict().0, |(text, _)| text)
        });
        let mut description = format!("{key} · {title}");
        if let Some(summary) = summary {
            description.push_str(&format!(" · {summary}"));
        }
        if let Some(wait) = wait {
            description.push_str(&format!(" · {}", wait.note));
        }
        let terminal = target.clone();
        let owned = key.to_owned();
        let keyboard = (terminal.clone(), owned.clone());
        rows = rows.child(
            row()
                .key(row_key(target, key))
                .w_full()
                .h(ROW_HEIGHT)
                .px(6.0)
                .gap(5.0)
                .items_center()
                .radius(4.0)
                .role("button")
                .label(format!("Preview {description}"))
                .help(description)
                .focusable(true)
                .focus_ring(1.0, -1.0, color(theme::LINK))
                // These rows sit inside their agent's highlighted block: a light wash
                // over it marks the one shown in the inspector and the one under the pointer.
                .fill(if selected == Some(key) {
                    color(theme::TEXT).alpha(0.1)
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(color(theme::TEXT).alpha(0.06))
                .on_press_tx(crate::journal::press("sidebar-pr", move |s, tx| {
                    open_sidebar_row(s, &terminal, &owned, tx)
                }))
                .on_key(move |s, event, tx| sidebar_key(s, event, tx, &keyboard.0, &keyboard.1))
                .children(
                    status
                        .as_ref()
                        .map(|status| status.mark(&format!("sidebar-pr-mark/{key}"), false)),
                )
                .child(
                    text(format!("#{reference}"))
                        .font(font(pt(10.0), 500.0).mono())
                        .color(color(theme::LINK)),
                )
                .child(
                    text(title)
                        .font(font(pt(11.0), 400.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate()
                        .help_when_truncated(title),
                )
                .children(
                    wait.map(|wait| label(if wait.ready { "✓" } else { "◷" }).help(&wait.note)),
                )
                // How it stands, in words at the row's end, as Herdr's PR rows say it.
                .children(status.as_ref().map(|status| status.words(pt(10.5)))),
        );
    }
    if open.len() > SIDEBAR_LIMIT {
        let terminal = target.clone();
        let keyboard = target.clone();
        rows = rows.child(
            chrome_button(
                &format!("{SIDEBAR_MORE}{}", target.block),
                &format!("{} more open PRs", open.len() - SIDEBAR_LIMIT),
                false,
                move |s, tx| {
                    preview_task(s, terminal.clone(), tx);
                },
            )
            .h(ROW_HEIGHT)
            .on_key(move |s, event, tx| more_key(s, event, tx, &keyboard)),
        );
    }
    Some(
        row()
            .key(format!("sidebar-pr-list/{}", target.block))
            .w_full()
            .pl(25.0)
            .pr(6.0)
            .gap(4.0)
            .items_stretch()
            .child(el().w(1.0).fill(color(theme::BORDER)))
            .child(rows),
    )
}

fn open_sidebar_row(s: &mut State, target: &Target, key: &str, tx: &mut Tx) {
    if is_current(s, target, key) {
        show_task_pr(s, target.clone(), key, tx);
    }
}

fn is_current(s: &State, target: &Target, key: &str) -> bool {
    s.snapshot.selected.as_ref() == Some(target)
        && entries(s, target).iter().any(|entry| entry.key == key)
}

fn focus(tx: &mut Tx, key: &str) {
    tx.focus_when_shown(key, true);
    super::super::sidebar::reveal(key, tx);
}

pub(in crate::command_ui) fn focus_first(s: &mut State, target: &Target, tx: &mut Tx) -> bool {
    let Some(key) = entries(s, target).first().map(|entry| entry.key.to_owned()) else {
        return false;
    };
    s.preview_terminal(target, tx) && focus_preview(s, target, &key, tx)
}

fn focus_preview(s: &mut State, target: &Target, key: &str, tx: &mut Tx) -> bool {
    if !present_task_pr(s, target.clone(), key) {
        return false;
    }
    focus(tx, &row_key(target, key));
    reveal_row(tx, key);
    true
}

fn leave_preview(s: &mut State, focus_key: &str, tx: &mut Tx) {
    focus(tx, focus_key);
    if !restore_preview(s) {
        tx.live_only();
    }
}

fn more_key(s: &mut State, event: &KeyEvent, tx: &mut Tx, target: &Target) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match &event.key {
        Key::Up => previous_from_more(s, target, tx),
        Key::Text(text) if text == "k" => previous_from_more(s, target, tx),
        Key::Left | Key::Escape => {
            leave_preview(s, &format!("block/{}", target.block), tx);
            true
        }
        _ => false,
    }
}

fn previous_from_more(s: &mut State, target: &Target, tx: &mut Tx) -> bool {
    let Some(key) = entries(s, target)
        .get(SIDEBAR_LIMIT - 1)
        .map(|entry| entry.key.to_owned())
    else {
        return false;
    };
    focus_preview(s, target, &key, tx)
}

fn move_focus(s: &mut State, target: &Target, key: &str, direction: isize, tx: &mut Tx) {
    let rows = entries(s, target);
    let Some(index) = rows
        .iter()
        .take(SIDEBAR_LIMIT)
        .position(|entry| entry.key == key)
    else {
        return;
    };
    match index.checked_add_signed(direction) {
        Some(next)
            if next < SIDEBAR_LIMIT
                && let Some(entry) = rows.get(next) =>
        {
            let key = entry.key.to_owned();
            focus_preview(s, target, &key, tx);
        }
        Some(next) if next == SIDEBAR_LIMIT && rows.len() > SIDEBAR_LIMIT => {
            leave_preview(s, &format!("{SIDEBAR_MORE}{}", target.block), tx);
        }
        None => leave_preview(s, &format!("block/{}", target.block), tx),
        _ => tx.live_only(),
    }
}

fn sidebar_key(s: &mut State, event: &KeyEvent, tx: &mut Tx, target: &Target, key: &str) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match &event.key {
        Key::Enter | Key::Right => {
            if !tx.key_repeat() {
                open_sidebar_row(s, target, key, tx);
            }
        }
        Key::Left | Key::Escape => {
            leave_preview(s, &format!("block/{}", target.block), tx);
        }
        Key::Text(text) if text == "h" => {
            leave_preview(s, &format!("block/{}", target.block), tx);
        }
        Key::Up => move_focus(s, target, key, -1, tx),
        Key::Down => move_focus(s, target, key, 1, tx),
        Key::Text(text) if text == "j" || text == "k" => {
            move_focus(s, target, key, if text == "j" { 1 } else { -1 }, tx);
        }
        Key::Text(text) if text == "p" || text == "o" => {
            if !tx.key_repeat() && is_current(s, target, key) {
                if text == "p" && s.review.worker.is_some() {
                    s.open_review_for(key.to_owned(), target.clone(), tx);
                } else {
                    github(s, key, tx);
                }
            }
        }
        _ => return false,
    }
    true
}
