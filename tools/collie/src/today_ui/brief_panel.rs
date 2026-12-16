use std::fmt::Write;

use collie::today::{Brief, Clock, EditorSource, Format, Reference, ReferenceKind, Row, Snapshot};
use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};

use super::{
    ReviewReturn, Today, brief_prose, can_open, copy, plain_key, prefix_key, refs,
    scroll, section_heading, source_panel, standup, surface, warning,
};
use crate::{
    State, theme,
    ui::{anchored_menu, chrome_button, color, controls::target_size, font, label, menu_item},
};

const PANEL: &str = "today-brief";
const SCROLL: &str = "today-brief-scroll";
pub(super) const ACTIONS: &str = "today-brief-actions";
const MAX_BLOCKS: usize = 240;

#[derive(Clone, Copy)]
enum Area {
    Did,
    Meeting,
    Next,
    Markdown,
}

impl Area {
    fn name(self) -> &'static str {
        match self {
            Self::Did => "did",
            Self::Meeting => "meeting",
            Self::Next => "next",
            Self::Markdown => "markdown",
        }
    }

    fn key(self, index: usize) -> String {
        format!("brief/{}/{index}", self.name())
    }
}

pub(super) fn reset(tx: &mut Tx) {
    tx.focus(PANEL, false);
    tx.scroll_to_y(SCROLL, 0.0);
}

pub(super) fn sync(s: &State, new: &Snapshot, tx: &mut Tx) {
    let Some(focus) = tx.focused().filter(|focus| focus.starts_with("brief/")) else {
        return;
    };
    let Some(old) = &s.today.snapshot else {
        return;
    };
    if old.scope == new.scope && old.day == new.day {
        if old.brief == new.brief {
            return;
        }
        if let (Some(before), Some(after)) = (&old.brief, &new.brief)
            && let Some(reference) = rows(before)
                .into_iter()
                .find_map(|(row, references)| references.get(position(focus, &row).flatten()?))
        {
            let mut matching = rows(after).into_iter().flat_map(|(row, references)| {
                references
                    .iter()
                    .enumerate()
                    .filter(move |&(_, candidate)| candidate == reference)
                    .map(move |(index, _)| (row.clone(), index))
            });
            if let (Some((row, index)), None) = (matching.next(), matching.next()) {
                focus_reference(s, &row, index, reference, after.format, tx);
                return;
            }
        }
    }
    reset(tx);
}

fn displayed(today: &Today) -> Option<&Snapshot> {
    let snapshot = today.snapshot.as_ref()?;
    let wanted = today.day.as_deref().unwrap_or(&snapshot.today);
    (wanted == snapshot.day).then_some(snapshot)
}

fn can_edit(snapshot: &Snapshot, brief: &Brief) -> bool {
    snapshot.notes_editor && (brief.format != Format::Missing || brief.issue.is_some())
}

fn close_actions(s: &mut State, tx: &mut Tx) {
    s.today.brief_actions_open = false;
    let trigger = if std::mem::take(&mut s.today.choosing_brief) { "engineering/switch" } else { ACTIONS };
    tx.focus_when_shown(trigger, tx.by_keys());
}

#[derive(Clone, Copy)]
pub(crate) enum BriefAction {
    Engineering,
    Refresh,
    Copy,
    Edit,
}

