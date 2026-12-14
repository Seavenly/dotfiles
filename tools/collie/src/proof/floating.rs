use super::{app_chord, screenshot, step, tap, wait};
use anyhow::{Context, Result, ensure};
use collie::{
    backend::{Backend, Target},
    terminal_screen::TerminalFrame,
};
use rune::Runtime;
use serde::Deserialize;
use serde_json::json;
use std::{path::Path, process::Command};

use crate::State;

mod geometry;

#[derive(Deserialize)]
struct Fixture {
    session: String,
    tiled: String,
    scratch: Option<String>,
    other_space: Option<Target>,
    layer: String,
    blocks: [String; 2],
    back: String,
    hidden: String,
    hidden_block: Option<String>,
    #[serde(default)]
    controls: bool,
    #[serde(default, rename = "move")]
    move_pane: bool,
    #[serde(default)]
    geometry: bool,
    #[serde(default)]
    navigation: bool,
    #[serde(default)]
    cursor_proof: bool,
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let target = |block: &str| Target {
        session: fixture.session.clone(),
        block: block.to_owned(),
    };
    let tiled = target(&fixture.tiled);
    let floating = target(&fixture.blocks[0]);
    let passive = target(&fixture.blocks[1]);
    let floating_layer = format!("floating-layer/{}", fixture.layer);
    let rear_layer = format!("floating-layer/{}", fixture.back);
    let hidden_layer = format!("floating-layer/{}", fixture.hidden);
    let live = |s: &State, target: &Target, marker: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame_matches(frame, target, marker))
    };
    wait(rt, |s| crate::ui::terminal_for(s, &tiled).is_some())?;
    rt.update(|s, tx| s.open_terminal(&tiled, tx));
    wait(rt, |s| live(s, &tiled, "BUILD_PANE_READY"))?;
    let bounds = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .with_context(|| format!("The Rex pane layout is missing {key}"))
    };
    let check_position = |rt: &Runtime<State>| -> Result<()> {
        let outer = bounds(rt, "rex-window-panes")?;
        let sheet = bounds(rt, &floating_layer)?;
        let expected = [
            outer[0] + outer[2] * 0.16,
            outer[1] + outer[3] * 0.18,
            outer[2] * 0.60,
            outer[3] * 0.59,
        ];
        ensure!(
            sheet
                .iter()
                .zip(expected)
                .all(|(shown, expected)| (*shown - expected).abs() < 1.0),
            "Floating bounds should track the server fractions after resize, got {sheet:?}, expected {expected:?}"
        );
        Ok(())
    };
    check_position(rt)?;
    ensure!(
        rt.find(&rear_layer).is_some() && rt.find(&hidden_layer).is_none(),
        "Collie should render both visible layers and leave the minimized layer hidden"
    );
    wait(rt, |s| {
        s.snapshot.split_panes.get(&passive).is_some_and(|output| {
            output
                .as_ref()
                .is_ok_and(|frame| frame_matches(frame, &passive, "FLOAT_BOTTOM_READY"))
        })
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut peer = runtime.block_on(Backend::connect(&socket))?;
    runtime.block_on(peer.take_size(&floating, 141, 45))?;
    crate::proof::return_on(rt, &format!("split-focus/{}", floating.block))?;
    wait(rt, |s| {
        live(s, &floating, "FLOAT_TOP_READY") && s.snapshot.terminal_owned_elsewhere
    })?;
    rt.paste("FLOAT_INPUT_EXACT");
    wait(rt, |s| live(s, &floating, "FLOAT_INPUT_EXACT"))?;
    let checked = runtime.block_on(peer.capture(&floating))?;
    ensure!(
        checked.columns == 141 && checked.rows == 45,
        "Selecting the floating pane changed its remote shared grid"
    );
    runtime.block_on(peer.release())?;
    ensure!(
        rt.state
            .snapshot
            .split_panes
            .get(&tiled)
            .is_none_or(|output| {
                output
                    .as_ref()
                    .is_ok_and(|frame| !frame.contents().contains("FLOAT_INPUT_EXACT"))
            }),
        "Floating input reached the tiled terminal"
    );
    let split = owner_window(&rt.state, &floating)
        .and_then(|window| window.visible_layout_for(&floating.block)?.split.as_ref())
        .context("Missing the floating layer's internal split")?;
    let (x, y) = rt
        .find(&format!("resize-split/{}", split.split_id))
        .context("Missing floating divider")?;
    crate::proof::drag_terminal(rt, (x, y), (x, y + 22.0));
    wait(rt, |s| {
        owner_window(s, &floating).is_some_and(|window| {
            window
                .visible_layout_for(&floating.block)
                .and_then(|layout| layout.split.as_ref())
                .is_some_and(|split| split.ratio > 0.46)
                && window
                    .tiled()
                    .and_then(|layout| layout.split.as_ref())
                    .is_some_and(|split| (split.ratio - 0.58).abs() < 0.001)
        })
    })
    .context("The floating divider did not resize only its own split")?;
    screenshot(rt, &dir.join("rex-floating-layers.png"))?;
    if fixture.cursor_proof {
        super::assert_active_pane_caret(rt, &floating.block)?;
    }
    tap(rt, &format!("split-focus/{}", tiled.block))?;
    wait(rt, |s| live(s, &tiled, "BUILD_PANE_READY")).context(
        "Clicking the uncovered tiled header should pass through the floating placement",
    )?;
    if fixture.cursor_proof {
        super::assert_active_pane_caret(rt, &tiled.block)?;
        println!("PASS the cursor follows the only input pane across tiled and floating layers");
    }
    tap(rt, &format!("split-focus/{}", floating.block))?;
    wait(rt, |s| live(s, &floating, "FLOAT_INPUT_EXACT"))?;
    super::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    check_position(rt)?;
    if fixture.navigation {
        let right = owner_window(&rt.state, &floating)
            .and_then(|window| window.tiled())
            .and_then(|layout| {
                layout
                    .panes()
                    .into_iter()
                    .find(|(id, _)| *id != fixture.tiled)
                    .map(|(id, _)| target(id))
            })
            .context("Tiled logs pane")?;
        prove_navigation(rt, dir, &floating, &passive, &tiled, &right)?;
    }
    let mut zoom = app_chord('\r');
    zoom.key = rune::Key::Enter;
    zoom.mods.alt = true;
    rt.key(zoom.clone());
    step(rt);
    ensure!(
        rt.find(&floating_layer).is_none()
            && rt.state.snapshot.selected.as_ref() == Some(&floating),
        "Zoom should keep the selected floating pane and hide the surrounding layout"
    );
    rt.key(zoom);
    step(rt);
    check_position(rt)?;
    set_layer(&socket, &fixture, "minimized")?;
    wait(rt, |s| live(s, &tiled, "BUILD_PANE_READY"))
        .context("Minimizing the active layer should return to a visible tiled terminal")?;
    ensure!(
        rt.find(&floating_layer).is_none()
            && crate::ui::terminal_for(&rt.state, &floating).is_some(),
        "Minimizing should hide the layer without closing its programs"
    );
    set_layer(&socket, &fixture, "normal")?;
    wait(rt, |s| {
        s.snapshot.split_panes.get(&floating).is_some_and(|output| {
            output
                .as_ref()
                .is_ok_and(|frame| frame_matches(frame, &floating, "FLOAT_INPUT_EXACT"))
        })
    })?;
    check_position(rt)?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&tiled),
        "Restoring a layer displaced the focused tiled terminal"
    );
    screenshot(rt, &dir.join("rex-floating-layers-125.png"))?;
    if let Some(scratch) = fixture.scratch.as_deref() {
        prove_minimized_navigation(rt, dir, &fixture, &socket, &tiled, &floating, scratch)?;
        let hidden = target(
            fixture
                .hidden_block
                .as_deref()
                .context("Minimized fixture pane")?,
        );
        let other = fixture
            .other_space
            .as_ref()
            .context("Separate fixture space")?;
        tap(rt, &format!("space/{}", other.session))?;
        wait(rt, |s| live(s, other, "OTHER_SPACE_READY"))?;
        tap(rt, "show-finder")?;
        rt.paste("Minimized shell");
        step(rt);
        rt.key(rune::Key::Enter.into());
        step(rt);
        wait(rt, |s| live(s, &hidden, "FLOAT_HIDDEN_READY"))
            .context("Finder should restore the exact minimized terminal from another space")?;
        rt.paste("RESTORED_FROM_FINDER");
        wait(rt, |s| live(s, &hidden, "RESTORED_FROM_FINDER"))?;
        runtime.block_on(peer.attach(&other.session))?;
        let previous = runtime.block_on(peer.capture(other))?;
        ensure!(
            !previous
                .parse()
                .screen()
                .contents()
                .contains("RESTORED_FROM_FINDER"),
            "The old space received input after restoring a pane"
        );
        screenshot(rt, &dir.join("rex-opened-minimized-from-finder.png"))?;
        println!("PASS Finder restores and focuses the exact minimized Rex pane in another space");
        tap(rt, &format!("space/{}", other.session))?;
        wait(rt, |s| live(s, other, "OTHER_SPACE_READY"))?;
        set_layer_state(&socket, &fixture.session, &fixture.hidden, "minimized")?;
        wait(rt, |s| {
            owner_window(s, &tiled).is_some_and(|window| window.minimized(&hidden.block))
        })?;
        tap(rt, "show-finder")?;
        rt.paste("Minimized shell");
        step(rt);
        rt.key(rune::Key::Enter.into());
        rt.frame(0.0);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("restore-requested-pane") && node.focused),
            "A pending exact restore should take focus away from the previous terminal."
        );
        let (x, y) = rt.find("terminal").context("Scratch terminal")?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.paste("KEPT_INPUT_IN_OTHER");
        rt.frame(0.0);
        wait(rt, |s| live(s, other, "KEPT_INPUT_IN_OTHER") && owner_window(s, &hidden).is_some())
            .context("An explicit refocus should keep input in the original space while Rex restores the pane")?;
        runtime.block_on(peer.attach(&hidden.session))?;
        let restored = runtime.block_on(peer.capture(&hidden))?;
        ensure!(
            !restored
                .parse()
                .screen()
                .contents()
                .contains("KEPT_INPUT_IN_OTHER"),
            "The restored pane received input from the terminal that kept focus."
        );
        println!(
            "PASS refocusing the original terminal during a pane restore preserves the original input route"
        );
    }
    if fixture.geometry {
        runtime.block_on(peer.take_size(&floating, 141, 45))?;
        tap(rt, &format!("split-focus/{}", floating.block))?;
        wait(rt, |s| {
            live(s, &floating, "FLOAT_INPUT_EXACT") && s.snapshot.terminal_owned_elsewhere
        })?;
        geometry::run(rt, dir, &fixture, &floating, (&runtime, &mut peer))?;
        let checked = runtime.block_on(peer.capture(&floating))?;
        ensure!(
            checked.columns == 141 && checked.rows == 45,
            "Moving or resizing the floating pane changed another client's grid"
        );
    }
    if fixture.controls {
        let hidden = target(
            fixture
                .hidden_block
                .as_deref()
                .context("Missing minimized test terminal")?,
        );
        crate::proof::return_on(rt, "terminal-actions")?;
        ensure!(
            crate::proof::focused(rt, "split-right"),
            "Return on Actions should focus the first safe action"
        );
        crate::proof::return_on(rt, "pane-zoom")?;
        wait(rt, |s| s.snapshot.split_panes.is_empty())?;
        crate::proof::return_on(rt, "pane-zoom")?;
        wait(rt, |s| {
            live(s, &tiled, "BUILD_PANE_READY") && !s.snapshot.split_panes.is_empty()
        })?;
        ensure!(
            crate::proof::focused(rt, "terminal"),
            "Show panes should restore typing focus"
        );
        crate::proof::return_on(rt, "terminal-floating-panes")?;
        let restore = format!("restore-floating/{}", fixture.hidden);
        crate::proof::visible_controls(rt, &[&restore])?;
        screenshot(rt, &dir.join("floating-pane-menu-125.png"))?;
        rt.key(rune::Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("floating-pane-menu").is_none()
                && rt.state.snapshot.selected.as_ref() == Some(&tiled)
                && rt.find(&hidden_layer).is_none(),
            "Escape should leave the layer minimized and keep the terminal"
        );
        rt.key(rune::Key::Enter.into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(&restore) && node.focused),
            "Opening the Panes menu from the keyboard should focus its first action"
        );
        rt.key(rune::Key::Enter.into());
        wait(rt, |s| live(s, &hidden, "FLOAT_HIDDEN_READY"))
            .context("Restore did not focus the exact minimized Rex terminal")?;
        rt.paste("RESTORED_FLOATING_INPUT");
        wait(rt, |s| live(s, &hidden, "RESTORED_FLOATING_INPUT"))?;
        crate::proof::return_on(rt, "terminal-floating-panes")?;
        crate::proof::return_on(rt, &format!("minimize-floating/{}", fixture.hidden))?;
        wait(rt, |s| {
            s.snapshot
                .selected
                .as_ref()
                .is_some_and(|selected| selected != &hidden)
                && crate::ui::terminal_for(s, &hidden).is_some()
                && s.snapshot
                    .sessions
                    .iter()
                    .flat_map(|session| &session.windows)
                    .any(|window| window.minimized(&hidden.block))
        })?;
        ensure!(
            rt.find(&hidden_layer).is_none(),
            "A minimized layer stayed on screen"
        );
        let wide = rt.window_viewport();
        rt.set_viewport((256.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        wait(rt, crate::command_ui::terminal_tools::layout_in_menu)?;
        step(rt);
        ensure!(rt.find("terminal-floating-panes").is_none());
        tap(rt, "terminal-actions")?;
        rt.key(rune::Key::Home.into());
        for _ in 0..12 {
            if super::focused(rt, &restore) {
                break;
            }
            rt.key(rune::Key::Down.into());
            step(rt);
        }
        ensure!(
            super::focused(rt, &restore),
            "Reach Restore pane from Terminal actions"
        );
        let [x, y, w, h] = bounds(rt, &restore)?.map(|dimension| dimension * rt.zoom());
        ensure!(
            x >= 0.0 && y >= 0.0 && x + w <= 256.5 && y + h <= 180.5,
            "Restore pane crosses the folded display: [{x}, {y}, {w}, {h}]"
        );
        screenshot(rt, &dir.join("floating-pane-restore-folded.png"))?;
        tap(rt, &restore)?;
        wait(rt, |s| live(s, &hidden, "RESTORED_FLOATING_INPUT"))?;
        ensure!(rt.find("terminal-action-strip").is_none());
        rt.set_keyboard_inset(0.0);
        rt.set_viewport(wide, 1.0);
        step(rt);
        println!(
            "PASS Return opens Actions and Panes, zooms, restores and minimizes the exact live layer"
        );
        if fixture.move_pane {
            prove_move(rt, dir, &hidden, &tiled)?;
        }
    }
    println!(
        "PASS Collie follows Rex floating bounds, shared input, internal split resize, zoom, minimize and restore"
    );
    Ok(())
}

