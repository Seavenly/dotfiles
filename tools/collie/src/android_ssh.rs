//! SSH transport for the Android prototype. NetBird supplies network routing.
use crate::protocol::Endpoint;
use anyhow::{Context, Result, bail, ensure};
use russh::{
    Preferred, client,
    keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::{borrow::Cow, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};

#[derive(Clone)]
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
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setPrivateDirectory(
    mut env: jni::JNIEnv<'_>,
    _activity: jni::objects::JObject<'_>,
    path: jni::objects::JString<'_>,
) {
    if let Ok(path) = env.get_string(&path) {
        let directory: String = path.into();
        let _ = PRIVATE_DIRECTORY.set(directory.into());
    }
}

#[cfg(target_os = "android")]
fn load_android_key() -> Result<PrivateKey> {
    use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};

    let directory = PRIVATE_DIRECTORY
        .get()
        .context("Missing Android private storage")?;
    let path = directory.join("rex-ssh-key");
    match fs::read_to_string(&path) {
        Ok(encoded) => return Ok(russh::keys::decode_secret_key(&encoded, None)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let encoded = key.to_openssh(russh::keys::ssh_key::LineEnding::LF)?;
    // Write and sync a private temporary file so an interrupted startup can retry.
    let temporary = directory.join("rex-ssh-key.tmp");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(encoded.as_bytes())?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    Ok(key)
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
        Ok(Endpoint::Ssh(SshConnection {
            handle: Arc::new(handle),
            socket: socket.to_owned(),
        }))
    })
    .await
    .context("SSH timed out. Check NetBird and the server address.")?
}
