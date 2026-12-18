//! On-demand terminal details. Each response belongs to one terminal visit.
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, form_overlay, label, terminal_for},
};
use collie::{
    backend::Target,
    worker::{
        Command,
        inspect::{Details, Recovery},
    },
};
use rune::{El, ScrollSpec, Tx, col, row, text};
use tokio::sync::oneshot;

use collie::worker::download::{Content, Request, Response};

pub(super) struct Cache {
    target: Target,
    epoch: u64,
    path: String,
    version: Option<String>,
    content: Display,
}
enum Display {
    Text(String),
    Image(rune::Pixels),
}
struct File {
    path: String,
    confirm: Option<u64>,
    pending: Option<oneshot::Receiver<Result<Response, String>>>,
    ready: bool,
}

pub(crate) fn preview(
    s: &mut State,
    target: &Target,
    link: &collie::terminal_screen::WebLink,
    tx: &mut Tx,
) {
    let Some(path) = link
        .file_path()
        .and_then(|p| p.into_os_string().into_string().ok())
    else {
        return;
    };
    s.rex_details = Some(Dialog {
        check: None,
        web: Default::default(),
        target: target.clone(),
        epoch: s.snapshot.connection_epoch,
        pending: None,
        details: None,
        error: None,
        file: Some(File {
            path,
            confirm: None,
            pending: None,
            ready: false,
        }),
    });
    download(s, tx);
}

fn download(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = &s.rex_details else { return };
    let Some(file) = &dialog.file else { return };
    let target = dialog.target.clone();
    let version = s
        .rex_cache
        .as_ref()
        .filter(|c| c.target == target && c.epoch == dialog.epoch && c.path == file.path)
        .and_then(|c| c.version.clone());
    let request = Request {
        path: file.path.clone(),
        version,
        approved: file.confirm,
    };
    let (reply, pending) = oneshot::channel();
    let sent = s.send(Command::Download {
        target,
        request,
        reply,
    });
    let dialog = s.rex_details.as_mut().unwrap();
    let file = dialog.file.as_mut().unwrap();
    file.confirm = None;
    file.ready = false;
    file.pending = sent.then_some(pending);
    dialog.error = (!sent).then(|| "Could not reach the Rex server.".into());
    tx.focus_when_shown("rex-close", tx.by_keys());
}

use collie::worker::forward;
#[derive(Default)]
struct Web {
    link: Option<(u16, String)>,
    pending: Option<oneshot::Receiver<Result<forward::Lease, String>>>,
    port: u16,
    lease: Option<forward::Lease>,
}

pub(super) struct Preview {
    target: Target,
    remote: u16,
    lease: forward::Lease,
}

impl Preview {
    pub(crate) fn new(target: Target, remote: u16, lease: forward::Lease) -> Self {
        Self {
            target,
            remote,
            lease,
        }
    }

    fn matches(&self, target: &Target, port: u16) -> bool {
        self.target == *target && self.remote == port && self.lease.active()
    }
}

fn keep(s: &mut State, tx: &mut Tx) {
    let Some(dialog) = &mut s.rex_details else {
        return;
    };
    let Some(lease) = dialog.web.lease.take() else {
        return;
    };
    if lease.active() {
        s.kept_previews
            .push(Preview::new(dialog.target.clone(), dialog.web.port, lease));
    }
    close(s, tx);
}

fn stop(s: &mut State, local: u16) {
    s.kept_previews.retain(|p| p.lease.port != local);
}

pub(crate) fn active_previews(s: &State, touch: bool) -> Option<El> {
    if s.kept_previews.is_empty() {
        return None;
    }
    let mut list = col()
        .key("active-previews")
        .w_full()
        .gap(8.)
        .child(divider())
        .child(label("Web previews"));
    for preview in &s.kept_previews {
        let host = crate::servers::name(s, collie::server_id::server_of(&preview.target.session))
            .unwrap_or("Rex");
        let local = preview.lease.port;
        let height = if touch { 44. } else { 30. };
        list = list
            .child(line(format!(
                "{host} · port {} → localhost:{local}",
                preview.remote
            )))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(
                        chrome_button(
                            &format!("preview-open-{local}"),
                            "Open",
                            false,
                            move |s, tx| {
                                if s.kept_previews
                                    .iter()
                                    .any(|p| p.lease.port == local && p.lease.active())
                                    && tx.open_url(&format!("http://127.0.0.1:{local}/")).is_err()
                                {
                                    crate::command_ui::navigation::set_feedback(
                                        s,
                                        "Could not open the browser.".into(),
                                        tx,
                                    );
                                }
                            },
                        )
                        .h(height),
                    )
                    .child(
                        chrome_button(
                            &format!("preview-stop-{local}"),
                            "Stop",
                            false,
                            move |s, _| stop(s, local),
                        )
                        .h(height),
                    ),
            );
    }
    if s.kept_previews.len() > 1 {
        list = list.child(
            chrome_button("preview-stop-all", "Stop all previews", false, |s, _| {
                s.kept_previews.clear()
            })
            .h(if touch { 44. } else { 30. }),
        );
    }
    Some(list)
}