fn prove_minimized_navigation(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &Fixture,
    socket: &str,
    tiled: &Target,
    floating: &Target,
    scratch: &str,
) -> Result<()> {
    let window = owner_window(&rt.state, tiled)
        .context("Missing split window")?
        .window_id
        .clone();
    let other = fixture
        .other_space
        .as_ref()
        .context("Missing separate scratch space")?;
    for (route, away, away_block, back, marker) in [
        (
            "tab",
            format!("terminal-tab/{scratch}"),
            scratch,
            format!("terminal-window/{window}"),
            "FIRST_KEY_FROM_TAB",
        ),
        (
            "space",
            format!("space/{}", other.session),
            other.block.as_str(),
            format!("space/{}", fixture.session),
            "FIRST_KEY_FROM_SPACE",
        ),
    ] {
        tap(rt, &format!("split-focus/{}", floating.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == floating)
        })?;
        tap(rt, &away)?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.block == away_block)
        })?;
        set_layer(socket, fixture, "minimized")?;
        wait(rt, |s| {
            owner_window(s, tiled).is_some_and(|window| window.minimized(&floating.block))
        })?;
        let (x, y) = rt.find(&back).with_context(|| format!("Group {route}"))?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(tiled),
            "Returning via the {route} should immediately select the most recent visible pane. Selected {:?}",
            rt.state
                .snapshot
                .selected
                .as_ref()
                .map(|target| &target.block)
        );
        rt.paste(marker);
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| {
                &frame.target == tiled && frame.contents().replace('\n', "").contains(marker)
            })
        })?;
        screenshot(
            rt,
            &dir.join(format!("rex-floating-return-via-{route}.png")),
        )?;
        set_layer(socket, fixture, "normal")?;
        wait(rt, |s| {
            s.snapshot.split_panes.get(floating).is_some_and(|output| {
                output.as_ref().is_ok_and(|frame| {
                    frame_matches(frame, floating, "FLOAT_INPUT_EXACT")
                        && !frame.contents().contains(marker)
                })
            })
        })?;
        println!(
            "PASS returning via the Rex {route} skips a remotely minimized pane before routing input"
        );
    }
    Ok(())
}

