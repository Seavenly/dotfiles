//! Ctrl-A then Shift-R and the palette start and stop the meeting recorder. The fixture's
//! `rec` stands in for the dotfiles recorder in the proof's own home: it keeps the same
//! `rec.pid` while "recording" and logs each run, so no audio is ever recorded.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rune::{Key, KeyEvent, Runtime};

use super::{step, tap};
use crate::State;

fn feedback(rt: &mut Runtime<State>, expected: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        step(rt);
        if rt.elements().iter().any(|element| {
            element.key.as_deref() == Some("navigation-feedback")
                && element.text.as_deref() == Some(expected)
        }) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    bail!("Missing recorder feedback: {expected}")
}

fn runs() -> usize {
    std::fs::read_to_string(std::env::temp_dir().join("rec-runs.log"))
        .map_or(0, |log| log.lines().filter(|line| *line == "full").count())
}

pub(super) fn prove(rt: &mut Runtime<State>, ctrl_a: &KeyEvent) -> Result<()> {
    let pid = std::env::temp_dir().join("rec.pid");
    ensure!(
        crate::command_ui::recorder_ready() && !pid.exists(),
        "The fixture recorder should be installed and idle"
    );
    let shift_r = KeyEvent {
        key: Key::Text("R".into()),
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    };
    tap(rt, "terminal")?;
    rt.key(ctrl_a.clone());
    rt.key(shift_r.clone());
    feedback(
        rt,
        "Recording. Toggle the recorder again to stop and transcribe it.",
    )
    .context("Ctrl-A then Shift-R did not start the recorder")?;
    ensure!(
        pid.exists() && runs() == 1,
        "Starting should run `rec full` once"
    );
    rt.update(|s, tx| {
        crate::command_ui::palette::toggle(s, tx);
    });
    step(rt);
    tap(rt, "palette-command/stop-recording")
        .context("The palette should offer to stop the running recording")?;
    feedback(rt, "Recording stopped. Transcribing it into your notes.")
        .context("The palette did not stop the recorder")?;
    ensure!(
        !pid.exists() && runs() == 2,
        "Stopping should run `rec full` again"
    );
    // A recorder that can't start says why, from its own error line, on a card that stays
    // until it's dismissed: a meeting recorded as silence can't be recovered.
    std::fs::write(std::env::temp_dir().join("rec-fail"), "")?;
    tap(rt, "terminal")?;
    rt.key(ctrl_a.clone());
    rt.key(shift_r);
    feedback(rt, "Recording didn't start")
        .context("A failed start should say the recording didn't start")?;
    ensure!(!pid.exists(), "A failed start must not leave a recording");
    let card = |rt: &mut Runtime<State>| {
        step(rt);
        rt.elements()
            .iter()
            .any(|element| element.text.as_deref() == Some("Recorder: Couldn't build the call recorder."))
    };
    ensure!(
        card(rt),
        "The failure card should show the recorder's error"
    );
    std::thread::sleep(Duration::from_secs(4));
    ensure!(card(rt), "The failure card should outlast the status line");
    tap(rt, "recorder-failure-dismiss")?;
    ensure!(!card(rt), "Dismissing should take the failure card down");
    println!(
        "PASS Ctrl-A then Shift-R and the palette start and stop the recorder and keep its errors up"
    );
    Ok(())
}
