//! Exercise the real modal and saved-server API against the in-memory demo registry.
use crate::{
    State,
    proof::{android_back, return_on, screenshot, step, tap, visible_controls},
    servers,
};
use anyhow::{Result, ensure};
use rune::{Env, Runtime, render::cpu_boot};
use std::{path::Path, sync::Arc};

pub(crate) fn run(mut state: State, dir: &Path) -> Result<()> {
    ensure!(state.demo);
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    servers::demo(&mut state);
    // A second Rex server can use the same labels and local IDs as the first.
    let mut sessions = state.snapshot.sessions.to_vec();
    let mut mac = sessions[0].clone();
    mac.session_id = collie::server_id::qualify("mac", &mac.session_id);
    mac.windows.clear();
    mac.blocks = vec![collie::backend::Block {
        block_id: collie::server_id::qualify("mac", "shell"),
        creator_name: sessions[0].blocks[0].creator_name.clone(),
        label: "Build".into(),
        cwd: "/work/collie".into(),
        ..Default::default()
    }];
    sessions.push(mac);
    state.snapshot.sessions = sessions.into();
    let size = (1240., 780.);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        poll: Some(crate::poll),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie servers", size, crate::init, |s, cx| {
            let phone = cx.window_size().0 < 750.;
            crate::ui::view_for_device(s, cx, phone)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.));
    cpu_boot::attach_text(&mut rt.text.atlas);
    rt.set_system_reduced_motion(true);
    for _ in 0..10 {
        step(&mut rt);
    }
    desktop(&mut rt, dir)?;
    offline(&mut rt, dir)?;
    mobile(&mut rt, dir)
}

fn desktop(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    screenshot(rt, &dir.join("servers-workspace.png"))?;
    tap(rt, "sidebar-settings")?;
    visible_controls(rt, &["settings-servers", "settings-about", "reduce-motion"])?;
    screenshot(rt, &dir.join("settings-desktop.png"))?;
    tap(rt, "reduce-motion")?;
    ensure!(rt.state.command.reduce_motion());
    tap(rt, "reduce-motion")?;
    ensure!(!rt.state.command.reduce_motion());
    tap(rt, "close-shortcuts")?;
    let id = collie::server_id::qualify("mac", "shell");
    tap(rt, "show-finder")?;
    rt.ime(rune::Ime::Commit("mac".into()));
    step(rt);
    screenshot(rt, &dir.join("servers-finder.png"))?;
    visible_controls(rt, &[&format!("finder-result/{id}")])?;
    ensure!(rt.elements().iter().any(|el| el.key.as_deref()
        == Some(&format!("finder-context/{id}"))
        && el.text.as_deref().is_some_and(|t| t.starts_with("Mac · "))));
    tap(rt, "finder-close")?;
    return_on(rt, "connection-details")?;
    screenshot(rt, &dir.join("servers-desktop.png"))?;
    visible_controls(
        rt,
        &[
            "server-settings/",
            "server-settings/mac",
            "server-add",
            "server-settings-home",
        ],
    )?;
    return_on(rt, "server-settings/mac")?;
    screenshot(rt, &dir.join("servers-settings.png"))?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, "server-diagnostics")?;
    ensure!(rt.find("connection-field/Terminal").is_none());
    ensure!(rt.state.snapshot.selected == selected);
    tap(rt, "server-back")?;
    return_on(rt, "server-primary")?;
    ensure!(
        servers::list(&rt.state)
            .iter()
            .any(|server| server.id == "mac" && server.primary)
    );
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-toggle")?;
    ensure!(servers::counts(&rt.state) == Some((1, 2)));
    tap(rt, "server-back")?;
    tap(rt, "server-settings/")?;
    tap(rt, "server-toggle")?;
    tap(rt, "server-back")?;
    ensure!(servers::counts(&rt.state) == Some((0, 2)));
    screenshot(rt, &dir.join("servers-disconnected.png"))?;
    for key in ["server-settings/", "server-settings/mac"] {
        tap(rt, key)?;
        ensure!(rt.find("server-diagnostics").is_some());
        tap(rt, "server-toggle")?;
        tap(rt, "server-back")?;
    }
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-edit")?;
    screenshot(rt, &dir.join("servers-edit.png"))?;
    ensure!(rt.find("server-host").is_none());
    rt.key(rune::Key::End.into());
    step(rt);
    rt.ime(rune::Ime::Commit("Book".into()));
    step(rt);
    tap(rt, "server-save")?;
    ensure!(servers::name(&rt.state, "mac") == Some("MacBook"));
    tap(rt, "server-back")?;
    tap(rt, "server-add")?;
    screenshot(rt, &dir.join("servers-add.png"))?;
    tap(rt, "server-name")?;
    rt.ime(rune::Ime::Commit("Studio".into()));
    step(rt);
    tap(rt, "server-save")?;
    visible_controls(rt, &["server-error"])?;
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-socket")?;
    rt.ime(rune::Ime::Commit("/tmp/demo-rex.sock".into()));
    step(rt);
    tap(rt, "server-save")?;
    let added = servers::list(&rt.state)
        .into_iter()
        .find(|server| server.name == "Studio")
        .expect("new server");
    tap(rt, &format!("server-settings/{}", added.id))?;
    tap(rt, "server-remove")?;
    tap(rt, "server-confirm")?;
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-open/mac")?;
    ensure!(!rt.state.connection_details.open);
    Ok(())
}

