//! The Today queue, including its inline update history and recent actions.
use collie::today::{self, Decision, EditorSource, Item, SourceKind};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};

use super::{
    HistoryFocus, SKIM, Today, can_open, copy, history_focus, panel_heading, plain_key, prefix_key,
    refs, scroll, section_heading, surface, triage_reference, triage_row_id, warning,
};
use crate::{
    State, theme,
    ui::{chrome_button, color, controls::target_size, font, label, primary_button},
};

const SCROLL: &str = "today-triage-scroll";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum HintFocus {
    #[default]
    Standard,
    InboxRow,
    BriefItem,
    History(HistoryFocus),
}

impl HintFocus {
    pub(super) fn at(today: &Today, focus: &str) -> Self {
        if let Some(history) = HistoryFocus::at(focus) {
            return Self::History(history);
        }
        match today.item_at_focus(focus) {
            Some(item) if item.starts_with('i') && focuses_item_row(focus, item) => Self::InboxRow,
            Some(item) if item.starts_with('b') => Self::BriefItem,
            _ => Self::Standard,
        }
    }
}

fn focuses_item_row(focus: &str, item: &str) -> bool {
    focus == "today-triage" || focus.strip_prefix("triage/") == Some(item)
}

fn item_metadata(item: &Item, inbox_context: bool) -> String {
    let mut metadata = Vec::new();
    if !item.source.is_empty() {
        metadata.push(format!("From {}", item.source));
    }
    if let Some(raised) = &item.raised {
        metadata.push(format!("Raised {raised}"));
    }
    if let Some(due) = &item.due {
        metadata.push(format!("Due {due}"));
    }
    if let Some(line) = item.line.filter(|_| !inbox_context) {
        metadata.push(format!("Line {line}"));
    }
    metadata.join(" · ")
}

impl Today {
    pub(super) fn close_more(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.more_open.as_deref() else { return false };
        let trigger = format!("triage/{id}/more");
        if tx.focused() != Some(&trigger) && !tx.focus_within(&format!("triage/{id}/links")) {
            return false;
        }
        self.more_open = None;
        tx.focus_when_shown(&trigger, tx.by_keys());
        tx.scroll_into_view_in(SCROLL, &trigger);
        true
    }
}

