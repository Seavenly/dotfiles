mod form;
mod manager;
pub(crate) mod setup;
#[cfg(target_os = "android")]
pub(crate) fn poll_check(s: &mut State, tx: &mut Tx) -> bool {
    manager::poll_check(s, tx)
}
#[cfg(feature = "desktop")]
pub(crate) mod proof;

use collie::worker::{Command, Connection};
use rune::{El, Tx, col, el, row, text};

use crate::{
    State, servers, theme,
    ui::{color, dot, font, label, relative_age, unix_time},
};

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    copied: bool,
    from_settings: bool,
    server_origin: manager::ServerOrigin,
    device: Option<DeviceActions>,
    page: manager::Page,
    form: Option<Box<form::Form>>,
    error: Option<String>,
}

struct DeviceActions {
    update: fn(&mut State) -> anyhow::Result<()>,
    server: fn(&mut State, &mut Tx),
}

#[cfg(feature = "desktop")]
pub(crate) fn preview_device_actions(s: &mut State) {
    assert!(s.demo && s.connection_details.open);
    s.connection_details.device = Some(DeviceActions {
        update: |_| anyhow::bail!("Update connection unavailable"),
        server: |_, _| panic!("Unexpected profile edit in layout check"),
    });
}

pub(crate) fn active_enabled(s: &State) -> bool {
    if servers::multiple(s) {
        servers::is_enabled(s, &servers::active(s))
    } else {
        servers::is_enabled(s, "")
    }
}

pub(crate) fn reconnecting(s: &State) -> bool {
    !matches!(s.snapshot.connection, Connection::Online(_))
        && active_enabled(s)
        && (s.snapshot.cached_sessions.is_some() || !s.snapshot.sessions.is_empty())
}

fn status(s: &State) -> (&'static str, &'static str) {
    match &s.snapshot.connection {
        _ if !active_enabled(s) => ("Disconnected", "idle"),
        _ if reconnecting(s) => ("Reconnecting", "working"),
        Connection::Connecting => ("Connecting", "working"),
        Connection::Online(_) if s.demo => ("Demo", "idle"),
        Connection::Online(_) if s.snapshot.catalog_error.is_some() => {
            ("Catalog delayed", "working")
        }
        Connection::Online(_) if s.snapshot.cached_sessions.is_some() => {
            ("Loading spaces", "working")
        }
        Connection::Online(_) if servers::multiple(s) => ("Connected", "done"),
        Connection::Online(_) if !s.hq_expected() => ("Terminal only", "done"),
        Connection::Online(_) if s.hq_error.is_some() => ("HQ recovering", "working"),
        Connection::Online(_)
            if s.hq_worker
                .as_ref()
                .and_then(collie::hq::Worker::last_read)
                .is_none() =>
        {
            ("Connecting to HQ", "working")
        }
        Connection::Online(_) => ("Connected", "done"),
        Connection::Offline(_) => ("Disconnected", "error"),
    }
}

pub(crate) fn active_details(s: &mut State, tx: &mut Tx) {
    let id = servers::active(s);
    open(s, tx);
    manager::details(s, &id, tx);
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    s.take_active_menu_trigger();
    s.connection_details = View {
        open: true,
        page: manager::Page::List,
        #[cfg(all(target_os = "android", feature = "android-client"))]
        device: Some(DeviceActions {
            update: crate::android_connection::check_for_updates,
            // The Android editor replaces the whole workspace. Keep this page
            // mounted in state so Back returns to the original server.
            server: |s, _| crate::android_connection::edit(s),
        }),
        #[cfg(not(all(target_os = "android", feature = "android-client")))]
        device: None,
        ..View::default()
    };
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    tx.focus("connection-close", tx.by_keys());
}

pub(super) fn from_usage(s: &mut State, id: &str, return_focus: Option<String>, tx: &mut Tx) {
    open(s, tx);
    if servers::name(s, id).is_some() {
        s.connection_details.server_origin = manager::ServerOrigin::Usage(return_focus);
        manager::settings(s, id, tx);
    }
}

pub(crate) fn from_settings(s: &mut State, tx: &mut Tx, about: bool) {
    crate::command_ui::shortcuts::toggle(s, tx);
    open(s, tx);
    s.connection_details.from_settings = true;
    if about {
        s.connection_details.page = manager::Page::About;
    }
}

