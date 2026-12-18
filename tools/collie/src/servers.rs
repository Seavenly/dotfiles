//! Saved connections are independent of the selected workspace. Only user
//! actions change enabled state. Network errors never rewrite the registry.
use crate::{Connection, State, Target, Tx, Waker, Worker, bundle, hq, server_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[cfg(not(target_os = "android"))]
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(crate) struct Config {
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: String,
    pub socket: String,
    pub fingerprint: String,
    pub hq_port: String,
    #[cfg_attr(not(target_os = "android"), serde(skip))]
    pub hq_token: String,
    pub hq_url: String,
    pub token_file: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    config: Config,
    enabled: bool,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Registry {
    name: String,
    disconnected: bool,
    primary: String,
    servers: Vec<Saved>,
}

pub(crate) struct Server {
    pub id: String,
    pub name: String,
    pub address: String,
    pub connected: bool,
    pub enabled: bool,
    pub primary: bool,
    pub hq: bool,
    pub error: Option<String>,
}

#[derive(Default)]
struct Live {
    hq: Option<hq::Worker>,
    tunnel: Option<bundle::Tunnel>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Manager {
    saved: Registry,
    reader: Option<String>,
    joining: bool,
    home: Config,
    home_hq: Option<hq::Worker>,
    live: BTreeMap<String, Live>,
    wake: Option<Waker>,
    load_error: Option<String>,
}

impl Config {
    fn address(&self) -> String {
        if self.host.is_empty() {
            self.socket.clone()
        } else if self.user.is_empty() {
            self.host.clone()
        } else {
            format!("{}@{}", self.user, self.host)
        }
    }

    fn has_hq(&self) -> bool {
        !self.hq_url.is_empty() || !self.hq_port.is_empty()
    }

    fn same_endpoint(&self, other: &Self) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.socket == other.socket
            && self.port == other.port
            && self.user == other.user
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.socket.starts_with('/')
                && !self.socket.contains(':')
                && !self.socket.chars().any(char::is_control),
            "Use an absolute Rex socket path without a colon"
        );
        ensure!(
            !self.host.starts_with('-')
                && !self
                    .host
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            "Enter a valid SSH host"
        );
        if !self.hq_port.is_empty() {
            ensure!(
                self.hq_port.parse::<u16>().unwrap_or(0) > 0,
                "Enter a valid HQ port"
            );
        }
        #[cfg(target_os = "android")]
        {
            ensure!(
                !self.host.is_empty() && !self.user.is_empty(),
                "Enter an SSH host and user"
            );
            ensure!(
                self.port.parse::<u16>().unwrap_or(0) > 0,
                "Enter a valid SSH port"
            );
            ensure!(
                self.fingerprint.starts_with("SHA256:"),
                "Enter the host fingerprint"
            );
            ensure!(
                self.hq_token.is_empty() && self.hq_port.is_empty()
                    || !self.hq_port.is_empty()
                        && self.hq_token.len() == 64
                        && self.hq_token.bytes().all(|c| c.is_ascii_hexdigit()),
                "Enter the HQ port and 64-character token, or leave both blank"
            );
        }
        #[cfg(not(target_os = "android"))]
        {
            ensure!(self.hq_token.is_empty(), "Use an HQ token file");
            ensure!(
                if self.host.is_empty() {
                    self.hq_port.is_empty()
                } else {
                    self.hq_url.is_empty()
                },
                "Use a local HQ URL or a remote HQ port"
            );
            if !self.hq_url.is_empty() {
                ensure!(
                    self.hq_url
                        .strip_prefix("http://127.0.0.1:")
                        .and_then(|port| port.parse::<u16>().ok())
                        .is_some_and(|p| p > 0),
                    "Use http://127.0.0.1 followed by the HQ port"
                );
            }
            ensure!(
                !self.has_hq() && self.token_file.is_empty()
                    || self.has_hq() && Path::new(&self.token_file).is_absolute(),
                "Enter an absolute HQ token file path, or leave both HQ fields blank"
            );
        }
        Ok(())
    }
}

#[cfg(not(target_os = "android"))]
fn path(s: &State) -> Result<PathBuf> {
    let mut root = crate::legacy::config_root().context("No Collie configuration directory")?;
    if let Some(name) = &s.profile {
        root = root.join("profiles").join(name);
    }
    Ok(root.join("servers.json"))
}

#[cfg(target_os = "android")]
fn credential() -> Result<crate::android_credentials::Credential<'static>> {
    Ok(crate::android_credentials::Credential::new(
        crate::android_ssh::private_directory().context("Private storage unavailable")?,
        "rex-servers.json",
    ))
}

