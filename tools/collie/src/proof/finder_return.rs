//! Returning to a live task and browsing the archive on the same phone.
use super::*;
use crate::command_ui::navigation;

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let current = rt
        .state
        .snapshot
        .selected
        .clone()
        .context("Demo terminal")?;
    let previous = collie::backend::Target {
        session: current.session.clone(),
        block: "block:review".into(),
    };
    rt.set_viewport((360.0, 780.0), 1.0);
    rt.update(|s, _| {
        s.last_hq_read = Some(0);
        s.attention_loaded = true;
        s.snapshot.selected = Some(previous.clone());
        navigation::observe(s);
        s.snapshot.selected = Some(current.clone());
        navigation::observe(s);
    });
    step(rt);
    tap(rt, "show-finder")?;
    screenshot(rt, &dir.join("finder-previous.png"))?;
    let first = search_highlight(rt, "finder-input", "finder-results")?;
    ensure!(
        first.as_deref() == Some("finder-result/block:review"),
        "Previous terminal missing: {first:?}"
    );
    ensure!(rt.elements().iter().any(|el| {
        el.key.as_deref() == Some("finder-context/block:review")
            && el
                .text
                .as_deref()
                .is_some_and(|text| text.starts_with("Previous · "))
    }));
    rt.set_keyboard_inset(600.0);
    step(rt);
    screenshot(rt, &dir.join("finder-filter-keyboard.png"))?;
    visible_controls(
        rt,
        &[
            "finder-input",
            "finder-all",
            "finder-inbox",
            "finder-pinned",
            "finder-working",
            "finder-result/block:review",
        ],
    )?;
    tap(rt, "finder-working")?;
    ensure!(focused(rt, "finder-input"));
    visible_controls(rt, &["finder-result/block:demo"])?;
    ensure!(rt.find("finder-result/block:review").is_none());
    rt.paste("Codex");
    step(rt);
    visible_controls(rt, &["finder-clear"])?;
    tap(rt, "finder-clear")?;
    ensure!(focused(rt, "finder-input") && rt.find("finder-clear").is_none());
    ensure!(rt.find("finder-result/block:review").is_none(), "Clearing the query removed Working");
    tap(rt, "finder-all")?;
    ensure!(search_highlight(rt, "finder-input", "finder-results")? == first);
    // The same task field is the entry point for Commands on a phone.
    rt.paste("agent usage");
    step(rt);
    screenshot(rt, &dir.join("finder-empty.png"))?;
    visible_controls(rt, &["finder-search-commands"])?;
    tap(rt, "finder-search-commands")?;
    visible_controls(rt, &["palette-command/agent-usage"])?;
    ensure!(rt.find("usage-dialog").is_none() && focused(rt, "palette-query"));
    screenshot(rt, &dir.join("finder-usage.png"))?;
    tap(rt, "palette-clear")?;
    ensure!(focused(rt, "palette-query") && rt.find("palette-clear").is_none());
    tap(rt, "palette-tasks")?;
    ensure!(focused(rt, "finder-input"));
    ensure!(
        accessibility_node(&rt.accessibility_json(), "finder-input").unwrap()["value"]
            == "agent usage"
    );
    tap(rt, "finder-close")?;
    tap(rt, "show-finder")?;
    rt.update(|s, _| crate::command_ui::traffic::fixture(s, 128_600_000, 120));
    rt.paste("data saver");
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    visible_controls(rt, &["palette-command/data-usage"])?;
    ensure!(rt.find("shortcuts-dialog").is_none());
    tap(rt, "palette-close")?;
    tap(rt, "show-finder")?;
    tap(rt, "finder-working")?;
    // Fold or float the keyboard after choosing a scope. The filter strip
    // no longer fits, but the active filter still limits the same query.
    rt.paste("Codex");
    rt.set_viewport((280.0, 760.0), 1.0);
    step(rt);
    screenshot(rt, &dir.join("finder-short-scope.png"))?;
    visible_controls(rt, &["finder-input", "finder-clear-scope", "finder-close"])?;
    ensure!(rt.find("finder-result/block:review").is_none());
    tap(rt, "finder-clear-scope")?;
    visible_controls(rt, &["finder-result/block:review", "finder-commands"])?;
    ensure!(focused(rt, "finder-input"));
    ensure!(
        accessibility_node(&rt.accessibility_json(), "finder-input").unwrap()["value"] == "Codex"
    );
    tap(rt, "finder-close")?;
    rt.set_viewport((360.0, 780.0), 1.0);
    step(rt);
    tap(rt, "show-finder")?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    rt.paste("Claude");
    step(rt);
    ensure!(search_highlight(rt, "finder-input", "finder-results")? != first);
    tap(rt, "finder-close")?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&current));
    rt.update(|s, _| {
        for (id, provider, title) in [
            ("a", "codex", "Keep the composer anchored"),
            ("b", "claude", "Sidebar motion on first open"),
            ("c", "codex", "Earlier layout"),
        ] {
            s.attention.agents.push(
                serde_json::from_value(json!({
                    "id": id, "provider": provider, "title": title,
                    "session":"archive", "block":id, "archived_at":crate::ui::unix_time() - 45 * 86400,
                    "starting": false, "archive_hidden": id == "c",
                    "cwd":"/home/demo/collie", "archive_old": true
                }))
                .unwrap(),
            );
        }
        s.archive = Arc::new(s.attention.take_legacy_archive());
        s.archive_loaded = Some("proof".into());
    });
    step(rt);
    tap(rt, "mobile-details")?;
    select_inspector_panel(rt, "inspector-archive")?;
    // Allow Details to finish entering before checking the settled card.
    for _ in 0..15 {
        step(rt);
    }
    screenshot(rt, &dir.join("archive-folded.png"))?;
    tap(rt, "archive-search")?;
    rt.set_keyboard_inset(500.0);
    step(rt);
    screenshot(rt, &dir.join("archive-keyboard.png"))?;
    ensure!(
        focused(rt, "archive-search"),
        "Keyboard resize dropped archive search focus"
    );
    visible_controls(
        rt,
        &[
            "archive-search",
            "archive-toggle-filters",
            "agent-resume/a",
            "archive-visibility/a",
        ],
    )?;
    tap(rt, "archive-toggle-filters")?;
    visible_controls(
        rt,
        &["archive-claude", "archive-codex", "archive-hide-older"],
    )?;
    tap(rt, "archive-claude")?;
    visible_controls(rt, &["archive-search", "agent-resume/b"])?;
    ensure!(rt.find("agent-resume/a").is_none());
    tap(rt, "archive-search")?;
    rt.paste("no match");
    step(rt);
    visible_controls(rt, &["archive-search", "archive-clear"])?;
    ensure!(rt.find("agent-resume/b").is_none());
    tap(rt, "archive-clear")?;
    ensure!(focused(rt, "archive-search") && rt.find("archive-clear").is_none());
    visible_controls(rt, &["agent-resume/b"])?;
    ensure!(rt.find("agent-resume/a").is_none(), "Clearing search removed the provider filter");
    tap(rt, "archive-toggle-filters")?;
    tap(rt, "archive-all")?;
    rt.set_keyboard_inset(580.0);
    step(rt);
    ensure!(
        focused(rt, "archive-search"),
        "Short IME dropped archive search focus"
    );
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-archive-scroll", "agent-resume/a"));
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("archive-keyboard-actions.png"))?;
    visible_controls(rt, &["agent-resume/a", "archive-visibility/a"])?;
    rt.set_keyboard_inset(0.0);
    step(rt);
    let targets = [
        "archive-search",
        "archive-all",
        "archive-claude",
        "archive-codex",
        "archive-hidden",
        "archive-hide-older",
        "agent-resume/a",
        "agent-rename/a",
        "archive-visibility/a",
    ];
    visible_controls(rt, &targets)?;
    for key in targets {
        let (rect, _) = rt.presented(key).context("Missing archive control")?;
        ensure!(
            rect[2] >= 44.0 && rect[3] >= 44.0,
            "Touch target {key}: {rect:?}"
        );
    }
    android_back(rt);
    for _ in 0..15 {
        step(rt);
    }
    rt.update(|s, _| {
        for session in Arc::make_mut(&mut s.snapshot.sessions) {
            session
                .blocks
                .retain(|block| block.block_id != previous.block);
        }
    });
    step(rt);
    tap(rt, "show-finder")?;
    ensure!(
        rt.find("finder-result/block:review").is_none()
            && !rt.elements().iter().any(|item| item
                .text
                .as_deref()
                .is_some_and(|text| text.starts_with("Previous · "))),
        "Closing a terminal must retire its Previous suggestion"
    );
    println!("PASS live and closed previous terminal, filtered search and archive touch controls");
    Ok(())
}