impl BriefAction {
    const ALL: [Self; 4] = [Self::Refresh, Self::Copy, Self::Edit, Self::Engineering];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Engineering => "engineering/open",
            Self::Refresh => "today-refresh",
            Self::Copy => "today-copy",
            Self::Edit => "today-edit-brief",
        }
    }

    fn title(self, s: &State) -> &'static str {
        match self {
            Self::Engineering => "Engineering brief",
            Self::Refresh => "Refresh brief",
            Self::Copy => "Copy brief",
            Self::Edit if s.today.editing.is_some() => "Opening editor…",
            Self::Edit => "Edit brief",
        }
    }

    fn visible(self, s: &State) -> bool {
        if s.today.engineering.open { return false; }
        match self {
            Self::Engineering => true,
            Self::Refresh => true,
            Self::Copy => document(s).is_some_and(|(_, brief)| brief.format != Format::Missing),
            Self::Edit => document(s).is_some_and(|(snapshot, brief)| can_edit(snapshot, brief)),
        }
    }

    fn enabled(self, s: &State) -> bool {
        match self {
            Self::Engineering => true,
            Self::Refresh => !s.today.pending,
            Self::Copy => true,
            Self::Edit => s.today.editing.is_none() && s.today.worker.is_some(),
        }
    }

    pub(crate) fn command_label(self, s: &State) -> Option<&'static str> {
        if !s.today.open && matches!(self, Self::Engineering) {
            return (s.today.worker.is_some() && !s.show_notifications).then(|| self.title(s));
        }
        (s.today.open
            && !s.epic.open
            && !s.show_notifications
            && s.today.source.is_none()
            && self.visible(s)
            && self.enabled(s))
        .then(|| self.title(s))
    }

    pub(crate) fn run(self, s: &mut State, tx: &mut Tx) {
        if s.today.brief_actions_open {
            close_actions(s, tx);
        }
        if self.command_label(s).is_none() {
            return;
        }
        match self {
            Self::Engineering => {
                if !s.today.open {
                    s.show_today(tx);
                }
                super::engineering::open(s, tx);
            }
            Self::Refresh => s.today.read(s.today.day.clone()),
            Self::Copy => {
                if let Some((snapshot, brief)) = document(s) {
                    tx.copy(brief_text(snapshot, brief));
                }
            }
            Self::Edit => {
                if let Some((snapshot, _)) = document(s) {
                    s.edit_notes(EditorSource::Brief {
                        date: snapshot.day.clone(),
                    });
                }
            }
        }
    }
}

fn document(s: &State) -> Option<(&Snapshot, &Brief)> {
    let snapshot = displayed(&s.today)?;
    Some((snapshot, snapshot.brief.as_ref()?))
}

pub(crate) fn actions_menu(s: &State, touch: bool, content_height: f32) -> Option<El> {
    if !s.today.open
        || !(s.today.brief_actions_open || s.today.choosing_brief)
        || s.today.source.is_some()
        || s.epic.open
        || s.show_notifications
    {
        return None;
    }
    if s.today.choosing_brief {
        let anchor = "engineering/switch";
        return Some(anchored_menu("engineering/chooser", "Choose brief", anchor)
            .modal_tx(true, close_actions)
            .anchored_fit(anchor, Side::Bottom, Align::Start, 4.0)
            .w(164.0)
            .child(menu_item("engineering/morning", "Morning brief", true, close_actions)
                .h(target_size(touch, 28.0)))
            .child(menu_item("engineering/choose", "Engineering brief", false, super::engineering::open)
                .h(target_size(touch, 28.0))));
    }
    let menu = anchored_menu("today-brief-actions-menu", "Brief actions", ACTIONS);
    let menu = if touch {
        let (side, align) = if content_height <= crate::ui::SHORT_WORKSPACE_HEIGHT {
            (Side::Left, Align::Start)
        } else {
            (Side::Bottom, Align::End)
        };
        menu.anchored_fit(ACTIONS, side, align, 4.0)
            .anchored_in(PANEL)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
    } else {
        menu
    };
    Some(
        menu
            .modal_tx(true, close_actions)
            .w(168.0)
            .children(
                BriefAction::ALL
                    .into_iter()
                    .filter(|action| !matches!(action, BriefAction::Engineering) && action.visible(s))
                    .map(|action| {
                        let shortcut = match action {
                            BriefAction::Engineering => "",
                            BriefAction::Refresh => "r in Brief",
                            BriefAction::Copy => "c in Brief",
                            BriefAction::Edit => "e in Brief",
                        };
                        menu_item(action.key(), action.title(s), false, move |s, tx| {
                            action.run(s, tx)
                        })
                        .h(target_size(touch, 28.0))
                        .shortcut_hint(shortcut)
                        .disabled(!action.enabled(s))
                    }),
            ),
    )
}