fn triage_item(s: &State, item: &Item, compact: bool, touch: bool) -> El {
    let action_height = target_size(touch, 28.0);
    let saving = s
        .today
        .pending_decision
        .as_ref()
        .and_then(|decision| decision.item.as_ref())
        == Some(&item.id);
    let id = item.id.clone();
    let expanded = s.today.selected.as_ref() == Some(&id);
    let inbox_context = s
        .today
        .snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.inbox_context);
    let metadata = expanded
        .then(|| item_metadata(item, inbox_context))
        .filter(|metadata| !metadata.is_empty());
    let key = format!("triage/{id}");
    let mut accessible_title = if item.reason.is_empty() {
        item.title.clone()
    } else {
        format!("{}, {}", item.title, item.reason)
    };
    if compact && let Some(metadata) = &metadata {
        accessible_title.push_str(", ");
        accessible_title.push_str(metadata);
    }
    let title = text(&item.title)
        .key(format!("{key}/title"))
        .grow(1.0)
        .min_w(0.0)
        .font(font(12.5, if expanded { 630.0 } else { 510.0 }))
        .color(color(if item.tag == "fyi" && !expanded {
            theme::MUTED
        } else {
            theme::TEXT
        }));
    // On the cover display, reserve the whole first line for the title.
    // The owner and reason fit the second line inside a 44-point target.
    let stacked = touch && compact;
    let head = crate::ui::controls::list_item(if stacked { col() } else { row() }, expanded, theme::PANEL)
        .w_full()
        .gap(if stacked { 2.0 } else { 8.0 })
        .px(8.0)
        .py(5.0)
        .min_h(target_size(touch, 27.0))
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .role("button")
        .label(accessible_title)
        .expanded(expanded)
        .key(&key)
        .on_press_tx(crate::journal::press(
            "triage-item",
            move |s: &mut State, tx| {
                s.today.more_open = None;
                s.today.selected = (s.today.selected.as_ref() != Some(&id)).then(|| id.clone());
                if touch && s.today.selected.is_some() {
                    tx.scroll_into_view_in(SCROLL, format!("triage/{id}/actions"));
                }
            },
        ));
    let tag = label(&item.tag)
        .w(46.0)
        .font(font(10.5, 570.0).mono())
        .color(color(match item.tag.as_str() {
            "mine" => theme::ACCENT_TEXT,
            "waiting" => theme::WORKING,
            _ => theme::MUTED,
        }));
    let title = if expanded {
        let title = title.wrap();
        if compact && let Some(metadata) = &metadata {
            title.help(metadata)
        } else {
            title
        }
    } else {
        title.truncate().help_when_truncated(&item.title)
    };
    let status = if saving {
        Some(label("Saving…")
            .font(crate::ui::type_scale::metadata())
            .color(color(theme::WORKING))
            .key(format!("{key}/saving"))
            .role("status"))
    } else {
        (!item.reason.is_empty()).then(|| label(&item.reason)
            .font(font(11.5, 500.0))
            .max_w(112.0)
            .truncate()
            .help_when_truncated(&item.reason)
            .color(color(
                if item.reason == "Due today" || item.reason.starts_with("Overdue") {
                    theme::ERROR_TEXT
                } else if item.reason.starts_with("Due") {
                    theme::WORKING
                } else if item.reason == "New" {
                    theme::DONE
                } else {
                    theme::MUTED
                },
            )))
    };
    let head = if stacked {
        head.child(title.w_full().grow(0.0))
            .child(row().w_full().items_center().child(tag).child(el().grow(1.0)).children(status))
    } else {
        let head = head.child(tag).child(title).children(status);
        if expanded { head.items_start() } else { head.items_center() }
    };
    let mut card = col().key(format!("{key}/card")).w_full().radius(4.0).child(head);
    if expanded {
        card = card.fill(color(theme::CHROME)).child(
            el().key(format!("{key}/selection-mark"))
                .pin(Some(0.0), Some(6.0), None, None)
                .size(2.0, 14.0)
                .radius(1.0)
                .fill(color(theme::ACCENT)),
        );
        let mut details = col()
            .key(format!("{key}/expanded-content"))
            .w_full()
            .gap(4.0)
            .px(8.0)
            .pt(3.0)
            .pb(3.0);
        if !item.text.is_empty() {
            details = details.child(
                copy(&item.text)
                    .key(format!("{key}/description"))
                    .color(color(theme::MUTED))
                    .max_lines(4),
            );
        }
        let source_line = item.line.filter(|_| inbox_context).map(|line| {
            let id = item.id.clone();
            chrome_button(
                &format!("{key}/inbox-line"),
                &format!("Inbox line {line}"),
                false,
                move |s, tx| {
                    s.today.open_source(id.clone(), SourceKind::InboxLine, tx);
                },
            )
            .h(target_size(touch, 22.0))
            .press_on_return()
            .help("Read this line in its original inbox context")
            .disabled(s.today.worker.is_none())
        });
        let mut actions = row()
            .key(format!("{key}/actions"))
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(5.0);
        let can_commit = s
            .today
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.inbox_revision.is_some());
        let done = if can_commit && item.id.starts_with('i') {
            "Done & commit"
        } else {
            "Done today"
        };
        for (name, title, decision) in [
            ("done", done, Decision::Done),
            ("tomorrow", "Tomorrow", Decision::Tomorrow),
            ("week", "Next Monday", Decision::Week),
        ] {
            let id = item.id.clone();
            let click = move |s: &mut State, _: &mut Tx| {
                s.today.change(decision, id.clone());
            };
            let key = format!("{key}/{name}");
            let action = if matches!(decision, Decision::Done) {
                primary_button(&key, title, click)
            } else {
                chrome_button(&key, title, false, click).press_on_return()
            };
            actions = actions.child(action.h(action_height));
        }
        if can_commit && item.id.starts_with('b') {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/keep"),
                    "Keep in inbox",
                    false,
                    move |s, _| {
                        s.today.change(Decision::Keep, id.clone());
                    },
                )
                .press_on_return()
                .h(action_height)
                .help("Add this brief item to the notes inbox and commit it (Shift-K)."),
            );
        }
        let has_source = item.id.starts_with('i') && !item.source.is_empty();
        let can_draft = s.today.snapshot.as_ref().is_some_and(|s| s.notes_cwd.is_some());
        let disclose = touch && compact && (has_source || source_line.is_some() || can_draft);
        let open = s.today.more_open.as_ref() == Some(&item.id);
        if disclose {
            let id = item.id.clone();
            let links = format!("{key}/links");
            let trigger = format!("{key}/more");
            let more = chrome_button(
                &trigger,
                if open { "Less ▴" } else { "More ▾" },
                false,
                move |s, tx| {
                    s.today.more_open = (!open).then(|| id.clone());
                    if !open {
                        tx.scroll_into_view_in(SCROLL, format!("triage/{id}/links"));
                    }
                },
            )
            .label("More triage actions")
            .expanded(open)
            .controls(&links)
            .h(action_height)
            .px(5.0);
            details = details.child(actions.child(more));
            actions = row().key(links).w_full().flex_wrap().items_center().gap(5.0);
        }
        if has_source {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/source"),
                    "Source note",
                    false,
                    move |s, tx| {
                        s.today.open_source(id.clone(), SourceKind::LinkedNote, tx);
                    },
                )
                .press_on_return()
                .h(action_height)
                .help("Open the linked note in Today"),
            );
        }
        let source_line = if compact {
            actions = actions.children(source_line);
            None
        } else {
            source_line
        };
        if can_draft {
            let id = item.id.clone();
            actions = actions.child(
                chrome_button(
                    &format!("{key}/draft-task"),
                    "Draft task…",
                    false,
                    move |s, tx| {
                        s.draft_triage_task(&id, tx);
                    },
                )
                .press_on_return()
                .h(action_height)
                .disabled(s.hq_worker.is_none()),
            );
        }
        let source = if !compact && (metadata.is_some() || source_line.is_some()) {
            Some(
                row()
                    .key(format!("{key}/metadata"))
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .children(metadata.map(|metadata| {
                        label(&metadata)
                            .font(crate::ui::type_scale::metadata())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .help_when_truncated(metadata)
                    }))
                    .children(source_line),
            )
        } else {
            None
        };
        card = card.child(
            details
                .children((!disclose || open).then_some(actions))
                .children(update_history(s, item, &key, touch).map(|history| history.key(format!("{key}/history"))))
                .children(source)
                .children(refs(s, &key, &item.refs, touch).map(|links| links.key(format!("{key}/references")))),
        );
    }
    card
}

