//! Fold and resume checks in the same live Rune tree as the terminal proof.
use anyhow::{Context, Result, ensure};
use rune::{Ime, Runtime, TouchPhase};
use std::path::Path;

use super::{
    accessibility_node, active_composer_draft, active_composer_text, android_back, focused,
    screenshot, step, tap, visible_controls,
};
use crate::State;

pub(super) fn continuity(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let selected = rt.state.snapshot.selected.clone();
    let text = active_composer_text(&rt.state).to_owned();
    let caret = active_composer_draft(&rt.state)
        .context("Draft before folding")?
        .focus;
    android_back(rt);
    ensure!(rt.find("collapse-terminal-draft").is_some());
    rt.window_focus(true);
    step(rt);
    let (x, y) = rt
        .find("collapse-terminal-draft")
        .context("Expanded handle")?;
    rt.touch(121, TouchPhase::Started, x, y, 4.0);
    rt.touch(121, TouchPhase::Moved, x, y + 80.0, 4.06);
    step(rt);
    ensure!(rt.state.draft_drag > 70.0);
    rt.window_focus(false);
    step(rt);
    let blurred_drag = rt.state.draft_drag;
    rt.window_focus(true);
    step(rt);
    rt.touch(121, TouchPhase::Ended, x, y + 80.0, 4.1);
    step(rt);
    let stale_close = rt.find("collapse-terminal-draft").is_none();
    rt.ime(Ime::Preedit("日本".into(), None, Vec::new()));
    step(rt);
    ensure!(active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing));
    rt.set_viewport((1000.0, 800.0), 1.0);
    rt.set_keyboard_inset(240.0);
    screenshot(rt, &dir.join("unfolded-composition.png"))?;
    let wide_focus =
        focused(rt, "compact-terminal-input") && rt.find("collapse-terminal-draft").is_some();
    let composing = active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing);
    rt.set_viewport((412.0, 800.0), 1.0);
    rt.set_keyboard_inset(440.0);
    step(rt);
    ensure!(
        blurred_drag == 0.0 && !stale_close && wide_focus && composing,
        "Interrupted drag {blurred_drag}, stale collapse {stale_close}, wide focus {wide_focus}, composing {composing}"
    );
    visible_controls(rt, &["collapse-terminal-draft", "compact-terminal-send"])?;
    ensure!(rt.state.snapshot.selected == selected && focused(rt, "compact-terminal-input"));
    rt.ime(Ime::Commit("日本".into()));
    step(rt);
    let mut expected = text;
    expected.insert_str(caret, "日本");
    ensure!(
        active_composer_text(&rt.state) == expected,
        "Only the original draft should receive the commit"
    );
    screenshot(rt, &dir.join("refolded-composition.png"))?;
    // Expanded editors own horizontal text selection, even at the edge.
    rt.touch(123, TouchPhase::Started, 8.0, 140.0, 4.3);
    rt.touch(123, TouchPhase::Moved, 100.0, 140.0, 4.4);
    step(rt);
    ensure!(
        rt.state.drawer_drag.is_none(),
        "A draft selection started a drawer gesture"
    );
    rt.touch(123, TouchPhase::Cancelled, 100.0, 140.0, 4.5);
    step(rt);
    rt.set_viewport((1000.0, 800.0), 1.0);
    rt.set_keyboard_inset(240.0);
    step(rt);
    let caret = active_composer_draft(&rt.state)
        .context("Unfolded caret")?
        .focus;
    expected.insert(caret, '\n');
    rt.key(rune::Key::Enter.into());
    step(rt);
    ensure!(
        active_composer_text(&rt.state) == expected,
        "Return changed meaning on unfold"
    );
    rt.set_viewport((412.0, 800.0), 1.0);
    rt.set_keyboard_inset(440.0);
    step(rt);
    android_back(rt);
    rt.set_keyboard_inset(0.0);
    step(rt);
    rt.touch(122, TouchPhase::Started, 8.0, 160.0, 5.0);
    rt.touch(122, TouchPhase::Moved, 94.0, 160.0, 5.05);
    step(rt);
    ensure!(rt.state.drawer_drag.is_some());
    rt.window_focus(false);
    step(rt);
    ensure!(rt.state.drawer_drag.is_none() && rt.find("compact-drawer").is_none());
    rt.window_focus(true);
    step(rt);
    rt.touch(122, TouchPhase::Ended, 94.0, 160.0, 5.2);
    step(rt);
    ensure!(rt.state.compact_drawer.is_none() && rt.state.snapshot.selected == selected);
    tap(rt, "mobile-sessions")?;
    rt.set_viewport((1000.0, 800.0), 1.0);
    step(rt);
    step(rt);
    ensure!(rt.state.compact_drawer.is_none() && rt.find("compact-drawer").is_none());
    rt.set_viewport((412.0, 800.0), 1.0);
    step(rt);
    step(rt);
    ensure!(active_composer_text(&rt.state) == expected && rt.state.snapshot.selected == selected);
    tap(rt, "compact-terminal-keys")?;
    let tree = rt.accessibility_json();
    for (key, name) in [
        ("escape", "Escape"),
        ("left", "Left arrow"),
        ("shift-enter", "Shift+Enter"),
    ] {
        let button = accessibility_node(&tree, &format!("compact-special-key/{key}"))
            .with_context(|| format!("Shortcut {key}"))?;
        ensure!(
            button["name"] == name,
            "Speakable key label expected for {key}: {button}"
        );
    }
    println!(
        "PASS interrupted touches, live composition across a fold, drawer cleanup and terminal key labels"
    );
    Ok(())
}

