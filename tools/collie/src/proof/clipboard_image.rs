use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use collie::backend::Target;
use rune::{
    Key, Runtime,
    clipboard::{self, ClipboardContent, ClipboardImage},
};
use serde::Deserialize;

use super::{app_chord, screenshot, step, tap, terminal_control_key, wait, wait_through_reconnect};
use crate::State;

#[derive(Deserialize)]
struct Fixture {
    first: Target,
    second: Target,
    image: PathBuf,
    gate: PathBuf,
    directory: PathBuf,
}

fn terminal_has(s: &State, target: &Target, text: &str) -> bool {
    s.snapshot.frame.as_ref().is_some_and(|frame| {
        &frame.target == target && frame.contents().replace('\n', "").contains(text)
    })
}

pub(super) fn prove(rt: &mut Runtime<State>, dir: &Path, raw: &str) -> Result<()> {
    let Fixture {
        first,
        second,
        image,
        gate,
        directory,
    } = serde_json::from_str(raw)?;
    wait(rt, |s| {
        s.hq_worker.is_some()
            && s.snapshot
                .sessions
                .iter()
                .any(|item| item.session_id == first.session)
    })?;
    rt.update(|s, tx| s.open_terminal(&first, tx));
    wait(rt, |s| {
        terminal_has(s, &first, "FIRST_CLIPBOARD_READY") && s.snapshot.interactive
    })?;
    let clipboard = clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("Plain text must not replace Ctrl-V");
    rt.key(terminal_control_key('v'));
    rt.key(Key::Text("NEXT_INPUT".into()).into());
    wait(rt, |s| terminal_has(s, &first, "^VNEXT_INPUT"))
        .context("Ctrl-V without an image must reach Rex before the next key")?;

    clipboard.set_text("KEYBOARD_TEXT_PASTE");
    rt.key(app_chord('v'));
    rt.key(Key::Text("_NEXT".into()).into());
    wait(rt, |s| terminal_has(s, &first, "KEYBOARD_TEXT_PASTE_NEXT"))
        .context("The standard paste shortcut should send text before later terminal input")?;

    clipboard.set_text("ABANDONED_CLIPBOARD_TEXT");
    rt.key(app_chord('v'));
    tap(rt, &format!("block/{}", second.block))?;
    wait(rt, |s| terminal_has(s, &second, "SECOND_CLIPBOARD_READY"))?;
    rt.key(Key::Text("INPUT_AFTER_ABANDONED_PASTE".into()).into());
    wait(rt, |s| {
        terminal_has(s, &second, "INPUT_AFTER_ABANDONED_PASTE")
    })?;
    ensure!(
        !terminal_has(&rt.state, &second, "ABANDONED_CLIPBOARD_TEXT"),
        "The standard paste followed a tab switch to the new terminal"
    );
    tap(rt, &format!("block/{}", first.block))?;
    wait(rt, |s| terminal_has(s, &first, "KEYBOARD_TEXT_PASTE_NEXT"))?;
    ensure!(
        !terminal_has(&rt.state, &first, "ABANDONED_CLIPBOARD_TEXT"),
        "The standard paste arrived after its terminal was left"
    );

    let png = ClipboardImage::from_png(fs::read(image)?).context("PNG fixture")?;
    clipboard.set_content(ClipboardContent::default().with_image(png));
    rt.key(terminal_control_key('v'));
    wait(rt, |s| {
        terminal_has(s, &first, "collie-image-") && terminal_has(s, &first, ".png")
    })
    .context("Ctrl-V should paste the staged host path into its original terminal")?;
    let first_path_count = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("First terminal")?
        .contents()
        .matches("collie-image-")
        .count();
    ensure!(first_path_count == 1);

    fs::write(&gate, "pause the second upload")?;
    rt.key(terminal_control_key('v'));
    wait(rt, |_| gate.with_extension("ready").is_file())?;
    let has_status = |rt: &Runtime<State>, message| {
        rt.elements().iter().any(|node| {
            node.role == "status" && node.text.as_deref() == Some(message) && node.visible[2] > 0.0
        })
    };
    ensure!(
        has_status(rt, "Saving image on Rex…"),
        "Collie gave no visible feedback for an image still uploading"
    );
    screenshot(rt, &dir.join("clipboard-saving.png"))?;
    rt.key(Key::Text("INPUT_WHILE_UPLOADING".into()).into());
    wait(rt, |s| terminal_has(s, &first, "INPUT_WHILE_UPLOADING"))
        .context("A stalled upload must leave the input lane available")?;
    rt.update(|s, tx| s.open_terminal(&second, tx));
    wait(rt, |s| terminal_has(s, &second, "SECOND_CLIPBOARD_READY"))?;
    ensure!(
        !has_status(rt, "Saving image on Rex…"),
        "The upload indicator followed the user into another terminal"
    );
    fs::write(gate.with_extension("release"), "continue")?;
    wait(rt, |_| {
        fs::read_dir(&directory).is_ok_and(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("collie-image-")
                })
                .count()
                == 2
        })
    })?;
    for _ in 0..14 {
        step(rt);
        ensure!(
            !terminal_has(&rt.state, &second, "collie-image-"),
            "A completed paste went to the replacement terminal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    rt.update(|s, tx| s.open_terminal(&first, tx));
    wait(rt, |s| terminal_has(s, &first, "INPUT_WHILE_UPLOADING"))?;
    ensure!(
        rt.state
            .snapshot
            .frame
            .as_ref()
            .context("Returning to first terminal")?
            .contents()
            .matches("collie-image-")
            .count()
            == first_path_count,
        "A completed paste wrote into a terminal the user had left"
    );
    let epoch = rt.state.snapshot.connection_epoch;
    ensure!(
        rt.state.selection_request > 0,
        "The fixture must make explicit selections before reconnecting"
    );
    tap(rt, "connection-details")?;
    tap(rt, "connection-reconnect")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch && terminal_has(s, &first, "INPUT_WHILE_UPLOADING")
    })?;
    tap(rt, "connection-close")?;
    tap(rt, "terminal")?;
    rt.key(terminal_control_key('v'));
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == first
                && frame
                    .contents()
                    .replace('\n', "")
                    .matches("collie-image-")
                    .count()
                    == first_path_count + 1
        })
    })
    .context("A new clipboard image should paste into the original, reconnected Rex terminal")?;
    screenshot(rt, &dir.join("clipboard-after-reconnect.png"))?;

    let mut hq = None;
    rt.update(|s, _| hq = s.hq_worker.take());
    step(rt);
    let size = rt.state.terminal_size;
    let viewport = rt
        .presented("terminal-viewport")
        .context("Terminal bounds")?
        .0;
    rt.key(terminal_control_key('v'));
    step(rt);
    step(rt);
    ensure!(
        has_status(rt, "Pasting an image needs the HQ connection to Rex.")
            && rt.state.terminal_size == size
            && rt
                .presented("terminal-viewport")
                .context("Terminal bounds after error")?
                .0
                == viewport,
        "An unavailable upload should explain the error without resizing the live terminal"
    );
    screenshot(rt, &dir.join("clipboard-hq-unavailable.png"))?;
    rt.update(|s, _| s.hq_worker = hq.take());
    step(rt);
    println!(
        "PASS Ctrl-V preserves ordinary input and stages an image without blocking or redirecting terminal input"
    );
    Ok(())
}