fn update_history(s: &State, item: &today::Item, key: &str, touch: bool) -> Option<El> {
    let updates = &item.updates;
    let latest = updates.iter().max_by(|a, b| a.date.cmp(&b.date))?;
    let id = item.id.clone();
    let open = s.today.updates_open.as_ref() == Some(&id);
    let toggle = format!("{key}/update-history");
    let title = if open {
        "Hide updates".into()
    } else if updates.len() == 1 {
        "Read update".into()
    } else {
        format!("{} updates", updates.len())
    };
    let control = chrome_button(&toggle, &title, false, move |s, tx| {
        if s.today.selected.as_ref() == Some(&id) {
            s.today.updates_open = (!open).then(|| id.clone());
            let control = format!("triage/{id}/update-history");
            tx.focus_when_shown(&control, tx.by_keys());
            tx.scroll_into_view_in(SCROLL, &control);
        }
    })
    .press_on_return()
    .expanded(open)
    .controls(format!("{key}/updates"))
    .help(if open {
        "Show the latest update"
    } else {
        "Show the full update history"
    })
    .h(target_size(touch, 24.0))
    .px(6.0);
    let summary = if open {
        row().w_full().child(el().grow(1.0))
    } else {
        update_row(latest, Some(format!("{key}/update-preview")))
    };
    Some(
        col()
            .w_full()
            .gap(3.0)
            .child(summary.items_start().child(control))
            .children(open.then(|| item_updates(key, updates))),
    )
}

