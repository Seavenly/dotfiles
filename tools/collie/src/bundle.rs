use std::{
    ffi::OsStr,
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use collie::{hq, protocol::Control};
use rune::{Tx, Waker};
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct Bundle {
    pub demo: bool,
    pub socket: Option<String>,
    hq: Option<Hq>,
    ssh: Option<Ssh>,
    #[serde(skip)]
    resources: PathBuf,
}

#[derive(Clone, Deserialize)]
struct Hq {
    token: PathBuf,
    client: Option<PathBuf>,
    port: u16,
}

#[derive(Clone, Deserialize)]
struct Ssh {
    host: String,
    socket: String,
    config: Option<PathBuf>,
}

struct Forward {
    hq: Option<(String, PathBuf)>,
    exit: mpsc::Receiver<()>,
    // Closing this pipe ends the helper and cleans up its Rex session.
    _lifetime: ChildStdin,
}

const FIRST_RETRY: Duration = Duration::from_secs(1);

pub enum Update {
    Ready(Option<(String, PathBuf)>),
    Unavailable(String),
}

pub struct Tunnel {
    bundle: Bundle,
    pub wake: Waker,
    forward: Option<Forward>,
    starting: Option<mpsc::Receiver<Result<Forward>>>,
    retry_at: Instant,
    retry_delay: Duration,
    pub generation: u64,
    _private_socket: Option<tempfile::TempDir>,
}

impl Tunnel {
    pub fn new(mut bundle: Bundle, wake: Waker, use_bundle_hq: bool) -> Result<Option<Self>> {
        if !use_bundle_hq {
            bundle.hq = None;
        }
        if bundle.hq.is_none() && bundle.ssh.is_none() {
            return Ok(None);
        }
        let private_socket = bundle.prepare_socket()?;
        Ok(Some(Self {
            bundle,
            wake,
            forward: None,
            starting: None,
            retry_at: Instant::now(),
            retry_delay: FIRST_RETRY,
            generation: 0,
            _private_socket: private_socket,
        }))
    }

    pub fn socket(&self) -> Option<&str> {
        self.bundle.socket.as_deref()
    }

    pub fn direct_ssh(&self) -> bool {
        self.bundle.ssh.is_some()
    }

    pub fn carries_hq(&self) -> bool {
        self.bundle.hq.is_some()
    }

    #[cfg(not(target_os = "android"))]
    pub fn hq_endpoint(&self) -> Option<(&str, &Path)> {
        let (origin, token) = self.forward.as_ref()?.hq.as_ref()?;
        Some((origin, token))
    }

    pub fn retry_now(&mut self) {
        self.retry_at = Instant::now();
        self.retry_delay = FIRST_RETRY;
    }

    pub fn failed(&mut self) {
        self.forward = None;
        self.retry_at = Instant::now() + self.retry_delay;
        self.retry_delay = (self.retry_delay * 2).min(Duration::from_secs(20));
    }

    pub fn poll(&mut self, rex_online: bool, tx: &mut Tx) -> Option<Update> {
        let mut update = None;
        if self
            .forward
            .as_ref()
            .is_some_and(|forward| forward.exit.try_recv().is_ok())
        {
            self.failed();
            update = Some(Update::Unavailable(if self.direct_ssh() {
                "The SSH connection was interrupted. Reconnecting…".into()
            } else {
                "The HQ connection was interrupted. Retrying…".into()
            }));
        }
        if let Some(start) = &self.starting {
            let result = match start.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("The host connection could not start.")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.starting = None;
                update = Some(match result {
                    Ok(forward) => {
                        let ready = Update::Ready(forward.hq.clone());
                        self.forward = Some(forward);
                        self.generation = self.generation.wrapping_add(1);
                        ready
                    }
                    Err(error) => {
                        self.failed();
                        Update::Unavailable(error.to_string())
                    }
                });
            }
        }
        if (self.direct_ssh() || rex_online) && self.forward.is_none() && self.starting.is_none() {
            let now = Instant::now();
            if self.retry_at <= now {
                let (send, receive) = mpsc::sync_channel(1);
                let bundle = self.bundle.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let on_exit = wake.clone();
                    let _ = send.send(bundle.connect(move || on_exit()));
                    wake();
                });
                self.starting = Some(receive);
            } else {
                tx.wake_after(self.retry_at.saturating_duration_since(now));
            }
        }
        update
    }
}

impl Bundle {
    pub fn hq_port(&self) -> Option<u16> {
        self.hq.as_ref().map(|hq| hq.port)
    }

    #[cfg(not(target_os = "android"))]
    pub fn additional(base: Option<&Self>, config: &crate::servers::Config) -> Self {
        Self {
            demo: false,
            socket: None,
            ssh: Some(Ssh {
                host: config.host.clone(),
                socket: config.socket.clone(),
                config: base.and_then(|b| b.ssh.as_ref()?.config.clone()),
            }),
            hq: config.hq_port.parse().ok().map(|port| Hq {
                token: PathBuf::from(&config.token_file),
                client: None,
                port,
            }),
            resources: base.map(|b| b.resources.clone())
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
        }
    }

    fn prepare_socket(&mut self) -> Result<Option<tempfile::TempDir>> {
        if self.ssh.is_none() {
            return Ok(None);
        }
        ensure!(
            self.socket.is_none(),
            "Choose one Rex transport in the Collie app settings."
        );
        let dir = tempfile::Builder::new()
            .prefix("collie-rx.")
            .tempdir_in("/tmp")
            .context("Cannot create a private Rex socket directory")?;
        self.socket = Some(
            dir.path()
                .join("rex.sock")
                .to_str()
                .context("Invalid Rex socket path")?
                .to_owned(),
        );
        Ok(Some(dir))
    }

