use std::path::Path;

use anyhow::{Context, Result, ensure};
use collie::backend::{Backend, Target};
use rune::{Key, Runtime};

use super::{screenshot, step, wait};
use crate::State;

pub(super) fn shift_arrow(key: Key) -> rune::KeyEvent {
    let mut event: rune::KeyEvent = key.into();
    event.mods.shift = true;
    event
}

pub(super) fn confirm<const N: usize>(rt: &mut Runtime<State>, order: [&str; N]) -> Result<()> {
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .map(|space| space.session_id.as_str())
            .eq(order)
    })
    .context("Rex did not report the expected space order")
}

pub(super) fn run(
    rt: &mut Runtime<State>,
    dir: &Path,
    [home, remote, solo]: [&str; 3],
) -> Result<()> {
    let selected = rt.state.snapshot.selected.clone();
    confirm(rt, [home, remote, solo])?;
    let row = format!("space/{home}");
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.key)
    };
    rt.update(|_, tx| tx.focus(&row, true));
    step(rt);
    rt.key(shift_arrow(Key::Down));
    confirm(rt, [remote, home, solo]).context("Shift-Down did not move the focused space")?;
    ensure!(
        focused(rt).as_deref() == Some(&row) && rt.state.snapshot.selected == selected,
        "Reordering lost the sidebar focus or switched terminals"
    );
    let first = format!("space/{remote}");
    let (x, y) = rt.find(&first).context("First space row")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    ensure!(
        rt.resolve_popup(Some("move-space-up"))
            == Err(rune::PopupMenuError::Disabled("move-space-up".into())),
        "The first space must have no upward move"
    );
    rt.resolve_popup(None)?;
    let (x, y) = rt.find(&row).context("Reordered space row")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("move-space-down"))?;
    confirm(rt, [remote, solo, home])?;
    rt.update(|_, tx| tx.focus(&row, true));
    step(rt);
    rt.key(shift_arrow(Key::Up));
    confirm(rt, [remote, home, solo])?;
    ensure!(
        focused(rt).as_deref() == Some(&row) && rt.state.snapshot.selected == selected,
        "Space menu and keyboard moves changed the live terminal"
    );
    screenshot(rt, &dir.join("command-reordered-spaces.png"))?;
    println!("PASS Command moves the focused space in shared Rex order and preserves its terminal");
    Ok(())
}

pub(super) fn agents(rt: &mut Runtime<State>) -> Result<()> {
    let mut rows: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|node| node.path.contains("/command-agents-scroll/") && node.visible[3] > 10.0)
        .filter_map(|node| {
            node.key
                .filter(|key| key.starts_with("block/"))
                .map(|key| (key, node.rect[1]))
        })
        .collect();
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    let [(first, _), (second, _), ..] = rows.as_slice() else {
        anyhow::bail!("Two visible agent rows are needed to verify keyboard reordering");
    };
    let positions = |rt: &Runtime<State>| rt.find(first).zip(rt.find(second));
    let live = rt.state.snapshot.selected.clone();
    rt.update(|_, tx| tx.focus(second, true));
    step(rt);
    rt.key(shift_arrow(Key::Up));
    step(rt);
    ensure!(
        positions(rt).is_some_and(|((_, first), (_, second))| second < first)
            && rt.state.snapshot.selected == live,
        "Shift-Up did not reorder the exact agent without switching terminals"
    );
    rt.key(shift_arrow(Key::Down));
    step(rt);
    ensure!(
        positions(rt).is_some_and(|((_, first), (_, second))| first < second)
            && rt.state.snapshot.selected == live,
        "Shift-Down did not restore the exact agent order"
    );
    Ok(())
}

pub(super) fn competing_tab_move(
    rt: &mut Runtime<State>,
    source: &str,
    destination: &str,
    active: &Target,
) -> Result<()> {
    for _ in 0..16 {
        step(rt);
    }
    let window = crate::ui::terminal_for(&rt.state, active)
        .and_then(|block| block.window_id.clone())
        .context("The live agent's hidden tab")?;
    let (x, y) = rt
        .find(source)
        .context("Drag source after the first move")?;
    let (end_x, end_y) = rt
        .find(destination)
        .context("Drag destination after the first move")?;
    rt.pointer_down(x, y);
    step(rt);
    rt.pointer_move(end_x - 6.0, end_y);
    step(rt);
    let has_marker = |rt: &Runtime<State>| {
        rt.elements().iter().any(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("tab-drop-before/"))
        })
    };
    ensure!(
        has_marker(rt),
        "The second drag never previewed a tab insertion"
    );
    let socket = std::env::var("COLLIE_SOCKET")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut peer = runtime.block_on(Backend::connect(&socket))?;
    let revision = runtime.block_on(peer.move_window(&active.session, &window, None))?;
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .any(|space| space.session_id == active.session && space.layout_revision >= revision)
    })?;
    ensure!(
        !has_marker(rt),
        "A competing Rex tab move left a stale drop marker"
    );
    rt.pointer_up(end_x - 6.0, end_y);
    step(rt);
    rt.paste("INPUT_AFTER_PEER_TAB_MOVE");
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            &frame.target == active && frame.contents().contains("INPUT_AFTER_PEER_TAB_MOVE")
        })
    })
    .context("A competing Rex tab move lost the active agent's terminal focus")?;
    let from_rex = runtime.block_on(peer.catalog())?;
    ensure!(
        from_rex
            .iter()
            .find(|space| space.session_id == active.session)
            .and_then(|space| space.windows.last())
            .is_some_and(|tab| tab.window_id == window),
        "The competing Rex move did not persist"
    );
    println!(
        "PASS a competing Rex tab move cancels the stale drag and leaves the active terminal focused"
    );
    Ok(())
}
