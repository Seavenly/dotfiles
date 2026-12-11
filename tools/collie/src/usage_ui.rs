use std::{
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

use collie::hq::usage::{Account, Provider, Snapshot, Window};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, form_overlay, label, relative_age, unix_time},
};

const POLL: Duration = Duration::from_millis(150);
const CLOSE: &str = "usage-close";

#[derive(Default)]
pub(super) struct Dialog {
    return_focus: Option<String>,
    connection_epoch: u64,
    pending: Option<Receiver<Result<Snapshot, String>>>,
    snapshot: Snapshot,
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
    if s.usage.is_some() {
        return;
    }
    s.usage = Some(Dialog {
        return_focus: tx.focused().map(str::to_owned),
        connection_epoch: s.snapshot.connection_epoch,
        ..Default::default()
    });
    refresh(s, tx);
    tx.focus_when_shown(CLOSE, tx.by_keys());
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.usage.take() {
        tx.focus_when_shown(
            dialog.return_focus.as_deref().unwrap_or("show-finder"),
            tx.by_keys(),
        );
    }
}

fn refresh(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = &mut s.usage else { return };
    if dialog.pending.is_some() {
        return;
    }
    dialog.snapshot.message = None;
    match s.hq_worker.as_ref().map(|worker| worker.read_usage()) {
        Some(Ok(pending)) => {
            dialog.pending = Some(pending);
            tx.wake_after(POLL);
        }
        Some(Err(error)) => dialog.snapshot.message = Some(error.to_string()),
        None => {
            dialog.snapshot.message =
                Some("Connect to a Rex host with Collie HQ to see usage.".into())
        }
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.usage else {
        return false;
    };
    if dialog.connection_epoch != s.snapshot.connection_epoch {
        close(s, tx);
        return true;
    }
    let Some(pending) = &dialog.pending else {
        return false;
    };
    let response = match pending.try_recv() {
        Ok(response) => response,
        Err(TryRecvError::Disconnected) => Err("Could not load account usage.".into()),
        Err(TryRecvError::Empty) => {
            tx.wake_after(POLL);
            return false;
        }
    };
    dialog.pending = None;
    match response {
        Ok(snapshot) => dialog.snapshot = snapshot,
        Err(error) => dialog.snapshot.message = Some(error),
    }
    true
}

fn pace(window: &Window, now: u64) -> Option<f32> {
    let remaining = window.resets_at?.checked_sub(now)?;
    let duration = window.duration_seconds.filter(|length| *length > 0)?;
    (remaining > 0 && remaining <= duration)
        .then(|| 100.0 * (duration - remaining) as f32 / duration as f32)
}

fn meter(window: &Window, now: u64) -> El {
    let used = window.used.clamp(0.0, 100.0);
    let ink = if used >= 95.0 {
        theme::WORKING
    } else {
        theme::ACCENT
    };
    let reset = match window.resets_at {
        Some(at) if at <= now => "Reset window reached".to_owned(),
        Some(at) => match relative_age(now, at).as_deref() {
            Some("now") => "Resets in less than a minute".to_owned(),
            Some(remaining) => format!("Resets in {remaining}"),
            None => "Reset time unavailable".to_owned(),
        },
        None => "Reset time unavailable".to_owned(),
    };
    let usage = format!("{used:.0}% used");
    let pace = pace(window, now);
    let track = row()
        .pin(Some(0.0), Some(3.0), Some(0.0), None)
        .h(5.0)
        .radius(2.5)
        .clip_rounded(2.5)
        .fill(color(theme::BORDER))
        .children((used > 0.0).then(|| el().w(0.0).h_full().grow(used).fill(color(ink))))
        .children((used < 100.0).then(|| el().w(0.0).h_full().grow(100.0 - used)));
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(label(&window.label).grow(1.0).min_w(0.0).wrap())
                .child(
                    text(&usage)
                        .font(font(12.0, 550.0).mono())
                        .color(color(theme::TEXT)),
                ),
        )
        .child(
            el().w_full()
                .h(11.0)
                .a11y_hidden()
                .child(track)
                .children(pace.map(|point| {
                    row()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .child(el().w(0.0).grow(point))
                        .child(
                            el().key("usage-pace-marker")
                                .w(2.0)
                                .h_full()
                                .radius(1.0)
                                .fill(color(theme::TEXT)),
                        )
                        .child(el().w(0.0).grow(100.0 - point))
                })),
        )
        .child(label(&reset).label(pace.map_or_else(
            || reset.clone(),
            |point| format!("{reset}. Even usage pace: {point:.0}%"),
        )))
}

