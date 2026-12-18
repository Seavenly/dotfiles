//! Android connection setup for the shared Collie client.
use crate::{
    Snapshot, State, Worker,
    android_credentials::Credential,
    android_ssh::{HqForward, Identity, SshProfile, private_directory, verify_connection},
    notifications::system::{self, BackgroundConnection, Connections},
    servers::{self, Config},
    theme,
    ui::{button, color, divider, font, primary_button},
};
use anyhow::{Context, Result, ensure};
use rune::{Align, El, ScrollSpec, TextEdit, Tx, Waker, col, row, text, text_input};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

pub(crate) struct ConnectionView {
    pub editing: bool,
    profile: Option<ServerProfile>,
    pending: Option<ConnectionCheck>,
    connections: Arc<Connections>,
    joining: bool,
    checked_hq: Option<HqForward>,
    update_forward: Option<HqForward>,
    pub(crate) identity: Option<Identity>,
    wake: Option<Waker>,
    host: TextEdit,
    port: TextEdit,
    user: TextEdit,
    socket: TextEdit,
    fingerprint: TextEdit,
    auto_hq: bool,
    hq_port: TextEdit,
    hq_token: TextEdit,
    setup_request: Arc<()>,
    show_key: bool,
    notice: String,
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct ServerProfile {
    #[serde(flatten)]
    rex: SshProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hq: Option<HqProfile>,
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct HqProfile {
    port: u16,
    token: String,
}

pub(crate) type CheckReply = Receiver<Result<Option<(HqForward, String)>>>;
struct ConnectionCheck {
    profile: ServerProfile,
    reply: CheckReply,
}

impl Default for ConnectionView {
    fn default() -> Self {
        Self {
            editing: true,
            profile: None,
            pending: None,
            connections: Arc::default(),
            joining: false,
            checked_hq: None,
            update_forward: None,
            identity: None,
            wake: None,
            host: TextEdit::new(""),
            port: TextEdit::new("22"),
            user: TextEdit::new(""),
            socket: TextEdit::new(""),
            fingerprint: TextEdit::new(""),
            auto_hq: true,
            hq_port: TextEdit::new("8765"),
            hq_token: TextEdit::new(""),
            setup_request: Default::default(),
            show_key: false,
            notice: String::new(),
        }
    }
}

fn profile_file() -> Result<Credential<'static>> {
    let directory =
        private_directory().context("Android did not supply Collie's private storage")?;
    Ok(Credential::new(directory, "rex-server.json"))
}

fn load_profile() -> Result<Option<ServerProfile>> {
    profile_file()?.load(|bytes| Ok(serde_json::from_slice(bytes)?))
}

fn save_profile(profile: &ServerProfile) -> Result<()> {
    profile_file()?.save(&serde_json::to_vec(profile)?)
}

pub(crate) fn setup(s: &mut State, wake: Waker) {
    s.android.wake = Some(wake);
    let result = (|| -> Result<()> {
        s.android.identity = Some(Identity::generate().context("Load the phone's SSH key")?);
        if let Some(profile) = load_profile().context("Load the saved Rex connection")? {
            s.android.load_form(&profile);
            start(s, profile, true, None)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        s.android.notice = format!("{error:#}");
    }
}

fn start(
    s: &mut State,
    profile: ServerProfile,
    restore: bool,
    checked_hq: Option<HqForward>,
) -> Result<()> {
    let cold_start = restore && s.android.profile.is_none();

    let wake = s
        .android
        .wake
        .clone()
        .context("The client is still starting")?;
    // This excludes HQ credentials and keeps drafts isolated even if two Rex
    // endpoints report overlapping session and block identifiers.
    let scope = blake3::hash(&serde_json::to_vec(&profile.rex)?)
        .to_hex()
        .to_string();

    if !restore {
        s.notification_activation = None;
        if s.android.profile.is_some() {
            s.reset_review_connection();
            s.epic = Default::default();
            s.today = Default::default();
            s.compact_review_pane = crate::review_ui::CompactPane::Queue;
            s.compact_today_terminal = false;
            s.compact_epic_pane = crate::epic_ui::CompactPane::Index;
            s.html.reset_connection();
        }
    }
    s.revision = 0;
    s.selecting = None;
    s.focused_input = None;
    s.terminal_resize = None;
    crate::command_ui::companion::reset_reader(s);
    let selected = crate::command_ui::CommandView::restore_connection_state(s, scope, cold_start);
    let home = Config {
        name: profile.rex.host.clone(),
        host: profile.rex.host.clone(),
        user: profile.rex.user.clone(),
        port: profile.rex.port.to_string(),
        socket: profile.rex.socket.clone(),
        fingerprint: profile.rex.fingerprint.clone(),
        hq_port: profile
            .hq
            .as_ref()
            .map(|hq| hq.port.to_string())
            .unwrap_or_default(),
        ..Config::default()
    };
    servers::init(s, wake.clone(), home);
    let selected = selected
        .filter(|target| servers::is_enabled(s, crate::server_id::server_of(&target.session)));
    s.offline_screen = None;
    s.snapshot = Snapshot {
        selected: selected.clone(),
        ..Snapshot::default()
    };
    s.worker = Some(Worker::empty(move || wake(), selected));
    s.archive_undo = None;
    if s.android
        .profile
        .as_ref()
        .is_some_and(|old| old.rex != profile.rex)
    {
        s.android.update_forward = None;
    }
    s.android.profile = Some(profile);
    s.android.checked_hq = checked_hq;
    // Hand the service the complete set at once. During Activity recreation
    // it can keep the old lease until every enabled endpoint is registered.
    s.android.connections = Arc::default();
    s.android.joining = true;
    servers::join_saved(s);
    s.android.joining = false;
    s.android.checked_hq = None;
    sync_alerts(s);
    if s.hq_worker.is_none() {
        s.today.open = false;
        s.review.open = false;
        s.epic.open = false;
    }
    s.android.editing = false;
    s.android.notice.clear();
    if s.html.open() {
        crate::local_html::sync_cover(s);
    }
    crate::command_ui::navigation::prepare_workspace_restore(s, cold_start || !restore);
    Ok(())
}

pub(crate) fn sync_alerts(s: &State) {
    if !s.android.joining {
        system::configure(s, &s.android.connections);
    }
}

pub(crate) fn attach(
    s: &mut State,
    id: &str,
    config: &Config,
) -> Result<Option<crate::hq::Worker>> {
    let profile = server_profile(s, id, config)?;
    let identity = s.android.identity.clone().context("SSH key unavailable")?;
    let worker = s.worker.as_ref().context("Rex unavailable")?;
    let catalog = worker.attach_ssh(id, profile.rex.clone(), identity.clone())?;
    start_reader(s, id, profile, identity, catalog)
}

pub(crate) fn restore_hq(
    s: &mut State,
    id: &str,
    config: &Config,
) -> Result<Option<crate::hq::Worker>> {
    let profile = server_profile(s, id, config)?;
    let identity = s.android.identity.clone().context("SSH key unavailable")?;
    let catalog = s
        .worker
        .as_ref()
        .context("Rex unavailable")?
        .alert_catalog_for(id)
        .context("Rex server was disconnected")?;
    start_reader(s, id, profile, identity, catalog)
}

fn server_profile(s: &State, id: &str, config: &Config) -> Result<ServerProfile> {
    if id.is_empty() {
        s.android.profile.clone().context("No saved Rex profile")
    } else {
        additional_profile(config)
    }
}

fn additional_profile(config: &Config) -> Result<ServerProfile> {
    Ok(ServerProfile {
        rex: SshProfile {
            host: config.host.clone(),
            port: config.port.parse().context("Invalid SSH port")?,
            user: config.user.clone(),
            socket: config.socket.clone(),
            fingerprint: config.fingerprint.clone(),
        },
        hq: if config.hq_port.is_empty() {
            None
        } else {
            Some(HqProfile {
                port: config.hq_port.parse().context("Invalid HQ port")?,
                token: config.hq_token.clone(),
            })
        },
    })
}

fn start_reader(
    s: &mut State,
    id: &str,
    profile: ServerProfile,
    identity: Identity,
    catalog: tokio::sync::watch::Receiver<Arc<[crate::backend::Session]>>,
) -> Result<Option<crate::hq::Worker>> {
    let wake = s
        .android
        .wake
        .clone()
        .context("The client is still starting")?;
    let scope = blake3::hash(&serde_json::to_vec(&profile)?)
        .to_hex()
        .to_string();
    let (generation, managed, observe) = system::attention_feed();
    let mut connection = None;
    let result = (|| -> Result<Option<crate::hq::Worker>> {
        let Some(hq) = &profile.hq else {
            return Ok(None);
        };
        let forward = if id.is_empty()
            && let Some(forward) = s.android.checked_hq.take()
        {
            forward
        } else {
            HqForward::start(profile.rex.clone(), identity.clone(), hq.port)
                .context("Open the Collie HQ forward")?
        };
        let reader = crate::hq::Worker::start_with_token(
            &forward.origin,
            &hq.token,
            move || wake(),
            observe,
        )?;
        connection = Some((reader.clone(), forward));
        Ok(Some(reader))
    })();
    // Keep existing Rex alerts running across a failed HQ-only retry.
    if result.is_err() && s.android.connections.contains_key(id) {
        return result;
    }
    // A failed HQ setup must not disable this server's Rex-only alerts.
    let background = BackgroundConnection::start(
        connection,
        profile.rex,
        identity,
        generation,
        managed,
        catalog,
        scope,
    )?;
    Arc::make_mut(&mut s.android.connections).insert(id.into(), Arc::new(background));
    sync_alerts(s);
    result
}

pub(crate) fn detach(s: &mut State, id: &str) {
    if id.is_empty() {
        s.android.update_forward = None;
    }
    if s.notification_activation
        .as_ref()
        .is_some_and(|(key, _)| crate::server_id::server_of(key) == id)
    {
        s.notification_activation = None;
    }
    Arc::make_mut(&mut s.android.connections).remove(id);
    sync_alerts(s);
}

pub(crate) fn check_for_updates(s: &mut State) -> Result<()> {
    if s.android.update_forward.is_none() {
        let profile = s
            .android
            .rex_profile()
            .context("Connect to Rex before checking for updates")?;
        let identity = s
            .android
            .identity
            .clone()
            .context("SSH identity unavailable")?;
        s.android.update_forward = Some(HqForward::updates(profile.clone(), identity)?);
    }
    let forward = s
        .android
        .update_forward
        .as_ref()
        .context("Update connection unavailable")?;
    ensure!(
        crate::android_host::dispatch("checkCollieUpdates", &forward.origin)?,
        "Android is not ready to check for updates"
    );
    Ok(())
}

impl ConnectionView {
    pub(crate) fn rex_profile(&self) -> Option<&SshProfile> {
        self.profile.as_ref().map(|profile| &profile.rex)
    }

    fn load_form(&mut self, profile: &ServerProfile) {
        self.auto_hq = false;
        self.host = TextEdit::new(&profile.rex.host);
        self.port = TextEdit::new(profile.rex.port.to_string());
        self.user = TextEdit::new(&profile.rex.user);
        self.socket = TextEdit::new(&profile.rex.socket);
        self.fingerprint = TextEdit::new(&profile.rex.fingerprint);
        self.hq_port = TextEdit::new(profile.hq.as_ref().map_or(8765, |hq| hq.port).to_string());
        self.hq_token = TextEdit::new(profile.hq.as_ref().map_or("", |hq| hq.token.as_str()));
    }

    fn read_form(&self) -> Result<ServerProfile> {
        let rex = SshProfile {
            host: self.host.text.trim().to_owned(),
            port: self
                .port
                .text
                .trim()
                .parse()
                .context("Enter a valid SSH port")?,
            user: self.user.text.trim().to_owned(),
            socket: self.socket.text.trim().to_owned(),
            fingerprint: self.fingerprint.text.trim().to_owned(),
        };
        ensure!(
            !rex.host.is_empty() && !rex.user.is_empty(),
            "Enter the NetBird host and SSH user"
        );
        ensure!(rex.port != 0, "Enter a valid SSH port");
        ensure!(
            rex.socket.starts_with('/'),
            "Enter the absolute Rex socket path"
        );
        ensure!(
            rex.fingerprint.starts_with("SHA256:"),
            "Enter the server's SHA256 host fingerprint"
        );
        let restore = self
            .profile
            .as_ref()
            .is_some_and(|previous| previous.rex == rex);
        let token = self.hq_token.text.trim();
        let hq = if self.auto_hq {
            Some(HqProfile {
                port: 8765,
                token: String::new(),
            })
        } else if token.is_empty() {
            None
        } else {
            ensure!(
                token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "Enter the 64-character Collie HQ token"
            );
            ensure!(
                restore
                    || self
                        .profile
                        .as_ref()
                        .and_then(|profile| profile.hq.as_ref())
                        .is_none_or(|previous| previous.token != token),
                "Enter this server’s HQ token or clear the saved token before switching servers"
            );
            let port = self
                .hq_port
                .text
                .trim()
                .parse()
                .context("Enter a valid HQ port")?;
            ensure!(port != 0, "Enter a valid HQ port");
            Some(HqProfile {
                token: token.to_owned(),
                port,
            })
        };
        Ok(ServerProfile { rex, hq })
    }
}

fn begin_check(form: &ConnectionView, profile: &ServerProfile) -> Result<CheckReply> {
    let identity = form
        .identity
        .clone()
        .context("The phone’s SSH key is unavailable. Reopen Collie to retry loading it.")?;
    let wake = form.wake.clone().context("The client is still starting")?;
    let candidate = profile.clone();
    let (send, reply) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("collie-connection-check".into())
        .spawn(move || {
            let hq = candidate.hq.as_ref().map(|hq| (hq.port, hq.token.as_str()));
            let result = verify_connection(&candidate.rex, &identity, hq);
            if send.send(result).is_ok() {
                wake();
            }
        })?;
    Ok(reply)
}

pub(crate) fn check_server(s: &State, config: &Config) -> Result<CheckReply> {
    begin_check(&s.android, &additional_profile(config)?)
}

fn connect(s: &mut State) {
    s.android.setup_request = Default::default();
    s.android.show_key = false;
    let form = &mut s.android;
    if form.pending.is_some() {
        return;
    }
    let result = (|| -> Result<ConnectionCheck> {
        let profile = form.read_form()?;
        let reply = begin_check(form, &profile)?;
        Ok(ConnectionCheck { profile, reply })
    })();
    match result {
        Ok(check) => {
            form.pending = Some(check);
            form.notice = "Checking Rex and the selected HQ settings…".into();
        }
        Err(error) => form.notice = format!("{error:#}"),
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    crate::android_host::set_command_hidden(s.command_terminal_hidden());
    if crate::android_host::take_resume()
        && let Some(hq) = &s.hq_worker
    {
        hq.resume_attention();
    }
    let policy_changed = crate::android_host::take_meter_change()
        && s.command.data_saver()
        && s.command.saver_metered_only();
    let policy_changed = crate::connection_ui::poll_check(s, tx) || policy_changed;
    let Some(mut check) = s.android.pending.take() else {
        return policy_changed;
    };
    let checked_hq = match check.reply.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => {
            s.android.pending = Some(check);
            return policy_changed;
        }
        Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("The connection check stopped")),
    };
    let result = (|| -> Result<()> {
        ensure!(
            s.android
                .read_form()
                .is_ok_and(|current| current == check.profile),
            "Settings changed while connecting. Connect again to check them."
        );
        let checked_hq = if let Some((forward, token)) = checked_hq? {
            check
                .profile
                .hq
                .as_mut()
                .context("Missing HQ profile")?
                .token = token;
            Some(forward)
        } else {
            None
        };
        let restore = s
            .android
            .profile
            .as_ref()
            .is_some_and(|current| current.rex == check.profile.rex);
        save_profile(&check.profile).context("Save the checked Rex connection")?;
        if !restore {
            s.show_command(tx);
            s.hide_report();
        }
        start(s, check.profile.clone(), restore, checked_hq)?;
        s.android.load_form(&check.profile);
        crate::connection_ui::close(s);
        if s.html.open() {
            crate::local_html::focus_returned_report(s, tx);
        }
        Ok(())
    })();
    if let Err(error) = result {
        s.android.notice = format!("{error:#}");
    }
    true
}

pub(crate) fn edit(s: &mut State) {
    s.android.editing = true;
    if s.html.showing_local() {
        s.hide_report();
    }
    if s.html.open() {
        crate::local_html::sync_cover(s);
    }
}

pub(crate) fn cancel_edit(s: &mut State, tx: &mut Tx) -> bool {
    s.android.setup_request = Default::default();
    s.android.show_key = false;
    let checking = s.android.pending.take().is_some();
    let Some(profile) = s.android.profile.clone() else {
        if checking {
            s.android.notice.clear();
        }
        return checking;
    };
    s.android.load_form(&profile);
    s.android.notice.clear();
    s.android.editing = false;
    if s.connection_details.open {
        tx.focus_when_shown("connection-edit-server", tx.by_keys());
    } else if s.html.open() {
        crate::local_html::sync_cover(s);
        crate::local_html::focus_returned_report(s, tx);
    }
    true
}

fn paste_setup(s: &mut State, tx: &mut Tx) {
    s.android.setup_request = Default::default();
    let request = s.android.setup_request.clone();
    tx.read_clipboard(move |s: &mut State, content, _| {
        let a = &mut s.android;
        if !a.editing || !Arc::ptr_eq(&request, &a.setup_request) || a.pending.is_some() {
            return;
        }
        match crate::connection_ui::setup::parse(content.text()) {
            Err(e) => a.notice = e.to_string(),
            Ok(c) => {
                a.host = TextEdit::new(c.host);
                a.user = TextEdit::new(c.user);
                a.port = TextEdit::new(c.port);
                a.socket = TextEdit::new(c.socket);
                a.fingerprint = TextEdit::new(c.fingerprint);
                a.auto_hq = c.hq_token.is_empty();
                a.hq_port = TextEdit::new(if c.hq_port.is_empty() {
                    "8765".to_owned()
                } else {
                    c.hq_port
                });
                a.hq_token = TextEdit::new(c.hq_token);
                a.notice = "Check the host and fingerprint before connecting.".into();
            }
        }
    });
}

pub(crate) fn view(s: &State) -> El {
    let heading = |title| {
        text(title)
            .font(font(18.0, 650.0))
            .color(color(theme::TEXT))
    };
    let note = |caption: &str| {
        text(caption)
            .font(font(14.0, 450.0))
            .color(color(theme::MUTED))
            .wrap()
    };
    let form = col()
        .w_full()
        .max_w(500.0)
        .gap(12.0)
        .child(heading(if s.android.profile.is_some() {
            "Edit connection"
        } else {
            "Connect to Rex"
        }))
        .child(note(
            "Connect NetBird, then enter your server’s SSH details.",
        ))
        .children(s.android.profile.is_none().then(|| {
            button("android-setup", "Paste setup code", paste_setup)
                .h(44.)
                .press_on_return()
                .disabled(s.android.pending.is_some())
        }))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(field(
                    s,
                    "ssh-host",
                    "NetBird host",
                    |v| &v.host,
                    |v| &mut v.host,
                ))
                .child(
                    field(s, "ssh-port", "Port", |v| &v.port, |v| &mut v.port)
                        .grow(0.0)
                        .shrink_by(0.0)
                        .min_w(64.0)
                        .w(64.0),
                ),
        )
        .child(field(
            s,
            "ssh-user",
            "SSH user",
            |v| &v.user,
            |v| &mut v.user,
        ))
        .child(field(
            s,
            "ssh-socket",
            "Rex socket",
            |v| &v.socket,
            |v| &mut v.socket,
        ))
        .child(field(
            s,
            "ssh-fingerprint",
            "Ed25519 host fingerprint",
            |v| &v.fingerprint,
            |v| &mut v.fingerprint,
        ))
        .child(crate::connection_ui::setup::hq_choice(
            s.android.auto_hq,
            |s, _| {
                s.android.auto_hq = !s.android.auto_hq;
                s.android.setup_request = Default::default();
            },
        ))
        .children(
            (!s.android.auto_hq).then(|| note("Leave the token blank for terminal access only.")),
        )
        .children((!s.android.auto_hq).then(|| {
            row()
                .w_full()
                .gap(8.0)
                .child(field(
                    s,
                    "hq-token",
                    "HQ token",
                    |v| &v.hq_token,
                    |v| &mut v.hq_token,
                ))
                .child(
                    field(s, "hq-port", "HQ port", |v| &v.hq_port, |v| &mut v.hq_port)
                        .grow(0.0)
                        .shrink_by(0.0)
                        .min_w(76.0)
                        .w(76.0),
                )
        }))
        .child(
            button(
                "android-copy-key",
                "Copy phone’s SSH public key",
                |s, tx| {
                    let key = s
                        .android
                        .identity
                        .as_ref()
                        .context("SSH key unavailable")
                        .and_then(Identity::public_key);
                    match key {
                        Ok(key) => {
                            s.android.setup_request = Default::default();
                            let request = s.android.setup_request.clone();
                            s.android.show_key = true;
                            s.android.notice = "Copying public key…".into();
                            tx.copy_then(key, move |s: &mut State, result, _| {
                                if !s.android.editing
                                    || !Arc::ptr_eq(&request, &s.android.setup_request)
                                {
                                    return;
                                }
                                s.android.notice = if result.is_ok() {
                                    "Public key copied"
                                } else {
                                    "Copy failed. Select the public key below the copy button."
                                }
                                .into();
                            });
                        }
                        Err(error) => s.android.notice = format!("{error:#}"),
                    }
                },
            )
            .h(44.0)
            .press_on_return(),
        )
        .children(
            servers::public_key(s)
                .filter(|_| s.android.show_key)
                .map(|k| note(&k).w_full().wrap_anywhere().selectable(true)),
        )
        .child(
            primary_button(
                "android-connect",
                if s.android.pending.is_some() {
                    "Checking…"
                } else {
                    "Connect"
                },
                |s, _| connect(s),
            )
            .h(44.0)
            .disabled(s.android.pending.is_some()),
        )
        .children(
            (s.android.profile.is_some() || s.android.pending.is_some()).then(|| {
                button(
                    "android-connection-cancel",
                    if s.android.profile.is_some() {
                        "Back"
                    } else {
                        "Cancel check"
                    },
                    |s, tx| {
                        cancel_edit(s, tx);
                    },
                )
                .h(44.0)
                .press_on_return()
            }),
        );

    col()
        .key("android-connection")
        .w_full()
        .h_full()
        .fill(color(theme::CANVAS))
        .child(
            col()
                .key("android-connection-fields")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(16.0)
                .items_center()
                .scroll(ScrollSpec::default())
                .child(form),
        )
        .children((!s.android.notice.is_empty()).then(|| {
            col()
                .w_full()
                .fill(color(theme::PANEL))
                .items_center()
                .child(divider())
                .child(
                    col()
                        .key("android-connection-notice")
                        .w_full()
                        .max_w(532.0)
                        .max_h(60.0)
                        .px(16.0)
                        .py(8.0)
                        .scroll(ScrollSpec::default())
                        .child(
                            note(&s.android.notice)
                                .role("status")
                                .live_region(rune::LiveRegion::Polite),
                        ),
                )
        }))
}

fn field(
    s: &State,
    key: &str,
    label: &str,
    get: fn(&ConnectionView) -> &TextEdit,
    get_mut: fn(&mut ConnectionView) -> &mut TextEdit,
) -> El {
    let input = text_input(get(&s.android), font(15.0, 450.0))
        .label(label)
        .w_full()
        .h(44.0)
        .px(10.0)
        .single_line()
        .align_y(Align::Center)
        .radius(6.0)
        .fill(color(theme::FIELD))
        .border(1.0, color(theme::QUIET))
        .focus_ring(1.0, -1.0, color(theme::LINK))
        .color(color(theme::TEXT))
        .on_edit(move |s: &mut State| get_mut(&mut s.android))
        .on_input_change(|s: &mut State, _| s.android.setup_request = Default::default());
    let input = if key == "hq-token" {
        input.secure()
    } else {
        input
    };
    col()
        .key(key)
        .min_w(0.0)
        .grow(1.0)
        .gap(4.0)
        .child(
            text(label)
                .font(font(13.0, 550.0))
                .color(color(theme::MUTED)),
        )
        .child(input)
}
