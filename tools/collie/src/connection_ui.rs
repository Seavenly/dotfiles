use collie::worker::{Command, Connection};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, theme,
    ui::{
        chrome_button, color, divider, dot, font, form_overlay, label, primary_button, relative_age,
        unix_time,
    },
};

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    copied: bool,
}

pub(crate) fn reconnecting(s: &State) -> bool {
    !matches!(s.snapshot.connection, Connection::Online(_))
        && (s.snapshot.cached_sessions.is_some() || !s.snapshot.sessions.is_empty())
}

fn status(s: &State) -> (&'static str, &'static str) {
    match &s.snapshot.connection {
        _ if reconnecting(s) => ("Reconnecting", "working"),
        Connection::Connecting => ("Connecting", "working"),
        Connection::Online(_) if s.demo => ("Demo", "idle"),
        Connection::Online(_) if s.snapshot.catalog_error.is_some() => {
            ("Catalog delayed", "working")
        }
        Connection::Online(_) if s.snapshot.cached_sessions.is_some() => {
            ("Loading spaces", "working")
        }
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

fn open(s: &mut State, tx: &mut Tx) {
    s.take_active_menu_trigger();
    s.connection_details = View {
        open: true,
        copied: false,
    };
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    tx.focus("connection-close", tx.by_keys());
}

fn close(s: &mut State) {
    s.connection_details = View::default();
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
}

pub(super) fn status_button(s: &State, compact: bool, icon_only: bool) -> El {
    let (state, tone) = status(s);
    let help =
        hq_read_detail(s).map_or_else(|| state.to_owned(), |detail| format!("{state} · {detail}"));
    let button = row()
        .key("connection-details")
        .role("button")
        .label(format!("{state}. Open Rex and HQ connection details"))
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
        .child(dot(tone));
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

pub(super) fn reconnect(s: &mut State, _: &mut Tx) {
    s.terminal_resize = None;
    if let Some(tunnel) = &mut s.bundle_tunnel {
        tunnel.retry_now();
    }
    if s.worker.is_some() {
        s.send(Command::Reconnect);
    }
}

fn fields(s: &State) -> Vec<(&'static str, String)> {
    let mut fields = vec![("Collie", crate::CLIENT_VERSION.into())];
    if let Some(profile) = &s.profile {
        fields.push(("Profile", profile.clone()));
    }
    match &s.snapshot.connection {
        Connection::Online(version) if !s.demo => fields.push(("Rex", version.clone())),
        Connection::Offline(error) => {
            fields.push(("Error", s.ssh_error.as_ref().unwrap_or(error).clone()))
        }
        _ => {}
    }
    if let Some(error) = &s.snapshot.catalog_error
        && matches!(s.snapshot.connection, Connection::Online(_))
    {
        fields.push(("Catalog", format!("Retrying session list · {error}")));
    }
    if let Some(socket) = collie::legacy::var("COLLIE_SOCKET") {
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
        let hq = if let Some(error) = &s.hq_error {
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
        if let Some(read) = hq_read_detail(s) {
            fields.push(("Attention", read));
        }
        if let Some(error) = &s.archive_error {
            fields.push(("Archive", error.clone()));
        }
    }
    if let Some(target) = &s.snapshot.selected {
        fields.push(("Session", target.session.clone()));
        fields.push(("Terminal", target.block.clone()));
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
    fields
}

fn hq_read_detail(s: &State) -> Option<String> {
    let age = relative_age(s.last_attention_read()?, unix_time())?;
    let status = if s.hq_error.is_some() {
        "Cached attention"
    } else {
        "Last read"
    };
    Some(format!("{status} · {age}"))
}

fn copy(s: &mut State, tx: &mut Tx) {
    let fields = fields(s);
    let (state, _) = status(s);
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

pub(super) fn dialog(s: &State, bounds @ [_, _, width, height]: [f32; 4]) -> Option<El> {
    if !s.connection_details.open {
        return None;
    }
    let (state, tone) = status(s);
    let touch = cfg!(target_os = "android") || s.compact_layout;
    let short = touch && height <= 240.0;
    let label_width = if touch {
        (width * 0.26).clamp(70.0, 115.0)
    } else {
        115.0
    };
    let action_min_height = if touch { 44.0 } else { 0.0 };
    let mut facts = col().w_full().gap(11.0).padding(15.0);
    for (name, value) in fields(s) {
        facts = facts.child(
            row()
                .w_full()
                .gap(10.0)
                .items_start()
                .child(label(name).w(label_width).truncate())
                .child(
                    text(value)
                        .font(font(12.0, 450.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap()
                        .selectable(true),
                ),
        );
    }
    #[cfg(all(target_os = "android", feature = "android-client"))]
    let facts = facts.child(
        chrome_button(
            "connection-edit-server",
            "Server settings",
            false,
            |s, _| {
                crate::android_connection::edit(s);
                close(s);
            },
        )
        .h(44.0)
        .press_on_return(),
    )
    .child(
        chrome_button("connection-check-updates", "Check for updates", false, |s, tx| {
            close(s);
            if let Err(error) = crate::android_connection::check_for_updates(s) {
                crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
            }
        })
        .h(44.0)
        .press_on_return(),
    );
    let actions = row()
        .w_full()
        .px(if touch { 8.0 } else { 12.0 })
        .py(if short { 6.0 } else { 12.0 })
        .gap(7.0)
        .justify_between()
        .child(
            chrome_button(
                "connection-copy",
                if s.connection_details.copied {
                    "Copied"
                } else if touch && width < 310.0 {
                    "Copy"
                } else {
                    "Copy details"
                },
                false,
                copy,
            )
            .min_h(action_min_height)
            .press_on_return()
            .label(if s.connection_details.copied {
                "Connection details copied"
            } else {
                "Copy details"
            }),
        )
        .children((!touch).then(|| el().grow(1.0)))
        .children((!s.demo).then(|| {
            let reconnect = if matches!(s.snapshot.connection, Connection::Offline(_)) {
                primary_button("connection-reconnect", "Reconnect", reconnect)
            } else {
                chrome_button("connection-reconnect", "Reconnect", false, reconnect)
                    .press_on_return()
            };
            reconnect.min_h(action_min_height)
        }))
        .child(
            chrome_button("connection-close", "Close", false, |s, _| close(s))
                .min_h(action_min_height)
                .press_on_return(),
        );
    Some(
        form_overlay("connection-overlay", bounds)
            .child(
                col()
                    .key("connection-dialog")
                    .role("dialog")
                    .label("Rex connection")
                    .modal(true, close)
                    .w((width - 24.0).clamp(0.0, 495.0))
                    .max_h((height - 24.0).clamp(0.0, 500.0))
                    .min_h(0.0)
                    .radius(9.0)
                    .border(1.0, color(theme::BORDER))
                    .fill(color(theme::PANEL))
                    .child(
                        row()
                            .w_full()
                            .padding(if short { 10.0 } else { 15.0 })
                            .gap(8.0)
                            .items_center()
                            .child(
                                text("Rex connection")
                                    .font(font(17.0, 650.0))
                                    .color(color(theme::TEXT))
                                    .truncate(),
                            )
                            .child(el().grow(1.0))
                            .child(dot(tone))
                            .child(label(state)),
                    )
                    .child(divider())
                    .child(
                        col()
                            .w_full()
                            .min_h(0.0)
                            .max_h(333.0)
                            .shrink()
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(facts),
                    )
                    .child(divider())
                    .child(actions),
            ),
    )
}
