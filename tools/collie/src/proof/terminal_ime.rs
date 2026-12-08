use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rune::{Ime, Key, Runtime};
use serde::Deserialize;

use super::{
    active_composer_draft, active_composer_text, focused, laptop_scale, screenshot, step, tap,
    visible_controls, wait, wait_through_reconnect,
};
use crate::State;
use crate::command_ui::CommandView;

const DRAFT_SCOPE: &str = "phone-rex-test";
const FIRST_DRAFT: &str = "Keep this with the first terminal";
const SECOND_DRAFT: &str = "次の質問について";

pub(crate) fn deliver(rt: &mut Runtime<State>, event: Ime) -> bool {
    let mut handled = false;
    rt.update(|s, tx| handled = crate::terminal::ime::event(s, &event, tx));
    step(rt);
    handled
}

pub(crate) fn preedit(rt: &mut Runtime<State>, text: &str) -> bool {
    deliver(
        rt,
        Ime::Preedit(text.into(), Some((text.len(), text.len())), Vec::new()),
    )
}

pub(crate) fn commit(rt: &mut Runtime<State>, text: &str) -> bool {
    preedit(rt, "");
    deliver(rt, Ime::Commit(text.into()))
}

#[derive(Deserialize)]
struct Pane {
    block: String,
    bytes: PathBuf,
}

fn select(rt: &mut Runtime<State>, pane: &Pane) -> Result<()> {
    tap(rt, &format!("terminal-tab/{}", pane.block))?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == pane.block && frame.contents().contains("IME_FIXTURE_READY")
        })
    })
}

fn read(pane: &Pane) -> Vec<u8> {
    std::fs::read(&pane.bytes).unwrap_or_default()
}

