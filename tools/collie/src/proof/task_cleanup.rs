use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use collie::backend::Target;
use rune::{Key, Runtime};
use serde::Deserialize;

use super::{
    focused, laptop_scale, return_on, screenshot, select_inspector_panel, step, tap,
    tap_terminal_action, terminal_prefix_chord, visible_controls, wait,
};
use crate::{State, ui};

#[derive(Deserialize)]
struct ExactClose {
    target: Target,
    owner: String,
    gate: PathBuf,
}

pub(super) fn exact_close(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let ExactClose {
        target,
        owner,
        gate,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.attention.exact_terminal_close
            && ui::terminal_for(s, &target).is_some()
            && s.active_terminal_agent(&target)
                .is_some_and(|agent| agent.id == owner)
    })?;
    rt.update(|s, tx| s.show_task(&target, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
    })?;
    tap_terminal_action(rt, "close-terminal")?;
    visible_controls(rt, &["confirm-close"])?;

    std::fs::write(gate.with_extension("ready"), b"Archive confirmation open")?;
    let deadline = Instant::now() + Duration::from_secs(8);
    // Deliver the click before consuming the next HQ attention update.
    while !gate.is_file() {
        ensure!(
            Instant::now() < deadline,
            "The provider replacement did not arrive"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(rt.state.close_confirmation_is_current(&target));
    tap(rt, "confirm-close")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        step(rt);
        if rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("navigation-feedback")
                && node
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains("The conversation changed"))
        }) {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "HQ did not reject the old close confirmation"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.state.archive_undo.is_none() && rt.find("archive-undo").is_none(),
        "A rejected close must not offer Undo for a conversation archived by its replacement"
    );
    screenshot(rt, &dir.join("archive-hq-rejected-replacement.png"))?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&target));
    tap(rt, "terminal")?;
    let marker = "REPLACEMENT_TERMINAL_STILL_LIVE";
    rt.paste(marker);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == target && frame.contents().matches(marker).count() >= 2
        })
    })?;
    println!(
        "PASS HQ rejects the stale Archive confirmation while the replacement terminal receives input"
    );
    Ok(())
}

#[derive(Deserialize)]
struct Fixture {
    target: Target,
    other: Target,
    agent: String,
    changed_file: std::path::PathBuf,
    confirmations: Vec<usize>,
}

fn controls_fit_window(rt: &Runtime<State>, keys: &[&str]) -> Result<()> {
    let (width, height) = rt.window_viewport();
    let (width, height) = (width / rt.zoom(), height / rt.zoom());
    controls_fit_rect(rt, keys, [0.0, 0.0, width, height])
}

fn controls_fit_rect(
    rt: &Runtime<State>,
    keys: &[&str],
    [left, top, right, bottom]: [f32; 4],
) -> Result<()> {
    let elements = rt.elements();
    for key in keys {
        let rect = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Missing compact control {key}"))?
            .rect;
        ensure!(
            rect[0] >= left
                && rect[1] >= top
                && rect[0] + rect[2] <= right
                && rect[1] + rect[3] <= bottom,
            "{key} is clipped: {rect:?} outside [{left}, {top}, {right}, {bottom}]"
        );
    }
    visible_controls(rt, keys)
}

