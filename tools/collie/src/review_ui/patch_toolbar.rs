use collie::worktree::DiffScope;
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, row, text};

use super::{
    Detail, FileRail, Layout, PatchContext, Selection, detail_tools, diff, drafts, files,
    local_comments, sizing, thread_marks, working_copy_scopes,
};
use crate::{
    State,
    command_ui::CommandView,
    theme,
    ui::{chrome_button, color, divider, font, menu_item},
};

mod filter;
mod options;

use options::{Control, Item, Section, item, option, section};

pub(super) const OPTIONS: &str = "diff-options";

pub(super) struct Filter {
    query: TextEdit,
    selected: usize,
    origin: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Navigate,
    Copy,
    Review,
    Compare,
    Display,
}

impl Group {
    const ALL: [Self; 5] = [
        Self::Navigate,
        Self::Copy,
        Self::Review,
        Self::Compare,
        Self::Display,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Navigate => "patch-options-navigate",
            Self::Copy => "patch-options-copy",
            Self::Review => "patch-options-review",
            Self::Compare => "patch-options-compare",
            Self::Display => "patch-options-display",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Navigate => "More navigation",
            Self::Copy => "Copy",
            Self::Review => "Review",
            Self::Compare => "Compare",
            Self::Display => "Display",
        }
    }
}