fn update_row(update: &today::NoteUpdate, preview: Option<String>) -> El {
    let body = if update.text.is_empty() {
        "(no text)"
    } else {
        &update.text
    };
    let content = copy(body).grow(1.0).min_w(0.0);
    let content = if let Some(key) = preview {
        content.key(key).max_lines(2).help_when_truncated(body)
    } else {
        content
    };
    row()
        .w_full()
        .gap(8.0)
        .child(
            label(&update.date)
                .font(font(10.5, 500.0).mono())
                .w(70.0)
                .truncate(),
        )
        .child(content)
}

fn item_updates(key: &str, updates: &[today::NoteUpdate]) -> El {
    let key = format!("{key}/updates");
    let details = col()
        .w_full()
        .gap(5.0)
        .children(updates.iter().map(|update| update_row(update, None)));
    col()
        .key(&key)
        .label("Inbox update history")
        .w_full()
        .min_h(0.0)
        .max_h(120.0)
        .focusable(true)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_key(move |_: &mut State, event, tx| {
            let amount = match event.key {
                Key::PageUp if plain_key(event) => -1,
                Key::PageDown if plain_key(event) => 1,
                _ => return false,
            };
            tx.scroll_page(&key, amount);
            tx.live_only();
            true
        })
        .child(details)
}