pub(crate) fn close(s: &mut State) {
    s.connection_details = View::default();
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
}

// Show the server and its status together wherever the text label will not fit.
fn server_icon(tone: &str) -> El {
    let ink = color(theme::MUTED);
    let rack = |top| {
        el().pin(Some(0.), Some(top), None, None)
            .size(16., 7.)
            .radius(2.)
            .border(1.25, ink)
            .child(
                el().pin(Some(3.), Some(2.5), None, None)
                    .size(2., 2.)
                    .radius(1.)
                    .fill(ink),
            )
    };
    el().key("connection-glyph")
        .size(18., 18.)
        .a11y_hidden()
        .child(rack(1.))
        .child(rack(9.))
        .child(
            el().pin(None, None, Some(0.), Some(0.))
                .size(9., 9.)
                .radius(4.5)
                .fill(color(theme::CHROME))
                .center()
                .child(dot(tone)),
        )
}

pub(super) fn status_button(s: &State, compact: bool, icon_only: bool) -> El {
    let counts = servers::counts(s);
    let (state, tone, help) = if let Some((online, total)) = counts {
        let tone = if online == total {
            "done"
        } else if online == 0 {
            "error"
        } else {
            "working"
        };
        (
            format!("{online}/{total} online"),
            tone,
            format!("{online} of {total} servers online. Open Servers"),
        )
    } else {
        let (state, tone) = status(s);
        let help = hq_read_detail(s, &servers::active(s))
            .map_or_else(|| state.to_owned(), |detail| format!("{state} · {detail}"));
        (state.to_owned(), tone, help)
    };
    let button = row()
        .key("connection-details")
        .role("button")
        .label(format!("{state}. Open Servers"))
        .help(help)
        .focusable(true)
        .h(32.0)
        .w(if icon_only {
            28.0
        } else if compact {
            112.0
        } else {
            125.0
        })
        .px(5.0)
        .gap(6.0)
        .items_center()
        .radius(5.0)
        .hover(color(theme::BORDER))
        .on_press_tx(crate::journal::press("connection-details", open))
        .press_on_return()
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .child(if icon_only {
            if let Some((online, total)) = counts.filter(|(_, total)| *total < 10) {
                col().items_center().gap(1.).child(server_icon(tone)).child(
                    text(format!("{online}/{total}"))
                        .key("connection-status-text")
                        .font(font(10., 550.))
                        .color(color(theme::MUTED)),
                )
            } else {
                server_icon(tone)
            }
        } else {
            dot(tone)
        });
    if icon_only {
        button.justify_center()
    } else {
        button.justify_end().child(
            label(state)
                .key("connection-status-text")
                .min_w(0.0)
                .truncate(),
        )
    }
}

pub(crate) fn retry_active(s: &mut State, id: &str, tx: &mut Tx) {
    if id != servers::active(s) || !matches!(s.snapshot.connection, Connection::Offline(_)) {
        return;
    }
    if let Err(err) = servers::retry(s, id) {
        open(s, tx);
        manager::error(s, err, tx);
    }
}

pub(super) fn reconnect(s: &mut State, tx: &mut Tx) {
    s.terminal_resize = None;
    if servers::multiple(s) {
        let id = servers::active(s);
        if let Err(err) = servers::reconnect(s, &id) {
            manager::error(s, err, tx);
        } else {
            s.connection_details.error = None;
        }
        return;
    }
    if let Some(tunnel) = &mut s.bundle_tunnel {
        tunnel.retry_now();
    }
    if s.worker.is_some() {
        s.send(Command::Reconnect);
    }
}

