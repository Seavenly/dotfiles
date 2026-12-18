use crate::{
    backend::{Backend, Target},
    protocol::{Endpoint, Socket, connect_socket},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Bytes, Message};

const PROTOCOL: &str = "rex.data.terminal.v1";
const SNAPSHOT_HEADER: &[u8] = b"GHOSTSNP\x01\x00";
const RECORD_HEADER_LEN: usize = 10;
const FINISH_RECORD: u16 = 6;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub struct TerminalStream {
    socket: Socket,
    pub nonce: u64,
}

pub struct InitialSnapshot {
    pub snapshot: Vec<u8>,
    pub trailing_output: Vec<u8>,
}

impl TerminalStream {
    /// Opens a read-only stream. Input and ownership stay on the control connection.
    pub async fn connect(path: &str, backend: &mut Backend, target: &Target) -> Result<Self> {
        Self::connect_endpoint(&Endpoint::Unix(path.to_owned()), backend, target).await
    }

    pub(crate) async fn connect_endpoint(
        endpoint: &Endpoint,
        backend: &mut Backend,
        target: &Target,
    ) -> Result<Self> {
        // The WebSocket upgrade needs no ticket. Overlap it with the two
        // control requests, but never send any data until both succeed.
        let authorize = async {
            backend.attach(&target.session).await?;
            let response = backend
                .control
                .call(
                    "data.connect",
                    json!({
                        "session_id": target.session,
                        "block_id": target.block,
                        "data_ref_id": "terminal",
                        "subprotocol": PROTOCOL,
                    }),
                )
                .await?;
            let ticket = response["ticket"]
                .as_str()
                .context("Rex omitted the data ticket")?;
            let ticket = URL_SAFE_NO_PAD
                .decode(ticket)
                .context("Invalid Rex data ticket")?;
            ensure!(ticket.len() == 16, "Invalid Rex data ticket length");
            Ok(ticket)
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            let (ticket, mut socket) =
                tokio::try_join!(authorize, connect_socket(endpoint, "/api/data", PROTOCOL))?;
            let mut hello = vec![1];
            hello.extend(ticket);
            socket.send(Message::Binary(hello.into())).await?;
            let mut stream = Self { socket, nonce: 0 };
            let welcome = stream.read().await?;
            if welcome.first() == Some(&0x82) {
                bail!(
                    "Rex rejected terminal data connection: {:?}",
                    welcome.get(1)
                );
            }
            ensure!(
                welcome.len() == 32 && welcome[0] == 0x81,
                "Invalid Rex data welcome"
            );
            stream.nonce = u64::from_le_bytes(welcome[24..32].try_into()?);
            ensure!(stream.nonce != 0, "Missing Rex terminal stream nonce");
            Ok(stream)
        })
        .await
        .context("Rex terminal data handshake timed out")?
    }

    pub async fn initial_snapshot(&mut self) -> Result<InitialSnapshot> {
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut bytes = Vec::new();
            self.read_until(&mut bytes, SNAPSHOT_HEADER.len()).await?;
            ensure!(
                bytes.starts_with(SNAPSHOT_HEADER),
                "Unsupported Ghostty snapshot header"
            );
            let mut offset = SNAPSHOT_HEADER.len();
            loop {
                let header_end = offset + RECORD_HEADER_LEN;
                self.read_until(&mut bytes, header_end).await?;
                let tag = u16::from_le_bytes(bytes[offset..offset + 2].try_into()?);
                let body_len = u32::from_le_bytes(bytes[offset + 2..offset + 6].try_into()?);
                offset = header_end + body_len as usize;
                self.read_until(&mut bytes, offset).await?;
                if tag == FINISH_RECORD {
                    let trailing_output = bytes.split_off(offset);
                    return Ok(InitialSnapshot {
                        snapshot: bytes,
                        trailing_output,
                    });
                }
            }
        })
        .await
        .context("Rex terminal snapshot timed out")?
    }

    async fn read_until(&mut self, bytes: &mut Vec<u8>, len: usize) -> Result<()> {
        ensure!(
            len <= MAX_SNAPSHOT_BYTES,
            "Rex terminal snapshot exceeds 64 MiB"
        );
        while bytes.len() < len {
            let next = self.read().await?;
            ensure!(
                next.len() <= MAX_SNAPSHOT_BYTES - bytes.len(),
                "Rex terminal snapshot buffer exceeds 64 MiB"
            );
            bytes.extend_from_slice(&next);
        }
        Ok(())
    }

    pub async fn read(&mut self) -> Result<Bytes> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Binary(bytes))) => return Ok(bytes),
                Some(Ok(Message::Ping(_))) => self.socket.flush().await?,
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => bail!("Rex terminal stream closed"),
                Some(Ok(_)) => bail!("Unexpected message on Rex terminal stream"),
                Some(Err(error)) => return Err(error.into()),
            }
        }
    }
}
