//! The server directory is part of the same modal as connection diagnostics.
//! IDs, never row indices, identify a server as its status changes underneath.
use super::{close, form};
use crate::{
    State,
    servers::{self, Server},
    theme,
    ui::{
        chrome_button, color, controls, danger_button, divider, dot, font, form_overlay, label,
        primary_button, type_scale,
    },
};
use rune::{El, ScrollSpec, Tx, col, row, text};

#[derive(Default)]
pub(super) enum ServerOrigin {
    #[default]
    Directory,
    About,
    Usage(Option<String>),
}

#[derive(Default)]
pub(super) enum Page {
    #[default]
    List,
    About,
    Details(String),
    Server(String),
    Edit(Option<String>),
    Remove(String),
}

impl Page {
    pub(super) fn scroll_key(&self) -> &'static str {
        match self {
            Self::About => "about-scroll",
            Self::Details(_) => "connection-details-scroll",
            Self::List => "server-directory-scroll",
            Self::Server(_) => "server-settings-scroll",
            Self::Edit(_) => "server-form-scroll",
            Self::Remove(_) => "server-confirm-scroll",
        }
    }
}

fn navigate(s: &mut State, page: Page, focus: &str, tx: &mut Tx) {
    let view = &mut s.connection_details;
    if matches!(page, Page::List | Page::About) {
        view.server_origin = ServerOrigin::Directory;
    } else if matches!(view.page, Page::About) {
        view.server_origin = ServerOrigin::About;
    }
    view.page = page;
    view.form = None;
    view.error = None;
    view.copied = false;
    tx.focus_when_shown(focus, tx.by_keys());
}

pub(super) fn details(s: &mut State, id: &str, tx: &mut Tx) {
    navigate(s, Page::Details(id.into()), "server-back", tx);
}

pub(super) fn list(s: &mut State, tx: &mut Tx) {
    navigate(s, Page::List, "connection-close", tx);
}

pub(super) fn settings(s: &mut State, id: &str, tx: &mut Tx) {
    navigate(s, Page::Server(id.into()), "server-back", tx);
}

fn home(s: &mut State, tx: &mut Tx) {
    let about = matches!(s.connection_details.page, Page::About);
    close(s);
    crate::command_ui::shortcuts::open_settings(s, tx);
    tx.focus_when_shown(
        if about {
            "settings-about"
        } else {
            "settings-servers"
        },
        tx.by_keys(),
    );
}

fn back(s: &mut State, tx: &mut Tx) {
    match &s.connection_details.page {
        Page::Server(id) => match &s.connection_details.server_origin {
            ServerOrigin::About => {
                navigate(s, Page::About, "server-settings/", tx);
                tx.scroll_into_view_in(Page::About.scroll_key(), "server-settings/");
            }
            ServerOrigin::Usage(origin) => {
                let (server, origin) = (id.clone(), origin.clone());
                close(s);
                crate::usage_ui::open_for(s, tx, server, origin);
            }
            ServerOrigin::Directory => {
                let key = format!("server-settings/{id}");
                navigate(s, Page::List, &key, tx);
                tx.scroll_into_view_in(Page::List.scroll_key(), &key);
            }
        },
        Page::Edit(Some(id)) | Page::Remove(id) => settings(s, &id.clone(), tx),
        Page::Edit(None) => navigate(s, Page::List, "server-add", tx),
        Page::Details(id) => settings(s, &id.clone(), tx),
        Page::List if !s.connection_details.from_settings => close(s),
        Page::List | Page::About => home(s, tx),
    }
}

pub(super) fn error(s: &mut State, err: anyhow::Error, tx: &mut Tx) {
    let message = err.to_string();
    tx.announce(&message, rune::LiveRegion::Polite);
    s.connection_details.error = Some(message);
    tx.scroll_to_instant(s.connection_details.page.scroll_key(), 0., 0.);
}

pub(super) fn enable(s: &mut State, id: &str, enabled: bool, tx: &mut Tx) {
    match servers::set_enabled(s, id, enabled) {
        Ok(()) => {
            s.connection_details.error = None;
            tx.announce(
                if enabled {
                    "Connecting"
                } else {
                    "Disconnected"
                },
                rune::LiveRegion::Polite,
            );
        }
        Err(e) => error(s, e, tx),
    }
}

