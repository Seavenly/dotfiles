//! One listener per preview. The receiver lives on the same worker as the
//! authenticated Rex connection. Losing the connection aborts every stream.
use super::*;
#[cfg(not(target_os = "android"))]
use anyhow::Context;
use anyhow::ensure;
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug)]
pub struct Request {
    pub port: u16,
    #[cfg(not(target_os = "android"))]
    pub ssh: Option<(String, Option<std::path::PathBuf>)>,
}

#[derive(Debug)]
pub struct Lease {
    pub port: u16,
    _close: oneshot::Sender<()>,
}

impl Lease {
    pub fn channel(port: u16) -> (Self, oneshot::Receiver<()>) {
        let (stop, closed) = oneshot::channel();
        (Self { port, _close: stop }, closed)
    }

    pub fn active(&self) -> bool {
        !self._close.is_closed()
    }
}

enum Destination {
    #[cfg(feature = "android-client")]
    Android(crate::android_ssh::SshConnection, u16),
    #[cfg(not(target_os = "android"))]
    Desktop(Desktop),
}

#[cfg(not(target_os = "android"))]
struct Desktop {
    child: std::process::Child,
    directory: tempfile::TempDir,
}

#[cfg(not(target_os = "android"))]
impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(not(target_os = "android"))]
impl Desktop {
    async fn connect(host: String, config: Option<std::path::PathBuf>, port: u16) -> Result<Self> {
        use std::process::{Command, Stdio};
        ensure!(
            !host.is_empty() && !host.starts_with('-') && !host.contains(char::is_whitespace),
            "Invalid SSH host."
        );
        // Keep the browser-facing port bound throughout setup. OpenSSH
        // listens on a private Unix socket rather than racing a free TCP port.
        let directory = tempfile::tempdir_in("/tmp")?;
        let path = directory.path().join("http");
        let mut ssh = Command::new("/usr/bin/ssh");
        ssh.args([
            "-nNT",
            "-x",
            "-a",
            "-S",
            "none",
            "-o",
            "ControlMaster=no",
            "-o",
            "ForkAfterAuthentication=no",
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ConnectTimeout=6",
        ]);
        if let Some(config) = config {
            ssh.arg("-F").arg(config);
        }
        let child = ssh
            .arg("-L")
            .arg(format!("{}:127.0.0.1:{port}", path.display()))
            .arg(host)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut desktop = Self { child, directory };
        for _ in 0..160 {
            ensure!(
                desktop.child.try_wait()?.is_none(),
                "SSH refused the preview."
            );
            if path.exists() {
                return Ok(desktop);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::bail!("SSH forwarding timed out.")
    }
}

impl Destination {
    async fn relay(&self, mut local: TcpStream) -> Result<()> {
        match self {
            #[cfg(feature = "android-client")]
            Self::Android(ssh, port) => {
                let mut remote = ssh.preview(*port, local.peer_addr()?).await?;
                tokio::io::copy_bidirectional(&mut local, &mut remote).await?;
            }
            #[cfg(not(target_os = "android"))]
            Self::Desktop(ssh) => {
                let mut remote =
                    tokio::net::UnixStream::connect(ssh.directory.path().join("http")).await?;
                tokio::io::copy_bidirectional(&mut local, &mut remote).await?;
            }
        }
        Ok(())
    }
}

async fn prepare(
    endpoint: &Endpoint,
    target: &Target,
    req: Request,
) -> Result<(TcpListener, Destination)> {
    let mut backend = Backend::connect_reader(endpoint).await?;
    backend.attach(&target.session).await?;
    let value = backend.terminal_call(target, "ports", json!({})).await?;
    ensure!(
        inspect::listeners(&value).is_some_and(|ports| ports.iter().any(|p| p.port == req.port)),
        "Server is no longer listening in this terminal."
    );
    let dest = match endpoint {
        #[cfg(feature = "android-client")]
        Endpoint::Ssh(ssh) => Destination::Android(ssh.clone(), req.port),
        #[cfg(not(target_os = "android"))]
        Endpoint::Unix(_) => {
            let (host, config) = req.ssh.context("Missing SSH host.")?;
            Destination::Desktop(Desktop::connect(host, config, req.port).await?)
        }
        #[cfg(target_os = "android")]
        Endpoint::Unix(_) => anyhow::bail!("Missing SSH connection."),
    };
    Ok((TcpListener::bind(("127.0.0.1", 0)).await?, dest))
}

pub(super) async fn run(
    endpoint: Endpoint,
    target: Target,
    request: Request,
    mut reply: oneshot::Sender<Result<Lease, String>>,
    wake: Wake,
) {
    let prepared = tokio::select! {
        _=reply.closed()=>return,
        result=prepare(&endpoint,&target,request)=>result,
    };
    let Ok((listener, destination)) = prepared else {
        let _=reply.send(Err("Cannot forward this port. Check that the server is still running and SSH forwarding is allowed.".into()));
        wake();
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let (lease, mut closed) = Lease::channel(addr.port());
    if reply.send(Ok(lease)).is_err() {
        return;
    }
    wake();
    let mut tasks = JoinSet::new();
    let dest = std::rc::Rc::new(destination);
    loop {
        tokio::select! {
            biased;
            _=&mut closed=>break,
            _=tasks.join_next(), if !tasks.is_empty()=>{},
            stream=listener.accept(), if tasks.len()<32=>{
                let Ok((local,_))=stream else{break};
                let dest=dest.clone();
                tasks.spawn_local(async move{let _=dest.relay(local).await;});
            }
        }
    }
}
