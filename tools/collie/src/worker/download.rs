//! One bounded, user-initiated remote file preview. No paths on the client.
use super::*;
use crate::protocol::connect_socket;
use anyhow::{bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use image::{ImageFormat, ImageReader};
use tokio_tungstenite::tungstenite::Message;

const LIMIT: u64 = 8 * 1024 * 1024;
pub enum Content {
    Text(String),
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}
pub enum Response {
    Confirm(u64),
    Unchanged,
    Loaded(Option<String>, Content),
}
#[derive(Debug)]
pub struct Request {
    pub path: String,
    pub version: Option<String>,
    pub approved: Option<u64>,
}

fn decode(bytes: Vec<u8>) -> Result<Content> {
    if matches!(
        image::guess_format(&bytes),
        Ok(ImageFormat::Png | ImageFormat::Jpeg)
    ) {
        let reader = || ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format();
        let (w, h) = reader()?.into_dimensions()?;
        ensure!(
            w > 0 && h > 0 && w <= 16384 && h <= 16384 && u64::from(w) * u64::from(h) <= 12_000_000,
            "Image dimensions exceed the preview limit."
        );
        let mut source = reader()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(96 * 1024 * 1024);
        source.limits(limits);
        let mut img = source.decode()?;
        if w.max(h) > 2048 {
            img = img.thumbnail(2048, 2048);
        }
        Ok(Content::Image {
            width: img.width(),
            height: img.height(),
            rgba: img.into_rgba8().into_raw(),
        })
    } else {
        ensure!(
            bytes.len() <= 256 * 1024,
            "Text previews are limited to 256 KiB."
        );
        let text = String::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("Choose UTF-8 text, PNG or JPEG."))?;
        ensure!(!text.contains('\0'), "Binary files cannot be previewed.");
        Ok(Content::Text(text))
    }
}

async fn transfer(endpoint: &Endpoint, ticket: &str, size: u64) -> Result<Vec<u8>> {
    let ticket = URL_SAFE_NO_PAD.decode(ticket)?;
    ensure!(ticket.len() == 16, "Invalid ticket.");
    let mut socket = connect_socket(endpoint, "/api/data", "rex.data.bytes.v1").await?;
    let mut hello = vec![1];
    hello.extend(ticket);
    socket.send(Message::Binary(hello.into())).await?;
    let mut data = Vec::with_capacity(size as usize);
    let mut welcome = false;
    while let Some(frame) = socket.next().await {
        match frame? {
            Message::Ping(_) => socket.flush().await?,
            Message::Pong(_) => (),
            Message::Binary(msg) if !welcome => {
                ensure!(
                    msg.len() == 32 && msg[0] == 0x81,
                    "Rex declined the download."
                );
                welcome = true;
            }
            Message::Binary(msg) if msg.is_empty() => {
                ensure!(data.len() as u64 == size, "File changed during download.");
                return Ok(data);
            }
            Message::Binary(msg) => {
                ensure!(
                    data.len() + msg.len() <= size as usize,
                    "File grew during download."
                );
                data.extend_from_slice(&msg);
            }
            _ => bail!("Incomplete download."),
        }
    }
    bail!("Connection closed during download.")
}

pub(super) async fn read(endpoint: &Endpoint, target: &Target, req: Request) -> Result<Response> {
    ensure!(
        req.path.starts_with('/')
            && !req.path.starts_with("//")
            && !req.path.chars().any(char::is_control),
        "Choose an absolute Rex file path."
    );
    let mut backend = Backend::connect_reader(endpoint).await?;
    backend.attach(&target.session).await?;
    let mut args = json!({"path":req.path,"ref":format!("download:{}",uuid::Uuid::new_v4())});
    if let Some(version) = &req.version {
        args["if_none_match"] = json!(version);
    }
    let answer = backend
        .terminal_call(target, "download_begin", args)
        .await
        .map_err(|_| {
            anyhow::anyhow!("Rex couldn't open this file. Check the path and server version.")
        })?;
    if answer["not_modified"] == true && req.version.is_some() {
        return Ok(Response::Unchanged);
    }
    let size = answer["size"].as_u64().context("File size unavailable.")?;
    ensure!(size <= LIMIT, "File exceeds the 8 MiB preview limit.");
    let extension = std::path::Path::new(&req.path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        size <= 256 * 1024
            || !matches!(
                extension.as_str(),
                "txt"
                    | "md"
                    | "log"
                    | "patch"
                    | "diff"
                    | "json"
                    | "rs"
                    | "py"
                    | "toml"
                    | "csv"
                    | "html"
            ),
        "Text previews are limited to 256 KiB."
    );
    if req.approved != Some(size) {
        return Ok(Response::Confirm(size));
    }
    let ticket = answer["ticket"].as_str().context("Missing ticket.")?;
    let pending = transfer(endpoint, ticket, size);
    tokio::pin!(pending);
    let bytes = loop {
        tokio::select! {
            result = &mut pending => break result?,
            event = backend.control.service_idle() => event?,
        }
    };
    let content = tokio::task::spawn_blocking(move || decode(bytes)).await??;
    Ok(Response::Loaded(
        answer["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        content,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inert_and_bounded() {
        assert!(matches!(
            decode(b"<script>alert(1)</script>".to_vec()),
            Ok(Content::Text(_))
        ));
        assert!(decode(vec![0; 30]).is_err());
        assert!(decode(vec![b'a'; 256 * 1024 + 1]).is_err());
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(3, 4)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert!(matches!(
            decode(png.into_inner()),
            Ok(Content::Image {
                width: 3,
                height: 4,
                ..
            })
        ));
    }
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("File preview")
    }
}
