//! Follow a published task report from its Rex terminal into Review.
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use collie::backend::Target;
use rune::{Key, Runtime};

use super::{preview_contains, tap_patch_option};
#[cfg(target_os = "macos")]
use crate::proof::{app_chord, terminal_prefix_chord};
use crate::{
    State,
    proof::{screenshot, step, tap, wait},
    review_ui::{self, Detail},
};

fn prove_rejected_paste(rt: &mut Runtime<State>, dir: &Path, gate: &Path) -> Result<()> {
    const PASTE: &str = "review-question-prepare";
    rt.set_viewport((510.0, 430.0), 1.0);
    step(rt);
    crate::proof::return_on(rt, PASTE)?;
    wait(rt, |_| gate.with_extension("waiting").is_file())
        .context("The fixture Rex transport should hold precisely the current paste")?;
    crate::proof::visible_controls(
        rt,
        &["review-draft-preparing", "review-question-copy", PASTE],
    )?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(PASTE) && node.inert)
            && rt.find("review-agent-handoff-ready").is_none(),
        "Pending paste should keep the action row visible and pause its controls"
    );
    let revision = rt.state.terminal_interaction_revision;
    rt.key(Key::Enter.into());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.terminal_interaction_revision == revision
            && rt.find("review-draft-preparing").is_some(),
        "Pending paste should neither resend on Return nor close on Escape"
    );
    screenshot(rt, &dir.join("review-paste-pending-125.png"))?;
    std::fs::write(gate.with_extension("reject"), b"reject")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        step(rt);
        if rt.find("review-draft-error").is_some() && crate::proof::focused(rt, PASTE) {
            break;
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "The rejected paste should restore its button"
        );
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    crate::proof::visible_controls(rt, &["review-draft-error", "review-draft-field", PASTE])?;
    ensure!(
        rt.find("review-agent-handoff-ready").is_none(),
        "A Rex rejection should leave the prepared draft in the editor"
    );
    screenshot(rt, &dir.join("review-paste-rejected-125.png"))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    Ok(())
}

fn activate_scope_control(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    crate::proof::visible_controls(rt, &[key])?;
    rt.update(|_, tx| tx.focus(key, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    );
    rt.key(Key::Enter.into());
    step(rt);
    let patch = rt.state.review.patch_keyboard_target();
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(patch)),
        "Return on {key} should restore keyboard focus to the patch"
    );
    Ok(())
}

