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
                && s.attention.notifications.len() == 4
        })?;
        ensure!(servers::portable_links_ready(&rt.state));
        let first = &rt.state.attention.agents[0];
        let second = &rt.state.attention.agents[1];
        ensure!(
            first.id != second.id && server_id::local(&first.id) == server_id::local(&second.id)
        );
        let note = server_id::qualify(&owner, &"3".repeat(32));
        let brief = server_id::qualify(&owner, &"4".repeat(32));
        rt.set_viewport((390.0, 840.0), 1.0);
        rt.update(|s, tx| s.open_notifications(tx));
        step(rt);
        screenshot(rt, &dir.join("shared-alerts.png"))?;
        ensure!(
            rt.find(&format!("notification-today/{brief}")).is_none(),
            "An Office brief offered to open the primary host's unrelated edition"
        );
        ensure!(
            rt.find(&format!("notification-today/{}", "4".repeat(32)))
                .is_some()
        );
        tap(rt, "notification-search")?;
        rt.paste("oFfiCE ready");
        step(rt);
        screenshot(rt, &dir.join("office-alerts.png"))?;
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.text.as_deref() == Some("All · 1")),
            "Notification count should match the filtered list"
        );
        let dismiss = format!("notification-dismiss/{note}");
        visible_controls(rt, &[&dismiss, &format!("notification-agent/{note}")])?;
        ensure!(
            rt.find(&format!("notification-row/{}", "3".repeat(32)))
                .is_none()
        );
        ensure!(rt.find(&format!("notification-row/{brief}")).is_none());
        rt.set_viewport((280.0, 740.0), 1.0);
        rt.set_keyboard_inset(510.0);
        step(rt);
        screenshot(rt, &dir.join("office-short.png"))?;
        visible_controls(rt, &[&dismiss, &format!("notification-agent/{note}")])?;
        tap(rt, &dismiss)?;
        wait(rt, |s| {
            s.attention.notifications.len() == 3
                && s.attention
                    .notifications
                    .iter()
                    .any(|event| event.id == "3".repeat(32))
        })?;
        ensure!(
            focused(rt, "notification-query"),
            "Lost search focus after the final filtered alert"
        );
        rt.set_keyboard_inset(0.0);
        step(rt);
        tap(rt, "notification-search-done")?;
        tap(rt, "close-notifications")?;
        rt.set_viewport((1280.0, 840.0), 1.0);
        step(rt);
        println!("PASS notification search, dismissal and brief actions respect the server");
        let home_archive = "2".repeat(32);
        let remote_archive = server_id::qualify(&owner, &home_archive);
        tap(rt, "show-finder")?;
        rt.paste("oFfiCe completed");
        step(rt);
        visible_controls(rt, &[&format!("finder-archived/{remote_archive}")])?;
        ensure!(rt.find(&format!("finder-archived/{home_archive}")).is_none());
        screenshot(rt, &dir.join("archive-finder.png"))?;
        tap(rt, "finder-close")?;
        if !rt.state.command.inspector() {
            tap(rt, "toggle-inspector")?;
        }
        select_inspector_panel(rt, "inspector-archive")?;
        tap(rt, "archive-search")?;
        rt.paste("oFfiCe completed");
        step(rt);
        visible_controls(rt, &[&format!("archive-row/{remote_archive}")])?;
        ensure!(rt.find(&format!("archive-row/{home_archive}")).is_none());
        tap(rt, "archive-clear")?;
        visible_controls(rt, &[
            &format!("archive-row/{home_archive}"),
            &format!("archive-row/{remote_archive}"),
        ])?;
        tap(rt, "sidebar-archive-toggle")?;
        visible_controls(rt, &[
            &format!("sidebar-archive/{home_archive}"),
            &format!("sidebar-archive/{remote_archive}"),
        ])?;
        screenshot(rt, &dir.join("archive-servers.png"))?;
        tap(rt, "sidebar-archive-toggle")?;
        select_inspector_panel(rt, "inspector-activity")?;
        println!("PASS archived tasks retain their server in search and the shared list");
        servers::make_primary(&mut rt.state, &owner)?;
        wait(rt, |s| {
            s.attention.agents.len() == 2 && s.archive.agents.len() == 2
        })?;
        rt.update(|s, tx| s.open_notifications(tx));
        step(rt);
        screenshot(rt, &dir.join("office-primary.png"))?;
        ensure!(rt.find(&format!("notification-today/{brief}")).is_some());
        ensure!(
            rt.find(&format!("notification-today/{}", "4".repeat(32)))
                .is_none()
        );
        tap(rt, "close-notifications")?;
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
        visible_controls(
            rt,
            &["connection-details", "show-agent-usage", "show-finder"],
        )?;
        tap(rt, "show-agent-usage")?;
        for (current, stale) in [("62% used", "17% used"), ("17% used", "62% used")] {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                step(rt);
                let tree = rt.accessibility_json().to_string();
                ensure!(
                    !tree.contains(stale),
                    "Usage leaked across server selection"
                );
                if tree.contains(current) {
                    break;
                }
                ensure!(Instant::now() < deadline, "Missing account usage {current}");
                std::thread::sleep(Duration::from_millis(20));
            }
            if current == "62% used" {
                screenshot(rt, &dir.join("usage.png"))?;
                tap(rt, "usage-server/")?;
            }
        }
        tap(rt, "usage-close")?;
        ensure!(shows(&rt.state, "owner-check") && servers::active(&rt.state) == owner);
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
    } else if phase == "retry-hq" || phase == "retry-home" {
        let (marker, token, count) = if phase == "retry-home" {
            ("FIRST", "COLLIE_HQ_TOKEN_FILE", 1)
        } else {
            ("SECOND", "COLLIE_SECOND_HQ_TOKEN_FILE", 2)
        };
        wait_through_reconnect(rt, |s| {
            s.snapshot.sessions.len() == count && shows(s, marker)
        })?;
        let owner = servers::active(&rt.state);
        let epoch = rt.state.snapshot.connection_epoch;
        let selected = rt.state.snapshot.selected.clone();
        ensure!(owner.is_empty() == (count == 1));
        ensure!(
            rt.state.hq_expected(),
            "Lost HQ startup error during initial catalog setup"
        );
        let healthy_rex = |s: &State| {
            s.snapshot.connection_epoch == epoch
                && s.snapshot.selected == selected
                && shows(s, marker)
                && s.snapshot.sessions.len() == count
        };
        rt.update(crate::connection_ui::open);
        step(rt);
        tap(rt, &format!("server-settings/{owner}"))?;
        tap(rt, "server-retry")?;
        ensure!(
            healthy_rex(&rt.state),
            "Retry of unavailable HQ disconnected a healthy Rex terminal"
        );
        let path = PathBuf::from(std::env::var(token)?);
        // A well-formed stale credential starts a reader but gets HTTP 401.
        std::fs::write(&path, "0".repeat(64))?;
        tap(rt, "server-retry")?;
        wait(rt, |s| {
            s.hq_worker.as_ref().is_some_and(|hq| hq.error_for(&owner).is_some())
        })?;
        ensure!(healthy_rex(&rt.state), "Rejected HQ token interrupted Rex");
        std::fs::remove_file(&path)?;
        std::fs::hard_link(path.with_extension("held"), path)?;
        tap(rt, "server-retry")?;
        wait(rt, |s| {
            s.attention.agents.len() == count && servers::ready(s, &owner)
        })?;
        ensure!(
            healthy_rex(&rt.state) && rt.find("server-retry").is_none(),
            "Restoring the HQ token must preserve the active terminal and clear Retry"
        );
        tap(rt, "connection-close")?;
        if !owner.is_empty() {
            let original = servers::config(&rt.state, &owner)?;
            let mut edited = original.clone();
            edited.token_file = PathBuf::from(&original.token_file)
                .with_extension("held")
                .to_string_lossy()
                .into_owned();
            servers::save(&mut rt.state, Some(&owner), edited.clone())?;
            ensure!(healthy_rex(&rt.state), "Changing only HQ restarted Rex");
            wait(rt, |s| {
                s.attention.agents.len() == count && servers::ready(s, &owner)
            })?;
            let mut missing = edited.clone();
            missing.token_file.push_str(".missing");
            ensure!(
                servers::save(&mut rt.state, Some(&owner), missing).is_err(),
                "Invalid token path replaced working HQ settings"
            );
            ensure!(servers::config(&rt.state, &owner)? == edited && healthy_rex(&rt.state));
            servers::save(&mut rt.state, Some(&owner), original)?;
            wait(rt, |s| {
                s.attention.agents.len() == count && servers::ready(s, &owner)
            })?;
            ensure!(healthy_rex(&rt.state));
        }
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