fn header(s: &State, displayed: Option<&Snapshot>, width: f32, touch: bool) -> El {
    let earlier = s.today.browsing_history();
    let button_height = target_size(touch, 26.0);
    let button_min_width = target_size(touch, 0.0);
    let compact = width < if touch || earlier { 600.0 } else { 500.0 };
    let two_rows = touch && width < 252.0;
    let stacked = touch && !two_rows && width < 350.0;
    let choose = |title: &str| {
        chrome_button("engineering/switch", title, s.today.choosing_brief, |s, tx| {
            s.today.choosing_brief = true;
            if tx.by_keys() {
                tx.focus_when_shown("engineering/choose", true);
            }
        })
        .expanded(s.today.choosing_brief)
        .px(3.0)
        .h(button_height)
        .label("Choose brief")
        .help("Choose Morning or Engineering brief")
    };
    let mut date_label = None;
    let mut time_label = None;
    let desired = s
        .today
        .day
        .as_deref()
        .or_else(|| s.today.snapshot.as_ref().map(|s| s.today.as_str()));
    if let Some(day) = desired {
        let caption = displayed
            .filter(|snapshot| !snapshot.day_label.is_empty())
            .map_or(day, |snapshot| snapshot.day_label.as_str());
        let generated = displayed
            .and_then(|snapshot| snapshot.brief.as_ref())
            .map(|brief| brief.generated.as_str())
            .filter(|value| !value.is_empty());
        let date = if earlier && width >= 500.0 {
            format!("{caption} · Earlier")
        } else {
            caption.to_owned()
        };
        let scope = if earlier {
            format!("Earlier brief, {day}")
        } else {
            day.to_owned()
        };
        let description = if let Some(time) = generated {
            format!("{scope}, generated {time}")
        } else {
            scope
        };
        date_label = Some(
            label(date)
                .key("today-brief-date")
                .color(color(if earlier {
                    theme::WORKING
                } else {
                    theme::MUTED
                }))
                .label(&description)
                .help(&description)
                .min_w(0.0)
                .shrink()
                .truncate(),
        );
        if let Some(time) = generated.filter(|_| !earlier || !compact) {
            let caption = if stacked {
                time.to_owned()
            } else if compact {
                format!("· {time}")
            } else {
                format!("Generated {time}")
            };
            time_label = Some(
                label(caption)
                    .key("today-brief-generated")
                    .font(font(10.5, 500.0).mono())
                    .label(format!("Generated {time}")),
            );
        }
    }
    let today = |s: &mut State, tx: &mut Tx| {
        s.today.read(None);
        reset(tx);
    };
    let current = || {
        chrome_button("today-current", "Today", false, today)
            .label("Return to today's brief")
            .h(button_height)
            .px(if two_rows { 2.0 } else { 8.0 })
            .min_w(button_min_width)
    };
    let identity = if stacked {
        if let Some(day) = &s.today.day {
            // Keep a direct return action on phones without taking space
            // from the historical date or moving the day arrows.
            chrome_button("today-current", "", false, today)
                .label(format!("Viewing {day}. Return to today's brief"))
                .h(button_height)
                .px(0.0)
                .justify_start()
                .child(
                    col()
                        .gap(2.0)
                        .children(date_label)
                        .child(label("Back to today").color(color(theme::LINK))),
                )
        } else {
            // Keep the whole two-line identity inside the same touch target as Back to today.
            let caption = if width < 285.0 { "Brief ▾" } else { "Morning ▾" };
            choose("").px(0.0).justify_start().child(
                col().gap(2.0)
                    .child(row().gap(4.0).items_center()
                        .child(label(caption).color(color(theme::TEXT)))
                        .children(time_label))
                    .children(date_label),
            )
        }
    } else {
        let selector = if touch {
            choose("Morning ▾")
        } else {
            choose("").gap(3.0)
                .child(super::panel_heading(s, "Morning", crate::journal::Panel::Brief))
                .child(label("▾").a11y_hidden())
        };
        row().gap(7.0).items_center().child(selector)
            .children(date_label).children(time_label)
    }
    .min_w(0.0);
    let mut navigation = row().key("today-brief-nav").items_center();
    if touch && !stacked && s.today.day.is_some() {
        navigation = navigation.child(current());
    }
    if two_rows {
        navigation = navigation.w_full().child(el().grow(1.0));
    }
    // Keep the date arrows under the same fingers after changing dates.
    // The first and last day still occupy their corresponding touch slot.
    let reserve = touch
        && s.today
            .snapshot
            .as_ref()
            .is_some_and(|day| day.days.len() > 1);
    for (forward, key, title, glyph, label, shortcut) in [
        (
            false,
            "today-previous",
            "Earlier",
            "‹",
            "Earlier brief",
            "P",
        ),
        (true, "today-next", "Later", "›", "Later brief", "N"),
    ] {
        let available = s.today.adjacent(forward).is_some();
        if available || reserve {
            let arrow = chrome_button(
                key,
                if compact { glyph } else { title },
                false,
                move |s, tx| {
                    s.today.go(forward, tx);
                },
            )
            .label(label)
            .help(format!("{label} ({shortcut})"))
            .h(button_height)
            .min_w(button_min_width);
            navigation = navigation.child(crate::ui::with_availability(arrow, available));
        }
    }
    if !touch && s.today.day.is_some() {
        navigation = navigation.child(current());
    }
    navigation = navigation.child(
        chrome_button(ACTIONS, "⋯", s.today.brief_actions_open, |s, tx| {
            s.today.brief_actions_open = true;
            if tx.by_keys()
                && let Some(action) = BriefAction::ALL
                    .into_iter()
                    .find(|action| action.visible(s) && action.enabled(s))
            {
                tx.focus_when_shown(action.key(), true);
            }
        })
        .press_on_return()
        .label("Brief actions")
        .help("Refresh, copy, or edit the current brief")
        .expanded(s.today.brief_actions_open)
        .h(button_height)
        .min_w(button_min_width),
    );
    if two_rows {
        col().w_full().child(identity.w_full()).child(navigation)
    } else {
        row()
            .w_full()
            .min_h(28.0)
            .gap(5.0)
            .items_center()
            .child(identity.grow(1.0))
            .child(navigation)
    }
}