pub(super) fn proof(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::reports::{Binding, PatchLinkError, open_patch_link, published};
    let routes: std::collections::HashMap<String, String> =
        serde_json::from_str(&std::env::var("COLLIE_REPORT_LINK_ROUTES")?)?;
    let fragment = |name: &str| -> Result<&str> {
        routes
            .get(name)
            .and_then(|route| route.strip_prefix('#'))
            .context("Missing hosted report fragment")
    };
    let tasks: std::collections::HashMap<String, Target> =
        serde_json::from_str(&std::env::var("COLLIE_REPORT_LINK_TASKS")?)?;
    let claude = tasks
        .get("claude")
        .context("No Claude task for the report")?;
    let codex = tasks.get("codex").context("No Codex task for the report")?;
    rt.update(|s, tx| s.show_task(claude, tx));
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(claude) && s.attention.reports.len() == 2
    })?;
    let binding = |target: &Target| -> Result<Binding> {
        let report =
            published(&rt.state, target).context("The fixture did not publish its report")?;
        Ok(Binding {
            target: target.clone(),
            id: report.id.clone(),
        })
    };
    let report = binding(claude)?;
    let foreign = binding(codex)?;
    #[cfg(collie_webview)]
    if std::env::var_os("COLLIE_LOCAL_REPORT_REOPEN_PROOF").is_some() {
        for report in [&report, &foreign] {
            prove_local_report_reopen(rt, dir, report, fragment("unstaged-group")?)?;
            prove_folded_report_comment(rt, dir, report)?;
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if let Some(receipt) = std::env::var_os("COLLIE_REPORT_BRIDGE_FIXTURE") {
        prove_report_browser_chain(
            rt,
            dir,
            &report,
            codex,
            Path::new(&receipt),
            fragment("new")?,
        )?;
    }
    let forged_id = Binding {
        target: report.target.clone(),
        id: foreign.id.clone(),
    };
    let link = fragment("new")?;
    rt.update(|s, tx| {
        let worker = s.hq_worker.take();
        let during_outage = open_patch_link(s, &report, link, tx);
        s.hq_worker = worker;
        assert_eq!(during_outage, Err(PatchLinkError::Disconnected));
        assert!(open_patch_link(s, &foreign, link, tx).is_err());
        assert!(open_patch_link(s, &forged_id, link, tx).is_err());
        assert_eq!(
            open_patch_link(
                s,
                &report,
                "collie-review?pr=sample%2Falpha%232&file=src%2Fa%20small%20b%20test.rs",
                tx
            ),
            Err(PatchLinkError::UnlinkedPull)
        );
        assert!(
            open_patch_link(
                s,
                &report,
                "collie-review?pr=sample%2Falpha%231&file=%2E%2E%2FREADME",
                tx
            )
            .is_err()
        );
        assert!(!s.review.open);
    });
    rt.update(|s, tx| open_patch_link(s, &report, link, tx).unwrap());
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#1")
            && s.review.file().is_some_and(|file| {
                file.path == "src/a small b test.rs"
                    && s.review
                        .highlight
                        .and_then(|index| file.lines.get(index))
                        .is_some_and(|line| line.new == Some(3))
            })
            && s.review_agent_route()
                .is_some_and(|route| route.target == *claude)
    })?;
    ensure!(
        rt.state
            .review
            .report_origin
            .as_ref()
            .is_some_and(|source| source.id == report.id),
        "The patch must preserve its exact report origin",
    );
    screenshot(rt, &dir.join("report-patch-anchor.png"))?;

    let focused_patch = |s: &State| {
        let file = s.review.file().expect("The report opened a file");
        file.hunks.len() > 1
            && s.review
                .scoped_file_rail()
                .is_some_and(|rail| rail.as_ref() == [s.review.file])
            && s.review
                .report_file(s.review.file)
                .is_some_and(|selection| {
                    selection.hunks.len() == 1
                        && selection.hunks[0].start == file.hunks[0]
                        && selection.hunks[0].end == file.hunks[1]
                })
    };
    ensure!(
        focused_patch(&rt.state),
        "A single-file finding should show only its file and linked hunk"
    );
    ensure!(
        rt.find("review-queue").is_none()
            && rt.find("review-agent-questions").is_none()
            && rt.find("diff-files").is_none()
            && rt.find("diff-report-files").is_none(),
        "A single-file report finding should open without redundant rails or pickers"
    );
    let marked_question = std::env::var("COLLIE_MARKED_REVIEW_QUESTION")?;
    wait(rt, |s| {
        s.attention
            .questions
            .iter()
            .any(|item| item.id == marked_question)
    })?;
    tap(rt, &format!("diff-question/{marked_question}"))?;
    let marked_card = review_ui::questions::card_key(&marked_question);
    ensure!(
        rt.find("review-agent-questions").is_some()
            && rt
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(&marked_card) && element.focused }),
        "The line marker must open and focus its exact question in the report patch",
    );
    rt.update(|_, tx| tx.focus(review_ui::diff::SCROLL, true));
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(rt.find("review-agent-questions").is_none());
    let line = rt.state.review.highlight;
    let wrap = rt.state.review.display.wrap_lines;
    let layout_key: rune::KeyEvent = Key::Text("s".into()).into();
    rt.key(layout_key.clone());
    rt.repeat_key(layout_key);
    step(rt);
    ensure!(
        rt.state.review.display.layout == review_ui::Layout::Split
            && rt.state.review.highlight == line
    );
    rt.key(Key::Text("w".into()).into());
    step(rt);
    ensure!(rt.state.review.display.wrap_lines != wrap && rt.state.review.highlight == line);
    rt.key(Key::Text("w".into()).into());
    step(rt);

    let file = rt.state.review.file().unwrap();
    ensure!(
        rt.state.review.patch_rows(file).len() < file.split.len(),
        "Split view should also hide unrelated rows"
    );
    rt.update(|_, tx| tx.focus(review_ui::diff::SCROLL, true));
    rt.key(Key::Text("l".into()).into());
    step(rt);
    ensure!(rt.state.review.scoped_file_rail().is_none());
    let file = rt.state.review.file().unwrap();
    ensure!(rt.state.review.patch_rows(file).len() == file.split.len());
    rt.key(Key::Text("l".into()).into());
    step(rt);
    ensure!(
        focused_patch(&rt.state),
        "Returning to the finding should restore the scope"
    );
    let multi = fragment("multi")?;
    rt.update(|s, tx| open_patch_link(s, &report, multi, tx).unwrap());
    step(rt);
    prove_multiple_hunks(rt, dir)?;
    prove_selection_report_link(rt, &report, dir)?;
    rt.update(|s, tx| open_patch_link(s, &report, fragment("deep-group").unwrap(), tx).unwrap());
    wait(rt, |s| {
        s.review.file().is_some_and(|file| {
            file.path == "src/large.txt"
                && s.review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| line.new == Some(23981))
        })
    })?;
    let deep_context = copy_report_context(rt)?;
    ensure!(
        deep_context.contains("ANCHOR: visible deep link near the end")
            && deep_context.contains("    42")
            && deep_context.contains("earlier hunk rows omitted")
            && !deep_context.contains("numbered changed fixture line 00001")
            && deep_context.len() < 12 * 1024,
        "The copied context must center on a linked line even deep inside a long hunk",
    );
    rt.update(|s, tx| {
        s.review.display.layout = review_ui::Layout::Auto;
        s.review.reveal(tx);
    });
    step(rt);

    let deleted = fragment("old")?;
    rt.update(|s, tx| open_patch_link(s, &report, deleted, tx).unwrap());
    step(rt);
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/removed.txt"
                && rt
                    .state
                    .review
                    .highlight
                    .and_then(|index| file.lines.get(index))
                    .is_some_and(|line| line.old == Some(1) && line.new.is_none())
        }),
        "The report should reach a deletion on the old side"
    );

    let file = fragment("file")?;
    rt.update(|s, tx| open_patch_link(s, &report, file, tx).unwrap());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/large.txt")
            && rt.state.review.highlight.is_none(),
        "A report may link to a file without a line"
    );
    let missing_file = fragment("missing-file")?;
    rt.update(|s, tx| open_patch_link(s, &report, missing_file, tx).unwrap());
    step(rt);
    ensure!(
        rt.state.review.file().is_none()
            && rt.find("report-file-unavailable").is_some()
            && rt
                .state
                .review
                .message
                .as_deref()
                .is_some_and(|text| { text.contains("src/no-longer-in-patch.rs") }),
        "A missing report file must identify the requested path and avoid showing an unrelated diff"
    );
    screenshot(rt, &dir.join("report-patch-missing-file.png"))?;
    tap(rt, "report-patch-file-picker")?;
    ensure!(
        rt.find("diff-file-query").is_some(),
        "The missing file should offer the patch file picker"
    );
    rt.key(Key::Escape.into());
    step(rt);
    let group_link = fragment("group")?;
    rt.update(|s, tx| open_patch_link(s, &report, group_link, tx).unwrap());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt")
    );
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Linked files must keep the full patch available");
    };
    let untouched =
        review_ui::linked_file(diff, "src/large.txt").context("Unlinked fixture file")?;
    ensure!(
        rt.state
            .review
            .scoped_file_rail()
            .is_some_and(|files| files.len() == 2)
            && rt.find(&review_ui::diff::file_key(untouched)).is_none(),
        "Opening a report finding should show only its linked files in the rail"
    );
    rt.update(|s, tx| {
        s.review.highlight = s
            .review
            .file()
            .and_then(|file| file.lines.iter().position(|line| line.old == Some(1)));
        tx.focus("diff-scroll", true);
    });
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
            && rt.state.review.highlight.is_some(),
        "Up should skip unrelated files when moving through a linked patch"
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt")
            && rt.state.review.highlight.is_some(),
        "Down should return through the same linked scope"
    );
    rt.update(|_, tx| tx.focus("diff-scroll", false));
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
            && rt.state.review.scoped_file_rail().is_some(),
        "Previous file should skip unrelated files in a report's patch"
    );
    wait(rt, |s| s.review.thread_anchors.contains_key("deep-thread"))?;
    for _ in 0..4 {
        rt.key(Key::Text("]".into()).into());
        step(rt);
        ensure!(
            rt.state.review.thread_preview.is_some()
                && rt
                    .state
                    .review
                    .file()
                    .is_some_and(|file| file.path == "src/a small b test.rs")
                && rt.state.review.scoped_file_rail().is_some(),
            "Thread navigation should stay inside the linked files"
        );
    }
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(Key::Text("n".into()).into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt"),
        "Next file should skip unrelated files in a report's patch"
    );
    let before_narrow = rt.window_viewport();
    for (width, time) in [(320.0, 0.0), (256.0, 0.2)] {
        rt.set_viewport((width * 2.0 + 24.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [width, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        step(rt);
        rt.update(|s, tx| {
            crate::command_ui::navigation::set_confirmation(
                s,
                "Linked changes copied",
                "Copied linked changes",
                tx,
            );
        });
        step(rt);
        screenshot(
            rt,
            &dir.join(if width == 320.0 {
                "report-linked-patch-narrow-keyboard.png"
            } else {
                "report-linked-patch-256-keyboard.png"
            }),
        )?;
        ensure!(
            rt.find("navigation-feedback-overlay").is_none(),
            "Copy feedback should leave patch controls clear at {width} points"
        );
        crate::proof::visible_controls(rt, &["navigation-feedback", "diff-next-unviewed"])?;
        let (patch, _) = rt.presented("diff-scroll").context("Narrow linked patch")?;
        ensure!(
            patch[3] >= 21.0 && patch[1] + patch[3] <= 180.5,
            "Keep code visible above the keyboard in a {width}-point report-linked patch: {patch:?}"
        );
        let (linked, _) = rt
            .presented("diff-report-files")
            .context("Linked files control in the narrow patch")?;
        ensure!(
            linked[2] >= 100.0 && linked[3] >= 44.0
                && linked[0] + linked[2] <= width + 0.5 && linked[1] + linked[3] <= 180.5,
            "The linked file path should have room to read and tap above the keyboard: {linked:?}"
        );
        if width < 300.0 {
            let filename = rt
                .elements()
                .into_iter()
                .find(|item| item.key.as_deref() == Some("diff-summary-filename"))
                .context("Missing compact filename")?;
            let text_width = rune::text::measure(
                "removed.txt",
                &[],
                crate::ui::font(12.0, 400.0).mono(),
                None,
            ).0;
            ensure!(
                filename.text.as_deref() == Some("removed.txt") && filename.visible[2] >= text_width - 0.5,
                "The narrow patch should show the complete filename in {:.1}pt with {:.1}pt available",
                text_width, filename.visible[2]
            );
        }
        let patch_file = rt.state.review.file;
        let (x, y) = (linked[0] + linked[2] / 2.0, linked[1] + linked[3] / 2.0);
        rt.touch(120, rune::TouchPhase::Started, x, y, time);
        rt.touch(120, rune::TouchPhase::Ended, x, y, time + 0.05);
        step(rt);
        ensure!(
            !crate::proof::focused(rt, "diff-file-query"),
            "A touch should open the file picker without taking space for the keyboard"
        );
        crate::proof::visible_controls(rt, &[
            "diff-file-query",
            "diff-pick-report",
            "diff-pick-files",
            "diff-pick-hunks",
            "diff-file-picker-close",
        ])?;
        screenshot(
            rt,
            &dir.join(if width == 320.0 {
                "report-linked-files-narrow-keyboard.png"
            } else {
                "report-linked-files-256-keyboard.png"
            }),
        )?;
        tap(rt, "diff-file-query")?;
        ensure!(
            crate::proof::focused(rt, "diff-file-query"),
            "Tapping the search field should enable typing in the file picker"
        );
        crate::proof::android_back(rt);
        ensure!(rt.state.review.file == patch_file && rt.state.review.scoped_file_rail().is_some());
    }
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    rt.set_viewport(before_narrow, 1.0);
    step(rt);
    crate::proof::return_on(rt, "diff-report-files")?;
    ensure!(
        crate::proof::focused(rt, "diff-file-query"),
        "Return on Linked files should focus its search"
    );
    let highlight = |rt: &Runtime<State>| {
        crate::proof::search_highlight(rt, "diff-file-query", "diff-file-picker-results")
    };
    let selected = format!("diff-file-pick/{}", rt.state.review.file);
    ensure!(highlight(rt)?.as_deref() == Some(selected.as_str()));
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("2 of 2 linked files")),
        "The report chooser should only display its linked files"
    );
    ensure!(
        rt.find("report-missing-related").is_some(),
        "Report file lists should account for missing requested files"
    );
    ensure!(rt.find("diff-file-picker-heading").is_some());
    screenshot(rt, &dir.join("report-patch-linked-files.png"))?;
    let before = rt.window_viewport();
    rt.set_viewport((740.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [300.0, 0.0, 20.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    for _ in 0..4 {
        step(rt);
    }
    let within_pane = |rt: &Runtime<State>| -> Result<()> {
        let ([x, y, width, height], _) = rt
            .presented("diff-file-picker-dialog")
            .context("Review picker on the folded display")?;
        ensure!(
            x >= 320.0 && x + width <= 740.5 && y >= 0.0 && y + height <= 180.5,
            "Review picker crosses the hinge or keyboard: [{x}, {y}, {width}, {height}]"
        );
        ensure!(
            rt.find("diff-file-picker-heading").is_none(),
            "The compact header should use the scope tabs without a second title"
        );
        let controls = [
            "diff-pick-report",
            "diff-pick-files",
            "diff-pick-hunks",
            "diff-file-picker-close",
        ];
        crate::proof::visible_controls(rt, &["diff-file-query"])?;
        crate::proof::visible_controls(rt, &controls)?;
        for key in controls {
            let ([_, _, width, height], _) = rt.presented(key).with_context(|| key.to_owned())?;
            ensure!(
                width >= 44.0 && height >= 44.0,
                "{key} touch target is too small"
            );
        }
        Ok(())
    };
    within_pane(rt)?;
    let (patch_viewport, _) = rt.presented("diff-scroll").context("Folded patch viewport")?;
    ensure!(
        patch_viewport[3] >= 18.0 && patch_viewport[1] + patch_viewport[3] <= 180.5,
        "Review should keep a code line within its short display area: {patch_viewport:?}"
    );
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt"),
        "Showing the keyboard must preserve the picker’s source file"
    );
    rt.ime(rune::Ime::Commit("removed".into()));
    step(rt);
    ensure!(highlight(rt)?.as_deref() == Some(selected.as_str()));
    crate::proof::visible_controls(rt, &[selected.as_str()])?;
    let (pixels, image_width) =
        crate::proof::capture(rt, &dir.join("report-patch-files-fold-keyboard.png"))?;
    let below_keyboard = 205;
    let row_start = below_keyboard * image_width as usize * 4;
    let canvas = &pixels[row_start..row_start + 4];
    let under_patch = &pixels[row_start + 325 * 4..row_start + 735 * 4];
    ensure!(
        under_patch.as_chunks::<4>().0.iter().all(|pixel| pixel.as_slice() == canvas),
        "The Review path footer paints below the usable display area"
    );
    let (x, y) = rt.find("diff-pick-hunks").context("Hunks scope")?;
    rt.touch(121, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(121, rune::TouchPhase::Ended, x, y, 0.05);
    step(rt);
    within_pane(rt)?;
    ensure!(crate::proof::focused(rt, "diff-file-query"));
    crate::proof::visible_controls(rt, &["diff-hunk-pick/0"])?;
    screenshot(rt, &dir.join("report-patch-hunks-fold-keyboard.png"))?;
    crate::proof::return_on(rt, "diff-pick-report")?;
    ensure!(highlight(rt)?.as_deref() == Some(selected.as_str()));
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    crate::proof::visible_controls(
        rt,
        &[
            "diff-file-picker-dialog",
            "diff-file-query",
            "diff-pick-report",
            "diff-pick-files",
            "diff-file-picker-close",
        ],
    )?;
    let a11y = rt.accessibility_json();
    let linked = crate::proof::accessibility_node(&a11y, "diff-pick-report")
        .context("Linked scope should appear in the accessibility tree")?;
    ensure!(
        linked["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|state| state == "selected")),
        "The linked scope should announce itself as selected"
    );
    screenshot(rt, &dir.join("report-patch-linked-files-narrow.png"))?;
    rt.update(|_, tx| tx.focus("diff-pick-report", true));
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| { item.focused && item.key.as_deref() == Some("diff-pick-files") })
            && rt
                .elements()
                .iter()
                .any(|item| item.text.as_deref() == Some("2 of 2 linked files")),
        "Arrows should browse scope tabs without leaving the linked files"
    );
    rt.update(|_, tx| tx.focus("diff-file-query", false));
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(before, 1.0);
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(highlight(rt)?.is_some_and(|active| active != selected));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
            && rt.state.review.report_origin.as_ref() == Some(&report),
        "Selecting the next linked file should stay in the report’s exact pull request"
    );
    tap(rt, "diff-next-unviewed")?;
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt"),
        "Next unviewed should stay among the report's linked files"
    );
    tap(rt, "diff-report-files")?;
    crate::proof::return_on(rt, "diff-pick-files")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("5 of 5 files")),
        "Return should switch the same chooser to all changed PR files"
    );
    let Detail::Diff(patch) = &rt.state.review.detail else {
        bail!("Expected the report's revision in the file picker");
    };
    let rename = patch
        .files
        .iter()
        .position(|file| file.path == "src/café relocated.txt")
        .context("The report fixture should include a renamed file")?;
    let a11y = rt.accessibility_json();
    let rename = crate::proof::accessibility_node(&a11y, &format!("diff-file-pick/{rename}"))
        .context("Renamed file should appear among the changes")?;
    ensure!(
        rename["name"] == "src/café.txt → src/café relocated.txt",
        "A renamed file should announce both paths, got {rename}"
    );
    crate::proof::return_on(rt, "diff-pick-report")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("2 of 2 linked files"))
            && rt.state.review.report_origin.as_ref() == Some(&report),
        "Return should restore the originally linked file set"
    );
    crate::proof::return_on(rt, "diff-pick-files")?;
    rt.paste("src/large.txt");
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/large.txt")
            && rt.state.review.scoped_file_rail().is_none(),
        "Choosing an unlinked file should reopen the full patch rail"
    );
    activate_scope_control(rt, "diff-scope-linked")?;
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/removed.txt"
                && rt
                    .state
                    .review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| line.old == Some(1) && line.new.is_none())
        }) && rt.state.review.scoped_file_rail().is_some(),
        "Returning to linked files should restore the original deletion, including its old-side line"
    );
    screenshot(rt, &dir.join("report-patch-return-to-deletion.png"))?;
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    rt.key(crate::proof::app_chord('f'));
    step(rt);
    ensure!(
        rt.find("diff-find-input").is_some(),
        "Find should open in the linked patch"
    );
    let mut select_all = crate::proof::app_chord('a');
    select_all.mods.shift = false;
    rt.key(select_all);
    step(rt);
    rt.paste("23990");
    step(rt);
    rt.update(|_, tx| tx.focus_when_shown("diff-find-scope", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    let nodes = rt.elements();
    let scope = nodes
        .iter()
        .find(|node| node.key.as_deref() == Some("diff-find-scope"))
        .and_then(|node| node.label.as_deref());
    let search_text: Vec<_> = nodes
        .iter()
        .filter(|node| node.path.contains("diff-find"))
        .map(|node| (node.key.as_deref(), node.label.as_deref(), node.focused))
        .collect();
    ensure!(
        scope == Some("Search scope. Linked changes"),
        "Return should switch to Linked changes. Found {search_text:?}"
    );
    ensure!(
        nodes
            .iter()
            .any(|node| node.text.as_deref() == Some("No matches")),
        "The current query should find no linked code"
    );
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/removed.txt"),
        "Finding no linked match should preserve the exact linked deletion"
    );
    ensure!(
        nodes.iter().any(|node| node.text.as_deref() == Some("−1"))
            && nodes
                .iter()
                .all(|node| node.text.as_deref() != Some("+0 −1")),
        "A deleted file's heading should show the number of removed lines"
    );
    crate::proof::visible_controls(rt, &["diff-find-scope", "diff-find-next"])?;
    screenshot(rt, &dir.join("report-find-linked-changes-125.png"))?;
    tap(rt, "diff-find-scope")?;
    for _ in "23990".chars() {
        rt.key(Key::Backspace.into());
    }
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("diff-find-input").is_none(),
        "Escape should close patch Find"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focused && node.key.as_deref() == Some(review_ui::diff::SCROLL) }),
        "Closing linked Find should restore the patch's keyboard focus"
    );
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs"),
        "Returning to linked files should leave keyboard file navigation active"
    );
    rt.key(Key::Text("n".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/removed.txt"
                && rt
                    .state
                    .review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| line.old == Some(1) && line.new.is_none())
        }),
        "Revisiting the primary file with the keyboard should restore the linked deletion"
    );
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    prove_linked_rail_refresh(rt)?;
    step(rt);
    let moved = fragment("moved")?;
    let mut accepted = false;
    rt.update(|s, tx| {
        accepted = open_patch_link(s, &report, moved, tx).is_ok();
    });
    ensure!(
        accepted,
        "A report should accept an exact statement as a line guard"
    );
    step(rt);
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/a small b test.rs"
                && rt
                    .state
                    .review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| line.new == Some(3) && line.text.trim() == "42")
        }),
        "An exact report reference should follow the same statement if its line moved"
    );
    screenshot(rt, &dir.join("report-patch-moved-line.png"))?;

    let stale = fragment("stale")?;
    rt.update(|s, tx| open_patch_link(s, &report, stale, tx).unwrap());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
            && rt.state.review.highlight.is_none()
            && rt
                .state
                .review
                .message
                .as_deref()
                .is_some_and(|text| text.contains("Linked line text")),
        "A stale report should show the file with a clear message and no misleading line highlight"
    );
    screenshot(rt, &dir.join("report-patch-stale-line.png"))?;

    for route in ["stale-primary-with-related", "missing-primary-with-related"] {
        let linked = fragment(route)?;
        rt.update(|s, tx| open_patch_link(s, &report, linked, tx).unwrap());
        step(rt);
        let review = &rt.state.review;
        ensure!(
            review.file().is_some_and(|file| {
                file.old_path.as_deref() == Some("src/café.txt")
                    && review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| {
                            line.old == Some(11) && line.source_text() == "previous wording"
                        })
            }) && review
                .scoped_file_rail()
                .is_some_and(|files| files.as_ref() == [review.file])
                && review
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("remaining linked changes"))
                && review.report_origin.as_ref() == Some(&report),
            "{route} should open the verified related hunk with the original report still attached"
        );
        screenshot(rt, &dir.join(format!("report-patch-{route}.png")))?;
    }

    for (route, detail) in [("ambiguous", "multiple matches"), ("wrong-side", "missing")] {
        let expected = fragment(route)?;
        rt.update(|s, tx| open_patch_link(s, &report, expected, tx).unwrap());
        step(rt);
        ensure!(
            rt.state.review.highlight.is_none()
                && rt
                    .state
                    .review
                    .message
                    .as_deref()
                    .is_some_and(|text| text.contains(detail))
                && rt.state.review.report_origin.as_ref() == Some(&report),
            "The guarded report route {route} selected a misleading code line"
        );
    }

    let ambiguous_question = std::env::var("COLLIE_AMBIGUOUS_REVIEW_QUESTION")?;
    wait(rt, |s| {
        s.attention
            .questions
            .iter()
            .any(|question| question.id == ambiguous_question)
    })?;
    ensure!(
        rt.find(&format!("diff-question/{ambiguous_question}"))
            .is_none(),
        "A repeated snippet should not attach a question marker to the first line"
    );
    tap(rt, review_ui::agent::QUESTIONS_TOGGLE)?;
    rt.update(|_, tx| {
        tx.scroll_into_view_in(
            review_ui::questions::QUESTION_LIST,
            review_ui::questions::card_key(&ambiguous_question),
        );
    });
    step(rt);
    tap(rt, &format!("review-question/{ambiguous_question}"))?;
    ensure!(
        rt.state.review.highlight.is_none()
            && rt
                .state
                .review
                .message
                .as_deref()
                .is_some_and(|message| message.contains("multiple matches"))
            && rt
                .state
                .review
                .file()
                .is_some_and(|file| file.path == "src/a small b test.rs"),
        "An ambiguous question link should show the exact file without selecting a line"
    );
    screenshot(rt, &dir.join("review-ambiguous-agent-question.png"))?;

    for (route, scope, file, side, line, source) in [
        (
            "staged",
            "Staged file",
            "src/a small b test.rs",
            true,
            3,
            "42",
        ),
        (
            "unstaged",
            "Unstaged file",
            "src/a small b test.rs",
            false,
            4,
            "65",
        ),
        (
            "untracked",
            "Untracked",
            "src/café & + report.txt",
            false,
            2,
            "A new file reference",
        ),
        (
            "rename-old",
            "Staged file",
            "src/café + report renamed.txt",
            true,
            11,
            "current wording",
        ),
        (
            "rename-new",
            "Staged file",
            "src/café + report renamed.txt",
            false,
            11,
            "staged wording",
        ),
        (
            "committed",
            "Pinned commits",
            "src/large.txt",
            false,
            23981,
            "ANCHOR: visible deep link near the end",
        ),
        (
            "committed-rename",
            "Pinned commits",
            "src/café relocated.txt",
            true,
            11,
            "previous wording",
        ),
        (
            "committed-group",
            "Pinned commits",
            "src/large.txt",
            false,
            23981,
            "ANCHOR: visible deep link near the end",
        ),
        (
            "unstaged-group",
            "Unstaged",
            "src/a small b test.rs",
            false,
            4,
            "65",
        ),
        (
            "untracked-group",
            "Untracked",
            "src/café & + report.txt",
            false,
            2,
            "A new file reference",
        ),
        (
            "staged-group",
            "Staged",
            "src/café + report renamed.txt",
            true,
            11,
            "current wording",
        ),
        (
            "staged-group-second",
            "Staged",
            "src/café + report renamed.txt",
            false,
            11,
            "staged wording",
        ),
    ] {
        let link = fragment(route)?;
        if route == "staged-group-second" {
            rt.update(|s, tx| s.show_command(tx));
        }
        rt.update(|s, tx| open_patch_link(s, &report, link, tx).unwrap());
        wait(rt, |s| {
            !s.review.pending
                && matches!(
                    &s.review.selection,
                    Some(review_ui::Selection::Local { target, scope: current, .. })
                        if target == claude && current.label() == scope
                )
                && s.review.report_origin.as_ref() == Some(&report)
                && s.review.file().is_some_and(|patch| {
                    patch.path == file
                        && (!route.starts_with("rename-")
                            || patch.old_path.as_deref() == Some("src/café relocated.txt"))
                        && s.review
                            .highlight
                            .and_then(|row| patch.lines.get(row))
                            .is_some_and(|code| {
                                (if side { code.old } else { code.new }) == Some(line)
                                    && code.text.trim() == source
                            })
                })
        })
        .with_context(|| format!("Opening the {route} patch from the hosted task report"))?;
        if route.contains("-group") {
            let Detail::Diff(patch) = &rt.state.review.detail else {
                anyhow::bail!("The report group should render a native patch");
            };
            let group = rt
                .state
                .review
                .report_files
                .as_ref()
                .context("Missing report file group")?;
            ensure!(
                patch.files.len() == 2 && group.indices.len() == 2,
                "Unexpected paths in {route}"
            );
            if route.starts_with("staged-group") {
                let companion = review_ui::linked_file(patch, "src/a small b test.rs")
                    .context("Staged related file")?;
                ensure!(
                    group
                        .file(companion)
                        .is_some_and(|selection| selection.hunks.len() == 1)
                );
            }
            let expected_missing = match route {
                "unstaged-group" => None,
                "untracked-group" => Some("src"),
                _ => Some("src/missing.txt"),
            };
            ensure!(
                group
                    .missing
                    .iter()
                    .map(String::as_str)
                    .eq(expected_missing)
            );
            if route == "staged-group" {
                tap(rt, "diff-report-files")?;
                ensure!(
                    rt.find("diff-pick-files").is_none()
                        && rt.find("report-missing-related").is_some(),
                    "A local report group should offer its own files and report the missing path"
                );
                screenshot(rt, &dir.join("report-worktree-group.png"))?;
                rt.paste("a small b");
                step(rt);
                rt.key(Key::Enter.into());
                step(rt);
                ensure!(
                    rt.state
                        .review
                        .file()
                        .is_some_and(|file| file.path == "src/a small b test.rs")
                );
            }
        }
        if route.starts_with("committed") {
            ensure!(
                rt.state.review.worktree_editor_target().is_none(),
                "A pinned report link should keep its original commits read-only"
            );
        }
        if route == "unstaged" {
            screenshot(rt, &dir.join("report-worktree-patch-anchor.png"))?;
        } else if route == "committed" {
            screenshot(rt, &dir.join("report-pinned-commit-anchor.png"))?;
        } else if route == "rename-old" {
            screenshot(rt, &dir.join("report-worktree-rename.png"))?;
            tap_patch_option(rt, "local-diff-file-other")?;
            wait(rt, |s| {
                !s.review.pending
                    && s.review.report_origin.as_ref() == Some(&report)
                    && s.review.file().is_some_and(|patch| {
                        patch.path == file
                            && patch
                                .lines
                                .iter()
                                .any(|line| line.new == Some(11) && line.text == "working wording")
                    })
            })
            .context(
                "Switching sides after an old-path report link should follow the renamed file",
            )?;
        }
    }

    #[cfg(target_os = "macos")]
    if std::env::var_os("COLLIE_REPORT_BRIDGE_FIXTURE").is_some() {
        rt.update(|s, tx| {
            open_patch_link(s, &report, fragment("staged-context").unwrap(), tx).unwrap()
        });
        prove_report_context_position(rt, dir)?;
    }

    let missing_group = fragment("missing-group")?;
    rt.update(|s, tx| open_patch_link(s, &report, missing_group, tx).unwrap());
    wait(rt, |s| {
        !s.review.pending
            && s.review
                .message
                .as_deref()
                .is_some_and(|message| message.contains("src/missing-primary.rs"))
    })?;
    ensure!(
        rt.find("report-file-unavailable").is_some()
            && rt.find(review_ui::diff::REPORT_FILE_PICKER).is_some(),
        "An empty local report patch should explain the primary file and offer the missing file list"
    );
    crate::proof::return_on(rt, review_ui::diff::REPORT_FILE_PICKER)?;
    ensure!(
        crate::proof::focused(rt, "diff-file-picker-close"),
        "Return on an unavailable report's file list should focus Close"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("2 missing"))
            && rt.find("diff-pick-files").is_none(),
        "The empty group should identify both missing paths"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some("src/missing-related.rs"))
    );
    screenshot(rt, &dir.join("report-worktree-missing-group.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        crate::proof::focused(rt, review_ui::diff::REPORT_FILE_PICKER),
        "Escape should return to the exact unavailable report control"
    );

    let wrong_checkout = fragment("wrong-checkout")?;
    rt.update(|s, tx| open_patch_link(s, &report, wrong_checkout, tx).unwrap());
    wait(rt, |s| {
        !s.review.pending
            && s.review.file().is_none()
            && s.review.report_origin.as_ref() == Some(&report)
            && s.review
                .message
                .as_deref()
                .is_some_and(|message| message.contains("different checkout"))
    })
    .context("A report for another checkout must leave the patch empty")?;

    let working_copy = fragment("unstaged")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for (provider, origin) in [("CLAUDE", &report), ("CODEX", &foreign)] {
        rt.update(|s, tx| {
            s.hide_review(tx);
            s.show_task(&origin.target, tx);
        });
        wait(rt, |s| s.snapshot.selected.as_ref() == Some(&origin.target))?;
        rt.update(|s, tx| open_patch_link(s, origin, working_copy, tx).unwrap());
        wait(rt, |s| {
            s.review.highlight.is_some()
                && s.review_agent_route()
                    .is_some_and(|route| route.target == origin.target)
        })
        .with_context(|| format!("The working-copy patch should keep its {provider} agent"))?;
        let agent = rt
            .state
            .review_agent_route()
            .cloned()
            .context("Missing local agent route")?;
        if provider == "CODEX" {
            let line = rt.state.review.highlight;
            crate::proof::laptop_scale(rt, true);
            ensure!(
                rt.state.review.highlight == line && rt.state.review_agent_route() == Some(&agent),
                "Laptop reflow lost its working-copy line or agent"
            );
            rt.set_viewport((560.0, 620.0), 1.0);
            step(rt);
            crate::proof::open_diagnostics(rt)?;
            let dialog = rt
                .elements()
                .into_iter()
                .find(|node| node.key.as_deref() == Some("connection-dialog"))
                .context("Missing connection details on the narrow window")?;
            let [x, y, w, h] = dialog.rect;
            ensure!(
                x >= 0.0
                    && y >= 0.0
                    && (x + w) * rt.zoom() <= 560.0
                    && (y + h) * rt.zoom() <= 620.0,
                "The connection dialog must fit the narrow window at 125%",
            );
            crate::proof::visible_controls(
                rt,
                &[
                    "connection-copy",
                    "connection-reconnect",
                    "connection-close",
                ],
            )?;
            screenshot(rt, &dir.join("connection-dialog-narrow-125.png"))?;
            tap(rt, "connection-close")?;
            ensure!(!rt.state.connection_details.open && rt.state.review.highlight == line);
            rt.key(crate::proof::app_chord('/'));
            step(rt);
            for key in [
                "shortcuts-dialog",
                "shortcut-filter",
                "shortcut-settings",
                "close-shortcuts",
            ] {
                let node = rt
                    .elements()
                    .into_iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .with_context(|| format!("Missing {key} on the narrow window"))?;
                let [x, y, w, h] = node.rect;
                ensure!(
                    x >= 0.0
                        && y >= 0.0
                        && (x + w) * rt.zoom() <= 560.0
                        && (y + h) * rt.zoom() <= 620.0,
                    "{key} must fit the narrow window at 125%",
                );
            }
            screenshot(rt, &dir.join("shortcuts-narrow-125.png"))?;
            crate::proof::return_on(rt, "shortcut-settings")?;
            crate::proof::visible_controls(rt, &["panel-key-hints", "ui-scale-up"])?;
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(crate::proof::focused(rt, "shortcut-settings"));
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(rt.find("shortcuts-dialog").is_none() && rt.state.review.highlight == line);
            tap(rt, "show-finder")?;
            for key in ["terminal-finder", "finder-input", "finder-close"] {
                let ([x, y, w, h], _) = rt
                    .presented(key)
                    .with_context(|| format!("Missing {key} in the narrow finder"))?;
                let zoom = rt.zoom();
                ensure!(
                    x >= 0.0 && y >= 0.0 && (x + w) * zoom <= 560.0 && (y + h) * zoom <= 620.0,
                    "{key} must fit the narrow window at 125%",
                );
            }
            screenshot(rt, &dir.join("finder-narrow-125.png"))?;
            rt.paste("impossible-finder-needle-8831");
            step(rt);
            ensure!(
                rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("finder-result-count")
                        && node.text.as_deref() == Some("0 matching")
                }),
                "Finder should take keyboard input at 125%"
            );
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(rt.find("terminal-finder").is_none() && rt.state.review.highlight == line);
            rt.set_viewport((1040.0, 640.0), 1.0);
            step(rt);
            crate::proof::visible_controls(rt, &["review-agent-toggle", "diff-options"])?;
            ensure!(
                rt.find("local-diff-file-other").is_none(),
                "Report patch scope controls should stay in Patch options"
            );
            crate::proof::visible_controls(rt, &["review-detail-title", "review-detail-counts", "review-message"])?;
            ensure!(
                rt.find("diff-patch-summary").is_none(),
                "A single-file heading should keep counts and the moved-line warning without repeating the path"
            );
            screenshot(rt, &dir.join("report-worktree-agent-laptop-125.png"))?;
            tap(rt, "diff-options")?;
            tap(rt, "patch-options-compare")?;
            crate::proof::visible_controls(
                rt,
                &[
                    "local-diff-file-other",
                    "local-diff-staged",
                    "local-diff-unstaged",
                ],
            )?;
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(crate::proof::focused(rt, "patch-options-compare"));
            rt.key(Key::Escape.into());
            step(rt);
            let heading_height = rt
                .elements()
                .iter()
                .find(|node| node.key.as_deref() == Some("review-detail-heading"))
                .context("Missing working-copy patch heading")?
                .rect[3];
            ensure!(
                heading_height <= 84.0,
                "The Git patch heading took {heading_height:.0} points on the laptop"
            );
        }
        rt.update(|_, tx| tx.focus("diff-scroll", false));
        rt.key(Key::Text("!".into()).into());
        step(rt);
        ensure!(
            clipboard.text().is_some_and(|text| {
                text.starts_with("Unstaged file in ")
                    && text.contains("src/a small b test.rs")
                    && text.contains("Shift the report line")
            }) && rt.elements().iter().any(|node| {
                node.focused && node.key.as_deref() == Some(&review_ui::agent::input_key(&agent))
            }),
            "Copy hunk should preserve its Git context and focus the working-copy agent"
        );
        if provider == "CODEX" {
            tap_patch_option(rt, "diff-copy-agent-context")?;
        } else {
            rt.update(|_, tx| tx.focus("diff-scroll", false));
            rt.key(Key::Text("?".into()).into());
            step(rt);
        }
        ensure!(
            clipboard.text().is_some_and(|text| {
                text.starts_with("Unstaged file in ")
                    && text.contains("src/a small b test.rs:4 (new)")
                    && text.ends_with("    65")
            }) && rt.elements().iter().any(|node| {
                node.focused && node.key.as_deref() == Some(&review_ui::agent::input_key(&agent))
            }),
            "Copy line should preserve the exact Git line and focus the working-copy agent"
        );
        let question = format!("QUESTION_{provider}_CONTEXT");
        let input = review_ui::agent::input_key(&agent);
        let terminal_bounds = rt
            .presented(&input)
            .context("The linked terminal bounds")?
            .0;
        rt.update(|_, tx| tx.focus("diff-scroll", true));
        rt.key(Key::Text("a".into()).into());
        step(rt);
        ensure!(rt.find("review-question-prepare").is_some());
        ensure!(
            rt.find("navigation-feedback").is_none(),
            "Starting a new question should clear the previous copy confirmation"
        );
        rt.paste(format!("{question}\nCan you explain this change?"));
        screenshot(rt, &dir.join(format!("review-ask-{provider}.png")))?;
        if provider == "CODEX" {
            rt.set_viewport((560.0, 620.0), 1.0);
            step(rt);
            crate::proof::visible_controls(
                rt,
                &[
                    "review-back",
                    "show-today",
                    "show-review",
                    "show-epic",
                    "connection-details",
                    "show-finder",
                    "show-notifications",
                    "compact-review-queue",
                    "compact-review-detail",
                    "compact-review-agent",
                ],
            )?;
            ensure!(
                rt.find("connection-status-text").is_none()
                    && rt.elements().iter().any(|node| {
                        node.key.as_deref() == Some("connection-details")
                            && node
                                .label
                                .as_deref()
                                .is_some_and(|label| label.starts_with("Connected"))
                    }),
                "The compact connection indicator needs an accessible status",
            );
            let controls = [
                "review-draft-input",
                "review-draft-save",
                "review-question-copy",
                "review-question-prepare",
            ];
            crate::proof::visible_controls(rt, &controls)?;
            let elements = rt.elements();
            let [left, top, width, height] = elements
                .iter()
                .find(|node| node.key.as_deref() == Some("review-draft-dialog"))
                .context("Narrow Ask dialog")?
                .rect;
            ensure!(
                elements
                    .iter()
                    .filter(|node| node
                        .key
                        .as_deref()
                        .is_some_and(|key| controls.contains(&key)))
                    .all(|node| {
                        let [x, y, w, h] = node.rect;
                        x >= left && y >= top && x + w <= left + width && y + h <= top + height
                    }),
                "The Ask actions must fit inside the narrow dialog"
            );
            screenshot(rt, &dir.join("review-ask-narrow-125.png"))?;
            rt.set_viewport((430.0, 700.0), 1.0);
            rt.set_keyboard_inset(400.0);
            for _ in 0..4 {
                step(rt);
            }
            screenshot(rt, &dir.join("review-ask-phone-keyboard.png"))?;
            let actions = [
                "review-draft-cancel",
                "review-draft-save",
                "review-question-copy",
                "review-question-prepare",
            ];
            crate::proof::visible_controls(rt, &actions)?;
            for key in actions {
                let ([_, y, width, height], _) =
                    rt.presented(key).with_context(|| key.to_owned())?;
                ensure!(
                    width >= 44.0 && height >= 44.0 && y + height <= 300.5,
                    "{key} touch target does not fit above the keyboard: {width}×{height} at y={y}"
                );
            }
            ensure!(crate::proof::focused(rt, "review-draft-input"));
            rt.set_keyboard_inset(0.0);
            rt.set_viewport((1040.0, 640.0), 1.0);
            step(rt);
        }
        let paste_gate = (provider == "CODEX")
            .then(|| std::env::var_os("COLLIE_REPORT_PASTE_GATE"))
            .flatten();
        let mut shortcut = crate::proof::app_chord(' ');
        shortcut.key = Key::Enter;
        shortcut.mods.shift = true;
        if let Some(gate) = paste_gate {
            prove_rejected_paste(rt, dir, Path::new(&gate))?;
        } else if provider == "CODEX" {
            rt.key(shortcut.clone());
            step(rt);
            rt.repeat_key(shortcut.clone());
            step(rt);
        } else {
            tap(rt, "review-question-prepare")?;
        }
        wait(rt, |s| !review_ui::drafts::open(s))
            .context("Wait for Rex to confirm the question")?;
        ensure!(rt.find("review-draft-input").is_none());
        crate::proof::visible_controls(rt, &["review-agent-handoff-ready"])?;
        ensure!(
            rt.presented(&input)
                .is_some_and(|(rect, _)| rect == terminal_bounds)
                && rt.find("navigation-feedback-overlay").is_none(),
            "The confirmed paste should leave the terminal in place and show readiness in its own header"
        );
        ensure!(
            rt.find("diff-draft-new/4").is_some(),
            "The question should remain as a local line draft"
        );
        ensure!(rt.elements().iter().any(|node| node.focused
            && node.key.as_deref() == Some(&review_ui::agent::input_key(&agent))));
        ensure!(
            !preview_contains(&rt.state.snapshot.review.agent, &question),
            "Preparing alone shouldn't submit the question"
        );
        if provider == "CODEX" {
            screenshot(rt, &dir.join("review-paste-ready-125.png"))?;
        }
        rt.update(|s, tx| crate::command_ui::navigation::set_confirmation(s, "Copied", "Path copied", tx));
        step(rt);
        ensure!(
            rt.find("review-agent-handoff-ready").is_some(),
            "An unrelated confirmation must not hide the unsent prompt"
        );
        let interaction = rt.state.terminal_interaction_revision;
        rt.repeat_key(Key::Enter.into());
        rt.repeat_key(shortcut);
        step(rt);
        ensure!(
            rt.state.terminal_interaction_revision == interaction
                && rt.find("review-agent-handoff-ready").is_some()
                && !preview_contains(&rt.state.snapshot.review.agent, &question),
            "Holding Return through the acknowledgement must leave the Review draft unsent"
        );
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.snapshot.review.agent.as_ref().is_some_and(|result| {
                result.as_ref().is_ok_and(|frame| {
                    let received = frame.logical_contents();
                    received.contains(&question)
                        && received.contains("Can you explain this change?")
                })
            })
        })
        .with_context(|| format!("The {provider} terminal should receive the full question"))?;
        ensure!(
            rt.find("review-agent-handoff-ready").is_none(),
            "Sending the prompt should clear the ready hint"
        );
        if provider == "CODEX" {
            ensure!(!preview_contains(
                &rt.state.snapshot.review.agent,
                "QUESTION_CLAUDE_CONTEXT"
            ));
            let hunk = rt.state.review.file().unwrap().hunks[0];
            rt.update(|s, tx| {
                s.review.highlight = Some(hunk);
                tx.focus("diff-scroll", true);
            });
            rt.key(Key::Text("a".into()).into());
            step(rt);
            rt.set_viewport((510.0, 430.0), 1.0);
            step(rt);
            let mut save = crate::proof::app_chord('s');
            save.mods.shift = false;
            rt.key(save.clone());
            step(rt);
            crate::proof::visible_controls(rt, &["review-draft-error"])?;
            ensure!(
                rt.elements()
                    .iter()
                    .any(|node| { node.text.as_deref() == Some("Enter a note before saving.") })
            );
            rt.paste("Review detail. ".repeat(320));
            rt.key(save);
            step(rt);
            crate::proof::visible_controls(rt, &["review-draft-error"])?;
            ensure!(rt.elements().iter().any(|node| {
                node.text.as_deref() == Some("Use up to 4 KiB of text per draft.")
            }));
            let mut all = crate::proof::app_chord('a');
            all.mods.shift = false;
            rt.key(all);
            let question = "Could this hunk be simpler?";
            let details = ["Include this detail in the review discussion."; 12].join("\n");
            rt.paste(question);
            rt.key(Key::Enter.into());
            rt.paste(&details);
            step(rt);
            let source = review_ui::diff::question_context(
                &rt.state.review,
                rt.state.review.file,
                hunk,
                true,
                true,
            )
            .context("The exact hunk context before copying")?;
            let expected_copy = format!("{question}\n{details}\n\n{source}");
            let worker = rt.state.worker.take();
            let result = tap(rt, "review-question-prepare");
            rt.state.worker = worker;
            result?;
            ensure!(
                rt.find("collie-notice").is_none(),
                "The editor should own the failed paste message"
            );
            screenshot(rt, &dir.join("review-long-ask-error-125.png"))?;
            let elements = rt.elements();
            let notice = elements
                .iter()
                .find(|node| {
                    node.text
                        .as_deref()
                        .is_some_and(|text| text.contains("Couldn't prepare the question."))
                })
                .context("Preparing with Rex unavailable should leave a retry message")?;
            ensure!(
                notice.visible[3] >= notice.rect[3] - 1.0,
                "The preparation error should stay in view below a long draft. Bounds {:?}, visible {:?}",
                notice.rect,
                notice.visible,
            );
            crate::proof::visible_controls(
                rt,
                &[
                    "review-draft-cancel",
                    "review-draft-save",
                    "review-question-copy",
                    "review-question-prepare",
                    "review-draft-source",
                    "review-draft-recipient",
                    "review-draft-quote",
                    "review-draft-field",
                ],
            )?;
            let center_y = |key| {
                let ([_, y, _, height], _) = rt.presented(key).context("Ask action geometry")?;
                Ok::<_, anyhow::Error>(y + height * 0.5)
            };
            let paste_y = center_y("review-question-prepare")?;
            ensure!(
                [
                    center_y("review-draft-cancel")?,
                    center_y("review-draft-save")?,
                    center_y("review-question-copy")?,
                ]
                .iter()
                .all(|y| (y - paste_y).abs() < 1.0),
                "Saving, copying, canceling and pasting should keep one action row"
            );
            screenshot(rt, &dir.join("review-long-ask-narrow-125.png"))?;
            tap(rt, "review-question-copy")?;
            rt.set_viewport((1040.0, 640.0), 1.0);
            step(rt);
            ensure!(rt.find(&format!("diff-draft-hunk/{hunk}")).is_some());
            ensure!(clipboard.text().as_deref() == Some(&expected_copy));
            ensure!(
                rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("navigation-feedback")
                        && node.label.as_deref() == Some("Copied question and source context")
                }),
                "Copy should visibly confirm that the question and source were copied"
            );
        }
        rt.update(|s, tx| {
            s.focus_review_agent(tx);
        });
        let message = format!("WORKTREE_{provider}_INPUT");
        rt.paste(&message);
        rt.key(Key::Enter.into());
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, &message))?;
        if provider == "CODEX" {
            ensure!(
                !preview_contains(&rt.state.snapshot.review.agent, "WORKTREE_CLAUDE_INPUT"),
                "Codex inherited Claude's working-copy terminal"
            );
        }
        let address = format!("https://example.test/review/{}", provider.to_lowercase());
        rt.paste(&address);
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.snapshot.review.agent.as_ref().is_some_and(|result| {
                result
                    .as_ref()
                    .is_ok_and(|frame| frame.logical_contents().contains(&address))
            })
        })
        .with_context(|| format!("The {provider} terminal should show its fixture link"))?;
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste("Copy last terminal link");
        step(rt);
        ensure!(rt.find("palette-command/copy-last-terminal-link").is_some());
        rt.key(Key::Enter.into());
        wait(rt, |_| {
            clipboard
                .text()
                .is_some_and(|text| text.as_str() == address)
        })
        .with_context(|| format!("The palette should copy the exact link from {provider}"))?;
        let line = rt.state.review.highlight;
        tap(rt, "review-agent-toggle")?;
        wait(rt, |s| s.review_agent_route().is_none())?;
        ensure!(
            rt.state.review.highlight == line
                && rt.state.review.report_origin.as_ref() == Some(origin),
            "Hiding the local agent changed the patch or report origin"
        );
        tap(rt, "review-agent-toggle")?;
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| route.target == origin.target)
        })?;
    }

    tap_patch_option(rt, "local-diff-file-other")?;
    wait(rt, |s| {
        !s.review.pending
            && matches!(
                &s.review.selection,
                Some(review_ui::Selection::Local {
                    target,
                    scope: collie::worktree::DiffScope::Tracked { staged: true, .. },
                    ..
                }) if target == codex
            )
            && s.review.file().is_some()
    })?;
    ensure!(
        rt.state.review.report_origin.as_ref() == Some(&foreign),
        "Switching to the staged side of a report's file lost the return to that report"
    );
    rt.update(|s, tx| s.open_review_pr("sample/alpha#2".into(), tx));
    ensure!(
        rt.state.review.report_origin.is_none(),
        "Opening another PR clears the report return"
    );
    println!(
        "PASS report links stay in the correct task and patch side, follow unique moved lines, and flag stale text"
    );
    println!(
        "PASS report links read exact staged, unstaged, untracked and pinned file groups, including renames"
    );
    println!(
        "PASS working-copy patches keep the exact Claude or Codex terminal and allow hiding it without losing the anchor"
    );
    println!(
        "PASS focused report hunks expand on demand, and saved line and hunk questions keep their context and require Enter to send"
    );
    #[cfg(target_os = "macos")]
    if let Ok(fixture) = std::env::var("COLLIE_REPORT_RELOCATION") {
        prove_report_relocation(rt, &report, fragment("new")?, &fixture)?;
    }
    Ok(())
}

