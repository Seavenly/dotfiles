//! Sample every presented frame of the keyboard accessory transition. A
//! settled screenshot cannot detect a one-frame excursion under the IME.
use super::{active_composer_text, capture_presented, focused, poll};
use crate::{State, ui};
use anyhow::{Context, Result, ensure};
use rune::{Env, Ime, Runtime, TouchPhase, render::cpu_boot};
use std::{io::Write, path::Path, sync::Arc};

const DRAFT: &str = "Keep this unsent text in place.";
const EDIT: &str = "compact-terminal-input-viewport";
const KEYS: &str = "compact-terminal-keys";

fn rect(rt: &Runtime<State>, name: &str) -> Result<[f32; 4]> {
    rt.presented(name)
        .map(|p| p.0)
        .with_context(|| format!("Missing {name}"))
}

fn touch(rt: &mut Runtime<State>, key: &str, time: &mut f64) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Missing target {key}"))?;
    rt.touch(1, TouchPhase::Started, x, y, *time);
    rt.frame(1.0 / 60.0);
    *time += 0.05;
    rt.touch(1, TouchPhase::Ended, x, y, *time);
    *time += 0.1;
    rt.frame(1.0 / 60.0);
    Ok(())
}

pub(super) fn run(mut state: State, dir: &Path) -> Result<()> {
    // The rotating working arc needs GPU rendering. Finish just this demo
    // task so we can capture the actual animated frames with the CPU renderer.
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    let size = (412.0, 800.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        on_key: Some(crate::client_key),
        poll: Some(poll),
        ..rune::AppSpec::new("Composer motion", size, crate::init, |s, cx| {
            ui::view_for_device(s, cx, true)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);
    rt.frame(1.0 / 60.0);
    let mut time = 0.;
    touch(&mut rt, "compact-terminal-input", &mut time)?;
    rt.ime(Ime::Commit(DRAFT.into()));
    rt.frame(1.0 / 60.0);
    let mut log = std::fs::File::create(dir.join("frames.csv"))?;
    writeln!(
        log,
        "case,toggle,frame,editor_y,editor_h,field_y,send_y,sheet_y,keys_y,terminal_h"
    )?;
    let mut failures = Vec::new();
    for (case, width, inset, reduced, expanded) in [
        ("folded", 412., 440., false, false),
        ("full", 390., 0., false, false),
        ("short", 320., 620., false, false),
        ("regular", 600., 0., false, false),
        ("inline", 760., 620., false, false),
        ("unfolded", 932., 436., false, false),
        ("expanded", 412., 440., false, true),
        ("reduced", 412., 440., true, false),
    ] {
        rt.set_system_reduced_motion(reduced);
        rt.set_viewport((width, 800.), 1.);
        rt.set_keyboard_inset(inset);
        rt.frame(1.0 / 60.0);
        if expanded {
            touch(&mut rt, "expand-terminal-draft", &mut time)?;
        }
        for _ in 0..22 {
            rt.frame(1.0 / 60.0);
        }
        for toggle in ["open", "close", "reverse"] {
            let reversing = toggle == "reverse";
            if reversing && case != "folded" {
                continue;
            }
            let mut samples = Vec::new();
            let terminal_before = rect(&rt, "terminal-viewport")?;
            let is_sheet = rt.find("draft-sheet-dock").is_some();
            let mut sheet_tops = Vec::new();
            for frame in 0..=20 {
                if frame == 1 || (reversing && frame == 5) {
                    touch(&mut rt, KEYS, &mut time)?;
                } else if frame > 0 {
                    rt.frame(1.0 / 60.0);
                }
                let edit = rect(&rt, EDIT)?;
                let field = rect(&rt, "compact-terminal-input")?;
                let action = rect(&rt, "compact-terminal-send")?;
                let sheet = rect(&rt, "compact-composer")?;
                let keys = rt.presented("compact-keys-scroll").map_or(-1., |p| p.0[1]);
                let terminal = rect(&rt, "terminal-viewport")?;
                writeln!(
                    log,
                    "{case},{toggle},{frame},{},{},{},{},{},{keys},{}",
                    edit[1], edit[3], field[1], action[1], sheet[1], terminal[3]
                )?;
                samples.push((edit[1], field[1], action[1]));
                sheet_tops.push(sheet[1]);
                if is_sheet {
                    let slot = rect(&rt, "draft-keys-slot")?;
                    ensure!(
                        slot[1] + slot[3] <= edit[1] + 0.5,
                        "Keys clip overlaps editor in {case} {toggle} frame {frame}"
                    );
                    ensure!(
                        terminal == terminal_before,
                        "The folded sheet resized the terminal"
                    );
                }
                ensure!(
                    action[1] + action[3] <= 800.5 - inset,
                    "Send went under the keyboard in {case} {toggle} frame {frame}: {action:?}"
                );
                if matches!(
                    case,
                    "folded" | "expanded" | "regular" | "short" | "unfolded"
                ) && matches!(frame, 0 | 1 | 5 | 16)
                {
                    capture_presented(
                        &mut rt,
                        &dir.join(format!("{case}-{toggle}-{frame:02}.png")),
                    )?;
                }
            }
            if is_sheet && !expanded {
                if reversing {
                    ensure!(
                        sheet_tops[4] < sheet_tops[0] && sheet_tops[0] == sheet_tops[20],
                        "A second tap during reveal must return the sheet to rest"
                    );
                } else if reduced {
                    ensure!(
                        sheet_tops[1] == sheet_tops[20],
                        "Reduced motion should settle immediately"
                    );
                } else {
                    ensure!(
                        (sheet_tops[1] - sheet_tops[0]).abs() > 0.5
                            && (sheet_tops[1] - sheet_tops[20]).abs() > 0.5,
                        "Keep a smooth handle reveal for {case} {toggle}"
                    );
                }
            }
            let first = samples[0];
            let last = samples[20];
            ensure!(
                (last.2 - first.2).abs() <= 0.5,
                "Send moved in {case} {toggle}"
            );
            if !expanded {
                ensure!(
                    (last.0 - first.0).abs() <= 0.5,
                    "The input row moved in {case} {toggle}"
                );
            }
            for (frame, &(edit, field, send)) in samples.iter().enumerate() {
                if !has_no_overshoot(edit, first.0, last.0)
                    || !has_no_overshoot(field, first.1, last.1)
                    || !has_no_overshoot(send, first.2, last.2)
                {
                    failures.push(format!(
                        "{case} {toggle} frame {frame}: {first:?} -> {:?} -> {last:?}",
                        samples[frame]
                    ));
                    break;
                }
            }
            ensure!(
                focused(&rt, "compact-terminal-input") && active_composer_text(&rt.state) == DRAFT,
                "Lost draft or focus during {case} {toggle}"
            );
            ensure!(
                (rt.state.compact_terminal_keys != ui::TerminalKeys::Closed) == (toggle == "open"),
                "Toggle failed in {case}"
            );
        }
        if expanded {
            touch(&mut rt, "collapse-terminal-draft", &mut time)?;
        }
    }
    ensure!(
        failures.is_empty(),
        "Keys moved the editor outside its endpoints: {}",
        failures.join("; ")
    );
    check_long_draft(&mut rt, dir, &mut time)?;
    println!("PASS Keys opens and closes without moving the composer past its endpoints");
    Ok(())
}

fn has_no_overshoot(value: f32, first: f32, last: f32) -> bool {
    (first.min(last) - 0.5..=first.max(last) + 0.5).contains(&value)
}

// A one-line draft can look perfect while a multiline caret ends up several
// rows below the keyboard. Keep the same live edit through each transition.
fn check_long_draft(rt: &mut Runtime<State>, dir: &Path, time: &mut f64) -> Result<()> {
    let mut log = std::fs::File::create(dir.join("draft.csv"))?;
    writeln!(
        log,
        "case,frame,viewport_y,viewport_h,last_row_bottom,visible_bottom"
    )?;
    rt.set_system_reduced_motion(false);
    settle(rt);
    let pasted = (1..=26)
        .map(|n| format!("\n{n}. Last line stays easy to edit here"))
        .collect::<String>();
    let expected = format!("{DRAFT}{pasted}");
    rt.ime(Ime::Commit(pasted.into()));
    settle(rt);
    for (case, key) in [
        ("expand", "expand-terminal-draft"),
        ("open-keys", KEYS),
        ("close-keys", KEYS),
        ("hide-ime", ""),
        ("show-ime", ""),
        ("collapse", "collapse-terminal-draft"),
    ] {
        for frame in 0..=20 {
            if frame == 1 && !key.is_empty() {
                touch(rt, key, time)?;
            } else if frame > 0 {
                if key.is_empty() {
                    let t = (frame as f32 / 14.).min(1.);
                    rt.set_keyboard_inset(440. * if case == "show-ime" { t } else { 1. - t });
                }
                rt.frame(1.0 / 60.0);
            }
            let field = input(rt)?;
            let viewport = rect(rt, EDIT)?;
            // Rune reports caret in resting layout coordinates. The painted
            // bottom of this input follows the last row throughout the tween.
            let bottom = field.rect[1] + field.rect[3];
            let edge = field.visible[1] + field.visible[3];
            writeln!(
                log,
                "{case},{frame},{},{},{bottom},{edge}",
                viewport[1], viewport[3]
            )?;
            if matches!(frame, 1 | 5 | 16) {
                capture_presented(rt, &dir.join(format!("draft-{case}-{frame:02}.png")))?;
            }
            ensure!(
                bottom <= edge + 1.0,
                "Lost last row in {case} frame {frame}: {bottom} > {edge}"
            );
        }
        check_caret(rt, case)?;
    }
    // Exercise a detached scroll position as well. Walk back through the
    // draft, then down into a line the narrower viewport would otherwise hide.
    touch(rt, "expand-terminal-draft", time)?;
    settle(rt);
    for key in std::iter::repeat_n(rune::Key::Up, 15).chain(std::iter::repeat_n(rune::Key::Down, 8))
    {
        // A 20 Hz key repeat moves one line per event while the view
        // continues rendering at 60 Hz, including idle frames between keys.
        let before = input(rt)?.edit_range;
        rt.key(key.into());
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        ensure!(
            input(rt)?.edit_range != before,
            "Arrow did not move the draft caret"
        );
    }
    let selection = input(rt)?.edit_range.context("Interior selection")?;
    ensure!(selection[0] > 0 && selection[1] < expected.len());
    for (case, key) in [
        ("middle-keys", KEYS),
        ("middle-unkeys", KEYS),
        ("middle-collapse", "collapse-terminal-draft"),
        ("middle-expand", "expand-terminal-draft"),
    ] {
        touch(rt, key, time)?;
        settle(rt);
        capture_presented(rt, &dir.join(format!("draft-{case}.png")))?;
        check_caret(rt, case)?;
        ensure!(input(rt)?.edit_range == Some(selection));
    }
    rt.ime(Ime::Preedit("日本".into(), Some((3, 3)), Vec::new()));
    for (case, width, height) in [
        ("preedit-wide", 932., 364.),
        ("preedit-narrow", 320., 180.),
        ("preedit-back", 412., 360.),
    ] {
        rt.set_viewport((width, 800.), 1.);
        rt.set_keyboard_inset(800. - height);
        settle(rt);
        capture_presented(rt, &dir.join(format!("draft-{case}.png")))?;
        ensure!(super::active_composer_draft(&rt.state).is_some_and(rune::TextEdit::is_composing));
        check_caret(rt, case)?;
    }
    let mut committed = expected;
    committed.insert_str(selection[1], "日本");
    rt.ime(Ime::Commit("日本".into()));
    settle(rt);
    ensure!(active_composer_text(&rt.state) == committed);
    check_short_keys(rt, dir, time)?;
    ensure!(active_composer_text(&rt.state) == committed);
    println!(
        "PASS multiline editing keeps the active line visible through sheet, Keys and keyboard changes"
    );
    Ok(())
}

fn check_short_keys(rt: &mut Runtime<State>, dir: &Path, time: &mut f64) -> Result<()> {
    touch(rt, KEYS, time)?;
    settle(rt);
    rt.update(|_, tx| {
        tx.scroll_to_x("compact-keys-scroll", 1800.);
        tx.instant();
    });
    rt.frame(1.0 / 60.0);
    touch(rt, "reorder-sheet-keys", time)?;
    for height in [180, 160, 140, 125, 160] {
        rt.set_viewport((320., 800.), 1.);
        rt.set_keyboard_inset(800. - height as f32);
        settle(rt);
        super::visible_controls(rt, &["sheet-key-done", "compact-terminal-send", KEYS, EDIT])?;
        let keys = rect(rt, "compact-keys-scroll")?;
        let send = rect(rt, "compact-terminal-send")?;
        let edit = rect(rt, EDIT)?;
        ensure!(
            keys[1] + keys[3] <= send[1].min(edit[1]) + 0.5,
            "Reordering overlapped draft or Send at {height} points"
        );
        check_caret(rt, "short reorder")?;
    }
    rt.update(|_, tx| {
        tx.scroll_to_x("compact-keys-scroll", 0.);
        tx.instant();
    });
    rt.frame(1.0 / 60.0);
    touch(rt, "compact-special-key/tab", time)?;
    settle(rt);
    capture_presented(rt, &dir.join("draft-short-reorder.png"))?;
    super::visible_controls(
        rt,
        &[
            "sheet-key-done",
            "sheet-key-first",
            "compact-special-key/tab",
        ],
    )?;
    touch(rt, "sheet-key-first", time)?;
    settle(rt);
    ensure!(
        rt.state
            .command
            .sheet_key_order()
            .first()
            .is_some_and(|first| first == "tab")
    );
    touch(rt, "sheet-key-done", time)?;
    settle(rt);
    ensure!(rt.find("sheet-key-done").is_none());
    check_caret(rt, "short keys")?;
    Ok(())
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
}

fn input(rt: &Runtime<State>) -> Result<rune::ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("compact-terminal-input") && !el.exiting)
        .context("Terminal input")
}

fn check_caret(rt: &Runtime<State>, case: &str) -> Result<()> {
    let field = input(rt)?;
    let caret = field.caret.context("Draft lost focus")?;
    let visible = field.visible;
    ensure!(
        caret[1] >= visible[1] - 1. && caret[1] + caret[3] <= visible[1] + visible[3] + 1.,
        "Caret outside {case}: {caret:?} vs {visible:?}"
    );
    Ok(())
}