pub(super) fn view(s: &State, width: f32, touch: bool, show_hints: bool) -> El {
    if let Some(source) = &s.today.source {
        return source_panel(s, source, touch, width);
    }
    if s.today.engineering.open {
        return super::engineering::view(s, width, touch);
    }
    let displayed = displayed(&s.today);
    let mut content = col().w_full().gap(5.0).py(3.0);
    if let Some(error) = &s.today.error {
        content = content.child(crate::ui::controls::Feedback::Error.row(error).key("today-brief-error"));
    }
    content = content.children(s.today.standup.feedback());
    if s.today.pending && displayed.is_none() {
        content = content.child(crate::ui::controls::Feedback::Loading.row("Loading brief…").key("today-brief-loading"));
    } else if let Some(snapshot) = displayed {
        if !snapshot.configured {
            content = content.child(
                copy("Set notes_root in collie/today.json in the Rex host’s configuration directory.")
                    .key("today-brief-configuration"),
            );
        }
        if let Some(issue) = &snapshot.issue {
            content = content.child(warning(issue).key("today-snapshot-issue"));
        }
        if let Some(run) = &snapshot.brief_run {
            content = content.children(standup::panel(snapshot, run, touch));
        }
        if let Some(brief) = &snapshot.brief {
            if let Some(issue) = &brief.issue {
                content = content.child(warning(issue).key("today-brief-issue"));
            }
            match brief.format {
                Format::Missing => {
                    if brief.issue.is_none() && !s.today.standup.in_progress(snapshot) {
                        content = content.child(crate::ui::controls::Feedback::Empty.row("No brief for this day.").key("today-brief-missing"));
                    }
                }
                Format::Markdown => {
                    content = content.child(markdown_view(&brief.markdown).key("today-brief-markdown"));
                }
                Format::Json => {
                    content = content
                        // The header already dates the brief, so the opening section
                        // goes untitled rather than restating its time window.
                        .children(section(s, "", Area::Did, &brief.did, None, touch))
                        .children(section(
                            s,
                            "Meetings",
                            Area::Meeting,
                            &brief.meetings,
                            snapshot
                                .clock
                                .as_ref()
                                .filter(|_| snapshot.day == snapshot.today),
                            touch,
                        ))
                        .children(section(s, "Next", Area::Next, &brief.next, None, touch));
                    if !brief.sources_note.is_empty() {
                        content = content.child(label(&brief.sources_note).key("today-brief-sources").wrap());
                    }
                    if brief.did.is_empty() && brief.meetings.is_empty() && brief.next.is_empty() {
                        content = content.child(
                            crate::ui::controls::Feedback::Empty.row("This brief has no activity or meetings.").key("today-brief-empty"),
                        );
                    }
                }
            }
        }
    }
    surface(s.compact_layout)
        .key(PANEL)
        .focus_return(PANEL)
        .gap(if s.compact_layout { 1.0 } else { 5.0 })
        .focusable(true)
        .on_key(key)
        .child(header(s, displayed, width, touch))
        .child(crate::ui::divider())
        .child(scroll(SCROLL, content))
        .children(show_hints.then(|| key_hints(s, displayed)).flatten())
}

