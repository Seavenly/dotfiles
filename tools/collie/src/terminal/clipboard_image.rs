use collie::hq::ImageDestination;
use rune::{Tx, Waker, clipboard::ClipboardImage};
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

#[cfg(target_os = "android")]
pub(super) fn pick(s: &State, visit: RoutedTerminal, tx: &mut Tx) {
    let revision = s.terminal_interaction_revision;
    let options = rune::FileDialogOptions::new().filter("PNG image", &["image/png"]);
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
        tx.focus_when_shown(visit.focus(), false);
        stage_image(s, visit, revision, tx, move || read_png(file));
    });
}

#[cfg(target_os = "android")]
fn read_png(file: rune::FileHandle) -> Result<ClipboardImage, String> {
    use std::io::Read;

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
    ClipboardImage::from_png(bytes).ok_or_else(|| "Choose a PNG image.".into())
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