fn prove_navigation(
    rt: &mut Runtime<State>,
    dir: &Path,
    floating: &Target,
    passive: &Target,
    tiled: &Target,
    right: &Target,
) -> Result<()> {
    use rune::Key;

    for (direction, expected, marker) in [
        (Key::Down, passive, "FLOAT_BOTTOM_READY"),
        (Key::Up, floating, "FLOAT_INPUT_EXACT"),
        (Key::Right, right, "LOGS_PANE_READY"),
        (Key::Left, tiled, "BUILD_PANE_READY"),
        (Key::Up, floating, "FLOAT_INPUT_EXACT"),
    ] {
        let mut event = app_chord('\r');
        event.key = direction.clone();
        event.mods.alt = true;
        rt.key(event);
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame_matches(frame, expected, marker))
        })
        .with_context(|| format!("Direction {direction:?} did not focus the exact live pane"))?;
    }
    type_into_moved_pane(rt, floating, "PANE_FOCUS_OK")?;
    screenshot(rt, &dir.join("keyboard-panes-125.png"))?;
    println!("PASS directional shortcuts cross between Rex layers and prefer same-layer panes");
    Ok(())
}

fn prove_move(
    rt: &mut Runtime<State>,
    dir: &Path,
    selected: &Target,
    tiled: &Target,
) -> Result<()> {
    let count = |s: &State| {
        s.snapshot
            .sessions
            .iter()
            .find(|session| session.session_id == selected.session)
            .map(|session| session.blocks.len())
    };
    let before = count(&rt.state).context("Missing floating-move fixture space")?;
    let live = |s: &State| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame_matches(frame, selected, "RESTORED_FLOATING_INPUT"))
    };
    tap(rt, "terminal-floating-panes")?;
    tap(rt, "tile-selected-pane")?;
    wait(rt, |s| {
        live(s)
            && owner_window(s, selected)
                .and_then(|window| window.tiled())
                .is_some_and(|layout| {
                    layout.contains(&selected.block) && layout.contains(&tiled.block)
                })
    })
    .context("Tiling did not preserve the selected pane and its output")?;
    ensure!(
        count(&rt.state) == Some(before),
        "Tiling the live pane created or closed a terminal"
    );
    type_into_moved_pane(rt, selected, "TILED_OK")?;
    tap(rt, "terminal-floating-panes")?;
    tap(rt, "float-selected-pane")?;
    wait(rt, |s| {
        live(s)
            && owner_window(s, selected).is_some_and(|window| {
                window.tiled().is_some_and(|layout| {
                    layout.contains(&tiled.block) && !layout.contains(&selected.block)
                }) && window
                    .floating()
                    .any(|(_, layout)| layout.contains(&selected.block))
            })
    })
    .context("Floating did not preserve the selected pane and its output")?;
    ensure!(
        count(&rt.state) == Some(before),
        "Floating the live pane created or closed a terminal"
    );
    type_into_moved_pane(rt, selected, "FLOAT_OK")?;
    screenshot(rt, &dir.join("moved-live-floating-pane.png"))?;
    println!(
        "PASS Command moves the same live Rex pane between tiled and floating layers with its output and input intact"
    );
    Ok(())
}

