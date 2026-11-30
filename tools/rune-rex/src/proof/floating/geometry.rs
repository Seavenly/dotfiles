use std::path::Path;

use anyhow::{Context, Result, ensure};
use rune::{Key, Runtime};
use rune_rex_prototype::backend::{Backend, Target};
use serde_json::json;

use super::{Fixture, owner_window, screenshot, step, type_into_moved_pane, wait};
use crate::State;

fn rectangle(s: &State, target: &Target, layer: &str) -> Option<[f32; 4]> {
    owner_window(s, target)?
        .floating()
        .find(|(id, _)| *id == layer)
        .map(|(_, layout)| layout.rect)
}

pub(super) fn run(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &Fixture,
    target: &Target,
    (runtime, peer): (&tokio::runtime::Runtime, &mut Backend),
) -> Result<()> {
    let layout = format!("floating-layer/{}", fixture.layer);
    let grip = format!("move-floating-layer/{}", fixture.layer);
    let resize = format!("resize-floating-layer/{}", fixture.layer);
    let rect = |rt: &Runtime<State>| rt.presented(&layout).map(|(rect, _)| rect);
    let previous = rectangle(&rt.state, target, &fixture.layer).context("Initial layer bounds")?;
    let rear = rectangle(&rt.state, target, &fixture.back);
    let shown = rect(rt).context("Initial rendered layer")?;
    let (x, y) = rt.find(&grip).context("Floating layer move handle")?;
    rt.pointer_down(x, y);
    step(rt);
    rt.pointer_move(x + 67.0, y + 36.0);
    step(rt);
    let draft = rect(rt).context("Rendered drag preview")?;
    ensure!(
        draft[0] > shown[0] + 40.0
            && draft[1] > shown[1] + 20.0
            && (draft[2] - shown[2]).abs() < 1.0
            && (draft[3] - shown[3]).abs() < 1.0
            && rectangle(&rt.state, target, &fixture.layer) == Some(previous),
        "Moving the grip should preview the new position without resizing or mutating Rex during the gesture"
    );
    rt.pointer_up(x + 67.0, y + 36.0);
    step(rt);
    wait(rt, |s| {
        rectangle(s, target, &fixture.layer)
            .is_some_and(|moved| moved[0] > previous[0] && moved[1] > previous[1])
    })
    .context("Rex did not persist the moved layer")?;
    let moved = rectangle(&rt.state, target, &fixture.layer).context("Moved layer bounds")?;
    let (x, y) = rt.find(&resize).context("Floating layer resize handle")?;
    crate::proof::drag_terminal(rt, (x, y), (x + 55.0, y + 40.0));
    wait(rt, |s| {
        rectangle(s, target, &fixture.layer).is_some_and(|resized| {
            resized[2] > moved[2]
                && resized[3] > moved[3]
                && (resized[0] - moved[0]).abs() < 0.001
                && (resized[1] - moved[1]).abs() < 0.001
        })
    })
    .context("Rex did not resize the layer at the same position")?;
    type_into_moved_pane(rt, target, "DRAG_OK")?;
    rt.update(|_, tx| tx.focus(&grip, true));
    step(rt);
    rt.key(Key::Left.into());
    wait(rt, |s| {
        rectangle(s, target, &fixture.layer).is_some_and(|placed| placed[0] < moved[0])
    })
    .context("The keyboard did not move the layer")?;
    rt.key(Key::Escape.into());
    step(rt);
    type_into_moved_pane(rt, target, "KEY_OK")?;
    ensure!(
        rectangle(&rt.state, target, &fixture.back) == rear
            && rt.state.snapshot.selected.as_ref() == Some(target),
        "Moving a floating layer changed a sibling layer or the active terminal"
    );
    screenshot(rt, &dir.join("floating-layer-adjusted-125.png"))?;
    let (x, y) = rt.find(&grip).context("Moved layer grip")?;
    rt.pointer_down(x, y);
    step(rt);
    rt.pointer_move(x - 44.0, y - 31.0);
    step(rt);
    let mut peer_bounds =
        rectangle(&rt.state, target, &fixture.layer).context("Layer to update")?;
    peer_bounds[1] -= 0.04;
    runtime.block_on(peer.control.call(
        "session.resize_layer",
        json!({"session_id": fixture.session, "layer_id": fixture.layer, "bounds": peer_bounds}),
    ))?;
    wait(rt, |s| {
        rectangle(s, target, &fixture.layer) == Some(peer_bounds)
    })?;
    rt.pointer_up(x - 44.0, y - 31.0);
    for _ in 0..10 {
        step(rt);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let from_rex = runtime.block_on(peer.catalog())?;
    ensure!(
        from_rex
            .iter()
            .flat_map(|session| &session.windows)
            .any(|window| {
                window
                    .floating()
                    .any(|(id, layer)| id == fixture.layer && layer.rect == peer_bounds)
            }),
        "Releasing a stale drag overrode another client's placement"
    );
    println!("PASS an external layer move invalidates an in-progress Rune drag");
    println!(
        "PASS Command moves and resizes a floating layer without moving another layer or redirecting input"
    );
    Ok(())
}
