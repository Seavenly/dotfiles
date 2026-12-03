use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use collie::backend::Target;
use rune::{Key, Runtime};

use super::{palette_chord, screenshot, step, tap, terminal_prefix_chord, wait};
use crate::{State, ui};

#[derive(serde::Deserialize)]
struct Fixture {
    anchor: Target,
    plain: Target,
    checkout: String,
    root: PathBuf,
    mode: String,
}

fn live(s: &State, target: &Target) -> bool {
    s.snapshot
        .frame
        .as_ref()
        .is_some_and(|frame| &frame.target == target)
}

fn feedback(rt: &mut Runtime<State>, expected: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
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
    bail!("Missing terminal feedback: {expected}")
}

fn prefix(rt: &mut Runtime<State>) {
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("g".into()).into());
    step(rt);
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.hq_worker.is_some() && ui::terminal_for(s, &fixture.anchor).is_some()
    })?;
    tap(rt, &format!("block/{}", fixture.anchor.block))?;
    wait(rt, |s| live(s, &fixture.anchor))?;
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;

    let window = ui::terminal_for(&rt.state, &fixture.anchor)
        .and_then(|block| block.window_id.clone())
        .context("The source pane has no Rex window")?;
    let locate = |s: &State| {
        let space = s
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == fixture.anchor.session)?;
        space
            .blocks
            .iter()
            .find(|block| {
                block.label == "lazygit" && block.window_id.as_deref() == Some(window.as_str())
            })
            .map(|block| Target {
                session: space.session_id.clone(),
                block: block.block_id.clone(),
            })
    };
    if fixture.mode == "delayed" {
        rt.key(palette_chord());
        step(rt);
        rt.paste("lazygit");
        step(rt);
        ensure!(rt.find("palette-command/lazygit").is_some());
        rt.key(Key::Enter.into());
        wait(rt, |_| fixture.root.join("lazygit-started").is_file())?;
        rt.paste("GIT_1");
        wait(rt, |s| {
            live(s, &fixture.anchor)
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.contents().contains("GIT_1"))
        })?;
        std::fs::File::create(fixture.root.join("lazygit-release"))?;
        feedback(rt, "lazygit opened in the split")?;
        rt.paste("\rGIT_2");
        wait(rt, |s| {
            live(s, &fixture.anchor)
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.contents().contains("GIT_2"))
        })?;
        wait(rt, |s| locate(s).is_some())
            .context("The delayed split did not appear in the original tab")?;
        let new = locate(&rt.state).expect("Wait confirmed the exact split");
        tap(rt, &format!("split-pane/{}", new.block))?;
    } else {
        prefix(rt);
        if fixture.mode == "missing" {
            feedback(rt, "lazygit is unavailable on the Rex host.")?;
            ensure!(locate(&rt.state).is_none() && live(&rt.state, &fixture.anchor));
            println!(
                "PASS missing lazygit leaves the exact Rex pane selected and creates no split"
            );
            return Ok(());
        }
    }
    wait(rt, |s| {
        locate(s).is_some_and(|target| {
            ui::terminal_for(s, &target).is_some_and(|block| block.cwd == fixture.checkout)
                && live(s, &target)
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.contents().contains("No changed"))
        })
    })
    .with_context(|| {
        format!(
            "The lazygit UI did not open in the source pane's exact Git worktree. Selected {:?}, expected {:?}, frame {:?}",
            rt.state.snapshot.selected,
            locate(&rt.state),
            rt.state.snapshot.frame.as_ref().map(|frame| frame.contents()),
        )
    })?;
    screenshot(rt, &dir.join("lazygit-in-split.png"))?;
    tap(rt, "pane-zoom")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("Commits"))
    })
    .context("lazygit did not reflow when the pane zoomed")?;
    screenshot(rt, &dir.join("lazygit-zoomed.png"))?;
    tap(rt, "pane-zoom")?;
    println!("PASS real lazygit opens in the existing Rex tab at the linked worktree root");
    if fixture.mode == "delayed" {
        println!(
            "PASS delayed lazygit leaves input in the original terminal and stays available in its split"
        );
    }

    tap(rt, &format!("block/{}", fixture.plain.block))?;
    wait(rt, |s| live(s, &fixture.plain))?;
    tap(rt, "terminal")?;
    prefix(rt);
    feedback(rt, "This terminal is not in a Git checkout.")?;
    ensure!(
        live(&rt.state, &fixture.plain),
        "Opening lazygit outside Git moved terminal focus"
    );
    println!("PASS lazygit explains a non-Git terminal without moving it");
    Ok(())
}
