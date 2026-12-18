//! SSH transport for Collie on Android. NetBird supplies network routing.
pub(crate) mod traffic;
use crate::protocol::Endpoint;
use anyhow::{Context, Result, bail, ensure};
use russh::{
    Preferred, client,
    keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{borrow::Cow, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use traffic::Counter;

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "android-client",
    derive(serde::Deserialize, serde::Serialize)
)]
pub(crate) struct SshProfile {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub socket: String,
    pub fingerprint: String,
}

#[derive(Clone)]
pub(crate) struct Identity(Arc<PrivateKey>);

impl Identity {
    pub fn generate() -> Result<Self> {
        #[cfg(target_os = "android")]
        let key = load_android_key()?;
        #[cfg(not(target_os = "android"))]
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        Ok(Self(Arc::new(key)))
    }

    pub fn public_key(&self) -> Result<String> {
        Ok(format!(
            "{} collie-android",
            self.0.public_key().to_openssh()?
        ))
    }
}

#[cfg(target_os = "android")]
static PRIVATE_DIRECTORY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
pub(crate) fn private_directory() -> Option<&'static std::path::Path> {
    PRIVATE_DIRECTORY.get().map(std::path::PathBuf::as_path)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setPrivateDirectory(
    mut env: jni::JNIEnv<'_>,
    activity: jni::objects::JObject<'_>,
    path: jni::objects::JString<'_>,
) {
    if let Ok(path) = env.get_string(&path) {
        let directory: String = path.into();
        let _ = PRIVATE_DIRECTORY.set(directory.into());
    }
    #[cfg(collie_webview)]
    let _ = crate::android_host::install(&mut env, &activity);
    #[cfg(not(collie_webview))]
    let _ = activity;
}

#[cfg(target_os = "android")]
fn load_android_key() -> Result<PrivateKey> {
    let directory = private_directory().context("Missing Android private storage")?;
    let file = crate::android_credentials::Credential::new(directory, "rex-ssh-key");
    let decode = |bytes: &[u8]| {
        Ok(russh::keys::decode_secret_key(
            std::str::from_utf8(bytes)?,
            None,
        )?)
    };
    if let Some(key) = file.load(decode)? {
        return Ok(key);
    }
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let encoded = key.to_openssh(russh::keys::ssh_key::LineEnding::LF)?;
    if file.create(encoded.as_bytes())? {
        Ok(key)
    } else {
        file.load(decode)?
            .context("The phone's SSH key disappeared")
    }
}

struct HostKey(String);

impl client::Handler for HostKey {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        ensure!(
            key.certificate().is_none()
                && key.public_key().fingerprint(HashAlg::Sha256).to_string() == self.0,
            "SSH server fingerprint differs from the configured fingerprint"
        );
        Ok(true)
    }
}

#[derive(Clone)]
pub(crate) struct SshConnection {
    handle: Arc<client::Handle<HostKey>>,
    socket: String,
}

impl SshConnection {
    pub(crate) async fn preview(
        &self,
        port: u16,
        peer: std::net::SocketAddr,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        let channel = tokio::time::timeout(
            Duration::from_secs(6),
            self.handle.channel_open_direct_tcpip(
                "127.0.0.1",
                u32::from(port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            ),
        )
        .await??;
        Ok(channel.into_stream())
    }

    pub async fn open(&self) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        let channel = self
            .handle
            .channel_open_direct_streamlocal(self.socket.clone())
            .await
            .context("Open Rex Unix socket through SSH")?;
        Ok(channel.into_stream())
    }
}

pub(crate) async fn connect(profile: &SshProfile, identity: &Identity) -> Result<Endpoint> {
    authenticated(profile, identity, &traffic::REX)
        .await
        .map(Endpoint::Ssh)
}

