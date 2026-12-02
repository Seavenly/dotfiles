//! Starts and stops the dotfiles meeting recorder from Collie, as tmux's prefix R and the
//! menu bar's REC item do. `rec full` toggles: the first run records the microphone and
//! the system audio, and the next stops the recording and transcribes it into the notes.

use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use rune::Tx;

use super::navigation;
use crate::State;

/// A `rec full` run still under way: starting takes a moment while it finds the audio
/// devices, and stopping waits for both recordings to close their files.
#[derive(Default)]
pub(crate) struct Recorder {
    run: Option<Receiver<Result<String, String>>>,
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
    let (reply, run) = mpsc::channel();
    let wake = s.command.finder_waker.clone();
    thread::spawn(move || {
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
    let message = if starting {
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
            "Recording. Toggle the recorder again to stop and transcribe it.".into()
        }
        Ok(output) if output.contains("Recording stopped") => {
            "Recording stopped. Transcribing it into your notes.".into()
        }
        Ok(_) => "The recorder finished".into(),
        Err(error) => error,
    };
    tx.announce(&message, rune::LiveRegion::Polite);
    navigation::set_feedback(s, message, tx);
    true
}

#[cfg(test)]
mod tests {
    use super::failure;

    #[test]
    fn a_failure_reads_the_recorders_error_line() {
        let output = "Error: BlackHole 2ch not found.\nInstall it: ./install --recorder\n";
        assert_eq!(failure(output), "Recorder: BlackHole 2ch not found.");
        assert_eq!(failure("\nNo microphone\n\n"), "Recorder: No microphone");
        assert_eq!(failure(""), "The recorder failed");
    }
}
