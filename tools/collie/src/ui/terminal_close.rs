use rune::{Color, El, ScrollSpec, col, el, row, text};

use crate::{
    State, command_ui, theme,
    ui::{chrome_button, color, danger_button, divider, font, label, with_availability},
};

pub(super) fn dialog(s: &State, height: f32) -> Option<El> {
    let confirm = s.confirm_close.as_ref()?;
    let target = confirm.target.clone();
    let tracked = s.active_terminal_agent(&target);
    let current = confirm.same_owner(tracked);
    let (title, explanation, action) = match (current, tracked) {
        (false, _) => (
            "The conversation changed".into(),
            Some("Cancel and reopen the close confirmation for the current task."),
            None,
        ),
        (true, Some(agent)) if agent.background_viewer => (
            "Close Claude viewer?".into(),
            Some("Claude keeps this job running. Reopen the viewer from Archive."),
            Some("Close viewer"),
        ),
        (true, Some(agent)) => (
            format!("Archive {}?", agent.title),
            Some("Resume this conversation from Archive."),
            Some("Archive session"),
        ),
        (true, None) => {
            let pane = command_ui::split::selected_in_group(s, &target);
            let undoable = s.native_close_available();
            let noun = if pane { "pane" } else { "terminal" };
            let title = if undoable {
                format!("Close this {noun}?")
            } else {
                format!("Close this {noun} and its running process?")
            };
            (
                title,
                undoable.then_some("Use Undo terminal close in the palette within about a minute."),
                Some(if pane { "Close pane" } else { "Close terminal" }),
            )
        }
    };
    let assessable = current && tracked.is_none_or(|agent| !agent.background_viewer);
    let mut body = col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .padding(15.0)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text(&title)
                .font(font(16.0, 650.0))
                .color(color(theme::TEXT))
                .wrap(),
        )
        .children(explanation.map(|message| label(message).wrap()))
        .children(
            (current && confirm.assess)
                .then(|| command_ui::worktrees::close_checkout(s, &target))
                .flatten(),
        );
    if assessable && s.hq_worker.is_some() {
        let expected = target.clone();
        body = body.child(
            row().child(
                chrome_button(
                    "open-task-cleanup",
                    "Close task and clean up…",
                    false,
                    move |s, tx| {
                        if s.close_confirmation_is_current(&expected) {
                            crate::task_cleanup_ui::open(s, &expected, tx);
                        }
                    },
                )
                .press_on_return()
                .label("Close task and clean up"),
            ),
        );
    }
    let mut actions = row().w_full().padding(12.0).gap(6.0).items_center();
    if assessable && s.hq_expected() && !confirm.assess {
        let expected = target.clone();
        actions = actions.child(with_availability(
            chrome_button("inspect-close", "Check checkout", false, move |s, tx| {
                if s.close_confirmation_is_current(&expected)
                    && let Some(confirm) = &mut s.confirm_close
                {
                    confirm.assess = true;
                    tx.focus_when_shown("cancel-close", tx.by_keys());
                }
            })
            .press_on_return(),
            s.hq_worker.is_some(),
        ));
    }
    let actions = actions
        .child(el().grow(1.0))
        .child(
            chrome_button(
                "cancel-close",
                "Cancel",
                false,
                State::cancel_terminal_close,
            )
            .press_on_return(),
        )
        .children(action.map(|title| {
            danger_button("confirm-close", title, move |s, _| {
                s.confirm_terminal_close(&target);
            })
        }));
    Some(
        el().key("terminal-close-overlay")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.52))
            .padding(12.0)
            .center()
            .child(
                col()
                    .key("terminal-close-dialog")
                    .role("dialog")
                    .label(title)
                    .modal_tx(true, State::cancel_terminal_close)
                    .w_full()
                    .max_w(495.0)
                    .max_h((height - 24.0).clamp(0.0, 408.0))
                    .min_h(0.0)
                    .radius(9.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::PANEL))
                    .child(body)
                    .child(divider())
                    .child(actions),
            ),
    )
}