async fn authenticated(
    profile: &SshProfile,
    identity: &Identity,
    bytes: &'static Counter,
) -> Result<SshConnection> {
    let host = profile.host.trim();
    let user = profile.user.trim();
    let socket = profile.socket.trim();
    let fingerprint = profile.fingerprint.trim();
    ensure!(
        !host.is_empty() && profile.port != 0,
        "Enter the NetBird address and SSH port"
    );
    ensure!(!user.is_empty(), "Enter the SSH user");
    ensure!(
        socket.starts_with('/'),
        "Enter the absolute Rex Unix socket path"
    );
    let sha256 = fingerprint
        .parse::<russh::keys::ssh_key::Fingerprint>()
        .context("Enter the server's Ed25519 SHA256 fingerprint")?;
    ensure!(
        sha256.algorithm() == HashAlg::Sha256,
        "Use a SHA256 host fingerprint"
    );

    let config = Arc::new(client::Config {
        preferred: Preferred {
            key: Cow::Borrowed(&[Algorithm::Ed25519]),
            // russh calls delayed zlib@openssh.com ZLIB_LEGACY. Do not
            // negotiate classic zlib, which starts before authentication.
            compression: Cow::Borrowed(&[
                russh::compression::ZLIB_LEGACY,
                russh::compression::NONE,
            ]),
            ..Preferred::default()
        },
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 2,
        nodelay: true,
        ..client::Config::default()
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        let socket_stream = tokio::net::TcpStream::connect((host, profile.port))
            .await
            .context("Connect to the SSH server over NetBird")?;
        // Match russh's TCP setup before handing it the measured stream.
        let _ = socket_stream.set_nodelay(config.nodelay);
        let mut handle = client::connect_stream(
            config,
            traffic::Measured(socket_stream, bytes),
            HostKey(sha256.to_string()),
        )
        .await
        .context("Connect to the SSH server over NetBird")?;
        let reply = handle
            .authenticate_publickey(user, PrivateKeyWithHashAlg::new(identity.0.clone(), None))
            .await
            .context("Authenticate to the SSH server")?;
        if !reply.success() {
            bail!("SSH rejected the Collie key. Add the public key shown in Collie to this SSH account.");
        }
        Ok(SshConnection {
            handle: Arc::new(handle),
            socket: socket.to_owned(),
        })
    })
    .await
    .context("SSH timed out. Check NetBird and the server address.")?
}

// Only an explicit connection check may request the current SSH user's HQ token.
// Neither the command nor its path can be supplied by a setup code.
#[cfg(any(target_os = "android", test))]
async fn read_hq_token(ssh: &SshConnection) -> Result<String> {
    use russh::ChannelMsg;
    let mut channel = ssh.handle.channel_open_session().await?;
    channel
        .exec(true, r#"cat "$HOME/.local/state/collie-hq/token""#)
        .await?;
    channel.eof().await?;
    let mut output = Vec::new();
    let mut success = false;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                ensure!(
                    output.len() + data.len() <= 66,
                    "Unexpected HQ credential response"
                );
                output.extend_from_slice(&data);
            }
            ChannelMsg::ExitStatus { exit_status } => success = exit_status == 0,
            ChannelMsg::Failure | ChannelMsg::ExitSignal { .. } => {
                bail!("SSH refused the HQ credential check")
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    let token = std::str::from_utf8(&output).unwrap_or("").trim_end();
    ensure!(
        success && token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "Missing or invalid HQ credential"
    );
    Ok(token.to_owned())
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn verify_connection(
    profile: &SshProfile,
    identity: &Identity,
    hq: Option<(u16, &str)>,
) -> Result<Option<(HqForward, String)>> {
    let credentials = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let ssh = authenticated(profile, identity, &traffic::REX)
                .await
                .context("Check the SSH connection")?;
            crate::backend::Backend::connect_endpoint(&Endpoint::Ssh(ssh.clone()))
                .await
                .context("Check the Rex socket")?;
            let Some((port, token)) = hq else {
                return Ok::<_, anyhow::Error>(None)
            };
            let token = if token.is_empty() {
                tokio::time::timeout(Duration::from_secs(6), read_hq_token(&ssh))
                    .await
                    .context("HQ credential check timed out")?
                    .context("Couldn’t read HQ over SSH. Run collie-setup.py on the server or enter the HQ token manually.")?
            } else {
                token.to_owned()
            };
            Ok(Some((port, token)))
        })?;
    let Some((port, token)) = credentials else {
        return Ok(None);
    };
    let forward = HqForward::start(profile.clone(), identity.clone(), port)
        .context("Open the Collie HQ forward")?;
    crate::hq::check_forwarded_attention(&forward.origin, &token).context(
        "HQ did not respond with valid credentials. Check the service and port on this server.",
    )?;
    Ok(Some((forward, token)))
}

#[cfg(any(target_os = "android", test))]
pub(crate) struct HqForward {
    pub origin: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

#[cfg(any(target_os = "android", test))]
impl HqForward {
    pub fn start(profile: SshProfile, identity: Identity, port: u16) -> Result<Self> {
        Self::start_with_idle(
            profile,
            identity,
            port,
            Duration::from_secs(45),
            &traffic::HQ,
        )
    }