fn key_hints(s: &State, snapshot: Option<&Snapshot>) -> Option<El> {
    if s.heading_focus != Some(crate::journal::Panel::Brief) {
        return None;
    }
    let mut commands = Vec::new();
    let write = snapshot.and_then(|snapshot| standup::write_hint(s, snapshot));
    if let Some((snapshot, brief)) =
        snapshot.and_then(|doc| doc.brief.as_ref().map(|brief| (doc, brief)))
    {
        if brief.format != Format::Missing {
            commands.push(("↑↓", "Rows"));
            if brief
                .did
                .iter()
                .chain(&brief.meetings)
                .chain(&brief.next)
                .flat_map(|row| &row.refs)
                .any(|reference| can_open(s, reference))
            {
                commands.extend([("←→", "Links"), ("↵", "Open")]);
            }
            commands.push(("C", "Copy"));
        }
        if can_edit(snapshot, brief) {
            commands.push(("E", "Edit"));
        }
    }
    commands.extend(write.map(|caption| ("G", caption)));
    crate::ui::key_hints(s, "today-brief-key-hints", &commands, "Focus the terminal")
}

fn brief_text(snapshot: &Snapshot, brief: &Brief) -> String {
    if brief.format == Format::Markdown {
        return brief.markdown.clone();
    }
    let mut output = if snapshot.weekday.is_empty() {
        format!("# Standup, {}", snapshot.day)
    } else {
        format!("# Standup, {} {}", snapshot.weekday, snapshot.day)
    };
    if !brief.window_label.is_empty() {
        let _ = write!(output, " ({})", brief.window_label);
    }
    output.push('\n');
    for (title, rows) in [
        ("Since last standup", &brief.did),
        ("Meetings", &brief.meetings),
        ("Next", &brief.next),
    ] {
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(output, "\n## {title}");
        for row in rows {
            let _ = write!(output, "- **{}:**", markdown_text(&row.title));
            if !row.text.is_empty() {
                let _ = write!(output, " {}", row.text);
            }
            append_citations(&mut output, &row.refs);
            output.push('\n');
        }
    }
    if !brief.items.is_empty() {
        output.push_str("\n## Action items\n");
        for item in &brief.items {
            let _ = write!(output, "- [ ] #{} {}", item.tag, markdown_text(&item.title));
            if !item.source.is_empty() {
                let _ = write!(output, " ({})", markdown_text(&item.source));
            }
            append_citations(&mut output, &item.refs);
            output.push('\n');
        }
    }
    if !brief.sources_note.is_empty() {
        let _ = writeln!(output, "\nSources: {}", brief.sources_note);
    }
    output
}

fn markdown_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '[' | ']' | '*' | '_' | '\x60') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn append_citations(output: &mut String, references: &[Reference]) {
    if references.is_empty() {
        return;
    }
    output.push_str(" (");
    for (index, reference) in references.iter().enumerate() {
        if index > 0 {
            output.push_str(", ");
        }
        let label = markdown_text(&reference.label);
        let url = match reference.kind {
            ReferenceKind::Session => None,
            ReferenceKind::Pr => reference
                .value
                .as_deref()
                .and_then(collie::review::pull_url),
            ReferenceKind::Url => reference.value.clone(),
        };
        if let Some(url) = url {
            let escaped = url
                .replace(' ', "%20")
                .replace('<', "%3C")
                .replace('>', "%3E")
                .replace('\\', "%5C");
            let _ = write!(output, "[{label}](<{escaped}>)");
        } else if reference.kind == ReferenceKind::Session {
            let _ = write!(output, "chat: {label}");
        } else {
            output.push_str(&label);
        }
    }
    output.push(')');
}

