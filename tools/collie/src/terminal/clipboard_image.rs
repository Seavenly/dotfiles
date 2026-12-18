use collie::hq::ImageDestination;
use image::{DynamicImage, ImageDecoder, ImageFormat, codecs::jpeg::JpegDecoder};
use rune::{Tx, Waker, clipboard::ClipboardImage};
use std::io::{Cursor, Read};
use tokio::sync::oneshot;

use super::{follow_clipboard, paste_event, routes::RoutedTerminal};
use crate::{State, command_ui::navigation};

#[derive(Default)]
pub(crate) struct Paste {
    wake: Option<Waker>,
    pending: Option<Pending>,
}

struct Pending {
    visit: RoutedTerminal,
    revision: u64,
    reply: oneshot::Receiver<Result<String, String>>,
}

impl Paste {
    pub(crate) fn set_wake(&mut self, wake: Waker) {
        self.wake = Some(wake);
    }
}

pub(super) fn pending_for(s: &State, target: &collie::backend::Target) -> bool {
    s.clipboard_image.pending.as_ref().is_some_and(|pending| pending.visit.target() == target)
}

pub(crate) fn uploading_here(s: &State) -> bool {
    !s.epic.open
        && !s.show_notifications
        && !s.connection_details.open
        && s.clipboard_image
            .pending
            .as_ref()
            .is_some_and(|pending| pending.visit.current(s))
}

pub(super) fn stage(
    s: &mut State,
    visit: RoutedTerminal,
    revision: u64,
    image: &ClipboardImage,
    tx: &mut Tx,
) {
    if s.terminal_interaction_revision != revision {
        return;
    }
    if image.png().len() > ImageDestination::MAX_BYTES {
        navigation::set_feedback(s, "The clipboard image is larger than 16 MiB.".into(), tx);
        return;
    }
    let image = image.clone();
    stage_image(s, visit, revision, tx, || Ok(image));
}

pub(super) fn hq_available(s: &State, target: &collie::backend::Target) -> bool {
    let server = collie::server_id::server_of(&target.session);
    s.hq_worker.as_ref().is_some_and(|worker| {
        worker.last_read_for(server).is_some() && worker.error_for(server).is_none()
    }) && s.clipboard_image.wake.is_some()
}

pub(super) fn pick(s: &State, visit: RoutedTerminal, tx: &mut Tx) {
    let revision = s.terminal_interaction_revision;
    let options =
        rune::FileDialogOptions::new().filter("PNG or JPEG image", &["png", "jpg", "jpeg"]);
    tx.pick_file(options, move |s: &mut State, result, tx| {
        if !visit.current(s) || s.terminal_interaction_revision != revision {
            return;
        }
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => return,
            Err(error) => {
                navigation::set_feedback(
                    s,
                    format!("Could not open the image picker. {error}"),
                    tx,
                );
                return;
            }
        };
        if matches!(&visit, RoutedTerminal::Main(_)) && !hq_available(s, visit.target()) {
            if super::file_upload::uploading(s) {
                navigation::set_feedback(s, "A file is already being uploaded to Rex.".into(), tx);
            } else if super::input_target(s).as_ref() == Some(visit.target()) {
                super::file_upload::upload(s, visit.target().clone(), file, tx);
            } else {
                navigation::set_feedback(s, "Reconnect the terminal to attach an image.".into(), tx);
            }
            return;
        }
        tx.focus_when_shown(visit.focus(), false);
        stage_image(s, visit, revision, tx, move || read_image(file));
    });
}

