//! Android connection setup for the shared Collie client.
use crate::{
    Snapshot, State, Worker,
    android_ssh::{HqForward, Identity, SshProfile, private_directory},
    theme,
    ui::{button, color, font, primary_button},
};
use anyhow::{Context, Result, ensure};
use rune::{El, ScrollSpec, TextEdit, Waker, col, row, text, text_input};
use std::{fs, path::PathBuf};

pub(crate) struct ConnectionView {
    pub editing: bool,
    profile: Option<ServerProfile>,
    hq_forward: Option<HqForward>,
    identity: Option<Identity>,
    wake: Option<Waker>,
    host: TextEdit,
    port: TextEdit,
    user: TextEdit,
    socket: TextEdit,
    fingerprint: TextEdit,
    hq_port: TextEdit,
    hq_token: TextEdit,
    notice: String,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct ServerProfile {
    #[serde(flatten)]
    rex: SshProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hq: Option<HqProfile>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct HqProfile {
    port: u16,
    token: String,
}

impl Default for ConnectionView {
    fn default() -> Self {
        Self {
            editing: true,
            profile: None,
            hq_forward: None,
            identity: None,
            wake: None,
            host: TextEdit::new(""),
            port: TextEdit::new("22"),
            user: TextEdit::new(""),
            socket: TextEdit::new(""),
            fingerprint: TextEdit::new(""),
            hq_port: TextEdit::new("8765"),
            hq_token: TextEdit::new(""),
            notice: String::new(),
        }
    }
}

fn profile_path() -> Result<PathBuf> {
    Ok(private_directory()
        .context("Android did not supply Collie's private storage")?
        .join("rex-server.json"))
}

fn load_profile() -> Result<Option<ServerProfile>> {
    match fs::read(profile_path()?) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save_profile(profile: &ServerProfile) -> Result<()> {
    let path = profile_path()?;
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing profile folder")?)?;
    serde_json::to_writer(&mut file, profile)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub(crate) fn setup(s: &mut State, wake: Waker) {
    s.android.wake = Some(wake);
    let result = (|| -> Result<()> {
        s.android.identity = Some(Identity::generate().context("Load the phone's SSH key")?);
        if let Some(profile) = load_profile().context("Load the saved Rex connection")? {
            s.android.host = TextEdit::new(&profile.rex.host);
            s.android.port = TextEdit::new(profile.rex.port.to_string());
            s.android.user = TextEdit::new(&profile.rex.user);
            s.android.socket = TextEdit::new(&profile.rex.socket);
            s.android.fingerprint = TextEdit::new(&profile.rex.fingerprint);
            if let Some(hq) = &profile.hq {
                s.android.hq_port = TextEdit::new(hq.port.to_string());
                s.android.hq_token = TextEdit::new(&hq.token);
            }
            start(s, profile, true)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        s.android.notice = format!("{error:#}");
    }
}

fn start(s: &mut State, profile: ServerProfile, restore: bool) -> Result<()> {
    let identity = s.android.identity.clone().context("SSH key unavailable")?;
    let wake = s
        .android
        .wake
        .clone()
        .context("The client is still starting")?;
    let selected = if restore {
        s.command.last_target()
    } else {
        crate::command_ui::CommandView::forget_connection_target(s);
        None
    };
    s.revision = 0;
    s.selecting = None;
    s.focused_input = None;
    s.terminal_resize = None;
    s.compact_composer = TextEdit::new("");
    s.snapshot = Snapshot {
        selected: selected.clone(),
        ..Snapshot::default()
    };
    let rex_wake = wake.clone();
    s.worker = Some(Worker::start_ssh(
        profile.rex.clone(),
        identity.clone(),
        selected,
        move || rex_wake(),
    ));
    s.hq_worker = None;
    s.command.stop_hq_readers();
    s.review.replace_reader(None);
    s.epic.replace_reader(None);
    s.today.replace_worker(None);
    s.hq_error = None;
    s.last_hq_read = None;
    s.attention_loaded = false;
    s.attention = crate::hq::Attention::default();
    s.android.hq_forward = None;
    let observe = crate::notifications::system::attention_feed(s.command.desktop_alerts());
    if let Some(hq) = &profile.hq {
        let connection = (|| {
            let forward = HqForward::start(profile.rex.clone(), identity, hq.port)
                .context("Open the Collie HQ forward")?;
            let hq_wake = wake.clone();
            let worker = crate::hq::Worker::start_with_token(
                &forward.origin,
                &hq.token,
                move || hq_wake(),
                observe,
            )?;
            s.android.hq_forward = Some(forward);
            Ok(Some(worker))
        })();
        crate::setup_hq(s, connection, wake);
    } else {
        crate::setup_hq(s, Ok(None), wake);
        s.today.open = false;
        s.review.open = false;
        s.epic.open = false;
    }
    s.android.profile = Some(profile);
    s.android.editing = false;
    s.android.notice.clear();
    Ok(())
}

fn connect(s: &mut State) {
    let result = (|| -> Result<()> {
        let form = &s.android;
        let rex = SshProfile {
            host: form.host.text.trim().to_owned(),
            port: form
                .port
                .text
                .trim()
                .parse()
                .context("Enter a valid SSH port")?,
            user: form.user.text.trim().to_owned(),
            socket: form.socket.text.trim().to_owned(),
            fingerprint: form.fingerprint.text.trim().to_owned(),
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
        let restore = form
            .profile
            .as_ref()
            .is_some_and(|previous| previous.rex == rex);
        let token = form.hq_token.text.trim();
        let hq = if token.is_empty() {
            None
        } else {
            ensure!(
                token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "Enter the 64-character Collie HQ token"
            );
            ensure!(
                restore
                    || form
                        .profile
                        .as_ref()
                        .and_then(|profile| profile.hq.as_ref())
                        .is_none_or(|previous| previous.token != token),
                "Enter this server’s HQ token or clear the saved token before switching servers"
            );
            let port = form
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
        let profile = ServerProfile { rex, hq };
        save_profile(&profile).context("Save the Rex connection")?;
        start(s, profile, restore)
    })();
    if let Err(error) = result {
        s.android.notice = format!("{error:#}");
    }
}

pub(crate) fn edit(s: &mut State) {
    if s.html.showing_local() {
        s.hide_report();
    }
    s.android.editing = true;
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
        .child(heading("Connect to Rex"))
        .child(note(
            "Connect NetBird, then enter your server’s SSH details.",
        ))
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
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(field(
                    s,
                    "hq-token",
                    "Collie HQ token (optional)",
                    |v| &v.hq_token,
                    |v| &mut v.hq_token,
                ))
                .child(
                    field(s, "hq-port", "HQ port", |v| &v.hq_port, |v| &mut v.hq_port)
                        .grow(0.0)
                        .shrink_by(0.0)
                        .min_w(76.0)
                        .w(76.0),
                ),
        )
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
                            tx.copy(key);
                            s.android.notice = "Public key copied".into();
                        }
                        Err(error) => s.android.notice = format!("{error:#}"),
                    }
                },
            )
            .h(44.0),
        )
        .child(primary_button("android-connect", "Connect", |s, _| connect(s)).h(44.0))
        .children(s.android.profile.is_some().then(|| {
            button("android-connection-cancel", "Back", |s, _| {
                s.android.editing = false;
            })
            .h(44.0)
        }))
        .child(note(&s.android.notice).key("android-connection-notice"));

    col()
        .key("android-connection")
        .w_full()
        .h_full()
        .px(16.0)
        .py(16.0)
        .items_center()
        .fill(color(theme::CANVAS))
        .scroll(ScrollSpec::default())
        .child(form)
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
        .radius(6.0)
        .fill(color(theme::FIELD))
        .color(color(theme::TEXT))
        .on_edit(move |s: &mut State| get_mut(&mut s.android));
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
