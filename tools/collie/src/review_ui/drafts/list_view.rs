use std::{borrow::Cow, cell::RefCell, rc::Rc};

use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text, text_input};

use super::{
    Anchor, Excerpt, FILTER, LIST, Note, Page, Panel, SAVE_UNAVAILABLE, Scope,
    archived_conversation, batch, can_undo_delete, close, copy_review_notes, count, current_anchor,
    current_source, draft_action, draft_preview, earlier_source, edit, find_draft, jump, library,
    move_draft, open_conversation, prepare_saved, remove_saved_draft, remove_saved_drafts,
    resume_conversation, selected_report, undo_delete,
};
use crate::{
    State,
    command_ui::navigation,
    theme,
    ui::{color, danger_button, divider, font, label},
};

pub(super) fn row_key(index: usize) -> String {
    format!("review-draft-row/{index}")
}

#[derive(Default)]
pub(super) struct SearchCache(RefCell<SearchData>);

#[derive(Default)]
struct SearchData {
    results: Option<SearchResults>,
    contents: SearchContents,
}

#[derive(Default)]
struct SearchContents {
    revision: u64,
    library: bool,
    texts: Vec<Option<String>>,
}

impl SearchContents {
    fn prepare(&mut self, key: &SearchKey, count: usize) {
        if (self.revision, self.library, self.texts.len()) != (key.revision, key.library, count) {
            self.revision = key.revision;
            self.library = key.library;
            self.texts.clear();
            self.texts.resize_with(count, || None);
        }
    }

    fn matches(&mut self, index: usize, note: &Note, terms: &[String]) -> bool {
        let text = self.texts[index].get_or_insert_with(|| search_text(note, self.library));
        terms.iter().all(|term| text.contains(term))
    }
}

struct SearchResults {
    key: SearchKey,
    indices: Rc<[usize]>,
}

#[derive(PartialEq, Eq)]
struct SearchKey {
    revision: u64,
    query: String,
    library: bool,
    scope: Option<Scope<'static>>,
    report: Option<String>,
}

impl SearchKey {
    fn new(s: &State, panel: &Panel) -> Self {
        let (scope, report) = if panel.library {
            (None, None)
        } else {
            let scope = super::draft_scope(s)
                .map(|scope| Scope::new(Cow::Owned(scope.key.into_owned()), scope.previous_key));
            (scope, selected_report(s).map(str::to_owned))
        };
        Self {
            revision: s.review.draft_revision,
            query: panel
                .filter
                .as_ref()
                .map_or_else(String::new, |input| input.text.clone()),
            library: panel.library,
            scope,
            report,
        }
    }

    fn includes(&self, note: &Note) -> bool {
        self.library
            || super::matches_report(&note.anchor, self.report.as_deref())
            || self
                .scope
                .as_ref()
                .is_some_and(|scope| scope.contains(&note.anchor.pr))
    }
}

fn matching_indices(s: &State, panel: &Panel) -> Rc<[usize]> {
    let key = SearchKey::new(s, panel);
    let mut cache = panel.search.0.borrow_mut();
    if let Some(last) = cache.results.as_ref().filter(|last| last.key == key) {
        return last.indices.clone();
    }
    let terms: Vec<_> = key
        .query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let notes = &s.command.review_drafts().0;
    if !terms.is_empty() {
        cache.contents.prepare(&key, notes.len());
    }
    let indices: Rc<[usize]> = notes
        .iter()
        .enumerate()
        .filter(|(_, note)| key.includes(note))
        .filter_map(|(index, note)| {
            (terms.is_empty() || cache.contents.matches(index, note, &terms)).then_some(index)
        })
        .collect();
    cache.results = Some(SearchResults {
        key,
        indices: indices.clone(),
    });
    indices
}

