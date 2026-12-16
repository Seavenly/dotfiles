//! Headless integration harness using Rune's real layout/input and CPU renderer.
//! This verifies the UI on GPU-less servers; the Mac acceptance run remains separate.
mod branch_review;
mod clipboard_image;
mod composer_motion;
mod drawer_motion;
mod status_motion;
mod finder_return;
mod floating;
mod gallery;
mod lazygit;
mod native_windows;
mod performance;
mod provider_pair;
#[cfg(target_os = "macos")]
mod recorder;
mod report_paste;
mod space_order;
mod task_cleanup;
pub(super) mod terminal_ime;
mod terminal_menu;
mod mobile;
mod multi_server;

use crate::{State, init, poll, setup, ui};
use anyhow::{Context, Result, ensure};
use collie::{
    backend::Backend,
    worker::{Connection, Snapshot},
};
use rune::render::cpu_boot::{self, Scene, Target};
use rune::text::TextSystem;
use rune::{Env, Key, Runtime};
use serde_json::json;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

thread_local! {
    static PROOF_VIEW_BUILDS: Cell<Option<u64>> = const { Cell::new(None) };
}

pub(super) fn step(rt: &mut Runtime<State>) {
    rt.update(|s, tx| {
        poll(s, 0.0, tx);
    });
    rt.frame(1.0 / 60.0);
}

pub(super) fn android_back(rt: &mut Runtime<State>) {
    crate::system_back::dispatching(true);
    rt.key(Key::Escape.into());
    // Rune delivers the queued key while stepping the window.
    step(rt);
    crate::system_back::dispatching(false);
}

pub(super) fn focused(rt: &Runtime<State>, key: &str) -> bool {
    rt.elements()
        .iter()
        .any(|node| node.focused && node.key.as_deref() == Some(key))
}

fn active_composer_draft(s: &State) -> Option<&rune::TextEdit> {
    s.compact_drafts.get(s.snapshot.selected.as_ref()?)
}

fn active_composer_text(s: &State) -> &str {
    active_composer_draft(s).map_or("", |draft| draft.text.as_str())
}

pub(super) fn return_on(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    rt.update(|_, tx| tx.focus_when_shown(key, true));
    step(rt);
    ensure!(focused(rt, key), "Could not focus {key}");
    rt.key(Key::Enter.into());
    step(rt);
    Ok(())
}

pub(super) fn resident_kib() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let row = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    row.split_whitespace().next()?.parse().ok()
}

pub(super) fn wait(rt: &mut Runtime<State>, check: impl Fn(&State) -> bool) -> Result<()> {
    wait_for(rt, Duration::from_secs(10), false, check)
}

pub(super) fn wait_through_reconnect(
    rt: &mut Runtime<State>,
    check: impl Fn(&State) -> bool,
) -> Result<()> {
    wait_for(rt, Duration::from_secs(10), true, |s| {
        matches!(s.snapshot.connection, Connection::Online(_)) && check(s)
    })
}

fn wait_for(
    rt: &mut Runtime<State>,
    timeout: Duration,
    recover: bool,
    check: impl Fn(&State) -> bool,
) -> Result<()> {
    let start = Instant::now();
    let mut last_disconnect = None;
    while start.elapsed() < timeout {
        step(rt);
        ensure!(
            rt.state
                .snapshot
                .frame
                .as_ref()
                .is_none_or(|f| rt.state.snapshot.selected.as_ref() == Some(&f.target)),
            "A stale frame replaced the selected terminal"
        );
        if check(&rt.state) {
            return Ok(());
        }
        if let Connection::Offline(error) = &rt.state.snapshot.connection {
            if !recover {
                anyhow::bail!("{error}");
            }
            if last_disconnect.as_ref() != Some(error) {
                last_disconnect = Some(error.clone());
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(error) = last_disconnect {
        anyhow::bail!(
            "UI did not recover its expected state within {timeout:?}, last disconnected with {error}"
        );
    }
    anyhow::bail!("UI did not reach the expected state within {timeout:?}")
}
/// Whether two paths name one folder: macOS reports a temporary folder as `/private/var/...`
/// or `/var/...` depending on who asks.
pub(super) fn same_folder(a: &str, b: &str) -> bool {
    let resolve = |path: &str| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    resolve(a) == resolve(b)
}
pub(super) fn open_diagnostics(rt: &mut Runtime<State>) -> Result<()> {
    tap(rt, "connection-details")?;
    tap(rt, "server-settings/")?;
    tap(rt, "server-diagnostics")
}

pub(super) fn tap(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("UI element {key:?} is missing"))?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    Ok(())
}
pub(crate) fn select_inspector_panel(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find(key).is_some() {
        return tap(rt, key);
    }
    tap(rt, "inspector-panel-picker")?;
    tap(rt, &format!("inspector-option/{key}"))
}
pub(crate) fn tap_terminal_action(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find(key).is_none() {
        tap(rt, "terminal-actions")?;
    }
    tap(rt, key)
}
fn tap_sidebar_option(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find("sidebar-options-menu").is_none() {
        tap(rt, "sidebar-options")?;
    }
    tap(rt, key)
}
fn tap_sidebar_new(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find(key).is_none() {
        tap(rt, "sidebar-new")?;
    }
    tap(rt, key)
}
pub(crate) fn tap_shortcut_setting(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find("shortcut-settings-controls").is_none() {
        tap(rt, "shortcut-settings")?;
    }
    tap(rt, key)?;
    tap(rt, "shortcut-settings")
}
pub(super) fn open_question_card(rt: &mut Runtime<State>, id: &str) -> Result<()> {
    let card = format!("question-card/{id}");
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", &card));
    step(rt);
    tap(rt, &card)
}

pub(super) fn command(rt: &mut Runtime<State>, text: &str) -> Result<()> {
    tap(rt, "terminal")?;
    rt.paste(text);
    rt.key(Key::Enter.into());
    step(rt);
    Ok(())
}
pub(super) fn screenshot(rt: &mut Runtime<State>, path: &Path) -> Result<()> {
    capture(rt, path).map(|_| ())
}

pub(super) fn heading_tone(rt: &Runtime<State>, title: &str, focused: bool) -> bool {
    let expected = ui::color(if focused {
        crate::theme::ACCENT
    } else {
        crate::theme::TEXT
    });
    rt.elements().iter().any(|node| {
        node.text.as_deref() == Some(title)
            && node.visible[2] > 1.0
            && node.text_color == Some(expected)
    })
}

pub(super) fn laptop_scale(rt: &mut Runtime<State>, enlarge: bool) {
    if enlarge {
        rt.set_viewport((1040.0, 640.0), 1.0);
    }
    let mut key = app_chord(if enlarge { '=' } else { '0' });
    key.mods.alt = true;
    for _ in 0..if enlarge { 5 } else { 1 } {
        rt.key(key.clone());
        step(rt);
    }
}

pub(super) fn visible_controls(rt: &Runtime<State>, keys: &[&str]) -> Result<()> {
    let elements = rt.elements();
    for key in keys {
        let control = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Missing visible control {key}"))?;
        ensure!(
            control.rect[2] > 0.0
                && control.rect[3] > 0.0
                && control.visible[2] >= control.rect[2] - 1.0
                && control.visible[3] >= control.rect[3] - 1.0,
            "{key} clipped. Frame {:?}, visible {:?}",
            control.rect,
            control.visible,
        );
    }
    Ok(())
}

pub(super) fn accessibility_node<'a>(
    root: &'a serde_json::Value,
    key: &str,
) -> Option<&'a serde_json::Value> {
    if root["key"].as_str() == Some(key) {
        return Some(root);
    }
    root["children"]
        .as_array()?
        .iter()
        .find_map(|child| accessibility_node(child, key))
}

pub(super) fn search_highlight(
    rt: &Runtime<State>,
    input: &str,
    list: &str,
) -> Result<Option<String>> {
    let tree = rt.accessibility_json();
    let field = accessibility_node(&tree, input).context("Search field is inaccessible")?;
    ensure!(
        focused(rt, input) && field["controls"] == serde_json::json!([list]),
        "{input} should keep focus and name its accessible result list"
    );
    let active = field["activeDescendant"].as_str();
    if let Some(active) = active {
        let row =
            accessibility_node(&tree, active).context("Highlighted result is inaccessible")?;
        ensure!(
            row["role"] == "list-box-option"
                && row["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|state| state == "selected")),
            "Expected the highlighted result to be an accessible selected option, got {row}"
        );
    }
    Ok(active.map(str::to_owned))
}

pub(super) fn fractional_wheel_commits(rt: &mut Runtime<State>, key: &str) -> Result<u64> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Wheel surface {key}"))?;
    for _ in 0..3 {
        rt.frame(0.0);
    }
    let before = rt.stats.commits;
    for phase in [
        rune::GesturePhase::Began,
        rune::GesturePhase::Moved,
        rune::GesturePhase::Moved,
    ] {
        rt.wheel_event(
            rune::WheelEvent::new(0.0, 1.0)
                .at(x, y)
                .precise(true)
                .phase(phase),
        );
        rt.frame(0.0);
    }
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 0.0)
            .at(x, y)
            .precise(true)
            .phase(rune::GesturePhase::Ended),
    );
    rt.frame(0.0);
    Ok(rt.stats.commits - before)
}

fn prove_passive_history(
    rt: &mut Runtime<State>,
    surface: &str,
    expected_active: &collie::backend::Target,
    history: impl Fn(&State) -> Option<bool>,
) -> Result<()> {
    let commits = fractional_wheel_commits(rt, surface)?;
    ensure!(
        commits == 0 && rt.state.snapshot.selected.as_ref() == Some(expected_active),
        "Fractional wheel deltas over {surface} should leave focus and layout alone. Commits: {commits}"
    );
    let (x, y) = rt.find(surface).context("Missing passive wheel surface")?;
    rt.wheel_event(rune::WheelEvent::new(0.0, 320.0).at(x, y).notch(true));
    wait(rt, |s| history(s) == Some(true)).context("Passive output did not scroll into history")?;
    rt.wheel_event(rune::WheelEvent::new(0.0, -4096.0).at(x, y).notch(true));
    wait(rt, |s| history(s) == Some(false)).context("Passive output did not return to live")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(expected_active)
            && rt
                .state
                .snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| !frame.reading_history),
        "Reading passive output scrolled or selected the active terminal"
    );
    Ok(())
}

pub(super) fn capture(rt: &mut Runtime<State>, path: &Path) -> Result<(Vec<u8>, u32)> {
    for _ in 0..3 {
        step(rt);
    }
    capture_presented(rt, path)
}

pub(super) fn capture_presented(rt: &mut Runtime<State>, path: &Path) -> Result<(Vec<u8>, u32)> {
    let (width, height) = rt.window_viewport();
    let (width, height) = (width.round() as u32, height.round() as u32);
    cpu_boot::fill_masks(&mut rt.text.atlas, 2);
    let scene = Scene::new(
        &rt.instances,
        &rt.text.atlas,
        &rt.images,
        (width, height),
        rt.clear_color(),
    )
    .srgb_blend(true);
    let mut pixels = vec![0; width as usize * height as usize * 4];
    cpu_boot::paint(&scene, &mut Target::new(&mut pixels, width, height), 2)
        .map_err(|e| anyhow::anyhow!("CPU renderer requires GPU: {e:?}"))?;
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    rune::render::write_png(path, width, height, &pixels)?;
    Ok((pixels, width))
}

pub fn run(dir: &Path, profile: Option<String>) -> Result<()> {
    let started = Instant::now();
    std::fs::create_dir_all(dir)?;
    let mut state = if profile.is_some()
        || std::env::var_os("COLLIE_PANELS_PROOF").is_some()
        || std::env::var_os("COLLIE_UI_SCALE_PROOF").is_some()
        || std::env::var_os("COLLIE_MULTI_SERVER_PROOF").is_some()
        || std::env::var_os("COLLIE_JOURNAL_PROOF").is_some()
        || std::env::var_os("COLLIE_TAB_SCOPE_PROOF").is_some()
        || std::env::var_os("COLLIE_REPO_PROOF").is_some()
        || std::env::var_os("COLLIE_REPO_CONCURRENT_PROOF").is_some()
        || std::env::var_os("COLLIE_REVIEW_RESTORE_PROOF").is_some()
        // Report comments are saved as drafts, so the report proof keeps real settings.
        || std::env::var_os("COLLIE_REPORT_PROOF").is_some()
    {
        crate::desktop_init(profile)
    } else {
        init()
    };
    let demo = state.demo;
    if demo && std::env::var_os("COLLIE_COMPONENT_PROOF").is_some() {
        return gallery::run(dir);
    }
    if std::env::var_os("COLLIE_REX_AGENT_CONTEXT_RENAME_PROOF").is_some() {
        return prove_rex_agent_context_rename(state);
    }
    if demo && std::env::var_os("COLLIE_COMPOSER_MOTION_PROOF").is_some() {
        return composer_motion::run(state, dir);
    }
    if demo && std::env::var_os("COLLIE_SERVER_UI_PROOF").is_some() {
        return crate::connection_ui::proof::run(state, dir);
    }
    if demo && std::env::var_os("COLLIE_STATUS_MOTION_PROOF").is_some() {
        return status_motion::run(state, dir);
    }
    if demo && std::env::var_os("COLLIE_DRAWER_MOTION_PROOF").is_some() {
        return drawer_motion::run(state, dir);
    }
    if demo && std::env::var_os("COLLIE_DRAWER_MENU_PROOF").is_some() {
        return prove_drawer_menu(state, dir);
    }
    let folded_demo = demo && std::env::var_os("COLLIE_FOLDED_TERMINAL_PROOF").is_some();
    let finder_return = demo && std::env::var_os("COLLIE_FINDER_RETURN_PROOF").is_some();
    let folded_terminal = folded_demo || finder_return
        || std::env::var_os("COLLIE_FOLDED_COMPOSER_RECEIPTS_PROOF").is_some()
        || matches!(
            std::env::var("COLLIE_TERMINAL_INPUT_PROOF").as_deref(),
            Ok(
                "pan" | "unfold" | "touch-latency" | "touch-mouse" | "touch-flick"
                    | "touch-flick-reverse" | "touch-transcript-flick" | "touch-history-flick" | "file-upload" | "search-phone"
            )
        );
    setup(&mut state, Arc::new(|| {}));
    PROOF_VIEW_BUILDS.set(std::env::var_os("COLLIE_TEST_PREVIEW_RESIZE").map(|_| 0));
    let adaptive_phone = std::env::var_os("COLLIE_TEST_REVIEW_READING").is_some()
        || [
            "COLLIE_EPIC_PROOF",
            "COLLIE_TODAY_PROOF",
            "COLLIE_TEST_ARCHIVE_RESUME_FOCUS",
        ]
        .iter()
        .any(|name| std::env::var(name).as_deref() == Ok("phone"));
    let view: fn(&State, &mut rune::Cx<State>) -> rune::El = if folded_terminal {
        |s, cx| {
            cx.reduced_motion(true);
            ui::view_for_device(s, cx, true).on_paste(crate::terminal::paste_text)
        }
    } else if adaptive_phone {
        |s, cx| {
            cx.reduced_motion(true);
            let phone = cx.window_size().0 < 750.0;
            ui::view_for_device(s, cx, phone).on_paste(crate::terminal::paste_text)
        }
    } else {
        |s, cx| {
            if let Some(views) = PROOF_VIEW_BUILDS.get() {
                PROOF_VIEW_BUILDS.set(Some(views + 1));
            }
            // The CPU renderer the proofs draw with can't paint a turned layer, such as a
            // working agent's ring, so the proofs draw as Reduce Motion does: still.
            cx.reduced_motion(true);
            ui::view(s, cx).on_paste(crate::terminal::paste_text)
        }
    };
    let mut rt = Runtime::with_text(
        state,
        view,
        (1360.0, 840.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
        TextSystem::new(&[], ("Inter", "ui-monospace")),
    );
    rt.on_key = Some(crate::client_key);
    rt.set_font_smoothing(rune::FontSmoothing::Off);
    cpu_boot::attach_text(&mut rt.text.atlas);
    rt.set_srgb_blend(true);
    if demo {
        if std::env::var_os("COLLIE_ENGINEERING_PROOF").is_some() {
            return crate::today_ui::proof::engineering(&mut rt, dir);
        }
        if std::env::var_os("COLLIE_PERFORMANCE_PROOF").is_some() {
            return performance::run(&mut rt, dir, started);
        }
        if std::env::var_os("COLLIE_STATES_PROOF").is_some() {
            return performance::states(&mut rt, dir);
        }
        if finder_return {
            return finder_return::run(&mut rt, dir);
        }
        if folded_demo {
            if std::env::var_os("COLLIE_USAGE_UI_PROOF").is_some() {
                return prove_agent_usage(&mut rt, dir);
            }
            return prove_folded_terminal(&mut rt, dir);
        }
        if std::env::var_os("COLLIE_RESPONSIVE_PROOF").is_some() {
            return prove_responsive_layout(&mut rt, dir);
        }
        screenshot(&mut rt, &dir.join("demo.png"))?;
        println!("PASS: demo UI laid out and CPU-rendered using Rune");
        return Ok(());
    }
    if let Ok(phase) = std::env::var("COLLIE_MULTI_SERVER_PROOF") {
        return multi_server::run(&mut rt, dir, &phase);
    }
    if let Ok(mode) = std::env::var("COLLIE_BUNDLE_SSH_PROOF") {
        return prove_ssh_bundle(&mut rt, dir, &mode);
    }
    if let Ok(target) = std::env::var("COLLIE_CATALOG_STARTUP_PROOF") {
        return prove_catalog_startup(&mut rt, dir, &target);
    }
    if let Ok(target) = std::env::var("COLLIE_CATALOG_RELOCATED_PROOF") {
        return prove_catalog_relocated(&mut rt, dir, &target);
    }
    wait(&mut rt, |s| {
        matches!(s.snapshot.connection, Connection::Online(_))
    })
    .context("Initial UI connection")?;
    if std::env::var_os("COLLIE_FIRST_SPACE_PROOF").is_some() {
        return prove_empty_workspace(&mut rt, dir);
    }
    if let Ok(mode) = std::env::var("COLLIE_CATALOG_PROOF") {
        if matches!(mode.as_str(), "composer-ack" | "composer-reopen") {
            return prove_phone_composer_receipts(&mut rt, dir, mode == "composer-reopen");
        }
        if mode == "mutation" {
            return prove_control_recovery(&mut rt, dir);
        }
        if mode == "shell-focus" {
            return prove_new_space_focus(&mut rt, dir);
        }
        if mode == "split-input" {
            return prove_split_focus_after_input(&mut rt, dir);
        }
        if matches!(mode.as_str(), "new-space-input" | "new-window-input") {
            return prove_open_shell_during_input(&mut rt, dir, &mode);
        }
        if mode == "layer-input" {
            return prove_restore_focus_after_input(&mut rt, dir);
        }
        if matches!(mode.as_str(), "divider-input" | "mixed-layout-input") {
            return prove_divider_during_input(&mut rt, dir, &mode);
        }
        if mode == "tab-order-input" {
            return prove_tab_order_during_input(&mut rt, dir);
        }
        if mode == "space-order-input" {
            return prove_space_order_during_input(&mut rt, dir);
        }
        if mode == "transfer-input" {
            return prove_transfer_during_input(&mut rt, dir);
        }
        if mode == "echo-before-ack" {
            let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
            wait(&mut rt, |s| {
                s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.contents().contains("CATALOG_PTY_READY"))
            })?;
            tap(&mut rt, "terminal")?;
            return prove_echo_before_reply(&mut rt, &root, "Command", |s, text| {
                s.snapshot.frame.as_ref().is_some_and(|frame| {
                    s.snapshot.selected.as_ref() == Some(&frame.target)
                        && frame.contents().matches(text).count() == 1
                })
            });
        }
        if mode == "preview-retry" {
            let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
            wait(&mut rt, |s| s.snapshot.frame.is_some())?;
            tap(&mut rt, "terminal")?;
            rt.key(Key::Text("PREVIEW_ONCE".into()).into());
            let echoed = |s: &State| s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.contents().matches("PREVIEW_ONCE").count() == 1
            });
            wait(&mut rt, echoed)?;
            let epoch = rt.state.snapshot.connection_epoch;
            rt.set_viewport((390., 760.), 1.);
            step(&mut rt);
            std::fs::write(root.join("cut-preview"), "")?;
            wait(&mut rt, |s| {
                s.snapshot.terminal_error.is_some() && root.join("preview-rejected").exists()
            })?;
            screenshot(&mut rt, &dir.join("preview-offline.png"))?;
            ensure!(
                rt.presented("terminal-last-screen").is_some() && !crate::terminal::can_input(&rt.state),
                "A preview outage should leave the last screen read only"
            );
            let tree = rt.accessibility_json();
            let send = accessibility_node(&tree, "compact-terminal-send").context("Preview Send")?;
            ensure!(send["states"].as_array().is_some_and(|states|
                states.contains(&serde_json::json!("disabled"))));
            visible_controls(&rt, &["retry-terminal-preview", "terminal-preview-details"])?;
            rt.set_viewport((195., 640.), 1.);
            rt.set_keyboard_inset(390.);
            screenshot(&mut rt, &dir.join("preview-offline-195.png"))?;
            visible_controls(&rt, &["terminal-recovery-heading", "retry-terminal-preview", "terminal-preview-details"])?;
            rt.set_keyboard_inset(0.);
            rt.set_viewport((390., 760.), 1.);
            step(&mut rt);
            tap(&mut rt, "terminal-preview-details")?;
            ensure!(rt.find("connection-field/Preview").is_some());
            tap(&mut rt, "connection-close")?;
            std::fs::remove_file(root.join("hold-resumed-screen"))?;
            wait(&mut rt, echoed).context("Command preview stayed disconnected after two faults")?;
            ensure!(rt.state.snapshot.connection_epoch == epoch, "Control reconnected");
            eprintln!("PASS Command preview recovered without replaying terminal input");
            return Ok(());
        }
        if mode == "resize-retry" {
            return prove_terminal_resize_retry(&mut rt, dir);
        }
        if mode == "select-retry" {
            return prove_terminal_selection_retry(&mut rt, dir);
        }
        if matches!(mode.as_str(), "reconnect-catalog" | "reconnect-empty") {
            return prove_reconnecting_sidebar(&mut rt, dir, &mode);
        }
        return prove_catalog_recovery(&mut rt, dir, &mode);
    }
    if let Ok(fixture) = std::env::var("COLLIE_GIT_BOOKMARK_PROOF") {
        return crate::review_ui::proof::local_bookmark(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_LAZYGIT_PROOF") {
        return lazygit::run(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_GIT_EDITOR_FOCUS_PROOF") {
        return crate::review_ui::proof::worktree_editor_focus(&mut rt, dir, &fixture);
    }
    if let Ok(blocks) = std::env::var("COLLIE_WORKTREE_PROOF") {
        return prove_worktree(&mut rt, dir, &blocks);
    }
    if let Ok(target) = std::env::var("COLLIE_BRANCH_PICKER_SCALE_PROOF") {
        return prove_branch_picker_scale(&mut rt, dir, &target);
    }
    if let Ok(fixture) = std::env::var("COLLIE_EXACT_CLOSE_PROOF") {
        return task_cleanup::exact_close(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_TASK_CLEANUP_PROOF") {
        return task_cleanup::run(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ARCHIVED_CLEANUP_PROOF") {
        return task_cleanup::archived_worktree(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CLEANUP_FOLDER_PROOF") {
        return task_cleanup::retained_folder(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CLEANUP_RECOVERY_PROOF") {
        return task_cleanup::recovery_history(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CLEANUP_RECHECK_PROOF") {
        return task_cleanup::recheck_history(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ARCHIVE_RETENTION_PROOF") {
        return task_cleanup::retention(&mut rt, dir, &fixture);
    }
    if let Ok(block) = std::env::var("COLLIE_WORKTREE_TRACKED_FILE_PROOF") {
        return prove_tracked_file(&mut rt, dir, &block);
    }
    if let Ok(block) = std::env::var("COLLIE_LOCAL_FIDELITY_PROOF") {
        return crate::review_ui::proof::local_fidelity(&mut rt, dir, &block);
    }
    if let Ok(fixture) = std::env::var("COLLIE_SPLIT_PROOF") {
        return prove_splits(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_FLOATING_PROOF") {
        return floating::run(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CLI_PAIR_PROOF") {
        return provider_pair::run(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_TAB_SCOPE_PROOF") {
        return prove_tab_scope(&mut rt, dir, &fixture);
    }
    if let Ok(visit) = std::env::var("COLLIE_PANELS_PROOF") {
        return prove_panel_preferences(&mut rt, dir, &visit);
    }
    if let Ok(visit) = std::env::var("COLLIE_UI_SCALE_PROOF") {
        return prove_interface_size(&mut rt, dir, &visit);
    }
    if std::env::var_os("COLLIE_JOURNAL_PROOF").is_some() {
        return prove_usage_journal(&mut rt);
    }
    if let Ok(blocks) = std::env::var("COLLIE_REPORT_PROOF") {
        return prove_report(&mut rt, dir, &blocks);
    }
    if let Ok(fixture) = std::env::var("COLLIE_NATIVE_WINDOWS_PROOF") {
        return native_windows::run(&mut rt, &fixture);
    }
    if let Ok(path) = std::env::var("COLLIE_REPO_PROOF") {
        return prove_repositories(&mut rt, dir, &path);
    }
    if let Ok(fixture) = std::env::var("COLLIE_REPOS_SCALE_PROOF") {
        return prove_repository_scale(&mut rt, dir, &fixture);
    }
    if let Ok(gate) = std::env::var("COLLIE_REPO_CONCURRENT_PROOF") {
        return prove_concurrent_repository_pin(&mut rt, dir, Path::new(&gate));
    }
    if let Ok(rows) = std::env::var("COLLIE_LARGE_SIDEBAR_PROOF") {
        return prove_sidebar(&mut rt, dir, &rows);
    }
    if let Some(gate) = std::env::var_os("COLLIE_HQ_READ_PROOF") {
        return prove_hq_reads(&mut rt, dir, Path::new(&gate));
    }
    if std::env::var_os("COLLIE_BUNDLE_PROOF").is_some() {
        wait(&mut rt, |s| {
            s.attention_loaded
                && s.bundle_tunnel
                    .as_ref()
                    .is_some_and(|tunnel| tunnel.generation > 0)
                && s.epic.worker.is_some()
        })
        .context("Bundled HQ connection")?;
        screenshot(&mut rt, &dir.join("bundled-command.png"))?;
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("BUNDLE_TERMINAL_READY"))
        })?;
        let terminal = rt.state.snapshot.selected.clone();
        let epoch = rt.state.snapshot.connection_epoch;
        let question = "ace0".repeat(8);
        let positions = |rt: &Runtime<State>| -> Result<Vec<[f32; 4]>> {
            let elements = rt.elements();
            [
                "connection-details".into(),
                "sidebar-new".into(),
                "attention-heading".into(),
                format!("question-card/{question}"),
                format!("question-resolve/{question}"),
                "activity-task-prs".into(),
                "inspector-terminal-details".into(),
            ]
            .into_iter()
            .map(|key| {
                elements
                    .iter()
                    .find(|item| item.key.as_deref() == Some(key.as_str()))
                    .map(|item| item.rect)
                    .with_context(|| {
                        format!("HQ status changed the Command layout: {key} is missing")
                    })
            })
            .collect()
        };
        select_inspector_panel(&mut rt, "inspector-activity")?;
        let connected = positions(&rt)?;
        screenshot(&mut rt, &dir.join("hq-connected-command.png"))?;
        tap(&mut rt, &format!("question-resolve/{question}"))?;
        if let Some(release) = std::env::var_os("COLLIE_HQ_ACTION_RELEASE") {
            let later = "bdec".repeat(8);
            tap(&mut rt, "terminal")?;
            rt.paste("INPUT_DURING_PENDING_HQ_ACTION");
            rt.key(Key::Enter.into());
            let observed = wait_for(&mut rt, Duration::from_millis(2500), false, |s| {
                s.attention.questions.iter().any(|item| item.id == later)
                    && s.snapshot.frame.as_ref().is_some_and(|frame| {
                        Some(&frame.target) == terminal.as_ref()
                            && frame.contents().contains("INPUT_DURING_PENDING_HQ_ACTION")
                    })
            });
            std::fs::write(release, b"finish\n")?;
            observed.context("A pending HQ write blocked a new question or live terminal input")?;
            wait(&mut rt, |s| {
                s.attention.questions.iter().all(|item| item.id != later)
            })?;
            println!(
                "PASS a pending HQ action leaves incoming questions and the original Rex terminal live"
            );
        }
        let until = Instant::now() + Duration::from_secs(6);
        loop {
            step(&mut rt);
            ensure!(
                rt.state.hq_error.is_none(),
                "HQ reported a connection outage after rejecting one action: {:?}",
                rt.state.hq_error,
            );
            if rt.elements().iter().any(|item| {
                item.key.as_deref() == Some("navigation-feedback")
                    && item
                        .text
                        .as_deref()
                        .is_some_and(|body| body.contains("This specific question"))
            }) {
                break;
            }
            ensure!(
                Instant::now() < until,
                "The rejected action did not produce feedback"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        ensure!(
            rt.state
                .attention
                .questions
                .iter()
                .any(|item| item.id == question),
            "A rejected resolution removed the question",
        );
        ensure!(
            positions(&rt)? == connected,
            "A rejected action shifted Command controls"
        );
        screenshot(&mut rt, &dir.join("hq-rejected-action.png"))?;
        println!(
            "PASS a rejected HQ action keeps the healthy connection and shows the action error"
        );
        select_inspector_panel(&mut rt, "inspector-pulls")?;
        ensure!(
            rt.find("inspector-pr-scroll").is_some(),
            "Could not open the PR inspector before interrupting HQ"
        );
        std::fs::write(dir.join("hq-forward-ready"), b"ready\n")?;
        wait(&mut rt, |s| {
            s.hq_error.is_some()
                && s.hq_worker.is_none()
                && s.last_attention_read().is_some()
                && matches!(s.snapshot.connection, Connection::Online(_))
        })
        .context("The test should observe a cached HQ outage while Rex is online")?;
        ensure!(
            [
                "show-today",
                "show-review",
                "show-epic",
                "show-notifications",
                "inspector-pulls",
                "inspector-panel-picker",
                "inspector-pr-scroll",
            ]
            .iter()
            .all(|key| rt.find(key).is_some())
                && rt
                    .elements()
                    .iter()
                    .any(|item| item.text.as_deref() == Some("HQ recovering")),
            "Losing HQ hid destinations, changed the inspector panel, or failed to explain the partial connection"
        );
        let click_without_poll = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
            let (x, y) = rt.find(key).with_context(|| format!("Missing {key}"))?;
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            Ok(())
        };
        click_without_poll(&mut rt, "inspector-panel-picker")?;
        click_without_poll(&mut rt, "inspector-option/inspector-activity")?;
        ensure!(
            rt.state.hq_worker.is_none(),
            "The outage wasn't visible while measuring Command"
        );
        let recovering = positions(&rt)?;
        ensure!(
            recovering
                .iter()
                .zip(&connected)
                .all(|(a, b)| { a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5) }),
            "HQ recovery moved Command controls or questions: {connected:?} → {recovering:?}"
        );
        capture_presented(&mut rt, &dir.join("hq-recovering-command.png"))?;
        click_without_poll(&mut rt, "sidebar-new")?;
        click_without_poll(&mut rt, "new-agent")?;
        ensure!(
            !rt.state.launch.open,
            "An unavailable HQ allowed agent launch"
        );
        rt.key(Key::Escape.into());
        rt.frame(1.0 / 60.0);
        ensure!(rt.find("sidebar-new-menu").is_none());
        click_without_poll(&mut rt, "activity-task-prs")?;
        ensure!(
            rt.find("inspector-pr-scroll").is_some(),
            "A cached linked PR should still open its inspector during HQ recovery"
        );
        click_without_poll(&mut rt, "terminal-link-pr")?;
        ensure!(
            rt.state.link_draft.is_none(),
            "An unavailable HQ accepted a new link draft"
        );
        tap(&mut rt, "terminal")?;
        rt.paste("INPUT_DURING_HQ_RECOVERY");
        rt.key(Key::Enter.into());
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("INPUT_DURING_HQ_RECOVERY"))
        })?;
        println!(
            "PASS an HQ-only interruption keeps the workspace destinations, cached age, and live terminal input"
        );
        wait(&mut rt, |s| {
            s.hq_worker.is_some()
                && s.hq_error.is_none()
                && s.bundle_tunnel
                    .as_ref()
                    .is_some_and(|tunnel| tunnel.generation >= 2)
        })
        .context("Bundle did not recreate its interrupted HQ forward")?;
        ensure!(
            rt.state.snapshot.selected == terminal && rt.state.snapshot.connection_epoch == epoch,
            "Restarting the HQ forward moved or reconnected the live terminal"
        );
        tap(&mut rt, "terminal")?;
        rt.paste("TERMINAL_AFTER_HQ_FORWARD");
        rt.key(Key::Enter.into());
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("TERMINAL_AFTER_HQ_FORWARD"))
        })?;
        println!(
            "PASS: a bundled launch replaced its interrupted HQ forward and kept its live Rex terminal usable"
        );
        return Ok(());
    }
    if std::env::var_os("COLLIE_EPIC_PROOF").is_some() {
        return crate::epic_ui::proof::run(&mut rt, dir);
    }
    if let Ok(targets) = std::env::var("COLLIE_TERMINAL_MENU_PROOF") {
        return terminal_menu::prove(&mut rt, dir, &targets);
    }
    if let Ok(fixture) = std::env::var("COLLIE_TERMINAL_IME_PROOF") {
        return terminal_ime::prove(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CLIPBOARD_IMAGE_PROOF") {
        return clipboard_image::prove(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_REPORT_TERMINAL_PASTE_PROOF") {
        return report_paste::prove(&mut rt, &fixture);
    }
    if let Ok(mode) = std::env::var("COLLIE_TERMINAL_INPUT_PROOF") {
        if mode == "leader" {
            return prove_terminal_prefix(&mut rt, dir);
        }
        if mode == "shift-enter" {
            return prove_shift_enter(&mut rt, dir);
        }
        if mode == "search" || mode == "search-phone" {
            return prove_terminal_search(&mut rt, dir, folded_terminal);
        }
        if mode == "menu-overlays" {
            wait(&mut rt, |s| {
                s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.contents().contains("MENU_FOCUS_READY"))
            })?;
            return prove_menu_overlays(&mut rt, dir);
        }
        if mode == "cursor" {
            return prove_terminal_cursor(&mut rt, dir);
        }
        if mode == "palette" {
            return prove_terminal_palette(&mut rt, dir);
        }
        if mode == "font" {
            return prove_terminal_font(&mut rt, dir);
        }
        return prove_terminal_input(&mut rt, dir, &mode);
    }
    if let Ok(block) = std::env::var("COLLIE_EXIT_PROOF") {
        return prove_terminal_exit(&mut rt, dir, &block);
    }
    if let Ok(fixture) = std::env::var("COLLIE_TODAY_BRIEF_PROOF") {
        return crate::today_ui::proof::generate(&mut rt, dir, &fixture);
    }
    if std::env::var_os("COLLIE_TODAY_RESUME_PROOF").is_some() {
        return crate::today_ui::proof::archived(&mut rt);
    }
    if let Ok(ids) = std::env::var("COLLIE_TODAY_CONVERSATION_PROOF") {
        return crate::today_ui::proof::conversations(&mut rt, dir, &ids);
    }
    if let Ok(item) = std::env::var("COLLIE_TODAY_PROOF") {
        return crate::today_ui::proof::run(&mut rt, dir, &item);
    }
    if let Ok(rows) = std::env::var("COLLIE_NOTIFICATION_SCALE_PROOF") {
        return prove_notification_scale(&mut rt, dir, &rows);
    }
    if let Ok(routes) = std::env::var("COLLIE_NOTIFICATION_ROUTE_PROOF") {
        return prove_notification_routes(&mut rt, dir, &routes);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ARCHIVE_RESUME_FOCUS_PROOF") {
        return prove_archive_resume_focus(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_CATCH_UP_SCALE_PROOF") {
        return prove_catch_up_scale(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ACTIVITY_PRIORITY_PROOF") {
        return prove_activity_priority(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ATTENTION_SCALE_PROOF") {
        return prove_attention_scale(&mut rt, dir, &fixture);
    }
    if std::env::var_os("COLLIE_NOTIFICATION_HISTORY_PROOF").is_some() {
        return prove_notification_history(&mut rt, dir);
    }
    if let Ok(alerts) = std::env::var("COLLIE_REVIEW_ALERT_PROOF") {
        return prove_review_alerts(&mut rt, dir, &alerts);
    }
    if let Ok(event) = std::env::var("COLLIE_PR_ALERT_RESUME_PROOF") {
        return prove_wait_resume(&mut rt, &event);
    }
    if std::env::var_os("COLLIE_PR_WAIT_PROOF").is_some() {
        return prove_pr_wait(&mut rt, dir);
    }
    if let Ok(mode) = std::env::var("COLLIE_REVIEW_RESTORE_PROOF") {
        return crate::review_ui::proof::reopen(&mut rt, dir, &mode);
    }
    if let Ok(target) = std::env::var("COLLIE_REVIEW_PENDING_PROOF") {
        return crate::review_ui::proof::reopen_pending_agent(&mut rt, dir, &target);
    }
    if std::env::var_os("COLLIE_REVIEW_FEEDBACK_PROOF").is_some() {
        return crate::review_ui::proof::my_pr_feedback(&mut rt, dir);
    }
    if let Ok(owners) = std::env::var("COLLIE_INSPECTOR_PRS_PROOF") {
        return crate::command_ui::pulls::proof::run(&mut rt, dir, &owners);
    }
    if let Ok(question) = std::env::var("COLLIE_REVIEW_PROOF") {
        return crate::review_ui::proof::run(&mut rt, dir, &question);
    }
    if let Ok(key) = std::env::var("COLLIE_DIFF_CONTEXT_PROOF") {
        return crate::review_ui::proof::expand_context(&mut rt, dir, &key);
    }
    if let Ok(fixture) = std::env::var("COLLIE_DIFF_WORKTREE_CONTEXT_PROOF") {
        return crate::review_ui::proof::expand_worktree_context(&mut rt, dir, &fixture);
    }
    if std::env::var_os("COLLIE_REVIEW_QUEUE_PROOF").is_some() {
        return crate::review_ui::proof::large_queue(&mut rt, dir);
    }
    if let Ok(fixture) = std::env::var("COLLIE_AGENT_LAUNCH_FOCUS_PROOF") {
        return prove_launch_focus(&mut rt, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_AGENT_SPLIT_PROOF") {
        return prove_agent_split(&mut rt, dir, &fixture);
    }
    if let Ok(cwd) = std::env::var("COLLIE_LAUNCH_PROOF_CWD") {
        return prove_launch(&mut rt, dir, &cwd);
    }
    if let Ok(cwd) = std::env::var("COLLIE_SHELL_LAUNCH_PROOF_CWD") {
        return prove_shell_launch(&mut rt, dir, &cwd);
    }
    if let Ok(cwd) = std::env::var("COLLIE_SHELL_COLD_PROOF_CWD") {
        return prove_first_shell(&mut rt, &cwd);
    }
    if std::env::var_os("COLLIE_LAUNCH_PREFERENCE_PROOF").is_some() {
        wait(&mut rt, |s| {
            s.snapshot.frame.is_some() && s.hq_worker.is_some()
        })?;
        tap_sidebar_new(&mut rt, "new-agent")?;
        ensure!(
            rt.state.launch.provider == collie::hq::Provider::Codex,
            "A new process should default to the last successfully launched provider",
        );
        tap(&mut rt, "choose-claude")?;
        tap(&mut rt, "launch-cancel")?;
        tap_sidebar_new(&mut rt, "new-agent")?;
        ensure!(
            rt.state.launch.provider == collie::hq::Provider::Codex,
            "Canceling a draft should keep the most recent successful provider",
        );
        println!(
            "PASS the launch form remembers Codex across restart and ignores a canceled change"
        );
        return Ok(());
    }
    if let Ok(fixture) = std::env::var("COLLIE_AGENT_DELEGATION_PROOF") {
        return prove_agent_delegation(&mut rt, dir, &fixture);
    }
    if let Ok(id) = std::env::var("COLLIE_ACTIVITY_PROOF") {
        return prove_agent_activity(&mut rt, dir, &id);
    }
    if let Ok(draft) = std::env::var("COLLIE_AGENT_RENAME_PROOF") {
        return prove_agent_rename(&mut rt, dir, &draft);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ARCHIVE_ATTENTION_PROOF") {
        return prove_attention_during_archive(&mut rt, dir, &fixture);
    }
    if let Ok(fixture) = std::env::var("COLLIE_ARCHIVE_FINDER_PROOF") {
        return prove_visible_archive_finder(&mut rt, dir, &fixture);
    }
    if let Ok(last) = std::env::var("COLLIE_ARCHIVE_SCALE_PROOF") {
        return prove_archive_scale(&mut rt, dir, &last);
    }
    if let Ok(ids) = std::env::var("COLLIE_ARCHIVE_PROOF") {
        return prove_archive(&mut rt, dir, &ids);
    }
    if let Ok(id) = std::env::var("COLLIE_COMMAND_PREVIEW_PROOF") {
        return prove_approval_preview(&mut rt, dir, &id);
    }
    if let Ok(id) = std::env::var("COLLIE_APPROVAL_ACTION_PROOF") {
        return prove_approval_action(&mut rt, dir, &id);
    }
    if let Ok(options) = std::env::var("COLLIE_ATTENTION_OPTIONS") {
        return prove_attention_options(&mut rt, dir, &options);
    }
    if let Ok(fixture) = std::env::var("COLLIE_QUESTION_NOTICE_PROOF") {
        return prove_live_question_notice(&mut rt, dir, &fixture);
    }
    if let Ok(tasks) = std::env::var("COLLIE_TASK_STANDING_PROOF") {
        return prove_task_standing(&mut rt, dir, &tasks);
    }
    if let Ok(questions) = std::env::var("COLLIE_HQ_PROOF_QUESTIONS") {
        let (first, second) = questions
            .split_once(',')
            .context("Supply two HQ question IDs")?;
        return prove_attention(&mut rt, dir, first, second);
    }
    wait(&mut rt, |s| s.snapshot.catalog_loaded).context("Read the workspace catalog")?;
    println!("PASS: Collie receives Rex catalog through the background worker");
    let before = rt
        .state
        .snapshot
        .sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect::<Vec<_>>();
    if before.is_empty() && crate::terminal::shows_empty_workspace_action(&rt.state) {
        tap(&mut rt, crate::terminal::EMPTY_WORKSPACE_ACTION)?;
    } else {
        tap_sidebar_new(&mut rt, "new-session")?;
    }
    wait(&mut rt, |s| {
        s.snapshot.interactive
            && s.snapshot
                .selected
                .as_ref()
                .is_some_and(|t| !before.contains(&t.session))
            && s.snapshot.frame.is_some()
    })
    .with_context(|| format!("New session button; notice: {}", rt.state.notice))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("terminal")),
        "A new space did not focus its terminal"
    );
    println!("PASS: Collie New button receives an interactive terminal");
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No created terminal")?;
    std::thread::sleep(Duration::from_millis(500));
    step(&mut rt);
    let result = (|| -> Result<()> {
        rt.paste("printf '\\033[32mNATIVE_UI_%s\\033[0m\\n' 'CONNECTED'");
        rt.key(Key::Enter.into());
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.contents().contains("NATIVE_UI_CONNECTED"))
        })?;
        println!(
            "PASS: Collie button creates real session; terminal paste and Enter render Rex output"
        );
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| (f.columns, f.height()) == s.terminal_size)
        })?;
        println!("PASS: terminal fits the rendered Collie viewport");
        prove_rename(&mut rt, &target)?;

        let wide = rt.state.terminal_size.0;
        rt.set_viewport((1040.0, 640.0), 1.0);
        wait(&mut rt, |s| {
            !s.command.inspector()
                && s.terminal_size.0 >= 80
                && s.terminal_size.0 < wide
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.columns == s.terminal_size.0)
        })
        .context("Wait for the terminal to fit the narrow window")?;
        let compact = rt.state.terminal_size.0;
        tap(&mut rt, "toggle-inspector")?;
        wait(&mut rt, |s| {
            s.command.inspector() && s.terminal_size.0 < compact
        })?;
        let with_inspector = rt.state.terminal_size.0;
        ensure!(rt.find("agent-inspector").is_some(), "Inspector is missing");
        tap(&mut rt, "toggle-inspector")?;
        ensure!(
            rt.find("agent-inspector").is_none(),
            "Inspector stayed visible"
        );
        wait(&mut rt, |s| {
            s.terminal_size.0 > with_inspector
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == target && frame.columns == s.terminal_size.0
                })
        })
        .with_context(|| {
            let s = &rt.state;
            let frame = s.snapshot.frame.as_ref().map(|frame| (frame.columns, frame.height()));
            format!("Inspector resize from {with_inspector} columns: viewport {:?}, frame {frame:?}, owned {}", s.terminal_size, s.snapshot.interactive)
        })?;
        screenshot(&mut rt, &dir.join("command-inspector-hidden.png"))?;
        tap(&mut rt, "toggle-inspector")?;
        ensure!(
            rt.find("agent-inspector").is_some(),
            "Inspector did not reopen"
        );
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(&mut rt);
        println!(
            "PASS: hiding the Command inspector expands the live terminal at minimum window size"
        );
        prove_panes(&mut rt, dir)?;
        command(
            &mut rt,
            "printf '\\033]7501;app=collie-proof:state=blocked:kind=question:msg=UmVhZHkgZm9yIHlvdXIgaW5wdXQ=\\007'; sleep 30",
        )?;
        wait(&mut rt, |s| {
            s.snapshot
                .sessions
                .iter()
                .flat_map(|s| &s.blocks)
                .any(|b| b.block_id == target.block && b.activity() == "blocked")
        })?;
        screenshot(&mut rt, &dir.join("live.png"))?;
        println!("PASS: structured agent attention appears in the actual Collie inspector");
        tap(&mut rt, "new-terminal")?;
        wait(&mut rt, |s| {
            s.snapshot.interactive
                && s.snapshot
                    .selected
                    .as_ref()
                    .is_some_and(|t| t.session == target.session && t.block != target.block)
                && s.snapshot.frame.is_some()
        })
        .context("Create second terminal through Collie")?;
        std::thread::sleep(Duration::from_millis(500));
        command(&mut rt, "printf 'SECOND_UI_%s\\n' 'CONNECTED'")?;
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.contents().contains("SECOND_UI_CONNECTED"))
        })
        .context("Echo input in the second terminal")?;
        let second = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Second terminal not selected")?;
        tap(&mut rt, &format!("terminal-tab/{}", target.block))?;
        wait(&mut rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == target && frame.contents().contains("NATIVE_UI_CONNECTED")
            })
        })
        .context("Select the first terminal from the tab strip")?;
        tap(&mut rt, &format!("terminal-tab/{}", second.block))?;
        wait(&mut rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == second && frame.contents().contains("SECOND_UI_CONNECTED")
            })
        })
        .context("Select the second terminal from the tab strip")?;
        println!("PASS: Command tabs switch live terminals within a space");
        let active_tab = crate::command_ui::tabs::key_for(&rt.state, &second);
        let (x, y) = rt.find(&active_tab).context("Selected terminal tab")?;
        let ([_, top, _, _], _) = rt.presented(&active_tab).context("Selected tab bounds")?;
        rt.pointer_move(0.0, 0.0);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (before, width) = capture_presented(&mut rt, &dir.join("terminal-tab-selected.png"))?;
        let sample_x = (x * rt.zoom()).round() as usize;
        let sample_y = ((top + 4.0) * rt.zoom()).round() as usize;
        let sample = 4 * (sample_y * width as usize + sample_x);
        rt.pointer_move(x, y);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (hover, _) = capture_presented(&mut rt, &dir.join("terminal-tab-selected-hover.png"))?;
        ensure!(
            before[sample..sample + 4] == hover[sample..sample + 4]
                && rt.state.snapshot.selected.as_ref() == Some(&second),
            "Hovering the selected terminal tab should keep its rendered selection fill and live target"
        );
        rt.pointer_move(0.0, 0.0);
        step(&mut rt);
        let first_tab = crate::command_ui::tabs::key_for(&rt.state, &target);
        rt.update(|_, tx| tx.focus(&active_tab, true));
        step(&mut rt);
        for (key, tab) in [
            (Key::Left, first_tab.as_str()),
            (Key::End, active_tab.as_str()),
            (Key::Home, first_tab.as_str()),
        ] {
            rt.key(key.into());
            step(&mut rt);
            ensure!(
                focused(&rt, tab) && rt.state.snapshot.selected.as_ref() == Some(&second),
                "Browsing shell tabs should focus {tab} without switching the live terminal"
            );
        }
        rt.key(Key::Enter.into());
        wait(&mut rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == target && frame.contents().contains("NATIVE_UI_CONNECTED")
            })
        })?;
        ensure!(
            focused(&rt, "terminal"),
            "Opening the focused shell tab should focus its terminal"
        );
        tap(&mut rt, &active_tab)?;
        wait(&mut rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == second)
        })?;
        println!("PASS arrow keys browse shell tabs and Return opens the exact live terminal");
        prove_finder(&mut rt, dir, &target, &second)?;
        prove_view_history(&mut rt, &target, &second)?;
        prove_companion(&mut rt, dir, &target, &second)?;
        tap_terminal_action(&mut rt, "close-terminal")?;
        tap(&mut rt, "confirm-close")?;
        wait(&mut rt, |s| {
            !s.snapshot.interactive
                && !s
                    .snapshot
                    .sessions
                    .iter()
                    .flat_map(|s| &s.blocks)
                    .any(|b| b.block_id == second.block)
                && s.snapshot.frame.is_some()
        })
        .context("Close the second terminal")?;
        tap(&mut rt, &format!("block/{}", target.block))?;
        wait(&mut rt, |s| {
            s.snapshot.selected.as_ref() == Some(&target)
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|f| f.target == target)
        })
        .context("Select the first terminal again")?;
        tap(&mut rt, "terminal")?;
        wait(&mut rt, |s| {
            s.snapshot.interactive
                && s.snapshot.frame.as_ref().is_some_and(|f| {
                    f.target == target && f.contents().contains("NATIVE_UI_CONNECTED")
                })
        })?;
        println!(
            "PASS: create, type in and close a second terminal; restore the first without stale frames"
        );
        if rt.state.hq_worker.is_some() {
            prove_wait(&mut rt, dir, &target)?;
        }
        tap_terminal_action(&mut rt, "close-terminal")?;
        ensure!(
            rt.state
                .confirm_close
                .as_ref()
                .is_some_and(|close| close.target == target),
            "Close skipped confirmation"
        );
        tap(&mut rt, "cancel-close")?;
        ensure!(
            rt.state.confirm_close.is_none(),
            "Cancel did not dismiss confirmation"
        );
        open_diagnostics(&mut rt)?;
        tap(&mut rt, "connection-reconnect")?;
        tap(&mut rt, "connection-close")?;
        wait(&mut rt, |s| {
            !s.snapshot.interactive
                && s.snapshot
                    .sessions
                    .iter()
                    .any(|s| s.session_id == target.session)
                && s.snapshot.frame.is_some()
        })?;
        println!("PASS: close cancellation and reconnect preserve the running session");
        Ok(())
    })();
    if result.is_err() {
        screenshot(&mut rt, &dir.join("failed-ui.png"))?;
        if let Some(frame) = &rt.state.snapshot.frame
            && frame.target == target
        {
            std::fs::write(dir.join("failed-terminal.txt"), frame.contents())?;
        }
        eprintln!("UI notice: {}", rt.state.notice);
    }
    // This exact identity came from the New button above; no pre-existing session is closed.
    let socket = std::env::var("COLLIE_SOCKET")?;
    let cleanup = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut backend = Backend::connect(&socket).await?;
            backend.attach(&target.session).await?;
            backend
                .control
                .call("session.destroy", json!({"session_id":target.session}))
                .await?;
            Ok::<_, anyhow::Error>(())
        });
    cleanup.context("Could not remove the UI proof's disposable session")?;
    result?;
    println!("PASS: UI proof session removed");
    Ok(())
}

fn prove_rex_agent_context_rename(mut state: State) -> Result<()> {
    setup(&mut state, Arc::new(|| {}));
    let size = (412.0, 800.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Rex agent rename", size, crate::init, |s, cx| {
            cx.reduced_motion(true);
            ui::view_for_device(s, cx, true).on_paste(crate::terminal::paste_text)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .in_window_popup_menus(true)
        .on_popup_menu(ui::show_popup_menu)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);

    wait(&mut rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .and_then(|target| ui::terminal_for(s, target))
            .is_some_and(|block| !block.statuses.is_empty())
    })?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Selected Rex agent")?;
    let row = format!("block/{}", target.block);
    ensure!(rt.state.active_terminal_agent(&target).is_none());
    tap(&mut rt, "mobile-sessions")?;
    let (x, y) = rt.find(&row).context("Rex agent row")?;
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for _ in 0..44 {
        step(&mut rt);
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.75);
    step(&mut rt);
    tap(&mut rt, "context-menu-item-rename-task")?;
    let name = "Renamed Rex agent";
    rt.ime(rune::Ime::Commit(name.into()));
    step(&mut rt);
    tap(&mut rt, "rename-save")?;
    wait(&mut rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == target.session)
            .is_some_and(|space| {
                space
                    .windows
                    .iter()
                    .any(|window| window.custom_label() == Some(name))
                    || space
                        .blocks
                        .iter()
                        .any(|block| block.block_id == target.block && block.label == name)
            })
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(&row)
                && element
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(name))),
        "Rex accepted the rename but the agent row still shows its old name"
    );
    ensure!(
        rt.state
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == target.session)
            .is_some_and(|space| space
                .windows
                .iter()
                .any(|window| window.custom_label() == Some("Original tab label"))),
        "Renaming an agent row changed the separate tab label"
    );
    android_back(&mut rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("show-finder")
                && element
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(name))),
        "The folded Command bar did not pick up the new agent name"
    );
    println!(
        "PASS long-press Rename task updates the Rex agent row and Command title while preserving its tab label"
    );
    Ok(())
}

fn prove_drawer_menu(state: State, dir: &Path) -> Result<()> {
    let capture_still = |rt: &mut Runtime<State>, name: &str| {
        rt.set_system_reduced_motion(true);
        step(rt);
        let result = screenshot(rt, &dir.join(name));
        rt.set_system_reduced_motion(false);
        step(rt);
        result
    };
    let size = (412.0, 800.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie drawer proof", size, crate::init, |s, cx| {
            ui::view_for_device(s, cx, true)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .in_window_popup_menus(true)
        .on_popup_menu(ui::show_popup_menu)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);
    step(&mut rt);
    visible_controls(&rt, &["terminal-task-status", "terminal-task-title"])?;
    capture_still(&mut rt, "command-status.png")?;
    tap(&mut rt, "mobile-sessions")?;
    let opening = rt.presented("compact-drawer").context("Drawer entering")?.0;
    for _ in 0..20 { step(&mut rt); }
    let open = rt.presented("compact-drawer").context("Drawer open")?.0;
    ensure!(opening[0] + 12.0 < open[0], "Sessions should slide in from the left: {opening:?} -> {open:?}");
    let ([close_x, close_y, close_w, close_h], _) =
        rt.presented("close-compact-drawer").context("Attached close control")?;
    ensure!(close_x >= open[0] && close_x + close_w <= open[0] + open[2]
        && (close_y - open[1]).abs() <= 1.0 && close_w >= 44.0 && close_h >= 44.0);
    let session_rows = [
        ("space/session:demo", 31.5),
        ("block/block:demo", 24.75),
        ("block/block:review", 38.25),
    ];
    for (key, height) in session_rows {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Drawer row {key}"))?;
        ensure!((bounds[3] - height).abs() < 0.5, "Expected desktop density for {key}: {bounds:?}");
    }
    capture_still(&mut rt, "sessions-drawer.png")?;

    let state = rt.state.snapshot.selected.clone();
    let spaces = rt.presented("collapse-spaces").context("Spaces disclosure")?.0;
    let agents = rt.presented("collapse-agents").context("Agents disclosure")?.0;
    ensure!((spaces[0] - agents[0]).abs() < 0.5 && (spaces[3] - agents[3]).abs() < 0.5);
    tap(&mut rt, "collapse-agents")?;
    for _ in 0..20 { step(&mut rt); }
    ensure!(rt.find("block/block:demo").is_none()
        && rt.find("space/session:demo").is_some()
        && rt.state.snapshot.selected == state);
    capture_still(&mut rt, "agents-collapsed.png")?;
    rt.key(Key::Right.into());
    step(&mut rt);
    for _ in 0..20 { step(&mut rt); }
    visible_controls(&rt, &["block/block:demo", "block/block:review", "space/session:demo"])?;
    let (x, y) = rt.find("space/session:demo").context("Session row")?;
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    for _ in 0..44 { step(&mut rt); }
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.75);
    step(&mut rt);
    visible_controls(&rt, &["context-menu-item-rename-space"])?;
    ensure!(rt.state.snapshot.selected == state);
    capture_still(&mut rt, "sessions-context-menu.png")?;
    tap(&mut rt, "context-menu-item-rename-space")?;
    ensure!(rt.find("rename-value").is_some(), "Long press should reach the space's Rename form");
    android_back(&mut rt);
    ensure!(rt.state.compact_drawer == Some(ui::Drawer::Sessions));

    let (x, y) = rt.find("block/block:demo").context("Agent task row")?;
    rt.touch(2, rune::TouchPhase::Started, x, y, 1.0);
    for _ in 0..44 { step(&mut rt); }
    rt.touch(2, rune::TouchPhase::Ended, x, y, 1.75);
    step(&mut rt);
    visible_controls(&rt, &["context-menu-item-rename-task", "context-menu-item-edit-task-wait",
        "context-menu-item-pin-task"])?;
    capture_still(&mut rt, "agent-context-menu.png")?;
    android_back(&mut rt);
    ensure!(rt.state.compact_drawer == Some(ui::Drawer::Sessions) && rt.state.popup_menu.is_none());
    // Capture real motion with the CPU renderer, which cannot rasterize the
    // working agent's rotating arc. Let the demo agent finish before closing.
    let sessions = rt.state.snapshot.sessions.clone();
    rt.update(|s, tx| {
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
        tx.instant();
    });
    for _ in 0..18 { step(&mut rt); }
    let (x, y) = rt.find("compact-drawer-header").context("Sessions header")?;
    rt.touch(3, rune::TouchPhase::Started, x, y, 2.0);
    rt.touch(3, rune::TouchPhase::Moved, x - 96.0, y, 2.08);
    step(&mut rt);
    let partial = rt.presented("compact-drawer").context("Dragging Sessions")?.0;
    ensure!((open[0] - partial[0] - 96.0).abs() < 1.0,
        "Sessions should follow the finger on the way out: {partial:?}");
    screenshot(&mut rt, &dir.join("sessions-drawer-drag.png"))?;
    rt.touch(3, rune::TouchPhase::Cancelled, x - 96.0, y, 2.09);
    for _ in 0..20 { step(&mut rt); }
    ensure!(rt.presented("compact-drawer").context("Cancelled dismissal")?.0 == open);
    tap(&mut rt, "close-compact-drawer")?;
    screenshot(&mut rt, &dir.join("sessions-drawer-closing.png"))?;
    let exiting = rt.elements().into_iter().find(|e| {
        e.key.as_deref() == Some("compact-drawer") && e.exiting
    }).context("Sessions should travel back to its edge")?;
    ensure!(exiting.opacity > 0.99 && exiting.rect[0] < open[0],
        "The closing drawer should stay opaque while moving: {:?}, {}", exiting.rect, exiting.opacity);
    for _ in 0..20 { step(&mut rt); }
    ensure!(rt.find("compact-drawer").is_none());

    rt.update(|s, tx| {
        s.snapshot.sessions = sessions;
        tx.instant();
    });
    step(&mut rt);
    tap(&mut rt, "mobile-details")?;
    let opening = rt.presented("compact-drawer").context("Details entering")?.0;
    for _ in 0..20 { step(&mut rt); }
    let open = rt.presented("compact-drawer").context("Details open")?.0;
    ensure!(opening[0] > open[0] + 12.0, "Details should slide in from the right: {opening:?} -> {open:?}");
    capture_still(&mut rt, "details-drawer.png")?;
    let (x, y) = (open[0] + 32.0, open[1] + 22.0);
    rt.touch(4, rune::TouchPhase::Started, x, y, 3.0);
    rt.touch(4, rune::TouchPhase::Moved, x + 84.0, y, 3.08);
    step(&mut rt);
    let partial = rt.presented("compact-drawer").context("Dragging Details")?.0;
    ensure!((partial[0] - open[0] - 84.0).abs() < 1.0,
        "Details should follow the finger on the way out: {partial:?}");
    rt.touch(4, rune::TouchPhase::Ended, x + 84.0, y, 3.09);
    for _ in 0..20 { step(&mut rt); }
    ensure!(rt.state.compact_drawer.is_none() && rt.find("compact-drawer").is_none(),
        "Dragging the Details header outward should dismiss the drawer");
    rt.set_viewport((1100.0, 800.0), 1.0);
    step(&mut rt);
    if rt.find("expand-sidebar").is_some() {
        tap(&mut rt, "expand-sidebar")?;
    }
    for (key, height) in session_rows {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Docked row {key}"))?;
        ensure!((bounds[3] - height).abs() < 0.5, "Expected desktop density for docked {key}: {bounds:?}");
    }
    let (x, y) = rt.find("block/block:demo").context("Wide task row")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(&mut rt);
    visible_controls(&rt, &["context-menu-item-rename-task", "context-menu-item-edit-task-wait",
        "context-menu-item-pin-task"])?;
    println!("PASS status mark, attached drawer controls, slide entrances, and shared touch and pointer context actions");
    println!("PASS mobile Sessions matches desktop row density when folded and docked");
    println!("PASS Spaces and Agents disclosures align and collapse independently");
    Ok(())
}

fn prove_agent_usage(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let worker = collie::hq::Worker::from_environment(|| {})?.context("Usage fixture needs HQ")?;
    rt.update(move |s, _| s.hq_worker = Some(worker));
    rt.set_viewport((412.0, 800.0), 1.0);
    step(rt);
    tap(rt, "mobile-details")?;
    tap(rt, "show-agent-usage")?;
    let loading = rt.presented("usage-close").context("Usage loading action")?.0;
    capture_presented(rt, &dir.join("folded-usage-loading.png"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        step(rt);
        let tree = rt.accessibility_json().to_string();
        if ["Codex", "Claude", "41% used", "63% used", "Resets in", "Even usage pace: 20%"]
            .iter().all(|item| tree.contains(item)) {
            break;
        }
        ensure!(Instant::now() < deadline, "Usage did not render both providers");
        std::thread::sleep(Duration::from_millis(20));
    }
    // A terminal may reconnect underneath a still-valid HQ dialog.
    rt.update(|s, _| s.snapshot.connection_epoch += 1);
    step(rt);
    ensure!(rt.find("usage-close").is_some(), "Rex recovery dismissed HQ usage");
    screenshot(rt, &dir.join("folded-agent-usage.png"))?;
    let loaded = rt.presented("usage-close").context("Usage close action")?.0;
    ensure!(loading == loaded, "Usage controls moved on load: {loading:?} -> {loaded:?}");
    let usage = rt.accessibility_json().to_string();
    ensure!(!usage.contains("99% used"), "An expired window still looks active");
    for expected in ["59% left", "99.9% used · 0.1% left", "Reset passed", "6d 13h", "Resets in"] {
        ensure!(usage.contains(expected), "Missing usage detail {expected}");
    }
    rt.set_viewport((195.0, 460.0), 1.0);
    step(rt);
    visible_controls(rt, &["usage-refresh", "usage-close"])?;
    screenshot(rt, &dir.join("narrow-agent-usage.png"))?;
    rt.set_viewport((280.0, 460.0), 1.0);
    rt.set_keyboard_inset(212.0);
    step(rt);
    visible_controls(rt, &["usage-refresh", "usage-close"])?;
    screenshot(rt, &dir.join("short-agent-usage.png"))?;
    let close = rt.presented("usage-close").context("Short usage action")?.0;
    tap(rt, "usage-refresh")?;
    step(rt);
    ensure!(rt.presented("usage-close").is_some_and(|(r, _)| r == close),
        "Refresh moved the action above the keyboard");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.accessibility_json().to_string().contains("43% used") {
        ensure!(Instant::now() < deadline, "Refresh did not retrieve current provider usage");
        std::thread::sleep(Duration::from_millis(20));
        step(rt);
    }
    // Read the bottom meter while a failed refresh returns cached data.
    rt.key(Key::End.into());
    step(rt);
    let viewport = rt.presented("usage-content").context("Usage area")?.0;
    ensure!(rt.presented("usage-pace").is_none_or(|(r, _)| r[1] < viewport[1]), "End did not scroll Usage");
    tap(rt, "usage-refresh")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.accessibility_json().to_string().contains("Could not refresh Codex usage") {
        ensure!(Instant::now() < deadline, "Missing provider failure");
        std::thread::sleep(Duration::from_millis(20));
        step(rt);
    }
    screenshot(rt, &dir.join("short-usage-error.png"))?;
    let viewport = rt.presented("usage-content").context("Usage scroll area")?.0;
    let error = rt.presented("usage-message").context("Refresh error visible")?.0;
    ensure!(error[1] >= viewport[1] && error[1] + error[3] <= viewport[1] + viewport[3],
        "Refresh error outside visible content {error:?} in {viewport:?}");
    ensure!(rt.accessibility_json().to_string().contains("43% used"));
    tap(rt, "usage-refresh")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.accessibility_json().to_string().contains("44% used") {
        ensure!(Instant::now() < deadline, "Retry did not refresh meters");
        std::thread::sleep(Duration::from_millis(20));
        step(rt);
    }
    ensure!(rt.find("usage-message").is_none());
    println!("PASS Usage shows refresh failures above the keyboard and keeps the last reading until retry");
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((412.0, 800.0), 1.0);
    step(rt);
    tap(rt, "usage-close")?;
    visible_controls(rt, &["show-agent-usage"])?;
    ensure!(rt.find("usage-dialog").is_none());
    android_back(rt);
    rt.set_viewport((932.0, 650.0), 1.0);
    step(rt);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    visible_controls(rt, &["show-agent-usage", "toggle-inspector"])?;
    screenshot(rt, &dir.join("unfolded-details.png"))?;
    tap(rt, "show-agent-usage")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rt.accessibility_json().to_string().contains("63% used") {
        ensure!(Instant::now() < deadline, "Missing unfolded Usage");
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    screenshot(rt, &dir.join("unfolded-agent-usage.png"))?;
    tap(rt, "usage-close")?;
    visible_controls(rt, &["show-agent-usage"])?;
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    rt.key(palette_chord());
    step(rt);
    rt.ime(rune::Ime::Commit("agent usage".into()));
    step(rt);
    tap(rt, "palette-command/agent-usage")?;
    step(rt);
    visible_controls(rt, &["usage-close"])?;
    // A new HQ connection can have different provider accounts under the
    // same server ID. Do not accept a late reading from the previous one.
    let replacement = collie::hq::Worker::from_environment(|| {})?.context("Replacement HQ")?;
    rt.update(move |s, _| s.hq_worker = Some(replacement));
    step(rt);
    ensure!(rt.state.usage.is_none(), "Old account dialog survived an HQ replacement");
    println!("PASS Agent usage opens from folded and docked Details and the desktop command palette");
    Ok(())
}

fn prove_folded_terminal(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.update(|s, _| s.last_hq_read = Some(0));
    rt.set_viewport((412.0, 800.0), 1.0);
    screenshot(rt, &dir.join("folded-command.png"))?;
    visible_controls(rt, &["mobile-sessions", "workspace-title", "show-finder", "terminal-actions", "mobile-details"])?;
    let selected = rt.state.snapshot.selected.clone();
    let loaded = rt.state.attention_loaded;
    rt.update(|s, _| s.attention_loaded = true);
    rt.window_focus(true);
    step(rt);
    rt.window_focus(false);
    step(rt);
    rt.update(|s, _| {
        s.attention.questions.push(collie::hq::Question {
            id: "other-task".into(),
            target: collie::backend::Target {
                session: "session:demo".into(),
                block: "block:review".into(),
            },
            agent: None,
            body: "Ready for review?".into(),
            created: 0,
            kind: "question".into(),
            review: None,
            details: None,
        });
    });
    rt.window_focus(true);
    step(rt);
    tap(rt, "show-finder")?;
    tap(rt, "finder-inbox")?;
    visible_controls(rt, &["finder-result/block:review", "finder-input"])?;
    ensure!(rt.state.snapshot.selected == selected, "Filtering the inbox opened the task");
    rt.paste("Ready for review");
    step(rt);
    visible_controls(rt, &["finder-result/block:review"])?;
    screenshot(rt, &dir.join("folded-finder-inbox.png"))?;
    tap(rt, "finder-close")?;
    screenshot(rt, &dir.join("folded-all-requests.png"))?;
    visible_controls(rt, &["all-task-request-count", "terminal-task-title"])?;
    tap(rt, "mobile-details")?;
    for _ in 0..18 { step(rt); }
    screenshot(rt, &dir.join("folded-away.png"))?;
    visible_controls(rt, &["question-card/other-task", "question-origin/other-task", "attention-away-summary"])?;
    tap(rt, "attention-away-clear")?;
    ensure!(rt.find("attention-away").is_none() && rt.state.attention.questions.len() == 1,
        "Clearing a catch-up summary must preserve pending work");
    rt.update(|s, _| s.attention_loaded = loaded);
    ensure!(rt.state.snapshot.selected == selected, "Opening requests changed the active terminal");
    rt.update(|s, _| {
        let mut local = s.attention.questions[0].clone();
        local.id = "current-task".into();
        local.target = selected.clone().unwrap();
        local.body = "Keep the current layout?".into();
        s.attention.questions.push(local);
    });
    step(rt);
    tap(rt, "question-preview/current-task")?;
    visible_controls(rt, &["question-origin/other-task", "question-preview/other-task"])?;
    ensure!(rt.find("attention-key-hints").is_none(),
        "A tap to preview must not summon the keyboard shortcut strip");
    rt.key(Key::Down.into());
    step(rt);
    ensure!(focused(rt, "question-card/other-task") && rt.find("attention-key-hints").is_some(),
        "A keyboard user must be able to move from a touch preview and see shortcuts, focus {:?}, hints {:?}",
        rt.elements().iter().find(|node| node.focused).map(|node| (&node.key, node.focus_visible)),
        rt.find("attention-key-hints"));
    screenshot(rt, &dir.join("folded-request-keyboard.png"))?;
    rt.key(Key::Up.into());
    step(rt);
    ensure!(focused(rt, "question-card/current-task"));
    tap(rt, "question-preview/other-task")?;
    ensure!(rt.find("attention-key-hints").is_none() && focused(rt, "question-card/other-task"),
        "Touch should reclaim the shortcut space without discarding focus");
    visible_controls(rt, &["question-expand/current-task"])?;
    visible_controls(rt, &["question-go/other-task", "question-copy/other-task"])?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    screenshot(rt, &dir.join("folded-request-preview.png"))?;
    tap(rt, "question-copy/other-task")?;
    ensure!(
        clipboard.text().as_deref().map(String::as_str) == Some("Ready for review?")
            && rt.state.snapshot.selected == selected
            && rt.state.compact_drawer == Some(crate::ui::Drawer::Details)
            && rt.state.attention.questions.len() == 2,
        "Preview and Copy must leave both requests pending and keep the original terminal"
    );
    android_back(rt);
    ensure!(rt.state.compact_drawer.is_none() && focused(rt, "mobile-details"),
        "Back from a request should close Details and restore its launcher");
    rt.update(|s, _| {
        s.attention.questions.clear();
        crate::command_ui::navigation::clear_review_editor_feedback(s);
    });
    for _ in 0..18 { step(rt); }
    rt.touch(101, rune::TouchPhase::Started, 8.0, 160.0, 0.0);
    rt.touch(101, rune::TouchPhase::Moved, 94.0, 162.0, 0.02);
    step(rt);
    screenshot(rt, &dir.join("folded-drawer-peek.png"))?;
    let peek = rt.presented("compact-drawer").context("Partial drawer")?.0;
    ensure!(rt.state.compact_drawer.is_none() && (60.0..120.0).contains(&(peek[0] + peek[2])),
        "Drawer should track the finger before release: {peek:?}");
    rt.touch(101, rune::TouchPhase::Cancelled, 94.0, 162.0, 0.04);
    for _ in 0..18 { step(rt); }
    ensure!(rt.find("compact-drawer").is_none() && rt.state.drawer_drag.is_none(),
        "Cancelled edge drag must leave the terminal in place");
    let header = rt.presented("app-header").context("Folded toolbar")?.0;
    let terminal = rt.presented("terminal-viewport").context("Folded terminal")?.0;
    ensure!(
        terminal[1] <= header[1] + header[3] + 20.0,
        "Terminal should start just below its only toolbar: {terminal:?}"
    );
    ensure!(rt.find("show-today").is_none());
    rt.update(|s, _| {
        let target = s.snapshot.selected.clone().unwrap();
        s.snapshot.terminal_owned_elsewhere = true;
        s.snapshot.frame = Some(collie::terminal_screen::TerminalScreen::from_vt(
            &target, 45, 30, b"Shared Rex terminal",
        ).unwrap());
    });
    screenshot(rt, &dir.join("folded-command-shared-grid.png"))?;
    visible_controls(rt, &["resize-terminal-fit", "terminal-actions", "mobile-details"])?;
    let tree = rt.accessibility_json();
    ensure!(accessibility_node(&tree, "show-finder")
        .and_then(|node| node["name"].as_str())
        .is_some_and(|name| name.contains("Shared terminal size 45×30")),
        "The task switcher should expose the shared terminal dimensions");
    rt.update(|s, _| s.snapshot.terminal_owned_elsewhere = false);
    tap(rt, "mobile-sessions")?;
    visible_controls(rt, &["show-today", "show-review", "show-epic"])?;
    screenshot(rt, &dir.join("folded-command-sessions.png"))?;
    let (x, y) = rt.find("compact-drawer-header").context("Folded drawer header")?;
    rt.touch(104, rune::TouchPhase::Started, x, y, 0.2);
    rt.touch(104, rune::TouchPhase::Moved, x - 92.0, y, 0.28);
    step(rt);
    rt.touch(104, rune::TouchPhase::Ended, x - 92.0, y, 0.3);
    step(rt);
    ensure!(rt.state.compact_drawer.is_none() && focused(rt, "mobile-sessions")
        && rt.elements().iter().all(|e| e.key.as_deref() != Some("compact-drawer")),
        "Reduced motion should dismiss immediately and restore the Sessions launcher");
    for (key, page) in [
        ("show-today", "today"),
        ("show-review", "review"),
        ("show-epic", "epic"),
        ("workspace-command", "command"),
    ] {
        ensure!(rt.find("workspace-tabs").is_none(), "Workspace tabs should stay in the drawer");
        tap(rt, "mobile-sessions")?;
        let contextual = if rt.state.today.open {
            "mobile-today-sidebar"
        } else if rt.state.review.open {
            "review-queue"
        } else if rt.state.epic.open {
            "epic-index"
        } else {
            "block/block:demo"
        };
        visible_controls(rt, &["workspace-tabs", key, contextual])?;
        if rt.state.today.open {
            let tree = rt.accessibility_json();
            let selected = accessibility_node(&tree, "compact-today-triage")
                .context("Missing Triage drawer tab")?;
            ensure!(
                selected["role"] == "tab"
                    && selected["states"].as_array()
                        .is_some_and(|states| states.iter().any(|state| state == "selected")),
                "The drawer should expose Triage as the selected pane: {selected}"
            );
        }
        screenshot(rt, &dir.join(format!("folded-drawer-before-{page}.png")))?;
        tap(rt, key)?;
        ensure!(
            match page {
                "today" => rt.state.today.open,
                "review" => rt.state.review.open,
                "epic" => rt.state.epic.open,
                _ => !rt.state.today.open && !rt.state.review.open && !rt.state.epic.open,
            },
            "The Sessions drawer did not open {page}"
        );
        ensure!(rt.find("compact-drawer").is_none(), "Navigation should close the drawer");
        visible_controls(rt, &["mobile-sessions", "workspace-title"])?;
        ensure!(rt.find("epic-back").is_none(), "Workspace headers use the same navigation controls");
        screenshot(rt, &dir.join(format!("folded-navigation-{page}.png")))?;
        ensure!(!rt.elements().iter().any(|el| el.key.as_deref() == Some("compact-drawer") && el.opacity > 0.0),
            "Reduced Motion should remove the drawer without blending it over {page}");
        if page == "today" {
            tap(rt, "mobile-sessions")?;
            tap(rt, "compact-today-triage")?;
            ensure!(rt.find("today-triage-pane").is_some() && rt.find("compact-drawer").is_none(),
                "Triage should open from Today’s sidebar and close the drawer");
        }
    }
    tap(rt, "show-finder")?;
    ensure!(rt.find("finder-input").is_some(), "The title should open the task switcher");
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "terminal-actions")?;
    visible_controls(rt, &["new-terminal-from-actions"])?;
    android_back(rt);
    tap(rt, "compact-terminal-input")?;
    rt.set_keyboard_inset(440.0);
    step(rt);
    let field = "compact-terminal-input-viewport";
    let initial = rt.presented(field).context("Compact composer")?.0;
    let compact_actions = rt.presented("compact-composer-actions").context("Composer actions")?.0;
    let handle = rt.presented("expand-terminal-draft").context("Compact sheet handle")?.0;
    ensure!(initial[2] >= 200.0 && compact_actions[0] >= initial[0] + initial[2] - 0.5,
        "The folded composer should share one row with its actions: {initial:?}, {compact_actions:?}");
    ensure!(handle[1] + handle[3] <= initial[1] + 1.0 && handle[2] >= 380.0 && handle[3] <= 24.0,
        "The slim grab handle should span the top of the compact sheet: {handle:?}");
    let draft = "The terminal should stay visible while this message wraps over several lines.\n\nThe second paragraph should still be easy to review, including its exact punctuation.";
    rt.ime(rune::Ime::Commit(draft.into()));
    screenshot(rt, &dir.join("folded-command-multiline.png"))?;
    let compact_height = rt.presented(field).context("Compact sheet with a multiline draft")?.0[3];
    ensure!((compact_height - initial[3]).abs() < 0.5, "Long drafts should keep the compact sheet height");
    ensure!(active_composer_text(&rt.state) == draft && focused(rt, "compact-terminal-input"));
    rt.key(Key::Left.into());
    step(rt);
    let caret = active_composer_draft(&rt.state).context("Draft caret")?.focus;
    let terminal_before_sheet = rt.presented("terminal-viewport").context("Terminal before expanding")?.0;
    let (x, y) = rt.find("expand-terminal-draft").context("Handle")?;
    rt.touch(102, rune::TouchPhase::Started, x, y, 1.0);
    rt.touch(102, rune::TouchPhase::Moved, x, y - 74.0, 1.03);
    step(rt);
    screenshot(rt, &dir.join("folded-draft-drag.png"))?;
    let partial = rt.presented("expand-terminal-draft").context("Moving handle")?.0;
    ensure!((handle[1] - partial[1] - 74.0).abs() < 2.0, "Sheet did not follow the drag: {partial:?}");
    ensure!(rt.presented("terminal-viewport").context("Terminal during drag")?.0 == terminal_before_sheet);
    rt.touch(102, rune::TouchPhase::Cancelled, x, y - 74.0, 1.06);
    for _ in 0..18 { step(rt); }
    ensure!(rt.presented("expand-terminal-draft").context("Handle after cancellation")?.0 == handle);
    tap(rt, "expand-terminal-draft")?;
    for _ in 0..18 { step(rt); }
    screenshot(rt, &dir.join("folded-command-expanded.png"))?;
    let expanded = rt.presented(field).context("Expanded draft")?.0;
    let send = rt.presented("compact-terminal-send").context("Send target")?.0;
    let icon = rt.presented("draft-sheet-send-icon").context("Send arrow")?.0;
    ensure!((send[0] + send[2] / 2.0 - icon[0] - icon[2] / 2.0).abs() < 0.5
        && (send[1] + send[3] / 2.0 - icon[1] - icon[3] / 2.0).abs() < 0.5,
        "The Send arrow should be centered: {send:?}, {icon:?}");
    ensure!(expanded[2] >= 380.0 && expanded[3] >= 200.0
        && focused(rt, "compact-terminal-input") && rt.find("terminal-viewport").is_some(),
        "The same field should expand above its controls without replacing the terminal: {expanded:?}");
    let terminal_behind_sheet = rt.presented("terminal-viewport").context("Terminal behind sheet")?.0;
    ensure!((terminal_behind_sheet[3] - terminal_before_sheet[3]).abs() < 0.5,
        "The expanded sheet should overlay the terminal without resizing it");
    ensure!(active_composer_draft(&rt.state).is_some_and(|draft| draft.focus == caret));
    let text_before_enter = active_composer_text(&rt.state).len();
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(active_composer_text(&rt.state).len() == text_before_enter + 1, "Enter inserts a line break in the expanded draft");
    let edited = active_composer_text(&rt.state).to_owned();
    android_back(rt);
    ensure!(
        rt.find("collapse-terminal-draft").is_none()
            && focused(rt, "compact-terminal-input")
            && active_composer_text(&rt.state) == edited,
        "Back should collapse the editor and keep the same unsent draft (expanded: {}, focus: {}, text: {})",
        rt.find("collapse-terminal-draft").is_some(), focused(rt, "compact-terminal-input"),
        active_composer_text(&rt.state) == edited,
    );
    rt.set_viewport((320.0, 720.0), 1.0);
    rt.set_keyboard_inset(540.0);
    step(rt);
    visible_controls(rt, &["expand-terminal-draft", "compact-terminal-keys", "compact-terminal-send"])?;
    tap(rt, "expand-terminal-draft")?;
    for _ in 0..18 { step(rt); }
    rt.update(|s, _| {
        s.notice = "Could not save the terminal selection. The connection will retry.".into();
    });
    screenshot(rt, &dir.join("folded-command-expanded-short.png"))?;
    visible_controls(rt, &["collapse-terminal-draft", "compact-terminal-send"])?;
    let notice = rt.presented("collie-notice").context("Notice during draft editing")?.0;
    let handle = rt.presented("collapse-terminal-draft").context("Expanded draft handle")?.0;
    ensure!(notice[1] + notice[3] <= handle[1] + 0.5,
        "A notice must leave the handle clear: {notice:?}, {handle:?}");
    let y = notice[1] + notice[3] / 2.0;
    rt.touch(103, rune::TouchPhase::Started, notice[0] + 120.0, y, 2.0);
    rt.touch(103, rune::TouchPhase::Moved, notice[0] + 20.0, y, 2.12);
    rt.touch(103, rune::TouchPhase::Ended, notice[0] + 20.0, y, 2.17);
    for _ in 0..4 { step(rt); }
    let scrolled = rt.presented("collie-notice").context("Scrolled notice")?.0;
    ensure!(scrolled[0] < notice[0] - 12.0 && rt.find("finder-input").is_none(),
        "A long notice must scroll without opening Finder: {notice:?}, {scrolled:?}");
    rt.update(|s, _| s.notice.clear());
    let footer = rt.presented("compact-composer-actions").context("Draft actions")?.0;
    let set_draft = |rt: &mut Runtime<State>, last: &str| {
        let text = format!("First line\nSecond line\nThird line\nFourth line\n{last}");
        let expected = text.clone();
        rt.update(move |s, _| {
            let target = s.snapshot.selected.clone().unwrap();
            let draft = s.compact_drafts.entry(target).or_default();
            draft.replace_text(text);
            draft.set_caret(draft.text.len());
        });
        for _ in 0..4 { step(rt); }
        assert_eq!(active_composer_text(&rt.state), expected);
    };
    set_draft(rt, "Short line");
    let short = rt.presented(field).context("Editor with a short last line")?.0;
    ensure!(short[1] + short[3] > footer[1] + 11.0,
        "A short last line should share the action row: {short:?}, {footer:?}");
    let short_text = active_composer_text(&rt.state).to_owned();
    rt.ime(rune::Ime::Commit("WWWWWWWWWWWW".into()));
    for _ in 0..4 { step(rt); }
    ensure!(active_composer_text(&rt.state) == format!("{short_text}WWWWWWWWWWWW"),
        "IME should append to the existing draft: {:?}", active_composer_text(&rt.state));
    let wide = rt.presented(field).context("Editor with a wide last line")?.0;
    ensure!(wide[1] + wide[3] <= footer[1] + 1.0, "A wide last line should clear the actions: {wide:?}, {footer:?}");
    rt.key(Key::Enter.into());
    rt.ime(rune::Ime::Commit("Next line".into()));
    for _ in 0..4 { step(rt); }
    let again = rt.presented(field).context("Editor with the next short line")?.0;
    ensure!((short[3] - again[3]).abs() < 1.0, "Space should return for the next short line");
    ensure!(active_composer_text(&rt.state) == format!("{short_text}WWWWWWWWWWWW\nNext line"));
    rt.update(|s, _| {
        let target = s.snapshot.selected.as_ref().unwrap();
        s.compact_drafts.get_mut(target).unwrap().set_caret(0);
    });
    step(rt);
    let earlier = rt.presented(field).context("Editor with the caret in earlier text")?.0;
    ensure!(earlier[1] + earlier[3] <= footer[1] + 1.0, "Earlier text should stay clear of the controls");
    ensure!(footer[1] + footer[3] <= 180.5, "Send and Done should stay above the keyboard: {footer:?}");
    rt.update(|s, _| {
        let target = s.snapshot.selected.as_ref().unwrap();
        s.compact_drafts.get_mut(target).unwrap().replace_text(edited.clone());
    });
    step(rt);
    tap(rt, "collapse-terminal-draft")?;
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == edited,
        "The handle should keep the same draft and focus after editing");
    rt.set_viewport((412.0, 800.0), 1.0);
    rt.set_keyboard_inset(440.0);
    step(rt);
    tap(rt, "expand-terminal-draft")?;
    for _ in 0..18 { step(rt); }
    tap(rt, "compact-terminal-keys")?;
    for _ in 0..18 { step(rt); }
    visible_controls(rt, &["collapse-terminal-draft", "compact-special-key/escape", "compact-keys-scroll"])?;
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == edited,
        "Opening keys should keep the expanded draft and its focus");
    rt.update(|_, tx| {
        tx.scroll_to_x("compact-keys-scroll", 1800.0);
        tx.instant();
    });
    step(rt);
    tap(rt, "reorder-sheet-keys")?;
    tap(rt, "compact-special-key/z")?;
    tap(rt, "sheet-key-first")?;
    ensure!(rt.state.command.sheet_key_order().first().map(String::as_str) == Some("z"));
    for _ in 0..18 { step(rt); }
    screenshot(rt, &dir.join("folded-command-sheet-keys-reorder.png"))?;
    rt.set_viewport((1000.0, 800.0), 1.0);
    rt.set_keyboard_inset(240.0);
    step(rt);
    visible_controls(rt, &["sheet-key-first", "sheet-key-done", "collapse-terminal-draft"])?;
    ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == edited,
        "Unfolding while reordering must keep keys in edit mode");
    rt.set_viewport((412.0, 800.0), 1.0);
    let caret = active_composer_draft(&rt.state).context("Caret while reordering")?.focus;
    let mut previous: Option<(f32, f32)> = None;
    for inset in [340.0, 341.0, 480.0, 535.0, 590.0, 620.0, 560.0, 440.0] {
        rt.set_keyboard_inset(inset);
        step(rt);
        let sheet = rt.presented("compact-composer").context("Moving sheet")?.0;
        if let Some((old_inset, old_height)) = previous {
            ensure!((sheet[3] - old_height).abs() <= (inset - old_inset).abs() + 1.0,
                "Sheet height should follow keyboard travel: {old_height} -> {} at {inset}", sheet[3]);
        }
        previous = Some((inset, sheet[3]));
        if inset == 620.0 {
            screenshot(rt, &dir.join("folded-keys-short.png"))?;
        }
        let send = rt.presented("compact-terminal-send").context("Send while reordering")?.0;
        let editor = rt.presented(field).context("Draft while reordering")?.0;
        ensure!(send[1] + send[3] <= 800.5 - inset && send[3] >= 44.0 && editor[3] >= 44.0,
            "Keep Send and the editor above keyboard inset {inset}: {send:?}, {editor:?}");
        ensure!(focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == edited
            && active_composer_draft(&rt.state).is_some_and(|draft| draft.focus == caret),
            "Resizing while reordering should preserve draft, focus and caret");
    }
    let order = rt.state.command.sheet_key_order().to_owned();
    tap(rt, "sheet-key-reset")?;
    ensure!(rt.state.command.sheet_key_order().is_empty());
    visible_controls(rt, &["sheet-key-reset", "sheet-key-done"])?;
    ensure!(rt.elements().iter().any(|el| el.text.as_deref() == Some("Undo") && !el.exiting));
    screenshot(rt, &dir.join("folded-command-sheet-keys-undo.png"))?;
    rt.set_viewport((1000.0, 800.0), 1.0);
    rt.set_keyboard_inset(240.0);
    step(rt);
    visible_controls(rt, &["sheet-key-reset", "sheet-key-done", "collapse-terminal-draft"])?;
    tap(rt, "sheet-key-reset")?;
    ensure!(rt.state.command.sheet_key_order() == order, "Undo lost custom terminal keys");
    visible_controls(rt, &["sheet-key-first", "sheet-key-reset", "sheet-key-done"])?;
    rt.set_viewport((412.0, 800.0), 1.0);
    rt.set_keyboard_inset(440.0);
    step(rt);
    ensure!(focused(rt, "compact-terminal-input") && active_composer_draft(&rt.state)
        .is_some_and(|draft| draft.focus == caret), "Undo lost draft focus or caret");
    tap(rt, "sheet-key-done")?;
    visible_controls(rt, &["compact-special-key/z"])?;
    ensure!(active_composer_text(&rt.state) == edited, "Reordering must leave the draft intact");
    mobile::continuity(rt, dir)?;
    println!("PASS native Sheet Keys scroll, reorder, and keep the expanded draft");
    println!("PASS folded Command uses one bar, opens its switcher and drawers, and expands the draft over the terminal");
    Ok(())
}

fn prove_responsive_layout(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let last_hq_read = rt.state.last_hq_read;
    rt.update(|s, _| s.last_hq_read = Some(0));
    rt.set_viewport((256.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    capture(rt, &dir.join("command-256-keyboard.png"))?;
    visible_controls(
        rt,
        &[
            "mobile-sessions",
            "connection-details",
            "show-finder",
            "show-notifications",
            "mobile-details",
            "compact-terminal-input",
            "compact-terminal-keys",
            "compact-terminal-send",
        ],
    )?;
    for key in [
        "mobile-sessions",
        "connection-details",
        "show-finder",
        "show-notifications",
        "mobile-details",
    ] {
        let ([x, y, width, height], _) = rt.presented(key).with_context(|| key.to_owned())?;
        ensure!(
            x >= 0.0 && x + width <= 256.5 && y >= 0.0 && y + height <= 44.5
                && width >= 44.0 && height >= 44.0,
            "Command header control {key} should fit above the keyboard: [{x}, {y}, {width}, {height}]"
        );
    }
    let ([_, toolbar_y, _, toolbar_height], _) = rt
        .presented("terminal-context-toolbar")
        .context("Short Command terminal toolbar")?;
    for key in ["terminal-actions", "new-terminal"] {
        let ([x, y, width, height], _) = rt.presented(key).with_context(|| key.to_owned())?;
        ensure!(
            x >= 0.0 && x + width <= 256.5 && y >= toolbar_y - 0.5
                && y + height <= toolbar_y + toolbar_height + 0.5
                && width >= 44.0 && height >= 44.0,
            "Terminal toolbar control {key} should have its own touch target: [{x}, {y}, {width}, {height}]"
        );
    }
    let ([_, _, _, terminal_height], _) = rt
        .presented("terminal-viewport")
        .context("Terminal above the keyboard")?;
    ensure!(
        terminal_height >= crate::terminal::CELL_H,
        "Leave a complete terminal line above the keyboard"
    );
    rt.update(|s, _| s.snapshot.terminal_owned_elsewhere = true);
    step(rt);
    ensure!(
        rt.find("take-control").is_none(),
        "A narrow toolbar should reserve space for routine terminal actions"
    );
    tap(rt, "terminal-actions")?;
    rt.update(|_, tx| tx.scroll_into_view_in("terminal-action-strip", "take-control"));
    step(rt);
    visible_controls(rt, &["take-control"])?;
    let ([x, y, width, height], _) = rt
        .presented("take-control")
        .context("Resize terminal from Terminal actions")?;
    ensure!(
        x >= 0.0 && x + width <= 256.5 && y + height <= 180.5
            && width >= 44.0 && height >= 44.0,
        "Resize terminal should fit inside the short Command pane"
    );
    android_back(rt);
    ensure!(rt.find("terminal-action-strip").is_none());
    rt.update(|s, _| s.snapshot.terminal_owned_elsewhere = false);
    step(rt);
    tap(rt, "mobile-details")?;
    visible_controls(rt, &["close-compact-drawer"])?;
    android_back(rt);
    ensure!(rt.state.compact_drawer.is_none());
    rt.set_keyboard_inset(0.0);
    laptop_scale(rt, true);
    rt.set_viewport((256.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    capture(rt, &dir.join("command-256-keyboard-scale125.png"))?;
    ensure!((rt.zoom() - 1.25).abs() < 0.01);
    for key in ["mobile-sessions", "show-finder", "show-notifications", "mobile-details"] {
        let ([x, y, w, h], _) = rt.presented(key).with_context(|| key.to_owned())?;
        ensure!(
            (x + w) * rt.zoom() <= 256.5 && (y + h) * rt.zoom() <= 180.5 && w >= 44.0 && h >= 44.0,
            "Command header control {key} should fit at 125 percent: [{x}, {y}, {w}, {h}]"
        );
    }
    let ([_, y, _, height], _) =
        rt.presented("terminal-viewport").context("Command terminal at 125 percent")?;
    ensure!(
        height >= crate::terminal::CELL_H && (y + height) * rt.zoom() <= 180.5,
        "Interface scaling should keep one full terminal line above the keyboard: y={y}, height={height}"
    );
    ensure!(rt.find("connection-details").is_none());
    tap(rt, "mobile-details")?;
    visible_controls(rt, &["connection-details", "close-compact-drawer"])?;
    tap(rt, "connection-details")?;
    ensure!(rt.find("connection-dialog").is_some());
    android_back(rt);
    ensure!(
        rt.state.compact_drawer == Some(crate::ui::Drawer::Details)
            && rt.find("connection-dialog").is_none(),
        "Back should close connection details before closing the drawer"
    );
    android_back(rt);
    ensure!(rt.state.compact_drawer.is_none());
    rt.set_viewport((740.0, 800.0), 1.0);
    rt.set_keyboard_inset(620.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [300.0, 0.0, 20.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    capture(rt, &dir.join("command-hinge-keyboard-scale125.png"))?;
    let ([x, y, w, h], _) = rt.presented("command-workspace").context("Zoomed hinge layout")?;
    let zoom = rt.zoom();
    ensure!(
        x * zoom >= 319.5 && (x + w) * zoom <= 740.5 && (y + h) * zoom <= 180.5,
        "Interface scaling moved the keyboard or hinge boundary: [{x}, {y}, {w}, {h}]"
    );
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((256.0, 680.0), 1.0);
    let counts = rt.state.attention.today_counts.clone();
    rt.update(|s, _| {
        s.attention.today_counts = Some(collie::hq::TodayCounts {
            slice: 117,
            brief: 99,
            open: 1,
            fyi: 0,
            error: None,
        });
    });
    capture(rt, &dir.join("command-workspaces-scale125.png"))?;
    for key in ["workspace-command", "show-today", "show-review", "show-epic"] {
        let ([x, y, w, h], _) = rt.presented(key).with_context(|| key.to_owned())?;
        ensure!(
            (x + w) * rt.zoom() <= 256.5 && y >= 0.0 && w >= 44.0 && h >= 44.0,
            "Workspace tab {key} should fit on the folded home screen at 125 percent: [{x}, {y}, {w}, {h}]"
        );
    }
    ensure!(rt.elements().iter().any(|node| {
        node.key.as_deref() == Some("show-today")
            && node.label.as_deref() == Some("Today, 117 to triage")
    }), "Keep the Today count available when the short tab has no badge");
    rt.update(|s, _| s.attention.today_counts = counts.clone());
    laptop_scale(rt, false);
    let mut reduce = app_chord('-');
    reduce.mods.alt = true;
    for _ in 0..4 {
        rt.key(reduce.clone());
        step(rt);
    }
    rt.set_viewport((320.0, 680.0), 1.0);
    rt.set_safe_area([20.0, 4.0, 12.0, 10.0]);
    rt.set_keyboard_inset(500.0);
    capture(rt, &dir.join("command-cutout-keyboard-scale80.png"))?;
    let zoom = rt.zoom();
    ensure!((zoom - 0.8).abs() < 0.01);
    let ([x, y, _, _], _) = rt.presented("app-header").context("Header inside the cutout")?;
    let ([_, composer_y, _, composer_height], _) =
        rt.presented("compact-composer").context("Composer at 80 percent")?;
    ensure!(
        (x * zoom - 10.0).abs() <= 0.5 && (y * zoom - 20.0).abs() <= 0.5
            && ((composer_y + composer_height) * zoom - 180.0).abs() <= 2.5,
        "Cutout or keyboard moved at 80 percent: header [{x}, {y}], composer bottom {}",
        composer_y + composer_height
    );
    rt.set_keyboard_inset(0.0);
    rt.set_safe_area([0.0; 4]);
    laptop_scale(rt, false);
    // Keep the reset confirmation out of later scenes regardless of CPU speed.
    rt.update(|s, _| {
        s.last_hq_read = last_hq_read;
        crate::command_ui::navigation::clear_size_confirmation(s);
    });
    rt.set_viewport((320.0, 680.0), 1.0);
    let toast_id = "compact-alert";
    let alert = collie::hq::Notification {
        id: toast_id.into(),
        target: None,
        agent: None,
        agent_archived_at: None,
        pr: None,
        question: Some("compact-request".into()),
        day: None,
        title: "Question from the review agent".into(),
        body: "Can we keep the existing deployment path?".into(),
        level: "warning".into(),
        source: "agent".into(),
        at: 0,
        dismissed: None,
    };
    rt.update(|s, _| {
        s.attention.notifications.push(alert.clone());
        s.toast_ids.push(toast_id.into());
    });
    capture(rt, &dir.join("command-phone-alert.png"))?;
    let ([left, _, width, _], _) = rt
        .presented("notification-toasts")
        .context("Compact notification stack")?;
    ensure!(
        left >= 0.0 && left + width <= 320.0,
        "Compact notifications extend beyond the window: left {left}, width {width}"
    );
    visible_controls(
        rt,
        &[
            "hide-toasts",
            "toast-open/compact-alert",
            "toast-dismiss/compact-alert",
        ],
    )?;
    for key in ["hide-toasts", "toast-dismiss/compact-alert"] {
        let (bounds, _) = rt.presented(key).context("Compact alert control")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target, got {bounds:?}"
        );
    }
    rt.set_viewport((840.0, 680.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [410.0, 0.0, 20.0, 680.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(250.0);
    capture(rt, &dir.join("command-fold-alert-keyboard.png"))?;
    let ([x, y, width, height], _) = rt
        .presented("notification-toasts")
        .context("Folded notification stack")?;
    let ([_, composer_y, _, _], _) = rt
        .presented("compact-composer")
        .context("Composer above the folded keyboard")?;
    ensure!(
        x >= 0.0 && x + width <= 410.5 && y >= 0.0 && y + height <= composer_y + 0.5,
        "Notifications cross the hinge or cover the composer: stack [{x}, {y}, {width}, {height}], composer at {composer_y}"
    );
    visible_controls(rt, &["toast-open/compact-alert", "toast-dismiss/compact-alert"])?;
    rt.set_display_features([]);
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    rt.update(|s, _| {
        let template = s.attention.notifications[0].clone();
        for index in 1..=3 {
            let id = format!("landscape-alert/{index}");
            s.attention.notifications.push(collie::hq::Notification {
                id: id.clone(),
                ..template.clone()
            });
            s.toast_ids.push(id);
        }
    });
    step(rt);
    let ([_, y, _, height], _) = rt
        .presented("notification-toasts")
        .context("Landscape notification stack")?;
    let ([_, _, _, header_height], _) = rt.presented("app-header").context("Landscape header")?;
    let ([_, composer_y, _, _], _) = rt
        .presented("compact-composer")
        .context("Landscape composer")?;
    ensure!(
        y + 0.5 >= header_height && y + height <= composer_y + 0.5,
        "A long notification stack should fit between navigation and the landscape composer"
    );
    rt.update(|_, tx| tx.scroll_to_bottom("notification-toasts"));
    step(rt);
    visible_controls(rt, &["toast-dismiss/landscape-alert/3"])?;
    capture(rt, &dir.join("command-landscape-alert-stack.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.update(|s, _| {
        s.toast_ids.retain(|id| id != toast_id && !id.starts_with("landscape-alert/"));
        s.attention
            .notifications
            .retain(|event| event.id != toast_id && !event.id.starts_with("landscape-alert/"));
    });
    rt.set_viewport((1360.0, 800.0), 1.0);
    step(rt);
    if rt.state.command.sidebar_visible() {
        tap(rt, "toggle-sidebar")?;
    }
    rt.set_viewport((390.0, 800.0), 1.0);
    capture(rt, &dir.join("command-phone.png"))?;
    ensure!(rt.find("compact-composer").is_some());
    ensure!(rt.find("compact-drawer").is_none());
    tap(rt, "mobile-sessions")?;
    capture(rt, &dir.join("command-phone-sessions.png"))?;
    ensure!(rt.find("compact-drawer").is_some());
    let ([close_x, _, close_w, close_h], _) = rt
        .presented("close-compact-drawer")
        .context("Close Sessions control")?;
    let ([drawer_x, _, drawer_w, _], _) = rt
        .presented("compact-drawer")
        .context("Sessions drawer")?;
    ensure!(
        close_x >= drawer_x && close_x + close_w <= drawer_x + drawer_w + 0.5
            && close_w >= 44.0 && close_h >= 44.0,
        "Close Sessions should have a full touch target inside the drawer"
    );
    ensure!(
        accessibility_node(&rt.accessibility_json(), "close-compact-drawer")
            .is_some_and(|control| control["role"] == "button" && control["name"] == "Close Sessions")
    );
    let ([_, _, width, _], _) = rt.presented("command-sidebar").context("Sessions drawer")?;
    ensure!(
        width >= 300.0,
        "The sessions content was narrowed inside its drawer"
    );
    ensure!(!rt.state.command.sidebar_visible());
    let session_controls = [
        "space/session:demo",
        "block/block:review",
        "block/block:demo",
        "collapse-spaces",
        "sidebar-options",
    ];
    visible_controls(rt, &session_controls)?;
    visible_controls(rt, &["new-session"])?;
    let (create, _) = rt.presented("new-session").context("New space action")?;
    ensure!(create[2] >= 44.0 && create[3] >= 44.0, "New space needs a full touch target: {create:?}");
    for key in session_controls {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Sessions control {key}"))?;
        ensure!(
            bounds[3] < 44.0,
            "Sessions control {key} should use desktop density, got {bounds:?}"
        );
    }
    tap(rt, "sidebar-options")?;
    visible_controls(rt, &["sidebar-options-menu", "show-repos"])
        .context("Sessions should offer its options when the desktop sidebar is hidden")?;
    capture(rt, &dir.join("command-phone-sessions-options.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("sidebar-options-menu").is_none() && rt.find("compact-drawer").is_some());
    return_on(rt, "sidebar-options")?;
    visible_controls(rt, &["sidebar-options-menu"])?;
    rt.set_viewport((840.0, 720.0), 1.0);
    step(rt);
    ensure!(
        rt.find("sidebar-options-menu").is_none()
            && rt.find("compact-drawer").is_none()
            && focused(rt, "terminal"),
        "Unfolding from Sessions options should focus the terminal"
    );
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "mobile-sessions")?;
    ensure!(
        rt.find("sidebar-options-menu").is_none() && rt.find("compact-drawer").is_some(),
        "Reopening Sessions should leave its options closed"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("compact-drawer").is_none());
    rt.set_viewport((1360.0, 800.0), 1.0);
    step(rt);
    tap(rt, "toggle-sidebar")?;
    return_on(rt, "sidebar-options")?;
    visible_controls(rt, &["sidebar-options-menu"])?;
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    ensure!(
        rt.find("sidebar-options-menu").is_none() && focused(rt, "terminal"),
        "Refolding with the docked sidebar menu open should focus the terminal"
    );
    tap(rt, "mobile-sessions")?;
    ensure!(
        rt.find("sidebar-options-menu").is_none(),
        "The Sessions drawer should open without the former docked sidebar's menu"
    );
    return_on(rt, "close-compact-drawer")?;
    ensure!(rt.state.compact_drawer.is_none() && focused(rt, "mobile-sessions"));
    tap(rt, "mobile-sessions")?;
    let row = rt
        .elements()
        .into_iter()
        .filter(|node| node.visible[3] > 0.0)
        .filter_map(|node| node.key)
        .find(|key| key.starts_with("block/") || key.starts_with("space/"))
        .context("A visible Sessions row")?;
    rt.update(|_, tx| tx.focus_when_shown(&row, true));
    step(rt);
    ensure!(focused(rt, &row));
    crate::proof::android_back(rt);
    let sessions_back = rt.state.compact_drawer.is_none() && focused(rt, "mobile-sessions");
    if rt.state.compact_drawer.is_some() {
        tap(rt, "close-compact-drawer")?;
    }
    rt.update(|s, _| s.last_hq_read = Some(0));
    step(rt);
    tap(rt, "mobile-details")?;
    capture(rt, &dir.join("command-phone-details.png"))?;
    let (_, opacity) = rt.presented("compact-drawer-header").context("Details header")?;
    ensure!(opacity >= 0.99, "Reduced motion faded the Details drawer to {opacity}");
    let ([_, _, width, _], _) = rt.presented("agent-inspector").context("Details drawer")?;
    ensure!(
        width >= 300.0,
        "The details content was narrowed inside its drawer"
    );
    let ([close_x, _, close_w, close_h], _) = rt
        .presented("close-compact-drawer")
        .context("Close Details control")?;
    let ([drawer_x, _, drawer_w, _], _) = rt.presented("compact-drawer").context("Details drawer")?;
    ensure!(
        close_x >= drawer_x && close_x + close_w <= drawer_x + drawer_w + 0.5
            && close_w >= 44.0 && close_h >= 44.0,
        "Close Details should share the Sessions header layout"
    );
    ensure!(
        accessibility_node(&rt.accessibility_json(), "close-compact-drawer")
            .is_some_and(|control| control["role"] == "button" && control["name"] == "Close Details")
    );
    ensure!(
        !rt.state.command.inspector(),
        "The Details drawer should open independently of the desktop inspector"
    );
    tap(rt, "inspector-panel-picker")?;
    visible_controls(
        rt,
        &[
            "inspector-option/inspector-pulls",
            "inspector-option/inspector-archive",
            "inspector-option/inspector-git",
        ],
    )
    .context("The Details drawer should offer Git, pull requests, and Archive")?;
    for key in [
        "inspector-panel-picker",
        "attention-all",
        "attention-current",
        "inspector-option/inspector-git",
        "inspector-option/inspector-pulls",
        "inspector-option/inspector-archive",
        "workspace-command",
        "show-today",
        "show-review",
        "show-epic",
    ] {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Phone touch target {key}"))?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "Phone control {key} should have a full touch target, got {bounds:?}"
        );
    }
    capture(rt, &dir.join("command-phone-details-panels.png"))?;
    let (x, y) = rt.find("inspector-option/inspector-git").context("Git picker entry")?;
    rt.touch(47, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(47, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    ensure!(rt.find("inspector-git").is_some());
    tap(rt, "inspector-panel-picker")?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("inspector-panel-options").is_none() && rt.find("compact-drawer").is_some(),
        "Escape should close the picker before closing Details"
    );
    rt.update(|_, tx| tx.focus_when_shown("inspector-panel-picker", true));
    step(rt);
    crate::proof::android_back(rt);
    let details_back = rt.state.compact_drawer.is_none() && focused(rt, "mobile-details");
    if rt.state.compact_drawer.is_some() {
        tap(rt, "close-compact-drawer")?;
    }
    tap(rt, "mobile-details")?;
    let terminal = rt.state.snapshot.selected.clone();
    return_on(rt, "inspector-panel-picker")?;
    ensure!(focused(rt, "inspector-option/inspector-git"));
    rt.set_viewport((840.0, 720.0), 1.0);
    step(rt);
    ensure!(
        rt.find("inspector-panel-options").is_none()
            && rt.find("compact-drawer").is_none()
            && focused(rt, "terminal")
            && rt.state.snapshot.selected == terminal,
        "Unfolding from the Details picker should return focus to the same terminal"
    );
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "mobile-details")?;
    ensure!(
        rt.find("inspector-panel-options").is_none() && rt.find("inspector-git").is_some(),
        "Reopening Details should show the selected panel without reopening its picker"
    );
    rt.set_viewport((320.0, 800.0), 1.0);
    capture(rt, &dir.join("command-narrow-details.png"))?;
    visible_controls(rt, &["close-compact-drawer", "inspector-panel-picker"])?;
    let (x, y) = rt.find("close-compact-drawer").context("Close Details on a narrow phone")?;
    rt.touch(48, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(48, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    ensure!(rt.state.compact_drawer.is_none());
    rt.set_viewport((390.0, 800.0), 1.0);
    rt.update(|s, _| s.last_hq_read = None);
    step(rt);
    ensure!(rt.find("compact-drawer").is_none());
    rt.touch(1, rune::TouchPhase::Started, 8.0, 220.0, 0.0);
    rt.touch(1, rune::TouchPhase::Moved, 85.0, 222.0, 0.02);
    rt.touch(1, rune::TouchPhase::Ended, 85.0, 222.0, 0.04);
    step(rt);
    ensure!(
        rt.state.compact_drawer == Some(crate::ui::Drawer::Sessions),
        "Left swipe did not open Sessions"
    );
    tap(rt, "close-compact-drawer")?;
    rt.touch(2, rune::TouchPhase::Started, 382.0, 220.0, 0.06);
    rt.touch(2, rune::TouchPhase::Moved, 304.0, 222.0, 0.08);
    rt.touch(2, rune::TouchPhase::Ended, 304.0, 222.0, 0.10);
    step(rt);
    ensure!(
        rt.state.compact_drawer == Some(crate::ui::Drawer::Details),
        "Right swipe did not open Details"
    );
    rt.touch(3, rune::TouchPhase::Started, 8.0, 220.0, 0.12);
    rt.touch(3, rune::TouchPhase::Moved, 85.0, 222.0, 0.14);
    rt.touch(3, rune::TouchPhase::Ended, 85.0, 222.0, 0.16);
    step(rt);
    ensure!(
        rt.state.compact_drawer == Some(crate::ui::Drawer::Details),
        "A swipe across an open drawer should not replace it"
    );
    rt.update(|_, tx| tx.focus("close-compact-drawer", true));
    step(rt);
    ensure!(focused(rt, "close-compact-drawer"));
    rt.set_viewport((840.0, 720.0), 1.0);
    step(rt);
    capture(rt, &dir.join("command-unfolded-from-drawer.png"))?;
    ensure!(
        rt.state.compact_drawer.is_none() && focused(rt, "terminal"),
        "Unfolding with the drawer’s Close button focused should return focus to the terminal. Focus: {:?}",
        rt.elements()
            .iter()
            .find(|node| node.focused)
            .and_then(|node| node.key.as_deref())
    );
    ensure!(
        accessibility_node(&rt.accessibility_json(), "mobile-details").is_none(),
        "An unfolded Command layout retained its compact Details control in accessibility"
    );
    rt.set_viewport((390.0, 800.0), 1.0);
    capture(rt, &dir.join("command-refolded-from-drawer.png"))?;
    ensure!(
        focused(rt, "terminal")
            && accessibility_node(&rt.accessibility_json(), "mobile-details").is_some(),
        "Refolding should keep terminal focus and restore the compact Details control"
    );
    let original_font = rt.state.command.terminal_font_size();
    let original_grid = rt.state.terminal_size;
    let original_width = rt
        .elements()
        .iter()
        .find(|node| node.key.as_deref() == Some("terminal-grid"))
        .context("Command grid before pinch")?
        .rect[2];
    rt.touch(4, rune::TouchPhase::Started, 110.0, 240.0, 0.20);
    rt.touch(5, rune::TouchPhase::Started, 170.0, 240.0, 0.21);
    rt.touch(5, rune::TouchPhase::Moved, 225.0, 240.0, 0.23);
    step(rt);
    ensure!(
        rt.state.command.terminal_font_size() == original_font
            && rt.state.terminal_size == original_grid,
        "Pinching should keep the saved font and PTY dimensions steady until release"
    );
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("terminal-grid") && node.rect[2] > original_width
        }),
        "Terminal text should preview at the pinched size before release"
    );
    rt.touch(5, rune::TouchPhase::Ended, 225.0, 240.0, 0.26);
    rt.touch(4, rune::TouchPhase::Ended, 110.0, 240.0, 0.28);
    step(rt);
    ensure!(
        rt.state.command.terminal_font_size() > original_font && rt.state.compact_drawer.is_none(),
        "A two-finger spread on Command should enlarge terminal text without opening a drawer"
    );
    let font_message = format!("Terminal text {} pt", rt.state.command.terminal_font_size());
    let font_confirmation = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.text.as_deref() == Some(font_message.as_str()) && node.visible[3] > 0.0)
    };
    ensure!(font_confirmation(rt).is_some(), "A pinch should confirm the new text size");
    screenshot(rt, &dir.join("command-phone-pinched-text.png"))?;
    rt.update(|s, _| s.today.open = true);
    step(rt);
    ensure!(rt.find("today-rail").is_some(), "Today should open on its reading pane");
    ensure!(
        font_confirmation(rt).is_none(),
        "Command's terminal text-size confirmation should disappear when Today hides that terminal"
    );
    screenshot(rt, &dir.join("today-phone-after-terminal-pinch.png"))?;
    rt.update(|s, _| s.today.open = false);
    step(rt);
    let confirmation = font_confirmation(rt).context("Text-size confirmation in Command")?;
    let ([left, top, width, height], _) = rt.presented("terminal").context("Command terminal")?;
    let [x, y, w, h] = confirmation.rect;
    ensure!(
        x >= left && y >= top && x + w <= left + width && y + h <= top + height,
        "The text-size confirmation should stay within the terminal"
    );
    rt.update(|s, _| {
        crate::command_ui::CommandView::save_terminal_font_size(s, original_font);
        crate::command_ui::navigation::clear_size_confirmation(s);
    });
    let docked_panels = (
        rt.state.command.sidebar_visible(),
        rt.state.command.inspector(),
    );
    rt.update(|_, tx| tx.focus("terminal", true));
    step(rt);
    for drawer in [
        Some(crate::ui::Drawer::Details),
        Some(crate::ui::Drawer::Sessions),
        None,
    ] {
        rt.key(app_chord('\\'));
        step(rt);
        ensure!(
            rt.state.compact_drawer == drawer,
            "Pane shortcut did not cycle the phone drawers"
        );
    }
    ensure!(
        docked_panels
            == (
                rt.state.command.sidebar_visible(),
                rt.state.command.inspector()
            )
    );

    rt.set_viewport((680.0, 360.0), 1.0);
    capture(rt, &dir.join("command-landscape.png"))?;
    ensure!(rt.find("mobile-sessions").is_some());
    tap(rt, "mobile-sessions")?;
    let ([_, y, _, height], _) = rt.presented("compact-drawer").context("Landscape drawer")?;
    ensure!(
        y + height <= 360.5,
        "Landscape drawer extends past the window"
    );
    tap(rt, "close-compact-drawer")?;

    rt.update(|s, _| s.last_hq_read = Some(0));
    step(rt);
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Landscape draft".into()));
    rt.set_keyboard_inset(180.0);
    step(rt);
    tap(rt, "compact-terminal-keys")?;
    capture(rt, &dir.join("command-landscape-terminal-keys.png"))?;
    visible_controls(rt, &[
        "mobile-sessions",
        "show-today",
        "show-review",
        "show-epic",
        "mobile-details",
        "compact-terminal-input-viewport",
        "compact-terminal-send",
        "compact-special-key/c",
    ])?;
    let ([_, _, _, terminal_height], _) =
        rt.presented("terminal-viewport").context("Landscape terminal with the keyboard open")?;
    ensure!(
        terminal_height >= 2.0 * crate::terminal::CELL_H,
        "Landscape terminal has only {terminal_height} points for output above the keyboard and Keys panel"
    );
    let ([_, _, composer_width, _], _) = rt
        .presented("compact-terminal-input-viewport")
        .context("Landscape Command composer with Keys open")?;
    ensure!(
        composer_width >= 150.0,
        "The Command composer has only {composer_width} points for the draft with Keys open"
    );
    tap(rt, "compact-terminal-control-keys")?;
    let ([x, y, width, height], _) = rt
        .presented("compact-keys-scroll")
        .context("Landscape shortcut strip")?;
    let (start, y) = (x + width - 20.0, y + height / 2.0);
    rt.touch(27, rune::TouchPhase::Started, start, y, 1.0);
    rt.touch(27, rune::TouchPhase::Moved, start - 50.0, y, 1.1);
    rt.touch(27, rune::TouchPhase::Moved, start - 215.0, y, 1.2);
    rt.touch(27, rune::TouchPhase::Ended, start - 215.0, y, 1.3);
    step(rt);
    visible_controls(rt, &["compact-special-key/z", "compact-terminal-input-viewport"])?;
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == "Landscape draft",
        "Scrolling terminal keys in landscape should preserve composer focus and the draft"
    );
    screenshot(rt, &dir.join("command-landscape-terminal-ctrl.png"))?;
    rt.set_viewport((840.0, 360.0), 1.0);
    capture(rt, &dir.join("command-unfolded-landscape-keyboard.png"))?;
    visible_controls(rt, &[
        "mobile-sessions",
        "mobile-details",
        "compact-terminal-input-viewport",
        "compact-terminal-send",
    ])?;
    let ([_, _, _, height], _) = rt.presented("terminal-viewport")
        .context("Unfolded terminal above the landscape keyboard")?;
    ensure!(
        height >= 2.0 * crate::terminal::CELL_H && focused(rt, "compact-terminal-input")
            && active_composer_text(&rt.state) == "Landscape draft",
        "Unfolding in landscape should leave terminal output visible and preserve the draft and focus"
    );
    tap(rt, "compact-terminal-keys")?;
    rt.set_keyboard_inset(0.0);
    capture(rt, &dir.join("command-unfolded-landscape-restored.png"))?;
    ensure!(
        rt.find("command-workspace").is_some() && rt.find("mobile-sessions").is_none(),
        "Dismissing the keyboard should restore the docked workspace when unfolded"
    );
    rt.set_keyboard_inset(180.0);
    step(rt);
    ensure!(
        active_composer_text(&rt.state) == "Landscape draft",
        "Bringing the keyboard back should restore the draft in the compact composer"
    );
    rt.set_keyboard_inset(0.0);
    rt.update(|s, _| {
        s.compact_drafts.clear();
        s.last_hq_read = None;
    });
    step(rt);

    rt.set_viewport((840.0, 360.0), 1.0);
    capture(rt, &dir.join("command-landscape-wide.png"))?;
    ensure!(rt.find("command-workspace").is_some() && rt.find("mobile-sessions").is_none());
    rt.set_viewport((840.0, 720.0), 1.0);
    capture(rt, &dir.join("command-unfolded.png"))?;
    ensure!(rt.find("mobile-sessions").is_none());
    ensure!(rt.find("command-workspace").is_some());
    rt.set_touch_controls(true);
    rt.update(|s, _| s.last_hq_read = Some(0));
    capture(rt, &dir.join("command-unfolded-touch.png"))?;
    // An idle shell must not consume a row above an agent on the inner display.
    let original = rt.state.snapshot.clone();
    rt.update(|s, _| {
        Arc::make_mut(&mut s.snapshot.sessions)[0].blocks.push(collie::backend::Block {
            block_id: "block:idle-shell".into(),
            creator_name: "com.superlogical.terminal".into(),
            label: "shell".into(),
            ..Default::default()
        });
    });
    capture(rt, &dir.join("command-unfolded-agent-with-shell.png"))?;
    let strip = "terminal-tab-scroll/all-shells";
    ensure!(rt.find(strip).is_none(), "Idle shells consumed a row above the agent");
    visible_controls(rt, &["new-terminal", "terminal-actions"])?;
    rt.update(|s, _| {
        s.snapshot.selected.as_mut().unwrap().block = "block:idle-shell".into();
    });
    step(rt);
    visible_controls(rt, &[strip, "terminal-tab/block:idle-shell"])?;
    rt.update(|s, _| s.snapshot = original);
    step(rt);
    let actions = [
        "workspace-command",
        "show-today",
        "show-review",
        "show-epic",
        "connection-details",
        "show-finder",
        "show-shortcuts",
        "show-notifications",
        "toggle-sidebar",
        "toggle-inspector",
    ];
    visible_controls(rt, &actions)?;
    for key in actions {
        let (bounds, _) = rt.presented(key).context("Unfolded workspace header control")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target in the unfolded header: {bounds:?}"
        );
    }
    let session_controls = [
        "space/session:demo",
        "block/block:review",
        "block/block:demo",
        "collapse-spaces",
        "sidebar-options",
    ];
    visible_controls(rt, &session_controls)?;
    for key in session_controls {
        let (bounds, _) = rt.presented(key).context("Unfolded Command session control")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target in the docked Sessions list: {bounds:?}"
        );
    }
    let (x, y) = rt.find("sidebar-options").context("Docked sidebar options")?;
    rt.touch(51, rune::TouchPhase::Started, x, y, 1.31);
    rt.touch(51, rune::TouchPhase::Ended, x, y, 1.36);
    step(rt);
    visible_controls(rt, &["show-repos", "group-agents"])?;
    for key in ["show-repos", "group-agents"] {
        let (bounds, _) = rt.presented(key).context("Unfolded sidebar options menu item")?;
        ensure!(bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    crate::proof::android_back(rt);
    ensure!(rt.find("sidebar-options-menu").is_none());
    let (x, y) = rt.find("toggle-inspector").context("Unfolded Details toggle")?;
    rt.touch(53, rune::TouchPhase::Started, x, y, 1.37);
    rt.touch(53, rune::TouchPhase::Ended, x, y, 1.42);
    step(rt);
    let picker = "inspector-panel-picker";
    visible_controls(rt, &[picker])?;
    let (bounds, _) = rt.presented(picker).context("Docked Details panel picker")?;
    ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "Details picker needs a full touch target: {bounds:?}");
    let (x, y) = rt.find(picker).context("Docked Details picker")?;
    rt.touch(54, rune::TouchPhase::Started, x, y, 1.43);
    rt.touch(54, rune::TouchPhase::Ended, x, y, 1.48);
    step(rt);
    visible_controls(rt, &["inspector-option/inspector-git"])?;
    let (bounds, _) = rt.presented("inspector-option/inspector-git").context("Docked Details Git option")?;
    ensure!(bounds[3] >= 44.0, "Git needs a full touch target in unfolded Details: {bounds:?}");
    crate::proof::android_back(rt);
    ensure!(rt.find("inspector-panel-options").is_none());
    capture(rt, &dir.join("command-unfolded-details-touch.png"))?;
    tap(rt, "toggle-inspector")?;
    rt.set_touch_controls(true);
    step(rt);
    let (bounds, _) = rt.presented("terminal-actions").context("Unfolded terminal actions")?;
    ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
        "Terminal actions needs a full touch target when the phone unfolds: {bounds:?}");
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    step(rt);
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Keep a terminal draft".into()));
    step(rt);
    tap(rt, "terminal-actions")?;
    let ([x, y, width, height], _) = rt.presented("terminal-action-strip").context("Short terminal actions")?;
    ensure!(x >= 0.0 && y >= 0.0 && x + width <= 680.5 && y + height <= 180.5,
        "Terminal actions cross the keyboard: [{x}, {y}, {width}, {height}]");
    rt.key(Key::End.into());
    capture(rt, &dir.join("terminal-actions-short-keyboard.png"))?;
    visible_controls(rt, &["close-terminal"])?;
    let (item, _) = rt.presented("close-terminal").context("Terminal menu item")?;
    ensure!(item[3] >= 44.0 && focused(rt, "close-terminal"),
        "The end of Terminal actions should be reachable above the keyboard: {item:?}");
    crate::proof::android_back(rt);
    ensure!(rt.find("terminal-action-strip").is_none()
        && active_composer_text(&rt.state) == "Keep a terminal draft",
        "Back should dismiss Terminal actions and preserve the composer draft");
    rt.update(|s, _| s.compact_drafts.clear());
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((840.0, 720.0), 1.0);
    rt.set_touch_controls(false);
    rt.update(|s, _| s.last_hq_read = None);
    step(rt);
    let (bounds, _) = rt.presented("space/session:demo").context("Desktop session row")?;
    ensure!(bounds[3] < 44.0, "Mouse mode should keep the denser session list");
    rt.set_display_features([rune::DisplayFeature::hinge(
        [410.0, 0.0, 20.0, 720.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    capture(rt, &dir.join("command-hinge.png"))?;
    let ([x, _, width, _], _) = rt.presented("command-workspace").context("Hinge layout")?;
    ensure!(x + width <= 410.5, "Compact workspace crosses the hinge");
    rt.set_viewport((740.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [300.0, 0.0, 20.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    step(rt);
    let within_active_pane = |rt: &Runtime<State>, key, bottom: f32| -> Result<()> {
        let ([x, y, width, height], _) = rt.presented(key).with_context(|| format!("Missing {key}"))?;
        ensure!(
            x >= 320.0 && y >= 0.0 && x + width <= 740.5 && y + height <= bottom + 0.5,
            "{key} crosses the hinge or keyboard: [{x}, {y}, {width}, {height}]"
        );
        Ok(())
    };
    tap(rt, "show-finder")?;
    within_active_pane(rt, "terminal-finder", 180.0)?;
    ensure!(focused(rt, "finder-input"));
    rt.ime(rune::Ime::Commit("Claude".into()));
    step(rt);
    let choice = search_highlight(rt, "finder-input", "finder-results")?.context("Matching task")?;
    let finder_controls = ["finder-input", choice.as_str(), "finder-commands", "finder-close"];
    visible_controls(rt, &finder_controls)?;
    for key in finder_controls {
        let (bounds, _) = rt.presented(key).context("Folded Finder control")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target above the keyboard: {bounds:?}");
    }
    capture(rt, &dir.join("finder-fold-keyboard.png"))?;
    tap(rt, "finder-commands")?;
    within_active_pane(rt, "command-palette", 180.0)?;
    ensure!(focused(rt, "palette-query"));
    rt.ime(rune::Ime::Commit("search archived".into()));
    step(rt);
    let palette_controls = ["palette-query", "palette-command/find", "palette-close"];
    visible_controls(rt, &palette_controls)?;
    for key in palette_controls {
        let (bounds, _) = rt.presented(key).context("Folded palette control")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target above the keyboard: {bounds:?}");
    }
    capture(rt, &dir.join("palette-fold-keyboard.png"))?;
    tap(rt, "palette-tasks")?;
    ensure!(focused(rt, "finder-input"));
    ensure!(accessibility_node(&rt.accessibility_json(), "finder-input").unwrap()["value"] == "Claude");
    tap(rt, "finder-commands")?;
    ensure!(focused(rt, "palette-query"));
    ensure!(accessibility_node(&rt.accessibility_json(), "palette-query").unwrap()["value"] == "search archived");
    rt.key(Key::Enter.into());
    for _ in 0..3 {
        step(rt);
    }
    ensure!(focused(rt, "finder-input"), "Return should reopen Finder");
    tap(rt, "finder-commands")?;
    let (x, y) = rt.find("palette-close").context("Close palette touch target")?;
    rt.touch(52, rune::TouchPhase::Started, x, y, 1.37);
    rt.touch(52, rune::TouchPhase::Ended, x, y, 1.42);
    step(rt);
    ensure!(rt.find("command-palette").is_none() && rt.find("terminal-finder").is_none(),
        "Closing the palette from Finder should return to the workspace");
    rt.set_keyboard_inset(500.0);
    rt.key(app_chord('/'));
    step(rt);
    within_active_pane(rt, "shortcuts-dialog", 300.0)?;
    ensure!(focused(rt, "shortcut-filter"));
    capture(rt, &dir.join("shortcuts-search-touch.png"))?;
    tap(rt, "shortcut-settings")?;
    within_active_pane(rt, "shortcuts-dialog", 300.0)?;
    ensure!(rt.find("shortcut-filter").is_none());
    visible_controls(rt, &["shortcut-theme", "close-shortcuts", "shortcut-settings"])?;
    capture(rt, &dir.join("shortcuts-fold-keyboard.png"))?;
    let saved_theme = rt.state.command.interface_theme();
    return_on(rt, "shortcut-theme")?;
    within_active_pane(rt, "shortcut-theme-menu", 300.0)?;
    let (bounds, _) = rt.presented("shortcut-theme/moon").context("Current theme choice")?;
    ensure!(bounds[3] >= 44.0, "Theme choices need full touch targets, got {bounds:?}");
    rt.update(|_, tx| tx.scroll_to_bottom("shortcut-theme-menu"));
    step(rt);
    visible_controls(rt, &["shortcut-theme/porcelain"])?;
    capture(rt, &dir.join("shortcuts-fold-theme-menu.png"))?;
    tap(rt, "shortcut-theme/porcelain")?;
    ensure!(
        rt.state.command.interface_theme() == crate::theme::Theme::Porcelain
            && rt.find("shortcut-theme-menu").is_none()
            && focused(rt, "shortcut-theme"),
        "Selecting a theme in a short window should return focus to its control"
    );
    return_on(rt, "shortcut-theme")?;
    let saved_theme_key = format!("shortcut-theme/{}", saved_theme.key());
    rt.update(|_, tx| tx.scroll_into_view_in("shortcut-theme-menu", &saved_theme_key));
    step(rt);
    tap(rt, &saved_theme_key)?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "show-finder")?;
    tap(rt, "finder-commands")?;
    rt.ime(rune::Ime::Commit("interface settings".into()));
    step(rt);
    tap(rt, "palette-command/interface-settings")?;
    for _ in 0..3 {
        step(rt);
    }
    within_active_pane(rt, "shortcuts-dialog", 300.0)?;
    visible_controls(rt, &["shortcut-theme", "ui-scale-up"])?;
    ensure!(focused(rt, "shortcut-settings"), "The settings command should focus its controls");
    let size_settings = ["ui-scale-down", "ui-scale-reset", "ui-scale-up"];
    visible_controls(rt, &size_settings)?;
    for key in size_settings {
        let (bounds, _) = rt.presented(key).context("Interface size control")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target, got {bounds:?}"
        );
    }
    let scale = crate::command_ui::ui_scale::factor(&rt.state);
    tap(rt, "ui-scale-up")?;
    ensure!(crate::command_ui::ui_scale::factor(&rt.state) > scale);
    tap(rt, "ui-scale-down")?;
    ensure!(crate::command_ui::ui_scale::factor(&rt.state) == scale);
    rt.update(|s, _| crate::command_ui::navigation::clear_size_confirmation(s));
    capture(rt, &dir.join("settings-from-touch-palette.png"))?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    visible_controls(rt, &["data-saver"])?;
    tap(rt, "data-saver")?;
    ensure!(rt.state.command.data_saver(), "Data saver did not switch on");
    ensure!(!rt.state.command.saver_metered_only(), "Existing saver should apply everywhere");
    tap(rt, "saver-metered")?;
    ensure!(rt.state.command.saver_metered_only());
    ensure!(rt.find("data-refresh").is_none(), "Unsupported counters must stay hidden");
    rt.update(|s, _| crate::command_ui::traffic::fixture(s, 128_600_000, 120));
    step(rt);
    visible_controls(rt, &["data-measure", "data-refresh"])?;
    tap(rt, "data-measure")?;
    tap(rt, "close-shortcuts")?;
    rt.update(|s, _| crate::command_ui::traffic::fixture(s, 129_000_000, 330));
    rt.key(app_chord('/'));
    step(rt);
    tap(rt, "shortcut-settings")?;
    tap(rt, "data-refresh")?;
    ensure!(rt.elements().iter().any(|node| node.key.as_deref() == Some("data-change")
        && node.text.as_deref() == Some("400.0 KB in 3m 30s")), "Traffic mark did not survive dismissal");
    ensure!(rt.state.command.saver_metered_only(), "Metered preference lost on dismissal");
    for value in ["SSH · this measurement", "200.0 KB", "100.0 KB", "0 B"] {
        ensure!(rt.elements().iter().any(|node| node.text.as_deref() == Some(value)),
            "Missing SSH measurement {value}");
    }
    capture(rt, &dir.join("settings-data-saver.png"))?;
    tap(rt, "data-measure")?;
    ensure!(!rt.elements().iter().any(|node| node.text.as_deref() == Some("400.0 KB in 3m 30s")));
    tap(rt, "data-saver")?;
    ensure!(!rt.state.command.data_saver(), "Data saver did not switch off");
    rt.set_keyboard_inset(620.0);
    step(rt);
    within_active_pane(rt, "shortcuts-dialog", 180.0)?;
    visible_controls(rt, &["close-shortcuts", "shortcut-theme", "ui-scale-up"])?;
    rt.update(|_, tx| tx.scroll_into_view_in("shortcut-settings-controls", "panel-key-hints"));
    step(rt);
    visible_controls(rt, &["panel-key-hints"])?;
    capture(rt, &dir.join("settings-above-short-keyboard.png"))?;
    tap(rt, "close-shortcuts")?;
    rt.set_keyboard_inset(500.0);
    step(rt);
    tap(rt, "show-finder")?;
    tap(rt, "finder-commands")?;
    rt.ime(rune::Ime::Commit("data saver".into()));
    step(rt);
    tap(rt, "palette-command/data-usage")?;
    for _ in 0..3 {
        step(rt);
    }
    visible_controls(rt, &["data-saver", "close-shortcuts"])?;
    ensure!(focused(rt, "data-saver"), "Data usage must open at its switch");
    tap(rt, "close-shortcuts")?;
    rt.update(|s, _| {
        s.last_hq_read = Some(0);
        s.attention.notifications.push(alert);
    });
    step(rt);
    let (bounds, _) = rt.presented("show-notifications").context("Notification launcher")?;
    ensure!(
        bounds[2] >= 44.0 && bounds[3] >= 44.0,
        "Notification launcher needs a full touch target, got {bounds:?}"
    );
    tap(rt, "show-notifications")?;
    within_active_pane(rt, "notification-dialog", 300.0)?;
    visible_controls(rt, &["close-notifications"])?;
    capture(rt, &dir.join("notifications-fold-keyboard.png"))?;
    rt.update(|s, _| s.blocked_alert_channel = Some("Completions off"));
    step(rt);
    visible_controls(rt, &["phone-channel-settings", "close-notifications"])?;
    capture(rt, &dir.join("notifications-channel.png"))?;
    rt.update(|s, _| s.blocked_alert_channel = None);
    step(rt);
    ensure!(rt.find("phone-channel-settings").is_none());
    rt.set_keyboard_inset(620.0);
    step(rt);
    within_active_pane(rt, "notification-dialog", 180.0)?;
    visible_controls(rt, &["close-notifications"])?;
    rt.update(|_, tx| tx.scroll_to_bottom("notification-list"));
    step(rt);
    let dismiss = "notification-dismiss/compact-alert";
    visible_controls(rt, &["notification-row/compact-alert", dismiss])?;
    let (bounds, _) = rt.presented(dismiss).context("Notification dismiss action")?;
    ensure!(bounds[3] >= 44.0, "Dismiss needs a full touch height, got {bounds:?}");
    capture(rt, &dir.join("notifications-above-short-keyboard.png"))?;
    tap(rt, "close-notifications")?;
    rt.set_keyboard_inset(500.0);
    step(rt);
    rt.update(|s, _| {
        s.last_hq_read = None;
        s.attention.notifications.retain(|event| event.id != toast_id);
    });
    open_diagnostics(rt)?;
    within_active_pane(rt, "connection-dialog", 300.0)?;
    visible_controls(rt, &["connection-copy", "connection-close"])?;
    capture(rt, &dir.join("connection-fold-keyboard.png"))?;
    rt.set_keyboard_inset(620.0);
    step(rt);
    within_active_pane(rt, "connection-dialog", 180.0)?;
    let connection_controls = ["connection-copy", "connection-close"];
    visible_controls(rt, &connection_controls)?;
    for key in connection_controls {
        let (bounds, _) = rt.presented(key).context("Connection dialog control")?;
        ensure!(bounds[3] >= 44.0, "{key} needs a full touch height, got {bounds:?}");
    }
    tap(rt, "connection-copy")?;
    let tree = rt.accessibility_json();
    let copy = accessibility_node(&tree, "connection-copy").context("Copy details control")?;
    ensure!(copy["name"] == "Connection details copied");
    capture(rt, &dir.join("connection-above-short-keyboard.png"))?;
    tap(rt, "connection-close")?;
    rt.set_keyboard_inset(500.0);
    rt.update(|s, tx| s.begin_launch(tx));
    step(rt);
    within_active_pane(rt, "launch-dialog", 300.0)?;
    ensure!(focused(rt, "launch-name"), "Opening a task should focus its optional name");
    rt.ime(rune::Ime::Commit("Resume rendering work".into()));
    step(rt);
    rt.update(|_, tx| tx.scroll_into_view_in("launch-fields", "choose-codex"));
    step(rt);
    let launch_choices = ["choose-claude", "choose-codex", "choose-shell"];
    visible_controls(rt, &launch_choices)?;
    for key in launch_choices {
        let (bounds, _) = rt.presented(key).context("Compact launch choice")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} should be easy to select above the keyboard: {bounds:?}");
    }
    rt.set_keyboard_inset(620.0);
    capture(rt, &dir.join("launch-above-short-keyboard.png"))?;
    within_active_pane(rt, "launch-dialog", 180.0)?;
    visible_controls(rt, &["launch-cancel", "launch-start", "launch-name"])?;
    ensure!(focused(rt, "launch-name") && rt.state.launch.title.text == "Resume rendering work",
        "The draft and field focus should survive the shorter keyboard layout");
    tap(rt, "launch-cancel")?;
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(100.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [0.0, 240.0, 680.0, 36.0],
        rune::DisplayFeatureOrientation::Horizontal,
        rune::DisplayFeatureState::HalfOpened,
    )]);
    capture(rt, &dir.join("command-keyboard-overlaps-hinge.png"))?;
    let [_, y, _, height] = rt
        .presented("command-workspace")
        .context("Folded Command")?
        .0;
    ensure!(
        y + height <= 240.5,
        "Command overlaps the partially visible hinge: bottom {}",
        y + height
    );

    rt.set_keyboard_inset(0.0);
    rt.set_safe_area([0.0, 0.0, 0.0, 32.0]);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [20.0, 0.0, 24.0, 360.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    step(rt);
    let [x, _, _, _] = rt
        .presented("command-workspace")
        .context("Folded landscape Command")?
        .0;
    ensure!(
        x >= 43.5,
        "Command overlaps the hinge under the safe area: left {x}"
    );
    rt.set_safe_area([0.0; 4]);
    rt.set_display_features([]);
    rt.set_viewport((390.0, 800.0), 1.0);
    rt.update(|s, _| {
        s.today.open = true;
    });
    capture(rt, &dir.join("today-phone.png"))?;
    ensure!(rt.find("today-rail").is_some());
    rt.update(|_, tx| tx.focus("today-triage", true));
    step(rt);
    rt.set_keyboard_inset(458.0);
    step(rt);
    let ([_, y, _, height], _) = rt.presented("today-triage").context("Short Today Triage")?;
    ensure!(
        y + height <= 342.5,
        "Triage extends to {} behind the onscreen keyboard",
        y + height
    );
    ensure!(focused(rt, "today-triage") && rt.find("today-brief").is_none());
    visible_controls(rt, &["compact-today-brief", "compact-today-triage", "compact-today-terminal"])?;
    capture(rt, &dir.join("today-phone-keyboard.png"))?;
    tap(rt, "compact-today-brief")?;
    ensure!(rt.find("today-brief").is_some() && rt.find("today-triage").is_none());
    rt.set_keyboard_inset(0.0);
    step(rt);
    ensure!(rt.find("today-brief").is_some() && rt.find("today-triage").is_some());
    rt.set_viewport((680.0, 360.0), 1.0);
    capture(rt, &dir.join("today-phone-landscape.png"))?;
    let ([brief_x, brief_y, brief_w, brief_h], _) =
        rt.presented("today-brief").context("Landscape Brief")?;
    let ([triage_x, triage_y, triage_w, triage_h], _) =
        rt.presented("today-triage").context("Landscape Triage")?;
    ensure!(
        brief_x + brief_w <= triage_x + 0.5
            && (brief_y - triage_y).abs() <= 1.0
            && brief_w >= 300.0
            && triage_w >= 300.0
            && brief_y + brief_h <= 360.5
            && triage_y + triage_h <= 360.5,
        "A short landscape Today should keep Brief and Triage side by side and fully in view"
    );
    tap(rt, "compact-today-terminal")?;
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Today landscape draft".into()));
    rt.set_keyboard_inset(180.0);
    step(rt);
    tap(rt, "compact-terminal-keys")?;
    capture(rt, &dir.join("today-landscape-terminal-keyboard.png"))?;
    let ([_, _, _, height], _) =
        rt.presented("terminal-viewport").context("Today terminal above the landscape keyboard")?;
    ensure!(
        height >= 2.0 * crate::terminal::CELL_H,
        "Today leaves only {height} points for terminal output in landscape"
    );
    visible_controls(rt, &[
        "compact-today-brief",
        "compact-today-triage",
        "compact-today-terminal",
        "compact-terminal-input-viewport",
        "compact-terminal-send",
        "compact-special-key/c",
    ])?;
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == "Today landscape draft"
    );
    rt.set_viewport((840.0, 360.0), 1.0);
    capture(rt, &dir.join("today-unfolded-landscape-keyboard.png"))?;
    visible_controls(rt, &["compact-today-terminal", "compact-terminal-send"])?;
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == "Today landscape draft"
    );
    rt.set_viewport((664.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [320.0, 0.0, 24.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    capture(rt, &dir.join("today-folded-terminal-keyboard.png"))?;
    let output = rt.presented("terminal-viewport").context("Folded Today terminal")?.0;
    let send = rt.presented("compact-terminal-send").context("Folded Today send")?.0;
    ensure!(
        output[3] >= 2.0 * crate::terminal::CELL_H && output[1] + output[3] <= 180.5
            && send[0] + send[2] <= 320.5 && send[1] + send[3] <= 180.5,
        "Today clips the terminal or Send in the folded pane: {output:?}, {send:?}"
    );
    ensure!(
        focused(rt, "compact-terminal-input") && active_composer_text(&rt.state) == "Today landscape draft",
        "Folding Today should keep the active composer and its draft"
    );
    rt.set_display_features([]);
    rt.set_viewport((840.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    step(rt);
    tap(rt, "compact-terminal-keys")?;
    rt.update(|_, tx| tx.focus("compact-today-brief", true));
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(focused(rt, "compact-today-triage"));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.find("today-triage").is_some() && rt.find("terminal").is_none());
    capture(rt, &dir.join("today-landscape-triage-keyboard.png"))?;
    tap(rt, "compact-today-terminal")?;
    ensure!(active_composer_text(&rt.state) == "Today landscape draft");
    rt.set_keyboard_inset(0.0);
    rt.update(|s, _| s.compact_drafts.clear());
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "compact-today-terminal")?;
    ensure!(rt.find("compact-composer").is_some() && rt.find("today-rail").is_none());
    crate::proof::android_back(rt);
    ensure!(
        rt.state.today.open && rt.find("today-rail").is_some(),
        "Android Back should return from Today’s terminal to its rail"
    );
    tap(rt, "compact-today-terminal")?;
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.find("today-rail").is_some(),
        "Today pane shortcut left Brief hidden"
    );
    rt.set_viewport((880.0, 680.0), 1.0);
    step(rt);
    tap(rt, "terminal")?;
    ensure!(focused(rt, "terminal"));
    rt.set_viewport((390.0, 800.0), 1.0);
    capture(rt, &dir.join("today-refolded-terminal.png"))?;
    let today_terminal_kept = focused(rt, "terminal") && rt.find("today-rail").is_none();
    rt.set_viewport((880.0, 680.0), 1.0);
    step(rt);
    rt.update(|_, tx| tx.focus_when_shown("today-brief", true));
    step(rt);
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    ensure!(
        focused(rt, "today-brief"),
        "Refolding left Today Brief unfocused"
    );
    laptop_scale(rt, true);
    rt.set_viewport((390.0, 760.0), 1.0);
    step(rt);
    tap(rt, "compact-today-terminal")?;
    tap(rt, "compact-terminal-input")?;
    rt.ime(rune::Ime::Commit("Keep this Today draft".into()));
    step(rt);
    let shared_size = rt.state.snapshot.terminal_owned_elsewhere;
    rt.update(|s, _| s.snapshot.terminal_owned_elsewhere = true);
    rt.set_viewport((536.0, 360.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [256.0, 0.0, 24.0, 360.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(180.0);
    capture(rt, &dir.join("today-folded-125-keyboard.png"))?;
    let input = rt.presented("compact-terminal-input-viewport").context("Today input")?.0;
    let output = rt.presented("terminal-viewport").context("Today output")?.0;
    ensure!(
        input[2] >= 72.0 && (input[0] + input[2]) * rt.zoom() <= 256.5
            && (input[1] + input[3]) * rt.zoom() <= 180.5
            && output[3] >= crate::terminal::CELL_H,
        "Today needs room for the draft and one terminal line at 125%: {input:?}, {output:?}"
    );
    visible_controls(rt, &[
        "compact-today-brief",
        "compact-today-triage",
        "compact-today-terminal",
        "compact-terminal-keys",
        "compact-terminal-send",
        "new-terminal",
    ])?;
    ensure!(
        focused(rt, "compact-terminal-input")
            && active_composer_text(&rt.state) == "Keep this Today draft",
        "The smallest folded Today layout should keep the focused draft"
    );
    ensure!(rt.find("take-control").is_none());
    tap(rt, "terminal-actions")?;
    rt.update(|_, tx| tx.scroll_into_view_in("terminal-action-strip", "take-control"));
    step(rt);
    let size = rt.presented("take-control").context("Resize in folded Today")?.0;
    ensure!(
        (size[0] + size[2]) * rt.zoom() <= 256.5 && (size[1] + size[3]) * rt.zoom() <= 180.5,
        "Today should keep Resize reachable inside Terminal actions: {size:?}"
    );
    android_back(rt);
    rt.update(|s, _| s.snapshot.terminal_owned_elsewhere = shared_size);
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    laptop_scale(rt, false);
    rt.update(|s, _| crate::command_ui::navigation::clear_size_confirmation(s));
    rt.set_viewport((390.0, 800.0), 1.0);
    rt.update(|s, tx| s.show_review(tx));
    for _ in 0..16 {
        step(rt);
    }
    capture(rt, &dir.join("review-phone.png"))?;
    visible_controls(rt, &["review-queue-offline"])?;
    let tree = rt.accessibility_json();
    let refresh = accessibility_node(&tree, "review-refresh").context("Offline refresh")?;
    ensure!(
        refresh["states"].as_array().is_some_and(|states| states.iter().any(|state| state == "disabled")),
        "Offline Refresh offers an action that cannot run. {refresh}"
    );
    ensure!(rt.find("review-queue-heading").is_some() && rt.find("review-detail").is_none());
    rt.set_viewport((320.0, 680.0), 1.0);
    step(rt);
    let queue_actions = ["review-scope", "review-search-toggle", "review-refresh"];
    visible_controls(rt, &queue_actions)?;
    for key in queue_actions {
        let (bounds, _) = rt.presented(key).context("Compact Review queue action")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target, got {bounds:?}"
        );
    }
    tap(rt, "review-scope")?;
    for key in [
        "review-filter/all",
        "review-filter/team",
        "review-filter/mine",
        "review-filter/agents",
        "review-filter/saved",
    ] {
        let (bounds, _) = rt.presented(key).context("Compact Review scope option")?;
        ensure!(bounds[3] >= 44.0, "{key} needs a full touch target, got {bounds:?}");
    }
    crate::proof::android_back(rt);
    ensure!(rt.find("review-scope-options").is_none() && focused(rt, "review-scope"));
    let (x, y) = rt.find("review-search-toggle").context("Touch Review search")?;
    rt.touch(49, rune::TouchPhase::Started, x, y, 1.4);
    rt.touch(49, rune::TouchPhase::Ended, x, y, 1.45);
    step(rt);
    ensure!(focused(rt, "review-search"));
    rt.ime(rune::Ime::Commit("example".into()));
    step(rt);
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    capture(rt, &dir.join("review-queue-short-keyboard.png"))?;
    visible_controls(rt, &["review-search"])?;
    let (bounds, _) = rt.presented("review-search").context("Live Review filter")?;
    ensure!(
        bounds[3] >= 44.0 && bounds[1] + bounds[3] <= 180.5 && focused(rt, "review-search"),
        "The active Review filter must stay usable above the keyboard: {bounds:?}"
    );
    let (bounds, _) = rt.presented("review-list").context("Compact Review results")?;
    ensure!(
        bounds[3] >= 54.0 && bounds[1] + bounds[3] <= 180.5,
        "Leave room for a full Review result above the keyboard: {bounds:?}"
    );
    rt.set_keyboard_inset(0.0);
    crate::proof::android_back(rt);
    ensure!(
        rt.state.review.open
            && rt.find("review-search").is_none()
            && focused(rt, "review-search-toggle"),
        "The first Back should clear the filter and close its input"
    );
    rt.set_display_features([rune::DisplayFeature::hinge(
        [0.0, 180.0, 680.0, 16.0],
        rune::DisplayFeatureOrientation::Horizontal,
        rune::DisplayFeatureState::Flat,
    )]);
    step(rt);
    tap(rt, "review-scope")?;
    capture(rt, &dir.join("review-scope-above-hinge.png"))?;
    let (bounds, _) = rt.presented("review-scope-options").context("Folded Review scope menu")?;
    ensure!(
        bounds[1] + bounds[3] <= 180.5,
        "Scope menu crosses the hinge: {bounds:?}"
    );
    visible_controls(rt, &["review-filter/all", "review-filter/team"])?;
    for _ in 0..4 {
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        focused(rt, "review-filter/saved"),
        "The last scope must be reachable on a short display"
    );
    visible_controls(rt, &["review-filter/saved"])?;
    crate::proof::android_back(rt);
    ensure!(rt.find("review-scope-options").is_none() && focused(rt, "review-scope"));
    rt.set_display_features([]);
    rt.set_viewport((880.0, 680.0), 1.0);
    rt.set_touch_controls(true);
    capture(rt, &dir.join("review-queue-unfolded-touch.png"))?;
    ensure!(
        rt.find("compact-review-tabs").is_none(),
        "The unfolded queue should keep the wide layout"
    );
    visible_controls(rt, &queue_actions)?;
    for key in queue_actions {
        let (bounds, _) = rt.presented(key).context("Unfolded Review queue action")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} should keep its touch target after unfolding: {bounds:?}"
        );
    }
    let (x, y) = rt.find("review-scope").context("Touch unfolded Review scope")?;
    rt.touch(50, rune::TouchPhase::Started, x, y, 1.5);
    rt.touch(50, rune::TouchPhase::Ended, x, y, 1.55);
    step(rt);
    let (bounds, _) = rt.presented("review-filter/all").context("Unfolded Review scope option")?;
    ensure!(
        bounds[3] >= 44.0,
        "The unfolded scope menu has a small touch target: {bounds:?}"
    );
    crate::proof::android_back(rt);
    rt.set_touch_controls(false);
    step(rt);
    let (bounds, _) = rt.presented("review-scope").context("Desktop Review scope action")?;
    ensure!(
        bounds[3] == 25.0,
        "The desktop action should keep its compact height: {bounds:?}"
    );
    rt.set_viewport((680.0, 360.0), 1.0);
    crate::proof::android_back(rt);
    let review_back = !rt.state.review.open && rt.find("mobile-sessions").is_some();
    rt.set_viewport((390.0, 800.0), 1.0);
    ensure!(
        sessions_back && details_back && review_back,
        "Android Back should dismiss Sessions ({sessions_back}) and Details ({details_back}) and leave the Review queue ({review_back})"
    );
    rt.update(|s, tx| {
        s.last_hq_read = Some(0);
        s.show_epic(tx);
    });
    for _ in 0..16 {
        step(rt);
    }
    capture(rt, &dir.join("epic-phone-index.png"))?;
    visible_controls(rt, &["epic-index-offline"])?;
    tap(rt, "compact-epic-graph")?;
    capture(rt, &dir.join("epic-phone-graph.png"))?;
    visible_controls(rt, &["epic-graph-offline"])?;
    ensure!(rt.find("compact-epic-tabs").is_some());
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(matches!(
        rt.state.compact_epic_pane,
        crate::epic_ui::CompactPane::Index
    ));
    rt.set_viewport((880.0, 680.0), 1.0);
    step(rt);
    rt.update(|_, tx| tx.focus_when_shown("epic-graph", true));
    step(rt);
    ensure!(focused(rt, "epic-graph"));
    rt.set_viewport((390.0, 800.0), 1.0);
    capture(rt, &dir.join("epic-refolded-graph.png"))?;
    let epic_graph_kept = focused(rt, "epic-graph") && rt.find("epic-index").is_none();
    ensure!(
        today_terminal_kept && epic_graph_kept,
        "After refolding, keep the focused pane in Today ({today_terminal_kept}) and Epic ({epic_graph_kept})"
    );
    rt.set_viewport((880.0, 680.0), 1.0);
    step(rt);
    rt.update(|_, tx| tx.focus_when_shown("epic-index-search", true));
    step(rt);
    rt.paste("fixture");
    step(rt);
    rt.set_viewport((390.0, 800.0), 1.0);
    capture(rt, &dir.join("epic-refolded-search.png"))?;
    ensure!(
        focused(rt, "epic-index-search")
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("epic-index-search")
                    && node.text.as_deref() == Some("fixture")
            }),
        "Refolding should keep Epic search and its text focused"
    );
    tap(rt, "compact-epic-graph")?;
    rt.update(|_, tx| tx.focus_when_shown("epic-graph", true));
    step(rt);
    crate::proof::android_back(rt);
    ensure!(
        rt.state.epic.open && rt.state.compact_epic_pane == crate::epic_ui::CompactPane::Index,
        "Android Back should return from the Epic graph to the Epic index"
    );
    println!(
        "PASS: responsive workspaces, touch and keyboard drawer control, and unfolded and hinge layouts"
    );
    Ok(())
}

fn prove_catalog_startup(rt: &mut Runtime<State>, dir: &Path, target: &str) -> Result<()> {
    let target: collie::backend::Target = serde_json::from_str(target)?;
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let start = Instant::now();
    wait(rt, |_| root.join("catalog-interrupted").is_file())?;
    let exact_output = |s: &State, marker: &str| {
        s.snapshot.selected.as_ref() == Some(&target)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target && frame.contents().contains(marker))
    };
    wait(rt, |s| exact_output(s, "CATALOG_PTY_READY"))
        .context("The saved terminal should open while the first catalog read is held")?;
    let ready = start.elapsed();
    ensure!(rt.state.snapshot.sessions.is_empty());
    tap(rt, "terminal")?;
    rt.paste("STARTUP_BEFORE_CATALOG");
    wait(rt, |s| exact_output(s, "STARTUP_BEFORE_CATALOG"))
        .context("The reopened terminal should receive input before the first catalog response")?;
    let echoed = start.elapsed();
    ensure!(rt.state.snapshot.sessions.is_empty());
    let elements = rt.elements();
    for caption in ["Loading spaces…", "Loading terminal details…"] {
        ensure!(
            elements
                .iter()
                .any(|node| node.text.as_deref() == Some(caption) && node.visible[3] > 0.0),
            "Startup should show {caption} while the catalog is incomplete"
        );
    }
    ensure!(
        elements
            .iter()
            .any(|node| node.key.as_deref() == Some("terminal-task-title")
                && node.text.as_deref() == Some("Terminal"))
    );
    screenshot(rt, &dir.join("restored-terminal-before-catalog.png"))?;
    std::fs::remove_file(root.join("catalog-fault"))?;
    wait(rt, |s| {
        ui::terminal_for(s, &target).is_some() && exact_output(s, "STARTUP_BEFORE_CATALOG")
    })?;
    println!(
        "PASS a remembered Rex terminal renders and receives input during a held first catalog read (frame {ready:?}, first echo {echoed:?})"
    );
    Ok(())
}

fn prove_catalog_relocated(rt: &mut Runtime<State>, dir: &Path, target: &str) -> Result<()> {
    let target: collie::backend::Target = serde_json::from_str(target)?;
    let shows = |s: &State, target: &collie::backend::Target, marker: &str| {
        s.snapshot.selected.as_ref() == Some(target)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target && frame.contents().contains(marker))
    };
    let origin_epoch = if let Ok(origin) = std::env::var("COLLIE_CATALOG_RELOCATION_ORIGIN") {
        let origin: collie::backend::Target = serde_json::from_str(&origin)?;
        wait(rt, |s| {
            s.snapshot.sessions.len() == 2 && shows(s, &origin, "CATALOG_PTY_READY")
        })?;
        tap(rt, "terminal")?;
        rt.paste("BEFORE_EXTERNAL_MOVE ");
        wait(rt, |s| shows(s, &origin, "BEFORE_EXTERNAL_MOVE"))?;
        let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
        std::fs::write(root.join("move-ready"), b"")?;
        Some(rt.state.snapshot.connection_epoch)
    } else {
        None
    };
    wait(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, &target, "CATALOG_PTY_READY"))
        .with_context(|| format!("Collie should reopen the same block in its new space. Expected {target:?}, selected {:?}", rt.state.snapshot.selected))?;
    if let Some(epoch) = origin_epoch {
        ensure!(rt.state.snapshot.connection_epoch == epoch);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
            "Moving the same live terminal to another space should keep its keyboard focus"
        );
    } else {
        tap(rt, "terminal")?;
    }
    rt.key(Key::Text("EXACT_".into()).into());
    rt.paste("RELOCATED_TERMINAL");
    wait(rt, |s| shows(s, &target, "EXACT_RELOCATED_TERMINAL"))?;
    screenshot(rt, &dir.join("restored-terminal-after-space-move.png"))?;
    println!(
        "PASS Collie kept exact terminal input after an external move (while open: {})",
        origin_epoch.is_some()
    );
    Ok(())
}

fn prove_reconnecting_sidebar(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let compact = mode == "reconnect-catalog"
        && std::env::var_os("COLLIE_TEST_CATALOG_TOUCH").is_some();
    let other: collie::backend::Target =
        serde_json::from_str(&std::env::var("COLLIE_CATALOG_OTHER_TARGET")?)?;
    wait(rt, |s| {
        s.snapshot.sessions.len() == 2 && s.snapshot.frame.is_some()
    })?;
    let current = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id != other.session)
        .and_then(|space| {
            space
                .blocks
                .iter()
                .find(|block| block.terminal())
                .map(|block| collie::backend::Target {
                    session: space.session_id.clone(),
                    block: block.block_id.clone(),
                })
        })
        .context("Original fixture shell")?;
    rt.update(|s, tx| s.show_task(&current, tx));
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&current) && s.snapshot.frame.is_some()
    })?;
    let mut draft = "Unsent text during Rex reconnect";
    if compact {
        rt.set_viewport((390.0, 760.0), 1.0);
        step(rt);
        tap(rt, "compact-terminal-input")?;
        rt.ime(rune::Ime::Commit(draft.into()));
        step(rt);
        ensure!(active_composer_text(&rt.state) == draft);
        tap(rt, "mobile-sessions")?;
    }
    let other_row = format!("block/{}", other.block);
    let original = rt
        .presented(&other_row)
        .context("Other live terminal row")?
        .0;
    let tab = crate::command_ui::tabs::key_for(&rt.state, &current);
    let original_tab = rt.presented(&tab).context("Current shell tab")?.0;
    let original_create = rt.presented("new-terminal").context("New shell control")?.0;
    let original_terminal = rt.presented("terminal").context("Current terminal area")?.0[1];
    let prior_epoch = rt.state.snapshot.connection_epoch;
    let fault = root.join("catalog-fault");
    std::fs::write(&fault, if compact { "reconnect-offline" } else { mode })?;
    open_diagnostics(rt)?;
    rt.update(|_, tx| tx.focus("connection-reconnect", true));
    step(rt);
    rt.key(Key::Enter.into());
    tap(rt, "connection-close")?;
    if compact {
        wait(rt, |s| {
            matches!(s.snapshot.connection, Connection::Offline(_))
                && s.snapshot.selected.as_ref() == Some(&current)
        })?;
        if rt.state.compact_drawer.is_some() {
            tap(rt, "close-compact-drawer")?;
        }
        ensure!(
            active_composer_text(&rt.state) == draft,
            "Rex disconnect lost its terminal draft"
        );
        screenshot(rt, &dir.join("rex-offline-draft.png"))?;
        let shows = |caption| {
            rt.elements().iter().any(|element| {
                !element.exiting && element.text.as_deref() == Some(caption)
            })
        };
        ensure!(
            shows("Reconnecting to Rex…") && !shows("Connection unavailable"),
            "A transient disconnect should show that Rex is reconnecting"
        );
        ensure!(
            rt.presented("terminal-last-screen").is_some()
                && rt.presented("terminal-grid").is_none()
                && !crate::terminal::can_input(&rt.state),
            "A reconnect should retain the last screen without exposing a live terminal"
        );
        let error = match &rt.state.snapshot.connection {
            Connection::Offline(error) => error.clone(),
            _ => unreachable!("Waited for the transport to disconnect"),
        };
        ensure!(!shows(error.as_str()), "The terminal exposes raw reconnect diagnostics");
        let tree = rt.accessibility_json();
        let send = accessibility_node(&tree, "compact-terminal-send").context("Offline composer Send")?;
        ensure!(
            send["states"].as_array().is_some_and(|states| states.contains(&serde_json::json!("disabled"))),
            "The offline composer still offers Send: {send}"
        );
        let offline_terminal = rt.presented("terminal").context("Offline terminal area")?.0[1];
        ensure!(
            (offline_terminal - original_terminal).abs() <= 0.5,
            "The reconnect notice moved the terminal from y={original_terminal} to y={offline_terminal}"
        );
        ensure!(
            !shows("Opening terminal"),
            "Offline Command simultaneously claims its terminal is opening"
        );
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        open_diagnostics(rt)?;
        tap(rt, "connection-copy")?;
        ensure!(
            clipboard.text().as_ref().is_some_and(|text| text.contains(&error)),
            "Connection details should keep the exact transport error"
        );
        tap(rt, "connection-close")?;
        tap(rt, "compact-terminal-input")?;
        ensure!(focused(rt, "compact-terminal-input"));
        let mut select_all = app_chord('a');
        select_all.mods.shift = false;
        rt.key(select_all);
        step(rt);
        draft = "Draft edited while Rex was offline";
        rt.ime(rune::Ime::Commit(draft.into()));
        step(rt);
        screenshot(rt, &dir.join("rex-offline-composer.png"))?;
        ensure!(
            active_composer_text(&rt.state) == draft,
            "Offline editing yielded {:?}",
            active_composer_text(&rt.state)
        );
        // The command socket can recover first. Never let this gap look
        // like a fresh, empty terminal or accept input against stale output.
        let gate = root.join("hold-resumed-screen");
        std::fs::write(&gate, b"hold")?;
        std::fs::write(&fault, mode)?;
        wait_through_reconnect(rt, |s| {
            matches!(s.snapshot.connection, Connection::Online(_))
        })?;
        screenshot(rt, &dir.join("rex-resuming-screen.png"))?;
        ensure!(
            rt.presented("terminal-last-screen").is_some()
                && !crate::terminal::can_input(&rt.state),
            "Keep the previous screen read only until its replacement arrives"
        );
        let tree = rt.accessibility_json();
        ensure!(
            !rt.elements().iter().any(|node| !node.exiting && node.text.as_deref() == Some("Opening terminal")),
            "A restoring terminal should only present one status"
        );
        let send = accessibility_node(&tree, "compact-terminal-send").context("Resuming Send")?;
        ensure!(
            send["states"].as_array().is_some_and(|states| states.contains(&serde_json::json!("disabled"))),
            "Send became available before the first live frame"
        );
        std::fs::remove_file(gate)?;
    }
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch > prior_epoch
            && s.snapshot.sessions.is_empty()
            && root.join("catalog-interrupted").is_file()
    })?;
    if compact && rt.state.compact_drawer != Some(crate::ui::Drawer::Sessions) {
        tap(rt, "mobile-sessions")?;
    }
    screenshot(rt, &dir.join("rex-reconnecting-sidebar.png"))?;
    ensure!(
        !rt.state.snapshot.catalog_loaded
            && rt.find(crate::terminal::EMPTY_WORKSPACE_ACTION).is_none(),
        "A pending catalog should never be presented as an empty workspace"
    );
    ensure!(
        rt.presented(&other_row)
            .is_some_and(|(rect, _)| rect == original),
        "Reconnecting to Rex should keep known terminal rows in place while its catalog loads"
    );
    ensure!(
        rt.presented(&tab)
            .is_some_and(|(rect, _)| rect == original_tab)
            && rt
                .presented("terminal")
                .is_some_and(|(rect, _)| rect[1] == original_terminal),
        "The cached shell tab should hold the terminal view in place while its catalog loads"
    );
    let [x, y, width, height] = original;
    rt.pointer_down(x + width / 2.0, y + height / 2.0);
    rt.pointer_up(x + width / 2.0, y + height / 2.0);
    step(rt);
    if compact {
        ensure!(active_composer_text(&rt.state) == draft,
            "The compact composer lost its draft while Rex was reconnecting");
        tap(rt, "close-compact-drawer")?;
    }
    let [x, y, width, height] = original_create;
    rt.pointer_down(x + width / 2.0, y + height / 2.0);
    rt.pointer_up(x + width / 2.0, y + height / 2.0);
    step(rt);
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&current)
            && rt.state.snapshot.sessions.is_empty(),
        "A cached row should be read-only until Rex returns current session addresses"
    );
    if mode == "reconnect-empty" {
        std::fs::write(root.join("cached-rows-ready"), b"ready")?;
        wait_through_reconnect(rt, |s| {
            s.snapshot.catalog_loaded
                && s.snapshot.cached_sessions.is_none()
                && s.snapshot.selected.is_none()
        })?;
        ensure!(rt.presented(&other_row).is_none());
        visible_controls(rt, &[crate::terminal::EMPTY_WORKSPACE_ACTION])?;
        println!("PASS an authoritative Rex catalog with no terminals replaces the cached rows");
        return Ok(());
    }
    tap(rt, "terminal")?;
    rt.paste("INPUT_WHILE_SPACES_LOAD");
    wait(rt, |s| {
        s.snapshot.sessions.is_empty()
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == current && frame.contents().contains("INPUT_WHILE_SPACES_LOAD")
            })
    })?;
    ensure!(
        rt.presented("terminal-last-screen").is_none(),
        "A fresh terminal should replace its offline screen"
    );
    std::fs::remove_file(fault)?;
    wait(rt, |s| {
        s.snapshot.sessions.len() == 2 && s.snapshot.selected.as_ref() == Some(&current)
    })?;
    ensure!(
        rt.state
            .snapshot
            .sessions
            .iter()
            .all(|space| space.blocks.len() == 1),
        "A click on the cached new shell control should leave both live spaces unchanged"
    );
    if compact {
        let tree = rt.accessibility_json();
        let send = accessibility_node(&tree, "compact-terminal-send").context("Recovered composer Send")?;
        ensure!(
            !send["states"].as_array().is_some_and(|states| states.contains(&serde_json::json!("disabled"))),
            "Send stayed disabled after its terminal reconnected"
        );
        tap(rt, "mobile-sessions")?;
    }
    tap(rt, &other_row)?;
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&other)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == other)
    })?;
    if compact {
        ensure!(!active_composer_text(&rt.state).contains(draft));
        tap(rt, "mobile-sessions")?;
        tap(rt, &format!("block/{}", current.block))?;
        wait(rt, |s| s.snapshot.selected.as_ref() == Some(&current) && s.snapshot.interactive)?;
        ensure!(active_composer_text(&rt.state) == draft,
            "Returning after the reconnect should restore the exact terminal's draft");
        screenshot(rt, &dir.join("rex-reconnected-composer.png"))?;
        println!("PASS the compact Rex reconnect preserves the exact terminal draft and drawer routes");
    }
    println!(
        "PASS Rex reconnect keeps known rows visible and enables selection when metadata returns"
    );
    Ok(())
}

fn prove_terminal_resize_retry(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = PathBuf::from(std::env::var_os("COLLIE_CATALOG_ROOT").context("Rex relay root")?);
    let fault = root.join("catalog-fault");
    wait(rt, |s| {
        s.snapshot.selected.is_some() && s.snapshot.frame.is_some()
    })?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Selected fixture terminal")?;
    tap(rt, "terminal")?;
    wait(rt, |s| {
        s.snapshot.interactive
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == target && (frame.columns, frame.height()) == s.terminal_size
            })
    })?;
    let original = rt.state.terminal_size;
    std::fs::write(&fault, "resize-retry")?;
    rt.key(Key::Text("x".into()).into());
    wait(rt, |_| root.join("input-held").is_file())?;
    let input = rt.state.terminal_interaction_revision;
    for _ in 0..64 {
        rt.key(Key::Text("x".into()).into());
    }
    step(rt);
    ensure!(
        rt.state.terminal_interaction_revision == input + 64,
        "Fill the ordered command queue with actual key actions"
    );
    let viewport = rt
        .presented("terminal")
        .context("Live terminal before feedback")?
        .0;
    rt.key(Key::Text("x".into()).into());
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.state.terminal_interaction_revision == input + 64
            && rt.elements().iter().any(|element| element
                .text
                .as_ref()
                .is_some_and(|text| text.starts_with("Action was not sent"))),
        "The rejected key should leave the accepted count alone and show the failure"
    );
    let worker = rt.state.worker.as_ref().context("Missing worker")?;
    let server = worker.active_server();
    ensure!(rt.state.notice.contains("queue is full"));
    ensure!(worker.last_queue_full(&server).map(|(_, n)| n) == Some(1));
    ensure!(worker.last_drop(&server).is_none(), "Local queue pressure was counted as a disconnect");
    screenshot(rt, &dir.join("terminal-queue-full.png"))?;
    ensure!(
        rt.presented("terminal")
            .is_some_and(|(rect, _)| rect == viewport),
        "Reporting a queue failure should keep the terminal viewport in place"
    );
    rt.set_viewport((1120.0, 710.0), 1.0);
    for _ in 0..5 {
        step(rt);
    }
    let intermediate = rt.state.terminal_size;
    ensure!(
        intermediate != original && rt.state.notice.starts_with("Action was not sent"),
        "Resize must encounter a full queue before releasing transport: {}",
        rt.state.notice
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..5 {
        step(rt);
    }
    let desired = rt.state.terminal_size;
    ensure!(desired != intermediate && desired != original);
    std::fs::remove_file(fault)?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == target
                && (frame.columns, frame.height()) == desired
                && frame.contents().matches('x').count() == 65
        })
    })
    .context(
        "The same terminal should echo every key and reach the latest grid without another resize",
    )?;
    ensure!(focused(rt, "terminal") && rt.state.terminal_interaction_revision == input + 64);
    screenshot(rt, &dir.join("terminal-resize-after-backpressure.png"))?;
    println!(
        "PASS a full Rex input queue retries the current terminal size {desired:?} after the queue drains"
    );
    Ok(())
}

fn prove_terminal_selection_retry(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::backend::Target;
    let [origin, skipped, wanted]: [Target; 3] =
        serde_json::from_str(&std::env::var("COLLIE_CATALOG_SELECTIONS")?)?;
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let fault = root.join("catalog-fault");
    let row_for = |target: &Target| format!("block/{}", target.block);
    let attached = |s: &State, target: &Target| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == *target && frame.contents().contains("CATALOG_PTY_READY")
        })
    };
    wait(rt, |s| s.snapshot.sessions.len() == 3)?;
    tap(rt, &row_for(&origin))?;
    wait(rt, |s| attached(s, &origin) && s.snapshot.interactive)?;
    std::fs::write(&fault, "select-retry")?;
    rt.key(Key::Text("x".into()).into());
    wait(rt, |_| root.join("input-held").is_file())?;
    let input = rt.state.terminal_interaction_revision;
    for _ in 0..64 {
        rt.key(Key::Text("x".into()).into());
    }
    step(rt);
    ensure!(rt.state.terminal_interaction_revision == input + 64);
    let epoch = rt.state.snapshot.connection_epoch;
    tap(rt, &row_for(&skipped))?;
    tap(rt, &row_for(&wanted))?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&wanted)
            && rt.state.snapshot.frame.is_none()
            && focused(rt, "terminal"),
        "The full queue lost the explicit visit to the latest selected terminal"
    );
    std::fs::remove_file(fault)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while rt
        .state
        .worker
        .as_ref()
        .and_then(|worker| worker.reserve_for(epoch))
        .is_none()
    {
        ensure!(
            Instant::now() < deadline,
            "The Rex queue did not start draining"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    // Dispatch input before polling the deferred selection, with queue space
    // now available but neither target ready to receive any new keys.
    rt.paste("MUST_NOT_REACH_ANY_TERMINAL");
    rt.key(Key::Text("Z".into()).into());
    rt.frame(0.0);
    ensure!(rt.state.terminal_interaction_revision == input + 64);
    wait(rt, |s| {
        attached(s, &wanted) && s.snapshot.connection_epoch == epoch
    })
    .context("The chosen terminal should attach when the same queue drains")?;
    rt.paste("EXACT_NEW_TERMINAL");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == wanted
                && frame.contents().contains("EXACT_NEW_TERMINAL")
                && !frame.contents().contains("MUST_NOT_REACH_ANY_TERMINAL")
        })
    })?;
    screenshot(rt, &dir.join("terminal-selection-after-backpressure.png"))?;
    for (target, expected) in [(&origin, 65), (&skipped, 0)] {
        tap(rt, &row_for(target))?;
        wait(rt, |s| attached(s, target))?;
        let output = rt.state.snapshot.frame.as_ref().unwrap().contents();
        ensure!(
            output.matches('x').count() == expected
                && !output.contains("EXACT_NEW_TERMINAL")
                && !output.contains("MUST_NOT_REACH_ANY_TERMINAL")
                && !output.contains('Z'),
            "The queued input, ignored paste, or new input landed in the wrong terminal"
        );
    }
    println!("PASS a full Rex queue retains the latest terminal visit and all 65 accepted inputs");
    Ok(())
}

fn prove_catalog_recovery(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let contains = |s: &State, text: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(text))
    };
    wait(rt, |s| contains(s, "CATALOG_PTY_READY"))?;
    tap(rt, "terminal")?;
    rt.paste("BEFORE_FAILURE\r\n");
    wait(rt, |s| {
        s.snapshot.interactive && contains(s, "BEFORE_FAILURE")
    })?;
    let epoch = rt.state.snapshot.connection_epoch;
    let target = rt.state.snapshot.selected.clone();
    let fault = root.join("catalog-fault");
    std::fs::write(&fault, mode)?;
    wait(rt, |_| root.join("catalog-interrupted").exists())
        .context("The independent catalog request did not reach the fault relay")?;
    let last_input = if mode == "probe-input" {
        let held = root.join("health-reply-held");
        wait(rt, |s| held.exists() || s.snapshot.catalog_error.is_some())
            .context("The worker did not handle the interrupted catalog request")?;
        let started = Instant::now();
        rt.paste("DURING_PROBE");
        wait_for(rt, Duration::from_millis(1400), false, |s| {
            contains(s, "DURING_PROBE")
                && s.snapshot.connection_epoch == epoch
                && s.snapshot.selected == target
                && s.snapshot.interactive
        })
        .with_context(|| {
            format!(
                "The original terminal stopped accepting input during catalog recovery (control probe held: {})",
                held.exists()
            )
        })?;
        println!(
            "Control input echoed during catalog failure in {:?}",
            started.elapsed()
        );
        std::fs::write(root.join("health-reply-release"), "")?;
        "DURING_PROBE"
    } else {
        "BEFORE_FAILURE"
    };
    let delay = if mode == "timeout" { 11_000 } else { 850 };
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(delay) {
        step(rt);
        ensure!(
            rt.state.snapshot.connection_epoch == epoch
                && matches!(rt.state.snapshot.connection, Connection::Online(_))
                && rt.state.snapshot.selected == target
                && rt.state.snapshot.interactive
                && contains(&rt.state, last_input),
            "A failed catalog connection interrupted the live terminal (epoch {}, online {}, exact target {}, input {}, last output {})",
            rt.state.snapshot.connection_epoch == epoch,
            matches!(rt.state.snapshot.connection, Connection::Online(_)),
            rt.state.snapshot.selected == target,
            rt.state.snapshot.interactive,
            contains(&rt.state, last_input),
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    wait(rt, |s| s.snapshot.catalog_error.is_some())?;
    rt.paste("DURING_CATALOG_FAILURE\r\n");
    wait(rt, |s| contains(s, "DURING_CATALOG_FAILURE"))
        .context("The healthy input connection stopped accepting input")?;
    open_diagnostics(rt)?;
    screenshot(rt, &dir.join(format!("catalog-{mode}.png")))?;
    tap(rt, "connection-close")?;
    if rt.find("rename-space").is_none() {
        tap(rt, "toggle-inspector")?;
    }
    tap(rt, "rename-space")?;
    rt.paste("Catalog recovered");
    rt.key(Key::Enter.into());
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.find("rename-dialog").is_some() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.find("rename-dialog").is_none(),
        "Rex did not acknowledge the rename while the catalog was unavailable"
    );
    ensure!(
        rt.state
            .snapshot
            .sessions
            .iter()
            .any(|space| space.label == "Catalog fixture"),
        "The old catalog should remain visible until a fresh read succeeds"
    );
    std::fs::remove_file(fault)?;
    wait_for(rt, Duration::from_secs(18), false, |s| {
        s.snapshot.catalog_error.is_none()
            && s.snapshot
                .sessions
                .iter()
                .any(|space| space.label == "Catalog recovered")
    })
    .context("The catalog did not refresh its saved session metadata after the relay recovered")?;
    ensure!(
        rt.state.snapshot.connection_epoch == epoch
            && rt.state.snapshot.interactive
            && rt.state.snapshot.selected == target,
        "The healthy connection was replaced while restoring the catalog"
    );
    println!("PASS: a catalog {mode} kept the original selected terminal and its input connection");
    Ok(())
}

fn prove_new_space_focus(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.contents().contains("CATALOG_PTY_READY")
                && crate::ui::terminal_for(s, &frame.target)
                    .is_some_and(|block| !block.statuses.is_empty())
        })
    })
    .context("Start the disposable agent-only space")?;
    let original = rt.state.snapshot.selected.clone();
    ensure!(
        rt.find("terminal-tab-scroll/all-shells").is_none(),
        "The fixture needs Command to start without shell tabs"
    );
    let hold = root.join("catalog-fault");
    std::fs::write(&hold, "shell-focus")?;
    tap_sidebar_new(rt, "new-session")?;
    wait(rt, |s| {
        root.join("catalog-interrupted").exists()
            && s.snapshot.selected != original
            && s.snapshot.frame.is_some()
    })
    .context("Attach to the created shell while its catalog is held")?;
    let created = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("The new Rex shell")?;
    let terminal_focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("terminal"))
    };
    ensure!(
        terminal_focused(rt)
            && crate::ui::terminal_for(&rt.state, &created).is_none()
            && rt.find("terminal-tab-scroll/all-shells").is_none(),
        "The fixture must focus the new terminal before Rex returns its catalog"
    );
    std::fs::remove_file(hold)?;
    wait(rt, |s| {
        s.snapshot.interactive && crate::ui::terminal_for(s, &created).is_some()
    })
    .context("Read the catalog containing the newly created shell")?;
    ensure!(
        rt.find("terminal-tab-scroll/all-shells").is_some()
            && rt.state.snapshot.selected.as_ref() == Some(&created)
            && terminal_focused(rt),
        "The arrival of the first shell tab should keep focus on the same terminal"
    );
    rt.paste("printf 'FOCUS_%s\\n' KEPT");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == created && frame.contents().contains("FOCUS_KEPT"))
    })
    .with_context(|| {
        format!(
            "Type in the focused shell after reading its catalog. Focused {}, interactive {}, output {:?}",
            terminal_focused(rt),
            rt.state.snapshot.interactive,
            rt.state.snapshot.frame.as_ref().map(|frame| frame.contents())
        )
    })?;
    screenshot(rt, &dir.join("new-space-focus-after-catalog.png"))?;
    println!("PASS the first shell keeps keyboard focus and accepts input when its tab arrives");
    Ok(())
}

pub(super) fn prove_echo_before_reply(
    rt: &mut Runtime<State>,
    root: &Path,
    surface: &str,
    echoed: impl Fn(&State, &str) -> bool,
) -> Result<()> {
    let held = root.join("echo-reply-held");
    let release = root.join("echo-reply-release");
    for signal in [&held, &release] {
        if signal.is_file() {
            std::fs::remove_file(signal)?;
        }
    }
    let fault = root.join("catalog-fault");
    std::fs::write(&fault, "echo-before-ack")?;
    let start = Instant::now();
    rt.paste("VISIBLE_BEFORE_INPUT_ACK");
    wait(rt, |_| held.is_file())
        .context("Rex must accept input and the relay must hold its response")?;
    let result = wait_for(rt, Duration::from_millis(1400), false, |s| {
        echoed(s, "VISIBLE_BEFORE_INPUT_ACK")
    })
    .with_context(|| {
        format!("{surface} failed to show the PTY echo while the input response was held")
    });
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    std::fs::write(&release, b"")?;
    std::fs::remove_file(fault)?;
    result?;
    rt.paste("INPUT_AFTER_ACK_RELEASE");
    wait(rt, |s| echoed(s, "INPUT_AFTER_ACK_RELEASE"))
        .with_context(|| format!("{surface} input must remain live after the response"))?;
    println!(
        "PASS {surface} showed the exact PTY echo in {elapsed:.1} ms while the input response was held"
    );
    Ok(())
}

fn catalog_terminal(rt: &mut Runtime<State>) -> Result<collie::backend::Target> {
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("CATALOG_PTY_READY"))
    })?;
    rt.state
        .snapshot
        .selected
        .clone()
        .context("Selected fixture terminal")
}

fn prove_phone_composer_receipts(rt: &mut Runtime<State>, dir: &Path, reopened: bool) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    wait(rt, |s| s.snapshot.catalog_loaded && s.snapshot.sessions.len() == 2)?;
    let mut remembered = None;
    rt.update(|s, tx| {
        remembered = crate::command_ui::CommandView::restore_connection_state(
            s, "phone-composer-fixture".into(), reopened,
        );
        if let Some(target) = &remembered {
            s.open_terminal(target, tx);
        }
    });
    if let Some(target) = &remembered {
        wait_through_reconnect(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| &frame.target == target)
        }).context("Restore the fixture's saved terminal")?;
    }
    let target = catalog_terminal(rt)?;
    rt.set_viewport((390.0, 760.0), 1.0);
    step(rt);
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&target));
    let (input, _) = rt.presented("compact-terminal-input-viewport").context("Phone composer input")?;
    ensure!(input[3] >= 44.0, "The phone composer needs a full touch target: {input:?}");
    let unconfirmed = "PHONE_SEND_UNCONFIRMED\n\n  Keep this indented line.";
    let shows_retry = |rt: &Runtime<State>| {
        accessibility_node(&rt.accessibility_json(), "compact-terminal-send")
            .and_then(|node| node["name"].as_str())
            .is_some_and(|name| name.contains("Retry"))
    };
    let check_retry = |rt: &mut Runtime<State>, name: &str| -> Result<()> {
        tap(rt, "compact-terminal-send")?;
        visible_controls(rt, &["retry-keep", "retry-clear", "retry-send"])?;
        ensure!(!crate::terminal::composer::sending(&rt.state, false, &target));
        screenshot(rt, &dir.join(format!("{name}-confirm.png")))?;
        android_back(rt);
        ensure!(shows_retry(rt) && active_composer_text(&rt.state) == unconfirmed);
        Ok(())
    };
    if reopened {
        ensure!(active_composer_text(&rt.state) == unconfirmed && shows_retry(rt),
            "The restored composer should identify the exact unconfirmed send");
        visible_controls(rt, &["compact-send-unconfirmed"])?;
        if let Ok(action) = std::env::var("COLLIE_TEST_RESOLVE_SEND") {
            tap(rt, "compact-terminal-send")?;
            visible_controls(rt, &["retry-keep", "retry-clear", "retry-send"])?;
            // A control socket can still be online while the preview is stale.
            // Retrying an uncertain command requires a live view of its target.
            let frame = rt.state.snapshot.frame.clone().context("Active terminal")?;
            rt.update(|s, _| { s.snapshot.frame = None; });
            // Render the simulated gap without polling the live server for
            // the next frame before the assertion.
            rt.frame(1.0 / 60.0);
            ensure!(rt.accessibility_json().to_string().contains("terminal or draft changed"),
                "An unconfirmed paste could be retried without seeing the terminal");
            rt.update(|s, _| { s.snapshot.frame = Some(frame); });
            step(rt);
            // A replacement connection must invalidate the open confirmation.
            let epoch = rt.state.snapshot.connection_epoch;
            rt.update(|s, _| { s.send(crate::Command::Reconnect); });
            wait_through_reconnect(rt, |s| {
                s.snapshot.connection_epoch != epoch && s.snapshot.catalog_loaded
                    && s.snapshot.frame.as_ref().is_some_and(|frame| frame.target == target)
            }).context("Reconnect while confirming the draft")?;
            ensure!(rt.accessibility_json().to_string().contains("terminal or draft changed"));
            tap(rt, "retry-keep")?;
            ensure!(active_composer_text(&rt.state) == unconfirmed && shows_retry(rt));
            tap(rt, "compact-terminal-send")?;
            tap(rt, &action)?;
            wait(rt, |s| active_composer_text(s).is_empty())?;
            ensure!(!shows_retry(rt) && rt.find("retry-dialog").is_none());
            return Ok(());
        }
        rt.set_viewport((760.0, 720.0), 1.0);
        rt.set_keyboard_inset(540.0);
        step(rt);
        let controls = [
            "compact-send-unconfirmed", "compact-terminal-input-viewport", "compact-terminal-send",
        ];
        visible_controls(rt, &controls)?;
        for key in controls {
            let (bounds, _) = rt.presented(key).with_context(|| format!("Short composer {key}"))?;
            ensure!(bounds[1] >= 0.0 && bounds[1] + bounds[3] <= 180.5,
                "{key} must stay within the display area above the keyboard: {bounds:?}");
        }
        screenshot(rt, &dir.join("phone-composer-reopened-short-keyboard.png"))?;
        check_retry(rt, "phone-composer-reopened-short-keyboard")?;
        rt.set_keyboard_inset(0.0);
        laptop_scale(rt, true);
        rt.set_viewport((256.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        screenshot(rt, &dir.join("phone-composer-retry-folded-125.png"))?;
        check_retry(rt, "phone-composer-retry-folded-125")?;
        visible_controls(rt, &controls)?;
        let output = rt.presented("terminal-viewport").context("Terminal output before Retry")?.0;
        ensure!(
            output[3] >= crate::terminal::CELL_H && (output[1] + output[3]) * rt.zoom() <= 180.5,
            "Checking an uncertain send needs a visible terminal line: {output:?}"
        );
        // The restored multiline field extends beyond its scroll viewport.
        tap(rt, "compact-terminal-input-viewport")?;
        ensure!(focused(rt, "compact-terminal-input"), "The folded composer must accept touch focus");
        rt.ime(rune::Ime::Commit(" edited".into()));
        step(rt);
        ensure!(active_composer_text(&rt.state) != unconfirmed && !shows_retry(rt)
                && rt.find("compact-send-unconfirmed").is_none(),
            "Editing the restored draft should identify it as a new send");
        let edited = active_composer_text(&rt.state).to_owned();
        rt.set_viewport((416.0, 360.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [196.0, 0.0, 24.0, 360.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        screenshot(rt, &dir.join("phone-composer-terminal-menu-folded.png"))?;
        let slot = rt.presented(crate::command_ui::navigation::HEADER_STATUS_SLOT)
            .context("Hinge header status slot")?.0;
        ensure!(slot[2] < 32.0 && !rt.elements().iter().any(|node| node.key.as_deref() == Some("navigation-feedback")),
            "A percentage badge cannot fit the narrow hinge header: {slot:?}");
        let entry = rt.presented("compact-terminal-input-viewport").context("Hinge composer")?.0;
        ensure!(entry[2] >= 44.0, "The hinge composer needs a full-width touch target: {entry:?}");
        visible_controls(rt, &["mobile-sessions", "show-finder", "mobile-details"])?;
        tap(rt, "compact-terminal-keys")?;
        visible_controls(rt, &["compact-terminal-keys", "compact-terminal-send"])?;
        let strip = rt.presented("compact-keys-scroll").context("Folded terminal key strip")?.0;
        ensure!(strip[2] >= 44.0, "Terminal keys need a visible touch target");
        android_back(rt);
        ensure!(
            rt.find("compact-keys-scroll").is_none() && active_composer_text(&rt.state) == edited,
            "Closing the folded key strip should leave the same unsent text"
        );
        ensure!(
            rt.find("new-terminal").is_none(),
            "The narrowest toolbar should put New terminal in Terminal actions"
        );
        tap(rt, "terminal-actions")?;
        visible_controls(rt, &["new-terminal-from-actions"])?;
        tap(rt, "new-terminal-from-actions")?;
        wait(rt, |s| {
            s.snapshot.selected.as_ref().is_some_and(|selected| {
                selected.session == target.session && *selected != target
            })
        })
        .context("The smallest folded menu should open a new terminal in the current Rex space")?;
        ensure!(
            active_composer_text(&rt.state).is_empty()
                && rt.state.compact_drafts.get(&target).is_some_and(|draft| draft.text == edited),
            "New terminal must leave the edited unsent composer text on its previous block"
        );
        return Ok(());
    }
    tap(rt, "compact-terminal-input")?;
    for pane_width in [390.0, 320.0] {
        rt.set_viewport((2.0 * pane_width + 24.0, 760.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [pane_width, 0.0, 24.0, 760.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(580.0);
        step(rt);
        screenshot(rt, &dir.join(format!("phone-composer-fold-keyboard-{pane_width}.png")))?;
        let grid = rt.presented("terminal").context("Command terminal above the keyboard")?.0;
        ensure!(
            grid[1] + grid[3] <= 180.5 && grid[3] >= 2.0 * crate::terminal::CELL_H,
            "Command leaves too little terminal output in a {pane_width}-point pane: {grid:?}"
        );
        ensure!(
            focused(rt, "compact-terminal-input") && rt.state.snapshot.selected.as_ref() == Some(&target),
            "Folding above the keyboard should preserve the Command terminal and composer focus"
        );
    }
    rt.set_display_features([]);
    rt.set_viewport((390.0, 760.0), 1.0);
    rt.set_keyboard_inset(0.0);
    step(rt);
    let action_width = rt.presented("compact-terminal-send")
        .context("Compact composer primary action")?.0[2];
    let tree = rt.accessibility_json();
    let action = accessibility_node(&tree, "compact-terminal-send")
        .context("Empty composer action")?;
    ensure!(
        action["name"] == "Enter in terminal",
        "The empty composer should name the Return it sends: {action}"
    );
    let send = |rt: &mut Runtime<State>, draft: &str| -> Result<()> {
        tap(rt, "compact-terminal-input")?;
        if let Some((first, rest)) = draft.split_once('\n') {
            rt.ime(rune::Ime::Commit(first.into()));
            let mut newline: rune::KeyEvent = Key::Enter.into();
            newline.mods.shift = true;
            rt.key(newline);
            rt.paste(rest);
        } else {
            rt.ime(rune::Ime::Commit(draft.into()));
        }
        step(rt);
        ensure!(
            active_composer_text(&rt.state) == draft,
            "The composer must keep pasted line breaks, indentation, and the Shift-Return line break"
        );
        let (action, _) = rt.presented("compact-terminal-send").context("Send in the composed draft")?;
        let tree = rt.accessibility_json();
        let send_button = accessibility_node(&tree, "compact-terminal-send").context("Draft Send action")?;
        ensure!(
            send_button["name"] == if rt.find("draft-sheet-dock").is_some() { "Send draft" } else { "Send" }
                && (action[2] - action_width).abs() <= 0.5,
            "Typing should turn Enter into Send in the same space: {send_button}"
        );
        if draft.contains('\n') {
            let edit = rt.presented("compact-terminal-input-viewport").context("Composer viewport")?.0;
            let caret = rt.elements().into_iter()
                .find(|node| node.key.as_deref() == Some("compact-terminal-input"))
                .and_then(|node| node.caret)
                .context("The multiline composer caret after paste")?;
            ensure!(
                caret[1] >= edit[1] - 0.5 && caret[1] + caret[3] <= edit[1] + edit[3] + 0.5,
                "The composer scrolled the multiline caret outside the field: {caret:?} vs {edit:?}"
            );
            if rt.find("expand-terminal-draft").is_some() {
                tap(rt, "expand-terminal-draft")?;
                ensure!(active_composer_text(&rt.state) == draft && focused(rt, "compact-terminal-input"));
                tap(rt, "compact-terminal-send")?;
                ensure!(rt.find("collapse-terminal-draft").is_none());
            } else {
                tap(rt, "compact-terminal-send")?;
            }
        } else {
            rt.key(Key::Enter.into());
            step(rt);
        }
        Ok(())
    };
    std::fs::write(root.join("catalog-fault"), "composer-ack")?;
    let first = "PHONE_SEND_FIRST";
    send(rt, first)?;
    wait(rt, |_| root.join("composer-sent-reply-held").is_file())?;
    ensure!(active_composer_text(&rt.state) == first);
    let (sending, _) = rt.presented("compact-terminal-send").context("Sending action")?;
    ensure!(
        (sending[2] - action_width).abs() <= 0.5,
        "Waiting for Rex should leave the composer width steady: {sending:?}, expected {action_width}pt"
    );
    screenshot(rt, &dir.join("phone-composer-sending.png"))?;
    tap(rt, "compact-terminal-send")?;
    std::fs::write(root.join("composer-sent-reply-release"), b"release")?;
    wait(rt, |s| active_composer_text(s).is_empty())?;
    send(rt, unconfirmed)?;
    wait_through_reconnect(rt, |s| {
        root.join("composer-reply-dropped").is_file()
            && !crate::terminal::composer::sending(s, false, &target)
            && s.snapshot.selected.as_ref() == Some(&target)
    })?;
    ensure!(active_composer_text(&rt.state) == unconfirmed);
    ensure!(shows_retry(rt), "The phone retained the text but did not identify an unconfirmed send");
    visible_controls(rt, &["compact-send-unconfirmed"])?;
    screenshot(rt, &dir.join("phone-composer-unconfirmed.png"))?;
    check_retry(rt, "phone-composer-unconfirmed")?;
    wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 2)
        .context("Rex should list both terminals after it drops the composer receipt")?;
    let other = rt.state.snapshot.sessions.iter()
        .flat_map(|space| &space.blocks)
        .find(|block| block.terminal() && block.block_id != target.block)
        .context("Other terminal in the receipt fixture")?
        .block_id.clone();
    tap(rt, "mobile-sessions")?;
    tap(rt, &format!("block/{other}"))?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.selected.as_ref().is_some_and(|target| target.block == other)
    }).context("Switch to the other terminal after Rex drops the receipt")?;
    ensure!(active_composer_text(&rt.state).is_empty() && !shows_retry(rt)
            && rt.find("compact-send-unconfirmed").is_none(),
        "An unconfirmed send should stay in its own terminal");
    tap(rt, "mobile-sessions")?;
    tap(rt, &format!("block/{}", target.block))?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| frame.target == target)
    })
        .context("Return to the terminal with the unconfirmed draft")?;
    ensure!(active_composer_text(&rt.state) == unconfirmed && shows_retry(rt));
    println!("PASS the phone waits for both Rex receipts and retains uncertain sends for review");
    Ok(())
}

fn echo_during_layout_reply(
    rt: &mut Runtime<State>,
    root: &Path,
    operation: &str,
    original: &collie::backend::Target,
) -> Result<()> {
    let echoed = |s: &State, marker: &str| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == original && frame.logical_contents().matches(marker).count() == 1
        })
    };
    wait(rt, |_| {
        root.join(format!("{operation}-reply-held")).is_file()
    })
    .with_context(|| format!("Hold the successful {operation} reply at the relay"))?;
    tap(rt, "terminal")?;
    let start = Instant::now();
    rt.paste("INPUT_WHILE_LAYOUT_HELD");
    wait_for(rt, Duration::from_millis(1400), false, |s| {
        echoed(s, "INPUT_WHILE_LAYOUT_HELD")
    })
    .with_context(|| {
        format!("The selected terminal could not echo while the {operation} reply was held")
    })?;
    println!(
        "PASS selected terminal echoed in {:.1} ms while the Rex {operation} reply was held",
        start.elapsed().as_secs_f64() * 1000.0
    );
    std::fs::write(root.join(format!("{operation}-reply-release")), b"")?;
    rt.paste("INPUT_AFTER_LAYOUT_REPLY");
    wait(rt, |s| echoed(s, "INPUT_AFTER_LAYOUT_REPLY"))
        .with_context(|| format!("The selected terminal must echo after the {operation} reply"))
}

fn prove_tab_order_during_input(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let original = catalog_terminal(rt)?;
    let session = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == original.session)
        .context("Fixture space")?;
    ensure!(session.windows.len() == 2, "Expected two live Rex windows");
    let first = session.windows[0].window_id.clone();
    let second = session.windows[1].window_id.clone();
    let first_block = session
        .blocks
        .iter()
        .find(|block| block.terminal() && block.window_id.as_deref() == Some(&first))
        .context("First window's terminal")?;
    let first_tab = crate::command_ui::tabs::key_for(
        &rt.state,
        &collie::backend::Target {
            session: original.session.clone(),
            block: first_block.block_id.clone(),
        },
    );
    std::fs::write(root.join("catalog-fault"), "tab-order-input")?;
    rt.update(|_, tx| tx.focus_when_shown(&first_tab, true));
    step(rt);
    ensure!(
        focused(rt, &first_tab),
        "The first live tab must be keyboard focused"
    );
    let mut move_right: rune::KeyEvent = Key::Right.into();
    move_right.mods.alt = true;
    rt.key(move_right);
    echo_during_layout_reply(rt, &root, "tab-order", &original)?;
    wait(rt, |s| {
        s.snapshot.sessions.iter().any(|space| {
            space.session_id == original.session
                && space.windows.first().is_some_and(|w| w.window_id == second)
                && space.windows.last().is_some_and(|w| w.window_id == first)
        })
    })?;
    screenshot(rt, &dir.join("reorder-tab-while-typing.png"))?;
    Ok(())
}

fn prove_space_order_during_input(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let original = catalog_terminal(rt)?;
    let [first, second] = rt.state.snapshot.sessions.as_ref() else {
        anyhow::bail!("Expected two live Rex spaces");
    };
    let (first, second) = (first.session_id.clone(), second.session_id.clone());
    let row = format!("space/{first}");
    rt.update(|_, tx| tx.focus_when_shown(&row, true));
    step(rt);
    ensure!(
        focused(rt, &row),
        "The first space must have keyboard focus"
    );
    std::fs::write(root.join("catalog-fault"), "space-order-input")?;
    rt.key(space_order::shift_arrow(Key::Down));
    echo_during_layout_reply(rt, &root, "space-order", &original)?;
    space_order::confirm(rt, [&second, &first])?;
    screenshot(rt, &dir.join("reorder-space-while-typing.png"))?;
    Ok(())
}

fn prove_transfer_during_input(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::backend::Target;

    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let original = catalog_terminal(rt)?;
    let primary = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == original.session)
        .context("Original fixture space")?;
    let sibling = primary
        .blocks
        .iter()
        .find(|block| block.terminal() && block.block_id != original.block)
        .context("Background terminal to move")?;
    let source = Target {
        session: original.session.clone(),
        block: sibling.block_id.clone(),
    };
    let destination = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id != original.session)
        .context("Destination space")?;
    let moved = Target {
        session: destination.session_id.clone(),
        block: source.block.clone(),
    };
    let tab = crate::command_ui::tabs::key_for(&rt.state, &source);
    let (x, y) = rt.find(&tab).context("Background tab context menu")?;
    std::fs::write(root.join("catalog-fault"), "transfer-input")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some(&format!("transfer/{}", moved.session)))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    step(rt);
    echo_during_layout_reply(rt, &root, "tab-transfer", &original)?;
    wait(rt, |s| {
        ui::terminal_for(s, &moved).is_some() && ui::terminal_for(s, &source).is_none()
    })?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&original),
        "Moving a background tab should keep the original terminal selected"
    );
    screenshot(rt, &dir.join("transfer-tab-while-typing.png"))?;
    rt.update(|s, tx| s.open_terminal(&moved, tx));
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == moved
                && frame.contents().contains("CATALOG_PTY_READY")
                && !frame.contents().contains("INPUT_WHILE_LAYOUT_HELD")
        })
    })?;
    Ok(())
}

fn prove_divider_during_input(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let original = catalog_terminal(rt)?;
    let split = |s: &State| {
        let split = s
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == original.session)?
            .windows
            .iter()
            .find_map(|window| window.visible_layout_for(&original.block))?
            .split
            .as_ref()?;
        Some((split.split_id.clone(), split.ratio))
    };
    let (id, starting_ratio) = split(&rt.state).context("Fixture split")?;
    let (x, y) = rt
        .find(&format!("resize-split/{id}"))
        .context("Visible divider")?;
    let echoed = |s: &State, marker: &str| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == original && frame.logical_contents().matches(marker).count() == 1
        })
    };
    std::fs::write(root.join("catalog-fault"), mode)?;
    drag_terminal(rt, (x, y), (x + 75.0, y));
    wait(rt, |_| root.join("divider-reply-held").is_file())
        .context("Hold the successful resize response at the relay")?;
    let expected_first_window = if mode == "mixed-layout-input" {
        let space = rt
            .state
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == original.session)
            .context("Fixture space")?;
        let [first, second] = space.windows.as_slice() else {
            anyhow::bail!("Expected two live Rex windows");
        };
        ensure!(first.visible_layout_for(&original.block).is_some());
        let expected_first_window = second.window_id.clone();
        let tab = crate::command_ui::tabs::key_for(&rt.state, &original);
        rt.update(|_, tx| tx.focus_when_shown(&tab, true));
        step(rt);
        ensure!(
            focused(rt, &tab),
            "The split terminal's tab must be focused"
        );
        let mut move_right: rune::KeyEvent = Key::Right.into();
        move_right.mods.alt = true;
        rt.key(move_right);
        step(rt);
        Some(expected_first_window)
    } else {
        None
    };
    tap(rt, "terminal")?;
    let start = Instant::now();
    rt.paste("INPUT_WHILE_DIVIDER_HELD");
    wait_for(rt, Duration::from_millis(1400), false, |s| {
        echoed(s, "INPUT_WHILE_DIVIDER_HELD")
    })
    .context("The selected terminal could not echo while the divider response was held")?;
    println!(
        "PASS selected terminal echoed in {:.1} ms while the Rex divider reply was held",
        start.elapsed().as_secs_f64() * 1000.0
    );
    ensure!(
        !root.join("tab-order-requests").exists(),
        "A later tab reorder overtook the held divider reply"
    );
    std::fs::write(root.join("divider-reply-release"), b"")?;
    if let Some(expected_first_window) = expected_first_window {
        echo_during_layout_reply(rt, &root, "tab-order", &original)?;
        wait(rt, |s| {
            s.snapshot.sessions.iter().any(|space| {
                space.session_id == original.session
                    && space
                        .windows
                        .first()
                        .is_some_and(|window| window.window_id == expected_first_window)
            })
        })
        .context("Queued tab reorder should settle after the divider")?;
        ensure!(rt.state.snapshot.selected.as_ref() == Some(&original));
    }
    wait(rt, |s| {
        split(s).is_some_and(|(_, ratio)| ratio > starting_ratio + 0.05)
    })
    .with_context(|| {
        format!(
            "Divider should grow from {starting_ratio}, catalog split {:?}",
            split(&rt.state)
        )
    })?;
    rt.paste("INPUT_AFTER_DIVIDER_REPLY");
    wait(rt, |s| echoed(s, "INPUT_AFTER_DIVIDER_REPLY"))
        .context("Original terminal must echo after the layout changes settle")?;
    ensure!(echoed(&rt.state, "INPUT_WHILE_DIVIDER_HELD"));
    if mode == "mixed-layout-input" {
        ensure!(echoed(&rt.state, "INPUT_WHILE_LAYOUT_HELD"));
        ensure!(echoed(&rt.state, "INPUT_AFTER_LAYOUT_REPLY"));
    }
    ensure!(
        rt.state.snapshot.split_panes.values().all(|output| {
            output
                .as_ref()
                .is_ok_and(|frame| !frame.logical_contents().contains("INPUT_"))
        }),
        "Input also reached an unfocused terminal"
    );
    let image = if mode == "mixed-layout-input" {
        "mixed-layout-while-typing.png"
    } else {
        "divider-while-typing.png"
    };
    screenshot(rt, &dir.join(image))?;
    Ok(())
}

fn prove_restore_focus_after_input(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::backend::Backend;

    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let hidden = std::env::var("COLLIE_CATALOG_HIDDEN_BLOCK")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("CATALOG_PTY_READY"))
    })?;
    let original = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Original Rex terminal")?;
    let echoed = |s: &State, marker: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == original && frame.contents().contains(marker))
    };
    let request = |rt: &mut Runtime<State>| -> Result<()> {
        tap(rt, "show-finder")?;
        rt.paste("Minimized fixture shell");
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        wait(rt, |_| root.join("layer-reply-held").is_file())
            .context("The relay must hold Rex's successful layer restore reply")
    };
    let visible = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .flat_map(|space| &space.windows)
            .any(|window| window.visible_layout_for(&hidden).is_some())
    };
    let focus_original = |rt: &mut Runtime<State>| -> Result<()> {
        let ([x, y, width, height], _) = rt.presented("terminal").context("Original pane")?;
        let (x, y) = (x + width * 0.85, y + height * 0.82);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        step(rt);
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&original),
            "The original pane's uncovered area must keep its focus."
        );
        Ok(())
    };
    std::fs::write(root.join("catalog-fault"), "layer-input")?;
    request(rt)?;
    focus_original(rt)?;
    let start = Instant::now();
    rt.paste("KEPT_INPUT_BEFORE_RESTORE_REPLY");
    wait_for(rt, Duration::from_secs(1), false, |s| {
        echoed(s, "KEPT_INPUT_BEFORE_RESTORE_REPLY")
    })
    .context("The original Rex terminal must echo input while the restore reply is held")?;
    println!(
        "PASS original terminal received input in {:.1} ms while the restore reply was held",
        start.elapsed().as_secs_f64() * 1000.0
    );
    std::fs::write(root.join("layer-reply-release"), b"")?;
    wait(rt, visible)?;
    rt.paste("KEPT_INPUT_AFTER_RESTORE_REPLY");
    wait(rt, |s| echoed(s, "KEPT_INPUT_AFTER_RESTORE_REPLY"))?;
    screenshot(rt, &dir.join("floating-restore-background-input.png"))?;
    println!("PASS the completed layer restore leaves the intentionally refocused terminal active");

    let layer = rt
        .state
        .snapshot
        .sessions
        .iter()
        .flat_map(|space| &space.windows)
        .flat_map(|window| window.floating())
        .find(|(_, layout)| layout.contains(&hidden))
        .map(|(layer, _)| layer.to_owned())
        .context("Restored Rex layer")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut external = runtime.block_on(Backend::connect(
        root.join("rex.sock")
            .to_str()
            .context("Fixture socket path")?,
    ))?;
    runtime.block_on(external.set_floating_minimized(&original.session, &layer, true))?;
    wait(rt, |s| !visible(s)).context("External Rex minimization must reach Command")?;
    std::fs::remove_file(root.join("layer-reply-held"))?;
    std::fs::remove_file(root.join("layer-reply-release"))?;
    let epoch = rt.state.snapshot.connection_epoch;
    request(rt)?;
    open_diagnostics(rt)?;
    tap(rt, "connection-reconnect")?;
    wait_for(rt, Duration::from_secs(3), true, |s| {
        s.snapshot.connection_epoch != epoch
            && visible(s)
            && echoed(s, "KEPT_INPUT_AFTER_RESTORE_REPLY")
    })
    .context("Reconnect should keep the original terminal and observe the committed restore")?;
    tap(rt, "connection-close")?;
    focus_original(rt)?;
    rt.paste("KEPT_INPUT_AFTER_RECONNECT");
    wait(rt, |s| echoed(s, "KEPT_INPUT_AFTER_RECONNECT"))
        .context("The original terminal should receive input after reconnect")?;
    std::fs::write(root.join("layer-reply-release"), b"")?;
    ensure!(
        std::fs::read_to_string(root.join("layer-request-count"))?
            .lines()
            .count()
            == 2,
        "Reconnect replayed a pane restore request"
    );
    println!("PASS reconnect observes the accepted restore once and keeps the original terminal");
    Ok(())
}

fn prove_open_shell_during_input(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let new_space = mode == "new-space-input";
    let start_shell = |rt: &mut Runtime<State>| {
        if new_space {
            tap_sidebar_new(rt, "new-session")
        } else {
            tap(rt, "new-terminal")
        }
    };
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("CATALOG_PTY_READY"))
    })?;
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    let origin = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Original Rex terminal")?;
    let epoch = rt.state.snapshot.connection_epoch;
    let shell_count = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .flat_map(|space| &space.blocks)
            .filter(|block| block.terminal())
            .count()
    };
    let echoed = |s: &State, marker| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == origin && frame.contents().contains(marker))
    };
    ensure!(shell_count(&rt.state) == 1);
    let fault = root.join("catalog-fault");
    std::fs::write(&fault, mode)?;
    start_shell(rt)?;
    wait(rt, |_| root.join("shell-reply-held").is_file())
        .context("The relay must hold the exact shell creation reply")?;
    let before = Instant::now();
    tap(rt, "terminal")?;
    rt.paste("SHELL_OPEN_INPUT");
    wait_for(rt, Duration::from_millis(1400), false, |s| {
        s.pending_shell.is_some()
            && s.snapshot.connection_epoch == epoch
            && echoed(s, "SHELL_OPEN_INPUT")
    })
    .context("The original Rex terminal should accept input while the shell reply is held")?;
    println!(
        "An input echo arrived while {mode} was held in {:?}",
        before.elapsed()
    );
    std::fs::write(root.join("shell-reply-release"), b"")?;
    wait(rt, |s| s.pending_shell.is_none() && shell_count(s) == 2)?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&origin)
            && rt.state.snapshot.interactive
            && focused(rt, "terminal"),
        "Completing the shell action moved focus away from the terminal receiving input"
    );
    screenshot(rt, &dir.join(format!("{mode}-background.png")))?;
    std::fs::remove_file(fault)?;
    return_on(
        rt,
        if new_space {
            "new-session"
        } else {
            "new-terminal"
        },
    )?;
    wait(rt, |s| {
        s.pending_shell.is_none()
            && shell_count(s) == 3
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                s.snapshot.selected.as_ref() == Some(&frame.target)
                    && frame.target != origin
                    && (frame.target.session != origin.session) == new_space
            })
    })
    .context("Return on the focused creation button should open and focus exactly one shell")?;
    ensure!(
        focused(rt, "terminal"),
        "The newly opened shell did not receive focus"
    );
    rt.paste("printf 'SHELL_FOCUS_%s\\n' CONFIRMED");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target != origin && frame.contents().contains("SHELL_FOCUS_CONFIRMED")
        })
    })?;
    println!(
        "PASS {mode} leaves ongoing input in its original PTY and focuses a new shell when requested"
    );
    Ok(())
}

fn prove_split_focus_after_input(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("CATALOG_PTY_READY"))
    })?;
    let origin = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing original split pane")?;
    let in_origin = |s: &State, marker| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == origin && frame.contents().contains(marker))
    };
    std::fs::write(root.join("catalog-fault"), "split-input")?;
    tap_terminal_action(rt, "split-right")?;
    wait(rt, |_| root.join("split-reply-held").is_file())?;
    tap(rt, "terminal")?;
    let input_revision = rt.state.terminal_interaction_revision;
    let echo_started = Instant::now();
    rt.paste("SPLIT_ORIGINAL_BEFORE");
    wait(rt, |s| s.terminal_interaction_revision != input_revision)
        .context("The original pane should enqueue input while Rex holds the split reply")?;
    wait_for(rt, Duration::from_secs(1), false, |s| {
        in_origin(s, "SPLIT_ORIGINAL_BEFORE")
    })
    .context("The original Rex pane must echo input while the split reply is still held")?;
    println!(
        "PASS input reached the original Rex pane in {:.1} ms with a split reply held",
        echo_started.elapsed().as_secs_f64() * 1000.0,
    );
    std::fs::write(root.join("split-reply-release"), b"")?;
    let panes = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .find(|session| session.session_id == origin.session)
            .map(|session| {
                session
                    .blocks
                    .iter()
                    .filter(|block| block.terminal())
                    .count()
            })
            .unwrap_or(0)
    };
    wait(rt, |s| s.pending_shell.is_none() && panes(s) == 2)?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&origin),
        "The delayed split took focus after the original pane received input"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("terminal") && node.focused),
        "The original split pane lost keyboard focus"
    );
    rt.paste("SPLIT_ORIGINAL_AFTER");
    wait(rt, |s| in_origin(s, "SPLIT_ORIGINAL_AFTER"))?;
    screenshot(rt, &dir.join("split-background-input.png"))?;

    std::fs::remove_file(root.join("catalog-fault"))?;
    tap_terminal_action(rt, "split-down")?;
    wait(rt, |s| {
        s.pending_shell.is_none()
            && panes(s) == 3
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target != origin && s.snapshot.selected.as_ref() == Some(&frame.target)
            })
    })
    .context("An uninterrupted split should focus its new terminal")?;
    println!(
        "PASS a delayed split preserves input in its original pane and an uninterrupted split still takes focus"
    );

    let keep = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Selected split pane")?;
    let epoch = rt.state.snapshot.connection_epoch;
    std::fs::remove_file(root.join("split-reply-held"))?;
    std::fs::remove_file(root.join("split-reply-release"))?;
    std::fs::write(root.join("catalog-fault"), "split-input")?;
    tap_terminal_action(rt, "split-right")?;
    wait(rt, |_| root.join("split-reply-held").is_file())?;
    open_diagnostics(rt)?;
    tap(rt, "connection-reconnect")?;
    wait_for(rt, Duration::from_secs(3), true, |s| {
        s.snapshot.connection_epoch != epoch
            && s.pending_shell.is_none()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == keep)
    })
    .context("Reconnecting should recover the selected pane while the split reply is still held")?;
    tap(rt, "connection-close")?;
    tap(rt, "terminal")?;
    rt.paste("RexBack");
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == keep && frame.contents().contains("RexBack"))
    })?;
    std::fs::write(root.join("split-reply-release"), b"")?;
    std::fs::remove_file(root.join("catalog-fault"))?;
    wait(rt, |s| panes(s) == 4)?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&keep) && rt.state.pending_shell.is_none(),
        "A split whose reply crossed a reconnect must stay in the background without being replayed"
    );
    println!(
        "PASS reconnect keeps the original pane interactive and observes the single accepted split"
    );
    Ok(())
}

fn prove_control_recovery(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::worker::{Command, InputRequirement};

    let root = std::path::PathBuf::from(std::env::var("COLLIE_CATALOG_ROOT")?);
    let contains = |s: &State, text: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(text))
    };
    wait(rt, |s| contains(s, "CATALOG_PTY_READY"))?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing terminal")?;
    let epoch = rt.state.snapshot.connection_epoch;
    std::fs::write(root.join("catalog-fault"), "mutation")?;
    if rt.find("rename-space").is_none() {
        tap(rt, "toggle-inspector")?;
    }
    tap(rt, "rename-space")?;
    rt.paste("Mutation reached Rex");
    rt.key(Key::Enter.into());
    wait(rt, |_| root.join("mutation-interrupted").exists())?;
    rt.update(|s, _| {
        s.send(Command::Input(
            target.clone(),
            json!({"type":"paste","payload":{"text":"STALE_BEFORE_RECONNECT\r\n"}}).into(),
            epoch,
            InputRequirement::Frame,
        ));
    });
    let started = Instant::now();
    loop {
        step(rt);
        ensure!(
            !contains(&rt.state, "STALE_BEFORE_RECONNECT"),
            "Input was sent on the ordered connection after the previous mutation timed out"
        );
        if rt.state.snapshot.connection_epoch != epoch
            && matches!(rt.state.snapshot.connection, Connection::Online(_))
            && rt.state.snapshot.selected.as_ref() == Some(&target)
            && contains(&rt.state, "CATALOG_PTY_READY")
            && rt
                .state
                .snapshot
                .sessions
                .iter()
                .any(|space| space.label == "Mutation reached Rex")
        {
            break;
        }
        ensure!(
            started.elapsed() < Duration::from_secs(16),
            "The control request timed out without a healthy reconnect to the original terminal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    tap(rt, "rename-cancel")?;
    tap(rt, "terminal")?;
    rt.paste("FRESH_AFTER_RECONNECT\r\n");
    wait(rt, |s| contains(s, "FRESH_AFTER_RECONNECT"))?;
    ensure!(
        !contains(&rt.state, "STALE_BEFORE_RECONNECT"),
        "The worker replayed input across a failed connection epoch"
    );
    screenshot(rt, &dir.join("control-reconnect-after-mutation.png"))?;
    println!(
        "PASS: an uncertain mutation reply reconnected control without replaying the mutation or queued input"
    );
    Ok(())
}

fn prove_hq_reads(rt: &mut Runtime<State>, dir: &Path, gate: &Path) -> Result<()> {
    wait(rt, |s| {
        s.attention_loaded
            && s.hq_error.is_none()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("BUNDLE_TERMINAL_READY"))
    })?;
    let terminal = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("HQ timing fixture terminal")?;
    let epoch = rt.state.snapshot.connection_epoch;
    let status = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("connection-details"))
            .and_then(|node| node.label)
            .unwrap_or_default()
    };
    let controls = |rt: &Runtime<State>| {
        ["show-today", "show-review", "show-epic", "toggle-inspector"].map(|key| rt.find(key))
    };
    let connected = controls(rt);
    // Selecting a workspace restyles its tab but never resizes it, so no tab moves.
    for key in ["show-today", "show-review", "show-epic"] {
        return_on(rt, key)?;
        ensure!(
            match key {
                "show-today" => rt.state.today.open,
                "show-review" => rt.state.review.open,
                _ => rt.state.epic.open,
            },
            "Return should open the focused workspace tab {key}"
        );
        ensure!(
            controls(rt)[..3] == connected[..3],
            "Selecting {key} moved the workspace tabs"
        );
    }
    return_on(rt, "workspace-command")?;
    ensure!(
        controls(rt) == connected && crate::command_ui::showing_shell_workspace(&rt.state),
        "Returning to Command moved the workspace controls"
    );
    let input = rt.state.terminal_interaction_revision;
    for (button, field) in [
        ("show-finder", "finder-input"),
        ("show-shortcuts", "shortcut-filter"),
    ] {
        return_on(rt, button)?;
        ensure!(
            focused(rt, field),
            "Return on {button} should focus {field}"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find(field).is_none());
    }
    for key in ["toggle-sidebar", "toggle-inspector"] {
        let before = (
            rt.state.command.sidebar_visible(),
            rt.state.command.inspector(),
        );
        return_on(rt, key)?;
        ensure!(
            before
                != (
                    rt.state.command.sidebar_visible(),
                    rt.state.command.inspector()
                )
        );
        return_on(rt, key)?;
        ensure!(
            before
                == (
                    rt.state.command.sidebar_visible(),
                    rt.state.command.inspector()
                )
        );
    }
    let mut panels = app_chord('\\');
    panels.mods.alt = true;
    rt.key(panels);
    step(rt);
    ensure!(crate::command_ui::pane_sizes::side_panels_hidden(&rt.state));
    return_on(rt, "show-command-panels")?;
    ensure!(!crate::command_ui::pane_sizes::side_panels_hidden(
        &rt.state
    ));
    ensure!(
        rt.state.terminal_interaction_revision == input
            && rt.state.snapshot.selected.as_ref() == Some(&terminal)
    );
    println!(
        "PASS Return activates workspace tabs, Finder, Shortcuts and panels without moving or typing in the terminal"
    );
    for _ in 0..3 {
        std::fs::write(gate, "once")?;
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            step(rt);
            ensure!(
                status(rt).starts_with("Connected.") && rt.state.hq_error.is_none(),
                "One failed HQ poll changed the visible connection state: {:?}",
                rt.state.hq_error
            );
            ensure!(
                controls(rt) == connected,
                "One HQ poll moved the workspace controls"
            );
            if std::fs::read_to_string(gate)? == "recovered" {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "The fixture did not serve a failing HQ read and a healthy read"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    screenshot(rt, &dir.join("hq-after-single-miss.png"))?;
    std::fs::write(gate, "sustained")?;
    wait(rt, |s| s.hq_error.is_some())?;
    ensure!(status(rt).starts_with("HQ recovering.") && controls(rt) == connected);
    command(rt, "HQ_POLL_OUTAGE_INPUT")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == terminal && frame.contents().contains("HQ_POLL_OUTAGE_INPUT")
        })
    })?;
    screenshot(rt, &dir.join("hq-sustained-outage.png"))?;
    std::fs::write(gate, "ready")?;
    wait(rt, |s| s.hq_error.is_none())?;
    ensure!(
        status(rt).starts_with("Connected.")
            && rt.state.snapshot.connection_epoch == epoch
            && rt.state.snapshot.selected.as_ref() == Some(&terminal)
    );
    println!(
        "PASS three isolated HQ read failures kept Command stable, a sustained outage was visible, and Rex input stayed live"
    );
    Ok(())
}

fn prove_ssh_bundle(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let start = Instant::now();
    if mode == "untrusted" {
        while start.elapsed() < Duration::from_secs(9) {
            step(rt);
            if let Connection::Offline(error) = &rt.state.snapshot.connection {
                ensure!(
                    error.to_lowercase().contains("host key"),
                    "Expected an SSH host key error: {error}"
                );
                ensure!(
                    rt.state.worker.is_none(),
                    "Collie started a Rex connection through an untrusted SSH host"
                );
                println!("PASS: the bundle respects SSH host key trust and surfaces the failure");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        anyhow::bail!("A connection to an untrusted SSH host should have failed");
    }
    let ready = |s: &State| {
        matches!(s.snapshot.connection, Connection::Online(_))
            && s.ssh_error.is_none()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.contents().contains("BUNDLE_TERMINAL_READY"))
            && if mode == "terminal-only" {
                s.hq_worker.is_none()
            } else {
                s.hq_worker.is_some() && s.hq_error.is_none() && s.attention_loaded
            }
    };
    let expected_peer = std::env::var("COLLIE_BUNDLE_SSH_EXPECT_SPLIT").ok();
    wait(rt, |s| {
        ready(s)
            && expected_peer.as_ref().is_none_or(|peer| {
                crate::command_ui::split::visible(s)
                    && s.snapshot
                        .split_panes
                        .iter()
                        .any(|(target, frame)| &target.block == peer && frame.is_ok())
                    && s.snapshot
                        .frame
                        .as_ref()
                        .is_some_and(|frame| (frame.columns, frame.height()) == s.terminal_size)
            })
    })
    .context("Bundled SSH connection and terminal layout")?;
    prove_connection_details(rt, dir, mode != "terminal-only")?;
    let primary = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No terminal over the SSH forward")?;
    let report = std::env::var("COLLIE_BUNDLE_SSH_REPORT").ok();
    if let Some(id) = &report {
        prove_forwarded_report(&rt.state, &primary, id)?;
    }
    let peer = std::env::var("COLLIE_BUNDLE_SSH_PEER")
        .ok()
        .map(|block| collie::backend::Target {
            session: primary.session.clone(),
            block,
        });
    if let Some(peer) = &peer {
        prove_ssh_peer_before_drop(rt, dir, peer)?;
    }
    let target = peer.as_ref().unwrap_or(&primary);
    let epoch = rt.state.snapshot.connection_epoch;
    let socket = rt
        .state
        .bundle_tunnel
        .as_ref()
        .and_then(|tunnel| tunnel.socket())
        .context("No SSH socket")?;
    std::fs::write(dir.join("ssh-ready"), socket)?;
    if mode == "restart" {
        let deadline = Instant::now() + Duration::from_secs(14);
        loop {
            step(rt);
            if ready(&rt.state)
                && rt.state.snapshot.connection_epoch > epoch
                && rt
                    .state
                    .bundle_tunnel
                    .as_ref()
                    .is_some_and(|tunnel| tunnel.generation >= 2)
                && rt.state.snapshot.selected.as_ref() == Some(target)
            {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "A direct SSH bundle did not reconnect to the same live terminal and HQ"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    command(rt, "TERMINAL_ON_BUNDLE_SSH")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == target && frame.contents().contains("TERMINAL_ON_BUNDLE_SSH")
        })
    })?;
    if let Some(peer) = &peer {
        prove_ssh_peer_after_drop(rt, dir, peer, &primary)?;
    }
    if let Some(id) = &report {
        if rt.state.snapshot.selected.as_ref() != Some(&primary) {
            rt.update(|s, tx| s.open_terminal(&primary, tx));
            wait(rt, |s| {
                s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.target == primary)
            })?;
        }
        prove_forwarded_report(&rt.state, &primary, id)?;
        println!(
            "PASS the same remote task report resolves and loads through the replaced SSH forward"
        );
    }
    println!(
        "PASS: bundled SSH {mode} uses the same live Rex session and preserves terminal input"
    );
    Ok(())
}

fn prove_forwarded_report(s: &State, target: &collie::backend::Target, id: &str) -> Result<()> {
    use crate::reports::{Binding, Source};

    let binding = Binding {
        target: target.clone(),
        id: id.into(),
    };
    ensure!(
        binding.current(s),
        "The SSH report lost its exact task binding"
    );
    let Source::Published { url, .. } = Source::current(s, target, id) else {
        anyhow::bail!("The SSH report did not resolve through HQ");
    };
    let address: ureq::http::Uri = url.parse()?;
    ensure!(
        address.host() == Some("127.0.0.1")
            && address.path() == format!("/reports/{id}/index.html"),
        "The report must use the active private loopback forward"
    );
    let mut response = ureq::get(&url).call()?;
    ensure!(
        response
            .headers()
            .get("Content-Type")
            .is_some_and(|value| value == "text/html")
            && response
                .body_mut()
                .read_to_string()?
                .contains("COLLIE_SSH_REPORT_FIXTURE"),
        "The forwarded report did not return its HTML"
    );
    Ok(())
}

fn prove_ssh_peer_before_drop(
    rt: &mut Runtime<State>,
    dir: &Path,
    peer: &collie::backend::Target,
) -> Result<()> {
    wait(rt, |s| {
        s.snapshot.split_panes.get(peer).is_some_and(|output| {
            output
                .as_ref()
                .is_ok_and(|frame| frame.contents().contains("BUNDLE_TERMINAL_READY_PEER"))
        })
    })
    .context("The passive peer did not stream through the SSH bundle")?;
    let (x, y) = rt
        .find(&format!("split-output/{}-viewport", peer.block))
        .context("Missing SSH peer pane")?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(peer) && rt.state.snapshot.frame.is_none(),
        "The SSH peer must be selected before its active snapshot arrives"
    );
    rt.key(Key::Text("S".into()).into());
    rt.paste("SH_PEER_BEFORE_DROP");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == peer && frame.contents().contains("SSH_PEER_BEFORE_DROP")
        })
    })
    .context("First key or paste disappeared while attaching to the SSH peer")?;
    tap_terminal_action(rt, "pane-zoom")?;
    wait(rt, |s| s.snapshot.split_panes.is_empty())?;
    ensure!(
        rt.find("rex-window-panes").is_none(),
        "SSH peer did not zoom"
    );
    screenshot(rt, &dir.join("split-before-ssh-drop.png"))
}

fn prove_ssh_peer_after_drop(
    rt: &mut Runtime<State>,
    dir: &Path,
    peer: &collie::backend::Target,
    primary: &collie::backend::Target,
) -> Result<()> {
    // Terminal output recovers on its own connection, ahead of the catalog
    // that supplies the restored window's split controls.
    let retained = |s: &State| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == peer && frame.logical_contents().contains("SSH_PEER_BEFORE_DROP")
        })
    };
    ensure!(
        retained(&rt.state) && rt.find("rex-window-panes").is_none(),
        "SSH recovery did not retain the selected peer and its output"
    );
    wait(rt, crate::command_ui::split::visible)
        .context("Wait for the recovered Rex window's layout metadata")?;
    ensure!(
        retained(&rt.state)
            && rt.find("rex-window-panes").is_none()
            && rt.state.snapshot.split_panes.is_empty(),
        "Restoring the Rex layout metadata changed the zoomed pane or its output"
    );
    tap(rt, "pane-zoom").context("Show panes after the SSH catalog recovers")?;
    wait(rt, |s| {
        s.snapshot.split_panes.get(primary).is_some_and(|output| {
            output.as_ref().is_ok_and(|frame| {
                frame.contents().contains("BUNDLE_TERMINAL_READY")
                    && !frame.contents().contains("SSH_PEER_BEFORE_DROP")
                    && !frame.contents().contains("TERMINAL_ON_BUNDLE_SSH")
            })
        })
    })
    .context("Restoring the split did not reattach only the original primary stream")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(peer)
            && rt.find(&format!("split-pane/{}", primary.block)).is_some()
            && rt.find(&format!("split-pane/{}", peer.block)).is_some(),
        "Restoring the SSH split moved focus or hid an original pane"
    );
    screenshot(rt, &dir.join("split-after-ssh-reconnect.png"))?;
    println!(
        "PASS SSH recovery preserves the active zoomed pane, prior output, and separate peer streams"
    );
    Ok(())
}

fn prove_connection_details(rt: &mut Runtime<State>, dir: &Path, hq: bool) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let before = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No terminal to identify")?;
    let geometry = rt.state.terminal_size;
    if !hq {
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.text.as_deref() == Some("Terminal only"))
                && rt.find("show-review").is_none(),
            "A deliberately terminal-only profile should identify itself"
        );
    }
    open_diagnostics(rt)?;
    ensure!(
        rt.find("connection-dialog").is_some(),
        "Connection details did not open"
    );
    tap(rt, "connection-copy")?;
    let copied = clipboard.text().context("No copied connection details")?;
    let expected = if hq {
        "HQ: Connected"
    } else {
        "HQ: Terminal only"
    };
    ensure!(
        copied
            .lines()
            .any(|line| line.strip_prefix("Collie: ") == Some(crate::CLIENT_VERSION))
            && copied.contains("SSH destination: fixture")
            && copied.contains("Host Rex socket:")
            && copied.contains(expected)
            && copied.contains(&before.block)
            && copied.contains(&before.session),
        "The details did not identify the actual SSH host, HQ, and selected Rex terminal"
    );
    if hq {
        ensure!(
            copied.contains("Attention: Last read"),
            "Connection details did not show the last successful HQ attention read"
        );
    }
    ensure!(
        !copied.contains(&"a".repeat(64))
            && !copied.contains("fixture token")
            && !copied.contains("OpenSSH restart"),
        "Connection details exposed credential data or identity configuration paths"
    );
    screenshot(rt, &dir.join("connection-details.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("connection-dialog").is_none(),
        "Escape left the connection details dialog open"
    );
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&before),
        "Closing connection details changed the selected Rex terminal"
    );
    let current_geometry = rt.state.terminal_size;
    ensure!(
        current_geometry == geometry,
        "The terminal grid changed across the connection details dialog: {geometry:?} -> {current_geometry:?}"
    );
    Ok(())
}

fn prove_agent_rename(rt: &mut Runtime<State>, dir: &Path, draft: &str) -> Result<()> {
    let (id, name) = draft.split_once(',').context("Missing task name fixture")?;
    wait(rt, |s| s.tracked_agent(id).is_some())?;
    let agent = rt.state.tracked_agent(id).context("No tracked task")?;
    let task_row = format!("block/{}", agent.target.block);
    let archived = agent.archived_at.is_some();
    if archived {
        select_inspector_panel(rt, "inspector-archive")?;
        tap(rt, &format!("agent-rename/{id}"))?;
    } else {
        tap(rt, &task_row)?;
        if std::env::var_os("COLLIE_TEST_PREFIX_RENAME").is_some() {
            let old_name = rt
                .state
                .tracked_agent(id)
                .context("No selected task")?
                .title
                .clone();
            tap(rt, "show-shortcuts")?;
            tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
            tap(rt, "close-shortcuts")?;
            open_prefix_rename(rt, "terminal", &old_name)?;
        } else {
            tap_terminal_action(rt, "rename-agent")?;
        }
    }
    let target = rt.state.snapshot.selected.clone();
    rt.paste(name);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.tracked_agent(id).is_some_and(|agent| agent.title == name)
    })?;
    ensure!(
        rt.state.snapshot.selected == target && rt.find("rename-dialog").is_none(),
        "Renaming redirected the terminal or left the dialog open"
    );
    if !archived {
        ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some(&task_row)
            && el.label.as_deref() == Some(name)), "The renamed task is missing from Command");
    }
    screenshot(rt, &dir.join("task-renamed.png"))?;
    println!("PASS: Collie renames a tracked task without moving its terminal");
    Ok(())
}

pub(super) fn open_prefix_rename(
    rt: &mut Runtime<State>,
    terminal: &str,
    text: &str,
) -> Result<()> {
    tap(rt, terminal)?;
    rt.key(terminal_prefix_chord());
    step(rt);
    let comma: rune::KeyEvent = Key::Text(",".into()).into();
    rt.key(comma.clone());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("rename-value") && node.focused),
        "Ctrl-A comma did not focus the exact terminal's rename field"
    );
    rt.repeat_key(comma);
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("rename-value")
                && node.text.as_deref() == Some(text)),
        "A held comma replaced the selected name"
    );
    Ok(())
}

fn prove_agent_delegation(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        target: collie::backend::Target,
        gate: PathBuf,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let target = &fixture.target;
    let current = |expected: Option<(u32, u32)>| {
        move |s: &State| {
            s.attention.agents.iter().any(|agent| {
                agent.target == *target
                    && agent.phase == collie::hq::AgentPhase::Working
                    && agent.delegation.as_ref().map(|d| (d.started, d.returned)) == expected
            })
        }
    };
    wait(
        rt,
        current(Some((2, 0))),
    )?;
    rt.update(|s, tx| s.open_terminal(target, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == *target)
    })?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    laptop_scale(rt, true);
    let key = format!("task-attention/{}", target.block);
    let shows = |rt: &Runtime<State>, expected: &str| {
        rt.elements().iter().any(|element| {
            element.key.as_deref() == Some(key.as_str())
                && element.text.as_deref() == Some(expected)
                && !element.text_cut
        })
    };
    ensure!(shows(rt, "2 subagents delegated"));
    visible_controls(rt, &[&key])?;
    std::fs::write(fixture.gate.with_extension("started"), "")?;
    wait(
        rt,
        current(Some((2, 1))),
    )?;
    ensure!(
        rt.state.attention.agents.iter().any(|agent| {
            &agent.target == target && agent.delegation.as_ref().is_some_and(|d| {
                d.children.len() == 2 && d.children.iter().filter(|child| child.returned == 1).count() == 1
            })
        }), "Missing child identities or individual return status"
    );
    screenshot(rt, &dir.join("command-codex-delegation-125.png"))?;
    let current_row = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(&key));
    ensure!(
        shows(rt, "1/2 agents back"),
        "The delegated count is missing or clipped: {:?}",
        current_row.map(|row| (row.text, row.rect, row.text_size, row.text_cut))
    );
    visible_controls(rt, &[&key])?;
    rt.set_viewport((1420.0, 800.0), 1.0);
    for _ in 0..18 { step(rt); }
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    for _ in 0..18 { step(rt); }
    screenshot(rt, &dir.join("command-codex-children-125.png"))?;
    visible_controls(rt, &["attention-team", "attention-child/0", "attention-child/1"])?;
    std::fs::write(fixture.gate.with_extension("returned"), "")?;
    wait(rt, current(None))?;
    ensure!(
        !shows(rt, "1/2 agents back") && rt.find("attention-team").is_none()
            && rt.state.snapshot.selected.as_ref() == Some(target),
        "A new root turn should reset delegation without switching terminals"
    );
    println!(
        "PASS the Codex sidebar reports delegated children and returns without moving the root terminal"
    );
    Ok(())
}

fn prove_agent_activity(rt: &mut Runtime<State>, dir: &Path, id: &str) -> Result<()> {
    use collie::hq::AgentPhase;

    fn agent<'a>(state: &'a State, id: &str) -> Option<&'a collie::hq::Agent> {
        state.attention.agents.iter().find(|agent| agent.id == id)
    }

    wait(rt, |s| {
        agent(s, id).is_some_and(|agent| agent.phase == AgentPhase::Done)
    })?;
    let target = agent(&rt.state, id)
        .context("Missing completed task")?
        .target
        .clone();
    screenshot(rt, &dir.join("new-reply.png"))?;
    ensure!(
        agent(&rt.state, id).is_some_and(|agent| agent.phase == AgentPhase::Done),
        "Passive layout dismissed an agent reply"
    );
    tap(rt, &format!("block/{}", target.block))?;
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&target)
            && agent(s, id).is_some_and(|agent| agent.phase == AgentPhase::Idle)
    })?;
    ensure!(
        rt.find("agent-phase").is_none(),
        "The Activity inspector should leave the agent's status to its sidebar row"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("standing-summary")
                && el.text.as_deref() == Some("A finished fixture reply is visible in Activity."))
            && rt
                .elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("standing-heading")
                    && el.text.as_deref() == Some("Last reply"))
            && rt.find("standing-updated").is_some(),
        "The selected agent’s latest reply is missing its preview or source"
    );
    ensure!(
        rt.elements().iter().any(|el| el
            .label
            .as_deref()
            .is_some_and(|name| name.starts_with("Reply question from ")))
            && rt.elements().iter().any(
                |el| el.text.as_deref() == Some("Should the changes go to the fixture branch?")
            ),
        "Activity did not show the open question from the selected reply"
    );
    screenshot(rt, &dir.join("acknowledged.png"))?;
    println!("PASS: clicking an agent task acknowledges the completed reply");
    Ok(())
}

fn prove_worktree(rt: &mut Runtime<State>, dir: &Path, blocks: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        linked: String,
        linked_path: String,
        other_panes: [String; 2],
        plain: String,
        spare: String,
        conflict: String,
        conflicted_file: String,
        #[serde(flatten)]
        review: branch_review::Fixture,
    }
    let Fixture {
        linked,
        linked_path,
        other_panes,
        plain,
        spare,
        conflict,
        conflicted_file,
        review,
    } = serde_json::from_str(blocks).context("Worktree proof terminal IDs and paths")?;
    fn expect_element(rt: &mut Runtime<State>, key: &str) -> Result<()> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(7) {
            step(rt);
            if rt.find(key).is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        anyhow::bail!("The Git inspector did not show {key}");
    }
    if let Ok(mode) = std::env::var("COLLIE_TEST_INSPECTOR_REOPEN") {
        if mode == "terminal-only" {
            expect_element(rt, "inspector-activity-scroll")?;
            ensure!(rt.find("inspector-git").is_none(), "Git tab requires HQ");
        } else {
            expect_element(rt, "inspector-git-scroll")?;
        }
        println!("PASS a fresh Collie process restores the inspector view for {mode}");
        return Ok(());
    }
    expect_element(rt, "inspector-panel-picker")?;
    let before = rt.state.snapshot.selected.clone();
    select_inspector_panel(rt, "inspector-activity")?;
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|item| item.focused && item.key.as_deref() == Some(key))
    };
    let heading = rt.presented("attention-heading");
    tap(rt, "inspector-panel-picker")?;
    visible_controls(
        rt,
        &[
            "inspector-option/inspector-archive",
            "inspector-option/inspector-git",
        ],
    )?;
    ensure!(
        rt.presented("attention-heading") == heading
            && rt.find("inspector-archive").is_none()
            && rt.find("inspector-git").is_none(),
        "Choosing an inspector panel should leave the active heading in place"
    );
    rt.update(|_, tx| tx.focus("inspector-option/inspector-activity", true));
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, "inspector-panel-picker") && rt.find("inspector-git").is_none(),
        "Escape must close the inspector panel picker and return keyboard focus"
    );
    select_inspector_panel(rt, "inspector-activity")?;
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        focused(rt, "inspector-git"),
        "End did not select the last inspector tab"
    );
    ensure!(
        rt.state.snapshot.selected == before,
        "Inspector tab selection changed the terminal"
    );
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        focused(rt, "inspector-archive"),
        "Left did not select the previous inspector tab"
    );
    rt.key(Key::Right.into());
    step(rt);
    ensure!(focused(rt, "inspector-git"), "Right did not return to Git");
    tap(rt, "toggle-inspector")?;
    tap(rt, "toggle-inspector")?;
    expect_element(rt, "inspector-git-scroll")?;
    expect_element(rt, "git-change/renamed file.txt")?;
    let original = rt.state.snapshot.selected.clone();
    let original_sidebar = rt.state.command.sidebar_visible();
    let changed_file = "git-change/renamed file.txt";
    for sidebar in [true, false] {
        if rt.state.command.sidebar_visible() != sidebar {
            tap(rt, "toggle-sidebar")?;
        }
        rt.update(|_, tx| tx.focus(changed_file, true));
        step(rt);
        ensure!(
            focused(rt, changed_file),
            "The Git change should accept focus"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            command_exit_focus(rt, sidebar)
                && rt.state.snapshot.selected == original
                && rt.find("inspector-git-scroll").is_some(),
            "Escape did not leave the nested Git control for the active workspace"
        );
    }
    if rt.state.command.sidebar_visible() != original_sidebar {
        tap(rt, "toggle-sidebar")?;
    }
    ensure!(
        rt.find("git-change-summary").is_some() && rt.find("git-change/unstaged.txt").is_some(),
        "Git Inspector hid local changes in the active checkout"
    );
    if std::env::var_os("COLLIE_TEST_GIT_TOUCH").is_some() {
        let viewport = rt.window_viewport();
        rt.set_viewport((390.0, 760.0), 1.0);
        step(rt);
        tap(rt, "mobile-details")?;
        let field = "git-file-search-input";
        let file = "git-change/unstaged.txt";
        for key in ["git-refresh", "git-staged-diff", "git-unstaged-diff", "git-file-search-open"] {
            let (bounds, _) = rt.presented(key).context("Git Details drawer action")?;
            ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
                "{key} needs a full touch target in Git Details: {bounds:?}");
        }
        tap(rt, "git-file-search-open")?;
        rt.set_keyboard_inset(410.0);
        step(rt);
        ensure!(focused(rt, field));
        rt.ime(rune::Ime::Commit("unstaged".into()));
        expect_element(rt, file)?;
        visible_controls(rt, &[field, file, "git-file-search-close"])?;
        for key in [field, file, "git-file-search-close"] {
            let (bounds, _) = rt.presented(key).context("Git Details search control")?;
            ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
                "{key} needs a full touch target while searching above the keyboard: {bounds:?}");
        }
        screenshot(rt, &dir.join("git-details-touch-keyboard.png"))?;
        rt.set_keyboard_inset(0.0);
        step(rt);
        crate::proof::android_back(rt);
        ensure!(rt.find(field).is_none() && rt.state.compact_drawer == Some(crate::ui::Drawer::Details),
            "Back should leave Git Details open after clearing the search");
        tap(rt, "close-compact-drawer")?;
        rt.set_viewport(viewport, 1.0);
        step(rt);
        ensure!(rt.state.snapshot.selected == original);
    }
    let added = review.checkout.join("Scheduled Git refresh.txt");
    let file_key = "git-untracked/Scheduled Git refresh.txt";
    std::fs::write(&added, "Created by the scheduled Git refresh fixture\n")?;
    ensure!(rt.find(file_key).is_none());
    rt.frame(16.0);
    expect_element(rt, file_key)?;
    std::fs::remove_file(added)?;
    rt.frame(16.0);
    let deadline = Instant::now() + Duration::from_secs(7);
    while rt.find(file_key).is_some() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.find(file_key).is_none() && rt.state.snapshot.selected == before,
        "The next scheduled Git refresh should remove the file and keep the same terminal"
    );
    println!("PASS the Git inspector refreshes on its deadline and keeps the terminal selected");
    let viewport = rt.window_viewport();
    laptop_scale(rt, true);
    ensure!((rt.zoom() - 1.25).abs() < 0.001);
    if rt.find("inspector-git-scroll").is_none() {
        tap(rt, "toggle-inspector")?;
    }
    expect_element(rt, "inspector-git-scroll")?;
    visible_controls(
        rt,
        &[
            "git-line-counts",
            "git-staged-diff",
            "git-unstaged-diff",
            "git-file-search-open",
        ],
    )?;
    return_on(rt, "git-file-search-open")?;
    ensure!(focused(rt, "git-file-search-input"));
    visible_controls(
        rt,
        &[
            "git-file-search-input",
            "git-branch",
            "git-change/renamed file.txt",
            "git-change/unstaged.txt",
            "git-untracked/odd\nname.txt",
        ],
    )?;
    ensure!(
        rt.find("git-compare").is_none() && rt.find("git-worktrees").is_none(),
        "Compact Git Find should leave room for matches by hiding checkout actions"
    );
    screenshot(rt, &dir.join("command-git-search-125.png"))?;
    let active_file =
        |rt: &Runtime<State>| search_highlight(rt, "git-file-search-input", "git-changed-files");
    ensure!(active_file(rt)?.is_none());
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(!rt.state.review.open && focused(rt, "git-file-search-input"));
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        active_file(rt)?.as_deref() == Some("git-change/renamed file.txt"),
        "Down in an empty Git search should highlight the staged rename"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "renamed file.txt" && file.old_path.is_some())
    })?;
    tap(rt, "review-back")?;
    ensure!(
        active_file(rt)?.as_deref() == Some("git-change/renamed file.txt"),
        "Back should restore the empty search and the exact staged rename"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(active_file(rt)?.as_deref() == Some("git-change/unstaged.txt"));
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "unstaged.txt")
    })?;
    tap(rt, "review-back")?;
    ensure!(
        active_file(rt)?.as_deref() == Some("git-change/unstaged.txt"),
        "Back should keep the unstaged file active in the empty search"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, "git-file-search-open")
            && rt.find("git-compare").is_some()
            && rt.find("git-worktrees").is_some()
            && rt.state.snapshot.selected == before,
        "Leaving changed-file search should return to its launcher in the same terminal"
    );
    println!("PASS the compact Git toolbar fits at 125% and restores keyboard focus after Find");
    let terminal = |rt: &Runtime<State>| {
        (
            rt.presented("terminal").map(|(rect, _)| rect),
            rt.state.terminal_size,
        )
    };
    let geometry = terminal(rt);
    ensure!(geometry.0.is_some());
    return_on(rt, "terminal-actions")?;
    return_on(rt, "close-terminal")?;
    visible_controls(rt, &["inspect-close", "confirm-close", "cancel-close"])?;
    ensure!(
        terminal(rt) == geometry,
        "Opening Close should preserve the terminal geometry"
    );
    rt.key(app_chord('k'));
    step(rt);
    ensure!(
        focused(rt, "cancel-close") && rt.find("finder-input").is_none(),
        "Workspace shortcuts should leave the close dialog and its safe focus in place"
    );
    screenshot(rt, &dir.join("command-close-checkout-125.png"))?;
    return_on(rt, "inspect-close")?;
    ensure!(
        rt.state
            .confirm_close
            .as_ref()
            .is_some_and(|close| close.assess),
        "Return on Check checkout should load the selected terminal's checkout"
    );
    ensure!(focused(rt, "cancel-close"));
    expect_element(rt, "close-checkout-path")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| { element.text.as_deref() == Some("3 files with uncommitted changes") })
    );
    ensure!(
        terminal(rt) == geometry,
        "Checking the checkout should preserve the terminal geometry"
    );
    screenshot(rt, &dir.join("command-close-assessment-125.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.state.confirm_close.is_none() && rt.state.snapshot.selected == before);
    ensure!(
        terminal(rt) == geometry,
        "Canceling Close should preserve the terminal geometry"
    );
    laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap(rt, "terminal")?;
    rt.key(app_chord('f'));
    step(rt);
    ensure!(focused(rt, "terminal-search-input"));
    rt.paste("exact checkout");
    step(rt);
    for key in ["terminal-search-input", "terminal-search-older"] {
        rt.update(|_, tx| tx.focus(key, true));
        step(rt);
        ensure!(focused(rt, key));
        rt.key(app_chord('\\'));
        step(rt);
        ensure!(
            focused(rt, "inspector-git")
                && rt.find("terminal-search-input").is_some()
                && rt.state.snapshot.selected == before,
            "Cycling panes from {key} should go to Git and leave terminal Find open"
        );
    }
    rt.update(|_, tx| tx.focus("terminal-search-input", true));
    step(rt);
    rt.key(app_chord('f'));
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("terminal-search-input")
                && node.edit_range == Some([0, "exact checkout".len()])
        }),
        "Cycling panes should preserve the terminal Find query"
    );
    rt.key(Key::Escape.into());
    step(rt);
    screenshot(rt, &dir.join("command-git-changes.png"))?;
    branch_review::prove(rt, dir, &review)?;
    expect_element(rt, "git-change/renamed file.txt")?;
    ensure!(
        rt.find("git-line-totals").is_none(),
        "Line counts should start hidden"
    );
    tap(rt, "git-line-counts")?;
    expect_element(rt, "git-line-totals")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.text.as_deref() == Some("+1"))
            && rt
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("No line changes"))
            && !rt
                .elements()
                .iter()
                .any(|element| matches!(element.text.as_deref(), Some("+0" | "−0"))),
        "Git Inspector should distinguish edited lines from a rename without line changes"
    );
    screenshot(rt, &dir.join("command-git-line-counts.png"))?;
    tap(rt, "git-line-counts")?;
    ensure!(
        rt.find("git-line-totals").is_none(),
        "The line counts did not hide"
    );
    rt.update(|_, tx| tx.focus("git-file-search-open", true));
    step(rt);
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focused(rt, "git-change/renamed file.txt"),
        "Tab should enter the changed files from Find files"
    );
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        focused(rt, "git-untracked/odd\nname.txt"),
        "End should select the last visible changed file"
    );
    rt.key(Key::Home.into());
    step(rt);
    ensure!(
        focused(rt, "git-change/renamed file.txt"),
        "Home should return to the first changed file"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "git-change/unstaged.txt"),
        "Down should focus the next changed file"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt, "git-change/renamed file.txt"),
        "Up should return to the first changed file"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.open,
        "Return on the focused changed file should open its patch"
    );
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "renamed file.txt")
    })?;
    ensure!(
        rt.state.review.open && rt.find("diff-files").is_none(),
        "The Git change did not open the staged rename in the native viewer"
    );
    println!(
        "PASS Tab enters changed files and arrow keys, Home, End, and Return reach the exact patch"
    );
    tap(rt, "diff-options")?;
    ensure!(
        rt.find("diff-open-editor").is_none(),
        "A staged patch must not offer to edit an index line"
    );
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|_, tx| tx.focus("diff-scroll", true));
    step(rt);
    rt.key(app_chord('/'));
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| node.text.as_deref() == Some("Git patch"))
            && !rt.elements().iter().any(|node| node.text.as_deref() == Some("Open the working-copy line in an editor")),
        "Shortcuts for a staged patch should explain Git navigation and omit the working-copy editor shortcut"
    );
    screenshot(rt, &dir.join("git-staged-shortcuts.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "local-diff-unstaged")?;
    expect_element(rt, "diff-scroll")?;
    ensure!(
        rt.elements().iter().any(|el| el
            .text
            .as_deref()
            .is_some_and(|line| line.contains("modified"))),
        "Unstaged changes did not display the changed line"
    );
    screenshot(rt, &dir.join("review-local-worktree-diff.png"))?;
    crate::review_ui::proof::local_refresh(rt, dir)?;
    tap(rt, "review-back")?;
    expect_element(rt, "git-change/renamed file.txt")?;
    tap(rt, "git-untracked/odd\nname.txt")?;
    expect_element(rt, "diff-scroll")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.text.as_deref() == Some("untracked")),
        "The new file did not show its contents in Review"
    );
    screenshot(rt, &dir.join("review-untracked-file.png"))?;
    let fixture_root = PathBuf::from(
        std::env::var_os("COLLIE_WORKTREE_EDITOR_PROOF").context("Git editor receipt folder")?,
    );
    let checkout = fixture_root.join("Main checkout");
    let file = checkout.join("odd\nname.txt");
    let origin = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Original Git terminal")?;
    rt.update(|_, tx| tx.focus("diff-scroll", true));
    step(rt);
    discover_shortcut(
        rt,
        "working-copy",
        "Open the working-copy line in an editor",
    )?;
    rt.key(Key::Down.into());
    step(rt);
    let original = std::fs::read(&file)?;
    std::fs::write(&file, b"changed since the patch loaded\n")?;
    rt.key(Key::Text("e".into()).into());
    let stale_message = expect_element(rt, "review-message");
    std::fs::write(&file, original)?;
    stale_message?;
    ensure!(
        rt.state.review.open
            && rt.state.snapshot.selected.as_ref() == Some(&origin)
            && rt.elements().iter().any(|row| {
                row.key.as_deref() == Some("review-message")
                    && row
                        .text
                        .as_deref()
                        .is_some_and(|text| text.contains("working-copy line changed"))
            }),
        "A stale working-copy line should explain the refresh and keep the current patch and terminal"
    );
    rt.key(Key::Text("e".into()).into());
    wait(rt, |s| {
        !s.review.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target.session == origin.session
                    && frame.target != origin
                    && frame.contents().contains("GIT_EDITOR_READY")
            })
    })
    .context("Open the focused working-copy line in a new editor tab in the same space")?;
    let editor = rt
        .state
        .snapshot
        .selected
        .as_ref()
        .context("Selected Rex editor")?;
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(
        fixture_root.join(format!("editor-{}.json", editor.block)),
    )?)?;
    ensure!(
        value
            == serde_json::json!({
                "argv": ["+1", "--", file.to_str().context("Editor fixture filename")?],
                "cwd": checkout.to_str().context("Editor fixture checkout")?,
            }),
        "The editor must receive the exact line and literal file path"
    );
    screenshot(rt, &dir.join("command-git-working-copy-editor.png"))?;
    tap(rt, &format!("block/{}", origin.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == origin)
    })?;
    expect_element(rt, "git-compare")?;
    ensure!(
        rt.state.hq_expected() && rt.find("command-agents-pane").is_none(),
        "An HQ-enabled sidebar with only shells should leave room for Spaces"
    );
    println!(
        "PASS Git opens the exact untracked working-copy line and keeps its original Rex terminal available"
    );
    tap(rt, "git-compare")?;
    expect_element(rt, "git-base/refs/remotes/origin/main")?;
    screenshot(rt, &dir.join("command-git-compare-picker.png"))?;
    rt.paste("origin main");
    step(rt);
    ensure!(
        rt.find("git-base/refs/heads/main").is_none(),
        "Branch picker ignored the remote name"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "committed-only.txt")
    })
    .context("The branch comparison opened the wrong patch")?;
    screenshot(rt, &dir.join("review-branch-diff.png"))?;
    branch_review::prove_head_refresh(rt, dir, &review)?;
    ensure!(
        rt.find("review-queue").is_none() && rt.find("review-agent-toggle").is_none(),
        "Local patches should leave the width for the diff when they open"
    );
    tap(rt, "review-queue-toggle")?;
    expect_element(rt, "review-queue")?;
    tap(rt, "review-queue-toggle")?;
    ensure!(
        rt.find("review-queue").is_none(),
        "Local diff could not hide the Review queue again"
    );
    tap(rt, "review-back")?;
    expect_element(rt, "git-change/renamed file.txt")?;
    tap(rt, "git-worktrees")?;
    let link = format!("git-worktree/{linked_path}");
    expect_element(rt, &link)?;
    screenshot(rt, &dir.join("command-git-worktrees.png"))?;
    tap(rt, &link)?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.block == linked)
    })
    .context("Worktree picker did not reuse the original linked terminal")?;
    expect_element(rt, "git-clean")?;
    ensure!(
        rt.find("git-change/renamed file.txt").is_none(),
        "The previous terminal’s Git state leaked into the linked worktree"
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| !s.command.inspector())?;
    tap(rt, "toggle-inspector")?;
    screenshot(rt, &dir.join("command-git-linked.png"))?;
    let linked_task = format!("block/{linked}");
    rt.update(|_, tx| tx.focus(&linked_task, true));
    step(rt);
    rt.key(Key::Text("x".into()).into());
    step(rt);
    tap(rt, "inspect-close")?;
    expect_element(rt, "close-checkout-path")?;
    let nodes = rt.elements();
    ensure!(
        nodes
            .iter()
            .any(|item| item.text.as_deref() == Some("Linked worktree · Detached HEAD"))
            && nodes.iter().any(|item| item.text.as_deref()
                == Some("Current commit is outside origin/main in local history"))
            && nodes
                .iter()
                .any(|item| item.key.as_deref() == Some("close-checkout-path")
                    && item.text.as_deref() == Some(&linked_path)),
        "The close preview did not show the linked checkout's branch status"
    );
    ensure!(
        nodes
            .iter()
            .any(|item| item.text.as_deref() == Some("Also open in 1 other Rex tab")),
        "Close checkout should count a split tab once and ignore a similarly named folder outside the worktree"
    );
    screenshot(rt, &dir.join("close-linked-worktree.png"))?;
    tap(rt, "cancel-close")?;
    ensure!(
        focused(rt, &linked_task)
            && rt
                .state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == linked)
    );
    let sibling_rows: Vec<_> = other_panes
        .iter()
        .map(|pane| format!("block/{pane}"))
        .filter(|key| rt.find(key).is_some())
        .collect();
    ensure!(
        sibling_rows.len() == 1
            && rt.elements().iter().any(|node| {
                node.key.as_ref() == sibling_rows.first()
                    && node.label.as_deref() == Some("Other panes in this checkout")
            }),
        "Spaces should show a single named tab for its two panes"
    );
    let sibling = &sibling_rows[0];
    tap(rt, sibling)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| other_panes.contains(&frame.target.block))
    })
    .with_context(|| {
        format!(
            "Spaces selected {:?} while opening split tab {other_panes:?}",
            rt.state.snapshot.selected
        )
    })?;
    let chosen = other_panes
        .iter()
        .find(|pane| {
            rt.state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| &target.block != *pane)
        })
        .context("No second pane in the sibling tab")?;
    expect_element(rt, &format!("split-pane/{chosen}"))?;
    screenshot(rt, &dir.join("command-plain-tab-sibling.png"))?;
    tap(rt, &format!("split-pane/{chosen}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target.block == chosen)
    })
    .with_context(|| {
        format!(
            "Clicking split pane {chosen} left {:?} selected",
            rt.state.snapshot.selected
        )
    })?;
    tap(rt, &linked_task)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == linked)
    })?;
    rt.update(|_, tx| tx.focus(sibling, true));
    step(rt);
    ensure!(
        focused(rt, sibling),
        "The grouped tab should be keyboard focusable"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target.block == chosen)
    })
    .context("Returning to a tab from Spaces should restore its last focused pane")?;
    tap(rt, &linked_task)?;
    expect_element(rt, "git-clean")?;
    screenshot(rt, &dir.join("command-plain-tabs.png"))?;
    println!(
        "PASS Spaces presents one named tab per window and restores its last focused split pane"
    );
    tap(rt, "git-worktrees")?;
    let spare_key = format!("git-worktree/{spare}");
    expect_element(rt, &spare_key)?;
    let count = rt.state.snapshot.sessions.len();
    tap(rt, &spare_key)?;
    wait(rt, |s| {
        s.snapshot.sessions.len() == count + 1
            && s.snapshot.selected.as_ref().is_some_and(|target| {
                s.command.workspace_path(&target.session) == Some(spare.as_str())
                    && s.snapshot.frame.is_some()
            })
    })?;
    expect_element(rt, "git-clean")?;
    ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some("git-branch") && el.text.as_deref() == Some("main")),
        "The new workspace did not open a shell in the chosen worktree");
    tap_terminal_action(rt, "close-terminal")?;
    tap(rt, "inspect-close")?;
    expect_element(rt, "close-checkout-path")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("Git worktree lock is set"))
            && rt
                .elements()
                .iter()
                .any(|item| item.text.as_deref() == Some("Current commit is in origin/main"))
    );
    tap(rt, "cancel-close")?;
    tap(rt, "git-worktrees")?;
    expect_element(rt, &link)?;
    tap(rt, &link)?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.block == linked)
    })?;
    ensure!(
        rt.state.snapshot.sessions.len() == count + 1,
        "Reopening a worktree created a duplicate shell"
    );
    tap(rt, &format!("block/{plain}"))?;
    expect_element(rt, "git-no-checkout")?;
    tap(rt, &format!("block/{conflict}"))?;
    let conflicted = format!("git-change/{conflicted_file}");
    expect_element(rt, &conflicted)?;
    tap(rt, &conflicted)?;
    expect_element(rt, "diff-scroll")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("<<<<<<< HEAD")),
        "The conflicted file did not show its merge markers"
    );
    for side in ["theirs", "base"] {
        tap(rt, &format!("local-conflict/{side}"))?;
        expect_element(rt, "diff-scroll")?;
        let title = format!("Working tree compared with {side}");
        ensure!(
            rt.elements()
                .iter()
                .any(|el| el.text.as_deref() == Some(&title)),
            "Review did not switch to the requested conflict side"
        );
    }
    screenshot(rt, &dir.join("review-conflict.png"))?;
    for (file, side, absence, line) in [
        (
            "deleted on main.txt",
            "ours",
            "Ours has no file",
            "incoming settings",
        ),
        (
            "deleted on incoming.txt",
            "theirs",
            "Theirs has no file",
            "local settings",
        ),
        ("new on both.txt", "base", "Base has no file", "new on main"),
    ] {
        tap(rt, "review-back")?;
        let card = format!("git-change/{file}");
        expect_element(rt, &card)?;
        rt.update(|_, tx| tx.scroll_into_view_in("inspector-git-scroll", &card));
        step(rt);
        tap(rt, &card)?;
        wait(rt, |s| {
            s.review.file().is_some_and(|active| active.path == file)
        })?;
        let control = format!("local-conflict/{side}");
        let title = format!("{absence} · Comparing with an empty file");
        let elements = rt.elements();
        ensure!(
            elements
                .iter()
                .any(|node| node.key.as_deref() == Some(&control)
                    && node.label.as_deref() == Some(absence))
                && elements
                    .iter()
                    .any(|node| node.text.as_deref() == Some(&title))
                && elements
                    .iter()
                    .any(|node| node.text.as_deref() == Some(line)),
            "Review must identify the missing {side} stage and show the working copy of {file}"
        );
        if side == "ours" {
            screenshot(rt, &dir.join("review-conflict-modify-delete.png"))?;
            tap(rt, "local-conflict/theirs")?;
            expect_element(rt, "diff-empty-conflict")?;
            ensure!(
                rt.elements().iter().any(|node| {
                    node.text.as_deref() == Some("The working copy matches this side.")
                }),
                "Review should explain why the existing side has an empty patch"
            );
        }
    }
    println!(
        "PASS Git opens the absent conflict stage and displays the working file, including modify/delete and add/add"
    );
    println!(
        "PASS: Git inspector opens native diffs, follows the active shell, and opens or reuses sibling worktrees"
    );
    Ok(())
}

fn prove_tracked_file(rt: &mut Runtime<State>, dir: &Path, block: &str) -> Result<()> {
    wait(rt, |s| s.snapshot.frame.is_some() && s.hq_worker.is_some())?;
    let found = |rt: &Runtime<State>, label: &str| {
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref().is_some_and(|text| text.contains(label)))
    };
    tap(rt, &format!("block/{block}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == block)
    })?;
    select_inspector_panel(rt, "inspector-git")?;
    let file = "git-change/small [proof].txt";
    let deadline = Instant::now() + Duration::from_secs(8);
    while rt.find(file).is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    tap(rt, file)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !found(rt, "small staged fixture")
        && !found(rt, "exceeds 8 MiB")
        && Instant::now() < deadline
    {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        found(rt, "small staged fixture") && rt.find("diff-file-1").is_none(),
        "A small file could not be opened independently of the oversized checkout patch"
    );
    screenshot(rt, &dir.join("review-selected-file.png"))?;
    tap(rt, "local-diff-file-other")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !found(rt, "small unstaged fixture") && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        found(rt, "small unstaged fixture") && rt.find("diff-file-1").is_none(),
        "Switching to working tree edits lost the selected file"
    );
    println!(
        "PASS a single tracked file opens and switches sides even when the full patch exceeds 8 MiB"
    );
    tap(rt, "review-back")?;
    let deadline = Instant::now() + Duration::from_secs(8);
    while rt.find(file).is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    let raw_path = "zz-releases/Łódź final\u{202e}.md";
    let tail = &format!("git-untracked/{raw_path}");
    let first = "git-untracked/extra/draft-000.md";
    ensure!(
        rt.find(tail).is_none() && rt.find(first).is_some(),
        "The proof requires a file beyond the visible status limit"
    );
    tap(rt, "git-file-search-open")?;
    rt.paste("draft-000");
    let marker = std::env::var("COLLIE_TEST_GIT_SEARCH_MARKER")?;
    wait(rt, |_| Path::new(&marker).is_file())?;
    for _ in 0.."draft-000".len() {
        rt.key(Key::Backspace.into());
    }
    rt.paste("łódź final");
    step(rt);
    let deadline = Instant::now() + Duration::from_secs(10);
    while rt.find(tail).is_none() && Instant::now() < deadline {
        ensure!(
            rt.find(first).is_none(),
            "An older search replaced the latest input"
        );
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.find(tail).is_some() && rt.find(first).is_none(),
        "Search did not find the last matching file beyond the normal status limit"
    );
    ensure!(
        rt.elements().iter().any(|entry| {
            entry.key.as_deref() == Some(tail.as_str())
                && entry.label.as_deref() == Some("zz-releases/Łódź final\\u{202e}.md · Untracked")
        }) && rt.elements().iter().any(|entry| {
            entry.text.as_deref() == Some("zz-releases/Łódź final\\u{202e}.md")
        }),
        "Changed files should display direction-changing characters without reordering the name"
    );
    screenshot(rt, &dir.join("command-git-find.png"))?;
    rt.key(Key::Enter.into());
    let deadline = Instant::now() + Duration::from_secs(8);
    while !found(rt, "found the release notes") && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        found(rt, "found the release notes")
            && rt
                .state
                .review
                .file()
                .is_some_and(|file| file.path == raw_path),
        "Return from file search opened the wrong patch"
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    crate::review_ui::proof::tap_patch_option(rt, "diff-copy-path")?;
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == raw_path),
        "Copy path should preserve the actual filename"
    );
    println!(
        "PASS Git finds a file beyond the first 120 changes and ignores a delayed older response"
    );
    tap(rt, "review-back")?;
    if rt.find("git-file-search-close").is_some() {
        rt.update(|_, tx| {
            tx.scroll_center_in_instant("inspector-git-scroll", "git-file-search-close")
        });
        step(rt);
        tap(rt, "git-file-search-close")?;
    }
    rt.update(|_, tx| tx.scroll_center_in_instant("inspector-git-scroll", "git-file-search-open"));
    step(rt);
    tap(rt, "git-file-search-open")?;
    rt.paste("draft-0");
    let selected = "extra/draft-025.md";
    let key = format!("git-untracked/{selected}");
    let deadline = Instant::now() + Duration::from_secs(8);
    while rt.find(&key).is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.find(&key).is_some(),
        "The broad query should include multiple matching files"
    );
    for _ in 0..26 {
        rt.key(Key::Down.into());
        step(rt);
    }
    let highlighted = |rt: &Runtime<State>, key: &str| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(key) && node.item_selected && node.visible[3] >= 20.0
        })
    };
    ensure!(
        highlighted(rt, &key),
        "The highlighted Git file should scroll into view"
    );
    let tree = rt.accessibility_json();
    let field = accessibility_node(&tree, "git-file-search-input")
        .context("The Git inspector should expose its search field")?;
    ensure!(
        field["controls"] == serde_json::json!(["git-changed-files"])
            && field["activeDescendant"] == key
            && focused(rt, "git-file-search-input"),
        "Git search should expose the exact highlighted change while keeping the search field focused"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(highlighted(rt, "git-untracked/extra/draft-024.md"));
    rt.key(Key::Down.into());
    step(rt);
    visible_controls(rt, &["git-file-search-input", &key])?;
    screenshot(rt, &dir.join("command-git-find-keyboard.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open && s.review.file().is_some())?;
    let opened = rt.state.review.file().map(|file| file.path.as_str());
    ensure!(
        opened == Some(selected),
        "Return selected {opened:?} instead of the match reached with Down"
    );
    println!("PASS Git search keeps its input in view and opens the exact keyboard-selected file");
    tap(rt, "review-back")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focused && node.key.as_deref() == Some("git-file-search-input") })
            && highlighted(rt, &key),
        "Back from a searched patch should restore the search and its selected result"
    );
    rt.key(Key::Down.into());
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.open && s.review.file().is_some())?;
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "extra/draft-026.md"),
        "Returning to search should let the keyboard open the very next exact file"
    );
    Ok(())
}

/// A task left while its report shows in Command shows the report again on return, and
/// one left on its terminal shows the terminal.
#[cfg(target_os = "macos")]
fn prove_report_stays_with_task(
    rt: &mut Runtime<State>,
    dir: &Path,
    first: &str,
    other: &str,
) -> Result<()> {
    let visit = |rt: &mut Runtime<State>, block: &str| -> Result<()> {
        tap(rt, &format!("block/{block}"))?;
        wait(rt, |s| {
            s.snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == block)
        })
    };
    let showing = |rt: &Runtime<State>| {
        rt.state
            .html
            .command_report_terminal()
            .map(|target| target.block.clone())
    };
    visit(rt, first)?;
    tap(rt, "show-terminal").ok();
    return_on(rt, "open-task-report")?;
    ensure!(
        showing(rt).as_deref() == Some(first),
        "Open task report should show the task's report"
    );
    visit(rt, other)?;
    ensure!(
        showing(rt).is_none(),
        "Another task should open on its terminal, not the report of the task left"
    );
    tap(rt, "open-task-report")?;
    ensure!(showing(rt).as_deref() == Some(other));
    visit(rt, first)?;
    ensure!(
        showing(rt).as_deref() == Some(first),
        "Returning to a task left on its report should show that report again"
    );
    screenshot(rt, &dir.join("report-kept-with-task.png"))?;
    visit(rt, other)?;
    ensure!(
        showing(rt).as_deref() == Some(other),
        "Each task should keep its own report open"
    );
    tap(rt, "show-terminal")?;
    ensure!(showing(rt).is_none());
    visit(rt, first)?;
    visit(rt, other)?;
    ensure!(
        showing(rt).is_none(),
        "A task its terminal was chosen over its report should open on the terminal"
    );
    println!("PASS a task left on its report shows the report again on return");
    prove_comment_over_report(rt, dir, first)?;
    // The checks that follow start from the other task, on its terminal.
    tap(rt, "show-terminal")?;
    visit(rt, other)
}

/// A comment on a report beside its terminal opens over the report, just below the quoted
/// text, and closing it leaves the report where it was, in Command.
#[cfg(target_os = "macos")]
fn prove_comment_over_report(rt: &mut Runtime<State>, dir: &Path, first: &str) -> Result<()> {
    tap(rt, &format!("block/{first}"))?;
    wait(rt, |s| {
        s.html
            .command_report_terminal()
            .is_some_and(|target| target.block == first)
    })
    .context("The task should show its report again")?;
    let binding = rt
        .state
        .html
        .shown_report()
        .cloned()
        .context("The report in Command")?;
    let quote = [300.0, 220.0, 240.0, 18.0];
    let mut opened = false;
    rt.update(|s, tx| {
        let selection = crate::local_html::ReportSelection {
            text: "The fixture's quoted passage".into(),
            span: None,
            rect: None,
        };
        opened = crate::review_ui::drafts::report_selection(
            s,
            &binding,
            "index.html",
            selection,
            None,
            Some(quote),
            tx,
        );
        crate::review_ui::drafts::return_to_report_on_close(s);
    });
    step(rt);
    let dialog = rt
        .elements()
        .iter()
        .find(|node| node.key.as_deref() == Some("review-draft-dialog"))
        .map(|node| node.rect);
    ensure!(
        opened && !rt.state.review.open && rt.state.html.shows_in_command(&binding),
        "Commenting on a report in Command should stay in Command"
    );
    let dialog = dialog.context("The comment should open over the report")?;
    ensure!(
        (dialog[1] - (quote[1] + quote[3] + 10.0)).abs() < 1.0
            && (dialog[0] - quote[0]).abs() < 1.0,
        "The comment should open just below its quote, not {dialog:?}"
    );
    // The page highlights the quote, so the box beside it holds only the note and a row of
    // actions.
    ensure!(
        !rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("The fixture's quoted passage"))
            && dialog[3] < 150.0,
        "A comment beside its quote should be a compact box, not {dialog:?}"
    );
    let row_of = |key: &str| {
        rt.elements()
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            // Quiet and filled actions differ in height, so compare their middles.
            .map(|node| (node.rect[1] + node.rect[3] / 2.0).round())
    };
    ensure!(
        row_of("review-draft-cancel").is_some()
            && row_of("review-draft-cancel") == row_of("review-draft-save"),
        "The comment's actions should fit on one row"
    );
    screenshot(rt, &dir.join("report-comment-in-place.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-draft-dialog").is_none()
            && !rt.state.review.open
            && rt.state.html.shows_in_command(&binding),
        "Closing the comment should leave the report open in Command"
    );
    println!("PASS a comment on a report in Command opens below its quote and stays in Command");
    prove_drafts_over_report(rt, dir, &binding, quote)
}

/// Drafts opened beside a report list its comments over it, and deleting one or all of
/// them, or editing one, keeps Command where it was.
#[cfg(target_os = "macos")]
fn prove_drafts_over_report(
    rt: &mut Runtime<State>,
    dir: &Path,
    binding: &crate::reports::Binding,
    quote: [f32; 4],
) -> Result<()> {
    let shows = |rt: &Runtime<State>, wanted: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(wanted))
    };
    let in_command =
        |rt: &Runtime<State>| !rt.state.review.open && rt.state.html.shows_in_command(binding);
    for (index, note) in ["First fixture note", "Second fixture note"]
        .iter()
        .enumerate()
    {
        rt.update(|s, tx| {
            let selection = crate::local_html::ReportSelection {
                text: format!("Fixture passage {index}"),
                span: None,
                rect: None,
            };
            crate::review_ui::drafts::report_selection(
                s,
                binding,
                "index.html",
                selection,
                None,
                Some(quote),
                tx,
            );
            crate::review_ui::drafts::return_to_report_on_close(s);
        });
        step(rt);
        rt.paste(*note);
        step(rt);
        tap(rt, "review-draft-save")?;
    }
    ensure!(
        in_command(rt) && rt.find("review-draft-dialog").is_none(),
        "Saving a comment over a report should close it and stay in Command"
    );
    tap(rt, "report-notes")?;
    ensure!(
        in_command(rt)
            && rt.find("review-draft-dialog").is_some()
            && shows(rt, "First fixture note")
            && shows(rt, "Second fixture note"),
        "Drafts should open over the report in Command with its comments"
    );
    screenshot(rt, &dir.join("report-drafts-in-place.png"))?;
    // Per-draft and whole-list actions sit behind More.
    tap(rt, "review-draft-row/0")?;
    tap(rt, "review-draft-more")?;
    tap(rt, "review-draft-remove/0")?;
    ensure!(
        in_command(rt) && crate::review_ui::drafts::count(&rt.state) == 1,
        "Delete should remove the selected draft and keep the list open in Command"
    );
    tap(rt, "review-draft-row/0")?;
    tap(rt, "review-draft-more")?;
    tap(rt, "review-draft-delete-all")?;
    ensure!(
        crate::review_ui::drafts::count(&rt.state) == 1
            && rt.find("review-draft-delete-all-confirm").is_some(),
        "Delete all should ask before deleting"
    );
    tap(rt, "review-draft-delete-all-confirm")?;
    ensure!(
        in_command(rt) && crate::review_ui::drafts::count(&rt.state) == 0,
        "Confirming Delete all should delete every listed draft"
    );
    tap(rt, "review-draft-undo-delete")?;
    ensure!(
        crate::review_ui::drafts::count(&rt.state) == 1,
        "Undo should restore what Delete all removed"
    );
    tap(rt, "review-draft-row/0")?;
    tap(rt, "review-draft-edit/0")?;
    ensure!(
        in_command(rt) && rt.find("review-draft-input").is_some(),
        "Editing from Drafts over a report should stay in Command"
    );
    tap(rt, "review-draft-delete")?;
    ensure!(
        in_command(rt)
            && rt.find("review-draft-input").is_none()
            && crate::review_ui::drafts::count(&rt.state) == 0,
        "Removing a draft opened from Drafts should return to the list in Command"
    );
    tap(rt, "review-draft-close")?;
    ensure!(
        in_command(rt) && rt.find("review-draft-dialog").is_none(),
        "Closing Drafts should leave the report in Command"
    );
    println!(
        "PASS Drafts over a report in Command delete one or all, undo, and edit without opening Review"
    );
    Ok(())
}

fn prove_report(rt: &mut Runtime<State>, dir: &Path, blocks: &str) -> Result<()> {
    use crate::reports::{Binding, Source, published};

    let blocks: Vec<_> = blocks.split(',').collect();
    let &[first, other, blank] = blocks.as_slice() else {
        anyhow::bail!("Expected two report owners and a task without a report");
    };
    wait(rt, |s| {
        s.attention.reports.len() == 2 && s.snapshot.frame.is_some()
    })?;
    let mut documents = Vec::new();
    for block in [first, other] {
        tap(rt, &format!("block/{block}"))?;
        wait(rt, |s| {
            s.snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == block)
        })?;
        let target = rt
            .state
            .snapshot
            .selected
            .as_ref()
            .context("Selected report owner")?;
        let report = published(&rt.state, target)
            .context("A selected report should belong to its exact terminal")?;
        ensure!(
            matches!(Source::current(&rt.state, target, &report.id), Source::Published { ref url, modified, .. }
                if url.ends_with(&format!("/reports/{}/index.html", report.id)) && modified.is_some()),
            "The report must resolve to the exact owner’s document",
        );
        documents.push((target.clone(), report.id.clone()));
        ensure!(
            rt.elements().iter().any(|el| {
                el.key.as_deref() == Some("task-report-status")
                    && el
                        .label
                        .as_deref()
                        .is_some_and(|label| label.starts_with("Task report, updated "))
            }) == cfg!(target_os = "macos"),
            "Activity should offer the selected terminal's report and its update time where the native web view is supported",
        );
        if block == first {
            prove_terminal_report_link(rt, dir, &documents[0].1, true)?;
        }
    }
    #[cfg(target_os = "macos")]
    prove_report_stays_with_task(rt, dir, first, other)?;
    ensure!(
        documents[0].1 != documents[1].1
            && Source::current(&rt.state, &documents[1].0, &documents[0].1) == Source::Missing,
        "The second task must reject the previous report’s document",
    );
    let (owner, id) = &documents[1];
    let binding = Binding {
        target: owner.clone(),
        id: id.clone(),
    };
    let loaded = Source::current(&rt.state, owner, id);
    let worker = rt.state.hq_worker.take();
    let disconnected = Source::current(&rt.state, owner, id);
    ensure!(
        disconnected == Source::Offline
            && binding.keeps_loaded(&rt.state, &loaded, &disconnected)
            && !binding.current(&rt.state),
        "A cached report should stay readable while its live navigation is disconnected",
    );
    let previous = std::mem::replace(&mut rt.state.snapshot.connection, Connection::Connecting);
    let catalog = std::mem::take(&mut rt.state.snapshot.sessions);
    ensure!(
        binding.keeps_loaded(&rt.state, &loaded, &disconnected) && !binding.current(&rt.state),
        "The verified preview should survive rebuilding the same Rex catalog, with Review links unavailable"
    );
    rt.state.snapshot.connection = previous;
    rt.state.hq_worker = worker;
    let cached = rt.state.snapshot.cached_sessions.replace(catalog.clone());
    let catalog_loaded = std::mem::replace(&mut rt.state.snapshot.catalog_loaded, false);
    let online_before_catalog = Source::current(&rt.state, owner, id);
    ensure!(
        binding.keeps_loaded(&rt.state, &loaded, &online_before_catalog)
            && !binding.current(&rt.state),
        "Connecting to Rex before its catalog returns should keep the report readable and its links inactive"
    );
    rt.state.snapshot.catalog_loaded = true;
    ensure!(
        !binding.keeps_loaded(&rt.state, &loaded, &online_before_catalog),
        "An authoritative catalog without the owner must invalidate the previous task's report"
    );
    rt.state.snapshot.sessions = catalog;
    rt.state.snapshot.cached_sessions = cached;
    rt.state.snapshot.catalog_loaded = catalog_loaded;
    if let Some(signal) = std::env::var_os("COLLIE_REPORT_VERSION_READY") {
        let modified = published(&rt.state, owner).and_then(|report| report.modified);
        std::fs::write(signal, b"ready\n")?;
        wait(rt, |s| {
            s.snapshot.selected.as_ref() == Some(owner)
                && published(s, owner).is_some_and(|report| report.modified == modified)
                && !binding.keeps_loaded(s, &loaded, &Source::current(s, owner, id))
        })
        .context(
            "Collie did not notice the same-timestamp replacement at the report's existing URL",
        )?;
        println!("PASS replacing a report at the same display timestamp updates the exact source");
    }
    screenshot(rt, &dir.join("report-activity.png"))?;
    tap(rt, &format!("block/{blank}"))?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.block == blank)
    })?;
    let target = rt
        .state
        .snapshot
        .selected
        .as_ref()
        .context("Selected task without a report")?;
    ensure!(
        published(&rt.state, target).is_none()
            && Source::current(&rt.state, target, &documents[0].1) == Source::Missing
            && rt.find("task-report-status").is_none(),
        "A task without a report must never present another task’s document",
    );
    prove_terminal_report_link(rt, dir, &documents[0].1, false)?;
    let worker = rt.state.hq_worker.take();
    let offline = Source::current(&rt.state, &documents[0].0, &documents[0].1);
    ensure!(
        !binding.keeps_loaded(&rt.state, &loaded, &offline),
        "Switching tasks left the preceding task's cached report usable"
    );
    rt.state.hq_worker = worker;
    ensure!(
        offline == Source::Offline,
        "A lost HQ connection must invalidate the open report URL"
    );
    println!(
        "PASS report ownership and freshness stay with two exact Rex tasks and a task without a report"
    );
    Ok(())
}

pub(super) fn terminal_link_point(
    rt: &mut Runtime<State>,
    url: &str,
    review_agent: bool,
) -> Result<(f32, f32)> {
    let coordinates = |s: &State| {
        let frame: &collie::terminal_screen::TerminalFrame = if review_agent {
            s.snapshot.review.agent.as_ref()?.as_ref().ok()?
        } else {
            s.snapshot.frame.as_ref()?
        };
        (0..frame.rows.len()).find_map(|row| {
            (0..frame.columns).find_map(|column| {
                frame
                    .web_link_at(column, row)
                    .filter(|link| link.url == url)?;
                Some((f32::from(column), row as f32))
            })
        })
    };
    wait(rt, |s| coordinates(s).is_some()).context("URL did not enter the terminal grid")?;
    let (column, row) = coordinates(&rt.state).context("Terminal link cell")?;
    let [left, top, _, _] = rt
        .elements()
        .into_iter()
        .find(|item| {
            item.key.as_deref()
                == Some(if review_agent {
                    "review-agent-grid-content"
                } else {
                    "terminal-grid"
                })
        })
        .context("Report terminal grid")?
        .rect;
    let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
    let x = left + (column + 0.5) * cell;
    let y = top + (row + 0.5) * crate::terminal::CELL_H;
    Ok((x, y))
}

fn prove_terminal_report_link(
    rt: &mut Runtime<State>,
    dir: &Path,
    id: &str,
    belongs: bool,
) -> Result<()> {
    let url = format!("collie://report/{id}");
    let (x, y) = terminal_link_point(rt, &url, false)?;
    if cfg!(target_os = "macos") {
        // A plain click opens a report, so it shows the pointing hand, and nothing else does.
        rt.pointer_move(x, y);
        step(rt);
        ensure!(
            rt.cursor() == rune::Cursor::Pointer,
            "A task report link should show the pointing hand, got {:?}",
            rt.cursor()
        );
        let [left, top, width, height] = rt
            .elements()
            .into_iter()
            .find(|item| item.key.as_deref() == Some("terminal-grid"))
            .context("Terminal grid")?
            .rect;
        rt.pointer_move(left + width - 4.0, top + height - 4.0);
        step(rt);
        ensure!(
            rt.cursor() != rune::Cursor::Pointer,
            "The pointing hand should go when the pointer leaves the link"
        );
    }
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    ensure!(
        rt.resolve_popup(Some("open-link")).is_err(),
        "A private task report should stay inside Collie"
    );
    rt.resolve_popup(Some("copy-link"))?;
    ensure!(
        clipboard.text().is_some_and(|text| text.as_str() == url),
        "Copy should preserve the stable report link"
    );
    if cfg!(target_os = "macos") {
        let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
        let open_palette = |rt: &mut Runtime<State>| {
            if rune::KeyPlatform::current() == rune::KeyPlatform::Mac {
                rt.key(palette_chord());
            } else {
                rt.update(|s, tx| {
                    crate::command_ui::palette::toggle(s, tx);
                });
            }
            step(rt);
        };
        drag_terminal(rt, (x, y), (x + 6.0 * cell, y));
        ensure!(
            rt.find("local-html-surface").is_none(),
            "Text selection opened a report"
        );
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        step(rt);
        ensure!(
            rt.find("local-html-surface").is_some(),
            "Click did not open the report"
        );
        let unavailable = rt.elements().iter().any(|item| {
            item.text.as_deref() == Some("This report isn’t available for the current task.")
        });
        ensure!(
            unavailable != belongs,
            "The clicked report had the wrong terminal binding"
        );
        tap(rt, "connection-details")?;
        ensure!(
            rt.find("connection-dialog").is_some() && rt.find("local-html-surface").is_some(),
            "Connection details should cover the report without closing it"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("connection-dialog").is_none() && rt.find("local-html-surface").is_some(),
            "Closing connection details should resume the same report"
        );
        open_palette(rt);
        ensure!(
            rt.find("palette-query").is_some() && rt.find("local-html-surface").is_some(),
            "The palette should cover the existing report without discarding it"
        );
        rt.paste("Return to terminal");
        step(rt);
        ensure!(rt.find("palette-command/browser-to-terminal").is_some());
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find("palette-query").is_none() && rt.find("local-html-surface").is_some());
        if belongs {
            rt.update(|_, tx| tx.copy("previous clipboard value"));
            step(rt);
            open_palette(rt);
            rt.paste("Copy report link");
            step(rt);
            ensure!(rt.find("palette-command/browser-copy-link").is_some());
            rt.key(Key::Enter.into());
            wait(rt, |_| {
                clipboard.text().is_some_and(|text| text.as_str() == url)
            })
            .context("The report’s palette action should copy its portable address")?;
            ensure!(rt.find("local-html-surface").is_some());
        }
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find("local-html-surface").is_none() && rt.find("terminal-grid").is_some());
        #[cfg(target_os = "macos")]
        if belongs && let Ok(file) = std::env::var("COLLIE_FILE_LINK_PROOF") {
            prove_terminal_file_link(rt, dir, &file, open_palette)?;
        }
        if belongs {
            const WEB: &str = "http://127.0.0.1:18000/browser/fixture?from=terminal";
            let (x, y) = terminal_link_point(rt, WEB, false)?;
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            step(rt);
            ensure!(
                rt.find("local-html-surface").is_none(),
                "Ordinary clicks must preserve web-link text selection"
            );
            rt.touch(41, rune::TouchPhase::Started, x, y, 1.0);
            rt.touch(41, rune::TouchPhase::Ended, x, y, 1.05);
            step(rt);
            ensure!(
                rt.find("local-html-surface").is_some(),
                "Tapping a web link should open the shared Browser"
            );
            rt.key(Key::Escape.into());
            step(rt);
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            step(rt);
            rt.resolve_popup(Some("open-collie-link"))?;
            step(rt);
            ensure!(rt.find("local-html-surface").is_some());
            #[cfg(target_os = "macos")]
            if crate::local_html::page_ready(&rt.state) {
                open_palette(rt);
                rt.paste("Focus page");
                step(rt);
                ensure!(rt.find("palette-command/browser-focus-page").is_some());
                rt.key(Key::Enter.into());
                step(rt);
                step(rt);
                ensure!(
                    rt.find("palette-query").is_none() && rt.find("local-html-surface").is_some()
                );
            }
            rt.key(app_chord('f'));
            step(rt);
            ensure!(
                rt.find("local-html-surface").is_some()
                    && rt.find("browser-find-input").is_some()
                    && rt.find("terminal-search-input").is_none(),
                "Browser Find should keep the page visible and focus its own search"
            );
            ensure!(rt.elements().iter().any(|element| {
                element.focused && element.key.as_deref() == Some("browser-find-input")
            }));
            rt.paste("fixture");
            step(rt);
            let original = rt.window_viewport();
            rt.set_viewport((510.0, 430.0), 1.0);
            step(rt);
            // The sidebar and inspector fold for the narrow window on the next frame.
            step(rt);
            visible_controls(
                rt,
                &[
                    "browser-find-input",
                    "browser-find-previous",
                    "browser-find-next",
                    "browser-find-close",
                    "reload-html",
                    "show-terminal",
                ],
            )?;
            screenshot(rt, &dir.join("browser-find-narrow.png"))?;
            rt.set_viewport(original, 1.0);
            step(rt);
            rt.key(Key::Enter.into());
            step(rt);
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(
                rt.find("local-html-surface").is_some() && rt.find("browser-find-input").is_none(),
                "Escape should close Find before closing the page"
            );
            open_palette(rt);
            rt.paste("Open page in system browser");
            step(rt);
            ensure!(rt.find("palette-command/browser-open-external").is_some());
            rt.key(Key::Enter.into());
            step(rt);
            step(rt);
            ensure!(
                rt.take_url_requests() == [WEB],
                "Open in system browser must preserve the terminal URL"
            );
            rt.key(Key::Escape.into());
            step(rt);
        }
    }
    println!("PASS task report link hit testing and terminal scope (owner={belongs})");
    Ok(())
}

/// A `file://` link an agent prints, such as an overview it wrote, opens inside Collie on a
/// plain click, titled by the page. Its menu and the Browser's palette open the file in its
/// default app, where a page's scripts run, or show it in Finder.
#[cfg(target_os = "macos")]
fn prove_terminal_file_link(
    rt: &mut Runtime<State>,
    dir: &Path,
    url: &str,
    open_palette: impl Fn(&mut Runtime<State>),
) -> Result<()> {
    ensure!(rt.find("local-html-surface").is_none() && rt.find("terminal-grid").is_some());
    let (x, y) = terminal_link_point(rt, url, false)?;
    let path = PathBuf::from(url.strip_prefix("file://").context("File link path")?);
    let request = |action| rune::PathRequest {
        path: path.clone(),
        action,
    };
    rt.take_path_requests();
    let menu = |rt: &mut Runtime<State>, item| -> Result<()> {
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        step(rt);
        rt.resolve_popup(Some(item))?;
        step(rt);
        Ok(())
    };
    // The file opens in its default app, or shows in Finder, from the link's menu.
    menu(rt, "open-link")?;
    ensure!(
        rt.take_path_requests() == [request(rune::PathAction::Open)]
            && rt.take_url_requests().is_empty(),
        "Open in its default app should open the file itself"
    );
    menu(rt, "reveal-link")?;
    ensure!(
        rt.take_path_requests() == [request(rune::PathAction::Reveal)],
        "Show in Finder should reveal the file"
    );
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("open-collie-link"))?;
    step(rt);
    ensure!(
        rt.find("local-html-surface").is_some(),
        "Open in Collie should open the file page"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("local-html-surface").is_none());
    rt.pointer_move(x, y);
    step(rt);
    ensure!(
        rt.cursor() == rune::Cursor::Pointer,
        "A file link should show the pointing hand"
    );
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    ensure!(
        rt.find("local-html-surface").is_some() && rt.take_url_requests().is_empty(),
        "A click on a file link should open it inside Collie, not the browser"
    );
    {
        // The proof has no live WebKit view, so the caption names the file until a page
        // reports its title; test-mac-report-bridge.py loads the file page in WebKit.
        let file_name = url.rsplit('/').next().context("File name")?;
        let caption = if crate::local_html::page_ready(&rt.state) {
            "Flow fixture".to_owned()
        } else {
            format!("File · {file_name}")
        };
        ensure!(
            rt.elements().iter().any(|item| {
                item.key.as_deref() == Some("browser-page-title")
                    && item.text.as_deref() == Some(caption.as_str())
            }),
            "The file page should be titled {caption:?}"
        );
        screenshot(rt, &dir.join("terminal-file-link.png"))?;
        open_palette(rt);
        rt.paste("Open page in system browser");
        step(rt);
        ensure!(rt.find("palette-command/browser-open-external").is_some());
        rt.key(Key::Enter.into());
        step(rt);
        step(rt);
        ensure!(
            rt.take_path_requests() == [request(rune::PathAction::Open)]
                && rt.take_url_requests().is_empty(),
            "A file page should open outside Collie as a file, so its scripts can run"
        );
    }
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("local-html-surface").is_none() && rt.find("terminal-grid").is_some());
    println!("PASS a file link opens its page inside Collie");
    Ok(())
}

fn prove_branch_picker_scale(rt: &mut Runtime<State>, dir: &Path, target: &str) -> Result<()> {
    let target: collie::backend::Target = serde_json::from_str(target)?;
    wait(rt, |s| {
        s.hq_worker.is_some() && ui::terminal_for(s, &target).is_some()
    })?;
    rt.update(|s, tx| s.show_task(&target, tx));
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    select_inspector_panel(rt, "inspector-git")?;
    let until = Instant::now() + Duration::from_secs(6);
    while rt.find("git-compare").is_none() && Instant::now() < until {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    tap(rt, "git-compare")?;
    rt.paste("scale/branch");
    let first = "git-base/refs/heads/scale/branch-000";
    let last_ref = "refs/heads/scale/branch-079";
    let last = format!("git-base/{last_ref}");
    let until = Instant::now() + Duration::from_secs(6);
    while rt.find(first).is_none() && Instant::now() < until {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    visible_controls(rt, &[first])?;
    let rows = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("git-base/"))
        })
        .count();
    let mut samples: Vec<_> = (0..24)
        .map(|_| {
            let start = Instant::now();
            rt.update(|_, tx| tx.instant());
            rt.frame(0.0);
            start.elapsed().as_micros()
        })
        .collect();
    samples.sort_unstable();
    println!(
        "Branch picker with 120 matching refs: {rows} mounted, median {} us, p95 {} us",
        samples[12], samples[22]
    );
    let select_last = |rt: &mut Runtime<State>| -> Result<()> {
        for _ in 0..14 {
            rt.key(Key::PageDown.into());
        }
        for _ in 0..12 {
            step(rt);
        }
        visible_controls(rt, &[&last])
    };
    select_last(rt)?;
    rt.key(Key::PageUp.into());
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &["git-base/refs/heads/scale/branch-073"])?;
    rt.paste("-");
    for _ in 0..8 {
        step(rt);
    }
    visible_controls(rt, &[first])
        .context("Editing the branch filter should reveal its first result")?;
    select_last(rt)?;
    screenshot(rt, &dir.join("branch-picker-last-result.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&target)
            && s.review.is_local_diff()
            && s.review
                .file()
                .is_some_and(|file| file.path == "committed-only.txt")
    })?;
    let title = collie::worktree::DiffScope::Branch(last_ref.to_owned()).comparison_title();
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == title.as_deref()),
        "The patch header should show the precise selected base"
    );
    println!(
        "PASS the branch picker searches and opens the exact offscreen ref without changing the checkout"
    );
    Ok(())
}

fn prove_repository_scale(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        first: String,
        first_match: String,
        last: String,
        count: usize,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| s.snapshot.frame.is_some() && s.hq_worker.is_some())?;
    let original = rt.state.snapshot.selected.clone();
    tap_sidebar_option(rt, "show-repos")?;
    let first = format!("repo-picker-result/{}", fixture.first);
    let last = format!("repo-picker-result/{}", fixture.last);
    let deadline = Instant::now() + Duration::from_secs(6);
    while rt.find(&first).is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    visible_controls(rt, &[&first])?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("repo-picker-result/"))
        })
        .count();
    let mut times = Vec::with_capacity(24);
    for _ in 0..24 {
        let start = Instant::now();
        rt.update(|_, tx| tx.instant());
        rt.frame(0.0);
        times.push(start.elapsed().as_micros());
    }
    times.sort_unstable();
    println!(
        "Repository picker with {} discovered repositories: {mounted} mounted, median {} us, p95 {} us",
        fixture.count, times[12], times[22]
    );
    ensure!(
        (1..=32).contains(&mounted) && rt.find(&last).is_none(),
        "The picker should mount only nearby repository rows"
    );
    rt.key(Key::Up.into());
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&last])?;
    ensure!(rt.state.snapshot.selected == original);
    screenshot(rt, &dir.join("repo-picker-large-last.png"))?;
    rt.paste("repo ");
    for _ in 0..8 {
        step(rt);
    }
    visible_controls(
        rt,
        &[&format!("repo-picker-result/{}", fixture.first_match)],
    )
    .context("Editing the filter after a deep scroll should reveal its first match")?;
    rt.set_viewport((520.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [0.0, 160.0, 520.0, 20.0],
        rune::DisplayFeatureOrientation::Horizontal,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(400.0);
    step(rt);
    let ([x, y, width, height], _) = rt.presented("repo-picker").context("Folded repository picker")?;
    ensure!(
        x >= 0.0 && y >= 180.0 && x + width <= 520.5 && y + height <= 400.5,
        "Repository picker crosses the hinge or keyboard: [{x}, {y}, {width}, {height}]"
    );
    ensure!(focused(rt, "repo-picker-input"));
    visible_controls(rt, &["repo-picker-input", "repo-picker-close", "repo-picker-refresh"])?;
    rt.ime(rune::Ime::Commit("000".into()));
    step(rt);
    let match_key = format!("repo-picker-result/{}", fixture.first_match);
    let pin_key = format!("repo-picker-pin/{}", fixture.first_match);
    let controls = [
        "repo-picker-input",
        "repo-picker-close",
        "repo-picker-refresh",
        match_key.as_str(),
        pin_key.as_str(),
    ];
    visible_controls(rt, &controls)?;
    for key in controls {
        let (bounds, _) = rt.presented(key).context("Folded repository picker control")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target in the picker: {bounds:?}");
    }
    screenshot(rt, &dir.join("repo-picker-fold-keyboard.png"))?;
    rt.set_keyboard_inset(440.0);
    capture(rt, &dir.join("repo-picker-hinge-short-keyboard.png"))?;
    visible_controls(rt, &controls)?;
    ensure!(focused(rt, "repo-picker-input"), "Shrinking the picker must preserve IME focus");
    let ([x, y, w, h], _) = rt.presented("repo-picker").context("Short folded picker")?;
    ensure!(x >= 0.0 && y >= 180.0 && x + w <= 520.5 && y + h <= 360.5,
        "A short repository picker crosses the hinge or keyboard: [{x}, {y}, {w}, {h}]");
    let (bounds, _) = rt.presented("terminal-viewport").context("Terminal behind the short picker")?;
    ensure!(bounds[3] >= 2.0 * crate::terminal::CELL_H,
        "Opening the repository picker above the keyboard squeezed the terminal: {bounds:?}");
    rt.set_keyboard_inset(0.0);
    rt.set_display_features([]);
    rt.key(Key::Command('a').into());
    rt.ime(rune::Ime::Commit("repo ".into()));
    step(rt);
    laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    ensure!(rt.zoom() == 1.25);
    screenshot(rt, &dir.join("repo-picker-compact-125.png"))?;
    let ([x, y, width, height], _) = rt
        .presented("repo-picker")
        .context("Compact repository picker")?;
    let (viewport_width, viewport_height) = rt.window_viewport();
    ensure!(
        x >= 0.0
            && y >= 0.0
            && x + width <= viewport_width / rt.zoom() + 0.5
            && y + height <= viewport_height / rt.zoom() + 0.5,
        "The repository picker exceeds the window: {x}, {y}, {width}, {height}"
    );
    visible_controls(
        rt,
        &[
            "repo-picker",
            "repo-picker-input",
            "repo-picker-close",
            "repo-picker-refresh",
        ],
    )
    .context("The repository picker and its controls should fit the compact viewport at 125%")?;
    ensure!(
        rt.elements()
            .iter()
            .filter(|node| { node.visible[3] > 0.0 && node.text.as_deref() == Some("New space") })
            .count()
            == 1,
        "Only the selected unopened repository needs the New space caption"
    );
    rt.key(Key::Command('a').into());
    rt.key(Key::Backspace.into());
    step(rt);
    rt.key(Key::Up.into());
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&last])?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.selected.as_ref().is_some_and(|target| {
            s.working_directory(target)
                .is_some_and(|path| same_folder(path, &fixture.last))
        })
    })?;
    println!("PASS the repository picker reaches the exact last workspace by keyboard");
    Ok(())
}

fn prove_repositories(rt: &mut Runtime<State>, dir: &Path, path: &str) -> Result<()> {
    wait(rt, |s| s.snapshot.frame.is_some() && s.hq_worker.is_some())?;
    let original = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Initial terminal")?;
    let reopened = path.strip_prefix("reopen:");
    let path = reopened.unwrap_or(path);
    laptop_scale(rt, true);
    ensure!(
        rt.find("show-repos").is_none() && rt.find("group-agents").is_none(),
        "Repository browsing and agent grouping should stay in Sidebar options"
    );
    rt.update(|_, tx| tx.focus("sidebar-options", true));
    step(rt);
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|element| { element.focused && element.key.as_deref() == Some("show-repos") }),
        "Opening Sidebar options from the keyboard should focus Browse repositories"
    );
    visible_controls(rt, &["show-repos"])?;
    ensure!(
        rt.find("group-agents").is_none(),
        "A workspace with only a shell has no agents to group"
    );
    screenshot(rt, &dir.join("command-sidebar-options-125.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.find("repo-picker-input").is_some(),
        "Browse repositories did not open"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|element| {
            element.focused && element.key.as_deref() == Some("sidebar-options")
        }),
        "Canceling Browse repositories should restore Sidebar options focus"
    );
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&original));
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    tap_sidebar_option(rt, "show-repos")?;
    let key = format!("repo-picker-result/{path}");
    let start = Instant::now();
    while rt.find(&key).is_none() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(30));
        step(rt);
    }
    ensure!(
        rt.find(&key).is_some(),
        "Repo picker did not show the host's worktree"
    );
    let pin_key = format!("repo-picker-pin/{path}");
    let pinned = |rt: &Runtime<State>| {
        rt.elements().iter().any(|element| {
            element.key.as_deref() == Some(&pin_key)
                && element.label.as_deref() == Some("Unpin fixture-worktree")
        })
    };
    if reopened.is_some() {
        ensure!(pinned(rt), "The repo pin did not survive a new process");
        tap(rt, &pin_key)?;
        ensure!(
            !pinned(rt) && rt.find("repo-picker").is_some(),
            "Unpinning changed the active workspace"
        );
        println!("PASS a new Collie process retains and can remove the pinned repository");
        return Ok(());
    }
    rt.update(|_, tx| tx.focus(&pin_key, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&pin_key))
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        pinned(rt)
            && rt.state.snapshot.selected.as_ref() == Some(&original)
            && rt.find("repo-picker").is_some(),
        "Return on the focused pin should update the picker in the current workspace"
    );
    let first = rt.elements().iter().find_map(|element| {
        element
            .key
            .as_ref()
            .filter(|key| key.starts_with("repo-picker-result/"))
            .cloned()
    });
    ensure!(
        first.as_deref() == Some(&key),
        "A pinned repo was not promoted in the picker"
    );
    rt.paste("team fixture-worktree");
    step(rt);
    let tree = rt.accessibility_json();
    let field = accessibility_node(&tree, "repo-picker-input")
        .context("The repository picker should expose its search field")?;
    let candidate =
        accessibility_node(&tree, &key).context("The highlighted checkout is inaccessible")?;
    ensure!(
        field["controls"] == serde_json::json!(["repo-picker-results"])
            && field["activeDescendant"] == key
            && candidate["role"] == "button"
            && focused(rt, "repo-picker-input"),
        "Repository search should expose a highlighted checkout and keep its pin separate from opening it"
    );
    screenshot(rt, &dir.join("repo-picker.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target != original)
    })?;
    let project = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Project terminal")?;
    rt.paste("pwd");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(path))
    })
    .context("Workspace shell did not start in the selected worktree")?;
    tap(rt, &format!("block/{}", original.block))?;
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&original))?;
    tap_sidebar_option(rt, "show-repos")?;
    rt.paste(path);
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == project)
    })
    .context("Repo picker failed to reuse the existing workspace")?;
    tap_sidebar_option(rt, "show-repos")?;
    rt.paste(format!("{path}/absent-project-directory"));
    step(rt);
    rt.key(Key::Enter.into());
    let start = Instant::now();
    while rt.find("repo-picker-error").is_none() && start.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(30));
        step(rt);
    }
    ensure!(
        rt.find("repo-picker-error").is_some()
            && rt.state.snapshot.selected.as_ref() == Some(&project)
            && matches!(rt.state.snapshot.connection, Connection::Online(_)),
        "An unavailable repo path did not leave the picker and existing terminal connection intact"
    );
    rt.key(Key::Escape.into());
    step(rt);
    command(rt, "cd src && printf 'COLLIE_CHILD_%s\\n' READY")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("COLLIE_CHILD_READY"))
    })?;
    tap(rt, "new-terminal")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.session == project.session && frame.target != project)
    })?;
    rt.paste("pwd");
    rt.key(Key::Enter.into());
    let child = format!("{path}/src");
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().lines().any(|line| line.trim() == child))
    })
    .context("New shell ignored the foreground process directory")?;
    println!(
        "PASS: repo picker filters host projects, creates a shell in the exact directory, and reopens the same workspace"
    );
    Ok(())
}

fn prove_concurrent_repository_pin(rt: &mut Runtime<State>, dir: &Path, gate: &Path) -> Result<()> {
    wait(rt, |s| s.snapshot.frame.is_some() && s.hq_worker.is_some())?;
    let target = rt.state.snapshot.selected.clone();
    let repo = std::fs::read_to_string(dir.join("repository"))?;
    let key = format!("repo-picker-pin/{repo}");
    tap_sidebar_option(rt, "show-repos")?;
    let start = Instant::now();
    while rt.find(&key).is_none() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(25));
        step(rt);
    }
    ensure!(rt.find(&key).is_some(), "Repository is absent from picker");
    std::fs::write(dir.join("ready"), b"ready\n")?;
    wait(rt, |_| gate.exists()).context("Waiting for the second client")?;
    tap(rt, &key)?;
    ensure!(rt.state.snapshot.selected == target, "Pin changed terminal");
    Ok(())
}

fn prove_terminal_exit(rt: &mut Runtime<State>, dir: &Path, block: &str) -> Result<()> {
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|session| session.blocks.iter().any(|item| item.block_id == block))
    })
    .context("Find the terminal that will exit")?;
    let key = if std::env::var_os("COLLIE_EXIT_SAME_SPACE").is_some() {
        format!("terminal-tab/{block}")
    } else {
        format!("block/{block}")
    };
    tap(rt, &key)?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == block && frame.contents().contains("EXIT_TERMINAL_READY")
        })
    })
    .context("Read the exiting terminal's first frame")?;
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive).context("Focus the exiting terminal")?;
    if std::env::var_os("COLLIE_CLOSE_LAST").is_some() {
        return prove_close_last(rt);
    }
    command(rt, "exit the disposable terminal")?;
    if std::env::var_os("COLLIE_EXIT_NO_BACKUP").is_some() {
        wait(rt, |s| {
            matches!(s.snapshot.connection, Connection::Online(_)) && s.snapshot.selected.is_none()
        })
        .context("The only terminal exited")?;
        return prove_empty_workspace(rt, dir);
    }
    wait(rt, |s| {
        matches!(s.snapshot.connection, Connection::Online(_))
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target.block != block && frame.contents().contains("BACKUP_TERMINAL_READY")
            })
    })
    .context("Collie should stay connected as the selected terminal exits")?;
    ensure!(
        rt.find("tab-scope").is_none() && rt.find("new-terminal").is_some(),
        "The only remaining space should keep New Terminal without a shell scope control"
    );
    let stray = "BACKUP_STRAY_KEY";
    for character in stray.chars() {
        rt.key(Key::Text(character.to_string()).into());
    }
    rt.key(Key::Enter.into());
    let until = Instant::now() + Duration::from_millis(550);
    while Instant::now() < until {
        step(rt);
        ensure!(
            rt.state.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.contents().contains("BACKUP_TERMINAL_READY")
                    && !frame.contents().contains(stray)
            }),
            "Keys reached the surviving terminal before it was explicitly focused"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    tap(rt, "terminal-actions")?;
    ensure!(
        rt.find("terminal-action-strip").is_some() && rt.find("tab-scope").is_none(),
        "Actions should omit shell scope when the host has only one space"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    command(rt, "BACKUP_TERMINAL_CONTROLS")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().matches("BACKUP_TERMINAL_CONTROLS").count() >= 2)
    })?;
    println!(
        "PASS actual terminal exit leaves Collie connected and ready to control the surviving terminal"
    );
    Ok(())
}

fn prove_empty_workspace(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    wait(rt, crate::terminal::shows_empty_workspace_action)
        .context("The Rex catalog should confirm the empty terminal workspace")?;
    let surviving_space = rt
        .state
        .snapshot
        .sessions
        .first()
        .filter(|_| rt.state.snapshot.sessions.len() == 1)
        .map(|space| space.session_id.clone());
    laptop_scale(rt, true);
    screenshot(rt, &dir.join("command-empty-125.png"))?;
    visible_controls(rt, &[crate::terminal::EMPTY_WORKSPACE_ACTION]).with_context(|| {
        format!(
            "Rex terminal-only empty workspace. Spaces {}, blocks {}, cached={}, HQ={}",
            rt.state.snapshot.sessions.len(),
            rt.state
                .snapshot
                .sessions
                .iter()
                .map(|space| space.blocks.len())
                .sum::<usize>(),
            rt.state.snapshot.cached_sessions.is_some(),
            rt.state.hq_expected(),
        )
    })?;
    ensure!(
        rt.find("new-session").is_some() == surviving_space.is_some()
            && rt.find("terminal-grid").is_none(),
        "The empty terminal should offer a separate new space action when it can reuse an existing space"
    );
    return_on(rt, crate::terminal::EMPTY_WORKSPACE_ACTION)?;
    wait(rt, |s| s.snapshot.interactive && s.snapshot.frame.is_some())
        .context("Attach to the shell from the empty workspace")?;
    ensure!(
        surviving_space.is_none_or(|space| {
            rt.state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.session == space)
        }),
        "Open shell should reuse the surviving space"
    );
    command(rt, "printf '%s%s\\n' COLLIE_EMPTY_ RECOVERED")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("COLLIE_EMPTY_RECOVERED"))
    })
    .context("Receive output from the new shell after recovery")?;
    println!("PASS an empty Rex workspace stays online and can start the next terminal");
    Ok(())
}

fn prove_close_last(rt: &mut Runtime<State>) -> Result<()> {
    rt.update(|s, _| s.hq_error = Some("Fixture HQ connection is unavailable".into()));
    step(rt);
    ensure!(
        rt.find("sidebar-new").is_some(),
        "The isolated fixture should offer the HQ New menu"
    );
    tap_terminal_action(rt, "close-terminal")?;
    tap(rt, "confirm-close")?;
    wait(rt, |s| {
        matches!(s.snapshot.connection, Connection::Online(_))
            && s.snapshot.selected.is_none()
            && s.close_focus.is_none()
    })?;
    let focus = rt
        .elements()
        .into_iter()
        .find(|element| element.focused)
        .and_then(|element| element.key);
    ensure!(
        focus.as_deref() == Some("sidebar-new"),
        "Closing the only terminal left focus on {focus:?} instead of New"
    );
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some("new-session")),
        "Space from the empty workspace should open New and focus New Space"
    );
    println!("PASS closing the only terminal directs the keyboard to New");
    Ok(())
}

fn prove_rename(rt: &mut Runtime<State>, target: &collie::backend::Target) -> Result<()> {
    for (button, name) in [
        ("rename-space", "Daily workspace"),
        ("rename-terminal", "Build shell"),
    ] {
        tap_terminal_action(rt, button)?;
        rt.paste(name);
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            let Some(space) = s
                .snapshot
                .sessions
                .iter()
                .find(|space| space.session_id == target.session)
            else {
                return false;
            };
            if button == "rename-space" {
                space.label == name
            } else {
                space
                    .blocks
                    .iter()
                    .any(|block| block.block_id == target.block && block.label == name)
            }
        })
        .with_context(|| format!("Rename {button} through Rex"))?;
    }
    tap_terminal_action(rt, "rename-terminal")?;
    rt.paste("Cancelled label");
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("rename-dialog").is_none(),
        "Escape left the rename editor open"
    );
    let socket = std::env::var("COLLIE_SOCKET")?;
    let restored = collie::worker::Worker::start_for(socket, Some(target.clone()), || {});
    let start = Instant::now();
    loop {
        if let Some((_, snapshot)) = restored.snapshot(0)
            && let Some(frame) = snapshot.frame
        {
            ensure!(
                &frame.target == target,
                "Startup selected the wrong terminal"
            );
            ensure!(
                frame.contents().contains("NATIVE_UI_CONNECTED"),
                "Restored preview lost terminal output"
            );
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "Saved terminal did not reopen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    println!(
        "PASS: Command renames a live space and shell, cancels an edit, and restores the exact saved terminal"
    );
    Ok(())
}

pub(crate) fn app_chord(letter: char) -> rune::KeyEvent {
    rune::KeyEvent {
        key: Key::Command(letter),
        mods: rune::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            shift: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            alt: false,
        },
    }
}

pub(crate) fn terminal_control_key(letter: char) -> rune::KeyEvent {
    rune::KeyEvent {
        key: if cfg!(target_os = "macos") {
            Key::Text(letter.to_string())
        } else {
            Key::Command(letter)
        },
        mods: rune::Mods {
            cmd: !cfg!(target_os = "macos"),
            ctrl: true,
            ..Default::default()
        },
    }
}

pub(crate) fn discover_shortcut(
    rt: &mut Runtime<State>,
    query: &str,
    expected: &str,
) -> Result<()> {
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|item| item.focused && item.key.as_deref() == Some(key))
    };
    let origin = rt
        .elements()
        .into_iter()
        .find(|item| item.focused)
        .and_then(|item| item.key)
        .context("Shortcut sheet proof needs a focused control")?;
    rt.key(app_chord('/'));
    step(rt);
    ensure!(
        focused(rt, "shortcut-filter"),
        "Shortcut filter did not focus"
    );
    rt.paste(query);
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some(expected)),
        "Shortcut sheet from {origin} is missing {expected:?}",
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, &origin),
        "Shortcut sheet did not restore {origin}"
    );
    Ok(())
}

fn prove_tab_scope(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    use crate::command_ui::pane_sizes::{Pane, width};

    #[derive(serde::Deserialize)]
    struct Fixture {
        home: String,
        remote_space: String,
        solo_space: String,
        claude: String,
        west: String,
        east: String,
        codex: String,
        mixed: Vec<String>,
        mixed_window: String,
        remote_shell: String,
        remote_codex: String,
        agent_only: String,
        reopen: bool,
    }
    let f: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && [
                &f.claude,
                &f.codex,
                &f.remote_codex,
                &f.mixed[1],
                &f.agent_only,
            ]
            .into_iter()
            .all(|id| {
                s.snapshot
                    .sessions
                    .iter()
                    .flat_map(|space| &space.blocks)
                    .any(|block| {
                        &block.block_id == id
                            && block.statuses.iter().any(|report| {
                                matches!(report.app.as_str(), "claude-code" | "codex")
                            })
                    })
            })
    })
    .context("Rex did not report provider identities for the fixture terminals")?;
    let key = |id: &str| format!("terminal-tab/{id}");
    let live = |s: &State, id: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == id)
    };
    let all_shells = |rt: &Runtime<State>| {
        rt.find("terminal-tab-scroll/all-shells").is_some()
            && rt.find(&key(&f.claude)).is_none()
            && rt.find(&key(&f.codex)).is_none()
            && rt.find(&key(&f.remote_codex)).is_none()
            && [&f.west, &f.east, &f.remote_shell]
                .into_iter()
                .all(|id| rt.find(&key(id)).is_some())
            && rt
                .find(&format!("terminal-window/{}", f.mixed_window))
                .is_some()
    };
    if f.reopen {
        space_order::confirm(rt, [&f.remote_space, &f.home, &f.solo_space])?;
        ensure!(
            rt.find("terminal-tab-scroll/all-shells").is_none()
                && rt.find(&key(&f.claude)).is_none()
                && rt.find(&key(&f.remote_codex)).is_none(),
            "A new process did not restore the saved This space shell filter"
        );
        ensure!(
            width(&rt.state, Pane::Sidebar) == 96.0 && rt.find("expand-sidebar").is_some(),
            "A fresh app did not restore the compact sidebar",
        );
        ensure!(
            rt.find("command-spaces-scroll").is_none() && live(&rt.state, &f.remote_shell),
            "A fresh app should preserve the hidden Spaces list and the selected Rex shell"
        );
        rt.update(|_, tx| tx.focus("collapse-spaces", true));
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find(&format!("space/{}", f.home)).is_some() && live(&rt.state, &f.remote_shell),
            "Return should reopen Spaces without moving the terminal"
        );
        println!("PASS the Spaces disclosure survives restarting Collie with the same Rex shell");
        println!("PASS the tab scope survives restarting Collie");
        return Ok(());
    }
    let pick_claude = format!("block/{}", f.claude);
    tap(rt, &pick_claude)?;
    wait(rt, |s| live(s, &f.claude))?;
    space_order::run(rt, dir, [&f.home, &f.remote_space, &f.solo_space])?;
    let home_row = format!("space/{}", f.home);
    let west_row = format!("block/{}", f.west);
    let active = rt.state.snapshot.selected.clone();
    ensure!(
        rt.find(&west_row).is_some(),
        "The space should start unfolded"
    );
    rt.update(|_, tx| tx.focus(&home_row, true));
    step(rt);
    for folded in [true, false] {
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find(&west_row).is_none() == folded
                && rt.state.snapshot.selected == active
                && rt
                    .elements()
                    .iter()
                    .any(|node| { node.focused && node.key.as_deref() == Some(home_row.as_str()) }),
            "Return should change only the focused space's disclosure (folded: {folded})"
        );
    }
    println!(
        "PASS Return folds and reopens the focused full sidebar space without moving the terminal"
    );
    prove_compact_sidebar(rt, dir, &f.home, &f.west, [&f.codex, &f.remote_codex])?;
    tap(rt, &pick_claude)?;
    wait(rt, |s| live(s, &f.claude))?;
    ensure!(
        all_shells(rt),
        "The fresh strip should list shells from every space and keep agent-only tabs in Agents"
    );
    let preview = collie::backend::Target {
        session: f.home.clone(),
        block: f.codex.clone(),
    };
    prove_sidebar_agent_preview(rt, dir, &preview)?;
    tap(rt, &pick_claude)?;
    wait(rt, |s| live(s, &f.claude))?;
    let epoch = rt.state.snapshot.connection_epoch;
    let mut shortcut = app_chord('t');
    shortcut.mods.alt = true;
    rt.key(shortcut.clone());
    step(rt);
    ensure!(
        rt.find(&key(&f.claude)).is_none()
            && rt.find(&key(&f.remote_shell)).is_none()
            && rt.find(&key(&f.west)).is_some()
            && live(&rt.state, &f.claude),
        "The current-space shell filter duplicated an agent or moved focus"
    );
    rt.key(shortcut);
    step(rt);
    ensure!(
        all_shells(rt) && live(&rt.state, &f.claude) && rt.state.snapshot.connection_epoch == epoch,
        "The shared shell strip lost a split, surfaced an agent-only tab, or moved terminal focus"
    );
    let (x, y) = rt.find(&key(&f.west)).context("West shell tab")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("move-right"))?;
    let windows = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == f.home)
            .map(|space| {
                let window_for = |id: &str| {
                    space
                        .blocks
                        .iter()
                        .find(|block| block.block_id == id)
                        .and_then(|block| block.window_id.as_ref())
                        .and_then(|id| {
                            space
                                .windows
                                .iter()
                                .position(|window| &window.window_id == id)
                        })
                };
                (
                    window_for(&f.west),
                    window_for(&f.east),
                    window_for(&f.codex),
                )
            })
    };
    let west_after_east = |s: &State| {
        windows(s).is_some_and(|(west, east, codex)| {
            matches!((west, east, codex),
        (Some(west), Some(east), Some(codex)) if codex < east && east < west)
        })
    };
    let west_before_east = |s: &State| {
        windows(s).is_some_and(|(west, east, codex)| {
            matches!((west, east, codex),
                (Some(west), Some(east), Some(codex)) if codex < west && west < east)
        })
    };
    wait(rt, west_after_east)
        .context("Moving West right did not pass East and the hidden agent tab")?;
    ensure!(
        live(&rt.state, &f.claude),
        "Moving a background shell stole the live terminal"
    );
    let west_row = format!("block/{}", f.west);
    rt.update(|_, tx| tx.focus(&west_row, true));
    step(rt);
    rt.key(space_order::shift_arrow(Key::Up));
    wait(rt, west_before_east)
        .context("Shift-Up did not move the sidebar shell within its Rex space")?;
    rt.key(space_order::shift_arrow(Key::Down));
    wait(rt, west_after_east).context("Shift-Down did not restore the sidebar shell order")?;
    ensure!(
        live(&rt.state, &f.claude)
            && rt
                .elements()
                .iter()
                .any(|item| { item.key.as_deref() == Some(&west_row) && item.focused }),
        "Moving a sidebar shell changed the live terminal or the keyboard cursor"
    );
    println!("PASS sidebar shell reordering preserves the live agent and hidden tabs");
    space_order::agents(rt).context("Full sidebar agent order")?;
    space_order::pins(rt, dir, false).context("Full sidebar pins")?;
    laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    for _ in 0..20 {
        step(rt);
    }
    let west_tab = key(&f.west);
    let east_tab = key(&f.east);
    let remote_tab = key(&f.remote_shell);
    let east_window = ui::terminal_for(
        &rt.state,
        &collie::backend::Target {
            session: f.home.clone(),
            block: f.east.clone(),
        },
    )
    .and_then(|block| block.window_id.clone())
    .context("Rex East window")?;
    let (west_x, west_y) = rt.find(&west_tab).context("West tab to drag")?;
    rt.pointer_down(west_x, west_y);
    step(rt);
    let (east_x, east_y) = rt.find(&east_tab).context("East drop target")?;
    rt.pointer_move(east_x - 6.0, east_y);
    step(rt);
    ensure!(
        rt.find(&format!("tab-drop-before/{east_window}")).is_some()
            && west_after_east(&rt.state)
            && live(&rt.state, &f.claude),
        "Dragging a shell tab should preview its insertion without moving or selecting a terminal"
    );
    screenshot(rt, &dir.join("dragging-shell-tab-125.png"))?;
    rt.pointer_up(east_x - 6.0, east_y);
    wait(rt, west_before_east).context("Dropping the tab did not update the server order")?;
    for _ in 0..16 {
        step(rt);
    }
    let west = rt.find(&west_tab).context("Moved West tab")?;
    let remote = rt.find(&remote_tab).context("Remote space tab")?;
    drag_terminal(rt, west, remote);
    ensure!(
        west_before_east(&rt.state) && live(&rt.state, &f.claude),
        "Dropping across a space moved or opened a different terminal"
    );
    let west = rt.find(&west_tab).context("West tab after canceled drag")?;
    let (east_x, east_y) = rt.find(&east_tab).context("East drop target")?;
    drag_terminal(rt, west, (east_x + 6.0, east_y));
    wait(rt, west_after_east).context("Dragging Eastward did not restore the tab order")?;
    rt.paste("INPUT_AFTER_TAB_DRAG");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == f.claude && frame.contents().contains("INPUT_AFTER_TAB_DRAG")
        })
    })
    .context("Reordering shell tabs stole the active agent's keyboard")?;
    let active = collie::backend::Target {
        session: f.home.clone(),
        block: f.claude.clone(),
    };
    space_order::competing_tab_move(rt, &west_tab, &east_tab, &active)?;
    ensure!(
        west_after_east(&rt.state),
        "A stale drop changed the Rex shell order"
    );
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    println!("PASS shell tab dragging stays within its Rex space and preserves the active agent");
    let mixed_key = format!("terminal-window/{}", f.mixed_window);
    let mut visible = [
        (key(&f.west), vec![f.west.clone()]),
        (key(&f.east), vec![f.east.clone()]),
        (key(&f.remote_shell), vec![f.remote_shell.clone()]),
        (mixed_key, f.mixed.clone()),
    ];
    visible.sort_by(|a, b| {
        rt.find(&a.0)
            .unwrap()
            .0
            .total_cmp(&rt.find(&b.0).unwrap().0)
    });
    let mut cycle = app_chord(']');
    cycle.mods.shift = true;
    rt.key(cycle);
    wait(rt, |s| visible[0].1.iter().any(|target| live(s, target)))
        .context("Next from an agent-only tab did not open the first shell")?;
    rt.key(app_chord('4'));
    wait(rt, |s| visible[3].1.iter().any(|target| live(s, target)))
        .context("Command-4 did not follow the visible shell order")?;
    rt.key(app_chord('7'));
    step(rt);
    ensure!(
        visible[3].1.iter().any(|target| live(&rt.state, target)),
        "An out-of-range tab shortcut changed the active shell"
    );
    let mut control_tab: rune::KeyEvent = Key::Tab.into();
    control_tab.mods.ctrl = true;
    control_tab.mods.cmd = !cfg!(target_os = "macos");
    rt.key(control_tab.clone());
    wait(rt, |s| visible[0].1.iter().any(|target| live(s, target)))
        .context("Control-Tab did not wrap to the first shell")?;
    control_tab.mods.shift = true;
    rt.key(control_tab);
    wait(rt, |s| visible[3].1.iter().any(|target| live(s, target)))
        .context("Control-Shift-Tab did not wrap to the last shell")?;
    let (x, y) = rt
        .find("terminal-tab-scroll/all-shells")
        .context("Shell tab viewport")?;
    rt.wheel_event(rune::WheelEvent::new(0.0, -64.0).at(x, y).notch(true));
    wait(rt, |s| visible[0].1.iter().any(|target| live(s, target)))
        .context("One wheel notch did not advance to the next shell")?;
    let touch = |dy, phase| {
        rune::WheelEvent::new(0.0, dy)
            .at(x, y)
            .precise(true)
            .phase(phase)
    };
    rt.wheel_event(touch(-12.0, rune::GesturePhase::Began));
    rt.wheel_event(touch(-8.0, rune::GesturePhase::Moved));
    step(rt);
    ensure!(
        visible[0].1.iter().any(|target| live(&rt.state, target)),
        "A short swipe switched shells"
    );
    rt.wheel_event(touch(-13.0, rune::GesturePhase::Moved));
    rt.wheel_event(touch(-63.0, rune::GesturePhase::Moved));
    step(rt);
    ensure!(
        rt.state
            .snapshot
            .selected
            .as_ref()
            .is_some_and(|target| visible[1].1.contains(&target.block)),
        "A continuous swipe did not stick to one tab switch at a time"
    );
    rt.wheel_event(touch(0.0, rune::GesturePhase::Ended));
    let mut momentum = touch(-100.0, rune::GesturePhase::Began);
    momentum.momentum = true;
    rt.wheel_event(momentum);
    step(rt);
    ensure!(
        rt.state
            .snapshot
            .selected
            .as_ref()
            .is_some_and(|target| visible[1].1.contains(&target.block)),
        "Trackpad momentum switched shells after lifting fingers"
    );
    rt.wheel_event(touch(0.0, rune::GesturePhase::Ended));
    rt.wheel_event(rune::WheelEvent::new(-90.0, -8.0).at(x, y).precise(true));
    step(rt);
    ensure!(
        rt.state
            .snapshot
            .selected
            .as_ref()
            .is_some_and(|target| visible[1].1.contains(&target.block)),
        "A horizontal swipe switched the selected shell"
    );
    tap(rt, &key(&f.remote_shell))?;
    wait(rt, |s| live(s, &f.remote_shell))?;
    let switch_scope = |rt: &mut Runtime<State>| -> Result<()> {
        ensure!(
            rt.find("tab-scope").is_none(),
            "The shell strip should leave room for tabs with Actions closed"
        );
        tap(rt, "terminal-actions")?;
        tap(rt, "tab-scope")?;
        ensure!(rt.find("terminal-action-strip").is_none());
        Ok(())
    };
    switch_scope(rt)?;
    ensure!(
        rt.find(&key(&f.remote_shell)).is_some()
            && rt.find(&key(&f.remote_codex)).is_none()
            && rt.find(&key(&f.west)).is_none(),
        "Restoring This space did not follow the newly active space"
    );
    switch_scope(rt)?;
    ensure!(all_shells(rt), "All shells did not reopen");
    let measured = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .find(|entry| entry.key.as_deref() == Some(key))
            .map(|entry| entry.rect)
    };
    let [_, strip_top, _, strip_height] =
        measured(rt, "terminal-tab-scroll/all-shells").context("Shell strip")?;
    let [_, tab_top, _, tab_height] =
        measured(rt, &key(&f.remote_shell)).context("Selected remote shell tab")?;
    ensure!(
        tab_top > strip_top && tab_top + tab_height < strip_top + strip_height,
        "The active tab should sit inside the shell strip"
    );
    screenshot(rt, &dir.join("command-all-shell-tabs.png"))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    let [left, _, viewport, _] =
        measured(rt, "terminal-tab-scroll/all-shells").context("Resized shell strip")?;
    let [x, _, tab_width, _] =
        measured(rt, &key(&f.remote_shell)).context("Selected remote shell tab")?;
    ensure!(
        x >= left - 0.5 && x + tab_width <= left + viewport + 0.5,
        "The active shell tab ({x:.0} + {tab_width:.0}) was clipped by the resized strip ({left:.0} + {viewport:.0})"
    );
    screenshot(rt, &dir.join("command-shell-tabs-laptop.png"))?;
    laptop_scale(rt, true);
    rt.set_viewport((640.0, 640.0), 1.0);
    let first = &visible[0].0;
    let last = &visible[3].0;
    rt.update(|_, tx| {
        tx.focus(first, true);
        tx.scroll_into_view(first);
    });
    for _ in 0..5 {
        step(rt);
    }
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(last.as_str()) && node.visible[2] + 1.0 < node.rect[2]
        }),
        "The narrow shell strip should have a tab beyond its visible edge"
    );
    rt.key(Key::End.into());
    for _ in 0..5 {
        step(rt);
    }
    visible_controls(rt, &[last])?;
    ensure!(focused(rt, last) && live(&rt.state, &f.remote_shell));
    screenshot(rt, &dir.join("command-shell-tabs-overflow.png"))?;
    rt.key(Key::Home.into());
    for _ in 0..5 {
        step(rt);
    }
    visible_controls(rt, &[first])?;
    ensure!(focused(rt, first) && live(&rt.state, &f.remote_shell));
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    switch_scope(rt)?;
    tap(rt, &format!("block/{}", f.agent_only))?;
    wait(rt, |s| live(s, &f.agent_only))?;
    ensure!(
        rt.find("tab-scope").is_none()
            && rt.find("terminal-actions").is_some()
            && rt.find("new-terminal").is_some()
            && !rt.elements().iter().any(|node| node
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("terminal-tab-scroll/"))),
        "An agent-only space should offer Actions and New Terminal without a shell strip"
    );
    rt.update(|_, tx| tx.focus("terminal-actions", true));
    step(rt);
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(key) && item.focused)
    };
    for _ in 0..10 {
        if focused(rt, "tab-scope") {
            break;
        }
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        focused(rt, "tab-scope"),
        "The Actions menu should let the keyboard reach the shell scope command"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        all_shells(rt) && live(&rt.state, &f.agent_only) && focused(rt, "terminal-actions"),
        "Revealing other shells should keep the active terminal and return focus to Actions"
    );
    rt.key(palette_chord());
    step(rt);
    rt.paste("show shells in this space");
    step(rt);
    tap(rt, "palette-command/tab-scope")?;
    step(rt);
    ensure!(
        !all_shells(rt) && live(&rt.state, &f.agent_only),
        "The palette should narrow the shell strip without changing the active terminal"
    );
    tap(rt, &format!("block/{}", f.remote_shell))?;
    wait(rt, |s| live(s, &f.remote_shell))?;
    tap(rt, "collapse-spaces")?;
    ensure!(
        rt.find("command-spaces-scroll").is_none()
            && rt.find("command-agents-scroll").is_some()
            && live(&rt.state, &f.remote_shell),
        "Hiding Spaces should preserve Agents and the active shell"
    );
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focused && node.key.as_deref() == Some("collapse-spaces") }),
        "Focus cycling from a shell should reach the collapsed Spaces disclosure"
    );
    screenshot(rt, &dir.join("command-spaces-collapsed.png"))?;
    let (x, y) = rt
        .find("resize-sidebar")
        .context("Spaces and Agents divider")?;
    let shift = 96.0 - width(&rt.state, Pane::Sidebar);
    drag_terminal(rt, (x, y), (x + shift, y));
    println!(
        "PASS shell tabs across Rex spaces preserve focus, group splits, and support keyboard, wheel, and reorder controls"
    );
    Ok(())
}

fn prove_split_takeover(
    rt: &mut Runtime<State>,
    target: &collie::backend::Target,
    trace: &Path,
) -> Result<()> {
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut other = runtime.block_on(Backend::connect(&std::env::var("COLLIE_SOCKET")?))?;
    runtime.block_on(other.take_size(target, 88, 17))?;
    wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere
            && std::fs::read_to_string(trace)
                .is_ok_and(|trace| trace.lines().last() == Some("88x17"))
    })?;
    let previous = std::fs::read_to_string(trace)?.lines().count();
    let (cols, rows) = rt.state.terminal_size;
    let expected = format!("{cols}x{rows}");
    ensure!(
        expected != "96x30" && expected != "88x17",
        "Resize proof needs a distinct measured grid"
    );
    tap(rt, "take-control")?;
    // Allow the real PTY to observe the first resize before the next UI poll can refit it.
    std::thread::sleep(Duration::from_millis(80));
    wait(rt, |s| {
        s.snapshot.interactive
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                &frame.target == target && frame.columns == cols && frame.height() == rows
            })
            && std::fs::read_to_string(trace)
                .is_ok_and(|trace| trace.lines().last() == Some(&expected))
    })?;
    let trace = std::fs::read_to_string(trace)?;
    let changes: Vec<_> = trace.lines().skip(previous).collect();
    ensure!(
        !changes.is_empty() && changes.iter().all(|change| *change == expected),
        "Resize here sent an intermediate PTY size. Expected {expected}; observed {changes:?}"
    );
    println!(
        "PASS explicit split size ownership transfers straight to its measured {expected} grid"
    );
    Ok(())
}

fn assert_active_pane_caret(rt: &Runtime<State>, active: &str) -> Result<()> {
    let active = format!("split-pane/{active}");
    let elements = rt.elements();
    let pane = elements
        .iter()
        .find(|node| node.key.as_deref() == Some(&active) && !node.exiting)
        .with_context(|| format!("Cannot find active pane {active}"))?;
    let shapes: Vec<_> = elements
        .iter()
        .filter(|node| {
            node.key.as_deref() == Some("terminal-cursor-shape")
                && !node.exiting
                && node.visible[2] > 0.0
                && node.visible[3] > 0.0
        })
        .map(|node| node.path.as_str())
        .collect();
    ensure!(
        matches!(shapes.as_slice(), [path] if path.strip_prefix(&pane.path).is_some_and(|rest| rest.starts_with('/'))),
        "Only the input pane {active} should show a caret, found {shapes:?}"
    );
    Ok(())
}

fn prove_splits(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    use collie::{
        backend::Target,
        worker::{Command, InputRequirement},
    };

    #[derive(serde::Deserialize)]
    struct Fixture {
        session: String,
        window: String,
        left: String,
        right: String,
        scratch: String,
        cwd: String,
        size_trace: Option<PathBuf>,
        #[serde(default)]
        cursor_proof: bool,
        companion_primary: Option<String>,
    }
    let Fixture {
        session,
        window,
        left,
        right,
        scratch,
        cwd,
        size_trace,
        cursor_proof,
        companion_primary,
    } = serde_json::from_str(fixture)?;
    let target = |block: &str| Target {
        session: session.clone(),
        block: block.to_owned(),
    };
    let left_key = format!("split-pane/{left}");
    let right_key = format!("split-pane/{right}");
    let right_target = target(&right);
    let left_target = target(&left);
    let live = |s: &State, block: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == block)
    };
    wait(rt, |s| {
        live(s, &left)
            && s.snapshot
                .split_panes
                .get(&right_target)
                .is_some_and(|output| {
                    output
                        .as_ref()
                        .is_ok_and(|frame| frame.contents().contains("LOGS_PANE_READY"))
                })
    })
    .context("Rex split did not show the two live terminals")?;
    if let Some(primary) = companion_primary {
        laptop_scale(rt, true);
        rt.set_viewport((1280.0, 800.0), 1.0);
        for _ in 0..5 {
            step(rt);
        }
        let surface = format!("split-output/{right}-viewport");
        prove_passive_momentum(
            rt,
            dir,
            &left_target,
            &surface,
            "split",
            &format!("split-return-live/{right}"),
            |s| {
                let frame = s.snapshot.split_panes.get(&right_target)?.as_ref().ok()?;
                Some(frame.reading_history)
            },
        )?;
        let pinned = target(&scratch);
        tap(rt, &format!("terminal-tab/{scratch}"))?;
        wait(rt, |s| live(s, &scratch)).context("Open the scratch terminal before pinning it")?;
        if rt.find("pin-terminal").is_none() {
            tap(rt, "terminal-actions")?;
        }
        tap_terminal_action(rt, "pin-terminal")?;
        tap(rt, &format!("terminal-tab/{primary}"))?;
        let history = |s: &State| {
            let preview = s.snapshot.companion.as_ref()?;
            let frame = preview.output.as_ref().ok()?;
            (frame.target == pinned).then_some(frame.reading_history)
        };
        wait(rt, |s| history(s) == Some(false) && live(s, &primary))
            .context("Open the primary terminal beside the pinned scratch terminal")?;
        return prove_passive_momentum(
            rt,
            dir,
            &target(&primary),
            "companion-output-viewport",
            "companion",
            "companion-return-live",
            history,
        );
    }
    if PROOF_VIEW_BUILDS.get().is_some() {
        prove_preview_resize(rt, &format!("split-output/{right}-viewport"))?;
    }
    if let Some(trace) = &size_trace {
        prove_split_takeover(rt, &left_target, trace)?;
    }
    let active_title = |rt: &Runtime<State>, title: &str| {
        rt.elements().iter().any(|element| {
            element.key.as_deref() == Some("terminal-task-title")
                && element.text.as_deref() == Some(title)
                && element.visible[2] > 40.0
                && element.visible[2] + 0.5 >= element.rect[2]
        })
    };
    screenshot(rt, &dir.join("rex-horizontal.png"))?;
    if cursor_proof {
        assert_active_pane_caret(rt, &left)?;
    }
    ensure!(
        active_title(rt, "Build shell"),
        "The terminal header did not identify the focused Build shell"
    );
    prove_passive_history(
        rt,
        &format!("split-output/{right}-viewport"),
        &left_target,
        |s| {
            s.snapshot
                .split_panes
                .get(&right_target)?
                .as_ref()
                .ok()
                .map(|frame| frame.reading_history)
        },
    )?;
    let status = format!("split-status/{right}");
    let attention = format!("split-attention/{right}");
    let paint_near = |actual: rune::Color, theme_color| {
        let expected = ui::color(theme_color);
        (actual.r - expected.r).abs() < 0.015
            && (actual.g - expected.g).abs() < 0.015
            && (actual.b - expected.b).abs() < 0.015
    };
    for (kind, caption, reason) in [
        ("question", "Question", "Open question"),
        ("approval", "Approval", "Approval requested"),
    ] {
        rt.update(|s, _| {
            s.attention.questions.push(collie::hq::Question {
                id: format!("split-fixture-{kind}"),
                agent: None,
                target: right_target.clone(),
                body: "Fixture only".into(),
                created: 0,
                kind: kind.into(),
                review: None,
                details: None,
            });
        });
        step(rt);
        rt.frame(0.35);
        let nodes = rt.elements();
        let badge = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some(&attention));
        let marker = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some(&status));
        ensure!(
            marker.is_some_and(|node| paint_near(node.fill, crate::theme::BLOCKED)
                && node.help.as_deref() == Some(reason))
                && badge.is_some_and(
                    |node| node.text.as_deref() == Some(caption) && node.visible[2] > 28.0
                )
                && rt.state.snapshot.selected.as_ref() == Some(&left_target),
            "The passive Logs pane did not identify its own {kind}. Badge {:?}, marker {:?}, active {:?}",
            badge.map(|node| (&node.text, node.visible)),
            marker.map(|node| (node.fill, &node.help)),
            rt.state
                .snapshot
                .selected
                .as_ref()
                .map(|target| &target.block)
        );
        if kind == "approval" {
            screenshot(rt, &dir.join("rex-split-passive-approval.png"))?;
        }
        rt.update(|s, _| {
            s.attention
                .questions
                .retain(|question| !question.id.starts_with("split-fixture-"));
        });
        step(rt);
        rt.frame(0.35);
        ensure!(
            rt.find(&attention).is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some(&status)
                        && paint_near(node.fill, crate::theme::MUTED)),
            "The passive pane kept a stale request marker"
        );
    }
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "copy-working-directory")?;
    ensure!(
        clipboard.text().as_deref() == Some(&cwd)
            && rt.state.snapshot.selected.as_ref() == Some(&left_target)
            && rt.find("terminal-program-reports").is_none(),
        "The Activity inspector did not copy the exact shell directory"
    );
    let rect = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .map(|element| element.rect)
            .with_context(|| format!("Missing pane geometry for {key}"))
    };
    let a = rect(rt, &left_key)?;
    let b = rect(rt, &right_key)?;
    ensure!(
        a[0] + a[2] <= b[0] + 1.0 && a[2] > b[2] && (a[3] - b[3]).abs() < 1.0,
        "Collie did not honor the proportions or direction of the Rex split: {a:?} {b:?}"
    );
    ensure!(
        rt.find(&format!("terminal-window/{window}")).is_some()
            && rt.find(&format!("terminal-tab/{left}")).is_none()
            && rt.find(&format!("terminal-tab/{right}")).is_none(),
        "A split window should have a single top-level tab"
    );
    tap(rt, "terminal")?;
    let size = rt.state.terminal_size;
    rt.update(State::open_notifications);
    step(rt);
    ensure!(
        rt.find("notification-dialog").is_some()
            && rect(rt, &left_key)? == a
            && rect(rt, &right_key)? == b
            && rt.state.terminal_size == size
            && rt.state.snapshot.split_panes.contains_key(&right_target),
        "Opening Notifications must leave the existing live split and grid in place"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("notification-dialog").is_none()
            && rt.state.snapshot.selected == Some(left_target.clone()),
        "Closing Notifications must restore the original split pane"
    );
    let (x, y) = rt
        .find(&format!("split-output/{right}-viewport"))
        .context("Passive pane output")?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&right_target)
            && rt.state.snapshot.frame.is_none(),
        "The repro must deliver input after pane focus and before its new active frame"
    );
    rt.key(Key::Text("z".into()).into());
    rt.paste("RIGHT_PANE_INPUT");
    rt.frame(0.0);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == right && frame.contents().contains("zRIGHT_PANE_INPUT")
        })
    })
    .context("The focused pane lost the first key or paste while its frame attached")?;
    screenshot(rt, &dir.join("rex-horizontal-logs-focus.png"))?;
    if cursor_proof {
        assert_active_pane_caret(rt, &right)?;
        println!(
            "PASS only the active terminal shows its cursor while focus crosses the Rex split"
        );
    }
    ensure!(
        active_title(rt, "Logs shell"),
        "The terminal header did not follow focus to the Logs shell"
    );
    let stale = rt.state.snapshot.selection_ack;
    rt.update(|s, tx| {
        s.open_terminal(&left_target, tx);
        s.open_terminal(&right_target, tx);
        s.send(Command::Input(
            right_target.clone(),
            json!({"type":"paste","payload":{"text":"STALE_PANE_INPUT"}}).into(),
            s.snapshot.connection_epoch,
            InputRequirement::Selection(stale),
        ));
    });
    rt.paste("FRESH_PANE_INPUT");
    rt.frame(0.0);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == right_target && frame.contents().contains("FRESH_PANE_INPUT")
        })
    })
    .with_context(|| {
        format!(
            "Current-visit input did not arrive; active pane output: {:?}",
            rt.state
                .snapshot
                .frame
                .as_ref()
                .map(|frame| frame.contents())
        )
    })?;
    ensure!(
        rt.state
            .snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| !frame.contents().contains("STALE_PANE_INPUT")),
        "Input tagged for an earlier visit reached the reopened pane"
    );
    wait(rt, |s| {
        s.snapshot
            .split_panes
            .get(&left_target)
            .is_some_and(|output| {
                output.as_ref().is_ok_and(|frame| {
                    frame.contents().contains("BUILD_PANE_READY")
                        && !frame.contents().contains("RIGHT_PANE_INPUT")
                })
            })
    })
    .context("A fast round trip lost the independently streamed peer pane")?;
    rt.key(app_chord('2'));
    wait(rt, |s| {
        live(s, &scratch) && s.snapshot.split_panes.is_empty()
    })
    .context("Switching to the second tab did not pause the split preview streams")?;
    ensure!(
        rt.state.snapshot.split_panes.is_empty() && rt.find("rex-window-panes").is_none(),
        "The second tab still showed the previous split panes"
    );
    rt.key(app_chord('1'));
    wait(rt, |s| live(s, &right)).context("The split tab did not restore its last focused pane")?;
    if std::env::var_os("COLLIE_TEST_PANE_DRAG").is_some() {
        prove_pane_drag(rt, dir, &right_target, &left_target, &window)?;
    }
    let leader_proof = std::env::var_os("COLLIE_TEST_SPLIT_LEADER").is_some();
    let swap_proof = std::env::var_os("COLLIE_TEST_PANE_SWAP").is_some();
    let leader = |rt: &mut Runtime<State>, key: Key| {
        rt.key(terminal_prefix_chord());
        let mut event: rune::KeyEvent = key.into();
        event.mods.shift = matches!(&event.key, Key::Text(s) if s == "%" || s == "\"");
        rt.key(event);
        step(rt);
    };
    if leader_proof {
        tap(rt, "show-shortcuts")?;
        tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        tap(rt, "close-shortcuts")?;
        tap(rt, "terminal")?;
        leader(rt, Key::Text("h".into()));
        wait(rt, |s| live(s, &left)).context("Ctrl-A h did not select the pane to the left")?;
        leader(rt, Key::Right);
        wait(rt, |s| live(s, &right))
            .context("Ctrl-A Right did not select the pane to the right")?;
        let interaction = rt.state.terminal_interaction_revision;
        rt.repeat_key(Key::Right.into());
        step(rt);
        ensure!(
            live(&rt.state, &right) && rt.state.terminal_interaction_revision == interaction,
            "A held direction sent input to the new pane"
        );
        if swap_proof {
            let swap = |rt: &mut Runtime<State>, key: Key| {
                rt.key(terminal_prefix_chord());
                let mut event: rune::KeyEvent = key.into();
                event.mods.shift = true;
                rt.key(event.clone());
                event
            };
            let placed = |s: &State, right_first| {
                let split = s
                    .snapshot
                    .sessions
                    .iter()
                    .find(|space| space.session_id == session)
                    .and_then(|space| space.windows.iter().find(|item| item.window_id == window))
                    .and_then(|window| window.tiled())
                    .and_then(|layout| layout.split.as_ref());
                split.is_some_and(|split| {
                    let (first, second) = if right_first {
                        (&right, &left)
                    } else {
                        (&left, &right)
                    };
                    split.before.contains(first)
                        && split.after.contains(second)
                        && (split.ratio - 0.58).abs() < 0.0001
                })
            };
            let selection = rt.state.selection_request;
            let event = swap(rt, Key::Left);
            rt.paste("\r\nPANE_SWAP_TYPED_DURING\r\n");
            wait(rt, |s| placed(s, true) && live(s, &right)).context(
                "Ctrl-A Shift-Left did not swap the Rex panes while keeping the active pane",
            )?;
            ensure!(
                rect(rt, &right_key)?[0] < rect(rt, &left_key)?[0]
                    && rt.state.selection_request == selection
                    && rt
                        .elements()
                        .iter()
                        .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
                "Swapping should move the rendered panes without reselecting or blurring the terminal"
            );
            wait(rt, |s| {
                s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == right_target
                        && frame.contents().contains("PANE_SWAP_TYPED_DURING")
                })
            })
            .context("The original program did not receive input queued during the pane swap")?;
            let interaction = rt.state.terminal_interaction_revision;
            rt.repeat_key(event);
            step(rt);
            ensure!(
                rt.state.terminal_interaction_revision == interaction,
                "A held swap key typed into the moved terminal"
            );
            rt.paste("\r\nPANE_SWAP_TYPED_AFTER");
            wait(rt, |s| {
                s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == right_target
                        && frame.contents().contains("PANE_SWAP_TYPED_AFTER")
                })
            })
            .with_context(|| {
                format!(
                    "The original program did not receive input after the pane swap. Output {:?}",
                    rt.state
                        .snapshot
                        .frame
                        .as_ref()
                        .map(|frame| frame.contents())
                )
            })?;
            screenshot(rt, &dir.join("rex-keyboard-swapped.png"))?;
            swap(rt, Key::Right);
            rt.key(app_chord('2'));
            wait(rt, |s| placed(s, false) && live(s, &scratch))
                .context("The pending swap stole focus from the newly selected tab")?;
            ensure!(
                rt.state.selection_request == selection.wrapping_add(1),
                "A pending swap reselected a terminal after the tab change"
            );
            rt.key(app_chord('1'));
            wait(rt, |s| live(s, &right))
                .context("Returning to the split lost its last active pane")?;
            println!("PASS swapping panes preserves geometry, input, and a later tab selection");
        }
        leader(rt, Key::Text("/".into()));
        ensure!(
            rt.elements().iter().any(|element| element.focused
                && element.key.as_deref() == Some("terminal-search-input")),
            "Ctrl-A / did not focus the terminal's own output search"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            live(&rt.state, &right),
            "Terminal search left its active pane"
        );
        leader(rt, Key::Text("\"".into()));
    } else {
        tap_terminal_action(rt, "split-down")?;
    }
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.session == session
                && frame.target.block != left
                && frame.target.block != right
                && frame.target.block != scratch
                && ui::terminal_for(s, &frame.target).is_some_and(|block| block.cwd == cwd)
        })
    })
    .context("Splitting the focused pane did not create and open a shell in its directory")?;
    let added = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("New pane has no address")?;
    let added_key = format!("split-pane/{}", added.block);
    let b = rect(rt, &right_key)?;
    let c = rect(rt, &added_key)?;
    ensure!(
        b[1] + b[3] <= c[1] + 1.0 && (b[0] - c[0]).abs() < 1.0 && (b[2] - c[2]).abs() < 1.0,
        "The new shell was not placed under its anchor: {b:?} {c:?}"
    );
    screenshot(rt, &dir.join("rex-nested.png"))?;
    let arrows = |key| {
        let mut event = app_chord('d');
        event.key = key;
        event.mods.alt = true;
        event
    };
    let split_state = |rt: &Runtime<State>| {
        format!(
            "selected {:?}, frame {:?}, split visible {}, compact tools {}",
            rt.state
                .snapshot
                .selected
                .as_ref()
                .map(|target| &target.block),
            rt.state
                .snapshot
                .frame
                .as_ref()
                .map(|frame| &frame.target.block),
            crate::command_ui::split::visible(&rt.state),
            crate::command_ui::terminal_tools::compact(&rt.state),
        )
    };
    rt.key(arrows(Key::Up));
    wait(rt, |s| live(s, &right))
        .with_context(|| format!("Up did not select the pane above ({})", split_state(rt)))?;
    rt.key(arrows(Key::Down));
    wait(rt, |s| live(s, &added.block))
        .with_context(|| format!("Down did not select the pane below ({})", split_state(rt)))?;
    if std::env::var_os("COLLIE_TEST_PANE_RECENCY").is_some() {
        use collie::backend::{Axis, SplitBoundary};
        let nested = |s: &State| {
            let top = s
                .snapshot
                .sessions
                .iter()
                .find(|space| space.session_id == session)?
                .windows
                .iter()
                .find(|pane| pane.window_id == window)?
                .tiled()?
                .split
                .as_ref()?;
            let branch = if top.before.contains(&added.block) {
                &top.before
            } else {
                &top.after
            };
            let divider = branch.split.as_ref()?;
            (divider.before.contains(&right) && divider.after.contains(&added.block))
                .then(|| (divider.split_id.clone(), divider.ratio))
        };
        let (id, original_ratio) =
            nested(&rt.state).context("Missing the divider above the recent pane")?;
        let boundary = SplitBoundary {
            id,
            session: session.clone(),
            direction: Axis::Vertical,
            before: right.clone(),
            after: added.block.clone(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut external = runtime.block_on(Backend::connect(&std::env::var("COLLIE_SOCKET")?))?;
        for ratio in [0.72, 0.5] {
            runtime.block_on(external.resize_split(&boundary, ratio))?;
            wait(rt, |s| {
                nested(s).is_some_and(|(_, actual)| (actual - ratio).abs() < 0.001)
            })?;
            rt.key(arrows(Key::Left));
            wait(rt, |s| live(s, &left)).context("Left did not focus the full-height pane")?;
            rt.key(arrows(Key::Right));
            wait(rt, |s| live(s, &added.block))
                .with_context(|| format!("Right did not return to the most recently focused pane on the same edge at ratio {ratio}"))?;
        }
        command(rt, "printf 'PANE_RECENCY_%s\\n' INPUT")?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == added && frame.contents().contains("PANE_RECENCY_INPUT")
            })
        })?;
        screenshot(rt, &dir.join("rex-most-recent-neighbor.png"))?;
        runtime.block_on(external.resize_split(&boundary, original_ratio))?;
        println!(
            "PASS directional focus remembers the recently used pane along equal and unequal splits"
        );
    }
    if leader_proof {
        leader(rt, Key::Text("z".into()));
    } else {
        tap_terminal_action(rt, "pane-zoom")
            .with_context(|| format!("Opening zoom on the focused pane ({})", split_state(rt)))?;
    }
    ensure!(
        rt.find("rex-window-panes").is_none(),
        "Pressing Zoom did not hide the split layout ({})",
        split_state(rt)
    );
    wait(rt, |s| s.snapshot.split_panes.is_empty())
        .with_context(|| format!("Zoom did not pause its peer streams ({})", split_state(rt)))?;
    ensure!(
        rt.find("rex-window-panes").is_none() && rect(rt, "terminal")?[2] > c[2],
        "Zoom did not expand the focused terminal"
    );
    visible_controls(rt, &["shell-tab-zoom"])?;
    screenshot(rt, &dir.join("rex-zoomed.png"))?;
    ensure!(
        rt.find("pane-zoom").is_some(),
        "The zoomed pane lost its restore control ({})",
        split_state(rt),
    );
    tap_terminal_action(rt, "pane-zoom").context("Restoring the split from its zoomed pane")?;
    wait(rt, |s| s.snapshot.split_panes.contains_key(&right_target))
        .context("Restoring the split did not restart the right pane's preview")?;
    ensure!(
        rt.find("shell-tab-zoom").is_none(),
        "Restoring the split kept the zoom marker"
    );
    laptop_scale(rt, true);
    for _ in 0..4 {
        step(rt);
    }
    tap(rt, "terminal-actions")?;
    tap_terminal_action(rt, "pane-zoom")?;
    wait(rt, |s| s.snapshot.split_panes.is_empty())
        .context("Compact zoom did not pause its peer streams")?;
    ensure!(
        rt.find("terminal-action-strip").is_none() && rt.find("pane-zoom").is_some(),
        "A zoomed pane needs a visible Show panes control when Actions closes"
    );
    visible_controls(rt, &["pane-zoom", "terminal-actions"])?;
    tap(rt, "terminal-actions")?;
    ensure!(
        rt.elements().iter().any(|item| {
            item.key.as_deref() == Some("close-terminal")
                && item.label.as_deref() == Some("Close pane")
        }),
        "The compact zoomed split should say Close pane."
    );
    tap(rt, "terminal-actions")?;
    screenshot(rt, &dir.join("rex-compact-zoomed.png"))?;
    let sidebar = rect(rt, "command-sidebar")?[3];
    let spaces = rect(rt, "command-spaces-pane")?[3];
    ensure!(
        rt.find("command-agents-pane").is_none() && spaces >= sidebar - 60.0,
        "A terminal-only profile gave {spaces:.0} of {sidebar:.0} sidebar points to Spaces."
    );
    let handle = rt
        .find("resize-sidebar")
        .context("Spaces sidebar divider")?;
    drag_terminal(rt, handle, (handle.0 - 92.0, handle.1));
    ensure!(
        rt.find("expand-sidebar").is_some() && rt.find("command-agents-pane").is_none(),
        "Narrowing the terminal-only sidebar restored the empty Agents section."
    );
    screenshot(rt, &dir.join("rex-terminal-only-rail.png"))?;
    tap(rt, "expand-sidebar")?;
    tap_terminal_action(rt, "pane-zoom")?;
    wait(rt, |s| s.snapshot.split_panes.contains_key(&right_target))
        .context("Compact Show panes did not restart the right pane's preview")?;
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    let split_geometry = |rt: &Runtime<State>| {
        let rects = ["terminal", left_key.as_str(), right_key.as_str()]
            .map(|key| rt.presented(key).map(|(rect, _)| rect));
        (rects, rt.state.terminal_size)
    };
    let geometry = split_geometry(rt);
    ensure!(geometry.0.iter().all(Option::is_some));
    return_on(rt, "terminal-actions")?;
    return_on(rt, "close-terminal")?;
    ensure!(
        split_geometry(rt) == geometry,
        "Opening Close should preserve all split pane geometry"
    );
    let expected_prompt = if rt.state.snapshot.selected.as_ref().is_some_and(|target| rt.state.native_close_for(target)) {
        "Close this pane?"
    } else {
        "Close this pane and its running process?"
    };
    ensure!(
        rt.state
            .confirm_close
            .as_ref()
            .is_some_and(|confirm| confirm.target == added)
            && rt
                .elements()
                .iter()
                .any(|item| item.text.as_deref() == Some(expected_prompt)),
        "The close confirmation should identify the selected split pane."
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focus_visible && node.key.as_deref() == Some("cancel-close") }),
        "Keyboard close should initially focus Cancel with a visible ring"
    );
    screenshot(rt, &dir.join("split-close-keyboard.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.confirm_close.is_none()
            && rt.find("terminal-action-strip").is_none()
            && live(&rt.state, &added.block)
            && focused(rt, "terminal-actions"),
        "Canceling Close should return focus to Actions on the same terminal"
    );
    ensure!(
        split_geometry(rt) == geometry,
        "Canceling Close should preserve all split pane geometry"
    );
    tap_terminal_action(rt, "close-terminal")?;
    rt.update(|_, tx| tx.focus_when_shown("confirm-close", true));
    step(rt);
    ensure!(focused(rt, "confirm-close"));
    rt.repeat_key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.confirm_close.is_some() && live(&rt.state, &added.block),
        "A repeated Return must not confirm closing the pane"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        ui::terminal_for(s, &added).is_none() && live(s, &right)
    })
    .context("Closing the lower split did not return to its adjacent pane")?;
    rt.paste("NBR");
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == right_target && frame.contents().contains("NBR"))
    })
    .context("The adjacent pane did not receive input after confirmed close")?;
    ensure!(
        rt.find(&left_key).is_some() && rt.find(&right_key).is_some(),
        "Closing a split shell closed its original siblings"
    );
    let split = |s: &State| {
        let split = s
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == session)?
            .windows
            .iter()
            .find(|item| item.window_id == window)?
            .tiled()?
            .split
            .as_ref()?;
        Some((split.split_id.clone(), split.ratio))
    };
    let (id, _) = split(&rt.state).context("Root divider")?;
    let handle = format!("resize-split/{id}");
    rt.update(|_, tx| tx.focus(&handle, true));
    rt.frame(0.0);
    rt.key(Key::Home.into());
    wait(rt, |s| {
        split(s).is_some_and(|(_, ratio)| (ratio - 0.5).abs() < 0.001)
    })
    .context("A focused split divider did not reset from the keyboard")?;
    let left_before = rect(rt, &left_key)?[2];
    let (x, y) = rt
        .find(&handle)
        .context("Missing horizontal split divider")?;
    drag_terminal(rt, (x, y), (x + 86.0, y));
    wait(rt, |s| split(s).is_some_and(|(_, ratio)| ratio > 0.58))
        .context("Rex did not persist the dragged split divider")?;
    ensure!(
        rect(rt, &left_key)?[2] > left_before + 75.0 && live(&rt.state, &right),
        "Dragging a split did not widen the pane while keeping focus on the surviving terminal"
    );
    screenshot(rt, &dir.join("rex-resized.png"))?;
    let tab_name = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == session)
            .and_then(|space| space.windows.iter().find(|item| item.window_id == window))
            .and_then(|item| item.custom_label().map(str::to_owned))
    };
    let tab_key = format!("terminal-window/{window}");
    tap(rt, "rename-tab")?;
    tap(rt, "rename-default")?;
    wait(rt, |s| tab_name(s).is_none())
        .context("Resetting a tab name did not restore the Rex default")?;
    let name = if std::env::var_os("COLLIE_TEST_PREFIX_RENAME").is_some() {
        if !leader_proof {
            tap(rt, "show-shortcuts")?;
            tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
            tap(rt, "close-shortcuts")?;
        }
        open_prefix_rename(rt, "terminal", "")?;
        rt.paste("Pairing");
        rt.key(Key::Text(",".into()).into());
        rt.key(Key::Text(" lab".into()).into());
        "Pairing, lab"
    } else {
        tap(rt, &tab_key)?;
        ensure!(
            rt.find("rename-value").is_none(),
            "One click should select the tab without opening Rename"
        );
        tap(rt, &tab_key)?;
        ensure!(
            rt.find("rename-value").is_some(),
            "Double-clicking the tab should open its Rename dialog"
        );
        rt.paste("Pairing lab");
        "Pairing lab"
    };
    let viewport = rt.window_viewport();
    let previous_grid = rt.state.terminal_size;
    rt.set_viewport((320.0, 680.0), 1.0);
    rt.set_keyboard_inset(560.0);
    for _ in 0..4 {
        step(rt);
    }
    let (obscured, _) = rt.presented("terminal-viewport").context("Obscured split viewport")?;
    ensure!(obscured[3] <= 1.0, "The fixture needs an obscured terminal: {obscured:?}");
    ensure!(
        rt.state.terminal_size == previous_grid,
        "An obscured pane should keep its previous grid: {previous_grid:?} became {:?}",
        rt.state.terminal_size
    );
    rt.set_keyboard_inset(500.0);
    step(rt);
    visible_controls(rt, &["rename-value", "rename-default", "rename-cancel", "rename-save"])?;
    let ([x, y, width, height], _) = rt.presented("rename-dialog").context("Phone rename dialog")?;
    ensure!(
        x >= 0.0 && y >= 0.0 && x + width <= 320.5 && y + height <= 180.5,
        "Rename must be entirely above the keyboard, got [{x}, {y}, {width}, {height}]"
    );
    ensure!(focused(rt, "rename-value"), "Folding with the keyboard open should keep the rename field focused");
    let (field, _) = rt.presented("rename-value").context("Phone tab name field")?;
    ensure!(field[3] >= 44.0, "The phone name field needs a full touch target: {field:?}");
    screenshot(rt, &dir.join("rex-rename-tab-phone-keyboard.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((840.0, 720.0), 1.0);
    rt.set_touch_controls(true);
    step(rt);
    for key in ["rename-value", "rename-default", "rename-cancel", "rename-save"] {
        let (bounds, _) = rt.presented(key).context("Unfolded tab Rename control")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    ensure!(focused(rt, "rename-value"));
    rt.set_viewport((320.0, 680.0), 1.0);
    rt.set_keyboard_inset(500.0);
    step(rt);
    let (x, y) = rt.find("rename-save").context("Touch Save above the keyboard")?;
    rt.touch(81, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(81, rune::TouchPhase::Ended, x, y, 0.05);
    wait(rt, |s| {
        !crate::command_ui::workspace_overlay_open(s) && tab_name(s).as_deref() == Some(name)
    })?;
    rt.set_keyboard_inset(0.0);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| node.key.as_deref()
            == Some(&format!("terminal-window/{window}"))
            && node.label.as_deref() == Some(name))
            && live(&rt.state, &right),
        "Renaming the Rex tab did not update its title or it changed the focused pane"
    );
    screenshot(rt, &dir.join("rex-renamed-tab.png"))?;
    for (key, expected) in [(']', &scratch), ('[', &right)] {
        let mut event = app_chord(key);
        event.mods.shift = true;
        rt.key(event);
        wait(rt, |s| live(s, expected))
            .context("Bracket navigation did not follow the tab order")?;
    }
    let (x, y) = rt
        .find(&tab_key)
        .context("Missing tab context menu anchor")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.0);
    ensure!(
        rt.resolve_popup(Some("move-left"))
            == Err(rune::PopupMenuError::Disabled("move-left".into())),
        "The first visible tab should have no leftward move"
    );
    rt.resolve_popup(Some("move-right"))
        .context("Opening Move tab right from its context menu")?;
    let at = |s: &State, position: usize| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == session)
            .and_then(|space| space.windows.get(position))
            .is_some_and(|item| item.window_id == window)
    };
    wait(rt, |s| at(s, 1) && live(s, &right))
        .context("The tab menu did not persist order while preserving the active pane")?;
    for (key, position) in [(Key::Left, 0), (Key::Right, 1)] {
        rt.update(|_, tx| tx.focus(&tab_key, true));
        rt.frame(0.0);
        let mut event: rune::KeyEvent = key.into();
        event.mods.alt = true;
        rt.key(event);
        wait(rt, |s| at(s, position) && live(s, &right))
            .context("The focused tab did not move with Option-arrow")?;
    }
    screenshot(rt, &dir.join("rex-ordered-tabs.png"))?;
    rt.key(app_chord('1'));
    wait(rt, |s| live(s, &scratch))
        .context("The first numbered shortcut did not adopt the new order")?;
    if leader_proof {
        let scratch_key = format!("split-pane/{scratch}");
        leader(rt, Key::Text("%".into()));
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target.session == session
                    && frame.target.block != scratch
                    && frame.target.block != left
                    && frame.target.block != right
                    && frame.target != added
            })
        })
        .context("Ctrl-A % did not make a shell next to the active pane")?;
        let sibling = rt.state.snapshot.selected.as_ref().context("New sibling")?;
        let a = rect(rt, &scratch_key)?;
        let b = rect(rt, &format!("split-pane/{}", sibling.block))?;
        ensure!(
            a[0] + a[2] <= b[0] + 1.0 && (a[1] - b[1]).abs() < 1.0,
            "Ctrl-A % put the new shell in the wrong direction"
        );
        println!(
            "PASS Ctrl-A moves between panes, searches output, splits both ways, and zooms the active pane"
        );
    }
    if std::env::var_os("COLLIE_TEST_PANE_DOCK").is_some() {
        rt.key(app_chord('2'));
        wait(rt, |s| live(s, &right))?;
        prove_pane_dock(rt, dir, &right_target, &left_target, &window)?;
    }
    println!(
        "PASS: Rex tiled windows preserve pane focus and output through splits, drag, zoom, rename, and menu or keyboard reordering"
    );
    Ok(())
}

fn prove_preview_resize(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let mut panels = app_chord('\\');
    panels.mods.alt = true;
    rt.key(panels.clone());
    step(rt);
    ensure!(rt.find("command-sidebar").is_none() && rt.find("agent-inspector").is_none());
    let (width, height) = rt.window_viewport();
    let grid = |rt: &Runtime<State>| {
        let preview = rt
            .elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key))
            .context("Missing passive terminal viewport")?;
        Ok::<_, anyhow::Error>((
            rt.state.terminal_size,
            crate::terminal::preview_rows(&rt.state, preview.rect[3]),
        ))
    };
    for _ in 0..3 {
        rt.frame(0.0);
    }
    let mut previous = grid(rt)?;
    let mut stable = 0;
    let mut rebuilt = 0;
    let mut extra = 0;
    let mut crossed = 0;
    let views = || PROOF_VIEW_BUILDS.get().unwrap_or_default();
    for offset in 1..=36 {
        let before = views();
        rt.set_viewport((width, height + offset as f32), 1.0);
        rt.frame(0.0);
        rt.frame(0.0);
        let current = grid(rt)?;
        if current == previous {
            stable += 1;
            let builds = views() - before;
            rebuilt += builds;
            extra += builds.saturating_sub(1);
        }
        crossed += usize::from(current.1 != previous.1);
        previous = current;
    }
    println!(
        "Measured {stable} same-grid resizes, {rebuilt} full view builds, {crossed} passive row boundaries"
    );
    ensure!(
        stable >= 20 && crossed >= 1 && extra == 0,
        "The passive preview should add no view rebuild to a resize within the same grid"
    );
    let output = format!("{}-content", key.trim_end_matches("-viewport"));
    let displayed_rows = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(&output))
            .map(|node| node.rect[3] / crate::terminal::cell_height(&rt.state))
            .context("Missing painted passive terminal content")
    };
    rt.set_viewport((width, height - 240.0), 1.0);
    rt.frame(0.0);
    rt.frame(0.0);
    let start = displayed_rows(rt)?;
    rt.set_viewport((width, height - 183.0), 1.0);
    rt.frame(0.0);
    rt.frame(0.0);
    ensure!(
        displayed_rows(rt)? > start,
        "Crossing a row boundary did not extend the rendered preview"
    );
    rt.set_viewport((width, height), 1.0);
    rt.key(panels);
    step(rt);
    Ok(())
}

fn prove_pane_drag(
    rt: &mut Runtime<State>,
    dir: &Path,
    active: &collie::backend::Target,
    peer: &collie::backend::Target,
    window: &str,
) -> Result<()> {
    let grip = format!("swap-pane-grip/{}", active.block);
    let target_pane = format!("split-pane/{}", peer.block);
    let mark = format!("pane-swap-target/{}", peer.block);
    let anchor = rt.find(&grip).context("Missing active pane swap handle")?;
    let destination = rt
        .find(&target_pane)
        .context("Missing swap destination pane")?;
    let swapped = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == active.session)
            .and_then(|space| space.windows.iter().find(|item| item.window_id == window))
            .and_then(|item| item.tiled())
            .and_then(|layout| layout.split.as_ref())
            .is_some_and(|split| {
                split.before.contains(&active.block)
                    && split.after.contains(&peer.block)
                    && (split.ratio - 0.58).abs() < 0.0001
            })
    };
    let selection = rt.state.selection_request;
    drag_terminal(rt, anchor, (anchor.0 + 1.0, anchor.1 + 1.0));
    ensure!(!swapped(&rt.state), "A click-sized gesture swapped panes");
    rt.pointer_down(anchor.0, anchor.1);
    step(rt);
    rt.pointer_move(destination.0, destination.1);
    step(rt);
    ensure!(
        rt.find(&mark).is_some(),
        "Dragging should mark the exact destination"
    );
    screenshot(rt, &dir.join("rex-swap-drop-target.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    rt.pointer_up(destination.0, destination.1);
    step(rt);
    ensure!(
        !swapped(&rt.state) && rt.find(&mark).is_none(),
        "Escape did not cancel the pane swap"
    );
    drag_terminal(rt, anchor, destination);
    wait(rt, swapped).context("Releasing the pane grip did not swap the actual Rex blocks")?;
    ensure!(
        rt.state.selection_request == selection
            && rt.state.snapshot.selected.as_ref() == Some(active)
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "Dragging a pane moved focus away from its original live terminal"
    );
    let moved = rt
        .find(&grip)
        .context("The pane lost its grip after swapping")?;
    let peer_point = rt
        .find(&target_pane)
        .context("Peer lost its layout after swapping")?;
    ensure!(
        moved.0 < peer_point.0,
        "The captured pane did not move to the left"
    );
    drag_terminal(rt, moved, peer_point);
    wait(rt, |s| !swapped(s))?;
    println!(
        "PASS dragging a tiled pane shows its destination, cancels safely, and keeps the live terminal focused"
    );
    Ok(())
}

fn prove_pane_dock(
    rt: &mut Runtime<State>,
    dir: &Path,
    active: &collie::backend::Target,
    peer: &collie::backend::Target,
    window: &str,
) -> Result<()> {
    use collie::backend::{Axis, Split, SplitBoundary};

    fn split_in<'a>(s: &'a State, session: &str, window: &str) -> Option<&'a Split> {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == session)?
            .windows
            .iter()
            .find(|item| item.window_id == window)?
            .tiled()?
            .split
            .as_ref()
    }

    let grip = format!("swap-pane-grip/{}", active.block);
    let rect = |rt: &Runtime<State>, block: &str| {
        let key = format!("split-pane/{block}");
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(&key))
            .map(|node| node.rect)
            .context("Find the live pane bounds")
    };
    let mark = format!("pane-dock-target/{}", peer.block);
    let selection = rt.state.selection_request;
    let drag_to_edge = |rt: &mut Runtime<State>| -> Result<(f32, f32)> {
        let anchor = rt.find(&grip).context("Active pane drag handle")?;
        let [left, top, width, height] = rect(rt, &peer.block)?;
        let near_bottom = (left + width / 2.0, top + height - 8.0);
        rt.pointer_down(anchor.0, anchor.1);
        step(rt);
        rt.pointer_move(near_bottom.0, near_bottom.1);
        step(rt);
        Ok(near_bottom)
    };
    let split = split_in(&rt.state, &active.session, window).context("Original tiled split")?;
    let ratio = split.ratio;
    let boundary = SplitBoundary {
        id: split.split_id.clone(),
        session: active.session.clone(),
        direction: Axis::Horizontal,
        before: peer.block.clone(),
        after: active.block.clone(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut backend = runtime.block_on(Backend::connect(&socket))?;
    let edge = drag_to_edge(rt)?;
    ensure!(
        rt.find(&mark).is_some(),
        "The fixture needs a held docking target"
    );
    let changed = ratio - 0.04;
    runtime.block_on(backend.resize_split(&boundary, changed))?;
    wait(rt, |s| {
        split_in(s, &active.session, window)
            .is_some_and(|split| (split.ratio - changed).abs() < 0.0001)
    })?;
    ensure!(
        rt.find(&mark).is_none(),
        "The old target survived a Rex layout change"
    );
    rt.pointer_up(edge.0, edge.1);
    step(rt);
    runtime.block_on(backend.resize_split(&boundary, ratio))?;
    wait(rt, |s| {
        split_in(s, &active.session, window).is_some_and(|split| {
            split.split_id == boundary.id && (split.ratio - ratio).abs() < 0.0001
        })
    })
    .context("The stale gesture should preserve the original pane placement")?;
    println!("PASS an external Rex divider change cancels the held docking destination");

    let near_bottom = drag_to_edge(rt)?;
    screenshot(rt, &dir.join("rex-dock-edge.png"))?;
    ensure!(
        rt.find(&mark).is_some()
            && rt
                .find(&format!("pane-swap-target/{}", peer.block))
                .is_none(),
        "An edge drop should mark the docking position. Target {near_bottom:?}, markers {:?}",
        rt.elements()
            .into_iter()
            .filter(|node| node.key.as_deref().is_some_and(|key| {
                key.starts_with("pane-swap-target/") || key.starts_with("pane-dock-target/")
            }))
            .map(|node| (node.key, node.rect, node.visible))
            .collect::<Vec<_>>()
    );
    rt.pointer_up(near_bottom.0, near_bottom.1);
    wait(rt, |s| {
        split_in(s, &active.session, window).is_some_and(|split| {
            split.direction == Axis::Vertical
                && split.before.contains(&peer.block)
                && split.after.contains(&active.block)
                && (split.ratio - 0.5).abs() < 0.0001
        })
    })
    .context("Dropping on the bottom edge should dock below the peer in Rex")?;
    let above = rect(rt, &peer.block)?;
    let below = rect(rt, &active.block)?;
    ensure!(
        above[1] + above[3] <= below[1] + 1.0
            && rt.state.selection_request == selection
            && rt.state.snapshot.selected.as_ref() == Some(active)
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "Docking should rebuild the split around the same focused terminal"
    );
    rt.paste("\rPANE_DOCK_INPUT");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == active && frame.contents().contains("PANE_DOCK_INPUT")
        })
    })
    .context("The original PTY did not receive input after docking")?;
    screenshot(rt, &dir.join("rex-docked-pane.png"))?;
    println!(
        "PASS docking onto a pane edge changes the Rex split direction and preserves keyboard input"
    );
    Ok(())
}

fn prove_sidebar(rt: &mut Runtime<State>, dir: &Path, rows: &str) -> Result<()> {
    let (space, shell) = rows.split_once(',').context("Missing sidebar fixtures")?;
    let space = format!("space/{space}");
    let shell = format!("block/{shell}");
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.snapshot.sessions.len() >= 50
            && s.attention
                .agents
                .iter()
                .filter(|a| a.phase == collie::hq::AgentPhase::Working)
                .count()
                >= 30
    })?;
    let span = |rt: &Runtime<State>, key| {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .context("Missing sidebar pane")
    };
    let spaces_bounds = span(rt, "command-spaces-pane")?;
    let agents_bounds = span(rt, "command-agents-pane")?;
    ensure!(
        spaces_bounds[3] <= (spaces_bounds[3] + agents_bounds[3]) * 0.41,
        "Spaces crowded the agent list: {spaces_bounds:?}; {agents_bounds:?}"
    );
    let focused = |rt: &Runtime<State>| rt.elements().into_iter().find(|entry| entry.focused);
    let initial = rt.state.snapshot.selected.clone();
    return_on(rt, "sidebar-options")?;
    ensure!(
        focused(rt).and_then(|entry| entry.key).as_deref() == Some("show-repos"),
        "Return should open Sidebar options and focus Browse repositories"
    );
    return_on(rt, "show-repos")?;
    ensure!(rt.find("repo-picker-input").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("repo-picker-input").is_none() && rt.state.snapshot.selected == initial);
    let fold = format!("fold-{space}");
    return_on(rt, &fold)?;
    ensure!(
        rt.find(&shell).is_none(),
        "Return should collapse the focused space"
    );
    return_on(rt, &fold)?;
    ensure!(
        rt.find(&shell).is_some(),
        "Return should reopen the focused space"
    );
    rt.update(|_, tx| tx.focus(&space, true));
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        focused(rt).and_then(|entry| entry.key).as_deref() == Some(&shell),
        "Right did not move from a space to its first shell"
    );
    rt.key(Key::Tab.into());
    step(rt);
    let active = focused(rt).context("No focused agent after switching sections")?;
    ensure!(
        active.rect[1] >= agents_bounds[1]
            && active
                .key
                .as_ref()
                .is_some_and(|key| key.starts_with("block/")),
        "Tab did not enter the Agents section: {:?}",
        active.key
    );
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        focused(rt).and_then(|entry| entry.key) != active.key,
        "J did not move the agent cursor"
    );
    ensure!(
        rt.state.snapshot.selected == initial,
        "Moving the sidebar cursor changed the shown terminal"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt).and_then(|entry| entry.key).as_deref() == Some("terminal"),
        "Escape did not focus the terminal"
    );
    let (x, y) = rt
        .find("command-spaces-scroll")
        .context("Missing Spaces scroll viewport")?;
    let old_space = rt.find(&space).context("Missing fixture space")?;
    let agent_key = active.key.context("Agent had no key")?;
    let old_agent = rt.find(&agent_key).context("Missing fixture agent")?;
    rt.wheel(x, y, -190.0);
    for _ in 0..10 {
        step(rt);
    }
    let new_space = rt.find(&space).context("Missing scrolled fixture space")?;
    let new_agent = rt.find(&agent_key).context("Missing fixed fixture agent")?;
    ensure!(
        new_space.1 < old_space.1 - 30.0 && (new_agent.1 - old_agent.1).abs() < 1.0,
        "Scrolling Spaces did not leave Agents independent: {old_space:?} {new_space:?} {old_agent:?} {new_agent:?}"
    );
    let first_agent = rt
        .elements()
        .into_iter()
        .filter(|entry| {
            entry.path.contains("/command-agents-scroll/")
                && entry.rect[1] >= agents_bounds[1]
                && entry
                    .key
                    .as_ref()
                    .is_some_and(|key| key.starts_with("block/"))
        })
        .min_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
        .and_then(|entry| entry.key)
        .context("No mounted agent row")?;
    let last_space = rt
        .state
        .snapshot
        .sessions
        .iter()
        .rfind(|session| session.blocks.iter().any(|block| block.terminal()))
        .map(|session| format!("space/{}", session.session_id))
        .context("No final space")?;
    rt.update(|_, tx| tx.focus(&first_agent, true));
    step(rt);
    rt.key(Key::Up.into());
    for _ in 0..25 {
        step(rt);
    }
    let landed = focused(rt).and_then(|entry| entry.key);
    ensure!(
        landed.as_deref() == Some(&last_space),
        "Keyboard navigation from {first_agent} reached {landed:?} instead of offscreen {last_space}"
    );
    screenshot(rt, &dir.join("busy-command-sidebar.png"))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    screenshot(rt, &dir.join("narrow-command-sidebar.png"))?;
    if std::env::var_os("COLLIE_SIDEBAR_BENCH").is_some() {
        let fixture = collie::backend::Target {
            session: space.trim_start_matches("space/").into(),
            block: shell.trim_start_matches("block/").into(),
        };
        rt.update(|s, tx| s.open_terminal(&fixture, tx));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == fixture)
        })
        .context("The render timing PTY should open")?;
        measure_terminal_render(rt)?;
    }
    for (title, provider) in [
        ("Sidebar task 20", collie::hq::Provider::Claude),
        ("Sidebar task 21", collie::hq::Provider::Codex),
    ] {
        let target = rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| {
                agent.title == title
                    && agent.provider == provider
                    && agent.phase_changed_at.is_some_and(|at| at > 0)
            })
            .map(|agent| agent.target.clone())
            .with_context(|| format!("Missing accepted phase timestamp for {title}"))?;
        let block = format!("block/{}", target.block);
        rt.update(|_, tx| tx.scroll_into_view_in("command-agents-scroll", &block));
        for _ in 0..8 {
            step(rt);
        }
        ensure!(
            rt.find(&block).is_some() && rt.find(&format!("task-age/{}", target.block)).is_none(),
            "The agent row for {title} should leave out how long it has been working"
        );
    }
    screenshot(rt, &dir.join("command-agent-working-age.png"))?;
    prove_sidebar_wait_order(rt, dir)?;
    println!(
        "PASS: independent Spaces and Agents viewports stay usable with more than 50 live Rex sessions"
    );
    Ok(())
}

fn prove_sidebar_wait_order(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .filter(|wait| wait.note.starts_with("Sidebar hold "))
            .count()
            == 4
    })?;
    let targets: Vec<_> = (50..54)
        .map(|index| {
            rt.state
                .attention
                .waits
                .iter()
                .find(|wait| wait.note == format!("Sidebar hold {index}"))
                .map(|wait| wait.target.block.clone())
                .with_context(|| format!("Missing parked sidebar task {index}"))
        })
        .collect::<Result<_>>()?;
    let key = |index: usize| format!("block/{}", targets[index]);
    let position = |rt: &Runtime<State>, index: usize| {
        rt.find(&key(index))
            .map(|(_, y)| y)
            .context("Missing parked task")
    };
    let selected = rt.state.snapshot.selected.clone();
    rt.update(|_, tx| tx.scroll_center_in_instant("command-agents-scroll", key(2)));
    for _ in 0..10 {
        step(rt);
    }
    let (mut first, mut second) = (0, 1);
    if position(rt, first)? > position(rt, second)? {
        std::mem::swap(&mut first, &mut second);
    }
    ensure!(
        position(rt, second)? < position(rt, 2)? && position(rt, 2)? < position(rt, 3)?,
        "The waiting group should put untimed holds first and dates in ascending order"
    );
    rt.update(|_, tx| tx.focus(key(second), true));
    step(rt);
    let mut move_up: rune::KeyEvent = Key::Up.into();
    move_up.mods.alt = true;
    rt.key(move_up);
    step(rt);
    ensure!(
        position(rt, second)? < position(rt, first)?
            && position(rt, first)? < position(rt, 2)?
            && position(rt, 2)? < position(rt, 3)?,
        "Moving an untimed hold changed the deadline order or did not move the task"
    );
    ensure!(
        rt.state.snapshot.selected == selected,
        "Reordering parked tasks changed the live terminal"
    );
    let elements = rt.elements();
    for (index, block) in targets.iter().enumerate() {
        let wait = rt
            .state
            .attention
            .waits
            .iter()
            .find(|wait| &wait.target.block == block)
            .context("Missing parked task details")?;
        let row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(&key(index)))
            .context("Missing parked task row")?;
        if let Some(deadline) = &wait.deadline_label {
            ensure!(
                row.help
                    .as_ref()
                    .is_some_and(|help| help.contains(deadline)),
                "The task row omitted its Rex-host deadline {deadline}"
            );
        }
        let title_key = format!("task-title/{block}");
        let title = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(title_key.as_str()))
            .context("Missing visible parked task title")?;
        let tone = if wait.until > 0 {
            crate::theme::MUTED
        } else {
            crate::theme::TEXT
        };
        ensure!(
            title.text_color == Some(crate::ui::color(tone)),
            "The title did not visually distinguish scheduled and untimed holds"
        );
    }
    screenshot(rt, &dir.join("command-wait-order.png"))?;
    println!(
        "PASS untimed holds reorder independently while timed holds keep their deadline order and timezone"
    );
    Ok(())
}

fn prove_view_history(
    rt: &mut Runtime<State>,
    first: &collie::backend::Target,
    second: &collie::backend::Target,
) -> Result<()> {
    let history_key = |rt: &mut Runtime<State>, letter| {
        let mut event = app_chord(letter);
        event.mods.alt = true;
        rt.key(event);
        step(rt);
    };
    let after_prefix = |rt: &mut Runtime<State>, letter| {
        rt.key(terminal_prefix_chord());
        rt.key(terminal_control_key(letter));
        step(rt);
    };
    tap(rt, &format!("terminal-tab/{}", first.block))?;
    tap(rt, &format!("terminal-tab/{}", second.block))?;
    history_key(rt, 'l');
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(first),
        "Last view should return to the prior tab"
    );
    history_key(rt, 'l');
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(second),
        "Last view should toggle back to the tab it just left"
    );
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == second)
    })?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    after_prefix(rt, 'l');
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(first),
        "Ctrl-A then Ctrl-L did not return to the previous view"
    );
    after_prefix(rt, 'l');
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(second),
        "Ctrl-A then Ctrl-L did not toggle back to the view it left"
    );
    if rt.state.review.worker.is_some() {
        tap(rt, "show-review")?;
        history_key(rt, 'l');
        ensure!(
            !rt.state.review.open && rt.state.snapshot.selected.as_ref() == Some(second),
            "Last view should switch layouts and retain the same terminal"
        );
        history_key(rt, 'l');
        ensure!(
            rt.state.review.open,
            "Last view should return to Review again"
        );
        history_key(rt, 'l');
    }
    let count = rt.state.snapshot.sessions.len();
    tap_sidebar_new(rt, "new-session")?;
    wait(rt, |s| {
        s.snapshot.sessions.len() > count
            && s.snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.session != second.session)
            && s.snapshot.frame.is_some()
    })?;
    let other = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Second space did not open")?;
    let result = (|| -> Result<()> {
        history_key(rt, '[');
        ensure!(
            rt.state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.session != other.session),
            "Previous-space shortcut did not leave the current space"
        );
        history_key(rt, ']');
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&other),
            "Next-space shortcut did not return to the same terminal"
        );
        history_key(rt, 'p');
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(second),
            "Last space should find its most recent terminal"
        );
        history_key(rt, 'p');
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&other),
            "Last space should return to the space just left"
        );
        tap(rt, "terminal")?;
        after_prefix(rt, 'p');
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(second),
            "Ctrl-A then Ctrl-P did not return to the previous space"
        );
        after_prefix(rt, 'p');
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(&other),
            "Ctrl-A then Ctrl-P did not toggle back to the space it left"
        );
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == other)
        })?;
        tap_terminal_action(rt, "close-terminal")?;
        tap(rt, "confirm-close")?;
        wait(rt, |s| {
            s.snapshot.sessions.iter().all(|session| {
                session
                    .blocks
                    .iter()
                    .all(|block| block.block_id != other.block)
            })
        })?;
        Ok(())
    })();
    if result.is_err() {
        rt.update(|s, _| {
            s.send(crate::Command::Close(other.clone()));
        });
    }
    result?;
    tap(rt, &format!("block/{}", second.block))?;
    history_key(rt, 'p');
    ensure!(
        rt.state.snapshot.selected.as_ref() != Some(&other),
        "Last space tried to revisit a closed terminal"
    );
    tap(rt, &format!("block/{}", second.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == second)
    })?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    println!(
        "PASS Last view and Last space work through direct shortcuts and Ctrl-A, and skip closed terminals"
    );
    Ok(())
}

pub(super) fn palette_chord() -> rune::KeyEvent {
    if cfg!(target_os = "macos") {
        let mut event = app_chord('p');
        event.mods.shift = true;
        event
    } else {
        let mut event = app_chord(' ');
        event.key = Key::Text(" ".into());
        event
    }
}

fn prove_menu_overlays(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let before = rt.state.snapshot.selected.clone();
    let focus = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    visible_controls(rt, &["terminal-actions", "terminal-task-title"])?;
    let controls = rt.elements();
    let menu = controls
        .iter()
        .find(|node| node.key.as_deref() == Some("terminal-actions"))
        .context("The terminal actions control")?;
    ensure!(
        menu.rect[2] <= 29.0 && menu.label.as_deref() == Some("Show terminal actions"),
        "The compact terminal menu should have room and an accessible name"
    );
    tap(rt, "terminal-actions")?;
    let input = rt.state.terminal_interaction_revision;
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        focus(rt, "close-terminal")
            && rt.state.terminal_interaction_revision == input
            && rt.state.snapshot.selected == before,
        "After a click, End should move focus inside Actions without sending terminal input"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-action-strip").is_none() && focus(rt, "terminal-actions"),
        "Escape from the keyboard selection should return to Actions"
    );
    tap(rt, "terminal")?;
    rt.key(app_chord('\\'));
    step(rt);
    let destination = rt
        .elements()
        .into_iter()
        .find(|node| node.focused)
        .and_then(|node| node.key)
        .context("Keyboard destination after the terminal")?;
    let size = rt.state.terminal_size;
    tap(rt, "terminal-actions")?;
    rt.key(Key::End.into());
    step(rt);
    ensure!(focus(rt, "close-terminal"));
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.find("terminal-action-strip").is_none()
            && focus(rt, &destination)
            && rt.state.snapshot.selected == before
            && rt.state.terminal_size == size,
        "Cycling panes from Actions should leave the menu and continue from its terminal"
    );
    for (input_key, open) in [
        ("palette-query", palette_chord()),
        ("shortcut-filter", app_chord('/')),
        ("finder-input", app_chord('k')),
        ("repo-picker-input", app_chord('p')),
    ] {
        tap(rt, "terminal-actions")?;
        rt.update(|_, tx| tx.focus("close-terminal", true));
        step(rt);
        ensure!(rt.find("terminal-action-strip").is_some());
        rt.key(open);
        step(rt);
        ensure!(
            focus(rt, input_key),
            "{input_key} did not take keyboard focus"
        );
        if input_key == "palette-query" {
            let selected = search_highlight(rt, input_key, "palette-results")?
                .context("The first keyboard result")?;
            rt.key(Key::Down.into());
            step(rt);
            let hovered = search_highlight(rt, input_key, "palette-results")?
                .context("The next keyboard result")?;
            rt.key(Key::Up.into());
            step(rt);
            let (x, y) = rt.find(&hovered).context("The row under the pointer")?;
            rt.pointer_move(x, y);
            rt.frame(0.3);
            let (pixels, width) = capture(rt, &dir.join("palette-keyboard-and-pointer.png"))?;
            ensure!(
                search_highlight(rt, input_key, "palette-results")?.as_deref() == Some(&selected),
                "Hover should preserve the command that Return will run"
            );
            let rows = rt.elements();
            let row = |key: &str| {
                rows.iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .with_context(|| format!("Expected palette result {key}"))
            };
            let pointed = row(&hovered)?;
            let swatch = |[x, y, w, h]: [f32; 4]| {
                let column = ((x + 0.6 * w) * rt.zoom()) as usize;
                let row = ((y + 0.5 * h) * rt.zoom()) as usize;
                let offset = (row * width as usize + column) * 4;
                &pixels[offset..offset + 3]
            };
            let difference = swatch(pointed.rect)
                .iter()
                .zip(swatch(row(&selected)?.rect))
                .any(|(a, b)| a.abs_diff(*b) > 6);
            ensure!(
                pointed.hover > 0.9 && difference,
                "The row under the pointer and the result chosen by the keyboard need distinct surfaces"
            );
            rt.pointer_move(0.0, 0.0);
        }
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("terminal-action-strip").is_none() && focus(rt, "terminal-actions"),
            "Closing {input_key} should focus the Actions trigger without reopening its menu"
        );
        ensure!(rt.state.snapshot.selected == before);
    }
    tap(rt, "terminal-actions")?;
    ensure!(rt.find("terminal-action-strip").is_some());
    tap(rt, "connection-details")?;
    ensure!(rt.find("connection-close").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-action-strip").is_none() && focus(rt, "connection-details"),
        "Closing Connection Details should not reopen the terminal action menu"
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focus(rt, "connection-close"),
        "Return on the focused connection status should open its dialog"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focus_visible && node.key.as_deref() == Some("connection-close") }),
        "Keyboard opening should show the initial Close focus"
    );
    screenshot(rt, &dir.join("connection-keyboard.png"))?;
    return_on(rt, "server-settings/")?;
    return_on(rt, "server-diagnostics")?;
    let mut backward: rune::KeyEvent = Key::Tab.into();
    backward.mods.shift = true;
    rt.key(backward.clone());
    rt.key(backward);
    step(rt);
    ensure!(focus(rt, "connection-copy"));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.contains("Collie:")),
        "Return on Copy details should copy the connection summary"
    );
    rt.key(Key::Tab.into());
    rt.key(Key::Tab.into());
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(focus(rt, "connection-close"));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.find("connection-dialog").is_none() && focus(rt, "connection-details"));
    ensure!(rt.state.terminal_interaction_revision == input);
    ensure!(rt.state.snapshot.selected == before);
    println!("PASS keyboard overlays dismiss the terminal Actions menu and restore its trigger");
    Ok(())
}

fn prove_command_palette(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let focus = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    let chord = palette_chord();
    let before = rt.state.snapshot.selected.clone();
    let input = rt.state.terminal_interaction_revision;
    rt.key(chord.clone());
    step(rt);
    ensure!(
        focus(rt, "palette-query"),
        "The Command palette did not focus its search field"
    );
    rt.repeat_key(chord.clone());
    step(rt);
    ensure!(
        focus(rt, "palette-query"),
        "Holding the palette shortcut dismissed the dialog"
    );
    let first_result = search_highlight(rt, "palette-query", "palette-results")?;
    rt.key(Key::Down.into());
    step(rt);
    let next_result = search_highlight(rt, "palette-query", "palette-results")?;
    ensure!(first_result.is_some() && next_result.is_some() && first_result != next_result);
    rt.key(Key::PageDown.into());
    step(rt);
    let page = search_highlight(rt, "palette-query", "palette-results")?;
    ensure!(page.is_some() && page != first_result && page != next_result,
        "Command palette did not page through commands");
    rt.key(Key::PageUp.into());
    step(rt);
    ensure!(search_highlight(rt, "palette-query", "palette-results")? == next_result);
    if !rt.state.hq_expected() {
        ensure!(
            rt.find("palette-command/new-agent").is_none(),
            "Terminal-only profiles cannot launch tracked agents"
        );
    }
    rt.paste("echo PALETTE_ONLY");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("No matching commands"))
            && search_highlight(rt, "palette-query", "palette-results")?.is_none(),
        "An empty command result should retain search focus"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focus(rt, "terminal")
            && input == rt.state.terminal_interaction_revision
            && rt.state.snapshot.selected == before,
        "The palette leaked input or lost the original terminal"
    );

    rt.key(chord);
    step(rt);
    rt.paste("search archived");
    step(rt);
    ensure!(
        rt.find("palette-command/find").is_some()
            && rt.find("palette-command/split-down").is_none(),
        "Palette should match by command aliases"
    );
    let expected = if cfg!(target_os = "macos") {
        "⌘K"
    } else {
        "Ctrl+Shift+K"
    };
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("palette-hint/find")
                && node.text.as_deref() == Some(expected)
        }),
        "The Finder result should teach its platform shortcut"
    );
    let mut select_all = app_chord('a');
    select_all.mods.shift = false;
    rt.key(select_all);
    rt.paste("fn tsk");
    step(rt);
    ensure!(
        rt.find("palette-command/find").is_some(),
        "Abbreviations should find the same command"
    );
    screenshot(
        rt,
        &dir.join("command-palette-shortcut-and-abbreviation.png"),
    )?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focus(rt, "palette-command/find"),
        "Tab did not reach the selected palette result, focused {:?}",
        rt.elements().iter().find(|node| node.focused).and_then(|node| node.key.clone())
    );
    rt.key(Key::Enter.into());
    step(rt);
    step(rt);
    ensure!(
        rt.find("terminal-finder").is_some() && rt.find("command-palette").is_none(),
        "Return did not open the task Finder"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focus(rt, "terminal"),
        "Escaping a dialog opened by the palette lost terminal focus"
    );

    prove_menu_overlays(rt, dir)?;
    tap(rt, "terminal")?;

    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    rt.key(terminal_prefix_chord());
    step(rt);
    let mut colon: rune::KeyEvent = Key::Text(":".into()).into();
    colon.mods.shift = true;
    rt.key(colon.clone());
    step(rt);
    ensure!(
        focus(rt, "palette-query"),
        "Ctrl-A colon did not open the Command palette"
    );
    rt.repeat_key(colon);
    step(rt);
    ensure!(
        rt.find("palette-command/find").is_some(),
        "A held colon typed into the palette's search field"
    );
    rt.paste("terminal split");
    step(rt);
    ensure!(
        rt.find("palette-command/split-right").is_some()
            && rt.find("palette-command/split-down").is_some()
            && rt.find("palette-command/find").is_none(),
        "The palette did not show the two available split actions"
    );
    screenshot(rt, &dir.join("command-palette-splits.png"))?;
    laptop_scale(rt, true);
    visible_controls(
        rt,
        &[
            "palette-query",
            "palette-command/split-right",
            "palette-command/split-down",
        ],
    )?;
    screenshot(rt, &dir.join("command-palette-splits-125.png"))?;
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(palette_chord());
    step(rt);
    rt.paste("shell");
    step(rt);
    ensure!(
        rt.find("palette-command/new-shell").is_some()
            && rt.find("palette-command/rename").is_some(),
        "Searching for a shell should find both its creation and rename commands"
    );
    let options = rt
        .elements()
        .into_iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("palette-command/"))
        })
        .count();
    let rename_selected = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|node| node.item_selected && node.key.as_deref() == Some("palette-command/rename"))
    };
    for _ in 0..options {
        rt.key(Key::Down.into());
        step(rt);
        if rename_selected(rt) {
            break;
        }
    }
    ensure!(
        rename_selected(rt),
        "The shell results should reach Rename with the Down key"
    );
    rt.key(Key::Enter.into());
    step(rt);
    step(rt);
    ensure!(
        focus(rt, "rename-value") && rt.state.snapshot.selected == before,
        "Choosing Rename should open it for the current terminal"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focus(rt, "terminal"),
        "The rename dialog did not restore terminal focus"
    );
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    ensure!(focus(rt, "terminal") && rt.state.snapshot.selected == before);
    println!(
        "PASS the Command palette runs searched actions and returns to the same terminal after Escape"
    );
    Ok(())
}

fn prove_stale_command_palette(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let visible = |rt: &Runtime<State>| rt.find("command-palette").is_some();
    let open_split = |rt: &mut Runtime<State>| -> Result<()> {
        tap(rt, "terminal")?;
        rt.key(palette_chord());
        step(rt);
        rt.paste("split terminal right");
        step(rt);
        ensure!(
            rt.find("palette-command/split-right").is_some(),
            "The terminal palette needs a live split action"
        );
        Ok(())
    };
    let selected = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing current fixture terminal")?;
    tap(rt, "new-terminal")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target != selected && frame.target.session == selected.session
        })
    })?;
    let closing = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing disposable palette origin")?;
    open_split(rt)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut external = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(external.close(&closing))?;
    wait(rt, |s| {
        ui::terminal_for(s, &closing).is_none()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target != closing)
    })?;
    ensure!(
        visible(rt),
        "A remote terminal closure should let the palette explain what changed"
    );
    let fallback = rt.state.snapshot.selected.clone();
    let blocks = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .map(|session| session.blocks.len())
            .sum::<usize>()
    };
    let count = blocks(&rt.state);
    rt.key(Key::Enter.into());
    for _ in 0..18 {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        visible(rt) && blocks(&rt.state) == count && rt.state.snapshot.selected == fallback,
        "An open palette ran Split on the replacement terminal after its origin closed"
    );
    ensure!(
        rt.find("palette-origin-status").is_some()
            && rt.find("palette-command/split-right").is_none(),
        "The palette should explain why the original terminal commands changed"
    );
    screenshot(rt, &dir.join("command-palette-expired-origin.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, &format!("block/{}", selected.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == selected)
    })?;
    open_split(rt)?;
    let epoch = rt.state.snapshot.connection_epoch;
    rt.update(|s, _| {
        s.send(crate::Command::Reconnect);
    });
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == selected)
    })?;
    rt.key(Key::Enter.into());
    step(rt);
    step(rt);
    ensure!(
        visible(rt)
            && rt.find("palette-origin-status").is_some()
            && rt.find("palette-command/split-right").is_none(),
        "Reconnecting the same terminal should invalidate a palette opened on the previous connection"
    );
    rt.key(Key::Escape.into());
    step(rt);
    println!(
        "PASS a stale palette cannot split the replacement terminal or reuse a previous Rex connection"
    );
    Ok(())
}

fn prove_finder(
    rt: &mut Runtime<State>,
    dir: &Path,
    first: &collie::backend::Target,
    second: &collie::backend::Target,
) -> Result<()> {
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some(key))
    };
    ensure!(focused(rt, "terminal"), "Tab did not focus the terminal");
    for (target, keyboard) in [(first, true), (second, false)] {
        rt.key(app_chord('k'));
        step(rt);
        let highlighted = search_highlight(rt, "finder-input", "finder-results")?;
        let key = format!("finder-result/{}", target.block);
        ensure!(highlighted.as_ref() == Some(&key), "Expected {key}, saw {highlighted:?}");
        if keyboard {
            rt.key(Key::Enter.into());
            step(rt);
        } else {
            tap(rt, &key)?;
        }
        wait(rt, |s| s.snapshot.frame.as_ref().is_some_and(|frame| &frame.target == target))?;
        ensure!(focused(rt, "terminal"), "Previous task lost terminal focus");
    }
    println!("PASS Finder returns to the last live terminal by keyboard and tap");
    if std::env::var_os("COLLIE_TEST_COMMAND_PALETTE").is_some() {
        prove_command_palette(rt, dir)?;
    }
    if std::env::var_os("COLLIE_TEST_PALETTE_STALE").is_some() {
        prove_stale_command_palette(rt, dir)?;
    }
    rt.key(app_chord('/'));
    step(rt);
    ensure!(
        focused(rt, "shortcut-filter"),
        "Help shortcut did not focus the filter"
    );
    screenshot(rt, &dir.join("keyboard-shortcuts.png"))?;
    let contains = |rt: &Runtime<State>, action: &str| {
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some(action))
    };
    rt.paste("terminal output");
    step(rt);
    ensure!(
        contains(rt, "Find in terminal output") && !contains(rt, "New space or terminal"),
        "Shortcut search should filter the visible actions"
    );
    screenshot(rt, &dir.join("keyboard-shortcuts-filtered.png"))?;
    tap(rt, "clear-shortcut-filter")?;
    rt.paste(if cfg!(target_os = "macos") {
        "cmd+i"
    } else {
        "ctrl+shift+i"
    });
    step(rt);
    ensure!(
        contains(rt, "Toggle the inspector") && !contains(rt, "Find in terminal output"),
        "Shortcut search should recognize typed key combinations"
    );
    tap(rt, "clear-shortcut-filter")?;
    rt.paste("no matching example key");
    step(rt);
    ensure!(
        contains(rt, "No matching shortcuts"),
        "Empty filter results need a visible message"
    );
    if std::env::var_os("COLLIE_TEST_LEADER_HELP").is_some() {
        tap(rt, "clear-shortcut-filter")?;
        tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        ensure!(
            contains(rt, "Ctrl-A prefix"),
            "Enabled terminal keys need their own help section"
        );
        screenshot(rt, &dir.join("keyboard-shortcuts-prefix.png"))?;
        tap(rt, "shortcut-filter")?;
        for key in ["%", "\""] {
            rt.paste(key);
            step(rt);
            ensure!(
                contains(rt, "Split right or down") && !contains(rt, "New space or terminal"),
                "Filtering help with {key:?} should find the prefix split shortcut"
            );
            if key == "%" {
                screenshot(rt, &dir.join("keyboard-shortcuts-prefix-split.png"))?;
            }
            tap(rt, "clear-shortcut-filter")?;
        }
        tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        ensure!(
            !contains(rt, "Ctrl-A prefix"),
            "Disabling the prefix should hide its section"
        );
    }
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, "terminal"),
        "Dismissed help did not restore terminal focus"
    );
    rt.key(app_chord('\\'));
    step(rt);
    if rt.state.hq_expected() {
        ensure!(
            focused(rt, "inspector-activity"),
            "Focus shortcut did not reach the active inspector pane"
        );
        rt.key(app_chord('\\'));
        step(rt);
    }
    ensure!(
        focused(rt, &format!("space/{}", second.session)),
        "Focus shortcut did not reach the sidebar"
    );
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        focused(rt, "terminal"),
        "Focus shortcut did not cycle back to the terminal"
    );
    rt.key(app_chord('k'));
    step(rt);
    ensure!(
        focused(rt, "finder-input"),
        "Find shortcut did not focus search"
    );
    let first_result = search_highlight(rt, "finder-input", "finder-results")?;
    rt.key(Key::Down.into());
    step(rt);
    let next_result = search_highlight(rt, "finder-input", "finder-results")?;
    ensure!(first_result.is_some() && next_result.is_some() && first_result != next_result);
    let query_frame = rt
        .presented("finder-input")
        .context("Finder search field")?
        .0;
    rt.paste("NO_RESULTS_54819");
    step(rt);
    ensure!(
        rt.find(&format!("finder-result/{}", first.block)).is_none()
            && rt
                .find(&format!("finder-result/{}", second.block))
                .is_none(),
        "Finder rendered a result for text that matches no terminal"
    );
    ensure!(
        search_highlight(rt, "finder-input", "finder-results")?.as_deref()
            == Some("finder-search-commands"),
        "When tasks have no matches, only Search commands should be selected"
    );
    ensure!(
        rt.presented("finder-input")
            .is_some_and(|(frame, _)| frame == query_frame),
        "The Finder field should keep its position when there are no matches"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-finder").is_none() && focused(rt, "terminal"),
        "Escape did not restore terminal focus"
    );
    tap(rt, "show-finder")?;
    rt.paste("bsh");
    step(rt);
    ensure!(
        rt.find(&format!("finder-result/{}", first.block)).is_some(),
        "Finder missed a short subsequence of Build shell"
    );
    rt.key(Key::Command('a').into());
    rt.paste("needs you");
    step(rt);
    ensure!(
        rt.find(&format!("finder-result/{}", first.block)).is_some()
            && rt
                .find(&format!("finder-result/{}", second.block))
                .is_none(),
        "Finder did not match an agent by status"
    );
    screenshot(rt, &dir.join("command-finder.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == first)
    })
    .context("Open the selected Finder result")?;
    ensure!(
        focused(rt, "terminal"),
        "Finder result did not focus terminal"
    );
    let tab = {
        let space = rt
            .state
            .snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == second.session)
            .context("Find session for the second terminal")?;
        let index = space
            .blocks
            .iter()
            .filter(|block| block.terminal())
            .position(|block| block.block_id == second.block)
            .context("Find tab number for the second terminal")?;
        char::from(b'1' + index as u8)
    };
    rt.key(app_chord(tab));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == second)
    })
    .context("Switch back to the second terminal by shortcut")?;
    rt.paste("FINDER_FOCUS_RESTORED");
    step(rt);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == second && frame.contents().contains("FINDER_FOCUS_RESTORED")
        })
    })
    .context("Type immediately after using a Finder result and tab shortcut")?;
    let previous = rt.state.snapshot.clone();
    let mut suppressed = false;
    rt.update(|s, tx| {
        s.open_terminal(first, tx);
        s.open_terminal(second, tx);
        let mut update = previous;
        s.preserve_pending_selection(&mut update);
        suppressed = update.selected.as_ref() == Some(second) && update.frame.is_none();
    });
    ensure!(
        suppressed,
        "An earlier snapshot of the same terminal reopened its input path during a fast round-trip switch"
    );
    wait(rt, |s| {
        s.selecting.is_none()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == second)
    })?;
    println!(
        "PASS: a pending selection hides stale frames even when switching away and back to the same terminal"
    );
    println!(
        "PASS: Finder opens from a focused terminal, filters status, restores focus and switches live tabs by shortcut"
    );
    Ok(())
}

pub(super) fn drag_terminal(rt: &mut Runtime<State>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_down(from.0, from.1);
    step(rt);
    rt.pointer_move(to.0, to.1);
    step(rt);
    rt.pointer_up(to.0, to.1);
    step(rt);
}

fn prove_sidebar_agent_preview(
    rt: &mut Runtime<State>,
    dir: &Path,
    target: &collie::backend::Target,
) -> Result<()> {
    let socket = std::env::var("COLLIE_SOCKET")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut peer = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(peer.take_size(target, 139, 43))?;
    let row = format!("block/{}", target.block);
    rt.update(|_, tx| tx.focus(&row, true));
    step(rt);
    rt.key(Key::Right.into());
    wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                &frame.target == target && frame.contents().contains("Codex only")
            })
    })
    .context("Right did not preview the focused agent terminal without taking its grid")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.focused && item.key.as_deref() == Some(&row)),
        "Previewing an agent lost the sidebar keyboard cursor"
    );
    screenshot(rt, &dir.join("sidebar-agent-preview.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    rt.paste("AFTER_AGENT_PREVIEW");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == target && frame.contents().contains("AFTER_AGENT_PREVIEW")
        })
    })
    .context("Enter did not let the user type in the previewed terminal")?;
    let frame = runtime.block_on(peer.capture(target))?;
    ensure!(
        frame.columns == 139 && frame.rows == 43,
        "Previewing the task or entering it changed another client's Rex grid"
    );
    println!(
        "PASS Right previews an agent from the sidebar and Enter focuses its exact live terminal"
    );
    Ok(())
}

fn prove_compact_sidebar(
    rt: &mut Runtime<State>,
    dir: &Path,
    home: &str,
    shell: &str,
    codex: [&str; 2],
) -> Result<()> {
    use crate::command_ui::pane_sizes::{Pane, width};

    let [local_agent, agent] = codex;
    let initial = width(&rt.state, Pane::Sidebar);
    let (x, y) = rt
        .find("resize-sidebar")
        .context("Spaces and Agents divider")?;
    drag_terminal(rt, (x, y), (x + 96.0 - initial, y));
    let space = format!("space/{home}");
    let hidden_shell = format!("block/{shell}");
    let agent_card = format!("block/{agent}");
    ensure!(
        width(&rt.state, Pane::Sidebar) == 96.0
            && rt.find("expand-sidebar").is_some()
            && rt.find(&space).is_some()
            && rt.find(&hidden_shell).is_none(),
        "Dragging the sidebar inward should leave a compact rail with real spaces",
    );
    for provider in ["Cl", "Cx"] {
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.text.as_deref() == Some(provider) && item.visible[2] > 0.0),
            "The compact rail did not identify provider {provider}",
        );
    }
    let shown = rt.state.snapshot.selected.clone();
    tap(rt, "collapse-spaces")?;
    ensure!(
        rt.find("command-spaces-scroll").is_none()
            && rt.find(&agent_card).is_some()
            && rt.state.snapshot.selected == shown,
        "Closing Spaces must give the compact rail to Agents without switching terminals"
    );
    screenshot(rt, &dir.join("command-compact-spaces-collapsed.png"))?;
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        rt.find(&space).is_some() && rt.state.snapshot.selected == shown,
        "Right on the Spaces disclosure should restore the list without switching terminals"
    );
    let elements = rt.elements();
    let identity = |id: &str, field: &str| {
        let key = format!("compact-task-{field}/{id}");
        elements
            .iter()
            .find(|item| {
                item.key.as_deref() == Some(&key) && item.visible[2] > 4.0 && item.visible[3] > 8.0
            })
            .and_then(|item| item.text.clone())
            .with_context(|| format!("Compact task {field} should be visible"))
    };
    let local_number = identity(local_agent, "number")?;
    ensure!(
        identity(local_agent, "title")? == "Codex only"
            && identity(agent, "title")? == "Remote Codex"
            && local_number != identity(agent, "number")?,
        "The compact rail should distinguish agents with the same provider and status",
    );
    space_order::agents(rt).context("Compact sidebar agent order")?;
    space_order::pins(rt, dir, true).context("Compact sidebar pins")?;
    tap(rt, &space)?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.session == home)
    })?;
    tap(rt, &agent_card)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == agent)
    })?;
    rt.key(Key::Text("COMPACT_RAIL_INPUT".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == agent && frame.contents().contains("COMPACT_RAIL_INPUT")
        })
    })?;
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&agent_card) && item.focused),
        "The pane shortcut should focus the active agent in the compact rail",
    );
    rt.key(Key::Text(local_number).into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == local_agent)
    })
    .context("The number shown on the compact rail should open the exact agent")?;
    tap(rt, &agent_card)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == agent)
    })?;
    rt.key(app_chord('\\'));
    step(rt);
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|item| item.focused
            && item
                .key
                .as_deref()
                .is_some_and(|key| key != agent_card
                    && (key.starts_with("block/") || key.starts_with("space/")))),
        "The rail cursor should move to another visible agent or space",
    );
    screenshot(rt, &dir.join("command-compact-rail.png"))?;
    return_on(rt, "expand-sidebar")?;
    ensure!(
        width(&rt.state, Pane::Sidebar) == initial
            && rt.find(&hidden_shell).is_some()
            && focused(rt, "resize-sidebar")
            && rt
                .state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == agent),
        "Expanding should restore the full sidebar while keeping the selected terminal",
    );
    rt.set_viewport((800.0, 640.0), 1.0);
    wait(rt, |s| width(s, Pane::Sidebar) < 170.0)?;
    ensure!(
        rt.find("expand-sidebar").is_some(),
        "A narrow window should use the rail before the full sidebar controls can clip",
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| width(s, Pane::Sidebar) == initial)?;
    println!(
        "PASS the compact Command rail keeps live space and agent navigation and expands in place"
    );
    Ok(())
}

fn prove_panes(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::command_ui::pane_sizes::{Pane, width};
    let initial = width(&rt.state, Pane::Inspector);
    let (x, y) = rt.find("resize-inspector").context("Inspector divider")?;
    drag_terminal(rt, (x, y), (x - 96.0, y));
    wait(rt, |s| {
        width(s, Pane::Inspector) > initial + 85.0
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.columns == s.terminal_size.0)
    })?;
    let expanded = width(&rt.state, Pane::Inspector);
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| !s.command.inspector())?;
    tap(rt, "toggle-inspector")?;
    wait(rt, |s| {
        s.command.inspector() && width(s, Pane::Inspector) < expanded && s.terminal_size.0 >= 49
    })?;
    screenshot(rt, &dir.join("command-resized-inspector.png"))?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No selected terminal")?;
    let grid = rt.state.terminal_size;
    let position = |rt: &Runtime<State>, key: &str| -> Result<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key))
            .map(|node| node.rect)
            .with_context(|| format!("Missing {key}"))
    };
    let sidebar = position(rt, "command-sidebar")?;
    let terminal = position(rt, "workspace-terminal-pane")?;
    let active = |pixels: &[u8], width: u32, rect: [f32; 4]| {
        let x = rect[0].round() as usize;
        let y = (rect[1] + rect[3] * 0.4).round() as usize;
        (y..y + 24)
            .filter(|&y| {
                (x..x + 3).any(|x| {
                    let i = (y * width as usize + x) * 4;
                    pixels[i..i + 3]
                        .iter()
                        .zip([135_u8, 118, 181])
                        .all(|(actual, expected)| actual.abs_diff(expected) <= 3)
                })
            })
            .count()
            >= 18
    };
    rt.update(|_, tx| tx.focus("terminal", false));
    let (pixels, width_px) = capture(rt, &dir.join("command-terminal-focus.png"))?;
    ensure!(
        active(&pixels, width_px, terminal) && !active(&pixels, width_px, sidebar),
        "Terminal focus should paint only its workspace frame"
    );
    rt.update(|_, tx| tx.focus(format!("space/{}", target.session), true));
    let (pixels, width_px) = capture(rt, &dir.join("command-sidebar-focus.png"))?;
    ensure!(
        active(&pixels, width_px, sidebar)
            && !active(&pixels, width_px, terminal)
            && rt.state.snapshot.selected.as_ref() == Some(&target)
            && rt.state.terminal_size == grid,
        "Moving focus to Spaces changed the selected terminal, the grid, or the wrong frame"
    );
    tap(rt, "terminal-actions")?;
    tap(rt, "hide-command-panels")?;
    wait(rt, |s| {
        !s.command.sidebar_visible()
            && !s.command.inspector()
            && s.terminal_size.0 >= grid.0 + 35
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target && frame.columns == s.terminal_size.0)
    })?;
    ensure!(
        rt.find("show-command-panels").is_some()
            && rt.find("command-sidebar").is_none()
            && rt.find("agent-inspector").is_none()
            && rt
                .elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some("terminal") }),
        "Hiding side panels must focus the same terminal and leave a visible way back"
    );
    command(rt, "printf 'PANEL_%s\\n' FOCUSED_INPUT")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == target && frame.contents().contains("PANEL_FOCUSED_INPUT")
        })
    })?;
    screenshot(rt, &dir.join("command-panels-hidden.png"))?;
    tap(rt, "show-command-panels")?;
    wait(rt, |s| {
        s.command.sidebar_visible() && s.command.inspector() && s.terminal_size == grid
    })?;
    let mut focus_panels = app_chord('\\');
    focus_panels.mods.alt = true;
    tap(rt, "toggle-inspector")?;
    rt.key(focus_panels.clone());
    step(rt);
    ensure!(
        rt.find("show-command-panels").is_some() && rt.find("command-sidebar").is_none(),
        "The side-panel shortcut should work from the live terminal"
    );
    rt.key(focus_panels);
    step(rt);
    ensure!(
        rt.find("command-sidebar").is_some() && rt.find("agent-inspector").is_none(),
        "Restoring the panels must respect an individually hidden inspector"
    );
    tap(rt, "toggle-inspector")?;
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| width(s, Pane::Inspector) == expanded)?;
    rt.update(|_, tx| tx.focus("resize-inspector", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| width(s, Pane::Inspector) == initial)?;
    println!(
        "PASS: Command dividers resize panes, preserve terminal space at minimum width, and restore saved widths"
    );
    println!(
        "PASS Command hides both panels, keeps the same live terminal, and restores each visibility choice"
    );
    Ok(())
}

fn prove_usage_journal(rt: &mut Runtime<State>) -> Result<()> {
    use std::fs;
    let directory =
        crate::journal::directory(rt.state.profile.as_deref()).context("Local journal path")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("PANEL_LAYOUT_READY"))
    })?;
    ensure!(
        !directory.exists(),
        "A new profile wrote a journal before it was enabled"
    );
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("A live Rex terminal is required")?;
    let contents = || -> Option<String> {
        let mut files = fs::read_dir(&directory).ok()?;
        let path = files.next()?.ok()?.path();
        fs::read_to_string(path).ok()
    };
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "usage-journal")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, &format!("space/{}", target.session))?;
    tap(rt, "terminal")?;
    wait(rt, |_| {
        contents().is_some_and(|text| text.contains(r#""panel":"terminal""#))
    })
    .context("The journal did not record focus on the live terminal")?;
    let marker = "PRIVATE_INPUT_FIXTURE";
    rt.paste(marker);
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(marker))
    })?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("s".into()).into());
    step(rt);
    ensure!(
        rt.find("terminal-finder").is_some(),
        "Leader should open Finder"
    );
    let private_query = "PRIVATE_FINDER_QUERY";
    rt.paste(private_query);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-finder").is_none(),
        "Escape should cancel Finder"
    );
    rt.key(app_chord('k'));
    step(rt);
    rt.paste("Panel layout fixture");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.find("terminal-finder").is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&target),
        "Finder should choose the exact matching terminal"
    );
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("navigation-feedback")
                && node.visible[1] >= 43.0
                && node.visible[2] >= 200.0
        }),
        "Command feedback should stay readable below the header on a wide window"
    );
    let open_shell = |rt: &mut Runtime<State>| {
        rt.key(terminal_prefix_chord());
        rt.key(Key::Text("C".into()).into());
        step(rt);
    };
    open_shell(rt);
    ensure!(
        rt.find("launch-dialog").is_some(),
        "The shell launcher did not open"
    );
    tap(rt, "launch-choose-repo")?;
    tap(rt, "repo-picker-input")?;
    rt.paste("PRIVATE_REPOSITORY_QUERY");
    tap(rt, "repo-picker-close")?;
    tap(rt, "launch-cancel")?;
    tap(rt, "terminal")?;
    open_shell(rt);
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        !s.launch.open && s.snapshot.selected.as_ref() != Some(&target)
    })?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "usage-journal")?;
    tap(rt, "close-shortcuts")?;
    std::thread::sleep(Duration::from_millis(160));
    let before = contents().context("Usage journal file was not written")?;
    let events = before
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<serde_json::Value>>>()?;
    ensure!(
        events
            .iter()
            .any(|event| event["panel"] == "terminal" && event["kind"] == "terminal")
            && events.iter().any(|event| event["ev"] == "start")
            && !before.contains(marker)
            && !before.contains(private_query)
            && !before.contains("Panel layout fixture"),
        "The journal should record focus and an opaque identity without terminal text or titles"
    );
    let finder = events
        .iter()
        .filter(|event| event["role"] == "finder" && event["ev"] == "overlay.close")
        .collect::<Vec<_>>();
    ensure!(
        finder.len() == 2
            && finder[0]["outcome"] == "cancel"
            && finder[1]["outcome"] == "done"
            && finder.iter().all(|event| event["ms"].as_u64().is_some()),
        "Journal should distinguish Finder cancellations from choices"
    );
    let closes = |role| {
        events
            .iter()
            .filter(|event| event["role"] == role && event["ev"] == "overlay.close")
            .filter_map(|event| event["outcome"].as_str())
            .collect::<Vec<_>>()
    };
    ensure!(
        closes("shell_launch") == ["cancel", "done"]
            && closes("repositories") == ["cancel"]
            && !before.contains("PRIVATE_REPOSITORY_QUERY"),
        "Nested repo and launch dialogs need their own private outcomes"
    );
    ensure!(
        events
            .iter()
            .any(|event| event["ev"] == "leader.unbound" && event["key"] == "q"),
        "The journal should count the consumed, unbound prefix key"
    );
    ensure!(
        events.iter().any(|event| {
            event["ev"] == "action"
                && event["act"] == "finder"
                && event["key"] == "s"
                && event["via"] == "leader"
                && event["panel"] == "terminal"
        }) && events
            .iter()
            .any(|event| event["ev"] == "overlay.open" && event["role"] == "shortcuts"),
        "The journal should capture a bound leader action and the shortcuts overlay"
    );
    let control = |name: &str| {
        events.iter().any(|event| {
            event["ev"] == "control" && event["control"] == name && event["via"] == "pointer"
        })
    };
    ensure!(
        control("close-shortcuts")
            && control("space-row")
            && control("launch-cancel")
            && control("repo-picker-close")
            // Focus keeps an opaque space ID by design; a control event keeps only its name.
            && events.iter().filter(|event| event["ev"] == "control").all(|event| {
                let line = event.to_string();
                !line.contains(target.session.as_str()) && !line.contains(target.block.as_str())
            }),
        "The journal should name clicked controls and rows without their session or terminal IDs, got {:?}",
        events
            .iter()
            .filter(|event| event["ev"] == "control")
            .map(|event| format!("{}:{}", event["control"], event["via"]))
            .collect::<Vec<_>>()
    );
    tap(rt, "terminal")?;
    tap(rt, "toggle-sidebar")?;
    std::thread::sleep(Duration::from_millis(160));
    ensure!(
        contents() == Some(before),
        "The local journal continued recording after it was turned off"
    );
    println!(
        "PASS Usage journal records a live terminal's focus only when enabled and omits typed text and titles"
    );
    Ok(())
}

fn prove_interface_size(rt: &mut Runtime<State>, dir: &Path, visit: &str) -> Result<()> {
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("PANEL_LAYOUT_READY"))
    })
    .context("The live interface-size terminal did not attach")?;
    if visit == "reopen" {
        ensure!(
            (rt.zoom() - 0.9).abs() < 0.001,
            "A fresh window did not restore the saved 90% scale"
        );
        println!("PASS Interface size is restored by a fresh client");
        return Ok(());
    }
    tap(rt, "terminal")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.columns == s.terminal_size.0)
    })
    .with_context(|| {
        let frame = rt.state.snapshot.frame.as_ref().map(|frame| frame.columns);
        format!(
            "The clicked terminal did not receive its grid {:?}, frame {frame:?}",
            rt.state.terminal_size
        )
    })?;
    let current = rt.state.command.terminal_font_size();
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("No active Rex terminal")?;
    let grid = rt.state.terminal_size;
    let chord = |key| {
        let mut event = app_chord(key);
        event.mods.alt = true;
        event
    };
    for _ in 0..2 {
        rt.key(chord('-'));
        step(rt);
    }
    wait(rt, |s| {
        s.terminal_size.0 > grid.0
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.columns == s.terminal_size.0 && frame.target == target)
    }).with_context(|| format!("Reducing interface size did not expand the same Rex terminal from {grid:?}, current zoom {}", rt.zoom()))?;
    ensure!(
        (rt.zoom() - 0.9).abs() < 0.001 && rt.state.command.terminal_font_size() == current,
        "The interface shortcut changed the terminal text preference or used the wrong scale"
    );
    screenshot(rt, &dir.join("command-interface-90.png"))?;

    tap(rt, "show-shortcuts")?;
    ensure!(
        rt.find("shortcut-settings-controls").is_none() && rt.find("ui-scale-up").is_none(),
        "The shortcut list should open with its settings folded"
    );
    return_on(rt, "shortcut-settings")?;
    return_on(rt, "ui-scale-reset")?;
    ensure!(
        (rt.zoom() - 1.0).abs() < 0.001,
        "Return on the percentage button should reset the interface size"
    );
    return_on(rt, "ui-scale-down")?;
    ensure!((rt.zoom() - 0.95).abs() < 0.001);
    return_on(rt, "ui-scale-up")?;
    rt.repeat_key(Key::Enter.into());
    step(rt);
    ensure!(
        (rt.zoom() - 1.0).abs() < 0.001,
        "A repeated Return should not change the scale again"
    );
    for _ in 0..5 {
        return_on(rt, "ui-scale-up")?;
    }
    ensure!(
        (rt.zoom() - 1.25).abs() < 0.001,
        "The size control did not reach 125%"
    );
    ensure!(
        focused(rt, "ui-scale-up"),
        "Reaching the size limit should keep focus on the same control"
    );
    let prefix_label = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.key.as_deref() == Some("terminal-prefix-toggle"))
            .and_then(|entry| entry.label)
    };
    let prior_prefix = prefix_label(rt).context("Shortcuts prefix setting")?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt, "ui-scale-up")
            && (rt.zoom() - 1.25).abs() < 0.001
            && prefix_label(rt).as_deref() == Some(prior_prefix.as_str()),
        "Return at the size limit should leave the size and other settings alone"
    );
    let dialog = rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("shortcuts-dialog"))
        .context("Missing Shortcuts dialog")?;
    ensure!(
        (dialog.rect[1] + dialog.rect[3]) * rt.zoom() <= 640.0,
        "Shortcuts overflowed the minimum-height window after zoom: {:?}",
        dialog.rect
    );
    screenshot(rt, &dir.join("shortcuts-settings-125.png"))?;
    let prior_hints = rt.state.command.panel_hints();
    return_on(rt, "panel-key-hints")?;
    ensure!(rt.state.command.panel_hints() != prior_hints && focused(rt, "panel-key-hints"));
    return_on(rt, "panel-key-hints")?;
    ensure!(rt.state.command.panel_hints() == prior_hints);
    rt.set_viewport((560.0, 620.0), 1.0);
    step(rt);
    visible_controls(
        rt,
        &[
            "shortcut-settings",
            "shortcut-theme",
            "panel-key-hints",
            "terminal-prefix-toggle",
            "ui-scale-up",
            "usage-journal",
            "close-shortcuts",
        ],
    )?;
    screenshot(rt, &dir.join("shortcuts-settings-narrow-125.png"))?;
    let initial_theme = rt.state.command.interface_theme();
    let themes = crate::theme::Theme::ALL;
    let alternate = themes[(themes
        .iter()
        .position(|&theme| theme == initial_theme)
        .unwrap()
        + 1)
        % themes.len()];
    let initial_option = format!("shortcut-theme/{}", initial_theme.key());
    let alternate_option = format!("shortcut-theme/{}", alternate.key());
    tap(rt, "shortcut-settings")?;
    tap(rt, "shortcut-filter")?;
    rt.paste("terminal output");
    step(rt);
    tap(rt, "shortcut-settings")?;
    return_on(rt, "shortcut-theme")?;
    ensure!(
        focused(rt, &initial_option),
        "The theme chooser should focus the saved theme"
    );
    visible_controls(rt, &[&initial_option])?;
    rt.pointer_move(0.0, 0.0);
    step(rt);
    screenshot(rt, &dir.join("shortcuts-theme-125.png"))?;
    rt.key(Key::Down.into());
    step(rt);
    ensure!(focused(rt, &alternate_option) && rt.state.command.interface_theme() == initial_theme);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("shortcut-theme-menu").is_none()
            && rt.find("shortcut-settings-controls").is_some()
            && focused(rt, "shortcut-theme")
            && rt.state.command.interface_theme() == initial_theme,
        "Escape should return to Theme without changing the profile"
    );
    return_on(rt, "shortcut-theme")?;
    for theme in themes.into_iter().skip_while(|t| *t != initial_theme) {
        if theme != initial_theme {
            rt.key(Key::Down.into());
            step(rt);
        }
        let option = format!("shortcut-theme/{}", theme.key());
        ensure!(focused(rt, &option), "Arrow keys should reach {option}");
        visible_controls(rt, &[&option])?;
    }
    screenshot(rt, &dir.join("shortcuts-theme-end-125.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt, "shortcut-theme")
            && rt.state.command.interface_theme() == crate::theme::Theme::Porcelain
            && rt.state.snapshot.selected.as_ref() == Some(&target),
        "Return should apply the theme and keep the same Settings and terminal"
    );
    tap(rt, "shortcut-theme")?;
    rt.update(|_, tx| tx.scroll_into_view_in("shortcut-theme-menu", &initial_option));
    step(rt);
    tap(rt, &initial_option)?;
    ensure!(rt.state.command.interface_theme() == initial_theme);
    tap(rt, "shortcut-settings")?;
    let a11y = rt.accessibility_json();
    let query = accessibility_node(&a11y, "shortcut-filter").context("Missing shortcut search")?;
    ensure!(
        query["value"] == "terminal output",
        "Changing theme should preserve the shortcut filter"
    );
    tap(rt, "clear-shortcut-filter")?;
    tap(rt, "shortcut-settings")?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("shortcuts-dialog").is_some()
            && rt.find("shortcut-settings-controls").is_none()
            && focused(rt, "shortcut-settings"),
        "Escape should fold settings and return to its launcher"
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    screenshot(rt, &dir.join("shortcuts-interface-125.png"))?;
    return_on(rt, "close-shortcuts")?;
    ensure!(
        rt.find("shortcuts-dialog").is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&target)
    );
    // The badge lasts three real seconds. Theme changes and CPU captures
    // can take longer, so exercise the shortcuts on the uncovered header.
    rt.key(chord('-'));
    step(rt);
    ensure!((rt.zoom() - 1.20).abs() < 0.001);
    rt.key(chord('='));
    step(rt);
    ensure!((rt.zoom() - 1.25).abs() < 0.001);
    let bounds = |key| rt.presented(key).map(|(rect, _)| rect);
    let feedback = bounds("navigation-feedback").context("Size feedback at 125 percent")?;
    let header = bounds("app-header").context("App header")?;
    let workspaces = bounds("workspace-tabs").context("Workspace tabs")?;
    let connection = bounds("connection-details").context("Connection controls")?;
    ensure!(
        feedback[1] >= header[1]
            && feedback[1] + feedback[3] <= header[1] + header[3]
            && feedback[0] >= workspaces[0] + workspaces[2]
            && feedback[0] + feedback[2] <= connection[0],
        "The interface-size feedback should fit in the header gap without covering controls"
    );
    ensure!(
        !rt.elements()
            .iter()
            .any(|node| { node.text.as_deref() == Some("Launch Claude or Codex to get started") }),
        "The empty Agents list repeated a launch instruction in terminal-only mode"
    );
    screenshot(rt, &dir.join("command-interface-125-feedback.png"))?;
    tap(rt, "terminal")?;
    rt.paste("INTERFACE_SCALE_INPUT");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == target && frame.contents().contains("INTERFACE_SCALE_INPUT")
        })
    })
    .context("Terminal input didn't reach the selected Rex pane at 125% interface size")?;
    rt.key(chord('0'));
    step(rt);
    ensure!(
        (rt.zoom() - 1.0).abs() < 0.001,
        "The interface reset shortcut should restore 100%"
    );
    for _ in 0..2 {
        rt.key(chord('-'));
        step(rt);
    }
    println!(
        "PASS Interface zoom reflows the window, keeps the same live Rex terminal, and preserves its separate font setting"
    );
    Ok(())
}

fn prove_panel_preferences(rt: &mut Runtime<State>, dir: &Path, visit: &str) -> Result<()> {
    use crate::command_ui::pane_sizes::{Pane, width};
    let output = |s: &State, wanted: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(wanted))
    };
    wait(rt, |s| output(s, "PANEL_LAYOUT_READY"))?;
    if let Some(gate) = visit.strip_prefix("locked:") {
        let gate = Path::new(gate);
        std::fs::write(gate.join("prefs-ready"), "ready")?;
        wait(rt, |_| gate.join("prefs-locked").is_file())?;
        tap(rt, "toggle-inspector")?;
        tap(rt, "terminal")?;
        rt.key(Key::Text("PREFS_LOCKED_INPUT".into()).into());
        wait(rt, |s| {
            output(s, "PREFS_LOCKED_INPUT") && !s.command.inspector()
        })?;
        std::fs::write(gate.join("prefs-responsive"), "interactive")?;
        println!(
            "PASS Collie redraws and sends terminal input while another process holds its settings lock"
        );
        return Ok(());
    }
    let profile = rt.state.profile.as_ref();
    let indicator = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("active-profile"));
    ensure!(
        indicator.and_then(|item| item.label) == profile.map(|name| format!("Profile {name}")),
        "The app header did not identify the local profile"
    );
    if matches!(visit, "preview" | "preview-reopen") {
        ensure!(profile.is_some(), "The preview has no separate profile");
        ensure!(
            rt.state.command.sidebar_visible()
                && rt.state.command.inspector() == (visit == "preview"),
            "The preview read the main workspace's panes or lost its own preference"
        );
        if visit == "preview" {
            tap(rt, "toggle-inspector")?;
            ensure!(
                rt.find("agent-inspector").is_none(),
                "Inspector stayed open"
            );
            screenshot(rt, &dir.join("command-preview-profile.png"))?;
        }
        return Ok(());
    }
    if let Some(expected_width) = visit.strip_prefix("reopen:") {
        ensure!(
            !rt.state.command.sidebar_visible()
                && rt.find("command-spaces-pane").is_none()
                && rt.find("agent-inspector").is_some(),
            "A new process did not keep sidebar visibility independently of the inspector"
        );
        tap(rt, "toggle-sidebar")?;
        ensure!(
            rt.find("command-spaces-pane").is_some()
                && width(&rt.state, Pane::Sidebar) == expected_width.parse::<f32>()?,
            "Restoring the sidebar after restart lost its saved width"
        );
        println!("PASS: a fresh Collie process kept the saved sidebar visibility and width");
        return Ok(());
    }
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..3 {
        step(rt);
    }
    ensure!(
        rt.find("terminal-actions").is_some()
            && rt.find("close-terminal").is_none()
            && rt.find("split-right").is_none(),
        "Narrow terminal crowded its primary toolbar"
    );
    let viewport = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("terminal-viewport"))
            .map(|node| node.rect)
    };
    let before = viewport(rt).context("Live terminal viewport")?;
    let grid = rt.state.terminal_size;
    tap(rt, "terminal-actions")?;
    ensure!(
        rt.find("terminal-action-strip").is_some()
            && rt.find("split-right").is_some()
            && rt.find("pin-terminal").is_some()
            && rt.find("close-terminal").is_some(),
        "Narrow terminal hides essential actions"
    );
    ensure!(
        viewport(rt) == Some(before) && rt.state.terminal_size == grid,
        "Opening Actions moved or resized the live terminal"
    );
    screenshot(rt, &dir.join("command-narrow-actions.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-action-strip").is_none(),
        "Escape did not collapse Actions"
    );
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("split-right")),
        "Opening Actions by keyboard must focus its first control"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("split-down")),
        "Arrow keys must move between controls in Terminal actions"
    );
    tap(rt, "terminal")?;
    ensure!(
        rt.find("terminal-action-strip").is_none() && viewport(rt) == Some(before),
        "Clicking the same terminal must close Actions without moving its live viewport"
    );
    tap(rt, "terminal-actions")?;
    tap_terminal_action(rt, "pin-terminal")?;
    ensure!(
        rt.find("terminal-action-strip").is_none(),
        "Pin did not close the compact toolbar"
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    for _ in 0..3 {
        step(rt);
    }
    ensure!(
        rt.find("terminal-actions").is_some() && rt.find("split-right").is_none(),
        "Wide Command should keep split actions in the same menu"
    );
    screenshot(rt, &dir.join("command-wide-terminal-tools.png"))?;
    tap(rt, "terminal-actions")?;
    visible_controls(rt, &["split-right", "split-down", "close-terminal"])?;
    let elements = rt.elements();
    for (key, label) in [("split-right", "Split right"), ("split-down", "Split down")] {
        let button = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Terminal action {key}"))?;
        ensure!(
            button.label.as_deref() == Some(label),
            "The menu should keep {label} identifiable"
        );
    }
    screenshot(rt, &dir.join("command-wide-terminal-actions.png"))?;
    tap_terminal_action(rt, "pin-terminal")?;
    println!("PASS Command reveals Split, Pin and Close through one menu at both widths");

    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    let left = width(&rt.state, Pane::Sidebar);
    let (x, y) = rt.find("resize-sidebar").context("Sidebar divider")?;
    drag_terminal(rt, (x, y), (x + 60.0, y));
    wait(rt, |s| {
        width(s, Pane::Sidebar) > left + 50.0
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.columns == s.terminal_size.0)
    })?;
    let expanded = width(&rt.state, Pane::Sidebar);
    let (before, rows) = rt.state.terminal_size;
    let selected = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Active terminal")?;
    let epoch = rt.state.snapshot.connection_epoch;
    let space = format!("space/{}", selected.session);
    rt.update(|_, tx| tx.focus(&space, false));
    step(rt);
    let mut shortcut = app_chord('s');
    shortcut.mods.alt = true;
    rt.key(shortcut.clone());
    wait(rt, |s| {
        !s.command.sidebar_visible()
            && width(s, Pane::Sidebar) == 0.0
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == selected && frame.columns > before + 20 && frame.height() == rows
            })
    })
    .context("Hiding the sidebar did not return its columns to the original PTY")?;
    ensure!(
        rt.find("command-spaces-pane").is_none()
            && rt.find("resize-sidebar").is_none()
            && rt.find("agent-inspector").is_some()
            && rt.state.snapshot.connection_epoch == epoch
            && rt
                .elements()
                .iter()
                .any(|entry| entry.focused && entry.key.as_deref() == Some("terminal")),
        "Hiding the sidebar left an invisible focus target or reconnected the terminal"
    );
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .all(|entry| !entry.focused || entry.key.as_deref() != Some(space.as_str())),
        "Focus cycling reached a hidden space"
    );
    screenshot(rt, &dir.join("command-sidebar-hidden.png"))?;
    rt.key(shortcut);
    wait(rt, |s| {
        s.command.sidebar_visible() && width(s, Pane::Sidebar) == expanded
    })?;
    tap(rt, "toggle-sidebar")?;
    rt.paste("INPUT_AFTER_HIDING");
    wait(rt, |s| output(s, "INPUT_AFTER_HIDING"))?;
    println!(
        "PASS: hiding the sidebar expands and focuses the same terminal while the inspector stays visible"
    );
    Ok(())
}

fn prove_companion(
    rt: &mut Runtime<State>,
    dir: &Path,
    primary: &collie::backend::Target,
    pinned: &collie::backend::Target,
) -> Result<()> {
    tap(rt, "terminal")?;
    let mut clear_line: rune::KeyEvent = Key::Text("u".into()).into();
    clear_line.mods.ctrl = true;
    rt.key(clear_line);
    command(
        rt,
        r#"sh -c 'i=0; while [ "$i" -lt 112 ]; do printf "pinned history %03d\n" "$i"; i=$((i + 1)); done'; printf 'PINNED_SCROLL_%s\n' 'READY'"#,
    )?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == pinned && frame.contents().contains("PINNED_SCROLL_READY")
        })
    })?;
    tap_terminal_action(rt, "pin-terminal")?;
    tap(rt, &format!("terminal-tab/{}", primary.block))?;
    wait(rt, |s| {
        s.snapshot
            .companion
            .as_ref()
            .filter(|preview| &preview.target == pinned)
            .and_then(|preview| preview.output.as_ref().ok())
            .is_some_and(|frame| frame.contents().contains("PINNED_SCROLL_READY"))
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == primary)
    })?;
    ensure!(
        rt.find("companion-side-by-side").is_some(),
        "Wide Command did not show the companion beside the active terminal"
    );
    prove_passive_history(rt, "companion-output-viewport", primary, |s| {
        Some(
            s.snapshot
                .companion
                .as_ref()?
                .output
                .as_ref()
                .ok()?
                .reading_history,
        )
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut owner = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(owner.resize(pinned, 92, 33))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == primary
                && frame.columns == s.terminal_size.0
                && frame.height() == s.terminal_size.1
        })
    })?;
    screenshot(rt, &dir.join("command-pinned-output.png"))?;
    ensure!(
        rt.find("companion-stacked").is_some(),
        "The pinned output did not stack at minimum width"
    );
    laptop_scale(rt, true);
    ensure!(
        rt.presented("companion-stacked")
            .zip(rt.presented("pinned-terminal"))
            .is_some_and(|((work, _), (pinned, _))| pinned[3] > 0.0 && pinned[3] <= work[3] * 0.37),
        "The pinned output should leave most of the laptop's height to the active terminal"
    );
    visible_controls(rt, &["activate-companion", "unpin-companion"])?;
    screenshot(rt, &dir.join("command-pinned-output-125.png"))?;
    laptop_scale(rt, false);
    println!(
        "PASS the pinned terminal keeps its actions visible and makes room for the active shell at 125%"
    );
    if rt.state.review.worker.is_some() {
        tap(rt, "show-review")?;
        wait(rt, |s| s.snapshot.companion.is_none())?;
        tap(rt, "review-back")?;
        wait(rt, |s| {
            s.snapshot
                .companion
                .as_ref()
                .is_some_and(|preview| &preview.target == pinned)
        })?;
    }
    return_on(rt, "activate-companion")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == pinned && frame.columns == 92)
            && s.snapshot
                .companion
                .as_ref()
                .is_some_and(|preview| &preview.target == primary)
    })?;
    let catalog = runtime.block_on(owner.catalog())?;
    ensure!(
        catalog.iter().flat_map(|space| &space.blocks).any(|block| {
            block.block_id == pinned.block && block.owner.as_ref() == Some(&owner.control.client_id)
        }),
        "The pinned reader or Make active stole another client's size ownership"
    );
    rt.paste("PINNED_TERMINAL_ACTIVATED");
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("PINNED_TERMINAL_ACTIVATED"))
    })?;
    return_on(rt, "unpin-companion")?;
    wait(rt, |s| {
        s.snapshot.companion.is_none() && s.snapshot.selected.as_ref() == Some(pinned)
    })?;
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    println!(
        "PASS Return activates and unpins the pinned terminal without taking another client's grid"
    );
    Ok(())
}

fn prove_terminal_copy(rt: &mut Runtime<State>) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("unmodified");
    rt.set_viewport((1680.0, 900.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    let contents = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("No terminal frame")?
        .contents();
    let row = contents
        .lines()
        .position(|line| line == "clip 日本 é")
        .context("Missing mixed-width terminal line")?;
    let geometry = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|item| item.key.as_deref() == Some("terminal-grid"))
            .map(|item| item.rect)
            .context("Missing terminal grid")
    };
    let rect = geometry(rt)?;
    let cell = rune::text::measure("M", &[], ui::mono(), None).0;
    let y = rect[1] + (row as f32 + 0.5) * crate::terminal::CELL_H;
    let left = rect[0] + 0.1 * cell;
    let right = rect[0] + 11.2 * cell;
    drag_terminal(rt, (left, y), (right, y));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.rows[row].selected.is_some())
    })
    .context("Drag did not select terminal cells")?;
    let copy_key = rune::KeyEvent {
        key: Key::Command('c'),
        mods: rune::Mods {
            cmd: true,
            ctrl: !cfg!(target_os = "macos"),
            shift: !cfg!(target_os = "macos"),
            logo: cfg!(target_os = "macos"),
            alt: false,
        },
    };
    rt.key(copy_key.clone());
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "clip 日本 é")
    })
    .with_context(|| {
        format!(
            "Copy should retain wide and combining graphemes, got {:?}",
            clipboard.text().as_deref()
        )
    })?;
    let hard_break = contents
        .lines()
        .position(|line| line == "hard-break")
        .context("Missing preexisting terminal lines in the restored snapshot")?;
    let hard_prefix = contents
        .lines()
        .nth(hard_break - 1)
        .context("Missing line before restored break")?;
    ensure!(
        hard_prefix.ends_with("000"),
        "Unexpected line before restored break: {hard_prefix:?}"
    );
    let start_x = rect[0] + (hard_prefix.len() as f32 - 3.0 + 0.1) * cell;
    let start_y = rect[1] + (hard_break as f32 - 0.5) * crate::terminal::CELL_H;
    let end_x = rect[0] + 10.2 * cell;
    let end_y = start_y + crate::terminal::CELL_H;
    ensure!(
        start_x < rect[0] + rect[2],
        "Copy fixture requires the restored hard break's prefix to be visible"
    );
    drag_terminal(rt, (start_x, start_y), (end_x, end_y));
    rt.key(copy_key.clone());
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "000\nhard-break")
    })
    .with_context(|| {
        format!(
            "Copy should preserve a restored hard line break, got {:?}",
            clipboard.text().as_deref()
        )
    })?;
    let blank_x = rect[0] + (hard_prefix.len() as f32 + 2.1) * cell;
    drag_terminal(rt, (blank_x, start_y), (end_x, end_y));
    rt.key(copy_key.clone());
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "\nhard-break")
    })
    .with_context(|| {
        format!(
            "Copy should carry a blank line boundary, got {:?}",
            clipboard.text().as_deref()
        )
    })?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().lines().any(|line| line == "wrapped"))
    })
    .context("Read a soft-wrap that arrived on the already connected output stream")?;
    let contents = rt.state.snapshot.frame.as_ref().unwrap().contents();
    let wrap = contents
        .lines()
        .position(|line| line == "wrapped")
        .context("Missing second line of a soft-wrapped terminal row")?;
    let rect = geometry(rt)?;
    let columns = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("No terminal frame")?
        .columns;
    let x = rect[0] + (f32::from(columns) - 3.0 + 0.1) * cell;
    let y = rect[1] + (wrap as f32 - 0.5) * crate::terminal::CELL_H;
    let end_x = rect[0] + 7.2 * cell;
    let end_y = y + crate::terminal::CELL_H;
    ensure!(
        x < rect[0] + rect[2],
        "Copy fixture requires all {columns} columns in the viewport; geometry {rect:?}, selection starts at {x}"
    );
    drag_terminal(rt, (x, y), (end_x, end_y));
    wait(rt, |s| s.snapshot.frame.as_ref().is_some_and(|frame| {
        frame.rows[wrap - 1].selected.is_some() && frame.rows[wrap].selected.is_some()
    })).with_context(|| {
        let frame = rt.state.snapshot.frame.as_ref().unwrap();
        let selection: Vec<_> = frame.rows.iter().map(|row| &row.selected).collect();
        let hit = rt.element_at(x, y).map(|el| el.path().to_owned());
        format!("Drag from row {} at {x},{y} to {end_x},{end_y}, hit {hit:?}, selection {selection:?}, notice {}", wrap - 1, rt.state.notice)
    })?;
    rt.key(copy_key.clone());
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "000wrapped")
    })
    .with_context(|| {
        format!(
            "Copy should join a soft-wrapped line, got {:?}",
            clipboard.text().as_deref()
        )
    })?;

    let word_x = rect[0] + 2.2 * cell;
    let word_y = rect[1] + (row as f32 + 0.5) * crate::terminal::CELL_H;
    // Two quick clicks use the platform's click run and Ghostty's word boundaries.
    for _ in 0..2 {
        rt.pointer_down(word_x, word_y);
        rt.pointer_up(word_x, word_y);
        step(rt);
    }
    rt.key(copy_key);
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "clip")
    })
    .with_context(|| {
        format!(
            "Double-click should copy the whole word, got {:?}",
            clipboard.text().as_deref()
        )
    })?;
    println!(
        "PASS: Collie copies wide and combining text, soft-wrapped lines, and double-clicked words from the terminal"
    );
    Ok(())
}

fn measure_terminal_render(rt: &mut Runtime<State>) -> Result<()> {
    fn stats(samples: &mut [f64]) -> (f64, f64) {
        samples.sort_by(f64::total_cmp);
        (
            samples[samples.len() / 2],
            samples[samples.len() * 95 / 100],
        )
    }

    tap(rt, "terminal")?;
    wait(rt, |s| {
        s.snapshot.interactive
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.cursor.is_some() && (frame.columns, frame.height()) == s.terminal_size
            })
    })
    .context("Fit the live render fixture")?;
    let (columns, rows) = rt.state.terminal_size;
    let mut stationary = Vec::new();
    let mut moving = Vec::new();
    let mut echo = Vec::new();
    let mut input_only = 0;
    for _ in 0..100 {
        rt.invalidate();
        let start = Instant::now();
        step(rt);
        stationary.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    for _ in 0..70 {
        let before = rt
            .state
            .snapshot
            .frame
            .clone()
            .context("Missing timing frame")?;
        let start = Instant::now();
        let during_input = rt.live_only_events();
        rt.key(Key::Text("x".into()).into());
        rt.frame(0.0);
        input_only += usize::from(rt.live_only_events() > during_input);
        loop {
            let frame = Instant::now();
            rt.update_if(|s, tx| poll(s, 0.0, tx));
            rt.frame(1.0 / 60.0);
            if rt.state.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.cursor != before.cursor || !Arc::ptr_eq(&frame.rows, &before.rows)
            }) {
                moving.push(frame.elapsed().as_secs_f64() * 1000.0);
                echo.push(start.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "A render timing key did not echo"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let (still_50, still_95) = stats(&mut stationary);
    let (move_50, move_95) = stats(&mut moving);
    let (echo_50, echo_95) = stats(&mut echo);
    println!(
        "Grid {columns}×{rows} ms (p50/p95) - stationary {still_50:.2}/{still_95:.2}, changed frame {move_50:.2}/{move_95:.2}, live key to frame {echo_50:.2}/{echo_95:.2}"
    );
    ensure!(
        input_only == echo.len(),
        "{input_only} of {} steady terminal keys skipped rebuilding the workspace before Rex echoed",
        echo.len()
    );
    println!("PASS all {input_only} ordinary terminal keys use the input-only path");
    Ok(())
}

fn measure_paced_echo(rt: &mut Runtime<State>) -> Result<()> {
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    let mut samples = Vec::new();
    for index in 1..=52 {
        // Leave the terminal idle long enough that the next frame is eligible immediately.
        std::thread::sleep(Duration::from_millis(25));
        let expected = format!("[{index:03}]");
        let started = Instant::now();
        rt.key(Key::Text("x".into()).into());
        loop {
            rt.update_if(|s, tx| poll(s, 0.0, tx));
            rt.frame(1.0 / 60.0);
            if rt
                .state
                .snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains(&expected))
            {
                if index > 4 {
                    samples.push(started.elapsed().as_micros());
                }
                break;
            }
            ensure!(
                started.elapsed() < Duration::from_secs(2),
                "Missing paced Rex echo {expected}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    samples.sort_unstable();
    println!(
        "Paced Rex echo (6ms program delay): p50 {:.2} ms, p95 {:.2} ms, {} keypresses",
        samples[24] as f64 / 1000.0,
        samples[45] as f64 / 1000.0,
        samples.len()
    );
    Ok(())
}

fn prove_shared_viewport(rt: &mut Runtime<State>) -> Result<()> {
    let socket = std::env::var("COLLIE_SOCKET")?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing fixture terminal")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut other = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(other.take_size(&target, 160, 55))?;
    wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.columns == 160 && frame.height() == 55)
    })?;
    tap(rt, "terminal")?;
    rt.key(Key::Text("r".into()).into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("LIVE_EDGE"))
    })?;
    let scroll = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("terminal-grid"))
            .map_or([0.0; 2], |node| node.scrolled)
    };
    for _ in 0..10 {
        step(rt);
    }
    let [x, y] = scroll(rt);
    ensure!(
        x > 100.0 && y > 100.0,
        "Shared terminal cursor remains outside the viewport: pan is {x}, {y}"
    );
    let (pointer_x, pointer_y) = rt.find("terminal").context("Missing terminal")?;
    let at = |dx, dy| {
        rune::WheelEvent::new(dx, dy)
            .at(pointer_x, pointer_y)
            .precise(true)
    };
    rt.wheel_event(at(1400.0, 0.0));
    step(rt);
    rt.wheel_event(at(0.0, 1500.0).mods(rune::Mods {
        alt: true,
        ..Default::default()
    }));
    for _ in 0..10 {
        step(rt);
    }
    let [x, y] = scroll(rt);
    ensure!(
        x < 1.0 && y < 1.0,
        "Manual panning should reveal the shared terminal origin: pan is {x}, {y}"
    );
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("LIVE_EDGE_OK"))
    })?;
    for _ in 0..10 {
        step(rt);
    }
    let [x, y] = scroll(rt);
    ensure!(
        x > 100.0 && y > 100.0,
        "Input should reveal the cursor after manual panning: pan is {x}, {y}"
    );
    ensure!(
        rt.state.snapshot.terminal_owned_elsewhere,
        "Panning unexpectedly took another client's size ownership"
    );
    println!(
        "PASS: Collie follows the live cursor and pans an oversized shared terminal without changing its size"
    );
    rt.set_viewport((412.0, 800.0), 1.0);
    runtime.block_on(other.take_size(&target, 40, 24))?;
    wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere
            && s.snapshot.frame.as_ref().is_some_and(|frame| frame.columns == 40)
            && crate::terminal::shared_grid_needs_fit(s)
    })?;
    visible_controls(rt, &["resize-terminal-fit"])?;
    tap(rt, "resize-terminal-fit")?;
    wait(rt, |s| {
        !s.snapshot.terminal_owned_elsewhere
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.columns > 40 && frame.columns == s.terminal_size.0
            })
    })?;
    ensure!(rt.find("resize-terminal-fit").is_none());
    println!("PASS: Folded Fit takes Rex size ownership and expands the live grid");
    rt.update(|s, _| s.window_focused = Some(false));
    runtime.block_on(other.take_size(&target, 40, 24))?;
    wait(rt, |s| s.snapshot.terminal_owned_elsewhere && crate::terminal::shared_grid_needs_fit(s))?;
    rt.update(|s, tx| {
        assert!(!s.fit_on_focus(tx), "An inactive window must leave the shared size alone");
        s.window_focused = Some(true);
        assert!(s.fit_on_focus(tx), "Returning to the active window must fit its terminal");
        assert!(!s.fit_on_focus(tx), "The focus visit must claim the size only once");
    });
    wait(rt, |s| !s.snapshot.terminal_owned_elsewhere && s.snapshot.frame.as_ref()
        .is_some_and(|frame| frame.columns == s.terminal_size.0))?;
    println!("PASS foreground fit expands the shared grid once and leaves background clients alone");
    rt.update(|s, tx| {
        s.last_hq_read = Some(0);
        s.show_epic(tx);
        assert!(s.epic.open);
        assert!(!s.fit_on_focus(tx), "Epic should leave the shared terminal size alone");
    });
    runtime.block_on(other.take_size(&target, 40, 24))?;
    wait(rt, |s| s.snapshot.terminal_owned_elsewhere && crate::terminal::shared_grid_needs_fit(s))?;
    rt.update(|s, tx| {
        assert!(!s.fit_on_focus(tx), "The hidden terminal must leave the shared size alone");
        s.show_command(tx);
    });
    step(rt);
    rt.update(|s, tx| {
        assert!(s.fit_on_focus(tx), "Returning to Command must fit the same selection again");
        assert!(!s.fit_on_focus(tx), "The returned visit must claim the size only once");
    });
    wait(rt, |s| !s.snapshot.terminal_owned_elsewhere && s.snapshot.frame.as_ref()
        .is_some_and(|frame| frame.columns == s.terminal_size.0))?;
    ensure!(rt.find("resize-terminal-fit").is_none());
    println!("PASS returning from Epic refits the same Rex terminal");
    Ok(())
}

fn prove_terminal_font(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let size = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .map(|frame| (frame.columns, frame.height()))
    };
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("TERMINAL_INPUT_READY"))
    })?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut other = runtime.block_on(Backend::connect(&socket))?;
    let target = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing font fixture terminal")?;
    runtime.block_on(other.take_size(&target, 80, 24))?;
    wait(rt, |s| {
        s.snapshot.terminal_owned_elsewhere && size(s) == Some((80, 24))
    })?;
    tap(rt, "terminal")?;
    let geometry = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("terminal-grid"))
            .map(|element| element.rect)
            .context("Missing terminal grid")
    };
    let before = geometry(rt)?;
    rt.key(app_chord('='));
    step(rt);
    let after = geometry(rt)?;
    ensure!(
        rt.state.command.terminal_font_size() == 14 && after[2] > before[2] && after[3] > before[3],
        "Increasing text size did not lay out larger cells: {before:?} {after:?}"
    );
    ensure!(
        rt.state.snapshot.terminal_owned_elsewhere && size(&rt.state) == Some((80, 24)),
        "Changing local text size altered another Rex client's terminal dimensions"
    );
    screenshot(rt, &dir.join("larger-shared-terminal.png"))?;
    tap(rt, "take-control")?;
    wait(rt, |s| {
        s.snapshot.interactive && size(s) == Some(s.terminal_size)
    })?;
    let at_large = rt.state.terminal_size;
    rt.key(app_chord('0'));
    wait(rt, |s| {
        s.command.terminal_font_size() == crate::terminal::DEFAULT_FONT_SIZE
            && s.terminal_size.0 > at_large.0
            && size(s) == Some(s.terminal_size)
    })
    .context("Resetting the text size did not fit the owned Rex terminal again")?;
    command(rt, "FONT_ZOOM_INPUT")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("FONT_ZOOM_INPUT"))
    })?;
    println!(
        "PASS: terminal text size changes the rendered grid, respects shared size ownership, and refits the owned terminal"
    );
    Ok(())
}

fn prove_terminal_palette(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::worker::Command;
    use ghostty_vt::style::RgbColor;

    let background = RgbColor::parse("#232136")?;
    let foreground = RgbColor::parse("#e0def4")?;
    let override_color = RgbColor::parse("#162329")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("EXPLICIT_BLACK"))
    })?;
    let frame = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("Missing palette fixture")?;
    ensure!(
        frame.background == background
            && frame.rows[0].cells[0].foreground == foreground
            && frame.rows[1].cells[0].background == RgbColor::default(),
        "Unset colors should use Rune defaults while an explicitly black cell stays black"
    );
    screenshot(rt, &dir.join("terminal-rune-defaults.png"))?;

    tap(rt, "terminal")?;
    let initial_epoch = rt.state.snapshot.connection_epoch;
    let initial_target = rt.state.snapshot.selected.clone();
    for appearance in crate::theme::Theme::ALL {
        rt.key(palette_chord());
        step(rt);
        rt.paste(format!("interface theme {}", appearance.key()));
        step(rt);
        rt.key(Key::Enter.into());
        wait(rt, |s| s.command.interface_theme() == appearance)?;
        ensure!(
            focused(rt, "terminal")
                && rt.state.snapshot.selected == initial_target
                && rt.state.snapshot.connection_epoch == initial_epoch,
            "Repainting an idle terminal must preserve focus and session"
        );
        screenshot(rt, &dir.join(format!("terminal-{}-default.png", appearance.key())))?;
    }
    rt.key(Key::Text("a".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.background == override_color && frame.contents().contains("PROGRAM_BACKGROUND")
        })
    })?;
    screenshot(rt, &dir.join("terminal-program-background.png"))?;
    let epoch = rt.state.snapshot.connection_epoch;
    let target = rt.state.snapshot.selected.clone();
    for appearance in crate::theme::Theme::ALL {
        rt.key(palette_chord());
        step(rt);
        rt.paste(format!("interface theme {}", appearance.key()));
        step(rt);
        rt.key(Key::Enter.into());
        wait(rt, |s| s.command.interface_theme() == appearance)?;
        ensure!(
            focused(rt, "terminal")
                && rt.state.snapshot.selected == target
                && rt.state.snapshot.connection_epoch == epoch
                && rt.state.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.background == override_color
                        && frame.contents().contains("PROGRAM_BACKGROUND")
                }),
            "Changing the interface theme must leave the exact live terminal, its focus and colors intact"
        );
        screenshot(
            rt,
            &dir.join(format!(
                "terminal-{}-program-background.png",
                appearance.key()
            )),
        )?;
    }
    rt.update(|s, _| {
        s.send(Command::Reconnect);
    });
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.background == override_color
                    && frame.contents().contains("PROGRAM_BACKGROUND")
            })
    })
    .context("A program's background override should survive a fresh Rex snapshot")?;

    tap(rt, "terminal")?;
    rt.key(Key::Text("b".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.background == background && frame.contents().contains("RESET_COLORS")
        })
    })?;
    println!(
        "PASS terminal defaults and live program overrides survive a theme change and reconnect"
    );
    Ok(())
}

fn prove_terminal_cursor(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use ghostty_vt::render::CursorVisualStyle::{Bar, Block, Underline};
    let has_shape = |rt: &Runtime<State>| rt.find("terminal-cursor-shape").is_some();
    let capture_shape = |rt: &mut Runtime<State>, name: &str| -> Result<()> {
        let (pixels, width) = capture(rt, &dir.join(name))?;
        let (x, y) = rt
            .find("terminal-cursor-shape")
            .context("Missing cursor geometry")?;
        let offset = (y as usize * width as usize + x as usize) * 4;
        ensure!(
            pixels[offset..offset + 3]
                .iter()
                .all(|&channel| channel > 160),
            "The terminal cursor was covered in the rendered frame"
        );
        Ok(())
    };
    let pulse = |rt: &mut Runtime<State>, duration| {
        let start = Instant::now();
        while start.elapsed() < duration {
            step(rt);
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .and_then(|frame| frame.cursor)
            .is_some_and(|cursor| cursor.style == Bar && cursor.blinking)
    })?;
    rt.window_focus(true);
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    ensure!(
        has_shape(rt),
        "A focused terminal did not show its bar cursor"
    );
    capture_shape(rt, "focused-bar.png")?;
    let poll_cursor = |rt: &mut Runtime<State>| {
        rt.update_if(crate::terminal::cursor::poll);
        rt.frame(0.0);
    };
    rt.frame(0.35);
    rt.update(|s, tx| {
        crate::terminal::cursor::restart(s, tx);
    });
    rt.frame(0.25);
    poll_cursor(rt);
    ensure!(
        has_shape(rt),
        "The previous deadline still hid the cursor after activity"
    );
    rt.frame(0.31);
    poll_cursor(rt);
    ensure!(!has_shape(rt), "A focused bar cursor did not blink");
    rt.window_focus(false);
    pulse(rt, Duration::from_millis(600));
    ensure!(
        has_shape(rt),
        "The inactive window did not keep its cursor steady"
    );
    rt.window_focus(true);
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame
                .cursor
                .is_some_and(|cursor| cursor.style == Underline && !cursor.blinking)
                && frame.contents().contains("STEADY_UNDERLINE")
        })
    })?;
    pulse(rt, Duration::from_millis(600));
    ensure!(has_shape(rt), "A steady underline cursor blinked");
    capture_shape(rt, "steady-underline.png")?;
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.cursor.is_none() && frame.contents().contains("CURSOR_HIDDEN")
        })
    })?;
    ensure!(
        !has_shape(rt),
        "A cursor hidden by the program was still painted"
    );
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame
                .cursor
                .is_some_and(|cursor| cursor.style == Block && !cursor.blinking)
                && frame.contents().contains("STEADY_BLOCK")
        })
    })?;
    screenshot(rt, &dir.join("steady-block.png"))?;
    println!(
        "PASS: Ghostty cursor honors VT style, visibility and blinking in the focused Collie terminal"
    );
    Ok(())
}

fn prove_terminal_search(rt: &mut Runtime<State>, dir: &Path, phone: bool) -> Result<()> {
    fn found(s: &State, index: Option<usize>, count: usize, marker: &str) -> bool {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.search.as_ref().is_some_and(|query| {
                query.result.as_ref().is_ok_and(|result| {
                    !result.pending
                        && result.count == count
                        && result.index == index
                        && (count == 0 || result.highlight.is_some())
                })
            }) && frame.contents().contains(marker)
        })
    }
    fn expect_match(
        rt: &mut Runtime<State>,
        index: Option<usize>,
        count: usize,
        marker: &str,
    ) -> Result<()> {
        wait(rt, |s| found(s, index, count, marker)).with_context(|| {
            let frame = rt.state.snapshot.frame.as_ref();
            format!(
                "Match {index:?} of {count} with {marker:?}; report {:?}; first row {:?}",
                frame.and_then(|f| f.search.as_ref()),
                frame.and_then(|f| f.contents().lines().next().map(str::to_owned))
            )
        })
    }

    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|session| session.label == "Input fixture")
    })?;
    let input = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|session| session.label == "Input fixture")
        .and_then(|session| session.blocks.first())
        .context("Missing search fixture")?
        .block_id
        .clone();
    tap(rt, &format!("block/{input}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("TERMINAL_INPUT_READY"))
    })
    .context("Search fixture banner")?;
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive).context("Search fixture ownership")?;
    let focus = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|element| element.focused && element.key.as_deref() == Some(key))
    };
    let check_touch = |rt: &mut Runtime<State>, dir: &Path| -> Result<()> {
        let fixture = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Missing terminal")?;
        rt.set_touch_controls(true);
        rt.set_viewport((360., 780.), 1.0);
        step(rt);
        let unsent = "Save this unsent reply";
        tap(rt, "compact-terminal-input")?;
        rt.ime(rune::Ime::Commit(unsent.into()));
        step(rt);
        tap_terminal_action(rt, "terminal-search-open")?;
        rt.set_keyboard_inset(480.);
        step(rt);
        ensure!(focus(rt, "terminal-search-input"));
        rt.ime(rune::Ime::Commit("needlecase".into()));
        expect_match(rt, Some(0), 3, "NeedleCase 371")?;
        // The proof's simulated mouse taps switched the primary pointer to hover.
        rt.set_touch_controls(true);
        let controls = [
            "terminal-search-input",
            "terminal-search-newer",
            "terminal-search-older",
            "terminal-search-close",
        ];
        let mut problems = Vec::new();
        for (case, width, height) in [
            ("phone", 360., 300.),
            ("short", 320., 218.),
            ("narrow", 256., 212.),
            ("wide", 760., 340.),
        ] {
            rt.set_viewport((width, 780.), 1.);
            rt.set_keyboard_inset(780. - height);
            step(rt);
            // A pre-resize result can still be present while Rex is
            // reflowing. Check the match in the new grid.
            wait(rt, |s| s.snapshot.frame.as_ref().is_some_and(|frame|
                (frame.columns, frame.height()) == s.terminal_size
            ) && found(s, Some(0), 3, "NeedleCase 371"))
                .with_context(|| format!("Find after {case} resize"))?;
            screenshot(rt, &dir.join(format!("find-{case}.png")))?;
            visible_controls(rt, &["terminal-search-match"])?;
            visible_controls(rt, &controls)?;
            if rt.find("compact-terminal-input").is_some() {
                problems.push(format!("{case} has two editors"));
            }
            for key in controls {
                let (rect, _) = rt.presented(key).context("Find control")?;
                if rect[2] < 44. || rect[3] < 44. || rect[1] + rect[3] > height + 0.5 {
                    problems.push(format!("{case} {key} {rect:?}"));
                }
            }
        }
        rt.set_viewport((360.0, 780.0), 1.0);
        rt.set_keyboard_inset(480.0);
        step(rt);
        expect_match(rt, Some(0), 3, "NeedleCase 371")?;
        // Scrollback grows upward. Use the rendered arrows, not their keys,
        // to check that their visible direction agrees with the jump.
        let arrow = |rt: &mut Runtime<State>, glyph: &str| -> Result<()> {
            let button = rt.elements().into_iter()
                .find(|item| item.text.as_deref() == Some(glyph) && item.visible[2] > 0.0)
                .context("Missing visible search arrow")?;
            let [x, y, w, h] = button.visible;
            rt.pointer_down(x + w / 2.0, y + h / 2.0);
            rt.pointer_up(x + w / 2.0, y + h / 2.0);
            step(rt);
            Ok(())
        };
        arrow(rt, "↑")?;
        expect_match(rt, Some(1), 3, "NeedleCase 190")?;
        arrow(rt, "↓")?;
        expect_match(rt, Some(0), 3, "NeedleCase 371")?;
        ensure!(focus(rt, "terminal-search-input"));
        if phone {
            rt.set_keyboard_inset(0.0);
            step(rt);
            android_back(rt);
        } else {
            tap(rt, "terminal-search-close")?;
        }
        ensure!(
            rt.find("compact-terminal-input").is_some()
                && rt
                    .state
                    .compact_drafts
                    .get(&fixture)
                    .is_some_and(|draft| draft.text == unsent),
            "Closing Find lost the unsent reply"
        );
        ensure!(problems.is_empty(), "{problems:#?}");
        println!(
            "PASS terminal touch Find keeps one editor, full targets, match controls and draft"
        );
        Ok(())
    };
    if phone {
        return check_touch(rt, dir);
    }
    let dimensions = rt.state.terminal_size;
    let viewport = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("terminal-viewport"))
            .map(|element| element.rect)
    };
    let closed_viewport = viewport(rt).context("Missing live terminal viewport")?;
    ensure!(
        rt.find("terminal-search-open").is_none(),
        "The live search action should only appear inside terminal Actions"
    );
    rt.key(app_chord('f'));
    step(rt);
    ensure!(
        focus(rt, "terminal-search-input"),
        "Find output did not focus the search field"
    );
    rt.paste("needlecase");
    expect_match(rt, Some(0), 3, "NeedleCase 371")?;
    ensure!(
        rt.state.terminal_size == dimensions && viewport(rt) == Some(closed_viewport),
        "Find output changed the PTY viewport geometry"
    );
    ensure!(
        rt.find("terminal-search-match").is_some(),
        "The current match is missing from the terminal grid"
    );
    rt.key(Key::Enter.into());
    expect_match(rt, Some(1), 3, "NeedleCase 190")?;
    screenshot(rt, &dir.join("scrollback-match.png"))?;
    rt.key(rune::KeyEvent {
        key: Key::Enter,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    expect_match(rt, Some(0), 3, "NeedleCase 371")?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focus(rt, "terminal-search-older"),
        "Tab should focus Older match"
    );
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focus(rt, "terminal-search-newer"),
        "Tab should focus Newer match"
    );
    rt.key(rune::KeyEvent {
        key: Key::Tab,
        mods: rune::Mods { shift: true, ..Default::default() },
    });
    step(rt);
    ensure!(focus(rt, "terminal-search-older"));
    rt.key(Key::Enter.into());
    expect_match(rt, Some(1), 3, "NeedleCase 190")
        .context("Return should activate the focused Older match button")?;
    ensure!(focus(rt, "terminal-search-input"));
    tap(rt, "terminal-search-older")?;
    expect_match(rt, Some(2), 3, "NeedleCase 015")?;
    tap(rt, "terminal-search-older")?;
    expect_match(rt, Some(0), 3, "NeedleCase 371")?;
    rt.key(app_chord('f'));
    step(rt);
    rt.paste("absent-only-in-search-field");
    expect_match(rt, None, 0, "")?;
    rt.key(app_chord('f'));
    step(rt);
    rt.paste("日本é");
    expect_match(rt, Some(0), 3, "NeedleCase 371")?;
    for _ in 0..3 {
        rt.key(Key::Tab.into());
        step(rt);
    }
    ensure!(focus(rt, "terminal-search-close"), "Tab should reach Done");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.find("terminal-search").is_none() && focus(rt, "terminal"),
        "Closing Find did not restore terminal focus"
    );
    ensure!(
        viewport(rt) == Some(closed_viewport),
        "Closing Find moved the live terminal viewport"
    );
    rt.paste("TERMINAL_AFTER_SEARCH");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.search.is_none()
                && frame
                    .contents()
                    .lines()
                    .any(|line| line == "TERMINAL_AFTER_SEARCH")
        })
    })
    .context("Shell input should still work after closing Find")?;
    tap_terminal_action(rt, "terminal-search-open")?;
    expect_match(rt, Some(0), 3, "NeedleCase 371")
        .context("Reopening Find should restore this terminal's query")?;
    rt.key(app_chord('f'));
    step(rt);
    rt.paste("TERMINAL_AFTER_SEARCH");
    expect_match(rt, Some(0), 1, "TERMINAL_AFTER_SEARCH")?;
    // Another input source can advance the same PTY while Find holds the keyboard.
    let fixture = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing selected terminal")?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut other_connection = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(other_connection.attach(&fixture.session))?;
    runtime.block_on(other_connection.terminal_call(
        &fixture,
        "write",
        json!({"data":"TERMINAL_AFTER_SEARCH\n"}),
    ))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .and_then(|f| f.search.as_ref())
            .is_some_and(|q| q.result.as_ref().is_ok_and(|r| !r.pending && r.count == 2))
    })
    .context("Search should include output received after opening the bar")?;
    let other = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|session| session.label == "Different terminal")
        .and_then(|session| session.blocks.first())
        .context("Missing second fixture")?
        .block_id
        .clone();
    tap(rt, &format!("block/{other}"))?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.search.is_none() && frame.contents().contains("OTHER_SEARCH_FIXTURE")
        })
    })
    .context("A different terminal should show its own output")?;
    ensure!(
        rt.find("terminal-search").is_none(),
        "Search from the previous terminal stayed open"
    );
    tap_terminal_action(rt, "terminal-search-open")?;
    step(rt);
    ensure!(
        rt.state
            .snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.search.is_none()),
        "Find should open empty in a terminal without its own previous query"
    );
    rt.paste("OTHER_SEARCH_FIXTURE");
    expect_match(rt, Some(0), 1, "OTHER_SEARCH_FIXTURE")?;
    tap(rt, &format!("block/{input}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == fixture)
    })?;
    tap_terminal_action(rt, "terminal-search-open")?;
    expect_match(rt, Some(0), 2, "TERMINAL_AFTER_SEARCH")
        .context("Returning to a terminal should restore only its own last query")?;
    rt.key(Key::Backspace.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.search.is_none())
    })?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(focus(rt, "terminal-search-older"));
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(focus(rt, "terminal") && rt.find("terminal-search").is_none());
    tap_terminal_action(rt, "terminal-search-open")?;
    step(rt);
    ensure!(
        rt.state
            .snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.search.is_none()),
        "An explicitly cleared query must stay empty when Find reopens"
    );
    println!(
        "PASS Find remembers separate queries for two Rex terminals and forgets a cleared query"
    );
    rt.key(Key::Escape.into());
    step(rt);
    check_touch(rt, dir)?;
    println!(
        "PASS: search real Rex scrollback, wrap matches, find Unicode, and restore input without resizing or leaking queries"
    );
    Ok(())
}

pub(super) fn terminal_prefix_chord() -> rune::KeyEvent {
    terminal_control_key('a')
}

/// Shift-Enter reaches a program that asked for the kitty keyboard protocol as its own key
/// (`ESC [13;2u`), so Claude Code's prompt takes it as a newline; plain Enter stays `\r`.
fn prove_shift_enter(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let output = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .map_or_else(String::new, |frame| frame.contents())
    };
    wait(rt, |s| output(s).contains("KEYS_FIXTURE_READY"))?;
    tap(rt, "terminal")?;
    let mut shift_enter: rune::KeyEvent = Key::Enter.into();
    shift_enter.mods.shift = true;
    rt.key(shift_enter);
    let bytes = |s: &State| {
        output(s)
            .lines()
            .filter_map(|line| line.trim().strip_prefix("RECEIVED_").map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let expected = ["1b", "5b", "31", "33", "3b", "32", "75"];
    wait(rt, |s| bytes(s).len() >= expected.len())
        .with_context(|| format!("Shift-Enter sent only {:?}", bytes(&rt.state)))?;
    ensure!(
        bytes(&rt.state)[..expected.len()] == expected,
        "Shift-Enter should reach the program as ESC [13;2u, got {:?}",
        bytes(&rt.state)
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| bytes(s).len() > expected.len())?;
    ensure!(
        bytes(&rt.state)[expected.len()] == "0d",
        "Enter should stay a carriage return, got {:?}",
        bytes(&rt.state)
    );
    screenshot(rt, &dir.join("terminal-shift-enter.png"))?;
    rt.set_viewport((320.0, 680.0), 1.0);
    step(rt);
    tap(rt, "compact-terminal-input")?;
    let owner = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Terminal for composer")?;
    rt.update(|s, _| {
        s.compact_drafts
            .insert(owner, rune::TextEdit::new("Keep this draft"));
    });
    tap(rt, "compact-terminal-keys")?;
    let touch_controls = [
        "compact-special-key/enter",
        "compact-special-key/shift-enter",
        "compact-special-key/shift-tab",
    ];
    visible_controls(
        rt,
        &[
            "compact-special-key/escape",
            "compact-special-key/tab",
            touch_controls[0],
            touch_controls[1],
            touch_controls[2],
            "compact-special-key/up",
            "compact-special-key/down",
            "compact-special-key/left",
            "compact-special-key/right",
            "compact-special-key/c",
        ],
    )?;
    for (index, key) in touch_controls.iter().enumerate() {
        let ([x, y, width, height], _) =
            rt.presented(key).with_context(|| format!("Find {key}"))?;
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        let time = index as f64 * 0.1;
        rt.touch(index as u64, rune::TouchPhase::Started, x, y, time);
        rt.touch(index as u64, rune::TouchPhase::Ended, x, y, time + 0.02);
        step(rt);
    }
    let expected_touch = ["0d"]
        .into_iter()
        .chain(expected)
        .chain(["1b", "5b", "39", "3b", "32", "75"])
        .map(str::to_owned)
        .collect::<Vec<_>>();
    wait(rt, |s| bytes(s).ends_with(&expected_touch))
        .with_context(|| format!("Compact terminal keys sent only {:?}", bytes(&rt.state)))?;
    ensure!(
        active_composer_text(&rt.state) == "Keep this draft",
        "Terminal keys should keep the draft"
    );
    screenshot(rt, &dir.join("terminal-touch-shift-keys.png"))?;
    rt.set_viewport((540.0, 680.0), 1.0);
    step(rt);
    visible_controls(rt, &touch_controls)?;
    ensure!(
        active_composer_text(&rt.state) == "Keep this draft",
        "Changing compact viewport width should keep the draft"
    );
    screenshot(rt, &dir.join("terminal-touch-shift-keys-expanded.png"))?;
    println!(
        "PASS hardware and touch Enter and Shift+Enter, touch Shift+Tab, and compact draft preservation"
    );
    Ok(())
}

fn prove_terminal_prefix(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let ctrl_a = terminal_prefix_chord();
    let output = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .map_or_else(String::new, |frame| frame.contents())
    };
    wait(rt, |s| output(s).contains("PREFIX_FIXTURE_READY"))?;
    tap(rt, "terminal")?;
    rt.key(ctrl_a.clone());
    wait(rt, |s| output(s).matches("RECEIVED_01").count() == 1)
        .context("Default Ctrl-A did not reach the shell")?;
    tap(rt, "show-shortcuts")?;
    return_on(rt, "shortcut-settings")?;
    return_on(rt, "terminal-prefix-toggle")?;
    return_on(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;

    rt.key(ctrl_a.clone());
    rt.key(Key::Text("s".into()).into());
    step(rt);
    ensure!(
        rt.find("finder-input").is_some(),
        "Ctrl-A then S did not open Finder"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "terminal")?;
    // With no split to the left, Ctrl-A then ← carries on into the sidebar.
    rt.key(ctrl_a.clone());
    rt.key(Key::Left.into());
    step(rt);
    let focused = rt
        .elements()
        .into_iter()
        .find(|node| node.focused)
        .and_then(|node| node.key);
    ensure!(
        focused
            .as_deref()
            .is_some_and(|key| key.starts_with("block/") || key.starts_with("space/")),
        "Ctrl-A then Left from the only pane focused {focused:?}, not the sidebar"
    );
    // The prefix starts from the sidebar too, and its hint leads with the focused row's
    // and the sidebar's own keys.
    rt.key(ctrl_a.clone());
    let deadline = Instant::now() + Duration::from_secs(2);
    while rt.find("terminal-prefix-hint").is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    let layers: Vec<_> = rt
        .elements()
        .into_iter()
        .filter_map(|node| node.key)
        .filter(|key| key.starts_with("prefix-layer/"))
        .collect();
    ensure!(
        layers
            .iter()
            .any(|key| key.starts_with("prefix-layer/Sidebar/"))
            && rt.find("terminal-prefix-choice/O").is_some(),
        "Ctrl-A from the sidebar should show the sidebar's keys above the prefix's, found {layers:?}"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("terminal-prefix-hint").is_none(),
        "Escape should close the prefix started from the sidebar"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "terminal")?;
    rt.key(ctrl_a.clone());
    rt.repeat_key(ctrl_a.clone());
    rt.key(ctrl_a.clone());
    wait(rt, |s| output(s).matches("RECEIVED_01").count() == 2)
        .context("Two deliberate Ctrl-A presses did not deliver exactly one literal byte")?;

    laptop_scale(rt, true);
    rt.key(ctrl_a.clone());
    let hint = "terminal-prefix-hint";
    let deadline = Instant::now() + Duration::from_secs(2);
    while rt.find(hint).is_none() && Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(rt.find(hint).is_some(), "The prefix hint never appeared");
    visible_controls(
        rt,
        &[
            "terminal-prefix-choice/O",
            "terminal-prefix-choice/S",
            "terminal-prefix-choice/F",
            "terminal-prefix-choice//",
            "terminal-prefix-choice/?",
            "terminal-prefix-choice/Ctrl-B",
            "terminal-prefix-choice/Esc",
        ],
    )?;
    screenshot(rt, &dir.join("terminal-prefix.png"))?;
    rt.key(Key::Escape.into());
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| output(s).contains("RECEIVED_78"))
        .with_context(|| format!("Typing after Escape produced {:?}", output(&rt.state)))?;
    let complete = output(&rt.state);
    ensure!(
        complete.matches("RECEIVED_01").count() == 2
            && !complete.contains("RECEIVED_73")
            && !complete.contains("RECEIVED_1b")
            && rt.find(hint).is_none(),
        "A prefix action or cancellation leaked input to the shell"
    );
    laptop_scale(rt, false);
    for (letter, byte, later, echoed) in [
        ('g', "RECEIVED_07", "k", "RECEIVED_6b"),
        ('l', "RECEIVED_0c", "t", "RECEIVED_74"),
    ] {
        let key = terminal_control_key(letter);
        rt.key(ctrl_a.clone());
        rt.key(key.clone());
        rt.repeat_key(key.clone());
        rt.key(Key::Text(later.into()).into());
        wait(rt, |s| output(s).contains(echoed))?;
        ensure!(
            !output(&rt.state).contains(byte)
                && !rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("navigation-feedback")
                        && node
                            .text
                            .as_deref()
                            .is_some_and(|label| label.starts_with("No shortcut"))
                }),
            "A recognized Ctrl-A action leaked to the terminal or reported an unknown shortcut"
        );
        rt.key(key);
        wait(rt, |s| output(s).contains(byte))
            .context("An ordinary control key became reserved outside the prefix")?;
    }
    let ctrl_b = terminal_control_key('b');
    let sidebar = rt.state.command.sidebar_visible();
    for shown in [!sidebar, sidebar] {
        rt.key(ctrl_a.clone());
        rt.key(ctrl_b.clone());
        rt.repeat_key(ctrl_b.clone());
        step(rt);
        ensure!(
            rt.state.command.sidebar_visible() == shown
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some("terminal") && node.focused),
            "Ctrl-A Ctrl-B did not toggle the sidebar once and preserve terminal focus"
        );
    }
    ensure!(
        !output(&rt.state).contains("RECEIVED_02"),
        "Sidebar toggle sent Ctrl-B to Rex"
    );
    rt.key(ctrl_b);
    wait(rt, |s| output(s).contains("RECEIVED_02"))
        .context("Ctrl-B should still reach Rex outside the prefix")?;
    println!(
        "PASS Ctrl-A Ctrl-B toggles the sidebar and preserves literal Ctrl-B outside the prefix"
    );
    rt.key(ctrl_a.clone());
    rt.key(Key::Text("?".into()).into());
    step(rt);
    ensure!(
        rt.find("shortcuts-dialog").is_some(),
        "Ctrl-A then question mark did not show the keyboard help"
    );
    tap(rt, "close-shortcuts")?;
    ensure!(
        rt.find("shortcuts-dialog").is_none()
            && rt
                .elements()
                .iter()
                .any(|item| item.focused && item.key.as_deref() == Some("terminal")),
        "Closing keyboard help did not restore the terminal's keyboard focus"
    );
    rt.key(ctrl_a.clone());
    step(rt);
    ensure!(
        rt.state.command.prefix_is_pending(),
        "The prefix did not arm after closing keyboard help"
    );
    // The prefix and its hint wait for a key, however long that takes.
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.state.command.prefix_is_pending() && rt.find("terminal-prefix-hint").is_some(),
        "The prefix or its hint closed by itself before a key was pressed"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !rt.state.command.prefix_is_pending() && rt.find("terminal-prefix-hint").is_none(),
        "Escape did not cancel the prefix and close its hint"
    );
    rt.key(Key::Text("z".into()).into());
    wait(rt, |s| output(s).contains("RECEIVED_7a"))
        .with_context(|| format!("Typing after Escape produced {:?}", output(&rt.state)))?;
    println!(
        "PASS the optional Ctrl-A prefix preserves ordinary input and can send a literal Ctrl-A"
    );
    #[cfg(target_os = "macos")]
    recorder::prove(rt, &ctrl_a)?;
    Ok(())
}

pub(super) fn echoed_hex(contents: &str, bytes: [&str; 3]) -> bool {
    // BSD od pads each byte. Compare the values independently of column formatting.
    let values: Vec<_> = contents.split_ascii_whitespace().collect();
    values.windows(bytes.len()).any(|window| window == bytes)
}

fn prove_terminal_pointer(rt: &mut Runtime<State>) -> Result<()> {
    use collie::terminal_screen::WheelBehavior;
    let trace = std::path::PathBuf::from(
        std::env::var_os("COLLIE_MOUSE_TRACE").context("Mouse byte trace")?,
    );
    let other = std::env::var("COLLIE_MOUSE_OTHER")?;
    let active = std::env::var("COLLIE_MOUSE_ACTIVE")?;
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|space| space.blocks.iter().any(|block| block.block_id == active))
    })?;
    tap(rt, &format!("block/{active}"))?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == active
                && frame.wheel == WheelBehavior::Mouse
                && frame.contents().contains("TERMINAL_INPUT_READY")
        })
    })
    .with_context(|| {
        format!(
            "The mouse fixture did not start: {:?}",
            rt.state
                .snapshot
                .frame
                .as_ref()
                .map(|frame| frame.contents())
        )
    })?;
    let expected = prove_mouse_reports(rt, "terminal-grid", |s| s.snapshot.frame.as_ref(), &trace)?;
    tap_terminal_action(rt, "pin-terminal")?;
    tap(rt, &format!("block/{other}"))?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|t| t.block == other)
            && s.snapshot.companion.is_some()
    })?;
    let (x, y) = rt
        .find("companion-output-viewport")
        .context("Passive pinned terminal")?;
    drag_terminal(rt, (x, y), (x + 11.0, y + 5.0));
    std::thread::sleep(Duration::from_millis(70));
    ensure!(
        std::fs::read(&trace)? == expected,
        "A passive terminal preview forwarded mouse input"
    );
    println!(
        "PASS Rex reports precise SGR mouse click and drag, with local Shift selection and a quiet passive preview"
    );
    tap(rt, &format!("block/{active}"))?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target.block == active && frame.wheel == WheelBehavior::Mouse
        })
    })?;
    let frame = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("Active mouse terminal")?;
    let point = mouse_point(mouse_geometry(rt, "terminal-grid", frame)?, 2.5, 1.5);
    rt.pointer_down(point.0, point.1);
    step(rt);
    let pressed = [expected, b"\x1b[<0;3;2M"].concat();
    let released = [pressed.as_slice(), b"\x1b[<0;3;2m"].concat();
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == pressed)
    })?;
    let mut last_space = app_chord('p');
    last_space.mods.alt = true;
    rt.key(last_space);
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.block == other)
    })
    .context("Last space did not navigate while the button was down")?;
    rt.pointer_up(point.0, point.1);
    step(rt);
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == released)
    })
    .with_context(|| {
        format!(
            "Switching spaces must release the mouse on the original Rex terminal: {:?}",
            std::fs::read(&trace)
        )
    })?;
    println!("PASS switching spaces mid-drag releases the original Rex terminal");
    tap(rt, &format!("block/{active}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == active)
    })?;
    let frame = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("Active mouse terminal")?;
    let geometry = mouse_geometry(rt, "terminal-grid", frame)?;
    let start = mouse_point(geometry, 2.5, 1.5);
    let end = mouse_point(geometry, 8.5, 4.5);
    let pressed = [released.as_slice(), b"\x1b[<0;3;2M"].concat();
    let released = [pressed.as_slice(), b"\x1b[<0;9;5m"].concat();
    rt.pointer_down(start.0, start.1);
    step(rt);
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == pressed)
    })?;
    let worker = rt.state.worker.as_ref().context("Live Rex worker")?;
    let epoch = rt.state.snapshot.connection_epoch;
    let occupied: Vec<_> = std::iter::from_fn(|| worker.reserve_for(epoch)).collect();
    ensure!(
        !occupied.is_empty(),
        "The proof could not fill the worker queue"
    );
    rt.pointer_move(end.0, end.1);
    step(rt);
    rt.pointer_up(end.0, end.1);
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == released)
    })
    .context("Rex did not receive release at the final cell with a saturated worker queue")?;
    drop(occupied);
    ensure!(
        rt.state.notice.is_empty(),
        "Dropping motion should keep the terminal layout stable"
    );
    println!("PASS a full worker queue still releases the mouse at the final cell");
    open_diagnostics(rt)?;
    tap(rt, "connection-reconnect")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.block == active)
    })?;
    tap(rt, "connection-close")?;
    let frame = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .context("Reconnected mouse terminal")?;
    let point = mouse_point(mouse_geometry(rt, "terminal-grid", frame)?, 2.5, 1.5);
    rt.pointer_down(point.0, point.1);
    step(rt);
    rt.pointer_up(point.0, point.1);
    let after_reconnect = [released.as_slice(), b"\x1b[<0;3;2M\x1b[<0;3;2m"].concat();
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == after_reconnect)
    })
    .context("A reconnected terminal should receive its next mouse press and release once")?;
    println!("PASS a reconnected Rex terminal accepts mouse input without switching tabs");
    Ok(())
}

pub(super) fn mouse_geometry(
    rt: &Runtime<State>,
    grid: &str,
    frame: &collie::terminal_screen::TerminalFrame,
) -> Result<[f32; 4]> {
    let [x, y, width, height] = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(grid))
        .map(|node| node.rect)
        .context("Mouse-reporting terminal grid")?;
    Ok([
        x,
        y,
        width / f32::from(frame.columns),
        height / f32::from(frame.height()),
    ])
}

pub(super) fn mouse_point([x, y, width, height]: [f32; 4], column: f32, row: f32) -> (f32, f32) {
    (x + column * width, y + row * height)
}

pub(super) fn prove_mouse_reports(
    rt: &mut Runtime<State>,
    grid: &str,
    frame: impl Fn(&State) -> Option<&collie::terminal_screen::TerminalFrame>,
    trace: &Path,
) -> Result<&'static [u8]> {
    let geometry = |rt: &Runtime<State>| {
        let frame = frame(&rt.state).context("Mouse-reporting fixture frame")?;
        mouse_geometry(rt, grid, frame)
    };
    let bytes = || std::fs::read(trace).unwrap_or_default();
    let expected = b"\x1b[<0;3;2M\x1b[<32;8;4M\x1b[<0;8;4m\x1b[<0;5;3M\x1b[<0;5;3m";
    let frame = geometry(rt)?;
    drag_terminal(
        rt,
        mouse_point(frame, 2.5, 1.5),
        mouse_point(frame, 7.5, 3.5),
    );
    let (click_x, click_y) = mouse_point(frame, 4.5, 2.5);
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    step(rt);
    wait(rt, |_| bytes().len() >= expected.len())
        .with_context(|| format!("Mouse drag and click never reached Rex: {:?}", bytes()))?;
    ensure!(
        bytes() == expected,
        "Rex received wrong or duplicate mouse events: {:?}",
        bytes()
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.physical_input(rune::PhysicalInput::Modifiers(rune::Mods {
        shift: true,
        ..Default::default()
    }));
    let select = geometry(rt)?;
    drag_terminal(
        rt,
        mouse_point(select, 0.15, 1.5),
        mouse_point(select, 21.5, 1.5),
    );
    rt.physical_input(rune::PhysicalInput::Modifiers(rune::Mods::default()));
    rt.key(app_chord('c'));
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "Select this text")
    })
    .with_context(|| {
        format!(
            "Shift-drag on {grid} should select local text: {:?} ({frame:?} to {select:?})",
            clipboard.text().as_ref().map(|text| text.as_str()),
        )
    })?;
    ensure!(
        bytes() == expected,
        "Shift-drag sent mouse input to the program"
    );
    Ok(expected)
}

fn prove_passive_momentum(
    rt: &mut Runtime<State>,
    dir: &Path,
    active: &collie::backend::Target,
    surface: &str,
    capture: &str,
    return_live: &str,
    reading: impl Fn(&State) -> Option<bool>,
) -> Result<()> {
    use rune::GesturePhase::{Began, Ended};
    let wheel = |rt: &mut Runtime<State>, delta: f32, phase, momentum| -> Result<()> {
        let (x, y) = rt.find(surface).context("Missing passive wheel surface")?;
        rt.wheel_event(
            rune::WheelEvent::new(0.0, delta)
                .at(x, y)
                .precise(true)
                .phase(phase)
                .momentum(momentum),
        );
        rt.frame(0.0);
        Ok(())
    };
    wheel(rt, 1.0, Began, false)?;
    let epoch = rt.state.snapshot.connection_epoch;
    open_diagnostics(rt)?;
    tap(rt, "connection-reconnect")?;
    tap(rt, "connection-close")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.snapshot.selected.as_ref() == Some(active)
            && reading(s) == Some(false)
    })?;
    wheel(rt, 0.0, Ended, false)?;
    wheel(rt, 320.0, Began, true)?;
    for _ in 0..16 {
        step(rt);
        ensure!(
            reading(&rt.state) == Some(false),
            "Pre-reconnect trackpad momentum scrolled a renewed passive Rex preview"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    wheel(rt, 0.0, Ended, true)?;
    rt.frame(0.1);
    wheel(rt, 320.0, Began, false)?;
    wait(rt, |s| reading(s) == Some(true))?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(active));
    screenshot(
        rt,
        &dir.join(format!("{capture}-new-gesture-after-reconnect.png")),
    )?;
    println!(
        "PASS {capture} momentum ends with its Rex visit while a fresh gesture scrolls the renewed preview"
    );
    visible_controls(rt, &[return_live])
        .context("Only the passive preview reading history needs its Back to live action")?;
    let active_grid = rt.state.terminal_size;
    let active_owns_grid = rt.state.snapshot.interactive;
    return_on(rt, return_live)?;
    wait(rt, |s| reading(s) == Some(false))?;
    wheel(rt, 0.0, Ended, false)?;
    wheel(rt, 320.0, Began, true)?;
    for _ in 0..8 {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        reading(&rt.state) == Some(false)
            && rt.find(return_live).is_none()
            && rt.state.snapshot.selected.as_ref() == Some(active)
            && rt.state.terminal_size == active_grid
            && rt.state.snapshot.interactive == active_owns_grid
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "Returning passive output to live must keep input at the active terminal"
    );
    rt.paste("INPUT_AFTER_PASSIVE_LIVE");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == *active && frame.contents().contains("INPUT_AFTER_PASSIVE_LIVE")
        })
    })?;
    println!(
        "PASS {capture} Back to live only moves the preview and leaves the original terminal accepting input"
    );
    let viewport = rt.window_viewport();
    rt.set_viewport((390.0, 800.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    let ([x, y, width, height], _) = rt.presented(surface).context("Phone passive preview")?;
    let (x, y) = (x + width / 2.0, y + height / 4.0);
    rt.touch(137, rune::TouchPhase::Started, x, y, 0.0);
    for frame in 1..=10 {
        rt.touch(
            137,
            rune::TouchPhase::Moved,
            x,
            y + height * 0.05 * frame as f32,
            f64::from(frame) / 60.0,
        );
        step(rt);
    }
    rt.touch(137, rune::TouchPhase::Ended, x, y + height / 2.0, 0.2);
    wait(rt, |s| reading(s) == Some(true))
        .with_context(|| format!("A single-finger swipe did not scroll the {capture} preview"))?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(active)
            && focused(rt, "terminal")
            && rt.state.snapshot.frame.as_ref().is_some_and(|frame| !frame.reading_history),
        "Touching the {capture} preview moved focus or scrolled the active shell"
    );
    visible_controls(rt, &[return_live])?;
    let (title, size) = if capture == "split" {
        ("Logs shell", 11.0)
    } else {
        ("Pinned · Scratch", 12.0)
    };
    let needed = rune::text::measure(title, &[], ui::font(size, 650.0), None).0;
    let room = rt
        .elements()
        .iter()
        .find(|node| node.text.as_deref() == Some(title))
        .map_or(0.0, |node| node.visible[2]);
    ensure!(
        room + 1.0 >= needed,
        "The phone {capture} heading has {room} points for {title:?}, which needs {needed}"
    );
    let a11y = rt.accessibility_json();
    let button = accessibility_node(&a11y, return_live)
        .context("Return-to-live accessibility control")?;
    ensure!(button["name"] == "Back to live");
    let ([_, _, width, height], _) = rt.presented(return_live).context("Live button size")?;
    ensure!(width >= 44.0 && height >= 44.0, "The Live touch target is too small");
    screenshot(rt, &dir.join(format!("{capture}-phone-touch-history.png")))?;
    tap(rt, return_live)?;
    wait(rt, |s| reading(s) == Some(false))?;
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!("PASS touch scrolls the {capture} preview while keeping the active shell");
    Ok(())
}

fn prove_terminal_momentum(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let show = |rt: &mut Runtime<State>, name: &str, marker: &str| -> Result<()> {
        wait(rt, |s| {
            s.snapshot
                .sessions
                .iter()
                .any(|session| session.label == name)
        })?;
        let target = rt
            .state
            .snapshot
            .sessions
            .iter()
            .find(|session| session.label == name)
            .and_then(|session| {
                session.blocks.first().map(|block| collie::backend::Target {
                    session: session.session_id.clone(),
                    block: block.block_id.clone(),
                })
            })
            .context("Missing momentum terminal")?;
        rt.update(|s, tx| {
            s.preview_terminal(&target, tx);
        });
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == target
                    && !frame.reading_history
                    && frame.contents().contains(marker)
            })
        })
    };
    let wheel = |rt: &mut Runtime<State>, delta: f32, phase, momentum| -> Result<()> {
        let (x, y) = rt.find("terminal-grid").context("Missing momentum grid")?;
        rt.wheel_event(
            rune::WheelEvent::new(0.0, delta)
                .at(x, y)
                .precise(true)
                .phase(phase)
                .momentum(momentum),
        );
        rt.frame(0.0);
        Ok(())
    };
    use rune::GesturePhase::{Began, Ended};
    let reading = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.reading_history)
    };
    show(rt, "Original scroll", "FIRST_WHEEL_READY")?;
    wheel(rt, 1.0, Began, false)?;
    wheel(rt, 0.0, Ended, false)?;
    wheel(rt, 320.0, Began, true)?;
    wait(rt, reading).context("Momentum should scroll the terminal that began the gesture")?;
    wheel(rt, 0.0, Ended, true)?;
    tap(rt, "terminal-jump-live")?;
    wait(rt, |s| !reading(s))?;
    rt.frame(0.1);
    wheel(rt, 320.0, Began, false)?;
    wait(rt, reading)?;
    tap(rt, "terminal-jump-live")?;
    wait(rt, |s| !reading(s))?;
    wheel(rt, 0.0, Ended, false)?;
    wheel(rt, 320.0, Began, true)?;
    for _ in 0..8 {
        step(rt);
        ensure!(
            !reading(&rt.state),
            "Trackpad momentum resumed scrolling after Back to live"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    wheel(rt, 0.0, Ended, true)?;
    rt.frame(0.1);
    wheel(rt, 1.0, Began, false)?;
    show(rt, "Other scroll", "SECOND_WHEEL_READY")?;
    wheel(rt, 0.0, Ended, false)?;
    wheel(rt, 320.0, Began, true)?;
    for _ in 0..16 {
        step(rt);
        ensure!(
            !reading(&rt.state),
            "Old trackpad momentum scrolled the replacement Rex terminal"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    screenshot(rt, &dir.join("terminal-after-old-momentum.png"))?;
    wheel(rt, 0.0, Ended, true)?;
    rt.frame(0.1);
    wheel(rt, 320.0, Began, false)?;
    wait(rt, reading).context("The next gesture should scroll the newly shown terminal")?;
    println!(
        "PASS trackpad momentum stays with the exact terminal and the next gesture scrolls normally"
    );
    Ok(())
}

fn measure_touch_scroll(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use rune::TouchPhase::{Ended, Moved, Started};

    rt.set_viewport((412.0, 800.0), 1.0);
    let position = |s: &Snapshot| s.frame.as_ref()?.scrollback.map(|history| history.top);
    wait(rt, |s| position(&s.snapshot).is_some_and(|top| top > 15))?;
    let grid_y = |rt: &Runtime<State>| {
        rt.presented("terminal-grid").map(|(rect, _)| rect[1]).context("Terminal grid")
    };
    let rest = grid_y(rt)?;
    let x = 160.0;
    let y = 250.0;
    let line = crate::terminal::cell_height(&rt.state);
    let start = 5.15 * line;
    let partial = 0.15 * line;
    rt.touch(1, Started, x, y, 0.0);
    rt.touch(1, Moved, x, y + start, 0.02);
    let origin = position(&rt.state.snapshot).context("Terminal history")?;
    wait(rt, |s| position(&s.snapshot).is_some_and(|top| top < origin))?;
    let before = grid_y(rt)?;
    let history = position(&rt.state.snapshot);
    rt.touch(1, Moved, x, y + start + partial, 0.03);
    step(rt);
    let moved = grid_y(rt)? - before;
    ensure!(
        (moved - partial).abs() <= 1.0 && position(&rt.state.snapshot) == history,
        "A {partial:.1} point drag should move the text while staying on the same row, moved {moved:.1}"
    );
    screenshot(rt, &dir.join("folded-terminal-mid-drag.png"))?;

    // Leave the window on the current Rex frame during a burst of Android touch samples.
    // The painted viewport should follow all the samples before the worker frame arrives.
    let before = grid_y(rt)?;
    let fast = 4.0 * line;
    for sample in 1..=4 {
        rt.touch(1, Moved, x, y + start + partial + fast * sample as f32 / 4.0, 0.03 + f64::from(sample) * 0.004);
    }
    rt.frame(1.0 / 60.0);
    let advanced = grid_y(rt)? - before;
    ensure!(
        (advanced - fast).abs() <= 1.0 && position(&rt.state.snapshot) == history,
        "Fast drag covered {fast:.1} points before the next Rex frame, but the grid moved {advanced:.1}"
    );
    let reverse = 2.0 * line;
    rt.touch(1, Moved, x, y + start + partial - reverse, 0.064);
    rt.frame(1.0 / 60.0);
    let reversed = grid_y(rt)? - before;
    ensure!(
        (reversed + reverse).abs() <= 1.0 && position(&rt.state.snapshot) == history,
        "Reversing a fast drag should move into buffered rows on the other side, moved {reversed:.1}"
    );
    wait(rt, |s| position(&s.snapshot) == history.map(|row| row + 2))?;

    let next_snapshot = |s: &State| {
        s.worker.as_ref().context("Rex worker")?.snapshot(0).context("Rex snapshot")
    };
    let mut samples = Vec::new();
    for index in 0..24 {
        let (_, prior) = next_snapshot(&rt.state)?;
        let top = position(&prior).context("Terminal history")?;
        let dy = if index % 2 == 0 { 125.0 } else { 90.0 };
        let began = Instant::now();
        rt.touch(1, Moved, x, y + dy, 0.08 + f64::from(index) * 0.02);
        rt.frame(1.0 / 60.0);
        loop {
            let (_, next) = next_snapshot(&rt.state)?;
            if position(&next).is_some_and(|updated| updated != top) {
                samples.push(began.elapsed().as_secs_f64() * 1000.0);
                break;
            }
            ensure!(
                began.elapsed() < Duration::from_millis(160),
                "Touch move did not reach the terminal viewport"
            );
            std::thread::sleep(Duration::from_micros(200));
        }
        rt.update(|s, tx| {
            poll(s, 0.0, tx);
        });
    }
    rt.touch(1, Ended, x, y + 90.0, 0.55);
    step(rt);
    wait(rt, |s| s.touch_scroll.settled())?;
    ensure!((grid_y(rt)? - rest).abs() <= 1.0, "The terminal should settle on a full row after the drag");
    samples.sort_by(f64::total_cmp);
    println!(
        "Touch move to viewport publication in ms, p50 {:.2}, p90 {:.2}",
        samples[samples.len() / 2],
        samples[9 * samples.len() / 10]
    );
    Ok(())
}

fn prove_history_flick(rt: &mut Runtime<State>) -> Result<()> {
    use rune::TouchPhase::{Ended, Moved, Started};

    rt.set_viewport((412.0, 800.0), 1.0);
    let position = |s: &State| s.snapshot.frame.as_ref()?.scrollback.map(|history| history.top);
    let history_end = |s: &State| s.snapshot.frame.as_ref()?.scrollback.map(|history| history.end());
    wait(rt, |s| history_end(s).is_some_and(|end| end > 60))?;
    let line = crate::terminal::cell_height(&rt.state);
    let (x, y) = (160.0, 300.0);
    let mut missed = Vec::new();
    for (index, (direction, from_live)) in [(1.0_f32, true), (1.0, false), (-1.0, false)]
        .into_iter()
        .enumerate()
    {
        let end = history_end(&rt.state).context("Terminal history")?;
        let start = if from_live { end } else { end / 2 };
        rt.update(|s, _| {
            let target = s.snapshot.selected.clone().expect("Selected history fixture");
            s.send(crate::worker::Command::TerminalViewport {
                target,
                connection: s.snapshot.connection_epoch,
                selection: s.snapshot.selection_ack,
                change: if from_live {
                    crate::worker::ViewportChange::Live
                } else {
                    crate::worker::ViewportChange::Row(start)
                },
            });
        });
        wait(rt, |s| position(s) == Some(start))?;
        let at = 10.0 * index as f64;
        let travel = line * 6.0 * direction;
        rt.touch(1, Started, x, y, at);
        for sample in 1..=3 {
            rt.touch(1, Moved, x, y + travel * sample as f32 / 3.0, at + f64::from(sample) * 0.014);
        }
        rt.touch(1, Ended, x, y + travel, at + 0.045);
        for _ in 0..54 {
            step(rt);
            std::thread::sleep(Duration::from_millis(3));
        }
        let top = position(&rt.state).context("Terminal history after flick")?;
        let scrolled = (start as isize - top as isize) as f32 * direction;
        if scrolled <= 6.0 {
            missed.push(format!("finger {direction:+} from row {start}: {scrolled} rows"));
        }
    }
    ensure!(missed.is_empty(), "Batched flicks should coast past six dragged rows: {}", missed.join(", "));
    println!("PASS batched folded history flicks coast in both directions, including from live output");
    Ok(())
}

fn prove_terminal_input(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    if mode == "wheel-momentum" {
        return prove_terminal_momentum(rt, dir);
    }
    let prompt = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .map(|f| f.contents())
            .is_some_and(|contents| contents.contains("TERMINAL_INPUT_READY"))
    };
    if mode == "mouse-pointer" {
        return prove_terminal_pointer(rt);
    }
    wait(rt, prompt)?;
    if matches!(mode, "touch-mouse" | "touch-flick" | "touch-flick-reverse" | "touch-transcript-flick") {
        rt.set_viewport((412.0, 800.0), 1.0);
        step(rt);
        let line = crate::terminal::cell_height(&rt.state);
        let transcript_boundary = mode == "touch-transcript-flick";
        let (y, travel) = if transcript_boundary {
            // Start inside the transcript and release several rows into the TUI footer.
            let (grid, _) = rt.presented("terminal-grid").context("Terminal grid")?;
            (grid[1] + 10.4 * line, 14.3)
        } else {
            (230.0, 6.3)
        };
        let direction = if mode == "touch-flick-reverse" { -1.0 } else { 1.0 };
        let dragged = direction * travel * line;
        rt.touch(1, rune::TouchPhase::Started, 160.0, y, 0.0);
        if mode != "touch-mouse" {
            for sample in 1..=3 {
                rt.touch(1, rune::TouchPhase::Moved, 160.0,
                    y + dragged * sample as f32 / 3.0, f64::from(sample) * 0.02);
            }
            rt.touch(1, rune::TouchPhase::Ended, 160.0, y + dragged, 0.07);
        } else {
            rt.touch(1, rune::TouchPhase::Moved, 160.0, y + dragged, 0.02);
            for _ in 0..8 {
                step(rt);
            }
            rt.touch(1, rune::TouchPhase::Ended, 160.0, y + dragged, 0.16);
        }
        wait(rt, |s| s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.contents().contains("TOUCH_WHEEL_EVENTS:")
        }))?;
        let frame = rt.state.snapshot.frame.as_ref().context("Rex mouse fixture")?;
        if mode != "touch-mouse" {
            let count: usize = frame.contents().lines()
                .find_map(|line| line.trim().strip_prefix("TOUCH_WHEEL_EVENTS:"))
                .context("Number of flick steps")?.parse()?;
            ensure!(
                count > travel as usize,
                "A flick should keep scrolling after release, received {count} steps for {travel:.1} rows of travel"
            );
            if transcript_boundary {
                println!("PASS transcript flick coasts after the finger crosses into the TUI footer");
            } else {
                println!("PASS folded full-screen flick moves in direction {direction:+} after release");
            }
            return Ok(());
        }
        ensure!(frame.contents().contains("TOUCH_WHEEL_EVENTS:6"),
            "A six-line drag should reach the full-screen program as six wheel steps: {}", frame.contents());
        println!("PASS a six-line folded touch drag delivers all six wheel steps to the Rex program");
        return Ok(());
    }
    if mode == "file-upload" {
        let fixture = PathBuf::from(std::env::var("COLLIE_UPLOAD_FIXTURE")?);
        let filename = fixture.file_name().and_then(|name| name.to_str()).context("Fixture filename")?;
        let receipt = PathBuf::from(std::env::var("COLLIE_UPLOAD_RECEIPT")?);
        rt.set_viewport((412.0, 800.0), 1.0);
        step(rt);
        tap(rt, "terminal")?;
        let image = filename.ends_with(".png");
        ensure!(rt.state.hq_worker.is_none(), "Test the Rex-only attachment path");
        let action = if image { "terminal-attach-image" } else { "terminal-attach-file" };
        tap_terminal_action(rt, action)?;
        ensure!(rt.file_dialog().is_some(), "Attach file should open the document picker");
        rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(
            filename, std::fs::read(&fixture)?,
        )))?;
        wait(rt, |s| {
            let suffix = if image { "screenshot.png" } else { "recording.mp4" };
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.contents().replace('\n', "").contains(suffix)
            })
        }).context("Rex should paste the uploaded file path")?;
        ensure!(!receipt.exists(), "Attaching a file must leave Enter to the user");
        rt.key(Key::Enter.into());
        wait(rt, |_| receipt.exists())?;
        println!("PASS folded Command attaches {filename} and pastes its path without submitting");
        return Ok(());
    }
    if mode == "touch-history-flick" {
        return prove_history_flick(rt);
    }
    if mode == "touch-latency" {
        return measure_touch_scroll(rt, dir);
    }
    if mode == "copy" {
        return prove_terminal_copy(rt);
    }
    if mode == "render-cost" {
        return measure_terminal_render(rt);
    }
    if mode == "paced-echo" {
        return measure_paced_echo(rt);
    }
    if mode == "unfold" { return mobile::unfold(rt, dir); }
    if mode == "pan" {
        return prove_shared_viewport(rt);
    }
    ensure!(
        !rt.state.snapshot.interactive,
        "Fixture must begin as a preview"
    );
    let mut other = if mode == "shared" {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let socket = std::env::var("COLLIE_SOCKET")?;
        let target = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Missing fixture terminal")?;
        let mut client = runtime.block_on(Backend::connect(&socket))?;
        runtime.block_on(client.take_size(&target, 80, 24))?;
        wait(rt, |s| s.snapshot.terminal_owned_elsewhere)?;
        Some((runtime, client, target))
    } else {
        None
    };
    if matches!(mode, "full-screen" | "mouse-tracking") {
        ensure!(
            !rt.elements().iter().any(|node| node
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("terminal-scrollback/"))),
            "An alternate-screen program should retain its full terminal surface"
        );
        let block = rt
            .state
            .snapshot
            .selected
            .as_ref()
            .context("Wheel fixture terminal")?
            .block
            .clone();
        tap(rt, &format!("block/{block}"))?;
        wait(rt, |s| s.snapshot.interactive)?;
        let (x, y) = rt.find("terminal").context("Missing terminal surface")?;
        rt.wheel_event(rune::WheelEvent::new(0.0, 64.0).at(x, y).notch(true));
        step(rt);
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|f| {
                let bytes = if mode == "mouse-tracking" {
                    ["1b", "5b", "3c"]
                } else {
                    ["1b", "5b", "41"]
                };
                let contents = f.contents();
                contents.contains("WHEEL_REACHED_APP") && echoed_hex(&contents, bytes)
            })
        })
        .context("Wheel did not reach the focused full-screen terminal program")?;
        println!("PASS wheel is delivered to the focused full-screen terminal program");
        return Ok(());
    }
    if mode == "wheel" {
        prove_terminal_scrollbar(rt, dir)?;
        let commits = fractional_wheel_commits(rt, "terminal-grid")?;
        ensure!(
            commits == 0 && rt.state.scroll_points.abs() > 0.0,
            "Fractional wheel deltas should accumulate without rebuilding the Command UI. Commits: {commits}"
        );
        let (x, y) = rt.find("terminal").context("Missing terminal surface")?;
        rt.wheel_event(rune::WheelEvent::new(0.0, 320.0).at(x, y).notch(true));
        step(rt);
        wait(rt, |s| s.snapshot.frame.is_some() && !prompt(s))
            .context("Mouse wheel did not reveal terminal history")?;
        screenshot(rt, &dir.join("terminal-scrollback.png"))?;
        ensure!(
            rt.find("terminal-jump-live").is_some()
                && rt
                    .elements()
                    .iter()
                    .any(|item| item.text.as_deref() == Some("Scrollback")),
            "The terminal footer did not distinguish scrollback from live output"
        );
        rt.update(|_, tx| tx.focus_when_shown("terminal-jump-live", true));
        step(rt);
        ensure!(focused(rt, "terminal-jump-live"));
        screenshot(rt, &dir.join("terminal-scrollback-keyboard.png"))?;
        rt.key(Key::Enter.into());
        wait(rt, prompt).context("Back to live did not return to the terminal prompt")?;
        ensure!(
            !rt.state.snapshot.interactive
                && rt.find("terminal-jump-live").is_none()
                && focused(rt, "terminal"),
            "Returning to live output should restore terminal focus without taking ownership"
        );
        rt.update(|s, _| {
            s.send(collie::worker::Command::TerminalViewport {
                target: s
                    .snapshot
                    .selected
                    .clone()
                    .expect("Active fixture terminal"),
                connection: s.snapshot.connection_epoch,
                selection: s.snapshot.selection_ack.wrapping_sub(1),
                change: collie::worker::ViewportChange::Scroll(-120),
            });
        });
        for _ in 0..12 {
            step(rt);
            ensure!(
                prompt(&rt.state),
                "A scroll from an earlier visit changed the active terminal viewport"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        rt.wheel_event(rune::WheelEvent::new(0.0, 320.0).at(x, y).notch(true));
        wait(rt, |s| s.snapshot.frame.is_some() && !prompt(s))?;
        for i in 0..16 {
            let phase = if i == 0 {
                rune::GesturePhase::Began
            } else {
                rune::GesturePhase::Moved
            };
            rt.wheel_event(
                rune::WheelEvent::new(0.0, -24.0)
                    .at(x, y)
                    .precise(true)
                    .phase(phase),
            );
            step(rt);
        }
        rt.wheel_event(
            rune::WheelEvent::new(0.0, 0.0)
                .at(x, y)
                .precise(true)
                .phase(rune::GesturePhase::Ended),
        );
        wait(rt, prompt).context("Trackpad did not return to live terminal output")?;
        println!(
            "PASS wheel, trackpad and Back to live preserve ownership and reject a stale viewport change"
        );
        return Ok(());
    }
    tap(rt, "terminal")?;
    rt.key(Key::Text("F".into()).into());
    rt.paste("IRST_INPUT_ONCE");
    rt.key(Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        (s.snapshot.interactive || (mode == "shared" && s.snapshot.terminal_owned_elsewhere))
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().matches("FIRST_INPUT_ONCE").count() == 1)
    })
    .context("Terminal focus did not deliver the first key and paste exactly once and in order")?;
    if let Some((runtime, client, target)) = &mut other {
        let catalog = runtime.block_on(client.catalog())?;
        ensure!(
            catalog.iter().flat_map(|s| &s.blocks).any(|block| {
                block.block_id == target.block
                    && block.owner.as_ref() == Some(&client.control.client_id)
            }),
            "Click or typing replaced another client's terminal size claim"
        );
        println!("PASS typing keeps the other client's size claim");
        rt.update(|_, tx| tx.focus_when_shown("take-control", true));
        step(rt);
        ensure!(focused(rt, "take-control"));
        screenshot(rt, &dir.join("shared-terminal-size-keyboard.png"))?;
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.snapshot.interactive && !s.snapshot.terminal_owned_elsewhere
        })
        .context("Return on Resize here should take over the selected terminal's size")?;
        ensure!(
            focused(rt, "terminal"),
            "Return should restore terminal focus"
        );
        println!("PASS explicit keyboard terminal size handoff restores terminal focus");

        runtime.block_on(client.take_size(target, 80, 24))?;
        wait(rt, |s| s.snapshot.terminal_owned_elsewhere)?;
        rt.set_viewport((256.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        step(rt);
        step(rt);
        ensure!(rt.find("take-control").is_none());
        tap(rt, "terminal-actions")?;
        screenshot(rt, &dir.join("shared-terminal-size-compact-menu.png"))?;
        return_on(rt, "take-control")?;
        wait(rt, |s| {
            s.snapshot.interactive && !s.snapshot.terminal_owned_elsewhere
        })
        .context("Resize terminal in the compact menu should take over from the other client")?;
        ensure!(focused(rt, "terminal") && rt.find("terminal-action-strip").is_none());
        println!("PASS compact Terminal actions hands off the same Rex terminal size");
    }
    println!("PASS first keystroke and paste arrive in order after one terminal click");
    Ok(())
}

fn prove_terminal_scrollbar(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let nodes = rt.elements();
    let track = nodes
        .iter()
        .find(|node| {
            node.key.as_deref().is_some_and(|key| {
                key.starts_with("terminal-scrollback/") && !key.ends_with("/thumb")
            })
        })
        .context("A terminal with history needs a visible scrollbar")?;
    let key = track.key.as_deref().context("Keyed terminal scrollbar")?;
    let thumb = format!("{key}/thumb");
    let [x, y, width, height] = track.rect;
    let center = x + width / 2.0;
    let (_, live_thumb) = rt.find(&thumb).context("Scrollbar thumb at live output")?;
    let grid = rt.state.terminal_size;
    ensure!(live_thumb > y + height * 0.75 && width <= 14.0);
    rt.pointer_down(center, y + 3.0);
    step(rt);
    rt.pointer_up(center, y + 3.0);
    step(rt);
    let top = |s: &State| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.reading_history && frame.contents().contains("fixture history 000")
        })
    };
    let live = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| !frame.reading_history)
    };
    wait(rt, top)
        .context("Clicking the scrollbar track did not open the start of the transcript")?;
    let (_, top_thumb) = rt.find(&thumb).context("Scrollbar thumb at top")?;
    ensure!(top_thumb < y + height * 0.25);
    screenshot(rt, &dir.join("terminal-scrollback-thumb.png"))?;

    drag_terminal(rt, (center, top_thumb), (center, y + height - 2.0));
    wait(rt, live).context("Dragging the thumb to the bottom should restore live output")?;
    rt.update(|_, tx| tx.focus(key, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    );
    rt.key(Key::Home.into());
    wait(rt, top).context("Home on the scrollbar should reach the start")?;
    rt.key(Key::PageDown.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .and_then(|frame| frame.scrollback)
            .is_some_and(|history| history.top == history.visible)
    })
    .context("Page Down on the scrollbar should advance by one viewport")?;
    rt.key(Key::End.into());
    wait(rt, live).context("End on the scrollbar should return to live output")?;
    rt.update(|_, tx| tx.focus("terminal", false));
    step(rt);
    ensure!(
        !rt.state.snapshot.interactive && rt.state.terminal_size == grid,
        "Using the scrollbar changed Rex input ownership or the visible grid"
    );
    println!(
        "PASS the scrollbar shows position, supports track click, thumb drag and keyboard, and keeps Rex size ownership"
    );
    Ok(())
}

fn prove_first_shell(rt: &mut Runtime<State>, cwd: &str) -> Result<()> {
    ensure!(
        rt.state.snapshot.sessions.is_empty(),
        "A clean Rex host is required"
    );
    tap_sidebar_new(rt, "new-agent")?;
    tap(rt, "choose-shell")?;
    rt.paste(format!("{cwd}/missing"));
    tap(rt, "launch-start")?;
    wait(rt, |s| s.launch.error.is_some())?;
    ensure!(
        rt.state.launch.open && rt.state.snapshot.sessions.is_empty(),
        "An invalid first folder must not create a Rex space at home"
    );
    tap(rt, "launch-choose-repo")?;
    rt.paste(cwd);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.state.launch.cwd.text == cwd);
    tap(rt, "launch-start")?;
    wait(rt, |s| !s.launch.open && s.snapshot.frame.is_some())?;
    println!("PASS an empty Rex host rejects a missing folder before opening its first shell");
    Ok(())
}

fn prove_shell_launch(rt: &mut Runtime<State>, dir: &Path, cwd: &str) -> Result<()> {
    use collie::hq::Provider;

    let ctrl_t = rune::KeyEvent {
        key: Key::Command('t'),
        mods: terminal_prefix_chord().mods,
    };
    let mut select_all = app_chord('a');
    select_all.mods.shift = false;
    wait(rt, |s| s.snapshot.frame.is_some() && s.hq_worker.is_some())
        .context("Missing live task before opening the terminal composer")?;
    let origin = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing origin")?;
    let original_spaces = rt.state.snapshot.sessions.len();
    tap_sidebar_new(rt, "new-agent")?;
    tap(rt, "launch-name")?;
    rt.paste("Draft title");
    tap(rt, "launch-prompt")?;
    rt.paste("A message for the agent only");
    rt.key(ctrl_t.clone());
    step(rt);
    ensure!(
        rt.state.launch.shell
            && rt.find("launch-name").is_none()
            && rt.find("launch-prompt").is_none(),
        "Ctrl-T should switch to the terminal form from the first-message editor"
    );
    rt.key(ctrl_t);
    step(rt);
    ensure!(
        !rt.state.launch.shell
            && rt.state.launch.provider == Provider::Codex
            && rt.state.launch.title.text == "Draft title"
            && rt.state.launch.prompt.text == "A message for the agent only",
        "Switching modes lost the last provider or draft"
    );

    tap(rt, "launch-cancel")?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(rune::KeyEvent {
        key: Key::Text("C".into()),
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    step(rt);
    ensure!(
        rt.state.launch.shell && rt.state.launch.open,
        "Ctrl-A then Shift-C should open the terminal composer"
    );
    rt.key(select_all.clone());
    rt.paste(format!("{cwd}/missing"));
    step(rt);
    ensure!(rt.state.launch.cwd.text == format!("{cwd}/missing"));
    rt.key(Key::Enter.into());
    wait(rt, |s| s.launch.error.is_some()).with_context(|| {
        format!(
            "Missing-folder error was not shown (open: {}, pending: {}, cwd: {:?}, selected: {:?})",
            rt.state.launch.open,
            rt.state.launch.pending,
            rt.state.launch.cwd.text,
            rt.state.snapshot.selected,
        )
    })?;
    ensure!(
        rt.state.launch.open
            && rt.state.snapshot.sessions.len() == original_spaces
            && rt.state.snapshot.selected.as_ref() == Some(&origin),
        "An unavailable folder should keep the draft and original terminal"
    );
    let mut focus = None;
    rt.update(|_, tx| focus = tx.focused().map(str::to_owned));
    rt.key(select_all);
    rt.paste(cwd);
    step(rt);
    ensure!(
        rt.state.launch.cwd.text == cwd,
        "Corrected path was not entered (focused: {focus:?}, value: {:?})",
        rt.state.launch.cwd.text,
    );
    screenshot(rt, &dir.join("start-shell-existing.png"))?;
    rt.key(Key::Enter.into());
    let existing = {
        wait(rt, |s| {
            !s.launch.open
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target.session == origin.session && frame.target.block != origin.block
                })
        }).with_context(|| format!(
            "Existing-space shell did not open (draft error: {:?}, notice: {:?}, pending: {}, target: {:?})",
            rt.state.launch.error,
            rt.state.notice,
            rt.state.launch.pending,
            rt.state.snapshot.selected,
        ))?;
        rt.state.snapshot.selected.clone().context("No new tab")?
    };
    let assert_pwd = |rt: &mut Runtime<State>| {
        rt.paste("printf 'SHELL-%s\\n%s\\n' 'READY' \"$PWD\"");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                let contents = frame.contents();
                contents.lines().any(|line| line.trim() == "SHELL-READY")
                    && contents.lines().any(|line| line.trim() == cwd)
            })
        })
        .context("The new shell should accept input without a click and run in the chosen folder")
    };
    assert_pwd(rt)?;

    tap_sidebar_new(rt, "new-agent")?;
    tap(rt, "choose-shell")?;
    tap(rt, "launch-choose-repo")?;
    rt.paste(cwd);
    rt.key(Key::Enter.into());
    step(rt);
    if !rt.state.launch.new_session {
        tap(rt, "launch-destination")?;
    }
    screenshot(rt, &dir.join("start-shell-new-space.png"))?;
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        !s.launch.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.session != existing.session)
    }).with_context(|| format!(
        "New-space shell did not open (open: {}, pending: {}, cwd: {:?}, selected: {:?}, error: {:?})",
        rt.state.launch.open,
        rt.state.launch.pending,
        rt.state.launch.cwd.text,
        rt.state.snapshot.selected,
        rt.state.launch.error,
    ))?;
    assert_pwd(rt)?;
    let session = &rt
        .state
        .snapshot
        .selected
        .as_ref()
        .context("No space")?
        .session;
    ensure!(rt.state.command.workspace_path(session) == Some(cwd));
    tap_sidebar_new(rt, "new-agent")?;
    ensure!(rt.state.launch.provider == Provider::Codex && !rt.state.launch.shell);
    tap(rt, "launch-cancel")?;
    println!(
        "PASS the shared launcher preserves the agent draft, validates folders, and opens a plain shell in the exact chosen directory for both destinations"
    );
    Ok(())
}

pub(super) fn prove_long_launch_prompt(rt: &mut Runtime<State>, capture: &Path) -> Result<()> {
    let prompt_caret_visible = |rt: &Runtime<State>| -> Result<()> {
        let field = rt
            .elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("launch-prompt"))
            .context("The prompt field is missing")?;
        let caret = field.caret.context("The prompt lost keyboard focus")?;
        ensure!(
            caret[1] >= field.visible[1] - 1.0
                && caret[1] + caret[3] <= field.visible[1] + field.visible[3] + 1.0,
            "The prompt caret should stay visible, caret {caret:?}, field {:?}",
            field.visible
        );
        Ok(())
    };
    let (viewport, scale) = (rt.window_viewport(), rt.zoom());
    ensure!(
        scale == 1.0,
        "The launch layout fixture starts at normal scale"
    );
    laptop_scale(rt, true);
    ensure!(rt.zoom() == 1.25);
    tap(rt, "launch-prompt")?;
    let prompt = (1..=16)
        .map(|line| format!("Instruction {line}. Preserve the spacing and original line breaks."))
        .collect::<Vec<_>>()
        .join("\n");
    rt.paste(&prompt);
    for _ in 0..24 {
        rt.frame(1.0 / 60.0);
    }
    ensure!(rt.state.launch.prompt.text == prompt);
    screenshot(rt, capture)?;
    visible_controls(rt, &["launch-cancel", "launch-start"])?;
    let elements = rt.elements();
    let footer_in_window = elements
        .iter()
        .filter(|node| matches!(node.key.as_deref(), Some("launch-cancel" | "launch-start")))
        .all(|node| {
            node.rect[1] >= 0.0
                && node.rect[1] + node.rect[3] <= rt.window_viewport().1 / rt.zoom() + 1.0
        });
    ensure!(
        footer_in_window,
        "A long prompt pushed the launch actions below the window"
    );
    prompt_caret_visible(rt)?;
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    screenshot(rt, &capture.with_file_name("launch-minimum-125.png"))?;
    visible_controls(rt, &["launch-dialog", "launch-cancel", "launch-start"])?;
    if let Some(reference) = rt.state.launch.review.as_deref() {
        visible_controls(rt, &["launch-review-reference"])?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("launch-review-reference")
                    && node.text.as_deref() == Some(reference)
            }),
            "The exact PR should stay above the scrolled prompt"
        );
    }
    let ([x, y, width, height], _) = rt
        .presented("launch-dialog")
        .context("Launch dialog bounds")?;
    ensure!(
        x >= 0.0 && y >= 0.0 && x + width <= 510.0 / rt.zoom() && y + height <= 430.0 / rt.zoom(),
        "The launch dialog overflowed the constrained window: {x}, {y}, {width}, {height}"
    );
    prompt_caret_visible(rt).context("Shrinking the form hid the focused prompt caret")?;
    rt.paste(" Keep this detail.");
    for _ in 0..16 {
        rt.frame(1.0 / 60.0);
    }
    ensure!(
        rt.state.launch.prompt.text == format!("{prompt} Keep this detail."),
        "The focused editor lost the prompt during window resize"
    );
    prompt_caret_visible(rt)?;
    rt.paste(" extra instructions".repeat(450));
    tap(rt, "launch-start")?;
    let error = "The first message must be at most 8 KiB.";
    ensure!(rt.state.launch.open && rt.state.launch.error.as_deref() == Some(error));
    screenshot(rt, &capture.with_file_name("launch-prompt-error-125.png"))?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.text.as_deref() == Some(error) && node.visible[3] + 0.5 >= node.rect[3]
        }),
        "The prompt validation error should be visible while the dialog is full"
    );
    rt.update(|s, tx| {
        s.launch.error = None;
        tx.focus_when_shown("launch-prompt", false);
    });
    step(rt);
    rt.key(Key::Command('a').into());
    rt.key(Key::Backspace.into());
    step(rt);
    ensure!(rt.state.launch.prompt.text.is_empty());
    laptop_scale(rt, false);
    rt.set_viewport((390.0, 800.0), 1.0);
    rt.set_keyboard_inset(500.0);
    step(rt);
    let ([_, y, _, height], _) = rt.presented("launch-dialog").context("Phone launcher bounds")?;
    ensure!(
        y >= 0.0 && y + height <= 300.5,
        "The launcher must be entirely above the keyboard, got y {y}, height {height}"
    );
    visible_controls(rt, &["launch-cancel", "launch-start"])?;
    prompt_caret_visible(rt)?;
    screenshot(rt, &capture.with_file_name("launch-phone-keyboard.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    Ok(())
}

fn prove_launch_focus(rt: &mut Runtime<State>, fixture: &str) -> Result<()> {
    use collie::backend::Target;

    #[derive(serde::Deserialize)]
    struct Fixture {
        directory: PathBuf,
        targets: [Target; 2],
    }

    let Fixture {
        directory,
        targets: [first, second],
    } = serde_json::from_str(fixture)?;
    let gate = directory.join("catalog-fault");
    let interrupted = directory.join("catalog-interrupted");
    for (provider, button, target, find_output) in [
        ("Claude", "choose-claude", &second, false),
        ("Codex", "choose-codex", &first, false),
        ("Claude", "choose-claude", &first, true),
    ] {
        wait(rt, |s| {
            ui::terminal_for(s, &first).is_some() && ui::terminal_for(s, &second).is_some()
        })?;
        rt.update(|s, tx| s.open_terminal(&first, tx));
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == first && frame.contents().contains("LAUNCH_FOCUS_READY_1")
            })
        })?;
        tap_sidebar_new(rt, "new-agent")?;
        tap(rt, button)?;
        tap(rt, "launch-name")?;
        rt.paste(format!(
            "Delayed {provider}{}",
            if find_output { " while finding" } else { "" }
        ));
        step(rt);
        if interrupted.exists() {
            std::fs::remove_file(&interrupted)?;
        }
        std::fs::write(&gate, "shell-focus")?;
        wait(rt, |_| interrupted.is_file())?;
        tap(rt, "launch-start")?;
        wait(rt, |s| !s.launch.open && s.pending_terminal.is_some())?;
        let opened = rt.state.pending_terminal.as_ref().unwrap().target.clone();
        ensure!(
            ui::terminal_for(&rt.state, &opened).is_none(),
            "Catalog delay did not hold back the new agent"
        );

        if target != &first {
            let key = crate::command_ui::tabs::key_for(&rt.state, target);
            tap(rt, &key)?;
        }
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target)
        })?;
        tap(rt, "terminal")?;
        if find_output {
            tap_terminal_action(rt, "terminal-search-open")?;
            rt.paste("LAUNCH_FOCUS_READY_1");
            wait(rt, |s| {
                s.snapshot
                    .frame
                    .as_ref()
                    .and_then(|frame| frame.search.as_ref())
                    .is_some_and(|search| {
                        search
                            .result
                            .as_ref()
                            .is_ok_and(|view| !view.pending && view.count == 1)
                    })
            })
            .context("The current terminal should find its own output before the agent arrives")?;
        } else {
            let before = format!("BEFORE_{provider}");
            rt.paste(&before);
            wait(rt, |s| {
                s.snapshot.frame.as_ref().is_some_and(|frame| {
                    &frame.target == target && frame.contents().contains(&before)
                })
            })?;
        }
        std::fs::remove_file(&gate)?;
        wait(rt, |s| {
            s.pending_terminal.is_none() && ui::terminal_for(s, &opened).is_some()
        })?;
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(target),
            "Delayed {provider} launch displaced the current terminal (Find output: {find_output})"
        );
        if find_output {
            ensure!(
                rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("terminal-search-input") && node.focused
                }),
                "Completing an agent launch closed the live terminal search field"
            );
            rt.key(Key::Escape.into());
            step(rt);
        }
        let after = if find_output {
            "AFTER_FIND".to_owned()
        } else {
            format!("AFTER_{provider}")
        };
        rt.paste(&after);
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target && frame.contents().contains(&after))
        })?;
        if find_output {
            println!(
                "PASS delayed {provider} launch keeps terminal Find open on the user's current output"
            );
        } else {
            println!(
                "PASS delayed {provider} launch leaves input in the terminal the user is typing in"
            );
        }
    }
    Ok(())
}

fn prove_agent_split(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    use collie::{backend::Target, hq::Provider};

    #[derive(serde::Deserialize)]
    struct Fixture {
        anchor: Target,
        stale: Target,
        window: String,
        cwd: String,
        legacy: bool,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.hq_worker.is_some() && ui::terminal_for(s, &fixture.anchor).is_some()
    })?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;

    let open = |rt: &mut Runtime<State>, by_palette: bool| -> Result<()> {
        tap(rt, "terminal")?;
        if by_palette {
            rt.key(palette_chord());
            step(rt);
            rt.paste("agent split");
            step(rt);
            ensure!(rt.find("palette-command/new-agent-split").is_some());
            rt.key(Key::Enter.into());
        } else {
            rt.key(terminal_prefix_chord());
            let mut chord: rune::KeyEvent = Key::Text("A".into()).into();
            chord.mods.shift = true;
            rt.key(chord.clone());
            step(rt);
            rt.repeat_key(chord);
            step(rt);
            ensure!(
                rt.state.launch.title.text.is_empty(),
                "Holding the split prefix key typed into the task name"
            );
        }
        step(rt);
        step(rt);
        ensure!(
            rt.find("launch-split-destination").is_some(),
            "The launcher did not show the right-split destination"
        );
        Ok(())
    };
    let live = |s: &State, target: &Target| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == target)
    };
    tap(rt, &format!("block/{}", fixture.stale.block))?;
    wait(rt, |s| live(s, &fixture.stale))?;
    open(rt, false)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut external = runtime.block_on(Backend::connect(&std::env::var("COLLIE_SOCKET")?))?;
    runtime.block_on(external.close(&fixture.stale))?;
    wait(rt, |s| {
        ui::terminal_for(s, &fixture.stale).is_none() && live(s, &fixture.anchor)
    })
    .context("Waiting for the surviving pane after closing the disposable tab")?;
    tap(rt, "launch-start")?;
    ensure!(
        rt.state
            .launch
            .error
            .as_deref()
            .is_some_and(|error| error.contains("original pane changed"))
            && rt.state.pending_terminal.is_none(),
        "A split launch was accepted from the replacement for its closed origin"
    );
    return_on(rt, "launch-cancel")?;
    ensure!(
        !rt.state.launch.open && live(&rt.state, &fixture.anchor),
        "Return on Cancel should leave the exact surviving terminal selected"
    );
    if fixture.legacy {
        open(rt, true)?;
        tap(rt, "launch-start")?;
        wait(rt, |s| {
            s.launch
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Update HQ on the Rex host"))
        })?;
        ensure!(
            live(&rt.state, &fixture.anchor),
            "An unavailable split endpoint changed the original pane"
        );
        println!(
            "PASS older HQ reports the split launch requirement without opening a new terminal"
        );
        return Ok(());
    }

    for (provider, key, palette) in [
        (Provider::Claude, "choose-claude", false),
        (Provider::Codex, "choose-codex", true),
    ] {
        if !live(&rt.state, &fixture.anchor) {
            tap(rt, &format!("split-pane/{}", fixture.anchor.block))?;
            wait(rt, |s| live(s, &fixture.anchor))
                .context("Returning to the exact split origin")?;
        }
        open(rt, palette)?;
        return_on(rt, key)?;
        ensure!(
            rt.state.launch.provider == provider
                && !rt.state.launch.pending
                && rt.state.launch.cwd.text == fixture.cwd,
            "Return should select the exact provider without submitting or changing the directory"
        );
        tap(rt, "launch-name")?;
        let title = format!("{} split fixture", provider.name());
        rt.paste(&title);
        tap(rt, "launch-prompt")?;
        rt.paste("Inspect the fixture without changing files.");
        step(rt);
        ensure!(
            rt.state.launch.prompt.text == "Inspect the fixture without changing files.",
            "The prompt editor should keep the complete split launch instruction"
        );
        if provider == Provider::Claude {
            laptop_scale(rt, true);
            visible_controls(rt, &["launch-split-destination", "launch-start"])?;
            screenshot(rt, &dir.join("start-agent-right-split-125.png"))?;
            laptop_scale(rt, false);
            rt.set_viewport((1360.0, 840.0), 1.0);
            step(rt);
        }
        return_on(rt, "launch-start")?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target != fixture.anchor
                    && frame.target.session == fixture.anchor.session
                    && frame.contents().contains("HQ_LAUNCH_FIXTURE")
                    && ui::terminal_for(s, &frame.target)
                        .is_some_and(|block| block.window_id.as_deref() == Some(&fixture.window))
                    && s.attention.agents.iter().any(|agent| {
                        agent.provider == provider
                            && agent.target == frame.target
                            && agent.title == title
                    })
            })
        })
        .with_context(|| {
            format!(
                "Start {} in place. {:?}",
                provider.name(),
                rt.state.launch.error
            )
        })?;
        println!(
            "PASS {} launches into the existing Rex window",
            provider.name()
        );
    }
    tap(rt, &format!("split-pane/{}", fixture.anchor.block))?;
    wait(rt, |s| live(s, &fixture.anchor))
        .context("Return to the anchor before opening the shell")?;
    open(rt, true)?;
    return_on(rt, "choose-shell")?;
    ensure!(rt.state.launch.shell && !rt.state.launch.pending);
    return_on(rt, "launch-start")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target != fixture.anchor
                && ui::terminal_for(s, &frame.target)
                    .is_some_and(|block| block.window_id.as_deref() == Some(&fixture.window))
                && s.active_terminal_agent(&frame.target).is_none()
        })
    })
    .with_context(|| {
        format!(
            "The split shell did not open. {:?} {}",
            rt.state.launch.error, rt.state.notice
        )
    })?;
    command(rt, "printf 'SPLIT_SHELL_%s\\n' READY")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("SPLIT_SHELL_READY"))
    })
    .context("The split shell did not echo its marker")?;
    tap(rt, &format!("split-pane/{}", fixture.anchor.block))?;
    wait(rt, |s| live(s, &fixture.anchor))
        .context("Return to the original pane after creating all splits")?;
    rt.paste("\rRexOK");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == fixture.anchor && frame.contents().contains("RexOK")
        })
    })
    .context("The original split anchor did not echo its marker")?;
    screenshot(rt, &dir.join("right-split-agents.png"))?;
    println!(
        "PASS Claude, Codex, and a plain shell launch beside the exact Rex pane and leave its input intact"
    );
    Ok(())
}

fn prove_launch(rt: &mut Runtime<State>, dir: &Path, cwd: &str) -> Result<()> {
    use collie::hq::Provider;
    for (provider, button_key) in [
        (Provider::Claude, "choose-claude"),
        (Provider::Codex, "choose-codex"),
    ] {
        return_on(rt, "sidebar-new")?;
        ensure!(
            focused(rt, "new-session"),
            "The keyboard New menu should focus its first action"
        );
        return_on(rt, "new-agent")?;
        ensure!(rt.state.launch.open && rt.find("sidebar-new-menu").is_none());
        return_on(rt, button_key)?;
        ensure!(rt.state.launch.provider == provider && !rt.state.launch.pending);
        tap(rt, "launch-name")?;
        let title = format!("{} launch", provider.name());
        rt.paste(&title);
        step(rt);
        if provider == Provider::Claude {
            return_on(rt, "launch-choose-repo")?;
            ensure!(rt.find("repo-picker-input").is_some());
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(
                rt.state.launch.open && rt.state.launch.title.text == title,
                "Closing repo picker lost the task draft"
            );
            return_on(rt, "launch-choose-repo")?;
            rt.paste(cwd);
            rt.key(Key::Enter.into());
            step(rt);
            ensure!(
                rt.state.launch.cwd.text == cwd && rt.state.launch.new_session,
                "Repo picker did not preserve the selected directory"
            );
        }
        if provider == Provider::Claude {
            prove_long_launch_prompt(rt, &dir.join("start-agent-long-prompt-125.png"))?;
        }
        tap(rt, "launch-prompt")?;
        rt.paste("--first line: $fixture");
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.state.launch.prompt.text.ends_with('\n'),
            "Return did not add a line break to the prompt"
        );
        rt.paste("Second line ‘literal’");
        step(rt);
        screenshot(rt, &dir.join("start-agent.png"))?;
        if let Some(gate) = std::env::var_os("HQ_TEST_LAUNCH_PENDING") {
            let gate = PathBuf::from(gate);
            let provider = provider.name().to_ascii_lowercase();
            let invalid = format!("{cwd}/missing-launch-directory");
            tap(rt, "launch-cwd")?;
            let mut select_all = app_chord('a');
            select_all.mods.shift = false;
            rt.key(select_all.clone());
            rt.paste(&invalid);
            step(rt);
            ensure!(
                rt.state.launch.cwd.text == invalid,
                "The fixture must submit an invalid directory"
            );
            let prompt = rt.state.launch.prompt.text.clone();
            let submit_from = if provider == "claude" {
                return_on(rt, "launch-start")?;
                "launch-start"
            } else {
                tap(rt, "launch-prompt")?;
                rt.key(rune::KeyEvent {
                    key: Key::Enter,
                    mods: rune::Mods {
                        cmd: true,
                        ..Default::default()
                    },
                });
                step(rt);
                "launch-prompt"
            };
            wait(rt, |s| {
                s.launch.pending && gate.join(format!("{provider}.ready")).is_file()
            })?;
            for field in ["launch-prompt", "launch-name", "launch-cwd"] {
                tap(rt, field)?;
                rt.paste("LATE EDIT");
                rt.key(Key::Text("!".into()).into());
                step(rt);
            }
            ensure!(
                rt.state.launch.prompt.text == prompt
                    && rt.state.launch.title.text == title
                    && rt.state.launch.cwd.text == invalid,
                "Pending {provider} draft changed (prompt: {}, name: {}, cwd: {})",
                rt.state.launch.prompt.text == prompt,
                rt.state.launch.title.text == title,
                rt.state.launch.cwd.text == invalid
            );
            tap(rt, "launch-choose-repo")?;
            ensure!(
                rt.find("repo-picker-input").is_none(),
                "A launch opened the repo picker while pending"
            );
            screenshot(rt, &dir.join(format!("launch-{provider}-pending.png")))?;
            std::fs::write(gate.join(format!("{provider}.release")), "")?;
            wait(rt, |s| !s.launch.pending && s.launch.error.is_some())?;
            ensure!(
                rt.state.launch.open
                    && rt.state.launch.prompt.text == prompt
                    && rt.state.launch.title.text == title
                    && rt.state.launch.cwd.text == invalid,
                "A rejected {provider} launch lost its submitted draft"
            );
            ensure!(
                focused(rt, submit_from),
                "A rejected {provider} launch should return focus to {submit_from}"
            );
            visible_controls(rt, &["launch-error"])?;
            screenshot(rt, &dir.join(format!("launch-{provider}-retry.png")))?;
            tap(rt, "launch-cwd")?;
            rt.key(select_all);
            rt.paste(cwd);
            step(rt);
            ensure!(rt.state.launch.cwd.text == cwd);
            tap(rt, "launch-prompt")?;
        }
        if provider == Provider::Claude {
            rt.key(rune::KeyEvent {
                key: Key::Enter,
                mods: rune::Mods {
                    cmd: true,
                    ..Default::default()
                },
            });
            step(rt);
        } else {
            tap(rt, "launch-start")?;
        }
        let opened = wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.contents().contains("HQ_LAUNCH_FIXTURE")
                    && s.attention.agents.iter().any(|agent| {
                        agent.provider == provider
                            && agent.title == title
                            && agent.target == frame.target
                    })
            })
        });
        if let Err(error) = opened {
            screenshot(rt, &dir.join("launch-failed.png"))?;
            return Err(error).with_context(|| {
                format!(
                    "Starting {} from Collie (launch error: {:?}, HQ error: {:?}, terminal: {:?})",
                    provider.name(),
                    rt.state.launch.error,
                    rt.state.hq_error,
                    rt.state
                        .snapshot
                        .frame
                        .as_ref()
                        .map(|frame| frame.contents()),
                )
            });
        }
        ensure!(
            rt.state.launch.prompt.text.is_empty(),
            "Successful launch left the first message in the editor"
        );
        println!(
            "PASS: start and track {} from Collie after composing a multiline first message",
            provider.name()
        );
    }
    wait(rt, |s| s.attention.questions.len() == 2)?;
    let mut tasks: Vec<_> = rt
        .state
        .attention
        .agents
        .iter()
        .filter(|agent| matches!(agent.title.as_str(), "Claude launch" | "Codex launch"))
        .map(|agent| {
            let id = agent.target.block.clone();
            let row = rt
                .find(&format!("block/{id}"))
                .context("Missing task row")?;
            Ok((id, row))
        })
        .collect::<Result<Vec<_>>>()?;
    tasks.sort_by(|a, b| a.1.1.total_cmp(&b.1.1));
    ensure!(
        tasks.len() == 2,
        "Expected one Claude task and one Codex task"
    );
    let first = format!("block/{}", tasks[0].0);
    let second = format!("block/{}", tasks[1].0);
    rt.update(|_, tx| tx.focus(second.clone(), true));
    step(rt);
    let mut move_up: rune::KeyEvent = Key::Up.into();
    move_up.mods.alt = true;
    rt.key(move_up);
    step(rt);
    let position = |rt: &Runtime<State>, key: &str| rt.find(key).map_or(0.0, |(_, y)| y);
    ensure!(
        position(rt, &second) < position(rt, &first),
        "Alt-Up did not move the agent before its peer"
    );
    tap_sidebar_option(rt, "group-agents")?;
    ensure!(
        position(rt, &second) < position(rt, &first),
        "Grouping by space lost the manual task order"
    );
    tap_sidebar_option(rt, "group-agents")?;
    println!(
        "PASS: reorder Claude and Codex tasks from the keyboard and preserve the order across groupings"
    );
    rt.key(app_chord('y'));
    step(rt);
    ensure!(
        rt.state.today.open,
        "Today shortcut did not open its workspace"
    );
    let mut agent_chord = app_chord('1');
    agent_chord.mods.alt = true;
    rt.key(agent_chord);
    wait(rt, |s| {
        !s.today.open
            && s.snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == tasks[1].0)
    })
    .context("Agent shortcut from Today did not follow the numbered sidebar order")?;
    println!("PASS: direct agent shortcut from Today follows the visible task order");

    let agent_move = |key| {
        let mut event = app_chord(key);
        event.mods.alt = true;
        event
    };
    for (key, expected) in [('u', &tasks[0].0), ('u', &tasks[1].0), ('b', &tasks[0].0)] {
        rt.key(agent_move(key));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target.block == expected)
        })
        .context("Agent traversal did not follow the visible order and wrap")?;
    }
    rt.key(agent_move('o'));
    step(rt);
    ensure!(
        rt.find("navigation-feedback").is_some()
            && rt
                .state
                .snapshot
                .selected
                .as_ref()
                .is_some_and(|target| target.block == tasks[0].0),
        "An empty Ready action left the active task"
    );
    rt.update(|_, tx| tx.focus(&first, true));
    rt.frame(0.0);
    rt.key(Key::Text("1".into()).into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == tasks[1].0)
    })
    .context("Plain digits did not select the numbered agent from the sidebar")?;
    println!("PASS: cycle through visible Claude and Codex tasks and jump between agent requests");

    let origin = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.target.block == tasks[0].0)
        .context("Missing agent for scoped shortcuts")?
        .target
        .clone();
    let selected = rt.state.snapshot.selected.clone();
    let scoped_key = |rt: &mut Runtime<State>, letter: &str| {
        rt.update(|_, tx| tx.focus(&first, true));
        rt.frame(0.0);
        rt.key(Key::Text(letter.into()).into());
        step(rt);
    };
    scoped_key(rt, "c");
    ensure!(
        rt.state.launch.open
            && rt.state.launch.session.as_deref() == Some(&origin.session)
            && same_folder(&rt.state.launch.cwd.text, cwd)
            && rt.state.snapshot.selected == selected,
        "Launching from a focused sidebar row did not use that task's space and directory: {:?} in {:?}",
        rt.state.launch.cwd.text,
        rt.state.launch.session
    );
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt, "launch-cwd"),
        "Up from the name should return to the folder"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(focused(rt, "launch-name"));
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "launch-prompt"),
        "Down from the name should reach the first message"
    );
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(!focused(rt, "launch-prompt") && rt.state.launch.prompt.text.is_empty());
    tap(rt, "launch-cancel")?;
    ensure!(
        focused(rt, &first),
        "Canceling a new task did not restore the originating sidebar row"
    );
    scoped_key(rt, "c");
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !rt.state.launch.open && focused(rt, &first),
        "Escape lost the launch origin"
    );
    scoped_key(rt, "x");
    ensure!(
        rt.state
            .confirm_close
            .as_ref()
            .is_some_and(|close| close.target == origin),
        "Close asked about a different task from the focused row"
    );
    tap(rt, "cancel-close")?;
    ensure!(
        ui::terminal_for(&rt.state, &origin).is_some(),
        "Cancelling a scoped close ended the task"
    );

    for provider in [Provider::Claude, Provider::Codex] {
        let target = rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| agent.provider == provider)
            .context("Launched agent missing")?
            .target
            .clone();
        let id = rt
            .state
            .attention
            .questions
            .iter()
            .find(|question| question.target == target)
            .context("Question from launched agent missing")?
            .id
            .clone();
        open_question_card(rt, &id)?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target)
        })?;
    }
    screenshot(rt, &dir.join("provider-questions.png"))?;
    println!("PASS: route each launched provider's question to its own terminal");
    let selected = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Missing tracked terminal")?;
    rt.key(app_chord('y'));
    step(rt);
    ensure!(
        rt.state.today.open,
        "Open Today before creating a shell from its embedded terminal"
    );
    tap(rt, "new-terminal")?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target != &selected && target.session == selected.session)
            && s.snapshot.frame.is_some()
    })
    .context("Open another shell in the agent's space")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("terminal")),
        "The newly created shell in Today did not receive keyboard focus"
    );
    rt.paste("pwd");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.contents().lines().any(|line| {
                let line = line.trim();
                line.starts_with('/') && same_folder(line, cwd)
            })
        })
    })
    .context("The new shell should inherit the selected agent's working directory")?;
    println!(
        "PASS: a new shell accepts input immediately in the selected agent's remote working directory"
    );

    Ok(())
}

fn focus_activity_from_bottom(
    rt: &mut Runtime<State>,
    key: &str,
    terminal: &collie::backend::Target,
    max_steps: usize,
) -> Result<()> {
    select_inspector_panel(rt, "inspector-activity")?;
    let mut visited = Vec::new();
    // Up from the header starts at the footer. Walk those links and any later
    // Activity rows before expecting the offscreen target to have focus.
    for _ in 0..max_steps {
        rt.key(Key::Up.into());
        for _ in 0..12 {
            step(rt);
        }
        ensure!(rt.state.snapshot.selected.as_ref() == Some(terminal));
        if let Some(node) = rt.elements().into_iter().find(|node| node.focused) {
            if node.key.as_deref() == Some(key) {
                return visible_controls(rt, &[key]);
            }
            visited.extend(node.key);
        }
    }
    anyhow::bail!("Activity did not focus {key}. Visited {visited:?}");
}

fn prove_notification_history(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    wait(rt, |s| {
        s.attention.notifications.len() == 200 && s.snapshot.selected.is_some()
    })?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, "show-notifications")?;
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(rt.state.show_notifications && rt.state.show_dismissed);
    visible_controls(rt, &["notification-row/notice-199"])?;
    let mut samples: Vec<_> = (0..24)
        .map(|_| {
            let start = Instant::now();
            rt.update(|_, tx| tx.instant());
            rt.frame(0.0);
            start.elapsed().as_micros()
        })
        .collect();
    samples.sort_unstable();
    println!(
        "Notification center with 200 cards: median {} us, p95 {} us",
        samples[12], samples[22]
    );
    for (key, id) in [
        (Key::End, "notice-000"),
        (Key::Home, "notice-199"),
        (Key::Down, "notice-198"),
    ] {
        rt.key(key.into());
        for _ in 0..6 {
            step(rt);
        }
        let row = format!("notification-row/{id}");
        visible_controls(rt, &[&row])?;
        ensure!(
            rt.elements()
                .iter()
                .any(|element| element.focused && element.key.as_deref() == Some(&row)),
            "Keyboard focus should land on exact notice {id}"
        );
    }
    screenshot(rt, &dir.join("notification-history-at-scale.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(!rt.state.show_notifications && rt.state.snapshot.selected == selected);
    let input = rt.state.terminal_interaction_revision;
    return_on(rt, "show-notifications")?;
    ensure!(
        rt.state.show_notifications,
        "Return on the bell should open notifications"
    );
    return_on(rt, "notification-filter")?;
    ensure!(
        !rt.state.show_dismissed,
        "Return should hide dismissed notices"
    );
    return_on(rt, "notification-needs-you")?;
    ensure!(rt.state.notification_needs_you && focused(rt, "notification-needs-you"));
    let mut back: rune::KeyEvent = Key::Tab.into();
    back.mods.shift = true;
    rt.key(back);
    step(rt);
    ensure!(focused(rt, "notification-all"));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(!rt.state.notification_needs_you && focused(rt, "notification-row/notice-199"));
    return_on(rt, "close-notifications")?;
    ensure!(!rt.state.show_notifications && focused(rt, "show-notifications"));
    ensure!(
        rt.state.snapshot.selected == selected && rt.state.terminal_interaction_revision == input
    );
    rt.key(Key::Enter.into());
    step(rt);
    return_on(rt, "notification-dismiss-all")?;
    wait(rt, |s| {
        s.show_notifications
            && s.attention
                .notifications
                .iter()
                .all(|notice| notice.dismissed.is_some())
    })?;
    ensure!(focused(rt, "notification-filter"));
    return_on(rt, "close-notifications")?;
    println!("PASS Return opens, filters and closes notifications without typing in the terminal");
    Ok(())
}

fn prove_attention_scale(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        count: usize,
        first_question: String,
        first_wait: String,
        last_wait: String,
        keep: collie::backend::Target,
        last: collie::backend::Target,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let first = format!("question-card/{}", fixture.first_question);
    let first_wait = format!("wait-card/{}", fixture.first_wait);
    let last = format!("wait-card/{}", fixture.last_wait);
    wait(rt, |s| {
        s.attention.questions.len() == fixture.count
            && s.attention.waits.len() >= fixture.count
            && ui::terminal_for(s, &fixture.keep).is_some()
    })?;
    rt.update(|s, tx| s.open_terminal(&fixture.keep, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == fixture.keep)
    })?;
    if std::env::var_os("COLLIE_TEST_COMMAND_TIMINGS").is_some() {
        for inspector in [true, false] {
            ensure!(rt.state.command.inspector() == inspector);
            let commits = rt.stats.commits;
            let mut times = Vec::with_capacity(40);
            for _ in 0..40 {
                let start = Instant::now();
                rt.update(|_, _| {});
                rt.frame(0.0);
                times.push(start.elapsed().as_micros());
            }
            ensure!(rt.stats.commits >= commits + 40);
            times.sort_unstable();
            println!(
                "Command with {} visible tasks, inspector={inspector}: median {} us, p95 {} us",
                fixture.count, times[20], times[37]
            );
            rt.key(app_chord('i'));
            step(rt);
        }
    }
    let mounted = |rt: &Runtime<State>, prefix: &str| {
        rt.elements()
            .iter()
            .filter(|el| el.key.as_deref().is_some_and(|key| key.starts_with(prefix)))
            .count()
    };
    let questions = mounted(rt, "question-card/");
    ensure!(
        (1..fixture.count / 2).contains(&questions) && rt.find(&last).is_none(),
        "Activity mounted {questions} of {} questions before scrolling, with {} waiting cards",
        fixture.count,
        mounted(rt, "wait-card/")
    );
    visible_controls(rt, &[&first])?;
    screenshot(rt, &dir.join("activity-first-question-page.png"))?;
    focus_activity_from_bottom(rt, &last, &fixture.keep, 10)?;
    let waits = mounted(rt, "wait-card/");
    ensure!(
        (1..fixture.count / 2).contains(&waits),
        "Activity mounted {waits} waiting cards at the end"
    );
    screenshot(rt, &dir.join("activity-last-wait-page.png"))?;
    tap(rt, "attention-current")?;
    visible_controls(rt, &[&first, &first_wait])?;
    ensure!(mounted(rt, "question-card/") == 1 && mounted(rt, "wait-card/") == 1);
    tap(rt, "attention-all")?;
    visible_controls(rt, &[&first])?;
    focus_activity_from_bottom(rt, &last, &fixture.keep, 10)?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == fixture.last)
    })?;
    for (by_space, name) in [(false, "status"), (true, "space")] {
        if by_space {
            tap_sidebar_option(rt, "group-agents")?;
        }
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref().is_some_and(|key| {
                    key.strip_prefix("agent-group/")
                        .is_some_and(|id| id.starts_with("session:") == by_space)
                })),
            "The grouped sidebar should show {name} headings"
        );
        let handle = rt
            .find("resize-sidebar")
            .context("Command sidebar divider")?;
        drag_terminal(rt, handle, (handle.0 - 180.0, handle.1));
        visible_controls(rt, &["expand-sidebar", "command-agents-pane"])?;
        ensure!(rt.state.snapshot.selected.as_ref() == Some(&fixture.last));
        screenshot(rt, &dir.join(format!("activity-large-compact-{name}.png")))?;
        tap(rt, "expand-sidebar")?;
        ensure!(rt.find("expand-sidebar").is_none());
        ensure!(rt.state.snapshot.selected.as_ref() == Some(&fixture.last));
    }
    println!(
        "PASS Activity mounted {questions}/{} questions and {waits}/{} waits, scoped to the live task and opened the exact last wait",
        fixture.count,
        fixture.count + 2
    );
    println!(
        "PASS large full and compact Command sidebars group by space or status without moving the active terminal"
    );
    Ok(())
}

fn prove_activity_priority(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        keep: collie::backend::Target,
        question: String,
        ready: String,
        update: String,
        first_parked: String,
        timer_gate: PathBuf,
        last_waits_gate: PathBuf,
        #[serde(default)]
        reopen: bool,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        ui::terminal_for(s, &fixture.keep).is_some()
            && s.attention
                .questions
                .iter()
                .any(|item| item.id == fixture.question)
            && s.attention
                .waits
                .iter()
                .any(|item| item.id == fixture.ready && item.ready)
            && s.attention.waits.len() >= 12
            && s.attention
                .agents
                .iter()
                .any(|item| item.id == fixture.update && item.standing.is_some())
    })?;
    rt.update(|s, tx| s.open_terminal(&fixture.keep, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == fixture.keep)
    })?;
    laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    let question = format!("question-card/{}", fixture.question);
    let ready = format!("wait-card/{}", fixture.ready);
    let update = format!("standing-agent/{}", fixture.update);
    let parked_disclosure = "attention-parked-toggle".to_owned();
    let parked = format!("wait-card/{}", fixture.first_parked);
    if fixture.reopen {
        wait(rt, |s| {
            s.attention
                .waits
                .iter()
                .any(|wait| wait.id == fixture.first_parked && !wait.ready)
        })?;
        ensure!(
            rt.find("attention-parked-waits").is_none(),
            "Parked waits should remain collapsed when Collie restarts"
        );
        select_inspector_panel(rt, "inspector-activity")?;
        let (x, y) = rt
            .find("inspector-activity-scroll")
            .context("Activity scroll area")?;
        rt.wheel(x, y, -4096.0);
        for _ in 0..20 {
            step(rt);
        }
        visible_controls(rt, &[&parked_disclosure])?;
        visible_controls(rt, &["attention-next-parked-deadline"])
            .context("The next timed wait should be visible next to its collapsed group")?;
        screenshot(rt, &dir.join("command-parked-waits-restored.png"))?;
        tap(rt, &parked_disclosure)?;
        rt.key(Key::Down.into());
        for _ in 0..7 {
            step(rt);
        }
        visible_controls(rt, &[&parked])?;
        println!("PASS Activity remembers the collapsed parked waits across restart");
        return Ok(());
    }
    let hints = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("attention-key-hints/group"))
            .and_then(|node| node.help)
            .map(|text| text.to_string())
    };
    screenshot(rt, &dir.join("command-activity-before-scrolling-125.png"))?;
    visible_controls(rt, &[&question, &ready, &update]).context(
        "An open request, finished wait, and another agent's standing should fit before scrolling",
    )?;
    let top = |key: &str| {
        rt.presented(key)
            .map(|(rect, _)| rect[1])
            .context("Activity row")
    };
    ensure!(top(&question)? < top(&ready)? && top(&ready)? < top(&update)?);
    rt.update(|_, tx| tx.focus("toggle-inspector", true));
    step(rt);
    ensure!(
        hints(rt).is_none(),
        "Hide inspector should not show Activity row shortcuts"
    );
    rt.update(|_, tx| tx.focus("inspector-activity", true));
    step(rt);
    for (key, row) in [
        (Key::Down, &question),
        (Key::Down, &ready),
        (Key::Down, &update),
        (Key::Down, &parked_disclosure),
        (Key::Up, &update),
        (Key::Down, &parked_disclosure),
    ] {
        rt.key(key.into());
        for _ in 0..7 {
            step(rt);
        }
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.focused && item.key.as_ref() == Some(row))
                && rt.state.snapshot.selected.as_ref() == Some(&fixture.keep),
            "Activity should focus {row} in reading order while leaving the Command terminal selected"
        );
        let hint = hints(rt).context("Keyboard hints for the focused Activity item")?;
        if row == &parked_disclosure {
            ensure!(hint.contains("↵ Collapse") && !hint.contains("↵ Show"));
        } else {
            ensure!(hint.contains("↵ Show") && hint.contains("x Dismiss") == (row == &question));
        }
    }
    rt.key(Key::Enter.into());
    for _ in 0..7 {
        step(rt);
    }
    ensure!(
        rt.find("attention-parked-waits").is_none()
            && rt.find("attention-next-parked-deadline").is_some()
            && hints(rt).is_some_and(|hint| hint.contains("↵ Expand"))
            && rt
                .elements()
                .iter()
                .any(|node| { node.focused && node.key.as_ref() == Some(&parked_disclosure) })
            && rt
                .state
                .attention
                .waits
                .iter()
                .any(|wait| wait.id == fixture.first_parked && !wait.ready)
            && rt.state.snapshot.selected.as_ref() == Some(&fixture.keep),
        "Collapsing parked waits should hide their rows without changing the live task or wait"
    );
    screenshot(rt, &dir.join("command-parked-waits-collapsed-125.png"))?;
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "activity-task-prs") && rt.find("attention-parked-waits").is_none(),
        "Down should skip collapsed waits and reach the task's first footer link"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(focused(rt, &parked_disclosure));
    rt.key(Key::Enter.into());
    step(rt);
    rt.key(Key::Down.into());
    for _ in 0..7 {
        step(rt);
    }
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_ref() == Some(&parked)),
        "Reopening parked waits should restore the first row to keyboard navigation"
    );
    std::fs::write(&fixture.timer_gate, b"")?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|item| item.id == fixture.first_parked && item.ready)
    })?;
    for _ in 0..7 {
        step(rt);
    }
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.focused && item.key == Some(parked.clone()))
            && rt.state.snapshot.selected.as_ref() == Some(&fixture.keep),
        "When a focused parked wait becomes ready it should keep the same keyboard focus"
    );
    visible_controls(rt, &[&parked])?;
    screenshot(rt, &dir.join("command-ready-wait-keeps-focus-125.png"))?;
    rt.update(|_, tx| {
        tx.focus_when_shown(&parked_disclosure, true);
        tx.scroll_into_view_in("inspector-activity-scroll", &parked_disclosure);
    });
    for _ in 0..7 {
        step(rt);
    }
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.find("attention-parked-waits").is_none());
    std::fs::write(&fixture.last_waits_gate, b"")?;
    wait(rt, |s| s.attention.waits.iter().all(|wait| wait.ready))?;
    for _ in 0..7 {
        step(rt);
    }
    ensure!(
        rt.find(&parked_disclosure).is_none()
            && rt.find("attention-next-parked-deadline").is_none()
            && rt
                .elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some("attention-all") })
            && rt.state.snapshot.selected.as_ref() == Some(&fixture.keep),
        "When the last hidden wait becomes ready, focus should stay in Activity"
    );
    // A ready task still says what it waited for, rather than only "Ready to return".
    let ready_notes: Vec<String> = rt
        .state
        .attention
        .waits
        .iter()
        .filter(|wait| wait.ready && !wait.default_note && !wait.note.trim().is_empty())
        .map(|wait| format!("Ready · {}", wait.note.trim()))
        .collect();
    ensure!(
        !ready_notes.is_empty()
            && ready_notes.iter().any(|reason| {
                rt.elements()
                    .iter()
                    .any(|node| node.text.as_deref() == Some(reason.as_str()))
            })
            && !rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("Ready to return")),
        "A task whose wait came due should keep the wait's note, expected one of {ready_notes:?}"
    );
    println!(
        "PASS Activity prioritizes ready work, can hide parked waits, and preserves keyboard focus as they become ready"
    );
    Ok(())
}

fn prove_catch_up_scale(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        count: usize,
        last: String,
        keep: collie::backend::Target,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let last = format!("standing-agent/{}", fixture.last);
    wait(rt, |s| {
        ui::terminal_for(s, &fixture.keep).is_some()
            && s.attention
                .agents
                .iter()
                .filter(|agent| agent.standing.is_some())
                .count()
                == fixture.count
    })?;
    rt.update(|s, tx| s.open_terminal(&fixture.keep, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == fixture.keep)
    })?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|element| {
            element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("standing-agent/"))
        })
        .count();
    ensure!(
        (1..fixture.count / 2).contains(&mounted) && rt.find(&last).is_none(),
        "Catch up mounted {mounted} of {} task updates before scrolling",
        fixture.count
    );
    screenshot(rt, &dir.join("catch-up-first-page.png"))?;
    let scope = ["attention-heading", "attention-all", "attention-current"];
    visible_controls(rt, &scope)?;
    let scope_position = rt.find("attention-current").context("Task scope control")?;
    let parked = rt
        .state
        .attention
        .waits
        .iter()
        .filter(|wait| !wait.ready && !wait.id.is_empty())
        .count();
    focus_activity_from_bottom(rt, &last, &fixture.keep, parked + 8)
        .context("The last task update should receive keyboard focus")?;
    visible_controls(rt, &scope)
        .context("Activity scope should stay visible after scrolling Catch up")?;
    ensure!(
        heading_tone(rt, "From agents", true) && rt.find("attention-key-hints").is_some(),
        "Keyboard focus on a Catch up row should keep the Activity heading and hints active"
    );
    ensure!(
        rt.find("attention-current") == Some(scope_position),
        "Browsing Catch up moved the fixed Activity scope"
    );
    screenshot(rt, &dir.join("catch-up-last-row.png"))?;
    rt.key(Key::Enter.into());
    let tab = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.id == fixture.last)
        .context("Missing the oldest Catch up task")?
        .target
        .clone();
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == tab)
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("standing-summary")
                && element
                    .text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("Fixture status summary "))),
        "Opening the last update did not show its standing card"
    );
    ensure!(
        heading_tone(rt, "From agents", true) && rt.find("attention-key-hints").is_some(),
        "The selected standing card should keep Activity keyboard hints"
    );
    println!(
        "PASS Catch up mounts {mounted} of {} live task updates and opens the exact offscreen row by keyboard",
        fixture.count
    );
    Ok(())
}

mod launch_phone;

fn prove_archive_resume_focus(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        agent: String,
        keep: collie::backend::Target,
        ready: PathBuf,
        release: PathBuf,
        go_to_today: bool,
        #[serde(default)]
        find_output: bool,
        #[serde(default)]
        search_archive: bool,
        #[serde(default)]
        from_finder: bool,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        ui::terminal_for(s, &fixture.keep).is_some()
            && s.snapshot.frame.is_some()
            && s.tracked_agent(&fixture.agent)
                .is_some_and(|agent| agent.archived_at.is_some())
    })?;
    if std::env::var("COLLIE_TEST_ARCHIVE_RESUME_FOCUS").as_deref() == Ok("phone") {
        return launch_phone::run(rt, dir, &fixture.agent, &fixture.ready, &fixture.release);
    }
    if fixture.go_to_today || fixture.find_output || fixture.search_archive || fixture.from_finder {
        rt.update(|s, tx| s.open_terminal(&fixture.keep, tx));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == fixture.keep)
        })?;
    } else {
        let other = rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| agent.archived_at.is_none())
            .context("Missing the other live fixture task")?
            .target
            .clone();
        tap(rt, &format!("block/{}", other.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == other)
        })?;
    }
    if fixture.find_output {
        command(rt, "RESUME_FIND_MARKER")?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("RESUME_FIND_MARKER"))
        })?;
    }
    let archived_title = || {
        rt.state
            .tracked_agent(&fixture.agent)
            .map(|agent| agent.title.clone())
            .context("Archived title")
    };
    if fixture.from_finder {
        let title = archived_title()?;
        wait(rt, |s| s.archive.find_agent(&fixture.agent).is_some())?;
        tap(rt, "show-finder")?;
        rt.paste(&title);
        step(rt);
        tap(rt, &format!("finder-archived/{}", fixture.agent))?;
        ensure!(rt.find("finder-input").is_none());
    } else if fixture.search_archive {
        let title = archived_title()?;
        select_inspector_panel(rt, "inspector-archive")?;
        tap(rt, "archive-search")?;
        rt.paste(title);
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
    } else {
        select_inspector_panel(rt, "inspector-archive")?;
        tap(rt, &format!("agent-resume/{}", fixture.agent))?;
    }
    wait(rt, |_| fixture.ready.is_file()).context("Archive Resume did not reach HQ")?;
    if fixture.from_finder {
        tap(rt, "show-finder")?;
        rt.paste("next finder search");
        step(rt);
    } else if fixture.search_archive {
        rt.key(Key::Command('a').into());
        rt.paste("next archive search");
        step(rt);
    } else if fixture.find_output {
        tap_terminal_action(rt, "terminal-search-open")?;
        rt.paste("RESUME_FIND_MARKER");
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .and_then(|frame| frame.search.as_ref())
                .is_some_and(|search| {
                    search
                        .result
                        .as_ref()
                        .is_ok_and(|view| !view.pending && view.count > 0)
                })
        })?;
    } else if fixture.go_to_today {
        rt.key(app_chord('y'));
        step(rt);
        ensure!(
            rt.state.today.open,
            "Today did not open while Resume was held"
        );
    } else {
        tap(rt, &format!("space/{}", fixture.keep.session))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == fixture.keep)
        })?;
    }
    std::fs::write(&fixture.release, b"continue")?;
    wait(rt, |s| {
        s.attention.agents.iter().any(|agent| {
            agent.id == fixture.agent
                && agent.archived_at.is_none()
                && ui::terminal_for(s, &agent.target).is_some()
        })
    })?;
    for _ in 0..20 {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&fixture.keep)
            && rt.state.today.open == fixture.go_to_today,
        "An Archive Resume that finished late took over the workspace or terminal after navigation: {:?}",
        rt.state.snapshot.selected
    );
    if fixture.from_finder {
        rt.key(Key::Text("Z".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("finder-input")
                    && node.focused
                    && node.text.as_deref() == Some("next finder searchZ")),
            "A resumed Finder result stole focus or changed the query of the new Finder visit"
        );
        screenshot(rt, &dir.join("finder-after-background-resume.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
    }
    if fixture.search_archive {
        rt.key(Key::Text("Z".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("archive-search")
                    && node.focused
                    && node.text.as_deref() == Some("next archive searchZ")),
            "The resumed terminal took the next character from the Archive search field"
        );
        screenshot(rt, &dir.join("archive-search-after-background-resume.png"))?;
        println!("PASS delayed Archive Resume keeps the new query and keyboard focus");
    }
    if fixture.find_output {
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("terminal-search-input") && node.focused
            }),
            "Resuming the archived task closed the live terminal search"
        );
        rt.key(Key::Escape.into());
        step(rt);
    }
    command(rt, "KEPT_TERMINAL_INPUT")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == fixture.keep && frame.contents().contains("KEPT_TERMINAL_INPUT")
        })
    })?;
    screenshot(rt, &dir.join("archive-resume-keeps-new-focus.png"))?;
    if fixture.from_finder {
        let agent = rt
            .state
            .tracked_agent(&fixture.agent)
            .context("Resumed Finder agent")?;
        let target = agent.target.clone();
        let title = agent.title.clone();
        tap(rt, "show-finder")?;
        rt.paste(&title);
        step(rt);
        tap(rt, &format!("finder-result/{}", target.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target)
        })?;
        println!(
            "PASS a delayed Finder resume preserves the new search and opens the live task when selected"
        );
    } else if fixture.find_output {
        println!("PASS delayed Archive Resume keeps the active terminal's search and input");
    } else {
        println!(
            "PASS delayed Archive Resume opens the conversation and keeps the active workspace and terminal"
        );
    }
    Ok(())
}

fn prove_archive(rt: &mut Runtime<State>, dir: &Path, ids: &str) -> Result<()> {
    for (index, id) in ids.split(',').enumerate() {
        let agent = |state: &State| state.tracked_agent(id).cloned();
        wait(rt, |s| {
            agent(s).is_some_and(|entry| ui::terminal_for(s, &entry.target).is_some())
        })?;
        let entry = agent(&rt.state).context("Tracked session missing")?;
        tap(rt, &format!("block/{}", entry.target.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == entry.target)
        })?;
        tap_terminal_action(rt, "close-terminal")?;
        ensure!(
            rt.elements().iter().any(|element| {
                element.focused && element.key.as_deref() == Some("cancel-close")
            }),
            "The archive confirmation should start focused on Cancel"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("confirm-close").is_none()
                && rt.state.snapshot.selected.as_ref() == Some(&entry.target),
            "Escape did not dismiss archive confirmation safely"
        );
        if index == 0 {
            let replace_owner = |rt: &mut Runtime<State>| {
                rt.update(|s, _| {
                    let owner = s
                        .attention
                        .agents
                        .iter_mut()
                        .find(|agent| agent.id == id)
                        .unwrap();
                    owner.id = "replacement-conversation".into();
                    owner.title = "A replacement conversation".into();
                });
                rt.frame(1.0 / 60.0);
            };
            let restore_owner = |rt: &mut Runtime<State>| {
                rt.update(|s, _| {
                    if let Some(replacement) = s
                        .attention
                        .agents
                        .iter_mut()
                        .find(|agent| agent.id == "replacement-conversation")
                    {
                        *replacement = entry.clone();
                    }
                });
            };
            tap(rt, "terminal")?;
            rt.key(palette_chord());
            step(rt);
            rt.paste("archive task");
            step(rt);
            ensure!(rt.find("palette-command/close-task").is_some());
            replace_owner(rt);
            ensure!(
                rt.find("palette-command/close-task").is_none(),
                "A palette opened for an earlier conversation should no longer offer Archive task"
            );
            rt.key(Key::Escape.into());
            step(rt);
            restore_owner(rt);
            println!("PASS an open palette fences task commands when the conversation changes");

            tap_terminal_action(rt, "close-terminal")?;
            replace_owner(rt);
            ensure!(
                rt.elements()
                    .iter()
                    .any(|node| { node.text.as_deref() == Some("The conversation changed") })
                    && rt.find("open-task-cleanup").is_none()
                    && rt.find("confirm-close").is_none(),
                "The open confirmation must stop offering actions when the task changes"
            );
            rt.update(|s, _| s.confirm_terminal_close(&entry.target));
            ensure!(
                rt.state.confirm_close.is_some() && rt.state.archive_undo.is_none(),
                "The original confirmation closed a replacement conversation"
            );
            screenshot(rt, &dir.join("archive-owner-changed.png"))?;
            rt.key(Key::Escape.into());
            restore_owner(rt);
            wait(rt, |s| {
                s.confirm_close.is_none()
                    && s.snapshot.selected.as_ref() == Some(&entry.target)
                    && ui::terminal_for(s, &entry.target).is_some()
            })?;
            println!("PASS an open Archive confirmation cannot close a replacement conversation");
        }
        tap_terminal_action(rt, "close-terminal")?;
        tap(rt, "confirm-close")?;
        wait(rt, |s| {
            agent(s).is_some_and(|entry| entry.archived_at.is_some())
        })
        .context("Closed session did not appear in the archive")?;
        if index == 0 {
            select_inspector_panel(rt, "inspector-archive")?;
            tap(rt, "archive-codex")?;
            ensure!(
                rt.find(&format!("agent-resume/{id}")).is_none(),
                "Codex filter showed a Claude archive"
            );
            return_on(rt, "archive-claude")?;
            ensure!(
                rt.find(&format!("archived-wait/{id}")).is_some(),
                "The archive lost the parked wait"
            );
            let tree = rt.accessibility_json();
            let search = accessibility_node(&tree, "archive-search")
                .context("The archive should expose its search field")?;
            ensure!(
                focused(rt, "archive-search")
                    && search["controls"] == serde_json::json!(["inspector-archive-scroll"])
                    && search["activeDescendant"] == format!("archive-row/{id}"),
                "Archive search should stay focused and expose the exact conversation selected by the filter"
            );
            let visibility = format!("archive-visibility/{id}");
            return_on(rt, &visibility)?;
            wait(rt, |s| agent(s).is_some_and(|agent| agent.archive_hidden))?;
            ensure!(
                rt.find(&format!("agent-resume/{id}")).is_none()
                    && rt.state.archive.waits.contains_key(id),
                "Hiding an archived conversation lost its wait or left it in the normal list"
            );
            tap(rt, "show-finder")?;
            rt.paste(format!("archived {}", entry.title));
            step(rt);
            ensure!(
                rt.find(&format!("finder-archived/{id}")).is_none(),
                "Finder listed a hidden archived conversation"
            );
            rt.key(Key::Escape.into());
            step(rt);
            tap(rt, "archive-hidden")?;
            ensure!(
                rt.find(&visibility).is_some() && rt.find(&format!("agent-resume/{id}")).is_none(),
                "The Hidden filter did not show the exact archived conversation"
            );
            screenshot(rt, &dir.join("archived-hidden.png"))?;
            return_on(rt, &visibility)?;
            wait(rt, |s| agent(s).is_some_and(|agent| !agent.archive_hidden))?;
            tap(rt, "archive-hidden")?;
            ensure!(
                rt.find(&format!("agent-resume/{id}")).is_some()
                    && rt.find(&format!("archived-wait/{id}")).is_some(),
                "Restoring visibility did not return the archived wait and Resume control"
            );
            let note = rt.state.archive.waits[id].note.clone();
            let viewport = rt.window_viewport();
            laptop_scale(rt, true);
            tap(rt, "show-finder")?;
            rt.paste(format!("archived {note}"));
            step(rt);
            let row = format!("finder-archived/{id}");
            let context = format!("finder-context/{id}");
            let snippet = format!("finder-note/{id}");
            visible_controls(rt, &[&row, &context, &snippet, "finder-result-count"])?;
            let elements = rt.elements();
            ensure!(
                elements.iter().any(|node| {
                    node.key.as_deref() == Some(&snippet)
                        && node.text.as_deref() == Some(note.as_str())
                }) && elements.iter().any(|node| {
                    node.key.as_deref() == Some(&context)
                        && node.text.as_deref().is_some_and(|text| {
                            text.contains(entry.provider_name()) && text.contains("Archived")
                        })
                }),
                "Finder search by wait should show why the archived conversation matched"
            );
            screenshot(rt, &dir.join("finder-archived-wait-125.png"))?;
            rt.key(Key::Escape.into());
            step(rt);
            laptop_scale(rt, false);
            rt.set_viewport(viewport, 1.0);
            for _ in 0..5 {
                step(rt);
            }
            if !rt.state.command.inspector() {
                tap(rt, "toggle-inspector")?;
            }
            select_inspector_panel(rt, "inspector-archive")?;
            tap(rt, "archive-search")?;
            rt.paste("NO_ARCHIVE_MATCH_4308");
            step(rt);
            ensure!(
                rt.find(&format!("agent-resume/{id}")).is_none(),
                "Archive search showed a mismatched agent"
            );
            rt.key(Key::Command('a').into());
            rt.paste(entry.provider_name());
            step(rt);
            screenshot(rt, &dir.join("archived-sessions.png"))?;
            rt.key(Key::Enter.into());
            step(rt);
        } else {
            tap(rt, "show-finder")?;
            rt.paste(format!("archived {}", entry.title));
            step(rt);
            ensure!(
                rt.find(&format!("finder-archived/{id}")).is_some(),
                "Finder hid the archived conversation"
            );
            screenshot(rt, &dir.join("finder-archive.png"))?;
            rt.key(Key::Escape.into());
            step(rt);
            tap(rt, "sidebar-archive-toggle")?;
            rt.key(Key::Down.into());
            step(rt);
            let row = format!("sidebar-archive/{id}");
            ensure!(
                rt.elements().iter().any(|element| {
                    element.focused && element.key.as_deref() == Some(row.as_str())
                }),
                "The newest archived conversation was not reachable from Command"
            );
            screenshot(rt, &dir.join("sidebar-archive.png"))?;
            rt.key(Key::Enter.into());
            step(rt);
        }
        wait(rt, |s| {
            agent(s).is_some_and(|resumed| {
                resumed.archived_at.is_none()
                    && resumed.target != entry.target
                    && s.snapshot.frame.as_ref().is_some_and(|frame| {
                        frame.target == resumed.target
                            && frame.contents().contains("HQ_RESUME_FIXTURE")
                    })
            })
        })
        .context("Resume did not open the recorded conversation in a new terminal")?;
        if index != 0 {
            ensure!(
                rt.find(&format!("sidebar-archive/{id}")).is_none(),
                "A resumed conversation remained in the Command archive"
            );
        }
        println!(
            "PASS: archive and resume {} through Collie",
            entry.provider_name()
        );
        if index == 0 {
            tap(rt, "archive-all")?;
            tap(rt, "archive-search")?;
            rt.key(Key::Command('a').into());
            rt.key(Key::Backspace.into());
            step(rt);
            let reopened = agent(&rt.state)
                .context("Missing resumed conversation")?
                .target;
            tap_terminal_action(rt, "close-terminal")?;
            tap(rt, "confirm-close")?;
            wait(rt, |s| {
                agent(s).is_some_and(|entry| entry.archived_at.is_some())
            })?;
            for _ in 0..3 {
                step(rt);
            }
            ensure!(
                rt.find("archive-undo").is_some(),
                "Confirmed archive did not offer Undo"
            );
            visible_controls(rt, &["archive-undo", "archive-undo-dismiss"])?;
            screenshot(rt, &dir.join("archive-undo.png"))?;
            rt.key(palette_chord());
            step(rt);
            rt.paste("Undo task archive");
            step(rt);
            ensure!(rt.find("palette-command/undo-task-archive").is_some());
            rt.key(Key::Enter.into());
            wait(rt, |s| {
                agent(s).is_some_and(|entry| {
                    entry.archived_at.is_none()
                        && entry.target != reopened
                        && s.snapshot.selected.as_ref() == Some(&entry.target)
                        && s.attention
                            .waits
                            .iter()
                            .any(|wait| wait.target == entry.target && wait.note == "claude wait")
                })
            })?;
            ensure!(
                rt.find("archive-undo").is_none(),
                "A used archive Undo remained available"
            );
            rt.key(palette_chord());
            step(rt);
            rt.paste("Undo task archive");
            step(rt);
            ensure!(rt.find("palette-command/undo-task-archive").is_none());
            rt.key(Key::Escape.into());
            step(rt);
            println!(
                "PASS keyboard Undo archive restores the exact conversation and parked wait once"
            );
        }
    }
    Ok(())
}

fn prove_settled_keys(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let settled: Vec<_> = rt
        .state
        .attention
        .agents
        .iter()
        .filter(|agent| {
            agent.archived_at.is_none() && agent.title.starts_with("Restore removed worktree")
        })
        .map(|agent| format!("block/{}", agent.target.block))
        .collect();
    ensure!(
        settled.len() == 2,
        "Missing Claude and Codex Settled fixtures"
    );
    let heading = "fold-settled";
    let viewport = "command-agents-scroll";
    let selected = rt.state.snapshot.selected.clone();
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.focused)
            .and_then(|element| element.key)
    };
    rt.update(|_, tx| {
        tx.focus(heading, true);
        tx.scroll_into_view_in(viewport, heading);
    });
    step(rt);
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(heading) && settled.iter().all(|key| rt.find(key).is_none()),
        "Left did not fold the Settled section or kept a hidden agent in the row list"
    );
    screenshot(rt, &dir.join("command-settled-folded.png"))?;
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(heading),
        "Unfolding Settled should keep keyboard focus on the heading"
    );
    ensure!(
        settled.iter().all(|key| rt.find(key).is_some()),
        "Right did not restore both provider fixtures"
    );
    let elements = rt.elements();
    let heading_index = elements
        .iter()
        .position(|node| node.key.as_deref() == Some(heading))
        .context("Missing Settled heading")?;
    let first = elements
        .iter()
        .skip(heading_index + 1)
        .find(|node| {
            node.parent == elements[heading_index].parent
                && node
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("block/"))
        })
        .and_then(|node| node.key.as_ref())
        .context("Right did not restore the Settled agents")?;
    rt.key(Key::Right.into());
    for _ in 0..10 {
        step(rt);
    }
    ensure!(
        focused(rt).as_ref() == Some(first) && rt.state.snapshot.selected == selected,
        "Right did not focus the first restored Settled agent, or switched the terminal"
    );
    screenshot(rt, &dir.join("command-settled-keyboard.png"))?;
    rt.key(Key::Up.into());
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(heading) && settled.iter().all(|key| rt.find(key).is_none()),
        "Enter did not fold Settled once"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        settled.iter().any(|key| rt.find(key).is_some()),
        "Enter did not reopen Settled"
    );
    println!("PASS Settled supports Enter and arrow navigation while the same terminal stays open");
    Ok(())
}

fn prove_attention_during_archive(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &str,
) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Saved {
        id: String,
        title: String,
        provider: collie::hq::Provider,
        archived_at: u64,
    }
    #[derive(serde::Deserialize)]
    struct Fixture {
        count: usize,
        question: String,
        next_question: PathBuf,
        ready: PathBuf,
        release: PathBuf,
        archived: [Saved; 2],
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        fixture.ready.is_file()
            && s.archive_loading()
            && s.attention
                .questions
                .iter()
                .any(|q| q.id == fixture.question)
    })
    .context("The first live question did not arrive while the archive page was blocked")?;
    let first = fixture.question.as_str();
    open_question_card(rt, first)?;
    wait(rt, |s| {
        s.attention.questions.iter().any(|q| {
            q.id == first
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.target == q.target)
        })
    })?;
    wait(rt, |_| fixture.next_question.is_file())?;
    let second = std::fs::read_to_string(&fixture.next_question)?;
    wait(rt, |s| {
        s.attention.questions.iter().any(|q| q.id == second)
            && s.archive.agents.is_empty()
            && s.hq_error.is_none()
    })
    .context("A new question was blocked by the archive reader")?;
    open_question_card(rt, &second)?;
    wait(rt, |s| {
        s.attention.questions.iter().any(|q| {
            q.id == second
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.target == q.target)
        })
    })?;
    println!(
        "PASS live Claude and Codex questions reach their exact Rex terminals while archive paging is blocked"
    );
    select_inspector_panel(rt, "inspector-archive")?;
    let status = |rt: &Runtime<State>, text| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(text))
    };
    ensure!(
        status(rt, "Loading archived conversations…") && !status(rt, "No archived agents"),
        "An archive still loading its first snapshot appeared empty"
    );
    let mut initial_worker = None;
    rt.update(|s, _| {
        initial_worker = s.hq_worker.take();
        s.hq_error = Some("Fixture HQ not reachable".into());
    });
    step(rt);
    ensure!(
        status(rt, "Archive unavailable") && !status(rt, "Loading archived conversations…"),
        "Archive failed to distinguish an unavailable first snapshot from a slow one"
    );
    rt.update(|s, _| {
        s.hq_worker = initial_worker.take();
        s.hq_error = None;
    });
    step(rt);
    std::fs::write(&fixture.release, b"")?;
    wait(rt, |s| {
        !s.archive_loading()
            && s.archive.agents.len() == fixture.count
            && s.archive.visible.len() == 2
    })
    .context("The paged archive did not finish loading all generations in the fixture")?;
    let [claude, codex] = &fixture.archived;
    for saved in &fixture.archived {
        let record = rt
            .state
            .tracked_agent(&saved.id)
            .context("Missing final page entry")?;
        ensure!(
            record.archived_at == Some(saved.archived_at)
                && record.title == saved.title
                && record.provider == saved.provider
                && record.visible_in_archive(),
            "The distant archive entry did not retain its exact conversation identity"
        );
    }
    tap(rt, "show-finder")?;
    rt.paste(&claude.title);
    step(rt);
    let row = format!("finder-archived/{}", claude.id);
    visible_controls(rt, &[&row])?;
    screenshot(rt, &dir.join("find-deep-archive.png"))?;
    rt.key(Key::Enter.into());
    let resumed = |s: &State, saved: &Saved| {
        s.tracked_agent(&saved.id).is_some_and(|agent| {
            agent.archived_at.is_none()
                && agent.provider == saved.provider
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    frame.target == agent.target && frame.contents().contains("HQ_RESUME_FIXTURE")
                })
        })
    };
    wait(rt, |s| {
        resumed(s, claude) && !s.archive_loading() && s.archive.agents.len() + 1 == fixture.count
    })
    .context("Finder did not resume the precise deep Claude entry and refresh the archive")?;
    select_inspector_panel(rt, "inspector-archive")?;
    tap(rt, "archive-hidden")?;
    let first_hidden_claude = rt
        .state
        .archive
        .agents
        .iter()
        .find(|agent| agent.archive_hidden && agent.provider == collie::hq::Provider::Claude)
        .context("Hidden Claude row")?
        .id
        .clone();
    let first_hidden_key = format!("archive-row/{first_hidden_claude}");
    rt.update(|_, tx| tx.scroll_to_instant("inspector-archive-scroll", 0.0, 21_000.0));
    step(rt);
    ensure!(
        rt.find(&first_hidden_key).is_none(),
        "Search repro did not scroll the first hidden Claude result offscreen"
    );
    tap(rt, "archive-search")?;
    rt.paste("cLaUdE");
    step(rt);
    visible_controls(rt, &[&first_hidden_key])
        .context("New Archive query left its first keyboard choice out of the viewport")?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.archive
            .find_agent(&first_hidden_claude)
            .is_some_and(|agent| !agent.archive_hidden)
    })
    .context("Return did not restore the first visible result from Hidden")?;
    let mut hidden_moves = Vec::new();
    for key in [Key::Down, Key::Up].into_iter().cycle().take(20) {
        let start = Instant::now();
        rt.key(key.into());
        step(rt);
        hidden_moves.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    hidden_moves.sort_by(f64::total_cmp);
    let p95 = hidden_moves[(hidden_moves.len() * 95).div_ceil(100) - 1];
    println!(
        "Hidden Archive row navigation p95 at {} records: {p95:.2} ms",
        fixture.count
    );
    rt.key(Key::Command('a').into());
    let mut hidden_keys = Vec::new();
    for letter in "cLaUdE backlog 01234".chars() {
        let start = Instant::now();
        rt.key(Key::Text(letter.to_string()).into());
        step(rt);
        hidden_keys.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    hidden_keys.sort_by(f64::total_cmp);
    let p95 = hidden_keys[(hidden_keys.len() * 95).div_ceil(100) - 1];
    println!(
        "Hidden Archive search key-to-view p95 at {} records: {p95:.2} ms",
        fixture.count
    );
    ensure!(
        rt.elements()
            .iter()
            .filter(|node| node
                .key
                .as_deref()
                .is_some_and(|key| { key.starts_with("archive-row/") }))
            .count()
            == 1
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("Archive backlog fixture 01234"))
            && resumed(&rt.state, claude),
        "Hidden Archive search lost its case-folded provider match or changed the running terminal"
    );
    screenshot(rt, &dir.join("archive-hidden-query.png"))?;
    tap(rt, "archive-hidden")?;
    tap(rt, "archive-search")?;
    rt.key(Key::Command('a').into());
    rt.paste(&codex.title);
    step(rt);
    let row = format!("archive-row/{}", codex.id);
    visible_controls(rt, &[&row])?;
    let positions = |rt: &Runtime<State>| [rt.find("archive-search"), rt.find(&row)];
    rt.frame(0.35);
    let before_recovery = positions(rt);
    let mut hq_worker = None;
    rt.update(|s, _| {
        hq_worker = s.hq_worker.take();
        s.hq_error = Some("Fixture HQ forward paused".into());
        s.archive_error = Some("Fixture archive page timed out".into());
    });
    step(rt);
    rt.frame(0.35);
    ensure!(
        positions(rt) == before_recovery && rt.state.snapshot.selected.is_some(),
        "HQ recovery moved the cached archive result under the reader's cursor"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("archive-search")),
        "HQ recovery moved keyboard focus out of archive search"
    );
    let actions = [
        format!("agent-resume/{}", codex.id),
        format!("agent-rename/{}", codex.id),
    ];
    ensure!(
        actions
            .iter()
            .all(|action| rt.elements().iter().any(|node| {
                node.key.as_deref() == Some(action.as_str()) && node.opacity < 0.9
            })),
        "Archive showed active Resume or Rename controls while HQ was unavailable"
    );
    let selected = rt.state.snapshot.selected.clone();
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.pending_resume.is_none()
            && rt.state.snapshot.selected == selected
            && rt.elements().iter().any(|node| {
                node.text.as_deref() == Some("Archive actions are available when HQ reconnects.")
            }),
        "Pressing Return on cached archive results should explain how to resume"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        command_exit_focus(rt, rt.state.command.sidebar_visible())
            && positions(rt) == before_recovery,
        "Escape did not leave Archive search with its cached result in place"
    );
    screenshot(rt, &dir.join("archive-cached-during-hq-recovery.png"))?;
    open_diagnostics(rt)?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.text.as_deref() == Some("Fixture archive page timed out") }),
        "Connection details omitted the specific archive refresh error"
    );
    tap(rt, "connection-close")?;
    rt.update(|s, tx| {
        s.hq_worker = hq_worker.take();
        s.hq_error = None;
        s.archive_error = None;
        tx.focus("archive-search", true);
    });
    step(rt);
    screenshot(rt, &dir.join("inspect-deep-archive.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        resumed(s, codex) && !s.archive_loading() && s.archive.agents.len() + 2 == fixture.count
    })
    .context("Archive did not resume the precise deep Codex entry and refresh the archive")?;
    println!(
        "PASS Finder and Archive resume both conversations from the final page and refresh their exact placements"
    );
    Ok(())
}

fn command_exit_focus(rt: &Runtime<State>, sidebar: bool) -> bool {
    rt.elements().iter().any(|node| {
        node.focused
            && node.key.as_deref().is_some_and(|key| {
                if sidebar {
                    key.starts_with("block/")
                        || key.starts_with("space/")
                        || key == "collapse-spaces"
                } else {
                    key == "terminal"
                }
            })
    })
}

fn prove_visible_archive_finder(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Other {
        id: String,
        title: String,
    }
    #[derive(serde::Deserialize)]
    struct Fixture {
        id: String,
        title: String,
        count: usize,
        other: Other,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.snapshot.selected.is_some()
            && !s.archive_loading()
            && s.archive.visible.len() == fixture.count
    })?;
    let original = rt.state.snapshot.selected.clone();
    let mut open = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        tap(rt, "show-finder")?;
        open.push(start.elapsed());
        rt.key(Key::Escape.into());
        step(rt);
    }
    tap(rt, "show-finder")?;
    let before = rt
        .presented("finder-input")
        .context("Missing Finder field")?
        .0;
    let expanded = rt
        .presented("terminal-finder")
        .context("Missing Finder dialog")?
        .0;
    let mut edits = Vec::new();
    for letter in fixture.title.chars() {
        let start = Instant::now();
        rt.key(Key::Text(letter.to_string()).into());
        step(rt);
        edits.push(start.elapsed());
    }
    let last_key = Instant::now();
    wait_for_finder(rt)?;
    let settle = last_key.elapsed();
    let key = format!("finder-archived/{}", fixture.id);
    visible_controls(rt, &[&key])?;
    let after = rt
        .presented("finder-input")
        .context("Finder field disappeared")?
        .0;
    let narrowed = rt
        .presented("terminal-finder")
        .context("Missing Finder result dialog")?
        .0;
    ensure!(
        before
            .iter()
            .zip(after)
            .all(|(before, after)| (*before - after).abs() < 0.5),
        "Searching should keep the Finder field in place"
    );
    ensure!(
        narrowed[3] + 160.0 < expanded[3],
        "A single Finder result left a full height empty panel ({:.0} of {:.0} points)",
        narrowed[3],
        expanded[3],
    );
    ensure!(
        rt.state.snapshot.selected == original
            && rt
                .elements()
                .iter()
                .any(|node| { node.key.as_deref() == Some(&key) && node.item_selected }),
        "Searching the complete archive should highlight the exact deep conversation and keep the terminal"
    );
    let percentile = |durations: &mut [Duration], percent: usize| {
        durations.sort_unstable();
        durations[(durations.len() * percent).div_ceil(100) - 1].as_secs_f64() * 1000.0
    };
    println!(
        "Finder with {} visible archives, CPU layout p50/p95: open {:.2}/{:.2} ms, edit {:.2}/{:.2} ms. Final results settled in {:.2} ms",
        fixture.count,
        percentile(&mut open, 50),
        percentile(&mut open, 95),
        percentile(&mut edits, 50),
        percentile(&mut edits, 95),
        settle.as_secs_f64() * 1000.0
    );
    if std::env::var_os("COLLIE_TEST_FINDER_RANK_TIMINGS").is_some() {
        for query in ["archive backlog", &fixture.title.to_lowercase()] {
            let words: Vec<_> = query.split_whitespace().collect();
            let mut samples = Vec::with_capacity(12);
            let mut hits = 0;
            for _ in 0..12 {
                let start = Instant::now();
                hits =
                    crate::command_ui::finder::rank_archive(
                        &rt.state.archive, query, &words, &crate::servers::search_names(&rt.state),
                    ).len();
                samples.push(start.elapsed());
            }
            println!(
                "Finder ranking {hits} results for {query:?}: median {:.2} ms, p95 {:.2} ms",
                percentile(&mut samples, 50),
                percentile(&mut samples, 95)
            );
        }
    }
    screenshot(rt, &dir.join("find-from-full-archive.png"))?;
    rt.key(Key::Command('a').into());
    rt.paste(&fixture.other.title);
    rt.key(Key::Enter.into());
    rt.key(Key::Command('a').into());
    rt.paste(&fixture.title);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.tracked_agent(&fixture.id).is_some_and(|agent| {
            agent.archived_at.is_none() && s.snapshot.selected.as_ref() == Some(&agent.target)
        })
    })?;
    ensure!(
        rt.state
            .tracked_agent(&fixture.other.id)
            .is_some_and(|agent| agent.archived_at.is_some()),
        "Return on the superseded search resumed its old conversation"
    );
    println!(
        "PASS Finder filters the complete archive, retains the live terminal while searching, and resumes the exact result"
    );
    Ok(())
}

fn wait_for_finder(rt: &mut Runtime<State>) -> Result<()> {
    let pending = |rt: &Runtime<State>| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("finder-result-count")
                && node.text.as_deref() == Some("Searching archive…")
        })
    };
    let until = Instant::now() + Duration::from_secs(5);
    while pending(rt) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(8));
        step(rt);
    }
    ensure!(!pending(rt), "Finder never finished searching the archive");
    Ok(())
}

fn prove_archive_scale(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let [last, count, session, block]: [&str; 4] = fixture
        .split(',')
        .collect::<Vec<_>>()
        .try_into()
        .ok()
        .context("Missing Archive proof count or stable terminal")?;
    let count: usize = count.parse().context("Invalid Archive proof count")?;
    let live = collie::backend::Target {
        session: session.to_owned(),
        block: block.to_owned(),
    };
    wait(rt, |s| crate::ui::terminal_for(s, &live).is_some())?;
    rt.update(|s, tx| s.open_terminal(&live, tx));
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&live)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == live)
            && s.archive.agents.len() >= count
    })?;
    ensure!(rt.find("sidebar-archive-section").is_some() && rt.find("command-agent-rows").is_some(),
        "Archived and live agent sections must keep separate identities");
    prove_finder_scale(rt, dir, last, count)?;
    prove_settled_keys(rt, dir)?;
    let focus = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.focused)
            .and_then(|entry| entry.key)
    };
    let count_sidebar_rows = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .filter(|entry| {
                entry
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("sidebar-archive/"))
            })
            .count()
    };
    ensure!(
        count_sidebar_rows(rt) == 0,
        "Archive should start collapsed"
    );
    let selected = rt.state.snapshot.selected.clone();
    rt.update(|_, tx| tx.scroll_into_view_in("command-agents-scroll", "sidebar-archive-toggle"));
    step(rt);
    tap(rt, "sidebar-archive-toggle")?;
    let mounted = count_sidebar_rows(rt);
    screenshot(rt, &dir.join("sidebar-archive-open.png"))?;
    let (viewport, _) = rt
        .presented("command-agents-scroll")
        .context("Missing Agents scroll viewport")?;
    let fully_visible = |entry: &rune::ElementInfo| {
        entry.rect[1] >= viewport[1] - 0.5
            && entry.rect[1] + entry.rect[3] <= viewport[1] + viewport[3] + 0.5
    };
    let elements = rt.elements();
    let visible_rows = elements
        .iter()
        .filter(|element| {
            element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("sidebar-archive/"))
                && fully_visible(element)
        })
        .count();
    ensure!(
        visible_rows >= 3
            && elements.iter().any(|element| {
                element.key.as_deref() == Some("sidebar-archive-toggle")
                    && element.focused
                    && fully_visible(element)
            }),
        "Opening Archive revealed only {visible_rows} full rows or hid its focused heading"
    );
    ensure!(
        (1..=count.min(84) / 2).contains(&mounted),
        "Command mounted {mounted} of {count} archive rows"
    );
    let sidebar_last = format!("sidebar-archive/{last}");
    tap(rt, "collapse-spaces")?;
    rt.key(Key::Up.into());
    for _ in 0..20 {
        step(rt);
    }
    ensure!(
        focus(rt).as_deref() == Some(sidebar_last.as_str())
            && rt.state.snapshot.selected == selected,
        "Wrapping to {sidebar_last} changed focus to {:?} or terminal from {selected:?} to {:?}",
        focus(rt),
        rt.state.snapshot.selected
    );
    screenshot(rt, &dir.join("sidebar-archive-last.png"))?;
    rt.key(Key::Left.into());
    step(rt);
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        focus(rt).as_deref() == Some("sidebar-archive-toggle") && count_sidebar_rows(rt) == 0,
        "Left did not return focus and collapse the archive"
    );
    println!(
        "PASS the Command archive mounted {mounted} of {count} entries and kept the terminal selected while browsing"
    );
    if count > 84 {
        tap(rt, "collapse-spaces")?;
        laptop_scale(rt, true);
        rt.update(|_, tx| {
            tx.scroll_into_view_in("command-agents-scroll", "sidebar-archive-toggle")
        });
        step(rt);
        tap(rt, "sidebar-archive-toggle")?;
        screenshot(rt, &dir.join("sidebar-large-archive-laptop.png"))?;
        let visible = rt
            .elements()
            .iter()
            .filter(|element| {
                element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("sidebar-archive/"))
                    && element.visible[3] >= element.rect[3] - 1.0
            })
            .count();
        ensure!(
            visible >= 2,
            "Archive only showed {visible} rows at laptop scale"
        );
        visible_controls(rt, &["sidebar-archive-toggle"])?;
        let elements = rt.elements();
        let first = elements
            .iter()
            .find(|element| element.label.as_deref() == Some("Resume Archive scale fixture 00"))
            .context("Missing first archive row at laptop scale")?;
        let prefix = format!("{}/", first.path);
        let in_row = |value: &str| {
            elements.iter().find(|element| {
                element.path.starts_with(&prefix) && element.text.as_deref() == Some(value)
            })
        };
        let title = in_row("Archive scale fixture 00").context("Missing archive title")?;
        let detail =
            in_row("Claude").context("The narrow archive should show the provider on its own")?;
        let age_y = elements
            .iter()
            .find_map(|element| {
                let text = element.text.as_deref()?;
                (element.path.starts_with(&prefix)
                    && (text == "now"
                        || text.ends_with('m') && text[..text.len() - 1].parse::<u64>().is_ok()))
                .then_some(element.rect[1])
            })
            .context("Missing archived task age")?;
        ensure!(
            age_y > title.rect[1] && (age_y - detail.rect[1]).abs() < 3.0,
            "The archived age should share the provider line so the title gets the full width"
        );
        rt.key(Key::Left.into());
        step(rt);
        laptop_scale(rt, false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        for _ in 0..5 {
            step(rt);
        }
        if !rt.state.command.inspector() {
            tap(rt, "toggle-inspector")?;
        }
    }
    select_inspector_panel(rt, "inspector-archive")?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|element| {
            element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("archive-row/"))
        })
        .count();
    ensure!(
        (1..24).contains(&mounted),
        "Archive mounted {mounted} cards for {count} conversations"
    );
    tap(rt, "archive-search")?;
    rt.paste("fixture archive scale");
    step(rt);
    let (_, search_y) = rt
        .find("archive-search")
        .context("Archive search missing")?;
    let key = format!("archive-row/{last}");
    ensure!(
        rt.find(&key).is_none(),
        "The last archive row was already mounted"
    );
    let archive_choice = |rt: &Runtime<State>| -> Result<String> {
        let tree = rt.accessibility_json();
        ensure!(focused(rt, "archive-search"), "Archive search lost focus");
        accessibility_node(&tree, "archive-search")
            .and_then(|node| node["activeDescendant"].as_str())
            .map(str::to_owned)
            .context("Archive has no current choice")
    };
    let first = archive_choice(rt)?;
    rt.key(Key::Down.into());
    step(rt);
    let second = archive_choice(rt)?;
    ensure!(second != first);
    rt.key(Key::Up.into());
    step(rt);
    rt.key(Key::PageDown.into());
    step(rt);
    let page = archive_choice(rt)?;
    ensure!(page != first && page != second && rt.find(&page).is_some(),
        "Page Down must reveal a new page of archived conversations");
    rt.key(Key::PageUp.into());
    step(rt);
    ensure!(archive_choice(rt)? == first, "Page Up skipped the first conversation");
    if count > 84 {
        rt.paste(format!(" {}", count - 1));
        step(rt);
    } else {
        for _ in 0..count / 2 {
            if archive_choice(rt)? == key {
                break;
            }
            rt.key(Key::PageDown.into());
            step(rt);
        }
        rt.key(Key::PageDown.into());
        step(rt);
        ensure!(archive_choice(rt)? == key, "Page Down must stop on the final conversation");
    }
    let (_, y) = rt
        .find(&key)
        .context("Keyboard did not reveal the last archive row")?;
    let (_, current_search_y) = rt
        .find("archive-search")
        .context("Archive moved its search out of view")?;
    ensure!(
        (search_y - current_search_y).abs() < 0.5 && (120.0..840.0).contains(&y),
        "Keyboard navigation moved the search or left its selection clipped"
    );
    screenshot(rt, &dir.join("archive-last-row.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.attention.agents.iter().any(|agent| {
            agent.id == last
                && agent.archived_at.is_none()
                && s.snapshot.selected.as_ref() == Some(&agent.target)
        })
    })?;
    println!(
        "PASS the archive keeps search pinned, virtualizes {count} cards, and resumes the exact keyboard selection"
    );
    Ok(())
}

fn prove_finder_scale(rt: &mut Runtime<State>, dir: &Path, last: &str, count: usize) -> Result<()> {
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, "show-finder")?;
    rt.paste("archive scale fixture");
    step(rt);
    wait_for_finder(rt)?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("finder-archived/"))
        })
        .count();
    ensure!(
        (1..25).contains(&mounted),
        "Finder mounted {mounted} rows for {count} matching archives"
    );
    let key = format!("finder-archived/{last}");
    let start = search_highlight(rt, "finder-input", "finder-results")?;
    rt.key(Key::PageDown.into());
    step(rt);
    let page = search_highlight(rt, "finder-input", "finder-results")?;
    ensure!(page.is_some() && page != start, "Finder did not page through matching tasks");
    rt.key(Key::PageUp.into());
    step(rt);
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == start);
    rt.key(Key::Up.into());
    for _ in 0..8 {
        step(rt);
    }
    visible_controls(rt, &["finder-input", &key, "finder-result-count"])?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.key.as_deref() == Some(key.as_str()) && node.item_selected }),
        "Up did not wrap to the oldest exact match"
    );
    screenshot(rt, &dir.join("finder-last-row.png"))?;
    rt.key(Key::Command('a').into());
    rt.paste("archive scale fixture 00");
    for _ in 0..8 {
        step(rt);
    }
    wait_for_finder(rt)?;
    let first = rt
        .elements()
        .into_iter()
        .find(|node| {
            node.item_selected
                && node
                    .label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("Archive scale fixture 00 ·"))
        })
        .context("The new query did not highlight its first exact match")?;
    visible_controls(rt, &[&first.key.context("Finder row key")?])?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.snapshot.selected == selected,
        "Finder browsing changed the live terminal from {selected:?} to {:?}",
        rt.state.snapshot.selected
    );
    println!(
        "PASS Finder mounted {mounted} of {count} matching archives and reaches either end by keyboard"
    );
    Ok(())
}

fn prove_notification_scale(rt: &mut Runtime<State>, dir: &Path, rows: &str) -> Result<()> {
    let (before, tail) = rows
        .split_once(',')
        .context("Last three fixture notifications")?;
    let (previous, last) = tail
        .split_once(',')
        .context("Last two fixture notifications")?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .filter(|event| event.dismissed.is_none())
            .count()
            == 80
    })?;
    tap(rt, "show-notifications")?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|entry| {
            entry
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("notification-row/"))
        })
        .count();
    ensure!(
        (1..25).contains(&mounted),
        "The notification view mounted {mounted} of 80 rows"
    );
    let key = format!("notification-row/{last}");
    ensure!(
        rt.find(&key).is_none(),
        "The last notification was already mounted"
    );
    rt.key(Key::End.into());
    step(rt);
    let visible = |rt: &Runtime<State>, id: &str| {
        let key = format!("notification-row/{id}");
        rt.elements().iter().any(|entry| {
            entry.key.as_deref() == Some(key.as_str())
                && entry.focused
                && entry.rect[1] >= 80.0
                && entry.rect[1] + entry.rect[3] <= rt.window_viewport().1
        })
    };
    ensure!(
        visible(rt, last),
        "End did not reveal and focus the unmounted last notification"
    );
    screenshot(rt, &dir.join("notification-history-end.png"))?;
    rt.key(Key::Delete.into());
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == last && event.dismissed.is_some())
    })?;
    ensure!(
        visible(rt, previous),
        "Deleting the last notification did not preserve the preceding row's focus"
    );
    // Send a real host action without the dialog's local dismissal handler.
    let external_dismiss = |rt: &Runtime<State>, id: &str| {
        rt.state
            .hq_worker
            .as_ref()
            .context("Connected HQ")?
            .dismiss(Some(id))
    };
    external_dismiss(rt, previous)?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == previous && event.dismissed.is_some())
    })?;
    ensure!(
        visible(rt, before),
        "An external dismissal lost keyboard focus instead of moving to the nearest remaining alert"
    );
    rt.key(Key::Text("u".into()).into());
    rt.key(Key::End.into());
    step(rt);
    for _ in 0..2 {
        rt.key(Key::Up.into());
        step(rt);
    }
    ensure!(visible(rt, before));
    let dismiss = format!("notification-dismiss/{before}");
    rt.update(|_, tx| tx.focus_when_shown(&dismiss, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&dismiss))
    );
    external_dismiss(rt, before)?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == before && event.dismissed.is_some())
    })?;
    ensure!(
        visible(rt, before),
        "Showing dismissed items should keep focus on the alert after its dismiss button disappears"
    );
    println!(
        "PASS virtual notification history preserves exact keyboard focus across local and external dismissals"
    );
    Ok(())
}

fn prove_notification_routes(rt: &mut Runtime<State>, dir: &Path, events: &str) -> Result<()> {
    let (claude, codex) = events
        .split_once(',')
        .context("Two notification fixtures")?;
    wait(rt, |s| {
        s.epic.worker.is_some()
            && s.today.worker.is_some()
            && s.attention
                .notifications
                .iter()
                .any(|event| event.id == claude)
            && s.attention
                .notifications
                .iter()
                .any(|event| event.id == codex)
    })?;
    let expected = rt
        .state
        .attention
        .notifications
        .iter()
        .find(|event| event.id == claude)
        .and_then(|event| event.target.clone())
        .context("Live Claude notification address")?;
    let open_alert = |rt: &mut Runtime<State>, id: &str| -> Result<()> {
        tap(rt, "show-notifications")?;
        tap(rt, &format!("notification-agent/{id}"))
    };
    tap(rt, "show-epic")?;
    ensure!(rt.state.epic.open && rt.find("terminal").is_none());
    tap(rt, "show-notifications")?;
    let dialog = |rt: &Runtime<State>| {
        rt.presented("notification-dialog")
            .map(|(rect, _)| rect)
            .context("Notification dialog bounds")
    };
    let full = dialog(rt)?;
    let mut row_bottom = 0.0_f32;
    for id in [claude, codex] {
        let (rect, _) = rt
            .presented(&format!("notification-row/{id}"))
            .context("Timed alert row")?;
        row_bottom = row_bottom.max(rect[1] + rect[3]);
    }
    ensure!(
        full[1] + full[3] - row_bottom <= 24.0,
        "Two notifications should fit without an empty lower panel"
    );
    rt.key(Key::Text("a".into()).into());
    step(rt);
    let filtered = dialog(rt)?;
    ensure!(
        filtered[1] == full[1] && filtered[3] < full[3] && focused(rt, "notification-needs-you"),
        "Filtering to an empty scope should shrink the dialog and keep its heading still"
    );
    rt.key(Key::Text("a".into()).into());
    step(rt);
    let viewport = rt.window_viewport();
    laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    visible_controls(
        rt,
        &[
            "notification-dialog",
            "notification-all",
            "notification-heading",
            "close-notifications",
            "notification-filter",
            "notification-dismiss-all",
        ],
    )?;
    let bounds = |key| {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .with_context(|| format!("Missing {key}"))
    };
    let heading = bounds("notification-heading")?;
    let close = bounds("close-notifications")?;
    let scope = bounds("notification-all")?;
    let history = bounds("notification-filter")?;
    let dismiss = bounds("notification-dismiss-all")?;
    ensure!(
        (scope[1] - history[1]).abs() < 0.5 && (scope[1] - dismiss[1]).abs() < 0.5,
        "History and unread dismissal should fit on the scope row"
    );
    let entries = rt.elements();
    for title in ["History", "Dismiss unread"] {
        ensure!(
            entries
                .iter()
                .any(|node| node.text.as_deref() == Some(title) && !node.text_cut),
            "The short Notification center should show {title}"
        );
    }
    ensure!(
        (heading[1] + heading[3] / 2.0 - close[1] - close[3] / 2.0).abs() <= 1.0,
        "Close should remain on the same line as the Notifications title"
    );
    let compact = dialog(rt)?;
    ensure!(
        (compact[1] + compact[3]) * rt.zoom() <= 431.0,
        "Notifications should fit the same controls in a short window at 125 percent"
    );
    screenshot(rt, &dir.join("notification-center-compact-125.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(!rt.state.show_notifications && rt.state.epic.open);
    laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    open_alert(rt, claude)?;
    wait(rt, |s| {
        !s.show_notifications && s.snapshot.selected.as_ref() == Some(&expected)
    })
    .context("The live alert did not select Claude's Rex terminal")?;
    ensure!(
        !rt.state.epic.open && rt.find("terminal").is_some(),
        "The live alert selected Claude's terminal while leaving it hidden behind Epic"
    );
    tap(rt, "show-today")?;
    open_alert(rt, claude)?;
    ensure!(
        rt.state.today.open && !rt.state.show_notifications && rt.find("terminal").is_some(),
        "Opening a terminal alert replaced Today's visible terminal workspace"
    );
    tap(rt, "show-epic")?;
    open_alert(rt, codex)?;
    wait(rt, |s| {
        !s.show_notifications
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("CODEX_REVIEW_RESUME"))
    })
    .context("The archived alert did not resume Codex's conversation")?;
    ensure!(
        !rt.state.epic.open && rt.find("terminal").is_some(),
        "The archived alert resumed Codex while leaving its terminal hidden behind Epic"
    );
    screenshot(rt, &dir.join("notification-resumed-terminal-from-epic.png"))?;
    let resumed = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Resumed terminal")?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|wait| wait.target == resumed && wait.ready)
    })
    .context("The resumed timed wait did not reach Command")?;
    let timer = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| wait.target == resumed && wait.ready && wait.pr.is_none())
        .context("Ready timed wait for Codex")?;
    let result = timer.result.as_deref().context("Recorded timer result")?;
    let card = format!("wait-card/{}", timer.id);
    let deadline = format!("wait-deadline/{}", timer.id);
    let nodes = rt.elements();
    let card_node = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some(&card))
        .context("The ready timer card is visible in Command")?;
    let mut visible_card = nodes.iter().filter(|node| {
        node.path.starts_with(&card_node.path) && node.visible[2] > 0.0 && node.visible[3] > 0.0
    });
    ensure!(
        visible_card
            .clone()
            .any(|node| node.text.as_deref() == Some(&timer.note))
            && visible_card
                .clone()
                .any(|node| node.key.as_deref() == Some(&deadline)),
        "The ready timer should show its note and host-local deadline within {}",
        card_node.path,
    );
    ensure!(
        !visible_card.any(|node| node.text.as_deref() == Some(result)),
        "The ready timer repeated its note and deadline as a second status line"
    );
    tap(rt, "show-epic")?;
    rt.update(|s, tx| {
        use crate::command_ui::{CommandView, navigation};
        s.show_command(tx);
        CommandView::restore_connection_state(s, "native-alert-fixture".into(), false);
        navigation::prepare_workspace_restore(s, false);
        s.show_epic(tx);
        navigation::sync_workspace(s, tx);
        s.show_command(tx);
        navigation::prepare_workspace_restore(s, true);

        // Replay a native tap after Rex is ready but before HQ includes the event.
        let index = s
            .attention
            .notifications
            .iter()
            .position(|event| event.id == claude)
            .unwrap();
        let mut event = s.attention.notifications.remove(index);
        // A GitHub-backed wait carries a PR, but a phone alert opens the wait
        // itself in the original terminal.
        event.pr = Some("sample/alpha#1".into());
        crate::notifications::queue_activation(s, tx, claude.to_owned());
        crate::notifications::poll_activation(s, tx);
        navigation::sync_workspace(s, tx);
        s.attention.notifications.insert(index, event);
    });
    ensure!(
        rt.state.notification_activation.is_some()
            && !rt.state.show_notifications
            && !rt.state.epic.open,
        "A native alert should hold the saved workspace while its event arrives from HQ"
    );
    rt.update(|s, tx| {
        s.launch.open = true;
        s.notification_activation.as_mut().unwrap().1 = std::time::Instant::now();
        crate::notifications::poll_activation(s, tx);
    });
    ensure!(
        rt.state.notification_activation.is_some() && rt.state.launch.open,
        "A queued native alert should survive its deadline while the launcher is open"
    );
    rt.update(|s, tx| {
        s.launch.open = false;
        let connection = std::mem::replace(&mut s.snapshot.connection, Connection::Connecting);
        crate::notifications::poll_activation(s, tx);
        s.snapshot.connection = connection;
    });
    ensure!(
        rt.state.notification_activation.is_some() && !rt.state.show_notifications,
        "An expired alert should keep its route while Rex reconnects"
    );
    rt.update(|s, tx| {
        s.launch.open = false;
        crate::notifications::poll_activation(s, tx);
    });
    wait(rt, |s| {
        s.notification_activation.is_none()
            && !s.epic.open
            && !s.review.open
            && !s.show_notifications
            && s.snapshot.selected.as_ref() == Some(&expected)
    })
    .context("The queued native alert did not select Claude's terminal when HQ caught up")?;
    ensure!(
        rt.find(&format!("wait-card/{claude}")).is_some(),
        "The native alert should reveal the exact wait in Activity"
    );
    rt.update(|s, tx| {
        s.notification_activation = Some(("missing-alert".into(), std::time::Instant::now()));
        crate::notifications::poll_activation(s, tx);
    });
    ensure!(
        rt.state.notification_activation.is_none() && rt.state.show_notifications,
        "An expired native alert should fall back to the notification center"
    );
    println!(
        "PASS Notification actions from Epic reveal Claude's live terminal or Codex's resumed one and preserve Today when it already shows a terminal"
    );
    Ok(())
}

pub(crate) fn prove_notifications_from_menu(
    rt: &mut Runtime<State>,
    trigger: &str,
    item: &str,
    menu: &str,
) -> Result<()> {
    let terminal = rt.state.snapshot.selected.clone();
    let layout = crate::command_ui::navigation::Layout::shown(&rt.state);
    tap(rt, trigger)?;
    rt.update(|_, tx| tx.focus(item, true));
    step(rt);
    ensure!(rt.find(menu).is_some(), "Expected open menu {menu}");
    let mut shortcut = app_chord('a');
    shortcut.mods.alt = true;
    rt.key(shortcut);
    step(rt);
    ensure!(
        rt.state.show_notifications && rt.find(menu).is_none(),
        "Opening Notifications should cover {menu}"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !rt.state.show_notifications
            && rt.find(menu).is_none()
            && rt
                .elements()
                .iter()
                .any(|element| { element.focused && element.key.as_deref() == Some(trigger) }),
        "Closing Notifications should return to {trigger} without reopening {menu}"
    );
    ensure!(
        rt.state.snapshot.selected == terminal
            && crate::command_ui::navigation::Layout::shown(&rt.state) == layout
    );
    Ok(())
}

fn prove_review_alerts(rt: &mut Runtime<State>, dir: &Path, alerts: &str) -> Result<()> {
    let (feedback, feed) = alerts.split_once(',').context("Review alert IDs")?;
    wait(rt, |s| {
        s.attention.notifications.len() == 4 && s.snapshot.frame.is_some()
    })?;
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.focused)
            .and_then(|entry| entry.key)
    };
    let last = format!(
        "notification-row/{}",
        rt.state.attention.notifications.last().unwrap().id
    );
    let mut shortcut = app_chord('a');
    shortcut.mods.alt = true;
    tap(rt, "terminal")?;
    rt.key(shortcut.clone());
    step(rt);
    ensure!(
        rt.state.show_notifications
            && rt.find("notification-dialog").is_some()
            && rt.find("terminal").is_some(),
        "Notifications should open over the running terminal"
    );
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focused(rt)
            .is_some_and(|key| key.starts_with("notification") || key == "close-notifications"),
        "Tab escaped the notification dialog"
    );
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(last.as_str()),
        "End did not focus the last notification"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !rt.state.show_notifications && focused(rt).as_deref() == Some("terminal"),
        "Escape did not restore the terminal's original keyboard focus"
    );
    for (trigger, item, menu) in [
        (
            "terminal-actions",
            "close-terminal",
            "terminal-action-strip",
        ),
        ("sidebar-options", "show-repos", "sidebar-options-menu"),
        (
            "inspector-panel-picker",
            "inspector-option/inspector-activity",
            "inspector-panel-options",
        ),
    ] {
        prove_notifications_from_menu(rt, trigger, item, menu)?;
    }
    println!("PASS Notifications dismisses Command menus and restores their keyboard triggers");
    tap(rt, "terminal")?;
    rt.key(shortcut);
    step(rt);
    screenshot(rt, &dir.join("review-notifications.png"))?;
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        let viewport = rt.window_viewport();
        laptop_scale(rt, true);
        visible_controls(
            rt,
            &[
                "notification-dialog",
                "notification-all",
                "notification-needs-you",
                "notification-filter",
                "close-notifications",
            ],
        )?;
        screenshot(rt, &dir.join("review-notifications-laptop-125.png"))?;
        laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
    }
    tap(rt, "notification-needs-you")?;
    let has_row = |rt: &Runtime<State>| {
        rt.elements().iter().any(|item| {
            item.key
                .as_deref()
                .is_some_and(|key| key.starts_with("notification-row/"))
        })
    };
    ensure!(
        !has_row(rt),
        "Needs you included unrelated Review or wait updates"
    );
    ensure!(
        rt.find("notification-dismiss-all").is_none(),
        "Needs you exposed a global dismissal action"
    );
    rt.key(Key::Text("D".into()).into());
    step(rt);
    ensure!(
        rt.state
            .attention
            .notifications
            .iter()
            .all(|event| event.dismissed.is_none()),
        "Filtered dismissal affected other notifications"
    );
    tap(rt, "notification-all")?;
    let index = rt
        .state
        .attention
        .notifications
        .iter()
        .position(|event| event.id == feedback)
        .unwrap();
    rt.key(Key::Home.into());
    for _ in 0..index {
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        focused(rt).as_deref() == Some(format!("notification-row/{feedback}").as_str()),
        "Keyboard movement did not select the linked PR notification"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.open
            && s.snapshot.review.agent.as_ref().is_some_and(|agent| {
                agent
                    .as_ref()
                    .is_ok_and(|frame| frame.contents().contains("CODEX_REVIEW_AGENT"))
            })
    })
    .context("Review feedback did not open its PR and Codex preview")?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == feedback && event.dismissed.is_some())
    })?;
    tap(rt, "review-back")?;
    tap(rt, "show-notifications")?;
    tap(rt, &format!("notification-review/{feed}"))?;
    wait(rt, |s| s.review.open && !s.show_notifications)?;
    tap(rt, "show-notifications")?;
    let mut remaining = rt
        .state
        .attention
        .notifications
        .iter()
        .filter(|event| event.dismissed.is_none());
    let first = remaining.next().context("Unread notification")?.id.clone();
    let next = remaining
        .next()
        .context("Neighbor notification")?
        .id
        .clone();
    rt.key(Key::Text("d".into()).into());
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == first && event.dismissed.is_some())
    })?;
    ensure!(
        focused(rt).as_deref() == Some(format!("notification-row/{next}").as_str())
            && rt
                .state
                .attention
                .notifications
                .iter()
                .any(|event| event.id == next && event.dismissed.is_none()),
        "Dismissing one notification must keep the next notification in focus and unread"
    );
    rt.key(Key::Text("D".into()).into());
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .all(|event| event.dismissed.is_some())
    })?;
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        rt.find(&format!("notification-row/{feedback}")).is_some() && rt.state.show_dismissed,
        "Keyboard history toggle hid a dismissed notification"
    );
    println!(
        "PASS Review notifications navigate by keyboard, open the proper route, and retain dismissed history"
    );
    Ok(())
}

fn prove_wait_resume(rt: &mut Runtime<State>, id: &str) -> Result<()> {
    wait(rt, |s| {
        s.attention.notifications.iter().any(|event| event.id == id)
    })?;
    ensure!(
        rt.find("notification-toasts").is_none(),
        "Historical events reopened as toasts"
    );
    tap(rt, "show-notifications")?;
    tap(rt, "notification-filter")?;
    tap(rt, &format!("notification-agent/{id}"))?;
    wait(rt, |s| {
        !s.show_notifications
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("CODEX_REVIEW_RESUME"))
    })
    .context("Notification did not resume Codex in a new terminal")
}

fn prove_pr_wait(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        claude: collie::backend::Target,
        codex: collie::backend::Target,
    }
    let Fixture { claude, codex } =
        serde_json::from_str(&std::env::var("COLLIE_PR_WAIT_TARGETS")?)?;
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && [&claude, &codex].into_iter().all(|target| {
                ui::terminal_for(s, target).is_some()
                    && s.attention
                        .agents
                        .iter()
                        .any(|agent| &agent.target == target)
            })
    })?;
    tap(rt, &format!("block/{}", claude.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|f| f.target == claude)
    })?;
    // The fixture's sessions registered without a launch, so they read as outdated.
    tap(rt, "terminal-actions")?;
    ensure!(
        rt.find("restart-agent").is_some()
            && rt
                .state
                .attention
                .agents
                .iter()
                .any(|agent| agent.target == claude && agent.outdated),
        "An outdated session should offer its restart"
    );
    screenshot(rt, &dir.join("terminal-actions-restart.png"))?;
    tap(rt, "park-task")?;
    let viewport = rt.window_viewport();
    rt.set_viewport((390.0, 800.0), 1.0);
    rt.set_keyboard_inset(500.0);
    step(rt);
    let ([x, y, width, height], _) = rt.presented("wait-dialog").context("Phone Park dialog")?;
    ensure!(
        x >= 0.0 && y >= 0.0 && x + width <= 390.5 && y + height <= 300.5,
        "Park must fit above the keyboard, got [{x}, {y}, {width}, {height}]"
    );
    visible_controls(rt, &["wait-note", "wait-cancel", "wait-save"])?;
    ensure!(focused(rt, "wait-note"));
    let (note, _) = rt.presented("wait-note").context("Park task note field")?;
    ensure!(note[3] >= 44.0, "Park needs a full touch target for the note field: {note:?}");
    rt.ime(rune::Ime::Commit("確認を待つ".into()));
    step(rt);
    ensure!(rt.state.wait_note.text == "確認を待つ");
    screenshot(rt, &dir.join("park-phone-keyboard.png"))?;
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((840.0, 720.0), 1.0);
    rt.set_touch_controls(true);
    step(rt);
    for key in ["wait-mode-manual", "wait-mode-time", "wait-mode-pr", "wait-save"] {
        let (bounds, _) = rt.presented(key).context("Unfolded Park control")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
    }
    ensure!(focused(rt, "wait-note") && rt.state.wait_note.text == "確認を待つ");
    rt.set_touch_controls(false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    return_on(rt, "wait-mode-pr")?;
    ensure!(
        rt.state.wait_mode == crate::WaitMode::Pull
            && rt.state.wait_error.is_none()
            && rt.state.wait_pending.is_none(),
        "Return on PR mode should switch fields without parking the task"
    );
    ensure!(
        rt.state.wait_pr.text == "sample/alpha#1",
        "Linked PR was not prefilled"
    );
    rt.paste(" invalid ");
    step(rt);
    let viewport = rt.window_viewport();
    laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    for control in ["wait-save", "wait-pr"] {
        rt.update(|_, tx| tx.scroll_into_view_in("wait-fields", control));
        step(rt);
        return_on(rt, control)?;
        wait(rt, |s| s.wait_error.is_some() && s.wait_target.is_some())?;
        visible_controls(rt, &["wait-error", "wait-cancel", control])?;
        ensure!(
            focused(rt, control),
            "A rejected PR wait should restore focus to {control}"
        );
    }
    screenshot(rt, &dir.join("park-error-125.png"))?;
    return_on(rt, "wait-cancel")?;
    ensure!(
        rt.state.wait_target.is_none()
            && rt.state.attention.waits.iter().all(|w| w.target != claude),
        "Return on Cancel should close the form without parking the task"
    );
    laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap_terminal_action(rt, "park-task")?;
    return_on(rt, "wait-mode-time")?;
    return_on(rt, "wait-two-hours")?;
    ensure!(rt.state.wait_time.text() == "120" && rt.state.wait_pending.is_none());
    return_on(rt, "wait-calendar-toggle")?;
    wait(rt, |s| s.wait_clock.host_time().is_some())?;
    ensure!(rt.find("wait-calendar-time").is_some() && rt.state.wait_pending.is_none());
    rt.set_viewport((320.0, 680.0), 1.0);
    rt.set_touch_controls(true);
    step(rt);
    let (grid, _) = rt.presented("wait-calendar-grid").context("Phone calendar grid")?;
    let days: Vec<_> = rt.elements().into_iter()
        .filter(|day| day.key.as_deref().is_some_and(|key| key.starts_with("wait-day/")))
        .collect();
    ensure!(days.len() == 42, "Phone calendar needs six complete weeks");
    for day in days {
        let date = day.rect;
        ensure!(date[3] >= 44.0, "Phone calendar day needs a full-height row: {date:?}");
        ensure!(date[0] >= grid[0] && date[0] + date[2] <= grid[0] + grid[2] + 0.5);
    }
    for key in ["wait-calendar-next", "wait-calendar-later", "wait-calendar-15"] {
        let (bounds, _) = rt.presented(key).context("Phone calendar control")?;
        ensure!(
            bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "{key} needs a full touch target: {bounds:?}"
        );
    }
    rt.update(|_, tx| tx.scroll_into_view_in("wait-fields", "wait-calendar-15"));
    capture(rt, &dir.join("park-phone-calendar.png"))?;
    let (x, y) = rt.find("wait-calendar-15").context("Phone calendar afternoon preset")?;
    rt.touch(95, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(95, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    ensure!(rt.state.wait_time.text().ends_with("15:00") && rt.state.wait_pending.is_none());
    rt.set_touch_controls(false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    return_on(rt, "wait-calendar-15")?;
    ensure!(rt.state.wait_time.text().ends_with("15:00") && rt.state.wait_pending.is_none());
    return_on(rt, "wait-calendar-toggle")?;
    return_on(rt, "wait-mode-pr")?;
    return_on(rt, "wait-for-approval")?;
    ensure!(
        rt.state.wait_condition == collie::hq::PrCondition::Approval
            && rt.state.wait_pending.is_none()
    );
    screenshot(rt, &dir.join("park-pr.png"))?;
    rt.set_viewport((740.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [300.0, 0.0, 20.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(500.0);
    step(rt);
    rt.update(|_, tx| {
        tx.focus_when_shown("wait-pr", true);
        tx.scroll_into_view_in("wait-fields", "wait-pr");
    });
    step(rt);
    let ([x, y, width, height], _) = rt.presented("wait-dialog").context("Folded Park dialog")?;
    ensure!(
        x >= 320.0 && y >= 0.0 && x + width <= 740.5 && y + height <= 300.5,
        "Park must stay in one display area above the keyboard, got [{x}, {y}, {width}, {height}]"
    );
    visible_controls(rt, &["wait-pr", "wait-save", "wait-cancel"])?;
    rt.set_keyboard_inset(615.0);
    capture(rt, &dir.join("park-fold-keyboard.png"))?;
    let ([x, y, width, height], _) = rt.presented("wait-dialog").context("Short folded Park dialog")?;
    ensure!(
        x >= 320.0 && y >= 0.0 && x + width <= 740.5 && y + height <= 185.5,
        "Park must stay above a short keyboard: [{x}, {y}, {width}, {height}]"
    );
    visible_controls(rt, &["wait-pr", "wait-save", "wait-cancel"])?;
    ensure!(focused(rt, "wait-pr"), "Shrinking the viewport should keep the PR field focused");
    let (x, y) = rt.find("wait-save").context("Touch Park above the keyboard")?;
    rt.touch(67, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(67, rune::TouchPhase::Ended, x, y, 0.05);
    wait(rt, |s| {
        s.wait_pending.is_none()
            && s.attention
                .waits
                .iter()
                .any(|w| w.target == claude && !w.ready)
    })?;
    println!("PASS Park fits above the phone keyboard, accepts IME input, and submits from one side of a hinge");
    rt.set_keyboard_inset(0.0);
    rt.set_display_features([]);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    wait(rt, |s| s.attention.notifications.len() == 2)?;
    let wait_id = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| wait.target == claude)
        .context("Expected the parked Claude task in Command")?
        .id
        .clone();
    // The task can already be settled when both wait alerts have arrived.
    rt.update(|s, tx| s.show_task(&codex, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&codex))?;
    select_inspector_panel(rt, "inspector-activity")?;
    let wait_key = format!("wait-card/{wait_id}");
    let wait_focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&wait_key) && item.focused)
    };
    for _ in 0..8 {
        if wait_focused(rt) {
            break;
        }
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        wait_focused(rt) && rt.find("attention-key-hints").is_some(),
        "The wait should be keyboard reachable among the attention rows",
    );
    discover_shortcut(rt, "focused task", "Show the focused task")?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == claude)
    })?;
    ensure!(
        wait_focused(rt)
            && rt
                .state
                .attention
                .waits
                .iter()
                .any(|wait| wait.id == wait_id),
        "Opening the waiting terminal should retain the wait and attention focus",
    );
    println!(
        "PASS Command can inspect a parked agent from the keyboard and leave its wait in place"
    );
    let event = |s: &State, key: &str| {
        s.attention
            .notifications
            .iter()
            .find(|event| event.pr.as_deref() == Some(key))
            .map(|event| event.id.clone())
    };
    let claude_event =
        event(&rt.state, "sample/alpha#1").context("Approval notification missing")?;
    let codex_event = event(&rt.state, "sample/alpha#2").context("Merge notification missing")?;
    ensure!(
        rt.find(&format!("toast/{claude_event}")).is_some(),
        "New wait did not show a toast"
    );
    screenshot(rt, &dir.join("wait-toasts.png"))?;
    let viewport = rt.window_viewport();
    rt.set_viewport((1040.0, 640.0), 1.0);
    screenshot(rt, &dir.join("wait-toasts-narrow.png"))?;
    let (x, y) = rt
        .find("hide-toasts")
        .context("Toast control missing at minimum size")?;
    ensure!(
        (0.0..1040.0).contains(&x) && (0.0..640.0).contains(&y),
        "Toast controls are offscreen at minimum size"
    );
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        laptop_scale(rt, true);
        visible_controls(
            rt,
            &[
                "hide-toasts",
                &format!("toast-open/{codex_event}"),
                &format!("toast-dismiss/{codex_event}"),
                &format!("toast-open/{claude_event}"),
                &format!("toast-dismiss/{claude_event}"),
            ],
        )?;
        screenshot(rt, &dir.join("wait-toasts-laptop-125.png"))?;
        laptop_scale(rt, false);
    }
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap(rt, "show-notifications")?;
    tap(rt, "notification-needs-you")?;
    tap(rt, "close-notifications")?;
    tap(rt, &format!("toast-open/{codex_event}"))?;
    ensure!(
        rt.state.review.open && !rt.state.show_notifications && rt.state.notification_needs_you,
        "A PR wait toast should open its review even with Needs you selected in the center"
    );
    let review = wait(rt, |s| {
        s.snapshot
            .review
            .agent
            .as_ref()
            .is_some_and(|agent| agent.as_ref().is_ok_and(|frame| frame.target == codex))
            && s.attention
                .notifications
                .iter()
                .any(|event| event.id == codex_event && event.dismissed.is_some())
    });
    if let Err(error) = review {
        screenshot(rt, &dir.join("wait-review-route-mismatch.png"))?;
        let result = &rt.state.snapshot.review;
        let event = rt
            .state
            .attention
            .notifications
            .iter()
            .find(|event| event.id == codex_event);
        anyhow::bail!(
            "PR wait Review expected {codex:?}, got {:?}, frame {:?}, event {event:?}: {error}",
            result.agent_route,
            result
                .agent
                .as_ref()
                .map(|result| result.as_ref().map(|frame| &frame.target)),
        );
    }
    ensure!(
        rt.elements().iter().any(|node| {
            node.text
                .as_deref()
                .is_some_and(|text| text.starts_with("sample/alpha#2  ·  @"))
        }),
        "Opening the toast selected the wrong PR"
    );
    tap(rt, "review-back")?;
    return_on(rt, "hide-toasts")?;
    ensure!(
        rt.find("notification-toasts").is_none()
            && focused(rt, "show-notifications")
            && rt
                .state
                .attention
                .notifications
                .iter()
                .all(|event| event.dismissed.is_some() == (event.id == codex_event)),
        "Hiding toasts from the keyboard should preserve unread history and focus Notifications",
    );
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap(rt, "show-notifications")?;
    tap(rt, "notification-all")?;
    screenshot(rt, &dir.join("wait-notifications.png"))?;
    tap(rt, &format!("notification-agent/{claude_event}"))?;
    wait(rt, |s| {
        !s.review.open
            && !s.show_notifications
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|f| f.target == claude)
    })?;
    tap(rt, "show-notifications")?;
    let header_positions = |rt: &Runtime<State>| {
        [
            "connection-details",
            "show-finder",
            "show-shortcuts",
            "show-notifications",
        ]
        .map(|key| rt.find(key))
    };
    let before_dismiss = header_positions(rt);
    ensure!(before_dismiss.iter().all(Option::is_some));
    tap(rt, &format!("notification-dismiss/{claude_event}"))?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.id == claude_event && event.dismissed.is_some())
    })?;
    ensure!(
        header_positions(rt) == before_dismiss,
        "Dismissing the last unread alert moved the global controls"
    );
    tap(rt, "notification-filter")?;
    ensure!(
        rt.find(&format!("notification-agent/{claude_event}"))
            .is_some(),
        "Dismissed event lost"
    );
    println!(
        "PASS Collie parks a PR wait, opens the associated PR and terminal, and keeps dismissed events"
    );
    Ok(())
}

fn prove_wait_calendar(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "wait-calendar-toggle")?;
    wait(rt, |s| s.wait_clock.host_time().is_some())?;
    let today = rt
        .state
        .wait_clock
        .host_time()
        .context("Rex host calendar missing")?
        .date();
    let tomorrow = today.next_day().context("Rex host calendar ended")?;
    let following = tomorrow.next_day().context("Rex host calendar ended")?;
    let day = format!("wait-day/{tomorrow}");
    let next_day = format!("wait-day/{following}");
    rt.update(|_, tx| {
        tx.focus_when_shown(&day, true);
        tx.scroll_into_view_in("wait-fields", &day);
    });
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(&next_day) && element.focused)
            && rt
                .state
                .wait_time
                .text()
                .starts_with(&following.to_string()),
        "The calendar should select the next day and move keyboard focus to it"
    );
    tap(rt, &next_day)?;
    tap(rt, "wait-calendar-15")?;
    rt.update(|_, tx| tx.focus("wait-calendar-time", true));
    step(rt);
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.state.wait_time.text() == format!("{following} 15:15"),
        "Calendar date and time controls should edit the exact wall-clock deadline"
    );
    wait(rt, |s| {
        s.wait_clock.preview_time(s).is_some_and(|time| {
            time.date() == following && time.hour() == 15 && time.minute() == 15
        })
    })?;
    visible_controls(rt, &["wait-save", "wait-cancel"])?;
    screenshot(rt, &dir.join("park-task-calendar-picker.png"))?;
    println!(
        "PASS the 125% calendar reads Rex's date and previews the exact date and quarter hour picked in Collie"
    );
    Ok(())
}

fn prove_wait(rt: &mut Runtime<State>, dir: &Path, target: &collie::backend::Target) -> Result<()> {
    let side_key = format!("block/{}", target.block);
    let shortcut = |rt: &mut Runtime<State>, key: &str| {
        rt.update(|_, tx| tx.focus(&side_key, true));
        rt.frame(0.0);
        rt.key(Key::Text(key.into()).into());
        step(rt);
    };
    let terminal_rect = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("terminal"))
            .map(|element| element.rect)
    };
    let viewport = rt.window_viewport();
    laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    // Let the root, the side panels and the live terminal settle after resizing.
    for _ in 0..4 {
        step(rt);
    }
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == target && (frame.columns, frame.height()) == s.terminal_size
        })
    })?;
    ensure!((rt.zoom() - 1.25).abs() < 0.01, "Expected 125% UI scale");
    let before = terminal_rect(rt).context("The live terminal must be visible before parking")?;
    shortcut(rt, "w");
    let after = terminal_rect(rt);
    ensure!(
        after == Some(before),
        "Opening the park editor changed the live terminal viewport from {before:?} to {after:?}"
    );
    ensure!(
        rt.find("wait-dialog").is_some(),
        "Parking should open a dialog over the existing terminal"
    );
    visible_controls(rt, &["wait-note", "wait-time", "wait-save", "wait-cancel"])?;
    rt.key(app_chord('k'));
    step(rt);
    ensure!(
        rt.find("wait-dialog").is_some() && rt.find("finder-input").is_none(),
        "Workspace shortcuts should leave the park dialog in control"
    );
    tap(rt, "wait-note-review-from")?;
    rt.paste("Alex");
    step(rt);
    ensure!(
        rt.state.wait_note.text == "Review from Alex",
        "Quick notes should place the caret after the entered prefix"
    );
    screenshot(rt, &dir.join("park-task-125.png"))?;
    prove_wait_calendar(rt, dir)?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.wait_target.is_none()
            && rt.state.snapshot.selected.as_ref() == Some(target)
            && rt
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(&side_key) && element.focused }),
        "Escape should restore the invoking task and keep the same terminal selected"
    );
    laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!(
        "PASS the park dialog preserves the live terminal viewport and restores sidebar focus at 125%"
    );
    shortcut(rt, "w");
    rt.paste("Check the review");
    step(rt);
    ensure!(
        rt.state.wait_note.text == "Check the review",
        "Wait note did not receive paste"
    );
    tap(rt, "wait-two-hours")?;
    ensure!(
        rt.state.wait_time.text() == "120",
        "Timer preset did not populate the form"
    );
    wait(rt, |s| s.wait_clock.preview_label().is_some())?;
    screenshot(rt, &dir.join("park-task.png"))?;
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|wait| &wait.target == target && wait.note == "Check the review" && !wait.ready)
    })?;
    let original_wait = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Parked wait missing")?
        .clone();
    ensure!(
        !original_wait.id.is_empty(),
        "Server did not assign a wait ID"
    );
    tap_terminal_action(rt, "park-task")?;
    ensure!(
        rt.state.wait_note.text == "Check the review",
        "Editing did not load the current note"
    );
    rt.paste(" after CI");
    step(rt);
    // Cross a host-clock second so reinterpreting the same duration is observable.
    std::thread::sleep(Duration::from_millis(1100));
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|wait| &wait.target == target && wait.id != original_wait.id)
    })?;
    let updated = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Edited wait missing")?;
    ensure!(
        updated.until == original_wait.until,
        "Editing only the note changed the existing timed wait's deadline"
    );
    let updated = updated.id.clone();
    tap_terminal_action(rt, "park-task")?;
    tap(rt, "wait-hour")?;
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.attention.waits.iter().any(|wait| {
            &wait.target == target && wait.id != updated && wait.until < original_wait.until
        })
    })?;
    println!("PASS note edits keep the exact timer while a new duration replaces it");
    shortcut(rt, "u");
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .all(|wait| &wait.target != target && wait.id != updated)
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                &frame.target == target && frame.contents().contains("NATIVE_UI_CONNECTED")
            })
    })?;
    rt.state
        .hq_worker
        .as_ref()
        .context("HQ worker missing")?
        .save_wait_until(
            target.clone(),
            rt.state
                .attention
                .agents
                .iter()
                .find(|agent| &agent.target == target && agent.archived_at.is_none())
                .map(|agent| agent.id.clone()),
            "Check after the timer".into(),
            crate::hq::WaitUntil::Seconds(1),
        )?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|wait| &wait.target == target && wait.ready)
    })?;
    let ready = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Ready wait missing")?
        .id
        .clone();
    return_on(rt, &format!("wait-return/{ready}"))?;
    wait(rt, |s| {
        s.attention.waits.iter().all(|wait| &wait.target != target)
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target)
    })?;
    println!(
        "PASS: park, edit, return early, and return after the timer to the same running terminal"
    );
    tap_terminal_action(rt, "park-task")?;
    rt.paste("Check tomorrow");
    step(rt);
    if let Some(marker) = std::env::var_os("COLLIE_TEST_WAIT_CLOCK_MARKER") {
        tap(rt, "wait-time")?;
        rt.paste("in 3h17m");
        step(rt);
        wait(rt, |_| std::path::Path::new(&marker).is_file())?;
        tap(rt, "wait-tomorrow")?;
        let start = Instant::now();
        let mut shown = false;
        while start.elapsed() < Duration::from_secs(3) {
            step(rt);
            if let Some(preview) = rt.state.wait_clock.preview_label() {
                ensure!(
                    preview.contains("09:00"),
                    "An older host response replaced tomorrow's deadline"
                );
                shown = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        ensure!(
            shown,
            "The new calendar preview did not arrive after the delayed response"
        );
        println!("PASS the latest park-time draft ignores an older host response");
    } else {
        tap(rt, "wait-time")?;
        rt.paste("tomorrow 9am");
        step(rt);
    }
    ensure!(
        rt.state.wait_time.text() == "tomorrow 9am",
        "Calendar input did not receive the date"
    );
    wait(rt, |s| {
        s.wait_clock
            .preview_label()
            .is_some_and(|label| label.contains("09:00"))
    })?;
    ensure!(
        rt.find("wait-clock-preview").is_some(),
        "The parsed deadline was not visible"
    );
    screenshot(rt, &dir.join("park-task-calendar.png"))?;
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.attention.waits.iter().any(|wait| {
            &wait.target == target
                && wait.note == "Check tomorrow"
                && wait
                    .deadline_label
                    .as_ref()
                    .is_some_and(|label| label.contains("09:00"))
        })
    })?;
    let saved = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Calendar wait missing")?
        .clone();
    let wall_time = saved
        .calendar_time
        .as_deref()
        .context("Calendar wait has no wall time")?;
    tap_terminal_action(rt, "park-task")?;
    ensure!(
        rt.state.wait_time.text() == wall_time,
        "Edit lost the saved wall time"
    );
    rt.paste(" after standup");
    step(rt);
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.attention.waits.iter().any(|wait| {
            &wait.target == target
                && wait.id != saved.id
                && wait.note == "Check tomorrow after standup"
                && wait.until == saved.until
        })
    })?;
    tap_terminal_action(rt, "park-task")?;
    tap(rt, "wait-time")?;
    rt.key(Key::Command('a').into());
    rt.paste("2000-01-01 09:00");
    step(rt);
    wait(rt, |s| {
        s.wait_clock
            .preview_error()
            .is_some_and(|error| error.contains("already passed"))
    })?;
    ensure!(
        rt.find("wait-clock-error").is_some(),
        "The rejected input was not visible before save"
    );
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.wait_error
            .as_ref()
            .is_some_and(|error| error.contains("already passed"))
    })?;
    let retained = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Rejected edit discarded the wait")?;
    ensure!(
        retained.until == saved.until,
        "Rejected edit changed the deadline"
    );
    let retained_id = retained.id.clone();
    let mut clear = app_chord('x');
    clear.key = Key::Backspace;
    clear.mods.shift = true;
    rt.key(clear);
    wait(rt, |s| {
        s.wait_target.is_none() && s.attention.waits.iter().all(|wait| wait.id != retained_id)
    })?;
    println!("PASS: wall-clock park persists its deadline on a note edit and rejects a past date");
    tap_terminal_action(rt, "park-task")?;
    tap(rt, "wait-mode-manual")?;
    rt.paste("Wait for the external handoff");
    step(rt);
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.wait_pending.is_none()
            && s.attention.waits.iter().any(|wait| {
                &wait.target == target && wait.pr.is_none() && wait.until == 0 && !wait.ready
            })
    })?;
    let manual = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("Manual wait missing")?
        .id
        .clone();
    let since = Instant::now();
    while since.elapsed() < Duration::from_millis(1250) {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.state
            .attention
            .waits
            .iter()
            .any(|wait| wait.id == manual && !wait.ready),
        "An indefinite wait completed on the timer tick"
    );
    tap_terminal_action(rt, "park-task")?;
    ensure!(
        rt.state.wait_mode == crate::WaitMode::Manual,
        "Edit did not restore the wait mode"
    );
    tap(rt, "wait-clear")?;
    wait(rt, |s| {
        s.wait_target.is_none()
            && s.attention.waits.iter().all(|wait| wait.id != manual)
            && s.snapshot.selected.as_ref() == Some(target)
    })?;
    println!(
        "PASS the wait dialog clears the exact saved wait after HQ confirms and preserves the live terminal"
    );
    tap_terminal_action(rt, "park-task")?;
    tap(rt, "wait-mode-manual")?;
    rt.paste("My earlier draft");
    step(rt);
    let state = &rt.state;
    state
        .hq_worker
        .as_ref()
        .context("HQ worker missing")?
        .save_wait_until(
            target.clone(),
            state
                .active_terminal_agent(target)
                .map(|agent| agent.id.clone()),
            "Wait changed by the agent".into(),
            crate::hq::WaitUntil::Manual,
        )?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .any(|wait| &wait.target == target && wait.note == "Wait changed by the agent")
    })?;
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.wait_target.as_ref() == Some(target)
            && s.wait_error
                .as_ref()
                .is_some_and(|error| error.contains("wait changed"))
    })?;
    let replacement = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .context("The replacement wait disappeared")?;
    ensure!(replacement.note == "Wait changed by the agent");
    let replacement_id = replacement.id.clone();
    tap(rt, "wait-cancel")?;
    tap(rt, &format!("wait-return/{replacement_id}"))?;
    wait(rt, |s| {
        s.attention
            .waits
            .iter()
            .all(|wait| wait.id != replacement_id)
    })?;
    println!("PASS an older open park dialog keeps the agent's newer wait and shows the conflict");
    Ok(())
}

fn prove_live_question_notice(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        other: String,
        target: collie::backend::Target,
        ready: std::path::PathBuf,
        body: String,
    }
    let Fixture {
        other,
        target,
        ready,
        body,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.attention_loaded
            && s.snapshot
                .sessions
                .iter()
                .any(|space| space.blocks.iter().any(|block| block.block_id == other))
    })?;
    tap(rt, &format!("block/{other}"))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target.block == other)
    })?;
    tap(rt, "toggle-inspector")?;
    ensure!(
        rt.find("agent-inspector").is_none() && rt.state.toast_ids.is_empty(),
        "The fixture must start with the inspector hidden and historical alerts quiet"
    );
    std::fs::write(ready, "ready")?;
    let notice = |s: &State| {
        s.attention
            .notifications
            .iter()
            .find(|event| event.body == body)
            .map(|event| event.id.clone())
    };
    wait(rt, |s| {
        notice(s).is_some_and(|id| s.toast_ids.contains(&id))
    })?;
    let id = notice(&rt.state).context("Missing agent notification")?;
    screenshot(rt, &dir.join("new-question-toast.png"))?;
    tap(rt, "show-notifications")?;
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        rt.find(&format!("notification-row/{id}")).is_some(),
        "Needs you hid the live agent question"
    );
    ensure!(
        rt.find("notification-dismiss-all").is_none(),
        "The keyboard did not switch to Needs you"
    );
    screenshot(rt, &dir.join("questions-needing-you.png"))?;
    tap(rt, "close-notifications")?;
    tap(rt, "show-shortcuts")?;
    tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find(&format!("toast/{id}")).is_none() && rt.state.toast_ids.is_empty(),
        "Ctrl-A then D should hide the on-screen toast"
    );
    ensure!(
        rt.state
            .attention
            .notifications
            .iter()
            .any(|notice| notice.id == id && notice.dismissed.is_none()),
        "Hiding toasts should leave their notices unread"
    );
    // Exercise the click-through route with the same real notification.
    rt.update(|s, _| s.toast_ids.push(id.clone()));
    step(rt);
    rt.update(|_, tx| tx.focus(format!("toast-open/{id}"), true));
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
            && s.attention
                .notifications
                .iter()
                .any(|event| event.id == id && event.dismissed.is_some())
    })
    .context("Opening the question toast did not reach its terminal and mark the notice read")?;
    let card = format!("question-card/{id}");
    ensure!(
        !rt.state.show_notifications
            && rt.state.command.inspector()
            && rt
                .state
                .attention
                .questions
                .iter()
                .any(|item| item.id == id)
            && rt
                .elements()
                .iter()
                .any(|entry| entry.focused && entry.key.as_deref() == Some(card.as_str())),
        "Opening the notice should reveal and focus the unresolved question"
    );
    let inspector = rt.elements();
    let bounds = |key: &str| {
        inspector
            .iter()
            .find(|item| item.key.as_deref() == Some(key))
            .map(|item| item.rect)
    };
    let task = bounds("inspector-active-terminal").context("Selected terminal summary")?;

    let questions = bounds("attention-heading").context("Agent activity heading")?;
    let details = bounds("inspector-terminal-details").context("Terminal details heading")?;
    ensure!(
        rt.find("terminal-actions").is_some()
            && rt.find("park-task").is_none()
            && rt.find("inspector-task-actions").is_none(),
        "The active terminal should expose one Actions trigger"
    );
    ensure!(
        questions[1] < details[1],
        "Passive terminal details displaced Agent Activity"
    );
    ensure!(
        questions[1] < task[1],
        "The default Activity view should start with agent questions before the selected task details"
    );
    screenshot(rt, &dir.join("open-question-from-toast.png"))?;
    for (action, dialog) in [("rename-agent", "rename-value"), ("park-task", "wait-note")] {
        tap_terminal_action(rt, action)?;
        ensure!(
            rt.find(dialog).is_some(),
            "Terminal Actions did not open {dialog}"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find(dialog).is_none()
                && rt.find("terminal-action-strip").is_none()
                && rt.elements().iter().any(|element| {
                    element.key.as_deref() == Some("terminal-actions") && element.focused
                }),
            "Canceling {dialog} should return to the terminal Actions trigger"
        );
    }
    let selected = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("The terminal for the current question")?;
    tap(rt, "terminal")?;
    rt.key(palette_chord());
    step(rt);
    rt.paste("park task");
    step(rt);
    tap(rt, "palette-command/park-task")?;
    wait(rt, |s| s.wait_target.as_ref() == Some(&selected))?;
    ensure!(rt.find("wait-note").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("wait-note").is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&selected)
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "Canceling Park from the palette should return to the same terminal"
    );
    rt.update(|_, tx| {
        tx.scroll_into_view_in("inspector-activity-scroll", &card);
        tx.focus(&card, true);
    });
    step(rt);
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.attention.questions.iter().all(|item| item.id != id)
    })?;
    println!(
        "PASS a live agent notification opens its exact question and leaves resolution to the user"
    );
    Ok(())
}

fn prove_closed_requests(
    rt: &mut Runtime<State>,
    provider: &str,
    other_provider: &str,
    dir: &Path,
) -> Result<()> {
    let history = "task-closed-requests";
    let entries = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .filter(|node| {
                node.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("task-closed-request/"))
            })
            .count()
    };
    ensure!(
        entries(rt) == 0,
        "Closed requests should start collapsed for {provider}"
    );
    rt.update(|_, tx| {
        tx.focus_when_shown("task-recent-notes", true);
        tx.scroll_into_view_in("inspector-activity-scroll", "task-recent-notes");
    });
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(history)),
        "Down from Decisions & FYIs should focus Closed requests"
    );
    rt.key(Key::Enter.into());
    step(rt);
    let rendered = rt.elements();
    let shows = |text: &str| {
        rendered
            .iter()
            .any(|entry| entry.text.as_deref() == Some(text))
    };
    // Each entry's heading carries its age: "Answered · 2m".
    let heads = |title: &str| {
        rendered.iter().any(|entry| {
            entry
                .text
                .as_deref()
                .is_some_and(|text| text == title || text.starts_with(&format!("{title} · ")))
        })
    };
    ensure!(
        entries(rt) == 6
            && shows(&format!("{provider} closed fixture 7"))
            && shows(&format!("{provider} recorded choice 7"))
            && heads("Answered")
            && heads("Closed")
            && !shows(&format!("{provider} closed fixture 0"))
            && !shows(&format!("{other_provider} closed fixture 7")),
        "The closed requests must belong to the selected {provider} conversation ({} mounted)",
        entries(rt)
    );
    screenshot(
        rt,
        &dir.join(format!(
            "command-closed-requests-{}.png",
            provider.to_lowercase()
        )),
    )?;
    Ok(())
}

fn prove_task_standing(rt: &mut Runtime<State>, dir: &Path, tasks: &str) -> Result<()> {
    let (claude, codex) = tasks
        .split_once(',')
        .context("Two tracked tasks are required")?;
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && [claude, codex].iter().all(|id| {
                s.attention
                    .agents
                    .iter()
                    .any(|agent| &agent.id == id && agent.standing.is_some())
            })
    })?;
    let target = |rt: &Runtime<State>, id: &str| {
        rt.state
            .attention
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .unwrap()
            .target
            .clone()
    };
    let claude_target = target(rt, claude);
    let codex_target = target(rt, codex);
    tap(rt, &format!("block/{}", claude_target.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == claude_target)
    })?;
    ensure!(
        rt.find("standing-summary").is_some()
            && rt.find("standing-decision/0").is_some()
            && rt.find(&format!("standing-agent/{codex}")).is_some()
            && rt.find(&format!("standing-agent/{claude}")).is_none(),
        "Activity should show the selected task's summary and only other tasks in Catch up"
    );
    let asks = format!("standing-asks/{codex}");
    let layout = rt.elements();
    ensure!(
        layout
            .iter()
            .any(|entry| entry.key.as_deref() == Some(asks.as_str())
                && entry.text.as_deref() == Some("?2")),
        "Catch up should show the other conversation's two open questions",
    );
    let (_, summary_y) = rt
        .find("standing-summary")
        .context("Missing selected task summary")?;
    ensure!(
        layout.iter().any(|entry| {
            entry
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("question-card/"))
                && entry.rect[1] < summary_y
        }),
        "All should keep requests ahead of the selected task's standing"
    );
    ensure!(
        layout
            .iter()
            .filter(|entry| entry
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("wait-card/")))
            .all(|entry| entry.rect[1] > summary_y),
        "The selected task's summary should be above the timed waits",
    );
    tap(rt, "attention-current")?;
    ensure!(
        rt.find("standing-list").is_none() && rt.find("standing-summary").is_some(),
        "This task should keep its summary and hide other updates"
    );
    screenshot(rt, &dir.join("command-where-it-stands.png"))?;
    let notes = "task-recent-notes";
    let scroll = "inspector-activity-scroll";
    rt.update(|_, tx| tx.scroll_into_view_in(scroll, notes));
    step(rt);
    ensure!(
        rt.find(notes).is_some()
            && !rt.elements().iter().any(|node| {
                node.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("task-note/"))
            }),
        "This task should keep its recent notes behind a disclosure"
    );
    tap(rt, notes)?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.text.as_deref() == Some("Keep the compatibility route through release.")
        }) && rt.elements().iter().any(|node| {
            node.text.as_deref() == Some("The migration fixture passed without a retry.")
        }) && !rt.elements().iter().any(|node| {
            node.text
                .as_deref()
                .is_some_and(|text| text.starts_with("Codex-only note"))
        }),
        "Claude's expanded notes must contain only that conversation's decision and FYI"
    );
    rt.update(|_, tx| tx.scroll_into_view_in(scroll, "task-notes-terminal"));
    step(rt);
    screenshot(rt, &dir.join("command-task-decisions-and-fyis.png"))?;
    tap(rt, "task-notes-terminal")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&claude_target)
            && rt
                .elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some("terminal") }),
        "Focus terminal should focus the exact source of the note without changing tasks"
    );
    prove_closed_requests(rt, "Claude", "Codex", dir)?;
    tap(rt, "attention-all")?;
    let item = format!("standing-agent/{codex}");
    let questions: Vec<_> = rt
        .elements()
        .into_iter()
        .filter_map(|entry| entry.key.filter(|key| key.starts_with("question-card/")))
        .collect();
    let first = questions
        .first()
        .context("Keyboard fixture needs visible questions")?;
    let last = questions
        .last()
        .context("Keyboard fixture needs a final question")?;
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.focused)
            .and_then(|entry| entry.key)
    };
    rt.update(|_, tx| tx.focus("inspector-activity", false));
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt).as_ref() == Some(first),
        "Down on the Activity tab did not enter the list of questions"
    );
    let ready: Vec<_> = rt
        .state
        .attention
        .waits
        .iter()
        .filter(|wait| wait.ready && !wait.id.is_empty())
        .map(|wait| format!("wait-card/{}", wait.id))
        .collect();
    for _ in 0..questions.len() + ready.len() {
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        focused(rt).as_ref() == Some(&item)
            && rt.state.snapshot.selected.as_ref() == Some(&claude_target),
        "Moving into Catch up should keep the original terminal until Return"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some(asks.as_str()) && entry.visible[3] > 0.0),
        "The request count should come into view with the focused Catch up row",
    );
    screenshot(rt, &dir.join("command-catch-up-asks.png"))?;
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt).as_ref() == Some(ready.last().unwrap_or(last)),
        "Up on the first Catch up row should return to the preceding attention card"
    );
    rt.key(Key::Down.into());
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == codex_target)
    })
    .context("Catch up opened a terminal other than the selected Codex task")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.focused && entry.key.as_deref() == Some("task-standing"))
            && rt.find(&format!("standing-agent/{claude}")).is_some()
            && rt.find(&format!("standing-agent/{codex}")).is_none(),
        "Catch up should bring the new selected summary into focus"
    );
    screenshot(rt, &dir.join("command-catch-up-selected.png"))?;
    rt.key(Key::Text("a".into()).into());
    step(rt);
    laptop_scale(rt, true);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    rt.update(|_, tx| tx.scroll_to_instant(scroll, 0.0, 0.0));
    step(rt);
    let scoped = rt.elements();
    let standing = scoped
        .iter()
        .find(|node| node.key.as_deref() == Some("task-standing"))
        .context("The focused task's standing")?;
    let question = scoped
        .iter()
        .find(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("question-card/"))
        })
        .context("An open request on the focused task")?;
    ensure!(
        standing.rect[1] < question.rect[1]
            && question.visible[3] > 0.0
            && rt.find("standing-list").is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&codex_target),
        "This task should lead with its standing and keep open requests reachable on a laptop"
    );
    let count = format!("task-questions/{}", codex_target.block);
    ensure!(
        scoped.iter().any(|node| node.key.as_deref() == Some(&count)
            && node.text.as_deref() == Some("? 2")
            && node
                .label
                .as_deref()
                .is_some_and(|label| label.contains("2 questions"))
            && node.visible[2] >= node.rect[2] - 1.0),
        "The sidebar must keep the question count visible and describe it accessibly"
    );
    screenshot(rt, &dir.join("command-this-task-standing-first-125.png"))?;
    laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    rt.update(|_, tx| tx.scroll_into_view_in(scroll, notes));
    step(rt);
    ensure!(
        rt.find("task-notes-terminal").is_none(),
        "Opening another task should keep its notes collapsed"
    );
    tap(rt, notes)?;
    let rendered = rt.elements();
    ensure!(
        rendered
            .iter()
            .filter(|node| {
                node.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("task-note/"))
            })
            .count()
            == 6
            && rendered
                .iter()
                .any(|node| node.text.as_deref() == Some("Codex-only note 7"))
            && !rendered
                .iter()
                .any(|node| node.text.as_deref() == Some("Codex-only note 0")),
        "The Codex task should show its six newest notes"
    );
    prove_closed_requests(rt, "Codex", "Claude", dir)?;
    println!(
        "PASS Command shows closed requests and recorded answers for the exact Claude and Codex conversations"
    );
    println!("PASS Command keeps decisions and FYIs scoped to the exact Claude or Codex task");
    println!("PASS: Command shows the selected task's update and opens other agents from Catch up");
    Ok(())
}

fn prove_approval_action(rt: &mut Runtime<State>, dir: &Path, id: &str) -> Result<()> {
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && s.attention
                .questions
                .iter()
                .any(|question| question.id == id)
    })?;
    let question = rt
        .state
        .attention
        .questions
        .iter()
        .find(|question| question.id == id)
        .context("Missing provider approval")?;
    let target = question.target.clone();
    let owner = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| Some(&agent.id) == question.agent.as_ref())
        .context("Missing approval owner")?;
    let provider = owner.provider_name().to_owned();
    let title = owner.title.clone();
    let action = format!("question-go/{id}");
    let origin = format!("question-origin/{id}");
    let body = format!("question-body/{id}");
    let dismiss = format!("question-resolve/{id}");
    laptop_scale(rt, true);
    step(rt);
    tap(rt, &format!("task-attention/{}", target.block))?;
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&target))?;
    visible_controls(rt, &[&body, &action, &dismiss])?;
    ensure!(rt.find(&format!("question-reply/{id}")).is_none(),
        "Permission prompts must never offer an inline reply");
    let expected = format!("Open {provider} prompt");
    let nodes = rt.elements();
    let element = |key: &str| nodes.iter().find(|node| node.key.as_deref() == Some(key));
    screenshot(
        rt,
        &dir.join(format!("command-approval-{}.png", provider.to_lowercase())),
    )?;
    ensure!(
        nodes
            .iter()
            .any(|node| node.key.as_deref() == Some(action.as_str())
                && node.label.as_deref() == Some(expected.as_str()))
            && nodes
                .iter()
                .any(|node| node.key.as_deref() == Some(origin.as_str())
                    && node.text.as_deref() == Some(title.as_str())
                    && node.visible[2] > 45.0)
            && nodes
                .iter()
                .any(|node| node.key.as_deref() == Some(body.as_str())
                    && node.text.as_deref() == Some("Approve Bash"))
            && element(&body)
                .zip(element(&action))
                .is_some_and(|(body, action)| { body.rect[1] + body.rect[3] <= action.rect[1] })
            && element(&body)
                .zip(element(&dismiss))
                .is_some_and(|(body, dismiss)| { body.rect[1] + body.rect[3] <= dismiss.rect[1] }),
        "The compact approval should name its exact agent and show the provider actions below the request. Origin {:?}, body {:?}, actions {:?} {:?}",
        element(&origin).map(|node| (&node.text, node.visible)),
        element(&body).map(|node| (&node.text, node.rect)),
        element(&action).map(|node| (&node.label, node.rect)),
        element(&dismiss).map(|node| (&node.label, node.rect))
    );
    return_on(rt, &action)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("terminal") && node.focused)
    );
    ensure!(
        rt.state
            .attention
            .questions
            .iter()
            .any(|question| question.id == id)
    );
    println!(
        "PASS {provider} approval opens its exact terminal with the permission still pending at laptop scale"
    );
    Ok(())
}

fn prove_approval_preview(rt: &mut Runtime<State>, dir: &Path, id: &str) -> Result<()> {
    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    wait(rt, |s| {
        s.attention
            .questions
            .iter()
            .any(|question| question.id == id)
            && s.snapshot.frame.is_some()
    })?;
    let approval = rt
        .state
        .attention
        .questions
        .iter()
        .find(|question| question.id == id)
        .context("Missing exact approval")?;
    let key = format!("task-attention/{}", approval.target.block);
    let body = approval.body.clone();
    let target = approval.target.clone();
    let task_key = format!("block/{}", approval.target.block);
    let task_number = format!("task-number/{}", target.block);
    let question_number = format!("question-agent-number/{id}");
    let number = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key) && node.visible[2] > 0.0)
            .and_then(|node| node.text)
            .and_then(|text| text.chars().next().filter(|_| text.len() == 1))
    };
    ensure!(
        number(rt, &task_number).is_some_and(|digit| {
            ('1'..='9').contains(&digit) && number(rt, &question_number) == Some(digit)
        }),
        "The sidebar and All Activity should show the same visible number for the exact approval owner"
    );
    let elements = rt.elements();
    let preview = elements
        .iter()
        .find(|item| item.key.as_deref() == Some(key.as_str()));
    screenshot(rt, &dir.join("command-approval-preview.png"))?;
    ensure!(
        preview.is_some_and(
            |item| item.text.as_deref() == Some("Approve Bash") && item.visible[2] > 65.0
        ) && elements
            .iter()
            .any(|item| item.key.as_deref() == Some(task_key.as_str())
                && item
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains(&body))),
        "Command should show a readable approval preview and retain the full request. Found {:?}",
        preview.map(|item| (&item.text, item.visible)),
    );
    let waiting: Vec<_> = rt
        .state
        .attention
        .waits
        .iter()
        .filter(|wait| !wait.ready && wait.deadline_label.is_some())
        .collect();
    ensure!(
        !waiting.is_empty(),
        "The Command fixture needs at least one timed wait"
    );
    let mut condensed = 0;
    for wait in waiting {
        let card = format!("wait-card/{}", wait.id);
        let action = format!("wait-return/{}", wait.id);
        let find = |key: &str| {
            elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
        };
        ensure!(
            find(&card).is_some_and(|el| el.rect[3] < 102.0) && find(&action).is_some(),
            "Wait notes and return actions should fit in a compact card",
        );
        if rt.state.snapshot.selected.as_ref() != Some(&wait.target) && wait.pr.is_none() {
            let note = format!("wait-note/{}", wait.id);
            let due = format!("wait-deadline/{}", wait.id);
            ensure!(
                find(&card).is_some_and(|el| el.rect[3] < 68.0)
                    && find(&action)
                        .zip(find(&note))
                        .is_some_and(|(action, note)| {
                            note.rect[2] > 70.0
                                && note.text.as_deref() == Some(wait.note.as_str())
                                && ((action.rect[1] + action.rect[3] * 0.5)
                                    - (note.rect[1] + note.rect[3] * 0.5))
                                    .abs()
                                    < 2.0
                        })
                    && find(&due).is_some_and(|el| {
                        el.help.as_deref().is_some_and(|text| {
                            wait.deadline_label
                                .as_ref()
                                .is_some_and(|label| text.contains(label))
                        })
                    }),
                "An inactive timed wait should share its note and Return action on one row, with its exact deadline on hover"
            );
            condensed += 1;
        }
    }
    ensure!(condensed > 0, "The fixture needs an inactive timed wait");
    screenshot(rt, &dir.join("command-compact-waits.png"))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    tap(rt, &task_key)?;
    wait(rt, |state| {
        state
            .snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == target)
    })?;
    ensure!(
        !rt.state.command.inspector(),
        "Command should give the terminal priority when both rails would crowd it"
    );
    tap(rt, "toggle-inspector")?;
    let title = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.target == target && agent.archived_at.is_none())
        .context("The selected approval should have a tracked conversation")?
        .title
        .clone();
    let context_title = |rt: &Runtime<State>| {
        rt.elements().iter().any(|item| {
            item.key.as_deref() == Some("terminal-task-title")
                && item.text.as_deref() == Some(title.as_str())
                && item.visible[2] > 65.0
        })
    };
    ensure!(
        context_title(rt),
        "The terminal header lost the selected agent's title."
    );
    let section_positions = |rt: &Runtime<State>| -> Result<(f32, f32)> {
        let elements = rt.elements();
        let position = |key| {
            elements
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect[1])
                .with_context(|| format!("Missing Activity section {key}"))
        };
        Ok((
            position("attention-heading")?,
            position("inspector-active-terminal")?,
        ))
    };
    let (attention, task) = section_positions(rt)?;
    ensure!(
        attention < task,
        "All Activity should show the agent queue first"
    );
    tap(rt, "terminal")?;
    ensure!(
        rt.find("attention-key-hints").is_none(),
        "Activity keyboard hints should leave space for requests while the terminal has focus"
    );
    ensure!(
        rt.find("terminal-search-open").is_none(),
        "The idle terminal footer should leave Find output in Actions"
    );
    visible_controls(rt, &["terminal-actions"])?;
    screenshot(rt, &dir.join("command-agent-header-laptop.png"))?;
    return_on(rt, "attention-current")?;
    ensure!(
        rt.find(&question_number).is_none() && focused(rt, "attention-current"),
        "This task should omit its redundant agent number"
    );
    ensure!(
        rt.find("inspector-active-title").is_none(),
        "This task should leave its title to the sidebar and the terminal header"
    );
    visible_controls(rt, &["attention-all", "attention-current"])?;
    screenshot(rt, &dir.join("command-this-task-laptop.png"))?;
    return_on(rt, "attention-all")?;
    ensure!(focused(rt, "attention-all") && rt.find(&question_number).is_some());
    tap(rt, "toggle-inspector")?;
    ensure!(
        context_title(rt) && rt.state.snapshot.selected.as_ref() == Some(&target),
        "Hiding the inspector lost the selected terminal's identity."
    );
    screenshot(rt, &dir.join("command-agent-header-inspector-hidden.png"))?;
    rt.set_viewport((1492.0, 933.0), 1.0);
    wait(rt, |s| s.command.inspector()).context("The wide layout lost its saved inspector")?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    let mut enlarge = app_chord('=');
    enlarge.mods.alt = true;
    for _ in 0..5 {
        rt.key(enlarge.clone());
        step(rt);
    }
    let elements = rt.elements();
    let width = 1040.0 / rt.zoom();
    for key in [
        "show-notifications",
        "show-shortcuts",
        "toggle-sidebar",
        "toggle-inspector",
    ] {
        let control = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Missing window control {key}"))?;
        ensure!(
            control.rect[0] + control.rect[2] <= width - 5.0
                && control.visible[2] >= control.rect[2] - 1.0,
            "{key} clipped at 125% with a populated named profile: {:?}",
            control.rect
        );
        if key == "show-shortcuts" {
            ensure!(
                control.rect[2] < 36.0,
                "Narrow header kept the full shortcut caption"
            );
        }
        if key == "show-notifications" {
            ensure!(
                control.rect[2] <= 54.0
                    && control
                        .label
                        .as_deref()
                        .is_some_and(|label| label.starts_with("Notifications"))
                    && rt.find("notifications-glyph").is_some(),
                "The laptop toolbar should keep Notifications identifiable in a compact fixed-width control"
            );
        }
    }
    ensure!((rt.zoom() - 1.25).abs() < 0.001);
    wait(rt, |s| {
        !s.command.inspector()
            && s.terminal_size.0 >= 80
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target && frame.columns == s.terminal_size.0)
    })
    .context(
        "Command should give the selected Rex terminal at least 80 columns at 1040×640 and 125%",
    )?;
    ensure!(
        context_title(rt) && rt.find(&task_key).is_some(),
        "The compact layout hid the selected task"
    );
    const REQUESTS: &str = "terminal-task-requests";
    visible_controls(rt, &[REQUESTS, "terminal-task-title", "terminal-actions"])?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("3 requests")),
        "The terminal header should show the selected Codex task's request count"
    );
    let oldest = rt
        .state
        .attention
        .questions
        .iter()
        .filter(|q| q.target == target)
        .min_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)))
        .context("The selected task needs a pending request")?;
    let first_card = format!("question-card/{}", oldest.id);
    screenshot(rt, &dir.join("command-terminal-requests-125.png"))?;
    for keyboard in [false, true] {
        if keyboard {
            rt.update(|_, tx| tx.focus(REQUESTS, true));
            step(rt);
            rt.key(Key::Enter.into());
            step(rt);
        } else {
            tap(rt, REQUESTS)?;
        }
        ensure!(
            rt.state.command.inspector()
                && rt.find(REQUESTS).is_none()
                && rt.state.snapshot.selected.as_ref() == Some(&target)
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.focused && node.key.as_deref() == Some(&first_card)),
            "The terminal request control should reopen Activity on the selected task's oldest request"
        );
        tap(rt, "toggle-inspector")?;
    }
    println!("PASS the compact terminal header opens its exact request by click or Return");
    let agent_only = std::env::var_os("COLLIE_TEST_COMMAND_WIDTH").is_some();
    if agent_only {
        let inset = crate::APP_CHROME.titlebar_inset();
        rt.set_titlebar_inset(inset);
        step(rt);
        let width = rt.window_viewport().0 / rt.zoom();
        let reserved = inset / rt.zoom();
        let chrome = rt.elements();
        for key in [
            "workspace-tabs",
            "connection-details",
            "show-finder",
            "show-shortcuts",
            "show-notifications",
            "toggle-sidebar",
            "toggle-inspector",
        ] {
            let rect = chrome
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .context(key)?
                .rect;
            ensure!(
                rect[0] >= reserved - 1.0 && rect[0] + rect[2] <= width - 1.0,
                "{key} must fit beside the Mac window controls at the supported minimum size"
            );
        }
        screenshot(rt, &dir.join("command-laptop-with-titlebar-inset-125.png"))?;
        rt.set_titlebar_inset(0.0);
        step(rt);
        let layout = rt.elements();
        let top = |key: &str| {
            layout
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect[1])
        };
        ensure!(
            rt.find("terminal-tab-scroll/all-shells").is_none()
                && top("new-terminal").is_some()
                && top("new-terminal") == top("terminal-actions")
                && rt.state.terminal_size.1 >= 20,
            "An agent-only workspace should keep New Terminal in the active header and use the extra rows"
        );
    }
    screenshot(rt, &dir.join("command-populated-125.png"))?;
    let compact_sidebar = rt.find("sidebar-options").is_none();
    if compact_sidebar {
        rt.key(palette_chord());
        step(rt);
        rt.paste("group agents");
        step(rt);
        tap(rt, "palette-command/group-agents")?;
        rt.set_viewport((1360.0, 640.0), 1.0);
        step(rt);
    } else {
        tap_sidebar_option(rt, "group-agents")?;
    }
    // The sidebar regroups on the frame after the window resizes.
    step(rt);
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&target)
            && rt.elements().iter().any(|node| {
                node.text.as_deref() == Some("1 needs you")
                    && node.visible[2] >= node.rect[2] - 1.0
                    && node.visible[3] >= node.rect[3] - 1.0
            }),
        "Grouping by space should show how many tasks need you at laptop scale."
    );
    screenshot(rt, &dir.join("command-agents-by-space-125.png"))?;
    tap_sidebar_option(rt, "group-agents")?;
    if compact_sidebar {
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
    }
    let layout = rt.elements();
    let preview = layout
        .iter()
        .find(|item| item.key.as_deref() == Some(key.as_str()));
    ensure!(
        rt.find("terminal-actions").is_some() && rt.find("split-right").is_none(),
        "The compact layout should tuck away secondary terminal controls"
    );
    ensure!(
        preview.is_some_and(
            |item| item.text.as_deref() == Some("Approve Bash") && item.visible[2] >= 72.0
        ),
        "The compact layout should reserve room for the exact approval. Found {:?}",
        preview.map(|item| (&item.text, item.visible)),
    );
    let questions = format!("task-questions/{}", target.block);
    let oldest = rt
        .state
        .attention
        .questions
        .iter()
        .filter(|question| question.target == target && question.kind != "approval")
        .min_by_key(|question| question.created)
        .context("An ordinary request beside the approval")?;
    let first_question = format!("question-card/{}", oldest.id);
    visible_controls(rt, &[&questions, &key])
        .context("The question count and the approval preview should coexist at laptop scale")?;
    let selected = rt.state.snapshot.selected.clone();
    let focus = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.key)
    };
    for control in [&questions, &key] {
        rt.update(|_, tx| tx.focus(control, true));
        step(rt);
        rt.key(Key::Text("x".into()).into());
        step(rt);
        ensure!(
            rt.state.confirm_close.is_none() && focus(rt).as_deref() == Some(control.as_str()),
            "A focused request control must leave task actions to its parent row"
        );
        rt.key(Key::Left.into());
        step(rt);
        ensure!(
            focus(rt).as_deref() == Some(task_key.as_str()),
            "Left should return from the request control to its exact task row"
        );
        rt.update(|_, tx| tx.focus(control, true));
        step(rt);
        rt.key(Key::Down.into());
        step(rt);
        ensure!(
            focus(rt).is_some_and(|row| row.starts_with("block/") && row != task_key),
            "Down from a request control should move to the next task"
        );
        rt.update(|_, tx| tx.focus(control, true));
        step(rt);
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            focus(rt).as_deref() == Some("terminal") && rt.state.snapshot.selected == selected,
            "Escape should return from a request control to the same live terminal"
        );
    }
    println!("PASS sidebar request controls preserve arrow navigation, Escape, and exact actions");
    rt.update(|_, tx| tx.focus(&questions, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&first_question)),
        "The question mark should open the exact question in Activity even while approval is pending"
    );
    println!(
        "PASS a focused question mark opens its exact request beside a pending approval at 125%"
    );
    let card = format!("question-card/{id}");
    let exact_approval = |rt: &Runtime<State>| {
        rt.state.command.inspector()
            && rt.state.snapshot.selected.as_ref() == Some(&target)
            && rt
                .state
                .attention
                .questions
                .iter()
                .any(|item| item.id == id)
            && rt
                .elements()
                .iter()
                .any(|item| item.focused && item.key.as_deref() == Some(&card))
    };
    tap(rt, &key)?;
    ensure!(
        exact_approval(rt),
        "Clicking the approval preview should focus its pending request in the same terminal"
    );
    visible_controls(rt, &["attention-key-hints/escape"])
        .context("The narrow Activity footer should keep Escape visible")?;
    ensure!(
        rt.find("terminal-location").is_none() && context_title(rt),
        "The narrow agent header should give the task name priority over its folder"
    );
    let sibling = rt
        .state
        .attention
        .questions
        .iter()
        .find(|item| item.id != id && item.target == target && item.kind == "question")
        .context("A populated inspector needs a second request from the same agent")?
        .id
        .clone();
    let visible = |rt: &Runtime<State>, key: &str| {
        rt.elements().iter().any(|item| {
            item.key.as_deref() == Some(key) && item.visible[2] > 0.0 && item.visible[3] > 0.0
        })
    };
    ensure!(
        visible(rt, &format!("question-go/{id}"))
            && visible(rt, &format!("question-card/{sibling}"))
            && rt.find(&format!("question-go/{sibling}")).is_none()
            && rt.find(&format!("question-resolve/{sibling}")).is_none(),
        "A narrow Inspector should show other requests without repeating the expanded actions"
    );
    let sibling_card = format!("question-card/{sibling}");
    let sibling_preview = format!("question-preview/{sibling}");
    let category = format!("question-category/{id}");
    let body = format!("question-body/{id}");
    let go = format!("question-go/{id}");
    let dismiss = format!("question-resolve/{id}");
    visible_controls(rt, &[&category, &body, &go, &dismiss])?;
    let approval_layout = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .with_context(|| format!("Missing {key}"))
    };
    let request = approval_layout(rt, &body)?;
    let actions = approval_layout(rt, &go)?;
    ensure!(
        request[1] + request[3] <= actions[1]
            && (approval_layout(rt, &dismiss)?[1] - actions[1]).abs() <= 1.0,
        "The approval must be readable above a single line of actions at 125%"
    );
    let sibling_y = approval_layout(rt, &sibling_card)?[1];
    rt.update(|_, tx| tx.focus(&dismiss, true));
    step(rt);
    ensure!(
        focused(rt, &dismiss)
            && approval_layout(rt, &body)? == request
            && approval_layout(rt, &go)? == actions
            && approval_layout(rt, &sibling_card)?[1] == sibling_y,
        "Approval actions should keep the request and neighboring card in place when they get focus"
    );
    rt.update(|_, tx| tx.focus(&card, true));
    step(rt);
    visible_controls(rt, &["terminal-actions"])?;
    let layout = rt.elements();
    ensure!(
        !layout
            .iter()
            .any(|node| node.key.as_deref() == Some("agent-phase"))
            && layout.iter().any(|node| {
                node.key.as_deref() == Some("terminal-actions")
                    && node.label.as_deref() == Some("Show terminal actions")
            }),
        "The compact inspector should leave the request count to the sidebar and keep task actions"
    );
    screenshot(rt, &dir.join("command-compact-requests-125.png"))?;
    let timed_waits: Vec<_> = rt
        .state
        .attention
        .waits
        .iter()
        .filter(|wait| !wait.ready && wait.pr.is_none() && wait.until > 0)
        .filter_map(|wait| {
            let card = layout
                .iter()
                .find(|node| node.key.as_deref() == Some(&format!("wait-card/{}", wait.id)))?;
            let time = layout
                .iter()
                .find(|node| node.key.as_deref() == Some(&format!("wait-deadline/{}", wait.id)))?;
            Some((wait.target == target, time.rect[1] - card.rect[1]))
        })
        .collect();
    if timed_waits.iter().any(|(current, _)| *current)
        && timed_waits.iter().any(|(current, _)| !current)
    {
        ensure!(
            timed_waits.iter().all(|(_, offset)| *offset <= 15.0),
            "Both parked deadlines should sit beside their task titles at 125%: {timed_waits:?}"
        );
    }
    ensure!(
        layout
            .iter()
            .any(|node| { node.key.as_deref() == Some(&sibling_card) && node.rect[3] <= 36.0 })
            && layout.iter().any(|node| {
                node.key.as_deref() == Some(&sibling_preview)
                    && node.text.as_deref() == Some("Choose a fixture option?")
                    && node.visible[2] > 90.0
            }),
        "A short collapsed request should show its question in one compact row. Card and preview {:?}",
        layout
            .iter()
            .filter(|node| node
                .key
                .as_deref()
                .is_some_and(|key| { key == sibling_card || key == sibling_preview }))
            .map(|node| (node.text.as_deref(), node.rect, node.visible))
            .collect::<Vec<_>>()
    );
    ensure!(
        layout.iter().any(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("wait-deadline/"))
                && node
                    .text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("in "))
                && node
                    .help
                    .as_deref()
                    .is_some_and(|text| text.starts_with("Until "))
                && node.rect[2] > 24.0
                && node.visible[2] >= node.rect[2] - 1.0
        }),
        "A narrow Inspector should show a readable countdown and keep the exact wall-clock deadline"
    );
    rt.set_touch_controls(true);
    step(rt);
    for key in [&go, &dismiss, &sibling_card] {
        let bounds = approval_layout(rt, key)?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key}: {bounds:?}");
    }
    let needed = rune::text::measure("Agents", &[], crate::ui::font(12.0, 650.0), None).0;
    ensure!(
        rt.elements().iter().any(|node| node.path.contains("attention-heading/")
            && node.text.as_deref() == Some("Agents") && node.visible[2] + 1.0 >= needed),
        "The compact touch inspector should fit its Agents heading"
    );
    screenshot(rt, &dir.join("command-touch-requests-125.png"))?;
    rt.set_touch_controls(false);
    step(rt);
    tap(rt, &format!("question-card/{sibling}"))?;
    ensure!(
        visible(rt, &format!("question-go/{sibling}"))
            && rt.find(&format!("question-go/{id}")).is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&target),
        "Choosing the other request should move its actions into view and keep the same terminal"
    );
    tap(rt, &key)?;
    ensure!(exact_approval(rt));
    screenshot(rt, &dir.join("command-laptop-approval-preview-open.png"))?;
    let terminal_rect = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|node| node.key.as_deref() == Some("terminal-viewport"))
            .map(|node| node.rect)
    };
    let before_actions = terminal_rect(rt);
    tap(rt, "terminal-actions")?;
    ensure!(
        rt.find("terminal-action-directory").is_some()
            && terminal_rect(rt) == before_actions
            && rt.state.snapshot.selected.as_ref() == Some(&target),
        "The Actions popup should show the current folder without moving the terminal"
    );
    screenshot(rt, &dir.join("command-laptop-terminal-directory.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "toggle-inspector")?;
    rt.update(|_, tx| tx.focus(&key, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        exact_approval(rt),
        "Return on the focused approval preview should open the same pending request"
    );
    tap(rt, "toggle-inspector")?;
    rt.update(|_, tx| tx.focus(&task_key, true));
    step(rt);
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        exact_approval(rt),
        "A on the task row should open its exact pending request"
    );
    rt.update(|_, tx| {
        tx.scroll_into_view_in("inspector-activity-scroll", "inspector-active-terminal")
    });
    step(rt);
    visible_controls(rt, &["inspector-active-title", "terminal-actions"])?;
    screenshot(rt, &dir.join("command-compact-agent-status-125.png"))?;
    tap(rt, "attention-current")?;
    visible_controls(
        rt,
        &["attention-all", "attention-current", "terminal-actions"],
    )?;
    screenshot(rt, &dir.join("command-compact-this-task-header-125.png"))?;
    tap(rt, "attention-all")?;
    tap(rt, "toggle-inspector")?;
    rt.set_viewport((1280.0, 800.0), 1.0);
    wait(rt, |s| {
        !s.command.inspector()
            && s.terminal_size.0 > 90
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == target && frame.columns == s.terminal_size.0)
    })?;
    screenshot(rt, &dir.join("command-populated-wide-laptop-125.png"))?;
    visible_controls(
        rt,
        &["show-notifications", "show-shortcuts", "toggle-inspector"],
    )?;
    let notice = rt
        .state
        .attention
        .notifications
        .iter()
        .find(|notification| notification.question.as_deref() == Some(id))
        .context("The selected approval should be reachable from Notifications")?
        .id
        .clone();
    tap(rt, "show-notifications")?;
    tap(rt, &format!("notification-agent/{notice}"))?;
    let card = format!("question-card/{id}");
    ensure!(
        rt.state.command.inspector()
            && rt.state.snapshot.selected.as_ref() == Some(&target)
            && rt
                .elements()
                .iter()
                .any(|item| item.focused && item.key.as_deref() == Some(&card)),
        "Opening the approval should reveal and focus its exact inspector card"
    );
    step(rt);
    ensure!(
        heading_tone(rt, "From agents", true),
        "The Activity heading did not follow keyboard focus to the exact approval. Heading focus {:?}",
        rt.state.heading_focus,
    );
    let nested = format!("question-go/{id}");
    rt.update(|_, tx| tx.focus(&nested, true));
    step(rt);
    step(rt);
    ensure!(
        heading_tone(rt, "From agents", true),
        "The Activity heading lost focus when a nested approval control received it"
    );
    screenshot(rt, &dir.join("command-approval-keyboard-heading.png"))?;
    visible_controls(rt, &["terminal-actions", "inspector-panel-picker"])?;
    tap(rt, "terminal-actions")?;
    ensure!(
        [
            ("close-terminal", "Archive task…"),
            ("inspector-panel-picker", "Choose inspector panel")
        ]
        .into_iter()
        .all(|(key, label)| rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(key) && node.label.as_deref() == Some(label)
        })),
        "Command should distinguish archiving the current task from opening archived conversations at 125%"
    );
    tap(rt, "terminal-actions")?;
    let reported = rt
        .state
        .snapshot
        .frame
        .as_ref()
        .map(|frame| frame.contents());
    let focused_key = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.key)
    };
    rt.update(|_, tx| tx.focus(&card, true));
    step(rt);
    for scope in ["attention-current", "attention-all"] {
        rt.key(Key::Text("a".into()).into());
        step(rt);
        ensure!(
            focused_key(rt).as_deref() == Some(scope),
            "Activity could not switch to {scope} from the keyboard"
        );
    }
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused_key(rt)
            .as_deref()
            .is_some_and(|key| key.starts_with("question-card/")),
        "Down from Activity scope did not reach the first request"
    );
    rt.key(Key::Text("a".into()).into());
    step(rt);
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        focused_key(rt)
            .as_deref()
            .is_some_and(|key| key.starts_with("question-card/")),
        "J from Activity scope did not reach the first request"
    );
    rt.key(Key::Text("a".into()).into());
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        command_exit_focus(rt, rt.state.command.sidebar_visible())
            && rt.state.snapshot.selected.as_ref() == Some(&target)
            && rt
                .state
                .snapshot
                .frame
                .as_ref()
                .map(|frame| frame.contents())
                == reported,
        "Escape from Activity scope did not return to Command without sending terminal input"
    );
    open_question_card(rt, id)?;
    tap(rt, "terminal")?;
    step(rt);
    ensure!(
        heading_tone(rt, "From agents", false),
        "The Activity heading retained its focus color while typing in the terminal"
    );
    ensure!(
        visible(rt, &format!("question-card/{sibling}"))
            && rt.find(&format!("question-go/{sibling}")).is_none()
            && visible(rt, &format!("question-go/{id}")),
        "All tasks should keep the other requests concise even when the inspector has more width"
    );
    let action_key = format!("question-actions/{id}");
    let action_layout = |rt: &Runtime<State>| {
        rt.presented(&action_key)
            .context("Approval actions below the expanded request")
    };
    let before_actions = action_layout(rt)?;
    ensure!(before_actions.1 > 0.99);
    let ([card_x, card_y, _, card_height], _) =
        rt.presented(&card).context("Expanded approval card")?;
    rt.pointer_move(card_x + 8.0, card_y + card_height / 2.0);
    rt.frame(1.0 / 120.0);
    ensure!(
        action_layout(rt)? == before_actions,
        "Hovering an expanded request should keep its actions in place"
    );
    let ([terminal_x, terminal_y, terminal_width, terminal_height], _) =
        rt.presented("terminal").context("Command terminal")?;
    rt.pointer_move(
        terminal_x + terminal_width / 2.0,
        terminal_y + terminal_height / 2.0,
    );
    rt.frame(1.0 / 120.0);
    ensure!(
        action_layout(rt)? == before_actions,
        "Moving away should keep the same expanded actions and timestamp visible"
    );
    screenshot(rt, &dir.join("command-populated-125-approval.png"))?;
    tap(rt, "toggle-inspector")?;
    ensure!(
        !rt.state.command.inspector(),
        "The toolbar did not hide the inspector after opening an approval from Notifications"
    );
    if agent_only {
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
        tap(rt, "show-shortcuts")?;
        tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        tap(rt, "close-shortcuts")?;
        tap(rt, "terminal")?;
        let chrome = |rt: &Runtime<State>| {
            let nodes = rt.elements();
            [
                "connection-details",
                "show-finder",
                "show-shortcuts",
                "show-notifications",
                "toggle-sidebar",
                "toggle-inspector",
            ]
            .into_iter()
            .map(|key| {
                nodes
                    .iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .map(|node| node.rect)
            })
            .collect::<Vec<_>>()
        };
        let positions = chrome(rt);
        rt.key(terminal_prefix_chord());
        rt.key(Key::Text("q".into()).into());
        step(rt);
        ensure!(
            chrome(rt) == positions
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("navigation-feedback")
                        && node.visible[2] >= 200.0
                        && node.visible[1] >= 43.0
                        && node
                            .text
                            .as_deref()
                            .is_some_and(|text| text.contains("Ctrl-A then ?"))
                }),
            "A rejected Ctrl-A shortcut should show a readable explanation without moving the app controls"
        );
        screenshot(rt, &dir.join("command-laptop-fixed-status.png"))?;
        rt.set_viewport((1280.0, 800.0), 1.0);
        step(rt);
    }
    let other = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.target != target && agent.archived_at.is_none())
        .context("The populated Command fixture needs a second live agent")?
        .target
        .clone();
    for (terminal, marker) in [
        (&target, "LAPTOP_CODEX_INPUT"),
        (&other, "LAPTOP_CLAUDE_INPUT"),
    ] {
        tap(rt, &format!("block/{}", terminal.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == terminal)
        })?;
        rt.paste(marker);
        step(rt);
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            !s.command.inspector()
                && s.snapshot.frame.as_ref().is_some_and(|frame| {
                    &frame.target == terminal && frame.contents().contains(marker)
                })
        })
        .with_context(|| {
            format!(
                "The compact terminal did not accept {marker} (inspector {}, target {:?}, focus {:?}, input error {:?})",
                rt.state.command.inspector(),
                rt.state.snapshot.selected.as_ref().map(|target| &target.block),
                rt.elements().into_iter().find(|node| node.focused).and_then(|node| node.key),
                rt.state.snapshot.terminal_error,
            )
        })?;
    }
    let mut reset = app_chord('0');
    reset.mods.alt = true;
    rt.key(reset);
    step(rt);
    if agent_only {
        let agent = rt
            .state
            .snapshot
            .selected
            .clone()
            .context("Selected agent")?;
        tap(rt, "new-terminal")?;
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target.session == agent.session && frame.target.block != agent.block
            })
        })
        .context("New Terminal in the active header did not open a shell in this space")?;
        let shell = rt
            .state
            .snapshot
            .selected
            .as_ref()
            .context("New shell target")?;
        ensure!(
            rt.find(&format!("terminal-tab/{}", shell.block)).is_some(),
            "The first shell in an agent-only workspace should restore its tab strip"
        );
    }
    println!(
        "PASS Command prioritizes requests in Activity and leaves at least 80 columns for the same live terminals at laptop widths"
    );
    Ok(())
}

fn prove_attention_options(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let ids: std::collections::HashMap<String, String> = serde_json::from_str(fixture)?;
    let (manual, claude, codex) = (&ids["manual"], &ids["claude"], &ids["codex"]);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    let card = |id: &str| format!("question-card/{id}");
    let option = |id| format!("question-option/{id}/0/0");
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.focused)
            .and_then(|entry| entry.key)
    };
    let show = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
        rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", key));
        step(rt);
        tap(rt, key)
    };
    wait(rt, |s| {
        s.snapshot.frame.is_some()
            && [manual, claude, codex].iter().all(|id| {
                s.attention
                    .questions
                    .iter()
                    .any(|item| &item.id == *id && item.details.is_some())
            })
    })?;
    let target = |id: &str, rt: &Runtime<State>| {
        rt.state
            .attention
            .questions
            .iter()
            .find(|q| q.id == id)
            .map(|q| q.target.clone())
            .context("Missing question target")
    };
    let (first_target, second_target) = (target(manual, rt)?, target(codex, rt)?);
    open_question_card(rt, manual)?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == first_target)
    })?;
    show(rt, "attention-current")?;
    ensure!(
        rt.find(&option(manual)).is_some()
            && rt.find(&option(claude)).is_some()
            && rt.find(&card(codex)).is_none(),
        "This task must show this provider's questions and hide the other task"
    );
    let task_key = format!("block/{}", first_target.block);
    let elements = rt.elements();
    let task = elements
        .iter()
        .find(|entry| entry.key.as_deref() == Some(&task_key))
        .context("The question's task is missing from Command")?;
    ensure!(
        task.help
            .as_deref()
            .is_some_and(|help| help.contains("2 questions"))
            && elements
                .iter()
                .any(|entry| entry.path.starts_with(&task.path)
                    && entry.text.as_deref() == Some("? 2")
                    && entry
                        .label
                        .as_deref()
                        .is_some_and(|label| label.contains("2 questions"))
                    && entry.visible[2] > 0.0),
        "Command did not show the selected agent's unresolved question count",
    );
    let oldest = rt
        .state
        .attention
        .questions
        .iter()
        .filter(|question| question.target == first_target)
        .min_by_key(|question| question.created)
        .context("No pending request to open from the count")?;
    let oldest_key = card(&oldest.id);
    tap(rt, &format!("task-questions/{}", first_target.block))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&oldest_key))
            && rt.state.snapshot.selected.as_ref() == Some(&first_target),
        "The request count should open the oldest request from the same task"
    );
    rt.update(|_, tx| tx.focus_when_shown(&task_key, true));
    step(rt);
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(&oldest_key),
        "A from the task row should open the same request as its count"
    );
    let manual_key = card(manual);
    rt.update(|_, tx| tx.focus_when_shown(&manual_key, true));
    step(rt);
    rt.key(Key::Text("y".into()).into());
    step(rt);
    let expected_manual = [
        "How should we release?",
        "",
        "The staged route can be reverted.",
        "",
        "- canary (recommended) - Release at 5% first",
        "- all - Release to everyone",
    ]
    .join("\n");
    ensure!(
        clipboard.text().as_deref() == Some(&expected_manual),
        "Copy should include the exact context and recommendation for a handwritten ask"
    );
    visible_controls(rt, &[&format!("question-advice/{claude}/0/0")])
        .context("The recommendation should fit inside the request beside the option")?;
    screenshot(rt, &dir.join("command-task-questions.png"))?;
    tap(rt, "toggle-inspector")?;
    ensure!(
        rt.find("agent-inspector").is_none(),
        "Closing Inspector did not hide it"
    );
    tap(rt, "toggle-inspector")?;
    show(rt, "attention-all")?;
    ensure!(
        rt.find(&card(codex)).is_some()
            && rt.find(&option(codex)).is_none()
            && rt.find(&format!("question-origin/{codex}")).is_some()
            && rt.find(&format!("question-go/{codex}")).is_none()
            && rt.find(&format!("question-resolve/{codex}")).is_none(),
        "All tasks should show the other card's summary"
    );
    let first_key = card(manual);
    rt.update(|_, tx| {
        tx.scroll_into_view_in("inspector-activity-scroll", &first_key);
        tx.focus_when_shown(&first_key, true);
    });
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt).as_deref() == Some(card(codex).as_str())
            && rt.find(&option(codex)).is_some()
            && rt.find(&format!("question-origin/{codex}")).is_some()
            && rt.find(&format!("question-go/{codex}")).is_some()
            && rt.find(&option(manual)).is_none()
            && rt.find(&option(claude)).is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&first_target),
        "Down should expand the next oldest question while keeping the current terminal"
    );
    rt.key(Key::Text("y".into()).into());
    step(rt);
    screenshot(rt, &dir.join("command-cross-task-preview.png"))?;
    let copied = clipboard.text().context("Copy the focused Codex request")?;
    let expected = [
        "Codex deployment strategy?",
        "- Canary (recommended) - Send five percent first.",
        "- Everyone - Release all at once.",
        "",
        "Codex deployment schedule?",
        "- Morning - During the support team's shift.",
    ]
    .join("\n");
    ensure!(
        copied.as_str() == expected.as_str(),
        "The copied request lost context or included another task: {copied:?}"
    );
    ensure!(
        focused(rt).as_deref() == Some(card(codex).as_str())
            && rt.state.snapshot.selected.as_ref() == Some(&first_target)
            && rt
                .state
                .attention
                .questions
                .iter()
                .any(|question| &question.id == codex),
        "Copy should leave the original terminal and request focus unchanged"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == second_target)
    })
    .context("Enter from the Codex question did not open its terminal")?;
    ensure!(
        focused(rt).as_deref() == Some(card(codex).as_str()),
        "Showing a task from a question must keep keyboard focus in the inspector"
    );
    show(rt, &format!("question-reply/{codex}"))?;
    ensure!(focused(rt).as_deref() == Some("attention-response"), "Reply should focus the draft");
    rt.paste("Ready for the canary.");
    step(rt);
    ensure!(rt.state.compact_drafts.get(&second_target).is_some_and(|draft| draft.text == "Ready for the canary."),
        "Reply edited a different terminal");
    screenshot(rt, &dir.join("command-quick-response.png"))?;
    tap(rt, "attention-send")?;
    wait(rt, |s| s.compact_drafts.get(&second_target).is_some_and(|draft|draft.text.is_empty()))
        .context("The exact fixture terminal must acknowledge the reply")?;
    ensure!(rt.state.attention.questions.iter().any(|q| &q.id == codex),
        "Sending a response must not resolve a request");
    tap(rt, "attention-reply-close")?;
    rt.key(Key::Text("x".into()).into());
    wait(rt, |s| {
        s.attention.questions.iter().all(|item| &item.id != codex)
    })
    .context("X from the Codex question did not resolve it on HQ")?;
    ensure!(
        focused(rt).as_deref() == Some(card(claude).as_str()),
        "Resolving an ask should move focus to the next oldest question"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt).is_some_and(|key| key.starts_with("block/") || key.starts_with("space/")),
        "Escape should return the keyboard to the Command sidebar"
    );
    println!(
        "PASS: Command scopes agent questions, expands related choices, and navigates or resolves them from the keyboard"
    );
    Ok(())
}

fn prove_attention(rt: &mut Runtime<State>, dir: &Path, first: &str, second: &str) -> Result<()> {
    wait(rt, |s| {
        s.attention.questions.len() == 2
            && [first, second].iter().all(|id| {
                s.attention.questions.iter().any(|q| {
                    &q.id == id
                        && s.snapshot.sessions.iter().any(|session| {
                            session.session_id == q.target.session
                                && session
                                    .blocks
                                    .iter()
                                    .any(|block| block.block_id == q.target.block)
                        })
                })
            })
    })
    .context("Waiting for the two questions written while Collie was closed")?;
    for id in [second, first] {
        let address = rt
            .state
            .attention
            .questions
            .iter()
            .find(|q| q.id == id)
            .context("Fixture question missing")?
            .target
            .clone();
        open_question_card(rt, id)?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == address)
        })
        .context("Question opened the wrong Rex terminal")?;
    }
    screenshot(rt, &dir.join("command.png"))?;
    tap(rt, "terminal")?;
    wait(rt, |s| s.snapshot.interactive)?;
    command(rt, "printf 'HQ_%s\\n' 'REPLY'")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("HQ_REPLY"))
    })?;
    tap(rt, &format!("question-resolve/{first}"))?;
    wait(rt, |s| {
        s.attention.questions.len() == 1 && s.attention.questions[0].id == second
    })
    .context("Resolving a question changed the wrong entry")?;
    println!("PASS: durable questions, jump-to-origin, live reply, and independent resolution");
    Ok(())
}