fn fields(s: &State, server_id: &str) -> Vec<(&'static str, String)> {
    let mut fields = vec![("Collie", crate::CLIENT_VERSION.into())];
    let current = server_id == servers::active(s);
    if servers::multiple(s) {
        if let Some(name) = servers::name(s, server_id) {
            fields.push(("Rex server", name.into()));
        }
        if let Some(primary) = servers::list(s).iter().find(|item| item.primary && item.hq) {
            fields.push(("Today & Review", primary.name.clone()));
        }
    }
    if server_id.is_empty()
        && let Some(profile) = &s.profile
    {
        fields.push(("Profile", profile.clone()));
    }
    let other = (!current)
        .then(|| s.worker.as_ref()?.server_status(server_id))
        .flatten();
    let connection = if current {
        Some(&s.snapshot.connection)
    } else {
        other.as_ref().map(|m| &m.connection)
    };
    if let Some(connection) = connection {
        match connection {
            Connection::Online(version) if !s.demo => fields.push(("Rex", version.clone())),
            Connection::Offline(error) if servers::is_enabled(s, server_id) => {
                let message = if server_id.is_empty() {
                    s.ssh_error.as_ref().unwrap_or(error)
                } else {
                    error
                };
                fields.push(("Error", message.clone()))
            }
            _ => {}
        }
        if let Some((reason, age, count)) = s.worker.as_ref().and_then(|w| w.last_drop(server_id)) {
            let age = if age.as_secs() < 60 {
                "just now".to_string()
            } else {
                format!("{} min ago", age.as_secs() / 60)
            };
            fields.push((
                "Last interruption",
                format!("{reason} · {age} · {count} total"),
            ));
        }
        if let Some((age, count)) = s.worker.as_ref().and_then(|w| w.last_queue_full(server_id)) {
            let now = unix_time();
            let age = relative_age(now.saturating_sub(age.as_secs()), now).unwrap_or_default();
            let when = if age == "now" {
                "just now".into()
            } else {
                format!("{age} ago")
            };
            let attempts = if count == 1 { "attempt" } else { "attempts" };
            fields.push((
                "Queue full",
                format!("{when} · {count} rejected {attempts}"),
            ));
        }
        let catalog = if current {
            s.snapshot.catalog_error.as_ref()
        } else {
            other.as_ref().and_then(|m| m.catalog_error.as_ref())
        };
        if let Some(error) = catalog
            && matches!(connection, Connection::Online(_))
        {
            fields.push(("Catalog", format!("Retrying session list · {error}")));
        }
    }
    if !server_id.is_empty() {
        if let Ok(config) = servers::config(s, server_id) {
            if config.host.is_empty() {
                fields.push(("Rex socket", config.socket));
            } else {
                let host = if config.user.is_empty() {
                    config.host
                } else {
                    format!("{}@{} · port {}", config.user, config.host, config.port)
                };
                fields.push(("SSH destination", host));
                fields.push(("Host Rex socket", config.socket));
            }
        }
    } else if let Some(socket) = collie::legacy::var("COLLIE_SOCKET") {
        fields.push(("Rex socket", socket));
    } else if let Some(bundle) = &s.bundle {
        if let Some((host, socket)) = bundle.ssh_destination() {
            fields.push(("SSH destination", host.into()));
            fields.push(("Host Rex socket", socket.into()));
        } else if let Some(socket) = &bundle.socket {
            fields.push(("Rex socket", socket.clone()));
        }
    } else {
        #[cfg(all(target_os = "android", feature = "android-client"))]
        if let Some(profile) = s.android.rex_profile() {
            fields.push((
                "SSH destination",
                format!("{}@{} · port {}", profile.user, profile.host, profile.port),
            ));
            fields.push(("Host Rex socket", profile.socket.clone()));
        }
    }
    if !s.demo {
        let hq = if servers::multiple(s) {
            match &s.hq_worker {
                Some(worker) if worker.has_server(server_id) => {
                    worker.error_for(server_id).unwrap_or_else(|| {
                        if worker.last_read_for(server_id).is_some() {
                            "Connected".into()
                        } else {
                            "Connecting".into()
                        }
                    })
                }
                _ if servers::list(s)
                    .iter()
                    .any(|item| item.id == server_id && item.hq) =>
                {
                    "Unavailable".into()
                }
                _ => "Terminal only".into(),
            }
        } else if let Some(error) = &s.hq_error {
            error.clone()
        } else if s.hq_worker.is_some() && s.attention_loaded {
            "Connected".into()
        } else if s.hq_worker.is_some()
            || s.bundle_tunnel
                .as_ref()
                .is_some_and(|tunnel| tunnel.carries_hq())
        {
            "Connecting".into()
        } else {
            "Terminal only".into()
        };
        fields.push(("HQ", hq));
        if let Some(read) = hq_read_detail(s, server_id) {
            fields.push(("Attention", read));
        }
        let archive_error = if servers::multiple(s) {
            s.hq_worker
                .as_ref()
                .and_then(|worker| worker.archive_error_for(server_id))
        } else {
            s.archive_error.clone()
        };
        if let Some(error) = archive_error {
            fields.push(("Archive", error));
        }
    }
    if current && let Some(error) = &s.snapshot.terminal_error {
        fields.push(("Preview", error.clone()));
    }
    if current && let Some(target) = &s.snapshot.selected {
        fields.push(("Session", collie::server_id::local(&target.session).into()));
        fields.push(("Terminal", collie::server_id::local(&target.block).into()));
        if let Some(frame) = &s.snapshot.frame {
            let owner = if s.snapshot.terminal_owned_elsewhere {
                "size managed by another client"
            } else if s.snapshot.interactive {
                "size managed here"
            } else {
                "automatic sizing"
            };
            fields.push((
                "Grid",
                format!("{} × {} · {owner}", frame.columns, frame.height()),
            ));
        }
    }
    if let Some(reason) = servers::list(s)
        .into_iter()
        .find(|server| server.id == server_id)
        .and_then(|server| server.error)
        && !fields.iter().any(|(_, value)| *value == reason)
    {
        fields.push(("Warning", reason));
    }
    fields
}

