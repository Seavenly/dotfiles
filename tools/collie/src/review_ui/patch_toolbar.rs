use collie::worktree::DiffScope;
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};

use super::{
    Detail, FileRail, Layout, PatchContext, Selection, diff, drafts, files, local_comments, sizing,
    thread_marks, working_copy_scopes,
};
use crate::{
    State,
    command_ui::CommandView,
    theme,
    ui::{chrome_button, color, divider, font, menu_control},
};

pub(super) const OPTIONS: &str = "diff-options";

pub(super) fn toggle_options(s: &mut State, tx: &mut Tx, from_patch: bool) {
    s.review.patch_options_open = !s.review.patch_options_open;
    if s.review.patch_options_open {
        s.review.patch_options_from_patch = from_patch;
        tx.focus_when_shown("diff-file-picker", from_patch || tx.by_keys());
    } else {
        tx.focus_when_shown(options_origin(&s.review), tx.by_keys());
    }
}

pub(super) fn options_origin(review: &super::ReviewState) -> &'static str {
    if review.patch_options_from_patch {
        review.patch_keyboard_target()
    } else {
        OPTIONS
    }
}

fn dismiss_options(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let closing_key =
        event.key == Key::Escape || matches!(&event.key, Key::Text(key) if key == "o");
    if !closing_key || event.mods != Default::default() || !s.review.patch_options_open {
        return false;
    }
    if tx.key_repeat() {
        tx.live_only();
    } else {
        s.review.patch_options_open = false;
        tx.focus_when_shown(options_origin(&s.review), true);
    }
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
        #[cfg(target_os = "macos")]
        let returned_to_patch = s.show_review_diff(tx);
        #[cfg(not(target_os = "macos"))]
        let returned_to_patch = false;
        let origin = if s.review.patch_options_open {
            Some(options_origin(&s.review))
        } else {
            (tx.focused() == Some(OPTIONS)).then_some(OPTIONS)
        };
        s.review.patch_options_open = false;
        if s.review.finder.open && !returned_to_patch {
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
    let caption = if r.compact_patch {
        "Options"
    } else {
        "Patch options"
    };
    let trigger = chrome_button(OPTIONS, caption, options, |s, tx| {
        toggle_options(s, tx, false);
    })
    .h(height)
    .press_on_return()
    .shortcut_hint("O in diff")
    .expanded(options)
    .on_key(dismiss_options);
    let trigger = if options {
        trigger
    } else {
        trigger.help("Navigate the patch, open drafts, or adjust the display")
    };
    row()
        .key("review-patch-toolbar")
        .min_w(0.0)
        .items_center()
        .gap(4.0)
        .children(local_comments::button(r))
        .children(report_scope_button(r, height))
        .child(trigger)
}

fn report_scope_button(r: &super::ReviewState, height: f32) -> Option<El> {
    if r.hunk_focus.is_some() {
        return Some(
            chrome_button("diff-hunk-focus-exit", "Exit focus", false, |s, tx| {
                s.review.toggle_hunk_focus(tx);
            })
            .h(height)
            .label("Exit hunk focus")
            .shortcut_hint("H or Escape"),
        );
    }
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
    let next = match s.review.display.layout {
        Layout::Auto => Layout::Split,
        Layout::Split => Layout::Stacked,
        Layout::Stacked => Layout::Auto,
    };
    select_layout(s, next, tx);
}

fn select_layout(s: &mut State, layout: Layout, tx: &mut Tx) {
    if s.review.display.layout == layout {
        return;
    }
    let top = s.review.top_patch_line();
    s.review.display.layout = layout;
    CommandView::save_patch_display(s);
    s.review.keep_patch_position(top, tx);
    let message = match layout {
        Layout::Auto => "Automatic patch layout",
        Layout::Split => "Side-by-side patch",
        Layout::Stacked => "Stacked patch",
    };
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

fn hunk_button(r: &super::ReviewState, forward: bool) -> El {
    let (key, label, help) = if forward {
        ("diff-next-hunk", "Next hunk", "Next hunk (J)")
    } else {
        ("diff-prev-hunk", "Previous hunk", "Previous hunk (K)")
    };
    menu_control(key, label, false, move |s, tx| {
        if s.review.step_hunk(forward, tx) {
            s.review.patch_options_open = false;
            tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
        }
    })
    .disabled(r.hunk_destination(forward).is_none())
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

fn option(control: El, shortcut: Option<&str>) -> El {
    let control = control.w_full().min_w(0.0).h(25.0).px(7.0).gap(6.0);
    if let Some(shortcut) = shortcut {
        control.shortcut_hint(shortcut).child(el().grow(1.0)).child(
            text(shortcut)
                .font(font(10.5, 550.0).mono())
                .color(color(theme::MUTED)),
        )
    } else {
        control
    }
}

fn section(title: &str, controls: impl IntoIterator<Item = El>) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(title)
                .font(font(10.5, 650.0))
                .color(color(theme::MUTED))
                .px(7.0)
                .pt(3.0)
                .pb(2.0),
        )
        .children(controls)
}

fn navigation(s: &State) -> El {
    let r = &s.review;
    let primary = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    };
    let go = format!("{primary}P");
    let find = format!("{primary}F");
    let mut controls = vec![
        option(
            menu_control("diff-file-picker", "Go to file", false, go_to_file)
                .help("Jump to a changed file by name or path"),
            Some(&go),
        ),
        option(
            menu_control("diff-find", "Find in patch", r.finder.open, find_in_patch)
                .help("Search the current file or the entire patch"),
            Some(&find),
        ),
        option(hunk_button(r, false), Some("K")),
        option(hunk_button(r, true), Some("J")),
    ];
    if r.can_toggle_hunk_focus() {
        let title = if r.hunk_focus.is_some() {
            "Exit hunk focus"
        } else {
            "Focus current hunk"
        };
        controls.push(option(
            menu_control("diff-hunk-focus", title, false, |s, tx| {
                if s.review.toggle_hunk_focus(tx) {
                    s.review.patch_options_open = false;
                }
            })
            .help("Show one hunk while keeping the same linked agent"),
            Some("H"),
        ));
    }
    if thread_marks::available(r) {
        controls.extend([
            option(discussion_button(false).disabled(r.pending), Some("[")),
            option(discussion_button(true).disabled(r.pending), Some("]")),
        ]);
    }
    section("Navigation", controls)
}

