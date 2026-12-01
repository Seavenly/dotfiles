use collie::worktree::DiffScope;
use rune::{Align, El, Key, KeyEvent, Side, Tx, row};

use super::{
    Detail, FileRail, Layout, PatchContext, Selection, diff, drafts, files, local_comments, sizing,
    thread_marks, working_copy_scopes,
};
use crate::{
    State,
    command_ui::CommandView,
    theme,
    ui::{chrome_button, color, menu_control},
};

pub(super) const OPTIONS: &str = "diff-options";

fn dismiss_options(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Default::default() || !s.review.patch_options_open
    {
        return false;
    }
    s.review.patch_options_open = false;
    tx.focus(OPTIONS, true);
    true
}

pub(crate) fn navigation_available(s: &State) -> bool {
    s.review.open && matches!(s.review.detail, Detail::Diff(_))
}

pub(crate) fn go_to_file(s: &mut State, tx: &mut Tx) {
    if navigation_available(s) {
        s.review.patch_options_open = false;
        files::toggle(s, tx);
    }
}

pub(crate) fn find_in_patch(s: &mut State, tx: &mut Tx) {
    if navigation_available(s) {
        let origin =
            (s.review.patch_options_open || tx.focused() == Some(OPTIONS)).then_some(OPTIONS);
        s.review.patch_options_open = false;
        if s.review.finder.open {
            s.review.close_find(tx, false);
        } else {
            s.review.open_find(tx, origin);
        }
    }
}

pub(super) fn view(s: &State) -> El {
    let r = &s.review;
    let options = r.patch_options_open;
    let height = if r.compact_patch { 24.0 } else { 28.0 };
    let draft_count = drafts::count(s);
    let caption = if r.compact_patch {
        "Options"
    } else {
        "Patch options"
    };
    let options_label = if draft_count == 0 {
        caption.to_owned()
    } else {
        format!("{caption} · {draft_count}")
    };
    row()
        .key("review-patch-toolbar")
        .min_w(0.0)
        .items_center()
        .gap(4.0)
        .children(local_comments::button(r))
        .children(report_scope_button(r, height))
        .child(
            chrome_button(OPTIONS, &options_label, options, |s, tx| {
                s.review.patch_options_open = !s.review.patch_options_open;
                if s.review.patch_options_open {
                    tx.focus_when_shown("diff-file-picker", tx.by_keys());
                }
            })
            .h(height)
            .help("Go to a file, search or change the patch display")
            .expanded(options)
            .on_key(dismiss_options),
        )
}

fn report_scope_button(r: &super::ReviewState, height: f32) -> Option<El> {
    let title = if r.linked_patch_expanded()? {
        "Show linked changes"
    } else if r.is_local_diff() {
        "Show all hunks"
    } else {
        "Show full patch"
    };
    Some(
        chrome_button("diff-scope-linked", title, false, |s, tx| {
            s.review.toggle_report_scope(tx)
        })
        .h(height)
        .shortcut_hint("l in diff"),
    )
}

pub(super) fn cycle_layout(s: &mut State, tx: &mut Tx) {
    let top = s.review.top_patch_line();
    let (layout, message) = match s.review.display.layout {
        Layout::Auto => (Layout::Split, "Side-by-side patch"),
        Layout::Split => (Layout::Stacked, "Stacked patch"),
        Layout::Stacked => (Layout::Auto, "Automatic patch layout"),
    };
    s.review.display.layout = layout;
    CommandView::save_patch_display(s);
    s.review.keep_patch_position(top, tx);
    tx.announce(message, rune::LiveRegion::Polite);
}

pub(super) fn toggle_wrap(s: &mut State, tx: &mut Tx) {
    let top = s.review.top_patch_line();
    s.review.display.wrap_lines = !s.review.display.wrap_lines;
    CommandView::save_patch_display(s);
    s.review.keep_patch_position(top, tx);
    let message = if s.review.display.wrap_lines {
        "Line wrapping on"
    } else {
        "Line wrapping off"
    };
    tx.announce(message, rune::LiveRegion::Polite);
}