fn edit(s: &mut State, id: Option<&str>, tx: &mut Tx) {
    let cfg = match id.map(|id| servers::config(s, id)).transpose() {
        Ok(cfg) => cfg,
        Err(err) => return error(s, err, tx),
    };
    // Keep the keyboard down until a field is chosen.
    let focus = if id.is_none() && s.connection_details.device.is_some() {
        "server-paste"
    } else {
        "server-name"
    };
    navigate(s, Page::Edit(id.map(str::to_owned)), focus, tx);
    s.connection_details.form = Some(Box::new(form::Form::new(cfg)));
}

pub(super) fn save(s: &mut State, tx: &mut Tx) {
    let Page::Edit(id) = &s.connection_details.page else {
        return;
    };
    let id = id.clone();
    let Some(form) = &s.connection_details.form else {
        return;
    };
    let config = form.values(s.connection_details.device.is_some());
    #[cfg(target_os = "android")]
    if !s.demo && (id.is_none() || form.automatic()) {
        if form.checking() {
            return;
        }
        if !form.automatic()
            && let Err(e) = config.validate()
        {
            error(s, e, tx);
            return;
        }
        match crate::android_connection::check_server(s, &config) {
            Ok(reply) => {
                s.connection_details.error = None;
                s.connection_details.form.as_mut().unwrap().pending = Some((config, reply));
                tx.announce("Checking connection", rune::LiveRegion::Polite);
            }
            Err(e) => error(s, e, tx),
        }
        return;
    }
    finish_save(s, tx, id, config);
}

#[cfg(target_os = "android")]
pub(super) fn poll_check(s: &mut State, tx: &mut Tx) -> bool {
    let Page::Edit(id) = &s.connection_details.page else {
        return false;
    };
    let id = id.clone();
    let Some(form) = s.connection_details.form.as_mut() else {
        return false;
    };
    let Some((mut config, reply)) = form.pending.take() else {
        return false;
    };
    let result = match reply.try_recv() {
        Ok(result) => result,
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            form.pending = Some((config, reply));
            return false;
        }
        Err(_) => Err(anyhow::anyhow!("Connection check stopped. Try again.")),
    };
    if form.values(true) != config {
        error(
            s,
            anyhow::anyhow!("Settings changed. Save again to check them."),
            tx,
        );
        return true;
    }
    match result {
        Err(e) => error(s, e, tx),
        Ok(verified) => {
            if let Some((_forward, token)) = verified {
                config.hq_token = token;
            }
            finish_save(s, tx, id, config);
        }
    }
    true
}

fn finish_save(s: &mut State, tx: &mut Tx, id: Option<String>, config: servers::Config) {
    match servers::save(s, id.as_deref(), config) {
        Err(e) => error(s, e, tx),
        Ok(()) => {
            tx.announce("Server saved", rune::LiveRegion::Polite);
            if let Some(id) = id {
                settings(s, &id, tx)
            } else {
                list(s, tx)
            }
        }
    }
}

pub(super) fn status(server: &Server) -> (&'static str, &'static str) {
    if !server.enabled {
        ("Disconnected", "idle")
    } else if server.error.is_some() {
        if server.connected {
            ("Online · warning", "error")
        } else {
            ("Retrying", "working")
        }
    } else if server.connected {
        ("Online", "done")
    } else {
        ("Connecting", "working")
    }
}

fn title(value: &str) -> El {
    text(value)
        .font(font(14., 600.))
        .color(color(theme::TEXT))
        .min_w(0.)
        .truncate()
}

pub(super) fn warning(message: &str) -> El {
    text(message)
        .color(color(theme::TEXT))
        .font(font(12., 500.))
        .w_full()
        .wrap_anywhere()
        .padding(8.)
        .radius(5.)
        .fill(color(theme::ERROR_PANEL))
}