pub(super) fn unfold(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let selected = rt.state.snapshot.selected.clone();
    rt.window_focus(false);
    step(rt);
    // A departing client leaves a cover-sized grid behind. The new
    // Activity opens the same terminal as a preview, before any input.
    let target = selected.as_ref().context("No Rex terminal")?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut prior = runtime.block_on(super::Backend::connect(&socket))?;
    runtime.block_on(prior.take_size(target, 59, 29))?;
    super::wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| (frame.columns, frame.height()) == (59, 29))
    })?;
    runtime.block_on(prior.release())?;
    super::wait(rt, |s| !s.snapshot.terminal_owned_elsewhere)?;
    rt.update(|s, tx| assert!(!s.fit_on_focus(tx), "Inactive preview claimed the terminal"));
    rt.set_viewport((476., 800.), 1.);
    rt.window_focus(true);
    step(rt);
    rt.update(|s, _| s.last_hq_read = Some(0));
    let mut failed = Vec::new();
    let mut columns = None;
    for (stage, width, height, keyboard) in [
        ("cover", 476., 800., 0.),
        ("open", 932., 650., 0.),
        ("typing", 932., 650., 286.),
        ("narrow", 720., 650., 0.),
        ("restored", 932., 650., 0.),
        ("details", 932., 650., 0.),
        ("details-typing", 932., 650., 286.),
        ("dismissed", 932., 650., 0.),
        ("closed", 476., 800., 0.),
    ] {
        rt.set_viewport((width, height), 1.);
        rt.set_keyboard_inset(keyboard);
        step(rt);
        if (stage == "open" && rt.state.command.inspector())
            || matches!(stage, "details" | "dismissed")
        {
            tap(rt, "toggle-inspector")?;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            // Exercise the same foreground policy as the Android frame poll.
            rt.update(|s, tx| {
                s.fit_on_focus(tx);
            });
            step(rt);
            let s = &rt.state;
            if s.snapshot.frame.as_ref().is_some_and(|frame| {
                (frame.columns, frame.height()) == s.terminal_size
                    && frame
                        .contents()
                        .contains(&format!("{} x {}", frame.columns, frame.height()))
            }) || std::time::Instant::now() >= deadline
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        if width >= 720. {
            visible_controls(rt, &["toggle-sidebar", "toggle-inspector"])?;
        }
        screenshot(rt, &dir.join(format!("unfold-{stage}.png")))?;
        let s = &rt.state;
        let frame = s.snapshot.frame.as_ref().context("Grid")?;
        let grid = (frame.columns, frame.height());
        ensure!(
            frame
                .contents()
                .contains(&format!("{} x {}", grid.0, grid.1)),
            "Process did not receive the new size"
        );
        let sheet = rt.find("draft-sheet-dock").is_some();
        println!(
            "{stage} grid {grid:?} available {:?} focused {:?} interactive {} shared {} dock {sheet}",
            s.terminal_size,
            s.window_focused,
            s.snapshot.interactive,
            s.snapshot.terminal_owned_elsewhere
        );
        if stage == "open" {
            columns = Some(grid.0);
        }
        if grid != s.terminal_size
            || !sheet
            || (stage == "typing" && (grid.1 < 8 || Some(grid.0) != columns))
        {
            failed.push(stage);
        }
        ensure!(s.snapshot.selected == selected);
        match stage {
            "details" | "details-typing" => {
                visible_controls(rt, &["show-agent-usage", "draft-sheet-dock"])?;
                ensure!(
                    columns.is_some_and(|open| grid.0 < open),
                    "Details did not reclaim any columns"
                );
            }
            "restored" | "dismissed" => {
                ensure!(
                    Some(grid.0) == columns,
                    "Terminal did not recover its width"
                );
            }
            _ => {}
        }
    }
    ensure!(failed.is_empty(), "Unfold regressions: {failed:?}");
    Ok(())
}