fn hunk_button(forward: bool) -> El {
    let (key, label, help) = if forward {
        ("diff-next-hunk", "Next hunk", "Next hunk (J)")
    } else {
        ("diff-prev-hunk", "Previous hunk", "Previous hunk (K)")
    };
    menu_control(key, label, false, move |s, tx| {
        s.review.patch_options_open = false;
        s.review.step_hunk(forward, tx);
    })
    .help(help)
}

fn discussion_button(forward: bool) -> El {
    let (key, label, help) = if forward {
        (
            "diff-next-discussion",
            "Next thread",
            "Next anchored GitHub discussion (])",
        )
    } else {
        (
            "diff-prev-discussion",
            "Previous thread",
            "Previous anchored GitHub discussion ([)",
        )
    };
    menu_control(key, label, false, move |s, tx| {
        if thread_marks::navigate(s, tx, forward) {
            s.review.patch_options_open = false;
        }
    })
    .help(help)
}

pub(crate) fn popover(s: &State) -> Option<El> {
    let r = &s.review;
    if !r.open
        || !r.patch_options_open
        || !matches!(r.detail, Detail::Diff(_))
        || s.show_notifications
        || s.epic.open
        || s.today.open
    {
        return None;
    }
    let linked = r.show_agent && !s.review_companions().is_empty();
    let has_discussion = thread_marks::available(r);
    let working_copy = match &r.selection {
        Some(Selection::Local { scope, .. })
            if r.report_origin.is_some()
                && matches!(
                    scope,
                    DiffScope::Tracked { .. }
                        | DiffScope::Staged
                        | DiffScope::Unstaged
                        | DiffScope::Untracked(_)
                        | DiffScope::CommittedFile { .. }
                ) =>
        {
            working_copy_scopes(r, scope)
                .into_iter()
                .map(|(key, label, choice)| {
                    let selected = scope == &choice;
                    menu_control(key, label, selected, move |s, tx| {
                        s.review.patch_options_open = false;
                        if selected {
                            tx.focus_when_shown(OPTIONS, tx.by_keys());
                        } else {
                            s.change_local_scope(choice.clone(), tx);
                        }
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let preferred: f32 = if r.compact_patch { 364.0 } else { 470.0 };
    let width = r.queue_size.viewport().map_or(preferred, |viewport| {
        let queue = if r.queue_visible() {
            sizing::width(s) + f32::from(crate::pane_resize::DIVIDER_THICKNESS)
        } else {
            0.0
        };
        preferred.min((f32::from(viewport) - queue - 12.0).max(0.0))
    });
    Some(row()
        .key("diff-option-controls")
        .role("menu")
        .focus_group()
        .label("Patch options")
        .anchored(OPTIONS, Side::Bottom, Align::Start, 5.0)
        .focus_return(OPTIONS)
        .w(width)
        .min_w(0.0)
        .flex_wrap()
        .items_center()
        .gap(4.0)
        .padding(7.0)
        .radius(6.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::PANEL))
        .on_key(dismiss_options)
        .child(menu_control("diff-file-picker", "Go to file", false, go_to_file)
            .help("Jump to a changed file by name or path"))
        .child(menu_control("diff-find", "Find in patch", r.finder.open, find_in_patch)
            .help("Search the current file or the entire patch"))
        .children(working_copy)
        .child(menu_control(
            "diff-files-toggle",
            r.display.file_rail().caption(),
            r.display.file_rail() != FileRail::Auto,
            |s, tx| {
                let was_visible = s.review.show_file_rail();
                let top = s.review.top_patch_line();
                s.review.display.cycle_file_rail();
                CommandView::save_patch_display(s);
                if !was_visible && s.review.show_file_rail() {
                    s.review.reveal_file(tx);
                }
                s.review.keep_patch_position(top, tx);
            },
        ).help("Cycle automatic, hidden, and visible. Go to file also works with the rail hidden."))
        .children((r.show_file_rail()
            && r.selection_key().is_some()
            && matches!(&r.detail, Detail::Diff(diff) if diff.files.len() > 1)).then(|| {
            menu_control("diff-unviewed-only", "Unviewed only", r.unviewed_only, |s, tx| {
                s.review.unviewed_only = !s.review.unviewed_only;
                s.review.reveal_file(tx);
            })
            .help("Show the open file and files you have not marked viewed.")
        }))
        .child(
            menu_control(
                "diff-layout",
                match r.display.layout {
                    Layout::Auto if r.split() => "Auto: split",
                    Layout::Auto => "Auto: stacked",
                    Layout::Split => "Split",
                    Layout::Stacked => "Stacked",
                },
                false,
                cycle_layout,
            )
            .help("Cycle between automatic, split, and stacked layouts.")
            .shortcut_hint("s in diff"),
        )
        .child(menu_control(
            "diff-wrap",
            "Wrap lines",
            r.display.wrap_lines,
            toggle_wrap,
        ).shortcut_hint("W in diff"))
        .child(hunk_button(false))
        .child(hunk_button(true))
        .children(diff::can_copy_linked_changes(r).then(|| {
            menu_control("diff-copy-linked", "Copy linked changes", false, |s, tx| {
                if diff::copy_linked_changes(s, tx) {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            })
            .shortcut_hint("Shift-C in diff")
        }))
        .children(r.draft_scope().is_some().then(|| {
            let count = drafts::count(s);
            let title = if count == 0 { "Drafts".to_owned() } else { format!("Drafts ({count})") };
            menu_control("diff-drafts", &title, false, |s, tx| {
                s.review.patch_options_open = false;
                drafts::list(s, tx);
            })
            .help("Local notes for this patch. Press C on a code line to write one.")
        }))
        .children(r.draft_scope().is_some().then(|| {
            menu_control("diff-ask-agent", "Ask agent", false, |s, tx| {
                s.review.patch_options_open = false;
                diff::ask_highlight(s, tx);
            }).help("Ask about the selected line or hunk (A).")
            .disabled(r.pending || r.highlight.is_none())
        }))
        .children(has_discussion.then(|| discussion_button(false).disabled(r.pending)))
        .children(has_discussion.then(|| discussion_button(true).disabled(r.pending)))
        .children(r.worktree_editor_target().is_some().then(|| {
            menu_control("diff-open-editor", "Open in editor", false, |s, _| {
                if diff::open_highlight_editor(s) {
                    s.review.patch_options_open = false;
                }
            })
            .help("Open the selected working-copy line in a Rex editor tab (E).")
            .disabled(!diff::has_editor_line(r))
        }))
        .children(linked.then(|| {
            let placement = s.command.review_agent_placement();
            menu_control(
                "diff-agent-side",
                placement.caption(),
                placement != sizing::AgentPlacement::Auto,
                sizing::cycle_agent_placement,
            )
            .help("Cycle automatic, beside, and below. Narrow windows place the agent below the patch.")
        }))
        .children(diff::copy_path_action(r))
        .children(r.can_copy_line_context().then(|| {
            menu_control(
                "diff-copy-agent-context",
                "Copy line",
                false,
                |s, tx| {
                    s.review.patch_options_open = false;
                    diff::copy_highlight_context(s, tx);
                },
            )
            .help("Copy the selected line with its patch context (?).")
            .disabled(r.pending || r.highlight.is_none())
        }))
        .children(r.file().filter(|file| !file.hunks.is_empty()).map(|_| {
            menu_control(
                "diff-copy-hunk-context",
                "Copy hunk",
                false,
                |s, tx| {
                    s.review.patch_options_open = false;
                    diff::copy_highlight_hunk(s, tx);
                },
            )
            .help("Copy the selected hunk for an agent (!). Select a hunk with J or K.")
            .disabled(r.pending)
        }))
        .children(matches!(r.selection, Some(Selection::Local { ref scope, .. }) if !scope.is_untracked()).then(|| {
            let context = r.local_context;
            menu_control("local-diff-context", context.label(), context != PatchContext::GitDefault, move |s, tx| {
                if s.reload_local_diff(context.next(), true) {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            })
            .help(context.help())
            .disabled(r.pending)
        }))
        .children((r.has_native_patch() || r.is_local_diff()).then(|| {
            let key = if r.is_local_diff() { "local-diff-refresh" } else { "diff-refresh" };
            menu_control(key, "Refresh patch", false, |s, tx| {
                if s.refresh_patch() {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            })
            .disabled(r.pending || r.worker.is_none())
            .help("Reload the patch (G).")
        })))
}
