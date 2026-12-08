use std::time::Duration;

use collie::{
    backend::Target,
    terminal_screen::{TerminalFrame, WheelBehavior},
    worker::{Command, Connection, PassiveTerminal},
};
use rune::{El, Tx, WheelEvent, col, row, text};

use super::{CommandView, pane_sizes, tab_name, vertical_rule};
use crate::{
    State, terminal, theme,
    ui::{chrome_button, color, divider, font, label, menu_item, primary_button, terminal_for},
};

#[derive(Default)]
pub(super) struct Companion {
    requested: Option<(u64, Target)>,
    height: f32,
    wheel: f32,
}

pub(crate) fn toggle(s: &mut State, _: &mut Tx) {
    let Some(target) = s
        .snapshot
        .selected
        .clone()
        .filter(|target| terminal_for(s, target).is_some())
    else {
        return;
    };
    let pin = (s.command.navigation().pinned_terminal.as_ref() != Some(&target)).then_some(target);
    CommandView::change_navigation(s, move |navigation| navigation.pinned_terminal = pin.clone());
    super::terminal_tools::reset(s);
}

fn unpin(s: &mut State, tx: &mut Tx) {
    CommandView::change_navigation(s, |navigation| navigation.pinned_terminal = None);
    tx.focus("terminal", false);
}

fn visible(s: &State) -> Option<&Target> {
    if s.epic.open || s.today.open || s.review.open || super::split::visible(s) {
        return None;
    }
    #[cfg(collie_webview)]
    if s.html.open() {
        return None;
    }
    let pinned = s.command.navigation().pinned_terminal.as_ref()?;
    if s.snapshot.selected.as_ref() == Some(pinned) || terminal_for(s, pinned).is_none() {
        return None;
    }
    Some(pinned)
}

pub(crate) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return false;
    }
    let epoch = s.snapshot.connection_epoch;
    let target = visible(s).cloned();
    let request = target.clone().map(|target| (epoch, target));
    if s.command.companion.requested == request {
        return false;
    }
    if s.send(Command::Companion(target)) {
        s.command.companion.requested = request;
        s.command.companion.wheel = 0.0;
        return true;
    }
    tx.wake_after(Duration::from_millis(150));
    false
}

#[cfg(all(target_os = "android", feature = "android-client"))]
pub(crate) fn reset_reader(s: &mut State) {
    s.command.companion.requested = None;
    s.command.companion.wheel = 0.0;
}

pub(crate) fn pin_button(s: &State) -> El {
    let current = s.snapshot.selected.is_some()
        && s.command.navigation().pinned_terminal == s.snapshot.selected;
    menu_item(
        "pin-terminal",
        if current {
            "Unpin terminal"
        } else {
            "Pin terminal"
        },
        current,
        toggle,
    )
}

fn activate(s: &mut State, target: &Target, tx: &mut Tx) {
    if visible(s) != Some(target) {
        return;
    }
    let previous = s.snapshot.selected.clone();
    CommandView::change_navigation(s, move |navigation| {
        navigation.pinned_terminal = previous.clone();
    });
    s.open_terminal(target, tx);
}

fn scroll(s: &mut State, target: &Target, event: WheelEvent, tx: &mut Tx) -> bool {
    if event.mods.alt || event.dx.abs() > event.dy.abs() || !event.dy.is_finite() || event.dy == 0.0
    {
        return false;
    }
    let Some(frame) = s
        .snapshot
        .companion
        .as_ref()
        .and_then(|preview| preview.output.as_ref().ok())
    else {
        return false;
    };
    if frame.wheel != WheelBehavior::History || &frame.target != target || visible(s) != Some(target) {
        return false;
    }
    if !terminal::passive_wheel_matches(s, event, PassiveTerminal::Companion, target) {
        tx.live_only();
        return true;
    }
    let cell_h = terminal::cell_height(s);
    let wheel = &mut s.command.companion.wheel;
    *wheel -= event.dy;
    let lines = (*wheel / cell_h) as isize;
    if lines == 0 {
        tx.live_only();
        return true;
    }
    *wheel -= lines as f32 * cell_h;
    let steady = s.notice.is_empty();
    if terminal::passive_scroll(s, PassiveTerminal::Companion, target.clone(), lines) && steady {
        tx.live_only();
    }
    true
}