fn search_text(note: &Note, library: bool) -> String {
    let source = note
        .anchor
        .excerpt
        .as_ref()
        .map(Excerpt::text)
        .or(note.source_context.as_deref())
        .unwrap_or_default();
    format!(
        "{} {} {} {} {source}",
        if library {
            library::context(&note.anchor)
        } else {
            String::new()
        },
        note.heading(),
        note.conversation
            .as_ref()
            .map_or("", |conversation| conversation.label.as_str()),
        note.body,
    )
    .to_lowercase()
}

pub(super) fn listed_notes<'a>(
    s: &'a State,
    panel: &Panel,
) -> impl Iterator<Item = &'a Note> + use<'a> {
    let indices = matching_indices(s, panel);
    let notes = &s.command.review_drafts().0;
    (0..indices.len()).map(move |position| &notes[indices[position]])
}

fn note_count(s: &State, panel: &Panel) -> usize {
    if panel.library {
        s.command.review_drafts().0.len()
    } else {
        count(s)
    }
}

fn activate_list(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(panel) = s
        .review
        .draft_panel
        .as_ref()
        .filter(|_| tx.focused() == Some(LIST))
    else {
        return false;
    };
    if event.is_command('c') {
        return navigate(s, ListKey::Copy, tx);
    }
    if event.edit_command() == Some('z') && !event.mods.shift && can_undo_delete(s) {
        if tx.key_repeat() {
            tx.live_only();
        } else {
            undo_delete(s, tx);
        }
        return true;
    }
    if event.mods != Default::default() {
        return false;
    }
    match &event.key {
        Key::Home => return navigate(s, ListKey::First, tx),
        Key::End => return navigate(s, ListKey::Last, tx),
        Key::Backspace | Key::Delete if event.mods == Default::default() => {
            if tx.key_repeat() {
                tx.live_only();
            } else if let Some(anchor) = listed_notes(s, panel)
                .take(panel.selected.saturating_add(1))
                .last()
                .map(|note| note.anchor.clone())
            {
                delete_listed(s, &anchor, tx);
            }
            return true;
        }
        Key::Text(key) if key == "/" && note_count(s, panel) > 0 => return focus_filter(s, tx),
        Key::Text(key) if key == "a" && can_toggle_scope(s, panel) => {
            if !tx.key_repeat() {
                library::toggle(s, tx);
            }
            return true;
        }
        Key::Text(key) => {
            let action = match key.as_str() {
                "e" => ListKey::Edit,
                " " => ListKey::Mark,
                "o" => ListKey::Source,
                "p" => ListKey::Prepare,
                "y" => ListKey::Copy,
                "r" => ListKey::Resume,
                _ => return false,
            };
            return navigate(s, action, tx);
        }
        _ => {}
    }
    arrow_key(s, event, tx)
}

enum ListKey {
    First,
    Last,
    Up,
    Down,
    Enter,
    Edit,
    Mark,
    Source,
    Prepare,
    Copy,
    Resume,
}

fn arrow_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let action = match event.key {
        Key::Up => ListKey::Up,
        Key::Down => ListKey::Down,
        Key::Enter => ListKey::Enter,
        _ => return false,
    };
    navigate(s, action, tx)
}

fn navigate(s: &mut State, action: ListKey, tx: &mut Tx) -> bool {
    let Some(panel) = &s.review.draft_panel else {
        return false;
    };
    let notes: Vec<_> = listed_notes(s, panel).collect();
    let Some(last) = notes.len().checked_sub(1) else {
        return true;
    };
    let index = panel.selected.min(last);
    let note = notes[index];
    let next = match action {
        ListKey::First => 0,
        ListKey::Last => last,
        ListKey::Up => index.saturating_sub(1),
        ListKey::Down => (index + 1).min(last),
        _ if tx.key_repeat() => return true,
        _ => return run_action(s, note.clone(), action, tx),
    };
    if let Some(panel) = &mut s.review.draft_panel {
        panel.selected = next;
    }
    tx.scroll_into_view_in(LIST, row_key(next));
    true
}