    #[cfg(target_os = "android")]
    pub fn updates(profile: SshProfile, identity: Identity) -> Result<Self> {
        Self::start_with_idle(
            profile,
            identity,
            18766,
            Duration::from_secs(45),
            &traffic::UPDATES,
        )
    }

    fn start_with_idle(
        profile: SshProfile,
        identity: Identity,
        port: u16,
        idle: Duration,
        bytes: &'static Counter,
    ) -> Result<Self> {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("collie-hq-ssh".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    tokio::select! {
                        _ = stopped => {}
                        _ = forward_hq(listener, profile, identity, port, idle, bytes) => {}
                    }
                });
            })?;
        Ok(Self {
            origin,
            stop: Some(stop),
        })
    }
}

#[cfg(any(target_os = "android", test))]
impl Drop for HqForward {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

#[cfg(any(target_os = "android", test))]
async fn forward_hq(
    listener: tokio::net::TcpListener,
    profile: SshProfile,
    identity: Identity,
    port: u16,
    idle: Duration,
    bytes: &'static Counter,
) {
    let mut channels = tokio::task::JoinSet::new();
    let tunnel = Arc::new(HqTunnel {
        profile,
        identity,
        port,
        bytes,
        connection: Default::default(),
    });
    // The listener must survive to keep the same local URL. Release only
    // the SSH transport once all forwarding tasks (including downloads)
    // have finished. A completely unused listener has no periodic timer.
    let mut armed = false;
    loop {
        tokio::select! {
            _ = channels.join_next(), if !channels.is_empty() => {
                armed = channels.is_empty();
            }
            _ = tokio::time::sleep(idle), if armed && channels.is_empty() => {
                tunnel.connection.lock().await.ssh = None;
                armed = false;
            }
            next = listener.accept(), if channels.len() < 16 => {
                let Ok((mut local, peer)) = next else {
                    break;
                };
                let tunnel = Arc::clone(&tunnel);
                channels.spawn(async move {
                    if let Some(channel) = tunnel.open(peer).await {
                        let _ = tokio::io::copy_bidirectional(&mut local, &mut channel.into_stream()).await;
                    }
                });
            }
        }
    }
}

#[cfg(any(target_os = "android", test))]
struct HqTunnel {
    profile: SshProfile,
    identity: Identity,
    port: u16,
    bytes: &'static Counter,
    connection: tokio::sync::Mutex<HqConnection>,
}

#[cfg(any(target_os = "android", test))]
#[derive(Default)]
struct HqConnection {
    ssh: Option<SshConnection>,
    retry_after: Option<tokio::time::Instant>,
}

#[cfg(any(target_os = "android", test))]
impl HqTunnel {
    async fn connection(&self) -> Option<SshConnection> {
        let mut connection = self.connection.lock().await;
        if let Some(ssh) = &connection.ssh
            && !ssh.handle.is_closed()
        {
            return Some(ssh.clone());
        }
        if connection
            .retry_after
            .is_some_and(|deadline| tokio::time::Instant::now() < deadline)
        {
            return None;
        }
        connection.ssh = authenticated(&self.profile, &self.identity, self.bytes)
            .await
            .ok();
        connection.retry_after = connection
            .ssh
            .is_none()
            .then(|| tokio::time::Instant::now() + Duration::from_secs(1));
        connection.ssh.clone()
    }

    async fn open(&self, peer: std::net::SocketAddr) -> Option<russh::Channel<client::Msg>> {
        // Only retry establishing the channel, before any request bytes are forwarded.
        for _ in 0..2 {
            let ssh = self.connection().await?;
            let open = ssh.handle.channel_open_direct_tcpip(
                "127.0.0.1",
                u32::from(self.port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            );
            match tokio::time::timeout(Duration::from_secs(5), open).await {
                Ok(Ok(channel)) => return Some(channel),
                Ok(Err(russh::Error::ChannelOpenFailure(_))) => return None,
                _ => {
                    let mut connection = self.connection.lock().await;
                    if connection
                        .ssh
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(&current.handle, &ssh.handle))
                    {
                        connection.ssh = None;
                    }
                }
            }
        }
        None
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use russh::server::{self, Server as _};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct HqServer {
        authenticated: Arc<AtomicUsize>,
        first: bool,
        forwarded: usize,
    }

    impl server::Server for HqServer {
        type Handler = Self;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
            Self {
                authenticated: Arc::clone(&self.authenticated),
                first: false,
                forwarded: 0,
            }
        }
    }