fn fold_in_landscape(rt: &mut Runtime<State>) -> [f32; 4] {
    let zoom = rt.zoom();
    rt.set_viewport((680.0 * zoom, 300.0 * zoom), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        // The hinge and window use the same unzoomed window points.
        // Keep the right pane at 380 layout points at every UI scale.
        [280.0, 0.0, 20.0, 300.0].map(|point| point * zoom),
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    for _ in 0..4 {
        step(rt);
    }
    [300.0, 0.0, 680.0, 300.0]
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let Fixture {
        target,
        other,
        agent,
        changed_file,
        confirmations,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        ui::terminal_for(s, &target).is_some()
            && ui::terminal_for(s, &other).is_some()
            && s.attention.agents.iter().any(|entry| entry.id == agent)
    })
    .context("Both fixture conversations must appear in Command")?;
    rt.update(|s, tx| s.show_task(&other, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == other)
    })?;
    let origin = format!("block/{}", target.block);
    let shift_x = rune::KeyEvent {
        key: Key::Text("X".into()),
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    };
    rt.update(|_, tx| {
        tx.focus_when_shown(&origin, true);
        tx.scroll_into_view(&origin);
    });
    step(rt);
    rt.key(shift_x.clone());
    wait(rt, crate::task_cleanup_ui::review_ready)
        .context("Shift-X did not show a cleanup preview")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&other) && rt.find("cleanup-step/4").is_some(),
        "Shift-X should preview the focused task without changing the terminal shown"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&origin)),
        "Canceling cleanup should return focus to the originating sidebar row"
    );
    rt.update(|s, tx| s.show_task(&target, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
    })?;
    laptop_scale(rt, true);
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(shift_x);
    wait(rt, crate::task_cleanup_ui::review_ready)
        .context("Terminal prefix did not open task cleanup")?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("cleanup-dialog").is_none());

    tap_terminal_action(rt, "close-terminal")?;
    let full = rt.window_viewport();
    let pane = fold_in_landscape(rt);
    controls_fit_rect(
        rt,
        &["terminal-close-dialog", "cancel-close", "confirm-close"],
        pane,
    )?;
    for key in ["cancel-close", "confirm-close", "open-task-cleanup"] {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Close control {key}"))?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    ensure!(focused(rt, "cancel-close"));
    screenshot(rt, &dir.join("terminal-close-fold-landscape.png"))?;
    return_on(rt, "open-task-cleanup")?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    controls_fit_rect(rt, &["cleanup-dialog", "cleanup-cancel", "cleanup-confirm"], pane)?;
    screenshot(rt, &dir.join("cleanup-fold-landscape.png"))?;
    tap(rt, "cleanup-cancel")?;
    ensure!(ui::terminal_for(&rt.state, &target).is_some());
    rt.set_display_features([]);
    rt.set_viewport(full, 1.0);
    step(rt);

    let open = |rt: &mut Runtime<State>| -> Result<()> {
        tap_terminal_action(rt, "close-terminal")?;
        return_on(rt, "open-task-cleanup")?;
        wait(rt, crate::task_cleanup_ui::review_ready)
            .context("Task cleanup did not show the host preview")
    };
    open(rt)?;
    screenshot(rt, &dir.join("cleanup-preview.png"))?;
    let full = rt.window_viewport();
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    screenshot(rt, &dir.join("cleanup-preview-compact.png"))?;
    let actions = ["cleanup-dialog", "cleanup-cancel", "cleanup-confirm"];
    controls_fit_window(rt, &actions)?;
    rt.update(|_, tx| tx.scroll_into_view_in("cleanup-steps", "cleanup-step/4"));
    for _ in 0..4 {
        step(rt);
    }
    controls_fit_window(rt, &actions)?;
    visible_controls(rt, &["cleanup-step/4"])?;
    screenshot(rt, &dir.join("cleanup-preview-compact-bottom.png"))?;
    rt.update(|_, tx| tx.scroll_to_instant("cleanup-steps", 0.0, 0.0));
    rt.set_viewport(full, 1.0);
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.find("cleanup-step/4").is_some(),
        "The five scoped steps should be listed."
    );
    let row_checked = |rt: &Runtime<State>| -> Result<bool> {
        let nodes = rt.elements();
        let row = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some("cleanup-step/0"))
            .context("The optional wait cleanup row should be visible")?;
        let prefix = format!("{}/", row.path);
        Ok(nodes
            .iter()
            .any(|node| node.path.starts_with(&prefix) && node.text.as_deref() == Some("✓")))
    };
    let initial_check = row_checked(rt)?;
    return_on(rt, "cleanup-step/0")?;
    ensure!(
        crate::task_cleanup_ui::review_ready(&rt.state) && row_checked(rt)? != initial_check,
        "Return on a checkbox should toggle only that step and leave cleanup pending"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "cleanup-step/2"),
        "Down should skip the required stop step"
    );
    return_on(rt, "cleanup-cancel")?;
    ensure!(
        rt.find("cleanup-dialog").is_none()
            && ui::terminal_for(&rt.state, &target).is_some()
            && ui::terminal_for(&rt.state, &other).is_some(),
        "Cancel should close the dialog and preserve both terminals."
    );
    open(rt)?;
    std::fs::write(&changed_file, "private fixture change")?;
    tap(rt, "cleanup-confirm")?;
    wait(rt, crate::task_cleanup_ui::confirmation_error)?;
    ensure!(
        rt.find("cleanup-confirm").is_none() && rt.find("cleanup-refresh").is_some(),
        "A changed plan should offer a fresh preview before it can be confirmed again"
    );
    return_on(rt, "cleanup-refresh")?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    ensure!(
        rt.elements().iter().any(|node| node
            .text
            .as_deref()
            .is_some_and(|text| text.contains("1 ignored entry"))),
        "Refreshing the preview should show the new reason to keep the worktree."
    );
    std::fs::remove_file(changed_file)?;
    rt.key(Key::Escape.into());
    step(rt);
    open(rt)?;
    let has_label = |rt: &Runtime<State>, caption: &str| {
        rt.elements().iter().any(|node| {
            node.text
                .as_deref()
                .is_some_and(|text| text.starts_with(caption))
                && node.visible[3] > 0.0
        })
    };
    let index = *confirmations.first().context("Fixture needs a worktree step to confirm")?;
    let row = format!("cleanup-step/{index}");
    let full = rt.window_viewport();
    let pane = fold_in_landscape(rt);
    let touch = |rt: &mut Runtime<State>, id: u64, key: &str| -> Result<()> {
        let (x, y) = rt.find(key).with_context(|| format!("Touch control {key}"))?;
        rt.touch(id, rune::TouchPhase::Started, x, y, 0.0);
        rt.touch(id, rune::TouchPhase::Ended, x, y, 0.05);
        step(rt);
        Ok(())
    };
    rt.update(|_, tx| tx.scroll_into_view_in("cleanup-steps", &row));
    step(rt);
    touch(rt, 201, &row)?;
    let decisions = ["cleanup-step-keep", "cleanup-step-include"];
    controls_fit_rect(rt, &decisions, pane)?;
    for key in decisions {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Step decision {key}"))?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    screenshot(rt, &dir.join("cleanup-confirm-step-touch.png"))?;
    rt.set_display_features([]);
    let scale = rt.zoom();
    for (width, height) in [(320.0, 260.0), (256.0, 212.0)] {
        rt.set_viewport((width * scale, height * scale), 1.0);
        for _ in 0..5 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("cleanup-confirm-{width}.png")))?;
        controls_fit_window(rt, &decisions)?;
        visible_controls(rt, &["cleanup-decision-scroll"])?;
        let (steps, _) = rt.presented("cleanup-decision-scroll").context("Cleanup preview")?;
        let title = rt.presented("cleanup-decision-title").context("Worktree name")?.0;
        ensure!(title[0] >= steps[0] && title[0] + title[2] <= steps[0] + steps[2] + 0.5);
        ensure!(rt.find("cleanup-confirm").is_none(), "The final action must wait for a decision");
        ensure!(steps[3] >= 44.0, "Worktree cannot be reviewed at {width}: {steps:?}");
    }
    rt.update(|_, tx| tx.scroll_into_view_in("cleanup-decision-scroll", "cleanup-decision-warning"));
    step(rt);
    visible_controls(rt, &["cleanup-decision-warning"])?;
    rt.update(|_, tx| tx.scroll_into_view_in("cleanup-decision-scroll", "cleanup-decision-detail"));
    step(rt);
    visible_controls(rt, &["cleanup-decision-detail"])?;
    screenshot(rt, &dir.join("cleanup-confirm-warning.png"))?;
    fold_in_landscape(rt);
    touch(rt, 202, "cleanup-step-keep")?;
    ensure!(rt.find("cleanup-step-include").is_none() && !has_label(rt, "Confirmed"));
    touch(rt, 203, &row)?;
    crate::proof::android_back(rt);
    ensure!(rt.find("cleanup-step-include").is_none() && !has_label(rt, "Confirmed"));
    touch(rt, 204, &row)?;
    touch(rt, 205, "cleanup-step-include")?;
    ensure!(
        has_label(rt, "Confirmed")
            && crate::task_cleanup_ui::review_ready(&rt.state)
            && ui::terminal_for(&rt.state, &target).is_some()
            && ui::terminal_for(&rt.state, &other).is_some(),
        "Touch inclusion should confirm only the selected worktree step"
    );
    touch(rt, 206, &row)?;
    rt.set_display_features([]);
    rt.set_viewport(full, 1.0);
    step(rt);
    for index in confirmations {
        let row = format!("cleanup-step/{index}");
        rt.update(|_, tx| tx.scroll_into_view_in("cleanup-steps", &row));
        step(rt);
        tap(rt, &row)?;
        ensure!(
            has_label(rt, "Press Y to confirm"),
            "Risky steps need a second key."
        );
        rt.key(Key::Text("n".into()).into());
        step(rt);
        ensure!(
            !has_label(rt, "Press Y to confirm"),
            "Another key should disarm the pending confirmation."
        );
        rt.key(Key::Text(" ".into()).into());
        step(rt);
        ensure!(has_label(rt, "Press Y to confirm"));
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            !has_label(rt, "Press Y to confirm")
                && crate::task_cleanup_ui::review_ready(&rt.state)
                && ui::terminal_for(&rt.state, &target).is_some()
                && ui::terminal_for(&rt.state, &other).is_some(),
            "Enter should disarm a pending worktree confirmation without starting cleanup."
        );
        tap(rt, &row)?;
        let mut confirm: rune::KeyEvent = Key::Text("Y".into()).into();
        confirm.mods.shift = true;
        rt.key(confirm);
        step(rt);
        ensure!(
            has_label(rt, "Confirmed"),
            "Y should confirm the exact step."
        );
    }
    return_on(rt, "cleanup-confirm")?;
    wait(rt, crate::task_cleanup_ui::finished).context("The server did not finish cleanup")?;
    screenshot(rt, &dir.join("cleanup-result.png"))?;
    ensure!(
        has_label(rt, "Done."),
        "The successful cleanup should show Done."
    );
    wait(rt, |s| {
        ui::terminal_for(s, &target).is_none()
            && ui::terminal_for(s, &other).is_some()
            && s.tracked_agent(&agent)
                .is_some_and(|entry| entry.archived_at.is_some() && entry.archive_has_cleanup)
    })
    .context("The exact conversation should be archived and the other agent should keep working")?;
    if rt.find("cleanup-dialog").is_some() {
        tap(rt, "cleanup-cancel")?;
    }
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-archive")?;
    visible_controls(
        rt,
        &[
            &format!("agent-resume/{agent}"),
            &format!("agent-rename/{agent}"),
            &format!("archive-visibility/{agent}"),
        ],
    )?;
    tap(rt, &format!("archive-cleanup/{agent}"))?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    ensure!(
        has_label(rt, "Cleanup results")
            && has_label(rt, "Remove local tuicr review")
            && !has_label(rt, "Codex wait"),
        "Archive should retrieve the exact results without redisplaying a cleared wait."
    );
    screenshot(rt, &dir.join("cleanup-archive-record.png"))?;
    tap(rt, "cleanup-cancel")?;
    ensure!(
        rt.find("cleanup-dialog").is_none() && ui::terminal_for(&rt.state, &other).is_some(),
        "Closing the saved record should preserve the other provider's running terminal."
    );
    println!(
        "PASS the cleanup dialog cancels safely, confirms at laptop scale, and reopens exact results from Archive"
    );
    Ok(())
}