#[cfg(collie_webview)]
fn prove_local_report_reopen(
    rt: &mut Runtime<State>,
    dir: &Path,
    report: &crate::reports::Binding,
    fragment: &str,
) -> Result<()> {
    use crate::local_html as browser;

    rt.set_viewport((390.0, 760.0), 1.0);
    rt.update(|s, tx| s.show_task(&report.target, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&report.target))?;
    rt.update(|s, tx| crate::reports::open_patch_link(s, report, fragment, tx).unwrap());
    wait(rt, |s| {
        !s.review.pending && s.review.report_files.is_some() && s.review.file().is_some()
    })?;
    let Some(review_ui::Selection::Local { root, .. }) = rt.state.review.selection.as_ref() else {
        bail!("Expected a working-copy patch");
    };
    let root = root.clone();
    let owner = rt
        .state
        .git_bookmark_owner(&report.target)
        .map(str::to_owned);
    let file = rt
        .state
        .review
        .file()
        .context("Linked local file")?
        .path
        .clone();
    rt.update(|s, tx| assert!(s.toggle_review_report(tx)));
    wait(rt, |s| {
        s.html.review_binding() == Some(report) && browser::page_ready(s)
    })?;
    let appendix = "appendix/route%20notes.html";
    rt.update(|s, _| assert!(browser::visit_review_report_page(s, appendix)));
    wait(rt, |s| {
        browser::current_review_report_page(s).as_deref() == Some(appendix)
    })?;
    rt.update(|s, _| s.save_review_bookmark());
    let saved = rt
        .state
        .command
        .git_patch(&report.target, &root, owner.as_deref())
        .context("Missing working-copy bookmark")?;
    let saved: review_ui::GitBookmark = serde_json::from_value(serde_json::to_value(saved)?)?;
    ensure!(
        saved.report.is_some(),
        "The bookmark dropped the active report"
    );
    rt.update(|s, tx| {
        s.hide_review(tx);
        s.html.discard_parked_report();
        assert!(s.restore_git_workspace(&saved.patch, tx));
    });
    wait(rt, |s| {
        s.html.review_binding() == Some(report)
            && browser::page_ready(s)
            && browser::current_review_report_page(s).as_deref() == Some(appendix)
    })?;
    screenshot(
        rt,
        &dir.join(format!("local-report-{}-restored.png", report.id)),
    )?;
    crate::proof::android_back(rt);
    ensure!(
        !rt.state.html.in_review()
            && rt.state.review.report_files.is_some()
            && rt.state.review.file().is_some_and(|item| item.path == file),
        "Back should restore the original file and patch scope"
    );
    rt.update(|s, tx| {
        s.hide_review(tx);
        s.resume_git_patch(&saved, &root, tx);
    });
    wait(rt, |s| {
        s.review.open && !s.review.pending && s.review.file().is_some()
    })?;
    ensure!(
        !rt.state.html.in_review(),
        "Resume diff should open the patch"
    );
    rt.update(State::hide_review);
    println!(
        "PASS working-copy Review restores the exact report and local patch for {}",
        report.id
    );
    Ok(())
}

