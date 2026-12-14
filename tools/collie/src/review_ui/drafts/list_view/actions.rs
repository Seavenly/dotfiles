//! Secondary draft actions and a confirmation tied to the exact filtered list.
use rune::{El, Tx, col, row};

use super::super::{
    Anchor, LIST, Note, Page, Panel, batch, close, copy_review_notes, count, current_anchor,
    current_source, draft_action, find_draft, library, move_draft, remove_saved_drafts, touch_action,
};
use super::{
    SearchKey, active_note, after_delete, copy_note, delete_listed, listed_notes, listing,
    matching_indices, note_count, row_key,
};
use crate::{
    State,
    ui::{danger_button, font, label},
};

pub(super) const MORE: &str = "review-draft-more";
const BACK: &str = "review-draft-more-back";
const DELETE_ALL: &str = "review-draft-delete-all";
const KEEP: &str = "review-draft-delete-all-keep";

pub(in crate::review_ui::drafts) struct ActionPage {
    context: SearchKey,
    selected: Option<(usize, Anchor)>,
    deleting: Option<Vec<Anchor>>,
    from_list: bool,
}

pub(super) fn show_actions(s: &mut State, tx: &mut Tx) {
    let Some(panel) = s.review.draft_panel.as_ref().filter(|_| listing(s)) else {
        return;
    };
    let page = ActionPage {
        context: SearchKey::new(s, panel),
        selected: active_note(s, panel).map(|(index, note)| (index, note.anchor.clone())),
        deleting: None,
        from_list: tx.focused() == Some(LIST),
    };
    if let Some(panel) = &mut s.review.draft_panel {
        panel.page = Page::Actions(Box::new(page));
    }
    tx.focus_when_shown(BACK, tx.by_keys());
}

fn current_actions(s: &State) -> Option<(&Panel, &ActionPage)> {
    let panel = s.review.draft_panel.as_ref()?;
    let Page::Actions(page) = &panel.page else {
        return None;
    };
    (page.context == SearchKey::new(s, panel)).then_some((panel, page))
}

fn return_to_list(s: &mut State, tx: &mut Tx, focus: &str) {
    let Some(panel) = &s.review.draft_panel else {
        return;
    };
    let Page::Actions(page) = &panel.page else {
        return;
    };
    let selected = page
        .selected
        .as_ref()
        .and_then(|(_, anchor)| listed_notes(s, panel).position(|note| &note.anchor == anchor))
        .unwrap_or_else(|| {
            panel
                .selected
                .min(matching_indices(s, panel).len().saturating_sub(1))
        });
    let focus = if focus == MORE && note_count(s, panel) == 0 {
        LIST
    } else {
        focus
    };
    if let Some(panel) = &mut s.review.draft_panel {
        panel.page = Page::List;
        panel.selected = selected;
    }
    tx.scroll_into_view_in(LIST, row_key(selected));
    tx.focus_when_shown(focus, tx.by_keys());
}

pub(in crate::review_ui::drafts) fn back_from_actions(s: &mut State, tx: &mut Tx) -> bool {
    let available = current_actions(s).is_some();
    let Some(Panel {
        page: Page::Actions(page),
        ..
    }) = &mut s.review.draft_panel
    else {
        return false;
    };
    if page.deleting.take().is_some() {
        tx.focus_when_shown(if available { DELETE_ALL } else { BACK }, tx.by_keys());
    } else {
        let focus = if page.from_list { LIST } else { MORE };
        return_to_list(s, tx, focus);
    }
    true
}

fn action_button(key: &str, title: &str, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    draft_action(key, title, action).w_full().justify_start()
}

fn menu_actions(s: &State, panel: &Panel, note: &Note, index: usize) -> Vec<El> {
    let anchor = &note.anchor;
    let library_view = panel.library;
    let copy_anchor = anchor.clone();
    let mut actions = vec![
        action_button(
            &format!("review-draft-copy/{index}"),
            "Copy selected draft",
            move |s, tx| {
                if current_actions(s).is_some()
                    && let Some(note) = s.command.review_drafts().get(&copy_anchor)
                {
                    copy_note(note, library_view, tx);
                    return_to_list(s, tx, LIST);
                }
            },
        )
        .shortcut_hint("y"),
    ];
    if !library_view {
        if !current_source(s, anchor)
            && current_anchor(&s.review, anchor)
                .is_some_and(|target| find_draft(s, &target).is_none())
        {
            let anchor = anchor.clone();
            actions.push(action_button(
                &format!("review-draft-move/{index}"),
                "Move to selected line…",
                move |s, tx| {
                    if current_actions(s).is_some() {
                        return_to_list(s, tx, LIST);
                        move_draft(s, &anchor, tx);
                    }
                },
            ));
        }
        let marked = panel.marked.contains(anchor);
        if marked || (count(s) > 1 && batch::can_mark(s, note)) {
            let anchor = anchor.clone();
            actions.push(
                action_button(
                    &format!("review-draft-batch-mark/{index}"),
                    if marked {
                        "Remove from message"
                    } else {
                        "Add to message"
                    },
                    move |s, tx| {
                        if current_actions(s).is_some() {
                            return_to_list(s, tx, LIST);
                            batch::toggle(s, &anchor, tx);
                        }
                    },
                )
                .shortcut_hint("Space"),
            );
        }
    }
    if panel.paused_editor.is_none() {
        let anchor = anchor.clone();
        actions.push(
            action_button(
                &format!("review-draft-remove/{index}"),
                "Delete selected draft",
                move |s, tx| {
                    if current_actions(s).is_some() {
                        return_to_list(s, tx, LIST);
                        delete_listed(s, &anchor, tx);
                    }
                },
            )
            .shortcut_hint("Delete"),
        );
    }
    actions
}