fn server_row(server: &Server, narrow: bool, touch: bool, subtitle: &str) -> El {
    let (_, tone) = status(server);
    let id = server.id.clone();
    let name = &server.name;
    let mut description = format!("{name}. {subtitle}. {}", server.address);
    let mut caption = col()
        .min_w(0.)
        .grow(1.)
        .gap(3.)
        .child(title(name))
        .child(label(subtitle).truncate().min_w(0.));
    if let Some(reason) = &server.error {
        description.push_str(&format!(". {reason}"));
        let mut preview: String = reason.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some((end, _)) = preview.char_indices().nth(140) {
            preview.truncate(end);
            preview.push('…');
        }
        caption = caption.child(warning(&preview).key(format!("server-warning/{id}")));
    }
    let open = row()
        .key(format!("server-settings/{id}"))
        .role("button")
        .label(description)
        .focusable(true)
        .on_press_tx(move |s: &mut State, tx| settings(s, &id, tx))
        .press_on_return()
        .focus_ring(1., -1., color(theme::LINK))
        .hover(color(theme::BORDER))
        .radius(5.)
        .items_center()
        .min_h(if touch { 56. } else { 50. })
        .min_w(0.)
        .grow(1.)
        .px(if narrow { 5. } else { 10. })
        .py(6.)
        .gap(7.)
        .child(dot(tone))
        .child(caption)
        .child(label("›"));
    row()
        .key(format!("server-card/{}", server.id))
        .w_full()
        .items_center()
        .radius(6.)
        .border(1., color(theme::BORDER))
        .child(open)
}

fn directory(servers: &[Server], narrow: bool, touch: bool) -> El {
    let mut body = col().key("server-directory").w_full().gap(7.);
    for server in servers {
        let (state, _) = status(server);
        let subtitle = if server.primary && server.hq {
            format!("{state} · Primary")
        } else {
            state.to_owned()
        };
        body = body.child(server_row(server, narrow, touch, &subtitle));
    }
    if let Some(server) = servers.iter().find(|item| item.primary && item.hq) {
        let source = if server.enabled {
            format!("Today and Review use {}.", server.name)
        } else {
            format!("Connect {} to use Today and Review.", server.name)
        };
        body = body.child(
            label(source)
                .key("server-primary-hint")
                .w_full()
                .wrap_anywhere(),
        );
    }
    body
}

fn about(s: &State, source: Option<&Server>, narrow: bool, touch: bool) -> El {
    let mut body = col()
        .w_full()
        .gap(10.)
        .child(label(format!("Version {}", crate::CLIENT_VERSION)));
    if s.connection_details.device.is_some() {
        body = body.child(divider()).child(
            primary_button(
                "connection-check-updates",
                "Check for updates",
                super::check_updates,
            )
            .h(44.)
            .w_full()
            .border(1., color(theme::BORDER)),
        );
        if let Some(server) = source {
            // The update feed can fail while Rex itself is still online.
            let subtitle = format!("Rex · {}", status(server).0);
            body = body
                .child(label("Update server"))
                .child(server_row(server, narrow, touch, &subtitle));
        }
    }
    body
}