fn route(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, suffix) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (host, port) = authority.split_once(':')?;
    if !(host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
        || !port.bytes().all(|b| b.is_ascii_digit())
        || suffix.contains('\\')
        || suffix.chars().any(char::is_control)
    {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    (port != 0).then(|| (port, suffix.to_owned()))
}

pub(crate) fn forwardable(link: &collie::terminal_screen::WebLink) -> bool {
    route(&link.url).is_some()
}

pub(crate) fn web(
    s: &mut State,
    target: &Target,
    link: &collie::terminal_screen::WebLink,
    tx: &mut Tx,
) -> bool {
    if crate::reports::local_files(s, &target.session) {
        return false;
    }
    let Some(route) = route(&link.url) else {
        return false;
    };
    inspect(s, target.clone(), Some(route), tx);
    true
}

fn start(s: &mut State, port: u16, tx: &mut Tx) {
    let Some(dialog) = &s.rex_details else { return };
    if dialog.web.pending.is_some() || dialog.web.lease.is_some() {
        return;
    }
    if let Some(existing) = s
        .kept_previews
        .iter()
        .find(|p| p.matches(&dialog.target, port))
    {
        let suffix = dialog
            .web
            .link
            .as_ref()
            .map_or("/", |(_, path)| path.as_str());
        if tx
            .open_url(&format!(
                "http://127.0.0.1:{}{}",
                existing.lease.port, suffix
            ))
            .is_err()
        {
            s.rex_details.as_mut().unwrap().error = Some("Could not open the browser.".into());
        }
        return;
    }
    let target = dialog.target.clone();
    let Ok(config) = crate::servers::config(s, collie::server_id::server_of(&target.session))
    else {
        return;
    };
    if config.host.is_empty() {
        if tx.open_url(&format!("http://127.0.0.1:{port}/")).is_err()
            && let Some(dialog) = &mut s.rex_details
        {
            dialog.error = Some("Could not open the browser.".into());
        }
        return;
    }
    let request = forward::Request {
        port,
        #[cfg(not(target_os = "android"))]
        ssh: Some((
            config.host,
            s.bundle.as_ref().and_then(|bundle| bundle.ssh_config()),
        )),
    };
    let (reply, pending) = oneshot::channel();
    if s.send(Command::Forward {
        target,
        request,
        reply,
    }) {
        let dialog = s.rex_details.as_mut().unwrap();
        dialog.error = None;
        dialog.web.port = port;
        dialog.web.pending = Some(pending);
    }
}

struct Check {
    agent: String,
    pending: Option<collie::hq::task_cleanup::Pending<String>>,
    status: String,
}

pub(super) struct Dialog {
    check: Option<Check>,
    web: Web,
    file: Option<File>,
    target: Target,
    epoch: u64,
    pending: Option<oneshot::Receiver<Result<Details, String>>>,
    details: Option<Details>,
    error: Option<String>,
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(target) = s.snapshot.selected.clone() else {
        return;
    };
    inspect(s, target, None, tx);
}

fn inspect(s: &mut State, target: Target, link: Option<(u16, String)>, tx: &mut Tx) {
    let (reply, pending) = oneshot::channel();
    if !s.send(Command::Inspect {
        target: target.clone(),
        reply,
    }) {
        return;
    }
    let check = if link.is_none() {
        s.active_terminal_agent(&target)
            .filter(|a| !a.background_viewer && !a.starting)
            .map(|a| Check {
                agent: a.id.clone(),
                pending: s
                    .hq_worker
                    .as_ref()
                    .and_then(|w| w.recovery_status(&a.id).ok()),
                status: String::new(),
            })
    } else {
        None
    };
    s.rex_details = Some(Dialog {
        check,
        target,
        epoch: s.snapshot.connection_epoch,
        web: Web {
            link,
            ..Default::default()
        },
        file: None,
        pending: Some(pending),
        details: None,
        error: None,
    });
    tx.focus_when_shown("rex-close", tx.by_keys());
}

fn close(s: &mut State, tx: &mut Tx) {
    s.rex_details = None;
    if s.rex_cache.as_ref().is_some_and(|c| c.version.is_none()) {
        s.rex_cache = None;
    }
    tx.focus_when_shown("terminal", false);
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let count = s.kept_previews.len();
    s.kept_previews.retain(|p| {
        p.lease.active()
            && s.snapshot.sessions.iter().any(|session| {
                session.session_id == p.target.session
                    && session
                        .blocks
                        .iter()
                        .any(|block| block.block_id == p.target.block)
            })
    });
    if count != s.kept_previews.len() {
        return true;
    }
    if s.rex_cache
        .as_ref()
        .is_some_and(|c| c.epoch != s.snapshot.connection_epoch)
    {
        s.rex_cache = None;
    }
    let Some(dialog) = &mut s.rex_details else {
        return false;
    };
    if dialog
        .web
        .lease
        .as_ref()
        .is_some_and(|lease| !lease.active())
    {
        dialog.web.lease = None;
        dialog.error = Some("Preview disconnected. Open it again to reconnect.".into());
        return true;
    }
    if dialog.epoch != s.snapshot.connection_epoch
        || !matches!(s.snapshot.connection, collie::worker::Connection::Online(_))
        || (dialog.file.is_none()
            && dialog.web.link.is_none()
            && Some(&dialog.target) != s.snapshot.selected.as_ref())
    {
        close(s, tx);
        return true;
    }
    if let Some(check) = &mut dialog.check
        && let Some(receiver) = &check.pending
    {
        match receiver.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                tx.wake_after(std::time::Duration::from_millis(140))
            }
            result => {
                check.pending = None;
                check.status = result.ok().and_then(Result::ok).unwrap_or_default();
                tx.wake_after(std::time::Duration::ZERO);
                return true;
            }
        }
    }
    if let Some(pending) = &mut dialog.web.pending {
        match pending.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(_) => dialog.error = Some("Connection interrupted.".into()),
            Ok(Err(error)) => dialog.error = Some(error),
            Ok(Ok(lease)) => {
                let suffix = dialog
                    .web
                    .link
                    .as_ref()
                    .map_or("/", |(_, path)| path.as_str());
                let url = format!("http://127.0.0.1:{}{}", lease.port, suffix);
                if tx.open_url(&url).is_ok() {
                    dialog.web.lease = Some(lease)
                } else {
                    dialog.error = Some("Could not open the browser.".into());
                }
            }
        }
        dialog.web.pending = None;
        return true;
    }
    if let Some(file) = &mut dialog.file {
        let Some(pending) = &mut file.pending else {
            return false;
        };
        match pending.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(_) => dialog.error = Some("Transfer interrupted.".into()),
            Ok(Err(e)) => dialog.error = Some(e),
            Ok(Ok(Response::Confirm(size))) => file.confirm = Some(size),
            Ok(Ok(Response::Unchanged)) => file.ready = true,
            Ok(Ok(Response::Loaded(version, data))) => {
                let content = match data {
                    Content::Text(text) => Display::Text(text),
                    Content::Image {
                        width,
                        height,
                        rgba,
                    } => Display::Image(rune::Pixels::from_rgba(width, height, rgba)),
                };
                s.rex_cache = Some(Cache {
                    target: dialog.target.clone(),
                    epoch: dialog.epoch,
                    path: file.path.clone(),
                    version,
                    content,
                });
                file.ready = true;
            }
        }
        file.pending = None;
        return true;
    }
    let Some(pending) = &mut dialog.pending else {
        return false;
    };
    match pending.try_recv() {
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(_) => dialog.error = Some("Connection interrupted.".into()),
        Ok(Err(error)) => dialog.error = Some(error),
        Ok(Ok(details)) => dialog.details = Some(details),
    }
    dialog.pending = None;
    true
}

