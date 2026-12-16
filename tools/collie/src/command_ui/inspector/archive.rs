use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Weak},
};

use collie::{
    hq::{Agent, Provider, archive::Archive},
    worker::Connection,
};
use rune::{
    El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input,
};

use super::Panel;
use crate::{
    State,
    command_ui::{navigation, rename},
    theme,
    ui::{
        chrome_button, color, controls::target_size, font, label, relative_age, unix_time,
        with_availability,
    },
};

const SEARCH: &str = "archive-search";
const SCROLL: &str = "inspector-archive-scroll";

#[derive(Default)]
pub(super) struct View {
    query: TextEdit,
    provider: Option<Provider>,
    choice: Option<(String, String)>,
    hidden: bool,
    filters_open: bool,
    matches: RefCell<Matches>,
    scroll: crate::ui::controls::ListViewport,
}

#[derive(Default)]
struct Matches {
    names: BTreeMap<String, String>,
    snapshot: Weak<Archive>,
    query: String,
    provider: Option<Provider>,
    hidden: bool,
    rows: Rc<[usize]>,
}

fn rows(s: &State) -> Rc<[usize]> {
    let view = &s.command.inspector.archive;
    let snapshot = Arc::downgrade(&s.archive);
    let names = if view.query.text.trim().is_empty() {
        BTreeMap::new()
    } else {
        crate::servers::search_names(s)
    };
    let mut matches = view.matches.borrow_mut();
    if !Weak::ptr_eq(&matches.snapshot, &snapshot)
        || matches.names != names
        || matches.query != view.query.text
        || matches.provider != view.provider
        || matches.hidden != view.hidden
    {
        *matches = Matches {
            snapshot,
            query: view.query.text.clone(),
            provider: view.provider,
            hidden: view.hidden,
            rows: s
                .archive
                .filter_with_servers(&view.query.text, view.provider, view.hidden, &names)
                .into(),
            names,
        };
    }
    Rc::clone(&matches.rows)
}

fn row_key(id: &str) -> String {
    format!("archive-row/{id}")
}

fn browse_from_top(s: &mut State, tx: &mut Tx) {
    s.pending_resume = None;
    let archive = &mut s.command.inspector.archive;
    let had_choice = archive.choice.take().is_some();
    if had_choice || archive.scroll.offset() > 0.0 {
        tx.scroll_to_y(SCROLL, 0.0);
    }
}

fn change_provider(s: &mut State, tx: &mut Tx, provider: Option<Provider>) {
    s.command.inspector.archive.provider = provider;
    s.command.inspector.archive.filters_open = false;
    browse_from_top(s, tx);
    if !tx.touch_tap() {
        tx.focus(SEARCH, false);
    }
}

fn toggle_hidden(s: &mut State, tx: &mut Tx) {
    let view = &mut s.command.inspector.archive;
    view.hidden = !view.hidden;
    s.command.inspector.archive.filters_open = false;
    browse_from_top(s, tx);
    if !tx.touch_tap() {
        tx.focus(SEARCH, false);
    }
}

fn set_hidden(s: &mut State, tx: &mut Tx, id: &str, at: u64, hidden: bool) {
    let Some(worker) = &s.hq_worker else {
        return;
    };
    match worker.set_archive_visibility(id, hidden, at) {
        Ok(()) => tx.focus(SEARCH, false),
        Err(error) => navigation::set_feedback(s, error.to_string(), tx),
    }
}