// A retry on one host must not replace the live catalog of another with
// the active host's stale, inert sidebar.
fn offline(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let saved = rt.state.snapshot.clone();
    rt.update(|s, _| {
        let snapshot = &mut s.snapshot;
        snapshot.connection = collie::worker::Connection::Offline("Reconnecting".to_owned());
        snapshot.cached_sessions = Some(snapshot.sessions[..1].to_vec().into());
        snapshot.sessions = snapshot.sessions[1..].to_vec().into();
        snapshot.frame = None;
    });
    let block = format!("block/{}", collie::server_id::qualify("mac", "shell"));
    for width in [1240., 390.] {
        rt.set_viewport((width, 780.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("servers-offline-{width}.png")))?;
        if width < 750. {
            tap(rt, "mobile-sessions")?;
            for _ in 0..12 {
                step(rt);
            }
        }
        screenshot(rt, &dir.join(format!("servers-live-{width}.png")))?;
        visible_controls(rt, &[&block])?;
        if width < 750. {
            android_back(rt);
        }
        tap(rt, "terminal-connection-details")?;
        visible_controls(rt, &["server-settings/mac"])?;
        tap(rt, "connection-close")?;
    }
    rt.update(|s, _| {
        servers::set_enabled(s, "mac", false).unwrap();
        servers::set_enabled(s, "", false).unwrap();
        s.snapshot.sessions = Arc::default();
        s.snapshot.cached_sessions = None;
        s.snapshot.selected = None;
    });
    step(rt);
    screenshot(rt, &dir.join("servers-disabled.png"))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Disconnected"))
    );
    tap(rt, "terminal-connection-details")?;
    for key in ["server-settings/", "server-settings/mac"] {
        tap(rt, key)?;
        ensure!(rt.find("server-diagnostics").is_some());
        tap(rt, "server-toggle")?;
        tap(rt, "server-back")?;
    }
    ensure!(servers::is_enabled(&rt.state, "") && servers::is_enabled(&rt.state, "mac"));
    tap(rt, "connection-close")?;
    rt.update(move |s, _| s.snapshot = saved);
    step(rt);
    Ok(())
}

fn mobile(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_viewport((390., 840.), 1.);
    step(rt);
    tap(rt, "mobile-details")?;
    tap(rt, "show-agent-usage")?;
    visible_controls(rt, &["usage-server/", "usage-server/mac"])?;
    tap(rt, "usage-server/")?;
    tap(rt, "usage-server/mac")?;
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("servers-usage.png"))?;
    ensure!(
        rt.accessibility_json()
            .to_string()
            .contains("Usage on MacBook, selected")
    );
    tap(rt, "usage-close")?;
    tap(rt, "connection-details")?;
    rt.update(|s, _| super::preview_device_actions(s));
    step(rt);
    for width in [390., 256., 195.] {
        rt.set_viewport((width, 840.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("servers-phone-{width}.png")))?;
        visible_controls(
            rt,
            &["server-settings/mac", "server-add", "server-settings-home"],
        )?;
    }
    tap(rt, "server-add")?;
    for (width, inset) in [(390., 0.), (256., 592.), (195., 650.)] {
        rt.set_viewport((width, 840.), 1.);
        rt.set_keyboard_inset(inset);
        step(rt);
        screenshot(rt, &dir.join(format!("servers-add-{width}.png")))?;
        visible_controls(rt, &["server-cancel", "server-save", "server-name"])?;
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((256., 840.), 1.);
    step(rt);
    tap(rt, "server-cancel")?;
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-remove")?;
    screenshot(rt, &dir.join("servers-remove.png"))?;
    android_back(rt);
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-remove")?;
    tap(rt, "server-confirm")?;
    ensure!(servers::counts(&rt.state).is_none());
    tap(rt, "server-settings/")?;
    ensure!(rt.find("server-remove").is_none());
    tap(rt, "server-edit")?;
    ensure!(rt.find("server-host").is_none());
    tap(rt, "server-cancel")?;
    tap(rt, "server-back")?;
    tap(rt, "server-settings/")?;
    visible_controls(rt, &["connection-edit-server", "server-diagnostics"])?;
    ensure!(rt.find("connection-check-updates").is_none());
    tap(rt, "server-back")?;
    tap(rt, "server-settings-home")?;
    tap(rt, "settings-about")?;
    rt.update(|s, _| super::preview_device_actions(s));
    step(rt);
    visible_controls(rt, &["connection-check-updates"])?;
    ensure!(rt.find("connection-edit-server").is_none());
    screenshot(rt, &dir.join("about.png"))?;
    android_back(rt);
    tap(rt, "settings-servers")?;
    visible_controls(rt, &["server-add"])?;
    android_back(rt);
    visible_controls(rt, &["settings-about"])?;
    Ok(())
}