fn actions(s: &State, server: &Server, height: f32) -> El {
    let (state, tone) = status(server);
    let id = server.id.clone();
    let toggle = chrome_button(
        "server-toggle",
        if server.enabled {
            "Disconnect"
        } else {
            "Connect"
        },
        false,
        move |s, tx| enable(s, &id, !servers::is_enabled(s, &id), tx),
    )
    .h(height)
    .border(1., color(theme::BORDER));
    let mut body = col()
        .key("server-actions")
        .w_full()
        .gap(6.)
        .child(
            row()
                .items_center()
                .gap(6.)
                .flex_wrap()
                .justify_between()
                .w_full()
                .child(
                    row()
                        .gap(6.)
                        .items_center()
                        .child(dot(tone))
                        .child(label(state)),
                )
                .child(toggle),
        )
        .children((!server.address.is_empty()).then(|| {
            label(&server.address)
                .w_full()
                .wrap_anywhere()
                .selectable(true)
        }))
        .children(server.error.as_deref().map(warning))
        .child(divider());
    let link = |key: &str, value: &str, run: fn(&mut State, &str, &mut Tx)| {
        let id = server.id.clone();
        controls::settings_link(key, value, "", height, move |s, tx| run(s, &id, tx))
    };
    let action = |key: &str, value: &str, run: fn(&mut State, &str, &mut Tx)| {
        let id = server.id.clone();
        chrome_button(key, value, false, move |s, tx| run(s, &id, tx))
            .w_full()
            .h(height)
            .justify_start()
            .px(5.)
    };
    body = body.child(link("server-diagnostics", "Connection details", details));
    if server.enabled && servers::multiple(s) {
        body = body.child(action(
            &format!("server-open/{}", server.id),
            "Open workspace",
            |s, id, tx| match servers::activate(s, id) {
                Ok(()) => {
                    s.hide_report();
                    s.show_command(tx);
                    crate::ui::Drawer::dismiss(s);
                    close(s);
                }
                Err(e) => error(s, e, tx),
            },
        ));
    }
    if server.enabled && (!server.connected || server.error.is_some()) {
        body = body.child(action("server-retry", "Retry now", |s, id, tx| {
            if let Err(err) = servers::retry(s, id) {
                error(s, err, tx);
            } else {
                s.connection_details.error = None;
            }
        }));
    }
    body = body.child(link(
        "server-edit",
        if server.id.is_empty() {
            "Rename"
        } else {
            "Edit server"
        },
        |s, id, tx| edit(s, Some(id), tx),
    ));
    if server.id.is_empty()
        && let Some(device) = &s.connection_details.device
    {
        body = body.child(controls::settings_link(
            "connection-edit-server",
            "Edit connection",
            "",
            height,
            device.server,
        ));
    }
    body = body.child(divider());
    if !server.hq {
        body = body.child(
            label("Terminal only. Add HQ to use this server for Today and Review.")
                .w_full()
                .wrap_anywhere(),
        );
    } else if server.primary {
        body = body.child(
            label("Primary server for Today and Review.")
                .w_full()
                .wrap_anywhere(),
        );
    } else {
        body = body
            .child(
                label("Use this server for Today and Review?")
                    .w_full()
                    .wrap_anywhere(),
            )
            .child(action(
                "server-primary",
                "Make primary",
                |s, id, tx| match servers::make_primary(s, id) {
                    Ok(()) => {
                        list(s, tx);
                        tx.announce("Primary server changed", rune::LiveRegion::Polite);
                    }
                    Err(e) => error(s, e, tx),
                },
            ));
    }
    if !server.id.is_empty() {
        body = body.child(divider()).child(action(
            "server-remove",
            "Remove server…",
            |s, id, tx| {
                navigate(s, Page::Remove(id.into()), "server-cancel", tx);
            },
        ));
    }
    body
}