pub(super) fn retention(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Retention {
        old: String,
        invalid: String,
        recent: String,
    }
    let Retention {
        old,
        invalid,
        recent,
    } = serde_json::from_str(fixture)?;
    let archived = |s: &State, id: &str| s.tracked_agent(id).map(|entry| entry.archive_hidden);
    wait(rt, |s| {
        [&old, &invalid, &recent]
            .iter()
            .all(|id| archived(s, id) == Some(false))
    })?;
    laptop_scale(rt, true);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-archive")?;
    let controls = ["archive-hide-older", "archive-retention-dialog"];
    let old_key = format!("older-archive/{old}");
    let invalid_key = format!("older-archive/{invalid}");
    let recent_key = format!("older-archive/{recent}");
    tap(rt, controls[0])?;
    ensure!(
        rt.find(&invalid_key)
            .zip(rt.find(&old_key))
            .is_some_and(|(first, second)| first.1 < second.1)
            && rt.find(&recent_key).is_none(),
        "Archive preview must list the boundary and legacy dates oldest first."
    );
    screenshot(rt, &dir.join("archive-older-preview.png"))?;
    let full = rt.window_viewport();
    let pane = fold_in_landscape(rt);
    controls_fit_rect(
        rt,
        &[controls[1], "archive-retention-close", "archive-retention-confirm"],
        pane,
    )?;
    for key in ["archive-retention-close", "archive-retention-confirm"] {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Archive action {key}"))?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    screenshot(rt, &dir.join("archive-older-fold-landscape.png"))?;
    rt.set_keyboard_inset(120.0 * rt.zoom());
    step(rt);
    controls_fit_rect(
        rt,
        &[controls[1], "archive-retention-close", "archive-retention-confirm"],
        [pane[0], pane[1], pane[2], 180.0],
    )?;
    let ([x, y, width, height], _) = rt.presented(controls[1]).context("Short Archive dialog")?;
    controls_fit_rect(
        rt,
        &["archive-retention-close", "archive-retention-confirm"],
        [x, y, x + width, y + height],
    )?;
    screenshot(rt, &dir.join("archive-older-fold-keyboard.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.set_display_features([]);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    screenshot(rt, &dir.join("archive-older-compact.png"))?;
    controls_fit_window(
        rt,
        &[
            controls[1],
            "archive-retention-close",
            "archive-retention-confirm",
        ],
    )?;
    return_on(rt, "archive-retention-close")?;
    ensure!(rt.find(controls[1]).is_none() && archived(&rt.state, &invalid) == Some(false));
    rt.set_viewport(full, 1.0);
    for _ in 0..4 {
        step(rt);
    }
    return_on(rt, "archive-codex")?;
    return_on(rt, controls[0])?;
    ensure!(rt.find(&invalid_key).is_some() && rt.find(&old_key).is_none());
    return_on(rt, "archive-retention-confirm")?;
    wait(rt, |s| {
        archived(s, &invalid) == Some(true) && crate::archive_retention_ui::finished(s)
    })?;
    ensure!(
        archived(&rt.state, &old) == Some(false) && archived(&rt.state, &recent) == Some(false)
    );
    return_on(rt, "archive-retention-close")?;
    ensure!(focused(rt, "archive-search"));
    tap(rt, "archive-hidden")?;
    tap(rt, &format!("archive-visibility/{invalid}"))?;
    wait(rt, |s| archived(s, &invalid) == Some(false))?;
    println!(
        "PASS the Archive age preview honors the provider filter and restores the exact hidden conversation"
    );
    Ok(())
}

pub(super) fn archived_worktree(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct ArchivedWorktree {
        agent: String,
        worktree: std::path::PathBuf,
        confirmations: Vec<usize>,
    }
    let ArchivedWorktree {
        agent,
        worktree,
        confirmations,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.tracked_agent(&agent)
                .is_some_and(|entry| entry.archive_ready() && entry.archive_can_cleanup)
    })?;
    laptop_scale(rt, true);
    let open = format!("archive-cleanup/{agent}");
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-archive")?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    ensure!(
        worktree.is_dir()
            && rt.find("cleanup-step/1").is_some()
            && rt.find("cleanup-step/2").is_none(),
        "The archived preview should show only the review and worktree and leave them intact"
    );
    screenshot(rt, &dir.join("archived-worktree-preview.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        worktree.is_dir() && rt.state.snapshot.selected == selected,
        "Canceling archived cleanup should leave the active terminal and worktree in place"
    );
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    for index in confirmations {
        tap(rt, &format!("cleanup-step/{index}"))?;
        rt.key(Key::Text("y".into()).into());
        step(rt);
    }
    tap(rt, "cleanup-confirm")?;
    wait(rt, crate::task_cleanup_ui::finished)?;
    ensure!(
        !worktree.exists() && rt.state.snapshot.selected == selected,
        "Cleaning the archived worktree should preserve the separate active terminal"
    );
    if rt.find("cleanup-dialog").is_some() {
        tap(rt, "cleanup-cancel")?;
    }
    wait(rt, |s| {
        s.tracked_agent(&agent)
            .is_some_and(|entry| entry.archive_has_cleanup)
    })?;
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    screenshot(rt, &dir.join("archived-worktree-results.png"))?;
    println!(
        "PASS Archive previews and records explicit worktree cleanup while the current terminal stays open"
    );
    Ok(())
}

pub(super) fn retained_folder(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Retained {
        agent: String,
        folder: String,
        protected: Target,
        protected_folder: String,
    }
    let Retained {
        agent,
        folder,
        protected,
        protected_folder,
    } = serde_json::from_str(fixture)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && ui::terminal_for(s, &protected).is_some()
            && s.tracked_agent(&agent)
                .is_some_and(|entry| entry.archive_has_cleanup)
    })?;
    laptop_scale(rt, true);
    rt.update(|s, tx| s.show_task(&protected, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == protected)
    })?;
    tap_terminal_action(rt, "close-terminal")?;
    tap(rt, "open-task-cleanup")?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    tap(rt, "cleanup-confirm")?;
    wait(rt, crate::task_cleanup_ui::finished)?;
    let visible_until = std::time::Instant::now() + std::time::Duration::from_millis(1050);
    while std::time::Instant::now() < visible_until {
        step(rt);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    tap(rt, "cleanup-copy-folder/1")?;
    ensure!(
        clipboard.text().as_deref() == Some(&protected_folder),
        "A protected worktree result should stay open so its path can be copied"
    );
    tap(rt, "cleanup-cancel")?;
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-archive")?;
    tap(rt, &format!("archive-cleanup/{agent}"))?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    visible_controls(rt, &["cleanup-copy-folder/0", "cleanup-open-folder/0"])?;
    screenshot(rt, &dir.join("archived-worktree-retained.png"))?;
    return_on(rt, "cleanup-copy-folder/0")?;
    ensure!(
        clipboard.text().as_deref() == Some(&folder),
        "Copy must use the actual retained folder"
    );
    let previous = rt.state.snapshot.selected.clone();
    return_on(rt, "cleanup-open-folder/0")?;
    wait(rt, |s| {
        s.snapshot.selected.as_ref().is_some_and(|target| {
            Some(target) != previous.as_ref() && s.working_directory(target) == Some(&folder)
        })
    })
    .context("The plain shell should open at the recorded holding folder")?;
    ensure!(rt.find("cleanup-dialog").is_none());
    println!("PASS the recovered Archive result copies and opens its exact holding folder");
    Ok(())
}