pub(super) fn toggle_options(s: &mut State, tx: &mut Tx, from_patch: bool) {
    s.review.patch_options_open = !s.review.patch_options_open;
    s.review.patch_options_group = None;
    s.review.patch_options_filter = None;
    if s.review.patch_options_open {
        if s.compact_layout && s.patch_search_visible() {
            s.review.close_find(tx, false);
        }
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
    if s.review.patch_options_open {
        let handled = filter::key(s, event, tx);
        if handled || s.review.patch_options_filter.is_some() {
            return handled;
        }
    }
    let closing_key =
        event.key == Key::Escape || matches!(&event.key, Key::Text(key) if key == "o");
    if !closing_key || event.mods != Default::default() || !s.review.patch_options_open {
        return false;
    }
    if tx.key_repeat() {
        tx.live_only();
    } else if event.key == Key::Escape && s.review.patch_options_group.is_some() {
        leave_group(s, tx);
    } else {
        s.review.patch_options_open = false;
        s.review.patch_options_filter = None;
        tx.focus_when_shown(options_origin(&s.review), true);
    }
    true
}

fn options_active(s: &State) -> bool {
    s.review.open
        && s.review.patch_options_open
        && matches!(s.review.detail, Detail::Diff(_))
        && !s.show_notifications
        && !s.epic.open
        && !s.today.open
}

pub(crate) fn android_back(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    crate::system_back::is_back(event)
        && options_active(s)
        && s.review_detail_visible()
        && s.compact_drawer.is_none()
        && !crate::command_ui::workspace_overlay_open(s)
        && !super::drafts::open(s)
        && !files::open(s)
        && dismiss_options(s, event, tx)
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

pub(super) fn reveal_patch(s: &mut State, _tx: &mut Tx) -> bool {
    #[cfg(collie_webview)]
    if s.show_review_diff(_tx) {
        return true;
    }
    let revealed = !s.review_detail_visible();
    if s.compact_layout {
        s.compact_review_pane = super::CompactPane::Detail;
    }
    revealed
}

pub(crate) fn find_in_patch(s: &mut State, tx: &mut Tx) {
    if !navigation_available(s) {
        return;
    }
    let revealed = reveal_patch(s, tx);
    let origin = if revealed {
        None
    } else if s.review.patch_options_open {
        Some(options_origin(&s.review))
    } else {
        (tx.focused() == Some(OPTIONS)).then_some(OPTIONS)
    };
    s.review.patch_options_open = false;
    if s.review.finder.open && !revealed {
        s.review.close_find(tx, false);
    } else {
        s.review.open_find(tx, origin);
    }
}

// Always leave enough room for the title and the options trigger. Linked
// reports and focused hunks have dedicated scope controls in the same space.
pub(super) fn reading_actions(s: &State, touch: bool) -> (bool, bool) {
    let r = &s.review;
    if r.file().is_none() || r.report_origin.is_some() || r.hunk_focus.is_some() || r.is_local_diff() {
        return (false, false);
    }
    let width = r.patch_width();
    if touch {
        (width >= 285.0, width >= 372.0)
    } else {
        (width >= 480.0, width >= 560.0)
    }
}

pub(super) fn options_button(options: bool, caption: &str, height: f32) -> El {
    let trigger = chrome_button(OPTIONS, caption, options, |s, tx| {
        toggle_options(s, tx, false);
    })
    .label("Patch options")
    .h(height)
    .gap(4.0)
    .child(
        text("▾")
            .font(font(10.0, 550.0))
            .color(color(theme::MUTED))
            .a11y_hidden(),
    )
    .press_on_return()
    .shortcut_hint("o in diff")
    .expanded(options)
    .on_key(dismiss_options);
    if options {
        trigger
    } else {
        trigger.help("Navigate the patch, change the display, or switch views")
    }
}

pub(super) fn view(s: &State, touch_controls: bool, compact_report_tools: bool) -> El {
    let r = &s.review;
    let options = r.patch_options_open;
    let height = if touch_controls {
        TOUCH_ROW_HEIGHT
    } else if r.compact_patch {
        24.0
    } else {
        28.0
    };
    let (show_find, show_wrap) = reading_actions(s, touch_controls);
    let caption = if r.compact_patch || (touch_controls && show_find) {
        "Options"
    } else {
        "Patch options"
    };
    let trigger = options_button(options, caption, height);
    row()
        .key("review-patch-toolbar")
        .min_w(0.0)
        .items_center()
        .gap(4.0)
        .children(local_comments::button(r, touch_controls))
        .children(report_scope_button(r, height, compact_report_tools))
        .children(show_wrap.then(|| {
            chrome_button("diff-wrap-toggle", "Wrap", r.display.wrap_lines, toggle_wrap)
                .h(height)
                .min_w(height)
                .checked(r.display.wrap_lines)
                .label("Wrap lines")
                .help("Wrap long lines")
                .shortcut_hint("w in diff")
                .preserve_focus_on_press(true)
        }))
        .children(show_find.then(|| {
            chrome_button("diff-find-toggle", "", r.finder.open, find_in_patch)
                .size(height, height)
                .px(0.0)
                .label("Find in patch")
                .help("Find in patch")
                .shortcut_hint(format!("{}F", crate::command_ui::navigation::PRIMARY))
                .expanded(r.finder.open)
                .child(crate::ui::search_icon())
        }))
        .child(trigger)
}

fn report_scope_button(r: &super::ReviewState, height: f32, compact: bool) -> Option<El> {
    if r.hunk_focus.is_some() {
        return Some(
            chrome_button("diff-hunk-focus-exit", "Exit focus", false, |s, tx| {
                s.review.toggle_hunk_focus(tx);
            })
            .h(height)
            .press_on_return()
            .label("Exit hunk focus")
            .shortcut_hint("h or Escape"),
        );
    }
    let (title, short) = if r.linked_patch_expanded()? {
        ("Show linked changes", "Linked")
    } else if r.is_local_diff() {
        ("Show all hunks", "All hunks")
    } else {
        ("Show full patch", "Full patch")
    };
    Some(
        chrome_button("diff-scope-linked", if compact { short } else { title }, false, |s, tx| {
            s.review.toggle_report_scope(tx)
        })
        .h(height)
        .min_w(if compact { 44.0 } else { 0.0 })
        .label(title)
        .press_on_return()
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

fn hunk_button(r: &super::ReviewState, forward: bool) -> Item {
    let (key, label, help) = if forward {
        ("diff-next-hunk", "Next hunk", "Next hunk (J)")
    } else {
        ("diff-prev-hunk", "Previous hunk", "Previous hunk (K)")
    };
    item(key, label, false, move |s, tx| {
        if s.review.step_hunk(forward, tx) {
            s.review.patch_options_open = false;
            tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
        }
    })
    .disabled(r.hunk_destination(forward).is_none())
    .help(help)
}

fn discussion_button(forward: bool) -> Item {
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
    item(key, label, false, move |s, tx| {
        if thread_marks::navigate(s, tx, forward) {
            s.review.patch_options_open = false;
        }
    })
    .help(help)
}

fn navigation(s: &State) -> Section {
    let r = &s.review;
    let primary = crate::command_ui::navigation::PRIMARY;
    let go = format!("{primary}P");
    let find = format!("{primary}F");
    let mut controls = vec![
        option(
            item("diff-file-picker", "Go to file", false, go_to_file)
                .help("Jump to a changed file by name or path"),
            Some(&go),
        ),
        option(
            item("diff-find", "Find in patch", r.finder.open, find_in_patch)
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
            item("diff-hunk-focus", title, false, |s, tx| {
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

fn choice(
    key: &'static str,
    caption: &'static str,
    selected: bool,
    apply: impl Fn(&mut State, &mut Tx) + 'static,
) -> Item {
    item(key, caption, selected, move |s, tx| {
        s.review.patch_options_open = false;
        apply(s, tx);
        tx.focus_when_shown(options_origin(&s.review), tx.by_keys());
    })
}

fn layout_choices(s: &State) -> Control {
    Control::Choices(
        "Layout",
        Box::new(
            [
                ("diff-layout-auto", "Auto", Layout::Auto),
                ("diff-layout-split", "Split", Layout::Split),
                ("diff-layout-stacked", "Stacked", Layout::Stacked),
            ]
            .map(|(key, caption, layout)| {
                choice(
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
                })
            }),
        ),
    )
}

fn file_rail_choices(s: &State) -> Control {
    Control::Choices(
        "File rail",
        Box::new(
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
                choice(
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
                .help(help)
            }),
        ),
    )
}

fn agent_choices(s: &State) -> Control {
    use sizing::AgentPlacement::{Auto, Below, Beside};
    Control::Choices(
        "Agent",
        Box::new(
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
                choice(
                    key,
                    caption,
                    s.command.review_agent_placement() == placement,
                    move |s, tx| {
                        sizing::set_agent_placement(s, placement, tx);
                    },
                )
                .help(help)
            }),
        ),
    )
}

fn display(s: &State) -> Section {
    let r = &s.review;
    let mut controls = vec![
        layout_choices(s),
        option(
            item("diff-wrap", "Wrap lines", r.display.wrap_lines, toggle_wrap),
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
            item(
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
            item(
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

fn review(s: &State) -> Option<Section> {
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
                item("diff-drafts", &title, false, |s, tx| {
                    s.review.patch_options_open = false;
                    drafts::list(s, tx);
                })
                .help("Read or edit local notes for this patch"),
                None,
            ),
            option(
                item("diff-ask-agent", "Ask agent about line", false, |s, tx| {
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
            item("diff-open-editor", "Open line in editor", false, |s, _| {
                if diff::open_highlight_editor(s) {
                    s.review.patch_options_open = false;
                }
            })
            .disabled(r.editor.opening() || !diff::has_editor_line(r)),
            Some("E"),
        ));
    }
    (!controls.is_empty()).then(|| section("Notes and questions", controls))
}

fn copy(s: &State) -> Option<Section> {
    let r = &s.review;
    let mut controls: Vec<_> = r
        .file()
        .map(|_| {
            option(
                item("diff-copy-path", "Copy path", false, diff::copy_path).disabled(r.pending),
                None,
            )
        })
        .into_iter()
        .collect();
    if r.can_copy_line_context() {
        controls.push(option(
            item("diff-copy-agent-context", "Copy line", false, |s, tx| {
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
            item("diff-copy-hunk-context", "Copy hunk", false, |s, tx| {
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
            item(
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
            item("diff-copy-linked", "Copy linked changes", false, |s, tx| {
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

fn working_copy(s: &State) -> Option<Section> {
    let r = &s.review;
    let Some(Selection::Local { scope, .. }) = r.selection.as_ref() else {
        return None;
    };
    let comparing = r.patch_options_open && r.patch_options_group == Some(Group::Compare);
    if (r.report_origin.is_none() && !s.compact_layout && !comparing)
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
                    item(key, label, selected, move |s, tx| {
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

fn other_views(s: &State) -> Option<Section> {
    let revision = s.review.selection_revision;
    let controls: Vec<_> = [detail_tools::Tool::Overview, detail_tools::Tool::Tuicr]
        .into_iter()
        .filter_map(|tool| {
            let label = tool.command_label(s)?;
            Some(option(
                item(tool.key(), label, false, move |s, tx| {
                    if s.review.selection_revision != revision || tool.command_label(s).is_none() {
                        return;
                    }
                    s.review.patch_options_open = false;
                    let fallback = if matches!(tool, detail_tools::Tool::Overview) {
                        detail_tools::BUTTON
                    } else {
                        options_origin(&s.review)
                    };
                    tx.focus_when_shown(fallback, tx.by_keys());
                    tool.run(s, tx);
                }),
                None,
            ))
        })
        .collect();
    (!controls.is_empty()).then(|| section("Open view", controls))
}

struct Menu {
    navigation: Section,
    other_views: Option<Section>,
    review: Option<Section>,
    display: Section,
    compare: Option<Section>,
    copy: Option<Section>,
    refresh: Option<Control>,
}

impl Menu {
    fn actions(&self) -> impl Iterator<Item = &Control> {
        [
            Some(&self.navigation),
            self.other_views.as_ref(),
            self.review.as_ref(),
            Some(&self.display),
            self.compare.as_ref(),
            self.copy.as_ref(),
        ]
        .into_iter()
        .flatten()
        .flat_map(|section| &section.controls)
        .chain(self.refresh.iter())
    }

    fn sections(&self, group: Group) -> [Option<&Section>; 2] {
        match group {
            Group::Navigate => [Some(&self.navigation), None],
            Group::Copy => [self.copy.as_ref(), None],
            Group::Review => [self.other_views.as_ref(), self.review.as_ref()],
            Group::Compare => [self.compare.as_ref(), None],
            Group::Display => [Some(&self.display), None],
        }
    }

    fn primary_actions(&self, group: Group) -> impl Iterator<Item = &Control> {
        self.sections(group)[0]
            .into_iter()
            .flat_map(|section| &section.controls)
            .skip(if group == Group::Navigate { 2 } else { 0 })
    }

    fn group_actions(&self, group: Group) -> impl Iterator<Item = &Control> {
        self.primary_actions(group).chain(
            self.sections(group)[1]
                .into_iter()
                .flat_map(|section| &section.controls),
        )
    }
}

pub(super) fn group_for_action(s: &State, key: &str) -> Option<Group> {
    let menu = menu(s);
    Group::ALL.into_iter().find(|&group| {
        menu.group_actions(group)
            .flat_map(Control::candidates)
            .any(|(item, _)| item.key == key)
    })
}

fn menu(s: &State) -> Menu {
    let r = &s.review;
    let refresh = (r.has_native_patch() || r.is_local_diff()).then(|| {
        let key = if r.is_local_diff() {
            "local-diff-refresh"
        } else {
            "diff-refresh"
        };
        option(
            item(key, "Refresh patch", false, |s, tx| {
                if s.refresh_patch() {
                    s.review.patch_options_open = false;
                    tx.focus_when_shown(s.review.patch_keyboard_target(), tx.by_keys());
                }
            })
            .disabled(r.pending || r.worker.is_none()),
            Some("G"),
        )
    });
    Menu {
        navigation: navigation(s),
        other_views: other_views(s),
        review: review(s),
        display: display(s),
        compare: working_copy(s),
        copy: copy(s),
        refresh,
    }
}

const TOUCH_ROW_HEIGHT: f32 = 44.0;
const MENU: &str = "diff-option-controls";
const BACK: &str = "patch-options-back";

pub(super) fn owns_focus(tx: &Tx) -> bool {
    tx.focus_within(MENU)
}

fn leave_group(s: &mut State, tx: &mut Tx) {
    if let Some(group) = s.review.patch_options_group.take() {
        tx.scroll_to_y(MENU, 0.0);
        tx.focus_when_shown(group.key(), tx.by_keys());
    }
}

fn group_trigger(group: Group, row_height: f32) -> El {
    menu_item(group.key(), group.title(), false, move |s, tx| {
        s.review.patch_options_group = Some(group);
        tx.scroll_to_y(MENU, 0.0);
        tx.focus_when_shown(BACK, tx.by_keys());
    })
    .press_on_return()
    .h(row_height)
    .px(7.0)
    .gap(5.0)
    .child(
        text("›")
            .font(font(12.0, 550.0))
            .color(color(theme::MUTED))
            .a11y_hidden(),
    )
}

fn menu_body(menu: &Menu, group: Option<Group>, row_height: f32) -> El {
    let header = row()
        .w_full()
        .items_center()
        .justify_between()
        .children(group.map(|group| {
            chrome_button(BACK, &format!("‹  {}", group.title()), false, leave_group)
                .label(format!("Back from {}", group.title()))
                .shortcut_hint("Escape")
                .press_on_return()
                .h(row_height)
        }))
        .child(rune::el().grow(1.0))
        .child(filter::trigger(row_height));
    if let Some(group) = group {
        return col()
            .w_full()
            .gap(5.0)
            .child(header)
            .child(divider())
            .children(
                menu.primary_actions(group)
                    .map(|control| control.view(row_height)),
            )
            .children(menu.sections(group)[1].map(|section| section.view(row_height)));
    }
    col()
        .w_full()
        .gap(4.0)
        .child(header)
        .children(
            menu.navigation
                .controls
                .iter()
                .take(2)
                .map(|control| control.view(row_height)),
        )
        .child(divider())
        .children(
            Group::ALL
                .into_iter()
                .filter(|&group| menu.group_actions(group).next().is_some())
                .map(|group| group_trigger(group, row_height)),
        )
        .children(
            menu.refresh
                .as_ref()
                .map(|control| control.view(row_height)),
        )
}

pub(crate) fn popover(
    s: &State,
    cx: &rune::Cx<State>,
    [_, top, _, viewport_height]: [f32; 4],
    touch_controls: bool,
) -> Option<El> {
    let r = &s.review;
    if !options_active(s) {
        return None;
    }
    let (row_height, height) = if touch_controls {
        (TOUCH_ROW_HEIGHT, 440.0)
    } else {
        let height = r.companion_size.viewport().map_or(285.0, |viewport| {
            (f32::from(viewport) - 12.0).clamp(150.0, 285.0)
        });
        (24.0, height)
    };
    // The keyboard can leave room for the search field and results only if the
    // filter uses the full height of the active display area.
    let filter_bounds = if s.compact_layout && r.patch_options_filter.is_some() {
        cx.layout("review-detail")
            .filter(|[_, _, _, height]| *height < 180.0)
            .map(|[x, y, pane_width, _]| {
                let width = (pane_width - 16.0).clamp(0.0, 312.0);
                let bottom = top + viewport_height - 8.0;
                let room_for_result = row_height * 2.0 + 24.0;
                let y = (y + 8.0).min(bottom - room_for_result).max(top + 8.0);
                [x + (pane_width - width) / 2.0, y, width, (bottom - y).clamp(0.0, height)]
            })
    } else {
        None
    };
    let height = filter_bounds.map_or(height, |bounds| bounds[3]);
    let menu = menu(s);
    let body = r.patch_options_filter.as_ref().map_or_else(
        || menu_body(&menu, r.patch_options_group, row_height),
        |search| filter::view(search, &menu, height, row_height),
    );
    let popover = if let Some([x, y, width, _]) = filter_bounds {
        col().pin(Some(x), Some(y), None, None).w(width)
    } else {
        col()
            .anchored_fit(OPTIONS, Side::Bottom, Align::End, 5.0)
            .anchored_in("review-detail")
            .w(312.0)
    };
    Some(
        popover
            .key(MENU)
            .role(if r.patch_options_filter.is_some() {
                "dialog"
            } else {
                "menu"
            })
            .focus_group()
            .label("Patch options")
            .focus_return(options_origin(r))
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
            .child(body),
    )
}
