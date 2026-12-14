//! Run with COLLIE_TEST_ARCHIVE_RESUME_FOCUS=phone in test-hq-sessions.py.
use super::*;

fn touch(rt: &mut Runtime<State>, key: &str, time: f64) -> Result<()> {
    let (x, y) = rt.find(key).with_context(|| format!("Missing {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, time);
    rt.touch(1, rune::TouchPhase::Ended, x, y, time + 0.05);
    for _ in 0..4 {
        step(rt);
    }
    Ok(())
}

fn keyboard(rt: &mut Runtime<State>, open: bool) {
    rt.set_keyboard_inset(if open { 620.0 } else { 0.0 });
    for _ in 0..5 {
        step(rt);
    }
}

fn reachable(rt: &Runtime<State>, keys: &[&str]) -> Result<()> {
    visible_controls(rt, keys)?;
    for key in keys {
        let ([_, _, w, h], _) = rt.presented(key).context("Missing target")?;
        ensure!(w >= 43.99 && h >= 43.99, "Small target {key} at {w} by {h}");
    }
    Ok(())
}

pub(super) fn run(
    rt: &mut Runtime<State>,
    dir: &Path,
    agent: &str,
    ready: &Path,
    release: &Path,
) -> Result<()> {
    wait(rt, |s| s.archive.find_agent(agent).is_some())?;
    laptop_scale(rt, true);
    rt.set_viewport((536., 800.), 1.);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [256., 0., 24., 800.],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    for _ in 0..4 {
        step(rt);
    }
    ensure!(rt.zoom() == 1.25);
    touch(rt, "mobile-sessions", 1.)?;
    screenshot(rt, &dir.join("new-hinge.png"))?;
    reachable(rt, &["sidebar-new", "sidebar-archive-toggle"])?;
    touch(rt, "sidebar-new", 2.)?;
    screenshot(rt, &dir.join("new-menu.png"))?;
    reachable(rt, &["new-session", "new-agent", "new-shell"])?;
    touch(rt, "new-shell", 2.1)?;
    ensure!(rt.state.launch.shell && focused(rt, "launch-cwd"));
    android_back(rt);
    ensure!(
        !rt.state.launch.open,
        "Back should close an empty launch directly"
    );
    touch(rt, "sidebar-new", 2.5)?;
    touch(rt, "new-agent", 3.)?;
    screenshot(rt, &dir.join("new-agent.png"))?;
    reachable(rt, &["choose-shell", "launch-cwd", "launch-choose-repo"])?;
    touch(rt, "launch-prompt", 4.)?;
    let prompt = "First line. Longest line, wrap the narrow prompt and show the caret as I type.";
    rt.ime(rune::Ime::Commit(prompt.into()));
    step(rt);
    keyboard(rt, true);
    screenshot(rt, &dir.join("agent-keyboard.png"))?;
    reachable(rt, &["launch-start", "launch-cancel"])?;
    let field = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("launch-prompt"))
        .context("Missing first message")?;
    let caret = field.caret.context("Lost first message focus")?;
    ensure!(
        caret[1] >= field.visible[1] - 1.0
            && caret[1] + caret[3] <= field.visible[1] + field.visible[3] + 1.,
        "First message caret {caret:?} hidden at {:?}",
        field.visible
    );
    android_back(rt);
    screenshot(rt, &dir.join("confirm.png"))?;
    reachable(rt, &["launch-keep", "launch-discard"])?;
    rt.key(rune::KeyEvent {
        key: Key::Command('t'),
        mods: terminal_prefix_chord().mods,
    });
    step(rt);
    ensure!(
        !rt.state.launch.shell && rt.state.launch.discard_focus.is_some(),
        "A hidden launch shortcut fired behind the confirmation"
    );
    touch(rt, "launch-keep", 4.3)?;
    ensure!(
        rt.state.launch.prompt.text == prompt && focused(rt, "launch-prompt"),
        "Keep editing lost the first message or focus"
    );
    keyboard(rt, false);
    touch(rt, "launch-choose-repo", 5.)?;
    rt.ime(rune::Ime::Commit("/projects/alpha".into()));
    keyboard(rt, true);
    screenshot(rt, &dir.join("chooser-keyboard.png"))?;
    reachable(
        rt,
        &[
            "repo-picker-input",
            "repo-picker-close",
            "repo-picker-refresh",
        ],
    )?;
    ensure!(
        rt.elements().iter().any(|e| e
            .key
            .as_deref()
            .is_some_and(|k| k.starts_with("repo-picker-result/"))
            && e.visible[3] >= 43.99),
        "Missing a usable repository choice"
    );
    android_back(rt);
    ensure!(
        focused(rt, "launch-cwd") && rt.state.launch.prompt.text == prompt,
        "Back must restore the directory field and preserve the draft"
    );
    keyboard(rt, false);
    touch(rt, "launch-choose-repo", 5.3)?;
    rt.ime(rune::Ime::Commit("/projects/alpha".into()));
    keyboard(rt, true);
    touch(rt, "repo-picker-result//projects/alpha", 5.6)?;
    ensure!(
        focused(rt, "launch-name")
            && rt.state.launch.cwd.text == "/projects/alpha"
            && rt.state.launch.prompt.text == prompt,
        "Choosing a directory should preserve the draft and return to the launcher"
    );
    keyboard(rt, false);
    touch(rt, "choose-shell", 6.)?;
    touch(rt, "launch-cwd", 7.)?;
    keyboard(rt, true);
    screenshot(rt, &dir.join("shell-keyboard.png"))?;
    reachable(rt, &["launch-cwd", "launch-start", "launch-cancel"])?;
    let ([_, _, width, _], _) = rt.presented("launch-cwd").context("Missing path input")?;
    ensure!(width >= 120., "Working directory too narrow at {width}");
    android_back(rt);
    ensure!(rt.state.launch.discard_focus.is_some());
    android_back(rt);
    ensure!(
        rt.state.launch.prompt.text == prompt && focused(rt, "launch-cwd"),
        "Back from discard should keep the draft"
    );
    keyboard(rt, false);
    android_back(rt);
    touch(rt, "launch-discard", 7.3)?;
    ensure!(
        !rt.state.launch.open && rt.state.launch.prompt.text.is_empty(),
        "Discard should close and clear the draft"
    );
    if rt.find("sidebar-new").is_none() {
        touch(rt, "mobile-sessions", 8.)?;
    }
    touch(rt, "sidebar-new", 8.1)?;
    touch(rt, "new-agent", 8.2)?;
    rt.ime(rune::Ime::Commit("Title only".into()));
    step(rt);
    android_back(rt);
    ensure!(
        rt.state.launch.discard_focus.is_some(),
        "Back should protect a title-only draft"
    );
    android_back(rt);
    touch(rt, "launch-cancel", 8.5)?;
    ensure!(
        !rt.state.launch.open && rt.state.launch.title.text.is_empty(),
        "Explicit Cancel should remain definitive"
    );
    let row = format!("sidebar-archive/{agent}");
    if rt.find(&row).is_none() {
        touch(rt, "sidebar-archive-toggle", 9.)?;
    }
    screenshot(rt, &dir.join("reopen.png"))?;
    reachable(rt, &[&row])?;
    touch(rt, &row, 10.)?;
    wait(rt, |_| ready.is_file()).context("Resume did not reach HQ")?;
    std::fs::write(release, b"continue")?;
    wait(rt, |s| {
        s.attention.agents.iter().any(|a| {
            a.id == agent
                && a.archived_at.is_none()
                && s.snapshot.selected.as_ref() == Some(&a.target)
        })
    })
    .context("Resume did not select the archived task")?;
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.find("sidebar-new").is_none(),
        "Resume left Sessions open"
    );
    screenshot(rt, &dir.join("resumed.png"))?;
    println!(
        "PASS Sessions launch, repository choice, Android Back and archived task resume at 125% on a hinge with keyboard"
    );
    Ok(())
}