fn active(s: &State, rows: &[usize]) -> Option<usize> {
    let view = &s.command.inspector.archive;
    let agent = |index| &s.archive.agents[index];
    view.choice
        .as_ref()
        .filter(|(query, _)| query == &view.query.text)
        .and_then(|(_, id)| {
            rows.iter()
                .position(|&index| &agent(index).id == id && agent(index).archive_ready())
        })
        .or_else(|| rows.iter().position(|&index| agent(index).archive_ready()))
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if super::leave_archive_or_git(s, event, tx) {
        return true;
    }
    if event.mods != Default::default()
        || !matches!(
            event.key,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Enter
        )
    {
        return false;
    }
    let rows = rows(s);
    let Some(current) = active(s, &rows) else {
        tx.live_only();
        return true;
    };
    if event.key == Key::Enter {
        if !tx.key_repeat() {
            if s.hq_worker.is_none() {
                navigation::set_feedback(
                    s,
                    "Archive actions are available when HQ reconnects.".into(),
                    tx,
                );
                return true;
            }
            let agent = &s.archive.agents[rows[current]];
            let id = agent.id.clone();
            if let Some(at) = agent.archived_at {
                if agent.archive_hidden {
                    set_hidden(s, tx, &id, at, false);
                } else {
                    s.resume_agent(&id, at);
                }
            }
        }
        return true;
    }
    let steps = if matches!(event.key, Key::PageUp | Key::PageDown) {
        s.command.inspector.archive.scroll.page(rows.len())
    } else {
        1
    };
    let ready = |&index: &usize| s.archive.agents[rows[index]].archive_ready();
    let next = if matches!(event.key, Key::Down | Key::PageDown) {
        (current + 1..rows.len()).filter(ready).take(steps).last()
    } else {
        (0..current).rev().filter(ready).take(steps).last()
    };
    let Some(next) = next else {
        tx.live_only();
        return true;
    };
    s.pending_resume = None;
    let id = s.archive.agents[rows[next]].id.clone();
    tx.scroll_into_view_in(SCROLL, row_key(&id));
    let view = &mut s.command.inspector.archive;
    view.choice = Some((view.query.text.clone(), id));
    true
}

pub(super) fn has_visible_ages(s: &State) -> bool {
    super::Pane::Inspector.visible(s)
        && s.command.inspector.panel == Panel::Archive
        && !s.review.open
        && !s.today.open
        && !s.epic.open
        && !s.show_notifications
        && s.archive.agents.iter().any(|agent| {
            agent.archived_at.is_some()
                && agent.archive_hidden == s.command.inspector.archive.hidden
        })
}

fn card(s: &State, agent: &Agent, selected: bool, now: u64, touch: bool) -> El {
    let age = agent.archived_at.and_then(|at| relative_age(at, now));
    let provider = match crate::servers::label(s, &agent.target) {
        Some(server) => format!("{server} · {}", agent.provider_name()),
        None => agent.provider_name().to_owned(),
    };
    let mut card = col()
        .role("listitem")
        .label(format!("{} · {provider}", agent.title))
        .w_full()
        .gap(6.0)
        .padding(8.0)
        .radius(5.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::CHROME))
        .children(selected.then(|| {
            el().key(format!("archive-selection/{}", agent.id))
                .pin(Some(0.0), Some(8.0), None, Some(8.0))
                .w(2.0)
                .radius(1.0)
                .fill(color(theme::ACCENT))
                .a11y_hidden()
        }))
        .child(
            row()
                .w_full()
                .gap(5.0)
                .items_center()
                .child(label(&provider).min_w(0.).truncate().help_when_truncated(&provider))
                .child(el().grow(1.0))
                .children(age.as_deref().map(label)),
        )
        .child(
            text(&agent.title)
                .font(font(13.0, 600.0))
                .color(color(theme::TEXT))
                .truncate()
                .help_when_truncated(&agent.title),
        );
    if !agent.cwd.is_empty() {
        card = card.child(
            text(&agent.cwd)
                .font(font(10.5, 450.0).mono())
                .color(color(theme::MUTED))
                .truncate()
                .help_when_truncated(&agent.cwd),
        );
    }
    if let Some(standing) = &agent.standing {
        card = card.child(
            label(&standing.summary)
                .key(format!("archived-standing/{}", agent.id))
                .truncate()
                .help_when_truncated(&standing.summary),
        );
    }
    if let Some(wait) = s.archive.waits.get(&agent.id) {
        card = card.child(
            label(format!(
                "{} · {}",
                if wait.ready { "Ready" } else { "Parked" },
                wait.note
            ))
            .key(format!("archived-wait/{}", agent.id))
            .truncate()
            .help_when_truncated(&wait.note),
        );
    }
    if let Some(at) = agent.archived_at.filter(|_| {
        agent.archive_has_cleanup
            || agent.archive_can_cleanup
                && agent.archive_ready()
                && crate::ui::terminal_for(s, &agent.target).is_none()
    }) {
        let id = agent.id.clone();
        let history = agent.archive_has_cleanup;
        card = card.child(
            row().child(with_availability(
                chrome_button(
                    &format!("archive-cleanup/{id}"),
                    if history {
                        "Cleanup results"
                    } else {
                        "Clean up worktree…"
                    },
                    false,
                    move |s, tx| {
                        if history {
                            crate::task_cleanup_ui::open_history(s, &id, at, tx);
                        } else {
                            crate::task_cleanup_ui::open_archived(s, &id, at, tx);
                        }
                    },
                )
                .press_on_return()
                .h(target_size(touch, 24.0)),
                s.hq_worker.is_some()
                    && (history || matches!(s.snapshot.connection, Connection::Online(_))),
            )),
        );
    }
    card = card.children(crate::task_cleanup_ui::recovery_button(s, agent, touch));
    if agent.archive_cleaning {
        return card.child(label("Finishing cleanup…"));
    }
    if agent.starting {
        return card.child(label("Starting…"));
    }
    let hidden = agent.archive_hidden;
    let Some(archived_at) = agent.archived_at else {
        return card;
    };
    let visibility = {
        let id = agent.id.clone();
        with_availability(
            chrome_button(
                &format!("archive-visibility/{id}"),
                if hidden { "Restore to Archive" } else { "Hide" },
                false,
                move |s, tx| set_hidden(s, tx, &id, archived_at, !hidden),
            )
            .press_on_return()
            .help(if hidden {
                "Show this conversation in Archive and Find"
            } else {
                "Move this conversation to Hidden"
            })
            .h(target_size(touch, 26.0))
            .min_w(target_size(touch, 0.0)),
            s.hq_worker.is_some(),
        )
    };
    if hidden {
        return card.child(row().w_full().child(visibility));
    }
    let id = agent.id.clone();
    let name_id = id.clone();
    let online = s.hq_worker.is_some();
    card.child(
        row()
            .w_full()
            .flex_wrap()
            .gap(6.0)
            .child(with_availability(
                chrome_button(
                    &format!("agent-resume/{}", agent.id),
                    "Resume",
                    false,
                    move |s, _| s.resume_agent(&id, archived_at),
                )
                .press_on_return()
                .h(target_size(touch, 26.0))
                .min_w(target_size(touch, 0.0))
                .px(6.0),
                online,
            ))
            .child(with_availability(
                chrome_button(
                    &format!("agent-rename/{}", agent.id),
                    "Rename",
                    false,
                    move |s, tx| rename::agent(s, &name_id, tx),
                )
                .press_on_return()
                .h(target_size(touch, 26.0))
                .min_w(target_size(touch, 0.0))
                .px(6.0),
                online,
            ))
            .child(visibility),
    )
}