fn load(_s: &State) -> Result<Registry> {
    #[cfg(target_os = "android")]
    let saved = credential()?
        .load(|data| Ok(serde_json::from_slice::<Registry>(data)?))?
        .unwrap_or_default();
    #[cfg(not(target_os = "android"))]
    let saved = match std::fs::read(path(_s)?) {
        Ok(data) => serde_json::from_slice::<Registry>(&data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Registry::default(),
        Err(e) => return Err(e.into()),
    };
    for (i, server) in saved.servers.iter().enumerate() {
        ensure!(
            !server.id.is_empty()
                && server
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && !saved.servers[..i].iter().any(|prev| prev.id == server.id),
            "Invalid or duplicate server identity"
        );
        server.config.validate()?;
    }
    ensure!(
        saved.primary.is_empty() || saved.servers.iter().any(|e| e.id == saved.primary),
        "Primary server missing"
    );
    Ok(saved)
}

fn commit(s: &mut State, next: Registry) -> Result<()> {
    if !s.demo {
        ensure!(
            s.servers.load_error.is_none(),
            "Cannot overwrite unreadable server settings"
        );
        let bytes = serde_json::to_vec_pretty(&next)?;
        #[cfg(target_os = "android")]
        credential()?.save(&bytes)?;
        #[cfg(not(target_os = "android"))]
        {
            use std::io::Write;
            let path = path(s)?;
            let parent = path.parent().context("Missing settings folder")?;
            std::fs::create_dir_all(parent)?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
        }
    }
    s.servers.saved = next;
    Ok(())
}

pub(crate) fn is_enabled(s: &State, id: &str) -> bool {
    if id.is_empty() {
        !s.servers.saved.disconnected
    } else {
        s.servers
            .saved
            .servers
            .iter()
            .any(|item| item.id == id && item.enabled)
    }
}

pub(crate) fn multiple(s: &State) -> bool {
    !s.servers.saved.servers.is_empty()
}

pub(crate) fn name<'a>(s: &'a State, id: &str) -> Option<&'a str> {
    if id.is_empty() {
        let n = &s.servers.saved.name;
        Some(if n.is_empty() {
            if s.servers.home.name.is_empty() {
                "Local"
            } else {
                &s.servers.home.name
            }
        } else {
            n
        })
    } else {
        s.servers
            .saved
            .servers
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.config.name.as_str())
    }
}

pub(crate) fn label<'a>(s: &'a State, target: &Target) -> Option<&'a str> {
    if !multiple(s) {
        return None;
    }
    name(s, server_id::server_of(&target.session))
}

/// Keep display names out of the shared archive index. A rename should
/// affect the next search without reloading any task data.
pub(crate) fn search_names(s: &State) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    if multiple(s) {
        if let Some(home) = name(s, "") {
            names.insert(String::new(), home.to_lowercase());
        }
        for server in &s.servers.saved.servers {
            names.insert(server.id.clone(), server.config.name.to_lowercase());
        }
    }
    names
}

pub(crate) fn counts(s: &State) -> Option<(usize, usize)> {
    if !multiple(s) {
        return None;
    }
    let connected = if s.demo {
        list(s).iter().filter(|e| e.connected).count()
    } else {
        s.worker.as_ref().map_or(0, |w| {
            w.server_statuses()
                .iter()
                .filter(|e| matches!(e.connection, Connection::Online(_)))
                .count()
        })
    };
    Some((connected, 1 + s.servers.saved.servers.len()))
}