fn read_image(file: rune::FileHandle) -> Result<ClipboardImage, String> {
    let mut bytes = Vec::new();
    file.reader()
        .and_then(|reader| {
            reader
                .take(ImageDestination::MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| format!("Could not read the selected image. {error}"))?;
    if bytes.len() > ImageDestination::MAX_BYTES {
        return Err("The selected image is larger than 16 MiB.".into());
    }
    match image::guess_format(&bytes) {
        Ok(ImageFormat::Png) => {
            ClipboardImage::from_png(bytes).ok_or_else(|| "Could not read the PNG image.".into())
        }
        Ok(ImageFormat::Jpeg) => convert_jpeg(bytes),
        _ => Err("Choose a PNG or JPEG image.".into()),
    }
}

fn convert_jpeg(bytes: Vec<u8>) -> Result<ClipboardImage, String> {
    const MAX_DECODE_PIXELS: u64 = 16 * 1024 * 1024;
    const FIT_SIDE: u32 = 2000;

    let mut decoder = JpegDecoder::new(Cursor::new(bytes))
        .map_err(|error| format!("Could not read the JPEG image. {error}"))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return Err("The selected JPEG has unsupported dimensions.".into());
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("Could not decode the JPEG image. {error}"))?;
    image.apply_orientation(orientation);
    let mut png = encode_png(&image)?;
    if png.len() > ImageDestination::MAX_BYTES {
        png = encode_png(&image.thumbnail(FIT_SIDE, FIT_SIDE))?;
    }
    if png.len() > ImageDestination::MAX_BYTES {
        return Err("The converted image is larger than 16 MiB.".into());
    }
    ClipboardImage::from_png(png).ok_or_else(|| "Could not prepare the JPEG for upload.".into())
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut buffer = Cursor::new(Vec::new());
    image
        .write_to(&mut buffer, ImageFormat::Png)
        .map_err(|error| format!("Could not convert the image to PNG. {error}"))?;
    Ok(buffer.into_inner())
}

fn stage_image(
    s: &mut State,
    visit: RoutedTerminal,
    revision: u64,
    tx: &mut Tx,
    load: impl FnOnce() -> Result<ClipboardImage, String> + Send + 'static,
) {
    if s.terminal_interaction_revision != revision {
        return;
    }
    if s.clipboard_image.pending.is_some() {
        navigation::set_feedback(
            s,
            "A clipboard image is already being saved on Rex.".into(),
            tx,
        );
        return;
    }
    let Some((worker, wake)) = s.hq_worker.as_ref().zip(s.clipboard_image.wake.as_ref()) else {
        navigation::set_feedback(
            s,
            "Pasting an image needs the HQ connection to Rex.".into(),
            tx,
        );
        return;
    };
    let destination = worker.image_destination();
    let wake = wake.clone();
    let target = visit.target().clone();
    let (deliver, reply) = oneshot::channel();
    match std::thread::Builder::new()
        .name("rex-clipboard-image".into())
        .spawn(move || {
            let saved = load().and_then(|image| {
                destination
                    .save(&target, image.png())
                    .map_err(|error| error.to_string())
            });
            let _ = deliver.send(saved);
            wake();
        }) {
        Ok(_) => {
            s.clipboard_image.pending = Some(Pending {
                visit,
                revision,
                reply,
            })
        }
        Err(error) => navigation::set_feedback(
            s,
            format!("Could not start saving the clipboard image. {error}"),
            tx,
        ),
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = &mut s.clipboard_image.pending else {
        return false;
    };
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(oneshot::error::TryRecvError::Closed) => {
            Err("Clipboard image upload ended early.".into())
        }
    };
    let was_visible = uploading_here(s);
    let pending = s
        .clipboard_image
        .pending
        .take()
        .expect("clipboard image request");
    if !pending.visit.current(s) || tx.focused() != Some(pending.visit.focus()) {
        return was_visible;
    }
    if s.terminal_interaction_revision != pending.revision {
        if result.is_ok() {
            navigation::set_feedback(
                s,
                "Image saved on Rex. Terminal input changed while it was uploading.".into(),
                tx,
            );
        }
        return true;
    }
    match result {
        Ok(path) => {
            let text = quote_path(&path);
            if pending.visit.input(s, paste_event(&text).into()) {
                follow_clipboard(s, tx, pending.visit.preview());
            }
        }
        Err(error) => navigation::set_feedback(
            s,
            format!("Could not paste the clipboard image. {error}"),
            tx,
        ),
    }
    true
}

fn quote_path(path: &str) -> String {
    if path
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
    {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}