fn type_into_moved_pane(rt: &mut Runtime<State>, selected: &Target, marker: &str) -> Result<()> {
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|node| node.focused)
            .and_then(|node| node.key.clone())
    };
    let before = focused(rt);
    ensure!(
        before.as_deref() == Some("terminal"),
        "The moved pane lost keyboard focus"
    );
    rt.paste(marker);
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            // The sentinel can straddle a soft wrap in a narrow Rex split.
            .is_some_and(|frame| {
                &frame.target == selected && frame.contents().replace('\n', "").contains(marker)
            })
    })
    .with_context(|| {
        format!(
            "The moved pane did not accept input ({marker}), focus {before:?} -> {:?}, output {:?}",
            focused(rt),
            rt.state
                .snapshot
                .frame
                .as_ref()
                .map(TerminalFrame::contents)
        )
    })
}

fn owner_window<'a>(s: &'a State, target: &Target) -> Option<&'a collie::backend::Window> {
    s.snapshot
        .sessions
        .iter()
        .find(|session| session.session_id == target.session)?
        .windows
        .iter()
        .find(|window| window.visible_layout_for(&target.block).is_some())
}

fn frame_matches(frame: &TerminalFrame, target: &Target, marker: &str) -> bool {
    &frame.target == target && frame.contents().contains(marker)
}

fn set_layer(socket: &str, fixture: &Fixture, state: &str) -> Result<()> {
    set_layer_state(socket, &fixture.session, &fixture.layer, state)
}

fn set_layer_state(socket: &str, session: &str, layer: &str, state: &str) -> Result<()> {
    let payload = json!({"session_id": session, "layer_id": layer, "state": state});
    let result = Command::new("rex")
        .args([
            "--server",
            socket,
            "--autostart=false",
            "--timeout",
            "4s",
            "api",
            "call",
            "session.set_layer_state",
            &payload.to_string(),
        ])
        .output()?;
    ensure!(
        result.status.success(),
        "The isolated Rex refused to update the floating layer: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}