pub(super) fn view(s: &State, height: f32, touch: bool) -> El {
    let archive = &s.command.inspector.archive;
    let cards = rows(s);
    let active = active(s, &cards);
    let mut stack = col().w_full().grow(1.0).min_h(0.0);
    let mut scroller = col()
        .key(SCROLL)
        .role("list")
        .label("Archived conversations")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset(archive.scroll.observe());
    let mut query = text_input(&archive.query, font(12.0, 450.0))
        .key(SEARCH)
        .role("searchbox")
        .label("Search archived agent sessions")
        .controls(SCROLL)
        .single_line()
        .align_y(rune::Align::Center)
        .min_w(0.0)
        .grow(1.0)
        .h(target_size(touch, 31.0))
        .px(8.0)
        .radius(4.0)
        .fill(color(theme::FIELD))
        .color(color(theme::TEXT))
        .placeholder("Search archive…", color(theme::MUTED))
        .on_edit(|s: &mut State| &mut s.command.inspector.archive.query)
        .on_input_change(browse_from_top)
        .on_input_key(input_key);
    if let Some(active) = active {
        query = query.active_descendant(row_key(&s.archive.agents[cards[active]].id));
    }
    let mut controls = col()
        .key("archive-filters")
        .w_full()
        .px(10.0)
        .pb(10.0)
        .gap(7.0);
    let mut filters = row().w_full().flex_wrap().gap(5.0).items_center();
    for (provider, key, title) in [
        (None, "archive-all", "All"),
        (Some(Provider::Claude), "archive-claude", "Claude"),
        (Some(Provider::Codex), "archive-codex", "Codex"),
    ] {
        let selected = archive.provider == provider;
        filters = filters.child(
            chrome_button(key, title, selected, move |s, tx| {
                change_provider(s, tx, provider)
            })
            .press_on_return()
            .checked(selected)
            .preserve_focus_on_press(touch)
            .grow(1.0)
            .h(target_size(touch, 25.0))
            .min_w(target_size(touch, 0.0))
            .px(6.0),
        );
    }
    if archive.hidden || s.archive.visible.len() != s.archive.agents.len() {
        filters = filters.child(
            chrome_button("archive-hidden", "Hidden", archive.hidden, toggle_hidden)
                .press_on_return()
                .checked(archive.hidden)
                .preserve_focus_on_press(touch)
                .h(target_size(touch, 25.0))
                .min_w(target_size(touch, 0.0))
                .px(6.0)
                .help(if archive.hidden {
                    "Show the main archive"
                } else {
                    "Show hidden conversations"
                }),
        );
    }
    controls = controls.child(filters);
    if cards
        .iter()
        .any(|&index| crate::archive_retention_ui::eligible(&s.archive.agents[index]))
    {
        controls = controls.child(
            row().child(with_availability(
                chrome_button("archive-hide-older", "Hide older…", false, |s, tx| {
                    crate::archive_retention_ui::open(s, rows(s).to_vec(), tx);
                })
                .press_on_return()
                .h(target_size(touch, 25.0))
                .min_w(target_size(touch, 0.0)),
                s.hq_worker.is_some(),
            )),
        );
    }
    // Keep room for a whole action above the IME. Let filters scroll
    // with the cards first, then the search field on the shortest screens.
    let short = touch && height < 380.0;
    let search = row()
        .key("archive-query-row")
        .w_full()
        .items_center()
        .gap(5.0)
        .px(10.0)
        .pt(if short { 4.0 } else { 10.0 })
        .pb(if short { 4.0 } else { 7.0 })
        .child(crate::ui::controls::search_field(
            query,
            (!archive.query.text.is_empty()).then(|| {
                crate::ui::controls::clear_search("archive-clear", SEARCH, touch, |s, tx| {
                    s.command.inspector.archive.query.clear();
                    browse_from_top(s, tx);
                })
            }),
            target_size(touch, 31.),
            touch,
        ))
        .children(short.then(|| {
            let caption = match (archive.hidden, archive.provider) {
                (true, _) => "Hidden",
                (_, Some(Provider::Claude)) => "Claude",
                (_, Some(Provider::Codex)) => "Codex",
                _ => "Filters",
            };
            chrome_button(
                "archive-toggle-filters",
                caption,
                archive.filters_open,
                |s, tx| {
                    let view = &mut s.command.inspector.archive;
                    view.filters_open = !view.filters_open;
                    tx.scroll_to_instant(SCROLL, 0.0, 0.0);
                },
            )
            .expanded(archive.filters_open)
            .label(format!("Archive filters and actions · {caption}"))
            .preserve_focus_on_press(true)
            .h(44.0)
            .min_w(44.0)
        }));
    if touch && height < 244.0 {
        scroller = scroller.child(search);
    } else {
        stack = stack.child(search);
    }
    if short {
        scroller = scroller.children(archive.filters_open.then_some(controls));
    } else {
        stack = stack.child(controls);
    }
    let has_snapshot =
        s.archive_loaded.is_some() || (s.attention_loaded && s.attention.archive_version.is_none());
    if !has_snapshot {
        let error = s.archive_error.as_deref().or(s.hq_error.as_deref());
        let status = if let Some(error) = error {
            label("Archive unavailable").help(error)
        } else {
            label("Loading archived conversations…")
        };
        return stack.child(scroller.child(status.px(10.0).wrap()));
    }
    if cards.is_empty() {
        return stack.child(
            scroller.child(
                label(
                    if archive.query.text.trim().is_empty() && archive.provider.is_none() {
                        if archive.hidden {
                            "No hidden conversations"
                        } else {
                            "No archived agents"
                        }
                    } else {
                        "No matches"
                    },
                )
                .px(10.0),
            ),
        );
    }
    let now = unix_time();
    let keys = Rc::clone(&cards);
    let entries = col()
        .key("archive-rows")
        .w_full()
        .gap(6.0)
        .px(10.0)
        .pb(10.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            cards.len(),
            if touch { 126.0 } else { 108.0 },
            move |s: &State, index| row_key(&s.archive.agents[keys[index]].id).into(),
            move |s: &State, index| {
                card(
                    s,
                    &s.archive.agents[cards[index]],
                    active == Some(index),
                    now,
                    touch,
                )
            },
        )
        .virtual_overscan(1.0, 0.5);
    stack.child(scroller.child(entries))
}