#[cfg(collie_webview)]
fn prove_folded_report_comment(
    rt: &mut Runtime<State>,
    dir: &Path,
    report: &crate::reports::Binding,
) -> Result<()> {
    use crate::local_html as browser;

    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((390.0, 760.0), 1.0);
    rt.update(|s, tx| s.show_task(&report.target, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&report.target))?;
    let page = format!("collie://report/{}/appendix/route%20notes.html", report.id);
    rt.update(|s, tx| browser::queue_report_link(s, &page, tx));
    wait(rt, |s| s.html.shows_in_command(report) && browser::page_ready(s))?;
    let quote = "The new route keeps the café parser deterministic.";
    rt.update(|s, tx| {
        assert!(review_ui::drafts::report_selection(
            s,
            report,
            "appendix/route%20notes.html",
            browser::ReportSelection { text: quote.into(), span: None, rect: None },
            None,
            Some([65.0, 265.0, 212.0, 30.0]),
            tx,
        ));
        review_ui::drafts::return_to_report_on_close(s);
    });
    step(rt);
    rt.ime(rune::Ime::Commit("Why does the report call this deterministic?".into()));
    step(rt);
    rt.set_viewport((536.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [256.0, 0.0, 24.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    screenshot(rt, &dir.join(format!("folded-report-comment-{}.png", report.id)))?;
    let input = rt.elements().into_iter().find(|node| {
        node.key.as_deref() == Some("review-draft-input")
    }).context("Report note field")?;
    ensure!(
        (rt.zoom() - 1.25).abs() < 0.01 && input.focused && input.visible[3] >= 29.0,
        "A folded report needs room to keep its note editable: {:?}",
        input.visible,
    );
    crate::proof::visible_controls(
        rt,
        &["review-draft-cancel", "review-draft-save", "review-question-prepare"],
    )?;
    let saved = review_ui::drafts::count(&rt.state);
    tap(rt, "review-draft-save")?;
    ensure!(
        !review_ui::drafts::open(&rt.state)
            && review_ui::drafts::count(&rt.state) == saved + 1
            && rt.state.html.shows_in_command(report),
        "Save should keep one note on the original report without switching to its terminal"
    );
    rt.update(|s, _| s.hide_report());
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    crate::proof::laptop_scale(rt, false);
    println!("PASS the report editor keeps its note and actions visible above the folded keyboard");
    Ok(())
}

#[cfg(target_os = "macos")]
fn prove_report_relocation(
    rt: &mut Runtime<State>,
    report: &crate::reports::Binding,
    fragment: &str,
    fixture: &str,
) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Relocation {
        target: Target,
        signal: std::path::PathBuf,
    }
    let Relocation { target, signal } = serde_json::from_str(fixture)?;
    rt.update(|s, tx| s.show_task(&report.target, tx));
    wait(rt, |s| report.current(s))?;
    rt.update(|s, _| crate::local_html::show_linked_report(s, &report.target, &report.id));
    wait(rt, crate::local_html::page_ready)?;
    rt.update(|s, tx| crate::reports::open_patch_link(s, report, fragment, tx).unwrap());
    wait(rt, |s| {
        s.review.report_origin.as_ref() == Some(report) && s.review.file().is_some()
    })?;
    std::fs::write(&signal, b"")?;
    wait(rt, |s| {
        crate::reports::published(s, &target).is_some_and(|moved| moved.id == report.id)
            && crate::reports::published(s, &report.target).is_none()
            && crate::ui::terminal_for(s, &target).is_some()
    })
    .context("HQ must publish the same report for the relocated task")?;
    ensure!(rt.state.snapshot.selected.as_ref() == Some(&report.target));
    rt.key(app_chord('['));
    step(rt);
    wait(rt, |s| {
        s.review.open
            && s.snapshot.selected.as_ref() == Some(&report.target)
            && s.html
                .review_binding()
                .is_some_and(|binding| binding.target == target)
            && crate::local_html::page_ready(s)
    })
    .context("Returning to the report should follow its task to the new Rex terminal")?;
    ensure!(rt.find("local-html-surface").is_some());
    println!(
        "PASS returning to a report follows its original task when the old Rex terminal is reused"
    );
    Ok(())
}

fn copy_report_context(rt: &mut Runtime<State>) -> Result<String> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.focus("diff-scroll", true));
    let mut copy: rune::KeyEvent = Key::Text("C".into()).into();
    copy.mods.shift = true;
    rt.key(copy);
    step(rt);
    clipboard
        .text()
        .map(|value| value.to_string())
        .context("Shift-C should copy linked changes")
}

#[cfg(target_os = "macos")]
fn prove_report_context_position(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::{local_html, review_ui::context_gaps::Cursor};

    wait(rt, |s| {
        !s.review.pending
            && s.review.gaps.enabled()
            && s.review.file().is_some()
            && s.review_agent_route().is_some()
    })?;
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    let file = rt.state.review.file;
    let agent = rt.state.review_agent_route().cloned();
    tap(rt, &format!("review-gap/{file}/0/up"))?;
    wait(rt, |s| s.review.gaps.line(file, 0, true, 0).is_some())?;
    let number = rt
        .state
        .review
        .gaps
        .line(file, 0, true, 0)
        .and_then(|line| line.new)
        .context("First expanded line before the staged change")?;
    let cursor = Cursor {
        file,
        gap: 0,
        number,
    };
    let offscreen = Cursor {
        number: rt
            .state
            .review
            .gaps
            .line(file, 0, true, 19)
            .and_then(|line| line.new)
            .context("Last expanded line outside the laptop viewport")?,
        ..cursor
    };
    for selected in [false, true] {
        rt.update(|s, tx| {
            s.review.highlight = None;
            s.review.gaps.cursor = Some(if selected { cursor } else { offscreen });
            tx.scroll_key_to(cursor.key(), 0.0);
        });
        step(rt);
        ensure!(
            rt.state.review.top_context() == Some(cursor)
                && rt.state.review.selection_visible() == selected
        );
        rt.update(|s, tx| assert!(s.toggle_review_report(tx)));
        wait(rt, |s| s.html.in_review() && local_html::page_ready(s))?;
        rt.update(|s, tx| assert!(s.toggle_review_report(tx)));
        step(rt);
        ensure!(
            rt.state.review_agent_route() == agent.as_ref()
                && rt.state.review.context_cursor() == selected.then_some(cursor)
                && if selected {
                    rt.presented(&cursor.key()).is_some()
                } else {
                    rt.state.review.top_context() == Some(cursor)
                },
            "A report round trip should keep the expanded line and its selection state (selected={selected})"
        );
    }
    screenshot(rt, &dir.join("report-return-expanded-context.png"))?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!("PASS switching to the report preserves passive and selected expanded context lines");
    Ok(())
}