fn account(account: &Account, show_label: bool, now: u64) -> El {
    let title = if show_label && !account.label.is_empty() {
        format!("{} · {}", account.provider.name(), account.label)
    } else {
        account.provider.name().to_owned()
    };
    col()
        .w_full()
        .gap(9.0)
        .padding(10.0)
        .radius(6.0)
        .fill(color(theme::PANEL))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    text(title)
                        .font(font(13.0, 650.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .children(
                    account
                        .captured_at
                        .and_then(|at| relative_age(at, now))
                        .map(|age| {
                            label(if age == "now" {
                                "Checked now".into()
                            } else {
                                format!("Checked {age} ago")
                            })
                        }),
                ),
        )
        .children(account.windows.iter().map(|window| meter(window, now)))
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.usage.as_ref()?;
    let pending = dialog.pending.is_some();
    let now = unix_time();
    let mut content = col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .padding(8.0)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if let Some(message) = &dialog.snapshot.message {
        content = content.child(label(message).role("status").wrap().padding(6.0));
    }
    if dialog
        .snapshot
        .accounts
        .iter()
        .flat_map(|account| &account.windows)
        .any(|window| pace(window, now).is_some())
    {
        content = content.child(label("Tick marks show even-use pace.").wrap().px(4.0));
    }
    if pending && dialog.snapshot.accounts.is_empty() {
        content = content.child(label("Checking usage…").role("status").padding(6.0));
    } else if (s.hq_worker.is_some() && dialog.snapshot.message.is_none())
        || !dialog.snapshot.accounts.is_empty()
    {
        for provider in [Provider::Codex, Provider::Claude] {
            let mut entries = dialog
                .snapshot
                .accounts
                .iter()
                .filter(|entry| entry.provider == provider)
                .peekable();
            if entries.peek().is_none() {
                content = content.child(
                    label(format!(
                        "{} usage isn’t available on this host.{}",
                        provider.name(),
                        if provider == Provider::Claude { " Claude Code reports limits after a turn with its usage status line enabled." } else { "" }
                    ))
                    .wrap()
                    .padding(6.0),
                );
            } else {
                let multiple = entries.clone().count() > 1;
                content = content.children(entries.map(|entry| account(entry, multiple, now)));
            }
        }
    }
    let action_height = if touch { 44.0 } else { 28.0 };
    Some(
        form_overlay("usage-overlay", bounds).padding(6.0).child(
            col()
                .key("usage-dialog")
                .role("dialog")
                .label("Agent usage")
                .modal_tx(true, close)
                .w_full()
                .max_w(width.min(480.0))
                .max_h((height - 12.0).max(action_height))
                .fill(color(theme::CHROME))
                .radius(8.0)
                .child(
                    row()
                        .w_full()
                        .shrink_by(0.0)
                        .px(8.0)
                        .gap(4.0)
                        .items_center()
                        .h(action_height)
                        .child(
                            text("Agent usage")
                                .font(font(15.0, 650.0))
                                .color(color(theme::TEXT))
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            chrome_button("usage-refresh", "Refresh", false, refresh)
                                .h(action_height)
                                .disabled(pending || s.hq_worker.is_none()),
                        )
                        .child(chrome_button(CLOSE, "Close", false, close).h(action_height)),
                )
                .child(divider())
                .child(content),
        ),
    )
}