fn archive(s: &State, note: &Note) -> Option<u64> {
    archived_conversation(s, &note.conversation.as_ref()?.owner)
}

fn connected(s: &State, note: &Note) -> bool {
    note.conversation
        .as_ref()
        .is_some_and(|conversation| s.live_review_conversation(&conversation.owner).is_some())
}

fn copy(tx: &mut Tx, text: &str) {
    tx.copy(text);
    tx.announce("Copied review draft", rune::LiveRegion::Polite);
}

fn listing(s: &State) -> bool {
    matches!(
        &s.review.draft_panel,
        Some(Panel {
            page: Page::List,
            preparing: None,
            ..
        })
    )
}

fn delete_listed(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if listing(s) {
        let deleted = remove_saved_draft(s, anchor);
        after_delete(s, deleted, "Draft deleted", tx);
    }
}

/// Deletes every draft the list shows, after the footer asked to confirm.
fn delete_all(s: &mut State, tx: &mut Tx) {
    let Some(panel) = s.review.draft_panel.as_ref().filter(|_| listing(s)) else {
        return;
    };
    let anchors: Vec<Anchor> = listed_notes(s, panel)
        .map(|note| note.anchor.clone())
        .collect();
    let deleted = remove_saved_drafts(s, &anchors);
    let message = match anchors.len() {
        1 => "Draft deleted".to_owned(),
        count => format!("{count} drafts deleted"),
    };
    after_delete(s, deleted, &message, tx);
}

fn after_delete(s: &mut State, deleted: bool, message: &str, tx: &mut Tx) {
    if !deleted {
        navigation::set_feedback(s, SAVE_UNAVAILABLE.into(), tx);
        tx.announce(SAVE_UNAVAILABLE, rune::LiveRegion::Polite);
        return;
    }
    if let Some(panel) = &s.review.draft_panel {
        let count = matching_indices(s, panel).len();
        if let Some(panel) = &mut s.review.draft_panel {
            panel.selected = panel.selected.min(count.saturating_sub(1));
            if count > 0 {
                tx.scroll_into_view_in(LIST, row_key(panel.selected));
            }
        }
    }
    tx.focus_when_shown(LIST, tx.by_keys());
    tx.announce(message, rune::LiveRegion::Polite);
}

fn confirm_delete_all(s: &mut State, confirm: bool, tx: &mut Tx) {
    if let Some(panel) = &mut s.review.draft_panel {
        panel.confirm_delete_all = confirm;
    }
    let target = if confirm {
        "review-draft-delete-all-confirm"
    } else {
        "review-draft-delete-all"
    };
    tx.focus_when_shown(target, tx.by_keys());
}

fn clipboard(note: &Note) -> String {
    format!("{}\n\n{}", note.heading(), note.body_with_source())
}

fn copy_note(note: &Note, library: bool, tx: &mut Tx) {
    let text = if library {
        library::export(note)
    } else {
        clipboard(note)
    };
    copy(tx, &text);
}

fn source(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if jump(s, anchor, tx) {
        return;
    }
    #[cfg(target_os = "macos")]
    if super::find_in_current_report(s, anchor, tx) {
        return;
    }
    let message = "The original source is unavailable. The draft keeps its text.";
    navigation::set_feedback(s, message.into(), tx);
    tx.announce(message, rune::LiveRegion::Polite);
}