fn prove_multiple_hunks(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let review = &rt.state.review;
    let file = review.file().context("No file for multi-hunk finding")?;
    let [first, hidden, third] = file.hunks[..] else {
        anyhow::bail!("The finding fixture must have three hunks");
    };
    let rows = review.patch_rows(file);
    let last_in_first = (first + 1..hidden)
        .rfind(|&index| file.lines[index].old.is_some() || file.lines[index].new.is_some())
        .context("First hunk must end with a code line")?;
    ensure!(
        review
            .scoped_file_rail()
            .is_some_and(|rail| rail.len() == 2)
    );
    let selection = review.report_file(review.file).context("No linked hunks")?;
    ensure!(selection.hunks.len() == 2 && selection.missing_hunks == 1);
    ensure!(rt.find("diff-unavailable-hunks").is_some());
    ensure!(
        (0..rows.len())
            .filter_map(|index| rows.row(index))
            .all(|row| {
                !((file.row(hidden, review.split()))..file.row(third, review.split()))
                    .contains(&row)
            }),
        "The middle hunk should be excluded from the displayed diff"
    );
    let copied = copy_report_context(rt)?;
    ensure!(
        copied.starts_with("https://github.com/sample/alpha/pull/1")
            && copied.contains("    42")
            && copied.contains("const BATCH: u32 = 33;")
            && copied.contains("previous wording")
            && copied.contains("Some linked references are unavailable")
            && !copied.contains("    27"),
        "Copying linked changes must include each resolved hunk and omit unrelated code",
    );
    let (file, line) = (rt.state.review.file, rt.state.review.highlight);
    let route = rt.state.review_agent_route().cloned();
    tap_patch_option(rt, "diff-hunk-focus")?;
    ensure!(
        rt.state
            .review
            .patch_file_scope()
            .is_some_and(|files| files.as_ref() == [file])
            && rt
                .state
                .review
                .patch_hunk_scope(file)
                .is_some_and(|hunks| hunks.len() == 1)
            && rt.state.review_agent_route() == route.as_ref(),
        "Focusing a hunk from a report should keep its linked agent"
    );
    #[cfg(target_os = "macos")]
    if std::env::var_os("COLLIE_REPORT_BRIDGE_FIXTURE").is_some() {
        rt.update(|s, tx| assert!(s.toggle_review_report(tx)));
        wait(rt, |s| {
            s.html.in_review() && crate::local_html::page_ready(s)
        })?;
        rt.update(|s, tx| assert!(s.toggle_review_report(tx)));
        step(rt);
        ensure!(
            rt.find("diff-hunk-focus-exit").is_some()
                && (rt.state.review.file, rt.state.review.highlight) == (file, line)
                && rt.state.review_agent_route() == route.as_ref(),
            "Swapping back from the report should restore the focused hunk and the same line"
        );
    }
    activate_scope_control(rt, "diff-hunk-focus-exit")?;
    ensure!(
        rt.state
            .review
            .patch_file_scope()
            .is_some_and(|files| files.len() == 2)
            && rt
                .state
                .review
                .patch_hunk_scope(file)
                .is_some_and(|hunks| hunks.len() == 2)
            && (rt.state.review.file, rt.state.review.highlight) == (file, line)
            && rt.find("diff-unavailable-hunks").is_some(),
        "Exiting hunk focus should restore just the original report scope and its warnings"
    );
    let related = rt
        .state
        .review
        .scoped_file_rail()
        .unwrap()
        .iter()
        .copied()
        .find(|&index| index != file)
        .context("The second linked file")?;
    rt.key(Key::Text("h".into()).into());
    step(rt);
    let related_hunk = rt.state.review.patch_file(related).unwrap().hunks[0];
    for (direction, expected_file, expected_line) in [
        ("j", file, third),
        ("j", related, related_hunk),
        ("k", file, third),
        ("k", file, first),
    ] {
        rt.key(Key::Text(direction.into()).into());
        step(rt);
        ensure!(
            rt.state.review.file == expected_file
                && rt.state.review.highlight == Some(expected_line)
                && rt
                    .state
                    .review
                    .patch_file_scope()
                    .is_some_and(|files| files.as_ref() == [expected_file])
                && rt
                    .state
                    .review
                    .patch_hunk_scope(expected_file)
                    .is_some_and(|hunks| { hunks.len() == 1 && hunks[0].start == expected_line })
                && rt.state.review_agent_route() == route.as_ref(),
            "Hunk focus should move {direction} only within the original linked changes"
        );
    }
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .patch_file_scope()
            .is_some_and(|files| files.len() == 2)
    );
    rt.update(|s, tx| {
        s.review.highlight = line;
        s.review.reveal(tx);
    });
    step(rt);
    println!(
        "PASS focused hunk navigation walks the original linked changes and skips unrelated hunks"
    );
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        rt.state.review.highlight == Some(third),
        "J should jump across the hidden hunk"
    );
    rt.key(Key::Text("k".into()).into());
    step(rt);
    ensure!(
        rt.state.review.highlight == Some(first),
        "K should return to the first linked hunk"
    );
    rt.update(|s, tx| {
        s.review.highlight = Some(last_in_first);
        s.review.reveal(tx);
    });
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state.review.highlight.is_some_and(|line| line > third),
        "Down should continue at the next visible hunk"
    );
    tap_patch_option(rt, "diff-find")?;
    rt.paste("    27");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("No matches")),
        "Find should skip hidden hunks"
    );
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|_, tx| tx.focus("diff-scroll", true));
    screenshot(rt, &dir.join("report-multiple-hunks.png"))?;
    rt.key(Key::Text("n".into()).into());
    step(rt);
    let review = &rt.state.review;
    ensure!(
        review
            .file()
            .and_then(|file| file.lines.get(review.highlight?))
            .is_some_and(|line| {
                line.old == Some(11) && line.source_text().trim() == "previous wording"
            }),
        "The related file should open on its linked old-side line"
    );
    rt.update(|s, tx| {
        s.review.highlight = s.review.file().and_then(|file| file.hunks.first().copied());
        s.review.reveal(tx);
    });
    rt.key(Key::Text("k".into()).into());
    step(rt);
    ensure!(
        rt.state.review.highlight == Some(third)
            && rt
                .state
                .review
                .file()
                .is_some_and(|file| file.path == "src/a small b test.rs"),
        "K should cross back to the last linked hunk in the previous file"
    );
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.old_path.as_deref() == Some("src/café.txt")
                && rt.state.review.highlight == file.hunks.first().copied()),
        "J should cross into the first linked hunk of the related file"
    );
    println!(
        "PASS report links deduplicate exact hunks, skip unrelated code, and focus the linked side in related files"
    );
    Ok(())
}

fn prove_selection_report_link(
    rt: &mut Runtime<State>,
    report: &crate::reports::Binding,
    dir: &Path,
) -> Result<()> {
    let Detail::Diff(patch) = &rt.state.review.detail else {
        anyhow::bail!("Expected a multi-file report patch");
    };
    let first = review_ui::linked_file(patch, "src/a small b test.rs").context("First finding")?;
    let last = review_ui::linked_file(patch, "src/café.txt").context("Second finding")?;
    let locate = |file: usize, text: &str, old: bool| -> Result<usize> {
        patch.files[file]
            .lines
            .iter()
            .position(|line| {
                line.source_text().trim() == text
                    && if old {
                        line.old.is_some()
                    } else {
                        line.new.is_some()
                    }
            })
            .with_context(|| format!("Missing fixture change {text}"))
    };
    let from = locate(first, "42", false)?;
    let to = locate(last, "previous wording", true)?;
    let viewport = rt.window_viewport();
    let layout = rt.state.review.display.layout;
    let route = rt.state.review_agent_route().cloned();
    rt.set_viewport((1480.0, 1000.0), 1.0);
    rt.update(|s, tx| {
        s.review.display.layout = review_ui::Layout::Stacked;
        s.review.select_file(first, tx);
        tx.focus(review_ui::diff::SCROLL, true);
    });
    step(rt);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let mut copy = crate::proof::app_chord('c');
    copy.mods.shift = true;
    let hunk = rt.state.review.file().unwrap().hunks[0];
    for row in [hunk, from] {
        rt.update(|s, tx| {
            s.review.highlight = Some(row);
            s.review.reveal(tx);
        });
        step(rt);
        let expected = review_ui::diff::highlight_report_href(&rt.state.review)
            .context("The highlighted change should support a report link")?;
        clipboard.set_text("");
        rt.key(copy.clone());
        step(rt);
        ensure!(
            clipboard.text().as_deref().map(String::as_str) == Some(expected.0.as_str()),
            "The copy shortcut should link the highlighted hunk or line without a text selection"
        );
    }
    rt.set_viewport((390.0, 720.0), 1.0);
    step(rt);
    rt.update(|s, tx| s.review.reveal(tx));
    step(rt);
    let held_code = review_ui::diff::code_text_key(&rt.state.review, first, from, false);
    let ([x, y, _, height], _) = rt.presented(&held_code).context("Touchable patch text")?;
    let hold = |rt: &mut Runtime<State>, id, time| {
        rt.touch(id, rune::TouchPhase::Started, x + 20.0, y + height / 2.0, time);
        rt.frame(0.65);
        rt.touch(id, rune::TouchPhase::Ended, x + 20.0, y + height / 2.0, time + 0.65);
        step(rt);
    };
    hold(rt, 51, 10.0);
    rt.resolve_popup(Some("select-code-text"))
        .context("Holding patch code should offer text selection")?;
    step(rt);
    ensure!(rt.selected_text().as_deref() == Some("42"), "The held line should select its code");
    screenshot(rt, &dir.join("review-touch-code-selection.png"))?;
    let handles = rt.touch_selection_snapshot().context("Native selection handles")?;
    let end = handles.end.context("The trailing selection handle")?;
    ensure!(handles.start.visible && end.visible);
    let y = (end.top + end.bottom) / 2.0;
    ensure!(rt.touch_handle_grab(rune::TouchSelectionHandle::End, end.x, y));
    ensure!(rt.touch_handle_drag((handles.start.x + end.x) / 2.0, y));
    rt.touch_handle_release();
    step(rt);
    ensure!(rt.selected_text().as_deref() == Some("4"), "The trailing handle should narrow the excerpt");
    hold(rt, 52, 11.0);
    rt.resolve_popup(Some("comment-selection"))
        .context("Holding selected patch code should offer a comment on that excerpt")?;
    step(rt);
    ensure!(
        rt.find("review-draft-input").is_some()
            && rt.elements().iter().any(|node| node.text.as_deref() == Some("4")),
        "The comment should retain the selected excerpt"
    );
    screenshot(rt, &dir.join("review-touch-code-comment.png"))?;
    tap(rt, "review-draft-cancel")?;
    rt.update(|_, tx| tx.clear_text_selection());
    println!("PASS touch selects patch text, adjusts its range, and opens a comment with the exact excerpt");
    let profile = rt.state.profile.replace("laptop-review-proof".into());
    rt.set_viewport((1040.0, 640.0), 1.0);
    crate::proof::laptop_scale(rt, true);
    step(rt);
    rt.update(|_, tx| tx.focus(review_ui::diff::SCROLL, true));
    step(rt);
    let expected = review_ui::diff::highlight_report_href(&rt.state.review)
        .context("The laptop patch should preserve the highlighted change")?;
    clipboard.set_text("");
    rt.key(copy.clone());
    step(rt);
    ensure!(
        clipboard.text().as_deref().map(String::as_str) == Some(expected.0.as_str()),
        "Copy the exact highlighted line on a laptop before checking its status"
    );
    let bounds = |key| rt.presented(key).map(|(rect, _)| rect);
    let header = bounds("app-header").context("App header")?;
    let tabs = bounds("workspace-tabs").context("Workspace tabs")?;
    let connection = bounds("connection-details").context("Connection controls")?;
    let (full_caption, details) = if expected.1 {
        (
            "Verified link copied",
            "Copied a report link with line verification",
        )
    } else {
        (
            "Line link copied",
            "Copied a line-number link for the report",
        )
    };
    let feedback = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some("navigation-feedback"))
        .context("No copy confirmation in the laptop view")?;
    let caption = feedback
        .text
        .as_deref()
        .context("The copy confirmation needs a visible caption")?;
    ensure!(
        caption == "Copied" || caption == full_caption,
        "Unexpected confirmation at 125%: {:?}",
        feedback.text
    );
    ensure!(feedback.help.as_deref() == Some(details));
    let [x, y, w, h] = feedback.visible;
    let text_width = rune::text::measure(caption, &[], crate::ui::font(12.0, 500.0), None).0;
    screenshot(rt, &dir.join("report-copy-header-125.png"))?;
    ensure!(
        x >= tabs[0] + tabs[2] - 1.0
            && x + w <= connection[0] + 1.0
            && y >= header[1]
            && y + h <= header[1] + header[3]
            && w >= text_width - 2.0
            && rt.find("navigation-feedback-overlay").is_none(),
        "Copy confirmation must fit in the header. Header {header:?}, tabs {tabs:?}, connection {connection:?}, feedback {:?} ({text_width:.1} text)",
        feedback.visible,
    );
    ensure!(
        clipboard.text().as_deref().map(String::as_str) == Some(expected.0.as_str())
            && crate::proof::focused(rt, review_ui::diff::SCROLL),
        "Copying the confirmed link must keep the exact line and focus"
    );
    crate::proof::laptop_scale(rt, false);
    rt.state.profile = profile;
    rt.set_viewport((1480.0, 1000.0), 1.0);
    step(rt);
    rt.update(|s, tx| {
        s.review.align_file(tx);
    });
    step(rt);
    let key = |file, row, old| review_ui::diff::code_text_key(&rt.state.review, file, row, old);
    let (start, _) = rt
        .presented(&key(first, from, false))
        .context("First selected change")?;
    let (end, _) = rt
        .presented(&key(last, to, true))
        .context("Last selected change")?;
    let start_x = start[0] + 2.0;
    let start_y = start[1] + start[3] / 2.0;
    let end_x = end[0] + 110.0;
    let end_y = end[1] + end[3] / 2.0;
    rt.pointer_down(start_x, start_y);
    step(rt);
    rt.pointer_move(end_x, end_y);
    step(rt);
    rt.pointer_up(end_x, end_y);
    step(rt);
    let selected = rt
        .selected_text()
        .context("Selecting two files and three visible hunks")?;
    ensure!(selected.contains("42") && selected.contains("BATCH") && selected.contains("previous"));
    let final_key = review_ui::diff::code_text_key(&rt.state.review, last, to, true);
    let ([x, y, _, height], _) = rt
        .presented(&final_key)
        .context("Last selected change after dragging")?;
    rt.secondary_down(x + 18.0, y + height / 2.0);
    rt.secondary_up(x + 18.0, y + height / 2.0);
    step(rt);
    rt.resolve_popup(Some("copy-selection-report-link"))
        .context("Selected patch text should have an action to copy a report link")?;
    step(rt);
    let href = clipboard
        .text()
        .context("The selection's copied report link")?;
    ensure!(
        href.starts_with("#collie-review?pr=sample%2Falpha%231")
            && href.matches("&amp;hunk=").count() == 2
    );
    clipboard.set_text("");
    rt.update(|_, tx| tx.focus(review_ui::diff::SCROLL, true));
    rt.key(copy);
    step(rt);
    ensure!(
        clipboard.text().as_ref() == Some(&href),
        "The keyboard shortcut should copy the same selected hunks"
    );
    let fragment = href[1..].replace("&amp;", "&");
    rt.update(|s, tx| crate::reports::open_patch_link(s, report, &fragment, tx).unwrap());
    wait(rt, |s| {
        !s.review.pending && s.review.highlight == Some(from)
    })?;
    let review = &rt.state.review;
    ensure!(
        review
            .report_file(first)
            .is_some_and(|file| file.hunks.len() == 2)
            && review
                .report_file(last)
                .is_some_and(|file| file.hunks.len() == 1)
            && review
                .scoped_file_rail()
                .is_some_and(|files| files.len() == 2)
            && rt.state.review_agent_route() == route.as_ref()
            && rt.selected_text().is_none(),
        "The generated link should restore only the selected hunks and the report's agent"
    );
    screenshot(rt, &dir.join("report-selection-linked-hunks.png"))?;
    if std::env::var_os("COLLIE_TEST_PATCH_THEME_CAPTURE").is_some() {
        capture_patch_themes(rt, dir)?;
    }
    rt.update(|s, tx| {
        s.review.display.layout = layout;
        s.review.reveal(tx);
    });
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!(
        "PASS the report link shortcut handles highlights, and copied selections reopen exact hunks across files"
    );
    Ok(())
}

fn capture_patch_themes(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::theme::Theme;

    let viewport = rt.window_viewport();
    rt.set_viewport((1040.0, 640.0), 1.0);
    rt.update(|s, tx| {
        s.review.reveal(tx);
        tx.focus_when_shown(review_ui::diff::SCROLL, true);
    });
    step(rt);
    let review_position = |s: &State| (s.review.file, s.review.highlight);
    let anchor = review_position(&rt.state);
    let route = rt.state.review_agent_route().cloned();
    let scope = rt.state.review.scoped_file_rail().cloned();
    let initial = rt.state.command.interface_theme();
    for theme in Theme::ALL {
        let id = theme.key();
        if rt.state.command.interface_theme() != theme {
            super::change_theme(rt, id, theme)?;
        }
        ensure!(
            review_position(&rt.state) == anchor
                && rt.state.review_agent_route() == route.as_ref()
                && rt.state.review.scoped_file_rail() == scope.as_ref(),
            "Changing the theme should preserve the exact report-linked patch and agent"
        );
        screenshot(rt, &dir.join(format!("patch-theme-{id}.png")))?;
    }
    if rt.state.command.interface_theme() != initial {
        super::change_theme(rt, initial.key(), initial)?;
    }
    prove_patch_footer_horizontal(rt)?;
    rt.set_viewport(viewport, 1.0);
    step(rt);
    println!("PASS named themes preserve the exact linked patch position, scope and agent");
    Ok(())
}

fn prove_patch_footer_horizontal(rt: &mut Runtime<State>) -> Result<()> {
    let rail = rt.state.review.display.file_rail();
    tap_patch_option(rt, "diff-files-hidden")?;
    let r = &rt.state.review;
    let (long, _) = r
        .file()
        .context("Linked patch file")?
        .lines
        .iter()
        .enumerate()
        .find(|(_, line)| line.text.contains("A long normal line"))
        .context("Long line in the linked patch")?;
    let key = review_ui::diff::code_text_key(r, r.file, long, false);
    let bounds = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .map(|(rect, _)| rect)
            .with_context(|| format!("Missing {key} during horizontal patch scroll"))
    };
    let footer = bounds(rt, "diff-patch-position")?;
    let filename = bounds(rt, "diff-current-path")?;
    let line = bounds(rt, &key)?;
    let [x, y, w, h] = bounds(rt, review_ui::diff::SCROLL)?;
    rt.wheel_began();
    rt.wheel_xy(x + w / 2.0, y + h / 2.0, -180.0, 0.0);
    rt.wheel_ended();
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        bounds(rt, &key)?[0] < line[0] - 5.0
            && bounds(rt, "diff-patch-position")? == footer
            && bounds(rt, "diff-current-path")? == filename,
        "Horizontal patch scrolling must leave the active file strip in place"
    );
    tap_patch_option(
        rt,
        match rail {
            review_ui::FileRail::Auto => "diff-files-auto",
            review_ui::FileRail::Hidden => "diff-files-hidden",
            review_ui::FileRail::Visible => "diff-files-visible",
        },
    )?;
    println!("PASS horizontal patch scrolling keeps the file and progress strip fixed");
    Ok(())
}