pub(crate) fn config(s: &State, id: &str) -> Result<Config> {
    let mut cfg = saved_config(s, id)?;
    cfg.name = name(s, id).unwrap_or_default().to_owned();
    cfg.hq_token.clear();
    Ok(cfg)
}

pub(crate) fn public_key(s: &State) -> Option<String> {
    #[cfg(target_os = "android")]
    return s.android.identity.as_ref()?.public_key().ok();
    #[cfg(not(target_os = "android"))]
    {
        s.demo.then(|| "ssh-ed25519 TEST collie-android".to_owned())
    }
}

pub(crate) fn list(s: &State) -> Vec<Server> {
    let mgr = &s.servers;
    let statuses = s
        .worker
        .as_ref()
        .map(Worker::server_statuses)
        .unwrap_or_default();
    std::iter::once(("", &mgr.home))
        .chain(
            mgr.saved
                .servers
                .iter()
                .map(|item| (item.id.as_str(), &item.config)),
        )
        .map(|(id, config)| {
            let enabled = is_enabled(s, id);
            let member = statuses.iter().find(|e| e.id == id);
            let connected = enabled
                && ((s.demo
                    && (id != active(s)
                        || matches!(s.snapshot.connection, Connection::Online(_))))
                    || member.is_some_and(|m| matches!(m.connection, Connection::Online(_))));
            let hq = config.has_hq() || (id.is_empty() && mgr.home_hq.is_some());
            let error = if !enabled {
                None
            } else {
                mgr.live
                    .get(id)
                    .and_then(|l| l.error.clone())
                    .or_else(|| {
                        if id.is_empty() {
                            mgr.load_error.clone().or_else(|| s.ssh_error.clone())
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        member.and_then(|m| match &m.connection {
                            Connection::Offline(msg) => Some(msg.clone()),
                            _ => m.catalog_error.clone(),
                        })
                    })
                    .or_else(|| {
                        s.hq_worker
                            .as_ref()
                            .and_then(|h| h.error_for(id).or_else(|| h.archive_error_for(id)))
                    })
                    .or_else(|| {
                        if !multiple(s) {
                            s.hq_error.clone().or_else(|| s.archive_error.clone())
                        } else {
                            None
                        }
                    })
            };
            Server {
                id: id.into(),
                name: name(s, id).unwrap_or_default().into(),
                address: config.address(),
                connected,
                enabled,
                primary: id == mgr.saved.primary,
                hq,
                error,
            }
        })
        .collect()
}

pub(crate) fn init(s: &mut State, wake: Waker, home: Config) {
    let mut mgr = Manager {
        home,
        wake: Some(wake),
        ..Default::default()
    };
    match load(s) {
        Ok(saved) => mgr.saved = saved,
        Err(err) => {
            let message = format!("Couldn't read saved servers: {err}");
            s.notice = message.clone();
            mgr.load_error = Some(message);
        }
    }
    s.servers = mgr;
}

#[cfg(not(target_os = "android"))]
pub(crate) fn setup_desktop(s: &mut State, wake: Waker) {
    let socket = crate::legacy::var("COLLIE_SOCKET");
    let bundle = s.bundle.as_ref().filter(|_| socket.is_none());
    let (host, remote) = bundle
        .and_then(bundle::Bundle::ssh_destination)
        .unwrap_or_default();
    let home = Config {
        name: if host.is_empty() {
            "Local".into()
        } else {
            host.into()
        },
        host: host.into(),
        socket: socket
            .or_else(|| bundle?.socket.clone())
            .unwrap_or_else(|| remote.into()),
        hq_url: crate::legacy::var("COLLIE_HQ_URL").unwrap_or_default(),
        hq_port: bundle
            .and_then(bundle::Bundle::hq_port)
            .map(|p| p.to_string())
            .unwrap_or_default(),
        ..Default::default()
    };
    init(s, wake.clone(), home);
    let selected = s
        .command
        .last_target()
        .filter(|t| is_enabled(s, server_id::server_of(&t.session)));
    s.worker = Some(Worker::empty(move || wake(), selected));
    join_saved(s);
}

pub(crate) fn join_saved(s: &mut State) {
    s.servers.joining = true;
    if is_enabled(s, "") {
        connect(s, "");
    }
    for item in s.servers.saved.servers.clone() {
        if item.enabled {
            connect(s, &item.id);
        }
    }
    s.servers.joining = false;
    rebuild(s);
}

fn connect(s: &mut State, id: &str) {
    if s.demo {
        return;
    }
    if let Err(err) = attach(s, id) {
        s.servers.live.entry(id.into()).or_default().error = Some(format!("{err:#}"));
    }
}

#[cfg(not(target_os = "android"))]
fn local_reader(s: &State, cfg: &Config) -> Result<Option<hq::Worker>> {
    if cfg.hq_url.is_empty() {
        return Ok(None);
    }
    let wake = s.servers.wake.clone().context("Client is starting")?;
    hq::Worker::start(&cfg.hq_url, Path::new(&cfg.token_file), move || wake()).map(Some)
}

fn saved_config(s: &State, id: &str) -> Result<Config> {
    Ok(if id.is_empty() {
        s.servers.home.clone()
    } else {
        s.servers
            .saved
            .servers
            .iter()
            .find(|e| e.id == id)
            .context("Unknown Rex server")?
            .config
            .clone()
    })
}

fn attach(s: &mut State, id: &str) -> Result<()> {
    let cfg = saved_config(s, id)?;
    #[cfg(target_os = "android")]
    {
        let hq = crate::android_connection::attach(s, id, &cfg)?;
        if id.is_empty() {
            s.servers.home_hq = hq;
        } else {
            s.servers.live.entry(id.into()).or_default().hq = hq;
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let wake = s.servers.wake.clone().context("Client is starting")?;
        if id.is_empty() {
            crate::setup_desktop_connection(s, wake);
            return Ok(());
        }
        let mut live = Live::default();
        let socket = if cfg.host.is_empty() {
            cfg.socket.clone()
        } else {
            let tunnel = bundle::Tunnel::new(
                bundle::Bundle::additional(s.bundle.as_ref(), &cfg),
                wake.clone(),
                true,
            )?
            .context("Missing SSH configuration")?;
            let socket = tunnel.socket().context("Missing SSH socket")?.to_owned();
            live.tunnel = Some(tunnel);
            socket
        };
        s.worker
            .as_ref()
            .context("Rex unavailable")?
            .add_unix(id, socket, None)?;
        s.servers.live.insert(id.into(), live);
        let reader = local_reader(s, &cfg)?;
        s.servers.live.get_mut(id).unwrap().hq = reader;
    }
    Ok(())
}

pub(crate) fn home_hq_error(s: &mut State, error: String) {
    // Keep the setup failure attached to this server across group rebuilds.
    s.servers.live.entry(String::new()).or_default().error = Some(error.clone());
    s.hq_error = Some(error);
}

pub(crate) fn home_hq(s: &mut State, worker: Option<hq::Worker>, wake: Waker) {
    if let Some(live) = s.servers.live.get_mut("") {
        live.error = None;
    }
    s.servers.wake = Some(wake);
    s.servers.home_hq = worker;
    if !s.servers.joining {
        rebuild(s);
    }
}

fn rebuild(s: &mut State) {
    let Some(wake) = s.servers.wake.clone() else {
        return;
    };
    let mgr = &s.servers;
    let mut members = Vec::new();
    if let Some(home) = &mgr.home_hq {
        members.push((String::new(), home.clone()));
    }
    for (id, live) in &mgr.live {
        if let Some(hq) = &live.hq {
            members.push((id.clone(), hq.clone()));
        }
    }
    let group = if members.is_empty() {
        Ok(None)
    } else {
        hq::Worker::combine(members, &mgr.saved.primary).map(Some)
    };
    let next = group.as_ref().ok().and_then(Option::as_ref);
    let preserve_primary = s
        .hq_worker
        .as_ref()
        .zip(next)
        .is_some_and(|(old, new)| old.same_primary(new));
    let primary_changed = s.hq_worker.as_ref().is_some_and(|old| {
        old.primary_server() != mgr.saved.primary
            || (old.has_server(old.primary_server()) && !preserve_primary)
    });
    let setup_error = if next.is_none() && mgr.home.has_hq() {
        mgr.live.get("").and_then(|live| live.error.clone())
    } else {
        None
    };
    if primary_changed {
        s.reset_review_connection();
        s.today = Default::default();
        s.epic = Default::default();
        s.reset_review_routes();
    }
    s.hq_error = setup_error;
    s.servers.reader = None;
    s.command.stop_hq_readers();
    if !preserve_primary {
        s.review.replace_reader(None);
        s.today.replace_worker(None);
        s.epic.replace_reader(None);
    }
    s.attention_loaded = false;
    s.attention = Default::default();
    s.archive_loaded = None;
    s.archive = Default::default();
    s.archive_error = None;
    s.last_hq_read = None;
    if preserve_primary && let Ok(Some(worker)) = &group {
        // A secondary reconnect must not close the primary's editor or replace
        // its in-flight approval. Update local patch destinations in place.
        s.review.refresh_members(worker);
        s.hq_worker = Some(worker.clone());
        sync_readers(s);
    } else {
        s.hq_worker = None;
        crate::install_hq(s, group, wake);
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.servers.live.values().any(|l| l.tunnel.is_some()) {
        return false;
    }
    let Some(worker) = &s.worker else {
        return false;
    };
    let statuses = worker.server_statuses();
    let mut changed = false;
    let mut refresh = false;
    for (id, live) in &mut s.servers.live {
        let Some(tunnel) = &mut live.tunnel else {
            continue;
        };
        let online = statuses
            .iter()
            .any(|m| m.id == *id && matches!(m.connection, Connection::Online(_)));
        let Some(update) = tunnel.poll(online, tx) else {
            continue;
        };
        changed = true;
        refresh |= live.hq.take().is_some();
        match update {
            bundle::Update::Ready(hq) => {
                live.error = None;
                tunnel.retry_now();
                if !online {
                    let _ = worker.reconnect_server(id);
                }
                if let Some((origin, token)) = hq {
                    let wake = tunnel.wake.clone();
                    match hq::Worker::start(&origin, &token, move || wake()) {
                        Ok(worker) => {
                            live.hq = Some(worker);
                            refresh = true;
                        }
                        Err(err) => live.error = Some(err.to_string()),
                    }
                }
            }
            bundle::Update::Unavailable(message) => live.error = Some(message),
        }
    }
    if refresh {
        rebuild(s);
    }
    changed
}

fn detach(s: &mut State, id: &str) {
    if s.demo {
        return;
    }
    if let Some(worker) = &s.worker {
        if worker.active_server() == id {
            s.focused_input = None;
            s.selecting = None;
            s.terminal_resize = None;
            s.offline_screen = None;
            s.snapshot = Default::default();
        }
        let _ = worker.remove_server(id);
    }
    #[cfg(target_os = "android")]
    crate::android_connection::detach(s, id);
    if id.is_empty() {
        s.servers.home_hq = None;
        s.bundle_tunnel = None;
        s.ssh_error = None;
    }
    s.servers.live.remove(id);
}

pub(crate) fn set_enabled(s: &mut State, id: &str, enabled: bool) -> Result<()> {
    let mut next = s.servers.saved.clone();
    if id.is_empty() {
        next.disconnected = !enabled;
    } else {
        next.servers
            .iter_mut()
            .find(|e| e.id == id)
            .context("Server removed")?
            .enabled = enabled;
    }
    if enabled == is_enabled(s, id) {
        return Ok(());
    }
    commit(s, next)?;
    if enabled {
        s.servers.joining = true;
        connect(s, id);
        s.servers.joining = false;
    } else {
        detach(s, id);
    }
    rebuild(s);
    Ok(())
}

pub(crate) fn activate(s: &mut State, id: &str) -> Result<()> {
    ensure!(is_enabled(s, id), "Connect to the server first");
    if !s.demo {
        s.worker
            .as_ref()
            .context("Rex unavailable")?
            .focus_server(id)?;
    }
    Ok(())
}

pub(crate) fn make_primary(s: &mut State, id: &str) -> Result<()> {
    ensure!(
        list(s).iter().any(|e| e.id == id && e.hq),
        "Configure HQ on this server first"
    );
    let mut next = s.servers.saved.clone();
    next.primary = id.into();
    commit(s, next)?;
    rebuild(s);
    Ok(())
}

pub(crate) fn remove(s: &mut State, id: &str) -> Result<()> {
    ensure!(!id.is_empty(), "The original server cannot be removed");
    let mut next = s.servers.saved.clone();
    next.servers.retain(|e| e.id != id);
    if next.primary == id {
        next.primary.clear();
    }
    commit(s, next)?;
    detach(s, id);
    rebuild(s);
    Ok(())
}

// The usual home display name can fall back to the SSH address. Keep
// addresses out of Android notifications even before the first rename.
#[cfg(target_os = "android")]
pub(crate) fn alert_label<'a>(s: &'a State, id: &str) -> &'a str {
    if !multiple(s) {
        ""
    } else if id.is_empty() && s.servers.saved.name.is_empty() {
        "Home"
    } else {
        name(s, id).unwrap_or_default()
    }
}

fn commit_rename(s: &mut State, next: Registry) -> Result<()> {
    commit(s, next)?;
    #[cfg(target_os = "android")]
    crate::android_connection::sync_alerts(s);
    Ok(())
}

pub(crate) fn save(s: &mut State, id: Option<&str>, mut cfg: Config) -> Result<()> {
    cfg.name = cfg.name.trim().into();
    ensure!(
        !cfg.name.is_empty()
            && cfg.name.chars().count() <= 32
            && !cfg.name.chars().any(char::is_control),
        "Use a name of 1 to 32 characters"
    );
    ensure!(
        !list(s)
            .iter()
            .any(|e| Some(e.id.as_str()) != id && e.name.eq_ignore_ascii_case(&cfg.name)),
        "Choose a different server name"
    );
    let mut next = s.servers.saved.clone();
    if id == Some("") {
        next.name = cfg.name;
        return commit_rename(s, next);
    }
    ensure!(
        !s.servers.home.same_endpoint(&cfg)
            && !next
                .servers
                .iter()
                .any(|e| Some(e.id.as_str()) != id && e.config.same_endpoint(&cfg)),
        "This Rex server is already saved"
    );
    let key;
    let enabled;
    if let Some(id) = id {
        let old = next
            .servers
            .iter_mut()
            .find(|e| e.id == id)
            .context("Server removed")?;
        ensure!(
            old.config.same_endpoint(&cfg) && old.config.fingerprint == cfg.fingerprint,
            "Add a new server to change the Rex endpoint or host key"
        );
        if cfg.hq_token.is_empty() && !cfg.hq_port.is_empty() && cfg.hq_port == old.config.hq_port {
            cfg.hq_token = old.config.hq_token.clone();
        }
        cfg.validate()?;
        old.config.name = cfg.name.clone();
        if old.config == cfg {
            return commit_rename(s, next);
        }
        // Local HQ has its own reader. Check the replacement token file
        // before saving, and keep Rex and its selection alive throughout.
        #[cfg(not(target_os = "android"))]
        if old.enabled
            && cfg.host.is_empty()
            && s.worker
                .as_ref()
                .and_then(|w| w.server_status(id))
                .is_some()
        {
            let reader = local_reader(s, &cfg)?;
            old.config = cfg;
            commit(s, next)?;
            let live = s.servers.live.entry(id.into()).or_default();
            live.hq = reader;
            live.error = None;
            rebuild(s);
            return Ok(());
        }
        old.config = cfg;
        enabled = old.enabled;
        key = id.to_owned();
    } else {
        cfg.validate()?;
        key = uuid::Uuid::new_v4().simple().to_string();
        enabled = true;
        next.servers.push(Saved {
            id: key.clone(),
            config: cfg,
            enabled,
        });
    }
    commit(s, next)?;
    if enabled {
        if id.is_some() {
            detach(s, &key);
        }
        connect(s, &key);
        rebuild(s);
    }
    Ok(())
}

#[cfg(feature = "desktop")]
pub(crate) fn demo(s: &mut State) {
    s.servers.home = Config {
        name: "VM".into(),
        host: "vm".into(),
        hq_port: "7800".into(),
        ..Default::default()
    };
    s.servers.saved.servers = vec![Saved {
        id: "mac".into(),
        enabled: true,
        config: Config {
            name: "Mac".into(),
            host: "mac".into(),
            socket: "/tmp/rex.sock".into(),
            token_file: "/tmp/demo.token".into(),
            hq_port: "7800".into(),
            ..Default::default()
        },
    }];
}

pub(crate) fn active(s: &State) -> String {
    s.worker
        .as_ref()
        .map(Worker::active_server)
        .unwrap_or_else(|| {
            s.snapshot
                .selected
                .as_ref()
                .map_or("", |t| server_id::server_of(&t.session))
                .into()
        })
}

pub(crate) fn primary(s: &State) -> &str {
    &s.servers.saved.primary
}

pub(crate) fn sync_readers(s: &mut State) {
    let server = if s.launch.open {
        s.launch.server.clone()
    } else {
        active(s)
    };
    if s.servers.reader.as_ref() == Some(&server) {
        return;
    }
    let Some(wake) = s.servers.wake.clone() else {
        return;
    };
    s.servers.reader = Some(server.clone());
    let clock_waker = wake.clone();
    s.wait_clock.set_reader(
        s.hq_worker
            .as_ref()
            .and_then(|h| h.wait_clock_for(&server, move || clock_waker()).ok()),
    );
    s.command
        .start_hq_readers(s.hq_worker.as_ref(), &server, wake);
}

pub(crate) fn reconnect(s: &mut State, id: &str) -> Result<()> {
    if !is_enabled(s, id) {
        return set_enabled(s, id, true);
    }
    restart(s, id, Restart::Reconnect)
}

pub(crate) fn retry(s: &mut State, id: &str) -> Result<()> {
    if !is_enabled(s, id) {
        return Ok(());
    }
    restart(s, id, Restart::Retry)
}

// HQ can fail independently after the Rex terminal is already live.
fn restore_hq(s: &mut State, id: &str) -> Result<()> {
    #[cfg(not(target_os = "android"))]
    if let Some(hq) = &s.hq_worker
        && hq.error_for(id).is_some()
    {
        let wake = s.servers.wake.clone().context("Client is starting")?;
        if let Some(reader) = hq.reopen_if_changed(id, move || wake())? {
            return install_reader(s, id, reader);
        }
    }
    if let Some(hq) = &s.hq_worker
        && (hq.error_for(id).is_some() || hq.archive_error_for(id).is_some())
    {
        hq.retry_attention(id);
    }
    let Some(live) = s.servers.live.get(id) else {
        return Ok(());
    };
    if live.error.is_none() || live.hq.is_some() || (id.is_empty() && s.servers.home_hq.is_some()) {
        return Ok(());
    }
    let config = saved_config(s, id)?;
    #[cfg(target_os = "android")]
    let reader = crate::android_connection::restore_hq(s, id, &config)?;
    #[cfg(not(target_os = "android"))]
    let reader = {
        let wake = s.servers.wake.clone().context("Client is starting")?;
        let tunnel = if id.is_empty() {
            s.bundle_tunnel.as_ref()
        } else {
            live.tunnel.as_ref()
        };
        if let Some((url, path)) = tunnel.and_then(bundle::Tunnel::hq_endpoint) {
            Some(hq::Worker::start(url, path, move || wake())?)
        } else if config.hq_url.is_empty() {
            None
        } else if id.is_empty() {
            hq::Worker::from_environment(move || wake())?
        } else {
            local_reader(s, &config)?
        }
    };
    if let Some(reader) = reader {
        install_reader(s, id, reader)?;
    }
    Ok(())
}

fn install_reader(s: &mut State, id: &str, reader: hq::Worker) -> Result<()> {
    let live = s.servers.live.entry(id.into()).or_default();
    live.error = None;
    if id.is_empty() {
        s.servers.home_hq = Some(reader);
    } else {
        live.hq = Some(reader);
    }
    rebuild(s);
    Ok(())
}

enum Restart {
    Retry,
    Reconnect,
}

fn restart(s: &mut State, id: &str, action: Restart) -> Result<()> {
    if s.demo {
        return Ok(());
    }
    if id.is_empty() {
        if let Some(t) = &mut s.bundle_tunnel {
            t.retry_now();
        }
    } else if let Some(t) = s.servers.live.get_mut(id).and_then(|l| l.tunnel.as_mut()) {
        t.retry_now();
    }
    let attached = s
        .worker
        .as_ref()
        .and_then(|worker| worker.server_status(id))
        .is_some();
    if !attached
        && s.servers
            .live
            .get(id)
            .is_some_and(|l| l.error.is_some() && l.tunnel.is_none())
    {
        detach(s, id);
        connect(s, id);
        rebuild(s);
        return Ok(());
    }
    let worker = s.worker.as_ref().context("Rex unavailable")?;
    if attached {
        if matches!(action, Restart::Reconnect) {
            worker.reconnect_server(id)?;
        } else {
            worker.retry_server(id)?;
        }
        restore_hq(s, id)?;
    }
    Ok(())
}

/// Workspace bookmarks carry a precise owner, while portable URLs can
/// match any enabled host. Never resolve an ambiguous link by read order.
pub(crate) fn ready(s: &State, id: &str) -> bool {
    s.hq_worker
        .as_ref()
        .is_some_and(|h| h.attention_ready_for(id))
        && s.worker
            .as_ref()
            .and_then(|w| w.server_status(id))
            .is_some_and(|m| {
                m.catalog_loaded
                    && m.catalog_error.is_none()
                    && matches!(m.connection, Connection::Online(_))
            })
}

#[cfg(any(collie_webview, feature = "desktop"))]
pub(crate) fn portable_links_ready(s: &State) -> bool {
    list(s)
        .iter()
        .filter(|m| m.enabled && m.hq)
        .all(|m| ready(s, &m.id))
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn desktop_settings_never_serialize_a_token() {
        let cfg = Config {
            hq_token: "a".repeat(64),
            socket: "/tmp/rex.sock".into(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("hq_token") && !json.contains(&cfg.hq_token));
    }

    #[test]
    fn extra_server_validates_transport_and_loopback_hq() {
        let mut cfg = Config {
            socket: "/tmp/rex.sock".into(),
            ..Default::default()
        };
        cfg.validate().unwrap();
        cfg.token_file = "/tmp/hq.token".into();
        for url in [
            "http://example.net:80",
            "http://127.0.0.1:0",
            "http://127.0.0.1:123@host",
            "",
        ] {
            cfg.hq_url = url.into();
            assert!(cfg.validate().is_err());
        }
        cfg.hq_url = "http://127.0.0.1:7100".into();
        cfg.validate().unwrap();
        cfg.host = "office".into();
        assert!(cfg.validate().is_err());
        cfg.hq_url.clear();
        cfg.hq_port = "7100".into();
        cfg.validate().unwrap();
        cfg.host = "-oOption".into();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn migration_keeps_original_enabled_and_deliberate_disconnects_persist() {
        let mut s = crate::init();
        s.demo = true;
        assert!(!multiple(&s) && is_enabled(&s, ""));
        set_enabled(&mut s, "", false).unwrap();
        let cfg = Config {
            name: "Office".into(),
            socket: "/tmp/office.sock".into(),
            ..Default::default()
        };
        save(&mut s, None, cfg.clone()).unwrap();
        let id = s.servers.saved.servers[0].id.clone();
        let renamed = Config {
            name: "Studio".into(),
            ..cfg
        };
        save(&mut s, Some(&id), renamed.clone()).unwrap();
        let replacement = Config {
            socket: "/tmp/unknown.sock".into(),
            ..renamed
        };
        assert!(save(&mut s, Some(&id), replacement).is_err());
        let data = serde_json::to_vec(&s.servers.saved).unwrap();
        s.servers.saved = serde_json::from_slice(&data).unwrap();
        assert_eq!(name(&s, &id), Some("Studio"));
        assert!(!is_enabled(&s, "") && is_enabled(&s, &id));
        assert!(remove(&mut s, "").is_err());
    }
}
