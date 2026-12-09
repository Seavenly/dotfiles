use collie::hq::PrCondition;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, WaitMode, WaitWrite, theme,
    ui::{
        chrome_button, color, divider, font, form_field, form_overlay, label, primary_button, terminal_for,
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
const LINK: &str = "wait-link";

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
    touch: bool,
    edit: fn(&mut State) -> &mut rune::TextEdit,
) -> El {
    form_field(value)
        .key(key)
        .w_full()
        .h(if touch { 44.0 } else { 34.0 })
        .min_w(0.0)
        .label(label)
        .placeholder(placeholder, color(theme::MUTED))
        .disabled(s.wait_pending.is_some())
        .on_edit(edit)
        .on_input_key(form_key)
}

/// A choice that reads as one: an outlined pill, filled while it is the current choice.
pub(super) fn chip(
    s: &State,
    key: &str,
    title: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, title, selected, action)
        .press_on_return()
        .h(24.0)
        .px(9.0)
        .radius(12.0)
        .border(
            1.0,
            color(if selected {
                theme::PANE_FOCUS
            } else {
                theme::BORDER
            }),
        )
        .disabled(s.wait_pending.is_some())
}

fn chips(children: impl IntoIterator<Item = El>, touch: bool) -> El {
    row()
        .w_full()
        .flex_wrap()
        .gap(5.0)
        .children(children.into_iter().map(|child| {
            if touch {
                child.min_w(44.0).min_h(44.0)
            } else {
                child
            }
        }))
}

/// A section's name, with what is optional about it on the right.
fn heading(title: &str, note: Option<&str>) -> El {
    row()
        .w_full()
        .items_center()
        .child(
            text(title)
                .font(font(12.0, 600.0))
                .color(color(theme::TEXT))
                .grow(1.0),
        )
        .children(note.map(label))
}

fn section(title: &str, note: Option<&str>) -> El {
    col().w_full().gap(6.0).child(heading(title, note))
}

/// How the task comes back, as one segmented control.
fn methods(s: &State, touch: bool) -> El {
    let mut modes = row()
        .role("radiogroup")
        .label("When to return")
        .w_full()
        .h(if touch { 50.0 } else { 30.0 })
        .padding(2.0)
        .gap(2.0)
        .radius(6.0)
        .fill(color(theme::FIELD))
        .border(1.0, color(theme::BORDER));
    for (key, title, mode, focus) in [
        ("wait-mode-manual", "Until cleared", WaitMode::Manual, NOTE),
        ("wait-mode-time", "At a time", WaitMode::Timer, TIME),
        ("wait-mode-pr", "PR changes", WaitMode::Pull, PULL),
    ] {
        let current = s.wait_mode == mode;
        modes = modes.child(
            chrome_button(key, title, current, move |s, tx| {
                s.wait_mode = mode;
                s.wait_error = None;
                tx.focus_when_shown(focus, false);
            })
            .press_on_return()
            .grow(1.0)
            .min_w(0.0)
            .h(if touch { 44.0 } else { 24.0 })
            .px(6.0)
            .role("radio")
            .checked(current)
            .disabled(s.wait_pending.is_some()),
        );
    }
    modes
}

fn note(s: &State, touch: bool) -> El {
    let presets = [
        ("wait-note-ci", "CI", "CI"),
        ("wait-note-review-bot", "Review bot", "Review bot"),
        ("wait-note-review-from", "Review from…", "Review from "),
        ("wait-note-deploy", "Deploy", "Deploy"),
        ("wait-note-merge", "Merge", "Merge"),
    ]
    .map(|(key, title, draft)| {
        chip(s, key, title, s.wait_note.text == draft, move |s, tx| {
            s.wait_note.replace_text(draft);
            s.wait_error = None;
            tx.focus(NOTE, false);
        })
    });
    section(
        "Waiting on",
        (s.wait_mode == WaitMode::Pull).then_some("optional"),
    )
    .child(field(
        s,
        &s.wait_note,
        NOTE,
        "Waiting on",
        "A review, a deploy, an answer in a thread…",
        touch,
        |s| &mut s.wait_note,
    ))
    .child(chips(presets, touch))
}

/// The link the task waits on, such as a Slack thread: pasted, or one the task already keeps.
fn link(s: &State, touch: bool) -> El {
    let kept: Vec<_> = s
        .wait_agent
        .as_deref()
        .map(|agent| crate::command_ui::inspector::links::of_agent(s, agent).collect())
        .unwrap_or_default();
    let picks = kept.into_iter().map(|kept| {
        let url = kept.url.clone();
        let current = s.wait_link.text.trim() == kept.url;
        chip(
            s,
            &format!("wait-link-pick/{}", kept.id),
            &kept.title,
            current,
            move |s, _| {
                let next = if s.wait_link.text.trim() == url {
                    ""
                } else {
                    url.as_str()
                };
                s.wait_link.replace_text(next);
                s.wait_error = None;
            },
        )
        .max_w(220.0)
        .help(&kept.url)
    });
    section("Link", Some("optional"))
        .child(field(
            s,
            &s.wait_link,
            LINK,
            "Link the task waits on",
            "Paste a Slack thread or other link",
            touch,
            |s| &mut s.wait_link,
        ))
        .child(chips(picks, touch))
}