pub(super) fn recovery_history(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Recovery {
        agent: String,
        folder: String,
        archived: bool,
        verified: bool,
    }
    let fixture: Recovery = serde_json::from_str(fixture)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.tracked_agent(&fixture.agent).is_some_and(|agent| {
                agent.archived_at.is_some() == fixture.archived && agent.cleanup_recovery.is_some()
            })
    })?;
    laptop_scale(rt, true);
    if !fixture.archived {
        let target = rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| agent.id == fixture.agent)
            .context("Missing resumed recovery conversation")?
            .target
            .clone();
        rt.update(|s, tx| s.show_task(&target, tx));
        wait(rt, |s| s.snapshot.selected.as_ref() == Some(&target))?;
    }
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(
        rt,
        if fixture.archived {
            "inspector-archive"
        } else {
            "inspector-activity"
        },
    )?;
    let key = format!("task-cleanup-recovery/{}", fixture.agent);
    visible_controls(rt, &[&key])?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, &key)?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    visible_controls(rt, &["cleanup-copy-folder/0"])?;
    ensure!(
        rt.find("cleanup-open-folder/0").is_some() == fixture.verified,
        "Only the verified original holding folder can open a terminal"
    );
    tap(rt, "cleanup-copy-folder/0")?;
    ensure!(
        clipboard.text().as_deref() == Some(&fixture.folder)
            && selected == rt.state.snapshot.selected,
        "Recovery history must copy the stored path while leaving the current terminal alone"
    );
    let stage = if !fixture.verified {
        "reused-path"
    } else if fixture.archived {
        "reclosed-conversation"
    } else {
        "resumed-conversation"
    };
    screenshot(rt, &dir.join(format!("cleanup-recovery-{stage}.png")))?;
    println!("PASS recovery history at laptop scale for {stage}");
    Ok(())
}