fn hq_read_detail(s: &State, server_id: &str) -> Option<String> {
    let (read, stale) = if servers::multiple(s) {
        let worker = s.hq_worker.as_ref()?;
        (
            worker.last_read_for(server_id)?,
            worker.error_for(server_id).is_some(),
        )
    } else {
        (s.last_attention_read()?, s.hq_error.is_some())
    };
    let age = relative_age(read, unix_time())?;
    let status = if stale {
        "Cached attention"
    } else {
        "Last read"
    };
    Some(format!("{status} · {age}"))
}

fn copy(s: &mut State, tx: &mut Tx) {
    let manager::Page::Details(id) = &s.connection_details.page else {
        return;
    };
    let fields = fields(s, id);
    let state = if *id == servers::active(s) {
        status(s).0
    } else {
        servers::list(s)
            .iter()
            .find(|m| m.id == *id)
            .map_or("Unavailable", |m| manager::status(m).0)
    };
    let mut summary = vec![format!("Rex connection · {state}")];
    summary.extend(
        fields
            .into_iter()
            .map(|(name, value)| format!("{name}: {value}")),
    );
    tx.copy(summary.join("\n"));
    s.connection_details.copied = true;
    tx.announce("Connection details copied", rune::LiveRegion::Polite);
}

// Keep About under the Android dialog so cancellation and failures leave a
// retry path, including checks started from the command palette.
pub(crate) fn check_updates(s: &mut State, tx: &mut Tx) {
    if !s.connection_details.open {
        open(s, tx);
        s.connection_details.page = manager::Page::About;
    }
    if let Some(device) = &s.connection_details.device {
        match (device.update)(s) {
            Ok(()) => s.connection_details.error = None,
            Err(err) => manager::error(s, err, tx),
        }
    }
}

pub(super) fn dialog(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    s.connection_details
        .open
        .then(|| manager::dialog(s, bounds, touch || s.compact_layout))
}

fn diagnostics(s: &State, id: &str, width: f32) -> El {
    let narrow = width < 310.;
    let label_width = (width * 0.26).clamp(70., 115.);
    let mut facts = col().w_full().gap(11.);
    for (name, value) in fields(s, id) {
        let key = label(name);
        let value = text(value)
            .font(font(12.0, 450.0))
            .color(color(theme::TEXT))
            .min_w(0.0)
            .wrap_anywhere()
            .selectable(true);
        let field = if narrow {
            col().gap(3.).child(key).child(value.w_full())
        } else {
            row()
                .gap(10.)
                .items_start()
                .child(key.w(label_width).truncate())
                .child(value.grow(1.))
        };
        let field = if name == "Error" {
            field.padding(8.).radius(5.).fill(color(theme::ERROR_PANEL))
        } else {
            field
        };
        facts = facts.child(field.key(format!("connection-field/{name}")).w_full());
    }
    facts
}
