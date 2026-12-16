use std::{
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

use collie::hq::usage::{Account, Provider, Snapshot, Source, Window};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, servers, theme,
    ui::{chrome_button, color, divider, font, form_overlay, label, relative_age, unix_time},
};

const POLL: Duration = Duration::from_millis(150);
const CLOSE: &str = "usage-close";

#[derive(Default)]
pub(super) struct Dialog {
    return_focus: Option<String>,
    source: Option<Source>,
    server: String,
    pending: Option<Receiver<Result<Snapshot, String>>>,
    snapshot: Snapshot,
    next_tick: Option<u64>,
}

pub(crate) fn button() -> El {
    chrome_button("show-agent-usage", "Usage", false, open)
        .label("Agent usage")
        .h(44.0)
        .min_w(44.0)
        .press_on_return()
}

fn initial_server(s: &State) -> String {
    if !servers::multiple(s) {
        return String::new();
    }
    let selected = servers::active(s);
    servers::list(s)
        .into_iter()
        .filter(|server| server.hq)
        .max_by_key(|server| {
            (
                server.enabled,
                s.hq_worker
                    .as_ref()
                    .is_some_and(|worker| worker.has_server(&server.id)),
                selected == server.id,
                server.primary,
            )
        })
        .map(|server| server.id)
        .unwrap_or_default()
}

fn select_server(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(dialog) = &mut s.usage else { return };
    if !dialog.switch_server(id) {
        return;
    }
    tx.scroll_to_instant("usage-content", 0., 0.);
    load_usage(s, tx, false);
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
    if s.usage.is_some() {
        return;
    }
    let server = initial_server(s);
    let origin = tx.focused().map(str::to_owned);
    open_for(s, tx, server, origin);
}