fn focus_row(key: String) -> El {
    col()
        .key(key)
        .w_full()
        .gap(3.0)
        .px(8.0)
        .py(6.0)
        .radius(4.0)
        .focus_fill(color(theme::CHROME))
        .focusable(true)
        .tab_index(-1)
        .focus_within_ring(1.0, -1.0, color(theme::ACCENT))
}

fn now_line(clock: &Clock) -> El {
    row()
        .key("brief-now")
        .w_full()
        .gap(8.0)
        .items_center()
        .label(format!("Current time {}", clock.label))
        .child(
            text(format!("Now {}", clock.label))
                .font(font(10.5, 650.0).mono())
                .color(color(theme::ACCENT)),
        )
        .child(
            el().grow(1.0)
                .h(1.0)
                .fill(color(theme::ACCENT))
                .opacity(0.65),
        )
}

fn row_context(key: &str) -> String {
    format!("brief-row-context/{key}")
}

fn reveal_row(tx: &mut Tx, key: &str, format: Format) {
    let target = if format == Format::Json {
        row_context(key)
    } else {
        key.to_owned()
    };
    tx.scroll_into_view_in(SCROLL, target);
}

pub(crate) fn reveal_focused_link(tx: &mut Tx) {
    // Brief's key hints take space from its scroll viewport when keyboard focus enters.
    if let Some(key) = tx
        .focused()
        .filter(|key| key.starts_with("brief/") && key.contains("/ref/"))
    {
        tx.scroll_into_view_in(SCROLL, key.to_owned());
    }
}

pub(super) fn reveal_reference(s: &State, origin: &ReviewReturn, tx: &mut Tx) {
    let Some(brief) = displayed(&s.today).and_then(|snapshot| snapshot.brief.as_ref()) else {
        return;
    };
    if let Some((row, index)) = rows(brief).into_iter().find_map(|(row, references)| {
        let index = position(&origin.focus, &row).flatten()?;
        (references.get(index) == Some(&origin.reference)).then_some((row, index))
    }) {
        focus_reference(s, &row, index, &origin.reference, brief.format, tx);
    }
}

fn focus_reference(
    s: &State,
    row: &str,
    index: usize,
    reference: &Reference,
    format: Format,
    tx: &mut Tx,
) {
    reveal_row(tx, row, format);
    if can_open(s, reference) {
        let key = format!("{row}/ref/{index}");
        tx.scroll_into_view_in(SCROLL, &key);
        tx.focus_when_shown(key, true);
    } else {
        tx.focus_when_shown(row, true);
    }
}

fn section(
    s: &State,
    title: &str,
    area: Area,
    rows: &[Row],
    clock: Option<&Clock>,
    touch: bool,
) -> Option<El> {
    if rows.is_empty() {
        return None;
    }
    let mut head = (!title.is_empty()).then(|| {
        row()
            .w_full()
            .items_center()
            .gap(8.0)
            .child(section_heading(title))
    });
    // Items sit apart, and each item's title, prose and links get a little air.
    let mut panel = col().key(format!("today-brief-section/{}", area.name())).w_full().gap(8.0);
    let clock_width = if rows
        .iter()
        .any(|row| row.clock.as_ref().is_some_and(|label| label.len() > 5))
    {
        63.0
    } else {
        38.0
    };
    let mut next_clock = clock;
    for (index, item) in rows.iter().enumerate() {
        let key = area.key(index);
        let past = clock.is_some_and(|now| item.at.is_some_and(|at| at < now.at));
        let mut group = col()
            .key(row_context(&key))
            .w_full()
            .gap(3.0)
            .children(head.take());
        if !past && let Some(now) = next_clock.take() {
            group = group.child(now_line(now));
        }
        let mut card = focus_row(key.clone()).gap(5.0).label(&item.title);
        if !item.title.is_empty() {
            let title = text(item.name.as_deref().unwrap_or(&item.title))
                .font(font(13.0, if item.clock.is_some() { 520.0 } else { 650.0 }))
                .wrap()
                .color(color(if past { theme::MUTED } else { theme::TEXT }));
            let title = if let Some(clock) = &item.clock {
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(
                        text(clock)
                            .w(clock_width)
                            .font(font(11.0, 560.0).mono())
                            .color(color(if past { theme::MUTED } else { theme::TEXT })),
                    )
                    .child(title.grow(1.0).min_w(0.0))
            } else {
                title
            };
            card = card.child(title);
        }
        if !item.text.is_empty() {
            card = card.child(brief_prose::view(&item.text, past));
        }
        group = group.child(card.children(refs(s, &key, &item.refs, touch)));
        if index + 1 == rows.len()
            && let Some(now) = next_clock.take()
        {
            group = group.child(now_line(now));
        }
        panel = panel.child(group);
    }
    Some(panel)
}