    impl server::Handler for HqServer {
        type Error = russh::Error;

        async fn auth_publickey(
            &mut self,
            _: &str,
            _: server::VerifiedPublicKey<'_>,
        ) -> Result<server::Auth, Self::Error> {
            Ok(server::Auth::Accept)
        }

        async fn auth_succeeded(&mut self, _: &mut server::Session) -> Result<(), Self::Error> {
            self.first = self.authenticated.fetch_add(1, Ordering::Relaxed) == 0;
            Ok(())
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: russh::Channel<server::Msg>,
            _: &str,
            _: u32,
            _: &str,
            _: u32,
            reply: server::ChannelOpenHandle,
            _: &mut server::Session,
        ) -> Result<(), Self::Error> {
            self.forwarded += 1;
            if self.first && self.forwarded > 1 {
                // Leave the connection open but stop answering after its first channel.
                std::future::pending::<()>().await;
            }
            reply.accept().await;
            tokio::spawn(async move {
                let (mut reader, mut writer) = tokio::io::split(channel.into_stream());
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
            Ok(())
        }
    }

    #[test]
    fn shutting_down_a_worker_drops_live_ssh_channels_inside_tokio() -> Result<()> {
        use std::{cell::Cell, rc::Rc};

        // A task panic can be swallowed on cancellation. Record the actual
        // context available to russh's channel close even if that happens.
        struct CheckClose(Rc<Cell<Option<bool>>>);
        impl Drop for CheckClose {
            fn drop(&mut self) {
                self.0
                    .set(Some(tokio::runtime::Handle::try_current().is_ok()));
            }
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let closed = Rc::new(Cell::new(None));
        crate::worker::run_local(&runtime, async {
            let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let profile = SshProfile {
                host: "127.0.0.1".into(),
                port: listener.local_addr()?.port(),
                user: "fixture".into(),
                socket: "/unused.sock".into(),
                fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
            };
            let config = Arc::new(server::Config {
                keys: vec![key],
                ..Default::default()
            });
            let mut server = HqServer {
                authenticated: Arc::new(AtomicUsize::new(1)),
                first: false,
                forwarded: 0,
            };
            tokio::spawn(async move { server.run_on_socket(config, &listener).await });
            let ssh = authenticated(&profile, &Identity::generate()?, &traffic::REX).await?;
            let channel = ssh
                .handle
                .channel_open_direct_tcpip("127.0.0.1", 8765, "127.0.0.1", 1234)
                .await?;
            let stream = channel.into_stream();
            let probe = CheckClose(closed.clone());
            let (started, ready) = tokio::sync::oneshot::channel();
            let reader = tokio::task::spawn_local(async move {
                let _stream = stream;
                let _probe = probe;
                let _ = started.send(());
                std::future::pending::<()>().await;
            });
            ready.await?;
            // PreviewReader::drop aborts its task on Activity teardown. No
            // extra poll is guaranteed between this call and worker exit.
            reader.abort();
            Ok::<_, anyhow::Error>(())
        })?;
        assert_eq!(closed.get(), Some(true));
        Ok(())
    }

    // Count encrypted bytes on a real socket, not the length of pre-SSH JSON.
    // The same message is also echoed with a peer that only supports "none".
    async fn traffic(compression: russh::compression::Name) -> Result<(usize, u64)> {
        use tokio::net::{TcpListener, TcpStream};
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream = listener.local_addr()?;
        let relay = TcpListener::bind("127.0.0.1:0").await?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: relay.local_addr()?.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        let config = Arc::new(server::Config {
            keys: vec![key],
            preferred: Preferred {
                compression: Cow::Owned(vec![compression, russh::compression::NONE]),
                ..Preferred::default()
            },
            ..server::Config::default()
        });
        let mut server = HqServer {
            authenticated: Arc::new(AtomicUsize::new(1)),
            first: false,
            forwarded: 0,
        };
        let service = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let bytes = Arc::new(AtomicUsize::new(0));
        let counter = bytes.clone();
        let proxy = tokio::spawn(async move {
            let (mut peer, _) = relay.accept().await?;
            let mut remote = TcpStream::connect(upstream).await?;
            let (mut phone_rx, mut phone_tx) = peer.split();
            let (mut host_rx, mut host_tx) = remote.split();
            tokio::select! {
                result = tokio::io::copy(&mut phone_rx, &mut host_tx) => result.map(|_| ()),
                result = async {
                    let mut buf = [0; 16384];
                    loop {
                        let n = host_rx.read(&mut buf).await?;
                        if n == 0 { return Ok(()); }
                        counter.fetch_add(n, Ordering::Relaxed);
                        phone_tx.write_all(&buf[..n]).await?;
                    }
                } => result,
            }
        });
        // A private meter keeps concurrent integration tests out of the sample.
        static METER: Counter = Counter::new();
        let forward = HqForward::start_with_idle(
            profile,
            Identity::generate()?,
            8765,
            Duration::from_secs(45),
            &METER,
        )?;
        let mut stream = TcpStream::connect(forward.origin.trim_start_matches("http://")).await?;
        let records = (0..100)
            .map(|n| format!(r#"{{"id":{n},"state":"running","name":"Terminal {n}","status":"waiting for input"}}"#))
            .collect::<Vec<_>>().join(",");
        let mut echo = vec![0; records.len() + 4];
        let mut start = 0;
        for i in 0..=10 {
            let message = format!("[{},{}]", i % 2, records);
            stream.write_all(message.as_bytes()).await?;
            stream.read_exact(&mut echo).await?;
            assert_eq!(echo, message.as_bytes());
            if i == 0 {
                bytes.store(0, Ordering::Relaxed);
                start = METER.total();
            }
        }
        let received = bytes.load(Ordering::Relaxed);
        let measured = METER.total() - start;
        proxy.abort();
        service.abort();
        Ok((received, measured))
    }

    #[tokio::test]
    async fn repeated_feed_uses_less_mobile_data_and_round_trips() -> Result<()> {
        let ((plain, sent_received), (compressed, saved)) =
            tokio::time::timeout(Duration::from_secs(10), async {
                let plain = traffic(russh::compression::NONE).await?;
                let compressed = traffic(russh::compression::ZLIB_LEGACY).await?;
                Ok::<_, anyhow::Error>((plain, compressed))
            })
            .await??;
        println!(
            "Encrypted downstream bytes, 10 synthetic snapshots: {plain} plain, {compressed} delayed zlib"
        );
        assert!(compressed < plain / 2);
        assert!(sent_received > plain as u64 && saved > compressed as u64);
        assert!(saved < sent_received / 2);
        println!("Measured SSH bytes both directions: {sent_received} plain, {saved} delayed zlib");
        Ok(())
    }

    #[tokio::test]
    async fn idle_forward_releases_ssh_and_preserves_open_downloads() -> Result<()> {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: listener.local_addr()?.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        // Skip the fixture's deliberately stalled first connection.
        let authenticated = Arc::new(AtomicUsize::new(1));
        let mut server = HqServer {
            authenticated: authenticated.clone(),
            first: false,
            forwarded: 0,
        };
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let task = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let idle = Duration::from_millis(100);
        let forward = HqForward::start_with_idle(
            profile,
            Identity::generate()?,
            18766,
            idle,
            &traffic::UPDATES,
        )?;
        let origin = forward.origin.trim_start_matches("http://");
        tokio::time::timeout(Duration::from_secs(8), async {
            for expected in 2..=3 {
                let mut stream = tokio::net::TcpStream::connect(origin).await?;
                for part in [b"part", b"done"] {
                    stream.write_all(part).await?;
                    let mut response = [0; 4];
                    stream.read_exact(&mut response).await?;
                    assert_eq!(&response, part);
                    if part == b"part" {
                        tokio::time::sleep(idle * 2).await;
                    }
                }
                assert_eq!(authenticated.load(Ordering::Relaxed), expected);
                drop(stream);
                // Only the listener and the test should retain the counter.
                tokio::time::timeout(Duration::from_secs(2), async {
                    while Arc::strong_count(&authenticated) > 2 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .context("idle SSH client stayed connected")?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn hq_reopens_stalled_channels_on_one_replacement_connection() -> Result<()> {
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let fingerprint = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let server_address = listener.local_addr()?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: server_address.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint,
        };
        let authenticated = Arc::new(AtomicUsize::new(0));
        let mut server = HqServer {
            authenticated: Arc::clone(&authenticated),
            first: false,
            forwarded: 0,
        };
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            ..server::Config::default()
        });
        let task = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let forward = HqForward::start(profile, Identity::generate()?, 8765)?;
        let origin = forward.origin.trim_start_matches("http://");
        let exchange = |message: [u8; 4]| async move {
            let mut stream = tokio::net::TcpStream::connect(origin).await?;
            stream.write_all(&message).await?;
            let mut response = [0; 4];
            stream.read_exact(&mut response).await?;
            assert_eq!(message, response);
            Ok::<_, std::io::Error>(())
        };
        let timeout = Duration::from_secs(9);
        tokio::time::timeout(timeout, exchange(*b"warm")).await??;
        // A local readiness probe can read the SSH greeting without authenticating.
        let mut probe = tokio::net::TcpStream::connect(server_address).await?;
        let mut greeting = [0; 4];
        tokio::time::timeout(timeout, probe.read_exact(&mut greeting)).await??;
        assert_eq!(&greeting, b"SSH-");
        drop(probe);
        let (first, second) = tokio::time::timeout(timeout, async {
            tokio::join!(exchange(*b"one!"), exchange(*b"two!"))
        })
        .await?;
        first.context("first request after the connection stalled")?;
        second.context("second request after the connection stalled")?;
        assert_eq!(authenticated.load(Ordering::Relaxed), 2);
        drop(forward);
        task.abort();
        Ok(())
    }

    #[test]
    #[ignore = "requires the disposable OpenSSH, Rex and HQ fixture"]
    fn settings_preflight_checks_pin_socket_and_hq_before_accepting_a_profile() -> Result<()> {
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(std::env::var("COLLIE_PHONE_PROFILE")?)?)?;
        let profile: SshProfile = serde_json::from_value(settings.clone())?;
        let encoded = std::fs::read_to_string(std::env::var("COLLIE_SSH_PROOF_KEY")?)?;
        let identity = Identity(Arc::new(russh::keys::decode_secret_key(&encoded, None)?));
        let port = settings["hq"]["port"].as_u64().context("Fixture HQ port")? as u16;
        let token = settings["hq"]["token"]
            .as_str()
            .context("Fixture HQ token")?;

        let mut candidate = profile.clone();
        candidate.fingerprint = std::env::var("COLLIE_SSH_PROOF_WRONG_PIN")?;
        assert!(verify_connection(&candidate, &identity, None).is_err());

        candidate = profile.clone();
        candidate.socket.push_str(".missing");
        let failure = verify_connection(&candidate, &identity, None)
            .err()
            .context("Accepted a missing Rex socket")?;
        assert!(format!("{failure:#}").contains("Check the Rex socket"));

        let failure = verify_connection(&profile, &identity, Some((port, &"0".repeat(64))))
            .err()
            .context("Accepted a rejected HQ token")?;
        // HQ hides protected routes when the bearer token is rejected.
        assert!(
            failure.chain().any(|cause| {
                matches!(
                    cause.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::StatusCode(404))
                )
            }),
            "{failure:#}"
        );

        assert!(verify_connection(&profile, &identity, None)?.is_none());
        let (forward, _) = verify_connection(&profile, &identity, Some((port, token)))?
            .context("Missing checked HQ forward")?;
        crate::hq::check_forwarded_attention(&forward.origin, token)?;
        let (automatic, fetched) = verify_connection(&profile, &identity, Some((port, "")))?
            .context("Missing automatic HQ")?;
        ensure!(fetched == token);
        crate::hq::check_forwarded_attention(&automatic.origin, &fetched)?;
        let path = std::env::var("COLLIE_TEST_HQ_CREDENTIAL")?;
        for bad in ["", "unexpected", &"a".repeat(200), &"b".repeat(64)] {
            std::fs::write(&path, bad)?;
            let error = verify_connection(&profile, &identity, Some((port, "")))
                .err()
                .context("Accepted invalid automatic HQ")?;
            ensure!(bad.is_empty() || !format!("{error:#}").contains(bad));
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "android")))]
pub(crate) async fn preview_fixture(socket: &str) -> Result<Endpoint> {
    let mut profile: SshProfile = serde_json::from_str(&std::env::var("COLLIE_PREVIEW_PROFILE")?)?;
    profile.socket = socket.to_owned();
    let encoded = std::fs::read_to_string(std::env::var("COLLIE_PREVIEW_KEY")?)?;
    let identity = Identity(Arc::new(russh::keys::decode_secret_key(&encoded, None)?));
    connect(&profile, &identity).await
}