fn when(s: &State, touch: bool) -> El {
    let presets = [
        ("wait-hour", "1 hour", "60"),
        ("wait-two-hours", "2 hours", "120"),
        ("wait-tomorrow", "Tomorrow 9am", "tomorrow 9am"),
    ]
    .map(|(key, title, value)| {
        chip(s, key, title, s.wait_time.text() == value, move |s, _| {
            s.wait_time.replace(value);
            s.wait_error = None;
        })
    });
    col()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(10.0)
                .items_center()
                .child(
                    field(
                        s,
                        s.wait_time.field(),
                        TIME,
                        "When to return",
                        "30m, 2h30m, 4pm, tomorrow 9am",
                        touch,
                        |s| s.wait_time.edit(),
                    )
                    .w(230.0)
                    .shrink(),
                )
                .child(crate::wait_clock_ui::view(s).grow(1.0).min_w(0.0)),
        )
        .child(chips(presets.into_iter().chain([calendar::trigger(s)]), touch))
        .children(calendar::view(s, touch))
}

fn pull(s: &State, touch: bool) -> El {
    let conditions = [
        ("wait-for-approval", PrCondition::Approval),
        ("wait-for-merge", PrCondition::Merge),
        ("wait-for-change", PrCondition::Change),
    ]
    .map(|(key, condition)| {
        chip(
            s,
            key,
            condition.label(),
            s.wait_condition == condition,
            move |s, _| {
                s.wait_condition = condition;
                s.wait_error = None;
            },
        )
    });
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
            touch,
            |s| &mut s.wait_pr,
        ))
        .children(branch::view(s))
        .child(chips(conditions, touch))
        .child(label(ending).wrap())
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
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
    let short = touch && height < 230.0;
    let task = space.map_or_else(
        || subject.to_owned(),
        |space| format!("{subject} · {}", space.label),
    );
    let text_title = text(title).font(font(16.0, 650.0)).color(color(theme::TEXT));
    let task_label = label(&task).truncate().min_w(0.0).help_when_truncated(&task);
    let header = if short {
        row()
            .h(34.0)
            .px(12.0)
            .gap(8.0)
            .items_center()
            .child(text_title)
            .child(task_label.shrink())
    } else {
        col()
            .px(16.0)
            .pt(14.0)
            .pb(12.0)
            .gap(3.0)
            .child(text_title)
            .child(task_label)
    }
    .key("wait-heading")
    .w_full();
    let fields = col()
        .key("wait-fields")
        .w_full()
        .min_h(0.0)
        .shrink()
        .max_h(if short {
            (height - 110.0).max(0.0)
        } else {
            (height - 150.0).max(90.0)
        })
        .padding(if short { 10.0 } else { 16.0 })
        .gap(if short { 12.0 } else { 18.0 })
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(note(s, touch).key("wait-note-section"))
        .child(link(s, touch).key("wait-link-section"))
        .child(
            section("Return", None)
                .key("wait-return-section")
                .child(methods(s, touch))
                .children(match s.wait_mode {
                    WaitMode::Timer => Some(when(s, touch).key("wait-timer-fields")),
                    WaitMode::Pull => Some(pull(s, touch).key("wait-pull-fields")),
                    WaitMode::Manual => Some(
                        label("Stays parked until you clear it or return to the task.")
                            .key("wait-manual-hint")
                            .wrap(),
                    ),
                }),
        );
    let fields = if touch {
        fields.on_layout_tx(|_: &mut State, _, tx| {
            let field = [NOTE, LINK, TIME, PULL]
                .into_iter()
                .find(|key| tx.focused() == Some(*key));
            if let Some(field) = field {
                tx.scroll_center_unless_visible_in_instant("wait-fields", field);
            }
            tx.live_only();
        })
    } else {
        fields
    };
    let error = s.wait_error.as_ref().map(|error| {
        text(error)
            .key("wait-error")
            .role("alert")
            .font(font(12.0, 500.0))
            .color(color(theme::ERROR_TEXT))
            .w_full()
            .px(16.0)
            .pt(8.0)
            .wrap()
            .max_lines(if short { 1 } else { 3 })
            .help_when_truncated(error)
    });
    let can_write = s.wait_pending.is_none() && s.hq_worker.is_some() && terminal.is_some();
    let writing = s.wait_pending.as_ref().map(|pending| pending.write);
    let secondary_height = if touch { 44.0 } else { 28.0 };
    let primary_height = if touch { 44.0 } else { 30.0 };
    let actions = row()
        .w_full()
        .h(if short { 50.0 } else { 56.0 })
        .px(if short { 12.0 } else { 16.0 })
        .gap(8.0)
        .items_center()
        .children(waiting.then(|| {
            with_availability(
                chrome_button(
                    "wait-clear",
                    if writing == Some(WaitWrite::Clear) {
                        "Clearing…"
                    } else {
                        "Clear wait"
                    },
                    false,
                    State::clear_edited_wait,
                )
                .press_on_return()
                .h(secondary_height),
                can_write,
            )
        }))
        .child(el().grow(1.0))
        .child(
            chrome_button("wait-cancel", "Cancel", false, cancel)
                .press_on_return()
                .h(secondary_height)
                .disabled(s.wait_pending.is_some()),
        )
        .child(with_availability(
            primary_button(
                "wait-save",
                if writing == Some(WaitWrite::Save) {
                    "Saving…"
                } else if waiting {
                    "Save"
                } else {
                    "Park"
                },
                State::save_wait,
            )
            .h(primary_height)
            .help("Return saves"),
            can_write,
        ));
    Some(
        form_overlay("wait-overlay", bounds)
            .child(
                col()
                    .key("wait-dialog")
                    .w((width - 32.0).clamp(0.0, 520.0))
                    .max_h((height - 24.0).max(0.0))
                    .min_h(0.0)
                    .role("dialog")
                    .label(title)
                    .modal_tx(s.wait_pending.is_none(), cancel)
                    .on_key(|s, event, tx| {
                        event.mods != Default::default() && form_key(s, event, tx)
                    })
                    .radius(9.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::PANEL))
                    .child(header)
                    .child(divider())
                    .child(fields)
                    .child(divider())
                    .children(error)
                    .child(actions),
            ),
    )
}