fn prove_linked_rail_refresh(rt: &mut Runtime<State>) -> Result<()> {
    let fixture = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let path = fixture.join("earlier-pr-only.diff");
    let unrelated = concat!(
        "diff --git a/aaa-unrelated.txt b/aaa-unrelated.txt\n",
        "--- a/aaa-unrelated.txt\n+++ b/aaa-unrelated.txt\n@@ -1 +1 @@\n-before\n+after\n",
    );
    let linked = concat!(
        "diff --git \"a/src/a small b test.rs\" \"b/src/a small b test.rs\"\n",
        "--- \"a/src/a small b test.rs\"\n+++ \"b/src/a small b test.rs\"\n",
        "@@ -1 +1 @@\n-previous\n+current\n",
    );
    std::fs::write(&path, format!("{unrelated}{linked}"))?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| {
        matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 2) && !s.review.pending
    })?;
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
            && rt
                .state
                .review
                .scoped_file_rail()
                .is_some_and(|files| files.len() == 1),
        "If the open report file drops out of the patch, refreshing should stay on a remaining linked file"
    );
    std::fs::write(&path, unrelated)?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| {
        matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 1) && !s.review.pending
    })?;
    ensure!(
        rt.state.review.file().is_none() && rt.find("report-file-unavailable").is_some(),
        "An unrelated change must stay out of view when all linked files disappear"
    );
    std::fs::remove_file(&path)?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| {
        matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 5) && !s.review.pending
    })?;
    ensure!(
        rt.state
            .review
            .scoped_file_rail()
            .is_some_and(|files| files.len() == 2)
            && rt.state.review.file().is_some()
    );
    println!("PASS refreshing a report finding keeps the remaining linked changes in scope");
    Ok(())
}

#[cfg(target_os = "macos")]
fn during_catalog_reconnect(s: &mut State, probe: impl FnOnce(&mut State) -> bool) -> bool {
    use collie::worker::Connection;

    let worker = s.hq_worker.take();
    let connection = std::mem::replace(&mut s.snapshot.connection, Connection::Connecting);
    let sessions = std::mem::take(&mut s.snapshot.sessions);
    let retained = probe(s);
    s.snapshot.sessions = sessions;
    s.snapshot.connection = connection;
    s.hq_worker = worker;
    retained
}

#[cfg(target_os = "macos")]
fn prove_report_focus(
    rt: &mut Runtime<State>,
    report: &crate::reports::Binding,
    receipt: &Path,
) -> Result<()> {
    let loading = receipt.with_extension("loading");
    let page_focus = receipt.with_extension("page-focus");
    for agent_takes_focus in [false, true] {
        if page_focus.exists() {
            std::fs::remove_file(&page_focus)?;
        }
        std::fs::write(&loading, "")?;
        let mut shown = false;
        rt.update(|s, tx| shown = s.show_report_in_review(report.clone(), tx));
        step(rt);
        ensure!(shown && rt.state.html.in_review() && !crate::local_html::page_ready(&rt.state));
        ensure!(
            rt.find("browser-loading").is_some(),
            "A pending report should show its loading status above the Browser surface"
        );
        ensure!(
            !page_focus.exists(),
            "WebKit must wait for the page to load"
        );
        if agent_takes_focus {
            let mut focused = false;
            rt.update(|s, tx| focused = s.focus_review_agent(tx));
            step(rt);
            ensure!(
                focused,
                "Need the exact linked agent during the loading test"
            );
        }
        std::fs::remove_file(&loading)?;
        wait(rt, crate::local_html::page_ready)?;
        ensure!(rt.find("browser-loading").is_none());
        if agent_takes_focus {
            step(rt);
            let mut stays_with_agent = false;
            rt.update(|s, tx| {
                stays_with_agent = s.focused_review_agent(tx).is_some();
                tx.live_only();
            });
            ensure!(
                stays_with_agent && !page_focus.exists(),
                "A loaded report stole focus from the agent"
            );
        } else {
            wait(rt, |_| page_focus.exists())
                .context("The report never received the requested focus when it became ready")?;
            ensure!(std::fs::read_to_string(&page_focus)?.ends_with("index.html"));
        }
        rt.update(|s, tx| {
            s.show_review_diff(tx);
        });
        step(rt);
    }
    println!(
        "PASS a delayed report takes its requested focus when ready and leaves a newly focused agent alone"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn prove_command_report_handoff(
    rt: &mut Runtime<State>,
    dir: &Path,
    report: &crate::reports::Binding,
) -> Result<()> {
    const PASTE: &str = "review-question-prepare";
    const NOTE: &str = "COMMAND_REPORT_HANDOFF";
    const QUOTE: &str = "A quoted passage in the Command report.";
    let page = crate::local_html::current_review_report_page(&rt.state)
        .context("The current Command report page")?;
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    step(rt);
    let open_comment = |rt: &mut Runtime<State>| {
        let mut opened = false;
        rt.update(|s, tx| {
            opened = crate::review_ui::drafts::report_selection(
                s,
                report,
                &page,
                crate::local_html::ReportSelection {
                    text: QUOTE.into(),
                    span: None,
                    rect: None,
                },
                None,
                Some([110.0, 106.0, 190.0, 18.0]),
                tx,
            );
            crate::review_ui::drafts::return_to_report_on_close(s);
        });
        step(rt);
        ensure!(opened && rt.state.html.shows_in_command(report));
        crate::proof::visible_controls(rt, &["review-draft-field", PASTE])
    };
    open_comment(rt)?;
    rt.paste(NOTE);
    step(rt);
    let epoch = crate::local_html::page_epoch();
    let worker = rt.state.worker.take();
    let failed = crate::proof::return_on(rt, PASTE);
    rt.state.worker = worker;
    failed?;
    crate::proof::visible_controls(rt, &["review-draft-error", "review-draft-field", PASTE])?;
    ensure!(
        rt.state.html.shows_in_command(report)
            && crate::local_html::page_epoch() == epoch
            && crate::proof::focused(rt, PASTE)
            && rt.find("command-handoff-ready").is_none(),
        "A failed paste should keep the Command report and editor on their original page"
    );
    screenshot(rt, &dir.join("report-command-paste-error-125.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| !s.html.open() && !crate::review_ui::drafts::open(s))
        .context("Rex should acknowledge the paste before the Command report closes")?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&report.target)
            && crate::proof::focused(rt, "terminal")
            && rt.find("command-handoff-ready").is_some(),
        "Only the verified original Command terminal should receive focus"
    );
    let echoed = |s: &State| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == report.target && frame.logical_contents().contains(NOTE)
        })
    };
    ensure!(
        !echoed(&rt.state),
        "Preparing a comment should wait for Return"
    );
    rt.update(|s, tx| crate::command_ui::navigation::set_confirmation(s, "Copied", "Path copied", tx));
    step(rt);
    ensure!(
        rt.find("command-handoff-ready").is_some(),
        "An unrelated confirmation must not hide the unsent prompt"
    );
    rt.key(Key::Enter.into());
    wait(rt, echoed)?;
    rt.update(|s, _| crate::local_html::show_linked_report(s, &report.target, &report.id));
    wait(rt, crate::local_html::page_ready)?;
    ensure!(
        crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(page.as_str())
    );
    open_comment(rt)?;
    tap(rt, "review-draft-delete")?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    Ok(())
}

