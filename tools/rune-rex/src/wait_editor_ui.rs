use rune::{Color, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_rex_prototype::hq::PrCondition;

use crate::{
    State, WaitMode, WaitWrite, theme,
    ui::{
        button, chrome_button, color, divider, font, form_field, label, terminal_for,
        with_availability,
    },
};

mod branch;
mod calendar;
mod timer;
pub(crate) use branch::{BranchLookup, poll as poll_branch};
pub(crate) use calendar::Calendar;
pub(crate) use timer::TimerDraft;

const NOTE: &str = "wait-note";
const TIME: &str = "wait-time";
const PULL: &str = "wait-pr";

fn cancel(s: &mut State, tx: &mut Tx) {
    if s.wait_pending.is_some() {
        return;
    }
    let focus = s
        .wait_return_focus
        .take()
        .unwrap_or_else(|| "terminal".into());
    if s.dismiss_wait(false) {
        tx.focus_when_shown(focus, false);
    }
}

fn form_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let primary = mods.cmd
        && !mods.alt
        && if cfg!(target_os = "macos") {
            !mods.ctrl
        } else {
            !mods.logo
        };
    if event.key == Key::Backspace && primary && mods.shift && s.wait_edit_id.is_some() {
        if !tx.key_repeat() {
            s.clear_edited_wait(tx);
        }
        return true;
    }
    if event.key != Key::Enter || !(mods == Default::default() || (primary && !mods.shift)) {
        return false;
    }
    if !tx.key_repeat() {
        s.save_wait(tx);
    }
    true
}

fn field(
    s: &State,
    value: &rune::TextEdit,
    key: &'static str,
    label: &str,
    placeholder: &str,
    edit: fn(&mut State) -> &mut rune::TextEdit,
) -> El {
    form_field(value)
        .key(key)
        .w_full()
        .min_w(0.0)
        .label(label)
        .placeholder(placeholder, color(theme::MUTED))
        .disabled(s.wait_pending.is_some())
        .on_edit(edit)
        .on_input_key(form_key)
}

fn methods(s: &State) -> El {
    let mut modes = row()
        .role("radiogroup")
        .label("When to return")
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(5.0);
    for (key, title, mode, focus) in [
        ("wait-mode-manual", "Until cleared", WaitMode::Manual, NOTE),
        ("wait-mode-time", "Time", WaitMode::Timer, TIME),
        ("wait-mode-pr", "Pull request", WaitMode::Pull, PULL),
    ] {
        modes = modes.child(
            chrome_button(key, title, s.wait_mode == mode, move |s, tx| {
                s.wait_mode = mode;
                s.wait_error = None;
                tx.focus_when_shown(focus, false);
            })
            .role("radio")
            .checked(s.wait_mode == mode)
            .disabled(s.wait_pending.is_some()),
        );
    }
    modes
}

fn note(s: &State) -> El {
    let mut choices = row().w_full().flex_wrap().gap(4.0);
    for (key, title, draft) in [
        ("wait-note-ci", "CI", "CI"),
        ("wait-note-review-bot", "Review bot", "Review bot"),
        ("wait-note-review-from", "Review from…", "Review from "),
        ("wait-note-deploy", "Deploy", "Deploy"),
        ("wait-note-merge", "Merge", "Merge"),
    ] {
        choices = choices.child(
            chrome_button(key, title, s.wait_note.text == draft, move |s, tx| {
                s.wait_note.replace_text(draft);
                s.wait_error = None;
                tx.focus(NOTE, false);
            })
            .disabled(s.wait_pending.is_some()),
        );
    }
    col()
        .w_full()
        .gap(5.0)
        .child(label("Waiting on"))
        .child(field(
            s,
            &s.wait_note,
            NOTE,
            "Waiting on",
            "CI, a review, a deploy…",
            |s| &mut s.wait_note,
        ))
        .child(choices)
}

fn when(s: &State) -> El {
    let mut presets = row().w_full().gap(5.0).flex_wrap();
    for (key, title, value) in [
        ("wait-hour", "1 hour", "60"),
        ("wait-two-hours", "2 hours", "120"),
        ("wait-tomorrow", "Tomorrow 9am", "tomorrow 9am"),
    ] {
        presets = presets.child(
            chrome_button(key, title, s.wait_time.text() == value, move |s, _| {
                s.wait_time.replace(value);
                s.wait_error = None;
            })
            .disabled(s.wait_pending.is_some()),
        );
    }
    presets = presets.child(calendar::trigger(s));
    col()
        .w_full()
        .gap(6.0)
        .child(field(
            s,
            s.wait_time.field(),
            TIME,
            "When to return",
            "Minutes, 2h30m, or tomorrow 9am",
            |s| s.wait_time.edit(),
        ))
        .child(presets)
        .children(calendar::view(s))
        .child(crate::wait_clock_ui::view(s))
}