#[derive(Clone, Copy)]
enum Block<'a> {
    Heading(&'a str),
    Paragraph(&'a str),
    Code(&'a str),
}

fn markdown_blocks(source: &str) -> Vec<Block<'_>> {
    let mut result = Vec::new();
    let mut rest = source.trim_start_matches('\n');
    while !rest.is_empty() && result.len() <= MAX_BLOCKS {
        let newline = rest.find('\n').unwrap_or(rest.len());
        let first = &rest[..newline];
        let trailing = rest.get(newline.saturating_add(1)..).unwrap_or("");
        if first.trim().is_empty() {
            rest = trailing;
            continue;
        }
        let first = first.trim_start();
        let fence = ["```", "~~~"]
            .into_iter()
            .find(|marker| first.starts_with(marker));
        if let Some(fence) = fence {
            // Fences are one keyboard stop even when the code contains blank lines.
            let end = trailing
                .split_inclusive('\n')
                .scan(0, |offset, line| {
                    let start = *offset;
                    *offset += line.len();
                    Some((start, *offset, line))
                })
                .find(|(_, _, line)| line.trim_start().starts_with(fence));
            let (code, next) = end.map_or((trailing, ""), |(start, end, _)| {
                (trailing[..start].trim_end_matches('\n'), &trailing[end..])
            });
            result.push(Block::Code(code));
            rest = next;
            continue;
        }
        if first.starts_with('#') && first.trim_start_matches('#').starts_with(' ') {
            result.push(Block::Heading(first.trim_start_matches('#').trim()));
            rest = trailing;
            continue;
        }
        let mut end = newline;
        for line in trailing.split_inclusive('\n') {
            if line.trim().is_empty() || (!line.starts_with([' ', '\t']) && markdown_break(line)) {
                break;
            }
            end += 1 + line.trim_end_matches('\n').len();
        }
        result.push(Block::Paragraph(&rest[..end]));
        rest = rest.get(end.saturating_add(1)..).unwrap_or("");
    }
    result
}

fn markdown_break(line: &str) -> bool {
    ["# ", "##", "- ", "* ", "+ ", "```", "~~~"]
        .into_iter()
        .any(|prefix| line.starts_with(prefix))
        || line.split_once(". ").is_some_and(|(number, _)| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn markdown_view(source: &str) -> El {
    let blocks = markdown_blocks(source);
    let mut document = col().w_full().gap(6.0);
    for (index, block) in blocks.iter().take(MAX_BLOCKS).enumerate() {
        let content = match block {
            Block::Heading(title) => text(*title)
                .font(font(13.0, 680.0))
                .color(color(theme::TEXT))
                .wrap(),
            Block::Paragraph(body) => copy(body),
            Block::Code(code) => text(*code)
                .font(font(11.5, 475.0).mono())
                .color(color(theme::TEXT))
                .wrap(),
        };
        document = document.child(focus_row(Area::Markdown.key(index)).child(content));
    }
    if blocks.len() > MAX_BLOCKS {
        document = document.child(label("Copy brief to read the remaining text.").wrap());
    }
    document
}

fn rows(brief: &Brief) -> Vec<(String, &[Reference])> {
    if brief.format == Format::Markdown {
        return (0..markdown_blocks(&brief.markdown).len().min(MAX_BLOCKS))
            .map(|index| (Area::Markdown.key(index), [].as_slice()))
            .collect();
    }
    [
        (Area::Did, &brief.did),
        (Area::Meeting, &brief.meetings),
        (Area::Next, &brief.next),
    ]
    .into_iter()
    .flat_map(|(area, rows)| {
        rows.iter()
            .enumerate()
            .map(move |(index, row)| (area.key(index), row.refs.as_slice()))
    })
    .collect()
}

fn position(key: &str, row: &str) -> Option<Option<usize>> {
    let rest = key.strip_prefix(row)?;
    if rest.is_empty() {
        Some(None)
    } else {
        Some(Some(rest.strip_prefix("/ref/")?.parse().ok()?))
    }
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if prefix_key(s, event, tx) {
        return true;
    }
    if !plain_key(event) {
        return false;
    }
    match &event.key {
        Key::Escape => {
            tx.focus("terminal", false);
            return true;
        }
        Key::PageUp | Key::PageDown if !event.mods.shift => {
            tx.scroll_page(SCROLL, if event.key == Key::PageDown { 1 } else { -1 });
            tx.live_only();
            return true;
        }
        Key::Text(key) if key == "g" && !tx.key_repeat() => return s.generate_brief(tx),
        Key::Text(key) if key == "r" => {
            if !tx.key_repeat() {
                BriefAction::Refresh.run(s, tx);
            }
            return true;
        }
        Key::Text(key) if key == "p" => return s.today.go(false, tx),
        Key::Text(key) if key == "n" => return s.today.go(true, tx),
        _ => {}
    }
    let Some(snapshot) = displayed(&s.today) else {
        return false;
    };
    let Some(brief) = snapshot.brief.as_ref() else {
        return false;
    };
    if matches!(&event.key, Key::Text(letter) if letter == "e") && can_edit(snapshot, brief) {
        if !tx.key_repeat() {
            BriefAction::Edit.run(s, tx);
        }
        return true;
    }
    if brief.format == Format::Missing {
        return false;
    }
    let action = match &event.key {
        Key::Up => "k",
        Key::Down => "j",
        Key::Left => "h",
        Key::Right => "l",
        Key::Home => "home",
        Key::End => "end",
        Key::Enter => "open",
        Key::Text(letter) => letter.as_str(),
        _ => return false,
    };
    if action == "c" {
        BriefAction::Copy.run(s, tx);
        return true;
    }
    if !matches!(action, "k" | "j" | "h" | "l" | "home" | "end" | "open") {
        return false;
    }
    let rows = rows(brief);
    if rows.is_empty() {
        return false;
    }
    let focused = tx.focused().unwrap_or("");
    let selected = rows
        .iter()
        .enumerate()
        .find_map(|(index, (row, _))| position(focused, row).map(|reference| (index, reference)));
    let last = rows.len() - 1;
    let movement = match action {
        "k" => Some(selected.map_or(0, |(index, _)| index.saturating_sub(1))),
        "j" => Some(selected.map_or(0, |(index, _)| (index + 1).min(last))),
        "home" => Some(0),
        "end" => Some(last),
        _ => None,
    };
    if let Some(index) = movement {
        let row = &rows[index].0;
        tx.focus(row, true);
        reveal_row(tx, row, brief.format);
        return true;
    }
    if selected.is_none() && focused != PANEL {
        return false;
    }
    let (index, picked) = selected.unwrap_or((0, None));
    let (row, refs) = &rows[index];
    let mut options = refs
        .iter()
        .enumerate()
        .filter(|(_, reference)| can_open(s, reference));
    let first = options.clone().next().map(|(index, _)| index);
    let current = picked.or(first);
    let next = match action {
        "h" => current
            .and_then(|current| {
                options
                    .clone()
                    .take_while(|(index, _)| *index < current)
                    .last()
            })
            .or_else(|| options.next()),
        "l" => current
            .and_then(|current| options.clone().find(|(index, _)| *index > current))
            .or_else(|| options.last()),
        "open" if !tx.key_repeat() => {
            if let Some(index) = current
                && let Some(reference) = refs
                    .get(index)
                    .filter(|reference| can_open(s, reference))
                    .cloned()
            {
                s.today_ref(&reference, &format!("{row}/ref/{index}"), tx);
                return true;
            }
            return false;
        }
        _ => return true,
    };
    if let Some((index, reference)) = next {
        focus_reference(s, row, index, reference, brief.format, tx);
    }
    true
}