    pub fn check_connection() -> Result<()> {
        let mut bundle = Self::discover()?
            .context("Run --check-connection with the executable inside a packaged Collie app.")?;
        ensure!(
            !bundle.demo,
            "This is a demo app. Package an app with a Rex connection to check it."
        );
        let private_socket = bundle.prepare_socket()?;
        let ssh = bundle.ssh.is_some();
        let mut forward = if ssh {
            Some(
                bundle
                    .connect(|| {})
                    .context("Could not open the SSH forward")?,
            )
        } else {
            None
        };
        let socket = bundle
            .socket
            .as_deref()
            .context("The Collie app has no Rex socket.")?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let control = runtime
            .block_on(Control::connect(socket))
            .context("Could not connect to Rex")?;
        println!(
            "Rex connected ({}, API {})",
            control.version, control.api_revision
        );
        if bundle.hq.is_none() {
            println!("Terminal only. Package with --hq-token to check HQ and tracked agents.");
        } else {
            if !ssh {
                forward = Some(
                    bundle
                        .connect(|| {})
                        .context("Could not open the HQ forward")?,
                );
            }
            let (origin, token) = forward
                .as_ref()
                .and_then(|forward| forward.hq.as_ref())
                .context("The HQ forward did not provide a connection")?;
            let attention =
                hq::check_attention(origin, token).context("HQ connection check failed")?;
            let live = attention
                .agents
                .iter()
                .filter(|agent| agent.archived_at.is_none() && !agent.background_viewer);
            let claude = live
                .clone()
                .filter(|agent| agent.provider == hq::Provider::Claude)
                .count();
            let codex = live
                .filter(|agent| agent.provider == hq::Provider::Codex)
                .count();
            println!("HQ connected. Tracked conversations: {claude} Claude, {codex} Codex.");
        }
        drop(forward);
        drop(private_socket);
        Ok(())
    }

    pub(crate) fn ssh_config(&self) -> Option<PathBuf> {
        self.ssh.as_ref()?.config.clone()
    }

    pub fn ssh_destination(&self) -> Option<(&str, &str)> {
        self.ssh
            .as_ref()
            .map(|ssh| (ssh.host.as_str(), ssh.socket.as_str()))
    }

    pub fn discover() -> Result<Option<Self>> {
        let executable = std::env::current_exe()?;
        let Some(resources) = resources_for(&executable) else {
            return Ok(None);
        };
        // Bundles packaged as Rune Rex name their settings rune-rex.json.
        let settings = match std::fs::read(resources.join("collie.json"))
            .or_else(|_| std::fs::read(resources.join("rune-rex.json")))
        {
            Ok(settings) => settings,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("Cannot open Collie app settings"),
        };
        let mut bundle: Self =
            serde_json::from_slice(&settings).context("Invalid Collie app settings")?;
        bundle.resources = resources;
        Ok(Some(bundle))
    }

    fn connect(&self, wake: impl FnOnce() + Send + 'static) -> Result<Forward> {
        let socket = self
            .socket
            .as_ref()
            .context("The Collie app has no Rex socket.")?;
        let mut command = if let Some(ssh) = &self.ssh {
            let mut command = Command::new(self.resources.join("scripts/forward-ssh.sh"));
            command
                .env("COLLIE_SSH_HOST", &ssh.host)
                .env("COLLIE_SSH_SOCKET", &ssh.socket)
                .env_remove("COLLIE_SSH_CONFIG")
                .env_remove("COLLIE_LOCAL_HQ_PORT");
            if let Some(config) = &ssh.config {
                command.env("COLLIE_SSH_CONFIG", config);
            }
            if let Some(hq) = &self.hq {
                let port = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
                    .local_addr()?
                    .port();
                command
                    .env("COLLIE_LOCAL_HQ_PORT", port.to_string())
                    .env("COLLIE_HQ_PORT", hq.port.to_string());
            }
            command
        } else {
            let hq = self
                .hq
                .as_ref()
                .context("The Collie app has no HQ configuration.")?;
            let client = hq
                .client
                .as_ref()
                .context("The Collie app has no Rex CLI path.")?;
            let mut command = Command::new(self.resources.join("scripts/run-with-rex.sh"));
            command
                .arg("--forward-only")
                .env("COLLIE_CLIENT", client)
                .env("COLLIE_HQ_TOKEN_FILE", &hq.token)
                .env("COLLIE_HQ_PORT", hq.port.to_string());
            command
        };
        let mut helper = command
            .env("COLLIE_SOCKET", socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Cannot start the host connection helper")?;
        let output = helper
            .stdout
            .take()
            .context("Missing host connection output")?;
        let lifetime = helper
            .stdin
            .take()
            .context("Missing host connection pipe")?;
        let (report, exit) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = helper.wait();
            let _ = report.send(());
            wake();
        });
        let mut origin = String::new();
        BufReader::new(output).read_line(&mut origin)?;
        let origin = origin.trim();
        if let Some(error) = origin.strip_prefix("error: ") {
            anyhow::bail!("{error}");
        }
        ensure!(
            !origin.is_empty(),
            if self.ssh.is_some() {
                "SSH forward unavailable."
            } else {
                "Rex HQ forward unavailable. Connect to the host in Rex before opening Collie."
            }
        );
        Ok(Forward {
            hq: self
                .hq
                .as_ref()
                .map(|hq| (origin.to_owned(), hq.token.clone())),
            exit,
            _lifetime: lifetime,
        })
    }
}

fn resources_for(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension() == Some(OsStr::new("app")))
    .then(|| contents.join("Resources"))
}