// A detour through server settings can change the connection. Re-read
// account data for the same host, never reuse the previous worker's reply.
pub(super) fn open_for(s: &mut State, tx: &mut Tx, server: String, return_focus: Option<String>) {
    if servers::multiple(s) {
        tx.scroll_into_view_in("usage-servers", format!("usage-server/{server}"));
    }
    s.usage = Some(Dialog {
        server,
        return_focus,
        ..Default::default()
    });
    load_usage(s, tx, false);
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

fn load_usage(s: &mut State, tx: &mut Tx, refresh: bool) {
    let enabled = s
        .usage
        .as_ref()
        .is_some_and(|dialog| servers::is_enabled(s, &dialog.server));
    let Some(dialog) = &mut s.usage else { return };
    if dialog.pending.is_some() {
        return;
    }
    dialog.snapshot.message = None;
    if !enabled {
        tx.scroll_to_instant("usage-content", 0., 0.);
        dialog.snapshot.message = Some("Connect this server to see its account limits.".into());
        return;
    }
    match s
        .hq_worker
        .as_ref()
        .map(|worker| worker.request_usage(&dialog.server, refresh))
    {
        Some(Ok(pending)) => {
            dialog.source = s.hq_worker.as_ref().and_then(|hq| hq.usage_source(&dialog.server));
            dialog.pending = Some(pending);
            tx.wake_after(POLL);
        }
        Some(Err(error)) => {
            tx.scroll_to_instant("usage-content", 0., 0.);
            dialog.snapshot.message = Some(error.to_string());
        }
        None => {
            dialog.snapshot.message =
                Some("Usage requires a connection to Collie HQ on this server.".into())
        }
    }
}

// Countdown labels round up to minutes relative to each provider's reset.
// Schedule only a local repaint, including the instant the limit expires.
fn seconds_to_tick(now: u64, resets: impl Iterator<Item = u64>) -> u64 {
    resets
        .filter(|&at| at > now)
        .map(|at| (at - now - 1) % 60 + 1)
        .min()
        .unwrap_or(60)
}

impl Dialog {
    // A provider account can appear on several hosts. Replace the entire
    // snapshot and drop the old receiver before requesting another host.
    fn switch_server(&mut self, id: &str) -> bool {
        if self.server == id {
            return false;
        }
        self.server = id.into();
        self.source = None;
        self.pending = None;
        self.snapshot = Snapshot::default();
        self.next_tick = None;
        true
    }

    fn schedule_tick(&mut self, now: u64, tx: &mut Tx) {
        if self.snapshot.accounts.is_empty() {
            self.next_tick = None;
            return;
        }
        let resets = self
            .snapshot
            .accounts
            .iter()
            .flat_map(|account| &account.windows)
            .filter_map(|window| window.resets_at);
        let delay = seconds_to_tick(now, resets);
        self.next_tick = Some(now + delay);
        tx.wake_after(Duration::from_secs(delay));
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.usage else {
        return false;
    };
    if let Some(source) = &dialog.source
        && s.hq_worker.as_ref().is_none_or(|hq| !source.current(hq, &dialog.server))
    {
        close(s, tx);
        return true;
    }
    let now = unix_time();
    let tick = dialog
        .next_tick
        .is_some_and(|at| at <= now || at - now > 60);
    if tick {
        dialog.schedule_tick(now, tx);
    }
    let Some(pending) = &dialog.pending else {
        return tick;
    };
    let response = match pending.try_recv() {
        Ok(response) => response,
        Err(TryRecvError::Disconnected) => Err("Could not load account usage.".into()),
        Err(TryRecvError::Empty) => {
            tx.wake_after(POLL);
            return tick;
        }
    };
    dialog.pending = None;
    match response {
        Ok(snapshot) => {
            dialog.snapshot = snapshot;
            dialog.schedule_tick(now, tx);
        }
        Err(error) => dialog.snapshot.message = Some(error),
    }
    if dialog.snapshot.message.is_some() {
        // A refresh can retain stale meters and the previous scroll offset.
        tx.scroll_to_instant("usage-content", 0., 0.);
    }
    true
}

fn pace(window: &Window, now: u64) -> Option<f32> {
    let remaining = window.resets_at?.checked_sub(now)?;
    let duration = window.duration_seconds.filter(|length| *length > 0)?;
    (remaining > 0 && remaining <= duration)
        .then(|| 100.0 * (duration - remaining) as f32 / duration as f32)
}

fn countdown(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    let hours = minutes / 60;
    let (major, minor, unit, subunit) = match hours {
        0 => return format!("{minutes}m"),
        1..24 => (hours, minutes % 60, "h", "m"),
        _ => (hours / 24, hours % 24, "d", "h"),
    };
    if minor == 0 {
        format!("{major}{unit}")
    } else {
        format!("{major}{unit} {minor}{subunit}")
    }
}

fn reset_time(at: u64) -> Option<String> {
    let utc = time::OffsetDateTime::from_unix_timestamp(at.try_into().ok()?).ok()?;
    let (date, suffix) = match time::UtcOffset::local_offset_at(utc) {
        Ok(offset) => (utc.checked_to_offset(offset)?, ""),
        Err(_) => (utc, " UTC"),
    };
    Some(format!(
        "{:.3} {} · {:02}:{:02}{suffix}",
        date.month().to_string(),
        date.day(),
        date.hour(),
        date.minute()
    ))
}

fn usage_summary(used: f32) -> String {
    // Round once so both halves agree. Reserve "0%" and "100%" for
    // actual endpoints even when a provider sends sub-tenth precision.
    let tenths = (used * 10.0).round() as u16;
    match tenths {
        0 if used > 0.0 => "<0.1% used · >99.9% left".into(),
        1000 if used < 100.0 => ">99.9% used · <0.1% left".into(),
        n if n % 10 == 0 => format!("{}% used · {}% left", n / 10, 100 - n / 10),
        n => format!("{}% used · {}% left", n as f32 / 10.0, (1000 - n) as f32 / 10.0),
    }
}

fn meter(window: &Window, now: u64) -> El {
    let used = window.used.clamp(0.0, 100.0);
    let ink = if used >= 95.0 {
        theme::WORKING
    } else {
        theme::ACCENT
    };
    if window.resets_at.is_some_and(|at| at <= now) {
        return label(format!(
            "{} · Reset passed. Refresh for new limits.",
            window.label
        ))
        .wrap();
    }
    let reset = match window.resets_at {
        Some(at) if let Some(clock) = reset_time(at) => {
            format!("Resets in {} · {clock}", countdown(at - now))
        }
        _ => "Reset time unavailable".to_owned(),
    };
    let usage = usage_summary(used);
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
                .flex_wrap()
                .gap(4.0)
                .child(label(&window.label).grow(1.0).min_w(38.0).wrap())
                .child(
                    text(&usage)
                        .font(font(12.0, 550.0).mono())
                        .wrap()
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
                            el()
                                .w(2.0)
                                .h_full()
                                .radius(1.0)
                                .fill(color(theme::TEXT)),
                        )
                        .child(el().w(0.0).grow(100.0 - point))
                })),
        )
        .child(label(&reset).wrap().label(pace.map_or_else(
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
                .flex_wrap()
                .gap(4.0)
                .items_center()
                .child(
                    text(title)
                        .font(font(13.0, 650.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(58.0)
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
    let loading = pending && dialog.snapshot.accounts.is_empty();
    let narrow = width < 270.0;
    let now = unix_time();
    let action_height = if touch { 44.0 } else { 28.0 };
    let tabs = if servers::multiple(s) {
        let mut hosts = servers::list(s)
            .into_iter()
            .filter(|server| server.hq)
            .peekable();
        hosts.peek().is_some().then(|| {
            row()
                .key("usage-servers")
                .w_full()
                .h(action_height)
                .gap(4.)
                .px(6.)
                .scroll_x()
                .scroll_edge_fade(6.)
                .children(hosts.map(|server| {
                    let id = server.id;
                    let active = id == dialog.server;
                    chrome_button(
                        &format!("usage-server/{id}"),
                        &server.name,
                        active,
                        move |s, tx| select_server(s, &id, tx),
                    )
                    .label(format!(
                        "Usage on {}{}",
                        server.name,
                        if active { ", selected" } else { "" }
                    ))
                    .help(&server.name)
                    .border(1., color(if active { theme::LINK } else { theme::CHROME }))
                    .h(action_height)
                    .min_w(44.)
                    .max_w((width - 55.).clamp(60., 152.))
                }))
        })
    } else {
        None
    };
    let mut content = col()
        .key("usage-content")
        .w_full()
        .min_h(0.0)
        .shrink()
        .padding(8.0)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if let Some(message) = &dialog.snapshot.message {
        content = content.child(label(message).key("usage-message").role("status").wrap().padding(6.0));
    }
    if dialog
        .snapshot
        .accounts
        .iter()
        .flat_map(|account| &account.windows)
        .any(|window| pace(window, now).is_some())
    {
        content = content.child(
            label("The tick shows how much time has elapsed.").key("usage-pace")
                .wrap()
                .px(4.0),
        );
    }
    if loading {
        content = content.grow(1.).center().child(
            row()
                .items_center()
                .gap(8.)
                .role("status")
                .child(crate::ui::dot("working"))
                .child(label("Checking account limits…").wrap()),
        );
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
    let can_refresh = servers::is_enabled(s, &dialog.server)
        && s.hq_worker
            .as_ref()
            .is_some_and(|worker| worker.has_server(&dialog.server));
    if !can_refresh {
        content = content.child(
            crate::ui::controls::settings_link(
                "usage-connection",
                "Server settings",
                servers::name(s, &dialog.server).unwrap_or_default(),
                action_height,
                |s, tx| {
                    if let Some(dialog) = s.usage.take() {
                        crate::connection_ui::from_usage(s, &dialog.server, dialog.return_focus, tx);
                    }
                },
            )
            .press_on_return(),
        );
    }
    // Reserve space for both providers before the first response. Refresh
    // and Close must stay put when a window expires or a provider is missing.
    let height = (height - 12.).max(action_height);
    let panel = crate::ui::controls::dialog("usage-dialog", "Agent usage", theme::CHROME)
        .modal_tx(true, close)
        .on_key(|_: &mut State, event, tx| {
            crate::ui::controls::scroll_key("usage-content", event, tx)
        })
        .w_full()
        .max_w(width.min(480.0))
        .max_h(height);
    let panel = if s.hq_worker.is_some() {
        content = content.grow(1.);
        panel.h(height.min(368. + action_height + if tabs.is_some() { action_height } else { 0. }))
    } else {
        panel
    };
    Some(
        form_overlay("usage-overlay", bounds).padding(6.0).child(
            panel
                .child(
                    row()
                        .w_full()
                        .shrink_by(0.0)
                        .px(if narrow { 4.0 } else { 8.0 })
                        .gap(if narrow { 0.0 } else { 4.0 })
                        .items_center()
                        .h(action_height)
                        .child(
                            text(if narrow { "Usage" } else { "Agent usage" })
                                .font(font(if narrow { 14.0 } else { 15.0 }, 650.0))
                                .color(color(theme::TEXT))
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(can_refresh.then(|| {
                            chrome_button(
                                "usage-refresh",
                                if pending && !loading {
                                    "Checking…"
                                } else {
                                    "Refresh"
                                },
                                false,
                                |s, tx| load_usage(s, tx, true),
                            )
                            .h(action_height)
                            .min_w(80.)
                            .disabled(pending)
                        }))
                        .child(
                            chrome_button(CLOSE, if narrow { "×" } else { "Close" }, false, close)
                                .label("Close")
                                .min_w(44.0)
                                .h(action_height)
                                .press_on_return(),
                        ),
                )
                .children(tabs)
                .child(divider())
                .child(content),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_servers_forgets_accounts_and_drops_late_replies() {
        let (sender, pending) = std::sync::mpsc::channel();
        let mut dialog = Dialog {
            snapshot: Snapshot {
                accounts: vec![Account {
                    provider: Provider::Codex,
                    label: "shared".into(),
                    captured_at: None,
                    windows: vec![],
                }],
                message: None,
            },
            pending: Some(pending),
            next_tick: Some(24),
            ..Dialog::default()
        };
        assert!(!dialog.switch_server(""));
        assert_eq!(dialog.snapshot.accounts.len(), 1);
        assert!(dialog.switch_server("mac"));
        assert!(dialog.snapshot.accounts.is_empty());
        assert!(dialog.next_tick.is_none());
        assert!(sender.send(Ok(Snapshot::default())).is_err());
    }

    #[test]
    fn countdown_repaints_at_the_next_window_boundary() {
        assert_eq!(seconds_to_tick(600, [555, 602, 720].into_iter()), 2);
        assert_eq!(seconds_to_tick(602, [555, 602, 720].into_iter()), 58);
        assert_eq!(seconds_to_tick(660, [720].into_iter()), 60);
        assert_eq!(seconds_to_tick(720, [720].into_iter()), 60);
    }

    #[test]
    fn reset_countdown_keeps_useful_precision_and_handles_rollover() {
        for (seconds, expected) in [
            (1, "1m"),
            (61, "2m"),
            (3599, "1h"),
            (3600, "1h"),
            (5 * 3600 - 61, "4h 59m"),
            (86400, "1d"),
            (7 * 86400 - 3600, "6d 23h"),
        ] {
            assert_eq!(countdown(seconds), expected);
        }
        assert!(reset_time(u64::MAX).is_none());
    }
}

#[test]
fn usage_reserves_exhaustion_for_the_true_limit() {
    for (used, expected) in [
        (0.0, "0% used · 100% left"),
        (0.001, "<0.1% used · >99.9% left"),
        (42.75, "42.8% used · 57.2% left"),
        (99.99, ">99.9% used · <0.1% left"),
        (100.0, "100% used · 0% left"),
    ] {
        assert_eq!(usage_summary(used), expected);
    }
}