fn choice_row(title: &str, choices: [(&'static str, El); 3]) -> El {
    let keys = choices.each_ref().map(|(key, _)| *key);
    col()
        .role("group")
        .label(title)
        .on_key(move |_: &mut State, event, tx| {
            if event.mods != Default::default() {
                return false;
            }
            let Some(index) = keys.iter().position(|&key| tx.focused() == Some(key)) else {
                return false;
            };
            let next = match event.key {
                Key::Left => index.checked_sub(1).and_then(|index| keys.get(index)),
                Key::Right => keys.get(index + 1),
                _ => return false,
            };
            if let Some(key) = next {
                tx.focus(*key, true);
            }
            tx.live_only();
            true
        })
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .px(6.0)
        .py(2.0)
        .child(
            text(title)
                .font(font(10.5, 550.0))
                .color(color(theme::MUTED)),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(3.0)
                .children(choices.into_iter().map(|(_, control)| control)),
        )
}

fn choice(
    key: &str,
    caption: &str,
    selected: bool,
    apply: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, caption, selected, move |s, tx| {
        s.review.patch_options_open = false;
        apply(s, tx);
        tx.focus_when_shown(options_origin(&s.review), tx.by_keys());
    })
    .role("menuitemradio")
    .checked(selected)
    .focus_selected(selected)
    .h(24.0)
    .w(0.0)
    .min_w(0.0)
    .grow(1.0)
    .px(2.0)
    .fill(color(if selected {
        theme::SELECTED
    } else {
        theme::FIELD
    }))
}

fn layout_choices(s: &State) -> El {
    choice_row(
        "Layout",
        [
            ("diff-layout-auto", "Auto", Layout::Auto),
            ("diff-layout-split", "Split", Layout::Split),
            ("diff-layout-stacked", "Stacked", Layout::Stacked),
        ]
        .map(|(key, caption, layout)| {
            let control = choice(
                key,
                caption,
                s.review.display.layout == layout,
                move |s, tx| {
                    select_layout(s, layout, tx);
                },
            )
            .help(match layout {
                Layout::Auto if s.review.split() => "Automatic layout is currently split",
                Layout::Auto => "Automatic layout is currently stacked",
                Layout::Split => "Show old and new code side by side",
                Layout::Stacked => "Show both sides in one column",
            });
            (key, control)
        }),
    )
}

fn file_rail_choices(s: &State) -> El {
    choice_row(
        "File rail",
        [
            (
                "diff-files-auto",
                "Auto",
                FileRail::Auto,
                "Show the file rail when there is room",
            ),
            (
                "diff-files-hidden",
                "Hide",
                FileRail::Hidden,
                "Hide the file rail",
            ),
            (
                "diff-files-visible",
                "Show",
                FileRail::Visible,
                "Keep the file rail visible",
            ),
        ]
        .map(|(key, caption, mode, help)| {
            let control = choice(
                key,
                caption,
                s.review.display.file_rail() == mode,
                move |s, tx| {
                    if s.review.display.file_rail() == mode {
                        return;
                    }
                    let was_visible = s.review.show_file_rail();
                    let top = s.review.top_patch_line();
                    s.review.display.set_file_rail(mode);
                    CommandView::save_patch_display(s);
                    if !was_visible && s.review.show_file_rail() {
                        s.review.reveal_file(tx);
                    }
                    s.review.keep_patch_position(top, tx);
                },
            )
            .help(help);
            (key, control)
        }),
    )
}

fn agent_choices(s: &State) -> El {
    use sizing::AgentPlacement::{Auto, Below, Beside};
    choice_row(
        "Agent",
        [
            (
                "diff-agent-auto",
                "Auto",
                Auto,
                "Place the agent beside the patch when there is room",
            ),
            (
                "diff-agent-beside",
                "Beside",
                Beside,
                "Place the agent beside the patch",
            ),
            (
                "diff-agent-below",
                "Below",
                Below,
                "Place the agent below the patch",
            ),
        ]
        .map(|(key, caption, placement, help)| {
            let control = choice(
                key,
                caption,
                s.command.review_agent_placement() == placement,
                move |s, tx| {
                    sizing::set_agent_placement(s, placement, tx);
                },
            )
            .help(help);
            (key, control)
        }),
    )
}

fn display(s: &State) -> El {
    let r = &s.review;
    let mut controls = vec![
        layout_choices(s),
        option(
            menu_control("diff-wrap", "Wrap lines", r.display.wrap_lines, toggle_wrap),
            Some("W"),
        ),
        file_rail_choices(s),
    ];
    if r.hunk_focus.is_none()
        && r.show_file_rail()
        && r.selection_key().is_some()
        && matches!(&r.detail, Detail::Diff(diff) if diff.files.len() > 1)
    {
        controls.push(option(
            menu_control(
                "diff-unviewed-only",
                "Unviewed files",
                r.unviewed_only,
                |s, tx| {
                    s.review.unviewed_only = !s.review.unviewed_only;
                    s.review.reveal_file(tx);
                },
            )
            .help("Keep the current file and unviewed files in the file rail"),
            None,
        ));
    }
    if r.show_agent && !s.review_companions().is_empty() {
        controls.push(agent_choices(s));
    }
    if matches!(r.selection, Some(Selection::Local { ref scope, .. }) if !scope.is_untracked()) {
        let context = r.local_context;
        controls.push(option(
            menu_control(
                "local-diff-context",
                context.label(),
                context != PatchContext::GitDefault,
                move |s, tx| {
                    if s.reload_local_diff(context.next(), true) {
                        s.review.patch_options_open = false;
                        tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                    }
                },
            )
            .help(context.help())
            .disabled(r.pending),
            None,
        ));
    }
    section("Display", controls)
}

fn review(s: &State) -> Option<El> {
    let r = &s.review;
    let mut controls = Vec::new();
    if r.draft_scope().is_some() {
        let count = drafts::count(s);
        let title = if count == 0 {
            "Local drafts".to_owned()
        } else {
            format!("Local drafts ({count})")
        };
        controls.extend([
            option(
                menu_control("diff-drafts", &title, false, |s, tx| {
                    s.review.patch_options_open = false;
                    drafts::list(s, tx);
                })
                .help("Read or edit local notes for this patch"),
                None,
            ),
            option(
                menu_control("diff-ask-agent", "Ask agent about line", false, |s, tx| {
                    s.review.patch_options_open = false;
                    diff::ask_highlight(s, tx);
                })
                .disabled(r.pending || r.highlight.is_none()),
                Some("A"),
            ),
        ]);
    }
    if r.worktree_editor_target().is_some() {
        controls.push(option(
            menu_control("diff-open-editor", "Open line in editor", false, |s, _| {
                if diff::open_highlight_editor(s) {
                    s.review.patch_options_open = false;
                }
            })
            .disabled(r.editor.opening() || !diff::has_editor_line(r)),
            Some("E"),
        ));
    }
    (!controls.is_empty()).then(|| section("Review", controls))
}

fn copy(s: &State) -> Option<El> {
    let r = &s.review;
    let mut controls: Vec<_> = diff::copy_path_action(r)
        .map(|control| option(control, None))
        .into_iter()
        .collect();
    if r.can_copy_line_context() {
        controls.push(option(
            menu_control("diff-copy-agent-context", "Copy line", false, |s, tx| {
                s.review.patch_options_open = false;
                diff::copy_highlight_context(s, tx);
            })
            .help("Copy the selected line with its patch context")
            .disabled(r.pending || r.highlight.is_none()),
            Some("?"),
        ));
    }
    if r.file().is_some_and(|file| !file.hunks.is_empty()) {
        controls.push(option(
            menu_control("diff-copy-hunk-context", "Copy hunk", false, |s, tx| {
                s.review.patch_options_open = false;
                diff::copy_highlight_hunk(s, tx);
            })
            .help("Copy the selected hunk for an agent")
            .disabled(r.pending),
            Some("!"),
        ));
    }
    if diff::highlight_report_href(r).is_some() {
        controls.push(option(
            menu_control(
                "diff-copy-report-link",
                "Copy link for report",
                false,
                |s, tx| {
                    if diff::copy_highlight_report_link(s, tx) {
                        s.review.patch_options_open = false;
                        tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                    }
                },
            )
            .help("Copy an HTML href to the selected line or hunk"),
            None,
        ));
    }
    if diff::can_copy_linked_changes(r) {
        controls.push(option(
            menu_control("diff-copy-linked", "Copy linked changes", false, |s, tx| {
                if diff::copy_linked_changes(s, tx) {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            }),
            Some("Shift+C"),
        ));
    }
    (!controls.is_empty()).then(|| section("Copy", controls))
}

fn working_copy(s: &State) -> Option<El> {
    let r = &s.review;
    let Some(Selection::Local { scope, .. }) = r.selection.as_ref() else {
        return None;
    };
    if r.report_origin.is_none()
        || !matches!(
            scope,
            DiffScope::Tracked { .. }
                | DiffScope::Staged
                | DiffScope::Unstaged
                | DiffScope::Untracked(_)
                | DiffScope::CommittedFile { .. }
        )
    {
        return None;
    }
    let controls = working_copy_scopes(r, scope);
    (!controls.is_empty()).then(|| {
        section(
            "Compare",
            controls.into_iter().map(|(key, label, choice)| {
                let selected = scope == &choice;
                option(
                    menu_control(key, label, selected, move |s, tx| {
                        s.review.patch_options_open = false;
                        if selected {
                            tx.focus_when_shown(options_origin(&s.review), tx.by_keys());
                        } else {
                            s.change_local_scope(choice.clone(), tx);
                        }
                    }),
                    None,
                )
            }),
        )
    })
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
    let preferred: f32 = if r.compact_patch { 376.0 } else { 426.0 };
    let width = r.queue_size.viewport().map_or(preferred, |viewport| {
        let queue = if r.queue_visible() {
            sizing::width(s) + f32::from(crate::pane_resize::DIVIDER_THICKNESS)
        } else {
            0.0
        };
        preferred.min((f32::from(viewport) - queue - 12.0).max(0.0))
    });
    let height = r.companion_size.viewport().map_or(360.0, |viewport| {
        (f32::from(viewport) - 12.0).clamp(150.0, 400.0)
    });
    let left = col()
        .min_w(0.0)
        .gap(8.0)
        .child(navigation(s))
        .children(review(s));
    let right = col()
        .min_w(0.0)
        .gap(8.0)
        .child(display(s))
        .children(working_copy(s))
        .children(copy(s));
    let body = if width >= 338.0 {
        row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(left.w(0.0).grow(1.0))
            .child(super::vertical_rule())
            .child(right.w(0.0).grow(1.0))
    } else {
        col()
            .w_full()
            .gap(8.0)
            .child(left.w_full())
            .child(right.w_full())
    };
    let refresh = (r.has_native_patch() || r.is_local_diff()).then(|| {
        let key = if r.is_local_diff() {
            "local-diff-refresh"
        } else {
            "diff-refresh"
        };
        option(
            menu_control(key, "Refresh patch", false, |s, tx| {
                if s.refresh_patch() {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            })
            .disabled(r.pending || r.worker.is_none()),
            Some("G"),
        )
    });
    Some(
        col()
            .key("diff-option-controls")
            .role("menu")
            .focus_group()
            .label("Patch options")
            .anchored(OPTIONS, Side::Bottom, Align::End, 5.0)
            .focus_return(options_origin(r))
            .w(width)
            .max_h(height)
            .min_w(0.0)
            .padding(8.0)
            .radius(8.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::PANEL))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .on_key(dismiss_options)
            .on_any_press(|_: &mut State, _, press, tx| {
                if (0.0..press.w).contains(&press.x) && (0.0..press.h).contains(&press.y) {
                    tx.live_only();
                    return;
                }
                let pointer = press.window();
                tx.read_presented(OPTIONS, move |s: &mut State, trigger, tx| {
                    if trigger.is_some_and(|([x, y, width, height], _)| {
                        (x..x + width).contains(&pointer.x) && (y..y + height).contains(&pointer.y)
                    }) {
                        // The trigger owns its own click so it can toggle the menu.
                        tx.live_only();
                    } else {
                        s.review.patch_options_open = false;
                    }
                });
            })
            .child(col().w_full().gap(7.0).child(body).children(
                refresh.map(|refresh| col().w_full().gap(5.0).child(divider()).child(refresh)),
            )),
    )
}