fn run_action(s: &mut State, note: Note, action: ListKey, tx: &mut Tx) -> bool {
    let anchor = &note.anchor;
    if super::library_open(s) {
        match action {
            ListKey::Enter | ListKey::Edit => edit(s, note.anchor, true, tx),
            ListKey::Source => library::open_source(s, anchor, tx),
            ListKey::Copy => copy_note(&note, true, tx),
            _ => return false,
        }
        return true;
    }
    match action {
        ListKey::Enter if connected(s, &note) => open_conversation(s, anchor, tx),
        ListKey::Enter => {
            if !jump(s, anchor, tx) {
                edit(s, note.anchor, true, tx);
            }
        }
        ListKey::Edit => edit(s, note.anchor, true, tx),
        ListKey::Source => source(s, anchor, tx),
        ListKey::Mark => return batch::toggle(s, anchor, tx),
        ListKey::Prepare => {
            if batch::preview(s, tx) {
                return true;
            }
            if !connected(s, &note) {
                return false;
            }
            prepare_saved(s, note.anchor, tx);
        }
        ListKey::Copy => copy_note(&note, false, tx),
        ListKey::Resume => {
            let Some(archived_at) = archive(s, &note) else {
                return false;
            };
            resume_conversation(s, anchor, archived_at, tx);
        }
        ListKey::First | ListKey::Last | ListKey::Up | ListKey::Down => unreachable!(),
    }
    true
}

fn focus_filter(s: &mut State, tx: &mut Tx) -> bool {
    let Some(panel) = &mut s.review.draft_panel else {
        return false;
    };
    panel.filter.get_or_insert_with(|| TextEdit::new(""));
    tx.focus_when_shown(FILTER, tx.by_keys());
    true
}

fn clear_filter(s: &mut State, tx: &mut Tx) {
    if let Some(panel) = &mut s.review.draft_panel {
        panel.filter = None;
        panel.selected = 0;
    }
    tx.focus_when_shown(LIST, tx.by_keys());
    tx.scroll_to_y(LIST, 0.0);
}

fn filter_field(value: &TextEdit, selected: Option<usize>) -> El {
    let field = text_input(value, font(13.0, 500.0))
        .key(FILTER)
        .role("searchbox")
        .label("Filter review drafts")
        .controls(LIST)
        .placeholder("Filter drafts…", color(theme::MUTED))
        .w_full()
        .h(32.0)
        .px(9.0)
        .py(7.0)
        .fill(color(theme::FIELD))
        .radius(4.0)
        .on_edit(|s: &mut State| {
            s.review
                .draft_panel
                .as_mut()
                .and_then(|panel| panel.filter.as_mut())
                .expect("The draft list owns its filter input")
        })
        .on_input_change(|s: &mut State, tx| {
            if let Some(panel) = &mut s.review.draft_panel {
                panel.selected = 0;
                panel.confirm_delete_all = false;
            }
            tx.scroll_to_y(LIST, 0.0);
        })
        .on_input_key(|s: &mut State, event, tx| {
            if event.key == Key::Escape && event.mods == Default::default() {
                clear_filter(s, tx);
                true
            } else {
                arrow_key(s, event, tx)
            }
        });
    if let Some(selected) = selected {
        field.active_descendant(row_key(selected))
    } else {
        field
    }
}

fn source_label(note: &Note) -> &'static str {
    match &note.anchor.excerpt {
        Some(Excerpt::Report { span: Some(_), .. }) => "Go to quote",
        Some(Excerpt::Report { .. }) => "Open report",
        Some(Excerpt::Code { segments, .. }) if !segments.is_empty() => "Go to quote",
        _ if note.anchor.hunk => "Go to hunk",
        _ => "Go to line",
    }
}