pub(super) fn prove(rt: &mut Runtime<State>, directory: &Path, fixture: &str) -> Result<()> {
    let [first, second]: [Pane; 2] = serde_json::from_str(fixture)?;
    wait(rt, |s| s.snapshot.frame.is_some())?;
    if std::env::var_os("COLLIE_REOPEN_TERMINAL_DRAFTS").is_some() {
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        rt.update(|s, _| {
    CommandView::restore_connection_state(s, "other-rex-test".into(), false);
});
        select(rt, &first)?;
        ensure!(
            active_composer_text(&rt.state).is_empty(),
            "A different Rex server restored a draft"
        );
        rt.update(|s, _| {
    CommandView::restore_connection_state(s, DRAFT_SCOPE.into(), false);
});
        ensure!(active_composer_text(&rt.state) == FIRST_DRAFT);
        select(rt, &second)?;
        ensure!(active_composer_text(&rt.state) == SECOND_DRAFT);
        println!(
            "PASS a fresh Collie process restores each unsent terminal draft only for its Rex connection"
        );
        return Ok(());
    }
    rt.update(|s, _| {
    CommandView::restore_connection_state(s, DRAFT_SCOPE.into(), false);
});
    select(rt, &first)?;
    laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    let composed = "日本語 e\u{301} 🧪";
    ensure!(preedit(rt, "にほんご"));
    visible_controls(rt, &["terminal-ime-preedit", "terminal-live-cursor"])?;
    ensure!(read(&first).is_empty() && read(&second).is_empty());
    screenshot(rt, &directory.join("terminal-composing-at-caret-125.png"))?;
    ensure!(commit(rt, composed));
    wait(rt, |_| read(&first) == composed.as_bytes())?;
    ensure!(rt.find("terminal-ime-preedit").is_none());

    ensure!(preedit(rt, "Old input"));
    select(rt, &second)?;
    ensure!(rt.find("terminal-ime-preedit").is_none());
    // Even returning to the same pane creates a new input visit.
    select(rt, &first)?;
    ensure!(commit(rt, "STALE"));
    rt.key(Key::Text("z".into()).into());
    wait(rt, |_| read(&first).ends_with(b"z"))?;
    ensure!(read(&first) == format!("{composed}z").as_bytes());
    ensure!(read(&second).is_empty());

    select(rt, &second)?;
    visible_controls(rt, &["terminal-ime-fallback"])
        .context("A focused application with a hidden caret still supports composition")?;
    ensure!(preedit(rt, "かな"));
    visible_controls(rt, &["terminal-ime-preedit"])?;
    screenshot(
        rt,
        &directory.join("terminal-composing-with-hidden-caret-125.png"),
    )?;
    ensure!(commit(rt, "仮名"));
    wait(rt, |_| read(&second) == "仮名".as_bytes())?;

    ensure!(preedit(rt, "Discard this"));
    ensure!(deliver(rt, Ime::Disabled));
    ensure!(rt.find("terminal-ime-preedit").is_none());
    ensure!(deliver(rt, Ime::Commit("🙂".into())));
    wait(rt, |_| read(&second) == "仮名🙂".as_bytes())?;
    let epoch = rt.state.snapshot.connection_epoch;
    tap(rt, "connection-details")?;
    tap(rt, "connection-reconnect")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.block == second.block)
    })?;
    tap(rt, "connection-close")?;
    tap(rt, "terminal")?;
    ensure!(deliver(rt, Ime::Commit("復帰".into())));
    wait(rt, |_| read(&second) == "仮名🙂復帰".as_bytes())?;
    ensure!(read(&first) == format!("{composed}z").as_bytes());
    laptop_scale(rt, false);
    rt.set_viewport((320.0, 680.0), 1.0);
    step(rt);
    let started = std::time::Instant::now();
    let touch = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
        let (x, y) = rt
            .find(key)
            .with_context(|| format!("Touch control {key}"))?;
        let now = started.elapsed().as_secs_f64();
        rt.touch(1, rune::TouchPhase::Started, x, y, now);
        rt.touch(1, rune::TouchPhase::Ended, x, y, now + 0.05);
        step(rt);
        Ok(())
    };
    touch(rt, "compact-terminal-input")?;
    rt.set_keyboard_inset(250.0);
    step(rt);
    let draft = "作業メモ";
    rt.ime(Ime::Commit(draft.into()));
    step(rt);
    ensure!(active_composer_text(&rt.state) == draft);
    touch(rt, "compact-terminal-keys")?;
    screenshot(rt, &directory.join("terminal-touch-keys-with-ime.png"))?;
    ensure!(
        focused(rt, "compact-terminal-input"),
        "Opening special keys should keep the soft keyboard focused on the composer"
    );
    let mut expected = read(&second);
    for (key, bytes) in [
        ("escape", &b"\x1b"[..]),
        ("tab", &b"\t"[..]),
        ("up", &b"\x1b[A"[..]),
        ("down", &b"\x1b[B"[..]),
        ("left", &b"\x1b[D"[..]),
        ("right", &b"\x1b[C"[..]),
        ("c", &b"\x03"[..]),
    ] {
        let control = format!("compact-special-key/{key}");
        visible_controls(rt, &[&control])?;
        touch(rt, &control)?;
        expected.extend_from_slice(bytes);
        wait(rt, |_| read(&second) == expected)
            .with_context(|| format!("Touch key {key} did not deliver the expected PTY bytes"))?;
        ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == draft);
    }
    touch(rt, "compact-terminal-control-keys")?;
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == draft);
    for (key, byte) in [
        ("a", 1), ("c", 3), ("d", 4), ("e", 5), ("l", 12), ("r", 18),
        ("u", 21), ("w", 23), ("z", 26),
    ] {
        let control = format!("compact-special-key/{key}");
        visible_controls(rt, &[&control])?;
        touch(rt, &control)?;
        expected.push(byte);
        wait(rt, |_| read(&second) == expected)
            .with_context(|| format!("Touch Ctrl+{key} did not reach the active PTY"))?;
        ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == draft);
    }
    screenshot(rt, &directory.join("terminal-touch-control-keys-with-ime.png"))?;
    touch(rt, "compact-terminal-control-keys")?;
    touch(rt, "compact-terminal-navigation-keys")?;
    for (key, bytes) in [
        ("home", &b"\x1b[H"[..]),
        ("end", &b"\x1b[F"[..]),
        ("page-up", &b"\x1b[5~"[..]),
        ("page-down", &b"\x1b[6~"[..]),
    ] {
        let control = format!("compact-special-key/{key}");
        visible_controls(rt, &[&control])?;
        touch(rt, &control)?;
        expected.extend_from_slice(bytes);
        wait(rt, |_| read(&second) == expected)
            .with_context(|| format!("Touch navigation key {key} did not reach the active PTY"))?;
        ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == draft);
    }
    screenshot(rt, &directory.join("terminal-touch-navigation-keys-with-ime.png"))?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    crate::system_back::dispatching(true);
    rt.key(Key::Escape.into());
    step(rt);
    crate::system_back::dispatching(false);
    ensure!(
        rt.find("compact-special-keys").is_none(),
        "Android Back should close the open Keys panel"
    );
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == draft);
    ensure!(read(&second) == expected, "Android Back reached the terminal");
    screenshot(rt, &directory.join("terminal-keys-dismissed-by-back.png"))?;
    touch(rt, "compact-terminal-keys")?;
    visible_controls(rt, &["compact-special-key/tab"])?;
    touch(rt, "terminal")?;
    rt.key(Key::Escape.into());
    expected.push(0x1b);
    wait(rt, |_| read(&second) == expected)
        .context("Physical Escape should reach the terminal with the Keys panel open")?;
    visible_controls(rt, &["compact-special-key/tab"])?;
    touch(rt, "compact-terminal-input")?;
    touch(rt, "compact-terminal-send")?;
    expected.extend_from_slice(draft.as_bytes());
    expected.push(b'\r');
    wait(rt, |s| read(&second) == expected && active_composer_text(s).is_empty())
        .context("The composer should send once to the active PTY")?;
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state).is_empty(),
        "Sending an ordinary draft should clear it and keep composer focus"
    );
    let pending = "かきかけ";
    rt.ime(Ime::Preedit(pending.into(), None, Vec::new()));
    step(rt);
    ensure!(active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing));
    touch(rt, "compact-terminal-send")?;
    expected.extend_from_slice(pending.as_bytes());
    expected.push(b'\r');
    wait(rt, |s| read(&second) == expected && active_composer_text(s).is_empty())
        .context("Send should finish the visible composition before submitting the line")?;
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state).is_empty(),
        "Sending an active composition should clear it and restore composer focus"
    );

    let landscape_draft = "回転しても残るメモ";
    rt.ime(Ime::Commit(landscape_draft.into()));
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    step(rt);
    visible_controls(rt, &["compact-terminal-input", "compact-terminal-send", "new-terminal"])?;
    ensure!(rt.find(&format!("terminal-tab/{}", second.block)).is_none());
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == landscape_draft);
    touch(rt, "compact-terminal-control-keys")?;
    rt.set_viewport((840.0, 360.0), 1.0);
    step(rt);
    visible_controls(rt, &["mobile-sessions", "compact-terminal-send", "compact-special-key/d"])?;
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == landscape_draft);
    touch(rt, "compact-special-key/d")?;
    expected.push(4);
    wait(rt, |_| read(&second) == expected).context("Ctrl+D in the landscape shortcut strip")?;
    screenshot(rt, &directory.join("terminal-landscape-live-composer.png"))?;
    rt.set_viewport((320.0, 680.0), 1.0);
    rt.set_keyboard_inset(250.0);
    step(rt);
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == landscape_draft);
    touch(rt, "compact-terminal-send")?;
    expected.extend_from_slice(landscape_draft.as_bytes());
    expected.push(b'\r');
    wait(rt, |_| read(&second) == expected)
        .context("Rotating back and sending should reach the same live terminal")?;

    let second_draft = "次の質問";
    rt.ime(Ime::Commit(second_draft.into()));
    let unfinished = "について";
    rt.ime(Ime::Preedit(unfinished.into(), None, Vec::new()));
    step(rt);
    ensure!(active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing));
    select(rt, &first)?;
    ensure!(
        active_composer_text(&rt.state).is_empty(),
        "A different terminal must start with its own draft"
    );
    touch(rt, "compact-terminal-input")?;
    let first_draft = FIRST_DRAFT;
    rt.ime(Ime::Commit(first_draft.into()));
    step(rt);
    select(rt, &second)?;
    ensure!(
        active_composer_text(&rt.state) == format!("{second_draft}{unfinished}"),
        "Switching back should restore the second terminal's unsent draft and its finished composition"
    );
    select(rt, &first)?;
    ensure!(
        active_composer_text(&rt.state) == first_draft,
        "Switching back should restore the first terminal's unsent draft"
    );
    ensure!(read(&second) == expected);
    ensure!(read(&first) == format!("{composed}z").as_bytes());
    touch(rt, "compact-terminal-input")?;
    rt.ime(Ime::Preedit("do not save preedit".into(), None, Vec::new()));
    step(rt);
    ensure!(active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing));
    println!(
        "PASS composed UTF-8 and touch keys reach only the focused Rex visit, and unsent drafts stay with their terminals"
    );
    if let Some(path) = std::env::var_os("COLLIE_TERMINAL_DRAFT_CRASH_READY") {
        std::fs::write(path, b"ready")?;
        std::thread::sleep(std::time::Duration::from_secs(15));
        anyhow::bail!("The draft process exit fixture did not stop Collie");
    }
    Ok(())
}
