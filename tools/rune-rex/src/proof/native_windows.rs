use anyhow::{Context, Result, ensure};
use rune::Runtime;
use rune_rex_prototype::backend::Target;
use serde::Deserialize;

use super::{command, palette_chord, step, tap, wait};
use crate::State;

#[derive(Deserialize)]
struct Fixture {
    shell: Target,
    tracked: Target,
    destination: String,
    report: String,
}

fn pick(rt: &mut Runtime<State>, query: &str, action: &str) -> Result<()> {
    rt.key(palette_chord());
    step(rt);
    rt.paste(query);
    step(rt);
    tap(rt, &format!("palette-command/{action}"))?;
    step(rt);
    Ok(())
}

pub(super) fn run(rt: &mut Runtime<State>, fixture: &str) -> Result<()> {
    let Fixture {
        shell,
        tracked,
        destination,
        report,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.snapshot.native_window_ops && s.attention.terminal_close_preflight
    })?;
    rt.update(|s, tx| s.open_terminal(&shell, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == shell)
    })?;
    rt.update(|s, tx| s.ask_terminal_close(shell.clone(), tx));
    step(rt);
    tap(rt, "confirm-close")?;
    wait(rt, |s| {
        s.snapshot
            .sessions
            .iter()
            .find(|space| space.session_id == shell.session)
            .is_some_and(|space| space.windows.is_empty())
    })
    .context("Close the ordinary shell without terminating its process")?;
    pick(rt, "undo terminal close", "undo-rex-close")?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == shell)
    })
    .context("Restore the exact terminal through Undo Close")?;

    rt.update(|s, tx| s.open_terminal(&tracked, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == tracked)
    })?;
    pick(rt, "move tab to space", "transfer-rex-tab")?;
    let choice = format!("transfer/{destination}");
    ensure!(
        rt.popup_menu()
            .is_some_and(|menu| menu.find(&choice).is_some()),
        "Missing destination Space"
    );
    rt.resolve_popup(Some(&choice))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    step(rt);
    let moved = Target {
        session: destination,
        block: tracked.block,
    };
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == moved)
    })
    .context("Follow the transferred terminal in its new Space")?;
    command(rt, "NATIVE_TRANSFER_INPUT")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == moved && frame.contents().contains("NATIVE_TRANSFER_INPUT")
        }) && s
            .attention
            .agents
            .iter()
            .any(|agent| agent.target == moved && agent.archived_at.is_none())
            && crate::reports::published(s, &moved).is_some_and(|item| item.id == report)
    })
    .context("Keep terminal input and the original task report after the tab move")?;
    println!(
        "PASS native Undo Close and live tab transfer preserve terminal identity and report ownership"
    );
    Ok(())
}