fn actions(s: &State, note: &Note, index: usize, library_view: bool) -> El {
    let anchor = &note.anchor;
    let edit_anchor = anchor.clone();
    let copy_anchor = anchor.clone();
    let mut controls = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .gap(6.0)
        .items_center()
        .child(
            draft_action(
                &format!("review-draft-edit/{index}"),
                "Edit",
                move |s, tx| {
                    edit(s, edit_anchor.clone(), true, tx);
                },
            )
            .shortcut_hint("e"),
        )
        .child(
            draft_action(
                &format!("review-draft-copy/{index}"),
                "Copy",
                move |s, tx| {
                    if let Some(note) = s.command.review_drafts().get(&copy_anchor) {
                        copy_note(note, library_view, tx);
                    }
                },
            )
            .shortcut_hint("y"),
        );

    if library_view {
        return controls
            .children(library::source_action(s, anchor).map(|caption| {
                let anchor = anchor.clone();
                draft_action(
                    &format!("review-draft-jump/{index}"),
                    caption,
                    move |s, tx| {
                        library::open_source(s, &anchor, tx);
                    },
                )
                .shortcut_hint("o")
            }))
            .child(delete_button(anchor, index));
    }
    if current_source(s, anchor) {
        let jump_anchor = anchor.clone();
        controls = controls.child(
            draft_action(
                &format!("review-draft-jump/{index}"),
                source_label(note),
                move |s, tx| {
                    source(s, &jump_anchor, tx);
                },
            )
            .shortcut_hint("o"),
        );
    } else {
        #[cfg(target_os = "macos")]
        if anchor
            .excerpt
            .as_ref()
            .and_then(|excerpt| excerpt.latest_report(s))
            .is_some()
        {
            let anchor = anchor.clone();
            controls = controls.child(
                draft_action(
                    &format!("review-draft-find-report/{index}"),
                    "Find in current report",
                    move |s, tx| source(s, &anchor, tx),
                )
                .shortcut_hint("o"),
            );
        }
        if note.code_fingerprint.is_some() {
            let jump_anchor = anchor.clone();
            let (action, title, failure) = if anchor.hunk {
                (
                    "find-hunk",
                    "Find current hunk",
                    "No unique match for this hunk in the current patch.",
                )
            } else {
                (
                    "find-line",
                    "Find current line",
                    "No unique match for this line in the current patch.",
                )
            };
            controls = controls.child(
                draft_action(
                    &format!("review-draft-{action}/{index}"),
                    title,
                    move |s, tx| {
                        if !jump(s, &jump_anchor, tx) {
                            navigation::set_feedback(s, failure.into(), tx);
                            tx.announce(failure, rune::LiveRegion::Polite);
                        }
                    },
                )
                .disabled(s.review.pending),
            );
        }
        if current_anchor(&s.review, anchor).is_some_and(|target| find_draft(s, &target).is_none())
        {
            let anchor = anchor.clone();
            controls = controls.child(draft_action(
                &format!("review-draft-move/{index}"),
                "Move to selected line…",
                move |s, tx| move_draft(s, &anchor, tx),
            ));
        }
    }
    if connected(s, note) {
        let anchor = anchor.clone();
        controls = controls.child(
            draft_action(
                &format!("review-draft-conversation/{index}"),
                "Open conversation",
                move |s, tx| open_conversation(s, &anchor, tx),
            )
            .help("Press P in Drafts to prepare the saved question in this conversation")
            .shortcut_hint("Enter"),
        );
    } else if let Some(archived_at) = archive(s, note) {
        let anchor = anchor.clone();
        controls = controls.child(
            draft_action(
                &format!("review-draft-resume/{index}"),
                "Resume conversation",
                move |s, tx| resume_conversation(s, &anchor, archived_at, tx),
            )
            .shortcut_hint("r")
            .disabled(s.hq_worker.is_none()),
        );
    }
    if let Some(panel) = &s.review.draft_panel {
        let marked = panel.marked.contains(anchor);
        if marked || (count(s) > 1 && batch::can_mark(s, note)) {
            let anchor = anchor.clone();
            controls = controls.child(
                draft_action(
                    &format!("review-draft-batch-mark/{index}"),
                    if marked {
                        "Remove from message"
                    } else {
                        "Add to message"
                    },
                    move |s, tx| {
                        batch::toggle(s, &anchor, tx);
                        tx.focus_when_shown(LIST, tx.by_keys());
                    },
                )
                .help("Send several questions to their conversation as one message")
                .shortcut_hint("Space"),
            );
        }
    }
    controls.child(delete_button(anchor, index))
}

