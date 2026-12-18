use std::{path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use collie::{
    backend::Target,
    worker::{Command, InputRequirement, TerminalInput},
};
use rune::{Key, Runtime};
use serde_json::json;

use super::{app_chord, drag_terminal, palette_chord, screenshot, step, tap, wait};
use crate::State;

fn open(rt: &mut Runtime<State>, point: (f32, f32)) -> Result<()> {
    rt.secondary_down(point.0, point.1);
    rt.secondary_up(point.0, point.1);
    step(rt);
    ensure!(
        rt.popup_menu().is_some(),
        "Right-click did not open the terminal menu"
    );
    Ok(())
}

pub(super) fn prove(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    let (source, other) = fixture.split_once(',').context("Two terminal IDs")?;
    let output = |s: &State, wanted: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains(wanted))
    };
    wait(rt, |s| s.snapshot.frame.is_some())?;
    tap(rt, &format!("block/{source}"))?;
    wait(rt, |s| output(s, "MENU_SOURCE_READY"))?;
    let other = rt
        .state
        .snapshot
        .sessions
        .iter()
        .find(|session| session.blocks.iter().any(|block| block.block_id == other))
        .map(|session| Target {
            session: session.session_id.clone(),
            block: other.into(),
        })
        .context("Missing second terminal")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let grid = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("terminal-grid"))
        .context("Terminal grid")?
        .rect;
    let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
    let y = grid[1] + crate::terminal::CELL_H / 2.0;
    let x = grid[0] + 0.2 * cell;
    drag_terminal(rt, (x, y), (grid[0] + 16.8 * cell, y));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.rows.iter().any(|row| row.selected.is_some()))
    })?;
    screenshot(rt, &dir.join("terminal-menu-selection.png"))?;
    open(rt, (x, y))?;
    rt.resolve_popup(Some("copy"))?;
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "MENU_SOURCE_READY")
    })
    .context("Copy selection from the context menu")?;

    open(rt, (x, y))?;
    rt.resolve_popup(Some("copy-screen"))?;
    wait(rt, |_| clipboard.text().is_some_and(|text| text.contains("Review 日本")
        && text.contains("MENU_SOURCE_READY") && !text.contains("MENU_OTHER_READY")))
        .context("Copy terminal screen should include Unicode and exclude other terminals")?;

    // The pointer is on the second cell of the wide 日 glyph.
    let link = (grid[0] + 8.3 * cell, y + 2.0 * crate::terminal::CELL_H);
    open(rt, link)?;
    rt.resolve_popup(Some("copy-link"))
        .context("The visible web link should offer Copy link address")?;
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "https://example.com/review?q=1")
    })?;
    open(rt, link)?;
    rt.resolve_popup(Some("open-link"))?;
    ensure!(
        rt.take_url_requests() == ["https://example.com/review?q=1"],
        "Open web link did not use the linked destination"
    );
    let file = (x, y + crate::terminal::CELL_H);
    for (item, action) in [
        ("open-link", rune::PathAction::Open),
        ("reveal-link", rune::PathAction::Reveal),
    ] {
        open(rt, file)?;
        rt.resolve_popup(Some(item))?;
        ensure!(
            rt.take_path_requests()
                == [rune::PathRequest {
                    path: "/tmp/review.html".into(),
                    action,
                }]
                && rt.take_url_requests().is_empty(),
            "A terminal file link should request its exact local path"
        );
    }
    open(rt, (x, y + 3.0 * crate::terminal::CELL_H))?;
    ensure!(
        rt.resolve_popup(Some("open-link")).is_err(),
        "A URL with user information in its authority was offered as a browser action"
    );
    if rt.popup_menu().is_some() {
        rt.resolve_popup(None)?;
    }

    tap(rt, "terminal")?;
    clipboard.set_text("before keyboard link copy");
    rt.key(palette_chord());
    step(rt);
    rt.paste("Copy last terminal link");
    step(rt);
    ensure!(rt.find("palette-command/copy-last-terminal-link").is_some());
    rt.key(Key::Enter.into());
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "https://example.com/review?q=1")
    })
    .context("The keyboard should copy the last supported link from this terminal")?;
    rt.key(palette_chord());
    step(rt);
    rt.paste("Open last terminal link");
    step(rt);
    ensure!(rt.find("palette-command/open-last-terminal-link").is_some());
    ensure!(rt.elements().iter().any(|element| {
        element.text.as_deref() == Some("https://example.com/review?q=1")
            && element.path.contains("palette-command")
            && element.visible[2] > 0.0
    }));
    screenshot(rt, &dir.join("terminal-palette-link.png"))?;
    rt.key(Key::Enter.into());
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.find("palette-query").is_none()
            && rt.take_url_requests() == ["https://example.com/review?q=1"],
        "The keyboard action should request the exact visible URL"
    );

    clipboard.set_text("MENU_PASTE_ONCE");
    open(rt, (x, y))?;
    rt.resolve_popup(Some("paste"))?;
    wait(rt, |s| output(s, "MENU_PASTE_ONCE")).context("Paste from the terminal menu")?;
    clipboard.set_text("KEYBOARD_CLIPBOARD_OK");
    rt.key(app_chord('v'));
    rt.key(Key::Text("Z".into()).into());
    wait(rt, |s| output(s, "KEYBOARD_CLIPBOARD_OKZ"))
        .context("Paste should precede the next keystroke")?;

    clipboard.set_text("STALE_MENU_ACTION");
    open(rt, (x, y))?;
    rt.update(|s, tx| s.open_terminal(&other, tx));
    wait(rt, |s| output(s, "MENU_OTHER_READY"))?;
    if rt.popup_menu().is_some() {
        rt.resolve_popup(Some("paste"))?;
    }
    for _ in 0..12 {
        step(rt);
        ensure!(
            !output(&rt.state, "STALE_MENU_ACTION"),
            "A menu left open on another terminal redirected a paste"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let (delayed, receive) = tokio::sync::oneshot::channel();
    rt.update(|s, _| {
        s.send(Command::Input(
            other.clone(),
            TerminalInput::Clipboard(receive),
            s.snapshot.connection_epoch,
            InputRequirement::Frame,
        ));
    });
    rt.key(Key::Text("X".into()).into());
    for _ in 0..8 {
        step(rt);
        ensure!(
            !output(&rt.state, "X"),
            "A keystroke passed a pending clipboard read"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        delayed
            .send(json!({"type": "paste", "payload": {"text": "BEFORE_"}}))
            .is_ok(),
        "Clipboard read expired early"
    );
    wait(rt, |s| output(s, "BEFORE_X"))?;

    let (expired, receive) = tokio::sync::oneshot::channel();
    rt.update(|s, _| {
        s.send(Command::Input(
            other.clone(),
            TerminalInput::Clipboard(receive),
            s.snapshot.connection_epoch,
            InputRequirement::Frame,
        ));
    });
    rt.key(Key::Text("Y".into()).into());
    wait(rt, |s| output(s, "BEFORE_XY"))
        .context("An expired clipboard read must release the next keystroke")?;
    ensure!(
        expired
            .send(json!({"type": "paste", "payload": {"text": "EXPIRED_PASTE"}}))
            .is_err(),
        "An expired paste accepted a late clipboard response"
    );
    tap(rt, &format!("block/{source}"))?;
    wait(rt, |s| output(s, "MENU_SOURCE_READY"))?;
    tap(rt, "terminal")?;
    rt.key(palette_chord());
    step(rt);
    rt.paste("Open last terminal link");
    step(rt);
    ensure!(rt.find("palette-command/open-last-terminal-link").is_some());
    rt.update(|s, tx| s.open_terminal(&other, tx));
    wait(rt, |s| output(s, "MENU_OTHER_READY"))?;
    ensure!(
        rt.find("palette-command/open-last-terminal-link").is_none(),
        "A palette opened on one terminal must drop its link after a terminal switch"
    );
    ensure!(rt.take_url_requests().is_empty());
    if rt.find("palette-query").is_some() {
        rt.key(Key::Escape.into());
        step(rt);
    }
    println!("PASS keyboard link actions use the focused terminal and disappear after switching");
    println!("PASS the terminal menu and keyboard paste are scoped to the selected Rex terminal");
    tap(rt, &format!("block/{source}"))?;
    wait(rt, |s| output(s, "MENU_SOURCE_READY"))?;
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    let grid = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("terminal-grid"))
        .context("Compact terminal grid")?
        .rect;
    let y = grid[1] + crate::terminal::CELL_H / 2.0;
    let x = grid[0] + 4.2 * cell;
    rt.touch(6, rune::TouchPhase::Started, x, y, 1.0);
    rt.frame(1.6);
    rt.touch(6, rune::TouchPhase::Ended, x, y, 1.7);
    rt.resolve_popup(Some("select-text"))
        .context("Long-press should offer text selection")?;

    step(rt);
    ensure!(rt.find("terminal-touch-selection").is_some());
    let end = grid[0] + 12.8 * cell;
    rt.touch(7, rune::TouchPhase::Started, x, y, 2.0);
    rt.touch(7, rune::TouchPhase::Moved, end, y, 2.05);
    rt.touch(7, rune::TouchPhase::Ended, end, y, 2.1);
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.rows.iter().any(|row| row.selected.is_some()))
    })?;
    screenshot(rt, &dir.join("terminal-touch-selection.png"))?;
    let tree = rt.accessibility_json();
    let copy = super::accessibility_node(&tree, "terminal-touch-copy").context("Copy selection")?;
    ensure!(copy["name"] == "Copy terminal selection", "Accessible Copy action: {copy}");
    let (x_copy, y_copy) = rt.find("terminal-touch-copy").context("Copy action")?;
    rt.touch(8, rune::TouchPhase::Started, x_copy, y_copy, 3.0);
    rt.touch(8, rune::TouchPhase::Ended, x_copy, y_copy, 3.05);
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "_SOURCE_R")
    })
    .context("Touch selection should copy the exact substring")?;
    ensure!(rt.find("terminal-touch-selection").is_none());

    rt.touch(9, rune::TouchPhase::Started, x, y, 4.0);
    rt.frame(4.6);
    rt.touch(9, rune::TouchPhase::Ended, x, y, 4.7);
    rt.resolve_popup(Some("select-text"))?;
    step(rt);
    ensure!(rt.find("terminal-touch-selection").is_some());
    crate::proof::android_back(rt);
    ensure!(
        rt.find("terminal-touch-selection").is_none()
            && rt.find("compact-terminal-input").is_some(),
        "Android Back should exit selection and restore the input deck"
    );

    tap(rt, "terminal-actions")?;
    tap(rt, "rex-details")?;
    wait(rt, |s| crate::rex_ui::inspected(s))?;
    screenshot(rt, &dir.join("terminal-details.png"))?;
    tap(rt, "rex-close")?;
    ensure!(rt.state.rex_details.is_none());
    let artifact = dir.join("preview.md");
    std::fs::write(
        &artifact,
        "# Preview verified\n\nThis is plain text. <script>neverExecuted()</script>",
    )?;
    let link = collie::terminal_screen::WebLink::file(&artifact).context("File link")?;
    rt.update(|s, tx| {
        let target = s.snapshot.selected.clone().unwrap();
        crate::rex_ui::preview(s, &target, &link, tx);
    });
    wait(rt, |s| crate::rex_ui::file_confirm(s))?;
    screenshot(rt, &dir.join("terminal-file-confirm.png"))?;
    tap(rt, "rex-download")?;
    wait(rt, crate::rex_ui::file_loaded)?;
    screenshot(rt, &dir.join("terminal-file.png"))?;
    tap(rt, "rex-close")?;
    tap(rt, "terminal-actions")?;
    super::visible_controls(rt, &["terminal-select-text", "terminal-copy-screen"])?;
    screenshot(rt, &dir.join("terminal-copy-actions.png"))?;
    tap(rt, "terminal-select-text")?;
    ensure!(rt.find("terminal-touch-selection").is_some());
    // Horizontal selection at the terminal edge must not open a drawer.
    let left = grid[0] + 1.0;
    rt.touch(12, rune::TouchPhase::Started, left, y, 4.8);
    rt.touch(12, rune::TouchPhase::Moved, left + 100.0, y, 4.85);
    step(rt);
    ensure!(rt.state.drawer_drag.is_none() && rt.state.compact_drawer.is_none());
    rt.touch(12, rune::TouchPhase::Cancelled, left + 100.0, y, 4.9);
    step(rt);
    tap(rt, "terminal-touch-cancel")?;
    tap(rt, "terminal-actions")?;
    let expected = rt.state.snapshot.frame.as_ref().context("Active terminal")?.logical_contents();
    tap(rt, "terminal-copy-screen")?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some(expected.trim_end_matches('\n'))
        && expected.contains("MENU_SOURCE_READY") && !expected.contains("MENU_OTHER_READY"),
        "Copy terminal screen should include only the selected terminal grid");
    screenshot(rt, &dir.join("terminal-copy-confirmation.png"))?;
    ensure!(super::focused(rt, "terminal"));
    println!("PASS terminal actions expose selection and drag-free copy scoped to the live grid");
    tap(rt, "terminal")?;
    let (x, y) = rt.find("show-finder").context("Compact Search button")?;
    rt.touch(10, rune::TouchPhase::Started, x, y, 5.0);
    rt.touch(10, rune::TouchPhase::Ended, x, y, 5.05);
    step(rt);
    let (x, y) = rt
        .find("finder-commands")
        .context("Compact Search should offer Commands")?;
    super::visible_controls(rt, &["finder-input", "finder-commands", "finder-close"])?;
    screenshot(rt, &dir.join("compact-finder-commands.png"))?;
    rt.touch(11, rune::TouchPhase::Started, x, y, 6.0);
    rt.touch(11, rune::TouchPhase::Ended, x, y, 6.05);
    step(rt);
    ensure!(rt.find("finder-input").is_none() && super::focused(rt, "palette-query"));
    clipboard.set_text("before touch link copy");
    rt.paste("Copy last terminal link");
    rt.set_viewport((320.0, 800.0), 1.0);
    step(rt);
    let title = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("palette-title/copy-last-terminal-link"))
        .context("Compact palette link title")?;
    ensure!(
        title.visible[2] >= 150.0,
        "The terminal URL should leave room for the command title"
    );
    screenshot(rt, &dir.join("compact-palette-link.png"))?;
    let (x, y) = rt
        .find("palette-command/copy-last-terminal-link")
        .context("Finder should preserve the focused terminal for palette commands")?;
    rt.touch(12, rune::TouchPhase::Started, x, y, 7.0);
    rt.touch(12, rune::TouchPhase::Ended, x, y, 7.05);
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "https://example.com/review?q=1")
    })?;
    ensure!(super::focused(rt, "terminal"));
    println!("PASS compact Search opens the palette by touch and keeps the focused Rex terminal");

    println!("PASS touch selection copies exact terminal output and responds to Android Back");
    Ok(())
}
