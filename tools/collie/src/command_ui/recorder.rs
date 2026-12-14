//! Starts and stops the dotfiles meeting recorder from Collie, as tmux's prefix R and the
//! menu bar's REC item do. `rec full` toggles: the first run records the microphone and
//! the system audio, and the next stops the recording and transcribes it into the notes.
//!
//! macOS counts the recording as Collie's, and gives an app without microphone access
//! silence rather than an error, so Collie asks for access before it starts `rec`. A
//! recording that fails keeps a card on screen until it's dismissed: a status line
//! alone is gone in moments, and a meeting recorded as silence can't be recovered.

use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use rune::{El, Tx, col, row, text};

use super::navigation;
use crate::{
    State, theme,
    ui::{chrome_button, color, font, label},
};

/// A `rec full` run still under way: starting takes a moment while it finds the audio
/// devices, and stopping waits for both recordings to close their files.
#[derive(Default)]
pub(crate) struct Recorder {
    run: Option<Receiver<Result<String, String>>>,
    /// Whether the run under way starts a recording, for its failure's title.
    starting: bool,
    /// The last run's failure, shown until it's dismissed or a recording starts.
    failure: Option<Failure>,
}

struct Failure {
    title: &'static str,
    message: String,
}

const DENIED: &str = "Collie isn't allowed to use the microphone, so a recording would be \
    silent. Allow Collie in System Settings > Privacy & Security > Microphone, then try again.";

/// Collie's microphone access, as macOS gives it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Collie can't ask: it runs outside its app bundle, so `rec`'s own check decides.
    Unknown,
    NotAsked,
    Denied,
    Allowed,
}

#[cfg(target_os = "macos")]
mod microphone {
    #![allow(unsafe_code)]

    unsafe extern "C" {
        fn collie_microphone_status() -> std::ffi::c_int;
        fn collie_microphone_request() -> bool;
        fn collie_microphone_settings();
    }

    pub(super) fn access() -> super::Access {
        // SAFETY: reads macOS's answer for this app; no arguments or shared state.
        match unsafe { collie_microphone_status() } {
            1 => super::Access::NotAsked,
            2 => super::Access::Denied,
            3 => super::Access::Allowed,
            _ => super::Access::Unknown,
        }
    }

    /// Asks macOS, which shows its prompt, and waits for the answer: call it off the
    /// main thread.
    pub(super) fn request() -> bool {
        // SAFETY: blocks this thread on macOS's completion handler; no shared state.
        unsafe { collie_microphone_request() }
    }

    pub(super) fn settings() {
        // SAFETY: opens a fixed System Settings link on the calling (main) thread.
        unsafe { collie_microphone_settings() }
    }
}

#[cfg(not(target_os = "macos"))]
mod microphone {
    pub(super) fn access() -> super::Access {
        super::Access::Unknown
    }

    pub(super) fn request() -> bool {
        true
    }

    pub(super) fn settings() {}
}

/// `rec` as the dotfiles install it. An app opened from the Finder has no shell `PATH`.
fn command() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("HOME")?).join(".local/bin/rec");
    path.is_file().then_some(path)
}

pub(super) fn installed() -> bool {
    command().is_some()
}

/// Whether a recording runs, by the file `rec` keeps while it records, as the menu bar's
/// REC item reads it. A recording that ended without `rec` leaves the file behind; the
/// next toggle clears it and starts a new recording, and its message says so.
pub(super) fn recording() -> bool {
    std::env::temp_dir().join("rec.pid").is_file()
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    if s.command.recorder.run.is_some() {
        navigation::set_feedback(s, "The recorder is still busy".into(), tx);
        return;
    }
    let Some(rec) = command() else {
        navigation::set_feedback(
            s,
            "The recorder isn't installed. Run ./dotfiles install --recorder".into(),
            tx,
        );
        return;
    };
    let starting = !recording();
    let access = if starting {
        microphone::access()
    } else {
        Access::Unknown
    };
    if access == Access::Denied {
        fail(s, "Recording didn't start", DENIED.into(), tx);
        return;
    }
    let (reply, run) = mpsc::channel();
    let wake = s.command.finder_waker.clone();
    thread::spawn(move || {
        if access == Access::NotAsked && !microphone::request() {
            let _ = reply.send(Err(DENIED.into()));
            if let Some(wake) = wake {
                wake();
            }
            return;
        }
        // Its own process group, so the recording outlives Collie. Without a terminal,
        // `rec` detaches the transcription and logs it beside the recording.
        let result = Command::new(rec)
            .arg("full")
            .stdin(Stdio::null())
            .process_group(0)
            .output()
            .map_err(|error| format!("Couldn't run the recorder: {error}"))
            .and_then(|output| {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if output.status.success() {
                    Ok(text)
                } else {
                    Err(failure(&text))
                }
            });
        let _ = reply.send(result);
        if let Some(wake) = wake {
            wake();
        }
    });
    s.command.recorder.run = Some(run);
    s.command.recorder.starting = starting;
    let message = if access == Access::NotAsked {
        "Allow Collie to use the microphone to record"
    } else if starting {
        "Starting the recorder…"
    } else {
        "Stopping the recorder…"
    };
    navigation::set_feedback(s, message.into(), tx);
}