fn actions_group(
    title: &str,
    context: Option<String>,
    actions: impl IntoIterator<Item = El>,
    touch: bool,
) -> El {
    col()
        .w_full()
        .gap(3.0)
        .role("group")
        .label(title)
        .child(label(title).font(font(11.5, 650.0)).px(8.0))
        .children(context.map(|context| {
            label(&context)
                .font(font(11.5, 550.0).mono())
                .px(8.0)
                .truncate()
                .help_when_truncated(context)
        }))
        .children(
            actions
                .into_iter()
                .map(|action| touch_action(action, touch)),
        )
}

pub(in crate::review_ui::drafts) fn actions_page(
    s: &State,
    panel: &Panel,
    page: &ActionPage,
    touch: bool,
) -> (&'static str, El, El) {
    let content = col().w_full().gap(12.0).padding(14.0);
    let footer = row().items_center().gap(6.0);
    let available = current_actions(s).is_some();
    if let Some(anchors) = &page.deleting {
        let count = anchors.len();
        let (message, confirm) = if count == 1 {
            (
                "Delete this draft? Undo brings it back.".into(),
                "Delete 1 draft".into(),
            )
        } else {
            (
                format!("Delete these {count} drafts? Undo brings them back."),
                format!("Delete {count} drafts"),
            )
        };
        let note = if count == 1 && available {
            s.command.review_drafts().get(&anchors[0])
        } else {
            None
        };
        return (
            "Delete drafts",
            content
                .child(
                    label(if available {
                        &message
                    } else {
                        "The draft list changed. Return to drafts to review the current selection."
                    })
                    .wrap(),
                )
                .children(
                    note.map(|note| label(note.heading()).font(font(12.0, 550.0).mono()).wrap()),
                ),
            footer
                .child(touch_action(
                    draft_action(KEEP, "Keep", close).shortcut_hint("Escape"),
                    touch,
                ))
                .child(touch_action(
                    danger_button("review-draft-delete-all-confirm", &confirm, delete_all)
                        .disabled(!available),
                    touch,
                )),
        );
    }
    let library_view = panel.library;
    let mut scope = vec![action_button(
        "review-draft-copy-all",
        if library_view {
            "Copy all drafts in this profile"
        } else {
            "Copy all drafts in this review"
        },
        move |s, tx| {
            if current_actions(s).is_some() {
                if library_view {
                    library::copy_all(s, tx);
                } else {
                    copy_review_notes(s, tx);
                }
                return_to_list(s, tx, LIST);
            }
        },
    )];
    if panel.paused_editor.is_none() && page.selected.is_some() {
        let filtered = panel
            .filter
            .as_ref()
            .is_some_and(|filter| !filter.text.trim().is_empty());
        scope.push(action_button(
            DELETE_ALL,
            if filtered {
                "Delete shown drafts…"
            } else {
                "Delete all drafts…"
            },
            confirm_delete_all,
        ));
    }
    if !panel.marked.is_empty() {
        scope.push(action_button(
            "review-draft-batch-clear",
            "Clear message selection",
            |s, tx| {
                if current_actions(s).is_some() {
                    return_to_list(s, tx, LIST);
                    batch::clear(s, tx);
                }
            },
        ));
    }
    let content = if available {
        let note = page.selected.as_ref().and_then(|(index, anchor)| {
            s.command
                .review_drafts()
                .get(anchor)
                .map(|note| (*index, note))
        });
        content
            .children(note.map(|(index, note)| {
                actions_group(
                    "Selected draft",
                    Some(note.heading()),
                    menu_actions(s, panel, note, index),
                    touch,
                )
            }))
            .child(actions_group(
                if library_view {
                    "Profile"
                } else {
                    "This review"
                },
                None,
                scope,
                touch,
            ))
    } else {
        content.child(
            label("The draft list changed. Return to drafts to review the current selection.")
                .wrap(),
        )
    };
    (
        "Draft actions",
        content,
        footer.child(touch_action(
            draft_action(BACK, "Back to drafts", close).shortcut_hint("Escape"),
            touch,
        )),
    )
}
fn confirm_delete_all(s: &mut State, tx: &mut Tx) {
    let Some((panel, _)) = current_actions(s) else {
        return;
    };
    let anchors: Vec<_> = listed_notes(s, panel)
        .map(|note| note.anchor.clone())
        .collect();
    if !anchors.is_empty()
        && let Some(Panel {
            page: Page::Actions(page),
            ..
        }) = &mut s.review.draft_panel
    {
        page.deleting = Some(anchors);
        tx.focus_when_shown(KEEP, true);
    }
}

fn delete_all(s: &mut State, tx: &mut Tx) {
    let Some((_, page)) = current_actions(s) else {
        return;
    };
    let Some(anchors) = page.deleting.clone() else {
        return;
    };
    return_to_list(s, tx, LIST);
    let deleted = remove_saved_drafts(s, &anchors);
    let message = match anchors.len() {
        1 => "Draft deleted".to_owned(),
        count => format!("{count} drafts deleted"),
    };
    after_delete(s, deleted, &message, tx);
}