pub(super) fn recheck_history(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Recheck {
        agent: String,
        worktree: std::path::PathBuf,
        confirm: bool,
        provider: String,
    }
    let fixture: Recheck = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.tracked_agent(&fixture.agent)
                .is_some_and(|agent| agent.archive_has_cleanup && agent.archive_ready())
    })?;
    laptop_scale(rt, true);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-archive")?;
    let active = rt.state.snapshot.selected.clone();
    let open = format!("archive-cleanup/{}", fixture.agent);
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    visible_controls(rt, &["cleanup-recheck-history", "cleanup-cancel"])?;
    screenshot(
        rt,
        &dir.join(format!("cleanup-recheck-{}.png", fixture.provider)),
    )?;
    tap(rt, "cleanup-recheck-history")?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    ensure!(
        fixture.worktree.is_dir()
            && rt.find("cleanup-step/0").is_some()
            && rt.find("cleanup-step/1").is_none(),
        "The fresh preview must be read-only and list only the remaining worktree"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("cleanup-dialog").is_none() && fixture.worktree.is_dir());
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    tap(rt, "cleanup-recheck-history")?;
    wait(rt, crate::task_cleanup_ui::review_ready)?;
    if fixture.confirm {
        tap(rt, "cleanup-step/0")?;
        rt.key(Key::Text("y".into()).into());
        step(rt);
    }
    tap(rt, "cleanup-confirm")?;
    wait(rt, crate::task_cleanup_ui::finished)?;
    ensure!(!fixture.worktree.exists() && rt.state.snapshot.selected == active);
    if rt.find("cleanup-cancel").is_some() {
        tap(rt, "cleanup-cancel")?;
    }
    tap(rt, &open)?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    tap(rt, "cleanup-older-result")?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    ensure!(
        rt.find("cleanup-step/1").is_some() && rt.find("cleanup-recheck-history").is_none(),
        "The older partial result must remain readable with no stale retry action"
    );
    tap(rt, "cleanup-newer-result")?;
    wait(rt, crate::task_cleanup_ui::history_ready)?;
    ensure!(rt.find("cleanup-step/1").is_none() && rt.state.snapshot.selected == active);
    println!(
        "PASS {} reviews, retries and reads both cleanup results at laptop scale",
        fixture.provider
    );
    Ok(())
}
