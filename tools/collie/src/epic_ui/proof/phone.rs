//! Run discovery and graph controls in both the docked index and phone drawer.
use super::*;
use crate::epic_ui::index::INPUT;
use crate::proof::{focused, visible_controls};

fn touch(rt: &mut Runtime<State>, key: &str, time: f64) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Touch target {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, time);
    rt.touch(1, rune::TouchPhase::Ended, x, y, time + 0.05);
    step(rt);
    Ok(())
}

fn fold(rt: &mut Runtime<State>, width: f32) {
    rt.set_viewport((width * 2.0 + 24.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [width, 0.0, 24.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
}

fn targets(rt: &Runtime<State>, keys: &[&str]) -> Result<()> {
    visible_controls(rt, keys)?;
    for key in keys {
        let item = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .with_context(|| format!("Missing active target {key}"))?;
        // The scroller clip snaps to physical pixels. Check the logical
        // touch target here and its painted bounds in visible_controls.
        ensure!(
            item.rect[2] >= 44.0 && item.rect[3] >= 44.0,
            "Small target {key}: {:?}",
            item.rect
        );
    }
    Ok(())
}

const CLEAR: &str = "epic-index-clear";
const RESULT: &str = "epic-entry/BETA-1";
const FILTER: &str = "epic-filter-done";
const REFRESH: &str = "epic-refresh";
const LOCATE: &str = "epic-locate";

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
    })?;
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        s.epic.chosen.as_deref() == Some("EPIC-1") && s.epic.model().is_some()
    })?;
    let previous = rt.state.snapshot.selected.clone();
    let story = rt.state.epic.selected.clone();
    screenshot(rt, &dir.join("epic-desktop.png"))?;
    visible_controls(rt, &[FILTER, REFRESH, LOCATE])?;
    tap(rt, FILTER)?;
    ensure!(rt.state.command.epic_hide_done() && focused(rt, "epic-graph"));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(!rt.state.command.epic_hide_done());
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(focused(rt, INPUT));
    rt.ime(rune::Ime::Commit("background".into()));
    screenshot(rt, &dir.join("epic-desktop-filter.png"))?;
    visible_controls(rt, &[INPUT, CLEAR, RESULT])?;
    tap(rt, CLEAR)?;
    ensure!(focused(rt, INPUT) && rt.find(CLEAR).is_none());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(focused(rt, "epic-graph"));
    rt.set_viewport((390.0, 800.0), 1.0);
    screenshot(rt, &dir.join("epic-phone.png"))?;
    targets(
        rt,
        &["mobile-sessions", "mobile-details", FILTER, REFRESH, LOCATE],
    )?;
    touch(rt, FILTER, 0.0)?;
    screenshot(rt, &dir.join("epic-phone-filter.png"))?;
    ensure!(rt.state.command.epic_hide_done() && rt.find("epic-story/EPIC-2").is_none());
    touch(rt, FILTER, 0.5)?;
    let request = rt.state.epic.request;
    touch(rt, REFRESH, 1.0)?;
    ensure!(rt.state.epic.request != request && focused(rt, "epic-graph"));
    wait(rt, |s| !s.epic.pending)?;
    rt.update(|_, tx| tx.scroll_to_instant("epic-graph", 360.0, 0.0));
    step(rt);
    ensure!(
        rt.elements().iter().all(|node| {
            node.key.as_deref() != Some("epic-story/EPIC-5") || node.visible[2] == 0.0
        }),
        "Panning must take the selected story out of view"
    );
    touch(rt, LOCATE, 1.5)?;
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("epic-phone-locate.png"))?;
    visible_controls(rt, &["epic-story/EPIC-5"])?;
    let left = rt.presented("epic-graph").context("Graph after Locate")?.0[0];
    ensure!(
        rt.presented("epic-story/EPIC-5")
            .context("Selected card")?
            .0[0]
            >= left + 13.0,
        "Locate should keep the selected card outside the graph's edge fade"
    );
    ensure!(rt.state.epic.selected == story);
    touch(rt, "mobile-sessions", 2.0)?;
    screenshot(rt, &dir.join("epic-drawer.png"))?;
    touch(rt, INPUT, 2.5)?;
    rt.ime(rune::Ime::Commit("BETA".into()));
    step(rt);
    ensure!(focused(rt, INPUT));
    rt.set_keyboard_inset(420.0);
    screenshot(rt, &dir.join("epic-drawer-search.png"))?;
    for width in [320.0, 256.0] {
        fold(rt, width);
        rt.set_keyboard_inset(620.0);
        screenshot(rt, &dir.join(format!("epic-drawer-{width}.png")))?;
        targets(rt, &[INPUT, CLEAR, RESULT, "close-compact-drawer"])?;
    }
    touch(rt, CLEAR, 3.0)?;
    ensure!(focused(rt, INPUT) && rt.find(CLEAR).is_none());
    rt.ime(rune::Ime::Commit("no matching run".into()));
    screenshot(rt, &dir.join("epic-drawer-empty.png"))?;
    ensure!(rt.find(RESULT).is_none());
    targets(rt, &[INPUT, CLEAR])?;
    touch(rt, CLEAR, 3.5)?;
    rt.set_keyboard_inset(0.0);
    screenshot(rt, &dir.join("epic-drawer-restored.png"))?;
    visible_controls(rt, &["show-epic", "show-today"])?;
    touch(rt, "close-compact-drawer", 4.0)?;
    rt.set_display_features([]);
    crate::proof::laptop_scale(rt, true);
    ensure!((rt.zoom() - 1.25).abs() < 0.01);
    rt.set_viewport((640.0, 320.0), 1.0);
    screenshot(rt, &dir.join("epic-landscape-125.png"))?;
    targets(rt, &[FILTER, REFRESH])?;
    visible_controls(rt, &["epic-story/EPIC-5"])?;
    fold(rt, 256.0);
    screenshot(rt, &dir.join("epic-phone-125.png"))?;
    targets(rt, &[FILTER, REFRESH, "mobile-sessions"])?;
    touch(rt, "mobile-sessions", 4.5)?;
    for _ in 0..24 {
        step(rt);
    }
    screenshot(rt, &dir.join("epic-drawer-full-125.png"))?;
    let tabs = [
        "workspace-command",
        "show-today",
        "show-review",
        "show-epic",
    ];
    targets(rt, &tabs)?;
    let drawer = rt.presented("compact-drawer").context("Phone drawer")?.0;
    for key in tabs {
        let rect = rt.presented(key).context("Workspace control")?.0;
        ensure!(
            rect[0] >= drawer[0] - 1.0 && rect[0] + rect[2] <= drawer[0] + drawer[2] + 1.0,
            "{key} spills outside the drawer: {rect:?}, parent {drawer:?}"
        );
    }
    rt.update(|_, tx| tx.focus("show-epic", true));
    step(rt);
    rt.key(Key::Up.into());
    step(rt);
    ensure!(focused(rt, "show-today"));
    rt.set_keyboard_inset(520.0);
    step(rt);
    rt.key(Key::End.into());
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("epic-drawer-scroll-125.png"))?;
    ensure!(focused(rt, "show-epic"));
    targets(rt, &["show-epic", INPUT])?;
    touch(rt, INPUT, 5.0)?;
    rt.ime(rune::Ime::Commit("BETA".into()));
    rt.set_keyboard_inset(620.0);
    screenshot(rt, &dir.join("epic-drawer-125.png"))?;
    ensure!(
        rt.presented("epic-graph")
            .context("Graph above keyboard")?
            .0[3]
            >= 44.0
    );
    targets(rt, &[INPUT, CLEAR, RESULT, "close-compact-drawer"])?;
    visible_controls(rt, &["epic-list-title/BETA-1"])?;
    touch(rt, RESULT, 5.5)?;
    rt.set_keyboard_inset(0.0);
    wait(rt, |s| {
        s.epic.chosen.as_deref() == Some("BETA-1") && s.epic.model().is_some()
    })?;
    screenshot(rt, &dir.join("epic-opened-125.png"))?;
    ensure!(rt.state.compact_drawer.is_none() && focused(rt, "epic-graph"));
    ensure!(rt.state.snapshot.selected == previous);
    println!(
        "PASS Epic desktop and phone share graph commands and searchable results across folded keyboards at 100% and 125%"
    );
    Ok(())
}