/// Delete comes last in a draft's actions, after the ones that keep it.
fn delete_button(anchor: &Anchor, index: usize) -> El {
    let anchor = anchor.clone();
    draft_action(
        &format!("review-draft-remove/{index}"),
        "Delete",
        move |s, tx| delete_listed(s, &anchor, tx),
    )
    .shortcut_hint("Delete")
}

fn entry(
    s: &State,
    note: &Note,
    index: usize,
    selected: bool,
    marked: bool,
    library_view: bool,
) -> El {
    let heading = note.heading();
    let body = draft_preview(&note.body, 320);
    let destination = note.conversation.as_ref().map(|conversation| {
        let name = &conversation.label;
        if connected(s, note) {
            name.clone()
        } else if archive(s, note).is_some() {
            format!("{name} · Archived")
        } else {
            format!("{name} · Conversation unavailable")
        }
    });
    col()
        .key(row_key(index))
        .role("option")
        .label(if marked {
            format!("In message to agent, {heading}, {body}")
        } else {
            format!("{heading}, {body}")
        })
        .focus_selected(selected)
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .px(10.0)
        .py(7.0)
        .radius(5.0)
        .fill(color(if selected {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .hover(color(theme::SELECTED))
        .on_press_tx(crate::journal::press(
            "draft-entry",
            move |s: &mut State, tx| {
                if let Some(panel) = &mut s.review.draft_panel {
                    panel.selected = index;
                }
                tx.focus_when_shown(LIST, false);
            },
        ))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .flex_wrap()
                .gap(6.0)
                .child(
                    text(heading)
                        .font(font(12.0, 550.0).mono())
                        .color(color(note.kind.tone()))
                        .wrap(),
                )
                .children(if library_view {
                    Some(label(library::context(&note.anchor)).wrap())
                } else {
                    (!current_source(s, &note.anchor))
                        .then(|| label(earlier_source(&note.anchor)).wrap())
                })
                .children(marked.then(|| label("In message").color(color(theme::LINK)))),
        )
        .child(
            text(body)
                .key(format!("review-draft-body/{index}"))
                .font(font(13.0, 450.0))
                .wrap(),
        )
        .children(destination.map(|name| {
            label(name)
                .key(format!("review-draft-destination/{index}"))
                .wrap()
        }))
}

fn can_toggle_scope(s: &State, panel: &Panel) -> bool {
    panel.paused_editor.is_none()
        && s.review.open
        && s.review.draft_scope().is_some()
        && (panel.library || s.command.review_drafts().0.len() > count(s))
}

pub(super) fn footer(s: &State, panel: &Panel) -> El {
    let mut actions = row().items_center().flex_wrap().gap(7.0);
    let has_notes = note_count(s, panel) > 0;
    if can_toggle_scope(s, panel) {
        let title = if panel.library {
            "This review"
        } else {
            "All drafts"
        };
        actions = actions.child(
            draft_action("review-draft-library-toggle", title, library::toggle).shortcut_hint("a"),
        );
    }
    if panel.filter.is_some() {
        actions = actions.child(
            draft_action("review-draft-filter-toggle", "Clear filter", clear_filter)
                .help("Clear the search and show every draft"),
        );
    } else if has_notes {
        actions = actions.child(
            draft_action("review-draft-filter-toggle", "Filter", |s, tx| {
                focus_filter(s, tx);
            })
            .shortcut_hint("/")
            .help("Filter drafts by file, note, quote, type, or conversation"),
        );
    }
    if panel.marked.is_empty() {
        if has_notes {
            actions = actions.child(draft_action(
                "review-draft-copy-all",
                "Copy all",
                if panel.library {
                    library::copy_all
                } else {
                    copy_review_notes
                },
            ));
        }
    } else {
        let title = format!("Preview message ({})", panel.marked.len());
        actions = actions
            .child(draft_action(
                "review-draft-batch-clear",
                "Clear message",
                batch::clear,
            ))
            .child(
                draft_action("review-draft-batch-preview", &title, |s, tx| {
                    batch::preview(s, tx);
                })
                .shortcut_hint("p"),
            );
    }
    if panel.confirm_delete_all && has_notes {
        let shown = matching_indices(s, panel).len();
        let title = match shown {
            1 => "Delete 1 draft".to_owned(),
            count => format!("Delete {count} drafts"),
        };
        actions = actions
            .child(danger_button(
                "review-draft-delete-all-confirm",
                &title,
                delete_all,
            ))
            .child(draft_action(
                "review-draft-delete-all-keep",
                "Keep",
                |s, tx| confirm_delete_all(s, false, tx),
            ));
    } else if has_notes && panel.paused_editor.is_none() {
        let title = if panel
            .filter
            .as_ref()
            .is_some_and(|f| !f.text.trim().is_empty())
        {
            "Delete shown"
        } else {
            "Delete all"
        };
        actions = actions.child(
            draft_action("review-draft-delete-all", title, |s, tx| {
                confirm_delete_all(s, true, tx)
            })
            .help("Delete every draft in this list. Undo brings them back."),
        );
    }
    if can_undo_delete(s) {
        actions = actions.child(
            draft_action("review-draft-undo-delete", "Undo delete", undo_delete).shortcut_hint(
                if cfg!(target_os = "macos") {
                    "Command-Z"
                } else {
                    "Ctrl-Z"
                },
            ),
        );
    }
    let title = if panel.paused_editor.is_some() {
        "Back to draft"
    } else {
        "Done"
    };
    actions.child(draft_action("review-draft-close", title, close))
}

pub(super) fn view(s: &State, panel: &Panel) -> El {
    let indices = matching_indices(s, panel);
    let selected = panel.selected.min(indices.len().saturating_sub(1));
    let active_note = indices
        .get(selected)
        .map(|&index| &s.command.review_drafts().0[index]);
    let list = col()
        .key(LIST)
        .role("listbox")
        .label("Review drafts")
        .focusable(true)
        .on_key(activate_list)
        .w_full()
        .min_h(0.0)
        .shrink()
        .max_h(410.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    let list = if indices.is_empty() {
        #[cfg(target_os = "macos")]
        let report = s.html.in_review();
        #[cfg(not(target_os = "macos"))]
        let report = false;
        let message = if panel.filter.is_some() && note_count(s, panel) > 0 {
            "No drafts match."
        } else if panel.library {
            "No review drafts in this profile."
        } else if report {
            "Select text in the report to start a draft."
        } else {
            "Select a code line and press C to draft a note."
        };
        list.child(label(message).wrap().padding(14.0))
    } else {
        let library = panel.library;
        list.active_descendant(row_key(selected)).child(
            col()
                .w_full()
                .padding(8.0)
                .gap(2.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    indices.len(),
                    55.0,
                    |_: &State, index| row_key(index).into(),
                    move |s: &State, index| {
                        let note = &s.command.review_drafts().0[indices[index]];
                        let marked = s
                            .review
                            .draft_panel
                            .as_ref()
                            .is_some_and(|panel| panel.marked.contains(&note.anchor));
                        entry(s, note, index, index == selected, marked, library)
                    },
                )
                .virtual_overscan(1.0, 0.6),
        )
    };
    col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .children(panel.paused_editor.is_some().then(|| {
            label("Remove a saved draft to make room. Your new draft stays open.")
                .wrap()
                .px(14.0)
                .pt(10.0)
        }))
        .children(panel.filter.as_ref().map(|value| {
            col()
                .px(14.0)
                .pt(10.0)
                .child(filter_field(value, active_note.map(|_| selected)))
        }))
        .child(list)
        .children(active_note.map(|note| {
            col().w_full().child(divider()).child(
                actions(s, note, selected, panel.library)
                    .key("review-draft-actions")
                    .px(14.0)
                    .py(7.0),
            )
        }))
}