fn output(s: &State, frame: &TerminalFrame) -> El {
    let rows = terminal::preview_rows(s, s.command.companion.height);
    let preview = terminal::companion(s, frame, rows);
    terminal::passive_preview_gestures(s, preview, frame, PassiveTerminal::Companion, scroll)
        .on_layout_tx(|s: &mut State, [_, _, _, height], tx| {
            let row_height = terminal::cell_height(s);
            terminal::measure_preview(&mut s.command.companion.height, height, row_height, tx);
        })
}

fn pane(s: &State, target: &Target) -> El {
    let name = s
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == target && agent.archived_at.is_none())
        .map(|agent| agent.title.as_str())
        .or_else(|| terminal_for(s, target).map(tab_name))
        .unwrap_or("Terminal");
    let open = target.clone();
    let preview = s
        .snapshot
        .companion
        .as_ref()
        .filter(|preview| &preview.target == target);
    let reading_history = preview.is_some_and(|preview| {
        preview
            .output
            .as_ref()
            .is_ok_and(|frame| frame.reading_history)
    });
    let compact = s.compact_layout;
    let button_height = if compact { 44.0 } else { 27.0 };
    let title = row()
        .h(if compact { 44.0 } else { 36.0 })
        .w_full()
        .px(8.0)
        .items_center()
        .gap(6.0)
        .fill(color(theme::PANEL))
        .child(
            text(format!("Pinned · {name}"))
                .font(font(12.0, 650.0))
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(name),
        )
        .children(reading_history.then(|| {
            terminal::passive_return_live(
                s,
                "companion-return-live",
                PassiveTerminal::Companion,
                target,
            )
            .h(button_height)
            .px(8.0)
        }))
        .child(
            chrome_button(
                "activate-companion",
                if compact { "Activate" } else { "Make active" },
                false,
                move |s, tx| activate(s, &open, tx),
            )
            .label("Make active")
            .press_on_return()
            .focus_ring(1.0, -1.0, color(theme::LINK))
            .h(button_height)
            .px(8.0),
        )
        .child(
            chrome_button("unpin-companion", "Unpin", false, unpin)
                .press_on_return()
                .focus_ring(1.0, -1.0, color(theme::LINK))
                .h(button_height)
                .px(8.0),
        );
    let body = match preview.map(|preview| &preview.output) {
        Some(Ok(frame)) => output(s, frame),
        Some(Err(error)) => col()
            .grow(1.0)
            .padding(12.0)
            .gap(8.0)
            .child(label(error).wrap())
            .child(
                row().child(primary_button("retry-companion", "Retry output", |s, _| {
                    s.command.companion.requested = None
                })),
            ),
        None => col()
            .grow(1.0)
            .padding(12.0)
            .child(label("Reading terminal output…").role("status")),
    };
    col()
        .key("pinned-terminal")
        .label("Read-only terminal output")
        .min_w(0.0)
        .min_h(0.0)
        .fill(color(theme::CANVAS))
        .child(title)
        .child(divider())
        .child(body)
}

pub(crate) fn layout(s: &State, work: El) -> El {
    let Some(target) = visible(s) else {
        return work;
    };
    let output = pane(s, target);
    let width = pane_sizes::work_width(s);
    if width >= 820.0 {
        row()
            .key("companion-side-by-side")
            .grow(1.0)
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .child(work)
            .child(vertical_rule())
            .child(output.w((width * 0.42).min(525.0)).h_full())
    } else {
        col()
            .key("companion-stacked")
            .grow(1.0)
            .w_full()
            .min_w(0.0)
            .min_h(0.0)
            .child(work)
            .child(divider())
            .child(output.w_full().h_frac(0.36).min_h(108.0).max_h(235.0))
    }
}
