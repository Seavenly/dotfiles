//! Rex's terminal upload protocol streams files without loading them into memory.
use crate::{
    backend::{Backend, Target},
    protocol::{Endpoint, Socket, connect_socket},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use rune::FileHandle;
use serde_json::json;
use std::{
    fs::File,
    io::{self, Read, Seek},
    time::Duration,
};
use tokio::io::AsyncReadExt;
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};

const PROTOCOL: &str = "rex.data.bytes.v1";
const MAX_BYTES: u64 = 512 * 1024 * 1024;

pub(super) async fn to_terminal(
    endpoint: Endpoint,
    target: Target,
    file: FileHandle,
) -> Result<()> {
    let (name, input, size) = tokio::task::spawn_blocking(move || prepare(file)).await??;
    let mut backend = Backend::connect_endpoint(&endpoint).await?;
    backend.attach(&target.session).await?;
    let response = backend
        .terminal_call(
            &target,
            "upload_begin",
            json!({"name": name, "size": size, "ref": format!("upload:{}", uuid::Uuid::new_v4())}),
        )
        .await?;
    let ticket = URL_SAFE_NO_PAD.decode(
        response["ticket"]
            .as_str()
            .context("Rex omitted the upload ticket")?,
    )?;
    ensure!(ticket.len() == 16, "Invalid Rex upload ticket");
    let wire = tokio::time::timeout(Duration::from_secs(10), async {
        let mut wire = connect_socket(&endpoint, "/api/data", PROTOCOL).await?;
        let mut hello = vec![1];
        hello.extend(ticket);
        wire.send(Message::Binary(hello.into())).await?;
        loop {
            match wire.next().await {
                Some(Ok(Message::Binary(reply))) if reply.len() == 32 && reply[0] == 0x81 => {
                    return Ok(wire);
                }
                Some(Ok(Message::Ping(_))) => wire.flush().await?,
                _ => bail!("Rex rejected the file upload connection"),
            }
        }
    })
    .await
    .context("Opening the Rex upload stream timed out")??;
    let keep_control_alive = async {
        loop {
            backend.control.service_idle().await?;
        }
    };
    tokio::select! {
        result = transfer(wire, tokio::fs::File::from_std(input), size) => result,
        result = keep_control_alive => result,
    }
}

fn prepare(file: FileHandle) -> Result<(String, File, u64)> {
    let name: String = file
        .name()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|ch| !ch.is_control())
        .collect();
    ensure!(
        !name.trim().is_empty() && name != "." && name != "..",
        "The selected file has no uploadable name"
    );
    let mut input = if let Some(path) = file.path() {
        ensure!(std::fs::metadata(path)?.is_file(), "Choose a regular file");
        File::open(path).context("Open the selected file")?
    } else {
        // Android document providers can expose an unseekable stream with no size metadata.
        // Stage it privately so Rex always receives the exact announced length.
        #[cfg(all(target_os = "android", feature = "android-client"))]
        let mut spool = tempfile::tempfile_in(
            crate::android_ssh::private_directory()
                .context("Android private storage is unavailable")?,
        )?;
        #[cfg(not(all(target_os = "android", feature = "android-client")))]
        let mut spool = tempfile::tempfile()?;
        io::copy(&mut file.reader()?.take(MAX_BYTES + 1), &mut spool)
            .context("Read the selected file into private staging storage")?;
        spool.rewind()?;
        spool
    };
    let metadata = input.metadata()?;
    ensure!(metadata.is_file(), "Choose a regular file");
    let size = metadata.len();
    ensure!(
        size <= MAX_BYTES,
        "The selected file exceeds the 512 MiB upload limit"
    );
    input.rewind()?;
    Ok((name, input, size))
}

async fn transfer(wire: Socket, mut input: tokio::fs::File, size: u64) -> Result<()> {
    let (mut output, mut replies) = wire.split();
    let upload = async {
        let mut remaining = size;
        let mut buffer = vec![0; 64 * 1024];
        while remaining > 0 {
            let length = remaining.min(buffer.len() as u64) as usize;
            input
                .read_exact(&mut buffer[..length])
                .await
                .context("The selected file ended during upload")?;
            output
                .send(Message::Binary(buffer[..length].to_vec().into()))
                .await?;
            remaining -= length as u64;
        }
        ensure!(
            input.read(&mut buffer[..1]).await? == 0,
            "The file grew during upload"
        );
        // A zero-length binary frame ends this direction of a Rex byte stream.
        output.send(Message::Binary(Vec::new().into())).await?;
        Ok::<_, anyhow::Error>(())
    };
    let confirmation = async {
        while let Some(reply) = replies.next().await {
            match reply? {
                Message::Binary(bytes) if bytes.is_empty() => {}
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(Some(frame)) if frame.code == CloseCode::Normal => return Ok(()),
                Message::Close(Some(frame)) => bail!("Rex did not save the file: {}", frame.reason),
                _ => bail!("Unexpected response from the Rex upload stream"),
            }
        }
        bail!("Rex closed the connection before confirming the upload")
    };
    tokio::time::timeout(Duration::from_secs(15 * 60), async {
        tokio::try_join!(upload, confirmation)?;
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("File upload timed out")?
}