/// What went wrong, from `rec`'s output: its `Error:` line, else its last line.
fn failure(output: &str) -> String {
    let lines = || {
        output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    lines()
        .find_map(|line| line.strip_prefix("Error:"))
        .map(str::trim)
        .or_else(|| lines().next_back())
        .map_or_else(
            || "The recorder failed".into(),
            |line| format!("Recorder: {line}"),
        )
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(run) = &s.command.recorder.run else {
        return false;
    };
    let result = match run.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Err("The recorder stopped without a reply".into()),
    };
    s.command.recorder.run = None;
    let message = match result {
        Ok(output) if output.contains("Recording started") => {
            s.command.recorder.failure = None;
            "Recording. Toggle the recorder again to stop and transcribe it.".into()
        }
        Ok(output) if output.contains("Recording stopped") => {
            "Recording stopped. Transcribing it into your notes.".into()
        }
        Ok(_) => "The recorder finished".into(),
        Err(error) => {
            let title = if s.command.recorder.starting {
                "Recording didn't start"
            } else {
                "The recorder failed"
            };
            fail(s, title, error, tx);
            return true;
        }
    };
    tx.announce(&message, rune::LiveRegion::Polite);
    navigation::set_feedback(s, message, tx);
    true
}

fn fail(s: &mut State, title: &'static str, message: String, tx: &mut Tx) {
    tx.announce(format!("{title}. {message}"), rune::LiveRegion::Assertive);
    navigation::set_feedback(s, title.into(), tx);
    s.command.recorder.failure = Some(Failure { title, message });
}

pub(crate) fn has_failure(s: &State) -> bool {
    s.command.recorder.failure.is_some()
}

/// The last recorder failure, as a card among the toasts that stays until dismissed.
pub(crate) fn failure_card(s: &State) -> Option<El> {
    let failure = s.command.recorder.failure.as_ref()?;
    let about_access = failure.message.contains("microphone access")
        || failure.message.contains("allowed to use the microphone");
    let actions = row()
        .w_full()
        .gap(6.0)
        .justify_end()
        .children(about_access.then(|| {
            chrome_button(
                "recorder-failure-settings",
                "Microphone settings",
                false,
                |_, _| microphone::settings(),
            )
            .press_on_return()
            .label("Open System Settings at Privacy & Security, Microphone")
        }))
        .child(
            chrome_button("recorder-failure-dismiss", "Dismiss", false, |s, _| {
                s.command.recorder.failure = None;
            })
            .press_on_return()
            .label("Dismiss the recorder failure"),
        );
    Some(
        row()
            .key("recorder-failure")
            .w_full()
            .gap(5.0)
            .padding(6.0)
            .radius(7.0)
            .border(1.0, color(theme::BORDER))
            .fill(color(theme::ERROR_PANEL))
            .child(
                rune::el()
                    .w(2.0)
                    .h_full()
                    .radius(1.0)
                    .fill(color(theme::BLOCKED)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(5.0)
                    .padding(4.0)
                    .role("alert")
                    .label(failure.title)
                    .help(&failure.message)
                    .child(
                        text(failure.title)
                            .font(font(13.0, 650.0))
                            .color(color(theme::ERROR_TEXT)),
                    )
                    .child(label(&failure.message).wrap())
                    .child(actions),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::failure;

    #[test]
    fn a_failure_reads_the_recorders_error_line() {
        let output = "Error: Couldn't build the call recorder.\nInstall the Command Line Tools: xcode-select --install\n";
        assert_eq!(failure(output), "Recorder: Couldn't build the call recorder.");
        assert_eq!(failure("\nNo microphone\n\n"), "Recorder: No microphone");
        assert_eq!(failure(""), "The recorder failed");
    }
}
