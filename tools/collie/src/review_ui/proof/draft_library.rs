use super::{
    Context, Detail, Key, MINE, Path, Result, Runtime, State, TEAM, ensure, screenshot, step, tap,
    tap_draft_action, tap_review_tool, wait,
};
use crate::proof::{app_chord, laptop_scale, palette_chord, visible_controls};

const SAVED: &str = "Recovered note with its earlier anchor.";
const CURRENT: &str = "A note for the current review.";

fn key(rt: &mut Runtime<State>, value: &str) {
    rt.key(Key::Text(value.into()).into());
    step(rt);
}

fn filter(rt: &mut Runtime<State>, query: &str) {
    key(rt, "/");
    rt.paste(query);
    step(rt);
}

fn showing(rt: &Runtime<State>, expected: &str) -> bool {
    rt.elements().iter().any(|element| {
        element
            .text
            .as_deref()
            .is_some_and(|text| text.contains(expected))
    })
}

pub(super) fn prove(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.key(palette_chord());
    step(rt);
    rt.paste("all review drafts");
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, crate::review_ui::drafts::library_open)?;
    ensure!(!rt.state.review.open && showing(rt, "All review drafts"));
    if std::env::var_os("COLLIE_TEST_DRAFT_LIBRARY_TOUCH").is_some() {
        rt.set_viewport((390.0, 760.0), 1.0);
        step(rt);
        let button = "review-draft-filter-toggle";
        let (bounds, _) = rt.presented(button).context("Review drafts filter button")?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
            "The draft filter button needs a full touch target: {bounds:?}");
        tap(rt, button)?;
        rt.ime(rune::Ime::Commit("departed".into()));
        step(rt);
        rt.set_keyboard_inset(575.0);
        crate::proof::capture(rt, &dir.join("draft-library-short-touch.png"))?;
        visible_controls(rt, &[
            "review-draft-filter", "review-draft-row/0", "review-draft-more", "review-draft-close",
        ])?;
        ensure!(crate::proof::focused(rt, "review-draft-filter"));
        ensure!(showing(rt, "A draft for a departed review.") && rt.find("review-draft-row/1").is_none());
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((840.0, 720.0), 1.0);
        rt.set_touch_controls(true);
        step(rt);
        ensure!(crate::proof::focused(rt, "review-draft-filter"));
        for key in ["review-draft-filter", "review-draft-more", "review-draft-close"] {
            let (bounds, _) = rt.presented(key).context("Unfolded Review drafts control")?;
            ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0,
                "The unfolded control {key} needs a full touch target: {bounds:?}");
        }
        rt.set_viewport((390.0, 760.0), 1.0);
        step(rt);
        tap(rt, "review-draft-edit/0")?;
        rt.set_keyboard_inset(575.0);
        crate::proof::capture(rt, &dir.join("draft-editor-short-keyboard.png"))?;
        let input = rt.elements().into_iter()
            .find(|node| node.key.as_deref() == Some("review-draft-input"))
            .context("Short Review draft editor input")?;
        ensure!(input.focused && input.visible[3] >= 32.0,
            "The keyboard must keep the focused draft editable: {:?}", input.visible);
        visible_controls(
            rt,
            &["review-draft-source", "review-draft-field", "review-draft-save", "review-draft-cancel"],
        )?;
        let (field, _) = rt.presented("review-draft-field").context("Draft editor touch target")?;
        ensure!(field[3] >= 44.0, "The draft field needs a full touch target: {field:?}");
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((840.0, 720.0), 1.0);
        rt.set_touch_controls(true);
        step(rt);
        for key in ["review-draft-kind/note", "review-draft-save", "review-draft-cancel"] {
            let (bounds, _) = rt.presented(key).context("Unfolded draft editor control")?;
            ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
        }
        step(rt);
        tap(rt, "review-draft-cancel")?;
        ensure!(rt.find("review-draft-filter").is_some() && rt.find("review-draft-row/1").is_none());
        tap(rt, "review-draft-filter")?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find("review-draft-filter").is_none() && crate::review_ui::drafts::library_open(&rt.state));
        rt.set_touch_controls(false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
    }
    if std::env::var_os("COLLIE_TEST_DRAFT_FILTER_STRESS").is_some() {
        let mounted = rt
            .elements()
            .iter()
            .filter(|element| {
                element
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("review-draft-row/"))
            })
            .count();
        let mut timings: Vec<_> = (0..40)
            .map(|_| {
                let start = std::time::Instant::now();
                rt.update(|_, tx| tx.instant());
                rt.frame(0.0);
                start.elapsed().as_micros()
            })
            .collect();
        timings.sort_unstable();
        println!(
            "Unfiltered library with 128 notes: {mounted} mounted, median {} us, p95 {} us",
            timings[20], timings[37],
        );
        ensure!(
            mounted <= 24,
            "The library mounted all {mounted} draft rows"
        );
        rt.key(Key::End.into());
        step(rt);
        crate::proof::visible_controls(rt, &["review-draft-row/127"])
            .context("End should bring the oldest draft into view")?;
        ensure!(showing(rt, "Detached draft 127"));
        rt.key(Key::Home.into());
        step(rt);
        crate::proof::visible_controls(rt, &["review-draft-row/0"])
            .context("Home should return to the newest draft")?;
        filter(rt, "several words missing from stored questions");
        ensure!(showing(rt, "No drafts match."));
        let commits = rt.stats.commits;
        let mut timings = Vec::with_capacity(40);
        for _ in 0..40 {
            let start = std::time::Instant::now();
            rt.update(|_, tx| tx.instant());
            rt.frame(0.0);
            timings.push(start.elapsed().as_micros());
        }
        ensure!(rt.stats.commits - commits >= 40);
        timings.sort_unstable();
        println!(
            "Draft filter with 128 notes: median {} us, p95 {} us",
            timings[20], timings[37],
        );
        timings.clear();
        for _ in 0..20 {
            for key in [Key::Text("x".into()), Key::Backspace] {
                let start = std::time::Instant::now();
                rt.key(key.into());
                rt.frame(0.0);
                timings.push(start.elapsed().as_micros());
            }
        }
        ensure!(showing(rt, "No drafts match."));
        timings.sort_unstable();
        println!(
            "Draft filter keystrokes with 128 notes: median {} us, p95 {} us",
            timings[20], timings[37],
        );
        tap(rt, "review-draft-filter-toggle")?;
    }
    tap_draft_action(rt, "review-draft-copy-all")?;
    let export = clipboard.text().context("All drafts in the clipboard")?;
    ensure!(
        export.matches("\n## ").count() == 128
            && export.contains("https://github.com/sample/alpha/pull/2")
    );
    ensure!(
        export.contains("Detached draft 127"),
        "Copy all dropped the oldest draft"
    );
    tap(rt, "review-draft-row/0")?;
    filter(rt, "sample/alpha#2");
    ensure!(rt.find("review-draft-row/0").is_some() && rt.find("review-draft-row/1").is_none());
    tap(rt, "review-draft-row/0")?;
    key(rt, "e");
    let mut select = app_chord('a');
    select.mods.shift = false;
    rt.key(select);
    rt.paste(SAVED);
    tap(rt, "review-draft-save").context("Save a draft from a departed review")?;
    tap(rt, "review-draft-row/0")?;
    key(rt, "y");
    let copy = clipboard
        .text()
        .context("Detached note and source copied")?;
    ensure!(copy.contains(SAVED) && copy.contains("old/keep.rs:12 (new)"));
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        crate::proof::focused(rt, "review-draft-jump/0"),
        "Tab should focus the selected draft's source as its first action"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#2")
            && matches!(s.review.detail, Detail::Diff(_))
            && !s.review.pending
    })
    .context("Return on a detached draft's source should open the native patch")?;
    ensure!(showing(
        rt,
        "The original draft location could not be matched"
    ));
    rt.update(crate::review_ui::drafts::list_all);
    step(rt);
    ensure!(
        rt.find("review-draft-filter").is_some()
            && showing(rt, SAVED)
            && rt.find("review-draft-row/1").is_none(),
        "Returning from a source should restore the selected library note and its filter"
    );
    tap(rt, "review-draft-close")?;

    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        matches!(s.review.detail, Detail::Diff(_)) && s.review.file().is_some()
    })?;
    let line = rt.state.review.file().context("Current patch file")?.hunks[0];
    let new_draft = |rt: &mut Runtime<State>| -> Result<()> {
        rt.update(|s, tx| {
            s.review.highlight = Some(line + 1);
            tx.focus(crate::review_ui::diff::SCROLL, true);
        });
        key(rt, "c");
        rt.paste(CURRENT);
        tap(rt, "review-draft-save").context("Save from the current patch")
    };
    rt.update(crate::review_ui::drafts::list);
    step(rt);
    ensure!(
        rt.find("review-draft-row/0").is_none() && rt.find("review-draft-library-toggle").is_some()
    );
    key(rt, "a");
    ensure!(showing(rt, "All review drafts") && rt.find("review-draft-row/0").is_some());
    tap(rt, "review-draft-close")?;
    rt.update(|s, tx| {
        s.review.highlight = Some(line + 1);
        tx.focus(crate::review_ui::diff::SCROLL, true);
    });
    key(rt, "a");
    let question = "Why does this change need to live here?";
    rt.paste(question);
    tap(rt, "review-question-copy")?;
    ensure!(
        clipboard.text().is_some_and(|text| {
            text.contains(question) && text.contains("src/a small b test.rs:")
        }),
        "A full draft library should still let the user copy a question with source"
    );
    ensure!(
        rt.find("review-draft-input").is_some()
            && showing(rt, question)
            && showing(rt, "Copied with context.")
            && rt.find("review-draft-manage-capacity").is_some(),
        "Copying without saving should keep the composition open"
    );
    tap(rt, "review-draft-cancel")?;
    new_draft(rt)?;
    ensure!(showing(rt, "Draft limit reached") && rt.find("review-draft-input").is_some());
    tap(rt, "review-draft-manage-capacity")
        .context("Manage saved drafts without leaving the composition")?;
    filter(rt, "sample/alpha#2x");
    ensure!(rt.find("review-draft-row/0").is_none());
    rt.key(Key::Backspace.into());
    step(rt);
    ensure!(
        showing(rt, SAVED),
        "Backspace in the filter must only edit text"
    );
    let viewport = rt.window_viewport();
    rt.set_viewport((1040.0, 640.0), 1.0);
    laptop_scale(rt, true);
    visible_controls(
        rt,
        &[
            "review-draft-remove/0",
            "review-draft-more",
            "review-draft-close",
        ],
    )?;
    screenshot(rt, &dir.join("review-draft-library-laptop.png"))?;
    laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    tap(rt, "review-draft-row/0")?;
    rt.key(Key::Backspace.into());
    step(rt);
    ensure!(rt.find("review-draft-row/0").is_none());
    ensure!(rt.find("review-draft-undo-delete").is_some());
    let mut undo = app_chord('z');
    undo.mods.shift = false;
    rt.key(undo);
    step(rt);
    ensure!(showing(rt, SAVED));
    tap(rt, "review-draft-remove/0")?;
    tap(rt, "review-draft-close")?;
    ensure!(
        rt.find("review-draft-input").is_some() && showing(rt, CURRENT),
        "Return to the same new draft"
    );
    tap(rt, "review-draft-save")?;
    ensure!(rt.find("review-draft-input").is_none());
    rt.update(|s, _| s.review.highlight = Some(line + 3));
    step(rt);
    tap(rt, MINE)?;
    rt.update(crate::review_ui::drafts::list_all);
    step(rt);
    filter(rt, CURRENT);
    tap(rt, "review-draft-row/0")?;
    key(rt, "o");
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#1") && s.review.highlight == Some(line + 1)
    })
    .context("A draft in another review should open its exact saved line")?;
    ensure!(rt.find("review-draft-dialog").is_none());
    screenshot(rt, &dir.join("review-draft-library-source.png"))?;
    rt.state.command.close_settings();
    println!(
        "PASS the draft library opens from Command, safely edits and exports a detached note, opens exact code sources, and keeps a new draft while making room"
    );
    Ok(())
}
