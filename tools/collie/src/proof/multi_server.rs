//! Drives the production registry, Rex workers and launcher across cold starts.
use super::*;
use crate::{server_id, servers};

fn shows(s: &State, marker: &str) -> bool {
    s.snapshot
        .frame
        .as_ref()
        .is_some_and(|f| f.contents().contains(marker))
}

#[track_caller]
fn wait(rt: &mut Runtime<State>, check: impl Fn(&State) -> bool) -> Result<()> {
    let caller = std::panic::Location::caller();
    super::wait(rt, check).with_context(|| {
        let s = &rt.state;
        format!(
            "{caller} active={} sessions={} interactive={} notice={} frame={:?}",
            servers::active(s),
            s.snapshot.sessions.len(),
            s.snapshot.interactive,
            s.notice,
            s.snapshot.frame.as_ref().map(|f| f.contents())
        )
    })
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, phase: &str) -> Result<()> {
    let socket = std::env::var("COLLIE_SECOND_SOCKET")?;
    if phase == "add" {
        wait(rt, |s| shows(s, "FIRST"))?;
        ensure!(!servers::multiple(&rt.state));
        let config = servers::Config {
            name: "Office".into(),
            socket,
            hq_url: std::env::var("COLLIE_SECOND_HQ_URL")?,
            token_file: std::env::var("COLLIE_SECOND_HQ_TOKEN_FILE")?,
            ..Default::default()
        };
        servers::save(&mut rt.state, None, config.clone())?;
        ensure!(
            servers::save(
                &mut rt.state,
                None,
                servers::Config {
                    name: "Duplicate".into(),
                    ..config
                }
            )
            .is_err()
        );
        wait(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "FIRST"))?;
        let owner = servers::list(&rt.state)[1].id.clone();
        wait(rt, |s| {
            s.attention.agents.len() == 2
                && s.archive.agents.len() == 2
                && s.attention.notifications.len() == 2
        })?;
        ensure!(servers::portable_links_ready(&rt.state));
        let first = &rt.state.attention.agents[0];
        let second = &rt.state.attention.agents[1];
        ensure!(
            first.id != second.id && server_id::local(&first.id) == server_id::local(&second.id)
        );
        let note = server_id::qualify(&owner, &"3".repeat(32));
        rt.state.hq_worker.as_ref().unwrap().dismiss(Some(&note))?;
        wait(rt, |s| {
            s.attention.notifications.len() == 1
                && s.attention.notifications[0].id == "3".repeat(32)
        })?;
        servers::make_primary(&mut rt.state, &owner)?;
        wait(rt, |s| {
            s.attention.agents.len() == 2 && s.archive.agents.len() == 2
        })?;
        let space = rt
            .state
            .snapshot
            .sessions
            .iter()
            .find(|space| server_id::server_of(&space.session_id) == owner)
            .context("missing remote space")?;
        let remote = crate::Target {
            session: space.session_id.clone(),
            block: space.blocks[0].block_id.clone(),
        };
        rt.update(|s, tx| s.open_terminal(&remote, tx));
        wait(rt, |s| shows(s, "SECOND"))?;
        rt.update(|s, tx| crate::command_ui::order::set_pinned(s, &remote.block, true, tx));
        step(rt);
        command(rt, "owner-check")?;
        wait(rt, |s| shows(s, "owner-check"))?;
        screenshot(rt, &dir.join("unified.png"))?;
        rt.update(|s, tx| s.begin_shell_launch(tx));
        step(rt);
        ensure!(rt.state.launch.server == owner);
        screenshot(rt, &dir.join("launch.png"))?;
        tap(rt, "launch-server/")?;
        wait(rt, |s| shows(s, "FIRST"))?;
        ensure!(rt.state.launch.server.is_empty() && rt.state.launch.session.is_none());
        ensure!(!shows(&rt.state, "owner-check"));
        tap(rt, &format!("launch-server/{owner}"))?;
        wait(rt, |s| shows(s, "SECOND"))?;
        tap(rt, "launch-cancel")?;
        ensure!(
            rt.state.command.last_target() == Some(remote),
            "secondary target not saved"
        );
    } else if phase == "restore" {
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "SECOND"))?;
        let owner = servers::active(&rt.state);
        ensure!(!owner.is_empty() && servers::primary(&rt.state) == owner);
        wait(rt, |s| {
            s.attention.agents.len() == 2 && s.archive.agents.len() == 2
        })?;
        let pin = server_id::qualify(&owner, &"1".repeat(32));
        ensure!(
            crate::command_ui::order::saved_pin(&rt.state, &pin),
            "lost pin on restart"
        );
        let target = rt.state.snapshot.selected.clone().unwrap();
        rt.state
            .compact_drafts
            .insert(target.clone(), rune::TextEdit::new("unfinished"));
        servers::set_enabled(&mut rt.state, &owner, false)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "FIRST"))?;
        ensure!(
            rt.state
                .compact_drafts
                .get(&target)
                .is_some_and(|d| d.text == "unfinished")
        );
        ensure!(servers::counts(&rt.state) == Some((1, 2)));
        wait(rt, |s| {
            s.attention.agents.len() == 1 && s.archive.agents.len() == 1
        })?;
        ensure!(
            crate::command_ui::order::saved_pin(&rt.state, &pin),
            "lost disconnected pin"
        );
        ensure!(!rt.state.hq_worker.as_ref().unwrap().has_server(&owner));
    } else if phase == "disconnected" {
        wait(rt, |s| shows(s, "FIRST"))?;
        let owner = servers::list(&rt.state)[1].id.clone();
        ensure!(!servers::is_enabled(&rt.state, &owner));
        ensure!(rt.state.worker.as_ref().unwrap().server_statuses().len() == 1);
        servers::set_enabled(&mut rt.state, &owner, true)?;
        wait(rt, |s| s.snapshot.sessions.len() == 2)?;
        servers::set_enabled(&mut rt.state, "", false)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "SECOND"))?;
    } else {
        ensure!(phase == "secondary");
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "SECOND"))?;
        ensure!(!servers::is_enabled(&rt.state, ""));
        let owner = servers::active(&rt.state);
        servers::set_enabled(&mut rt.state, "", true)?;
        wait(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "SECOND"))?;
        servers::remove(&mut rt.state, &owner)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "FIRST"))?;
        ensure!(!servers::multiple(&rt.state));
    }
    rt.state.command.close_settings();
    println!("PASS multi-server {phase}");
    Ok(())
}
