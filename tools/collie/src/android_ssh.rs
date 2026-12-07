//! SSH transport for Collie on Android. NetBird supplies network routing.
use crate::protocol::Endpoint;
use anyhow::{Context, Result, bail, ensure};
use russh::{
    Preferred, client,
    keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{borrow::Cow, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};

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
    authenticated(profile, identity).await.map(Endpoint::Ssh)
}

async fn authenticated(profile: &SshProfile, identity: &Identity) -> Result<SshConnection> {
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
            ..Preferred::default()
        },
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 2,
        nodelay: true,
        ..client::Config::default()
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut handle = client::connect(
            config,
            (host, profile.port),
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

#[cfg(any(target_os = "android", test))]
pub(crate) fn verify_connection(
    profile: &SshProfile,
    identity: &Identity,
    hq: Option<(u16, &str)>,
) -> Result<Option<HqForward>> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let endpoint = connect(profile, identity)
                .await
                .context("Check the SSH connection")?;
            crate::backend::Backend::connect_endpoint(&endpoint)
                .await
                .context("Check the Rex socket")?;
            Ok::<_, anyhow::Error>(())
        })?;

    let Some((port, token)) = hq else {
        return Ok(None);
    };
    let forward = HqForward::start(profile.clone(), identity.clone(), port)
        .context("Open the Collie HQ forward")?;
    crate::hq::check_forwarded_attention(&forward.origin, token)
        .context("Check the Collie HQ port and token")?;
    Ok(Some(forward))
}

#[cfg(any(target_os = "android", test))]
pub(crate) struct HqForward {
    pub origin: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

#[cfg(any(target_os = "android", test))]
impl HqForward {
    pub fn start(profile: SshProfile, identity: Identity, port: u16) -> Result<Self> {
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
                        _ = forward_hq(listener, &profile, &identity, port) => {}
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
    profile: &SshProfile,
    identity: &Identity,
    port: u16,
) {
    let mut channels = tokio::task::JoinSet::new();
    let mut connection: Option<SshConnection> = None;
    loop {
        tokio::select! {
            _ = channels.join_next(), if !channels.is_empty() => {}
            next = listener.accept(), if channels.len() < 16 => {
                let Ok((mut local, peer)) = next else {
                    break;
                };
                if connection.as_ref().is_none_or(|ssh| ssh.handle.is_closed()) {
                    connection = authenticated(profile, identity).await.ok();
                }
                let Some(ssh) = connection.clone() else {
                    continue;
                };
                channels.spawn(async move {
                    let open = ssh.handle.channel_open_direct_tcpip(
                        "127.0.0.1", u32::from(port), peer.ip().to_string(), u32::from(peer.port()),
                    );
                    if let Ok(Ok(channel)) = tokio::time::timeout(Duration::from_secs(5), open).await {
                        let _ = tokio::io::copy_bidirectional(&mut local, &mut channel.into_stream()).await;
                    }
                });
            }
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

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
        let forward = verify_connection(&profile, &identity, Some((port, token)))?
            .context("Missing checked HQ forward")?;
        crate::hq::check_forwarded_attention(&forward.origin, token)?;
        Ok(())
    }
}