#[cfg(target_os = "macos")]
fn prove_report_browser_chain(
    rt: &mut Runtime<State>,
    dir: &Path,
    report: &crate::reports::Binding,
    other: &Target,
    receipt: &Path,
    fragment: &str,
) -> Result<()> {
    if !rt.state.command.terminal_prefix_enabled() {
        tap(rt, "show-shortcuts")?;
        crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        tap(rt, "close-shortcuts")?;
    }
    let url = format!("collie://report/{}", report.id);
    let (x, y) = crate::proof::terminal_link_point(rt, &url, false)?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    ensure!(
        rt.find("local-html-surface").is_some(),
        "The published terminal link should open the browser"
    );
    #[cfg(target_os = "macos")]
    {
        let mut retained = false;
        rt.update(|s, tx| {
            let page = crate::local_html::page_epoch();
            retained = during_catalog_reconnect(s, |s| {
                let recovering = !report.current(s);
                crate::local_html::poll(s, tx);
                recovering
                    && crate::local_html::page_ready(s)
                    && crate::local_html::page_epoch() == page
            });
        });
        ensure!(retained, "Rebuilding the catalog reloaded the open preview");
        prove_command_report_handoff(rt, dir, report)?;

        ensure!(!rt.state.review.open, "The report should start in Command");
        let selection = receipt.with_extension("selection");
        let mut comment_shortcut = app_chord('m');
        comment_shortcut.mods.shift = true;
        rt.key(comment_shortcut);
        step(rt);
        std::fs::write(&selection, "A selection whose linked PR is about to change")?;
        rt.update(|s, tx| {
            let owner = s.active_terminal_agent(&report.target).unwrap().id.clone();
            s.attention.review_links.push(collie::review::Link {
                key: "sample/alpha#2".into(),
                agent: owner,
            });
            crate::local_html::poll(s, tx);
            s.attention.review_links.pop();
        });
        ensure!(
            !selection.exists()
                && !rt.state.review.open
                && !crate::review_ui::drafts::open(&rt.state)
        );
        ensure!(rt.find("local-html-surface").is_some());

        let stored_quote = "The report covers this work before a PR exists.";
        let body = "Can you explain the design tradeoff in this report?";
        let mut original_links = None;
        rt.update(|s, _| original_links = Some(std::mem::take(&mut s.attention.review_links)));
        std::fs::write(&selection, stored_quote)?;
        tap(rt, "report-comment")?;
        wait(rt, |s| {
            s.html.review_binding() == Some(report)
                && s.review.report_only()
                && crate::review_ui::drafts::open(s)
                && s.review_agent_route()
                    .is_some_and(|route| route.target == report.target)
        })
        .context("A report without any PR should open a draft next to the original agent")?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(stored_quote))
                && rt.find("review-question-prepare").is_some(),
            "The standalone report draft should retain the quote and exact recipient"
        );
        rt.paste(body);
        tap(rt, "review-draft-save")?;
        ensure!(
            rt.find("review-search-toggle").is_none(),
            "Hide the unrelated queue in a report-only visit"
        );
        tap(rt, "review-queue-toggle")?;
        ensure!(
            rt.find("review-search-toggle").is_some(),
            "The queue remains available on demand"
        );
        tap(rt, "review-queue-toggle")?;
        screenshot(rt, &dir.join("report-before-pr.png"))?;
        tap(rt, "show-terminal")?;
        ensure!(!rt.state.review.open && !rt.state.html.open());
        rt.update(|s, _| {
            s.attention.review_links = original_links.take().unwrap();
            let owner = s.active_terminal_agent(&report.target).unwrap().id.clone();
            s.attention.review_links.push(collie::review::Link {
                key: "sample/alpha#2".into(),
                agent: owner,
            });
            crate::local_html::show_linked_report(s, &report.target, &report.id);
        });
        step(rt);
        wait(rt, crate::local_html::page_ready)?;
        let mut drafts_shortcut = app_chord('d');
        drafts_shortcut.mods.shift = true;
        rt.key(drafts_shortcut);
        wait(rt, |s| {
            s.review.report_only() && crate::review_ui::drafts::open(s)
        })
        .context("The macOS report drafts chord should work from Command")?;
        tap(rt, "review-draft-edit/0")?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(stored_quote))
                && rt.find("review-question-prepare").is_some(),
            "Multiple PRs should keep the original report quote and agent"
        );
        tap(rt, "review-draft-cancel")?;
        tap(rt, "review-draft-close")?;
        tap(rt, "show-terminal")?;
        rt.update(|s, _| {
            s.attention.review_links.pop();
            crate::local_html::show_linked_report(s, &report.target, &report.id);
        });
        step(rt);
        wait(rt, crate::local_html::page_ready)?;
        tap(rt, "report-notes")?;
        wait(rt, |s| {
            s.review.selection_key() == Some("sample/alpha#1") && crate::review_ui::drafts::open(s)
        })?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(body)),
            "Linking the report to a single PR should keep its saved comments"
        );
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        tap(rt, "review-draft-close")?;
        // Return explicitly to the Command report to exercise the selection entry point.
        rt.update(|s, tx| {
            s.hide_review(tx);
            crate::local_html::show_linked_report(s, &report.target, &report.id);
        });
        step(rt);
        wait(rt, crate::local_html::page_ready)?;
        println!(
            "PASS report notes keep their page and agent before a PR, with several PRs, and after one PR is linked"
        );

        let direct_quote = "The report explains this change before showing the patch.";
        std::fs::write(&selection, direct_quote)?;
        tap(rt, "report-comment")?;
        wait(rt, |s| {
            s.html.review_binding() == Some(report)
                && s.review.selection_key() == Some("sample/alpha#1")
                && crate::review_ui::drafts::open(s)
                && s.review_agent_route().is_some_and(|route| route.target == report.target)
        })
        .context("Commenting in Command should open the linked Review and retain the same report and owner")?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(direct_quote))
        );
        ensure!(
            crate::local_html::current_review_report_page(&rt.state).as_deref()
                == Some("index.html")
        );
        screenshot(rt, &dir.join("report-command-comment.png"))?;
        tap(rt, "review-draft-cancel")?;
        println!(
            "PASS a report selection in Command opens the exact linked review draft and rejects a changed PR link"
        );
    }
    let open_patch = |rt: &mut Runtime<State>| -> Result<()> {
        let staged = receipt.with_extension("ready");
        std::fs::write(&staged, fragment)?;
        std::fs::rename(&staged, receipt)?;
        wait(rt, |s| {
            !s.html.in_review()
                && s.review.report_origin.as_ref() == Some(report)
                && s.review.file().is_some_and(|file| {
                    s.review.selection_key() == Some("sample/alpha#1")
                        && file.path == "src/a small b test.rs"
                        && s.review
                            .highlight
                            .and_then(|row| file.lines.get(row))
                            .and_then(|line| line.new)
                            == Some(3)
                })
        })
        .context("A Browser bridge link should open the exact native patch location")
    };
    open_patch(rt)?;
    crate::proof::android_back(rt);
    ensure!(
        !rt.state.review.open
            && rt.state.html.shows_in_command(report)
            && rt.state.snapshot.selected.as_ref() == Some(&report.target),
        "Android Back should restore the Command report and its original terminal"
    );
    crate::proof::android_back(rt);
    ensure!(
        !rt.state.html.open() && rt.state.snapshot.selected.as_ref() == Some(&report.target),
        "Another Back should close the Command report without changing the terminal"
    );
    rt.update(|s, _| crate::local_html::show_linked_report(s, &report.target, &report.id));
    wait(rt, crate::local_html::page_ready)?;
    let command_size = rt.window_viewport();
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    let appendix = "appendix/route%20notes.html";
    rt.update(|s, _| assert!(crate::local_html::visit_linked_report_page(s, report, appendix)));
    wait(rt, |s| {
        crate::local_html::page_ready(s)
            && crate::local_html::current_review_report_page(s).as_deref() == Some(appendix)
    })?;
    let appendix_epoch = crate::local_html::page_epoch();
    open_patch(rt)?;
    tap(rt, "review-return-to-report")?;
    ensure!(
        !rt.state.review.open
            && rt.state.html.shows_in_command(report)
            && rt.state.snapshot.selected.as_ref() == Some(&report.target)
            && crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(appendix)
            && crate::local_html::page_epoch() == appendix_epoch,
        "The patch's Report button should return to the same loaded Command appendix"
    );
    println!("PASS the phone patch button returns to the exact source report page in Command");
    open_patch(rt)?;
    rt.update(|s, _| s.html.discard_parked_report());
    crate::proof::android_back(rt);
    wait(rt, |s| {
        s.html.shows_in_command(report)
            && crate::local_html::page_ready(s)
            && crate::local_html::current_review_report_page(s).as_deref() == Some(appendix)
    })
    .context("Back should recover the source appendix even after the parked renderer is discarded")?;
    rt.set_viewport(command_size, 1.0);
    rt.update(|s, _| assert!(crate::local_html::visit_linked_report_page(s, report, "index.html")));
    wait(rt, crate::local_html::page_ready)?;
    open_patch(rt)?;
    #[cfg(target_os = "macos")]
    {
        let mut retained = false;
        rt.update(|s, tx| {
            let index = s
                .attention
                .reports
                .iter()
                .position(|item| item.id == report.id)
                .unwrap();
            let revision = s.attention.reports[index]
                .revision
                .replace("fixture update".into());
            crate::local_html::poll(s, tx);
            retained = during_catalog_reconnect(s, |s| {
                !report.current(s) && crate::local_html::can_return(s, report)
            });
            s.attention.reports[index].revision = revision;
        });
        ensure!(
            retained,
            "A new source discarded the reading position while Review had the report parked"
        );
        println!("PASS active and parked previews keep their exact report during catalog recovery");
    }
    #[cfg(target_os = "macos")]
    prove_report_focus(rt, report, receipt)?;
    screenshot(rt, &dir.join("report-link-browser-to-diff.png"))?;
    rt.key(app_chord('['));
    step(rt);
    step(rt);
    ensure!(
        rt.state.review.open
            && rt.state.snapshot.selected.as_ref() == Some(&report.target)
            && rt.state.html.review_binding() == Some(report)
            && rt.find("review-report-pane").is_some()
            && rt.find("diff-scroll").is_none()
            && rt.find("back-to-task-report").is_none(),
        "Command-[ should swap the report into Review and preserve its Rex task"
    );
    let original = rt.window_viewport();
    tap(rt, "review-tools")?;
    ensure!(rt.find("review-tool-menu").is_some());
    rt.set_viewport((390.0, 800.0), 1.0);
    wait(rt, |s| s.compact_layout && !s.review_report_covered())?;
    step(rt);
    ensure!(
        rt.find("review-tool-menu").is_none()
            && rt.find("review-detail-heading").is_none()
            && rt.find("local-html-surface").is_some(),
        "A folded report should use the reading area and dismiss the wide Review menu"
    );
    open_patch(rt)?;
    let agent = rt.state.review_agent_route().cloned();
    crate::proof::android_back(rt);
    ensure!(
        rt.state.html.review_binding() == Some(report)
            && rt.state.review_agent_route() == agent.as_ref(),
        "Android Back should return to a source report opened in Review"
    );
    open_patch(rt)?;
    tap(rt, "review-return-to-report")?;
    ensure!(
        rt.state.html.review_binding() == Some(report)
            && rt.state.review_agent_route() == agent.as_ref()
            && rt.find("review-report-pane").is_some()
            && rt.find("review-return-to-report").is_none(),
        "The phone patch header should restore its linked report without changing the agent"
    );
    screenshot(rt, &dir.join("report-return-from-phone-patch.png"))?;
    tap(rt, "compact-review-agent")?;
    crate::proof::android_back(rt);
    ensure!(
        rt.state.html.review_binding() == Some(report)
            && crate::proof::focused(rt, "compact-review-detail"),
        "Back from the agent should focus the visible Report tab"
    );
    tap(rt, "compact-review-agent")?;
    let mut agents = Vec::new();
    let mut launches = Vec::new();
    let mut launch_receipt = None;
    rt.update(|s, _| {
        agents = std::mem::take(&mut s.attention.agents);
        launches = std::mem::take(&mut s.attention.review_launches);
        launch_receipt = s.review.launch_receipt.take();
    });
    // Render the missing companion before the next live HQ poll can replace the fixture snapshot.
    rt.frame(1.0 / 60.0);
    ensure!(
        rt.find("compact-review-agent").is_none()
            && rt.find("local-html-surface").is_some()
            && rt.find("browser-uncovered").is_some(),
        "The report should remain uncovered when its Agent tab disappears"
    );
    rt.update(|s, tx| {
        crate::local_html::find_in_page(s, tx);
        s.attention.agents = agents;
        s.attention.review_launches = launches;
        s.review.launch_receipt = launch_receipt;
    });
    step(rt);
    ensure!(
        rt.find("browser-find-input").is_some() && rt.find("browser-uncovered").is_some(),
        "The returning Agent should leave the active report search visible"
    );
    crate::proof::android_back(rt);
    for (width, height) in [(1460.0, 870.0), (1050.0, 650.0)] {
        rt.set_viewport((width, height), 1.0);
        step(rt);
        let rect = |key: &str| {
            rt.presented(key)
                .with_context(|| format!("Missing pane {key}"))
        };
        let ([left, top, width, height], _) = rect("local-html-surface")?;
        let ([other_left, other_top, _, _], _) = rect("review-diff-agent")?;
        ensure!(
            width > 180.0
                && height > 80.0
                && (left + width <= other_left + 1.0 || top + height <= other_top + 1.0),
            "The report bounds overlapped its linked agent"
        );
    }
    screenshot(rt, &dir.join("report-in-review.png"))?;
    wait(rt, |s| s.review_agent_route().is_some())?;
    let linked = rt
        .state
        .review_agent_route()
        .cloned()
        .context("Linked terminal beside the report")?;
    tap(rt, "review-agent-input")?;
    ensure!(crate::proof::focused(rt, &review_ui::agent::input_key(&linked)));
    crate::proof::android_back(rt);
    ensure!(
        rt.state.review.open && rt.state.review_agent_route() == Some(&linked),
        "Android Back beside the focused agent should stay inside the same Review"
    );
    if !rt.state.html.in_review() {
        rt.update(|s, tx| { s.toggle_review_report(tx); });
        step(rt);
    }
    ensure!(rt.state.html.review_binding() == Some(report));
    rt.set_viewport(original, 1.0);
    step(rt);
    #[cfg(target_os = "macos")]
    {
        const APPENDIX: &str = "appendix/route%20notes.html";
        let open_page = |rt: &mut Runtime<State>, path: &str| {
            let mut opened = false;
            rt.update(|s, _| opened = crate::local_html::visit_review_report_page(s, path));
            step(rt);
            opened
        };
        ensure!(
            !open_page(rt, "../index.html") && !open_page(rt, "https://example.com/report.html")
        );
        let page_title = receipt.with_extension("page-title");
        std::fs::write(&page_title, "Notes for  the\nroute")?;

        ensure!(open_page(rt, APPENDIX));
        wait(rt, crate::local_html::page_ready)?;
        ensure!(rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("browser-page-title")
                && node.text.as_deref() == Some("Notes for the route")
        }));
        std::fs::write(&page_title, "")?;
        ensure!(open_page(rt, "index.html"));
        wait(rt, crate::local_html::page_ready)?;
        ensure!(open_page(rt, APPENDIX));
        wait(rt, crate::local_html::page_ready)?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("browser-page-title")
                    && node.text.as_deref() == Some("route notes.html")
            }),
            "An untitled appendix needs a readable filename"
        );
        let portable = format!("collie://report/{}/{APPENDIX}", report.id);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.update(crate::local_html::copy_link);
        step(rt);
        ensure!(
            clipboard.text().as_deref().map(String::as_str) == Some(portable.as_str()),
            "Copy report link should address the current nested page"
        );
        ensure!(open_page(rt, "index.html"));
        wait(rt, crate::local_html::page_ready)?;
        tap(rt, "review-agent-input")?;
        rt.paste(&portable);
        rt.key(Key::Enter.into());
        let (x, y) = crate::proof::terminal_link_point(rt, &portable, true)?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        wait(rt, |s| {
            crate::local_html::page_ready(s)
                && crate::local_html::current_review_report_page(s).as_deref() == Some(APPENDIX)
                && s.html.review_binding() == Some(report)
        })
        .context("Opening a portable link from the linked terminal should show its exact page")?;
        println!(
            "PASS the current report page copies a portable link that reopens beside its agent"
        );
        let outline_json = receipt.with_extension("outline-json");
        let outline_jump = receipt.with_extension("outline-jump");
        std::fs::write(
            &outline_json,
            serde_json::to_vec(&serde_json::json!([
                {"index": 0, "level": 1, "title": "Summary"},
                {"index": 1, "level": 2, "title": "Backend"},
                {"index": 3, "level": 3, "title": "Test results"},
                {"index": 8, "level": 2, "title": "Command UI"},
                {"index": 17, "level": 3, "title": "Test results"},
                {"index": 2050, "level": 2, "title": "Out-of-range heading"}
            ]))?,
        )?;
        std::fs::write(receipt.with_extension("shortcut"), "11")?;
        for _ in 0..5 {
            step(rt);
        }
        ensure!(
            rt.find("report-outline-query").is_some()
                && rt.find("report-outline-heading/2050").is_none(),
            "The native outline shortcut should open a bounded list of sections"
        );
        rt.paste("results");
        step(rt);
        ensure!(
            rt.find("report-outline-heading/0").is_none()
                && rt.find("report-outline-heading/3").is_some()
                && rt.find("report-outline-heading/17").is_some()
        );
        let labels = rt.elements();
        for label in ["Test results · Backend", "Test results · Command UI"] {
            ensure!(
                labels
                    .iter()
                    .any(|element| element.text.as_deref() == Some(label)),
                "Repeated headings should show their parent: {label}"
            );
        }
        let replace_query = |rt: &mut Runtime<State>, query: &str| {
            rt.key(Key::Home.into());
            let mut selected: rune::KeyEvent = Key::End.into();
            selected.mods.shift = true;
            rt.key(selected);
            step(rt);
            rt.paste(query);
            step(rt);
        };
        replace_query(rt, "command ui results");
        ensure!(
            rt.find("report-outline-heading/17").is_some()
                && rt.find("report-outline-heading/3").is_none(),
            "The query should match words from the heading and its parent"
        );
        replace_query(rt, "results");
        rt.key(Key::Down.into());
        step(rt);
        let tree = rt.accessibility_json();
        let outline = crate::proof::accessibility_node(&tree, "report-outline-query")
            .context("The report outline should expose its focused search field")?;
        ensure!(
            outline["controls"] == serde_json::json!(["report-outline-sections"])
                && outline["activeDescendant"] == "report-outline-heading/17"
                && crate::proof::focused(rt, "report-outline-query"),
            "The report outline should expose the exact highlighted heading to assistive technology"
        );
        let viewport = rt.window_viewport();
        crate::proof::laptop_scale(rt, true);
        crate::proof::visible_controls(
            rt,
            &[
                "report-outline-query",
                "report-outline-heading/17",
                "report-outline-close",
            ],
        )?;
        screenshot(rt, &dir.join("review-report-outline-laptop.png"))?;
        rt.key(Key::Enter.into());
        step(rt);
        let selected: serde_json::Value = serde_json::from_slice(&std::fs::read(&outline_jump)?)?;
        ensure!(
            selected["index"] == 17
                && selected["title"] == "Test results"
                && rt.find("report-outline-query").is_none()
                && crate::local_html::current_review_report_page(&rt.state).as_deref()
                    == Some(APPENDIX),
            "The outline should jump to the exact duplicate heading on the current page"
        );
        let toggle_report = |rt: &mut Runtime<State>| {
            let mut toggled = false;
            rt.update(|s, tx| toggled = s.toggle_review_report(tx));
            step(rt);
            toggled
        };
        ensure!(toggle_report(rt) && !rt.state.html.in_review());
        ensure!(toggle_report(rt));
        wait(rt, crate::local_html::page_ready)?;
        ensure!(
            crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(APPENDIX)
        );
        std::fs::write(receipt.with_extension("shortcut"), "11")?;
        for _ in 0..4 {
            step(rt);
        }
        ensure!(
            rt.find("report-outline-heading/0").is_none()
                && rt.elements().iter().any(|element| {
                    element.key.as_deref() == Some("report-outline-heading/17")
                        && element.item_selected
                }),
            "Reopening the same report outline should keep its filter and selected section"
        );
        rt.key(Key::Escape.into());
        step(rt);
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
        std::fs::write(receipt.with_extension("shortcut"), "3")?;
        for _ in 0..3 {
            step(rt);
        }
        rt.paste("report outline");
        step(rt);
        tap(rt, "palette-command/review-report-outline")?;
        step(rt);
        ensure!(rt.find("report-outline-query").is_some());
        ensure!(open_page(rt, "index.html"));
        wait(rt, crate::local_html::page_ready)?;
        step(rt);
        ensure!(
            rt.find("report-outline-query").is_none(),
            "Navigation should close the old outline"
        );
        std::fs::write(receipt.with_extension("shortcut"), "11")?;
        for _ in 0..4 {
            step(rt);
        }
        ensure!(
            rt.find("report-outline-heading/0").is_some(),
            "A new report page should start with its own unfiltered outline"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(open_page(rt, APPENDIX));
        wait(rt, crate::local_html::page_ready)?;
        println!(
            "PASS report outline searches and jumps to the exact heading, and closes on navigation"
        );

        let quote = "The new route keeps the café parser deterministic.";
        let comment = "What does deterministic mean in this case?";
        let selection = receipt.with_extension("selection");
        let coverage = receipt.with_extension("covered");
        let covered = || std::fs::read_to_string(&coverage).ok().as_deref() == Some("1");
        let draft_marks = receipt.with_extension("draft-marks");
        let marked = |page: &str, count: usize| {
            std::fs::read_to_string(&draft_marks)
                .ok()
                .is_some_and(|receipt| {
                    let mut lines = receipt.lines();
                    let at_page = lines.next().is_some_and(|url| url.ends_with(page));
                    let count_matches = lines
                        .next()
                        .and_then(|line| serde_json::from_str::<Vec<serde_json::Value>>(line).ok())
                        .is_some_and(|marks| marks.len() == count);
                    at_page && count_matches
                })
        };
        let page_version = receipt.with_extension("page-version");
        const ORIGINAL: &str = "\"0123456789abcdef01234567\"";
        std::fs::write(&page_version, ORIGINAL)?;
        let span = serde_json::json!({
            "start": {"path": [13, 0], "offset": 12},
            "end": {"path": [13, 2], "offset": 20},
        });
        std::fs::write(
            receipt.with_extension("selection-json"),
            serde_json::to_vec(&serde_json::json!({"text": quote, "span": span}))?,
        )?;
        tap(rt, "report-comment")?;
        wait(rt, crate::review_ui::drafts::open)?;
        ensure!(
            covered(),
            "The report draft needs to cover the native browser"
        );
        let has_text = |rt: &Runtime<State>, text: &str| {
            rt.elements().iter().any(|element| {
                element
                    .text
                    .as_deref()
                    .is_some_and(|body| body.contains(text))
            })
        };
        ensure!(has_text(rt, "Comment on selection") && has_text(rt, quote));
        ensure!(
            has_text(rt, "Report · appendix/route notes.html"),
            "The source page was lost"
        );
        ensure!(
            rt.find("review-question-prepare").is_some(),
            "No linked report recipient"
        );
        rt.paste(comment);
        screenshot(rt, &dir.join("report-comment-editor.png"))?;
        let mut save_draft = app_chord('s');
        save_draft.mods.shift = false;
        rt.key(save_draft);
        step(rt);
        ensure!(!covered(), "Saving should uncover the report");
        wait(rt, |_| marked(APPENDIX, 1)).context("The saved quote was not marked on its page")?;
        let mark = std::fs::read_to_string(&draft_marks)?;
        ensure!(mark.contains(&serde_json::to_string(quote)?));
        let mark_hit = receipt.with_extension("draft-hit");
        let page_focus = receipt.with_extension("page-focus");
        let clear_focus_receipt = || -> Result<()> {
            if page_focus.exists() {
                std::fs::remove_file(&page_focus)?;
            }
            Ok(())
        };
        clear_focus_receipt()?;
        std::fs::write(&mark_hit, "0")?;
        wait(rt, crate::review_ui::drafts::open)
            .context("The saved marker did not open its draft")?;
        ensure!(
            has_text(rt, quote)
                && has_text(rt, comment)
                && rt.find("review-draft-delete").is_some(),
            "Selecting a marker should open the existing question at that exact quote"
        );
        tap(rt, "review-draft-cancel")?;
        wait(rt, |_| page_focus.exists())
            .context("Closing the edit from a marker should refocus the report page")?;
        ensure!(std::fs::read_to_string(&page_focus)?.ends_with(APPENDIX));

        let another_quote = "The new route keeps the parser explicit.";
        let another_comment = "Is the explicit route important here?";
        std::fs::write(
            receipt.with_extension("selection-json"),
            serde_json::to_vec(&serde_json::json!({
                "text": another_quote,
                "span": {
                    "start": {"path": [13, 0], "offset": 12},
                    "end": {"path": [13, 2], "offset": 28},
                },
            }))?,
        )?;
        clear_focus_receipt()?;
        std::fs::write(receipt.with_extension("shortcut"), "7")?;
        wait(rt, crate::review_ui::drafts::open)?;
        rt.paste(another_comment);
        tap(rt, "review-draft-save")?;
        wait(rt, |_| marked(APPENDIX, 2))?;
        wait(rt, |_| page_focus.exists())
            .context("Saving a comment from the page shortcut should refocus the page")?;
        ensure!(std::fs::read_to_string(&page_focus)?.ends_with(APPENDIX));
        std::fs::write(&mark_hit, "-2")?;
        wait(rt, crate::review_ui::drafts::open)
            .context("Overlapping saved markers did not open Drafts")?;
        ensure!(
            has_text(rt, comment)
                && has_text(rt, another_comment)
                && rt.find("review-draft-input").is_none(),
            "Overlapping marks should open the list so the user can pick either note"
        );
        tap(rt, "review-draft-row/0")?;
        rt.key(Key::Text(" ".into()).into());
        step(rt);
        rt.key(Key::Down.into());
        step(rt);
        rt.key(Key::Text(" ".into()).into());
        step(rt);
        rt.key(Key::Text("p".into()).into());
        step(rt);
        ensure!(
            covered()
                && rt.find("review-draft-batch-prepare").is_some()
                && has_text(rt, quote)
                && has_text(rt, another_quote)
                && has_text(rt, &portable)
                && !preview_contains(&rt.state.snapshot.review.agent, another_comment),
            "A batch of current report notes should preview the exact quotations with the web view covered"
        );
        tap(rt, "review-draft-batch-back")?;
        super::tap_draft_action(rt, "review-draft-batch-clear")?;
        tap(rt, "review-draft-row/0")?;
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        tap(rt, "review-draft-undo-delete")?;
        ensure!(
            has_text(rt, another_comment) && rt.find("review-draft-conversation/0").is_some(),
            "Undo should restore the original question and its conversation"
        );
        tap(rt, "review-draft-close")?;
        wait(rt, |_| marked(APPENDIX, 2))?;
        tap(rt, "report-notes")?;
        tap(rt, "review-draft-row/0")?;
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        tap(rt, "review-draft-close")?;
        wait(rt, |_| marked(APPENDIX, 1))?;

        let layout = rt.state.command.review_agent_placement();
        let viewport = rt.window_viewport();
        let can_back = receipt.with_extension("can-go-back");
        std::fs::write(&can_back, "")?;
        rt.update(|s, _| {
            crate::command_ui::CommandView::set_review_agent_placement(
                s,
                crate::review_ui::AgentPlacement::Beside,
            )
        });
        crate::proof::laptop_scale(rt, true);
        for (width, beside, screenshot_name) in [
            (1040.0, false, "report-toolbar-laptop.png"),
            (1150.0, true, "report-toolbar-laptop-beside.png"),
        ] {
            rt.set_viewport((width, 640.0), 1.0);
            for _ in 0..4 {
                step(rt);
            }
            ensure!(review_ui::sizing::agent_beside_patch(&rt.state) == beside);
            crate::proof::visible_controls(
                rt,
                &[
                    "browser-back",
                    "reload-html",
                    "report-comment",
                    "report-notes",
                    "show-terminal",
                ],
            )
            .context("All report controls should remain visible at 125%")?;
            let tree = rt.accessibility_json();
            let back = crate::proof::accessibility_node(&tree, "browser-back")
                .context("Page history should expose a Back action")?;
            let patch = crate::proof::accessibility_node(&tree, "show-terminal")
                .context("Report view should expose a return to the patch")?;
            ensure!(back["shortcut"].is_null() && patch["shortcut"] == "Command-[ or Escape");
            ensure!(
                rt.presented("local-html-surface")
                    .is_some_and(|(rect, _)| rect[3] > 90.0)
            );
            screenshot(rt, &dir.join(screenshot_name))?;
        }
        std::fs::remove_file(&can_back)?;
        std::fs::remove_file(&page_title)?;
        crate::proof::laptop_scale(rt, false);
        rt.update(|s, _| crate::command_ui::CommandView::set_review_agent_placement(s, layout));
        rt.set_viewport(viewport, 1.0);
        step(rt);
        println!("PASS report titles and compact controls fit with either agent placement at 125%");

        clear_focus_receipt()?;
        std::fs::write(receipt.with_extension("shortcut"), "10")?;
        wait(rt, crate::review_ui::drafts::open)?;
        rt.key(Key::Escape.into());
        step(rt);
        wait(rt, |_| page_focus.exists())
            .context("Closing Drafts from the page shortcut should refocus the page")?;
        ensure!(std::fs::read_to_string(&page_focus)?.ends_with(APPENDIX));
        println!(
            "PASS report markers and keyboard drafts return to the exact page after dismissal or save"
        );
        std::fs::write(receipt.with_extension("shortcut"), "10")?;
        wait(rt, crate::review_ui::drafts::open)?;
        ensure!(has_text(rt, comment));
        tap(rt, "review-draft-edit/0")?;
        ensure!(has_text(rt, quote));
        tap(rt, "review-draft-cancel")?;
        rt.key(Key::Text("p".into()).into());
        step(rt);
        ensure!(!crate::review_ui::drafts::open(&rt.state));
        ensure!(
            rt.state
                .review_agent_route()
                .is_some_and(|route| route.target == report.target)
        );
        ensure!(!preview_contains(
            &rt.state.snapshot.review.agent,
            "What does deterministic mean"
        ));
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.agent, "What does deterministic mean")
                && preview_contains(&s.snapshot.review.agent, "café parser deterministic")
        })?;
        let agent_key = super::super::agent::input_key(
            rt.state
                .review_agent_route()
                .context("Agent beside the report")?,
        );
        let mut draft_key = crate::proof::app_chord('d');
        draft_key.mods.shift = true;
        rt.key(draft_key);
        step(rt);
        ensure!(covered() && crate::review_ui::drafts::open(&rt.state) && has_text(rt, comment));
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            !covered()
                && rt
                    .elements()
                    .iter()
                    .any(|node| { node.key.as_deref() == Some(&agent_key) && node.focused })
                && crate::local_html::current_review_report_page(&rt.state).as_deref()
                    == Some(APPENDIX),
            "Closing Drafts should return focus to the linked agent beside the same report"
        );
        ensure!(open_page(rt, "index.html"));
        wait(rt, crate::local_html::page_ready)?;
        wait(rt, |_| marked("index.html", 0)).context("Draft marks followed us to another page")?;
        std::fs::write(&mark_hit, "0")?;
        wait(rt, |_| !mark_hit.exists())?;
        ensure!(!crate::review_ui::drafts::open(&rt.state));
        println!(
            "PASS report marker actions open the exact draft, show overlaps as a list, and stay scoped to their page"
        );

        tap(rt, "report-notes")?;
        tap(rt, "review-draft-jump/0")?;
        wait(rt, crate::local_html::page_ready)?;
        ensure!(rt.state.html.review_binding() == Some(report));
        ensure!(
            crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(APPENDIX)
        );
        let revealed_selection = receipt.with_extension("revealed-selection");
        wait(rt, |_| revealed_selection.exists())?;
        let reveal = std::fs::read_to_string(&revealed_selection)?;
        let mut lines = reveal.lines();
        ensure!(lines.next().is_some_and(|url| url.ends_with(APPENDIX)));
        let revealed_span: serde_json::Value =
            serde_json::from_str(lines.next().context("Missing saved passage location")?)?;
        ensure!(revealed_span == span && lines.next() == Some(quote));
        println!(
            "PASS a saved report draft restores the exact selected occurrence on its source page"
        );
        let linked_review = rt.state.review.selection_key().map(str::to_owned);
        std::fs::remove_file(&revealed_selection)?;
        rt.update(|s, tx| {
            s.hide_review(tx);
            review_ui::drafts::list_all(s, tx);
        });
        step(rt);
        tap(rt, "review-draft-jump/0").context("Open the original passage from Command")?;
        wait(rt, |_| revealed_selection.exists())?;
        ensure!(
            rt.state.html.review_binding() == Some(report)
                && rt.state.review.selection_key() == linked_review.as_deref()
                && std::fs::read_to_string(&revealed_selection)? == reveal,
            "The library should return to the same report quote beside its linked PR"
        );
        println!("PASS the draft library reopens the exact report passage from Command");
        tap(rt, "show-shortcuts")?;
        ensure!(covered() && rt.state.html.review_binding() == Some(report));
        tap(rt, "close-shortcuts")?;
        ensure!(
            !covered()
                && crate::local_html::current_review_report_page(&rt.state).as_deref()
                    == Some(APPENDIX)
        );
        rt.update(|s, tx| {
            let route = s.snapshot.review.agent_route.take();
            crate::command_ui::palette::toggle(s, tx);
            s.snapshot.review.agent_route = route;
        });
        step(rt);
        rt.paste("open review drafts");
        step(rt);
        tap(rt, "palette-command/review-local-drafts")?;
        wait(rt, crate::review_ui::drafts::open)?;
        ensure!(covered() && has_text(rt, comment));
        tap(rt, "review-draft-close")?;
        ensure!(
            !covered()
                && crate::local_html::current_review_report_page(&rt.state).as_deref()
                    == Some(APPENDIX)
        );
        println!(
            "PASS Review drafts and keyboard help cover the web view and return to the same report page"
        );

        // The appendix can change while index.html and its catalog revision stay put.
        std::fs::remove_file(&revealed_selection)?;
        ensure!(open_page(rt, "index.html"));
        wait(rt, crate::local_html::page_ready)?;
        std::fs::write(&page_version, "\"89abcdef0123456789abcdef\"")?;
        tap(rt, "report-notes")?;
        tap(rt, "review-draft-jump/0")?;
        wait(rt, crate::local_html::page_ready)?;
        ensure!(
            crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(APPENDIX)
                && !revealed_selection.exists(),
            "Show the revised appendix without highlighting a stale selection"
        );
        wait(rt, |_| marked(APPENDIX, 0))
            .context("The revised page still has the earlier draft mark")?;
        tap(rt, "report-notes")?;
        ensure!(has_text(rt, "Earlier report") && rt.find("review-draft-jump/0").is_none());
        rt.key(Key::Text("p".into()).into());
        step(rt);
        ensure!(
            has_text(rt, quote) && has_text(rt, "The report changed."),
            "Preparing an earlier draft should keep its original quote and explain why it cannot be prepared"
        );
        tap(rt, "review-draft-cancel")?;
        ensure!(
            rt.find("review-draft-find-report/0").is_some(),
            "An earlier report quote should offer a search in the current page"
        );
        rt.key(Key::Text("o".into()).into());
        step(rt);
        let find_query = receipt.with_extension("find-query");
        wait(rt, |_| {
            std::fs::read_to_string(&find_query).ok().as_deref() == Some(quote)
        })
        .context("The current report search should use the exact earlier quotation")?;
        ensure!(
            crate::local_html::current_review_report_page(&rt.state).as_deref() == Some(APPENDIX)
                && !crate::review_ui::drafts::open(&rt.state)
                && rt.find("browser-find-input").is_some()
                && !revealed_selection.exists(),
            "The search should stay on the original appendix and avoid reviving the old mark"
        );
        screenshot(rt, &dir.join("report-search-earlier-draft.png"))?;
        clear_focus_receipt()?;
        for _ in 0..3 {
            rt.key(Key::Tab.into());
            step(rt);
        }
        ensure!(
            rt.elements()
                .iter()
                .any(|item| { item.focused && item.key.as_deref() == Some("browser-find-close") }),
            "Tab should reach Close in report Find"
        );
        rt.key(Key::Enter.into());
        wait(rt, |_| page_focus.exists())
            .context("Return on Close in report Find should refocus the same page")?;
        ensure!(std::fs::read_to_string(&page_focus)?.ends_with(APPENDIX));
        std::fs::write(receipt.with_extension("shortcut"), "5")?;
        wait(rt, |s| {
            s.html.open() && !receipt.with_extension("shortcut").exists()
        })?;
        ensure!(rt.find("browser-find-input").is_some());
        clear_focus_receipt()?;
        rt.key(Key::Escape.into());
        wait(rt, |_| page_focus.exists())
            .context("Escape from report Find should refocus the same page")?;
        ensure!(
            std::fs::read_to_string(&page_focus)?.ends_with(APPENDIX)
                && rt.find("browser-find-input").is_none()
        );
        std::fs::write(&page_version, ORIGINAL)?;
        println!(
            "PASS saved quote markers belong to the exact report page and disappear when that page changes"
        );

        // Deliver a selection after the source's revision has changed.
        tap(rt, "report-comment")?;
        rt.update(|s, _| {
            s.attention
                .reports
                .iter_mut()
                .find(|item| item.id == report.id)
                .unwrap()
                .revision = Some("updated while selecting text".to_owned());
        });
        std::fs::write(&selection, "late selection from the older report")?;
        wait(rt, |s| {
            crate::reports::published(s, &report.target).is_some_and(|report| {
                report.revision.as_deref() == Some("updated while selecting text")
            }) && !selection.exists()
        })?;
        ensure!(!crate::review_ui::drafts::open(&rt.state));
        println!(
            "PASS report selection notes reopen the exact subpage, preserve quotation and recipient, and reject a stale capture"
        );
        std::fs::remove_file(&page_version)?;
    }
    rt.key(terminal_prefix_chord());
    step(rt);
    rt.key(Key::Text("r".into()).into());
    wait(rt, |s| s.review.open && !s.html.in_review())
        .context("Ctrl-A then R did not return to the patch")?;
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            rt.state
                .review
                .highlight
                .and_then(|row| file.lines.get(row))
                .and_then(|line| line.new)
                == Some(3)
        }),
        "Returning to the patch should restore the original highlighted line"
    );
    rt.key(terminal_prefix_chord());
    step(rt);
    rt.key(Key::Text("v".into()).into());
    wait(rt, |s| s.html.review_binding() == Some(report))
        .context("Ctrl-A then V did not open the report in place")?;
    rt.key(app_chord('['));
    step(rt);
    ensure!(rt.state.review.open && !rt.state.html.in_review());
    let select_report_command =
        |rt: &mut Runtime<State>, query: &str, command: &str| -> Result<()> {
            wait(rt, |s| s.review_agent_route().is_some())?;
            // Deliver the ready agent route after the palette opens, as the worker can.
            rt.update(|s, tx| {
                let route = s.snapshot.review.agent_route.take();
                crate::command_ui::palette::toggle(s, tx);
                s.snapshot.review.agent_route = route;
            });
            rt.frame(1.0 / 60.0);
            ensure!(
                rt.find("palette-query").is_some(),
                "Palette did not open for {command}"
            );
            rt.paste(query);
            rt.frame(1.0 / 60.0);
            ensure!(
                rt.find(&format!("palette-command/{command}")).is_some(),
                "Missing {command} after the Review preview attached",
            );
            rt.key(Key::Enter.into());
            wait(rt, |s| {
                s.review.open && s.html.review_binding() == Some(report)
            })?;
            step(rt);
            ensure!(rt.find("local-html-surface").is_some());
            Ok(())
        };
    select_report_command(rt, "back to report", "review-back-report")?;

    rt.update(|s, tx| {
        let route = s.snapshot.review.agent_route.take();
        crate::command_ui::palette::toggle(s, tx);
        s.snapshot.review.agent_route = route;
    });
    step(rt);
    rt.paste("find in patch");
    step(rt);
    tap(rt, "palette-command/review-find-patch")?;
    wait(rt, |s| !s.html.in_review() && s.review.finder.open)?;
    ensure!(rt.find("diff-find-input").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(app_chord('['));
    wait(rt, |s| s.html.review_binding() == Some(report))?;
    rt.key(app_chord('p'));
    wait(rt, |s| {
        !s.html.in_review() && crate::review_ui::files::open(s)
    })?;
    ensure!(rt.find("diff-file-query").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(app_chord('['));
    wait(rt, |s| s.html.review_binding() == Some(report))?;
    println!(
        "PASS patch Find and Go to file return from the report even while the agent route changes"
    );

    open_patch(rt)?;
    rt.update(|s, tx| s.select(other.clone(), tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(other))?;
    select_report_command(rt, "open agent report", "review-agent-report")?;
    println!(
        "PASS the command palette returns to the report and opens the exact Review agent's overview"
    );

    open_patch(rt)?;
    rt.update(|s, tx| s.select(other.clone(), tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(other))?;
    let (x, y) = crate::proof::terminal_link_point(rt, &url, true)?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    ensure!(
        rt.state.review.open
            && rt.state.snapshot.selected.as_ref() == Some(other)
            && rt.state.html.review_binding() == Some(report)
            && rt.find("local-html-surface").is_some(),
        "An agent terminal link should open its report in Review alongside the exact companion"
    );
    println!(
        "PASS the Review agent’s report opens beside the linked agent without changing Command"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("local-html-surface").is_none());
    rt.update(|s, tx| s.show_task(&report.target, tx));
    wait(rt, |s| report.current(s))?;
    println!("PASS terminal report click, Browser bridge patch link and return to the same task");
    Ok(())
}