pub(super) fn dialog(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> El {
    let view = &s.connection_details;
    let narrow = width < 285.;
    let short = height < 270.;
    let control = if touch { 44. } else { 34. };
    let pad = if narrow || short { 6. } else { 14. };
    let servers = servers::list(s);
    let find = |id: &str| servers.iter().find(|item| item.id == id);
    let cancel = || chrome_button("server-cancel", "Cancel", false, back).h(control);
    let footer = |left: El, right: El| {
        row()
            .w_full()
            .items_center()
            .justify_between()
            .px(pad)
            .py(if short { 2. } else { 8. })
            .child(left)
            .child(
                right
                    .h(control)
                    .min_w(54.)
                    .px(if narrow { 6. } else { 12. }),
            )
    };
    let (heading, body, actions) = match &view.page {
        Page::List => (
            "Servers",
            directory(&servers, narrow, touch).children(crate::rex_ui::active_previews(s,touch)),
            Some(footer(
                chrome_button("server-settings-home", "Settings", false, home).h(control),
                primary_button(
                    "server-add",
                    if narrow { "Add" } else { "Add server" },
                    |s, tx| edit(s, None, tx),
                )
                .label("Add server"),
            )),
        ),
        Page::Server(id) => find(id)
            .map_or(("Server", warning("Server removed"), None), |server| {
                (server.name.as_str(), actions(s, server, control), None)
            }),
        Page::Edit(id) => {
            let rename = id.as_deref() == Some("");
            let checking = view.form.as_deref().is_some_and(form::Form::checking);
            let heading = if rename {
                "Rename"
            } else if id.is_some() {
                "Edit server"
            } else {
                "Add server"
            };
            (
                heading,
                form::body(s, rename, touch),
                Some(footer(
                    cancel(),
                    primary_button(
                        "server-save",
                        if checking { "Checking…" } else { "Save" },
                        save,
                    )
                    .disabled(checking),
                )),
            )
        }
        Page::Remove(id) => {
            let name = find(id).map_or("", |item| item.name.as_str());
            let fallback = if find(id).is_some_and(|item| item.primary && item.hq) {
                match servers.first().filter(|home| home.hq) {
                    Some(home) => format!(" Today and Review will use {}.", home.name),
                    None => " Choose a new primary server to use Today and Review.".to_string(),
                }
            } else {
                String::new()
            };
            let id = id.clone();
            (
                "Remove server?",
                label(format!(
                    "Remove {name} from Collie? Existing Rex sessions will keep running.{fallback}"
                ))
                .w_full()
                .wrap_anywhere(),
                Some(footer(
                    cancel(),
                    danger_button(
                        "server-confirm",
                        "Remove",
                        move |s, tx| match servers::remove(s, &id) {
                            Ok(()) => list(s, tx),
                            Err(e) => error(s, e, tx),
                        },
                    ),
                )),
            )
        }
        // Android updates use the original SSH profile regardless of which
        // server supplies Today or owns the currently selected terminal.
        Page::About => ("About Collie", about(s, find(""), narrow, touch), None),
        Page::Details(id) => {
            let target = id.clone();
            let enabled = servers::is_enabled(s, id);
            let copy = chrome_button(
                "connection-copy",
                if view.copied {
                    "Copied"
                } else if narrow {
                    "Copy"
                } else {
                    "Copy details"
                },
                false,
                super::copy,
            )
            .label(if view.copied {
                "Connection details copied"
            } else {
                "Copy details"
            })
            .h(control)
            .press_on_return();
            let retry = chrome_button(
                "connection-reconnect",
                if enabled { "Reconnect" } else { "Connect" },
                false,
                move |s, tx| {
                    if !servers::is_enabled(s, &target) {
                        enable(s, &target, true, tx);
                    } else if target == servers::active(s) {
                        super::reconnect(s, tx);
                    } else if let Err(err) = servers::reconnect(s, &target) {
                        error(s, err, tx);
                    }
                },
            )
            .press_on_return();
            (
                "Details",
                super::diagnostics(s, id, width),
                Some(footer(copy, retry)),
            )
        }
    };
    let header = row()
        .key("server-header")
        .w_full()
        .items_center()
        .px(if narrow { 3. } else { 8. })
        .gap(5.)
        .h(if touch || !short { 44. } else { 34. })
        .children(
            matches!(view.page, Page::Server(_) | Page::Details(_) | Page::About).then(|| {
                chrome_button(
                    "server-back",
                    if narrow { "‹" } else { "Back" },
                    false,
                    back,
                )
                .label("Back")
                .h(control)
                .min_w(44.)
            }),
        )
        .child(
            text(heading)
                .font(type_scale::heading())
                .color(color(theme::TEXT))
                .min_w(0.)
                .grow(1.)
                .truncate()
                .help(heading),
        )
        .child(
            chrome_button(
                "connection-close",
                if narrow { "×" } else { "Close" },
                false,
                |s, _| close(s),
            )
            .label("Close")
            .min_w(44.)
            .h(control),
        );
    form_overlay("connection-overlay", bounds).child(
        controls::dialog("connection-dialog", heading, theme::PANEL)
            .modal_tx(true, back)
            .w((width - if narrow { 8. } else { 24. }).clamp(0., 470.))
            .max_h(
                (height - if short { 8. } else { 24. }).clamp(0., if touch { 830. } else { 660. }),
            )
            .child(header)
            .child(divider().key("server-header-divider"))
            .child(
                col()
                    .key(view.page.scroll_key())
                    .w_full()
                    .min_h(0.)
                    .shrink()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .scroll_edge_fade(5.)
                    .child(
                        col()
                            .w_full()
                            .padding(pad)
                            .gap(10.)
                            .children(
                                view.error
                                    .as_deref()
                                    .map(|msg| warning(msg).key("server-error")),
                            )
                            .child(body),
                    ),
            )
            .children(actions.map(|actions| {
                col()
                    .key("server-footer")
                    .w_full()
                    .child(divider())
                    .child(actions)
            })),
    )
}