fn pull(s: &State) -> El {
    let mut conditions = row()
        .w_full()
        .flex_wrap()
        .gap(5.0)
        .items_center()
        .child(label("Wait for"));
    for (key, condition) in [
        ("wait-for-approval", PrCondition::Approval),
        ("wait-for-merge", PrCondition::Merge),
        ("wait-for-change", PrCondition::Change),
    ] {
        conditions = conditions.child(
            chrome_button(
                key,
                condition.label(),
                s.wait_condition == condition,
                move |s, _| {
                    s.wait_condition = condition;
                    s.wait_error = None;
                },
            )
            .disabled(s.wait_pending.is_some()),
        );
    }
    let ending = match s.wait_condition {
        PrCondition::Approval => {
            "Ends on human approval, new changes requested, new check failures, or closure."
        }
        PrCondition::Merge => "Ends when the pull request merges or closes.",
        PrCondition::Change => {
            "Ends on new review activity, comments, pushes, or check status changes."
        }
    };
    col()
        .w_full()
        .gap(6.0)
        .child(field(
            s,
            &s.wait_pr,
            PULL,
            "Pull request reference",
            "GitHub URL or owner/repository#number",
            |s| &mut s.wait_pr,
        ))
        .children(branch::view(s))
        .child(conditions)
        .child(label(ending).wrap())
}

pub(super) fn view(s: &State, width: f32, height: f32) -> Option<El> {
    let target = s.wait_target.as_ref()?;
    let terminal = terminal_for(s, target);
    let space = s
        .snapshot
        .sessions
        .iter()
        .find(|entry| entry.session_id == target.session);
    let waiting = s.wait_edit_id.is_some();
    let subject = s
        .active_terminal_agent(target)
        .map(|agent| agent.title.as_str())
        .or_else(|| terminal.map(|terminal| terminal.display_name()))
        .unwrap_or("Terminal unavailable");
    let title = if waiting {
        "Edit wait"
    } else {
        "Park this task"
    };
    let header = col()
        .w_full()
        .padding(13.0)
        .gap(3.0)
        .child(
            text(title)
                .font(font(16.0, 650.0))
                .color(color(theme::TEXT)),
        )
        .child(
            label(space.map_or_else(
                || subject.to_owned(),
                |space| format!("{subject} · {}", space.label),
            ))
            .truncate(),
        );
    let fields = col()
        .key("wait-fields")
        .w_full()
        .min_h(0.0)
        .max_h((height - 150.0).max(90.0))
        .padding(13.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(note(s))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(label("Until"))
                .child(methods(s)),
        )
        .children(match s.wait_mode {
            WaitMode::Timer => Some(when(s)),
            WaitMode::Pull => Some(pull(s)),
            WaitMode::Manual => None,
        })
        .children(s.wait_error.as_ref().map(|error| {
            text(error)
                .key("wait-error")
                .role("alert")
                .font(font(12.0, 500.0))
                .color(color(theme::BLOCKED))
                .wrap()
        }));
    let can_write = s.wait_pending.is_none() && s.hq_worker.is_some() && terminal.is_some();
    let actions = row()
        .w_full()
        .h(53.0)
        .px(13.0)
        .gap(8.0)
        .items_center()
        .children(waiting.then(|| {
            with_availability(
                chrome_button(
                    "wait-clear",
                    if s.wait_pending == Some(WaitWrite::Clear) {
                        "Clearing…"
                    } else {
                        "Clear wait"
                    },
                    false,
                    State::clear_edited_wait,
                ),
                can_write,
            )
        }))
        .child(el().grow(1.0))
        .child(button("wait-cancel", "Cancel", cancel).disabled(s.wait_pending.is_some()))
        .child(with_availability(
            button(
                "wait-save",
                if s.wait_pending == Some(WaitWrite::Save) {
                    "Saving…"
                } else if waiting {
                    "Save"
                } else {
                    "Park"
                },
                State::save_wait,
            )
            .fill(color(theme::SELECTED)),
            can_write,
        ));
    Some(
        el().key("wait-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.54))
            .center()
            .child(
                col()
                    .key("wait-dialog")
                    .w((width - 32.0).clamp(0.0, 520.0))
                    .role("dialog")
                    .label(title)
                    .modal_tx(s.wait_pending.is_none(), cancel)
                    .on_key(form_key)
                    .radius(9.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::PANEL))
                    .child(header)
                    .child(divider())
                    .child(fields)
                    .child(divider())
                    .child(actions),
            ),
    )
}