fn file_size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} bytes"),
        1024..=1048575 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.1} MiB", bytes as f64 / 1048576.),
    }
}

fn line(value: impl Into<String>) -> El {
    text(value.into())
        .font(font(13., 450.))
        .color(color(theme::TEXT))
        .wrap_anywhere()
        .w_full()
}
pub(super) fn view(s: &State, bounds @ [_, _, w, h]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.rex_details.as_ref()?;
    let target = &dialog.target;
    let height = if touch || s.compact_layout { 44. } else { 30. };
    let title = if dialog.web.link.is_some() {
        "Web preview"
    } else if dialog.file.is_some() {
        "File preview"
    } else {
        "Terminal details"
    };
    let mut body = col().w_full().padding(16.).gap(9.);
    let host = crate::servers::config(s, collie::server_id::server_of(&target.session))
        .ok()
        .map(|c| c.host)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Local Rex".into());
    body = body.child(label(host).wrap_anywhere());
    if let Some((port, suffix)) = &dialog.web.link {
        let path = suffix.split(['?', '#']).next().unwrap_or_default();
        body = body.child(line(format!("localhost:{port}{path}")));
    }
    if let Some(file) = &dialog.file {
        body = body.child(line(&file.path).selectable(true));
        if let Some(size) = file.confirm {
            body = body
                .child(line(format!("{} · PNG, JPEG or text", file_size(size))))
                .child(
                    crate::ui::primary_button("rex-download", "Download preview", download)
                        .h(height),
                );
        } else if file.ready {
            if let Some(cache) = s
                .rex_cache
                .as_ref()
                .filter(|c| c.path == file.path && c.target == *target && c.epoch == dialog.epoch)
            {
                body =
                    body.child(match &cache.content {
                        Display::Text(content) => line(if content.is_empty() {
                            "Empty file"
                        } else {
                            content
                        })
                        .font(font(12., 450.).mono())
                        .selectable(true),
                        Display::Image(pixels) => {
                            let (x, y) = pixels.size();
                            col()
                                .w_full()
                                .h((y as f32 * ((w - 60.).clamp(1., 488.) / x as f32))
                                    .clamp(1., 3000.))
                                .pixels_fit(pixels, rune::SurfaceFit::Fit)
                        }
                    });
            }
        } else {
            body = body.child(line(dialog.error.as_deref().unwrap_or("Loading preview…")));
        }
    } else if let Some(info) = &dialog.details {
        if dialog.web.link.is_none() {
            let owner = if s.snapshot.terminal_owned_elsewhere {
                format!(
                    "Size controlled by {}",
                    info.owner.as_deref().unwrap_or("another client")
                )
            } else if s.snapshot.interactive {
                "Size controlled here".into()
            } else {
                "Automatic sizing".into()
            };
            body = body.child(line(owner));
            if s.snapshot.terminal_owned_elsewhere {
                let target = target.clone();
                body = body.child(
                    chrome_button("rex-resize", "Resize here", false, move |s, tx| {
                        close(s, tx);
                        crate::command_ui::terminal_tools::resize_here(s, &target, tx);
                    })
                    .h(height),
                );
            }
            if let Some(block) = terminal_for(s, target) {
                for status in block.statuses.iter().filter(|st| {
                    st.state == "blocked"
                        && !crate::command_ui::resolved(st, s.active_terminal_agent(target))
                }) {
                    body = body.child(line(crate::command_ui::waiting_label(&status.kind)));
                    if !status.msg.is_empty() {
                        body = body.child(label(&status.msg).wrap_anywhere());
                    }
                }
            }
            body = body.child(divider()).child(label("Recovery"));
            if let Some(agent) = s.active_terminal_agent(target) {
                let provider = agent.provider.name();
                let check = dialog.check.as_ref().filter(|c| c.agent == agent.id);
                let message = match check {
                    _ if agent.background_viewer => {
                        "This viewer belongs to a background job.".into()
                    }
                    _ if agent.starting => "Waiting for the agent to start.".into(),
                    Some(c) if c.pending.is_some() => {
                        format!("Checking the {provider} transcript…")
                    }
                    Some(c) if c.status == "verified" => format!(
                        "{provider} transcript verified. After archiving, reopen this conversation from Archive."
                    ),
                    Some(c) if c.status == "folder_missing" => {
                        "Transcript found. Restore the working folder before resuming.".into()
                    }
                    Some(c) if c.status == "missing" => {
                        format!("No matching {provider} transcript found. Keep this terminal open.")
                    }
                    _ => "HQ could not verify this conversation. Check before closing.".into(),
                };
                body = body.child(line(message));
            }
            body = body.child(line(match info.recovery {
                Recovery::Unknown => "Rex recovery information unavailable.",
                Recovery::Empty => "Rex has no program saved for restart.",
                Recovery::Untrusted => "Rex has no trusted restart selected.",
                Recovery::Trusted => {
                    "Rex has a trusted restart command. It may start a fresh conversation."
                }
            }));
        }
        body = body.child(divider()).child(label("Local servers"));
        match &info.ports {
            None => body = body.child(line("Port discovery unavailable.")),
            Some(ports) if ports.is_empty() => {
                body = body.child(line("No local servers found. Refresh after starting one."))
            }
            Some(ports) => {
                if let Some(error) = &dialog.error {
                    body = body.child(line(error));
                }
                if let Some(lease) = &dialog.web.lease {
                    body = body.child(line(format!(
                        "Forwarding on 127.0.0.1:{}. Other apps on this device can reach it. Manage kept previews in Servers.",
                        lease.port
                    ))).child(chrome_button("rex-keep","Keep open",false,keep).h(height));
                } else if dialog.web.pending.is_some() {
                    body = body.child(line("Opening a private SSH connection…"));
                } else {
                    if let Some((port, _)) = &dialog.web.link
                        && !ports.iter().any(|item| item.port == *port)
                    {
                        body=body.child(line(format!("Port {port} is not listed for this terminal. Refresh after the server starts.")));
                    }
                    for item in ports.iter().filter(|item| {
                        dialog
                            .web
                            .link
                            .as_ref()
                            .is_none_or(|(p, _)| *p == item.port)
                    }) {
                        let port = item.port;
                        let name = if item.process.is_empty() {
                            "TCP listener"
                        } else {
                            &item.process
                        };
                        let active = s.kept_previews.iter().find(|p| p.matches(target, port));
                        body = body
                            .child(line(format!("{name} · 127.0.0.1:{port}")))
                            .child(
                                chrome_button(
                                    &format!("rex-forward-{port}"),
                                    if active.is_some() {
                                        "Reopen in browser"
                                    } else {
                                        "Open in browser"
                                    },
                                    false,
                                    move |s, tx| start(s, port, tx),
                                )
                                .h(height),
                            );
                        if let Some(active) = active {
                            let local = active.lease.port;
                            body = body.child(
                                chrome_button(
                                    &format!("rex-stop-{port}"),
                                    "Stop preview",
                                    false,
                                    move |s, _| stop(s, local),
                                )
                                .h(height),
                            );
                        }
                    }
                    body = body.child(
                        label(if crate::reports::local_files(s, &target.session) {
                            "Only open HTTP services you trust."
                        } else {
                            "Open trusted HTTP services only. Kept previews stay available until stopped or disconnected."
                        })
                        .wrap(),
                    );
                }
            }
        }
    } else {
        body = body.child(line(dialog.error.as_deref().unwrap_or("Checking Rex…")));
    }
    Some(
        form_overlay("rex-overlay", bounds).child(
            crate::ui::controls::dialog("rex-dialog", title, theme::PANEL)
                .modal_tx(true, close)
                .w((w - 24.).clamp(0., 520.))
                .max_h((h - 24.).clamp(0., 610.))
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .padding(10.)
                        .gap(6.)
                        .child(
                            text(title)
                                .font(font(16., 600.))
                                .color(color(theme::TEXT))
                                .grow(1.)
                                .min_w(0.)
                                .wrap(),
                        )
                        .child(
                            chrome_button(
                                "rex-close",
                                if dialog.web.lease.is_some() {
                                    "Stop"
                                } else {
                                    "Close"
                                },
                                false,
                                close,
                            )
                            .h(height)
                            .press_on_return(),
                        ),
                )
                .child(divider())
                .child(
                    col()
                        .key("rex-scroll")
                        .w_full()
                        .shrink()
                        .min_h(0.)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(body),
                )
                .children(
                    (dialog.file.is_none()
                        && dialog.pending.is_none()
                        && dialog.web.pending.is_none()
                        && dialog.web.lease.is_none())
                    .then(|| {
                        chrome_button("rex-refresh", "Refresh", false, |s, tx| {
                            if let Some(d) = &s.rex_details {
                                inspect(s, d.target.clone(), d.web.link.clone(), tx)
                            }
                        })
                        .h(height)
                    }),
                ),
        ),
    )
}

#[test]
fn only_explicit_loopback_http_is_forwarded() {
    assert_eq!(
        route("http://localhost:3000/a?b=c#d"),
        Some((3000, "/a?b=c#d".into()))
    );
    for url in [
        "http://localhost:0",
        "http://localhost:65536",
        "http://localhost:8080@other",
        "http://other:80",
        "https://localhost:8080",
        "http://localhost:30\\other",
    ] {
        assert!(route(url).is_none())
    }
}

#[cfg(feature = "desktop")]
pub(super) fn file_loaded(s: &State) -> bool {
    s.rex_details
        .as_ref()
        .and_then(|d| d.file.as_ref())
        .is_some_and(|f| f.ready)
}

#[cfg(feature = "desktop")]
pub(super) fn inspected(s: &State) -> bool {
    s.rex_details.as_ref().is_some_and(|d| d.details.is_some())
}

#[cfg(feature = "desktop")]
pub(super) fn file_confirm(s: &State) -> bool {
    s.rex_details
        .as_ref()
        .and_then(|d| d.file.as_ref())
        .is_some_and(|f| f.confirm.is_some())
}