fn triage_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if prefix_key(s, event, tx) {
        return true;
    }
    if !plain_key(event) {
        return false;
    }
    if matches!(event.key, Key::PageUp | Key::PageDown) && !event.mods.shift {
        tx.scroll_page(SCROLL, if event.key == Key::PageDown { 1 } else { -1 });
        tx.live_only();
        return true;
    }
    if event.key == Key::Escape {
        if tx.key_repeat() {
            tx.live_only();
            return true;
        }
        if s.today.close_more(tx) {
            return true;
        }
        let focus = tx.focused().unwrap_or_default();
        if let Some(id) = triage_row_id(focus)
            && s.today.selected.as_deref() == Some(id)
            && s.today.updates_open.as_deref() == Some(id)
        {
            let toggle = format!("triage/{id}/update-history");
            s.today.updates_open = None;
            tx.focus_when_shown(&toggle, true);
            tx.scroll_into_view_in(SCROLL, &toggle);
        } else if s.today.show_history && history_focus(focus) {
            s.today.toggle_history(tx);
            tx.focus_when_shown("today-history", true);
        } else {
            tx.focus("terminal", false);
        }
        return true;
    }
    if event.key == Key::Enter && tx.focused() == Some(SKIM) {
        if !tx.key_repeat() {
            s.today.toggle_skim(tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && let Some(focus) = tx.focused()
        && let Some((item, index)) = triage_reference(focus)
        && s.today.selected.as_deref() == Some(item)
        && let Some(reference) = s
            .today
            .visible_items()
            .into_iter()
            .find(|row| row.id == item)
            .and_then(|row| row.refs.get(index))
            .filter(|reference| can_open(s, reference))
    {
        if !tx.key_repeat() {
            let focus = focus.to_owned();
            s.today_ref(&reference.clone(), &focus, tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && let Some(focus) = tx.focused()
        && let Some(item) = s
            .today
            .action_item(focus)
            .filter(|item| item.starts_with('i'))
        && focuses_item_row(focus, &item)
    {
        if tx.key_repeat() {
            return true;
        }
        s.today.selected = Some(item.clone());
        return s.edit_notes(EditorSource::Inbox { item });
    }
    let letter = match &event.key {
        Key::Up => "k",
        Key::Down => "j",
        Key::Text(letter) if event.mods.shift && letter.eq_ignore_ascii_case("k") => "K",
        Key::Text(letter) if event.mods.shift && letter.eq_ignore_ascii_case("s") => "S",
        Key::Text(letter) => letter.as_str(),
        _ => return false,
    };
    if tx.key_repeat() && matches!(letter, "d" | "s" | "S" | "t" | "w" | "u" | "K" | "f" | "r") {
        return true;
    }
    let focus = tx.focused().unwrap_or_default();
    let item_focused = focus == "today-triage" || triage_row_id(focus).is_some();
    match letter {
        "j" | "k" => s.today.select_next(letter == "j", tx),
        "f" => s.today.toggle_skim(tx),
        "r" => s.today.toggle_history(tx),
        "a" if item_focused => {
            if let Some(id) = s.today.action_item(focus) {
                s.today.selected = Some(id.clone());
                s.draft_triage_task(&id, tx);
            }
        }
        "e" if item_focused => {
            if let Some(id) = s.today.action_item(focus).filter(|id| id.starts_with('i'))
                && s.today
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.inbox_context)
            {
                s.today.selected = Some(id.clone());
                s.today.open_source(id, SourceKind::InboxLine, tx);
            }
        }
        "u" if tx.focused() != Some(SKIM) => {
            let undo = s
                .today
                .snapshot
                .as_ref()
                .and_then(|s| s.triage.as_ref())
                .and_then(|triage| triage.undo.as_ref());
            if let Some(undo) = undo {
                s.today.undo(undo.token.clone(), item_focused, tx);
            }
        }
        "K" if item_focused
            && s.today
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.inbox_revision.is_some()) =>
        {
            if let Some(id) = s.today.action_item(focus).filter(|id| id.starts_with('b')) {
                s.today.selected = Some(id.clone());
                s.today.change(Decision::Keep, id);
            }
        }
        "d" | "s" | "S" | "t" | "w" if item_focused => {
            if let Some(id) = s.today.action_item(focus) {
                let action = match letter {
                    "d" => Decision::Done,
                    "s" | "t" => Decision::Tomorrow,
                    _ => Decision::Week,
                };
                s.today.selected = Some(id.clone());
                s.today.change(action, id);
            }
        }
        _ => return false,
    }
    true
}

fn last_undo(s: &State, triage: &today::Triage, touch: bool) -> Option<El> {
    let undo = triage.undo.as_ref().filter(|_| !s.today.show_history)?;
    let token = undo.token.clone();
    Some(
        chrome_button("today-undo", "Undo", false, move |s, tx| {
            s.today.undo(token.clone(), tx.by_keys(), tx);
        })
        .label(format!("Undo {}", undo.title))
        .h(target_size(touch, 25.0)),
    )
}

fn triage_footer(s: &State, touch: bool, show_hints: bool) -> Option<El> {
    let today = &s.today;
    let (keys, caption): (&str, &[(&str, &str)]) = match (
        today.triage_hint,
        today.snapshot.as_ref(),
    ) {
        (HintFocus::History(HistoryFocus::Toggle), _) if today.show_history => (
            "Return hides recent actions. Escape closes recent actions.",
            &[("↵", "Hide history")],
        ),
        (HintFocus::History(HistoryFocus::Toggle), _) => (
            "Return shows recent actions. Escape focuses the terminal.",
            &[("↵", "Show history")],
        ),
        (HintFocus::History(HistoryFocus::Undo), _) => (
            "Return undoes the focused decision. Escape closes recent actions.",
            &[("↵", "Undo")],
        ),
        (HintFocus::InboxRow, Some(snapshot)) if snapshot.notes_editor => (
            "↑↓ Items  ·  D Done  ·  ↵ Edit  ·  S Tomorrow  ·  ⇧S Next Monday  ·  Esc Terminal",
            &[("↑↓", ""), ("D", "Done"), ("↵", "Edit"), ("S/⇧S", "Snooze")],
        ),
        (HintFocus::BriefItem, Some(snapshot)) if snapshot.inbox_revision.is_some() => (
            "↑↓ Items  ·  D Done  ·  S Tomorrow  ·  ⇧S Next Monday  ·  ⇧K Keep  ·  Esc Terminal",
            &[
                ("↑↓", ""),
                ("D", "Done"),
                ("S/⇧S", "Snooze"),
                ("⇧K", "Keep"),
            ],
        ),
        _ => (
            "↑↓ Items  ·  D Done  ·  S Tomorrow  ·  ⇧S Next Monday  ·  Esc Terminal",
            &[("↑↓", ""), ("D", "Done"), ("S/⇧S", "Snooze")],
        ),
    };
    let escape = if matches!(today.triage_hint, HintFocus::History(_)) && today.show_history {
        "Close recent actions"
    } else {
        "Focus the terminal"
    };
    let hints = if show_hints && s.heading_focus == Some(crate::journal::Panel::Triage) {
        crate::ui::key_hints(s, "today-key-hints", caption, escape).map(|hint| hint.help(keys))
    } else {
        None
    };
    let Some((snapshot, triage)) = s
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref().map(|triage| (snapshot, triage)))
    else {
        return hints;
    };
    if triage.handled == 0 && triage.fyi == 0 && snapshot.inbox_receipt.is_none() {
        return hints;
    }
    let mut controls = row().flex_wrap().gap(5.0).items_center().justify_end();
    if !triage.history.is_empty() {
        let caption = if s.today.show_history {
            "Hide recent actions".to_owned()
        } else {
            format!("{} handled today", triage.handled)
        };
        controls = controls.child(
            chrome_button("today-history", &caption, false, |s, tx| {
                s.today.toggle_history(tx)
            })
            .press_on_return()
            .expanded(s.today.show_history)
            .help("Show recent triage actions and undo individual decisions")
            .h(target_size(touch, 25.0)),
        );
    } else if triage.handled > 0 {
        controls = controls.child(label(format!("{} handled today", triage.handled)));
    }
    if !s.compact_layout {
        controls = controls.children(last_undo(s, triage, touch));
    }
    if let Some(receipt) = &snapshot.inbox_receipt {
        let message = match receipt.action.as_str() {
            "keep" => "Kept in inbox",
            "undo" => "Inbox change undone",
            _ => "Inbox committed",
        };
        controls = controls.child(
            label(message)
                .key("today-inbox-commit")
                .color(color(theme::DONE))
                .help(format!("Commit {}", receipt.commit)),
        );
    }
    if triage.fyi > 0 {
        let (indicator, action) = if s.today.show_skim {
            ("▾", "Hide")
        } else {
            ("▸", "Show")
        };
        let caption = format!("{indicator} {} FYI", triage.fyi);
        controls = controls.child(
            chrome_button(SKIM, &caption, false, |s, tx| s.today.toggle_skim(tx))
                .label(format!("{action} {} informational items", triage.fyi))
                .help("Show or hide Skim (F from a triage row)")
                .expanded(s.today.show_skim)
                .h(target_size(touch, 25.0)),
        );
    }
    Some(
        row()
            .key("today-triage-footer")
            .w_full()
            .flex_wrap()
            .gap(7.0)
            .items_center()
            .justify_end()
            .children(hints.map(|hint| hint.grow(1.0)))
            .child(controls),
    )
}

fn recent_actions(history: &[today::HistoryEntry], touch: bool) -> El {
    let mut content = col()
        .key("today-recent-actions")
        .w_full()
        .gap(6.0)
        .child(section_heading("Recent actions"));
    for entry in history {
        let key = format!("today-history/{}", entry.item);
        let detail = if let Some(oid) = &entry.commit {
            let action = if entry.item.starts_with('b') {
                "Kept in inbox"
            } else {
                "Inbox committed"
            };
            format!("{action} · {}", oid.get(..8).unwrap_or(oid))
        } else {
            entry.snooze_until.as_ref().map_or_else(
                || "Done today".to_owned(),
                |date| format!("Snoozed until {date}"),
            )
        };
        let mut line = row()
            .w_full()
            .gap(8.0)
            .items_center()
            .padding(8.0)
            .radius(5.0)
            .fill(color(theme::CHROME))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(copy(&entry.title))
                    .child(label(detail).wrap()),
            );
        if let Some(token) = &entry.undo_token {
            let token = token.clone();
            line = line.child(
                chrome_button(&key, "Undo", false, move |s, tx| {
                    s.today.undo(token.clone(), tx.by_keys(), tx);
                })
                .press_on_return()
                .label(format!("Undo {}", entry.title))
                .h(target_size(touch, 27.0)),
            );
        }
        content = content.child(line);
    }
    content
}

pub(super) fn view(s: &State, width: f32, touch: bool, scroll_footer: bool, show_hints: bool) -> El {
    let compact = width <= if touch { 440.0 } else { 410.0 };
    let mut header = row()
        .w_full()
        .min_h(target_size(s.compact_layout, 28.0))
        .gap(8.0)
        .items_center()
        .child(panel_heading(
            s,
            if s.today.browsing_history() {
                "Triage today"
            } else {
                "Triage"
            },
            crate::journal::Panel::Triage,
        ));
    let mut content = col()
        .w_full()
        .gap(2.0)
        .py(if s.compact_layout { 1.0 } else { 3.0 });
    if let Some(triage) = s
        .today
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.triage.as_ref())
    {
        let count = triage.items.len() + triage.brief.len();
        if let Some(undo) = super::decision_toast::inline(s, width) {
            header = header.child(undo);
        } else {
            // Keep Undo in the same header after the notification expires.
            // This also keeps it reachable when the footer scrolls off screen.
            let undo = s.compact_layout.then(|| last_undo(s, triage, touch)).flatten();
            let summary = (count > 0 && triage.more > 0 && (undo.is_none() || width >= 320.0))
                .then(|| format!("{} more in inbox", triage.more));
            header = header
                .children(
                    (count > 0).then(|| {
                        label(format!("{count} to look at")).key("today-triage-count")
                            .font(font(11.5, 560.0)).min_w(0.0).shrink().truncate()
                    }),
                )
                .child(el().grow(1.0))
                .children(summary.map(|caption| {
                    label(caption)
                        .key("today-triage-summary")
                        .font(crate::ui::type_scale::metadata())
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .help("Items outside today's triage list")
                }))
                .children(undo);
        }
        if let Some(issue) = &triage.issue {
            content = content.child(warning(issue).key("today-triage-issue"));
        }
        if let Some(issue) = s
            .today
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.inbox_write_issue.as_ref())
        {
            content = content.child(warning(issue).key("today-inbox-write-issue"));
        }
        if s.today.show_history && !triage.history.is_empty() {
            content = content.child(recent_actions(&triage.history, touch));
        }
        if count == 0 && triage.issue.is_none() {
            let message = if triage.had_items {
                "Today's list is complete."
            } else {
                "Nothing needs a look today."
            };
            let message = match triage.more {
                0 => message.to_owned(),
                1 => format!("{message} 1 item remains in the inbox."),
                more => format!("{message} {more} items remain in the inbox."),
            };
            content = content.child(copy(&message).key("today-triage-empty"));
        }
        for item in &triage.items {
            content = content.child(triage_item(s, item, compact, touch));
        }
        if !triage.brief.is_empty() {
            content = content.child(
                section_heading(format!("From the brief · {}", triage.brief.len()))
                    .key("today-triage-brief-heading")
                    .px(8.0)
                    .pt(9.0)
                    .pb(4.0),
            );
            for item in &triage.brief {
                content = content.child(triage_item(s, item, compact, touch));
            }
        }
        if s.today.show_skim && triage.fyi > 0 {
            content = content.child(
                section_heading("Skim").key("today-triage-skim-heading").px(8.0).pt(9.0).pb(4.0),
            );
            for item in &triage.skim {
                content = content.child(triage_item(s, item, compact, touch));
            }
            if triage.fyi > triage.skim.len() {
                content = content.child(
                    label(format!("{} more in the notes inbox", triage.fyi - triage.skim.len()))
                        .key("today-triage-skim-remainder"),
                );
            }
        }
    } else if s.today.pending {
        content = content.child(crate::ui::controls::Feedback::Loading.row("Reading the inbox…").key("today-triage-loading"));
    } else if s.today.snapshot.is_none() {
        use crate::ui::controls::Feedback;
        let status = if s.today.worker.is_none() {
            Feedback::Empty.row("Connect to Collie HQ to read your inbox.")
        } else if let Some(error) = &s.today.error {
            Feedback::Error.row(error)
        } else {
            Feedback::Empty.row("No inbox available.")
        };
        content = content.child(status.key("today-triage-unavailable"));
    }
    // Leave enough room to fully reveal a focused item above the keyboard.
    // The history controls remain reachable after the last item.
    let mut footer = triage_footer(s, touch, show_hints);
    if touch && scroll_footer {
        content = content.children(footer.take());
    }
    surface(s.compact_layout)
        .key("today-triage")
        .focus_return("today-triage")
        .focusable(true)
        .on_key(triage_key)
        .child(header)
        .child(crate::ui::divider())
        .children(s.today.decision_error.as_ref().map(|error| {
            crate::ui::controls::Feedback::Error.text(error).wrap()
                .key("today-triage-error")
                .w_full()
                .max_lines(3)
                .help_when_truncated(error)
        }))
        .child(scroll(SCROLL, content))
        .children(footer)
}
