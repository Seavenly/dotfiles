use rune::{El, Key, KeyEvent, TextEdit, Tx, col, row, text_input};

use super::native::{self, FindStatus};
use crate::{
    State, theme,
    ui::{button, color, font, label},
};

const INPUT: &str = "browser-find-input";

#[derive(Default)]
pub(super) struct Find {
    query: TextEdit,
    submitted: String,
    result: FindStatus,
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
    super::keep_report_in_view(s);
    s.html.tools_open = false;
    super::outline::close(s);
    let find = s.html.find.get_or_insert_with(Find::default);
    find.query.set_selection(0, find.query.text.len());
    tx.focus_when_shown(INPUT, true);
}

pub(super) fn open_query(s: &mut State, query: &str, tx: &mut Tx) {
    s.html.find = Some(Find {
        query: TextEdit::new(query),
        ..Find::default()
    });
    open(s, tx);
}

pub(super) fn close(s: &mut State) -> bool {
    if s.html.find.take().is_none() {
        return false;
    }
    native::cancel_find();
    true
}

pub(super) fn dismiss(s: &mut State, tx: &mut Tx) -> bool {
    if !close(s) {
        return false;
    }
    if cfg!(target_os = "android") && !tx.by_keys() && super::can_find(s) {
        let focus = if s.html.find_in_actions() {
            "browser-more"
        } else {
            "browser-find"
        };
        tx.focus_when_shown(focus, false);
    } else {
        super::focus_returned_report(s, tx);
    }
    true
}

pub(super) fn poll(s: &mut State) -> bool {
    let Some(find) = s.html.find.as_mut() else {
        return false;
    };
    let mut result = native::find_status();
    if find.query.text.is_empty() {
        if !find.submitted.is_empty() {
            native::cancel_find();
            find.submitted.clear();
        }
        result = FindStatus::Idle;
    } else if s.html.status == native::Status::Ready
        && (find.query.text != find.submitted || result == FindStatus::Idle)
    {
        find.submit(false);
        return true;
    }
    let changed = find.result != result;
    find.result = result;
    changed
}

impl Find {
    fn submit(&mut self, backwards: bool) {
        self.submitted.clone_from(&self.query.text);
        self.result = native::find(&self.submitted, backwards);
    }
}

fn step(s: &mut State, backwards: bool) {
    if let Some(find) = s.html.find.as_mut()
        && !find.query.text.is_empty()
        && s.html.status == native::Status::Ready
    {
        find.submit(backwards);
    }
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape if event.mods == Default::default() => {
            if !tx.key_repeat() {
                dismiss(s, tx);
            }
        }
        Key::Enter if !event.mods.cmd && !event.mods.alt && !event.mods.ctrl => {
            step(s, event.mods.shift);
        }
        _ => return false,
    }
    true
}

pub(super) fn bar(find: &Find, touch: bool, width: f32) -> El {
    // The query needs 96 points next to three 44-point actions, even with reduced spacing.
    let narrow = touch && width < 245.0;
    let packed = touch && width < 270.0;
    let very_narrow = touch && width < super::FIND_IN_ACTIONS_WIDTH;
    let control_height = if touch { 44.0 } else { 25.0 };
    let result = match find.result {
        FindStatus::Idle | FindStatus::Found(None) => None,
        FindStatus::Found(Some((active, total))) => Some(format!("Match {active} of {total}")),
        FindStatus::Searching => Some("Searching…".into()),
        FindStatus::Missing => Some("No matches".into()),
        FindStatus::Unavailable => Some("Search unavailable".into()),
    };
    let count = if very_narrow && let FindStatus::Found(Some((active, total))) = find.result {
        Some(format!("{active}/{total}"))
    } else {
        None
    };
    let arrow = |key, title, name, backwards| {
        button(key, title, move |s, tx| {
            step(s, backwards);
            if !touch || tx.by_keys() {
                tx.focus(INPUT, true);
            }
        })
        .press_on_return()
        .preserve_focus_on_press(touch)
        .label(name)
        .h(control_height)
        .min_w(if touch { control_height } else { 0.0 })
        .px(8.0)
    };
    let navigation = [
        arrow("browser-find-previous", "↑", "Previous match", true).shortcut_hint("Shift-Enter"),
        arrow("browser-find-next", "↓", "Next match", false).shortcut_hint("Enter"),
    ];
    let status = || {
        result.as_deref().map(|status| {
            let text = if let Some(count) = &count {
                count
            } else if narrow {
                status.strip_prefix("Match ").unwrap_or(status)
            } else {
                status
            };
            label(text)
                .label(status)
                .role("status")
                .live_region(rune::LiveRegion::Polite)
                .truncate()
                .help_when_truncated(status)
        })
    };
    let row_controls = || {
        row()
            .w_full()
            .items_center()
            .gap(if packed { 3.0 } else { 6.0 })
            .px(if packed { 4.0 } else { 10.0 })
    };
    let controls = row_controls()
        .h(if touch { 48.0 } else { 33.0 })
        .child(
            text_input(&find.query, font(12.0, 500.0))
                .key(INPUT)
                .role("searchbox")
                .label("Find in page")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .px(7.0)
                .h(if touch { control_height } else { 26.0 })
                .align_y(rune::Align::Center)
                .color(color(theme::TEXT))
                .placeholder("Find in page…", color(theme::MUTED))
                .on_edit(|s: &mut State| {
                    &mut s.html.find.as_mut().expect("browser find is open").query
                })
                .on_input_key(input_key),
        )
        .children((!touch).then(&status).flatten());
    let close = button("browser-find-close", "×", |s, tx| {
        dismiss(s, tx);
    })
    .press_on_return()
    .label("Close Find")
    .shortcut_hint("Escape")
    .h(control_height)
    .min_w(if touch { control_height } else { 0.0 })
    .px(8.0);
    let (controls, results) = if narrow {
        (
            controls.child(close),
            Some(
                row_controls()
                    .h(44.0)
                    .child(row().grow(1.0).min_w(0.0).children(status()))
                    .children(navigation),
            ),
        )
    } else {
        (
            controls.children(navigation).child(close),
            touch.then(|| row().h(20.0).px(16.0).children(status())),
        )
    };
    col()
        .w_full()
        .fill(color(theme::PANEL))
        .child(controls)
        .children(results)
}
