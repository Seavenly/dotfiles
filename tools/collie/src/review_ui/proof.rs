//! Exercise Review through Rune's event, layout and virtual-row APIs.
use super::{Detail, Layout, TUICR_INPUT, diff_key, file_key};

mod draft_library;
mod patch_lanes;
mod patch_reading;
mod report;
use crate::{
    State,
    proof::{
        app_chord, command, discover_shortcut, resident_kib, screenshot, step, tap,
        terminal_prefix_chord, wait, wait_through_reconnect,
    },
};
use anyhow::{Context, Result, ensure};
use collie::backend::Target;
use rune::{Key, Runtime};
use std::{
    path::Path,
    time::{Duration, Instant},
};

const TEAM: &str = "review-pr/sample/alpha#1";
const MINE: &str = "review-pr/sample/alpha#2";
const BETA: &str = "review-pr/sample/beta#3";

fn select_scope(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    tap(rt, "review-scope")?;
    tap(rt, key)
}

pub(crate) fn tap_review_tool(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find("diff-options").is_some() {
        return tap_patch_option(rt, key);
    }
    if rt.find("review-tool-menu").is_none() {
        tap(rt, "review-tools")?;
    }
    tap(rt, key)
}

pub(crate) fn tap_patch_option(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find("diff-option-controls").is_none() {
        tap(rt, "diff-options")?;
    }
    let control = if key == "diff-layout" {
        match rt.state.review.display.layout {
            Layout::Auto => "diff-layout-split",
            Layout::Split => "diff-layout-stacked",
            Layout::Stacked => "diff-layout-auto",
        }
    } else {
        key
    };
    if rt.find(control).is_none() {
        if rt.find("patch-options-back").is_some() {
            tap(rt, "patch-options-back")?;
        }
        if let Some(group) = super::patch_toolbar::group_for_action(&rt.state, control) {
            tap(rt, group.key())?;
        }
    }
    rt.update(|_, tx| tx.scroll_into_view_in("diff-option-controls", control));
    step(rt);
    tap(rt, control)
}

fn tap_draft_action(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    tap(rt, "review-draft-more")?;
    tap(rt, key)
}

pub(crate) fn expand_context(rt: &mut Runtime<State>, dir: &Path, key: &str) -> Result<()> {
    wait(rt, |s| s.review.worker.is_some())?;
    rt.update(|s, tx| s.open_review_pr(key.to_owned(), tx));
    step(rt);
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.gaps.enabled() && s.review.file().is_some())?;
    rt.set_viewport((1460.0, 850.0), 1.0);
    step(rt);
    wait(rt, |s| !s.review.feed.refreshing)?;
    screenshot(rt, &dir.join("context-empty-queue.png"))?;
    let elements = rt.elements();
    ensure!(
        elements.iter().any(|node| {
            node.text.as_deref() == Some("Add repositories to review.json on the Collie HQ host.")
        }) && !elements.iter().any(|node| {
            matches!(
                node.text.as_deref(),
                Some("Team PRs" | "My PRs" | "Agent reviews" | "Saved reviews")
            )
        }),
        "The empty All queue should explain setup without displaying four empty lanes"
    );
    select_scope(rt, "review-filter/agents")?;
    wait(rt, |s| {
        !s.review
            .feed
            .refreshing_for(collie::review::FeedSource::Agents)
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("No agent reviews yet."))
            && rt.state.review.selection_key() == Some(key),
        "An empty Agent scope should identify its own collection and keep the exact patch open"
    );
    select_scope(rt, "review-filter/all")?;
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Expected the fetched native patch");
    };
    let index = diff
        .files
        .iter()
        .position(|file| file.path == "src/café notes.txt")
        .context("Fixture file is missing")?;
    let other = usize::from(index == 0);
    rt.update(|s, tx| {
        s.review.display.layout = Layout::Stacked;
        s.review.set_file(index, tx);
    });
    step(rt);
    if rt.state.review.file != index {
        screenshot(rt, &dir.join("context-file-navigation-failed.png"))?;
        anyhow::bail!(
            "Expected context file {index}, viewport selected {}",
            rt.state.review.file
        );
    }
    let select_gap = |rt: &mut Runtime<State>, gap: usize, action: &str| -> Result<()> {
        let key = format!("review-gap/{index}/{gap}");
        rt.update(|_, tx| tx.scroll_into_view_in(super::diff::SCROLL, &key));
        step(rt);
        tap(rt, &format!("{key}/{action}"))
    };
    let hidden = |s: &State, gap: usize| {
        let review = &s.review;
        Some(
            review
                .gaps
                .rows(review.file, gap, *review.file()?.gaps.get(gap)?),
        )
    };
    let line = |s: &State, gap: usize, tail: bool, offset: usize, number: u32| {
        s.review
            .gaps
            .line(s.review.file, gap, tail, offset)
            .is_some_and(|line| {
                line.new == Some(number)
                    && line.old == Some(number)
                    && line.source_text() == format!("context {number:03}")
            })
    };
    let code = rt
        .state
        .review
        .file()
        .and_then(|file| {
            file.lines
                .iter()
                .position(|line| line.new == Some(130) && line.source_text() == "second change")
        })
        .context("Missing change at the original Git line")?;
    rt.update(|s, _| s.review.highlight = Some(code));
    screenshot(rt, &dir.join("context-collapsed.png"))?;
    select_gap(rt, 1, "down")?;
    wait(rt, |s| line(s, 1, false, 0, 64))?;
    ensure!(hidden(&rt.state, 1).is_some_and(|gap| gap.hidden == Some(43)));
    select_gap(rt, 1, "collapse")?;
    ensure!(
        hidden(&rt.state, 1).is_some_and(|gap| gap.hidden == Some(63) && gap.front == 0),
        "A partially expanded gap should be collapsible from its own controls"
    );
    select_gap(rt, 1, "down")?;
    wait(rt, |s| line(s, 1, false, 0, 64))?;
    select_gap(rt, 1, "up")?;
    wait(rt, |s| line(s, 1, true, 0, 107))?;
    ensure!(
        hidden(&rt.state, 1).is_some_and(|gap| gap.hidden == Some(23))
            && hidden(&rt.state, 0).is_some_and(|gap| gap.hidden == Some(56))
            && hidden(&rt.state, 2).is_some_and(|gap| gap.hidden.is_none()),
        "Opening context in the middle changed another gap"
    );
    screenshot(rt, &dir.join("context-open-both-directions.png"))?;
    select_gap(rt, 1, "all")?;
    wait(rt, |s| {
        hidden(s, 1).is_some_and(|gap| gap.hidden == Some(0))
    })?;
    ensure!(
        line(&rt.state, 1, false, 42, 106)
            && rt.state.review.highlight == Some(code)
            && rt
                .state
                .review
                .file()
                .is_some_and(|file| file.lines[code].new == Some(130)),
        "Showing the entire gap moved the anchored change"
    );
    select_gap(rt, 0, "up")?;
    wait(rt, |s| line(s, 0, true, 0, 37))?;
    select_gap(rt, 2, "all")?;
    wait(rt, |s| {
        hidden(s, 2).is_some_and(|gap| gap.hidden == Some(0))
    })?;
    ensure!(
        line(&rt.state, 2, false, 0, 134) && line(&rt.state, 2, false, 66, 200),
        "Trailing expansion did not finish at EOF"
    );
    let reading_key = super::diff::context_line_key(index, 1, 64);
    let context_offset = |rt: &Runtime<State>| -> Option<f32> {
        let (patch, _) = rt.presented(super::diff::SCROLL)?;
        let (line, _) = rt.presented(&reading_key)?;
        Some(line[1] - patch[1])
    };
    rt.update(|s, tx| {
        s.review.highlight = Some(code);
        s.review.gaps.cursor = None;
        tx.scroll_key_to(&reading_key, 0.0);
    });
    step(rt);
    let before = context_offset(rt).context("Expanded line after scrolling")?;
    ensure!(
        before.abs() < 3.0 && rt.state.review.highlight == Some(code),
        "The expanded line should start at the top: {before}"
    );
    tap_patch_option(rt, "diff-layout-split")?;
    ensure!(
        rt.state.review.split()
            && rt.state.review.context_cursor().is_none()
            && context_offset(rt).is_some_and(|after| (after - before).abs() < 3.0),
        "Choosing Split should keep the same expanded line under the top of the viewport: {before} to {:?}",
        context_offset(rt)
    );
    screenshot(rt, &dir.join("context-reading-position-split.png"))?;
    rt.update(|s, tx| {
        s.review.highlight = None;
        s.review.gaps.cursor = Some(super::context_gaps::Cursor {
            file: index,
            gap: 1,
            number: 107,
        });
        tx.scroll_key_to(&reading_key, 0.0);
    });
    step(rt);
    tap_patch_option(rt, "diff-layout-stacked")?;
    ensure!(
        !rt.state.review.split()
            && context_offset(rt).is_some_and(|after| (after - before).abs() < 3.0),
        "Returning to Stacked should restore the same expanded reading position"
    );
    println!("PASS changing patch layout keeps the first visible expanded context line");
    let last_before_gap = rt
        .state
        .review
        .file()
        .unwrap()
        .lines
        .iter()
        .position(|line| line.new == Some(63))
        .context("Last code line before the gap")?;
    rt.update(|s, tx| {
        s.review.highlight = Some(last_before_gap);
        s.review.reveal(tx);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 64),
        "Arrow navigation should go from the diff into the expanded context"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        rt.state.review.context_cursor().is_none()
            && rt.state.review.highlight == Some(last_before_gap),
        "Arrow navigation should return from the context to the original diff line"
    );
    rt.update(|s, tx| s.review.set_file(other, tx));
    step(rt);
    ensure!(
        hidden(&rt.state, 1).is_some_and(|gap| gap.front == 0),
        "An expansion followed us to a different file"
    );
    rt.update(|s, tx| {
        s.review.display.layout = Layout::Split;
        s.review.set_file(index, tx);
        tx.scroll_key_to(super::diff::context_line_key(index, 1, 107), 48.0);
    });
    step(rt);
    ensure!(rt.state.review.split() && line(&rt.state, 1, true, 0, 107));
    screenshot(rt, &dir.join("context-split.png"))?;
    println!("PASS independent leading, middle and trailing context in stacked and split layouts");

    let find_context = |rt: &mut Runtime<State>, query: Option<&str>| {
        rt.key(app_chord('f'));
        step(rt);
        if let Some(query) = query {
            rt.paste(query);
        }
        rt.key(Key::Enter.into());
        step(rt);
    };
    find_context(rt, Some("CONTEXT 06"));
    for number in 60..=64 {
        let review = &rt.state.review;
        let selected = review
            .context_cursor()
            .map(|cursor| cursor.number)
            .or_else(|| {
                let change = review.file()?.lines.get(review.highlight?)?;
                change.new.or(change.old)
            });
        ensure!(
            selected == Some(number),
            "Find should visit patch and expanded lines in order, expected {number} got {selected:?}"
        );
        rt.key(Key::Enter.into());
        step(rt);
    }
    rt.key(Key::Escape.into());
    step(rt);
    let mut next_match = app_chord('g');
    next_match.mods.shift = false;
    rt.key(next_match.clone());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 66)
            && rt.find(super::diff::FIND).is_none(),
        "Find Next should keep the panel closed and visit the next expanded line"
    );
    next_match.mods.shift = true;
    rt.key(next_match.clone());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 65)
            && rt.find(super::diff::FIND).is_none(),
        "Find Previous should return to the prior expanded line without opening the search"
    );
    for _ in 0..2 {
        rt.key(Key::Down.into());
        step(rt);
    }
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 67),
        "The reader should be able to move off the search match"
    );
    next_match.mods.shift = false;
    rt.key(next_match.clone());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 68),
        "Find Next should continue below the manually selected line"
    );
    for _ in 0..2 {
        rt.key(Key::Up.into());
        step(rt);
    }
    next_match.mods.shift = true;
    rt.key(next_match);
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 65),
        "Find Previous should continue above the manually selected line"
    );
    rt.key(app_chord('f'));
    step(rt);
    let mut select_query = app_chord('a');
    select_query.mods.shift = false;
    rt.key(select_query);
    rt.paste("CONTEXT 107");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.context_cursor().is_some_and(|cursor| {
            cursor.file == index && cursor.gap == 1 && cursor.number == 107
        }) && rt
            .elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("1 of 1")),
        "Patch Find should match and reveal the exact expanded unchanged line"
    );
    crate::proof::visible_controls(rt, &[super::diff::MATCH_MARK])?;
    screenshot(rt, &dir.join("context-find-split.png"))?;
    rt.key(Key::Escape.into());
    step(rt);

    let key = super::diff::context_code_key(&rt.state.review, index, 1, 107, true);
    let presented = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(key) && node.visible[3] >= 15.0)
    };
    ensure!(
        presented(rt, &key),
        "The old context line needs to be on screen before selecting it"
    );
    rt.update(|_, tx| {
        tx.focus(super::diff::SCROLL, true);
        tx.select_text(&key, 0..11);
    });
    step(rt);
    ensure!(rt.selected_text().as_deref() == Some("context 107"));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    ensure!(rt.find("review-draft-save").is_some());
    rt.paste("What calls this unchanged code?");
    tap(rt, "review-draft-save")?;
    let pencil = format!("diff-draft-context/{index}/old/107");
    screenshot(rt, &dir.join("context-selection-mark.png"))?;
    ensure!(
        presented(rt, &pencil),
        "The saved draft should show a pencil on the original old line"
    );
    crate::proof::return_on(rt, &pencil)?;
    screenshot(rt, &dir.join("context-selection-draft.png"))?;
    ensure!(
        rt.find("review-draft-delete").is_some(),
        "Return on the unchanged line marker should open its exact draft"
    );
    tap(rt, "review-draft-cancel")?;
    context_line(rt, &key)?;
    rt.resolve_popup(Some("collapse-context"))
        .context("Expanded lines should offer Collapse unchanged lines")?;
    step(rt);
    ensure!(
        rt.find(&pencil).is_none()
            && hidden(&rt.state, 1).is_some_and(|gap| gap.hidden == Some(63))
            && hidden(&rt.state, 0).is_some_and(|gap| gap.back == 20)
            && hidden(&rt.state, 2).is_some_and(|gap| gap.hidden == Some(0)),
        "Collapsing one gap must keep the surrounding expansions"
    );
    find_context(rt, None);
    ensure!(
        rt.state.review.context_cursor().is_none()
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("No matches")),
        "The same query should stop matching a context line when its gap is folded"
    );
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    tap(rt, "review-draft-jump/0")?;
    wait(rt, |s| {
        s.review.gaps.line_by_number(index, 1, 107).is_some() && !super::drafts::open(s)
    })?;
    step(rt);
    ensure!(
        presented(rt, &pencil),
        "The saved draft did not reveal the exact old context line"
    );
    println!("PASS an old-side context draft reopens its unchanged line after the gap is closed");
    find_context(rt, None);
    ensure!(
        rt.state.review.context_cursor().is_some_and(|cursor| {
            cursor.file == index && cursor.gap == 1 && cursor.number == 107
        })
    );
    rt.key(Key::Escape.into());
    step(rt);
    println!("PASS Find includes opened context and follows expansion and collapse");

    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 108),
        "Down from a saved context anchor should move to the next unchanged line"
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.key(Key::Text("y".into()).into());
    step(rt);
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some("src/café notes.txt:108"));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("context 108")),
        "A context cursor should let a keyboard reviewer comment on the exact line"
    );
    tap(rt, "review-draft-cancel")?;
    screenshot(rt, &dir.join("context-keyboard-cursor.png"))?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("z".into()).into());
    step(rt);
    ensure!(
        rt.state.review.context_cursor().is_none()
            && hidden(&rt.state, 1).is_some_and(|gap| gap.hidden == Some(63))
            && rt.elements().iter().any(|element| {
                element.key.as_deref() == Some(&format!("review-gap/{index}/1/all"))
                    && element.focused
            }),
        "Z should fold the focused unchanged lines and focus the restored gap control"
    );
    screenshot(rt, &dir.join("context-folded-with-keyboard.png"))?;
    rt.update(|s, tx| {
        s.review.highlight = None;
        s.review.gaps.cursor = None;
        tx.focus(super::diff::SCROLL, true);
    });
    rt.key(Key::Text("x".into()).into());
    step(rt);
    let expected_focus = format!("review-gap/{index}/0/all");
    let mut focused = false;
    rt.update(|_, tx| {
        focused = tx.focused() == Some(expected_focus.as_str());
        tx.live_only();
    });
    ensure!(focused, "X should focus the first collapsed gap");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .context_cursor()
            .is_some_and(|cursor| cursor.gap == 0 && cursor.number == 1)
    })
    .with_context(|| {
        format!(
            "Keyboard expansion did not focus the first line: file {}, cursor {:?}, message {:?}",
            rt.state.review.file, rt.state.review.gaps.cursor, rt.state.review.message
        )
    })?;
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .context_cursor()
            .is_some_and(|cursor| cursor.number == 2)
    );
    println!(
        "PASS keyboard expansion focuses the unchanged lines and allows copying their locations and drafting from them"
    );
    Ok(())
}

pub(crate) fn expand_worktree_context(
    rt: &mut Runtime<State>,
    dir: &Path,
    data: &str,
) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        root: String,
        file: String,
        target: Target,
    }
    let fixture: Fixture = serde_json::from_str(data)?;
    wait(rt, |s| s.review.worker.is_some() && s.attention_loaded)?;
    rt.update(|s, tx| {
        s.open_local_diff(
            fixture.target,
            fixture.root,
            collie::worktree::DiffScope::Unstaged,
            Some(fixture.file),
            tx,
        );
    });
    wait(rt, |s| {
        s.review.gaps.source_revision().is_some() && s.review.file().is_some()
    })?;
    let (changed, new_line) = rt
        .state
        .review
        .file()
        .unwrap()
        .lines
        .iter()
        .enumerate()
        .find_map(|(row, line)| {
            (line.kind == collie::review_diff::Kind::Added).then_some((row, line.new?))
        })
        .context("Working-copy addition for a report")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.update(|s, tx| {
        s.review.highlight = Some(changed);
        s.review.reveal(tx);
    });
    step(rt);
    context_line(rt, &format!("diff-new-line/{new_line}"))?;
    rt.resolve_popup(Some("copy-report-link"))
        .context("A tracked worktree line should offer a link for a report")?;
    let fragment = clipboard
        .text()
        .context("Missing working-copy report link")?;
    ensure!(
        fragment.starts_with("#collie-review?root=")
            && fragment.contains("&amp;scope=unstaged")
            && fragment.contains(&format!("&amp;line={new_line}&amp;side=new"))
            && fragment.contains("&amp;text="),
        "A worktree report link should keep its exact root, scope, line, side and source"
    );
    rt.update(|s, _| s.review.highlight = None);
    let review = &rt.state.review;
    let file = review.file;
    let (index, gap) = review
        .file()
        .context("Working-copy file")?
        .gaps
        .iter()
        .copied()
        .enumerate()
        .find(|(_, gap)| gap.new_start == gap.old_start + 2 && gap.len.is_some_and(|len| len > 20))
        .context("Missing unchanged range after a two-line insertion")?;
    let version = review.gaps.source_revision().unwrap().to_owned();
    rt.update(|s, tx| {
        s.review.display.layout = Layout::Split;
        tx.scroll_key_to(super::diff::gap_key(file, index), 48.0);
    });
    step(rt);
    tap(rt, &format!("review-gap/{file}/{index}/down"))?;
    let line_visible = |s: &State| {
        s.review
            .gaps
            .line(file, index, false, 0)
            .is_some_and(|line| {
                line.old == Some(gap.old_start)
                    && line.new == Some(gap.new_start)
                    && line.source_text() == format!("context {:03}", gap.old_start)
            })
    };
    wait(rt, line_visible)?;
    screenshot(rt, &dir.join("working-context-offset.png"))?;
    rt.update(|s, _| {
        s.refresh_patch();
    });
    wait(rt, |s| !s.review.pending)?;
    ensure!(
        line_visible(&rt.state) && rt.state.review.gaps.source_revision() == Some(version.as_str()),
        "Refreshing the same snapshot discarded opened worktree context"
    );
    println!(
        "PASS working-copy context uses immutable old lines, offsets both sides, and survives a same-source refresh"
    );
    Ok(())
}

fn tap_patch_file(rt: &mut Runtime<State>, index: usize) -> Result<()> {
    let row = file_key(index);
    if rt.find(&row).is_some() {
        return tap(rt, &row);
    }
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("A native patch is required to select a file");
    };
    let path = diff
        .files
        .get(index)
        .context("Missing patch file")?
        .path
        .clone();
    tap_patch_option(rt, "diff-file-picker")?;
    rt.paste(&path);
    step(rt);
    tap(rt, &format!("diff-file-pick/{index}"))
}

fn focus_next(rt: &mut Runtime<State>, expected: &str) -> Result<()> {
    rt.key(app_chord('\\'));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(expected) && item.focused),
        "Review pane shortcut should focus {expected}",
    );
    Ok(())
}

fn prove_refresh_cursor(rt: &mut Runtime<State>) -> Result<()> {
    let fixture = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?).join("alpha.json");
    let original = std::fs::read(&fixture)?;
    let mut feed: Vec<serde_json::Value> = serde_json::from_slice(&original)?;
    feed.retain(|row| row["number"] != 7);
    let refresh = |rt: &mut Runtime<State>| {
        rt.key(Key::Text("g".into()).into());
        step(rt);
    };

    select_scope(rt, "review-filter/team")?;
    tap(rt, "review-pr/sample/alpha#7")?;
    let command = rt.state.snapshot.selected.clone();
    std::fs::write(&fixture, serde_json::to_vec(&feed)?)?;
    let observed = (|| {
        refresh(rt);
        wait(rt, |s| {
            !s.review.feed.refreshing
                && !s
                    .review
                    .feed
                    .pulls
                    .iter()
                    .any(|pr| pr.key == "sample/alpha#7")
        })?;
        ensure!(
            rt.state.review.selection_key() == Some("sample/alpha#8")
                && rt.state.snapshot.selected == command
                && rt.elements().iter().any(|row| row.key.as_deref()
                    == Some("review-pr/sample/alpha#8")
                    && row.focused),
            "Removing a focused PR should keep the same queue index and the same Command terminal",
        );
        Ok::<(), anyhow::Error>(())
    })();
    std::fs::write(&fixture, original)?;
    observed?;

    refresh(rt);
    wait(rt, |s| {
        !s.review.feed.refreshing
            && s.review
                .feed
                .pulls
                .iter()
                .any(|pr| pr.key == "sample/alpha#7")
    })?;
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#8")
            && rt
                .elements()
                .iter()
                .any(|row| row.key.as_deref() == Some("review-pr/sample/alpha#8") && row.focused),
        "Reinserting a row before the cursor moved its selection",
    );
    println!("PASS Review refresh retains the selected PR or the same focused queue index");
    Ok(())
}

fn prove_copy_line(rt: &mut Runtime<State>, input: &str, agent: bool) -> Result<()> {
    const SAMPLE: &str = "clip 日本 é";
    let read = |s: &State| {
        let result = if agent {
            &s.snapshot.review.agent
        } else {
            &s.snapshot.review.tuicr
        };
        result
            .as_ref()
            .and_then(|frame| frame.as_ref().ok())
            .and_then(|frame| frame.contents().lines().position(|line| line == SAMPLE))
    };
    rt.paste(SAMPLE);
    rt.key(Key::Enter.into());
    wait(rt, |s| read(s).is_some())
        .context("The review terminal did not echo the selection fixture")?;
    let row = read(&rt.state).context("The echoed selection fixture disappeared")?;
    let [x, y, _, _] = rt
        .elements()
        .iter()
        .find(|entry| entry.key.as_deref() == Some(input))
        .context("Review terminal grid is missing")?
        .rect;
    let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
    let y = y + 8.0 + (row as f32 + 0.5) * crate::terminal::CELL_H;
    let clipboard = rune::clipboard::memory();
    clipboard.set_text("untouched");
    rt.use_clipboard(&clipboard);
    crate::proof::drag_terminal(rt, (x + 8.0 + 0.1 * cell, y), (x + 8.0 + 11.2 * cell, y));
    rt.key(app_chord('c'));
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == SAMPLE)
    })
    .with_context(|| {
        format!(
            "Copying Review text should preserve wide and combining characters, got {:?}",
            clipboard.text()
        )
    })?;
    clipboard.set_text("untouched");
    open_preview_menu(rt, input)?;
    rt.resolve_popup(Some("copy"))?;
    wait(rt, |_| {
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == SAMPLE)
    })
    .context("Copy from the Review terminal menu should use its existing selection")?;
    Ok(())
}

fn open_preview_menu(rt: &mut Runtime<State>, input: &str) -> Result<()> {
    let [x, y, _, _] = rt
        .elements()
        .iter()
        .find(|entry| entry.key.as_deref() == Some(input))
        .context("Review terminal for secondary click")?
        .rect;
    rt.secondary_down(x + 18.0, y + 20.0);
    rt.secondary_up(x + 18.0, y + 20.0);
    step(rt);
    ensure!(
        rt.popup_menu().is_some(),
        "Review terminal {input} did not open a context menu"
    );
    Ok(())
}

fn prove_tuicr_link_menu(rt: &mut Runtime<State>) -> Result<()> {
    const URL: &str = "https://example.test/collie-review";
    let frame = rt
        .state
        .snapshot
        .review
        .tuicr
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .context("tuicr output for link menu")?;
    let row = frame
        .rows
        .iter()
        .position(|row| row.web_link_at(1).is_some_and(|link| link.url == URL))
        .context("The OSC link was absent from the tuicr output")?;
    let [x, y, _, _] = rt
        .elements()
        .iter()
        .find(|item| item.key.as_deref() == Some("review-tuicr-input"))
        .context("tuicr viewport for link menu")?
        .rect;
    let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
    let x = x + 8.0 + 1.5 * cell;
    let y = y + 8.0 + (row as f32 + 0.5) * crate::terminal::CELL_H;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    rt.resolve_popup(Some("copy-link"))?;
    wait(rt, |_| {
        clipboard.text().is_some_and(|value| value.as_str() == URL)
    })
    .context("Copy link address should use the link at the clicked terminal cell")?;
    Ok(())
}

fn find_preview_output(
    rt: &mut Runtime<State>,
    input: &str,
    agent: bool,
    image: Option<&Path>,
) -> Result<()> {
    rt.key(app_chord('f'));
    step(rt);
    ensure!(
        rt.find("terminal-search-input").is_some(),
        "Command-F did not open Find in the focused Review terminal",
    );
    rt.paste("clip 日本");
    let only_focused_terminal = |s: &State| {
        let (wanted, other) = if agent {
            (&s.snapshot.review.agent, &s.snapshot.review.tuicr)
        } else {
            (&s.snapshot.review.tuicr, &s.snapshot.review.agent)
        };
        let matched = wanted
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|frame| frame.search.as_ref())
            .and_then(|update| update.result.as_ref().ok())
            .is_some_and(|result| {
                result.count > 0 && !result.pending && result.highlight.is_some()
            });
        matched
            && other
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_none_or(|frame| frame.search.is_none())
    };
    wait(rt, only_focused_terminal)
        .context("Review search did not highlight only the active terminal's Unicode match")?;
    if !agent {
        let route = rt
            .state
            .review_agent_route()
            .context("Agent beside tuicr")?;
        let agent_key = super::agent::input_key(route);
        let selection = rt.state.review.selection_key().map(str::to_owned);
        let original = rt.state.snapshot.selected.clone();
        for key in ["terminal-search-input", "terminal-search-newer"] {
            rt.update(|_, tx| tx.focus(key, true));
            step(rt);
            focus_next(rt, &agent_key)?;
            ensure!(
                only_focused_terminal(&rt.state)
                    && rt.state.review.selection_key() == selection.as_deref()
                    && rt.state.snapshot.selected == original,
                "Cycling panes from tuicr Find should keep the query and both selected targets"
            );
        }
        rt.update(|_, tx| tx.focus("terminal-search-input", true));
        step(rt);
    }
    if let Some(path) = image {
        screenshot(rt, path)?;
    }
    rt.key(Key::Escape.into());
    wait(rt, |s| {
        let wanted = if agent {
            &s.snapshot.review.agent
        } else {
            &s.snapshot.review.tuicr
        };
        wanted
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|frame| frame.search.is_none())
    })?;
    ensure!(
        rt.find("terminal-search-input").is_none()
            && rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(input) && node.focused),
        "Closing Review Find did not restore the terminal's input focus",
    );
    rt.key(app_chord('f'));
    step(rt);
    let selection = rt
        .elements()
        .iter()
        .find(|node| node.key.as_deref() == Some("terminal-search-input"))
        .and_then(|node| node.edit_range);
    ensure!(
        selection == Some([0, "clip 日本".len()]),
        "Reopening Review Find should select its previous query in {input}, got {selection:?}"
    );
    wait(rt, only_focused_terminal).with_context(|| {
        let status = rt.elements().iter().find(|node| node.key.as_deref() == Some("terminal-search-status")).and_then(|node| node.text.clone());
        format!("Reopening Review Find should find only this terminal's query in {input}, got {status:?}")
    })?;
    rt.key(Key::Escape.into());
    step(rt);
    Ok(())
}

fn prove_latest_overview(rt: &mut Runtime<State>) -> Result<()> {
    let fixture = Path::new(&std::env::var("REVIEW_FIXTURE")?).to_owned();
    let hold = fixture.join("hold-overview");
    std::fs::write(&hold, "hold the first PR detail")?;
    let navigation = (|| {
        tap(rt, BETA)?;
        wait(rt, |_| fixture.join("held-overview-started").is_file())?;
        for (row, key) in [
            (TEAM, "sample/alpha#1"),
            (BETA, "sample/beta#3"),
            (MINE, "sample/alpha#2"),
        ] {
            rt.update(|_, tx| tx.scroll_into_view_in("review-list", row));
            step(rt);
            tap(rt, row)?;
            ensure!(
                rt.state.review.selection_key() == Some(key),
                "Queue click did not select {key}"
            );
        }
        Ok::<(), anyhow::Error>(())
    })();
    std::fs::remove_file(hold)?;
    navigation?;
    wait(rt, |s| {
        s.review.overview.as_ref().is_some_and(|result| {
            result
                .as_ref()
                .is_ok_and(|data| data.key == "sample/alpha#2")
        })
    })
    .with_context(|| {
        format!(
            "A slow overview discarded the selected PR {:?}. Current detail: {:?}",
            rt.state.review.selection_key(),
            rt.state
                .review
                .overview
                .as_ref()
                .map(|item| item.as_ref().map(|data| &data.key))
        )
    })?;
    println!(
        "PASS rapid queue navigation keeps the last selected PR while older details are still loading"
    );
    Ok(())
}

pub fn local_fidelity(rt: &mut Runtime<State>, dir: &Path, block: &str) -> Result<()> {
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    tap(rt, &format!("block/{block}"))?;
    wait(rt, |s| {
        s.hq_worker.is_some()
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target.block == block)
    })?;
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    crate::proof::select_inspector_panel(rt, "inspector-git")?;
    let ready = Instant::now() + Duration::from_secs(8);
    while rt.find("git-change/Makefile").is_none() && Instant::now() < ready {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    let has = |rt: &Runtime<State>, expected: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(expected))
    };
    tap(rt, "git-change/Makefile")?;
    wait(rt, |s| {
        s.review.file().is_some_and(|file| file.path == "Makefile")
    })?;
    ensure!(
        has(rt, "⇥   @echo ready") && has(rt, "    @echo ready"),
        "The Makefile patch should visibly distinguish a tab from four spaces"
    );
    let changes = rt
        .state
        .review
        .file()
        .unwrap()
        .lines
        .iter()
        .filter(|line| line.old == Some(2) || line.new == Some(2));
    ensure!(
        rt.state.review.file().unwrap().lines.iter().any(|line| {
            line.old == Some(3) && line.new == Some(3) && line.source_text().is_empty()
        }),
        "Git's unprefixed blank context should keep both line numbers"
    );
    ensure!(
        changes.count() == 2
            && rt
                .state
                .review
                .file()
                .unwrap()
                .lines
                .iter()
                .filter(|line| line.inline_change().is_some())
                .count()
                == 2,
        "The replacement should highlight the whitespace on both sides"
    );
    ensure!(
        has(rt, "File mode 100644 → 100755"),
        "The text patch omitted its file mode change"
    );
    ensure!(
        rt.find("diff-files").is_none(),
        "The automatic rail should give a single-file patch the full width"
    );
    tap_patch_option(rt, "diff-find")?;
    for (index, query) in ["\t@echo ready", "    @echo ready"].into_iter().enumerate() {
        if index > 0 {
            let mut select_all = app_chord('a');
            select_all.mods.shift = false;
            rt.key(select_all);
        }
        rt.paste(query);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("1 of 1"))
                && rt.state.review.file().is_some_and(|file| {
                    rt.state
                        .review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| line.source_text() == query)
                }),
            "Patch search should distinguish the Makefile tab and four spaces, query {query:?}"
        );
        if index == 0 {
            screenshot(rt, &dir.join("makefile-search-tab.png"))?;
        }
    }
    rt.key(Key::Escape.into());
    step(rt);
    println!("PASS patch search preserves literal indentation when looking through Git changes");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    for (side, expected) in [("old", "\t@echo ready"), ("new", "    @echo ready")] {
        context_line(rt, &format!("diff-{side}-line/2"))?;
        rt.resolve_popup(Some("line-text"))?;
        ensure!(
            clipboard
                .text()
                .is_some_and(|value| value.as_str() == expected),
            "Copy line altered {side} indentation"
        );
    }
    context_line(rt, "diff-old-line/2")?;
    rt.resolve_popup(Some("hunk-context"))?;
    let Some(super::Selection::Local { root, .. }) = &rt.state.review.selection else {
        anyhow::bail!("The Makefile preview lost its local worktree");
    };
    let expected = format!(
        "Unstaged file in {}\nMakefile\nFile mode 100644 → 100755\n\n@@ -1,3 +1,3 @@\n verify:\n-\t@echo ready\n+    @echo ready\n \n",
        collie::review_diff::escaped_path(root)
    );
    ensure!(
        clipboard.text().as_deref() == Some(&expected),
        "Copy hunk omitted unstaged provenance or altered the patch: {:?}",
        clipboard.text()
    );
    clipboard.set_text("unchanged");
    context_line(rt, &super::diff::diff_key(rt.state.review.file, 0))?;
    rt.resolve_popup(Some("hunk-context"))?;
    ensure!(
        clipboard.text().as_deref() == Some(&expected),
        "The hunk header did not copy the same exact patch"
    );
    screenshot(rt, &dir.join("makefile-whitespace.png"))?;
    tap_patch_option(rt, "diff-layout")?;
    ensure!(
        has(rt, "⇥   @echo ready") && has(rt, "    @echo ready"),
        "The paired layout should also distinguish the whitespace"
    );
    screenshot(rt, &dir.join("makefile-paired.png"))?;
    let saved_line = rt
        .state
        .review
        .file()
        .and_then(|file| {
            file.lines
                .iter()
                .position(|line| line.new == Some(2) && line.old.is_none())
        })
        .context("Unstaged Makefile addition")?;
    rt.update(|s, tx| {
        s.review.highlight = Some(saved_line);
        tx.focus(super::diff::SCROLL, true);
    });
    rt.key(Key::Text("c".into()).into());
    step(rt);
    rt.paste("Keep the exact checkout and unstaged side.");
    tap(rt, "review-draft-save")?;

    tap(rt, "review-back")?;
    tap(rt, "git-change/run-fixture")?;
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "run-fixture")
    })?;
    ensure!(
        has(rt, "File mode 100644 → 100755") && rt.find("diff-scroll").is_none(),
        "The mode-only patch should show the old and new Git modes"
    );
    screenshot(rt, &dir.join("permission-only-diff.png"))?;
    tap_patch_option(rt, "diff-files-visible")?;
    ensure!(
        rt.find("diff-files").is_some(),
        "An explicit rail preference should still show the file"
    );
    rt.key(crate::proof::palette_chord());
    step(rt);
    rt.paste("all review drafts");
    rt.key(Key::Enter.into());
    wait(rt, super::drafts::library_open)?;
    tap(rt, "review-draft-jump/0")
        .context("A detached working-copy draft should offer its source")?;
    wait(rt, |s| {
        s.review.file().is_some_and(|file| file.path == "Makefile")
            && s.review.highlight == Some(saved_line)
            && s.review
                .worktree_editor_target()
                .is_some_and(|(target, _)| target.block == block)
    })
    .context("A working-tree draft should open its exact unstaged file and line")?;
    screenshot(rt, &dir.join("worktree-draft-source.png"))?;
    println!(
        "PASS the library returns to a detached working-copy draft's exact file and unstaged line"
    );
    println!(
        "PASS native Git diff shows whitespace and mode changes and copies exact lines and scoped hunks"
    );
    Ok(())
}

pub fn local_bookmark(rt: &mut Runtime<State>, dir: &Path, fixture: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        mode: String,
        source: Target,
        other: Target,
        head: Option<String>,
    }
    let Fixture {
        mode,
        source,
        other,
        head,
    } = serde_json::from_str(fixture)?;
    wait(rt, |s| {
        s.review.worker.is_some()
            && crate::ui::terminal_for(s, &source).is_some()
            && crate::ui::terminal_for(s, &other).is_some()
    })?;
    let select = |rt: &mut Runtime<State>, target: &Target| -> Result<()> {
        rt.update(|s, tx| s.show_task(target, tx));
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target)
        })?;
        crate::proof::select_inspector_panel(rt, "inspector-git")
    };
    let wait_key = wait_for_git_control;
    let highlighted = |s: &State, number| {
        s.review.file().is_some_and(|file| {
            file.path == "unstaged.txt"
                && s.review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| {
                        line.new == Some(number) && line.source_text() == "modified"
                    })
        })
    };
    let pinned_head = |s: &State| {
        !s.review.pending
            && s.review
                .file()
                .is_some_and(|file| file.path == "committed-only.txt")
            && s.review
                .local_range
                .as_ref()
                .is_some_and(|range| Some(&range.head) == head.as_ref())
    };
    if mode.starts_with("workspace-") || mode.starts_with("draft-workspace-") {
        use crate::command_ui::{CommandView, navigation};

        let saving = mode.ends_with("-save");
        let draft = mode.starts_with("draft-");
        if !saving {
            rt.set_viewport((390.0, 800.0), 1.0);
        }
        let mut saved_terminal = None;
        let mut deferred = false;
        rt.update(|s, tx| {
            saved_terminal = CommandView::restore_connection_state(s, "git-workspace".into(), false);
            navigation::prepare_workspace_restore(s, !saving);
            if let Some(target) = &saved_terminal {
                s.open_terminal(target, tx);
            }
            if mode == "workspace-reopen" {
                let connection = std::mem::replace(
                    &mut s.snapshot.connection,
                    collie::worker::Connection::Connecting,
                );
                deferred = !navigation::sync_workspace(s, tx) && !s.review.open;
                s.snapshot.connection = connection;
            }
        });
        if saving {
            select(rt, &source)?;
            wait_key(rt, "git-change/unstaged.txt")?;
            tap(rt, "git-change/unstaged.txt")?;
            wait(rt, |s| s.review.file().is_some())?;
            tap_patch_option(rt, "diff-find")?;
            rt.paste("modified");
            rt.key(Key::Enter.into());
            wait(rt, |s| highlighted(s, 50))?;
            rt.set_viewport((390.0, 800.0), 1.0);
            step(rt);
            rt.update(|s, tx| {
                s.save_review_bookmark();
                navigation::sync_workspace(s, tx);
            });
        } else {
            ensure!(saved_terminal.as_ref() == Some(&source));
            if !draft {
                ensure!(deferred, "Workspace restore ran before the Rex catalog was usable");
            }
            wait(rt, |s| {
                s.review.open
                    && s.compact_review_pane == super::CompactPane::Detail
                    && s.review.is_local_diff()
                    && matches!(&s.review.selection, Some(super::Selection::Local { target, .. }) if target == &source)
                    && highlighted(s, if draft { 50 } else { 51 })
            })
            .context("A fresh compact workspace should reopen the exact working-copy patch and highlighted line")?;
            if !draft {
                screenshot(rt, &dir.join("restored-phone-working-copy-patch.png"))?;
                println!("PASS a fresh phone workspace restores its exact working-copy patch and moved line");
                ensure!(
                    rt.find("local-diff-staged").is_none()
                        && rt.find("local-diff-unstaged").is_none()
                        && rt.find("review-detail-patch-actions-row").is_none(),
                    "The compact working-copy patch repeats its scope controls in the header"
                );
                let (options, _) = rt.presented("diff-options").context("Compact Patch options")?;
                ensure!(options[3] >= 44.0, "Patch options needs a full touch target");
                rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
                step(rt);
                rt.key(Key::Text("o".into()).into());
                step(rt);
                tap(rt, "patch-options-compare")?;
                crate::proof::visible_controls(rt, &["local-diff-staged", "local-diff-unstaged"])?;
                let (unstaged, _) = rt.presented("local-diff-unstaged").context("Compare scope")?;
                ensure!(unstaged[3] >= 44.0, "Compare scopes need full touch targets");
                screenshot(rt, &dir.join("phone-working-copy-compare.png"))?;
                rt.set_touch_controls(true);
                rt.set_viewport((1060.0, 760.0), 1.0);
                screenshot(rt, &dir.join("unfolded-working-copy-compare.png"))?;
                let elements = rt.elements();
                let menu = elements.iter()
                    .find(|node| node.key.as_deref() == Some("diff-option-controls"))
                    .context("Compare menu after widening")?;
                ensure!(elements.iter().any(|item| {
                    item.key.as_deref() == Some("local-diff-unstaged") && item.path.starts_with(&menu.path)
                }), "Widening the window dropped the open Compare actions");
                let (options, _) = rt.presented("diff-options").context("Unfolded patch options")?;
                ensure!(
                    options[3] >= 44.0,
                    "Patch options needs a full touch target after unfolding: {options:?}"
                );
                ensure!(elements.iter().any(|item| {
                    item.key.as_deref() == Some("local-diff-unstaged")
                        && item.path.starts_with(&menu.path) && item.rect[3] >= 44.0
                }), "Unfolding shrank the open Compare menu's touch targets");
                ensure!(
                    rt.find("review-detail-patch-actions-row").is_none(),
                    "The unfolded touch layout repeats the comparison controls outside the menu"
                );
                rt.set_touch_controls(false);
                step(rt);
                let (options, _) = rt.presented("diff-options").context("Desktop patch options")?;
                ensure!(
                    options[3] < 44.0 && rt.find("review-detail-patch-actions-row").is_some(),
                    "Desktop should keep its inline actions and compact Patch options"
                );
                rt.set_viewport((390.0, 800.0), 1.0);
                step(rt);
                rt.update(|_, tx| tx.focus(super::diff::SCROLL, false));
                step(rt);
                ensure!(crate::proof::focused(rt, super::diff::SCROLL), "Expected focus outside the open menu");
                crate::proof::android_back(rt);
                ensure!(
                    rt.state.compact_review_pane == super::CompactPane::Detail
                        && rt.find("patch-options-compare").is_some()
                        && rt.find("patch-options-back").is_none(),
                    "Android Back left the patch instead of closing the open Compare submenu"
                );
                rt.update(|_, tx| tx.blur());
                step(rt);
                crate::proof::android_back(rt);
                ensure!(rt.find("diff-option-controls").is_none() && highlighted(&rt.state, 51));
                tap_patch_option(rt, "local-diff-unstaged")?;
                wait(rt, |s| {
                    !s.review.pending && matches!(
                        &s.review.selection,
                        Some(super::Selection::Local { scope: collie::worktree::DiffScope::Unstaged, .. })
                    )
                })?;
                println!("PASS compact Git comparison keeps scope changes reachable through Patch options");
                tap_patch_option(rt, "diff-file-picker")?;
                rt.ime(rune::Ime::Commit("unstaged".into()));
                step(rt);
                rt.set_touch_controls(true);
                rt.set_viewport((1060.0, 760.0), 1.0);
                screenshot(rt, &dir.join("unfolded-working-copy-file-picker.png"))?;
                let actions = ["diff-file-query", "diff-file-picker-close"];
                crate::proof::visible_controls(rt, &actions)?;
                for key in actions {
                    let (bounds, _) = rt.presented(key).context("Unfolded file picker control")?;
                    ensure!(bounds[3] >= 44.0, "{key} needs a full touch target: {bounds:?}");
                }
                let elements = rt.elements();
                let result = elements.iter().find(|item| {
                    item.key.as_deref().is_some_and(|key| key.starts_with("diff-file-pick/"))
                        && item.visible[3] > 0.0
                }).context("Unfolded file picker search result")?;
                ensure!(result.rect[3] >= 44.0 && result.visible[3] >= result.rect[3] - 1.0);
                ensure!(crate::proof::focused(rt, "diff-file-query"));
                crate::proof::android_back(rt);
                ensure!(rt.find("diff-file-picker-dialog").is_none() && rt.state.review.is_local_diff());
                rt.set_viewport((320.0, 680.0), 1.0);
                step(rt);
                tap_patch_option(rt, "diff-find")?;
                rt.ime(rune::Ime::Commit("modified".into()));
                rt.key(Key::Enter.into());
                wait(rt, |s| highlighted(s, 51))?;
                screenshot(rt, &dir.join("phone-working-copy-find.png"))?;
                let search_controls = [
                    super::diff::FIND,
                    "diff-find-scope",
                    "diff-find-previous",
                    "diff-find-next",
                ];
                crate::proof::visible_controls(rt, &search_controls)?;
                let targets = search_controls.map(|key| rt.presented(key).map(|(bounds, _)| bounds));
                rt.update(|_, tx| tx.focus(super::diff::SCROLL, false));
                step(rt);
                ensure!(crate::proof::focused(rt, super::diff::SCROLL));
                crate::proof::android_back(rt);
                ensure!(
                    rt.find(super::diff::FIND).is_none()
                        && rt.state.compact_review_pane == super::CompactPane::Detail
                        && highlighted(&rt.state, 51),
                    "Android Back should close the patch search and keep the highlighted line when focus moved to the diff"
                );
                for (key, bounds) in search_controls.into_iter().zip(targets) {
                    let bounds = bounds.with_context(|| format!("Missing patch search control {key}"))?;
                    ensure!(
                        bounds[2] >= 44.0 && bounds[3] >= 44.0,
                        "{key} needs a full touch target: {bounds:?}"
                    );
                }
                tap_patch_option(rt, "diff-find")?;
                rt.update(|_, tx| tx.blur());
                step(rt);
                crate::proof::android_back(rt);
                ensure!(rt.find(super::diff::FIND).is_none() && highlighted(&rt.state, 51));
            }
        }
        if draft {
            const TEXT: &str = "Unfinished question about this working-copy line";
            const SAVED: &str = "Explicitly saved question about this line";
            let open_editor = |rt: &mut Runtime<State>| -> Result<()> {
                rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
                step(rt);
                rt.key(Key::Text("a".into()).into());
                step(rt);
                ensure!(rt.find("review-draft-input").is_some(), "The patch question should open");
                Ok(())
            };
            let text_present = |rt: &Runtime<State>, expected: &str| {
                rt.elements().iter().any(|element| element.text.as_deref() == Some(expected))
            };
            open_editor(rt)?;
            if saving {
                rt.ime(rune::Ime::Commit(TEXT.into()));
                step(rt);
                ensure!(text_present(rt, TEXT), "The typed question did not reach its editor");
                ensure!(super::drafts::count(&rt.state) == 0, "Typing saved the question");
                rt.update(|s, _| s.command.close_settings());
            } else if mode == "draft-workspace-reopen" {
                ensure!(text_present(rt, TEXT), "Reopening the same patch question lost its unfinished text");
                ensure!(super::drafts::count(&rt.state) == 0, "Recovery promoted the text to a saved draft");
                screenshot(rt, &dir.join("restored-phone-uncaptured-question.png"))?;
                crate::proof::android_back(rt);
                ensure!(
                    rt.find("review-draft-input").is_none() && highlighted(&rt.state, 50),
                    "Android Back should return to the same highlighted patch line"
                );
                open_editor(rt)?;
                ensure!(text_present(rt, TEXT), "Android Back discarded the unfinished question");
                println!("PASS Android Back returns to the highlighted line and keeps unfinished text");
                tap(rt, "review-draft-cancel")?;
                rt.update(|s, _| s.command.close_settings());
            } else if mode == "draft-workspace-discarded" {
                ensure!(!text_present(rt, TEXT), "Cancel resurrected the discarded question");
                rt.paste(SAVED);
                step(rt);
                tap(rt, "review-draft-save")?;
                ensure!(super::drafts::count(&rt.state) == 1, "Explicit Save should create one note");
                rt.update(|s, _| s.command.close_settings());
            } else {
                ensure!(text_present(rt, SAVED) && super::drafts::count(&rt.state) == 1);
                ensure!(!text_present(rt, TEXT));
                println!("PASS unfinished questions recover at the same line, Cancel discards edits, and Save creates one note");
            }
        }
        return Ok(());
    }
    if mode == "head-save" {
        select(rt, &source)?;
        wait_key(rt, "git-compare")?;
        tap(rt, "git-compare")?;
        wait_key(rt, "git-base/refs/remotes/origin/main")?;
        tap(rt, "git-base/refs/remotes/origin/main")?;
        wait(rt, pinned_head)?;
        tap(rt, "review-back-to-git")?;
        return Ok(());
    }
    if mode == "save" {
        select(rt, &source)?;
        wait_key(rt, "git-change/unstaged.txt")?;
        tap(rt, "git-change/unstaged.txt")?;
        wait(rt, |s| s.review.file().is_some())?;
        tap_patch_option(rt, "diff-find")?;
        rt.paste("modified");
        rt.key(Key::Enter.into());
        wait(rt, |s| highlighted(s, 50))?;
        tap_patch_option(rt, "local-diff-context")?;
        wait(rt, |s| {
            !s.review.pending && s.review.local_context == super::PatchContext::More
        })?;
        tap(rt, "review-back")?;
    } else {
        select(rt, &other)?;
        wait_key(rt, "git-clean")?;
        ensure!(
            rt.find("git-resume-patch").is_none(),
            "The saved Git patch appeared for a different terminal and checkout"
        );
        select(rt, &source)?;
        wait_key(rt, "git-change/unstaged.txt")?;
        if mode == "head-resume" {
            let original = head.as_deref().context("Saved HEAD")?;
            let abbreviated = original.get(..8).context("Saved abbreviated HEAD")?;
            ensure!(
                rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("git-resume-patch")
                        && node.help.as_deref().is_some_and(|help| {
                            help.starts_with("HEAD from origin/main · ")
                                && help.contains(abbreviated)
                                && help.ends_with(" · committed-only.txt")
                        })
                }),
                "Resume patch should identify the old comparison and file"
            );
            ensure!(!rt.state.review.open && rt.state.review.local_range.is_none());
            tap(rt, "git-resume-patch")?;
            wait(rt, pinned_head)
                .context("Resume the same HEAD comparison after restarting Collie")?;
            ensure!(rt.state.snapshot.selected.as_ref() == Some(&source));
            screenshot(rt, &dir.join("git-head-patch-resumed-after-restart.png"))?;
            reload_fixture_patch(rt, "local-diff-refresh")?;
            ensure!(
                rt.state
                    .review
                    .file()
                    .is_some_and(|file| file.path == "base-only.txt")
                    && rt
                        .state
                        .review
                        .local_range
                        .as_ref()
                        .is_some_and(|range| range.head != original),
                "Refresh should pick up the new HEAD after reopening the saved comparison"
            );
            println!(
                "PASS a cold Collie process shows the saved commit range and resumes it after HEAD moves"
            );
            return Ok(());
        }
        tap(rt, "git-resume-patch")?;
        if mode == "stale" {
            wait(rt, |s| {
                !s.review.pending
                    && s.review
                        .file()
                        .is_some_and(|file| file.path == "unstaged.txt")
                    && s.review.highlight.is_none()
                    && s.review.message.as_deref()
                        == Some("Couldn't match the saved line in this patch.")
            })
            .context("A changed line at the saved coordinate should stay unhighlighted")?;
            println!("PASS a reopened Git patch leaves a changed line unhighlighted");
            return Ok(());
        }
        wait(rt, |s| {
            !s.review.pending
                && s.review.local_context == super::PatchContext::More
                && s.snapshot.selected.as_ref() == Some(&source)
                && highlighted(s, 51)
        })
        .context("Resume patch lost the exact checkout, context or moved line")?;
        screenshot(rt, &dir.join("git-patch-resumed.png"))?;
        tap(rt, "review-back")?;
        println!(
            "PASS a fresh Collie process resumes the exact Git patch and follows the moved line"
        );
    }
    Ok(())
}

fn wait_for_git_control(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let timeout = Instant::now() + Duration::from_secs(7);
    while Instant::now() < timeout {
        step(rt);
        if rt.find(key).is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("Git inspector did not show {key}")
}

pub(crate) fn worktree_editor_focus(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &str,
) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        target: collie::backend::Target,
        checkout: String,
        gate: std::path::PathBuf,
    }
    let fixture: Fixture = serde_json::from_str(fixture)?;
    let target = &fixture.target;
    wait(rt, |s| s.active_terminal_agent(target).is_some())
        .context("The working-copy agent should be registered")?;
    rt.update(|s, tx| s.show_task(target, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == target)
    })?;
    let file = "odd\nname.txt";
    rt.update(|s, tx| {
        s.open_local_diff(
            target.clone(),
            fixture.checkout.clone(),
            collie::worktree::DiffScope::Untracked(file.into()),
            Some(file.into()),
            tx,
        );
    });
    wait(rt, |s| {
        s.review.file().is_some_and(|patch| patch.path == file)
            && s.review_agent_route()
                .is_some_and(|route| &route.target == target)
            && s.snapshot
                .review
                .agent
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|frame| &frame.target == target)
    })?;
    let route = rt
        .state
        .review_agent_route()
        .context("Working-copy companion")?
        .clone();
    let input = super::agent::input_key(&route);
    rt.update(|_, tx| tx.focus("diff-scroll", true));
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    std::fs::write(fixture.gate.join("editor-hold"), b"")?;
    rt.key(Key::Text("e".into()).into());
    step(rt);
    let held = fixture.gate.join("editor-held");
    wait(rt, |_| held.is_file()).context("Hold HQ's reply after starting the real Rex editor")?;
    let editor: collie::backend::Target = serde_json::from_slice(&std::fs::read(held)?)?;
    let finder = std::env::var_os("COLLIE_TEST_GIT_EDITOR_FINDER").is_some();
    let expected_focus = if finder {
        tap(rt, "show-finder")?;
        rt.paste("Main");
        step(rt);
        "finder-input"
    } else {
        tap(rt, &input)?;
        rt.paste("WORKTREE_INPUT_WHILE_EDITOR_OPENS");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(
                &s.snapshot.review.agent,
                "WORKTREE_INPUT_WHILE_EDITOR_OPENS",
            )
        })?;
        input.as_str()
    };
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(expected_focus)),
        "The user's {expected_focus} control should have focus before the reply."
    );
    std::fs::write(fixture.gate.join("editor-release"), b"")?;
    wait(rt, |s| !s.review.pending)?;
    ensure!(
        rt.state.review.open
            && rt.state.review_agent_route() == Some(&route)
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(expected_focus)),
        "An editor reply must preserve focus in {expected_focus} and keep Review open."
    );
    if finder {
        screenshot(rt, &dir.join("git-editor-ready-with-finder-open.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("finder-input").is_none() && rt.state.review.open,
            "Closing Finder should return to the same Review."
        );
        tap(rt, &input)?;
    }
    rt.paste("WORKTREE_INPUT_AFTER_EDITOR_REPLY");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(
            &s.snapshot.review.agent,
            "WORKTREE_INPUT_AFTER_EDITOR_REPLY",
        ) && crate::ui::terminal_for(s, &editor).is_some()
    })
    .context("The original companion remains usable while Rex catalogs the new editor tab")?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    crate::proof::visible_controls(rt, &["review-open-ready-editor"])?;
    ensure!(
        rt.presented("review-open-ready-editor")
            .is_some_and(|(rect, _)| rect[2] < 160.0)
            && rt
                .state
                .review
                .file()
                .is_some_and(|patch| patch.path == file),
        "The ready editor should fit in the existing Review heading at laptop scale."
    );
    screenshot(rt, &dir.join("git-editor-ready-beside-agent.png"))?;
    let row_top = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .map(|(rect, _)| rect[1])
            .with_context(|| format!("Missing Git toolbar control {key}"))
    };
    ensure!(
        (row_top(rt, "local-diff-unstaged")? - row_top(rt, "diff-options")?).abs() < 2.0,
        "Git scope and patch navigation should share a row when there is room."
    );
    let provider = rt
        .state
        .active_terminal_agent(target)
        .context("Worktree agent")?
        .provider
        .name();
    let title = format!("{provider} worktree");
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.text.as_deref() == Some(&title) && node.visible[2] > 0.0 }),
        "The Review companion repeats a provider name already in the task title."
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    tap(rt, "review-queue-toggle")?;
    screenshot(rt, &dir.join("git-worktree-toolbar-narrow.png"))?;
    crate::proof::visible_controls(
        rt,
        &[
            "local-diff-unstaged",
            "diff-options",
            "review-open-ready-editor",
        ],
    )?;
    crate::proof::return_on(rt, "review-open-ready-editor")?;
    wait(rt, |s| {
        !s.review.open
            && s.snapshot.frame.as_ref().is_some_and(|frame| {
                frame.target == editor && frame.contents().contains("GIT_EDITOR_READY")
            })
    })?;
    screenshot(
        rt,
        &dir.join("git-editor-opened-after-background-launch.png"),
    )?;
    println!("PASS a delayed Git editor leaves companion input intact until opened with Return");
    Ok(())
}

pub fn local_refresh(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap_patch_option(rt, "diff-find")?;
    rt.paste("modified");
    rt.key(Key::Enter.into());
    let highlighted = |s: &State| {
        let file = s.review.file()?;
        let line = file.lines.get(s.review.highlight?)?;
        Some((
            file.path.as_str() == "unstaged.txt",
            line.new,
            line.text == "modified",
        ))
    };
    wait(rt, |s| highlighted(s) == Some((true, Some(50), true)))?;
    let original_rows = rt.state.review.file().unwrap().lines.len();
    let previous = rt.state.review.request;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    step(rt);
    rt.key(Key::Text("g".into()).into());
    step(rt);
    ensure!(
        rt.state.review.request != previous,
        "G did not request a refresh of the focused working-copy patch"
    );
    wait(rt, |s| {
        !s.review.pending && highlighted(s) == Some((true, Some(50), true))
    })?;
    let reload = |rt: &mut Runtime<State>, key| -> Result<()> {
        let previous = rt.state.review.request;
        tap_patch_option(rt, key)?;
        wait(rt, |s| !s.review.pending && s.review.request != previous)?;
        ensure!(
            highlighted(&rt.state) == Some((true, Some(50), true)),
            "Reloading a local patch lost the highlighted Git line"
        );
        Ok(())
    };
    reload(rt, "local-diff-refresh")?;
    reload(rt, "local-diff-context")?;
    let twelve = rt.state.review.file().unwrap().lines.len();
    ensure!(
        twelve > original_rows + 10,
        "More context did not add unchanged rows"
    );
    reload(rt, "local-diff-context")?;
    let forty = rt.state.review.file().unwrap().lines.len();
    ensure!(
        forty > twelve + 40,
        "Wide context did not add more unchanged rows"
    );
    screenshot(rt, &dir.join("review-local-context.png"))?;
    reload(rt, "local-diff-context")?;
    ensure!(
        rt.state.review.file().unwrap().lines.len() == original_rows,
        "Git default context did not return"
    );
    println!(
        "PASS G and Patch options refresh local Review and preserve the viewed line and Git's default context"
    );
    Ok(())
}

fn move_fixture_branch(checkout: &Path, reference: &str, next: &str, previous: &str) -> Result<()> {
    let status = std::process::Command::new("git")
        .current_dir(checkout)
        .env_remove("GIT_DIR")
        .args(["update-ref", reference, next, previous])
        .status()?;
    ensure!(
        status.success(),
        "Could not move the isolated fixture branch"
    );
    Ok(())
}

fn reload_fixture_patch(rt: &mut Runtime<State>, control: &str) -> Result<()> {
    let previous = rt.state.review.request;
    if matches!(control, "local-diff-context" | "local-diff-refresh") {
        tap_patch_option(rt, control)?;
    } else {
        tap(rt, control)?;
    }
    wait(rt, |s| !s.review.pending && s.review.request != previous)
}

pub fn head_comparison_refresh(
    rt: &mut Runtime<State>,
    dir: &Path,
    checkout: &Path,
    initial: &str,
    advanced: &str,
) -> Result<()> {
    let update_ref = |next, previous| {
        move_fixture_branch(checkout, "refs/heads/feature/command", next, previous)
    };
    update_ref(advanced, initial)?;
    let original = |s: &State| {
        s.review
            .file()
            .is_some_and(|file| file.path == "committed-only.txt")
    };
    let outcome = (|| -> Result<()> {
        reload_fixture_patch(rt, "local-diff-context")?;
        ensure!(
            original(&rt.state),
            "Changing context drifted to the new HEAD while reading the branch diff"
        );
        screenshot(rt, &dir.join("review-pinned-head-comparison.png"))?;
        tap(rt, "review-back-to-git")?;
        wait(rt, |s| !s.review.open && s.command.inspector())?;
        reload_fixture_patch(rt, "git-resume-patch")?;
        ensure!(
            original(&rt.state),
            "Resume patch adopted the new HEAD before Refresh"
        );
        reload_fixture_patch(rt, "local-diff-refresh")?;
        ensure!(
            rt.state
                .review
                .file()
                .is_some_and(|file| file.path == "base-only.txt"),
            "Refresh should pick up the actual new HEAD"
        );
        reload_fixture_patch(rt, "local-diff-context")?;
        reload_fixture_patch(rt, "local-diff-context")?;
        Ok(())
    })();
    update_ref(initial, advanced)?;
    outcome?;
    println!(
        "PASS a HEAD comparison keeps its original commits until Refresh, even while the checked-out branch advances"
    );
    Ok(())
}

pub fn branch_pair_refresh(
    rt: &mut Runtime<State>,
    dir: &Path,
    checkout: &Path,
    initial: &str,
    advanced: &str,
) -> Result<()> {
    let update_ref =
        |next, previous| move_fixture_branch(checkout, "refs/remotes/origin/main", next, previous);
    let load = reload_fixture_patch;
    let current_file = |s: &State| s.review.file().map(|f| f.path.clone()).unwrap_or_default();
    update_ref(advanced, initial)?;
    let outcome = (|| -> Result<()> {
        load(rt, "local-diff-context")?;
        ensure!(
            current_file(&rt.state) == "base-only.txt"
                && rt
                    .state
                    .review
                    .local_range
                    .as_ref()
                    .is_some_and(|range| range.head == initial),
            "Changing context drifted to another commit"
        );
        crate::proof::laptop_scale(rt, true);
        crate::proof::visible_controls(rt, &["diff-options", "review-back-to-git"])?;
        screenshot(rt, &dir.join("review-branch-pair-pinned-context-125.png"))?;
        crate::proof::return_on(rt, "review-back-to-git")?;
        wait(rt, |s| !s.review.open && s.command.inspector())
            .context("Return on Back to Git should reopen the inspector on a compact window")?;
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        let deadline = Instant::now() + Duration::from_secs(4);
        while rt.find("git-resume-patch").is_none() && Instant::now() < deadline {
            rt.update(|_, tx| tx.scroll_into_view_in("inspector-git-scroll", "git-resume-patch"));
            step(rt);
            std::thread::sleep(Duration::from_millis(20));
        }
        screenshot(rt, &dir.join("command-return-from-branch-pair.png"))?;
        load(rt, "git-resume-patch")?;
        ensure!(
            current_file(&rt.state) == "base-only.txt",
            "Resuming the comparison drifted to another commit"
        );
        load(rt, "local-diff-refresh")?;
        ensure!(
            current_file(&rt.state) == "committed-only.txt"
                && rt
                    .state
                    .review
                    .local_range
                    .as_ref()
                    .is_some_and(|range| range.head == advanced),
            "Refresh did not pick up the new topic tip"
        );
        screenshot(rt, &dir.join("review-branch-pair-refreshed.png"))?;
        load(rt, "local-diff-context")?;
        load(rt, "local-diff-context")?;
        Ok(())
    })();
    update_ref(initial, advanced)?;
    outcome?;
    println!(
        "PASS context changes and Resume patch keep the loaded branch commits until explicit Refresh"
    );
    Ok(())
}

pub fn large_queue(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| {
        !s.review.feed.refreshing && s.review.feed.pulls.len() == 1200
    })
    .context("Reading the large provider fixture")?;
    select_scope(rt, "review-filter/team")?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|row| {
            row.role == "button"
                && row
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("review-pr/scale/"))
        })
        .count();
    ensure!(
        (1..180).contains(&mounted),
        "Mounted {mounted} out of 1,200 PR cards"
    );
    tap_review_search(rt)?;
    if std::env::var_os("COLLIE_TEST_REVIEW_QUEUE_TIMINGS").is_some() {
        for (label, query, edit) in [
            ("no matches", "missing from every review", "x"),
            ("matching all rows", "per", "f"),
        ] {
            rt.paste(query);
            step(rt);
            ensure!(rt.state.review.query.text == query);
            let mut times = Vec::with_capacity(40);
            for _ in 0..20 {
                for change in [Key::Text(edit.into()), Key::Backspace] {
                    let start = Instant::now();
                    rt.key(change.into());
                    rt.frame(0.0);
                    times.push(start.elapsed().as_micros());
                }
            }
            ensure!(rt.state.review.query.text == query);
            times.sort_unstable();
            println!(
                "1,200-PR queue query edits ({label}): median {} us, p95 {} us",
                times[20], times[37]
            );
            rt.key(Key::Escape.into());
            step(rt);
            tap_review_search(rt)?;
        }
    }
    rt.key(Key::Down.into());
    step(rt);
    let first = rt
        .state
        .review
        .selection_key()
        .context("No first result from the keyboard")?
        .to_owned();
    let theme_proof = std::env::var("COLLIE_TEST_INTERFACE_THEME").ok();
    if theme_proof.as_deref() == Some("reopen") {
        prove_theme_row(rt, &first, crate::theme::Theme::Paper)?;
        println!("PASS Paper persisted to a fresh Collie process");
        return Ok(());
    }
    if theme_proof.as_deref() == Some("live") {
        use crate::theme::Theme;
        prove_theme_row(rt, &first, Theme::Moon)?;
        wait(rt, |s| {
            s.review.overview.as_ref().is_some_and(|result| {
                result
                    .as_ref()
                    .is_ok_and(|pr| pr.description.contains("Keep query results unchanged"))
            })
        })?;
        screenshot(rt, &dir.join("theme-moon.png"))?;
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste("interface theme");
        step(rt);
        crate::proof::visible_controls(
            rt,
            &[
                "palette-swatches/theme-moon",
                "palette-swatches/theme-graphite",
                "palette-swatches/theme-warm",
                "palette-swatches/theme-paper",
            ],
        )?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("palette-command/theme-moon")
                    && node
                        .label
                        .as_deref()
                        .is_some_and(|label| label.ends_with(", current theme"))
            }),
            "The selected profile theme should be identified in the palette"
        );
        screenshot(rt, &dir.join("theme-command-palette.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        prove_theme_row(rt, &first, Theme::Moon)?;
        for theme in [
            Theme::Warm,
            Theme::Graphite,
            Theme::Rex,
            Theme::Moshi,
            Theme::Kanagawa,
            Theme::Midnight,
            Theme::Ember,
            Theme::Porcelain,
            Theme::Paper,
        ] {
            change_theme(rt, theme.key(), theme)?;
            prove_theme_row(rt, &first, theme)?;
            screenshot(rt, &dir.join(format!("theme-{}.png", theme.key())))?;
        }
        prove_paper_layout(rt, &first, dir)?;
    }
    rt.key(Key::End.into());
    step(rt);
    let last = rt
        .state
        .review
        .selection_key()
        .context("No last result from the keyboard")?
        .to_owned();
    ensure!(first != last, "End did not leave the first PR");
    let target = format!("review-pr/{last}");
    let until = Instant::now() + Duration::from_secs(2);
    while !rt
        .elements()
        .iter()
        .any(|item| item.key.as_deref() == Some(&target) && item.focused)
    {
        ensure!(
            Instant::now() < until,
            "End selected {last} without revealing and focusing its unmounted row"
        );
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    if theme_proof.as_deref() == Some("live") {
        use crate::theme::Theme;
        prove_theme_row(rt, &last, Theme::Paper)?;
        change_theme(rt, "moon", Theme::Moon)?;
        prove_theme_row(rt, &last, Theme::Moon)?;
        change_theme(rt, "paper", Theme::Paper)?;
        prove_theme_row(rt, &last, Theme::Paper)?;
        println!("PASS themes preserve the exact Review row, terminal, and recolor deferred rows");
    }
    select_scope(rt, "review-filter/mine")?;
    ensure!(
        rt.state.review.selection_key() == Some(last.as_str()),
        "Filtering the queue replaced the open PR"
    );
    select_scope(rt, "review-filter/all")?;
    let until = Instant::now() + Duration::from_secs(2);
    while !rt.elements().iter().any(|item| {
        item.key.as_deref() == Some(&target)
            && item.visible[3] > 0.0
            && item.visible[3] >= item.rect[3] - 1.0
    }) {
        ensure!(
            Instant::now() < until,
            "Returning to All should reveal the selected PR in the virtual queue"
        );
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        rt.state.review.selection_key() == Some(last.as_str()),
        "The selected PR changed while revealing its queue row"
    );
    crate::proof::return_on(rt, "review-queue-toggle")?;
    ensure!(
        rt.find("review-list").is_none(),
        "Return on the queue toggle left the queue open"
    );
    crate::proof::return_on(rt, "review-queue-toggle")?;
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| { item.key.as_deref() == Some(&target) && item.visible[3] > 0.0 }),
        "Reopening the queue should keep the current review row in view"
    );
    screenshot(rt, &dir.join("review-queue-filter-return.png"))?;
    select_scope(rt, "review-filter/team")?;
    tap_review_search(rt)?;
    rt.paste("perf unique 24");
    step(rt);
    ensure!(
        rt.find("review-pr/scale/repo24#50").is_some()
            && rt.find("review-pr/scale/repo01#50").is_none(),
        "The last repository's review was not found through actual search"
    );
    screenshot(rt, &dir.join("12-review-large-queue.png"))?;
    println!("PASS 1,200-PR queue search completed with {mounted} cards mounted before filtering");
    Ok(())
}

fn change_theme(rt: &mut Runtime<State>, id: &str, theme: crate::theme::Theme) -> Result<()> {
    let terminal = rt.state.snapshot.selected.clone();
    let epoch = rt.state.snapshot.connection_epoch;
    let focus = rt.presented_focus_key().map(str::to_owned);
    rt.key(crate::proof::palette_chord());
    step(rt);
    ensure!(
        crate::proof::focused(rt, "palette-query"),
        "The palette did not take focus from {focus:?}: {:?}",
        rt.elements()
            .into_iter()
            .filter(|element| element.focused)
            .map(|element| element.key)
            .collect::<Vec<_>>()
    );
    rt.paste(format!("interface theme {id}"));
    step(rt);
    ensure!(
        rt.find(&format!("palette-command/theme-{id}")).is_some(),
        "Theme {id} absent from palette: {:?}",
        rt.elements()
            .into_iter()
            .filter(|element| element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("palette")))
            .map(|element| (element.key, element.text))
            .collect::<Vec<_>>()
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| s.command.interface_theme() == theme)?;
    ensure!(
        rt.presented_focus_key() == focus.as_deref()
            && rt.state.snapshot.selected == terminal
            && rt.state.snapshot.connection_epoch == epoch,
        "Changing appearance should preserve the origin and its live terminal"
    );
    Ok(())
}

fn prove_theme_row(rt: &Runtime<State>, pr: &str, theme: crate::theme::Theme) -> Result<()> {
    let role = crate::theme::TEXT;
    let expected = crate::ui::color(role.in_theme(theme));
    let title = format!("review-title/review-pr/{pr}");
    ensure!(rt.state.command.interface_theme() == theme);
    ensure!(rt.state.review.selection_key() == Some(pr));
    ensure!(crate::proof::focused(rt, &format!("review-pr/{pr}")));
    ensure!(
        rt.elements().iter().any(|element| {
            element.key.as_deref() == Some(&title) && element.text_color == Some(expected)
        }),
        "The visible Review row {pr} must be painted in {}",
        theme.name()
    );
    Ok(())
}

fn prove_paper_layout(rt: &mut Runtime<State>, pr: &str, dir: &Path) -> Result<()> {
    let viewport = rt.window_viewport();
    rt.set_viewport((1040.0, 640.0), 1.0);
    crate::proof::laptop_scale(rt, true);
    step(rt);
    ensure!(rt.find("review-description").is_some());
    screenshot(rt, &dir.join("theme-paper-overview-125.png"))?;
    crate::proof::return_on(rt, "connection-details")?;
    crate::proof::return_on(rt, "server-settings/")?;
    crate::proof::return_on(rt, "server-diagnostics")?;
    crate::proof::visible_controls(
        rt,
        &[
            "connection-copy",
            "connection-reconnect",
            "connection-close",
        ],
    )?;
    ensure!(crate::proof::focused(rt, "server-back"));
    screenshot(rt, &dir.join("theme-paper-dialog-125.png"))?;
    for _ in 0..3 {
        rt.key(Key::Escape.into());
        step(rt);
    }
    ensure!(crate::proof::focused(rt, "connection-details"));
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    rt.update(|_, tx| tx.focus_when_shown(format!("review-pr/{pr}"), true));
    step(rt);
    prove_theme_row(rt, pr, crate::theme::Theme::Paper)
}

fn prove_queue_width(rt: &mut Runtime<State>) -> Result<()> {
    use super::sizing::{DEFAULT_QUEUE_WIDTH, width};
    use crate::proof::drag_terminal;

    let (x, y) = rt
        .find("resize-review-queue")
        .context("Review queue divider")?;
    drag_terminal(rt, (x, y), (x + 84.0, y));
    wait(rt, |s| {
        s.command.review_queue_width() == 404 && width(s) == 404.0
    })?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        width(s) < 404.0 && s.command.review_queue_width() == 404
    })?;
    ensure!(
        rt.elements().iter().any(|entry| {
            entry.key.as_deref() == Some("review-detail") && entry.rect[2] >= 772.0
        }),
        "Resizing the window squeezed the Review workspace below its reading width",
    );
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    wait(rt, |s| width(s) <= 158.0)?;
    rt.update(|_, tx| tx.focus("resize-review-queue", true));
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        rt.state.command.review_queue_width() == 404,
        "A blocked resize at the compact limit should preserve the full-size preference"
    );
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| width(s) == 404.0)?;
    rt.update(|_, tx| tx.focus("resize-review-queue", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| {
        s.command.review_queue_width() == DEFAULT_QUEUE_WIDTH
    })?;
    rt.key(Key::Right.into());
    wait(rt, |s| {
        s.command.review_queue_width() == DEFAULT_QUEUE_WIDTH + 12
    })?;
    println!("PASS Review rail drag, narrow-window clamp, keyboard sizing, and reset");
    Ok(())
}

fn prove_companion_height(rt: &mut Runtime<State>) -> Result<()> {
    use super::sizing::{DEFAULT_COMPANION_HEIGHT, companion_height};
    use crate::proof::drag_terminal;

    let expanded = DEFAULT_COMPANION_HEIGHT + 96;
    let (x, y) = rt
        .find("resize-review-companion")
        .context("Review agent divider")?;
    drag_terminal(rt, (x, y), (x, y - 96.0));
    wait(rt, |s| {
        s.command.review_companion_height() == expanded
            && companion_height(s) == f32::from(expanded)
    })
    .with_context(|| {
        format!(
            "Dragging the agent divider should set {expanded}; saved {}, visible {}",
            rt.state.command.review_companion_height(),
            companion_height(&rt.state)
        )
    })?;
    rt.set_viewport((1040.0, 560.0), 1.0);
    wait(rt, |s| {
        s.command.review_companion_height() == expanded && companion_height(s) < f32::from(expanded)
    })
    .with_context(|| {
        format!(
            "A smaller window should clamp the agent to below {expanded}; saved {}, visible {}",
            rt.state.command.review_companion_height(),
            companion_height(&rt.state)
        )
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some("diff-scroll") && entry.rect[3] > 145.0),
        "Resizing the agent pane squeezed the actual diff out of the window",
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| companion_height(s) == f32::from(expanded))
        .context("Returning to the original window size should restore the agent height")?;
    rt.update(|_, tx| tx.focus("resize-review-companion", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| {
        companion_height(s) == f32::from(DEFAULT_COMPANION_HEIGHT)
    })
    .context("Home should reset the agent height")?;
    rt.key(Key::Up.into());
    wait(rt, |s| {
        companion_height(s) == f32::from(DEFAULT_COMPANION_HEIGHT + 12)
    })
    .context("Up should grow the focused agent height divider")?;
    println!(
        "PASS Review agent height supports drag, keyboard adjustment, and a narrow-window clamp"
    );
    Ok(())
}

/// The linked agent's Rex grid is the one its Review panel fits.
fn agent_fills_panel(s: &State) -> bool {
    s.review.agent_size.is_some_and(|(columns, rows)| {
        s.snapshot.review.agent.as_ref().is_some_and(|frame| {
            frame
                .as_ref()
                .is_ok_and(|frame| frame.columns == columns && frame.height() == rows)
        })
    })
}

fn prove_tuicr_width(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use super::sizing::{DEFAULT_TUICR_WIDTH, tuicr_width};
    use crate::proof::drag_terminal;

    let target = rt
        .state
        .review_tuicr_target()
        .context("Visible tuicr terminal")?;
    let agent = rt
        .state
        .review_agent_route()
        .context("Linked agent")?
        .clone();
    wait(rt, agent_fills_panel)
        .context("The linked agent terminal should take its Review panel's grid")?;
    let agent_columns = rt.state.review.agent_size.map_or(0, |size| size.0);
    tap(rt, "review-tuicr-input")?;
    wait(rt, |s| s.snapshot.review.tuicr_owns_size)
        .context("tuicr should request the free grid")?;
    let initial_columns = rt.state.review.tuicr_size.0;
    let (x, y) = rt.find("resize-review-tuicr").context("tuicr divider")?;
    let wider = DEFAULT_TUICR_WIDTH + 150;
    drag_terminal(rt, (x, y), (x + 150.0, y));
    wait(rt, |s| {
        s.command.review_tuicr_width() == wider && tuicr_width(s) == f32::from(wider)
    })?;
    wait(rt, |s| {
        s.review.tuicr_size.0 > initial_columns
            && s.snapshot.review.tuicr.as_ref().is_some_and(|frame| {
                frame
                    .as_ref()
                    .is_ok_and(|frame| frame.columns == s.review.tuicr_size.0)
            })
    })
    .context("The resized Review pane did not update its own live Rex grid")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some("review-tuicr-preview")
                && entry.rect[2] == f32::from(wider)),
        "The rendered tuicr pane did not resize to the divider",
    );
    screenshot(rt, &dir.join("review-tuicr-wider.png"))?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        s.command.review_tuicr_width() == wider && tuicr_width(s) < f32::from(wider)
    })?;
    wait(rt, |s| {
        agent_fills_panel(s)
            && s.review
                .agent_size
                .is_some_and(|size| size.0 < agent_columns)
    })
    .context("The linked agent terminal should follow its narrower panel")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some("review-agent") && entry.rect[2] >= 279.0),
        "The linked agent became unreadably narrow",
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| tuicr_width(s) == f32::from(wider))?;
    rt.update(|_, tx| tx.focus("resize-review-tuicr", true));
    step(rt);
    rt.key(Key::Home.into());
    wait(rt, |s| tuicr_width(s) == f32::from(DEFAULT_TUICR_WIDTH))?;
    rt.key(Key::Right.into());
    wait(rt, |s| {
        tuicr_width(s) == f32::from(DEFAULT_TUICR_WIDTH + 12)
    })?;
    ensure!(
        rt.state.review_agent_route() == Some(&agent)
            && rt.state.review_tuicr_target() == Some(target),
        "Adjusting the split replaced a live Rex terminal",
    );
    println!("PASS Review sizes tuicr and its linked agent without replacing either terminal");
    Ok(())
}

fn prove_prompt_pr_links(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct ReviewTask {
        #[serde(flatten)]
        target: collie::backend::Target,
        pr: String,
    }

    let tasks: Vec<ReviewTask> = serde_json::from_str(&std::env::var("COLLIE_PROMPT_PR_AGENTS")?)?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    if std::env::var_os("COLLIE_TEST_LEADER_REVIEW_PR").is_some() {
        tap(rt, "show-shortcuts")?;
        crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        tap(rt, "close-shortcuts")?;
        for task in tasks {
            let palette = std::env::var_os("COLLIE_TEST_PALETTE_REVIEW_PR").is_some();
            for use_palette in [false, true].into_iter().filter(|using| !using || palette) {
                tap(rt, "show-review")?;
                let distractor = "sample/alpha#2";
                ensure!(task.pr != distractor);
                tap_review_search(rt)?;
                rt.paste(distractor);
                rt.key(Key::Enter.into());
                wait(rt, |s| s.review.selection_key() == Some(distractor))?;
                rt.key(app_chord('b'));
                step(rt);
                rt.update(|s, tx| s.show_task(&task.target, tx));
                wait(rt, |s| {
                    !s.review.open
                        && s.snapshot
                            .frame
                            .as_ref()
                            .is_some_and(|frame| frame.target == task.target)
                })?;
                tap(rt, "terminal")?;
                let action = if use_palette {
                    rt.key(crate::proof::palette_chord());
                    step(rt);
                    rt.paste("open review");
                    step(rt);
                    ensure!(rt.find("palette-command/review").is_some());
                    rt.key(Key::Enter.into());
                    "the Command palette"
                } else {
                    rt.key(terminal_prefix_chord());
                    rt.key(Key::Text("r".into()).into());
                    "Ctrl-A R"
                };
                wait(rt, |s| {
                    s.review.open
                        && s.review.selection_key() == Some(&task.pr)
                        && s.review_agent_route()
                            .is_some_and(|route| route.target == task.target)
                        && s.snapshot.selected.as_ref() == Some(&task.target)
                })
                .with_context(|| {
                    format!(
                        "{action} did not open the exact PR {} for the active task",
                        task.pr
                    )
                })?;
            }
        }
        screenshot(rt, &dir.join("prompt-leader-linked-pr.png"))?;
        if std::env::var_os("COLLIE_TEST_PALETTE_REVIEW_PR").is_some() {
            println!(
                "PASS the palette and Ctrl-A R both follow Claude and Codex to their linked PR"
            );
        } else {
            println!(
                "PASS Ctrl-A R follows Claude and Codex's exact reviewed PR over the previous Review selection"
            );
        }
        return Ok(());
    }
    let mut compact_asks = 0;
    for task in tasks {
        let chip = format!("task-review/{}", task.target.block);
        rt.update(|s, tx| s.show_task(&task.target, tx));
        wait(rt, |s| {
            s.snapshot.selected.as_ref() == Some(&task.target)
                && s.attention.agents.iter().any(|agent| {
                    agent.target == task.target && agent.review_pr.as_deref() == Some(&task.pr)
                })
        })?;
        let agent = rt
            .state
            .attention
            .agents
            .iter()
            .find(|agent| agent.target == task.target)
            .context("Exact Command agent")?;
        let title = agent.title.clone();
        let title_key = format!("task-title/{}", task.target.block);
        let number_key = format!("task-number/{}", task.target.block);
        let elements = rt.elements();
        let title_node = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(&title_key))
            .context("Command task title")?;
        let number = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(&number_key))
            .context("Command task number")?;
        let proof = format!(
            "command-task-title-{}.png",
            agent.provider.name().to_lowercase()
        );
        let check_details = agent.provider == collie::hq::Provider::Claude;
        screenshot(rt, &dir.join(proof))?;
        let trailing = ["task-questions", "task-pulls", "task-review"]
            .iter()
            .filter_map(|prefix| {
                let key = format!("{prefix}/{}", task.target.block);
                elements.iter().find(|node| node.key.as_deref() == Some(&key))
            })
            .map(|node| node.rect[0])
            .reduce(f32::min)
            .context("Expected a trailing action on the linked task")?;
        let gap = trailing - (title_node.rect[0] + title_node.visible[2]);
        ensure!(
            title_node.text.as_deref() == Some(title.as_str())
                && number.rect[0] + number.rect[2] <= title_node.rect[0]
                && title_node.visible[2] > 0.
                && (0.0..=6.0).contains(&gap),
            "Expected shortcut, task title {title:?} and actions on one row, gap={gap}"
        );
        if rt
            .state
            .attention
            .questions
            .iter()
            .any(|question| question.target == task.target && question.kind != "approval")
        {
            let cue_key = format!("task-questions/{}", task.target.block);
            let cue = elements
                .iter()
                .find(|node| node.key.as_deref() == Some(&cue_key))
                .context("Question cue")?;
            ensure!(
                (cue.rect[1] + cue.rect[3] / 2. - title_node.rect[1] - title_node.rect[3] / 2.).abs() <= 1.
                    && cue.visible[2] + 0.5 >= cue.rect[2],
                "The question action should be fully visible beside task metadata"
            );
        }
        if rt.find("attention-current").is_none() {
            tap(rt, "toggle-inspector")?;
        }
        let elements = rt.elements();
        ensure!(
            !elements.iter().any(|item| matches!(
                item.key.as_deref(),
                Some("copy-working-directory" | "rename-space")
            )),
            "Passive terminal metadata is expanded by default in a populated agent inspector"
        );
        tap(rt, "attention-current")?;
        let task_details = rt.elements();
        let header = task_details
            .iter()
            .find(|node| node.key.as_deref() == Some("terminal-task-title"))
            .context("Task title in the terminal header")?;
        screenshot(
            rt,
            &dir.join(format!(
                "command-task-details-{}.png",
                task.pr.replace(['/', '#'], "-")
            )),
        )?;
        ensure!(
            header.text.as_deref() == Some(title.as_str())
                && header.visible[2] >= header.rect[2] - 1.
                && header.visible[3] >= header.rect[3] - 1.
                && rt.find("inspector-active-title").is_none(),
            "The selected task title should stay visible in the terminal header without repeating in Details"
        );
        tap(rt, "attention-all")?;
        if let Some(attention) = elements.iter().find(|node| {
            node.key.as_deref() == Some(&format!("task-attention/{}", task.target.block))
        }) {
            ensure!(
                attention.visible[2] >= 65.0,
                "Review and linked PR metadata crowded the task's attention message",
            );
        }
        let asks: Vec<_> = rt
            .state
            .attention
            .questions
            .iter()
            .filter(|ask| ask.target == task.target && ask.review.is_some())
            .map(|ask| ask.id.clone())
            .collect();
        for id in asks {
            if rt.find(&format!("question-go/{id}")).is_none() {
                crate::proof::open_question_card(rt, &id)?;
            }
            let elements = rt.elements();
            let actions: Vec<_> = ["question-go", "question-review", "question-resolve"]
                .into_iter()
                .map(|action| {
                    let key = format!("{action}/{id}");
                    elements
                        .iter()
                        .find(|item| item.key.as_deref() == Some(key.as_str()))
                        .map(|item| item.rect)
                        .with_context(|| format!("Missing action {action} in the selected ask"))
                })
                .collect::<Result<_>>()?;
            ensure!(
                actions
                    .iter()
                    .all(|rect| (rect[1] - actions[0][1]).abs() < 1.0),
                "A selected ask breaks its actions across lines at laptop width: {actions:?}",
            );
            compact_asks += 1;
        }
        if check_details {
            let detail = "inspector-terminal-details";
            let reveal = |rt: &mut Runtime<State>, key: &str| {
                rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", key));
                step(rt);
            };
            reveal(rt, detail);
            tap(rt, detail)?;
            reveal(rt, "copy-working-directory");
            let clipboard = rune::clipboard::memory();
            rt.use_clipboard(&clipboard);
            tap(rt, "copy-working-directory")?;
            ensure!(
                clipboard.text().is_some_and(|path| path.starts_with('/'))
                    && rt.state.snapshot.selected.as_ref() == Some(&task.target),
                "Terminal details should copy the selected agent's remote folder"
            );
            screenshot(rt, &dir.join("command-terminal-details.png"))?;
            reveal(rt, detail);
            tap(rt, detail)?;
            ensure!(rt.find("copy-working-directory").is_none());
        }
        tap(rt, &chip)?;
        wait(rt, |s| {
            s.review.selection_key() == Some(&task.pr)
                && s.review_agent_route()
                    .is_some_and(|route| route.target == task.target)
        })?;
    }
    screenshot(rt, &dir.join("prompt-linked-pr.png"))?;
    println!(
        "PASS both Command Review chips open the PR from the provider prompt with the exact linked terminal"
    );
    ensure!(
        compact_asks > 0,
        "The fixture needs a selected ask linked to a native diff"
    );
    Ok(())
}

fn prove_feed_sources(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let origin: collie::backend::Target =
        serde_json::from_str(&std::env::var("COLLIE_REVIEW_FEED_ORIGIN")?)?;
    let saved = "review-saved/gh:sample/alpha/pr/1";
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review.feed.updated.is_some()
            && !s.review.feed.pulls.is_empty()
            && !s.review.feed.registry.is_empty()
    })?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    select_scope(rt, "review-filter/saved")?;
    crate::proof::visible_controls(rt, &[saved])?;
    let long_reference = "sample/a-very-long-repository-name-for-review#23821";
    let long_row = "review-saved/gh:sample/a-very-long-repository-name-for-review/pr/23821";
    let number_key = format!("{long_row}/pr-number");
    screenshot(rt, &dir.join("review-saved-long-coordinate-125.png"))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&number_key)
                && node.text.as_deref() == Some("#23821")
                && node.visible[2] + 0.5 >= node.rect[2]
                && node.visible[3] > 0.0
                && node.help.as_deref() == Some(long_reference)),
        "The narrow Saved queue should keep the full PR number and expose the repository name"
    );
    let broken = root.join("broken-saved-registry");
    std::fs::write(&broken, "")?;
    tap(rt, "review-refresh")?;
    let registry_error = |s: &State| {
        s.review
            .feed
            .errors
            .iter()
            .any(|error| error.starts_with("tuicr · "))
    };
    wait(rt, |s| !s.review.feed.refreshing && registry_error(s))?;
    crate::proof::visible_controls(rt, &[saved, "review-saved-feed-status"])?;
    ensure!(
        rt.find("review-agent-feed-status").is_none() && rt.find("review-feed-status").is_none()
    );
    screenshot(rt, &dir.join("review-saved-source-delayed-125.png"))?;
    select_scope(rt, "review-filter/team")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("review-feed-status")
                && node.text.as_deref().is_some_and(
                    |status| status == "Just updated" || status.starts_with("Updated ")
                )),
        "A local tuicr registry failure made healthy GitHub data appear delayed"
    );
    ensure!(rt.find("review-saved-feed-status").is_none());
    tap(rt, "review-back")?;
    tap(rt, &format!("block/{}", origin.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == origin)
    })?;
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    wait(rt, |s| s.review.feed.updated.is_some() && registry_error(s))?;
    crate::proof::visible_controls(rt, &["inspector-pr/sample/alpha#1"])?;
    ensure!(
        !rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Queue status temporarily unavailable")),
        "The Command PR rail should keep showing healthy GitHub data when Saved reviews are delayed"
    );
    screenshot(
        rt,
        &dir.join("command-prs-healthy-with-registry-delayed-125.png"),
    )?;
    tap(rt, "show-review")?;
    select_scope(rt, "review-filter/saved")?;
    std::fs::remove_file(&broken)?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| !registry_error(s) && !s.review.feed.refreshing)?;
    ensure!(rt.find("review-saved-feed-status").is_none());
    crate::proof::visible_controls(rt, &[saved])?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, long_row)?;
    rt.key(Key::Text("c".into()).into());
    step(rt);
    ensure!(
        clipboard.text().as_deref().map(String::as_str)
            == Some("https://github.com/sample/a-very-long-repository-name-for-review/pull/23821"),
        "Copy must still use the exact unabridged PR coordinate"
    );
    println!(
        "PASS a saved review source failure keeps the cached row and does not affect GitHub or the Command PR panel"
    );
    Ok(())
}

fn tap_review_search(rt: &mut Runtime<State>) -> Result<()> {
    tap(
        rt,
        if rt.find("review-search").is_some() {
            "review-search"
        } else {
            "review-search-toggle"
        },
    )
}

fn prove_calm_overview(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review
            .feed
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/beta#3")
    })?;
    ensure!(
        rt.find("review-search").is_none(),
        "The idle Review queue added a second header row"
    );
    crate::proof::visible_controls(
        rt,
        &["review-search-toggle", "review-scope", "review-refresh"],
    )?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.text.as_deref() == Some("Queue") && node.visible[2] >= 42.0 }),
        "Queue needs a full title beside scope and refresh at the default width"
    );
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|element| element.key.as_deref() == Some("review-search") && element.focused),
        "Slash from the idle queue should focus its filter"
    );
    rt.paste("sample/beta");
    rt.key(Key::Down.into());
    step(rt);
    ensure!(rt.find("review-search").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-search").is_none(),
        "Clearing the filter from a result should collapse it"
    );
    tap(rt, "review-search-toggle")?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.elements().iter().any(|element| {
        element.key.as_deref() == Some("review-search-toggle") && element.focused
    }));
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(rune::ClipboardContent::new("sample/beta"));
    rt.use_clipboard(&clipboard);
    let mut paste = crate::proof::app_chord('v');
    paste.mods.shift = false;
    rt.key(paste);
    wait(rt, |s| s.review.query.text == "sample/beta")
        .context("A paste from the queue header should open and fill the filter")?;
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.focused)
            .and_then(|element| element.key)
    };
    ensure!(
        focused(rt).as_deref() == Some("review-search"),
        "Paste focus: {:?}",
        focused(rt)
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.query.text.is_empty()
            && rt.find("review-search").is_none()
            && focused(rt).as_deref() == Some("review-search-toggle"),
        "Escape should clear the search, collapse the field, and restore the header focus"
    );
    tap(rt, BETA)?;
    wait(rt, |s| {
        s.review.overview_columns
            && s.review
                .overview
                .as_ref()
                .is_some_and(|result| result.is_ok())
    })?;
    for key in ["review-overview-summary", "review-overview-discussion", "review-team-group/sample/alpha"] {
        ensure!(rt.find(key).is_some(), "Missing wide Review element {key}");
    }
    let discussion_actions = rt.elements();
    ensure!(
        discussion_actions.iter().any(|element| {
            element.key.as_deref() == Some("review-thread/new-thread")
                && element
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains("src/a small b test.rs:3"))
                && element.focusable
        }),
        "The source location should be the keyboard-accessible diff action"
    );
    ensure!(
        !discussion_actions
            .iter()
            .any(|element| { matches!(element.text.as_deref(), Some("View in diff" | "GitHub")) }),
        "Discussion cards should not add a row of repeated action labels"
    );
    ensure!(
        discussion_actions.iter().any(|element| {
            element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("review-conversation/"))
                && element.label.as_deref() == Some("Open discussion on GitHub")
                && element.focusable
        }),
        "The conversation's GitHub icon should have an accessible action label"
    );
    let discussion_bounds = |rt: &Runtime<State>| -> Result<_> {
        let elements = rt.elements();
        let bounds = |key: &str| {
            elements.iter().find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect).with_context(|| format!("Missing {key}"))
        };
        Ok((bounds("review-thread-list")?, bounds("review-conversation-list")?))
    };
    let (threads, notes) = discussion_bounds(rt)?;
    ensure!(
        threads[0] + threads[2] <= notes[0] && (threads[1] - notes[1]).abs() <= 1.0,
        "Wide Review should show threads and conversation side by side"
    );
    let discussion = rt
        .state
        .review
        .overview
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|overview| overview.discussion.as_ref())
        .context("Dense discussion fixture")?;
    let older_thread = format!(
        "review-thread/{}",
        discussion.threads.last().context("Older thread")?.id
    );
    let older_note = discussion
        .conversation
        .last()
        .context("Older note")?
        .body
        .clone();
    let thread_count_visible = |rt: &Runtime<State>| {
        rt.elements().iter().any(|element| {
            element.text.as_deref() == Some("Open threads · 8 of 13 loaded")
                && element.visible[3] > 0.0
        })
    };
    ensure!(
        rt.find("review-more-threads").is_some()
            && rt.find("review-more-conversation").is_some()
            && rt.find(&older_thread).is_none()
            && thread_count_visible(rt),
        "The overview should distinguish loaded threads from total while showing the latest discussion"
    );
    crate::proof::return_on(rt, "review-more-threads")?;
    ensure!(
        rt.find(&older_thread).is_some()
            && thread_count_visible(rt)
            && crate::proof::focused(rt, "review-more-threads")
            && rt.state.review.selection_key() == Some("sample/beta#3"),
        "Opening more should show the oldest loaded thread while preserving the heading and focus"
    );
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(rt.find(&older_thread).is_none());
    tap(rt, "review-more-conversation")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some(&older_note))
    );
    tap(rt, "review-more-conversation")?;
    ensure!(
        !rt.elements()
            .iter()
            .any(|item| item.text.as_deref() == Some(&older_note))
    );
    let check_actions =
        |rt: &mut Runtime<State>| -> Result<()> {
            let secondary = [
                "review-open-github",
                "review-snooze-next",
                "review-snooze-week",
            ];
            crate::proof::visible_controls(rt, &["review-start-agent", "review-tools"])?;
            ensure!(
                secondary.iter().all(|key| rt.find(key).is_none()),
                "Secondary actions should stay in Tools while reading the PR"
            );
            crate::proof::return_on(rt, "review-tools")?;
            ensure!(
                rt.find("review-tool-menu").is_some(),
                "Return on Review tools should open the menu"
            );
            crate::proof::visible_controls(rt, &secondary)?;
            ensure!(
                rt.elements().iter().any(|node| node.focus_visible
                    && node.path.to_string().contains("review-tool-menu/")),
                "Keyboard opening should visibly focus an available review action"
            );
            if rt.window_viewport().0 == 1040.0 {
                screenshot(rt, &dir.join("review-overview-tools-125.png"))?;
            }
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(
                rt.find("review-tool-menu").is_none()
                    && rt.state.review.selection_key() == Some("sample/beta#3")
                    && focused(rt).as_deref() == Some("review-tools"),
                "Closing Tools should restore its trigger and preserve the selected PR"
            );
            Ok(())
        };
    check_actions(rt)?;
    screenshot(rt, &dir.join("review-overview-wide.png"))?;

    rt.set_touch_controls(true);
    for width in [1260., 390., 280.] {
        rt.set_viewport((width, 820.), 1.);
        step(rt);
        if rt.find("review-overview").is_none() {
            tap(rt, "compact-review-detail")?;
        }
        screenshot(rt, &dir.join(format!("review-overview-touch-{width}.png")))?;
        let elements = rt.elements();
        for key in ["review-start-agent", "review-more-threads", "review-more-conversation",
                    "review-thread/new-thread", "review-thread-browser/dense-9"] {
            let rect = elements.iter().find(|el| el.key.as_deref() == Some(key))
                .with_context(|| format!("Missing {key} at {width}"))?.rect;
            ensure!(rect[2] >= 43.5 && rect[3] >= 43.5
                && rect[0] >= -0.5 && rect[0] + rect[2] <= width + 0.5,
                "Review touch control {key} at {width} has bounds {rect:?}");
        }
    }
    rt.set_touch_controls(false);

    rt.set_viewport((900.0, 700.0), 1.0);
    step(rt);
    wait(rt, |s| !s.review.overview_columns)?;
    let (threads, notes) = discussion_bounds(rt)?;
    ensure!(
        threads[1] + threads[3] <= notes[1] && (threads[0] - notes[0]).abs() <= 1.0
            && rt.find("review-thread/new-thread").is_some(),
        "The narrow overview keeps patch links while stacking the discussion",
    );
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key))
            .map(|element| element.rect)
    };
    let queue = rect("review-queue").context("The narrow queue is missing")?;
    let scope = rect("review-scope").context("The scope picker is missing")?;
    ensure!(
        scope[0] + scope[2] <= queue[0] + queue[2],
        "The narrow queue clipped its scope picker"
    );
    check_actions(rt)?;
    screenshot(rt, &dir.join("review-overview-narrow.png"))?;
    crate::proof::laptop_scale(rt, true);
    check_actions(rt)?;
    crate::proof::visible_controls(
        rt,
        &[
            "review-thread-card/new-thread",
            "review-thread-card/removed-thread",
            "review-thread/new-thread",
            "review-thread/removed-thread",
        ],
    )
    .context("Both current discussions and their exact patch links should fit at 125%")?;
    let thread = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some("review-thread-card/new-thread"))
        .context("The newest discussion card is missing")?;
    let (location, _) = rt
        .presented("review-thread/new-thread")
        .context("Thread source location")?;
    ensure!(
        location[1] - thread.rect[1] <= 9.0,
        "The file link belongs on the same line as its author"
    );
    screenshot(rt, &dir.join("review-overview-laptop-125.png"))?;
    rt.key(crate::proof::palette_chord());
    step(rt);
    rt.paste("snooze to next workday");
    step(rt);
    crate::proof::visible_controls(rt, &["palette-command/review-snooze-next"])?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.state.review.selection_key() == Some("sample/beta#3"));
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((900.0, 700.0), 1.0);
    step(rt);

    rt.update(|_, tx| tx.focus_when_shown("review-scope", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.find("review-scope-options").is_some(),
        "Return on the focused scope control should open its choices"
    );
    crate::proof::visible_controls(rt, &["review-filter/team", "review-filter/saved"])?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-scope-options").is_none() && focused(rt).as_deref() == Some("review-scope")
    );
    rt.update(|_, tx| tx.focus_when_shown("review-sort", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        ["repository", "newest", "oldest", "author"]
            .into_iter()
            .all(|name| { rt.find(&format!("review-sort/{name}")).is_some() }),
        "The narrow Review queue should offer every sort choice"
    );
    screenshot(rt, &dir.join("review-sort-menu.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find("review-sort-options").is_none() && rt.state.review.sort == super::Sort::Repo);
    tap(rt, "review-sort")?;
    rt.key(Key::End.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("review-sort/author")),
        "End should focus the final sort choice"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.sort == super::Sort::Author && rt.find("review-sort-options").is_none(),
        "End and Return should choose Author directly"
    );
    let group = "review-group-author/review-team-group/teammate";
    tap(rt, group)?;
    ensure!(
        rt.state.review.author_filter.as_deref() == Some("teammate")
            && rt.find("review-pr/sample/alpha#7").is_none()
            && rt.find(BETA).is_some(),
        "Filtering via an author heading should use the exact account across repositories",
    );
    tap(rt, "review-clear-author")?;
    ensure!(rt.state.review.author_filter.is_none());
    let failure = std::path::PathBuf::from(
        std::env::var_os("REVIEW_FIXTURE").context("GitHub fixture folder")?,
    )
    .join("failure");
    let positions = |rt: &Runtime<State>| -> Result<Vec<Vec<f32>>> {
        let elements = rt.elements();
        [
            "review-search-toggle",
            "review-list",
            "review-refresh",
            BETA,
        ]
        .into_iter()
        .map(|key| {
            // The keyboard hint footer follows focus and can change the list height.
            let axes = if key == "review-list" { 3 } else { 4 };
            elements
                .iter()
                .find(|entry| entry.key.as_deref() == Some(key))
                .map(|entry| entry.rect[..axes].to_vec())
                .with_context(|| format!("Missing Review queue element {key}"))
        })
        .collect()
    };
    let before = positions(rt)?;
    std::fs::write(&failure, "")?;
    rt.update(|_, tx| tx.focus_when_shown("review-refresh", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        s.review
            .feed
            .errors
            .iter()
            .any(|error| error.contains("sample/alpha"))
    })
    .context("The configured GitHub fixture should fail for one repository")?;
    screenshot(rt, &dir.join("review-queue-delayed.png"))?;
    let after = positions(rt)?;
    ensure!(
        before
            .iter()
            .zip(&after)
            .all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.5))
            && rt.state.review.selection_key() == Some("sample/beta#3"),
        "A partial GitHub outage moved the filters, selected PR or queue position: {before:?} → {after:?}"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.key.as_deref() == Some("review-feed-status")
                && entry
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("sample/alpha"))),
        "The Review status should explain which repository failed"
    );
    let failed_feed = |s: &State| {
        s.attention
            .notifications
            .iter()
            .find(|event| {
                event.source == "review"
                    && event.title == "Review feed failing"
                    && s.toast_ids.contains(&event.id)
            })
            .map(|event| event.id.clone())
    };
    wait(rt, |s| failed_feed(s).is_some())?;
    let id = failed_feed(&rt.state).context("GitHub outage notification")?;
    let toast = format!("toast-open/{id}");
    ensure!(rt.elements().iter().any(|node| {
        node.key.as_deref() == Some(&toast)
            && node
                .label
                .as_deref()
                .is_some_and(|label| label.ends_with("Open notifications"))
    }));
    tap(rt, &toast)?;
    ensure!(
        rt.state.show_notifications
            && rt.state.review.selection_key() == Some("sample/beta#3")
            && rt
                .state
                .attention
                .notifications
                .iter()
                .any(|event| { event.id == id && event.dismissed.is_none() }),
        "A Review feed toast should open its notification when Review is already visible"
    );
    rt.key(Key::Escape.into());
    step(rt);
    std::fs::remove_file(failure)?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| !s.review.github_feed_delayed())?;
    ensure!(
        positions(rt)? == before,
        "The recovered queue changed position"
    );
    println!(
        "PASS a partial GitHub outage keeps the cached Review queue in place and exposes the affected repository"
    );
    println!(
        "PASS Review overview groups requests and stacks discussion at narrow sizes, with exact author filtering"
    );
    Ok(())
}

fn prove_agent_actions(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| s.review.feed.agent_reviews.len() == 4)?;
    select_scope(rt, "review-filter/agents")?;
    let key = |title: &str| {
        rt.state
            .review
            .feed
            .agent_reviews
            .iter()
            .find(|entry| entry.title == title)
            .map(|entry| format!("review-worktree/{}", entry.slug))
    };
    let legacy = key("Review local fixture changes").context("Missing disposable legacy review")?;
    let pipeline =
        key("Review the pinned commits").context("Missing disposable pipeline review")?;
    tap(rt, &legacy)?;
    rt.key(Key::Text("A".into()).into());
    wait(rt, |s| {
        s.review
            .worktree()
            .is_some_and(|entry| entry.status == "approved")
    })?;
    crate::proof::return_on(rt, "review-worktree-actions")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    crate::proof::return_on(rt, "review-copy-worktree")?;
    ensure!(
        clipboard
            .text()
            .is_some_and(|value| value.as_str() == "fixture-feature"),
        "Return should copy the exact review entry's token"
    );
    crate::proof::return_on(rt, "review-approve-worktree")?;
    wait(rt, |s| {
        s.review
            .worktree()
            .is_some_and(|entry| entry.status == "review_ready")
    })?;
    tap(rt, &pipeline)?;
    rt.key(Key::Text("A".into()).into());
    step(rt);
    ensure!(
        rt.state.review.message.as_deref()
            == Some("Pipeline reviews are approved through agent-flow."),
        "Pipeline approval should show its owner",
    );
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| s.review_tuicr_target().is_some())?;
    let terminal = rt
        .state
        .review_tuicr_target()
        .context("Expected a live tuicr terminal")?;
    tap_review_tool(rt, "review-close-detail")?;
    tap(rt, &pipeline)?;
    let remove = |rt: &mut Runtime<State>| {
        rt.key(Key::Text("x".into()).into());
        step(rt);
    };
    remove(rt);
    ensure!(
        rt.find("review-remove-worktree-confirm").is_some(),
        "First X should only ask for confirmation"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-remove-worktree-confirm").is_none(),
        "Escape should cancel removal"
    );
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    crate::proof::return_on(rt, "review-worktree-actions")?;
    crate::proof::return_on(rt, "review-remove-worktree")?;
    crate::proof::visible_controls(
        rt,
        &[
            "review-remove-worktree-cancel",
            "review-remove-worktree-confirm",
        ],
    )?;
    ensure!(
        crate::proof::focused(rt, "review-remove-worktree-cancel")
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("review-remove-worktree-confirm")
                    && node.fill == crate::ui::color(crate::theme::DANGER)
            }),
        "Removal should focus Cancel and style the explicit destructive action"
    );
    screenshot(rt, &dir.join("agent-review-removal.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.find(&pipeline).is_some() && crate::proof::focused(rt, "review-worktree-actions"),
        "Return on Cancel should keep the review and return to its Queue entry control"
    );
    rt.set_viewport(viewport, 1.0);
    crate::proof::laptop_scale(rt, false);
    tap(rt, &pipeline)?;
    remove(rt);
    remove(rt);
    wait(rt, |s| s.review.feed.agent_reviews.len() == 3)?;
    ensure!(
        rt.find(&pipeline).is_none()
            && rt
                .state
                .review
                .message
                .as_deref()
                .is_some_and(|message| message.starts_with("Removed from Agent reviews"))
            && rt
                .state
                .snapshot
                .sessions
                .iter()
                .any(|session| session.session_id == terminal.session),
        "Removal should update the queue while leaving open tuicr in Rex"
    );
    println!(
        "PASS Agent reviews approve, unapprove, copy token, cancel and confirm from the real queue"
    );
    Ok(())
}

fn prove_bot_gate(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    const HELD: &str = "review-pr/sample/alpha#22";
    const SNOOZED: &str = "review-pr/sample/alpha#23";
    const RESCUED: &str = "review-pr/sample/alpha#31";

    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review.feed.pulls.iter().any(|pull| pull.held_by_bot)
    })?;
    select_scope(rt, "review-filter/team")?;
    tap_review_search(rt)?;
    rt.paste("Gate Review Requested");
    step(rt);
    crate::proof::laptop_scale(rt, true);
    crate::proof::visible_controls(
        rt,
        &[
            "review-title/review-pr/sample/alpha#21",
            "review-queue-label/review-pr/sample/alpha#21/Needs Human",
        ],
    )
    .context("Compact Review must show the configured Needs Human label beside its PR")?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("review-pr/sample/alpha#27") && node.rect[3] == 48.0
        }),
        "An ordinary compact PR should keep its standard height"
    );
    screenshot(rt, &dir.join("review-needs-human-125.png"))?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    tap_review_search(rt)?;
    rt.key(Key::Escape.into());
    step(rt);
    tap_review_search(rt)?;
    rt.paste("Gate");
    step(rt);
    ensure!(
        rt.find(HELD).is_none() && rt.find(SNOOZED).is_none() && rt.find(RESCUED).is_some(),
        "The active queue must contain bot-only approvals and fold held and snoozed PRs",
    );
    tap(rt, "review-show-snoozed")?;
    let selected = rt.state.review.selection.clone();
    rt.update(|_, tx| tx.focus("review-show-held-by-bot", true));
    step(rt);
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(
        rt.state.review.selection == selected,
        "Opening a Review disclosure should preserve the selected review"
    );
    let y = |key| rt.find(key).map(|(_, y)| y);
    ensure!(
        y(RESCUED)
            .zip(y(SNOOZED))
            .zip(y(HELD))
            .is_some_and(|((active, snoozed), held)| { active < snoozed && snoozed < held }),
        "Bot-held Team PRs should appear after snoozed rows",
    );
    tap(rt, HELD)?;
    rt.key(Key::Text("s".into()).into());
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#22")
            && rt.state.review.message.as_deref()
                == Some("sample/alpha#22 is held by the review bot."),
        "A held PR should explain why the snooze shortcut is unavailable",
    );
    tap(rt, "review-tools")?;
    ensure!(
        rt.find("review-snooze-next").is_none() && rt.find("review-snooze-week").is_none(),
        "Tools should omit snooze actions for a bot-held PR"
    );
    rt.key(Key::Escape.into());
    step(rt);
    screenshot(rt, &dir.join("review-held-by-bot.png"))?;

    tap_review_search(rt)?;
    rt.key(Key::Escape.into());
    step(rt);
    tap_review_search(rt)?;
    rt.paste("gate bot cleared");
    step(rt);
    ensure!(
        rt.find(HELD).is_some() && rt.find(RESCUED).is_none(),
        "Expected the held match for {:?}, visible held {:?}, rescued {:?}",
        rt.state.review.query.text,
        rt.find(HELD),
        rt.find(RESCUED),
    );
    tap(rt, "review-show-held-by-bot")?;
    ensure!(
        rt.find(HELD).is_none(),
        "Hiding held rows should immediately remove them"
    );
    println!(
        "PASS held and snoozed Review sections, active bot-only approvals, keyboard snooze guard, and filtering"
    );
    Ok(())
}

fn prove_local_review_checkout(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::backend::Target;
    #[derive(serde::Deserialize)]
    struct Fixture {
        claude: Target,
        codex: Target,
        excluded: Vec<Target>,
    }
    let data: Fixture = serde_json::from_str(&std::env::var("COLLIE_LOCAL_REVIEW_CHECKOUT")?)?;
    wait(rt, |s| {
        [&data.claude, &data.codex]
            .into_iter()
            .chain(&data.excluded)
            .all(|target| {
                s.attention
                    .agents
                    .iter()
                    .any(|agent| &agent.target == target && agent.archived_at.is_none())
                    && crate::ui::terminal_for(s, target).is_some()
            })
    })?;
    let command = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed.agent_reviews.is_empty())?;
    select_scope(rt, "review-filter/agents")?;
    let key = rt
        .state
        .review
        .feed
        .agent_reviews
        .iter()
        .find(|entry| entry.title == "Review local fixture changes")
        .map(|entry| format!("review-worktree/{}", entry.slug))
        .context("Missing local agent review")?;
    tap(rt, &key)?;
    let candidates = rt.state.review_companions();
    ensure!(
        candidates.len() == 2
            && [&data.claude, &data.codex]
                .into_iter()
                .all(|target| candidates.iter().any(|agent| agent.target() == target)),
        "The local review should offer both nested agents and exclude sibling worktrees and independent repos; got {:?}",
        candidates
            .iter()
            .map(|agent| agent.label())
            .collect::<Vec<_>>()
    );
    for (provider, target) in [("claude", &data.claude), ("codex", &data.codex)] {
        let button = rt
            .state
            .review_companions()
            .iter()
            .copied()
            .find(|agent| agent.target() == target)
            .context("Missing exact local agent")?;
        let id = match button {
            super::agent::Companion::Tracked(agent) => agent.id.clone(),
            super::agent::Companion::Starting(..) => {
                anyhow::bail!("Expected a tracked local agent")
            }
        };
        let key = format!("review-agent/{id}");
        if rt.find(&key).is_none() {
            tap(rt, "review-switch-agent")?;
        }
        tap(rt, &key)?;
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| &route.target == target)
        })?;
        let marker = format!("LOCAL_{provider}_CHECKOUT_INPUT");
        rt.paste(&marker);
        rt.key(Key::Enter.into());
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, &marker))?;
        ensure!(
            rt.state.snapshot.selected == command,
            "Choosing a local review agent changed the live Command terminal"
        );
    }
    screenshot(rt, &dir.join("review-local-checkout-agent.png"))?;
    println!(
        "PASS a local review offers both nested provider terminals from its exact Git worktree"
    );
    Ok(())
}

fn prove_saved_line_or_hunk_question(
    rt: &mut Runtime<State>,
    provider: &str,
    original: &Target,
    hunk: bool,
) -> Result<()> {
    let (file, line) = (
        rt.state.review.file,
        rt.state.review.highlight.context("Linked code line")?,
    );
    if hunk {
        rt.key(Key::Text("k".into()).into());
        step(rt);
    }
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        rt.find("review-question-prepare").is_some(),
        "A should open an agent question"
    );
    let prompt = format!("ASK_{}_{provider}", if hunk { "HUNK" } else { "LINE" });
    rt.paste(&prompt);
    tap(rt, "review-draft-save")?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    rt.key(Key::Text("p".into()).into());
    step(rt);
    wait(rt, |s| !super::drafts::open(s)).context("Wait for Rex to confirm the saved question")?;
    ensure!(
        !super::drafts::open(&rt.state)
            && rt
                .state
                .review_agent_route()
                .is_some_and(|route| &route.target == original),
        "P should prepare a saved line or hunk question in the exact agent"
    );
    ensure!(!preview_contains(&rt.state.snapshot.review.agent, &prompt));
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contents(&s.snapshot.review.agent).is_some_and(|contents| {
            let contents = contents.split_whitespace().collect::<String>();
            let source = if hunk {
                "+Uniquefilecontent1199"
            } else {
                "file-1199.txt:1(new)"
            };
            contents.contains(&prompt) && contents.contains(source)
        })
    })
    .context("The saved question should retain the current hunk or line context")?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    tap(rt, "review-draft-edit/0")?;
    tap(rt, "review-draft-delete")?;
    tap(rt, "review-draft-close")?;
    rt.update(|s, tx| {
        s.review.select_file(file, tx);
        s.review.highlight = Some(line);
        s.review.reveal(tx);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    Ok(())
}

fn prove_question_batch(
    rt: &mut Runtime<State>,
    dir: &Path,
    provider: &str,
    original: &Target,
    selected_prompt: &str,
) -> Result<()> {
    rt.update(|_, tx| {
        tx.clear_text_selection();
        tx.focus(super::diff::SCROLL, true);
    });
    rt.key(Key::Text("a".into()).into());
    step(rt);
    let new_prompt = format!("BATCH_QUESTION_{provider}");
    rt.paste(&new_prompt);
    tap(rt, "review-draft-save")?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    tap(rt, "review-draft-row/0")?;
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    rt.key(Key::Text("o".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-overlay").is_none(),
        "Go to source should close Drafts"
    );
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-batch-preview").is_some(),
        "The first question should stay marked after checking its exact source"
    );
    rt.key(Key::Down.into());
    step(rt);
    tap_draft_action(rt, "review-draft-batch-mark/1")?;
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-batch-prepare").is_some(),
        "P should preview both marked questions before preparing anything"
    );
    ensure!(!preview_contains(
        &rt.state.snapshot.review.agent,
        &new_prompt
    ));
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    crate::proof::visible_controls(
        rt,
        &["review-draft-batch-prepare", "review-draft-batch-back"],
    )?;
    screenshot(
        rt,
        &dir.join(format!("review-question-batch-{provider}.png")),
    )?;
    let mut previous_archive = None;
    rt.update(|s, _| {
        let agent = s
            .attention
            .agents
            .iter_mut()
            .find(|agent| &agent.target == original)
            .expect("Original conversation for the batch");
        previous_archive = agent.archived_at.replace(1);
    });
    tap(rt, "review-draft-batch-prepare")?;
    ensure!(
        super::drafts::open(&rt.state)
            && rt.elements().iter().any(|element| {
                element.text.as_deref() == Some("A selected conversation is disconnected.")
            })
            && !preview_contains(&rt.state.snapshot.review.agent, &new_prompt),
        "A conversation archived between preview and prepare must keep the draft local"
    );
    rt.update(|s, _| {
        s.attention
            .agents
            .iter_mut()
            .find(|agent| &agent.target == original)
            .expect("Archived conversation for the batch")
            .archived_at = previous_archive;
    });
    step(rt);
    tap(rt, "review-draft-batch-prepare")?;
    wait(rt, |s| !super::drafts::open(s)).context("Wait for Rex to confirm the batch")?;
    ensure!(
        !super::drafts::open(&rt.state)
            && rt
                .state
                .review_agent_route()
                .is_some_and(|route| &route.target == original)
            && !preview_contains(&rt.state.snapshot.review.agent, &new_prompt),
        "Preparing both should keep the exact conversation and wait for Enter"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contents(&s.snapshot.review.agent).is_some_and(|frame| {
            let frame = frame.split_whitespace().collect::<String>();
            frame.contains(&format!("1.{new_prompt}"))
                && frame.contains(&format!("2.{selected_prompt}"))
                && frame.contains("file-1199.txt:1(new)")
        })
    })
    .context("Both questions and their code should appear together after Enter")?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-batch-preview").is_none(),
        "A prepared batch should clear its marks"
    );
    tap(rt, "review-draft-row/0")?;
    tap_draft_action(rt, "review-draft-batch-mark/0")?;
    ensure!(rt.find("review-draft-batch-preview").is_some());
    tap_draft_action(rt, "review-draft-batch-clear")?;
    ensure!(
        rt.find("review-draft-batch-preview").is_none()
            && rt.find("review-draft-edit/0").is_some()
            && crate::proof::focused(rt, "review-draft-list"),
        "Clearing a batch through More should keep the exact draft and its list focus"
    );
    tap(rt, "review-draft-edit/0")?;
    tap(rt, "review-draft-delete")?;
    tap(rt, "review-draft-close")?;
    println!("PASS marked questions for {provider} preview together and wait for Enter");
    Ok(())
}

fn prove_question_owner(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::{
        backend::Target,
        worker::{Command, TerminalInput},
    };

    #[derive(serde::Deserialize)]
    struct Fixture {
        question: String,
        original: Target,
        relocated: Target,
        prefix: std::path::PathBuf,
        provider: String,
        checkout: String,
        follow: Option<Target>,
        draft_follow: Option<Target>,
        prepare_follow: Option<Target>,
    }
    let fixture: Fixture = serde_json::from_str(&std::env::var("COLLIE_REVIEW_QUESTION_OWNER")?)?;
    let original = &fixture.original;
    let owner = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == original && agent.archived_at.is_none())
        .context("Missing original question owner")?
        .id
        .clone();
    let id = &fixture.question;
    wait(rt, |s| s.attention.questions.iter().any(|q| &q.id == id))?;
    let mut revealed = false;
    rt.update(|s, tx| revealed = crate::command_ui::inspector::show_question(s, tx, original, id));
    ensure!(revealed, "Command did not show the exact question");
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, &format!("question-review/{id}"))?;
    const PR: &str = "sample/alpha#10";
    wait(rt, |s| {
        s.review.selection_key() == Some(PR)
            && s.review.file().is_some_and(|file| {
                file.path == "changes/file-1199.txt"
                    && s.review
                        .highlight
                        .and_then(|index| file.lines.get(index))
                        .is_some_and(|line| line.source_text().contains("Unique file content 1199"))
            })
            && s.review_agent_route()
                .is_some_and(|route| &route.target == original)
    })
    .context("The exact question, linked line and live owner should be ready")?;
    let stale = rt
        .state
        .review_agent_route()
        .context("Question owner visit")?
        .clone();
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        rt.find("review-question-prepare").is_some(),
        "Ask should target the exact review owner"
    );
    let unconfirmed = format!("REJECTED_PREPARATION_{}", fixture.provider);
    rt.paste(&unconfirmed);
    step(rt);
    let (x, y) = rt.find("review-question-prepare").context("Prepare the edited question")?;
    // The UI still has the last live frame. Queue a route removal ahead of the
    // paste so the worker rejects it after the button's local send succeeds.
    rt.state
        .worker
        .as_ref()
        .context("Connected Rex worker")?
        .send_for(
            rt.state.snapshot.connection_epoch,
            Command::ReviewAgent(None),
        )?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    // Dispatch the tap against the last rendered snapshot before polling the worker again.
    rt.frame(1.0 / 60.0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        step(rt);
        if rt.elements().iter().any(|element| {
            element.text.as_deref()
                == Some("The agent terminal changed before the paste. Reconnect and try again.")
        }) {
            break;
        }
        if std::time::Instant::now() >= deadline {
            screenshot(rt, &dir.join("review-paste-refusal-unexpected.png"))?;
            let error = rt.elements().into_iter().find(|node| {
                node.key.as_deref() == Some("review-draft-error")
            }).and_then(|node| node.text);
            anyhow::bail!(
                "A refused paste should stay in the editor with an error. Error {error:?}; editor open {}; route unchanged {}; question ready {}; target echoed {}",
                super::drafts::open(&rt.state),
                rt.state.review_agent_route() == Some(&stale),
                crate::command_ui::navigation::review_handoff_pending(&rt.state),
                preview_contains(&rt.state.snapshot.review.agent, &unconfirmed),
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    ensure!(rt.find("review-question-copy").is_some() && rt.find("review-draft-delete").is_some());
    ensure!(!preview_contains(
        &rt.state.snapshot.review.agent,
        &unconfirmed
    ));
    screenshot(
        rt,
        &dir.join(format!(
            "review-question-paste-refused-{}.png",
            fixture.provider
        )),
    )?;
    tap(rt, "review-draft-delete")?;
    rt.update(|s, _| {
        s.reset_review_routes();
        s.sync_review_previews();
    });
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| &route.target == original)
    })?;
    println!("PASS a queued question that Rex cannot deliver stays editable and copyable");
    for hunk in [false, true] {
        prove_saved_line_or_hunk_question(rt, &fixture.provider, original, hunk)?;
    }
    println!(
        "PASS saved line and hunk questions prepare with exact source for {}",
        fixture.provider
    );
    let index = rt.state.review.highlight.context("The linked code line")?;
    let quote = "Unique file content 1199";
    let key = super::diff::code_text_key(&rt.state.review, rt.state.review.file, index, false);
    rt.update(|_, tx| {
        tx.focus(super::diff::SCROLL, true);
        tx.select_text(&key, 0..quote.len());
    });
    step(rt);
    ensure!(rt.selected_text().as_deref() == Some(quote));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    let selected_prompt = format!("SELECTED_{}_COMMENT", fixture.provider.to_ascii_uppercase());
    rt.paste(&selected_prompt);
    let mut save_draft = app_chord('s');
    save_draft.mods.shift = false;
    rt.key(save_draft);
    step(rt);
    ensure!(
        !super::drafts::open(&rt.state)
            && !preview_contains(&rt.state.snapshot.review.agent, &selected_prompt),
        "Save from the draft editor should keep the question local"
    );
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(rt.find("review-draft-conversation/0").is_some());
    rt.key(Key::Text("p".into()).into());
    step(rt);
    wait(rt, |s| !super::drafts::open(s))
        .context("Wait for Rex to confirm the selected question")?;
    ensure!(
        rt.state
            .review_agent_route()
            .is_some_and(|route| &route.target == original)
    );
    ensure!(!preview_contains(
        &rt.state.snapshot.review.agent,
        &selected_prompt
    ));
    rt.key(Key::Enter.into());
    let without_spacing = |text: &str| text.split_whitespace().collect::<String>();
    let compact_quote = without_spacing(quote);
    wait(rt, |s| {
        preview_contents(&s.snapshot.review.agent).is_some_and(|contents| {
            without_spacing(&contents).contains(&compact_quote)
                && contents.contains(&selected_prompt)
        })
    })
    .context("The exact provider should receive the prepared selection after Enter")?;
    println!(
        "PASS a saved code question prepares by keyboard for {} and sends only after Enter",
        fixture.provider
    );
    let agent_input = super::agent::input_key(
        rt.state
            .review_agent_route()
            .context("Linked agent after preparing a draft")?,
    );
    let mut drafts_key = crate::proof::app_chord('d');
    drafts_key.mods.shift = true;
    rt.key(drafts_key);
    step(rt);
    ensure!(
        super::drafts::open(&rt.state) && rt.find("review-draft-conversation/0").is_some(),
        "The Drafts shortcut should work directly from the linked agent input"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !super::drafts::open(&rt.state)
            && rt
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(&agent_input) && element.focused }),
        "Closing Drafts should return to the same linked input"
    );
    prove_question_batch(rt, dir, &fixture.provider, original, &selected_prompt)?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-conversation/0").is_some(),
        "The question should remember its conversation"
    );
    tap(rt, "review-draft-close")?;
    reopen_local_question(rt, original, &fixture.checkout, true)?;
    rt.update(|s, tx| s.review_question(id, tx));
    wait(rt, |s| {
        s.review.selection_key() == Some(PR)
            && s.review_agent_route()
                .is_some_and(|route| &route.target == original)
    })?;
    std::fs::write(fixture.prefix.with_extension("opened"), b"")?;
    wait(rt, |s| {
        s.tracked_agent(&owner)
            .is_some_and(|agent| agent.archived_at.is_some())
            && s.attention.agents.iter().any(|agent| {
                &agent.target == original && agent.id != owner && agent.archived_at.is_none()
            })
    })?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find("review-draft-destination/0").is_some()
            && rt.find("review-draft-conversation/0").is_none(),
        "A replacement in the old terminal must not appear as the saved conversation"
    );
    tap(rt, "review-draft-close")?;
    ensure!(
        rt.state.review.selection_key() == Some(PR)
            && rt.state.review_agent_route().is_none()
            && rt
                .state
                .review_companions()
                .iter()
                .all(|agent| agent.target() != original),
        "The old {} question still authorized the replacement conversation in its Rex block",
        fixture.provider,
    );
    const STALE: &str = "REVIEW_REPLACEMENT_MUST_NOT_RECEIVE";
    rt.paste(STALE);
    rt.key(Key::Enter.into());
    rt.update(|s, _| {
        s.send(Command::ReviewAgentInput(
            stale.clone(),
            TerminalInput::from(serde_json::json!({"type":"paste","payload":{"text": STALE}})),
        ));
    });
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| &event.id == id && event.agent_archived_at.is_some())
    })?;
    tap(rt, "show-notifications")?;
    let resume = format!("notification-agent/{id}");
    let connected_resume = |rt: &Runtime<State>| {
        rt.elements().into_iter().find(|node| {
            node.key.as_deref() == Some(&resume) && node.label.as_deref() == Some("Resume agent")
        })
    };
    ensure!(
        connected_resume(rt).is_some(),
        "An archived request should offer its original agent"
    );
    let mut worker = None;
    rt.update(|s, _| {
        worker = s.hq_worker.take();
        s.hq_error = Some("Fixture HQ forward interrupted".into());
    });
    step(rt);
    ensure!(
        connected_resume(rt).is_some(),
        "During HQ recovery an archived request offered the replacement terminal"
    );
    let selection = rt.state.snapshot.selected.clone();
    tap(rt, &resume)?;
    ensure!(
        rt.state.show_notifications && rt.state.snapshot.selected == selection,
        "An unavailable resume action redirected away from the notification"
    );
    screenshot(rt, &dir.join("archived-request-hq-recovering.png"))?;
    rt.update(|s, _| {
        s.hq_worker = worker.take();
        s.hq_error = None;
    });
    step(rt);
    tap(rt, "close-notifications")?;
    std::fs::write(fixture.prefix.with_extension("detached"), b"")?;
    wait(rt, |s| {
        s.attention.agents.iter().any(|agent| {
            agent.id == owner && agent.archived_at.is_none() && agent.target == fixture.relocated
        }) && s
            .review_agent_route()
            .is_some_and(|route| route.target == fixture.relocated && route.serial != stale.serial)
            && preview_contains(&s.snapshot.review.agent, "RELOCATED_REVIEW_AGENT")
    })
    .context("Review should follow the same tracked conversation to its new Rex block")?;
    rt.update(|s, tx| {
        s.review.question_agent = None;
        s.review.preferred_agent = None;
        s.sync_review_previews();
        tx.focus(super::diff::SCROLL, true);
    });
    rt.key(Key::Text("d".into()).into());
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == fixture.relocated)
    })?;
    ensure!(
        rt.state.review.highlight.is_some(),
        "Reopening should also reveal the saved code line"
    );
    tap(rt, "review-agent-input")?;
    rt.paste("REVIEW_TAB_EXACT_RELOCATED_OWNER");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_TAB_EXACT_RELOCATED_OWNER")
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let replaced = runtime.block_on(async {
        let mut peer = collie::backend::Backend::connect(&socket).await?;
        peer.attach(&original.session).await?;
        peer.capture(original).await
    })?;
    ensure!(
        !replaced.vt.contains(STALE),
        "A stale question input reached the replacement terminal"
    );
    let current_file = file_key(rt.state.review.file);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "changes/file-1199.txt")
    );
    let visible_file = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&current_file) && node.visible[3] >= 24.0)
    };
    screenshot(rt, &dir.join("review-question-owner-relocated.png"))?;
    ensure!(
        visible_file(rt),
        "Opening the patch from Command left its linked file outside the file rail"
    );
    tap_patch_option(rt, "diff-files-hidden")?;
    ensure!(rt.find("diff-files").is_none(), "Hiding the file rail");
    tap_patch_option(rt, "diff-files-visible")?;
    for _ in 0..8 {
        step(rt);
    }
    ensure!(
        visible_file(rt),
        "Showing the file rail did not reveal the active file"
    );
    tap_patch_option(rt, "diff-files-auto")?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..8 {
        step(rt);
    }
    ensure!(rt.find("diff-files").is_none(), "Narrow automatic rail");
    rt.set_viewport((1360.0, 840.0), 1.0);
    for _ in 0..8 {
        step(rt);
    }
    ensure!(
        visible_file(rt)
            && rt.state.review.file().is_some_and(|file| {
                file.path == "changes/file-1199.txt" && rt.state.review.highlight.is_some()
            }),
        "Widening Review lost the exact highlighted line or failed to reveal its file in the rail"
    );
    wait(rt, |s| {
        s.attention.notifications.iter().any(|event| {
            &event.id == id
                && event.agent_archived_at.is_none()
                && event.target.as_ref() == Some(&fixture.relocated)
        })
    })?;
    tap(rt, "show-notifications")?;
    tap(rt, &resume)?;
    wait(rt, |s| {
        !s.show_notifications
            && !s.review.open
            && s.snapshot.selected.as_ref() == Some(&fixture.relocated)
    })
    .context(
        "Opening its notification must reach the original request in the relocated terminal",
    )?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(&format!("question-card/{id}")) && node.focused
        }),
        "Opening the relocated request should focus its own Command card"
    );

    println!(
        "PASS a {} question keeps its exact owner through reuse and relocation",
        fixture.provider
    );
    const GIT_FILE: &str = "git-change/src/a small b test.rs";
    crate::proof::select_inspector_panel(rt, "inspector-git")?;
    wait_for_git_control(rt, GIT_FILE)?;
    ensure!(
        rt.find("git-resume-patch").is_some(),
        "The Git inspector lost the last patch of a task that moved to a new terminal",
    );
    tap(rt, "git-resume-patch")?;
    wait(rt, |s| {
        s.review.is_local_diff()
            && s.review.file().is_some_and(|file| {
                s.review
                    .highlight
                    .and_then(|row| file.lines.get(row))
                    .is_some_and(|line| line.new.is_some() && line.source_text().trim() == "43")
            })
    })
    .context("The saved Git patch should resume the exact line in the relocated task")?;
    reopen_local_question(rt, &fixture.relocated, &fixture.checkout, false)?;
    let reviewed_line = rt.state.review.highlight;
    runtime.block_on(async {
        let mut peer = collie::backend::Backend::connect(&socket).await?;
        peer.attach(&fixture.relocated.session).await?;
        peer.close(&fixture.relocated).await
    })?;
    wait(rt, |s| {
        s.tracked_agent(&owner)
            .is_some_and(|agent| agent.archived_at.is_some())
    })
    .context("The disconnected draft owner never appeared in Archive")?;
    rt.update(|s, tx| {
        s.preview_terminal(&fixture.original, tx);
    });
    wait(rt, |s| {
        s.snapshot.selected.as_ref() == Some(&fixture.original)
    })?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("d".into()).into());
    step(rt);
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.find("review-draft-resume/1").is_some(),
        "An archived saved question should offer an explicit Resume action"
    );
    rt.key(Key::Text("r".into()).into());
    step(rt);
    let resumed = format!("{}_REVIEW_RESUME", fixture.provider.to_ascii_uppercase());
    let started = rt.state.pending_resume.is_some();
    let first_focus = rt.elements().into_iter().find(|node| node.focused).and_then(|node| node.key);
    wait(rt, |s| {
        s.review_agent_route().is_some_and(|route| {
            route.target != fixture.relocated
                && s.tracked_agent(&owner).is_some_and(|agent| {
                    agent.archived_at.is_none() && agent.target == route.target
                })
        }) && preview_contains(&s.snapshot.review.agent, &resumed)
    }).with_context(|| {
        let s = &rt.state;
        format!(
            "The resumed draft did not reconnect: started={started}, focus={first_focus:?}, pending={}, archived={:?}, route={:?}, feedback={:?}",
            s.pending_resume.is_some(),
            s.tracked_agent(&owner).map(|agent| (agent.archived_at.is_some(), &agent.target)),
            s.review_agent_route(),
            rt.find("navigation-feedback").is_some(),
        )
    })?;
    let review = &rt.state.review;
    ensure!(review.open && review.is_local_diff() && review.highlight == reviewed_line);
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&fixture.original),
        "Resuming from a draft replaced the Command terminal"
    );
    ensure!(
        matches!(review.selection.as_ref(), Some(super::Selection::Local { target, .. }) if rt.state.review_agent_route().is_some_and(|route| &route.target == target)),
        "The working-tree patch should fetch future refreshes from the verified resumed terminal"
    );
    screenshot(rt, &dir.join("review-draft-resumed-conversation.png"))?;
    println!(
        "PASS an archived saved question resumes its exact conversation without leaving the patch"
    );
    if let Some(follow) = &fixture.follow {
        let resumed_target = rt
            .state
            .review_agent_route()
            .context("Resumed worktree agent")?
            .target
            .clone();
        let path = "src/a small b test.rs";
        rt.update(|s, tx| {
            s.open_local_diff(
                resumed_target.clone(),
                fixture.checkout.clone(),
                collie::worktree::DiffScope::Tracked {
                    path: path.into(),
                    original: None,
                    staged: false,
                },
                Some(path.into()),
                tx,
            );
        });
        wait(rt, |s| {
            s.review.file().is_some_and(|file| file.path == path)
                && s.review_agent_route()
                    .is_some_and(|route| route.target == resumed_target)
        })?;
        let reviewed_line = rt.state.review.file().and_then(|file| {
            file.lines
                .iter()
                .position(|line| line.new.is_some() && line.source_text().trim() == "43")
        });
        ensure!(reviewed_line.is_some());
        rt.update(|s, tx| {
            s.review.highlight = reviewed_line;
            s.review.reveal(tx);
        });
        let signal = fixture.prefix.with_extension("local-watch");
        let ready = signal.with_extension("ready");
        std::fs::write(&ready, serde_json::to_vec(&resumed_target)?)?;
        std::fs::rename(&ready, signal)?;
        wait(rt, |s| {
            s.tracked_agent(&owner)
                .is_some_and(|agent| agent.archived_at.is_some())
                && s.attention.agents.iter().any(|agent| {
                    agent.id != owner
                        && agent.archived_at.is_none()
                        && agent.target == resumed_target
                })
        })?;
        ensure!(
            rt.state.review_companion().is_none(),
            "The open working-tree patch attached the replacement conversation",
        );
        wait(rt, |s| s.review_agent_route().is_none())?;
        tap_patch_option(rt, "local-diff-unstaged")?;
        wait(rt, |s| {
            !s.review.pending
                && s.review.file().is_some_and(|file| file.path == path)
                && matches!(
                    s.review.selection.as_ref(),
                    Some(super::Selection::Local {
                        scope: collie::worktree::DiffScope::Unstaged,
                        ..
                    })
                )
        })?;
        ensure!(
            rt.state.review.draft_owner.as_deref() == Some(&owner)
                && rt.state.review_companion().is_none(),
            "Changing the patch scope attached the replacement conversation",
        );
        rt.update(|s, tx| {
            s.review.highlight = s.review.file().and_then(|file| {
                file.lines
                    .iter()
                    .position(|line| line.old.is_some() && line.new.is_none())
            });
            tx.focus(super::diff::SCROLL, true);
        });
        rt.key(Key::Text("a".into()).into());
        step(rt);
        ensure!(
            rt.find("review-question-copy").is_some()
                && rt.find("review-question-prepare").is_none()
        );
        tap(rt, "review-draft-cancel")?;
        rt.update(|s, tx| {
            s.review.highlight = reviewed_line;
            s.review.reveal(tx);
        });
        std::fs::write(fixture.prefix.with_extension("local-detached"), b"")?;
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| &route.target == follow)
                && preview_contains(&s.snapshot.review.agent, "WORKTREE_AGENT_FOLLOW")
        })
        .context(
            "An open working-tree patch should follow the same conversation into its new terminal",
        )?;
        ensure!(
            rt.state.review.highlight == reviewed_line
                && rt.state.snapshot.selected.as_ref() == Some(original)
        );
        ensure!(
            matches!(rt.state.review.selection.as_ref(), Some(super::Selection::Local { target, .. }) if target == follow),
            "The open patch still refreshes from the replaced terminal"
        );
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("g".into()).into());
        wait(rt, |s| {
            !s.review.pending && s.review.is_local_diff() && s.review.file().is_some()
        })?;
        ensure!(rt.state.review.highlight == reviewed_line);
        println!(
            "PASS an open working-tree patch keeps the highlighted code and follows the original agent"
        );
    }
    if let Some(destination) = &fixture.draft_follow {
        tap(rt, "review-agent-input")?;
        let previous = rt
            .state
            .review_agent_route()
            .context("Connected terminal before opening Drafts")?
            .clone();
        let highlight = rt.state.review.highlight;
        let mut shortcut = app_chord('d');
        shortcut.mods.shift = true;
        rt.key(shortcut);
        step(rt);
        ensure!(super::drafts::open(&rt.state));
        std::fs::write(fixture.prefix.with_extension("draft-follow"), b"")?;
        wait(rt, |s| {
            s.review_agent_route().is_some_and(|route| {
                &route.target == destination && route.serial != previous.serial
            }) && preview_contains(&s.snapshot.review.agent, "DRAFTS_AGENT_FOLLOW")
        })
        .context("The original agent moved while Drafts was open")?;
        ensure!(super::drafts::open(&rt.state));
        let input = super::agent::input_key(rt.state.review_agent_route().unwrap());
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            !super::drafts::open(&rt.state)
                && rt.state.review.highlight == highlight
                && rt
                    .elements()
                    .iter()
                    .any(|element| element.key.as_deref() == Some(&input) && element.focused),
            "Closing Drafts should return to the same conversation after it moves"
        );
        println!(
            "PASS Drafts returns to the same {} conversation after it moves to another terminal",
            fixture.provider
        );
    }
    if let Some(destination) = &fixture.prepare_follow {
        let previous = rt
            .state
            .review_agent_route()
            .context("Terminal before asking")?
            .clone();
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("a".into()).into());
        step(rt);
        ensure!(rt.find("review-question-prepare").is_some());
        let mut all = app_chord('a');
        all.mods.shift = false;
        rt.key(all);
        let question = format!(
            "QUESTION_AFTER_MOVE_{}",
            fixture.provider.to_ascii_uppercase()
        );
        rt.paste(&question);
        std::fs::write(fixture.prefix.with_extension("prepare-follow"), b"")?;
        wait(rt, |s| {
            s.review_agent_route().is_some_and(|route| {
                &route.target == destination && route.serial != previous.serial
            }) && preview_contains(&s.snapshot.review.agent, "QUESTION_AGENT_FOLLOW")
        })?;
        tap(rt, "review-question-prepare")?;
        wait(rt, |s| !super::drafts::open(s))
            .context("Wait for Rex to confirm the moved question")?;
        ensure!(
            !super::drafts::open(&rt.state)
                && !preview_contains(&rt.state.snapshot.review.agent, &question),
            "An open question should prepare in its moved conversation and wait for Enter"
        );
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| &route.target == destination)
                && preview_contains(&s.snapshot.review.agent, &question)
        })?;
        println!(
            "PASS an open {} question prepares in the same conversation after it moves, and waits for Enter",
            fixture.provider
        );
    }
    rt.update(|s, tx| s.show_task(original, tx));
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == original)
    })?;
    crate::proof::select_inspector_panel(rt, "inspector-git")?;
    wait_for_git_control(rt, GIT_FILE)?;
    ensure!(
        rt.find("git-resume-patch").is_none(),
        "The replacement conversation in the old terminal inherited another task's patch"
    );
    println!(
        "PASS the Git inspector reopens the exact saved patch after relocation and fences it from replacements"
    );
    if let Some(destination) = &fixture.prepare_follow {
        rt.update(super::drafts::list_all);
        step(rt);
        rt.key(Key::Text("/".into()).into());
        step(rt);
        rt.paste("Why does this local hunk change?");
        step(rt);
        tap(rt, "review-draft-jump/0")?;
        wait(rt, |s| {
            matches!(&s.review.selection, Some(super::Selection::Local { target, .. }) if target == destination)
                && s.review_agent_route().is_some_and(|route| &route.target == destination)
                && s.review.file().is_some_and(|file| {
                    file.path == "src/a small b test.rs"
                        && s.review.highlight.is_some_and(|row| file.hunks.contains(&row))
                })
        }).context("A detached draft must open the original owner's code after their terminal moves")?;
        ensure!(rt.state.snapshot.selected.as_ref() == Some(original));
        println!("PASS the library opens the saved hunk in the moved conversation's checkout");
    }
    Ok(())
}

fn reopen_local_question(
    rt: &mut Runtime<State>,
    target: &collie::backend::Target,
    root: &str,
    save: bool,
) -> Result<()> {
    use collie::worktree::DiffScope;
    const PATH: &str = "src/a small b test.rs";
    const LINE: &str = "Why should the local value be 43?";
    rt.update(|s, tx| {
        let late_agents = save.then(|| std::mem::take(&mut s.attention.agents));
        s.open_local_diff(
            target.clone(),
            root.to_owned(),
            DiffScope::Unstaged,
            Some(PATH.into()),
            tx,
        );
        if let Some(agents) = late_agents {
            assert!(s.review.draft_owner.is_none());
            s.attention.agents = agents;
            s.sync_review_previews();
            assert!(s.review.draft_owner.is_some());
        }
    });
    wait(rt, |s| {
        s.review.is_local_diff()
            && s.review.file().is_some_and(|file| file.path == PATH)
            && s.review_agent_route()
                .is_some_and(|route| &route.target == target)
    })?;
    let line = rt
        .state
        .review
        .file()
        .and_then(|file| {
            file.lines
                .iter()
                .position(|line| line.new.is_some() && line.source_text().trim() == "43")
        })
        .context("Missing changed working-copy line")?;
    if save {
        let hunk = rt
            .state
            .review
            .file()
            .and_then(|file| file.hunk_at(line))
            .context("Missing changed hunk")?
            .start;
        for (index, question) in [(line, LINE), (hunk, "Why does this local hunk change?")] {
            rt.update(|s, tx| {
                s.review.highlight = Some(index);
                s.review.reveal(tx);
                tx.focus_when_shown(super::diff::SCROLL, true);
            });
            step(rt);
            rt.key(Key::Text("a".into()).into());
            step(rt);
            rt.paste(question);
            tap(rt, "review-draft-save")?;
        }
        rt.update(|s, tx| {
            s.review.highlight = Some(line);
            s.review.reveal(tx);
        });
        step(rt);
    } else {
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("d".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.text.as_deref() == Some(LINE)),
            "Opening the same working tree after relocation lost the saved question"
        );
        rt.key(Key::Down.into());
        step(rt);
        ensure!(rt.find("review-draft-conversation/1").is_some());
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| &route.target == target)
                && s.review.highlight == Some(line)
        })?;
        println!(
            "PASS a moved working-tree task keeps both drafts and supports keyboard return to the exact line"
        );
    }
    Ok(())
}

pub fn reopen(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    if let Some(phase) = mode.strip_prefix("workspace-resume:") {
        return prove_workspace_resume(rt, dir, phase);
    }
    wait(rt, |s| {
        s.hq_worker.is_some() && s.attention_loaded && s.snapshot.frame.is_some()
    })?;
    if let Some(question) = mode.strip_prefix("transport:") {
        return prove_transport_recovery(rt, dir, question);
    }
    if let Some(question) = mode.strip_prefix("heartbeat:") {
        return prove_idle_heartbeat(rt, question);
    }
    if mode == "route-pressure" {
        return prove_route_pressure(rt, dir);
    }
    if let Some(mode) = mode.strip_prefix("viewed:") {
        return prove_viewed_files(rt, dir, mode);
    }
    if let Some(mode) = mode.strip_prefix("drafts:") {
        return prove_draft_notes(rt, dir, mode);
    }
    if mode == "draft-library" {
        return draft_library::prove(rt, dir);
    }
    if mode == "patch-lanes" {
        return patch_lanes::prove(rt, dir);
    }
    if mode == "prompt-pr-links" {
        return prove_prompt_pr_links(rt, dir);
    }
    if mode == "calm-overview" {
        return prove_calm_overview(rt, dir);
    }
    if mode == "feed-sources" {
        return prove_feed_sources(rt, dir);
    }
    if mode == "search-coverage" {
        tap(rt, "show-review")?;
        tap(rt, "review-refresh")?;
        wait(rt, |s| {
            !s.review.feed.search_limits.is_empty() && !s.review.feed.refreshing
        })?;
        ensure!(
            rt.state
                .review
                .feed
                .pulls
                .iter()
                .any(|pull| pull.key == "sample/alpha#151")
        );
        ensure!(
            rt.elements().iter().any(|element| {
                element.key.as_deref() == Some("review-search-coverage")
                    && element
                        .help
                        .as_deref()
                        .is_some_and(|details| details.contains("sample/alpha · Review requested"))
            }),
            "The capped search should show which requests were partially scanned"
        );
        screenshot(rt, &dir.join("review-partial-github-coverage.png"))?;
        select_scope(rt, "review-filter/saved")?;
        ensure!(rt.find("review-search-coverage").is_none());
        println!(
            "PASS bounded GitHub coverage is visible on GitHub queues and hidden on Saved reviews"
        );
        return Ok(());
    }
    if mode == "mouse-reporting" {
        return prove_review_mouse(rt);
    }
    if let Some(manual) = mode.strip_prefix("parking:") {
        let command = rt.state.snapshot.selected.clone();
        tap(rt, "show-review")?;
        wait(rt, |s| {
            s.review
                .feed
                .pulls
                .iter()
                .any(|pull| pull.key == "sample/alpha#1")
        })?;
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-tuicr")?;
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
        })?;
        let target = rt
            .state
            .review_tuicr_target()
            .context("A dedicated Review terminal")?;
        ensure!(command.as_ref() != Some(&target));
        tap(rt, "review-back")?;
        wait(rt, |s| !s.review.open && s.snapshot.selected == command)?;
        ensure!(
            rt.find(&format!("space/{}", target.session)).is_none()
                && rt.find(&format!("space/{manual}")).is_some()
                && crate::ui::terminal_for(&rt.state, &target).is_some(),
            "Command must park the exact Review terminal while leaving a manual space with the same name visible"
        );
        screenshot(rt, &dir.join("command-review-terminal-parked.png"))?;
        tap(rt, "show-review")?;
        wait(rt, |s| {
            s.review_tuicr_target().as_ref() == Some(&target)
                && preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
        })?;
        println!(
            "PASS Command parks only the dedicated Review terminal and Review restores the same live target"
        );
        return Ok(());
    }
    if mode == "storage-recovery" {
        tap(rt, "show-review")?;
        wait(rt, |s| {
            s.review
                .feed
                .pulls
                .iter()
                .any(|pull| pull.key == "sample/alpha#7")
        })
        .context("Review did not load the storage fixture PR")?;
        tap(rt, "review-pr/sample/alpha#7")?;
        wait(rt, |s| s.tuicr_source().is_some())
            .context("Review did not enable tuicr for the PR")?;
        tap_review_tool(rt, "review-tuicr")?;
        wait(rt, |s| {
            s.review
                .message
                .as_ref()
                .is_some_and(|message| message.contains("could not save the new review terminal"))
        })
        .context("Review did not show the failed database write")?;
        ensure!(
            rt.state.hq_error.is_none()
                && rt.state.hq_worker.is_some()
                && rt.state.review_tuicr_target().is_none(),
            "A rejected Review write should leave its HQ connection up and no terminal selected"
        );
        tap_review_tool(rt, "review-tuicr")?;
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.tuicr, "FIRST REVIEW #7")
        })
        .context("The retry did not open the exact Review terminal")?;
        println!(
            "PASS Collie reports the failed Review storage action in place and opens tuicr on retry"
        );
        return Ok(());
    }
    if mode == "report-links" {
        return report::proof(rt, dir);
    }
    if mode == "question-owner" {
        return prove_question_owner(rt, dir);
    }
    if mode == "checkout-membership" {
        return prove_local_review_checkout(rt, dir);
    }
    if mode == "agent-actions" {
        return prove_agent_actions(rt, dir);
    }
    if mode == "wide-discussion" {
        rt.update(|s, tx| s.open_review_pr("sample/alpha#2".into(), tx));
        wait(rt, |s| s.review.overview.is_some())?;
        let overview = rt
            .state
            .review
            .overview
            .as_ref()
            .unwrap()
            .as_ref()
            .map_err(|error| anyhow::anyhow!("Wide discussion failed to load: {error}"))?;
        let discussion = overview.discussion.as_ref().context("Wide discussion")?;
        ensure!(
            discussion.threads.len() == 8
                && discussion
                    .threads
                    .iter()
                    .all(|thread| thread.feedback_notes.len() == 26)
        );
        println!(
            "PASS Review reads all eight busy GitHub threads above the earlier response limit"
        );
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
        if rt.state.review.show_agent && !rt.state.review_companions().is_empty() {
            tap_review_tool(rt, "review-context-toggle")?;
        }
        tap(rt, "review-more-threads")?;
        let key = "review-thread/wide-6";
        let thread_button = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|node| node.key.as_deref() == Some(key))
        };
        ensure!(
            thread_button(rt).is_some_and(|node| node.visible[3] < 1.0),
            "The return proof needs a thread below the initial viewport"
        );
        rt.update(|_, tx| tx.scroll_into_view_in("review-overview", key));
        for _ in 0..60 {
            step(rt);
        }
        tap(rt, key)?;
        wait(rt, |s| {
            s.review.file().is_some_and(|file| {
                file.path == "src/a small b test.rs"
                    && s.review
                        .highlight
                        .is_some_and(|row| file.lines.get(row).and_then(|line| line.new) == Some(3))
            })
        })?;
        tap_review_tool(rt, "review-close-detail")?;
        for _ in 0..15 {
            step(rt);
        }
        ensure!(
            rt.state.review.selection_key() == Some("sample/alpha#2")
                && thread_button(rt)
                    .is_some_and(|node| node.focused && node.visible[3] >= node.rect[3] - 1.0),
            "Returning from a patch should reveal and focus the same deep discussion thread"
        );
        screenshot(rt, &dir.join("review-return-to-thread.png"))?;
        println!("PASS Review restores the exact discussion thread after visiting its patch line");
        return Ok(());
    }
    if let Some(slug) = mode.strip_prefix("pinned-patch:") {
        return prove_pinned_patch(rt, dir, slug);
    }
    if let Some(slug) = mode.strip_prefix("pinned-tuicr:") {
        return prove_pinned_tuicr(rt, dir, slug);
    }
    if let Some(slug) = mode.strip_prefix("restore-pinned-tuicr:") {
        let expected: Target = serde_json::from_str(&std::env::var("COLLIE_PINNED_TUICR_TARGET")?)?;
        tap(rt, "show-review")?;
        wait(rt, |s| s.review_tuicr_target().as_ref() == Some(&expected))?;
        ensure!(
            rt.state.review.saved_review() == Some(slug)
                && !rt.state.snapshot.review.tuicr_owns_size
                && !rt.state.snapshot.review.tuicr_interactive,
            "A fresh Collie restored the wrong scope or took control of the existing tuicr",
        );
        screenshot(rt, &dir.join("reopened-pinned-tuicr.png"))?;
        println!(
            "PASS a fresh Collie reattaches the exact pinned tuicr without taking input or size"
        );
        return Ok(());
    }
    if let Some(slug) = mode.strip_prefix("restore-pinned-bookmark:") {
        return restore_pinned_bookmark(rt, dir, slug, false);
    }
    if let Some(slug) = mode.strip_prefix("stale-pinned-bookmark:") {
        return restore_pinned_bookmark(rt, dir, slug, true);
    }
    if mode == "bot-gate" {
        return prove_bot_gate(rt, dir);
    }
    if mode == "refresh-patch" {
        return prove_patch_refresh(rt, dir);
    }
    if let Some(kind) = mode.strip_prefix("initial-patch-focus:") {
        return prove_initial_patch_keeps_focus(rt, dir, kind);
    }
    if let Some(question) = mode.strip_prefix("question-pane:") {
        return prove_question_pane(rt, dir, question);
    }
    if mode == "question-pane-reopen" {
        return prove_question_pane_reopen(rt, dir);
    }
    if mode == "queue-hints" {
        return prove_queue_hints(rt, dir);
    }
    if let Some(question) = mode.strip_prefix("agent-auto:") {
        return prove_auto_agent_placement(rt, dir, question);
    }
    if mode == "agent-switch" {
        tap(rt, "show-review")?;
        wait(rt, |s| {
            s.review
                .feed()
                .pulls
                .iter()
                .any(|pull| pull.key == "sample/alpha#1")
                && s.attention
                    .agents
                    .iter()
                    .any(|agent| agent.title == "Codex fixture")
        })?;
        prove_switch_agents(rt, dir)?;
        wait(rt, |s| s.review_agent_route().is_some())?;
        let target = rt
            .state
            .review_agent_route()
            .context("Review companion")?
            .target
            .clone();
        crate::proof::return_on(rt, "review-open-agent")?;
        wait(rt, |s| {
            !s.review.open
                && s.snapshot
                    .frame
                    .as_ref()
                    .is_some_and(|frame| frame.target == target)
        })?;
        println!("PASS Return opens the exact companion in Command");
        return Ok(());
    }
    if let Some(mode) = mode.strip_prefix("agent-side:") {
        return prove_agent_side(rt, dir, mode);
    }
    if mode == "launch-focus" || mode.starts_with("launch-focus:") {
        return prove_review_launch_focus(rt, dir, mode.strip_prefix("launch-focus:"));
    }
    if let Some(question) = mode.strip_prefix("agent-caret:") {
        return prove_agent_caret(rt, dir, question);
    }
    if let Some(stage) = mode.strip_prefix("recent-positions:") {
        return prove_recent_positions(rt, dir, stage);
    }
    if mode == "key-render" {
        return prove_review_typing(rt, dir);
    }
    if mode == "agent-cursor" {
        return prove_review_cursor(rt, dir);
    }
    if mode == "scrollbar" {
        return prove_review_scrollbar(rt, dir);
    }
    if mode == "patch-scroll" {
        return prove_patch_scroll(rt, dir);
    }
    if mode == "tuicr-touch" {
        return prove_tuicr_touch(rt, dir);
    }
    if mode == "clipboard-image" {
        return prove_review_clipboard_image(rt, dir);
    }
    if mode == "agent-context" {
        return prove_agent_context(rt, dir);
    }
    if let Some(fixture) = mode.strip_prefix("authoring:") {
        return prove_authoring_agent(rt, dir, fixture);
    }
    if mode == "link-open" {
        return prove_review_link_open(rt, dir);
    }
    if mode == "save-tuicr"
        || mode.starts_with("reopen-tuicr:")
        || mode.starts_with("retired-tuicr:")
        || mode.starts_with("foreign-bookmark:")
    {
        return reopen_tuicr(rt, dir, mode);
    }
    let marked = |s: &State| {
        let r = &s.review;
        r.selection_key() == Some("sample/alpha#1")
            && r.file().is_some_and(|file| {
                file.path == "src/large.txt"
                    && r.highlight
                        .and_then(|index| file.lines.get(index))
                        .is_some_and(|line| line.new == Some(23991))
            })
    };
    if let Some(question) = mode.strip_prefix("save:") {
        tap_question(rt, question)?;
        wait(rt, |s| {
            s.review.file().is_some() && s.review_agent_route().is_some()
        })
        .context("Review question should open its original patch and linked agent")?;
        tap_review_tool(rt, "review-tuicr")?;
        wait(rt, |s| {
            s.review_tuicr_target().is_some() && s.review_agent_route().is_some()
        })
        .context("The saved Review should show both terminals before resizing")?;
        prove_tuicr_width(rt, dir)?;
        tap(rt, "review-back")?;
        tap_question(rt, question)?;
        wait(rt, |s| {
            s.review
                .file()
                .is_some_and(|file| file.path == "src/large.txt")
        })
        .context("Returning to the native diff after resizing the tuicr split")?;
        tap_patch_option(rt, "diff-find")?;
        rt.paste("Numbered changed fixture line 23990");
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            marked(&rt.state),
            "The fixture did not mark the requested line"
        );
        tap(rt, "diff-find-input")?;
        rt.key(Key::Escape.into());
        step(rt);
        let review = &rt.state.review;
        let file = review.file().context("Search hid the patch")?;
        let line = review
            .highlight
            .context("Closing search cleared its match")?;
        ensure!(
            review
                .visible_rows
                .contains(&file.row(line, review.split())),
            "Closing diff search moved away from the matched line"
        );
        prove_queue_width(rt)?;
        ensure!(marked(&rt.state), "Resizing the queue changed the highlighted Git line");
        prove_companion_height(rt)?;
        ensure!(
            marked(&rt.state),
            "Resizing a pane changed the highlighted Git line"
        );
        tap(rt, "review-back")?;
        ensure!(
            !rt.state.review.open,
            "Return to Command did not close Review"
        );
    } else {
        ensure!(
            !rt.state.review.open,
            "Review must restore when it is opened"
        );
        tap(rt, "show-review")?;
        wait(rt, marked).with_context(|| {
            let review = &rt.state.review;
            format!(
                "A fresh app did not restore the PR and line. Selection {:?}, file {:?}, line {:?}, error {:?}",
                review.selection,
                review.file().map(|file| &file.path),
                review.file().and_then(|file| review.highlight.and_then(|row| file.lines.get(row))).and_then(|line| line.new),
                review.message,
            )
        })?;
        let width = f32::from(super::sizing::DEFAULT_QUEUE_WIDTH + 12);
        ensure!(
            rt.elements().iter().any(|entry| {
                entry.key.as_deref() == Some("review-queue") && entry.rect[2] == width
            }),
            "The saved Review rail width was not restored",
        );
        let height = f32::from(super::sizing::DEFAULT_COMPANION_HEIGHT + 12);
        ensure!(
            rt.elements().iter().any(|entry| {
                entry.key.as_deref() == Some("review-diff-agent") && entry.rect[3] == height
            }),
            "The saved Review agent height was not restored",
        );
        ensure!(
            rt.state.command.review_tuicr_width() == super::sizing::DEFAULT_TUICR_WIDTH + 12,
            "The fresh app did not restore the tuicr split width",
        );
        screenshot(rt, &dir.join("review-reopened-position.png"))?;
        println!(
            "PASS opening Review after a restart restores the last PR, Git line, and rail width"
        );
    }
    Ok(())
}

fn prove_authoring_agent(rt: &mut Runtime<State>, dir: &Path, raw: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        target: Target,
        chooser: bool,
        unread: bool,
    }
    let f: Fixture = serde_json::from_str(raw)?;
    rt.update(|s, tx| s.open_review_pr("sample/alpha#2".into(), tx));
    wait(rt, |s| {
        s.review.selected_pull().is_some_and(|pull| {
            pull.lane == super::Lane::Mine
                && pull.unanswered.is_some_and(|count| (count > 0) == f.unread)
        }) && s.active_terminal_agent(&f.target).is_some()
    })?;
    let owner = rt
        .state
        .active_terminal_agent(&f.target)
        .context("Expected authoring agent")?
        .id
        .clone();
    rt.update(|_, tx| tx.focus(MINE, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        !rt.state.launch.open,
        "My PRs opened a duplicate feedback launch while its exact authoring agent was live"
    );
    if f.chooser {
        let choice = format!("review-authoring/{owner}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while rt.find(&choice).is_none() && std::time::Instant::now() < deadline {
            step(rt);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        ensure!(
            rt.state.review.open
                && crate::proof::visible_controls(rt, &["review-authoring-choices", &choice])
                    .is_ok(),
            "Two exact matches need a chooser before either terminal receives input"
        );
        screenshot(rt, &dir.join("review-authoring-chooser.png"))?;
        tap(rt, &choice)?;
    }
    wait(rt, |s| {
        !s.review.open
            && !s.launch.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.target == f.target)
    })
    .with_context(|| {
        let focus = rt
            .elements()
            .into_iter()
            .find(|node| node.focused)
            .and_then(|node| node.key);
        format!(
            "My PRs did not open the authoring agent on the exact fork and branch. Review message {:?}, focus {focus:?}, selected terminal {:?}, launch {}",
            rt.state.review.message, rt.state.snapshot.selected, rt.state.launch.open,
        )
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("terminal")),
        "The authoring terminal did not receive focus"
    );
    crate::proof::command(rt, "only-the-authoring-agent")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == f.target && frame.contents().contains("only-the-authoring-agent")
        })
    })?;
    Ok(())
}

fn prove_review_mouse(rt: &mut Runtime<State>) -> Result<()> {
    use collie::terminal_screen::WheelBehavior;
    let root =
        std::path::PathBuf::from(std::env::var_os("REVIEW_FIXTURE").context("Mouse fixture root")?);
    let command = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review
            .feed
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/alpha#1")
    })?;
    for (row, provider, banner) in [
        (TEAM, "claude", "CLAUDE_REVIEW_AGENT"),
        (MINE, "codex", "CODEX_REVIEW_AGENT"),
    ] {
        tap(rt, row)?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, banner))?;
        let agent = rt
            .state
            .review_agent_route()
            .context("Live mouse-reporting agent")?;
        let frame = rt
            .state
            .snapshot
            .review
            .agent
            .as_ref()
            .and_then(|frame| frame.as_ref().ok())
            .context("Agent mouse-reporting frame")?;
        ensure!(frame.wheel == WheelBehavior::Mouse && frame.target == agent.target);
        crate::proof::prove_mouse_reports(
            rt,
            "review-agent-grid-content",
            |s| s.snapshot.review.agent.as_ref()?.as_ref().ok(),
            &root.join(format!("mouse-{provider}")),
        )?;
    }
    tap(rt, TEAM)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    let frame = rt
        .state
        .snapshot
        .review
        .agent
        .as_ref()
        .and_then(|frame| frame.as_ref().ok())
        .context("Live Claude terminal")?;
    let point = crate::proof::mouse_point(
        crate::proof::mouse_geometry(rt, "review-agent-grid-content", frame)?,
        2.5,
        1.5,
    );
    let trace = root.join("mouse-claude");
    let original = std::fs::read(&trace)?;
    let pressed = [original.as_slice(), b"\x1b[<0;3;2M"].concat();
    let released = [pressed.as_slice(), b"\x1b[<0;3;2m"].concat();
    rt.pointer_down(point.0, point.1);
    step(rt);
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == pressed)
    })?;
    rt.update(|s, tx| s.open_review_pr("sample/alpha#2".into(), tx));
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })?;
    rt.pointer_up(point.0, point.1);
    step(rt);
    wait(rt, |_| {
        std::fs::read(&trace).is_ok_and(|bytes| bytes == released)
    })
    .context("Switching Review agents should release the mouse in the original Claude terminal")?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    let frame = rt
        .state
        .snapshot
        .review
        .tuicr
        .as_ref()
        .and_then(|frame| frame.as_ref().ok())
        .context("tuicr mouse-reporting frame")?;
    ensure!(frame.wheel == WheelBehavior::Mouse);
    let bytes = crate::proof::prove_mouse_reports(
        rt,
        &format!("{}-content", super::TUICR_INPUT),
        |s| s.snapshot.review.tuicr.as_ref()?.as_ref().ok(),
        &root.join("mouse-tuicr"),
    )?;
    for (provider, expected) in [("claude", released.as_slice()), ("codex", bytes)] {
        ensure!(
            std::fs::read(root.join(format!("mouse-{provider}")))? == expected,
            "Switching Review terminals leaked mouse input into {provider}"
        );
    }
    ensure!(
        rt.state.snapshot.selected == command,
        "Review mouse input switched the Command terminal"
    );
    println!(
        "PASS real Rex delivers click, drag and release to each exact Claude, Codex and tuicr lane, with Shift reserved for local selection"
    );
    Ok(())
}

fn prove_transport_recovery(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    let gate = std::path::PathBuf::from(std::env::var("COLLIE_REVIEW_TRANSPORT_GATE")?);
    let original = rt.state.snapshot.selected.clone();
    tap_question(rt, question)?;
    let epoch = rt.state.snapshot.connection_epoch;
    let started = Instant::now();
    std::fs::write(&gate, "")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && s.review.file().is_some_and(|file| {
                file.path == "src/large.txt"
                    && s.review
                        .highlight
                        .and_then(|line| file.lines.get(line))
                        .is_some_and(|line| {
                            line.text.contains("ANCHOR: visible deep link near the end")
                        })
            })
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })
    .context("Recovering the linked patch after its transport dropped")?;
    let patch_recovery = started.elapsed();
    ensure!(
        rt.state.snapshot.selected == original,
        "Review moved the underlying Command task after reconnecting"
    );

    tap_review_tool(rt, "review-close-detail")?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    let contents =
        preview_contents(&rt.state.snapshot.review.tuicr).context("Initial tuicr output")?;
    let exact = rt.state.review.requested_tuicr.clone();
    let agent = rt.state.review.requested_agent.clone();
    let epoch = rt.state.snapshot.connection_epoch;
    let started = Instant::now();
    std::fs::write(gate, "")?;
    wait_through_reconnect(rt, |s| {
        s.snapshot.connection_epoch != epoch
            && preview_contents(&s.snapshot.review.tuicr).as_ref() == Some(&contents)
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })
    .context("Recovering tuicr and Claude after the transport dropped")?;
    ensure!(
        rt.state.review.requested_tuicr == exact
            && rt.state.review.requested_agent == agent
            && rt.state.snapshot.selected == original,
        "Passive reconnect changed a requested Review terminal or the Command task"
    );
    screenshot(rt, &dir.join("review-transport-recovered.png"))?;
    println!(
        "PASS native patch and both Review terminals reattach after actual socket drops ({patch_recovery:?} and {:?})",
        started.elapsed()
    );
    Ok(())
}

fn prove_idle_heartbeat(rt: &mut Runtime<State>, question: &str) -> Result<()> {
    let gate = std::path::PathBuf::from(std::env::var("COLLIE_REVIEW_TRANSPORT_GATE")?);
    tap_question(rt, question)?;
    wait(rt, |s| {
        s.review.file().is_some()
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    let settled = Instant::now() + Duration::from_millis(400);
    while Instant::now() < settled {
        step(rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    let epoch = rt.state.snapshot.connection_epoch;
    let start = Instant::now();
    std::fs::write(&gate, "")?;
    while start.elapsed() < Duration::from_millis(900) {
        step(rt);
        ensure!(
            rt.state.snapshot.connection_epoch == epoch,
            "Idle heartbeat changed the connection epoch"
        );
        if gate.with_extension("pong").is_file() {
            println!(
                "PASS idle Review answers the Rex control WebSocket ping in {:?}",
                start.elapsed()
            );
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    anyhow::bail!("Review did not answer the Rex control ping while idle");
}

fn hold_review_inputs(
    rt: &mut Runtime<State>,
    directory: &Path,
    text: &str,
) -> Result<std::path::PathBuf> {
    let held = directory.join("input-held");
    if held.is_file() {
        std::fs::remove_file(&held)?;
    }
    let fault = directory.join("catalog-fault");
    std::fs::write(&fault, "review-route-retry")?;
    rt.key(Key::Text(text.into()).into());
    wait(rt, |_| held.is_file())?;
    let before = rt.state.terminal_interaction_revision;
    for _ in 0..64 {
        rt.key(Key::Text(text.into()).into());
    }
    step(rt);
    ensure!(
        rt.state.terminal_interaction_revision == before + 64,
        "The 64 ordered inputs should fill Rex's command queue"
    );
    Ok(fault)
}

fn prove_route_pressure(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Fixture {
        directory: std::path::PathBuf,
        resize: bool,
        resize_tuicr: bool,
        hidden_command: bool,
        claude: Target,
        codex: Target,
    }
    let fixture: Fixture = serde_json::from_str(&std::env::var("COLLIE_REVIEW_ROUTE_PRESSURE")?)?;
    if fixture.hidden_command {
        return prove_hidden_command_output(rt, dir, &fixture.claude, &fixture.codex);
    }
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review
            .feed()
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/alpha#2")
    })?;
    tap(rt, TEAM)?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == fixture.claude)
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    tap(rt, "review-agent-input")?;
    crate::proof::prove_echo_before_reply(rt, &fixture.directory, "Review agent", |s, text| {
        preview_contains(&s.snapshot.review.agent, text)
    })?;
    let fault = hold_review_inputs(rt, &fixture.directory, "x")?;
    tap(rt, MINE)?;
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#2")
            && rt.state.notice.starts_with("Action was not sent")
            && rt.find("collie-notice").is_some()
            && rt.state.review_agent_route().is_none(),
        "Switching PRs while Rex is full should make the old visit inaccessible immediately"
    );
    std::fs::remove_file(fault)?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == fixture.codex)
            && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })
    .context("The exact Codex preview should connect after Rex drains, without another click")?;
    tap(rt, "review-agent-input")?;
    rt.paste("CODEX_AFTER_BACKPRESSURE");
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CODEX_AFTER_BACKPRESSURE")
    })?;
    ensure!(!preview_contains(&rt.state.snapshot.review.agent, "xxxxx"));
    screenshot(rt, &dir.join("review-route-after-backpressure.png"))?;
    if fixture.resize {
        wait(rt, agent_fills_panel)?;
        let previous = rt.state.review.agent_size;
        let active = rt
            .state
            .review_agent_route()
            .cloned()
            .context("Original Codex route")?;
        let fault = hold_review_inputs(rt, &fixture.directory, "y")?;
        rt.set_viewport((1040.0, 640.0), 1.0);
        for _ in 0..5 {
            step(rt);
        }
        ensure!(
            rt.state.review.agent_size != previous
                && rt.state.notice.starts_with("Action was not sent"),
            "Review resize should encounter the full Rex queue"
        );
        std::fs::remove_file(fault)?;
        wait(rt, |s| {
            s.review_agent_route() == Some(&active)
                && agent_fills_panel(s)
                && s.snapshot
                    .review
                    .agent
                    .as_ref()
                    .and_then(|output| output.as_ref().ok())
                    .is_some_and(|frame| frame.contents().matches('y').count() == 65)
        })
        .context("The same Codex preview should apply the new grid after the queue drains")?;
        screenshot(rt, &dir.join("review-resize-after-backpressure.png"))?;
        println!(
            "PASS Review keeps the same live input route and applies the current grid after backpressure"
        );
    }
    if fixture.resize_tuicr {
        prove_tuicr_resize_pressure(rt, dir, &fixture.directory)?;
    }
    rt.update(|s, tx| {
        s.show_command(tx);
        s.show_task(&fixture.claude, tx);
    });
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame.target == fixture.claude && frame.contents().matches('x').count() == 65
        })
    })
    .context("Every existing input should reach the original Claude terminal")?;
    println!(
        "PASS Review switches to the exact latest agent after backpressure and delivers earlier input to the original terminal"
    );
    Ok(())
}

fn prove_tuicr_resize_pressure(rt: &mut Runtime<State>, dir: &Path, fixture: &Path) -> Result<()> {
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "FIRST REVIEW #2")
    })?;
    tap(rt, TUICR_INPUT)?;
    let grid_matches = |s: &State| {
        s.snapshot.review.tuicr_owns_size
            && s.snapshot
                .review
                .tuicr
                .as_ref()
                .and_then(|frame| frame.as_ref().ok())
                .is_some_and(|frame| (frame.columns, frame.height()) == s.review.tuicr_size)
    };
    wait(rt, grid_matches)?;
    crate::proof::prove_echo_before_reply(rt, fixture, "Review tuicr", |s, text| {
        preview_contains(&s.snapshot.review.tuicr, text)
    })?;
    let original = rt.state.review.tuicr_size;
    let visit = rt
        .state
        .review_tuicr_visit()
        .context("Owned tuicr grid and visit")?;
    let fault = hold_review_inputs(rt, fixture, "z")?;
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..5 {
        step(rt);
    }
    ensure!(
        rt.state.review.tuicr_size != original
            && rt.state.notice.starts_with("Action was not sent"),
        "tuicr resize should encounter the full Rex queue"
    );
    std::fs::remove_file(fault)?;
    wait(rt, |s| {
        grid_matches(s)
            && s.review_tuicr_visit().as_ref() == Some(&visit)
            && s.snapshot
                .review
                .tuicr
                .as_ref()
                .and_then(|preview| preview.as_ref().ok())
                .is_some_and(|frame| frame.contents().matches('z').count() == 65)
    })
    .context("The same tuicr preview should apply the new grid while retaining all input")?;
    screenshot(rt, &dir.join("tuicr-resize-after-backpressure.png"))?;
    println!(
        "PASS tuicr keeps the exact grid owner and applies the current size after backpressure"
    );
    Ok(())
}

fn prove_hidden_command_output(
    rt: &mut Runtime<State>,
    dir: &Path,
    command: &Target,
    review: &Target,
) -> Result<()> {
    let contains = |s: &State, text: &str| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| &frame.target == command && frame.contents().contains(text))
    };
    rt.update(|s, tx| s.show_task(command, tx));
    wait(rt, |s| contains(s, "CLAUDE_REVIEW_AGENT"))?;
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review
            .feed()
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/alpha#2")
    })?;
    tap(rt, MINE)?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| &route.target == review)
            && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut client = runtime.block_on(collie::backend::Backend::connect(&socket))?;
    runtime.block_on(client.attach(&command.session))?;
    let pump = |rt: &mut Runtime<State>| {
        rt.update_if(|s, tx| crate::poll(s, 0.0, tx));
        rt.frame(0.0);
    };
    for _ in 0..16 {
        pump(rt);
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = rt.stats.commits;
    for index in 0..24 {
        let marker = format!("BG_FRAME_{index:02}");
        runtime.block_on(client.terminal_call(
            command,
            "write",
            serde_json::json!({"data": format!("\r\n{marker}")}),
        ))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            pump(rt);
            if contains(&rt.state, &marker) {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "Missing live background PTY output {marker}"
            );
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    let commits = rt.stats.commits - before;
    println!("Rune commits while hidden Command received 24 distinct frames: {commits}");
    ensure!(
        commits <= 2
            && rt.state.review.open
            && rt.state.review.selection_key() == Some("sample/alpha#2"),
        "Background PTY output rebuilt or displaced the active Review"
    );
    screenshot(rt, &dir.join("review-while-command-is-streaming.png"))?;
    crate::proof::open_diagnostics(rt)?;
    let frame = rt.state.snapshot.frame.as_ref().context("Command grid")?;
    let columns = frame.columns + 1;
    let rows = frame.height();
    runtime.block_on(client.take_size(command, columns, rows))?;
    runtime.block_on(client.terminal_call(
        command,
        "write",
        serde_json::json!({"data": "\r\nGOT_NEW_GRID"}),
    ))?;
    wait(rt, |s| {
        contains(s, "GOT_NEW_GRID")
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.columns == columns)
    })?;
    let grid = format!("{columns} × {rows}");
    ensure!(
        rt.elements().iter().any(|item| {
            item.text
                .as_deref()
                .is_some_and(|text| text.starts_with(&grid))
        }),
        "A real terminal resize should update the visible connection details"
    );
    tap(rt, "connection-close")?;
    rt.update(|s, tx| s.show_command(tx));
    step(rt);
    ensure!(
        rt.find("terminal-grid").is_some() && contains(&rt.state, "GOT_NEW_GRID"),
        "Returning to Command should show the latest terminal output immediately"
    );
    screenshot(rt, &dir.join("latest-command-output-after-review.png"))?;
    Ok(())
}

fn prove_viewed_files(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let current_count = |rt: &Runtime<State>, count: &str| {
        rt.elements().iter().any(|el| {
            el.key.as_deref() == Some("diff-viewed-count") && el.text.as_deref() == Some(count)
        })
    };
    let changed_file = "src/a small b test.rs";
    let other_file = "src/asset.bin";
    let select_file = |rt: &mut Runtime<State>, path: &str| -> Result<()> {
        let Detail::Diff(diff) = &rt.state.review.detail else {
            anyhow::bail!("Expected native diff for viewed progress");
        };
        let index = diff
            .files
            .iter()
            .position(|file| file.path == path)
            .context("Viewed fixture file")?;
        tap_patch_file(rt, index)?;
        ensure!(
            rt.state.review.file == index,
            "File row did not open its exact patch section"
        );
        Ok(())
    };
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    if mode == "start" {
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| s.review.file().is_some())?;
        select_file(rt, changed_file)?;
        ensure!(
            rt.find("diff-mark-viewed").is_none(),
            "A continuous patch duplicated its file actions above the scroll area"
        );
        let first_action = format!("diff-file-viewed/{}", rt.state.review.file);
        let checkbox = rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(first_action.as_str()))
            .context("The file heading should carry Viewed")?;
        ensure!(
            checkbox.role == "checkbox"
                && checkbox.label.as_deref() == Some("Viewed")
                && checkbox.rect[2] <= 26.0,
            "Viewed should be a compact checkbox, measured {} px",
            checkbox.rect[2]
        );
        wait(rt, |s| !s.review.thread_anchors.is_empty())?;
        let thread_line = rt
            .state
            .review
            .file()
            .and_then(|file| file.lines.iter().position(|line| line.new == Some(3)))
            .context("The fixture should have a thread on new line 3")?;
        rt.update(|s, tx| {
            s.review.highlight = Some(thread_line);
            s.review.reveal(tx);
        });
        step(rt);
        ensure!(rt.find("diff-thread/new/3").is_some());
        crate::proof::return_on(rt, &first_action)?;
        ensure!(
            current_count(rt, "1/5 viewed") && rt.state.review.thread_preview.is_none(),
            "Return on Viewed should mark the file while leaving the highlighted thread closed"
        );
        crate::proof::return_on(rt, &first_action)?;
        ensure!(current_count(rt, "0/5 viewed"));
        crate::proof::return_on(rt, "diff-thread/old/2")?;
        ensure!(
            rt.find("diff-thread-browser/removed-thread").is_some()
                && rt.find("diff-thread-browser/new-thread").is_none(),
            "Return on the old-side marker should open its thread instead of the highlighted new side"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.state.review.thread_preview.is_none());
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        step(rt);
        rt.key(Key::Text("v".into()).into());
        step(rt);
        ensure!(
            current_count(rt, "1/5 viewed"),
            "V should mark the current file"
        );
        tap_patch_option(rt, "diff-file-picker")?;
        rt.paste(other_file);
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        let binary = rt.state.review.file;
        ensure!(rt.state.review.file().is_some_and(|file| file.binary));
        rt.key(Key::Text("p".into()).into());
        step(rt);
        ensure!(
            rt.state.review.file + 1 == binary,
            "Previous file must work immediately after opening a binary patch from the keyboard"
        );
        rt.key(Key::Text("n".into()).into());
        step(rt);
        ensure!(
            rt.state.review.file == binary,
            "Next file must return to the binary patch"
        );
        tap(rt, &format!("diff-file-viewed/{binary}"))?;
        ensure!(
            current_count(rt, "2/5 viewed"),
            "The button should mark a binary file too"
        );
        let viewport = rt.window_viewport();
        rt.set_viewport((1040.0, 640.0), 1.0);
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("review-viewed-checks-laptop.png"))?;
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);

        crate::proof::return_on(rt, "diff-next-unviewed")?;
        ensure!(
            rt.state
                .review
                .file()
                .is_some_and(|file| file.path == "src/café relocated.txt"),
            "Next unviewed should skip the files already marked"
        );
        select_file(rt, "src/removed.txt")?;
        rt.key(Key::Text("u".into()).into());
        step(rt);
        ensure!(
            rt.state
                .review
                .file()
                .is_some_and(|file| file.path == "src/café relocated.txt"),
            "U should wrap around the file list and skip the viewed files"
        );
        tap(rt, MINE)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| {
            s.review.selection_key() == Some("sample/alpha#2") && s.review.file().is_some()
        })?;
        ensure!(
            current_count(rt, "0/5 viewed"),
            "A different PR with identical patch data inherited viewed files"
        );
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| {
            s.review.selection_key() == Some("sample/alpha#1") && s.review.file().is_some()
        })?;
        select_file(rt, changed_file)?;
        ensure!(
            current_count(rt, "2/5 viewed"),
            "Revisiting a PR lost progress"
        );
        screenshot(rt, &dir.join("review-viewed-files.png"))?;
        tap(rt, "review-back")?;
        rt.state.command.close_settings();
        return Ok(());
    }
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#1") && s.review.file().is_some()
    })
    .with_context(|| {
        format!("Opening the bookmarked native patch during viewed proof stage {mode}")
    })?;
    if mode == "reopen" {
        ensure!(
            current_count(rt, "2/5 viewed"),
            "A fresh app lost viewed marks"
        );
    } else {
        ensure!(
            mode == "updated" && current_count(rt, "1/5 viewed"),
            "A changed patch must clear only the changed file's viewed mark"
        );
        select_file(rt, other_file)?;
        let action = format!("diff-file-viewed/{}", rt.state.review.file);
        tap(rt, &action)?;
        ensure!(
            current_count(rt, "0/5 viewed"),
            "Unmarking the unchanged file did not restore its unviewed state"
        );
        println!(
            "PASS viewed progress is PR-specific, survives a restart, and clears for the changed file only"
        );
    }
    Ok(())
}

fn prove_review_link_open(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let command = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap_review_search(rt)?;
    rt.paste("https://github.com.example.test/sample/alpha/pull/17");
    step(rt);
    ensure!(
        rt.find("review-open-reference").is_none(),
        "A different web host should not look like a PR link"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.query.text.is_empty(),
        "Escape did not clear the invalid reference"
    );
    tap_review_search(rt)?;
    rt.paste("https://GitHub.com/Sample/Alpha/pull/17/files?diff=split#diff-abc");
    step(rt);
    ensure!(
        rt.find("review-open-reference").is_some(),
        "The pasted GitHub reference should offer an explicit open action. Search is {:?}",
        rt.state.review.query.text
    );
    screenshot(rt, &dir.join("review-open-pasted-pr.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#17")
            && matches!(&s.review.overview, Some(Ok(result)) if result.key == "sample/alpha#17")
    })?;
    ensure!(
        rt.state.review.selected_pull().is_none() && rt.state.review.query.text.is_empty(),
        "Opening a PR outside the queue should leave the queue filter available for browsing"
    );
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.file().is_some())?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "FIRST REVIEW #17")
    })?;
    ensure!(
        rt.state.snapshot.selected == command,
        "Opening a PR link replaced the selected Command terminal"
    );
    tap_review_search(rt)?;
    rt.paste("Sample/Alpha#2");
    step(rt);
    tap(rt, "review-open-reference")?;
    wait(rt, |s| s.review.selection_key() == Some("sample/alpha#2"))?;
    println!(
        "PASS Review opens verified GitHub references by keyboard or click and supports native diff and tuicr outside the queue"
    );
    Ok(())
}

fn prove_agent_context(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    for (row, marker, path, coordinate, anchor, line_value) in [
        (
            TEAM,
            "CLAUDE_REVIEW_AGENT",
            "src/café relocated.txt",
            "sample/alpha#1",
            "src/café.txt:11 (old)",
            "previous wording",
        ),
        (
            MINE,
            "CODEX_REVIEW_AGENT",
            "src/a small b test.rs",
            "sample/alpha#2",
            "src/a small b test.rs:3 (new)",
            "42",
        ),
    ] {
        tap(rt, row)?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, marker))?;
        let exact = rt
            .state
            .review_agent_route()
            .context("Linked review agent")?
            .target
            .clone();
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| s.review.file().is_some())?;
        let Detail::Diff(diff) = &rt.state.review.detail else {
            anyhow::bail!("Expected native patch")
        };
        let file = diff
            .files
            .iter()
            .position(|file| file.path == path)
            .context("Context fixture file")?;
        tap_patch_file(rt, file)?;
        if row == TEAM {
            tap(rt, "review-agent-toggle")?;
            wait(rt, |s| s.review_agent_route().is_none())?;
            context_line(rt, "diff-old-line/11")?;
            rt.resolve_popup(Some("agent-context"))?;
            step(rt);
        } else {
            rt.update(|s, tx| {
                s.review.highlight = s
                    .review
                    .file()
                    .and_then(|file| file.lines.iter().position(|line| line.new == Some(3)));
                tx.focus(super::diff::SCROLL, true);
            });
            step(rt);
            rt.key(rune::KeyEvent {
                key: Key::Text("?".into()),
                mods: rune::Mods {
                    shift: true,
                    ..Default::default()
                },
            });
            step(rt);
        }
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|visit| visit.target == exact)
        })?;
        let current = rt.state.review_agent_route().context("Reopened agent")?;
        let key = super::agent::input_key(current);
        ensure!(
            rt.elements()
                .iter()
                .any(|element| element.focused && element.key.as_deref() == Some(&key)),
            "Copying line context must focus only the linked Review terminal"
        );
        let url = collie::review::pull_url(coordinate).context("Fixture PR link")?;
        let text = clipboard.text().context("Copied line context")?;
        ensure!(
            text.starts_with(&format!("{url}\n{anchor}\n\n    "))
                && text.trim_end().ends_with(line_value),
            "The clipboard needs the exact PR, side, original filename and code line"
        );
        let gutter = if row == TEAM {
            "diff-old-line/11"
        } else {
            "diff-new-line/3"
        };
        context_line(rt, gutter)?;
        rt.resolve_popup(Some("hunk-context"))?;
        step(rt);
        let hunk = clipboard.text().context("Copied PR hunk context")?;
        ensure!(
            hunk.starts_with(&format!("{url}\n"))
                && if row == TEAM {
                    hunk.contains("src/café.txt → src/café relocated.txt")
                        && hunk.contains("-previous wording\n+current wording")
                } else {
                    hunk.contains("\nsrc/a small b test.rs\n")
                        && hunk.contains("\n-    12\n")
                        && hunk.contains("\n+    42\n")
                        && !hunk.contains("\n+    27\n")
                },
            "Clipboard hunk needs the exact PR, relevant hunk and raw changes: {:?}",
            hunk.as_str()
        );
        ensure!(
            rt.state
                .review_agent_route()
                .is_some_and(|route| route.target == exact)
                && rt
                    .elements()
                    .iter()
                    .any(|element| element.focused && element.key.as_deref() == Some(&key)),
            "Hunk context should retain the exact linked agent target and focus"
        );
        ensure!(
            !preview_contains(&rt.state.snapshot.review.agent, &url),
            "Copying context sent text before the user pasted it"
        );
        rt.paste(&url);
        rt.key(Key::Enter.into());
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, &url))?;
    }
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Expected native patch");
    };
    let file = diff
        .files
        .iter()
        .position(|file| file.path == "src/large.txt")
        .context("Large context fixture file")?;
    tap_patch_file(rt, file)?;
    rt.update(|s, tx| {
        s.review.highlight = s
            .review
            .file()
            .and_then(|file| file.find("ANCHOR: visible deep link near the end"));
        s.review.reveal(tx);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    rt.key(rune::KeyEvent {
        key: Key::Text("!".into()),
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    step(rt);
    let excerpt = clipboard.text().context("Copied hunk excerpt")?;
    ensure!(
        excerpt.contains("earlier hunk rows omitted")
            && excerpt.contains("\n+ANCHOR: visible deep link near the end\n")
            && !excerpt.contains("numbered changed fixture line 00001")
            && excerpt.len() < 9_000,
        "Large hunk context should retain the selected line and explain omissions"
    );
    screenshot(rt, &dir.join("review-copy-context-for-agent.png"))?;
    println!(
        "PASS native PR line and hunk context preserve exact changes and focus Claude or Codex without sending"
    );
    Ok(())
}

fn prove_agent_caret(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    const CONTENT: &str = "review-agent-grid-content";
    let pan = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|entry| entry.key.as_deref() == Some(CONTENT))
            .context("Missing linked terminal grid")
            .map(|entry| entry.scrolled)
    };
    tap_question(rt, question)?;
    wait(rt, |s| {
        s.review.highlight.is_some()
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    ensure!(rt.zoom() == 1.25);
    ensure!(
        rt.find("diff-scroll").is_some() && !super::sizing::agent_beside_patch(&rt.state),
        "The compact test must show the native patch and stacked agent"
    );
    let route = rt
        .state
        .review_agent_route()
        .context("Linked agent")?
        .clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut peer = runtime.block_on(collie::backend::Backend::connect(&socket))?;
    runtime.block_on(peer.take_size(&route.target, 140, 50))?;
    wait(rt, |s| {
        s.snapshot.review.agent.as_ref().is_some_and(|frame| {
            frame.as_ref().is_ok_and(|frame| {
                frame.columns == 140
                    && frame.height() == 50
                    && frame
                        .cursor
                        .is_some_and(|cursor| cursor.x == 133 && cursor.y == 46)
            })
        })
    })
    .context("The real PTY did not position its caret at the far edge")?;
    let input = super::agent::input_key(&route);
    tap(rt, &input)?;
    let [x, y] = pan(rt)?;
    ensure!(
        x < 1.0 && y < 1.0,
        "Focus alone panned the passive viewport"
    );

    rt.key(Key::Text("A".into()).into());
    wait(rt, |s| {
        s.snapshot.review.agent.as_ref().is_some_and(|frame| {
            frame.as_ref().is_ok_and(|frame| {
                frame
                    .cursor
                    .is_some_and(|cursor| cursor.x == 134 && cursor.y == 46)
            })
        })
    })
    .context("The first key did not reach the linked agent")?;
    for _ in 0..8 {
        step(rt);
    }
    let [x, y] = pan(rt)?;
    ensure!(
        x > 100.0 && y > 100.0,
        "Typing left the linked agent caret outside the viewport at pan {x}, {y}. Follow {}, caret {:?}, viewport {:?}, content {:?}",
        rt.state.review.agent_follow_cursor,
        rt.presented("review-agent-caret"),
        rt.presented(&input),
        rt.presented(CONTENT)
    );
    let (pointer_x, pointer_y) = rt.find(&input).context("Missing Review viewport")?;
    let wheel = |dx, dy| {
        rune::WheelEvent::new(dx, dy)
            .at(pointer_x, pointer_y)
            .precise(true)
    };
    let pan_to_origin = |rt: &mut Runtime<State>| {
        rt.wheel_event(wheel(1400.0, 0.0));
        step(rt);
        rt.wheel_event(wheel(0.0, 1500.0).mods(rune::Mods {
            alt: true,
            ..Default::default()
        }));
        for _ in 0..8 {
            step(rt);
        }
    };
    pan_to_origin(rt);
    let [x, y] = pan(rt)?;
    ensure!(
        x < 1.0 && y < 1.0,
        "Manual panning was overridden at {x}, {y}"
    );
    runtime.block_on(peer.event(
        &route.target,
        serde_json::json!({"type": "paste", "payload": {"text": "B"}}),
    ))?;
    wait(rt, |s| preview_contains(&s.snapshot.review.agent, "AB"))?;
    step(rt);
    let [x, y] = pan(rt)?;
    ensure!(
        x < 1.0 && y < 1.0,
        "Peer output overrode manual panning at {x}, {y}"
    );
    rt.key(app_chord('f'));
    step(rt);
    rt.paste("AB");
    wait(rt, |s| {
        s.snapshot
            .review
            .agent
            .as_ref()
            .and_then(|frame| frame.as_ref().ok())
            .and_then(|frame| frame.search.as_ref())
            .and_then(|update| update.result.as_ref().ok())
            .is_some_and(|result| {
                !result.pending && result.highlight.is_some_and(|found| found.start.0 == 133)
            })
    })
    .context("Find should locate the match in the held Review terminal grid")?;
    for _ in 0..12 {
        step(rt);
    }
    let [x, y] = pan(rt)?;
    ensure!(
        x > 100.0 && y > 100.0 && rt.find("terminal-search-match").is_some(),
        "The exact Review terminal match stayed outside the visible grid at pan {x}, {y}"
    );
    crate::proof::visible_controls(rt, &["terminal-search-match"])?;
    let (bounds, _) = rt
        .presented("terminal-search-match")
        .context("Search match geometry")?;
    let cell = rune::text::measure(
        "M",
        &[],
        crate::terminal::style(rt.state.command.terminal_font_size()),
        None,
    )
    .0;
    ensure!(
        bounds[2] >= 2.0 * cell - 0.5,
        "Reveal should include both matching cells"
    );
    screenshot(rt, &dir.join("review-shared-agent-find.png"))?;
    pan_to_origin(rt);
    let [x, y] = pan(rt)?;
    ensure!(
        x < 1.0 && y < 1.0,
        "The same search match should leave deliberate manual panning alone at {x}, {y}"
    );
    rt.key(Key::Enter.into());
    for _ in 0..12 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["terminal-search-match"])
        .context("Return should reveal the only match again after manual panning")?;
    pan_to_origin(rt);
    rt.key(Key::Escape.into());
    step(rt);
    rt.paste("OK");
    wait(rt, |s| preview_contains(&s.snapshot.review.agent, "ABOK"))?;
    for _ in 0..8 {
        step(rt);
    }
    let [x, y] = pan(rt)?;
    ensure!(
        x > 100.0 && y > 100.0,
        "Paste did not reveal the caret at {x}, {y}"
    );
    ensure!(
        rt.elements().iter().any(|entry| {
            entry.key.as_deref() == Some("review-agent-caret")
                && entry.visible[2] >= entry.rect[2] - 0.5
                && entry.visible[3] >= entry.rect[3] - 0.5
        }),
        "The live caret should fit inside the linked viewport on both axes"
    );
    let captured = runtime.block_on(peer.capture(&route.target))?;
    ensure!(
        captured.columns == 140 && captured.rows == 50,
        "The linked agent changed another client's Rex grid"
    );
    screenshot(rt, &dir.join("review-shared-agent-caret.png"))?;
    runtime.block_on(peer.release())?;
    println!(
        "PASS Review reveals offscreen Find matches and the linked agent caret while honoring manual pan and other Rex size ownership"
    );
    Ok(())
}

fn prove_review_clipboard_image(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use image::ImageEncoder;
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let root = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let png = std::fs::read(root.join("clipboard-fixture.png"))?;
    let image = ClipboardImage::from_png(png.clone()).context("Review clipboard image")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_content(ClipboardContent::default().with_image(image));
    let has_path = |frame: Option<&Result<collie::terminal_screen::TerminalFrame, String>>| {
        frame
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|frame| {
                let contents = frame.contents().replace('\n', "");
                contents.contains("collie-image-") && contents.contains(".png")
            })
    };
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    let selected = rt.state.snapshot.selected.clone();
    for (row, marker) in [(TEAM, "CLAUDE_REVIEW_AGENT"), (MINE, "CODEX_REVIEW_AGENT")] {
        tap(rt, row)?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, marker))?;
        let route = rt
            .state
            .review_agent_route()
            .context("Review clipboard agent route")?;
        tap(rt, &super::agent::input_key(route))?;
        rt.key(crate::proof::terminal_control_key('v'));
        wait(rt, |s| has_path(s.snapshot.review.agent.as_ref()))
            .with_context(|| format!("Image path for {marker}. Status: {}", rt.state.notice))?;
    }
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    tap(rt, TUICR_INPUT)?;
    rt.key(app_chord('v'));
    wait(rt, |s| has_path(s.snapshot.review.tuicr.as_ref()))
        .with_context(|| format!("Image path for tuicr. Status: {}", rt.state.notice))?;
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "compact-review-agent")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    let route = rt
        .state
        .review_agent_route()
        .context("Linked phone agent")?;
    let (x, y) = rt
        .find(&super::agent::input_key(route))
        .context("Phone agent terminal")?;
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut jpeg);
    // A 2×1 source whose EXIF orientation displays it rotated clockwise.
    encoder.set_exif_metadata(
        b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
    )?;
    encoder.encode(
        &[200, 40, 10, 40, 80, 220],
        2,
        1,
        image::ExtendedColorType::Rgb8,
    )?;
    for (index, (name, bytes)) in [("Screenshot.png", png), ("Photo.jpeg", jpeg)]
        .into_iter()
        .enumerate()
    {
        let time = index as f64;
        rt.touch(3, rune::TouchPhase::Started, x, y, time);
        rt.frame(time + 0.6);
        rt.touch(3, rune::TouchPhase::Ended, x, y, time + 0.7);
        rt.resolve_popup(Some("attach-image"))
            .context("Holding the phone agent terminal should offer Attach image")?;
        let (kind, options) = rt.file_dialog().context("Open the image picker")?;
        ensure!(
            kind == rune::FileDialogKind::Open
                && rt.file_dialog_handles()
                && options.filters
                    == [(
                        "PNG or JPEG image".into(),
                        vec!["png".into(), "jpg".into(), "jpeg".into()]
                    )]
        );
        rt.resolve_file_dialog_handle(Some(rune::FileHandle::from_bytes(name, bytes)))?;
        wait(rt, |s| {
            s.snapshot.review.agent.as_ref().is_some_and(|frame| {
                frame.as_ref().is_ok_and(|frame| {
                    frame
                        .contents()
                        .replace('\n', "")
                        .matches("collie-image-")
                        .count()
                        == index + 2
                })
            })
        })
        .with_context(|| {
            format!("The picker should paste {name} into the linked agent terminal")
        })?;
    }
    screenshot(rt, &dir.join("review-phone-image-attached.png"))?;
    ensure!(
        rt.state.snapshot.selected == selected,
        "Image paste moved the Command terminal"
    );
    println!(
        "PASS Review pastes host image paths from clipboard and the phone terminal's PNG and JPEG picker"
    );
    Ok(())
}

fn prove_workspace_resume(rt: &mut Runtime<State>, dir: &Path, phase: &str) -> Result<()> {
    use crate::command_ui::{CommandView, navigation::prepare_workspace_restore};

    let connections: [Target; 2] =
        serde_json::from_str(&std::env::var("COLLIE_PHONE_REX_TARGETS")?)?;
    let [claude, codex] = connections;
    let connect = |rt: &mut Runtime<State>, scope: &str, cold_start| {
        let mut remembered = None;
        rt.update(|s, tx| {
            s.show_command(tx);
            remembered = CommandView::restore_connection_state(s, scope.to_owned(), cold_start);
            prepare_workspace_restore(s, true);
            if let Some(target) = &remembered {
                s.open_terminal(target, tx);
            }
        });
        step(rt);
        remembered
    };
    let wait_terminal = |rt: &mut Runtime<State>, target: &Target| {
        wait(rt, |s| {
            s.snapshot.frame.as_ref().is_some_and(|frame| frame.target == *target)
        })
    };
    let wait_pin = |rt: &mut Runtime<State>, target: &Target| {
        wait(rt, |s| {
            s.snapshot.companion.as_ref().is_some_and(|preview| {
                preview.target == *target && preview.output.is_ok()
            })
        })
    };
    const DAY: &str = "2026-01-28";
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    if phase == "save" {
        ensure!(connect(rt, "today-fixture", true).as_ref() == Some(&claude));
        wait_terminal(rt, &claude)?;
        wait_pin(rt, &codex)?;
        tap(rt, "compact-terminal-input")?;
        rt.ime(rune::Ime::Commit("Unsent Claude note".into()));
        step(rt);
        tap(rt, "show-today")?;
        rt.update(|s, _| s.today.read(Some(DAY.to_owned())));
        rt.set_viewport((390.0, 400.0), 1.0);
        step(rt);
        tap(rt, "compact-today-triage")?;
        ensure!(rt.find("today-triage").is_some() && rt.find("today-brief").is_none());
        tap(rt, "compact-today-terminal")?;
        step(rt);
        ensure!(rt.state.today.open && rt.state.compact_today_terminal);
        ensure!(
            connect(rt, "review-fixture", false).is_none(),
            "A new Rex endpoint inherited the other endpoint's last terminal"
        );
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        ensure!(
            rt.find("pinned-terminal").is_none(),
            "A new Rex connection showed another connection's pinned terminal"
        );
        crate::proof::tap_terminal_action(rt, "pin-terminal")?;
        rt.update(|s, tx| s.open_terminal(&codex, tx));
        wait_terminal(rt, &codex)?;
        wait_pin(rt, &claude)?;
        ensure!(rt.state.compact_drafts.get(&codex).is_none_or(|draft| draft.text.is_empty()));
        tap(rt, "show-review")?;
        wait(rt, |s| !s.review.feed().pulls.is_empty())?;
        select_scope(rt, "review-filter/team")?;
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| {
            s.command
                .last_review()
                .is_some_and(|bookmark| bookmark.native)
        })?;
    } else {
        ensure!(connect(rt, "upgrade-fixture", true).as_ref() == Some(&codex));
        ensure!(rt.state.command.last_epic() == Some("upgrade-epic"));
        rt.update(|s, tx| s.open_terminal(&claude, tx));
        wait_terminal(rt, &claude)?;
        ensure!(
            rt.find("pinned-terminal").is_none(),
            "An old pin shared by multiple connections should not be assigned to one"
        );
        ensure!(connect(rt, "unrelated-fixture", false).is_none());
        ensure!(
            !rt.state.today.open && !rt.state.review.open && rt.state.command.last_epic().is_none()
        );
        ensure!(connect(rt, "legacy-today-fixture", false).is_none());
        rt.set_viewport((390.0, 400.0), 1.0);
        wait(rt, |s| s.today.open && !s.compact_today_terminal)?;
        ensure!(
            rt.find("today-brief").is_some() && rt.find("today-triage").is_none(),
            "A saved Today workspace without a reading pane should open Brief"
        );
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        ensure!(connect(rt, "today-fixture", false).as_ref() == Some(&claude));
        wait_terminal(rt, &claude)?;
        ensure!(rt.state.compact_drafts.get(&claude).is_some_and(|draft| draft.text == "Unsent Claude note"));
        ensure!(
            rt.state.today.open
                && rt.state.today.day.as_deref() == Some(DAY)
                && rt.state.compact_today_terminal
                && rt.state.command.last_epic() == Some("legacy-epic"),
            "Today reopened with open={}, day={:?}, terminal={}, saved epic={:?}",
            rt.state.today.open,
            rt.state.today.day,
            rt.state.compact_today_terminal,
            rt.state.command.last_epic()
        );
        screenshot(rt, &dir.join("restored-phone-today-terminal.png"))?;
        rt.set_viewport((390.0, 400.0), 1.0);
        step(rt);
        crate::proof::android_back(rt);
        ensure!(
            rt.state.today.open
                && !rt.state.compact_today_terminal
                && rt.state.today.day.as_deref() == Some(DAY)
                && rt.find("today-triage").is_some()
                && rt.find("today-brief").is_none(),
            "Backing out of Today's restored terminal should return to its last Triage pane"
        );
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        tap(rt, "today-command")?;
        wait_pin(rt, &codex)?;
        screenshot(rt, &dir.join("restored-phone-pinned-terminal.png"))?;
        ensure!(connect(rt, "review-fixture", false).as_ref() == Some(&codex));
        wait_terminal(rt, &codex)?;
        wait(rt, |s| {
            s.review.open
                && s.review.selection_key() == Some("sample/alpha#1")
                && matches!(s.review.detail, Detail::Diff(_))
        })?;
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Detail
                && rt.state.command.last_epic().is_none()
        );
        screenshot(rt, &dir.join("restored-phone-review-patch.png"))?;
        tap(rt, "review-back")?;
        wait_pin(rt, &claude)?;
        println!(
            "PASS a fresh process restores exact Rex terminals, composer drafts, Today, and Review by connection"
        );
    }
    Ok(())
}

fn prove_patch_scroll(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty()).context("Populate the Review fixture")?;
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.file().is_some()).context("Load the native Review patch")?;
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Expected the native patch");
    };
    let large = diff
        .files
        .iter()
        .position(|file| file.path == "src/large.txt")
        .context("Large fixture file")?;
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "compact-review-detail")?;
    rt.update(|s, tx| {
        s.review.set_file(large, tx);
        tx.focus(super::diff::SCROLL, false);
    });
    for _ in 0..24 {
        step(rt);
    }
    wait(rt, |s| {
        s.review.file == large && !s.review.visible_rows.is_empty()
    })
    .context("Align the large file in the phone patch viewport")?;
    let ([left, top, width, height], _) = rt
        .presented(super::diff::SCROLL)
        .context("Patch viewport")?;
    ensure!(height > 260.0);
    let x = left + width / 2.0;
    let y = top + height * 0.8;
    let before = rt.state.review.visible_rows.start;
    rt.check_live_only(false);
    let stats = rt.stats;
    rt.touch(88, rune::TouchPhase::Started, x, y, 0.0);
    rt.frame(1.0 / 60.0);
    for frame in 1..=18 {
        rt.touch(
            88,
            rune::TouchPhase::Moved,
            x,
            y - 12.0 * frame as f32,
            frame as f64 / 60.0,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(88, rune::TouchPhase::Ended, x, y - 216.0, 19.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let rebuilds = rt.stats.rebuilds - stats.rebuilds;
    let remounts = rt.stats.remounts - stats.remounts;
    let after = rt.state.review.visible_rows.start;
    println!(
        "Patch drag advanced from row {before} to {after}, with {rebuilds} view rebuilds and {remounts} virtual remounts"
    );
    ensure!(
        rt.state.review.file == large && after >= before + 4,
        "Touch must move the visible patch rows"
    );
    ensure!(
        rebuilds == 0,
        "A steady touch scroll inside one file should reuse the view"
    );
    screenshot(rt, &dir.join("review-compact-scroll.png"))?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    for _ in 0..4 {
        rt.frame(0.0);
    }
    ensure!(crate::proof::focused(rt, super::diff::SCROLL));
    let before = rt.stats.rebuilds;
    let wrap = rt.state.review.display.wrap_lines;
    let questions = rt.state.review.questions_visible();
    for key in ['w', 's', 'g', 'q'] {
        for _ in 0..5 {
            rt.repeat_key(Key::Text(key.to_string()).into());
            rt.frame(0.0);
        }
    }
    let repeated = rt.stats.rebuilds - before;
    println!("Ignored patch shortcut repeats caused {repeated} view rebuilds");
    ensure!(
        repeated == 0
            && rt.state.review.display.wrap_lines == wrap
            && rt.state.review.questions_visible() == questions,
        "Repeated patch commands must keep the current view and question panel"
    );
    rt.key(Key::Down.into());
    step(rt);
    let first_line = rt.state.review.highlight.context("First keyboard line")?;
    rt.repeat_key(Key::Down.into());
    step(rt);
    ensure!(
        rt.state.review.file == large && rt.state.review.highlight == Some(first_line + 1),
        "Holding an arrow key should still move the line selection"
    );
    rt.key(Key::Text("w".into()).into());
    step(rt);
    ensure!(
        rt.state.review.display.wrap_lines != wrap,
        "A fresh press should still toggle wrapping"
    );
    let questions_shown = |s: &State| s.review.show_agent && s.review.questions_visible();
    let shown = questions_shown(&rt.state);
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(
        questions_shown(&rt.state) != shown,
        "A fresh press should still toggle the question panel"
    );
    Ok(())
}

fn prove_tuicr_touch(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR_TOUCH_READY")
    })?;
    let command = rt.state.snapshot.selected.clone();
    let target = rt.state.review_tuicr_target().context("Ready tuicr")?;
    let trace = Path::new(&std::env::var("REVIEW_FIXTURE")?).join("tuicr-touch-bytes-1");
    let bytes = || std::fs::read(&trace).unwrap_or_default();

    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "compact-review-detail")?;
    let touch = |rt: &mut Runtime<State>, key: &str, time: f64| -> Result<()> {
        let (x, y) = rt
            .find(key)
            .with_context(|| format!("Touch control {key}"))?;
        rt.touch(91, rune::TouchPhase::Started, x, y, time);
        rt.touch(91, rune::TouchPhase::Ended, x, y, time + 0.02);
        step(rt);
        Ok(())
    };
    touch(rt, "tuicr-key/up", 0.0)?;
    let up = b"\x1b[A";
    wait(rt, |_| bytes() == up).context("Touch Up should go to tuicr")?;
    touch(rt, "review-tuicr-compose", 0.1)?;
    touch(rt, "review-tuicr-draft", 0.2)?;
    rt.set_keyboard_inset(240.0);
    step(rt);
    rt.ime(rune::Ime::Commit("レビュー ".into()));
    step(rt);
    ensure!(
        bytes() == up,
        "Composing should leave text on the phone until Paste"
    );
    tap(rt, "compact-review-agent")?;
    tap(rt, "compact-review-detail")?;
    touch(rt, "review-tuicr-draft", 0.3)?;
    rt.ime(rune::Ime::Preedit("続き".into(), None, Vec::new()));
    step(rt);
    crate::proof::visible_controls(
        rt,
        &[
            "review-tuicr-draft",
            "review-tuicr-paste",
            "tuicr-key/enter",
        ],
    )?;
    screenshot(rt, &dir.join("review-phone-tuicr-compose.png"))?;
    touch(rt, "review-tuicr-paste", 0.4)?;
    let mut expected = up.to_vec();
    expected.extend_from_slice("レビュー 続き".as_bytes());
    wait(rt, |_| bytes() == expected).context("Paste should send composed text with no Return")?;
    touch(rt, "tuicr-key/enter", 0.5)?;
    expected.push(b'\r');
    wait(rt, |_| bytes() == expected).context("Only the dedicated Enter key should submit")?;
    ensure!(
        rt.state.snapshot.selected == command && rt.state.review_tuicr_target() == Some(target),
        "Touch input must keep the Command and tuicr routes separate"
    );
    println!(
        "PASS phone tuicr keeps its own draft, pastes composed text, and sends Return separately"
    );
    Ok(())
}

fn prove_review_scrollbar(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    fn visit(rt: &mut Runtime<State>, focus: &str, kind: &str, marker: &str) -> Result<()> {
        let tuicr = kind == "review-tuicr";
        let reading = |s: &State, expected: bool| {
            let terminal = if tuicr {
                &s.snapshot.review.tuicr
            } else {
                &s.snapshot.review.agent
            };
            terminal
                .as_ref()
                .and_then(|frame| frame.as_ref().ok())
                .is_some_and(|frame| {
                    frame.reading_history == expected
                        && (!expected || frame.contents().contains(marker))
                })
        };
        let nodes = rt.elements();
        let track = nodes
            .iter()
            .find(|node| {
                node.key.as_deref().is_some_and(|key| {
                    key.starts_with(&format!("terminal-scrollback/{kind}/"))
                        && !key.ends_with("/thumb")
                })
            })
            .with_context(|| format!("Missing {kind} scrollback bar"))?;
        let key = track.key.as_deref().context("Keyed Review scrollbar")?;
        let [x, y, width, height] = track.rect;
        let x = x + width / 2.0;
        let owns_size = rt.state.snapshot.review.tuicr_owns_size;
        let terminal = rt.state.snapshot.selected.clone();
        rt.pointer_down(x, y + 2.0);
        step(rt);
        rt.pointer_up(x, y + 2.0);
        step(rt);
        wait(rt, |s| reading(s, true))
            .context("Review scrollbar track should reveal its own transcript")?;
        let thumb = rt
            .find(&format!("{key}/thumb"))
            .context("Review scrollbar thumb")?;
        crate::proof::drag_terminal(rt, thumb, (x, y + height - 2.0));
        wait(rt, |s| reading(s, false))
            .context("Review thumb drag should return to live output")?;
        rt.update(|_, tx| tx.focus(key, true));
        step(rt);
        rt.key(Key::Home.into());
        wait(rt, |s| reading(s, true))
            .context("Home should reach the top of the Review terminal")?;
        rt.key(Key::End.into());
        wait(rt, |s| reading(s, false)).context("End should return to live Review output")?;
        rt.key(Key::Escape.into());
        step(rt);
        rt.update(|_, tx| tx.focus(key, true));
        step(rt);
        rt.key(Key::Home.into());
        wait(rt, |s| reading(s, true))?;
        open_preview_menu(rt, focus)?;
        rt.resolve_popup(Some("live"))
            .context("A Review terminal reading history should offer Back to live")?;
        wait(rt, |s| reading(s, false))
            .context("Back to live should return the clicked Review terminal to current output")?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(focus))
                && rt.state.snapshot.selected == terminal
                && rt.state.snapshot.review.tuicr_owns_size == owns_size,
            "Review scrollbar changed the terminal route or Rex size control"
        );
        Ok(())
    }
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    for (row, marker, history) in [
        (TEAM, "CLAUDE_REVIEW_AGENT", "claude history 000"),
        (MINE, "CODEX_REVIEW_AGENT", "codex history 000"),
    ] {
        tap(rt, row)?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, marker))?;
        let route = rt
            .state
            .review_agent_route()
            .context("Linked Review terminal")?;
        let focus = super::agent::input_key(route);
        visit(rt, &focus, "review-agent", history)?;
    }
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    visit(rt, TUICR_INPUT, "review-tuicr", "tuicr history 000")?;
    screenshot(rt, &dir.join("review-terminals-scrollback.png"))?;
    println!(
        "PASS Claude, Codex, and tuicr can return to live from the scrollbar or terminal context menu"
    );
    Ok(())
}

fn prove_recent_positions(rt: &mut Runtime<State>, dir: &Path, stage: &str) -> Result<()> {
    const FIRST: &str = "sample/alpha#1";
    const FIRST_PATH: &str = "src/café relocated.txt";
    const NEXT: &str = "sample/alpha#10";
    const NEXT_PATH: &str = "changes/file-1199.txt";

    let at = |s: &State, key, path, number| {
        s.review.selection_key() == Some(key)
            && s.review.file().is_some_and(|file| {
                file.path == path
                    && s.review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| line.new == Some(number))
            })
    };
    if stage == "save" {
        for (key, path, number) in [(FIRST, FIRST_PATH, 11), (NEXT, NEXT_PATH, 1)] {
            rt.update(|s, tx| {
                s.open_review_pr(key.to_owned(), tx);
                s.focus_review_line(path.to_owned(), Some(number), false, tx);
            });
            wait(rt, |s| at(s, key, path, number))
                .with_context(|| format!("Could not set initial position for {key}"))?;
        }
        rt.update(|s, tx| s.show_command(tx));
        step(rt);
        return Ok(());
    }
    ensure!(stage == "reopen");
    rt.update(|s, tx| s.show_review(tx));
    wait(rt, |s| at(s, NEXT, NEXT_PATH, 1))
        .context("The last review should still re-open on launch")?;
    rt.update(|s, tx| {
        s.open_review_pr(FIRST.to_owned(), tx);
        s.request_review();
    });
    wait(rt, |s| at(s, FIRST, FIRST_PATH, 11))
        .context("The previous PR did not restore its own file and line after restart")?;
    screenshot(rt, &dir.join("review-recent-position.png"))?;
    rt.update(|s, tx| {
        s.focus_review_line("src/a small b test.rs".to_owned(), Some(3), false, tx);
    });
    wait(rt, |s| at(s, FIRST, "src/a small b test.rs", 3))
        .context("An explicit jump should take priority over the saved position")?;
    println!(
        "PASS restarting Collie preserves the independent file and line positions of earlier PRs"
    );
    Ok(())
}

fn prove_review_typing(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let burst = |rt: &mut Runtime<State>, sample: &str| {
        for _ in 0..3 {
            rt.frame(0.0);
        }
        let before = rt.stats.commits;
        for key in sample.chars() {
            rt.key(Key::Text(key.to_string()).into());
            rt.frame(0.0);
        }
        rt.key(Key::Enter.into());
        rt.frame(0.0);
        rt.stats.commits - before
    };
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    let mut commits = Vec::new();
    let mut hover_commits = Vec::new();
    let mut wheel_commits = Vec::new();
    for (row, marker, value) in [
        (TEAM, "CLAUDE_REVIEW_AGENT", "CLAUDE_TYPING"),
        (MINE, "CODEX_REVIEW_AGENT", "CODEX_TYPING"),
    ] {
        tap(rt, row)?;
        wait(rt, |s| {
            s.review_agent_route().is_some() && preview_contains(&s.snapshot.review.agent, marker)
        })?;
        let route = rt
            .state
            .review_agent_route()
            .context("Review typing target")?;
        tap(rt, &super::agent::input_key(route))?;
        commits.push(burst(rt, value));
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, value))?;
        let outside = rt.find("review-detail-title").context("Review heading")?;
        let inside = rt
            .find("review-agent-grid-content")
            .context("Plain agent grid")?;
        rt.check_live_only(false);
        rt.pointer_move(outside.0, outside.1);
        for _ in 0..4 {
            rt.frame(0.0);
        }
        let before = rt.stats.commits;
        for _ in 0..8 {
            for (x, y) in [inside, outside] {
                rt.pointer_move(x, y);
                rt.frame(0.0);
            }
        }
        hover_commits.push(rt.stats.commits - before);
        rt.check_live_only(true);
        wheel_commits.push(crate::proof::fractional_wheel_commits(
            rt,
            "review-agent-grid-content",
        )?);
    }
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    tap(rt, "review-tuicr-input")?;
    wait(rt, |s| s.snapshot.review.tuicr_interactive)?;
    commits.push(burst(rt, "TUICR_TYPING"));
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR_ACK: TUICR_TYPING")
    })?;
    wheel_commits.push(crate::proof::fractional_wheel_commits(
        rt,
        "review-tuicr-input-content",
    )?);
    ensure!(
        commits == [0, 0, 0],
        "Forwarding keys rebuilt the UI before any terminal output was read, commits by pane {commits:?}"
    );
    println!(
        "PASS typing reaches Claude, Codex and tuicr with zero UI rebuilds before the terminal output arrives"
    );
    ensure!(
        wheel_commits == [0, 0, 0] && rt.state.review.tuicr_scroll_points.abs() > 0.0,
        "Fractional wheel deltas should accumulate without rebuilding Review. Commits: {wheel_commits:?}"
    );
    println!("PASS fractional trackpad movement stays live in Claude, Codex and tuicr");
    ensure!(
        hover_commits == [0, 0],
        "Crossing plain terminal text should not rebuild Review. Commits by agent: {hover_commits:?}"
    );
    println!("PASS crossing plain terminal text uses zero view commits");
    if std::env::var_os("COLLIE_TEST_REVIEW_IME").is_some() {
        prove_review_ime(rt, dir)?;
    }
    Ok(())
}

fn prove_review_cursor(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use ghostty_vt::render::CursorVisualStyle::Bar;

    let shape = |rt: &Runtime<State>, grid: &str| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("terminal-cursor-shape")
                && node.path.to_string().contains(grid)
        })
    };
    let has_shape = |rt: &Runtime<State>| shape(rt, "review-agent-grid-content/");
    let tuicr_shape = |rt: &Runtime<State>| shape(rt, "review-tuicr-input-content/");
    let advance = |rt: &mut Runtime<State>, seconds: f64| {
        rt.frame(seconds);
        rt.update_if(crate::terminal::cursor::poll);
        rt.frame(0.0);
    };
    wait(rt, |s| s.snapshot.frame.is_some())?;
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-native")?;
    let blinking = |s: &State, marker: &str| {
        preview_contains(&s.snapshot.review.agent, marker)
            && s.snapshot
                .review
                .agent
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .and_then(|frame| frame.cursor)
                .is_some_and(|cursor| cursor.blinking && cursor.style == Bar)
    };
    wait(rt, |s| blinking(s, "CLAUDE_REVIEW_AGENT"))?;
    rt.window_focus(true);
    tap(rt, "review-agent-input")?;
    let input = super::agent::input_key(
        rt.state
            .review_agent_route()
            .context("Claude Review visit")?,
    );
    ensure!(crate::proof::focused(rt, &input));
    let worker = rt.state.worker.take();
    advance(rt, 0.0);
    ensure!(has_shape(rt));
    screenshot(rt, &dir.join("review-claude-bar-visible.png"))?;
    let anchor = rt
        .presented("review-agent-caret")
        .context("Review agent IME anchor")?;
    advance(rt, 0.56);
    ensure!(
        !has_shape(rt) && rt.presented("review-agent-caret") == Some(anchor),
        "The focused Review caret should blink while retaining its exact IME anchor"
    );
    screenshot(rt, &dir.join("review-claude-bar-hidden.png"))?;
    let mut background = rt.state.snapshot.clone();
    background
        .frame
        .as_mut()
        .context("Command terminal frame")?
        .columns += 1;
    rt.update(|s, tx| {
        crate::apply_rex_snapshot(s, background, tx);
    });
    step(rt);
    ensure!(
        !has_shape(rt),
        "Updating Command's background cursor dimensions should leave the Review blink phase alone"
    );
    rt.state.worker = worker;
    rt.key(Key::Text("x".into()).into());
    step(rt);
    ensure!(
        has_shape(rt),
        "A key accepted by Claude should reveal its cursor immediately"
    );
    advance(rt, 0.38);
    // Finish the first patch before holding the next one. The second
    // answer must arrive while focus belongs to the agent scrollbar.
    wait(rt, |s| !s.review.pending && matches!(s.review.detail, Detail::Diff(_)))?;
    let root = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let gate = root.join("hold-patch-refresh");
    std::fs::write(&gate, b"")?;
    tap(rt, MINE)?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| blinking(s, "CODEX_REVIEW_AGENT"))?;
    tap(rt, "review-agent-input")?;
    let worker = rt.state.worker.take();
    advance(rt, 0.0);
    advance(rt, 0.18);
    ensure!(
        has_shape(rt),
        "A previous visit's wake should leave Codex's fresh cursor visible"
    );
    advance(rt, 0.37);
    ensure!(
        !has_shape(rt),
        "The focused Codex cursor should blink on its own visit"
    );
    rt.state.worker = worker;
    step(rt);
    let route = rt
        .state
        .review_agent_route()
        .context("Codex cursor visit")?;
    let scrollbar = format!("terminal-scrollback/review-agent/{}", route.serial);
    let input = super::agent::input_key(route);
    rt.update(|_, tx| tx.focus_when_shown(&scrollbar, true));
    step(rt);
    ensure!(crate::proof::focused(rt, &scrollbar));
    wait(rt, |s| s.review.pending && root.join("patch-refresh-started").exists())?;
    std::fs::remove_file(gate)?;
    wait(rt, |s| !s.review.pending && matches!(s.review.detail, Detail::Diff(_)))?;
    ensure!(
        crate::proof::focused(rt, &scrollbar),
        "The first patch took the Review terminal scrollbar's focus"
    );
    rt.key(Key::Home.into());
    let history = |s: &State| {
        s.snapshot
            .review
            .agent
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|frame| frame.reading_history)
    };
    wait(rt, history).context("Scroll Codex into its recorded transcript")?;
    rt.update(|_, tx| tx.focus_when_shown(&input, true));
    step(rt);
    let history_shape = has_shape(rt);
    advance(rt, 0.56);
    ensure!(
        has_shape(rt) == history_shape,
        "The historical viewport should stay still"
    );
    rt.update(|_, tx| tx.focus_when_shown(&scrollbar, true));
    step(rt);
    rt.key(Key::End.into());
    wait(rt, |s| !history(s)).context("Return to the live Codex viewport")?;
    rt.update(|_, tx| tx.focus_when_shown(&input, true));
    step(rt);
    ensure!(
        has_shape(rt),
        "Returning live should restart with the cursor visible"
    );

    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        blinking(s, "CLAUDE_REVIEW_AGENT")
            && preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    tap(rt, "review-tuicr-input")?;
    wait(rt, |s| s.snapshot.review.tuicr_interactive)?;
    let worker = rt.state.worker.take();
    advance(rt, 0.0);
    ensure!(has_shape(rt) && tuicr_shape(rt));
    advance(rt, 0.56);
    ensure!(
        !tuicr_shape(rt) && has_shape(rt) && rt.find("review-tuicr-caret").is_some(),
        "Only the focused tuicr bar should blink while both anchors stay available"
    );
    rt.window_focus(false);
    step(rt);
    advance(rt, 0.56);
    ensure!(
        tuicr_shape(rt) && has_shape(rt),
        "An inactive window should keep its cursors steady"
    );
    rt.state.worker = worker;
    println!(
        "PASS the active Review cursor follows Claude, Codex and tuicr without animating passive views"
    );
    Ok(())
}

fn prove_review_ime(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::proof::terminal_ime::{commit, preedit};
    let command = rt.state.snapshot.selected.clone();
    let claude = "CLAUDE_変換";
    let codex = "CODEX_日本語";
    for (row, marker, composed, capture) in [
        (TEAM, "CLAUDE_REVIEW_AGENT", claude, "claude"),
        (MINE, "CODEX_REVIEW_AGENT", codex, "codex"),
    ] {
        tap(rt, row)?;
        wait(rt, |s| {
            s.review_agent_route().is_some() && preview_contains(&s.snapshot.review.agent, marker)
        })?;
        tap(rt, "review-agent-input")?;
        if row == MINE {
            ensure!(rt.find("terminal-ime-preedit").is_none());
            ensure!(commit(rt, "OTHER_AGENT_STALE"));
        }
        ensure!(preedit(rt, "変換中"));
        crate::proof::visible_controls(rt, &["terminal-ime-preedit"])?;
        screenshot(rt, &dir.join(format!("review-{capture}-preedit.png")))?;
        ensure!(commit(rt, composed));
        rt.key(Key::Enter.into());
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, composed))?;
        let other = if row == TEAM { codex } else { claude };
        ensure!(
            !preview_contains(&rt.state.snapshot.review.agent, other)
                && !preview_contains(&rt.state.snapshot.review.agent, "OTHER_AGENT_STALE")
                && !preview_contains(&rt.state.snapshot.review.agent, "変換中")
                && rt.state.snapshot.selected == command
        );
        if row == TEAM {
            ensure!(preedit(rt, "Pending on Claude"));
        }
    }
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })?;
    tap(rt, "review-tuicr-input")?;
    ensure!(preedit(rt, "かな"));
    ensure!(commit(rt, "TUICR_仮名"));
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR_ACK: TUICR_仮名")
    })?;
    println!(
        "PASS composed text stays with the focused Review provider or tuicr and stale text stays out"
    );
    Ok(())
}

fn prove_patch_action_filter(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(key) && node.focused)
    };
    let line = (rt.state.review.file, rt.state.review.highlight);
    let route = rt.state.review_agent_route().cloned();
    let wrap = rt.state.review.display.wrap_lines;
    let footer_path = rt.presented("diff-current-path");
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(focused(rt, "patch-options-query"));
    rt.key(Key::Text("o".into()).into());
    rt.paste("zx-invalid");
    step(rt);
    ensure!(focused(rt, "patch-options-query"));
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.text.as_deref() == Some("No matching patch actions") })
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(focused(rt, "diff-find"));
    rt.key(Key::Text("/".into()).into());
    step(rt);
    rt.paste("wrap lines");
    step(rt);
    crate::proof::visible_controls(
        rt,
        &["patch-options-query", "patch-options-result/diff-wrap"],
    )?;
    ensure!(
        rt.presented("diff-current-path") == footer_path,
        "Filtering actions should leave the current file caption in place"
    );
    screenshot(rt, &dir.join("review-laptop-125-options-filter.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.state.review.display.wrap_lines != wrap);
    tap(rt, "patch-options-result/diff-wrap")?;
    ensure!(
        rt.state.review.display.wrap_lines == wrap && focused(rt, "patch-options-query"),
        "A clicked display action should keep the filter ready for another keyboard query"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, "diff-find")
            && (rt.state.review.file, rt.state.review.highlight) == line
            && rt.state.review_agent_route() == route.as_ref(),
        "Filtering and choosing display actions should preserve the reading position and agent"
    );
    rt.key(Key::Text("/".into()).into());
    step(rt);
    rt.paste("tuicr");
    step(rt);
    crate::proof::visible_controls(rt, &["patch-options-result/review-tuicr"])?;
    rt.key(Key::Escape.into());
    step(rt);
    rt.update(|_, tx| tx.focus_when_shown("patch-options-filter", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt, "patch-options-query"),
        "The Search control must work with Return"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, "patch-options-filter"),
        "Escape must restore the Search control"
    );
    println!(
        "PASS keyboard Patch options filter, no matches, real action, and focus return at 125%"
    );
    Ok(())
}

fn prove_auto_agent_placement(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    use super::{AgentPlacement, sizing::agent_beside_patch};
    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    tap_question(rt, question)?;
    wait(rt, |s| {
        s.review.highlight.is_some()
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    ensure!(rt.state.command.review_agent_placement() == AgentPlacement::Auto);
    step(rt);
    let initial = rt.elements();
    let initial_patch = initial
        .iter()
        .find(|node| node.key.as_deref() == Some("diff-scroll"));
    ensure!(
        !agent_beside_patch(&rt.state)
            && rt.find("diff-files").is_some()
            && initial_patch.is_some_and(|node| node.rect[2] >= 772.0),
        "At laptop width Auto should give the patch 80 columns with the file rail visible. Width {} detail {:?} rail {:?} beside {}",
        rt.state.review.patch_width(),
        initial_patch.map(|node| node.rect),
        rt.find("diff-files"),
        agent_beside_patch(&rt.state),
    );
    screenshot(rt, &dir.join("review-auto-laptop.png"))?;
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        let anchor = (rt.state.review.file, rt.state.review.highlight);
        let agent = rt.state.review_agent_route().cloned();
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("review-laptop-125.png"))?;
        let nodes = rt.elements();
        let title_key = format!("review-title/{TEAM}");
        let badge_key = format!("{TEAM}/agent");
        let box_for = |nodes: &[rune::ElementInfo], key: &str| {
            nodes
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect)
        };
        let title = box_for(&nodes, &title_key).context("Selected PR title")?;
        let badge = box_for(&nodes, &badge_key).context("Linked provider badge")?;
        let focus_status = format!("review-status/{TEAM}/0");
        let secondary_status = format!("review-status/{TEAM}/1");
        let status = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some(&focus_status))
            .context("Compact PR status")?;
        ensure!(
            status.text.as_deref() == Some("Conflict")
                && box_for(&initial, &focus_status)
                    .is_some_and(|wide| status.rect[2] + 1.0 >= wide[2])
                && box_for(&nodes, &secondary_status).is_none()
                && box_for(&initial, &secondary_status).is_some(),
            "The most important status should remain readable beside the provider and author: {:?}",
            status.rect,
        );
        let wide_title = box_for(&initial, &title_key).context("Wide PR title")?;
        let wide_badge = box_for(&initial, &badge_key).context("Wide linked provider badge")?;
        ensure!(
            title[2] >= wide_title[2]
                && badge[1] >= title[1] + title[3]
                && wide_badge[1] < wide_title[1] + wide_title[3],
            "A laptop PR should give its title the first line and keep the provider on the metadata line: {title:?}, {badge:?}, {wide_title:?}, {wide_badge:?}"
        );
        let full_rows = rt
            .elements()
            .into_iter()
            .filter(|node| {
                node.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("review-line-"))
                    && node.rect[3] >= 16.0
                    && node.visible[3] + 0.5 >= node.rect[3]
                    && node.visible[2] > 100.0
            })
            .count();
        ensure!(
            full_rows >= 12,
            "Review should show at least 12 complete patch rows alongside the linked agent at laptop size, found {full_rows}"
        );
        crate::proof::visible_controls(rt, &[&format!("review-question/{question}")])?;
        crate::proof::visible_controls(
            rt,
            &["review-queue-toggle", "review-agent-toggle", "diff-options"],
        )?;
        let panel_bounds = |rt: &Runtime<State>| {
            let elements = rt.elements();
            ["diff-scroll", "review-diff-agent"].map(|key| {
                elements
                    .iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .map(|node| node.rect)
            })
        };
        let reading_bounds = panel_bounds(rt);
        ensure!(
            rt.find("review-tools").is_none(),
            "A loaded patch should keep file and view commands under one options trigger"
        );
        tap(rt, "diff-options")?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| { node.key.as_deref() == Some("diff-options") && node.help.is_none() }),
            "The trigger tooltip must stay out of the open Patch options"
        );
        screenshot(rt, &dir.join("review-laptop-125-options.png"))?;
        ensure!(
            reading_bounds.iter().all(Option::is_some) && panel_bounds(rt) == reading_bounds,
            "Patch options moved the live patch or agent panes: {reading_bounds:?} to {:?}",
            panel_bounds(rt)
        );
        crate::proof::visible_controls(
            rt,
            &[
                "diff-file-picker",
                "diff-find",
                "patch-options-filter",
                "patch-options-navigate",
                "patch-options-display",
                "patch-options-copy",
                "patch-options-review",
                "diff-refresh",
            ],
        )?;
        ensure!(
            rt.find("diff-files-auto").is_none() && rt.find("diff-copy-hunk-context").is_none()
        );
        ensure!(
            (rt.state.review.file, rt.state.review.highlight) == anchor
                && rt.state.review_agent_route() == agent.as_ref(),
            "Scaling Review changed its selected line or live agent route"
        );
        rt.key(Key::End.into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("diff-refresh") && node.focused)
                && (rt.state.review.file, rt.state.review.highlight) == anchor,
            "After a click, End should focus the last patch option without moving the selected line"
        );
        tap(rt, "diff-options")?;
        rt.update(|_, tx| tx.focus("diff-options", true));
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| { node.key.as_deref() == Some("diff-file-picker") && node.focused }),
            "Opening Patch options from the keyboard should focus its first option"
        );
        rt.key(Key::Down.into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("diff-find") && node.focused)
                && (rt.state.review.file, rt.state.review.highlight) == anchor,
            "Down should move to Find in patch without moving the highlighted line"
        );
        screenshot(rt, &dir.join("review-laptop-125-options-keyboard.png"))?;
        prove_patch_action_filter(rt, dir)?;

        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("diff-option-controls").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some("diff-options") && node.focused)
                && panel_bounds(rt) == reading_bounds,
            "Escape should restore focus and leave the highlighted patch geometry in place"
        );
        rt.key(Key::Enter.into());
        step(rt);
        crate::proof::return_on(rt, "patch-options-display")?;
        crate::proof::visible_controls(
            rt,
            &[
                "patch-options-back",
                "diff-files-auto",
                "diff-files-hidden",
                "diff-files-visible",
                "diff-wrap",
            ],
        )?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            crate::proof::focused(rt, "patch-options-display")
                && (rt.state.review.file, rt.state.review.highlight) == anchor
                && panel_bounds(rt) == reading_bounds,
            "Escape from Display should restore its launcher and keep the exact patch in place"
        );
        crate::proof::return_on(rt, "patch-options-display")?;
        for [first, middle, last] in [
            [
                "diff-layout-auto",
                "diff-layout-split",
                "diff-layout-stacked",
            ],
            ["diff-files-auto", "diff-files-hidden", "diff-files-visible"],
            ["diff-agent-auto", "diff-agent-beside", "diff-agent-below"],
        ] {
            rt.update(|_, tx| tx.focus(first, true));
            step(rt);
            for (key, target) in [
                (Key::Left, first),
                (Key::Right, middle),
                (Key::Right, last),
                (Key::Right, last),
                (Key::Left, middle),
            ] {
                rt.key(key.into());
                step(rt);
                ensure!(
                    rt.elements()
                        .iter()
                        .any(|node| { node.key.as_deref() == Some(target) && node.focused })
                        && rt.state.review.display.layout == Layout::Auto
                        && rt.state.review.display.file_rail() == super::FileRail::Auto
                        && rt.state.command.review_agent_placement() == AgentPlacement::Auto,
                    "Left and Right should navigate to {target} without changing the setting"
                );
            }
        }
        screenshot(rt, &dir.join("review-patch-options-horizontal-125.png"))?;
        rt.update(|_, tx| tx.focus("diff-layout-auto", true));
        rt.key(Key::Right.into());
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.state.review.display.layout == Layout::Split
                && rt.find("diff-option-controls").is_none()
                && (rt.state.review.file, rt.state.review.highlight) == anchor
                && rt.state.review_agent_route() == agent.as_ref(),
            "Return should apply the focused layout and keep the live patch and agent"
        );
        tap_patch_option(rt, "diff-layout-auto")?;
        println!("PASS horizontal Patch options navigation respects all three choice rows at 125%");
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("diff-file-picker") && node.focused),
            "O directly opens Patch options without leaving the patch"
        );
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.find("diff-option-controls").is_none()
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some(super::diff::SCROLL) && node.focused
                })
                && (rt.state.review.file, rt.state.review.highlight) == anchor,
            "O should also close Patch options and restore the same patch line"
        );
        for action in [
            None,
            Some("patch-options-display"),
            Some("patch-options-filter"),
        ] {
            rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
            step(rt);
            rt.key(Key::Text("o".into()).into());
            step(rt);
            if let Some(action) = action {
                crate::proof::return_on(rt, action)?;
            }
            rt.key(app_chord('\\'));
            step(rt);
            ensure!(
                rt.find("diff-option-controls").is_none()
                    && rt
                        .presented_focus_key()
                        .is_some_and(super::agent::owns_focus)
                    && rt.state.review_agent_route() == agent.as_ref()
                    && (rt.state.review.file, rt.state.review.highlight) == anchor,
                "Cycling to the linked agent from {action:?} should leave the menu at the same patch line"
            );
        }
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        step(rt);
        rt.key(Key::Text("o".into()).into());
        step(rt);
        rt.key(Key::Down.into());
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find("diff-option-controls").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| { node.key.as_deref() == Some("diff-find-input") && node.focused }),
            "Enter should open and focus the selected Find in patch tool"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("diff-find-input").is_none()
                && rt.find("diff-option-controls").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some(super::diff::SCROLL) && node.focused)
                && (rt.state.review.file, rt.state.review.highlight) == anchor,
            "Escape from Find should return to the originating diff without reopening the menu"
        );
        for (launcher, expected) in [("diff", super::diff::SCROLL), ("button", "diff-options")] {
            if launcher == "diff" {
                rt.key(Key::Text("o".into()).into());
                step(rt);
            } else {
                tap(rt, "diff-options")?;
            }
            rt.key(Key::Enter.into());
            step(rt);
            ensure!(rt.find("diff-file-query").is_some());
            rt.key(Key::Escape.into());
            step(rt);
            ensure!(
                rt.find("diff-option-controls").is_none()
                    && rt
                        .elements()
                        .iter()
                        .any(|node| { node.key.as_deref() == Some(expected) && node.focused })
                    && (rt.state.review.file, rt.state.review.highlight) == anchor,
                "Canceling Go to file should return to its {launcher} origin"
            );
        }
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("o".into()).into());
        step(rt);
        tap_patch_option(rt, "diff-drafts")?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            !super::drafts::open(&rt.state)
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some(super::diff::SCROLL) && node.focused
                }),
            "Canceling Drafts from Patch options should return to the originating diff"
        );
        let target = agent.as_ref().context("Linked agent at 125%")?;
        tap(rt, &super::agent::input_key(target))?;
        rt.paste("NARROW_REVIEW_AGENT_INPUT");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.agent, "NARROW_REVIEW_AGENT_INPUT")
        })?;
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((1492.0, 933.0), 1.0);
        step(rt);
    }
    let linked = rt.state.review_agent_route().cloned();
    let reading = (rt.state.review.file, rt.state.review.highlight);
    let choice = format!("question-option/{question}/0/1");
    let details = format!("review-question-details/{question}");
    ensure!(
        rt.find(&choice).is_none(),
        "Structured questions should start compact in Review"
    );
    tap(rt, &details)?;
    ensure!(
        rt.find(&choice).is_some()
            && rt.state.review_agent_route() == linked.as_ref()
            && (rt.state.review.file, rt.state.review.highlight) == reading,
        "Viewing the agent's recommendation changed the linked terminal or patch anchor",
    );
    ensure!(
        rt.elements().iter().any(|item| {
            item.key.as_deref() == Some(choice.as_str())
                && item.label.as_deref().is_some_and(|label| {
                    label.starts_with("b ") && label.ends_with("· recommended")
                })
        }),
        "Review discarded the agent's recommendation"
    );
    screenshot(rt, &dir.join("review-question-choices.png"))?;
    tap(rt, &details)?;
    ensure!(
        rt.find(&choice).is_none(),
        "Closing details should restore the compact question"
    );
    let file = file_key(rt.state.review.file);
    rt.update(|_, tx| tx.focus(&file, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.key.as_deref() == Some(&file) && node.focused })
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| {
        s.review
            .agent_split
            .viewport()
            .is_some_and(|width| width < 800)
    })?;
    step(rt);
    ensure!(
        rt.find("diff-files").is_none()
            && rt.state.review_agent_route() == linked.as_ref()
            && (rt.state.review.file, rt.state.review.highlight) == reading
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("diff-scroll") && node.rect[2] >= 772.0 && node.focused
            }),
        "At 1040 points Review should move focus from the hidden file rail to the same patch line (reading pane {:.0}pt)",
        rt.state.review.patch_width(),
    );
    rt.key(app_chord('p'));
    step(rt);
    rt.paste("a small b");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs")
    })?;
    rt.key(app_chord('p'));
    step(rt);
    crate::proof::return_on(rt, "diff-pick-hunks")?;
    rt.paste("check ratio");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            rt.state
                .review
                .highlight
                .is_some_and(|i| file.lines[i].text.contains("check_ratio"))
        }) && rt.find("diff-file-picker-dialog").is_none()
            && rt.find("diff-next-unviewed").is_some(),
        "The narrow patch should navigate to files and their hunks and keep viewing controls",
    );
    let narrow = (rt.state.review.file, rt.state.review.highlight);
    screenshot(rt, &dir.join("review-laptop-file-picker-mode.png"))?;
    rt.key(Key::Text("h".into()).into());
    step(rt);
    ensure!(
        rt.find("diff-hunk-focus-exit").is_some()
            && rt.find("diff-next-unviewed").is_none()
            && (rt.state.review.file, rt.state.review.highlight) == narrow
            && rt.state.review_agent_route() == linked.as_ref(),
        "H should isolate the active hunk and preserve its terminal and anchor"
    );
    let selected = rt.state.review.file().context("Focused file")?;
    let range = selected
        .hunk_at(narrow.1.context("Focused hunk line")?)
        .context("Active hunk")?;
    let Detail::Diff(patch) = &rt.state.review.detail else {
        anyhow::bail!("Expected the native patch");
    };
    let stream = super::patch_stream::current(&rt.state.review, patch);
    let (_, rows) = stream.file_section(narrow.0).context("Focused rows")?;
    let expected = selected.row(range.end - 1, rt.state.review.split())
        - selected.row(range.start, rt.state.review.split())
        + 1;
    ensure!(stream.file_count() == 1 && rows.len() == expected);
    crate::proof::laptop_scale(rt, true);
    step(rt);
    crate::proof::visible_controls(rt, &["diff-hunk-focus-exit", "diff-options"])?;
    screenshot(rt, &dir.join("review-focused-hunk-125.png"))?;
    rt.key(app_chord('f'));
    step(rt);
    rt.paste("42");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|entry| entry.text.as_deref() == Some("No matches"))
    );
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("diff-hunk-focus-exit").is_none()
            && rt.find("diff-next-unviewed").is_some()
            && (rt.state.review.file, rt.state.review.highlight) == narrow,
        "Escape should restore the full patch on the same hunk"
    );
    let header = super::diff::diff_key(
        narrow.0,
        rt.state
            .review
            .file()
            .context("Focused file")?
            .row(range.start, rt.state.review.split()),
    );
    context_line(rt, &header)?;
    rt.resolve_popup(Some("focus-hunk"))
        .context("A hunk's context menu should offer focus")?;
    step(rt);
    ensure!(
        rt.find("diff-hunk-focus-exit").is_some()
            && (rt.state.review.file, rt.state.review.highlight) == narrow
            && rt.state.review_agent_route() == linked.as_ref()
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let link = "#collie-review?pr=sample%2Falpha%231&amp;file=src%2Fa%20small%20b%20test.rs&amp;line=18&amp;side=old&amp;text=25";
    context_line(rt, &header)?;
    rt.resolve_popup(Some("copy-hunk-report-link"))?;
    step(rt);
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some(link));
    clipboard.set_text("");
    tap_patch_option(rt, "diff-copy-report-link")?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some(link));
    tap(rt, "diff-hunk-focus-exit")?;
    println!("PASS a hunk header can focus its change and copy an exact report link at 125%");
    crate::proof::laptop_scale(rt, false);
    println!(
        "PASS one focused hunk scopes search without losing the linked agent or reading position"
    );
    rt.set_viewport((1492.0, 933.0), 1.0);
    wait(rt, |s| {
        s.review
            .agent_split
            .viewport()
            .is_some_and(|width| width > 1100)
    })?;
    step(rt);
    ensure!(
        rt.find("diff-files").is_some()
            && (rt.state.review.file, rt.state.review.highlight) == narrow
            && rt.state.review_agent_route() == linked.as_ref(),
        "Widening the patch should bring its file rail back without changing its hunk or terminal",
    );
    tap(rt, "review-back")?;
    tap_question(rt, question)?;
    wait(rt, |s| s.review.highlight.is_some() && !s.review.pending)?;
    println!(
        "PASS narrow Review keeps code width and keyboard file/hunk navigation, then restores the wider rail"
    );
    let route = rt
        .state
        .review_agent_route()
        .cloned()
        .context("Automatic agent layout must retain its target")?;
    let observed_grid = |s: &State| {
        s.snapshot.review.agent.as_ref().and_then(|frame| {
            let frame = frame.as_ref().ok()?;
            Some((frame.columns, frame.height()))
        })
    };
    wait(rt, |s| {
        s.review.agent_size.is_some() && observed_grid(s) == s.review.agent_size
    })?;
    let original_grid = observed_grid(&rt.state);
    let anchor = rt.state.review.highlight;
    tap_patch_option(rt, "diff-files-hidden")?;
    wait(rt, agent_beside_patch)?;
    ensure!(rt.find("diff-files").is_none());
    let input = super::agent::input_key(&route);
    tap(rt, &input)?;

    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| !agent_beside_patch(s))?;
    ensure!(
        rt.find("resize-review-companion").is_some()
            && rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(&input) && node.focused),
        "Auto should preserve focused terminal input when it moves below the patch",
    );
    tap_patch_option(rt, "diff-agent-beside")?;
    wait(rt, agent_beside_patch)?;
    ensure!(rt.state.command.review_agent_placement() == AgentPlacement::Beside);
    tap_patch_option(rt, "diff-agent-below")?;
    wait(rt, |s| !agent_beside_patch(s))?;
    ensure!(rt.state.command.review_agent_placement() == AgentPlacement::Below);

    rt.set_viewport((1728.0, 1000.0), 1.0);
    step(rt);
    ensure!(!agent_beside_patch(&rt.state) && rt.find("resize-review-companion").is_some());
    tap_patch_option(rt, "diff-files-visible")?;
    tap_patch_option(rt, "diff-agent-auto")?;
    wait(rt, agent_beside_patch)?;
    ensure!(
        rt.state.command.review_agent_placement() == AgentPlacement::Auto
            && rt.state.review_agent_route() == Some(&route)
            && rt.state.review.highlight == anchor,
        "Changing agent placement should preserve the exact route and selected line",
    );
    wait(rt, |s| {
        s.review.agent_size.is_some()
            && observed_grid(s) == s.review.agent_size
            && observed_grid(s) != original_grid
    })
    .context("Rex grid should settle at the fitted terminal size")?;
    screenshot(rt, &dir.join("review-agent-auto-wide.png"))?;
    let divider = rt
        .find("resize-review-native-agent")
        .context("Agent divider")?;
    crate::proof::drag_terminal(rt, divider, (divider.0 - 160.0, divider.1));
    wait(rt, |s| {
        !agent_beside_patch(s) && s.command.review_agent_width() >= 490
    })?;
    ensure!(
        rt.state.review_agent_route() == Some(&route) && rt.state.review.highlight == anchor,
        "Making the agent wider should keep the live agent and exact selected line",
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, &input)?;
    rt.paste("AUTO_LAYOUT_READS_SAME_AGENT");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "AUTO_LAYOUT_READS_SAME_AGENT")
    })?;
    println!(
        "PASS automatic patch companion placement, both overrides, exact linked input, and fitted Rex sizing"
    );
    Ok(())
}

fn prove_agent_side(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    use super::sizing::{DEFAULT_AGENT_WIDTH, agent_beside_patch, agent_width};
    let native = |s: &State| {
        s.review
            .file()
            .is_some_and(|file| file.path == "src/large.txt")
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    };
    let saved_width = DEFAULT_AGENT_WIDTH + 62;
    if mode == "reopen" {
        tap(rt, "show-review")?;
        wait(rt, |s| s.review.file().is_some())?;
        ensure!(
            rt.find("review-queue").is_none() && rt.find("review-diff-agent").is_none(),
            "A fresh client reopened Review panes the user hid",
        );
        screenshot(rt, &dir.join("review-reopened-quiet.png"))?;
        tap(rt, "review-queue-toggle")?;
        tap(rt, "review-agent-toggle")?;
        wait(rt, |s| native(s) && agent_beside_patch(s))?;
        ensure!(
            agent_width(&rt.state) == f32::from(saved_width)
                && rt.find("resize-review-native-agent").is_some(),
            "A fresh client lost the native side-layout preference"
        );
        let display = rt.state.review.display;
        ensure!(
            display.layout == Layout::Split
                && display.wrap_lines
                && display.file_rail() == super::FileRail::Hidden
                && display.file_rail_width == Some(302)
                && rt.find("diff-files").is_none(),
            "A fresh client lost the patch layout, wrap, or file rail preference"
        );
        ensure!(
            rt.state.review.sort == super::Sort::Newest
                && rt
                    .elements()
                    .iter()
                    .any(|element| element.text.as_deref() == Some("Newest first")),
            "A fresh client lost the selected Review queue sort"
        );
        tap(rt, "review-agent-toggle")?;
        tap_patch_option(rt, "diff-files-visible")?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("diff-files") && (node.rect[2] - 302.0).abs() < 0.5
            }),
            "Restoring the changed-file rail should use the saved width"
        );
        println!(
            "PASS Review remembers pane visibility, patch display, agent layout, and queue sort after restart"
        );
        return Ok(());
    }
    tap_question(rt, mode)?;
    wait(rt, native)?;
    let route = rt
        .state
        .review_agent_route()
        .context("Native Review agent")?
        .clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut peer = runtime.block_on(collie::backend::Backend::connect(&socket))?;
    let grid = (102, 32);
    runtime.block_on(peer.take_size(&route.target, grid.0, grid.1))?;
    let current_grid = |s: &State| {
        s.snapshot
            .review
            .agent
            .as_ref()
            .and_then(|frame| frame.as_ref().ok())
            .map(|frame| (frame.columns, frame.height()))
    };
    wait(rt, |s| current_grid(s) == Some(grid))
        .context("The other Rex client should hold the shared grid")?;
    ensure!(
        rt.find("diff-options").is_some()
            && rt.find("diff-option-controls").is_none()
            && rt.find("diff-find").is_none()
            && rt.find("diff-file-picker").is_none(),
        "The default patch view should keep navigation in collapsed Patch options"
    );
    rt.set_viewport((1492.0, 933.0), 1.0);
    step(rt);
    let rail_width = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("diff-files"))
            .map(|node| node.rect[2])
    };
    let original = rail_width(rt).context("The wide patch should show changed files")?;
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Expected native patch");
    };
    let anchor_file = rt.state.review.file;
    let changed = diff
        .files
        .iter()
        .position(|file| file.path == "src/café relocated.txt")
        .context("Renamed patch file")?;
    let added = format!("diff-file-added/{anchor_file}");
    let removed = format!("diff-file-removed/{changed}");
    let has_count = |rt: &Runtime<State>, key: &str, value: &str| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(key)
                && node.text.as_deref() == Some(value)
                && node.visible[2] >= node.rect[2] - 1.0
        })
    };
    ensure!(
        has_count(rt, &added, "+24000") && has_count(rt, &removed, "−1"),
        "Wide Review should show exact per-file change counts"
    );
    let renamed_key = file_key(changed);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(renamed_key.as_str())
                && node
                    .label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("src/café relocated.txt, renamed"))
        }),
        "The file rail should announce the full path and rename status"
    );
    tap(rt, &renamed_key)?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("src/café.txt → src/café relocated.txt"))
            && rt.state.review.file == changed,
        "The rename header should preserve both exact paths"
    );
    screenshot(rt, &dir.join("review-readable-rename-paths.png"))?;
    tap(rt, &format!("review-question/{mode}"))?;
    wait(rt, native)?;
    let divider = rt
        .find("resize-review-files")
        .context("Changed-file divider")?;
    let anchor = rt.state.review.highlight;
    crate::proof::drag_terminal(rt, divider, (divider.0 + 68.0, divider.1));
    ensure!(
        rail_width(rt) == Some(original + 68.0)
            && rt.state.review.highlight == anchor
            && rt.state.review_agent_route() == Some(&route),
        "Resizing changed files should keep the exact line and live review agent"
    );
    rt.update(|_, tx| tx.focus("resize-review-files", true));
    step(rt);
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        rail_width(rt) == Some(original + 56.0),
        "The file divider should resize when focused with the keyboard"
    );
    rt.key(Key::Home.into());
    step(rt);
    ensure!(
        rail_width(rt) == Some(original) && rt.state.review.display.file_rail_width.is_none(),
        "Home should restore the automatic file rail width"
    );
    let divider = rt
        .find("resize-review-files")
        .context("Reset file divider")?;
    crate::proof::drag_terminal(rt, divider, (divider.0 + 68.0, divider.1));
    screenshot(rt, &dir.join("review-resized-file-rail.png"))?;
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    tap_patch_option(rt, "diff-agent-beside")?;
    tap(rt, "diff-options")?;
    rt.update(|_, tx| tx.focus("diff-agent-beside", true));
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("diff-option-controls").is_none()
            && rt
                .elements()
                .iter()
                .any(|item| item.key.as_deref() == Some("diff-options") && item.focused),
        "Escape from a patch option should close the disclosure and restore focus"
    );
    wait(rt, agent_beside_patch)?;
    let (x, y) = rt
        .find("resize-review-native-agent")
        .context("Native Review side divider")?;
    crate::proof::drag_terminal(rt, (x, y), (x - 50.0, y));
    wait(rt, |s| {
        agent_width(s) == f32::from(DEFAULT_AGENT_WIDTH + 50)
    })?;
    rt.update(|_, tx| tx.focus("resize-review-native-agent", true));
    step(rt);
    rt.key(Key::Left.into());
    wait(rt, |s| agent_width(s) == f32::from(saved_width))?;
    ensure!(
        rt.find("diff-files").is_none(),
        "Auto should prioritize code when the user keeps an agent beside it",
    );
    tap_patch_option(rt, "diff-files-visible")?;
    ensure!(
        rt.state.review.display.file_rail() == super::FileRail::Visible,
        "File rail override should preserve an explicit visible preference",
    );
    let area = rt.elements();
    let rect = |key: &str| {
        area.iter()
            .find(|el| el.key.as_deref() == Some(key))
            .map(|el| el.rect)
    };
    let patch = rect("diff-scroll").context("Side layout diff")?;
    let files = rect("diff-files").context("Side layout changed files")?;
    let side = rect("review-diff-agent").context("Side layout agent")?;
    let questions = rect("review-agent-questions").context("Side layout questions")?;
    let question = rect(&format!("review-question/{mode}")).context("Exact question action")?;
    ensure!(
        patch[0] + patch[2] <= side[0]
            && patch[2] > 438.0
            && files[0] + files[2] <= patch[0]
            && files[2] < 200.0
            && side[2] == f32::from(saved_width)
            && questions[2] > 280.0
            && questions[3] > 100.0
            && questions[1] + questions[3] <= 840.0
            && question[1] + question[3] <= 840.0,
        "The rendered side layout clipped the patch or questions. Patch {patch:?}, files {files:?}, agent {side:?}, questions {questions:?}, action {question:?}"
    );
    ensure!(
        rt.find(&added).is_none()
            && rt.find(&removed).is_none()
            && rt.find(&file_key(anchor_file)).is_some(),
        "A narrow file rail should preserve the active filename and omit counts"
    );
    screenshot(rt, &dir.join("review-native-agent-beside-patch.png"))?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1500.0, 820.0), 1.0);
    rt.update(|s, tx| {
        crate::command_ui::CommandView::save_review_agent_width(s, 300);
        crate::command_ui::navigation::set_review_handoff(s, route.clone(), tx);
    });
    wait(rt, |s| agent_beside_patch(s) && agent_width(s) == 300.0)?;
    ensure!(
        rt.find("resize-review-native-agent").is_some()
            && rt.elements().iter().any(|item| {
                item.key.as_deref() == Some("review-agent") && item.rect[2] <= 301.0
            }),
        "The test should render the linked terminal in its 300-point side pane"
    );
    crate::proof::visible_controls(
        rt,
        &[
            "review-agent-handoff-ready",
            super::agent::QUESTIONS_TOGGLE,
            "review-open-agent",
        ],
    )?;
    screenshot(rt, &dir.join("review-agent-handoff-beside-125.png"))?;
    ensure!(
        rt.elements().iter().any(|item| {
            item.text.as_deref() == Some("Claude fixture") && item.visible[2] >= 65.0
        }),
        "The receiving agent should stay readable beside Questions, Command, and the send cue"
    );
    rt.update(|s, _| {
        crate::command_ui::navigation::clear_review_handoff(s);
        crate::command_ui::CommandView::save_review_agent_width(s, saved_width);
    });
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((1040.0, 640.0), 1.0);
    wait(rt, |s| !agent_beside_patch(s))?;
    ensure!(
        rt.state.command.review_agent_placement() == super::AgentPlacement::Beside
            && rt.find("resize-review-companion").is_some(),
        "Narrow Review should move the companion below the patch while retaining the preference"
    );
    rt.set_viewport((1360.0, 840.0), 1.0);
    wait(rt, |s| {
        agent_beside_patch(s) && agent_width(s) == f32::from(saved_width)
    })?;
    ensure!(
        rt.state
            .review_agent_route()
            .is_some_and(|visit| visit.target == route.target)
            && current_grid(&rt.state) == Some(grid),
        "Changing the native layout must preserve the exact live agent and shared Rex grid"
    );
    tap(rt, &super::agent::input_key(&route))?;
    rt.paste("SIDE_LAYOUT_SAME_AGENT");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "SIDE_LAYOUT_SAME_AGENT")
    })?;
    tap_patch_option(rt, "diff-layout")?;
    tap_patch_option(rt, "diff-wrap")?;
    tap_patch_option(rt, "diff-files-hidden")?;
    ensure!(
        rt.state.review.display.layout == Layout::Split
            && rt.state.review.display.wrap_lines
            && rt.find("diff-files").is_none()
            && rt.elements().iter().any(|element| {
                element.key.as_deref() == Some("diff-scroll") && element.rect[2] > patch[2] + 120.0
            }),
        "Hiding the changed-file list should give its space to the same patch and agent"
    );
    tap(rt, "review-sort")?;
    tap(rt, "review-sort/newest")?;
    ensure!(
        rt.state.review.sort == super::Sort::Newest
            && rt.state.review.selection_key() == Some("sample/alpha#1"),
        "Changing the queue sort must preserve the selected PR"
    );
    tap(rt, "review-queue-toggle")?;
    tap(rt, "review-agent-toggle")?;
    tap(rt, "review-back")?;
    rt.state.command.close_settings();
    println!(
        "PASS native Review moves the same live agent beside the patch, resizes it and adapts to a narrower window"
    );
    Ok(())
}

fn prove_initial_patch_keeps_focus(rt: &mut Runtime<State>, dir: &Path, kind: &str) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let gate = root.join("hold-patch-refresh");
    let (row, marker) = if kind == "codex" {
        (MINE, "CODEX_REVIEW_AGENT")
    } else {
        (TEAM, "CLAUDE_REVIEW_AGENT")
    };
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap(rt, row)?;
    if kind != "claude" {
        crate::proof::laptop_scale(rt, true);
        rt.set_viewport(
            if kind == "finder" {
                (1040.0, 640.0)
            } else {
                (1280.0, 800.0)
            },
            1.0,
        );
        step(rt);
    }
    if !rt.state.review.show_agent {
        tap(rt, "review-agent-toggle")?;
    }
    wait(rt, |s| {
        s.review_agent_route().is_some() && preview_contains(&s.snapshot.review.agent, marker)
    })?;
    let origin = rt
        .state
        .review_agent_route()
        .context("Original Review companion")?
        .clone();
    let command = rt.state.snapshot.selected.clone();
    let input = super::agent::input_key(&origin);
    std::fs::write(&gate, b"")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        s.review.pending && root.join("patch-refresh-started").is_file()
    })?;
    let focus = if kind == "finder" {
        tap(rt, "show-finder")?;
        rt.paste("patch query");
        step(rt);
        "finder-input"
    } else {
        tap(rt, &input)?;
        rt.paste("REVIEW_INPUT_WITH_PATCH_PENDING");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.agent, "REVIEW_INPUT_WITH_PATCH_PENDING")
        })?;
        input.as_str()
    };
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(key) && node.focused)
    };
    ensure!(
        focused(rt, focus),
        "The pending patch fixture must focus {focus}"
    );
    std::fs::remove_file(gate)?;
    wait(rt, |s| {
        !s.review.pending && matches!(s.review.detail, Detail::Diff(_))
    })?;
    ensure!(
        focused(rt, focus)
            && rt.state.review_agent_route() == Some(&origin)
            && rt.state.snapshot.selected == command,
        "The first patch took keyboard focus away from {focus} when it finished"
    );
    if kind == "finder" {
        rt.key(Key::Text("Z".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("finder-input")
                    && node.text.as_deref() == Some("patch queryZ"))
        );
        rt.key(Key::Escape.into());
        step(rt);
        tap(rt, &input)?;
    }
    rt.paste("REVIEW_INPUT_AFTER_PATCH_READY");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_INPUT_AFTER_PATCH_READY")
    })?;
    screenshot(
        rt,
        &dir.join("review-patch-arrives-beside-active-input.png"),
    )?;
    println!("PASS the first patch loads beside active {kind} input without moving the keyboard");
    Ok(())
}

fn prove_patch_refresh(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("REVIEW_FIXTURE").context("Patch fixture folder")?,
    );
    let patch = root.join("fixture.diff");
    let hold = root.join("hold-patch-refresh");
    let started = root.join("patch-refresh-started");
    let fail = root.join("fail-patch-refresh");
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.file().is_some())?;
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("Expected a patch")
    };
    let file = diff
        .files
        .iter()
        .position(|file| file.path == "src/a small b test.rs")
        .context("Patch refresh file")?;
    let rotate = (file + 1) % diff.files.len();
    let row = file_key(rotate);
    let forced_rail = rt.find(&row).is_none();
    let original_rail = match rt.state.review.display.file_rail() {
        super::FileRail::Auto => "diff-files-auto",
        super::FileRail::Hidden => "diff-files-hidden",
        super::FileRail::Visible => "diff-files-visible",
    };
    if forced_rail {
        tap_patch_option(rt, "diff-files-visible")?;
    }
    ensure!(
        rt.find(&row).is_some(),
        "The test needs a visible second file in the rail"
    );
    rt.update(|_, tx| tx.focus(&row, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&row) && item.focused),
        "Keyboard focus should reach the second changed file"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.file == rotate,
        "Return should open the focused changed file"
    );
    if forced_rail {
        tap_patch_option(rt, original_rail)?;
    }
    tap_patch_file(rt, file)?;
    tap_patch_option(rt, "diff-find")?;
    rt.paste("fn example()");
    rt.key(Key::Enter.into());
    step(rt);
    let has_text = |rt: &Runtime<State>, value: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(value))
    };
    ensure!(
        has_text(rt, "1 of 1"),
        "The first file needs a local search match"
    );
    let jump = |s: &State| {
        s.attention.questions.iter().find_map(|question| {
            question
                .review
                .as_ref()
                .filter(|focus| focus.file == "src/large.txt")
                .map(|_| format!("review-question/{}", question.id))
        })
    };
    wait(rt, |s| {
        jump(s).is_some() && super::questions::for_companion(s).next().is_some()
    })?;
    if !rt.state.review.questions_visible() {
        tap(rt, super::agent::QUESTIONS_TOGGLE)?;
    }
    crate::proof::return_on(
        rt,
        &jump(&rt.state).context("Question linked to a different file")?,
    )?;
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/large.txt" && rt.state.review.highlight.is_some()
        }),
        "Jump to change must select the question's exact file and code"
    );
    ensure!(
        has_text(rt, "↵ Find") && !has_text(rt, "1 matches"),
        "A cross-file jump must clear the previous file's match count without moving the question's highlight"
    );
    screenshot(rt, &dir.join("review-question-search-scope.png"))?;
    let code = (rt.state.review.file, rt.state.review.highlight);
    tap(rt, super::diff::FIND)?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        has_text(rt, "No matches") && (rt.state.review.file, rt.state.review.highlight) == code,
        "A failed search must preserve the agent question's highlighted code in the new file"
    );
    let mut all = app_chord('a');
    all.mods.shift = false;
    rt.key(all);
    rt.key(Key::Backspace.into());
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        has_text(rt, "↵ Find") && (rt.state.review.file, rt.state.review.highlight) == code,
        "Clearing the search should leave the highlighted question's code in place"
    );
    println!(
        "PASS Review question jumps preserve the code target and clear stale per-file search results"
    );
    tap_patch_option(rt, "diff-find")?;
    tap_patch_file(rt, file)?;
    rt.update(|s, tx| {
        let index = s
            .review
            .file()
            .and_then(|file| file.lines.iter().position(|line| line.new == Some(3)));
        s.review.highlight = index;
        s.review.reveal(tx);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    fn highlight(s: &State) -> Option<(u32, &str)> {
        s.review
            .file()
            .and_then(|file| {
                s.review
                    .highlight
                    .and_then(move |index| file.lines.get(index))
            })
            .and_then(|line| Some((line.new?, line.text.trim())))
    }
    wait(rt, |s| {
        s.review.overview.as_ref().is_some_and(|overview| {
            overview
                .as_ref()
                .is_ok_and(|overview| overview.discussion.is_some())
        })
    })?;
    ensure!(
        rt.find("diff-thread/new/3").is_some(),
        "The original discussion must begin on new line 3"
    );
    let thread_count = |rt: &Runtime<State>, index: usize| {
        let key = format!("diff-file-threads/{index}");
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key.as_str()))
            .and_then(|node| node.text)
            .map(|text| text.to_string())
    };
    ensure!(
        thread_count(rt, file).as_deref() == Some("2 threads")
            && thread_count(rt, rotate).is_none(),
        "The changed-file rail should count the two open discussions with verified lines in this file"
    );
    screenshot(rt, &dir.join("review-file-discussion-count.png"))?;
    let opened_thread =
        |rt: &Runtime<State>, id: &str| rt.find(&format!("diff-thread-browser/{id}")).is_some();
    rt.key(Key::Text("]".into()).into());
    step(rt);
    ensure!(
        opened_thread(rt, "new-thread"),
        "The next discussion shortcut should start at the highlighted line"
    );
    rt.key(Key::Text("]".into()).into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/large.txt")
            && opened_thread(rt, "deep-thread")
            && highlight(&rt.state) == Some((23981, "ANCHOR: visible deep link near the end")),
        "Next discussion should find the exact line in the next file"
    );
    crate::proof::visible_controls(rt, &["diff-thread/new/23981"])?;
    screenshot(rt, &dir.join("review-next-discussion-deep-file.png"))?;
    rt.key(Key::Text("]".into()).into());
    step(rt);
    ensure!(
        opened_thread(rt, "removed-thread"),
        "The last discussion should wrap to the first, including deleted lines"
    );
    rt.key(Key::Text("[".into()).into());
    step(rt);
    ensure!(
        opened_thread(rt, "deep-thread"),
        "The previous discussion should wrap from the first to the last"
    );
    tap_patch_option(rt, "diff-prev-discussion")?;
    ensure!(
        opened_thread(rt, "new-thread") && rt.find("diff-option-controls").is_none(),
        "The patch option should open the preceding discussion on its exact side and close the menu"
    );
    tap(rt, "diff-discussion-close")?;
    let revision = rt.state.review.patch_revision;
    ensure!(
        highlight(&rt.state) == Some((3, "42")),
        "Expected the unmodified line"
    );
    rt.key(Key::Text("v".into()).into());
    std::fs::write(&fail, "")?;
    rt.key(Key::Text("g".into()).into());
    wait(rt, |s| {
        s.review
            .message
            .as_deref()
            .is_some_and(|message| message.contains("last loaded patch"))
    })?;
    ensure!(
        highlight(&rt.state) == Some((3, "42")) && rt.state.review.patch_revision == revision,
        "A failed refresh discarded the current patch or moved the reading position"
    );
    std::fs::remove_file(fail)?;

    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| !s.review.pending)?;
    ensure!(
        rt.state.review.patch_revision == revision && highlight(&rt.state) == Some((3, "42")),
        "An unchanged patch should not remount the diff"
    );
    std::fs::copy(root.join("moved-line.diff"), &patch)?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| {
        !s.review.pending && s.review.patch_revision != revision
    })?;
    ensure!(
        highlight(&rt.state) == Some((4, "42")),
        "Refreshing after an insertion should follow the same code line, found {:?}",
        highlight(&rt.state),
    );
    ensure!(
        rt.find("diff-thread/new/4").is_some() && rt.find("diff-thread/new/3").is_none(),
        "A cached discussion marker should follow verified code and leave the old line unmarked"
    );
    ensure!(
        thread_count(rt, file).as_deref() == Some("2 threads"),
        "Moving a verified line should keep its file's discussion count"
    );
    screenshot(rt, &dir.join("review-patch-moved-selection.png"))?;
    tap(rt, "diff-thread/new/4")?;
    ensure!(
        rt.elements().iter().any(|item| item
            .text
            .as_deref()
            .is_some_and(|text| text.contains("Discuss new-thread."))),
        "The moved marker should open the original discussion"
    );
    tap(rt, "diff-discussion-close")?;

    let position = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key))
            .map(|element| element.rect)
    };
    let controls = [super::diff::SCROLL, "diff-options"];
    let stable = controls.map(|key| position(rt, key));
    ensure!(
        stable.iter().all(Option::is_some),
        "Refresh fixture needs visible Review controls"
    );
    std::fs::write(&hold, "")?;
    std::fs::write(
        &patch,
        std::fs::read_to_string(&patch)?.replacen("+    42", "+    43", 1),
    )?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| s.review.pending && started.is_file())?;
    ensure!(
        rt.find("diff-option-controls").is_none()
            && rt.elements().iter().any(|element| {
                element.focused && element.key.as_deref() == Some(super::diff::SCROLL)
            }),
        "Manual refresh should close its menu and return keyboard focus to the patch"
    );
    ensure!(
        controls.map(|key| position(rt, key)) == stable,
        "Refreshing an open patch should keep the code and navigation controls in place"
    );
    ensure!(
        rt.find("diff-refresh-status").is_some(),
        "The saved patch should show it is being refreshed"
    );
    screenshot(rt, &dir.join("review-patch-refreshing.png"))?;
    ensure!(
        highlight(&rt.state) == Some((4, "42")),
        "The previous patch should remain available while refreshing"
    );
    std::fs::remove_file(&hold)?;
    wait(rt, |s| {
        !s.review.pending
            && s.review.file().is_some_and(|file| {
                file.path == "src/a small b test.rs"
                    && file
                        .lines
                        .iter()
                        .any(|line| line.new == Some(4) && line.text.trim() == "43")
            })
    })?;
    ensure!(
        rt.state.review.highlight.is_none()
            && rt.state.review.message.as_deref()
                == Some("Couldn't match the saved line in this patch."),
        "A changed line stays near its reading position without an unverified highlight"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("diff-viewed-count")
                && el.text.as_deref() == Some("0/5 viewed")),
        "Updating this file should clear its local viewed progress immediately"
    );
    ensure!(
        rt.find("diff-thread/new/4").is_none() && rt.find("diff-thread/new/3").is_none(),
        "A discussion should lose its inline marker when its code changes"
    );
    ensure!(
        thread_count(rt, file).as_deref() == Some("1 thread"),
        "The changed-file rail should lose its count for the unverified line"
    );
    screenshot(rt, &dir.join("review-patch-refreshed.png"))?;

    std::fs::remove_file(&started)?;
    std::fs::write(&hold, "")?;
    std::fs::write(
        root.join("earlier-pr-only.diff"),
        "diff --git a/old-only b/old-only\nnew file mode 100644\n@@ -0,0 +1 @@\n+earlier response\n",
    )?;
    tap_patch_option(rt, "diff-refresh")?;
    wait(rt, |s| s.review.pending && started.is_file())?;
    tap(rt, MINE)?;
    tap_review_tool(rt, "review-native")?;
    std::fs::remove_file(hold)?;
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#2")
            && !s.review.pending
            && matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 5)
    })?;
    println!(
        "PASS refreshing a PR patch preserves the reading position, keeps the last successful diff, and ignores replies for an earlier PR"
    );
    crate::proof::laptop_scale(rt, true);
    tap_patch_option(rt, "diff-find")?;
    let elements = rt.elements();
    let named = |key| {
        elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
    };
    let reference =
        named("review-detail-pr-reference").context("Visible PR identity at laptop scale")?;
    let title = named("review-detail-title").context("Visible compact review title")?;
    let action = named("diff-options").context("Compact review actions")?;
    let center = |rect: [f32; 4]| rect[1] + rect[3] * 0.5;
    ensure!(
        reference.text.as_deref() == Some("sample/alpha#2")
            && reference.visible[2] >= reference.rect[2] - 0.5
            && (center(reference.rect) - center(title.rect)).abs() <= 1.0
            && (center(reference.rect) - center(action.rect)).abs() <= 1.0,
        "The active PR should be fully visible alongside its title and actions in a single row"
    );
    let search = named(super::diff::FIND).context("Visible patch search field")?;
    let field = search.rect;
    ensure!(
        search.visible[2] >= 340.0,
        "The patch search field should have room for a full query at 125%, measured {} px",
        search.visible[2]
    );
    crate::proof::visible_controls(
        rt,
        &["diff-find-scope", "diff-find-previous", "diff-find-next"],
    )?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("diff-find-next")
                && node.label.as_deref() == Some("Next match")
        }),
        "Compact match controls need descriptive accessibility labels"
    );
    rt.paste("NO_SUCH_PATCH_LINE_5929");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(super::diff::FIND)
                && node.focused
                && (node.rect[2] - field[2]).abs() < 1.0
        }),
        "The match status should stay in its own slot so a failed search keeps the field width"
    );
    let mut select_query = app_chord('a');
    select_query.mods.shift = false;
    rt.key(select_query);
    let query = "A long normal line of Rust documentation";
    rt.paste(query);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            rt.state
                .review
                .highlight
                .and_then(|row| file.lines.get(row))
                .is_some_and(|line| line.source_text().contains(query))
        }),
        "The wider field should keep the exact matching line selected"
    );
    wait(rt, |s| {
        crate::command_ui::navigation::feedback(s, false).is_none()
    })?;
    screenshot(rt, &dir.join("review-find-laptop-125.png"))?;
    println!(
        "PASS the laptop patch search gives the query room while keeping scope and traversal in view"
    );
    Ok(())
}

fn prove_multiline_quote(rt: &mut Runtime<State>, dir: &Path, file: usize) -> Result<()> {
    let layout = rt.state.review.display.layout;
    rt.update(|s, tx| {
        s.review.display.layout = super::Layout::Stacked;
        s.review.select_file(file, tx);
    });
    step(rt);
    let key = |rt: &Runtime<State>, number, old| {
        let index = rt
            .state
            .review
            .patch_file(file)
            .unwrap()
            .lines
            .iter()
            .position(|line| {
                if old {
                    line.old == Some(number)
                } else {
                    line.new == Some(number)
                }
            })
            .unwrap();
        super::diff::code_text_key(&rt.state.review, file, index, old)
    };
    let points = [key(rt, 1, false), key(rt, 2, true)].map(|key| rt.presented(&key).unwrap().0);
    let [x, y, _, h] = points[0];
    let [other_x, other_y, _, other_h] = points[1];
    rt.pointer_down(x + 14.0, y + h / 2.0);
    step(rt);
    rt.pointer_move(other_x + 53.0, other_y + other_h / 2.0);
    step(rt);
    rt.pointer_up(other_x + 53.0, other_y + other_h / 2.0);
    step(rt);
    let text = rt
        .selected_text()
        .context("A drag across patch rows should select text")?;
    ensure!(
        text.contains("example") && text.contains("12") && text.contains('\n'),
        "Unexpected selected text {text:?}"
    );
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    rt.paste("What happened across these two lines?");
    tap(rt, "review-draft-save")?;
    rt.update(|_, tx| {
        tx.clear_text_selection();
        tx.focus(super::diff::SCROLL, true);
    });
    rt.key(Key::Text("d".into()).into());
    step(rt);
    tap(rt, "review-draft-jump/0")?;
    let marked = |s: &State, number, old, both| {
        let line = s
            .review
            .patch_file(file)
            .unwrap()
            .lines
            .iter()
            .find(|line| {
                if old {
                    line.old == Some(number)
                } else {
                    line.new == Some(number)
                }
            })
            .unwrap();
        s.review
            .code_quote
            .range_on(file, line, old, both)
            .and_then(|range| line.text.get(range))
            .map(str::to_owned)
    };
    ensure!(marked(&rt.state, 1, false, false).is_some_and(|quote| quote.contains("example")));
    ensure!(marked(&rt.state, 2, true, false).is_some_and(|quote| quote.contains("12")));
    ensure!(marked(&rt.state, 2, false, false).is_none());
    screenshot(rt, &dir.join("review-draft-multiline-source.png"))?;
    rt.update(|s, tx| {
        s.review.display.layout = super::Layout::Split;
        s.review.reveal(tx);
    });
    step(rt);
    ensure!(
        marked(&rt.state, 1, true, false).is_none(),
        "Keep the originally selected side in split view"
    );
    ensure!(marked(&rt.state, 2, true, false).is_some());
    screenshot(rt, &dir.join("review-draft-multiline-split-source.png"))?;
    rt.update(super::drafts::list);
    step(rt);
    tap(rt, "review-draft-edit/0")?;
    tap(rt, "review-draft-delete")?;
    tap(rt, "review-draft-close")?;
    rt.update(|s, _| {
        s.review.code_quote.reset();
        s.review.display.layout = layout;
    });
    step(rt);
    println!("PASS saved code quotes restore exact characters on both sides of the patch");
    Ok(())
}

fn prove_long_code_quote(rt: &mut Runtime<State>, dir: &Path, file: usize) -> Result<()> {
    let display = rt.state.review.display;
    rt.update(|s, tx| {
        s.review.display.layout = super::Layout::Stacked;
        s.review.display.wrap_lines = false;
        s.review.select_file(file, tx);
    });
    step(rt);
    let (key, range, quote, left, right) = {
        let (index, line) = rt
            .state
            .review
            .patch_file(file)
            .context("Patch for long quote")?
            .lines
            .iter()
            .enumerate()
            .find(|(_, line)| line.new == Some(2))
            .context("Very long added line")?;
        let body = line.source_text();
        let quote = "line of Rust documentation";
        let start = body
            .rfind(quote)
            .context("Quote near the end of the line")?;
        let end = start + quote.len();
        let width = |end| rune::text::measure(&body[..end], &[], crate::ui::mono(), None).0;
        (
            super::diff::code_text_key(&rt.state.review, file, index, false),
            start..end,
            quote,
            width(start),
            width(end),
        )
    };
    rt.update(|_, tx| {
        tx.focus(super::diff::SCROLL, true);
        tx.scroll_to_x(super::diff::SCROLL, left);
    });
    step(rt);
    rt.update(|_, tx| tx.select_text(&key, range.clone()));
    step(rt);
    ensure!(rt.selected_text().as_deref() == Some(quote));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    rt.paste("Is this wording intentional at the end of the line?");
    tap(rt, "review-draft-save")?;
    rt.update(|_, tx| {
        tx.clear_text_selection();
        tx.scroll_to_x(super::diff::SCROLL, 0.0);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    let code = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(key.as_str()))
            .context("Mounted code line")
    };
    let before = code(rt)?;
    ensure!(
        before.rect[0] + left > before.visible[0] + before.visible[2],
        "The end of the long line should be outside the viewport before the jump"
    );
    rt.key(Key::Text("d".into()).into());
    step(rt);
    tap(rt, "review-draft-jump/0")?;
    let after = code(rt)?;
    ensure!(
        after.rect[0] + left >= after.visible[0] - 1.0
            && after.rect[0] + right <= after.visible[0] + after.visible[2] + 1.0,
        "Go to source left the quote outside the horizontal viewport: line at {:?}, visible {:?}, quote x={left}..{right}",
        after.rect,
        after.visible,
    );
    crate::proof::visible_controls(rt, &[super::drafts::SAVED_CODE_QUOTE])?;
    screenshot(rt, &dir.join("review-long-quote-stacked.png"))?;

    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1150.0, 640.0), 1.0);
    rt.update(|s, tx| {
        s.review.display.layout = super::Layout::Split;
        super::drafts::list(s, tx);
    });
    step(rt);
    tap(rt, "review-draft-jump/0")?;
    ensure!(
        !rt.state.review.display.wrap_lines && rt.state.review.split(),
        "Revealing the quote should preserve the existing split and wrap choices"
    );
    for _ in 0..20 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &[super::drafts::SAVED_CODE_QUOTE])?;
    let pane = rt
        .presented(super::diff::SCROLL)
        .context("Split patch pane")?
        .0;
    let mark = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(super::drafts::SAVED_CODE_QUOTE))
        .context("Exact saved quote in split view")?
        .rect;
    ensure!(
        mark[1] >= pane[1] + 4.0 && mark[1] + mark[3] <= pane[1] + pane[3] - 4.0,
        "The quote must land inside the visible patch and stay there: {mark:?}, {pane:?}"
    );
    screenshot(rt, &dir.join("review-long-quote-split-laptop.png"))?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    rt.update(super::drafts::list);
    step(rt);
    tap(rt, "review-draft-edit/0")?;
    tap(rt, "review-draft-delete")?;
    tap(rt, "review-draft-close")?;
    rt.update(|s, _| {
        s.review.code_quote.reset();
        s.review.display = display;
    });
    step(rt);
    println!(
        "PASS saved code quotes remain visible far across a long line and in clipped split view at laptop scale"
    );
    Ok(())
}

fn prove_find_mark(rt: &mut Runtime<State>, dir: &Path, file: usize) -> Result<()> {
    use super::diff::{FIND, MATCH_MARK, SCROLL, code_text_key};
    let display = rt.state.review.display;
    let highlight = rt.state.review.highlight;
    let viewport = rt.window_viewport();
    rt.update(|s, tx| {
        s.review.display.layout = Layout::Stacked;
        s.review.display.wrap_lines = false;
        s.review.select_file(file, tx);
        tx.scroll_to_x(SCROLL, 0.0);
        tx.focus(SCROLL, true);
    });
    step(rt);
    let (index, line) = rt
        .state
        .review
        .file()
        .context("Find fixture patch")?
        .lines
        .iter()
        .enumerate()
        .find(|(_, line)| line.new == Some(2))
        .context("Long code line for Find")?;
    let start = line
        .text
        .find("Find café checkpoint")
        .context("Far Unicode match marker")?;
    let left = rune::text::measure(&line.text[..start], &[], crate::ui::mono(), None).0;
    let code = code_text_key(&rt.state.review, file, index, false);
    let before = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(&code))
        .context("Long code line before Find")?;
    ensure!(
        before.rect[0] + left > before.visible[0] + before.visible[2],
        "The Unicode phrase should start beyond the horizontal viewport"
    );
    rt.key(crate::proof::app_chord('f'));
    step(rt);
    rt.paste("find CAFÉ checkpoint");
    rt.key(Key::Enter.into());
    for _ in 0..6 {
        step(rt);
    }
    ensure!(rt.state.review.highlight == Some(index) && crate::proof::focused(rt, FIND));
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("1 of 1"))
    );
    crate::proof::visible_controls(rt, &[MATCH_MARK])?;
    screenshot(rt, &dir.join("review-find-unicode-stacked.png"))?;

    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1150.0, 640.0), 1.0);
    rt.update(|s, tx| {
        s.review.display.layout = Layout::Split;
        s.review.reveal(tx);
    });
    for _ in 0..6 {
        step(rt);
    }
    ensure!(rt.state.review.split());
    crate::proof::visible_controls(rt, &[MATCH_MARK])?;
    screenshot(rt, &dir.join("review-find-unicode-split-125.png"))?;

    rt.key(Key::Command('a').into());
    rt.paste("    12");
    rt.key(Key::Enter.into());
    for _ in 0..6 {
        step(rt);
    }
    let patch = rt
        .state
        .review
        .file()
        .context("Find should keep the same file")?;
    let old = rt
        .state
        .review
        .highlight
        .context("Find should select the old side")?;
    ensure!(patch.lines[old].old == Some(2) && patch.lines[old].new.is_none());
    crate::proof::visible_controls(rt, &[MATCH_MARK])?;
    let mark = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some(MATCH_MARK))
        .context("Old-side mark")?
        .rect;
    let pane = rt.presented(SCROLL).context("Split patch viewport")?.0;
    ensure!(
        mark[0] + mark[2] <= pane[0] + pane[2] / 2.0,
        "Find should mark the removed side"
    );
    screenshot(rt, &dir.join("review-find-old-side-125.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.find(MATCH_MARK).is_none() && rt.state.review.highlight == Some(old));
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    rt.update(|s, tx| {
        s.review.display = display;
        s.review.highlight = highlight;
        s.review.reveal(tx);
        tx.scroll_to_x(SCROLL, 0.0);
    });
    for _ in 0..4 {
        step(rt);
    }
    println!(
        "PASS Find reveals the exact Unicode text outside the horizontal viewport and marks the split deletion"
    );
    Ok(())
}

fn prove_draft_notes(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    const NOTE_OLD: &str = "Keep the old behavior as a fallback.";
    const NOTE_NEW: &str = "Check rollback when the writer fails.";
    const NOTE_HUNK: &str = "Why are these threshold changes together?";
    const PATH: &str = "src/a small b test.rs";
    let visible_text = |rt: &Runtime<State>, expected: &str| {
        rt.elements().iter().any(|el| {
            el.text
                .as_deref()
                .is_some_and(|value| value.contains(expected))
        })
    };
    let ready = |s: &State| {
        s.review.selection_key() == Some("sample/alpha#1")
            && s.review.file().is_some_and(|file| file.path == PATH)
    };
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    if mode == "start" {
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| s.review.file().is_some())?;
        let Detail::Diff(diff) = &rt.state.review.detail else {
            anyhow::bail!("Expected a patch")
        };
        let file = diff
            .files
            .iter()
            .position(|file| file.path == PATH)
            .context("Draft proof file")?;
        tap_patch_file(rt, file)?;
        wait(rt, ready)?;
        let options_width = |rt: &Runtime<State>| {
            rt.presented("diff-options")
                .map(|(rect, _)| rect[2])
                .context("Patch options")
        };
        let initial_options_width = options_width(rt)?;

        let (key, range, quote) = {
            let patch = rt
                .state
                .review
                .patch_file(file)
                .context("Selection patch")?;
            let (index, line) = patch
                .lines
                .iter()
                .enumerate()
                .find(|(_, line)| line.new == Some(3))
                .context("Selection line")?;
            let body = line.source_text();
            let start = body.len() - body.trim_start().len();
            let end = body.floor_char_boundary((start + 4).min(body.len()));
            ensure!(end > start);
            (
                super::diff::code_text_key(&rt.state.review, file, index, false),
                start..end,
                body[start..end].to_owned(),
            )
        };
        let select_quote = |rt: &mut Runtime<State>| {
            rt.update(|_, tx| {
                tx.focus(super::diff::SCROLL, true);
                tx.select_text(&key, range.clone());
            });
            step(rt);
        };
        select_quote(rt);
        ensure!(rt.selected_text().as_deref() == Some(quote.as_str()));
        context_line(rt, &key)?;
        rt.resolve_popup(Some("comment-selection"))?;
        step(rt);
        ensure!(visible_text(rt, "Comment on selection") && visible_text(rt, &quote));
        tap(rt, "review-draft-cancel")?;
        select_quote(rt);
        let mut comment = crate::proof::app_chord('m');
        comment.mods.shift = true;
        rt.key(comment);
        step(rt);
        ensure!(
            visible_text(rt, "Comment on selection") && visible_text(rt, &quote),
            "The report comment shortcut should also open the exact selected code"
        );
        rt.paste("What guarantees this value?");
        step(rt);
        rt.pointer_down(12.0, 70.0);
        rt.pointer_up(12.0, 70.0);
        step(rt);
        ensure!(
            rt.find("review-draft-input").is_some(),
            "Clicking outside a note being written must leave the same editor open"
        );
        let mut deferred = false;
        rt.update(|s, tx| {
            deferred = crate::command_ui::CommandView::wait_for_drafts_before_close(s, tx);
        });
        step(rt);
        ensure!(
            deferred
                && rt.find("review-draft-input").is_some()
                && visible_text(rt, "Save or cancel this draft before closing Collie."),
            "Closing Collie after typing a note should leave the composition open and explain why"
        );
        screenshot(rt, &dir.join("review-draft-excerpt.png"))?;
        tap(rt, "review-draft-save")?;
        crate::proof::return_on(rt, "diff-draft-new/3")?;
        ensure!(
            visible_text(rt, "Comment on selection") && visible_text(rt, &quote),
            "Return on the new line marker should open its saved selection"
        );
        ensure!(
            rt.find("review-draft-delete").is_some(),
            "Reopened a blank draft"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("review-draft-overlay").is_none()
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("diff-draft-new/3") && node.focus_visible
                }),
            "Escape should show keyboard focus on the exact draft marker"
        );
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        rt.key(Key::Text("d".into()).into());
        step(rt);
        rt.key(Key::Text("/".into()).into());
        step(rt);
        rt.paste(&quote);
        step(rt);
        tap_draft_action(rt, "review-draft-copy/0")?;
        ensure!(
            clipboard.text().is_some_and(|value| {
                value.contains("What guarantees this value?")
                    && value.contains(&format!("{PATH}:3 (new)"))
                    && value.ends_with(&quote)
            }),
            "Filtering by quote and copying the draft should preserve the source and comment"
        );
        tap(rt, "review-draft-jump/0")?;
        let active_line = rt
            .state
            .review
            .patch_file(file)
            .unwrap()
            .lines
            .iter()
            .find(|line| line.new == Some(3))
            .unwrap();
        ensure!(
            rt.state
                .review
                .code_quote
                .range_on(file, active_line, false, false)
                == Some(range.clone()),
            "Returning to a quote should highlight the exact saved bytes"
        );
        ensure!(
            rt.state
                .review
                .code_quote
                .range_on(file, active_line, true, false)
                .is_none()
        );
        screenshot(rt, &dir.join("review-draft-quote-source.png"))?;
        rt.key(Key::Text("d".into()).into());
        step(rt);
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        tap(rt, "review-draft-close")?;
        prove_multiline_quote(rt, dir, file)?;
        prove_long_code_quote(rt, dir, file)?;
        prove_find_mark(rt, dir, file)?;
        println!(
            "PASS a code selection can be commented on by pointer and keyboard, reopened from its line, found by quote, and copied with source"
        );

        context_line(rt, "diff-old-line/2")?;
        rt.resolve_popup(Some("draft"))?;
        step(rt);
        ensure!(
            visible_text(rt, &format!("{PATH}:2 (old)")),
            "The gutter menu must keep the old line identity"
        );
        rt.paste(NOTE_OLD);
        tap(rt, "review-draft-kind/suggestion")?;
        tap(rt, "review-draft-save")?;
        ensure!(
            rt.find("diff-draft-old/2").is_some(),
            "The deletion needs a draft marker"
        );

        rt.update(|s, tx| {
            s.review.highlight = None;
            tx.focus(super::diff::SCROLL, true);
        });
        step(rt);
        for _ in 0..4 {
            rt.key(Key::Down.into());
        }
        rt.key(Key::Text("c".into()).into());
        step(rt);
        ensure!(
            visible_text(rt, &format!("{PATH}:3 (new)")),
            "C must keep the focused new code line"
        );
        rt.paste(NOTE_NEW);
        tap(rt, "review-draft-kind/issue")?;
        screenshot(rt, &dir.join("review-draft-editor.png"))?;
        tap(rt, "review-draft-save")?;
        ensure!(
            rt.find("diff-draft-new/3").is_some() && rt.find("diff-draft-old/2").is_some(),
            "Both native line sides need independent draft markers"
        );
        let inline = |rt: &Runtime<State>, split: bool| -> Result<()> {
            let nodes = rt.elements();
            let bounds = |key: &str, body: Option<&str>| {
                nodes
                    .iter()
                    .find(|node| {
                        node.key.as_deref() == Some(key)
                            && body.is_none_or(|body| node.text.as_deref() == Some(body))
                            && node.visible[3] >= node.rect[3] - 0.5
                    })
                    .map(|node| node.rect)
                    .with_context(|| format!("Missing visible inline draft content {key}"))
            };
            let old = bounds("diff-inline-draft/old/2", Some(NOTE_OLD))?;
            let new = bounds("diff-inline-draft/new/3", Some(NOTE_NEW))?;
            bounds("diff-inline-draft-kind/old/2", Some("Suggestion · Draft"))?;
            bounds("diff-inline-draft-kind/new/3", Some("Issue · Draft"))?;
            let old_line = bounds("diff-old-line/2", None)?;
            let new_line = bounds("diff-new-line/3", None)?;
            ensure!(
                old[1] >= old_line[1] + old_line[3] && new[1] >= new_line[1] + new_line[3],
                "Draft previews should appear below the code they annotate"
            );
            ensure!(
                if split {
                    old[0] + old[2] < new[0]
                } else {
                    old[0] == new[0]
                },
                "Inline drafts should follow their original side in split and stacked views"
            );
            Ok(())
        };
        let saved_layout = rt.state.review.display.layout;
        for (layout, capture) in [
            (Layout::Stacked, "review-inline-drafts.png"),
            (Layout::Split, "review-inline-drafts-split.png"),
        ] {
            rt.update(|s, tx| {
                s.review.display.layout = layout;
                s.review.reveal(tx);
            });
            step(rt);
            inline(rt, layout == Layout::Split)?;
            screenshot(rt, &dir.join(capture))?;
        }
        rt.update(|s, tx| {
            s.review.display.layout = saved_layout;
            s.review.reveal(tx);
        });
        step(rt);
        ensure!(
            rt.elements().iter().any(|el| el.key.as_deref()
                == Some(&format!("diff-file-drafts/{file}"))
                && el.text.as_deref() == Some("✎2")),
            "The file list should show the total of both draft sides"
        );

        crate::proof::return_on(rt, "diff-draft-old/2")?;
        ensure!(
            visible_text(rt, &format!("{PATH}:2 (old)")),
            "Return on the old line marker should open the old-side draft"
        );
        tap(rt, "review-draft-cancel")?;
        ensure!(
            (options_width(rt)? - initial_options_width).abs() < 1.0,
            "Adding local drafts should keep Patch options the same width"
        );
        tap(rt, "diff-options")?;
        tap(rt, "patch-options-review")?;
        ensure!(
            visible_text(rt, "Local drafts (2)"),
            "The Review group should show the count for Local drafts"
        );
        tap(rt, "diff-drafts")?;
        ensure!(
            visible_text(rt, NOTE_OLD) && visible_text(rt, NOTE_NEW),
            "Draft list should show both notes"
        );
        rt.key(Key::End.into());
        step(rt);
        ensure!(
            rt.find("review-draft-jump/1").is_some(),
            "End should select the last draft"
        );
        rt.key(Key::Home.into());
        step(rt);
        ensure!(rt.find("review-draft-jump/0").is_some());
        let nodes = rt.elements();
        let row = nodes
            .iter()
            .find(|node| node.key.as_deref() == Some("review-draft-row/0"))
            .context("The selected draft row")?;
        let heading = nodes
            .iter()
            .find(|node| {
                node.path.starts_with(&row.path)
                    && node
                        .text
                        .as_deref()
                        .is_some_and(|title| title.starts_with("Issue · "))
            })
            .context("Missing selected issue heading")?;
        let ink = heading.text_color.context("Issue heading ink")?.luminance();
        let surface = row.fill.luminance();
        let contrast = (ink.max(surface) + 0.05) / (ink.min(surface) + 0.05);
        ensure!(
            contrast >= 4.5,
            "Selected issue heading has {contrast:.2}:1 contrast"
        );
        rt.key(Key::End.into());
        step(rt);
        ensure!(rt.find("review-draft-jump/1").is_some());
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.find("review-draft-overlay").is_none()
                && rt.state.review.file().is_some_and(|file| {
                    rt.state
                        .review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| line.old == Some(2))
                }),
            "Source should open the selected old-side draft"
        );
        rt.key(Key::Text("d".into()).into());
        step(rt);
        ensure!(
            rt.find("review-draft-edit/1").is_some() && rt.find("review-draft-edit/0").is_none(),
            "Returning from a source should select that draft, even when it is not the newest"
        );
        screenshot(rt, &dir.join("review-drafts-return-to-source.png"))?;
        rt.key(Key::Up.into());
        step(rt);
        ensure!(rt.find("review-draft-filter").is_none());
        tap(rt, "review-draft-filter-toggle")?;
        ensure!(rt.find("review-draft-filter").is_some());
        let highlighted = |rt: &Runtime<State>| {
            crate::proof::search_highlight(rt, "review-draft-filter", "review-draft-list")
        };
        ensure!(highlighted(rt)?.as_deref() == Some("review-draft-row/0"));
        rt.key(Key::Down.into());
        step(rt);
        ensure!(highlighted(rt)?.as_deref() == Some("review-draft-row/1"));
        rt.paste("Rollback src/a");
        step(rt);
        let listed = |rt: &Runtime<State>, body: &str| {
            rt.elements().iter().any(|el| {
                el.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("review-draft-body/"))
                    && el.text.as_deref() == Some(body)
            })
        };
        ensure!(
            listed(rt, NOTE_NEW) && !listed(rt, NOTE_OLD),
            "Filtering should match both the note text and the file path"
        );
        crate::proof::return_on(rt, "review-draft-edit/0")?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("review-draft-filter").is_some()
                && listed(rt, NOTE_NEW)
                && !listed(rt, NOTE_OLD)
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("review-draft-list") && node.focus_visible
                }),
            "Escape from the editor should keep the filter and show focus in the draft list"
        );
        crate::proof::laptop_scale(rt, true);
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
        crate::proof::visible_controls(
            rt,
            &[
                "review-draft-filter",
                "review-draft-filter-toggle",
                "review-draft-edit/0",
                "review-draft-jump/0",
                "review-draft-more",
                "review-draft-close",
            ],
        )?;
        ensure!(
            rt.find("review-draft-copy/0").is_none()
                && rt.find("review-draft-copy-all").is_none()
                && rt.find("review-draft-delete-all").is_none(),
            "The filtered list should leave only source, edit, and its More action"
        );
        screenshot(rt, &dir.join("review-drafts-filter-laptop-125.png"))?;
        crate::proof::return_on(rt, "review-draft-more")?;
        ensure!(
            crate::proof::focused(rt, "review-draft-more-back")
                && visible_text(rt, "Selected draft")
                && visible_text(rt, "This review"),
            "More should group selected and review-wide actions with Back focused"
        );
        screenshot(rt, &dir.join("review-drafts-actions-laptop-125.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            crate::proof::focused(rt, "review-draft-more")
                && listed(rt, NOTE_NEW)
                && !listed(rt, NOTE_OLD),
            "Escape should restore More, the filter, and the selected draft"
        );
        tap_draft_action(rt, "review-draft-copy-all")?;
        ensure!(
            clipboard
                .text()
                .is_some_and(|text| text.contains(NOTE_NEW) && text.contains(NOTE_OLD)),
            "Copy all in this review includes filtered-out drafts"
        );
        tap_draft_action(rt, "review-draft-delete-all")?;
        ensure!(
            crate::proof::focused(rt, "review-draft-delete-all-keep")
                && visible_text(rt, "Delete 1 draft"),
            "Deleting the filtered list should confirm one draft and focus Keep"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            crate::proof::focused(rt, "review-draft-delete-all"),
            "Escape should return from the confirmation to its action"
        );
        crate::proof::return_on(rt, "review-draft-delete-all")?;
        rt.update(|s, _| s.review.draft_revision = s.review.draft_revision.wrapping_add(1));
        step(rt);
        let accessibility = rt.accessibility_json();
        ensure!(
            visible_text(
                rt,
                "The draft list changed. Return to drafts to review the current selection."
            ) && crate::proof::accessibility_node(
                &accessibility,
                "review-draft-delete-all-confirm"
            )
            .is_some_and(|node| node["states"]
                .as_array()
                .is_some_and(|states| { states.iter().any(|state| state == "disabled") })),
            "A changed draft list should disable the earlier bulk confirmation"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(crate::proof::focused(rt, "review-draft-more-back"));
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(listed(rt, NOTE_NEW) && !listed(rt, NOTE_OLD));
        crate::proof::return_on(rt, "review-draft-more")?;
        crate::proof::return_on(rt, "review-draft-delete-all")?;
        crate::proof::return_on(rt, "review-draft-delete-all-confirm")?;
        ensure!(
            visible_text(rt, "No drafts match.") && rt.find("review-draft-undo-delete").is_some(),
            "The bulk action should remove only the shown draft"
        );
        crate::proof::return_on(rt, "review-draft-undo-delete")?;
        let accessibility = rt.accessibility_json();
        ensure!(
            crate::proof::focused(rt, "review-draft-list")
                && crate::proof::accessibility_node(&accessibility, "review-draft-list")
                    .is_some_and(|node| node["activeDescendant"] == "review-draft-row/0")
                && listed(rt, NOTE_NEW)
                && !listed(rt, NOTE_OLD),
            "Undo should restore the exact draft, active filter, and list focus"
        );
        rt.set_viewport((1360.0, 840.0), 1.0);
        crate::proof::laptop_scale(rt, false);
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find("review-draft-overlay").is_none()
                && rt.state.review.file().is_some_and(|file| {
                    rt.state
                        .review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| line.new == Some(3))
                }),
            "Enter should open the filtered draft on its exact line"
        );
        tap_patch_option(rt, "diff-drafts")?;
        ensure!(
            rt.find("review-draft-filter").is_some()
                && listed(rt, NOTE_NEW)
                && !listed(rt, NOTE_OLD)
                && rt.find("review-draft-edit/0").is_some(),
            "Returning from the source should restore the filter and select its matching draft"
        );
        rt.key(Key::Text("/".into()).into());
        step(rt);
        rt.key(crate::proof::app_chord('a'));
        rt.paste("no matching draft");
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(visible_text(rt, "No drafts match.") && highlighted(rt)?.is_none());
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("review-draft-filter").is_none()
                && listed(rt, NOTE_NEW)
                && listed(rt, NOTE_OLD),
            "Escape should clear the filter and keep the drafts open"
        );
        tap(rt, "review-draft-filter-toggle")?;
        rt.paste("Rollback");
        step(rt);
        ensure!(listed(rt, NOTE_NEW) && !listed(rt, NOTE_OLD));
        tap(rt, "review-draft-filter-toggle")?;
        ensure!(
            rt.find("review-draft-filter").is_none()
                && listed(rt, NOTE_NEW)
                && listed(rt, NOTE_OLD),
            "Clear filter should restore the list and close the filter field"
        );
        rt.key(Key::Escape.into());
        step(rt);
        tap_patch_option(rt, "diff-drafts")?;
        ensure!(
            rt.find("review-draft-filter").is_none()
                && listed(rt, NOTE_NEW)
                && listed(rt, NOTE_OLD),
            "The filter should stay cleared after closing and reopening drafts"
        );
        tap_draft_action(rt, "review-draft-copy-all")?;
        let together = clipboard
            .text()
            .context("Copy all did not produce a review summary")?;
        ensure!(
            together.starts_with("# Review drafts for sample/alpha#1")
                && together.contains(&format!("Suggestion · {PATH}:2 (old)\n\n{NOTE_OLD}"))
                && together.contains(&format!("Issue · {PATH}:3 (new)\n\n{NOTE_NEW}"))
                && !together.contains("Earlier patch"),
            "The summary must copy both scoped notes with their exact line sides",
        );
        tap_draft_action(rt, "review-draft-copy/0")?;
        ensure!(
            clipboard.text().as_deref().map(String::as_str)
                == Some(&format!("Issue · {PATH}:3 (new)\n\n{NOTE_NEW}")),
            "Copy needs the draft's exact line and text"
        );
        tap(rt, "review-draft-row/1")?;
        ensure!(
            rt.find("review-draft-jump/1").is_some() && rt.find("review-draft-jump/0").is_none(),
            "Only show the selected draft's actions"
        );
        rt.key(Key::Text("e".into()).into());
        step(rt);
        ensure!(rt.find("review-draft-input").is_some());
        tap(rt, "review-draft-cancel")?;
        rt.key(Key::Text("y".into()).into());
        step(rt);
        ensure!(
            clipboard.text().as_deref().map(String::as_str)
                == Some(format!("Suggestion · {PATH}:2 (old)\n\n{NOTE_OLD}").as_str())
        );
        screenshot(rt, &dir.join("review-draft-selected-actions.png"))?;
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.state
                .review
                .file()
                .and_then(|file| rt
                    .state
                    .review
                    .highlight
                    .and_then(|line| file.lines.get(line)))
                .is_some_and(|line| line.old == Some(2) && line.new.is_none()),
            "Jump did not focus the exact removed line"
        );

        tap(rt, MINE)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| {
            s.review.selection_key() == Some("sample/alpha#2") && s.review.file().is_some()
        })?;
        tap_patch_option(rt, "diff-drafts")?;
        ensure!(
            !visible_text(rt, NOTE_NEW) && rt.find("review-draft-edit/0").is_none(),
            "An identical patch in another PR inherited draft notes"
        );
        tap(rt, "review-draft-close")?;
        tap(rt, TEAM)?;
        tap_review_tool(rt, "review-native")?;
        wait(rt, ready)?;
        tap(rt, "review-back")?;
        rt.state.command.close_settings();
        return Ok(());
    }

    wait(rt, ready).with_context(|| {
        format!("Opening the bookmarked native patch during draft stage {mode}")
    })?;
    if mode == "updated" {
        ensure!(
            rt.find("diff-inline-draft/old/2").is_none()
                && rt.find("diff-inline-draft/new/3").is_none(),
            "Drafts from an earlier patch must not appear next to unrelated code"
        );
    }
    tap_patch_option(rt, "diff-drafts")?;
    ensure!(
        visible_text(rt, NOTE_OLD)
            && visible_text(rt, NOTE_NEW)
            && visible_text(rt, &format!("Suggestion · {PATH}:2 (old)"))
            && visible_text(rt, &format!("Issue · {PATH}:3 (new)")),
        "Restart or patch update lost saved draft text or type"
    );
    if mode == "reopen" {
        ensure!(rt.find("review-draft-jump/0").is_some());
        rt.key(Key::Down.into());
        step(rt);
        ensure!(
            rt.find("review-draft-jump/1").is_some(),
            "Unchanged draft anchors must still be navigable"
        );
        tap(rt, "review-draft-close")?;
        rt.update(|s, tx| {
            s.review.highlight = s.review.file().and_then(|file| file.hunks.first().copied());
            s.review.reveal(tx);
            tx.focus_when_shown(super::diff::SCROLL, true);
        });
        rt.key(Key::Text("a".into()).into());
        step(rt);
        rt.paste(NOTE_HUNK);
        tap(rt, "review-draft-save")?;
        let hunk = rt.state.review.highlight.context("Saved hunk")?;
        crate::proof::return_on(rt, &format!("diff-draft-hunk/{hunk}"))?;
        ensure!(
            visible_text(rt, NOTE_HUNK) && rt.find("review-draft-delete").is_some(),
            "Return on the hunk marker should open its saved question"
        );
        tap(rt, "review-draft-cancel")?;
        rt.state.command.close_settings();
    } else if mode == "shifted" {
        ensure!(
            visible_text(rt, NOTE_HUNK) && rt.find("review-draft-find-hunk/0").is_some(),
            "The earlier hunk should remain reachable after its line numbers change",
        );
        tap_draft_action(rt, "review-draft-copy/0")?;
        ensure!(
            clipboard.text().is_some_and(|value| {
                value.contains(NOTE_HUNK)
                    && value.contains("@@ -1,5 +1,6 @@")
                    && value.contains("+    42")
                    && !value.contains("@@ -6,5 +6,6 @@")
            }),
            "A draft copied after restart should include the original question and its recorded hunk"
        );
        tap(rt, "review-draft-row/0")?;
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find("review-draft-overlay").is_none()
                && rt.state.review.file().is_some_and(|file| {
                    rt.state.review.highlight == file.hunks.first().copied()
                })
                && rt
                    .state
                    .review
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("Matching hunk"))
                && rt.find("diff-draft-hunk/0").is_none(),
            "Enter should reveal only the matching hunk and keep the old anchor",
        );
        tap_patch_option(rt, "diff-drafts")?;
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        println!("PASS a hunk question reopens the same edits after the hunk moves");
        ensure!(rt.find("review-draft-find-line/0").is_some());
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find("review-draft-overlay").is_none()
                && rt.state.review.file().is_some_and(|file| {
                    rt.state
                        .review
                        .highlight
                        .and_then(|row| file.lines.get(row))
                        .is_some_and(|line| line.new == Some(8) && line.source_text() == "    42")
                })
                && rt.find("diff-inline-draft/new/8").is_none(),
            "Enter should find the unique matching line without reattaching the draft",
        );
        screenshot(rt, &dir.join("review-draft-current-matching-line.png"))?;
        tap_patch_option(rt, "diff-drafts")?;
        ensure!(visible_text(rt, &format!("Issue · {PATH}:3 (new)")));
        tap(rt, "review-draft-close")?;
        tap(rt, "review-back")?;
        rt.state.command.close_settings();
        println!(
            "PASS a saved draft finds its unique moved code by keyboard and keeps the original anchor"
        );
    } else if mode == "updated" {
        ensure!(
            visible_text(rt, "Earlier patch") && rt.find("review-draft-jump/0").is_none(),
            "Drafts on an earlier patch must remain available without jumping to an unrelated line"
        );
        tap(rt, "review-draft-find-line/0")?;
        ensure!(
            rt.find("review-draft-overlay").is_some()
                && visible_text(rt, "No unique match for this line in the current patch."),
            "The find action must leave a changed line's draft open and explain the missing match",
        );
        tap_draft_action(rt, "review-draft-copy-all")?;
        ensure!(
            clipboard
                .text()
                .is_some_and(|value| value.matches("Earlier patch").count() == 2)
        );
        screenshot(rt, &dir.join("review-drafts-earlier-patch.png"))?;
        tap(rt, "review-draft-close")?;
        rt.update(|s, tx| {
            s.review.highlight = None;
            tx.focus(super::diff::SCROLL, true);
        });
        step(rt);
        for _ in 0..4 {
            rt.key(Key::Down.into());
        }
        step(rt);
        tap_patch_option(rt, "diff-drafts")?;
        tap_draft_action(rt, "review-draft-move/0")?;
        ensure!(
            visible_text(rt, &format!("New location · {PATH}:3 (new)"))
                && visible_text(rt, "43")
                && visible_text(rt, NOTE_NEW),
            "A move must preview the current line and the original note",
        );
        screenshot(rt, &dir.join("review-draft-move.png"))?;
        tap(rt, "review-draft-move-cancel")?;
        ensure!(rt.find("review-draft-jump/0").is_none());
        tap_draft_action(rt, "review-draft-move/0")?;
        tap(rt, "review-draft-move-confirm")?;
        ensure!(rt.find("review-draft-jump/0").is_some());
        tap(rt, "review-draft-row/1")?;
        ensure!(
            rt.find("review-draft-jump/1").is_none() && rt.find("review-draft-move/1").is_none(),
            "Reattaching should preserve the unrelated earlier note and protect an occupied line",
        );
        tap(rt, "review-draft-close")?;
        ensure!(rt.find("diff-draft-new/3").is_some());
        ensure!(
            visible_text(rt, "Issue · Draft"),
            "Moving the draft lost its type"
        );
        tap(rt, "review-back")?;
        rt.state.command.close_settings();
    } else {
        ensure!(mode == "moved" && rt.find("review-draft-jump/0").is_some());
        tap(rt, "review-draft-close")?;
        rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
        step(rt);
        rt.key(Key::Down.into());
        step(rt);
        tap(rt, "diff-draft-new/3")?;
        ensure!(visible_text(rt, &format!("{PATH}:3 (new)")));
        tap(rt, "review-draft-delete")?;
        ensure!(
            rt.find("diff-draft-new/3").is_none()
                && rt.find("diff-inline-draft/new/3").is_none()
                && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some(super::diff::SCROLL) && node.focused
                })
                && rt.state.review.file().is_some_and(|file| {
                    rt.state
                        .review
                        .highlight
                        .is_some_and(|index| file.lines[index].new == Some(3))
                }),
            "Removing a draft by its pencil should leave keyboard focus on its exact code line"
        );
        tap_patch_option(rt, "diff-drafts")?;
        ensure!(
            !visible_text(rt, NOTE_NEW) && visible_text(rt, NOTE_OLD),
            "Removing a draft also removed another line's note"
        );
        let viewport = rt.window_viewport();
        crate::proof::laptop_scale(rt, true);
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
        crate::proof::visible_controls(rt, &["review-draft-undo-delete", "review-draft-close"])?;
        screenshot(rt, &dir.join("review-draft-undo-laptop.png"))?;
        let mut undo = app_chord('z');
        undo.mods.shift = false;
        rt.key(undo);
        step(rt);
        ensure!(
            visible_text(rt, NOTE_NEW)
                && visible_text(rt, NOTE_OLD)
                && rt.find("review-draft-undo-delete").is_none(),
            "Undo should restore only the deleted draft and clear the undo affordance"
        );
        tap_draft_action(rt, "review-draft-copy/0")?;
        ensure!(
            clipboard.text().as_deref().map(String::as_str)
                == Some(&format!("Issue · {PATH}:3 (new)\n\n{NOTE_NEW}")),
            "Undo should preserve the exact side, line, text, and draft type"
        );
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport(viewport, 1.0);
        step(rt);
        tap(rt, "review-draft-edit/0")?;
        tap(rt, "review-draft-delete")?;
        tap(rt, "review-draft-close")?;
        println!(
            "PASS deleting a code draft can be undone at 125% with its original line and type"
        );
        println!(
            "PASS private drafts copy, move to an exact line with confirmation, preserve an occupied line, and survive restart"
        );
    }
    Ok(())
}

fn reopen_tuicr(rt: &mut Runtime<State>, dir: &Path, mode: &str) -> Result<()> {
    let command = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    if mode == "save-tuicr" {
        wait(rt, |s| {
            s.review
                .feed
                .pulls
                .iter()
                .any(|row| row.key == "sample/alpha#1")
        })?;
        tap(rt, TEAM)?;
        let companion = rt
            .state
            .linked_agents(&rt.state.snapshot.sessions)
            .into_iter()
            .find(|agent| agent.title == "Claude fixture")
            .context("Missing the original linked Claude terminal")?;
        let agent_key = format!("review-agent/{}", companion.id);
        tap(rt, &agent_key)?;
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
        })?;
        tap_review_tool(rt, "review-tuicr")?;
        wait(rt, |s| s.review_tuicr_target().is_some())?;
        tap(rt, "review-back")?;
        rt.state.command.close_settings();
        return Ok(());
    }
    let (case, raw) = mode
        .split_once(':')
        .context("Missing tuicr restore target")?;
    #[derive(serde::Deserialize)]
    struct Bookmark {
        tuicr: collie::backend::Target,
        agent: collie::backend::Target,
    }
    let Bookmark {
        tuicr: target,
        agent,
    } = serde_json::from_str(raw)?;
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/alpha#1")
            && s.review
                .feed
                .open_diffs
                .iter()
                .any(|diff| diff.target == target)
    })?;
    if case == "foreign-bookmark" {
        ensure!(
            rt.state.review.requested_tuicr.is_none() && rt.state.review_agent_route().is_none(),
            "Review restored a terminal associated with another pull request",
        );
        return Ok(());
    }
    if case == "retired-tuicr" {
        wait(rt, |s| crate::ui::terminal_for(s, &target).is_none())?;
        ensure!(
            rt.state.review.requested_tuicr.is_none() && rt.find("review-tuicr-preview").is_none(),
            "A saved PR attempted to restore a retired tuicr terminal",
        );
        return Ok(());
    }
    wait(rt, |s| {
        s.review_tuicr_target().as_ref() == Some(&target)
            && preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
            && s.review_agent_route()
                .is_some_and(|route| route.target == agent)
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    ensure!(
        rt.state.snapshot.selected == command
            && !rt.state.snapshot.review.tuicr_interactive
            && !rt.state.snapshot.review.tuicr_owns_size
            && rt
                .elements()
                .iter()
                .any(|item| item.key.as_deref() == Some("review-search-toggle") && item.focused),
        "Reopening a parked split should preserve Command, queue focus, and terminal size ownership",
    );
    screenshot(rt, &dir.join("review-reopened-tuicr.png"))?;
    println!(
        "PASS reopening Collie restores the exact live tuicr and selected agent without taking focus or size"
    );
    Ok(())
}

fn fullscreen_agent_wheel(rt: &mut Runtime<State>) -> Result<()> {
    use collie::terminal_screen::WheelBehavior;

    let original = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    wait(rt, |s| s.review.feed.pulls.len() == 8)?;
    for (filter, key, bytes, behavior) in [
        ("team", TEAM, ["1b", "5b", "3c"], WheelBehavior::Mouse),
        (
            "mine",
            MINE,
            ["1b", "5b", "41"],
            WheelBehavior::Arrows {
                application_cursor: false,
            },
        ),
    ] {
        select_scope(rt, &format!("review-filter/{filter}"))?;
        tap(rt, key)?;
        wait(rt, |s| {
            s.review_agent_route().is_some()
                && s.snapshot
                    .review
                    .agent
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .is_some_and(|frame| frame.wheel == behavior)
        })
        .context("Waiting for the linked agent's alternate screen")?;
        let visit = rt
            .state
            .review_agent_route()
            .context("Missing agent route")?
            .clone();
        let input = super::agent::input_key(&visit);
        let [x, y, _, _] = rt
            .elements()
            .iter()
            .find(|entry| entry.key.as_deref() == Some(&input))
            .context("Missing agent canvas")?
            .rect;
        let gesture = |dy, phase| {
            rune::WheelEvent::new(0.0, dy)
                .at(x + 50.0, y + 32.0)
                .precise(true)
                .phase(phase)
        };
        rt.wheel_event(gesture(0.0, rune::GesturePhase::Began));
        for _ in 0..4 {
            rt.wheel_event(gesture(6.0, rune::GesturePhase::Moved));
            step(rt);
        }
        rt.wheel_event(gesture(0.0, rune::GesturePhase::Ended));
        step(rt);
        wait(rt, |s| {
            s.snapshot.review.agent.as_ref().and_then(|frame| frame.as_ref().ok()).is_some_and(|frame| {
                let output = frame.contents();
                output.contains("WHEEL_REACHED_AGENT") && crate::proof::echoed_hex(&output, bytes)
            })
        })
         .with_context(|| {
            let frame = rt.state.snapshot.review.agent.as_ref().and_then(|frame| frame.as_ref().ok());
            format!("The linked agent for {key} did not receive its full-screen wheel input. Remaining delta {}, input error {:?}, screen {:?}",
                rt.state.review.agent_scroll_points, rt.state.snapshot.review.agent_input_error,
                frame.map(|frame| frame.contents()).unwrap_or_default().trim_end())
        })?;
        ensure!(
            rt.state.snapshot.selected == original && !rt.state.snapshot.review.tuicr_interactive,
            "Review scrolling changed the Command terminal or acquired a tuicr grid"
        );
    }
    println!(
        "PASS trackpad deltas reach mouse-tracking and alternate-scroll apps in the linked agent terminal"
    );
    Ok(())
}

fn prove_inline_marks(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let Detail::Diff(diff) = &rt.state.review.detail else {
        anyhow::bail!("A native patch is required to check inline changes");
    };
    let renamed = diff
        .files
        .iter()
        .position(|file| file.path == "src/café relocated.txt")
        .context("A file with both replaced and unchanged text")?;
    let original_file = rt.state.review.file;
    let original_layout = rt.state.review.display.layout;
    let use_layout = |rt: &mut Runtime<State>, layout| -> Result<()> {
        for _ in 0..3 {
            if rt.state.review.display.layout == layout {
                rt.frame(0.3);
                return Ok(());
            }
            tap_patch_option(rt, "diff-layout")?;
        }
        anyhow::bail!("Could not select patch layout {layout:?}");
    };
    tap_patch_file(rt, renamed)?;
    for (layout, name) in [(Layout::Stacked, "stacked"), (Layout::Split, "split")] {
        use_layout(rt, layout)?;
        prove_patch_cursor(rt, layout)?;
        let (pixels, _) =
            crate::proof::capture(rt, &dir.join(format!("review-inline-{name}.png")))?;
        for (background, tint) in [
            (
                crate::theme::DIFF_ADDED_FOCUS,
                crate::theme::DIFF_ADDED_INLINE,
            ),
            (
                crate::theme::DIFF_REMOVED,
                crate::theme::DIFF_REMOVED_INLINE,
            ),
        ] {
            let target = crate::ui::color(background)
                .mix(crate::ui::color(tint), crate::theme::DIFF_INLINE_OPACITY)
                .premul_srgb(1.0)
                .map(|channel| (channel * 255.0).round() as u8);
            ensure!(
                pixels.as_chunks::<4>().0.iter().any(|pixel| {
                    pixel[..3]
                        .iter()
                        .zip(target[..3].iter().copied())
                        .all(|(&value, expected)| value.abs_diff(expected) <= 2)
                }),
                "Inline edit was not painted in the {name} patch using {background:?}: {target:?}",
            );
        }
    }
    use_layout(rt, original_layout)?;
    tap_patch_file(rt, original_file)?;
    println!("PASS native split and stacked diffs render inline additions and removals");
    Ok(())
}

fn prove_patch_cursor(rt: &mut Runtime<State>, layout: Layout) -> Result<()> {
    use collie::review_diff::Kind;

    let file = rt.state.review.file;
    rt.update(|s, tx| {
        s.review.set_file(file, tx);
        tx.focus("diff-scroll", true);
    });
    step(rt);
    let changed = if layout == Layout::Split {
        Kind::Added
    } else {
        Kind::Removed
    };
    for (key, kind, number) in [
        (Key::Down, Kind::Context, 8),
        (Key::Down, Kind::Context, 9),
        (Key::Up, Kind::Context, 8),
        (Key::Down, Kind::Context, 9),
        (Key::Down, Kind::Context, 10),
        (Key::Down, changed, 11),
    ] {
        rt.key(key.into());
        step(rt);
        let r = &rt.state.review;
        let line = r.highlight.and_then(|line| r.file()?.lines.get(line));
        ensure!(
            line.is_some_and(|line| line.kind == kind && line.new.or(line.old) == Some(number)),
            "Arrow navigation should highlight code line {number} in {layout:?}",
        );
    }
    if layout == Layout::Stacked {
        rt.key(Key::Down.into());
        step(rt);
    }
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.key(Key::Text("y".into()).into());
    step(rt);
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == "src/café relocated.txt:11")
            && rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some("diff-scroll") && node.focused),
        "The patch cursor should keep keyboard focus and copy the new line",
    );
    Ok(())
}

fn restore_pinned_bookmark(
    rt: &mut Runtime<State>,
    dir: &Path,
    slug: &str,
    stale: bool,
) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review.worktree().is_some_and(|entry| entry.slug == slug) && !s.review.pending
    })
    .context("Pinned worktree restored from saved preferences")?;
    if stale {
        tap(rt, "review-tools")?;
        ensure!(
            matches!(rt.state.review.detail, Detail::Overview)
                && rt
                    .state
                    .review
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("recorded commits changed"))
                && rt.find("review-native").is_some(),
            "An old bookmark loaded a patch for a new commit range",
        );
        rt.key(Key::Escape.into());
        step(rt);
        println!("PASS a stale pinned bookmark opens the worktree overview");
        return Ok(());
    }
    ensure!(
        rt.state.review.file().is_some_and(|file| {
            file.path == "src/a small b test.rs"
                && rt
                    .state
                    .review
                    .highlight
                    .is_some_and(|index| file.lines[index].new == Some(3))
        }),
        "Reopening Review lost the bookmarked pinned patch line",
    );
    screenshot(rt, &dir.join("reopened-pinned-review.png"))?;
    println!("PASS a fresh process restores the pinned native file and highlighted line");
    Ok(())
}

fn prove_pinned_tuicr(rt: &mut Runtime<State>, dir: &Path, slug: &str) -> Result<()> {
    let root =
        std::path::PathBuf::from(std::env::var_os("REVIEW_FIXTURE").context("Review fixture")?);
    let manifest = root.join("review-manifest.json");
    let stage = root.join("updating-review-manifest.json");
    let previous = std::fs::read(root.join("previous-pinned-manifest.json"))?;
    let next = std::fs::read(root.join("next-pinned-manifest.json"))?;
    let head = |body: &[u8]| -> Result<String> {
        let data: serde_json::Value = serde_json::from_slice(body)?;
        Ok(data["head"]["sha"]
            .as_str()
            .context("Pinned head")?
            .to_owned())
    };
    let previous_head = head(&previous)?;
    let next_head = head(&next)?;
    let wait_for_head = |rt: &mut Runtime<State>, head: &str| {
        wait(rt, |s| {
            s.review.feed().agent_reviews.iter().any(|entry| {
                entry.slug == slug
                    && entry
                        .pinned_range
                        .as_ref()
                        .is_some_and(|pin| pin.head == head)
            })
        })
    };
    let switch = |rt: &mut Runtime<State>, body: &[u8], head: &str| -> Result<()> {
        ensure!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(root.join("git"))
                .args(["update-ref", "refs/heads/fixture-feature", head])
                .status()?
                .success(),
            "Fixture Git branch did not reach the new pin",
        );
        std::fs::write(&stage, body)?;
        std::fs::rename(&stage, &manifest)?;
        tap(rt, "review-refresh")?;
        wait_for_head(rt, head)
    };
    tap(rt, "show-review")?;
    select_scope(rt, "review-filter/agents")?;
    wait_for_head(rt, &previous_head).context("Original pin reached the Review queue")?;
    tap(rt, &format!("review-worktree/{slug}"))?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| s.review_tuicr_target().is_some()).context("Original pinned tuicr attach")?;
    let old = rt.state.review_tuicr_target().expect("Old tuicr target");

    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    select_scope(rt, "review-filter/agents")?;
    tap(rt, &format!("review-worktree/{slug}"))?;
    wait(rt, |s| s.review_tuicr_target().as_ref() == Some(&old))
        .context("Return directly to the same live pinned tuicr from another queue row")?;
    ensure!(
        !rt.state.snapshot.review.tuicr_owns_size && !rt.state.snapshot.review.tuicr_interactive
    );
    println!("PASS a queue round trip preserves the exact live pinned tuicr");

    let gate = root.join("hold-pinned-tuicr");
    let started = root.join("held-pinned-tuicr-started");
    let released = root.join("held-pinned-tuicr-released");
    std::fs::write(&gate, "")?;
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    select_scope(rt, "review-filter/agents")?;
    tap(rt, &format!("review-worktree/{slug}"))?;
    wait(rt, |s| s.review.pending && started.is_file())?;
    rt.update(|s, _| s.review.replace_reader(None));
    step(rt);
    ensure!(rt.state.review_tuicr_target().is_none());
    std::fs::remove_file(&gate)?;
    wait(rt, |_| released.is_file())?;
    let reader = rt
        .state
        .hq_worker
        .as_ref()
        .context("Fixture HQ worker")?
        .review(|| {})?;
    rt.update(|s, _| {
        s.review.replace_reader(Some(reader));
        s.sync_review_previews();
    });
    wait(rt, |s| s.review_tuicr_target().as_ref() == Some(&old))
        .context("Retry the same pending pinned tuicr after replacing the HQ reader")?;
    ensure!(
        !rt.state.snapshot.review.tuicr_owns_size && !rt.state.snapshot.review.tuicr_interactive
    );
    std::fs::remove_file(started)?;
    std::fs::remove_file(released)?;
    println!(
        "PASS interrupted pinned tuicr restoration retries without opening a replacement terminal"
    );

    switch(rt, &next, &next_head).context("New pin reached the active tuicr surface")?;
    ensure!(
        matches!(rt.state.review.detail, Detail::Overview)
            && rt.state.review_tuicr_target().is_none()
            && rt.find(TUICR_INPUT).is_none(),
        "The new pin kept the previous terminal interactive",
    );
    screenshot(rt, &dir.join("pinned-tuicr-range-changed.png"))?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| s.review_tuicr_target().is_some()).context("New pinned tuicr attach")?;
    let updated = rt.state.review_tuicr_target().expect("New tuicr target");
    ensure!(updated != old, "A changed pin reused the previous terminal");

    tap_review_tool(rt, "review-close-detail")?;
    let hold = root.join("hold-pinned-tuicr");
    std::fs::write(&hold, "")?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |_| root.join("held-pinned-tuicr-started").is_file())
        .context("Host started the delayed pinned terminal request")?;
    switch(rt, &previous, &previous_head).context("Pin changed during the delayed request")?;
    std::fs::remove_file(&hold)?;
    wait(rt, |_| root.join("held-pinned-tuicr-released").is_file())?;
    let end = Instant::now() + Duration::from_millis(600);
    while Instant::now() < end {
        step(rt);
        ensure!(
            matches!(rt.state.review.detail, Detail::Overview)
                && !rt.state.review.pending
                && rt.state.review_tuicr_target().is_none(),
            "A delayed response attached a terminal for the previous selection's range",
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| s.review_tuicr_target().as_ref() == Some(&old))
        .context("Reattach original unchanged process when its pin is current again")?;
    tap(rt, "review-back")?;
    rt.state.command.close_settings();
    println!(
        "PASS changing a pinned review detaches its tuicr input and ignores delayed old opens"
    );
    Ok(())
}

fn prove_pinned_patch(rt: &mut Runtime<State>, dir: &Path, slug: &str) -> Result<()> {
    tap(rt, "show-review")?;
    select_scope(rt, "review-filter/agents")?;
    wait(rt, |s| {
        s.review
            .feed()
            .agent_reviews
            .iter()
            .any(|entry| entry.slug == slug && entry.pinned_range.is_some())
    })
    .context("Pinned review registration reached the queue")?;
    tap(rt, &format!("review-worktree/{slug}"))?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| !s.review.pending)?;
    let Detail::Diff(patch) = &rt.state.review.detail else {
        anyhow::bail!("Native patch did not open: {:?}", rt.state.review.message);
    };
    ensure!(
        patch.files.iter().any(|file| {
            file.path == "src/a small b test.rs"
                && file.lines.iter().any(|line| line.text.trim() == "42")
                && file
                    .lines
                    .iter()
                    .all(|line| !line.text.contains("99999") && !line.text.contains("88888"))
        }),
        "Native reader did not show the recorded file and line. Files: {:?}",
        patch
            .files
            .iter()
            .map(|file| &file.path)
            .collect::<Vec<_>>(),
    );
    tap_patch_option(rt, "diff-find")?;
    rt.paste("42");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state
            .review
            .file()
            .is_some_and(|file| file.path == "src/a small b test.rs"
                && rt
                    .state
                    .review
                    .highlight
                    .is_some_and(|line| file.lines[line].text.trim() == "42"))
            && rt.find("diff-options").is_some(),
        "The pinned native patch must search the recorded code and retain its tuicr action",
    );
    screenshot(rt, &dir.join("pinned-worktree-patch.png"))?;
    wait(rt, |s| {
        s.review.file().is_some_and(|file| {
            let marks = super::local_comments::marks(&s.review, file);
            marks.contains_key(&(false, 3)) && marks.contains_key(&(true, 2))
        })
    })
    .context("Saved tuicr notes reached both sides of the pinned patch")?;
    crate::proof::return_on(rt, "tuicr-note/old/2")?;
    ensure!(
        rt.find("tuicr-note-body/fixture-old").is_some()
            && rt.find("tuicr-note-body/fixture-new").is_none()
            && rt.state.review.file().is_some_and(|file| {
                rt.state
                    .review
                    .highlight
                    .is_some_and(|index| file.lines[index].old == Some(2))
            }),
        "Selecting a note on the old side should retain its exact line context",
    );
    screenshot(rt, &dir.join("pinned-worktree-tuicr-note.png"))?;
    tap(rt, "tuicr-comments-all")?;
    ensure!(
        rt.find("tuicr-note-body/fixture-file").is_some(),
        "File notes should be visible in All notes"
    );
    tap(rt, "tuicr-note-jump/fixture-new")?;
    ensure!(
        rt.find("tuicr-note-body/fixture-new").is_some()
            && rt.find("tuicr-note-body/fixture-old").is_none()
            && rt.state.review.file().is_some_and(|file| {
                rt.state
                    .review
                    .highlight
                    .is_some_and(|index| file.lines[index].new == Some(3))
            }),
        "An overview note should jump to its exact new side in the same pinned patch",
    );
    tap(rt, "tuicr-comments-close")?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("c".into()).into());
    step(rt);
    rt.paste("Review this immutable patch line.");
    tap(rt, "review-draft-save")?;
    tap(rt, "review-back")?;
    rt.update(super::drafts::list_all);
    step(rt);
    tap(rt, "review-draft-jump/0").context("The draft library should open the recorded range")?;
    wait(rt, |s| {
        s.review.open
            && s.review
                .worktree()
                .is_some_and(|worktree| worktree.slug == slug)
            && s.review.file().is_some_and(|file| {
                s.review
                    .highlight
                    .is_some_and(|index| file.lines[index].source_text().trim() == "42")
            })
    })
    .context("A pinned draft should reopen its exact recorded code")?;
    screenshot(rt, &dir.join("pinned-worktree-draft-source.png"))?;
    tap(rt, "review-back")?;
    rt.state.command.close_settings();
    tap(rt, "show-review")?;
    let root =
        std::path::PathBuf::from(std::env::var_os("REVIEW_FIXTURE").context("Review fixture")?);
    let new_manifest = root.join("next-pinned-manifest.json");
    let contents = std::fs::read(&new_manifest)?;
    let body: serde_json::Value = serde_json::from_slice(&contents)?;
    let head = body["head"]["sha"].as_str().context("New pinned head")?;
    std::fs::rename(&new_manifest, root.join("review-manifest.json"))?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| {
        s.review
            .worktree()
            .and_then(|we| we.pinned_range.as_ref())
            .is_some_and(|range| range.head == head)
    })
    .context("Refreshing the updated agent-flow manifest")?;
    ensure!(
        rt.find("tuicr-note/old/2").is_none() && rt.find("tuicr-note/new/3").is_none(),
        "An earlier range's saved notes must never appear beside a newer diff",
    );
    ensure!(
        matches!(rt.state.review.detail, Detail::Overview)
            && rt
                .state
                .review
                .message
                .as_deref()
                .is_some_and(|value| value.contains("recorded commits changed")),
        "A replaced manifest must not relabel an older patch with the new pinned range",
    );
    rt.update(super::drafts::list_all);
    step(rt);
    ensure!(
        rt.find("review-draft-row/0").is_some() && rt.find("review-draft-jump/0").is_none(),
        "Keep the earlier note without offering to open the new pinned range as its source"
    );
    tap(rt, "review-draft-close")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.lines.iter().any(|line| line.text.trim() == "99999"))
    })
    .context("Loading the new pinned patch after the recorded head changed")?;
    println!(
        "PASS Review opens the pinned worktree range in the native reader and finds a recorded line"
    );
    Ok(())
}

pub fn run(rt: &mut Runtime<State>, dir: &Path, questions: &str) -> Result<()> {
    let (question, wide_question) = questions
        .split_once(',')
        .context("two Review question IDs")?;
    wait(rt, |s| {
        s.snapshot.frame.is_some() && s.attention.agents.len() == 2
    })?;
    if std::env::var_os("COLLIE_REVIEW_FULLSCREEN").is_some() {
        return fullscreen_agent_wheel(rt);
    }
    let original = rt.state.snapshot.selected.clone();
    prove_link_editor(rt)?;
    prove_task_links(rt, dir)?;
    prove_task_pages(rt, dir)?;
    if let Some(target) = &original {
        tap(rt, &format!("block/{}", target.block))?;
        wait(rt, |s| {
            s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| &frame.target == target)
        })?;
    }
    tap(rt, "show-review")?;
    wait(rt, |s| {
        !s.review.feed.refreshing && s.review.feed.pulls.len() == 8
    })
    .context("waiting for pull requests")?;
    ensure!(
        rt.find(TEAM).is_some() && rt.find(MINE).is_some() && rt.find(BETA).is_some(),
        "Grouped queue missing expected pulls"
    );
    let elements = rt.elements();
    for (row, news, verdict, reason) in [
        (
            TEAM,
            crate::theme::BLOCKED,
            crate::theme::ACCENT,
            "Conflict",
        ),
        (
            MINE,
            crate::theme::BLOCKED,
            crate::theme::BLOCKED,
            "Checks failing",
        ),
    ] {
        let half = |part: &str, expected| {
            let key = format!("{row}/{part}");
            // Each half is a circle drawn by one thick side border (review_ui::status).
            elements.iter().any(|item| {
                item.key.as_deref() == Some(&key)
                    && item.border_color == Some(crate::ui::color(expected))
                    && item.visible[2] > 0.0
            })
        };
        ensure!(
            half("news", news)
                && half("verdict", verdict)
                && elements.iter().any(|item| item.key.as_deref() == Some(row)
                    && item
                        .label
                        .as_ref()
                        .is_some_and(|label| label.contains(reason))),
            "The queue should show distinct news and verdict for {row}",
        );
    }
    ensure!(
        rt.find("review-pr/sample/alpha#5").is_none(),
        "Team draft leaked into feed"
    );
    ensure!(
        rt.find("review-pr/sample/alpha#6").is_none(),
        "Approved Team change leaked into feed"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("review-list") && item.rect[1] < 190.0)
            && rt
                .elements()
                .iter()
                .any(|item| item.key.as_deref() == Some("review-feed-status")
                    && item
                        .text
                        .as_deref()
                        .is_some_and(|text| text == "Just updated" || text.starts_with("Updated "))
                    && item.visible[2] > 20.0),
        "Review should show its feed age above the queue without a separate sort bar",
    );
    tap(rt, TEAM)?;
    let focused_clipboard = rune::clipboard::memory();
    rt.use_clipboard(&focused_clipboard);
    rt.update(|_, tx| tx.focus(MINE, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(MINE) && node.focused),
        "The review focus fixture must put the keyboard on the second PR",
    );
    rt.key(Key::Text("c".into()).into());
    step(rt);
    ensure!(
        focused_clipboard.text().as_deref().map(String::as_str)
            == Some("https://github.com/sample/alpha/pull/2"),
        "Copy must use the focused PR after keyboard traversal",
    );
    tap(rt, TEAM)?;
    discover_shortcut(rt, "start review agent", "Start a review agent")?;
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review_agent_route().is_some())?;
    let agent_input = super::agent::input_key(
        rt.state
            .review_agent_route()
            .context("Review agent input route")?,
    );
    ensure!(
        rt.state.snapshot.selected == original
            && rt.state.review.selection_key() == Some("sample/alpha#1")
            && rt
                .elements()
                .iter()
                .any(|item| item.key.as_deref() == Some(&agent_input) && item.focused),
        "Return on a linked Team PR changed the selected PR or Command terminal",
    );
    rt.update(super::queue::focus);
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&agent_input) && item.focused),
        "Escape on an unfiltered Review row should hand focus to the live review pane",
    );
    rt.update(super::queue::focus);
    step(rt);
    for sort in [
        super::Sort::Newest,
        super::Sort::Oldest,
        super::Sort::Author,
        super::Sort::Repo,
    ] {
        rt.key(Key::Text("b".into()).into());
        step(rt);
        ensure!(
            rt.state.review.sort == sort
                && rt.state.review.selection_key() == Some("sample/alpha#1")
                && rt
                    .elements()
                    .iter()
                    .any(|row| row.key.as_deref() == Some(TEAM) && row.focused),
            "Sorting from the queue should keep the selected Team PR and its keyboard focus",
        );
    }
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#2"),
        "Tab from Team PRs should move to My PRs",
    );
    let mut back_tab: rune::KeyEvent = Key::Tab.into();
    back_tab.mods.shift = true;
    rt.key(back_tab);
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#1"),
        "Shift-Tab should return to Team PRs",
    );
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#2")
            && rt
                .elements()
                .iter()
                .any(|row| row.key.as_deref() == Some(MINE) && row.focused),
        "Right from Team PRs should select and focus the first My PR",
    );
    rt.key(Key::Text("h".into()).into());
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#1"),
        "H from My PRs should return to the first Team PR",
    );
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|row| row.focused
            && row
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("review-saved/"))),
        "Left from the first lane should wrap to the last lane's first row",
    );
    rt.key(Key::Text("l".into()).into());
    step(rt);
    ensure!(
        rt.state.review.selection_key() == Some("sample/alpha#1"),
        "L from the last lane should wrap back to Team PRs",
    );
    rt.key(Key::Text("D".into()).into());
    wait(
        rt,
        |s| matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 5),
    )
    .context("Shift-D should open the selected PR's native diff from the queue")?;
    if std::env::var_os("COLLIE_TEST_REVIEW_READING").is_some() {
        return patch_reading::run(rt, dir);
    }
    if std::env::var_os("COLLIE_TEST_REVIEW_COMPACT").is_some() {
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        rt.update(super::focus_queue);
        step(rt);
        screenshot(rt, &dir.join("review-phone-queue.png"))?;
        rt.key(Key::Right.into());
        step(rt);
        ensure!(rt.state.review.selection_key() == Some("sample/alpha#2"));
        ensure!(rt.find("review-detail").is_none());
        rt.key(Key::Text("h".into()).into());
        step(rt);
        ensure!(rt.state.review.selection_key() == Some("sample/alpha#1"));
        rt.key(Key::Text("D".into()).into());
        wait(rt, |s| matches!(&s.review.detail, Detail::Diff(_)))?;
        screenshot(rt, &dir.join("review-phone-diff.png"))?;
        ensure!(rt.find("diff-options").is_some());
        ensure!(rt.find("review-list").is_none());
        tap(rt, "diff-options")?;
        let (options, _) = rt
            .presented("diff-option-controls")
            .context("Patch options on the phone")?;
        let (detail, _) = rt.presented("review-detail").context("Review detail")?;
        screenshot(rt, &dir.join("review-phone-patch-options.png"))?;
        ensure!(
            options[2] >= 300.0
                && options[0] >= detail[0]
                && options[0] + options[2] <= detail[0] + detail[2],
            "Use the phone's patch pane for options. Options {options:?}; detail {detail:?}"
        );
        for key in ["diff-options", "patch-options-filter", "diff-file-picker"] {
            let (bounds, _) = rt.presented(key).with_context(|| format!("Touch target {key}"))?;
            ensure!(bounds[3] >= 44.0, "Touch target {key} is only {bounds:?}");
        }
        tap(rt, "patch-options-filter")?;
        rt.set_viewport((680.0, 390.0), 1.0);
        rt.set_keyboard_inset(210.0);
        step(rt);
        rt.ime(rune::Ime::Commit("Wrap lines".into()));
        step(rt);
        screenshot(rt, &dir.join("review-landscape-patch-options-keyboard.png"))?;
        crate::proof::visible_controls(rt, &["patch-options-query", "patch-options-result/diff-wrap"])?;
        let (options, _) = rt
            .presented("diff-option-controls")
            .context("Patch options above the keyboard")?;
        let (detail, _) = rt.presented("review-detail").context("Landscape Review detail")?;
        ensure!(
            options[0] >= detail[0] && options[1] + options[3] <= 180.5,
            "Patch options overlap the pane switcher or keyboard: {options:?}, detail {detail:?}"
        );
        let wrapped = rt.state.review.display.wrap_lines;
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(rt.state.review.display.wrap_lines != wrapped);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(rt.state.review.display.wrap_lines == wrapped);
        let original_file = rt.state.review.file().map(|file| file.path.clone());
        rt.set_viewport((664.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [320.0, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        screenshot(rt, &dir.join("review-folded-patch-options-keyboard.png"))?;
        for key in ["patch-options-query", "patch-options-result/diff-wrap"] {
            let ([x, y, width, height], _) = rt.presented(key)
                .with_context(|| format!("Folded Patch options control {key}"))?;
            ensure!(
                width >= 44.0 && height >= 44.0 && x >= 0.0 && x + width <= 320.5
                    && y >= 0.0 && y + height <= 180.5,
                "{key} crosses the fold or keyboard: [{x}, {y}, {width}, {height}]"
            );
        }
        ensure!(crate::proof::focused(rt, "patch-options-query"));
        crate::proof::android_back(rt);
        ensure!(
            rt.state.review.patch_options_filter.is_none()
                && rt.state.review.selection_key() == Some("sample/alpha#1")
                && rt.state.review.file().map(|file| file.path.clone()) == original_file,
            "Android Back should keep the selected patch and file after closing search. Filter open {}, patch {:?}, file {:?}; original {original_file:?}",
            rt.state.review.patch_options_filter.is_some(),
            rt.state.review.selection_key(),
            rt.state.review.file().map(|file| file.path.as_str())
        );
        if rt.state.review.patch_options_open {
            crate::proof::android_back(rt);
        }
        ensure!(!rt.state.review.patch_options_open, "Android Back should dismiss Patch options");
        rt.set_display_features([]);
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        let (x, y) = rt.find("diff-current-path").context("Current file in the patch footer")?;
        rt.touch(8, rune::TouchPhase::Started, x, y, 0.0);
        rt.touch(8, rune::TouchPhase::Ended, x, y, 0.1);
        step(rt);
        ensure!(
            crate::review_ui::files::open(&rt.state),
            "Tapping the current file in compact Review should open the file picker"
        );
        for key in ["diff-file-query", "diff-file-pick/0", "diff-file-pick/1"] {
            let (bounds, _) = rt.presented(key).with_context(|| format!("Touch target {key}"))?;
            ensure!(bounds[3] >= 44.0, "Touch target {key} is only {bounds:?}");
        }
        screenshot(rt, &dir.join("review-phone-file-picker.png"))?;
        tap(rt, "diff-file-query")?;
        rt.set_viewport((664.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [320.0, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        step(rt);
        ensure!(crate::proof::focused(rt, "diff-file-query"));
        rt.ime(rune::Ime::Commit("large.txt".into()));
        step(rt);
        screenshot(rt, &dir.join("review-folded-file-picker-keyboard.png"))?;
        let file_key = rt
            .elements()
            .into_iter()
            .find_map(|node| node.key.filter(|key| key.starts_with("diff-file-pick/")))
            .context("One file matches the folded search")?;
        crate::proof::visible_controls(
            rt,
            &["diff-file-query", &file_key, "diff-file-picker-close"],
        )?;
        let ([x, y, width, height], _) = rt
            .presented(&file_key)
            .context("Matching file above the keyboard")?;
        ensure!(x + width <= 320.5 && y + height <= 180.5 && height >= 44.0);
        tap(rt, &file_key)?;
        ensure!(
            rt.state.review.file().is_some_and(|file| file.path == "src/large.txt")
                && !crate::review_ui::files::open(&rt.state),
            "The folded file search should open its exact matching file"
        );
        wait(rt, |s| s.review_agent_route().is_some())?;
        let copy_target = rt
            .state
            .review_agent_route()
            .context("Linked session to copy from the folded patch")?
            .target
            .clone();
        rt.update(|s, tx| crate::command_ui::session_ref::copy(s, &copy_target, tx));
        step(rt);
        let (header, _) = rt.presented("app-header").context("Folded app header")?;
        let (feedback, _) = rt
            .presented("navigation-feedback")
            .context("Session reference copy feedback")?;
        screenshot(rt, &dir.join("review-folded-file-selected-keyboard.png"))?;
        ensure!(
            feedback[1] >= header[1] && feedback[1] + feedback[3] <= header[1] + header[3],
            "Copy feedback covers the folded patch: {feedback:?}, header {header:?}"
        );
        let patch = rt
            .elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("diff-scroll"))
            .context("Patch viewport after choosing a file")?;
        ensure!(
            patch.visible[3] >= 22.0,
            "Keep at least one code row above the keyboard after choosing a file: {:?}",
            patch.visible
        );
        ensure!(
            rt.elements().into_iter().any(|node| {
                node.key.as_deref().is_some_and(|key| key.starts_with("diff-new-line/"))
                    && node.visible[2] > 0.0
                    && node.rect[3] >= 16.0
                    && node.visible[3] >= node.rect[3] - 1.0
            }),
            "Opening a file in a short patch should show source, including after its headers"
        );
        let (next, _) = rt
            .presented("diff-next-unviewed")
            .context("Next unviewed file beside the folded patch path")?;
        ensure!(
            next[2] >= 44.0 && next[3] >= 44.0 && next[1] + next[3] <= 180.5,
            "Give Next unviewed a reachable touch target: {next:?}"
        );
        let file = rt.state.review.file;
        let (x, y) = (next[0] + next[2] / 2.0, next[1] + next[3] / 2.0);
        rt.touch(12, rune::TouchPhase::Started, x, y, 0.3);
        rt.touch(12, rune::TouchPhase::Ended, x, y, 0.4);
        step(rt);
        ensure!(rt.state.review.file != file && !crate::review_ui::files::open(&rt.state));
        rt.set_display_features([]);
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        tap(rt, "diff-current-path")?;
        tap(rt, "diff-file-picker-close")?;
        tap(rt, "diff-current-path")?;
        tap(rt, "diff-file-pick/1")?;
        ensure!(rt.state.review.file == 1 && !crate::review_ui::files::open(&rt.state));
        tap(rt, "diff-current-path")?;
        tap(rt, "diff-file-pick/0")?;
        ensure!(rt.state.review.file == 0);
        wait(rt, |s| s.review_agent_route().is_some())?;
        let composer_draft = "A separate unsent draft";
        let route = rt
            .state
            .review_agent_route()
            .context("Linked agent")?
            .clone();
        rt.update(|s, _| {
            s.compact_review_drafts
                .insert(route.target.clone(), rune::TextEdit::new(composer_draft));
        });
        crate::proof::laptop_scale(rt, true);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        ensure!((rt.zoom() - 1.25).abs() < 0.01, "Review proof needs the 125% interface setting");
        let line = rt
            .elements()
            .into_iter()
            .find(|node| {
                node.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("diff-new-line/"))
                    && node.visible[2] >= node.rect[2] - 1.0
                    && node.visible[3] >= node.rect[3] - 1.0
            })
            .context("Visible new-side patch line")?;
        let [x, y, width, height] = line.rect;
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        rt.touch(7, rune::TouchPhase::Started, x, y, 0.0);
        rt.frame(0.6);
        rt.touch(7, rune::TouchPhase::Ended, x, y, 0.7);
        rt.resolve_popup(Some("ask"))
            .context("Hold a line to ask its agent")?;
        step(rt);
        ensure!(rt.find("review-draft-input").is_some());
        rt.set_keyboard_inset(425.0);
        step(rt);
        let [x, y, width, height] = rt
            .presented("review-draft-dialog")
            .context("Phone comment editor")?
            .0.map(|value| value * rt.zoom());
        ensure!(
            x >= 0.0 && y >= 0.0 && x + width <= 390.5 && y + height <= 375.5,
            "The comment editor must fit above the keyboard, got [{x}, {y}, {width}, {height}]"
        );
        crate::proof::visible_controls(rt, &[
            "review-draft-input",
            "review-draft-source",
            "review-draft-recipient",
            "review-question-prepare",
        ])?;
        let question = "Can you explain this line?";
        rt.ime(rune::Ime::Commit(question.into()));
        step(rt);
        screenshot(rt, &dir.join("review-phone-line-question.png"))?;
        rt.set_viewport((740.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [300.0, 0.0, 20.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        step(rt);
        let [x, y, width, height] = rt
            .presented("review-draft-dialog")
            .context("Folded comment editor")?
            .0.map(|value| value * rt.zoom());
        ensure!(
            x >= 320.0 && y >= 0.0 && x + width <= 740.5 && y + height <= 375.5,
            "The comment editor must stay on one side of the hinge above the keyboard"
        );
        screenshot(rt, &dir.join("review-folded-line-question.png"))?;
        rt.set_viewport((664.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [320.0, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        step(rt);
        screenshot(rt, &dir.join("review-folded-line-question-short-keyboard.png"))?;
        crate::proof::visible_controls(
            rt,
            &[
                "review-draft-source",
                "review-draft-recipient",
                "review-draft-cancel",
                "review-question-prepare",
            ],
        )?;
        for key in ["review-draft-input", "review-question-prepare"] {
            let [x, y, width, height] = rt
                .presented(key)
                .with_context(|| format!("Folded question control {key}"))?
                .0.map(|value| value * rt.zoom());
            ensure!(
                x >= 0.0 && x + width <= 320.5 && y >= 0.0 && y + height <= 180.5,
                "{key} crosses the hinge or keyboard: [{x}, {y}, {width}, {height}]"
            );
        }
        rt.set_viewport((536.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [256.0, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        step(rt);
        screenshot(rt, &dir.join("review-folded-question-125.png"))?;
        crate::proof::visible_controls(rt, &["review-draft-source", "review-draft-recipient"])?;
        for (key, minimum_height) in [
            ("review-draft-input", 26.0),
            ("review-draft-cancel", 44.0),
            ("review-draft-save", 44.0),
            ("review-question-prepare", 44.0),
        ] {
            let element = rt.elements().into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .with_context(|| format!("Folded question control {key}"))?;
            ensure!(
                element.visible[2] >= 44.0 && element.visible[3] >= minimum_height - 0.1,
                "The shortest 125% question needs usable editing and delivery controls: {key} {:?}",
                element.visible
            );
        }
        ensure!(crate::proof::focused(rt, "review-draft-input"));
        let (x, y) = rt.find("review-question-prepare").context("Touch Paste to agent above the keyboard")?;
        rt.touch(11, rune::TouchPhase::Started, x, y, 0.8);
        rt.touch(11, rune::TouchPhase::Ended, x, y, 0.85);
        let prepared = wait(rt, |s| {
            crate::command_ui::navigation::review_handoff_pending(s)
        });
        if let Err(error) = prepared {
            screenshot(rt, &dir.join("review-phone-question-handoff-failed.png"))?;
            return Err(error).context("Wait for Rex to acknowledge the phone review paste");
        }
        rt.set_display_features([]);
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        screenshot(rt, &dir.join("review-phone-question-ready.png"))?;
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Agent
                && rt.state.review_agent_route() == Some(&route)
                && crate::proof::focused(rt, &super::agent::input_key(&route))
                && rt.find("review-agent-handoff-ready").is_some()
                && rt.find("compact-question-ready").is_some(),
            "Ready question changed pane or focus. Agent pane {}, exact route {}, terminal focus {}, header cue {}, composer cue {}",
            rt.state.compact_review_pane == super::CompactPane::Agent,
            rt.state.review_agent_route() == Some(&route),
            crate::proof::focused(rt, &super::agent::input_key(&route)),
            rt.find("review-agent-handoff-ready").is_some(),
            rt.find("compact-question-ready").is_some(),
        );
        ensure!(
            !preview_contains(&rt.state.snapshot.review.agent, question),
            "Preparing should leave the question unsent"
        );
        let (x, y) = rt
            .find("compact-terminal-send")
            .context("Send question button")?;
        rt.touch(8, rune::TouchPhase::Started, x, y, 1.0);
        rt.touch(8, rune::TouchPhase::Ended, x, y, 1.1);
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, question))
            .context("Send should submit the prepared question to the active agent")?;
        ensure!(
            !crate::command_ui::navigation::review_handoff_pending(&rt.state)
                && rt
                    .state
                    .compact_review_drafts
                    .get(&route.target)
                    .is_some_and(|draft| draft.text == composer_draft)
                && !preview_contains(&rt.state.snapshot.review.agent, composer_draft),
            "Send should dismiss the cue and preserve any separate composer draft"
        );
        crate::proof::laptop_scale(rt, false);
        tap(rt, "compact-review-agent")?;
        wait(rt, |s| s.review_agent_route().is_some())?;
        screenshot(rt, &dir.join("review-phone-agent.png"))?;
        ensure!(rt.find("compact-terminal-input").is_some());
        ensure!(rt.find("review-detail").is_none());
        let mut live = None;
        rt.update(|s, _| {
            live = Some(s.snapshot.clone());
            s.snapshot.cached_sessions = Some(std::mem::take(&mut s.snapshot.sessions));
            s.snapshot.connection = collie::worker::Connection::Connecting;
            s.snapshot.catalog_loaded = false;
            s.snapshot.review = Default::default();
        });
        rt.frame(1.0 / 60.0);
        crate::proof::capture_presented(rt, &dir.join("review-agent-catalog-reconnecting.png"))?;
        ensure!(
            rt.find("compact-review-agent").is_some()
                && rt.find("compact-terminal-input").is_some()
                && rt.find("review-detail").is_none(),
            "A temporary Rex catalog gap switched away from the linked agent and its draft"
        );
        let (x, y) = rt.find("compact-terminal-input").context("Cached Review composer")?;
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        let mut select = app_chord('a');
        select.mods.shift = false;
        rt.key(select);
        rt.frame(1.0 / 60.0);
        let edited = "Draft edited beside the patch during reconnect";
        rt.ime(rune::Ime::Commit(edited.into()));
        rt.frame(1.0 / 60.0);
        let draft_matches = |s: &State| {
            s.compact_review_drafts
                .get(&route.target)
                .is_some_and(|draft| draft.text == edited)
        };
        ensure!(draft_matches(&rt.state));
        rt.update(|s, _| {
            s.snapshot.connection = collie::worker::Connection::Online("fixture".into());
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json();
        let send = crate::proof::accessibility_node(&tree, "compact-terminal-send")
            .context("Send while the Review catalog is still loading")?;
        ensure!(
            send["states"].as_array().is_some_and(|states| states.contains(&serde_json::json!("disabled"))),
            "Send became available before the exact linked Rex route returned"
        );
        rt.update(|s, _| {
            s.snapshot = live.take().expect("Saved live Rex state");
            s.sync_review_previews();
        });
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|current| current.target == route.target)
        })
        .context("Catalog recovery should return to the same linked Rex target")?;
        ensure!(
            draft_matches(&rt.state) && crate::proof::focused(rt, "compact-terminal-input"),
            "Catalog recovery should preserve the linked terminal's edited draft and focus"
        );
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let prefix = "CLAUDE_REVIEW_AGENT";
        let terminal_row = || {
            let frame = rt.state.snapshot.review.agent.as_ref()?.as_ref().ok()?;
            frame
                .contents()
                .lines()
                .position(|line| line.starts_with(prefix))
        };
        let terminal_row = terminal_row().context("Visible agent output")?;
        let grid = rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("review-agent-grid-content"))
            .context("Review agent grid")?
            .rect;
        let cell = rune::text::measure("M", &[], crate::ui::mono(), None).0;
        let start = grid[0] + 0.2 * cell;
        let end = grid[0] + (prefix.len() as f32 - 0.2) * cell;
        let y = grid[1] + (terminal_row as f32 + 0.5) * crate::terminal::CELL_H;
        rt.touch(9, rune::TouchPhase::Started, start, y, 2.0);
        rt.frame(2.6);
        rt.touch(9, rune::TouchPhase::Ended, start, y, 2.7);
        rt.resolve_popup(Some("select-text"))
            .context("Select linked agent output")?;
        step(rt);
        rt.touch(10, rune::TouchPhase::Started, start, y, 3.0);
        rt.touch(10, rune::TouchPhase::Moved, end, y, 3.05);
        rt.touch(10, rune::TouchPhase::Ended, end, y, 3.1);
        wait(rt, |s| {
            s.snapshot
                .review
                .agent
                .as_ref()
                .and_then(|frame| frame.as_ref().ok())
                .is_some_and(|frame| frame.rows.iter().any(|row| row.selected.is_some()))
        })?;
        screenshot(rt, &dir.join("review-phone-touch-selection.png"))?;
        let (x, y) = rt
            .find("terminal-touch-copy")
            .context("Agent clipboard action")?;
        rt.touch(11, rune::TouchPhase::Started, x, y, 4.0);
        rt.touch(11, rune::TouchPhase::Ended, x, y, 4.05);
        wait(rt, |_| {
            clipboard.text().is_some_and(|text| text.as_str() == prefix)
        })
        .context("Copy the exact linked agent selection")?;
        ensure!(rt.find("terminal-touch-selection").is_none());

        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste("Find in patch");
        step(rt);
        tap(rt, "palette-command/review-find-patch")?;
        wait(rt, |s| s.review.finder.open).with_context(|| {
            format!(
                "Find in patch did not open (compact={}, palette={}, agent={})",
                rt.state.compact_layout,
                rt.find("palette-query").is_some(),
                rt.state.compact_review_pane == super::CompactPane::Agent
            )
        })?;
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Detail
                && rt.find("diff-find-input").is_some()
                && crate::proof::focused(rt, "diff-find-input"),
            "Find in patch should reveal and focus the compact patch (compact={}, detail={}, input={}, focused={})",
            rt.state.compact_layout,
            rt.state.compact_review_pane == super::CompactPane::Detail,
            rt.find("diff-find-input").is_some(),
            crate::proof::focused(rt, "diff-find-input")
        );
        screenshot(rt, &dir.join("review-phone-find-from-agent.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        tap(rt, "compact-review-agent")?;
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste("Go to file");
        step(rt);
        tap(rt, "palette-command/review-go-file")?;
        wait(rt, crate::review_ui::files::open)?;
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Detail
                && rt.find("diff-file-query").is_some(),
            "Go to file should reveal the compact patch behind its picker"
        );
        rt.key(Key::Escape.into());
        step(rt);
        tap(rt, "compact-review-detail")?;
        let selection = rt
            .state
            .review
            .selection_key()
            .context("Selected review")?
            .to_owned();
        rt.set_viewport((840.0, 420.0), 1.0);
        screenshot(rt, &dir.join("review-landscape-patch-agent.png"))?;
        let input = super::agent::input_key(rt.state.review_agent_route().context("Wide agent")?);
        ensure!(rt.find("review-detail").is_some() && rt.find(&input).is_some());
        tap(rt, &input)?;
        ensure!(crate::proof::focused(rt, &input));
        rt.set_viewport((390.0, 800.0), 1.0);
        screenshot(rt, &dir.join("review-refolded-agent.png"))?;
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Agent
                && crate::proof::focused(rt, &input)
                && rt.state.review.selection_key() == Some(&selection),
            "Refolding should keep the same review and the linked agent's keyboard focus"
        );
        rt.set_viewport((1040.0, 720.0), 1.0);
        screenshot(rt, &dir.join("review-unfolded-agent.png"))?;
        ensure!(rt.find("review-detail").is_some() && crate::proof::focused(rt, &input));
        rt.set_display_features([rune::DisplayFeature::hinge(
            [510.0, 0.0, 20.0, 720.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        screenshot(rt, &dir.join("review-with-hinge.png"))?;
        let ([x, _, width, _], _) = rt.presented(&input).context("Agent beside the hinge")?;
        ensure!(x + width <= 510.5 && crate::proof::focused(rt, &input));
        let after_fold = "AGENT_INPUT_AFTER_FOLD";
        rt.key(Key::Text(after_fold.into()).into());
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(&s.snapshot.review.agent, after_fold)
        })
        .context("Hardware keyboard should keep sending to the linked terminal after resizing")?;
        rt.set_display_features([]);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        rt.update(super::focus_queue);
        step(rt);
        rt.key(Key::Text("a".into()).into());
        step(rt);
        ensure!(rt.state.compact_review_pane == super::CompactPane::Agent);
        tap(rt, "compact-review-detail")?;
        rt.update(|s, tx| {
            s.review.set_file(0, tx);
            tx.scroll_to_instant(super::diff::SCROLL, 0.0, 0.0);
        });
        step(rt);
        let code = rt.elements().into_iter().find(|node| {
            node.key.as_deref().is_some_and(|key| key.starts_with("diff-code/"))
                && node.text.as_deref().is_some_and(|text| text.contains("fn example()"))
                && node.visible[3] >= node.rect[3] - 0.5
        }).context("A code line to select in the compact patch")?;
        let [x, y, width, height] = code.visible;
        let (x, y) = (x + width.min(88.0) / 2.0, y + height / 2.0);
        let select_code = |rt: &mut Runtime<State>, time| -> Result<()> {
            rt.touch(80, rune::TouchPhase::Started, x, y, time);
            rt.frame(0.6);
            rt.touch(80, rune::TouchPhase::Ended, x, y, time + 0.7);
            rt.resolve_popup(Some("select-code-text"))
                .context("Select code text from its long-press menu")?;
            for _ in 0..3 {
                step(rt);
            }
            ensure!(
                rt.selected_text().is_some_and(|quote| quote.contains("fn example()")),
                "The long-press action did not select the code"
            );
            crate::proof::visible_controls(rt, &["review-selection-comment", "review-selection-cancel"])
                .with_context(|| format!(
                    "Selected code needs actions (compact={}, pending={}, selection={:?})",
                    rt.state.compact_layout,
                    rt.state.review.pending,
                    rt.state.review.touch_code_selection,
                ))?;
            Ok(())
        };
        select_code(rt, 8.0)?;
        screenshot(rt, &dir.join("review-phone-selected-code-actions.png"))?;
        crate::proof::android_back(rt);
        for _ in 0..2 {
            step(rt);
        }
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Detail
                && rt.find("review-selection-actions").is_none()
                && rt.selected_text().is_none_or(|text| text.is_empty()),
            "Android Back should leave the patch in view and clear the selection. Patch shown {}, actions shown {}, selection {:?}",
            rt.find("review-detail").is_some(),
            rt.find("review-selection-actions").is_some(),
            rt.selected_text(),
        );
        select_code(rt, 9.0)?;
        let quote = rt.selected_text().context("Selected lines")?;
        rt.set_viewport((536.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [256.0, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        step(rt);
        ensure!(
            rt.selected_text().as_deref() == Some(quote.as_str()),
            "Replacing the app header with the pane tabs should keep the exact code selection"
        );
        crate::proof::visible_controls(rt, &["review-selection-comment", "review-selection-cancel"])?;
        let (x, y) = rt.find("review-selection-comment").context("Comment on selected code")?;
        rt.touch(81, rune::TouchPhase::Started, x, y, 10.0);
        rt.touch(81, rune::TouchPhase::Ended, x, y, 10.1);
        step(rt);
        let quote_visible = rt.elements().into_iter().any(|node| {
            node.text.as_deref() == Some(quote.trim()) && node.visible[3] > 0.0
        });
        ensure!(
            rt.find("review-draft-input").is_some()
                && quote_visible
                && rt.find("review-selection-actions").is_none(),
            "A single tap on Comment should open a draft with the exact quote"
        );
        screenshot(rt, &dir.join("review-phone-selected-code-comment.png"))?;
        let saved = super::drafts::count(&rt.state);
        rt.ime(rune::Ime::Commit("Why is this change needed?".into()));
        step(rt);
        tap(rt, "review-draft-save")?;
        ensure!(
            !super::drafts::open(&rt.state) && super::drafts::count(&rt.state) == saved + 1,
            "Saving a selected-code comment should keep one local note"
        );
        wait(rt, |s| crate::command_ui::navigation::feedback(s, false).is_some())?;
        let feedback = rt.elements().into_iter().find(|element| {
            element.key.as_deref() == Some("navigation-feedback")
                && element.text.as_deref() == Some("Draft saved")
        }).context("Local save confirmation beside the folded pane tabs")?;
        ensure!(
            feedback.visible[2] >= 44.0 && feedback.visible[3] >= 12.0,
            "The folded patch should show the save confirmation"
        );
        screenshot(rt, &dir.join("review-folded-selected-code-saved.png"))?;
        println!(
            "PASS compact Review keeps its linked terminal through fold transitions and sends long-press questions after confirmation"
        );
        return Ok(());
    }
    ensure!(
        rt.find("review-agent-questions").is_none(),
        "A new Review profile should leave the questions pane collapsed until requested",
    );
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(
        rt.find(&format!("review-question/{question}")).is_some()
            && rt
                .elements()
                .iter()
                .all(|node| node.text.as_deref() != Some("Review the last file?")),
        "The PR question panel should show this PR’s anchor and omit the same agent’s other PR",
    );
    rt.key(Key::Text("q".into()).into());
    step(rt);
    prove_inline_marks(rt, dir)?;
    tap_review_tool(rt, "review-close-detail")?;
    tap(rt, TEAM)?;
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("review-search") && item.focused),
        "Slash from a row should focus the filter",
    );
    println!(
        "PASS Review arrows and H/L wrap across lanes, Tab changes lanes, and actions use the focused PR"
    );
    prove_latest_overview(rt)?;
    prove_refresh_cursor(rt)?;
    select_scope(rt, "review-filter/mine")?;
    ensure!(
        rt.find(TEAM).is_none() && rt.find(MINE).is_some(),
        "Mine filter"
    );
    tap(rt, MINE)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })
    .context("expected exact linked Codex terminal")?;
    ensure!(
        rt.find("review-overview").is_none()
            && rt
                .elements()
                .iter()
                .any(|pane| pane.key.as_deref() == Some("review-agent") && pane.rect[2] > 800.0),
        "A linked PR should open with the agent as the main workspace",
    );
    ensure!(
        rt.elements().iter().any(
            |item| item.key.as_deref() == Some("review-detail-heading") && item.rect[3] <= 66.0
        ),
        "Review identity and actions should fit one band at desktop width",
    );
    let agent = rt
        .state
        .review_agent_route()
        .context("Codex review route")?
        .clone();
    rt.key(Key::Text("a".into()).into());
    step(rt);
    let input = super::agent::input_key(&agent);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&input) && item.focused),
        "A in the rail should focus its linked conversation",
    );
    rt.paste("REVIEW_CODEX_INPUT");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_CODEX_INPUT")
    })
    .context("Codex did not receive paste while Review stayed open")?;
    ensure!(
        rt.state.review.open && rt.state.snapshot.selected == original,
        "Typing in the review agent changed the Command terminal or layout"
    );
    let old_visit = agent;
    screenshot(rt, &dir.join("review-agent-primary.png"))?;
    tap_review_tool(rt, "review-context-toggle")?;
    ensure!(
        rt.state.review_agent_route() == Some(&old_visit)
            && rt.find("review-overview").is_some()
            && rt.find("review-mark-seen").is_none(),
        "Opening the PR details should keep the linked conversation and leave secondary actions in Tools",
    );
    tap(rt, "review-tools")?;
    crate::proof::visible_controls(rt, &["review-mark-seen"])?;
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "review-agent-input")?;
    focus_next(rt, "review-overview")?;
    focus_next(rt, MINE)?;
    step(rt);
    ensure!(
        crate::proof::heading_tone(rt, "Queue", true),
        "Review should mark the queue's heading while the keyboard is there"
    );
    screenshot(rt, &dir.join("review-queue-keyboard-heading.png"))?;
    focus_next(rt, &input)?;
    step(rt);
    ensure!(crate::proof::heading_tone(rt, "Queue", false));
    ensure!(
        rt.state.review_agent_route() == Some(&old_visit)
            && rt.state.review.selection_key() == Some("sample/alpha#2"),
        "Cycling focus should keep the selected PR and live agent",
    );
    println!("PASS the keyboard cycles the Review queue, its linked terminal, and PR details");
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    if std::env::var_os("COLLIE_TEST_LEADER_HELP").is_some() {
        let rows = rt.elements();
        let contains = |label| rows.iter().any(|item| item.text.as_deref() == Some(label));
        ensure!(
            contains("Ctrl-A prefix")
                && contains("Focus the Review queue")
                && !contains("Preview task cleanup")
                && !contains("Split right or down"),
            "Review help should show the keys supported by its terminal"
        );
    }
    tap(rt, "close-shortcuts")?;
    if std::env::var_os("COLLIE_TEST_COMMAND_PALETTE").is_some() {
        tap(rt, "review-agent-input")?;
        for query in ["split", "show shells in this space"] {
            rt.key(crate::proof::palette_chord());
            step(rt);
            ensure!(
                rt.find("palette-query").is_some(),
                "Review did not open the Command palette"
            );
            rt.paste(query);
            step(rt);
            ensure!(
                rt.elements()
                    .iter()
                    .any(|node| node.text.as_deref() == Some("No matching commands")),
                "The palette offered {query} from a Review preview"
            );
            rt.key(Key::Escape.into());
            step(rt);
        }
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(&input) && node.focused)
                && rt.state.review_agent_route() == Some(&old_visit)
                && rt.state.snapshot.selected == original,
            "The palette lost the linked Review conversation"
        );
        println!("PASS the palette offers commands for Review and restores the linked terminal");
    }
    if std::env::var_os("COLLIE_TEST_PREFIX_RENAME").is_some() {
        let name = rt
            .state
            .active_terminal_agent(&old_visit.target)
            .context("Linked Codex task")?
            .title
            .clone();
        crate::proof::open_prefix_rename(rt, "review-agent-input", &name)?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("rename-dialog").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some(&input) && node.focused)
                && rt.state.review_agent_route() == Some(&old_visit)
                && rt.state.snapshot.selected == original,
            "Canceling rename should return to the linked Review terminal"
        );
        println!(
            "PASS Ctrl-A comma names the linked Review task and Escape returns to its terminal"
        );
    }
    if std::env::var_os("COLLIE_TEST_LEADER_MAIN").is_some() {
        tap(rt, "review-queue-toggle")?;
        tap(rt, "review-agent-input")?;
        rt.key(terminal_prefix_chord());
        rt.key(Key::Text("o".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(MINE))
                && rt.state.review_agent_route() == Some(&old_visit)
                && rt.state.snapshot.selected == original,
            "Ctrl-A O from an agent terminal did not reveal and focus the selected Review row"
        );
        println!(
            "PASS Ctrl-A O reveals the Review queue and focuses the selected PR with the same live agent"
        );
    }
    tap(rt, "review-agent-input")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("i".into()).into());
    step(rt);
    ensure!(
        rt.state.show_notifications,
        "The optional Ctrl-A prefix did not open the inbox from the linked agent terminal"
    );
    rt.paste("REVIEW_OVERLAY_BLOCKED");
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(Key::Text("REVIEW_AGENT_FOCUS_RESTORED".into()).into());
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_AGENT_FOCUS_RESTORED")
    })
    .context("Closing notifications did not restore the linked agent's keyboard focus")?;
    ensure!(
        !preview_contains(&rt.state.snapshot.review.agent, "REVIEW_OVERLAY_BLOCKED"),
        "Notifications leaked a paste into the agent"
    );
    crate::proof::return_on(rt, "review-agent-toggle")?;
    wait(rt, |s| s.snapshot.review.agent.is_none())?;
    crate::proof::return_on(rt, "review-agent-toggle")?;
    wait(rt, |s| {
        s.review_agent_route().is_some_and(|route| {
            route.target == old_visit.target && route.serial != old_visit.serial
        })
    })?;
    rt.update(|s, _| {
        s.send(collie::worker::Command::ReviewAgentInput(
            old_visit.clone(),
            serde_json::json!({"type":"paste","payload":{"text":"REVIEW_STALE_VISIT"}}).into(),
        ));
    });
    tap(rt, "review-agent-input")?;
    rt.key(Key::Text("REVIEW_REVISITED_AGENT".into()).into());
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_REVISITED_AGENT")
    })?;
    ensure!(
        !preview_contains(&rt.state.snapshot.review.agent, "REVIEW_STALE_VISIT"),
        "Input queued for an earlier visit reached the reselected agent"
    );
    ensure!(
        rt.state
            .review
            .selected_pull()
            .is_some_and(|pull| pull.unanswered == Some(2)),
        "My PR feedback count"
    );
    tap(rt, MINE)?;
    rt.key(Key::Text("d".into()).into());
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.unanswered == Some(0))
    })?;
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.state.review.message.as_deref() == Some("No new feedback to mark seen."),
        "Marking already-seen feedback should explain that there is nothing new",
    );
    tap_review_tool(rt, "review-restore-feedback")?;
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.unanswered == Some(2))
    })?;
    select_scope(rt, "review-filter/team")?;
    ensure!(
        rt.find(MINE).is_none() && rt.find(TEAM).is_some(),
        "Team filter"
    );
    tap_review_search(rt)?;
    rt.paste("queue dispatch");
    step(rt);
    ensure!(
        rt.find(TEAM).is_none() && rt.find(BETA).is_some(),
        "text filter"
    );
    rt.key(Key::Down.into());
    wait(rt, |s| s.review.selection_key() == Some("sample/beta#3"))
        .context("Down in Review search should select the first filtered PR")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(BETA) && item.focused),
        "Review stole keyboard focus from the selected queue row"
    );
    tap_review_search(rt)?;
    rt.key(Key::Backspace.into());
    for _ in 0.."queue dispatch".len() {
        rt.key(Key::Backspace.into());
    }
    step(rt);
    tap(rt, TEAM)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
            && s.review
                .overview
                .as_ref()
                .is_some_and(|result| result.is_ok())
    })
    .context("expected exact linked Claude terminal")?;
    let overview = rt.state.review.overview.as_ref().unwrap().as_ref().unwrap();
    ensure!(
        overview.checks.failed == 1
            && overview.checks.passing == 1
            && overview.checks.pending == 1
            && overview.excerpt.starts_with("Use a bounded cache"),
        "GitHub details normalization"
    );
    let discussion = overview
        .discussion
        .as_ref()
        .context("PR discussion missing from fixture")?;
    ensure!(
        discussion.open_threads == 3 && discussion.threads.len() == 3,
        "Resolved threads should be excluded from the discussion"
    );
    ensure!(
        discussion.conversation[0].verdict.as_deref() == Some("CHANGES_REQUESTED")
            && discussion.conversation[1].url.is_none(),
        "Conversation chronology or provider URL validation"
    );
    tap_review_tool(rt, "review-snooze-next")?;
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.snoozed_until.is_some())
    })?;
    ensure!(
        rt.find(TEAM).is_none(),
        "Snoozed Team PR is visible by default"
    );
    tap(rt, "review-show-snoozed")?;
    let y = |key| rt.find(key).map(|(_, y)| y);
    ensure!(
        y("review-group/snoozed").is_some_and(|group| {
            y(BETA).is_some_and(|active| active < group)
                && y(TEAM).is_some_and(|snoozed| snoozed > group)
        }),
        "Show snoozed should place its rows below the active Team requests",
    );
    tap(rt, TEAM)?;
    rt.key(Key::Text("s".into()).into());
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.snoozed_until.is_none())
    })?;
    ensure!(
        rt.find(TEAM).is_some(),
        "Restoring the review did not put it back in Team PRs"
    );
    rt.key(Key::Text("S".into()).into());
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.snoozed_until.is_some())
    })?;
    rt.key(Key::Text("s".into()).into());
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.snoozed_until.is_none())
    })?;
    rt.update(|_, tx| tx.focus(BETA, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(BETA) && node.focused),
        "The snooze fixture must focus the second Team PR",
    );
    rt.key(Key::Text("s".into()).into());
    wait(rt, |s| {
        s.review
            .feed
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/beta#3" && pull.snoozed_until.is_some())
    })
    .context("Snooze must write to the focused Team PR")?;
    ensure!(
        rt.state
            .review
            .feed
            .pulls
            .iter()
            .any(|pull| { pull.key == "sample/alpha#1" && pull.snoozed_until.is_none() }),
        "Snoozing the focused PR should leave the previous selection unchanged",
    );
    rt.update(|s, _| {
        s.select_review(super::Selection::Pull("sample/beta#3".into()));
        s.snooze_review(collie::review::Snooze::Clear);
    });
    wait(rt, |s| {
        s.review
            .feed
            .pulls
            .iter()
            .any(|pull| pull.key == "sample/beta#3" && pull.snoozed_until.is_none())
    })
    .context("Restoring the extra fixture PR")?;
    rt.update(|s, tx| {
        s.select_review(super::Selection::Pull("sample/alpha#1".into()));
        super::queue::focus(s, tx);
    });
    step(rt);
    println!("PASS snooze only affects the focused Team PR with a different selection");
    let reference = rune::clipboard::memory();
    rt.use_clipboard(&reference);
    rt.key(Key::Text("c".into()).into());
    wait(rt, |_| {
        reference
            .text()
            .is_some_and(|link| link.as_str() == "https://github.com/sample/alpha/pull/1")
    })
    .context("Copy from a review row should write its full GitHub URL")?;
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        rt.state.review.author_filter.as_deref() == Some("teammate")
            && rt
                .elements()
                .iter()
                .any(|row| row.key.as_deref() == Some(TEAM) && row.focused),
        "Filtering to the selected Team PR's author should keep focus in the queue"
    );
    rt.key(Key::Text("u".into()).into());
    step(rt);
    ensure!(
        rt.state.review.author_filter.is_none(),
        "U should clear its own exact author filter"
    );
    println!(
        "PASS Review keyboard actions copy the PR URL, filter to its author, and snooze or restore it"
    );
    for (key, reason) in [(TEAM, "Requested"), (BETA, "Team sample/platform")] {
        let elements = rt.elements();
        let index = elements
            .iter()
            .position(|element| element.key.as_deref() == Some(key))
            .context("Review queue row is missing")?;
        let card = &elements[index];
        ensure!(
            card.label
                .as_deref()
                .is_some_and(|label| label.contains("@teammate") && label.contains(reason)),
            "Review queue label omitted the author or reason for {key}",
        );
        ensure!(
            elements.iter().any(|element| {
                element.path.starts_with(&card.path)
                    && element.text.as_deref() == Some(reason)
                    && element.visible[2] > 0.0
            }),
            "Review queue did not show the reason for {key}",
        );
    }
    let elements = rt.elements();
    let now = crate::ui::unix_time();
    ensure!(
        rt.state.review.feed.pulls.iter().any(|pull| {
            let key = format!("review-pr/{}", pull.key);
            let age = pull
                .updated_at
                .and_then(|updated| crate::ui::relative_age(updated, now));
            age.is_some()
                && elements.iter().any(|row| {
                    row.key.as_deref() == Some(&key)
                        && elements.iter().any(|entry| {
                            entry.path.starts_with(&row.path)
                                && entry.key.as_deref() == Some("review-updated")
                                && entry.text == age
                                && entry.visible[2] > 0.0
                        })
                })
        }),
        "Review queue should show the correct age for a visible PR from GitHub's update timestamp",
    );
    ensure!(
        rt.elements().iter().any(|entry| entry.key.as_deref()
            == Some("review-queue-label/review-pr/sample/alpha#1/Perf")
            && entry.text.as_deref() == Some("Perf")
            && entry.visible[2] > 18.0)
            && rt.find("review-detail-label/Perf").is_some(),
        "A GitHub label should be visible in both the queue and the PR details",
    );
    let entries = rt.elements();
    let geometry = |key: &str| {
        entries
            .iter()
            .find(|entry| entry.key.as_deref() == Some(key))
            .map(|entry| entry.rect)
    };
    let title =
        geometry("review-title/review-pr/sample/alpha#7").context("Default-width PR title")?;
    let author = geometry("review-author/sample/alpha#7").context("Default-width PR author")?;
    ensure!(
        title[2] >= 215.0 && author[1] >= title[1] + title[3] - 1.0,
        "A default-width queue should give the title the headline and show the author below: {title:?} {author:?}"
    );
    screenshot(rt, &dir.join("01-review-queue.png"))?;
    tap(rt, "review-author/sample/alpha#1")?;
    ensure!(
        rt.state.review.author_filter.as_deref() == Some("teammate")
            && rt.state.review.selection_key() == Some("sample/alpha#1")
            && rt.find(BETA).is_some()
            && rt.find("review-pr/sample/alpha#7").is_none()
            && rt.find("review-clear-author").is_some(),
        "A clicked author should filter exact handles without changing the open PR",
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.author_filter.is_none() && rt.find("review-pr/sample/alpha#7").is_some(),
        "Escape from the search input should restore the unfiltered Team queue",
    );
    tap_review_search(rt)?;
    rt.paste("conflict");
    step(rt);
    ensure!(
        rt.find(TEAM).is_some() && rt.find(BETA).is_none(),
        "Review query should match the visible PR status",
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.query.text.is_empty() && rt.find(BETA).is_some(),
        "Escape should restore the queue after a status search",
    );
    tap_review_search(rt)?;
    rt.paste("perf");
    step(rt);
    ensure!(
        rt.find(TEAM).is_some() && rt.find(BETA).is_none(),
        "Review search should match GitHub label names"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(TEAM) && item.focused),
        "Return in the filter should focus the first matching Review row",
    );
    rt.key(Key::Escape.into());
    step(rt);
    println!("PASS Review timestamps and exact author filtering are visible in the queue");
    prove_discussion(rt, dir)?;
    prove_first_review(rt, dir)?;
    tap(rt, TEAM)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;

    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
    })
    .context("waiting for independent tuicr terminal")?;
    ensure!(
        preview_contains(&rt.state.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
            && rt.state.snapshot.selected == original,
        "tuicr launch changed Command or the agent preview"
    );
    let shared = rt
        .state
        .review
        .requested_tuicr
        .clone()
        .context("Missing Review's Rex target")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let socket = std::env::var("COLLIE_SOCKET")?;
    let mut peer = runtime.block_on(collie::backend::Backend::connect(&socket))?;
    let agent = rt
        .state
        .review
        .requested_agent
        .as_ref()
        .map(|request| request.target.clone())
        .context("Review agent target")?;
    runtime.block_on(peer.take_size(&agent, 87, 26))?;
    tap(rt, "review-agent-input")?;
    let agent_clipboard = rune::clipboard::memory();
    rt.use_clipboard(&agent_clipboard);
    agent_clipboard.set_text("REVIEW_CLAUDE_PASTE_");
    rt.key(app_chord('v'));
    rt.key(Key::Text("FIRST".into()).into());
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_CLAUDE_PASTE_FIRST")
    })
    .context("The linked Claude terminal did not receive the paste before the next key")?;
    ensure!(
        !preview_contains(&rt.state.snapshot.review.tuicr, "REVIEW_CLAUDE_PASTE_FIRST"),
        "Agent input went to the tuicr process"
    );
    let input = super::agent::input_key(
        rt.state
            .review_agent_route()
            .context("Linked agent for copy")?,
    );
    prove_copy_line(rt, &input, true)?;
    find_preview_output(rt, &input, true, None)?;
    let geometry = runtime.block_on(peer.capture(&agent))?;
    ensure!(
        geometry.columns == 87 && geometry.rows == 26,
        "Focusing the linked agent changed another client's terminal size"
    );
    runtime.block_on(peer.release())?;
    println!(
        "PASS Review agent input reaches Claude and Codex independently and leaves Rex size alone"
    );
    tap(rt, "review-agent-input")?;
    wait(rt, agent_fills_panel).with_context(|| {
        let frame = rt.state.snapshot.review.agent.as_ref().and_then(|frame| frame.as_ref().ok());
        format!(
            "Clicking the agent did not take its panel's grid once Rex freed it: panel {:?}, frame {:?}, error {:?}, command shows it {}, interactive {}",
            rt.state.review.agent_size,
            frame.map(|frame| (frame.columns, frame.height(), frame.rows.len())),
            rt.state.snapshot.review.agent_input_error,
            rt.state.snapshot.selected.as_ref() == Some(&agent),
            rt.state.snapshot.interactive,
        )
    })?;
    println!("PASS the linked agent terminal fills its Review panel once no other client sizes it");
    runtime.block_on(peer.take_size(&shared, 80, 24))?;
    tap(rt, "review-tuicr-input")?;
    discover_shortcut(rt, "paste", "Paste into the focused terminal")?;
    rt.use_clipboard(&agent_clipboard);
    agent_clipboard.set_text("separate ");
    rt.key(app_chord('v'));
    rt.key(Key::Text("input".into()).into());
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR_ACK: separate input")
    })
    .context(
        "tuicr should receive the desktop paste before the next key on its independent Rex block",
    )?;
    ensure!(
        rt.state.snapshot.review.tuicr_interactive && !rt.state.snapshot.review.tuicr_owns_size,
        "Focusing the Review terminal took another client's size"
    );
    let frame = runtime.block_on(peer.capture(&shared))?;
    ensure!(
        frame.columns == 80 && frame.rows == 24,
        "Review changed the other client's grid"
    );
    runtime.block_on(peer.release())?;
    tap(rt, "review-tuicr-input")?;
    wait(rt, |s| s.snapshot.review.tuicr_owns_size)
        .context("Clicking tuicr did not request the newly available terminal size")?;
    println!(
        "PASS Review accepts the first paste on click without taking another Rex client's grid"
    );
    ensure!(
        !preview_contains(&rt.state.snapshot.review.agent, "separate input"),
        "tuicr input reached the agent terminal"
    );
    tap(rt, "review-agent-input")?;
    rt.use_clipboard(&agent_clipboard);
    agent_clipboard.set_text("REVIEW_MENU_PASTE");
    open_preview_menu(rt, "review-tuicr-input")?;
    rt.resolve_popup(Some("paste"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "TUICR_ACK: REVIEW_MENU_PASTE")
    })
    .context("Pasting from the tuicr menu did not reach the clicked pane")?;
    ensure!(
        !preview_contains(&rt.state.snapshot.review.agent, "REVIEW_MENU_PASTE"),
        "The Review menu paste went to the previously focused agent",
    );
    open_preview_menu(rt, &input)?;
    rt.resolve_popup(Some("find"))?;
    step(rt);
    ensure!(
        rt.find("terminal-search-input").is_some(),
        "The agent menu did not open Find"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some(&input) && item.focused),
        "Closing Find should return focus to the agent whose menu opened it"
    );
    tap(rt, "review-tuicr-input")?;
    prove_tuicr_link_menu(rt)?;
    prove_copy_line(rt, "review-tuicr-input", false)?;
    find_preview_output(
        rt,
        "review-tuicr-input",
        false,
        Some(&dir.join("review-tuicr-find.png")),
    )?;
    println!("PASS Find matches Unicode in just the focused agent or tuicr pane");
    println!("PASS Review copies wide and combining characters from both visible terminals");
    println!("PASS Review contextual copy, paste, and Find target the clicked terminal");
    screenshot(rt, &dir.join("02-review-tuicr.png"))?;

    tap_review_tool(rt, "review-native")?;
    wait(
        rt,
        |s| matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 5),
    )
    .context("waiting for native diff")?;
    let native_agent = rt
        .state
        .review_agent_route()
        .context("Agent alongside the native diff")?;
    let native_agent = super::agent::input_key(native_agent);
    focus_next(rt, &native_agent)?;
    find_preview_output(
        rt,
        &native_agent,
        true,
        Some(&dir.join("review-native-agent-find.png")),
    )?;
    focus_next(rt, TEAM)?;
    focus_next(rt, "diff-scroll")?;
    rt.key(app_chord('f'));
    step(rt);
    ensure!(
        rt.find("diff-find-input").is_some() && rt.find("terminal-search-input").is_none(),
        "Command-F must search the patch when the native diff is focused",
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.file().unwrap().path == "src/a small b test.rs",
        "Git path with spaces"
    );
    wait(rt, |s| {
        let review = &s.review;
        let Some(file) = review.file() else {
            return false;
        };
        let has = |wanted: &str, ink: crate::theme::Role| {
            file.lines.iter().enumerate().any(|(index, line)| {
                review
                    .syntax
                    .spans((review.patch_revision, review.file), index)
                    .any(|span| {
                        span.color == Some(crate::ui::color(ink))
                            && line
                                .text
                                .get(span.start as usize..span.end as usize)
                                .is_some_and(|text| text.starts_with(wanted))
                    })
            })
        };
        // Reuse the loaded patch to catch cached colors from a previous
        // theme. No new syntax request or file switch should be necessary.
        let original = crate::theme::active();
        let matches = crate::theme::Theme::ALL.into_iter().all(|theme| {
            crate::theme::install(theme);
            has("fn", crate::theme::SYNTAX_KEYWORD)
                && has("// A long normal line", crate::theme::SYNTAX_COMMENT)
                && has("42", crate::theme::SYNTAX_LITERAL)
        });
        crate::theme::install(original);
        matches
    })
    .context("Syntax colors for a Rust keyword, comment, and changed literal")?;
    screenshot(rt, &dir.join("review-syntax-colors.png"))?;
    println!("PASS native Review colors real Rust syntax while keeping source byte positions");
    let file = rt.state.review.file;
    let syntax_key = (rt.state.review.patch_revision, file);
    let retains_colors = |r: &super::ReviewState| {
        r.patch_file(file).is_some_and(|patch| {
            patch
                .lines
                .iter()
                .enumerate()
                .any(|(index, _)| r.syntax.spans(syntax_key, index).next().is_some())
        })
    };
    rt.key(Key::Text("n".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file != file && retains_colors(&rt.state.review),
        "Crossing into the next file should retain syntax colors on the neighboring Rust file"
    );
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file == file && retains_colors(&rt.state.review),
        "Returning to a nearby file should show its existing colors immediately"
    );
    screenshot(rt, &dir.join("review-syntax-returned.png"))?;
    println!("PASS neighboring diff files keep syntax colors while moving through the patch");
    let hunk = rt
        .state
        .review
        .file()
        .and_then(|file| {
            file.hunks
                .iter()
                .copied()
                .find(|&line| file.lines[line].text.contains("check_ratio"))
        })
        .context("The multi-hunk patch fixture is missing its function context")?;
    rt.key(app_chord('p'));
    step(rt);
    crate::proof::return_on(rt, "diff-pick-hunks")?;
    rt.paste("check ratio");
    step(rt);
    ensure!(
        rt.find(&format!("diff-hunk-pick/{hunk}")).is_some(),
        "Go to hunk missed the function name"
    );
    screenshot(rt, &dir.join("review-hunk-outline.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.file == file
            && rt.state.review.highlight == Some(hunk)
            && rt.find("diff-file-picker-dialog").is_none(),
        "Go to hunk should keep this file and jump to exactly the selected hunk",
    );
    rt.state.review.highlight = None;
    rt.update(|_, tx| tx.scroll_to_instant("diff-scroll", 0.0, 0.0));
    step(rt);
    println!("PASS the patch picker finds a hunk by function and opens it without changing files");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let copied = |expected: &str| {
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == expected)
    };
    ensure!(
        rt.find("diff-copy-path").is_none(),
        "Patch path copying belongs in Options"
    );
    tap_patch_option(rt, "diff-copy-path")?;
    ensure!(
        copied("src/a small b test.rs"),
        "Copied path did not preserve the filename with spaces"
    );
    tap_patch_option(rt, "diff-layout")?;
    ensure!(
        rt.state.review.display.layout == Layout::Split,
        "split layout command"
    );
    tap(rt, "diff-old-line/2")?;
    ensure!(
        copied("src/a small b test.rs:2"),
        "The left gutter must copy the original line number"
    );
    context_line(rt, "diff-old-line/2")?;
    rt.resolve_popup(Some("line-text"))?;
    ensure!(
        copied("    12"),
        "Copy line text must preserve indentation and omit the diff sign"
    );
    context_line(rt, "diff-old-line/2")?;
    rt.resolve_popup(Some("copy-report-link"))
        .context("Old-side line actions should offer a link for a report")?;
    ensure!(
        copied(
            "#collie-review?pr=sample%2Falpha%231&amp;file=src%2Fa%20small%20b%20test.rs&amp;line=2&amp;side=old&amp;text=12"
        ),
        "The report link must preserve the PR, exact old side, line and verification text"
    );
    screenshot(rt, &dir.join("03-review-native-split.png"))?;
    let action_reason = format!("review-status/{TEAM}/0");
    let reason_width = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| {
                node.key.as_deref() == Some(&action_reason)
                    && node.text.as_deref() == Some("Conflict")
                    && node.visible[3] > 0.0
            })
            .map(|node| node.visible[2])
    };
    let wide_reason = reason_width(rt).context("The wide queue should show the conflict")?;
    ensure!(wide_reason > 34.0, "The wide queue clipped the conflict");
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    tap_patch_option(rt, "diff-layout")?;
    tap_patch_option(rt, "diff-wrap")?;
    ensure!(
        rt.state.review.display.layout == Layout::Stacked && rt.state.review.display.wrap_lines,
        "stacked wrapped diff"
    );
    tap(rt, "diff-options")?;
    tap(rt, "diff-new-line/1")?;
    ensure!(
        copied("src/a small b test.rs:1"),
        "A stacked row must copy the new line number from the right gutter"
    );
    ensure!(
        rt.elements().iter().any(|item| {
            item.key
                .as_deref()
                .is_some_and(|key| key.starts_with("review-line-"))
                && item.rect[3] > 40.0
        }),
        "wrap did not create a multi-line diff row"
    );
    tap(rt, "diff-options")?;
    tap(rt, "patch-options-navigate")?;
    let (x, y) = rt
        .find("diff-next-hunk")
        .context("narrow layout hides hunk navigation")?;
    ensure!(
        x > 0.0 && x < 1040.0 && y > 0.0 && y < 640.0,
        "narrow navigation is off screen"
    );
    screenshot(rt, &dir.join("07-review-narrow.png"))?;
    let options_fit = |rt: &Runtime<State>| {
        let (options, _) = rt
            .presented("diff-option-controls")
            .context("Visible patch options")?;
        let (detail, _) = rt.presented("review-detail").context("Review detail")?;
        ensure!(
            options[0] >= detail[0] - 1.0 && options[0] + options[2] <= detail[0] + detail[2] + 1.0,
            "Patch options cover the queue instead of staying inside the detail pane. Options {options:?}; detail {detail:?}"
        );
        Ok::<(), anyhow::Error>(())
    };
    options_fit(rt)?;
    ensure!(
        rt.find("review-key-hints").is_none(),
        "Keyboard hints should make room for PR rows while working in the patch"
    );
    tap_review_search(rt)?;
    step(rt);
    ensure!(
        rt.find("diff-option-controls").is_none(),
        "Clicking outside Patch options should close it on the same press"
    );
    crate::proof::visible_controls(rt, &["review-key-hints/escape"])
        .context("The focused narrow Review queue should keep Escape visible")?;
    ensure!(
        reason_width(rt).is_some_and(|width| width >= wide_reason - 1.0),
        "The narrow queue clipped the action reason by showing secondary metadata. Wide {wide_reason:?}, narrow {:?}",
        reason_width(rt),
    );
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    for _ in 0..20 {
        step(rt);
    }
    ensure!(
        reason_width(rt).is_some_and(|width| width >= wide_reason - 1.0)
            && rt.elements().into_iter().any(|node| {
                node.key.as_deref() == Some(TEAM)
                    && node.help.as_deref().is_some_and(|help| {
                        help.contains("Claude")
                            && help.contains("Open diff terminal")
                            && help.contains("@teammate")
                    })
            }),
        "At 125%, the reason should be readable and the agent, diff, and author discoverable"
    );
    tap(rt, "diff-options")?;
    options_fit(rt)?;
    screenshot(rt, &dir.join("review-queue-action-reason-125.png"))?;
    tap(rt, "diff-options")?;
    ensure!(
        rt.find("diff-option-controls").is_none(),
        "The Options button should still toggle"
    );
    crate::proof::laptop_scale(rt, false);
    println!("PASS Review preserves the primary action reason in the narrow queue and at 125%");
    println!("PASS Patch options stay inside Review detail at both laptop sizes");
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    tap_patch_option(rt, "diff-wrap")?;
    tap_patch_option(rt, "diff-layout")?;
    tap(rt, "diff-options")?;
    tap_patch_file(rt, 2)?;
    ensure!(
        rt.find("diff-option-controls").is_none(),
        "Selecting a file should dismiss Patch options and keep the click"
    );
    let file = rt.state.review.file().expect("file after file click");
    ensure!(
        file.path == "src/café relocated.txt" && file.old_path.as_deref() == Some("src/café.txt"),
        "UTF-8 rename"
    );
    tap(rt, "diff-old-line/11")?;
    ensure!(
        copied("src/café.txt:11"),
        "A renamed file's left gutter must refer to the original path"
    );
    tap(rt, "diff-new-line/11")?;
    ensure!(
        copied("src/café relocated.txt:11"),
        "A renamed file's right gutter must refer to the new path"
    );
    tap_patch_option(rt, "diff-find")?;
    rt.paste("previous wording");
    rt.key(Key::Enter.into());
    tap_patch_option(rt, "diff-find")?;
    rt.key(Key::Text("y".into()).into());
    step(rt);
    ensure!(
        copied("src/café.txt:11"),
        "Keyboard copy of a highlighted deletion must use the original path"
    );
    tap_patch_option(rt, "diff-find")?;
    for _ in "previous wording".chars() {
        rt.key(Key::Backspace.into());
    }
    rt.key(Key::Enter.into());
    tap_patch_option(rt, "diff-find")?;
    context_line(rt, "diff-new-line/11")?;
    rt.update(|s, tx| s.review.set_file(1, tx));
    rt.resolve_popup(Some("line-text"))?;
    ensure!(
        copied("src/café.txt:11"),
        "A menu from an earlier file changed the clipboard after navigation"
    );
    println!(
        "PASS copying Review paths, side-specific locations, and text preserves spaces, Unicode, and the selected file"
    );
    ensure!(rt.state.review.file().unwrap().binary, "Binary patch");
    tap(rt, "review-back")?;
    wait(rt, |s| {
        s.snapshot.review.agent.is_none()
            && s.snapshot.review.tuicr.is_none()
            && !s.snapshot.review.tuicr_interactive
    })?;
    ensure!(
        rt.state.snapshot.selected == original,
        "Command selection changed"
    );

    tap_question(rt, question)?;
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "src/large.txt")
    })?;
    let state = &rt.state.review;
    let file = state.file().unwrap();
    let line = state
        .highlight
        .context("deep link did not highlight a changed line")?;
    ensure!(file.lines[line].new == Some(23981), "wrong linked line");
    let key = diff_key(state.file, file.row(line, state.split()));
    for _ in 0..5 {
        step(rt);
    }
    let (_, y) = rt
        .find(&key)
        .context("linked row not mounted after virtual scroll")?;
    ensure!((228.0..640.0).contains(&y), "linked row not visible at {y}");
    let count = rt
        .elements()
        .iter()
        .filter(|entry| {
            entry
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("review-line-"))
        })
        .count();
    ensure!(count < 300, "the large patch mounted {count} rows");
    let marker = format!("diff-question/{question}");
    ensure!(
        rt.find(&marker).is_some(),
        "The exact linked code line needs its question marker"
    );
    {
        let s = &rt.state;
        let file = s.review.file;
        let patch = s.review.file().context("Large patch with a question")?;
        let Detail::Diff(diff) = &s.review.detail else {
            anyhow::bail!("Expected the linked diff");
        };
        let unrelated = super::linked_file(diff, "src/removed.txt")
            .context("Unmarked file below the large patch")?;
        let marks = super::anchor_marks::for_file(s, file, patch);
        ensure!(!marks.is_empty());
        let start = Instant::now();
        let mut reused = true;
        for _ in 0..16 {
            ensure!(super::anchor_marks::for_file(s, unrelated, &diff.files[unrelated]).is_empty());
            let current = super::anchor_marks::for_file(s, file, patch);
            reused &= std::rc::Rc::ptr_eq(&current, &marks);
        }
        if std::env::var_os("COLLIE_TEST_REVIEW_MARK_TIMINGS").is_some() {
            println!(
                "Question marker projections for 16 adjacent file renders: {:?}",
                start.elapsed()
            );
        }
        ensure!(
            reused,
            "An unmarked neighbor must not rebuild question markers for 24,000 lines"
        );
    }
    tap(rt, "review-agent-toggle")?;
    tap(rt, &marker)?;
    step(rt);
    let ask = format!("review-ask/{question}");
    ensure!(
        rt.state.review.show_agent
            && rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(&ask) && node.focused),
        "A code-line marker should reveal and focus its own question",
    );
    screenshot(rt, &dir.join("04-review-anchor.png"))?;
    tap_patch_option(rt, "diff-find")?;
    rt.paste("Numbered changed fixture line");
    let selected_line = |rt: &Runtime<State>| {
        rt.state
            .review
            .highlight
            .and_then(|index| rt.state.review.file()?.lines.get(index)?.new)
    };
    for (reverse, expected) in [(false, 23982), (false, 23983), (true, 23982)] {
        let mut enter: rune::KeyEvent = Key::Enter.into();
        enter.mods.shift = reverse;
        rt.key(enter);
        step(rt);
        ensure!(
            selected_line(rt) == Some(expected),
            "Find from the deeply linked line (previous={reverse}) should select {expected}, got {:?}",
            selected_line(rt)
        );
    }
    rt.paste(" 23990");
    rt.key(Key::Enter.into());
    step(rt);
    let found = rt
        .state
        .review
        .highlight
        .context("Find did not select a line")?;
    let file = rt
        .state
        .review
        .file()
        .context("Find lost the selected file")?;
    ensure!(
        file.lines[found].new == Some(23991),
        "Find matched the wrong line: {:?}",
        file.lines[found].new
    );
    let (_, y) = rt
        .find(&diff_key(
            rt.state.review.file,
            file.row(found, rt.state.review.split()),
        ))
        .context("Find did not reveal its result")?;
    ensure!((253.0..675.0).contains(&y), "Find result is not visible");
    crate::proof::visible_controls(rt, &[super::diff::MATCH_MARK])?;
    screenshot(rt, &dir.join("09-review-find.png"))?;
    tap(rt, "diff-find-input")?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(!rt.state.review.finder.open, "Escape did not close Find");
    ensure!(
        rt.find(super::diff::MATCH_MARK).is_none(),
        "Closing Find should remove its text mark"
    );
    tap(rt, &format!("review-question/{question}"))?;
    ensure!(
        rt.state.review.highlight == Some(line),
        "The question beside the patch did not restore its linked line"
    );

    select_scope(rt, "review-filter/mine")?;
    tap(rt, MINE)?;
    wait(rt, |s| s.review.selection_key() == Some("sample/alpha#2"))?;
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        matches!(s.review.detail, Detail::Diff(_)) && !s.review.pending
    })?;
    let restored = rt
        .state
        .review
        .file()
        .context("Returning to the PR did not load its patch")?;
    ensure!(
        restored.path == "src/large.txt"
            && rt
                .state
                .review
                .highlight
                .and_then(|index| restored.lines.get(index))
                .is_some_and(|line| line.new == Some(23981)),
        "Returning to the Team PR lost its last file or line"
    );
    step(rt);
    screenshot(rt, &dir.join("review-bookmarked-line.png"))?;
    println!("PASS Review restores the last Git line after visiting another PR");

    tap(rt, "review-pr/sample/alpha#7")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        s.review
            .message
            .as_ref()
            .is_some_and(|msg| msg.contains("before a hunk is complete"))
    })?;
    tap(rt, "review-pr/sample/alpha#9")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| {
        s.review
            .message
            .as_ref()
            .is_some_and(|msg| msg.contains("gh returned an error"))
    })?;
    let root = std::env::var("REVIEW_FIXTURE")?;
    let failure = Path::new(&root).join("failure");
    std::fs::write(&failure, "")?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| !s.review.feed.errors.is_empty())?;
    ensure!(
        rt.find(TEAM).is_some() && rt.find(BETA).is_some(),
        "a failed refresh discarded last successful feed"
    );
    screenshot(rt, &dir.join("05-review-provider-failure.png"))?;
    std::fs::remove_file(failure)?;
    tap(rt, "review-refresh")?;
    wait(rt, |s| {
        !s.review.feed.refreshing && s.review.feed.errors.is_empty()
    })?;
    wait(rt, |s| {
        s.attention
            .notifications
            .iter()
            .any(|event| event.title == "Review feed recovered")
    })?;
    tap(rt, "hide-toasts")?;
    select_scope(rt, "review-filter/agents")?;
    let worktree = rt
        .state
        .review
        .feed
        .agent_reviews
        .iter()
        .find(|review| review.health == "current" && review.title == "Review the pinned commits")
        .context("real local registry missing the current manifest review")?
        .slug
        .clone();
    tap(rt, &format!("review-worktree/{worktree}"))?;
    tap(rt, "review-tools")?;
    ensure!(
        rt.find("review-native").is_some() && rt.find("review-open-github").is_none(),
        "The manifest should offer its native patch and keep GitHub actions scoped to PRs"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        matches!(rt.state.review.detail, Detail::Overview),
        "One click on an agent review should select it",
    );
    let local_agents = rt.state.review_companions();
    ensure!(
        local_agents.len() == 2,
        "Local review should offer both agents in the checkout"
    );
    let claude = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.title == "Claude fixture" && agent.archived_at.is_none())
        .context("Claude conversation in the local checkout")?;
    tap(rt, &format!("review-agent/{}", claude.id))?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })
    .context("Choosing the exact local Claude agent before reconnect")?;
    tap(rt, &format!("review-worktree/{worktree}"))?;
    tap(rt, &format!("review-worktree/{worktree}"))?;
    let local_ready = wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "src/a small b test.rs")
    });
    screenshot(rt, &dir.join("06-review-local-tuicr.png"))?;
    if let Err(error) = local_ready {
        let frame = rt
            .state
            .snapshot
            .review
            .tuicr
            .as_ref()
            .map(|result| result.as_ref().map(|frame| frame.contents()));
        anyhow::bail!(
            "The installed tuicr did not show the patch. {error:#}\nReview message: {:?}\nTerminal: {frame:?}",
            rt.state.review.message
        );
    }
    tap(rt, "review-tuicr-input")?;
    wait(rt, |s| {
        s.snapshot.review.tuicr_interactive
            && s.snapshot.review.tuicr.as_ref().is_some_and(|result| {
                result
                    .as_ref()
                    .is_ok_and(|frame| frame.height() == s.review.tuicr_size.1)
            })
    })
    .context("fitting the real tuicr pane")?;
    let local = rt
        .state
        .review
        .requested_tuicr
        .clone()
        .context("local tuicr target vanished")?;
    let before_scroll = preview_contents(&rt.state.snapshot.review.tuicr)
        .context("local tuicr frame is missing")?;
    let (x, y) = rt
        .find("review-tuicr-input")
        .context("Missing local tuicr viewport")?;
    rt.wheel_event(rune::WheelEvent::new(0.0, -300.0).at(x, y).notch(true));
    let started = Instant::now();
    let mut observed = None;
    let mut last_change = started;
    let scrolled = loop {
        step(rt);
        let contents = preview_contents(&rt.state.snapshot.review.tuicr);
        if contents != observed {
            observed = contents;
            last_change = Instant::now();
        }
        if last_change.elapsed() >= Duration::from_millis(50)
            && let Some(contents) = &observed
            && contents != &before_scroll
        {
            // The app can publish intermediate tuicr paints before the wheel
            // reply. Compare the settled screen across the workspace switch.
            break contents.clone();
        }
        ensure!(
            started.elapsed() < Duration::from_secs(10),
            "Scrolling the installed tuicr did not reach a stable position"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    tap(rt, "review-back")?;
    wait(rt, |s| !s.snapshot.review.tuicr_interactive)?;
    tap(rt, "show-review")?;
    let restored = wait(rt, |s| {
        preview_contents(&s.snapshot.review.tuicr).is_some_and(|contents| contents == scrolled)
    });
    if let Err(error) = restored {
        screenshot(rt, &dir.join("review-tuicr-restore-mismatch.png"))?;
        let actual = preview_contents(&rt.state.snapshot.review.tuicr);
        anyhow::bail!(
            "Restoring tuicr at the last reading position: {error:#}\nExpected {scrolled:?}\nActual {actual:?}"
        );
    }
    ensure!(
        rt.state.review.requested_tuicr.as_ref() == Some(&local),
        "local review moved when returning to Review"
    );
    crate::proof::open_diagnostics(rt)?;
    let revision = rt.state.revision;
    let (x, y) = rt
        .find("connection-reconnect")
        .context("Reconnect is unavailable")?;
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    // Leave the UI idle long enough that only the latest worker snapshot is consumed.
    std::thread::sleep(Duration::from_millis(500));
    wait(rt, |s| {
        s.revision > revision
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
            && preview_contents(&s.snapshot.review.tuicr)
                .is_some_and(|contents| contents == scrolled)
    })
    .context("Reconnect did not restore both Review previews")?;
    tap(rt, "connection-close")?;
    println!(
        "PASS reconnect restores both Review previews even when Collie misses the connecting snapshot"
    );
    prove_wide_patch(rt, dir, wide_question)?;
    prove_slow_provider(rt)?;
    prove_review_launch(rt, dir)?;
    prove_launch_checkout(rt, dir)?;
    prove_switch_agents(rt, dir)?;
    if let Ok(seconds) = std::env::var("COLLIE_REVIEW_SOAK_SECONDS") {
        let duration =
            Duration::from_secs(seconds.parse().context("invalid Review soak duration")?);
        soak(rt, question, duration)?;
    }
    println!(
        "PASS Collie Review queue filters, provider linkage, independent tuicr, native diff views, virtual deep link, failure and refresh recovery"
    );
    Ok(())
}

fn context_line(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let (x, y) = rt.find(key).with_context(|| format!("Diff gutter {key}"))?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    step(rt);
    ensure!(rt.popup_menu().is_some(), "Diff gutter menu did not open");
    Ok(())
}

fn prove_slow_provider(rt: &mut Runtime<State>) -> Result<()> {
    let root = std::env::var("REVIEW_FIXTURE")?;
    let slow = Path::new(&root).join("slow-diff");
    std::fs::write(&slow, "")?;
    select_scope(rt, "review-filter/team")?;
    tap(rt, BETA)?;
    tap_review_tool(rt, "review-native")?;
    ensure!(
        rt.state.review.pending,
        "slow fixture did not start loading"
    );
    tap(rt, "review-back")?;
    if !rt.state.snapshot.interactive {
        tap(rt, "terminal")?;
        wait(rt, |s| s.snapshot.interactive)?;
    }
    command(rt, "SLOW_DIFF_INPUT_STAYS_LIVE")?;
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|frame| {
            frame
                .contents()
                .matches("SLOW_DIFF_INPUT_STAYS_LIVE")
                .count()
                >= 2
        })
    })?;
    ensure!(
        rt.state.review.pending,
        "Terminal input waited on the provider operation"
    );
    wait(rt, |s| !s.review.pending).context("slow diff never completed")?;
    std::fs::remove_file(slow)?;
    tap(rt, "show-review")?;
    println!("PASS a pending provider diff leaves the Command terminal responsive");
    Ok(())
}

fn prove_task_links(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    const THREAD: &str = "https://example.slack.com/archives/C0123ABCD/p1764600000123456";
    let agent = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.title == "Codex fixture")
        .context("Codex fixture is missing")?
        .clone();
    crate::proof::select_inspector_panel(rt, "inspector-activity")?;
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", "task-links"));
    step(rt);
    ensure!(
        rt.find("task-links").is_some()
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("Add link")),
        "A task without links should offer Add link in the Activity footer"
    );
    tap(rt, "task-links")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some("task-link-url")),
        "Add link should focus the link field"
    );
    rt.paste(THREAD);
    rt.key(Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        s.attention
            .task_links
            .iter()
            .any(|link| link.agent == agent.id && link.url == THREAD)
    })
    .context("Saving a Slack thread on the selected task")?;
    let link = rt
        .state
        .attention
        .task_links
        .iter()
        .find(|link| link.url == THREAD)
        .context("Saved link")?
        .clone();
    ensure!(
        link.title.starts_with("Slack thread · "),
        "An unlabelled Slack thread should be named by its date, got {:?}",
        link.title
    );
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(link.title.as_str()))
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("1 link")),
        "The open list should show the thread by name and the footer should count it"
    );
    screenshot(rt, &dir.join("command-task-links.png"))?;
    prove_wait_link(rt, dir, &agent.target, &link)?;
    tap(rt, &format!("task-link-remove/{}", link.id))?;
    wait(rt, |s| {
        s.attention.task_links.iter().all(|kept| kept.id != link.id)
    })
    .context("Removing the task's link")?;
    tap(rt, "task-links")?;
    println!("PASS a task keeps a pasted Slack thread by name in Activity and removes it");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.focus(format!("block/{}", agent.target.block), true));
    step(rt);
    rt.key(Key::Text("y".into()).into());
    step(rt);
    ensure!(
        clipboard.text().is_some_and(|text| text.as_str()
            == format!(
                "Collie session \"{}\"\ncollie-hq session {}",
                agent.title, agent.id
            )),
        "Y on an agent row should copy its session reference, got {:?}",
        clipboard.text()
    );
    println!("PASS Y on an agent row copies a session reference that collie-hq session expands");
    Ok(())
}

/// An HTML page the task's agent wrote lists under Pages in Activity and opens in the Browser
/// view. HQ's hooks record real pages; here the fixture page is planted in the snapshot, again
/// whenever HQ's refresh replaces it.
fn prove_task_pages(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let agent = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.title == "Codex fixture")
        .context("Codex fixture is missing")?
        .clone();
    let page = dir.join("pages").join("design overview.html");
    std::fs::create_dir_all(page.parent().context("Page folder")?)?;
    std::fs::write(&page, "<title>Design overview</title><p>Fixture page</p>")?;
    let page = page.canonicalize()?;
    let path = page.to_string_lossy().into_owned();
    let plant = |rt: &mut Runtime<State>| {
        let planted = collie::hq::TaskPage {
            agent: agent.id.clone(),
            path: path.clone(),
            seen: crate::ui::unix_time() * 1000,
            modified: crate::ui::unix_time() * 1000,
        };
        rt.update(|s, _| {
            if !s.attention.task_pages.contains(&planted) {
                s.attention.task_pages.push(planted);
            }
        });
        step(rt);
    };
    crate::proof::select_inspector_panel(rt, "inspector-activity")?;
    plant(rt);
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", "task-pages"));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("1 page")),
        "A task with a page should count it in the Activity footer"
    );
    plant(rt);
    tap(rt, "task-pages")?;
    plant(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("design overview.html")),
        "The open list should name the page"
    );
    screenshot(rt, &dir.join("command-task-pages.png"))?;
    tap(rt, "task-page/0")?;
    #[cfg(target_os = "macos")]
    {
        ensure!(
            rt.find("local-html-surface").is_some() && rt.take_url_requests().is_empty(),
            "A page should open in the Browser view, not outside Collie"
        );
        ensure!(
            matches!(&rt.state.html.web_link(), Some(link) if link.file_path().as_deref() == Some(page.as_path())),
            "The Browser view should show the page's file"
        );
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find("local-html-surface").is_none());
    }
    rt.update(|s, _| s.attention.task_pages.retain(|kept| kept.path != path));
    if rt.find("task-page-list").is_some() {
        tap(rt, "task-pages")?;
    }
    println!("PASS a page the task's agent wrote lists under Pages and opens in the Browser view");
    Ok(())
}

/// Park the task on the thread it keeps, through the dialog's link chips, then return.
fn prove_wait_link(
    rt: &mut Runtime<State>,
    dir: &Path,
    target: &Target,
    link: &collie::hq::TaskLink,
) -> Result<()> {
    crate::proof::tap_terminal_action(rt, "park-task")?;
    step(rt);
    tap(rt, "wait-mode-manual")?;
    rt.update(|_, tx| tx.focus("wait-note", true));
    rt.paste("API review sign-off");
    step(rt);
    tap(rt, &format!("wait-link-pick/{}", link.id))?;
    ensure!(
        rt.state.wait_link.text == link.url,
        "Choosing the kept thread should fill the wait's link"
    );
    // Let the segmented control's fill finish moving before the picture.
    rt.frame(0.5);
    screenshot(rt, &dir.join("park-task-link.png"))?;
    for (mode, shot) in [
        ("wait-mode-time", "park-task-time.png"),
        ("wait-mode-pr", "park-task-pr.png"),
    ] {
        tap(rt, mode)?;
        rt.frame(0.5);
        screenshot(rt, &dir.join(shot))?;
    }
    tap(rt, "wait-mode-time")?;
    tap(rt, "wait-calendar-toggle")?;
    // Let the segmented control's fill finish moving before the picture.
    rt.frame(0.5);
    screenshot(rt, &dir.join("park-task-calendar.png"))?;
    tap(rt, "wait-mode-manual")?;
    tap(rt, "wait-save")?;
    wait(rt, |s| {
        s.wait_target.is_none()
            && s.attention.waits.iter().any(|wait| {
                &wait.target == target
                    && wait.link.as_deref() == Some(link.url.as_str())
                    && wait.link_title.as_deref() == Some(link.title.as_str())
                    && wait.note == "API review sign-off"
            })
    })
    .context("Parking the task on its kept thread")?;
    // The sidebar row's note is the link: its icon, and a click that opens the thread.
    let note = format!("task-wait-link/{}", target.block);
    rt.update(|_, tx| tx.scroll_into_view_in("command-agents-scroll", &note));
    step(rt);
    let _ = rt.take_url_requests();
    tap(rt, &note)?;
    let opened = rt.take_url_requests();
    ensure!(
        opened.contains(&link.url),
        "Clicking a linked wait's note should open its link, got {opened:?}"
    );
    let id = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .map(|wait| wait.id.clone())
        .context("The saved wait")?;
    let owner = target.clone();
    rt.update(|s, tx| s.return_from_wait(&id, &owner, tx));
    wait(rt, |s| {
        s.attention.waits.iter().all(|wait| &wait.target != target)
    })
    .context("Returning from the wait")?;
    println!("PASS Park task waits on a thread the task keeps, chosen from its link chips");
    Ok(())
}

fn prove_link_editor(rt: &mut Runtime<State>) -> Result<()> {
    let agent = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.title == "Codex fixture")
        .context("Codex fixture is missing")?
        .clone();
    tap(rt, &format!("block/{}", agent.target.block))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.target == agent.target)
    })?;
    // Linking lives in the pull request view, which the Activity footer's PR link opens.
    tap(rt, "activity-task-prs")?;
    ensure!(
        rt.state.inspecting_pulls(),
        "The Activity footer's PR link should open the pull request view"
    );
    tap(rt, "terminal-link-pr")?;
    rt.paste("https://github.com/Sample/Alpha/pull/16#discussion_r32");
    rt.key(Key::Enter.into());
    step(rt);
    wait(rt, |s| {
        s.attention
            .review_links
            .iter()
            .any(|link| link.key == "sample/alpha#16" && link.agent == agent.id)
    })
    .context("linking a GitHub coordinate to the selected Codex terminal")?;
    crate::proof::select_inspector_panel(rt, "inspector-activity")?;
    ensure!(
        rt.state
            .attention
            .review_links
            .iter()
            .filter(|link| link.key == "sample/alpha#16")
            .count()
            == 1,
        "PR link leaked to another agent"
    );
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-activity-scroll", "activity-task-prs"));
    step(rt);
    ensure!(rt.find("terminal-unlink/sample/alpha#16").is_none());
    tap(rt, "activity-task-prs")?;
    tap(rt, "inspector-pr/sample/alpha#16")?;
    ensure!(
        !rt.state.review.open,
        "Selecting a PR should keep Command visible"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.open && s.review.selection_key() == Some("sample/alpha#16")
    })
    .context("Open the linked pull from Command's PR inspector")?;
    tap(rt, "review-back")?;
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    tap(rt, "inspector-pr-scope-space")?;
    let action = "inspector-pr-unlink/sample/alpha#16";
    ensure!(
        rt.find(action).is_none(),
        "Space scope offered to unlink a shared PR"
    );
    tap(rt, "inspector-pr-scope-task")?;
    tap(rt, "inspector-pr/sample/alpha#16")?;
    rt.update(|_, tx| tx.scroll_into_view_in("inspector-pr-scroll", action));
    step(rt);
    tap(rt, action)?;
    wait(rt, |s| {
        !s.attention
            .review_links
            .iter()
            .any(|link| link.key == "sample/alpha#16")
    })?;
    crate::proof::select_inspector_panel(rt, "inspector-activity")?;
    println!(
        "PASS Command links a GitHub URL, opens its scoped PR list from Activity, and unlinks only the selected agent's PR"
    );
    Ok(())
}

fn prove_first_review(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, BETA)?;
    rt.key(Key::Text("t".into()).into());
    wait(rt, |s| {
        s.review
            .message
            .as_deref()
            .is_some_and(|m| m.contains("isn't cloned"))
    })
    .context("Opening an uncloned PR with T should describe the checkout requirement")?;

    tap(rt, "review-pr/sample/alpha#7")?;
    rt.key(Key::Text("t".into()).into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "FIRST REVIEW #7")
    })?;
    let target = rt
        .state
        .review_tuicr_target()
        .context("First-time tuicr target")?;
    wait(rt, |s| {
        s.review
            .feed
            .open_diffs
            .iter()
            .any(|diff| diff.key == "sample/alpha#7" && diff.target == target)
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("review-tuicr-input") && item.focused),
        "Opening a first-time PR from the rail did not focus tuicr",
    );
    focus_next(rt, "review-pr/sample/alpha#7")?;
    rt.key(Key::Text("t".into()).into());
    step(rt);
    ensure!(
        rt.state.review_tuicr_target().as_ref() == Some(&target)
            && !rt.state.review.pending
            && rt
                .elements()
                .iter()
                .any(|item| item.key.as_deref() == Some("review-tuicr-input") && item.focused),
        "T on the same PR should focus its existing terminal",
    );
    tap(rt, TEAM)?;
    for (key, label) in [
        ("review-pr/sample/alpha#1/agent", "Claude"),
        ("review-pr/sample/alpha#7/diff", "Diff"),
    ] {
        let elements = rt.elements();
        let marker = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Missing queue label {key}"))?;
        ensure!(
            marker.text.as_deref() == Some(label) && marker.visible[2] > 0.0,
            "Review queue did not display {label} for {key}",
        );
        let ink = marker.text_color.context("Queue marker ink")?.luminance();
        let selected = crate::ui::color(crate::theme::SELECTED).luminance();
        let contrast = (ink.max(selected) + 0.05) / (ink.min(selected) + 0.05);
        ensure!(
            marker.fill.a == 0.0 && contrast >= 4.5,
            "The {label} marker should read on a highlighted row: contrast {contrast:.2}:1"
        );
    }
    screenshot(rt, &dir.join("review-queue-terminals.png"))?;
    println!("PASS Review marks the linked Claude terminal and the open diff on a different PR");
    select_scope(rt, "review-filter/mine")?;
    ensure!(
        rt.elements().iter().any(|element| element.key.as_deref()
            == Some("review-pr/sample/alpha#2/agent")
            && element.text.as_deref() == Some("Codex")
            && element.visible[2] > 0.0),
        "Review queue did not show the linked Codex terminal",
    );
    tap(rt, MINE)?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.tuicr, "FIRST REVIEW #2")
            && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })
    .context("First-time Codex review did not show both terminals")?;
    screenshot(rt, &dir.join("first-review-codex.png"))?;
    select_scope(rt, "review-filter/team")?;
    Ok(())
}

pub(crate) fn prove_inspector_anchors(
    rt: &mut Runtime<State>,
    dir: &Path,
    target: &Target,
) -> Result<()> {
    ensure!(
        rt.find("inspector-pr-thread/outdated-thread").is_none()
            && rt.find("inspector-pr-thread/resolved-thread").is_none(),
        "The PR rail offered an anchor for an outdated or resolved thread"
    );
    for (thread, old) in [("new-thread", false), ("removed-thread", true)] {
        let toggle = format!("inspector-pr-thread-toggle/{thread}");
        rt.update(|_, tx| tx.scroll_into_view_in("inspector-pr-scroll", &toggle));
        step(rt);
        tap(rt, &toggle)?;
        let key = format!("inspector-pr-thread/{thread}");
        rt.update(|_, tx| tx.scroll_into_view_in("inspector-pr-scroll", &key));
        step(rt);
        crate::proof::return_on(rt, &key)?;
        wait(rt, |s| {
            s.review.open
                && s.review.selection_key() == Some("sample/alpha#1")
                && s.review_agent_route()
                    .is_some_and(|route| route.target == *target)
                && s.review.file().is_some_and(|file| {
                    file.path == "src/a small b test.rs"
                        && s.review
                            .highlight
                            .and_then(|index| file.lines.get(index))
                            .is_some_and(|line| {
                                if old {
                                    line.old == Some(2)
                                } else {
                                    line.new == Some(3)
                                }
                            })
                })
        })?;
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(target),
            "Review displaced the Command terminal"
        );
        wait(rt, |s| {
            s.review
                .overview
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .is_some_and(|pr| pr.discussion.is_some())
        })?;
        let key = if old {
            "diff-thread/old/2"
        } else {
            "diff-thread/new/3"
        };
        if old {
            rt.update(|s, tx| {
                s.review.display.layout = Layout::Stacked;
                s.review.reveal(tx);
            });
            step(rt);
            tap(rt, key)?;
        } else {
            tap_patch_option(rt, "diff-layout")?;
            ensure!(
                rt.state.review.split() && rt.find(key).is_some(),
                "Split Review must keep the new side's thread"
            );
            tap(rt, "diff-options")?;
            rt.update(|_, tx| tx.focus("diff-scroll", true));
            step(rt);
            rt.key(Key::Enter.into());
            step(rt);
        }
        ensure!(
            rt.find("diff-discussion-preview").is_some()
                && rt.find(&format!("diff-thread-browser/{thread}")).is_some()
                && rt.find("diff-thread-browser/outdated-thread").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.text.as_deref().is_some_and(|text| {
                        text.starts_with(&format!("Discuss {thread}."))
                            && !text.contains("Preserve the final restoration step.")
                    })),
            "Opening a patch marker must show the discussion for that side while keeping the diff visible"
        );
        if old {
            screenshot(rt, &dir.join("command-pr-thread-patch.png"))?;
        }
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("diff-discussion-preview").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some("diff-scroll") && node.focused),
            "Escape must close the discussion and restore patch focus"
        );
        if !old {
            tap(rt, key)?;
            tap_patch_file(rt, 1)?;
            ensure!(
                rt.find("diff-discussion-preview").is_none(),
                "Changing files must close the previous file's thread preview"
            );
        } else {
            tap(rt, key)?;
            let browser = format!("diff-thread-browser/{thread}");
            rt.update(|_, tx| tx.scroll_into_view_in("diff-discussion-scroll", &browser));
            step(rt);
            let _ = rt.take_url_requests();
            crate::proof::return_on(rt, &browser)?;
            ensure!(
                rt.take_url_requests() == ["https://github.com/sample/alpha/pull/1#discussion_r13"],
                "Return on GitHub should open the exact discussion source"
            );
            let clipboard = rune::clipboard::memory();
            rt.use_clipboard(&clipboard);
            let copy = format!("diff-thread-copy/{thread}");
            rt.update(|_, tx| tx.scroll_into_view_in("diff-discussion-scroll", &copy));
            step(rt);
            crate::proof::return_on(rt, &copy)?;
            let context = clipboard.text().context("Copied discussion excerpt")?;
            ensure!(
                context.contains("https://github.com/sample/alpha/pull/1")
                    && context.contains("src/a small b test.rs:2 (old)")
                    && context.contains("    12")
                    && context.contains("Discuss removed-thread.")
                    && context.contains("\n\n    keep_queue();\n\n")
                    && context.contains("Preserve the final restoration step.")
                    && !context.contains("Discuss new-thread."),
                "Copy feedback should preserve the exact thread and patch side",
            );
            let route = rt.state.review_agent_route().context("Linked recipient")?;
            let input = super::agent::input_key(route);
            ensure!(
                route.target == *target
                    && rt
                        .elements()
                        .iter()
                        .any(|node| node.key.as_deref() == Some(&input) && node.focused)
                    && !preview_contains(
                        &rt.state.snapshot.review.agent,
                        "Discuss removed-thread."
                    ),
                "The clipboard handoff should focus the linked agent and wait for a paste",
            );
        }
        tap(rt, "review-back")?;
        ensure!(
            rt.find("inspector-pr/sample/alpha#1").is_some(),
            "Returning to Command lost the PR rail"
        );
    }
    rt.update(|_, tx| {
        tx.scroll_into_view_in("inspector-pr-scroll", "inspector-pr/sample/alpha#1");
        tx.focus("inspector-pr/sample/alpha#1", true);
    });
    step(rt);
    println!(
        "PASS Command opens new and deleted review lines in the exact PR and keeps the agent and rail"
    );
    Ok(())
}

fn prove_discussion(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    ensure!(
        rt.find("review-thread/resolved-thread").is_none()
            && rt.find("review-thread/outdated-thread").is_none(),
        "Resolved or outdated thread offered an anchor"
    );
    for (thread, old) in [("new-thread", false), ("removed-thread", true)] {
        let key = format!("review-thread/{thread}");
        if old {
            tap(rt, &key)?;
        } else {
            rt.update(|_, tx| tx.focus_when_shown(key, true));
            step(rt);
            rt.key(Key::Enter.into());
            step(rt);
        }
        wait(rt, |s| {
            s.review.file().is_some() && s.review.highlight.is_some()
        })?;
        let r = &rt.state.review;
        let line = &r.file().unwrap().lines[r.highlight.unwrap()];
        ensure!(
            if old {
                line.old == Some(2)
            } else {
                line.new == Some(3)
            },
            "Discussion opened the wrong side of the native diff"
        );
        if old {
            screenshot(rt, &dir.join("11-review-thread.png"))?;
        }
        tap_review_tool(rt, "review-close-detail")?;
    }
    println!(
        "PASS open discussion filters resolved and outdated anchors and jumps to each side of the patch"
    );
    Ok(())
}

fn soak(rt: &mut Runtime<State>, question: &str, duration: Duration) -> Result<()> {
    let started = Instant::now();
    let mut cycles = 0;
    let mut epoch = rt.state.snapshot.connection_epoch;
    let mut reattached = 0;
    let mut max_memory = resident_kib().unwrap_or(0);
    while started.elapsed() < duration {
        tap(rt, "review-back")?;
        tap_question(rt, question)?;
        wait_through_reconnect(rt, |s| {
            s.review
                .file()
                .is_some_and(|file| file.path == "src/large.txt")
                && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
        })
        .context("soak deep link or Claude preview")?;
        ensure!(
            rt.state.snapshot.review.tuicr.is_none(),
            "a parked tuicr preview stayed attached"
        );
        tap_review_tool(rt, "review-close-detail")?;
        tap_review_tool(rt, "review-tuicr")?;
        wait_through_reconnect(rt, |s| {
            preview_contains(&s.snapshot.review.tuicr, "TUICR REVIEW FIXTURE")
        })
        .context("soak reopened tuicr")?;
        if rt.state.snapshot.connection_epoch != epoch {
            reattached += 1;
            epoch = rt.state.snapshot.connection_epoch;
            println!(
                "Review soak reattached the linked patch and tuicr at cycle {}",
                cycles + 1
            );
        }
        cycles += 1;
        max_memory = max_memory.max(resident_kib().unwrap_or(0));
        if cycles == 1 || cycles % 10 == 0 {
            println!(
                "Review soak: {cycles} cycles, {:.0}s elapsed, sampled resident peak {max_memory} KiB",
                started.elapsed().as_secs_f64()
            );
        }
        let idle_until = (Instant::now() + Duration::from_secs(30)).min(started + duration);
        while Instant::now() < idle_until {
            rt.update_if(|s, tx| crate::poll(s, 0.0, tx));
            rt.frame(0.1);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    println!(
        "PASS {cycles} Review soak cycles across {} seconds and {reattached} transport recoveries",
        started.elapsed().as_secs()
    );
    Ok(())
}

fn prove_unviewed_rail(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    let focused = |rt: &Runtime<State>, file| {
        let key = file_key(file);
        rt.elements().iter().any(|node| {
            node.focused && node.key.as_deref() == Some(&key) && node.visible[3] >= 20.0
        })
    };
    let navigate = |rt: &mut Runtime<State>, key: Key, target| -> Result<()> {
        rt.key(key.into());
        for _ in 0..16 {
            step(rt);
        }
        ensure!(focused(rt, target), "Expected focus on file {target}");
        Ok(())
    };
    let select_viewed = |rt: &mut Runtime<State>, index| -> Result<()> {
        tap_patch_option(rt, "diff-file-picker")?;
        rt.paste(format!("changes/file-{index:04}.txt"));
        step(rt);
        tap(rt, &format!("diff-file-pick/{index}"))?;
        ensure!(
            rt.state.review.file == index && rt.find(&file_key(index)).is_some(),
            "Go to file must find and reveal viewed file {index}"
        );
        Ok(())
    };
    rt.update(|_, tx| tx.focus(file_key(1199), true));
    step(rt);
    navigate(rt, Key::Home, 0)?;
    navigate(rt, Key::Text("v".into()), 0)?;
    navigate(rt, Key::Down, 1)?;
    navigate(rt, Key::Text("v".into()), 1)?;
    tap_patch_option(rt, "diff-unviewed-only")?;
    ensure!(
        rt.state.review.file == 1199,
        "Filtering changed the open file"
    );
    tap(rt, "diff-options")?;
    rt.update(|_, tx| tx.focus(file_key(1199), true));
    step(rt);
    navigate(rt, Key::Home, 2)?;
    navigate(rt, Key::Text("v".into()), 3)?;
    ensure!(
        [0, 1, 2]
            .into_iter()
            .all(|i| rt.find(&file_key(i)).is_none())
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("diff-viewed-count")
                    && node.text.as_deref() == Some("3/1200 viewed")
            }),
        "Filtered rows and full-patch progress diverged"
    );
    screenshot(rt, &dir.join("10-review-unviewed-files.png"))?;

    select_viewed(rt, 0)?;
    select_viewed(rt, 1)?;
    ensure!(
        rt.find(&file_key(0)).is_none(),
        "Switching between viewed files should replace a pinned row even at equal list length"
    );
    tap(rt, &format!("review-question/{question}"))?;
    wait(rt, |s| {
        s.review.file == 1199 && s.review.highlight.is_some()
    })?;
    tap_patch_option(rt, "diff-unviewed-only")?;
    tap(rt, "diff-options")?;
    rt.update(|_, tx| tx.focus(file_key(1199), true));
    step(rt);
    navigate(rt, Key::Home, 0)?;
    ensure!(
        rt.state.review.file == 1199 && rt.state.review.highlight.is_some(),
        "Restoring all files must preserve the linked question anchor"
    );
    println!(
        "PASS filters a 1,200-file PR by viewed status with live keyboard focus and exact links"
    );
    Ok(())
}

fn prove_wide_patch(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    tap(rt, "review-back")?;
    tap_question(rt, question)?;
    let ready = wait(rt, |s| {
        matches!(&s.review.detail, Detail::Diff(diff) if diff.files.len() == 1200)
            && s.review.file == 1199
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    });
    if let Err(error) = ready {
        screenshot(rt, &dir.join("10-review-wide-failed.png"))?;
        let r = &rt.state.review;
        let count = if let Detail::Diff(diff) = &r.detail {
            diff.files.len()
        } else {
            0
        };
        anyhow::bail!(
            "Could not open the 1,200-file patch. {error:#} Open={}, key={:?}, files={count}, selected={}, message={:?}",
            r.open,
            r.selection_key(),
            r.file,
            r.message,
        );
    }
    for _ in 0..4 {
        step(rt);
    }
    ensure!(
        rt.find(&format!("review-question/{question}")).is_some()
            && rt
                .elements()
                .iter()
                .all(|node| node.text.as_deref() != Some("Review the addition at the end?")),
        "An explicit question should show on its own PR without another PR’s ask from the same agent",
    );
    let (_, y) = rt
        .find(&file_key(1199))
        .context("linked file not mounted")?;
    ensure!(
        (246.0..700.0).contains(&y),
        "linked file is outside the file list at {y}"
    );
    rt.update(|_, tx| tx.focus(file_key(1199), true));
    step(rt);
    for (key, destination) in [(Key::Home, 0), (Key::Down, 1), (Key::End, 1199)] {
        rt.key(key.into());
        for _ in 0..16 {
            step(rt);
        }
        let wanted = file_key(destination);
        ensure!(
            rt.elements().iter().any(|node| {
                node.focused && node.key.as_deref() == Some(&wanted) && node.visible[3] >= 20.0
            }),
            "The file rail should focus and reveal file {destination}, even when it starts offscreen"
        );
        ensure!(
            rt.state.review.file == 1199,
            "Moving keyboard focus must preserve the open patch"
        );
    }
    discover_shortcut(
        rt,
        "changed files",
        "Move through changed files in the file rail",
    )?;
    rt.key(Key::Up.into());
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.review.file == 1198,
        "Return must open the file reached by arrow keys"
    );
    tap(rt, &format!("review-question/{question}"))?;
    wait(rt, |s| {
        s.review.file == 1199 && s.review.highlight.is_some()
    })?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|item| {
            item.key
                .as_deref()
                .is_some_and(|key| key.starts_with("diff-file-"))
        })
        .count();
    ensure!(
        mounted < 180,
        "file list unnecessarily mounted {mounted} files"
    );
    screenshot(rt, &dir.join("10-review-wide-patch.png"))?;
    prove_unviewed_rail(rt, dir, question)?;
    let reading = (rt.state.review.file, rt.state.review.highlight);
    ensure!(
        reading.0 == 1199,
        "Within-file search fixture needs the last file"
    );
    rt.key(crate::proof::app_chord('f'));
    step(rt);
    rt.paste("UNIQUE file content 000");
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        (rt.state.review.file, rt.state.review.highlight) == reading
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("No matches")),
        "Within-file search must report no matches, keep the selected file and preserve its code anchor"
    );
    tap(rt, "diff-find-scope")?;
    wait(rt, |s| s.review.file == 0 && s.review.highlight.is_some())
        .context("Patch search did not wrap to a file beyond the viewport")?;
    ensure!(
        rt.find(&file_key(0)).is_some(),
        "Patch search did not reveal the matching file in the list"
    );
    screenshot(rt, &dir.join("11-review-find-all-files.png"))?;
    for (previous, expected) in [(false, 1), (true, 0), (true, 9)] {
        let mut enter: rune::KeyEvent = Key::Enter.into();
        enter.mods.shift = previous;
        rt.key(enter);
        step(rt);
        ensure!(
            rt.state.review.file == expected && rt.state.review.highlight.is_some(),
            "Cross-file match navigation did not go to file {expected}"
        );
    }
    println!(
        "PASS find across all 1,200 files with case-insensitive matches and forward/reverse wrap"
    );
    rt.key(Key::Escape.into());
    step(rt);
    let mut find_next = app_chord('g');
    find_next.mods.shift = false;
    rt.key(find_next.clone());
    step(rt);
    ensure!(rt.state.review.file == 0 && rt.find(super::diff::FIND).is_none());
    find_next.mods.shift = true;
    rt.key(find_next);
    step(rt);
    ensure!(rt.state.review.file == 9 && rt.find(super::diff::FIND).is_none());
    rt.key(crate::proof::app_chord('p'));
    step(rt);
    ensure!(
        rt.find("diff-file-picker-dialog").is_some(),
        "Command-P did not open the Review file picker"
    );
    let mounted = rt
        .elements()
        .iter()
        .filter(|el| {
            el.key
                .as_deref()
                .is_some_and(|key| key.starts_with("diff-file-pick/"))
        })
        .count();
    ensure!(
        mounted < 70,
        "The file picker mounted {mounted} rows of a 1,200-file patch"
    );
    for _ in 0..10 {
        rt.key(Key::Up.into());
        step(rt);
    }
    crate::proof::visible_controls(rt, &["diff-file-pick/1199"])?;
    rt.paste("chngs");
    for _ in 0..4 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["diff-file-pick/0"])
        .context("Filtering the file picker after a wrap should reveal its first active match")?;
    if std::env::var_os("COLLIE_TEST_MEASURE_FILE_PICKER").is_some() {
        let mut samples: Vec<_> = (0..24)
            .map(|_| {
                let start = std::time::Instant::now();
                rt.update(|_, tx| tx.instant());
                rt.frame(0.0);
                start.elapsed().as_micros()
            })
            .collect();
        samples.sort_unstable();
        println!(
            "Review file picker with 1,200 results: median {} us, p95 {} us",
            samples[12], samples[22]
        );
    }
    rt.key(Key::Home.into());
    let mut extend: rune::KeyEvent = Key::End.into();
    extend.mods.shift = true;
    rt.key(extend);
    rt.key(Key::Backspace.into());
    for _ in 0..5 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["diff-file-pick/9"])
        .context("Clearing the file query should reveal the current patch file")?;
    let viewport = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((510.0, 430.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    screenshot(rt, &dir.join("review-file-picker-compact.png"))?;
    let ([x, y, width, height], _) = rt
        .presented("diff-file-picker-dialog")
        .context("File picker inside the compact window")?;
    ensure!(
        x >= 0.0 && y >= 0.0 && (x + width) * 1.25 <= 511.0 && (y + height) * 1.25 <= 431.0,
        "The file picker should fit within the 510×430 window at 125 percent, got {x}, {y}, {width}, {height}"
    );
    crate::proof::visible_controls(
        rt,
        &[
            "diff-file-query",
            "diff-file-picker-close",
            "diff-file-pick/9",
        ],
    )?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(viewport, 1.0);
    step(rt);
    rt.paste("chngs 0112");
    step(rt);
    ensure!(
        rt.find("diff-file-pick/112").is_some(),
        "Fuzzy file search missed the full path"
    );
    screenshot(rt, &dir.join("12-review-file-picker.png"))?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|item| { item.focused && item.key.as_deref() == Some("diff-file-pick/112") }),
        "Tab should focus the matching file"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.file == 112 && s.review.file_picker.is_none()
    })?;
    ensure!(
        rt.find(&file_key(112)).is_some(),
        "The file picker did not reveal its selection in the list"
    );
    prove_continuous_scroll(rt, dir)?;
    println!("PASS jump to a changed file by a fuzzy path without mounting its complete file list");
    println!("PASS file navigation windows a 1,200-file Git diff and reveals an offscreen file");
    Ok(())
}

fn prove_continuous_scroll(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let current = rt.state.review.file;
    let header = |index| super::diff::patch_header_key(index);
    let rect = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|row| row.key.as_deref() == Some(key))
            .map(|row| row.rect)
            .with_context(|| format!("Missing stream control {key}"))
    };
    let [x, y, width, height] = rect(rt, super::diff::SCROLL)?;
    let header_y = rect(rt, &header(current))?[1];
    ensure!(
        (header_y - y).abs() < 3.0,
        "A file jump left its header at {header_y}, viewport at {y}"
    );
    let next_header = rect(rt, &header(current + 1))?[1];
    ensure!(
        next_header > header_y && next_header < y + height,
        "The next file is not visible under this one"
    );

    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let next_line = diff_key(current + 1, 1);
    let [left, top, w, h] = rt
        .elements()
        .into_iter()
        .find(|row| row.key.as_deref() == Some("diff-new-line/1") && row.path.contains(&next_line))
        .context("The second visible file has no line action")?
        .rect;
    rt.pointer_down(left + w / 2.0, top + h / 2.0);
    rt.pointer_up(left + w / 2.0, top + h / 2.0);
    step(rt);
    let coordinate = format!("changes/file-{:04}.txt:1", current + 1);
    ensure!(
        clipboard
            .text()
            .is_some_and(|text| text.as_str() == coordinate)
    );
    ensure!(
        rt.state.review.file == current,
        "Copying from the next file moved the viewport selection"
    );
    let viewed = format!("diff-file-viewed/{}", current + 1);
    let signature = rt
        .state
        .review
        .patch_file(current + 1)
        .context("Next file")?
        .signature
        .clone();
    tap(rt, &viewed)?;
    ensure!(
        super::progress::current(&rt.state).is_some_and(|marks| marks.contains(&signature))
            && rt.state.review.file == current,
        "A file heading must mark its own file without selecting or scrolling it"
    );
    tap(rt, &viewed)?;

    rt.wheel(x + width / 2.0, y + height / 2.0, -98.0);
    wait(rt, |s| s.review.file > current)
        .context("A wheel scroll did not advance the active file")?;
    let after_scroll = rt.state.review.file;
    let rail = file_key(after_scroll);
    ensure!(
        rt.elements().iter().any(|row| {
            row.key.as_deref() == Some(&rail) && row.item_selected && row.visible[3] > 0.0
        }),
        "The file rail did not reveal the file at the top of the patch"
    );
    let mounted = rt
        .elements()
        .iter()
        .filter(|row| {
            row.key
                .as_deref()
                .is_some_and(|key| key.starts_with("review-patch-file-"))
        })
        .count();
    ensure!(
        mounted < 75,
        "The patch mounted {mounted} of 1,200 file sections"
    );
    rt.frame(0.25);
    screenshot(rt, &dir.join("13-review-continuous-scroll.png"))?;
    let viewport = rt.window_viewport();
    let rail_mode = rt.state.review.display.file_rail();
    ensure!(
        rt.find("diff-current-path").is_none(),
        "Avoid repeating the visible rail"
    );
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    tap_patch_option(rt, "diff-files-hidden")?;
    rt.update(|s, tx| s.review.set_file(after_scroll, tx));
    step(rt);
    let check_path = |rt: &Runtime<State>| -> Result<()> {
        let [_, top, _, height] = rect(rt, super::diff::SCROLL)?;
        let [_, footer, _, _] = rect(rt, "diff-patch-position")?;
        ensure!(
            footer >= top + height - 1.0,
            "The file strip overlapped the patch"
        );
        crate::proof::visible_controls(
            rt,
            &[
                "diff-viewed-count",
                "diff-next-unviewed",
                "review-queue-heading",
                "review-refresh",
            ],
        )?;
        ensure!(
            rect(rt, "review-queue-heading")?[2] >= 40.0,
            "Search and refresh should leave the queue title readable"
        );
        let expected = &rt.state.review.file().context("Current patch file")?.path;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("diff-current-path")
                    && node.text.as_deref() == Some(expected.as_str())
                    && node.visible[2] > 100.0
            }),
            "The hidden rail should leave a readable caption for {expected}"
        );
        Ok(())
    };
    check_path(rt)?;
    let [x, y, width, height] = rect(rt, super::diff::SCROLL)?;
    rt.wheel(x + width / 2.0, y + height / 2.0, -98.0);
    wait(rt, |s| s.review.file > after_scroll)?;
    check_path(rt)?;
    screenshot(rt, &dir.join("review-current-file-hidden-rail-125.png"))?;
    let active = rt.state.review.file;
    let file = rt
        .state
        .review
        .file()
        .context("File in the sticky caption")?;
    let (path, signature) = (file.path.clone(), file.signature.clone());
    clipboard.set_text("");
    context_line(rt, "diff-current-path")?;
    rt.resolve_popup(Some("copy-file-path"))?;
    step(rt);
    ensure!(
        clipboard.text().is_some_and(|value| value.as_str() == path),
        "Copy path should use the file identified by the sticky caption"
    );
    let was_viewed =
        super::progress::current(&rt.state).is_some_and(|marks| marks.contains(&signature));
    for viewed in [!was_viewed, was_viewed] {
        context_line(rt, "diff-current-path")?;
        rt.resolve_popup(Some("toggle-file-viewed"))?;
        step(rt);
        ensure!(
            rt.state.review.file == active
                && super::progress::current(&rt.state)
                    .is_some_and(|marks| marks.contains(&signature))
                    == viewed,
            "The caption menu should mark its file without moving the patch"
        );
    }
    rt.update(|_, tx| tx.focus_when_shown("diff-next-unviewed", true));
    step(rt);
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.file > active)
        .context("Pressing Return on Next should advance to the next unviewed file")?;
    check_path(rt)?;
    rt.set_viewport(viewport, 1.0);
    crate::proof::laptop_scale(rt, false);
    step(rt);
    tap_patch_option(
        rt,
        match rail_mode {
            super::FileRail::Auto => "diff-files-auto",
            super::FileRail::Hidden => "diff-files-hidden",
            super::FileRail::Visible => "diff-files-visible",
        },
    )?;
    rt.update(|s, tx| s.review.set_file(after_scroll, tx));
    step(rt);
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    step(rt);
    rt.key(Key::Text("n".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file == after_scroll + 1,
        "N did not advance to the next file header"
    );
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file == after_scroll,
        "P did not return to the previous file header"
    );
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file == after_scroll + 1,
        "J did not cross files to the next hunk"
    );
    rt.key(Key::Text("k".into()).into());
    step(rt);
    ensure!(
        rt.state.review.file == after_scroll,
        "K did not return to the previous file's hunk"
    );
    let line_at = |s: &State, file: usize| {
        s.review.file == file
            && s.review.file().is_some_and(|patch| {
                s.review
                    .highlight
                    .and_then(|row| patch.lines.get(row))
                    .is_some_and(|line| line.new == Some(1))
            })
    };
    rt.key(Key::Down.into());
    step(rt);
    ensure!(line_at(&rt.state, after_scroll));
    rt.key(Key::Down.into());
    wait(rt, |s| line_at(s, after_scroll + 1))
        .context("Down should cross to the next file without selecting a heading")?;
    rt.key(Key::Up.into());
    wait(rt, |s| line_at(s, after_scroll))
        .context("Up should return to the previous file's code")?;
    rt.update(|s, tx| {
        s.review.set_file(1198, tx);
        tx.focus(super::diff::SCROLL, true);
    });
    step(rt);
    rt.key(Key::Down.into());
    wait(rt, |s| line_at(s, 1198))?;
    rt.key(Key::Down.into());
    wait(rt, |s| line_at(s, 1199))?;
    let actions = rt.live_only_events();
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        line_at(&rt.state, 1199) && rt.live_only_events() > actions,
        "A key beyond the last line should preserve the anchor without rebuilding"
    );
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(file_key(1199).as_str())
                && node.item_selected
                && node.visible[3] > 0.0
        }),
        "Arrow navigation should reveal and select its destination in the file rail"
    );
    screenshot(rt, &dir.join("review-keyboard-last-file.png"))?;
    rt.check_live_only(false);
    let check_edge_key = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
        for _ in 0..4 {
            rt.frame(0.0);
        }
        let prior = (rt.state.review.file, rt.state.review.highlight);
        let actions = rt.live_only_events();
        let commits = rt.stats.commits;
        rt.key(Key::Text(key.into()).into());
        rt.frame(0.0);
        let current = (rt.state.review.file, rt.state.review.highlight);
        ensure!(
            current == prior && rt.live_only_events() > actions && rt.stats.commits == commits,
            "{key} should keep anchor {prior:?} instead of {current:?} with no rebuild, observed {} additional commits and {} live-only events",
            rt.stats.commits - commits,
            rt.live_only_events() - actions,
        );
        step(rt);
        Ok(())
    };
    check_edge_key(rt, "n")?;
    check_edge_key(rt, "j")?;
    rt.update(|s, tx| s.review.set_file(0, tx));
    step(rt);
    rt.key(Key::Down.into());
    wait(rt, |s| line_at(s, 0))?;
    check_edge_key(rt, "p")?;
    rt.key(Key::Text("k".into()).into());
    step(rt);
    ensure!(rt.state.review.highlight == Some(0));
    check_edge_key(rt, "k")?;
    rt.check_live_only(true);
    println!("PASS arrow, file and hunk keys preserve the patch boundaries without extra commits");
    println!(
        "PASS a 1,200-file patch scrolls, stays virtualized, and keeps file actions and the rail exact"
    );
    Ok(())
}

fn prove_queue_hints(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    step(rt);
    select_scope(rt, "review-filter/team")?;
    rt.update(|_, tx| tx.focus("review-scope", true));
    step(rt);
    ensure!(
        rt.find("review-key-hints").is_none(),
        "Queue filter buttons should not advertise row actions"
    );
    tap_review_search(rt)?;
    rt.paste("cache prepared");
    step(rt);
    let caption = |rt: &Runtime<State>, text: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(text) && node.visible[2] > 0.0)
    };
    ensure!(
        caption(rt, "First match") && !caption(rt, "tuicr") && !caption(rt, "Lanes"),
        "Search should show its own shortcuts"
    );
    screenshot(rt, &dir.join("queue-filter-keys.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.queue_hint_focus.as_deref() == Some(TEAM))?;
    rt.key(Key::Text("f".into()).into());
    step(rt);
    crate::proof::visible_controls(rt, &["review-filter/team", "review-filter/saved"])?;
    rt.key(Key::Escape.into());
    wait(rt, |s| s.review.queue_hint_focus.as_deref() == Some(TEAM))?;
    ensure!(rt.find("review-scope-options").is_none());
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(TEAM) && node.focused)
            && caption(rt, "tuicr")
            && !caption(rt, "Lanes"),
        "Enter should focus the exact match and show row keys for the available lane"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(rt.state.review.query.text.is_empty());
    tap_review_search(rt)?;
    rt.paste("https://github.com/sample/alpha/pull/2");
    step(rt);
    ensure!(caption(rt, "Open PR") && !caption(rt, "First match") && !caption(rt, "tuicr"));
    rt.key(Key::Enter.into());
    wait(rt, |s| s.review.selection_key() == Some("sample/alpha#2") && !s.review.pending)?;
    println!("PASS Review queue hints follow filter, search, URL and exact row keyboard actions");
    let open_palette = |rt: &mut Runtime<State>| {
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste("native diff");
        step(rt);
    };
    open_palette(rt);
    screenshot(rt, &dir.join("queue-url-palette.png"))?;
    ensure!(rt.find("palette-command/review-native").is_some(),
        "Missing Native diff after URL, pending={}, overview={}, available={}, focus={:?}",
        rt.state.review.pending, matches!(rt.state.review.detail, Detail::Overview),
        rt.state.review.has_native_patch(), rt.elements().into_iter().find(|node| node.focused).and_then(|node| node.key));
    rt.update(|s, _| s.select_review(super::Selection::Pull("sample/alpha#1".into())));
    step(rt);
    ensure!(
        rt.find("palette-query").is_some() && rt.find("palette-command/review-native").is_none(),
        "A palette opened on the earlier PR should lose its contextual action"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap_review_search(rt)?;
    open_palette(rt);
    tap(rt, "palette-command/review-native")?;
    wait(rt, |s| matches!(s.review.detail, Detail::Diff(_)))?;
    ensure!(rt.state.review.selection_key() == Some("sample/alpha#1"));
    println!("PASS Review palette actions target the exact selected pull request");
    for (query, command, destination) in [
        (
            "Go to file",
            "palette-command/review-go-file",
            "diff-file-query",
        ),
        (
            "Find in patch",
            "palette-command/review-find-patch",
            "diff-find-input",
        ),
    ] {
        tap_review_search(rt)?;
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste(query);
        step(rt);
        ensure!(
            rt.find(command).is_some(),
            "Missing palette command {query}"
        );
        rt.key(Key::Enter.into());
        wait(rt, |s| super::files::open(s) || s.review.finder.open)
            .with_context(|| format!("Opening {query} from the palette"))?;
        ensure!(
            rt.elements()
                .iter()
                .any(|item| { item.key.as_deref() == Some(destination) && item.focused }),
            "The palette's {query} should focus its own search field"
        );
        rt.key(Key::Escape.into());
        step(rt);
        if destination == "diff-file-query" {
            ensure!(
                rt.elements().iter().any(|element| {
                    element.focused && element.key.as_deref() == Some("review-search")
                }),
                "Canceling Go to file should return to the queue search that opened it"
            );
        }
        ensure!(rt.state.review.selection_key() == Some("sample/alpha#1"));
    }
    println!("PASS Review palette opens both patch navigation tools on the selected PR");
    let panel_command = |rt: &mut Runtime<State>, query: &str, key: &str| -> Result<()> {
        rt.key(crate::proof::palette_chord());
        step(rt);
        rt.paste(query);
        step(rt);
        ensure!(
            rt.find(key).is_some(),
            "Missing visible palette action {query}"
        );
        rt.key(Key::Enter.into());
        step(rt);
        Ok(())
    };
    let reading = (rt.state.review.file, rt.state.review.highlight);
    let selected = rt.state.review.selection_key().map(str::to_owned);
    let input_revision = rt.state.terminal_interaction_revision;
    tap_review_search(rt)?;
    panel_command(rt, "Hide Review queue", "palette-command/review-queue-pane")?;
    wait(rt, |s| !s.review.queue_visible())?;
    ensure!(crate::proof::focused(rt, "review-queue-toggle"));
    panel_command(rt, "Show Review queue", "palette-command/review-queue-pane")?;
    wait(rt, |s| {
        s.review.queue_visible() && s.review_agent_route().is_some()
    })?;
    let target = rt
        .state
        .review_agent_route()
        .context("Linked Review agent")?
        .clone();
    let input = super::agent::input_key(&target);
    rt.update(|_, tx| tx.focus_when_shown(&input, true));
    step(rt);
    panel_command(rt, "Hide Review agent", "palette-command/review-agent-pane")?;
    wait(rt, |s| !s.review.show_agent)?;
    ensure!(crate::proof::focused(rt, "review-agent-toggle") && rt.find(&input).is_none());
    panel_command(rt, "Show Review agent", "palette-command/review-agent-pane")?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == target.target)
    })?;
    ensure!(
        crate::proof::focused(rt, "review-agent-toggle")
            && rt.state.review.selection_key() == selected.as_deref()
            && (rt.state.review.file, rt.state.review.highlight) == reading
            && rt.state.terminal_interaction_revision == input_revision,
        "Toggling Review panes from the palette should keep the reading position and exact agent"
    );
    println!("PASS Review palette toggles both panes with the exact patch and terminal preserved");
    for (trigger, item, menu) in [
        ("review-scope", "review-filter/team", "review-scope-options"),
        (
            "diff-options",
            "review-close-detail",
            "diff-option-controls",
        ),
        ("diff-options", "diff-file-picker", "diff-option-controls"),
    ] {
        crate::proof::prove_notifications_from_menu(rt, trigger, item, menu)?;
    }
    println!("PASS Notifications dismisses Review menus and preserves the active PR");
    Ok(())
}

fn prove_question_pane(rt: &mut Runtime<State>, dir: &Path, question: &str) -> Result<()> {
    wait(rt, |s| {
        s.attention.questions.iter().any(|item| item.id == question)
    })?;
    tap_question(rt, question)?;
    wait(rt, |s| {
        s.review.highlight.is_some()
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1040.0, 640.0), 1.0);
    for _ in 0..5 {
        step(rt);
    }
    let route = rt
        .state
        .review_agent_route()
        .context("Question's companion")?
        .clone();
    let input = super::agent::input_key(&route);
    let width = |rt: &Runtime<State>| -> Result<f32> {
        rt.elements()
            .into_iter()
            .find(|entry| entry.key.as_deref() == Some(input.as_str()))
            .map(|entry| entry.rect[2])
            .context("Missing companion terminal")
    };
    let full = width(rt)?;
    ensure!(rt.find("review-agent-questions").is_some());
    let check_question_label = |rt: &Runtime<State>| -> Result<()> {
        ensure!(
            rt.elements().iter().any(|node| {
                node.path.contains(super::agent::QUESTIONS_TOGGLE)
                    && node.text.as_deref() == Some("Questions 1")
                    && node.visible[2] >= 56.0
            }),
            "The companion bar should name Questions in the supported laptop layout"
        );
        Ok(())
    };
    check_question_label(rt)?;
    screenshot(rt, &dir.join("questions-visible.png"))?;
    crate::proof::return_on(rt, "review-agent-questions-toggle")?;
    step(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && width(rt)? > full + 100.0
            && rt.state.review_agent_route() == Some(&route),
        "Collapsing questions should free terminal width while keeping the exact companion"
    );
    screenshot(rt, &dir.join("questions-hidden.png"))?;
    crate::proof::return_on(rt, super::agent::QUESTIONS_TOGGLE)?;
    let list = super::questions::QUESTION_LIST;
    ensure!(
        crate::proof::focused(rt, list),
        "Opening Questions by keyboard should focus its reading viewport"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && crate::proof::focused(rt, super::agent::QUESTIONS_TOGGLE),
        "Escape from the reading viewport should restore the Questions toggle"
    );
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(
        crate::proof::focused(rt, list) && rt.state.review_agent_route() == Some(&route),
        "Q from the patch should focus the questions for the same agent"
    );
    screenshot(rt, &dir.join("questions-keyboard-focus.png"))?;
    rt.key(app_chord('/'));
    step(rt);
    ensure!(
        crate::proof::focused(rt, "shortcut-filter")
            && rt.elements().iter().any(|node| {
                node.text.as_deref() == Some("Read more of the question") && node.visible[3] > 0.0
            }),
        "Questions should have paging shortcuts in the contextual reference"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(crate::proof::focused(rt, list));
    let cycle = app_chord('\\');
    rt.key(cycle.clone());
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.focused && node.key.as_deref().is_some_and(super::queue::owns_focus)
        }) && !crate::proof::focused(rt, &input),
        "Cycling out of Questions should go to the visible queue without focusing the terminal"
    );
    tap(rt, "review-queue-toggle")?;
    check_question_label(rt)?;
    rt.update(|_, tx| tx.focus(list, true));
    step(rt);
    rt.key(cycle);
    step(rt);
    ensure!(
        crate::proof::focused(rt, super::diff::SCROLL),
        "Cycling out of Questions without the queue should return to the patch"
    );
    tap(rt, "review-queue-toggle")?;
    rt.update(|_, tx| tx.focus(list, true));
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, &input)?;
    rt.paste("REVIEW_INPUT_WITH_HIDDEN_QUESTIONS");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(
            &s.snapshot.review.agent,
            "REVIEW_INPUT_WITH_HIDDEN_QUESTIONS",
        )
    })?;
    let marker = format!("diff-question/{question}");
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    step(rt);
    for _ in 0..32 {
        if crate::proof::focused(rt, &marker) {
            break;
        }
        rt.key(Key::Tab.into());
        step(rt);
    }
    ensure!(
        crate::proof::focused(rt, &marker),
        "Tab should reach the question marker from the patch"
    );
    rt.key(Key::Enter.into());
    step(rt);
    let ask = format!("review-ask/{question}");
    ensure!(
        rt.find("review-agent-questions").is_some()
            && rt
                .elements()
                .iter()
                .any(|entry| entry.key.as_deref() == Some(&ask) && entry.focused)
            && rt.state.review_agent_route() == Some(&route),
        "Return on the patch marker should restore and focus its exact question"
    );
    let reading = (rt.state.review.file, rt.state.review.highlight);
    let details = format!("review-question-details/{question}");
    let summary = format!("question-summary/{question}");
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(&summary)
                && node.text.as_deref()
                    == Some("Recommended · Keep the old response until the backfill finishes")
        }),
        "The compact question should show the recommended choice in plain language"
    );
    crate::proof::return_on(rt, &details)?;
    ensure!(rt.state.review.expanded_question.as_deref() == Some(question));
    let terminal_before = rt.state.snapshot.review.agent.clone();
    let input_before = rt.state.terminal_interaction_revision;
    let recommendation = format!("question-option/{question}/0/1");
    let position = |rt: &Runtime<State>| -> Result<f32> {
        rt.elements()
            .iter()
            .find(|node| node.key.as_deref() == Some(&recommendation))
            .map(|node| node.rect[1])
            .context("The expanded recommendation is missing")
    };
    let start = position(rt)?;
    rt.key(Key::PageDown.into());
    for _ in 0..6 {
        step(rt);
    }
    ensure!(
        position(rt)? < start - 12.0 && crate::proof::focused(rt, &details),
        "PageDown should read the rest of the question while holding focus on Details"
    );
    rt.key(Key::End.into());
    for _ in 0..6 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &[&recommendation])?;
    ensure!(
        (rt.state.review.file, rt.state.review.highlight) == reading
            && rt.state.review_agent_route() == Some(&route),
        "Reading the question should leave the patch and its terminal in place"
    );
    screenshot(rt, &dir.join("questions-keyboard-end.png"))?;
    rt.key(Key::Home.into());
    for _ in 0..6 {
        step(rt);
    }
    ensure!(
        (position(rt)? - start).abs() <= 1.0 && crate::proof::focused(rt, &details),
        "Home should return to the start of the question and keep keyboard focus"
    );
    ensure!(
        rt.state.snapshot.review.agent == terminal_before
            && rt.state.terminal_interaction_revision == input_before,
        "Page keys in Questions should leave the terminal frame, cursor and scrollback unchanged"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.review.expanded_question.is_none()
            && rt.find("review-agent-questions").is_some()
            && rt
                .elements()
                .iter()
                .any(|entry| { entry.key.as_deref() == Some(&details) && entry.focused }),
        "Escape from expanded details should return to the same Details control"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && rt.elements().iter().any(|entry| {
                entry.key.as_deref() == Some(super::agent::QUESTIONS_TOGGLE) && entry.focused
            })
            && (rt.state.review.file, rt.state.review.highlight) == reading
            && rt.state.review_agent_route() == Some(&route),
        "Escape from questions should return to its toggle without changing the patch or agent"
    );
    crate::proof::return_on(rt, super::agent::QUESTIONS_TOGGLE)?;
    let attention = rt.state.attention.clone();
    crate::proof::return_on(rt, &details)?;
    rt.update(|_, tx| tx.focus_when_shown(list, true));
    step(rt);
    let mut remaining = attention.clone();
    let replaced = remaining
        .questions
        .iter_mut()
        .find(|item| item.id == question)
        .context("The expanded question needs a replacement")?;
    replaced.id = format!("{question}-remaining");
    replaced.body = "The agent still needs a decision on the fallback.".to_owned();
    replaced.details = None;
    rt.update(|s, tx| s.update_attention(remaining, tx));
    step(rt);
    ensure!(crate::proof::focused(rt, list) && rt.find("review-agent-questions").is_some());
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && crate::proof::focused(rt, super::agent::QUESTIONS_TOGGLE),
        "Once the expanded question clears, Escape should close the remaining questions"
    );
    rt.update(|s, tx| s.update_attention(attention.clone(), tx));
    step(rt);
    crate::proof::return_on(rt, super::agent::QUESTIONS_TOGGLE)?;
    let mut resolved = attention.clone();
    resolved.questions.clear();
    rt.update(|s, tx| s.update_attention(resolved, tx));
    step(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && crate::proof::focused(rt, super::diff::SCROLL)
            && !crate::proof::focused(rt, &input)
            && (rt.state.review.file, rt.state.review.highlight) == reading,
        "When the last question disappears, the keyboard should return to the same patch"
    );
    rt.update(|s, tx| s.update_attention(attention, tx));
    step(rt);
    crate::proof::return_on(rt, super::agent::QUESTIONS_TOGGLE)?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    tap(rt, "compact-review-agent")?;
    if rt.find("review-agent-questions").is_none() {
        tap(rt, super::agent::QUESTIONS_TOGGLE)?;
    }
    ensure!(rt.find("review-agent-questions").is_some(), "The phone agent must show the seeded questions");
    tap(rt, &details)?;
    ensure!(rt.state.review.expanded_question.as_deref() == Some(question));
    rt.update(|_, tx| tx.focus_when_shown("compact-terminal-input", false));
    step(rt);
    ensure!(
        crate::proof::focused(rt, "compact-terminal-input"),
        "The composer must be focused before Android Back"
    );
    crate::proof::android_back(rt);
    ensure!(
        rt.state.review.expanded_question.is_none()
            && rt.find("review-agent-questions").is_some()
            && crate::proof::focused(rt, "compact-terminal-input"),
        "Android Back should collapse question details and keep composer focus. Expanded {:?}, questions visible {}, composer focused {}",
        rt.state.review.expanded_question,
        rt.find("review-agent-questions").is_some(),
        crate::proof::focused(rt, "compact-terminal-input")
    );
    crate::proof::android_back(rt);
    ensure!(
        rt.find("review-agent-questions").is_none()
            && crate::proof::focused(rt, "compact-terminal-input")
            && rt.state.review_agent_route() == Some(&route)
            && (rt.state.review.file, rt.state.review.highlight) == reading,
        "Android Back should dismiss the questions without leaving the linked agent or patch"
    );
    println!(
        "PASS Review questions keep keyboard paging, focus cycling and disappearance in the exact patch and linked agent"
    );
    Ok(())
}

fn prove_question_pane_reopen(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap(rt, TEAM)?;
    if matches!(rt.state.review.detail, Detail::Overview) && !rt.state.review.pending {
        tap_review_tool(rt, "review-native")?;
    }
    wait(rt, |s| {
        matches!(s.review.detail, Detail::Diff(_))
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
            && super::questions::for_companion(s).next().is_some()
    })?;
    let disclosure = super::agent::QUESTIONS_TOGGLE;
    ensure!(
        rt.find(disclosure).is_some() && rt.find("review-agent-questions").is_none(),
        "The user's collapsed questions should survive restart after visiting a linked question"
    );
    screenshot(rt, &dir.join("questions-collapse-restored.png"))?;
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("q".into()).into());
    step(rt);
    ensure!(rt.find("review-agent-questions").is_some());
    println!("PASS Review remembers the deliberate questions layout across restart");
    Ok(())
}

fn tap_question(rt: &mut Runtime<State>, question: &str) -> Result<()> {
    let key = format!("question-review/{question}");
    let (_, y) = rt
        .find(&key)
        .context("Command is missing the question diff link")?;
    let queue = rt
        .elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("attention-queue"))
        .context("Command is missing its attention list")?;
    let [x, top, width, height] = queue.rect;
    let visible = y.clamp(top + 20.0, top + height - 20.0);
    if (y - visible).abs() > 1.0 {
        rt.wheel(x + width / 2.0, top + height / 2.0, visible - y);
        step(rt);
    }
    tap(rt, &key)
}

pub(crate) fn my_pr_feedback(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let pr = "sample/alpha#2";
    let command = rt.state.snapshot.selected.clone();
    tap(rt, "show-review")?;
    wait(rt, |s| {
        s.review
            .feed
            .pulls
            .iter()
            .any(|pull| pull.key == pr && pull.unanswered == Some(2))
    }).context("Waiting for unanswered count")?;
    select_scope(rt, "review-filter/mine")?;
    tap(rt, MINE)?;
    ensure!(
        rt.state.review_companions().is_empty(),
        "The PR must have no linked agent"
    );
    rt.key(Key::Enter.into());
    // Return first checks HQ for a live authoring agent, even on an
    // unlinked PR. Wait for that round trip before checking the draft.
    wait(rt, |s| s.launch.open).with_context(|| format!(
        "Feedback draft did not open after author lookup. Focused row={}, status={:?}",
        crate::proof::focused(rt, MINE), rt.state.review.message
    ))?;
    ensure!(
        rt.state.launch.open
            && rt.state.launch.review.as_deref() == Some(pr)
            && serde_json::to_value(rt.state.launch.review_depth)? == "feedback",
        "Return on an unlinked My PR with new feedback should offer a feedback draft",
    );
    tap(rt, "launch-cancel")?;
    rt.update(super::queue::focus);
    step(rt);
    rt.key(Key::Text("d".into()).into());
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.unanswered == Some(0))
    }).context("Waiting for seen status")?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        !s.launch.open && matches!(s.review.detail, Detail::Diff(_))
    }).context("Waiting for native diff after marking feedback seen")?;
    tap_review_tool(rt, "review-close-detail")?;
    tap_review_tool(rt, "review-restore-feedback")?;
    wait(rt, |s| {
        s.review
            .selected_pull()
            .is_some_and(|pull| pull.unanswered == Some(2))
    }).context("Waiting for restored unanswered count")?;
    tap(rt, "review-feedback-agent")?;
    ensure!(
        rt.state.launch.cwd.text.is_empty()
            && serde_json::to_value(rt.state.launch.review_depth)? == "feedback",
        "Draft replies should open the selected PR’s checkout when there is no linked agent",
    );
    tap(rt, "choose-claude")?;
    screenshot(rt, &dir.join("review-draft-feedback.png"))?;
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        s.review.selection_key() == Some(pr)
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_LAUNCH")
            && s.review_agent_route().is_some()
    }).context("Waiting for Claude review draft")?;
    ensure!(
        rt.state.snapshot.selected == command,
        "Starting a feedback draft changed Command"
    );
    println!("PASS My PR Return opens a draft for new feedback or the native patch when seen");
    Ok(())
}

fn prove_review_launch_focus(
    rt: &mut Runtime<State>,
    dir: &Path,
    question: Option<&str>,
) -> Result<()> {
    use std::path::PathBuf;
    let root = PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    if let Some(question) = question {
        tap_question(rt, question)?;
    } else {
        tap(rt, "show-review")?;
        wait(rt, |s| {
            s.review
                .feed()
                .pulls
                .iter()
                .any(|pull| pull.key == "sample/alpha#1")
        })?;
        select_scope(rt, "review-filter/team")?;
        tap(rt, TEAM)?;
        if !rt.state.review.show_agent {
            tap(rt, "review-agent-toggle")?;
        }
        ensure!(
            rt.state.review.question_agent.is_none() && rt.state.review.preferred_agent.is_none(),
            "The default companion case must begin without a saved agent choice"
        );
    }
    wait(rt, |s| {
        s.review_agent_route().is_some()
            && preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    let origin = rt
        .state
        .review_agent_route()
        .context("Missing focused Claude review")?
        .clone();
    let command = rt.state.snapshot.selected.clone();
    let pr = rt
        .state
        .review
        .selection_key()
        .context("Missing original Review selection")?
        .to_owned();

    if rt.find("review-queue").is_none() {
        tap(rt, "review-queue-toggle")?;
    }
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    rt.key(Key::Text("r".into()).into());
    step(rt);
    ensure!(
        rt.state.launch.open && rt.state.launch.review.as_deref() == Some(&pr),
        "The Review queue should open a new review launch for the same PR"
    );
    tap(rt, "choose-codex")?;
    if rt.state.launch.reuse_review {
        tap(rt, "launch-another-review")?;
    }
    let fault = root.join("catalog-fault");
    std::fs::write(&fault, "shell-focus")?;
    wait(rt, |_| root.join("catalog-interrupted").is_file())?;
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        !s.launch.open
            && s.pending_terminal.as_ref().is_some_and(|pending| {
                pending
                    .review
                    .as_ref()
                    .is_some_and(|review| review.key == pr && pending.target != origin.target)
            })
    })?;
    let new_target = rt
        .state
        .pending_terminal
        .as_ref()
        .context("Missing the new review launch")?
        .target
        .clone();
    let original_received = |s: &State, marker| {
        s.review_agent_route()
            .is_some_and(|route| route.target == origin.target)
            && preview_contains(&s.snapshot.review.agent, marker)
    };
    let input = super::agent::input_key(&origin);
    let finder = std::env::var("COLLIE_TEST_REVIEW_LAUNCH_FOCUS").as_deref() == Ok("finder");
    let expected_focus = if finder {
        tap(rt, "show-finder")?;
        rt.paste("Main");
        step(rt);
        "finder-input"
    } else {
        tap(rt, "review-agent-input")?;
        rt.paste("REVIEW_LAUNCH_ORIGINAL_BEFORE");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            original_received(s, "REVIEW_LAUNCH_ORIGINAL_BEFORE")
        })
        .context("The original Review terminal did not accept input during catalog delay")?;
        input.as_str()
    };
    let has_focus = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(expected_focus))
    };
    ensure!(
        has_focus(rt),
        "{expected_focus} should have focus before launch completes"
    );
    std::fs::remove_file(&fault)?;
    wait(rt, |s| {
        s.pending_terminal.is_none()
            && s.review_companions()
                .iter()
                .any(|agent| agent.target() == &new_target)
    })?;
    ensure!(
        rt.state.review.open
            && rt
                .state
                .review_agent_route()
                .is_some_and(|route| route.target == origin.target)
            && has_focus(rt)
            && rt.state.snapshot.selected == command,
        "The delayed Review agent must preserve {expected_focus} and the existing routes"
    );
    if finder {
        screenshot(rt, &dir.join("review-delayed-agent-with-finder-open.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(rt.find("finder-input").is_none() && rt.state.review.open);
        tap(rt, &input)?;
    }
    rt.paste("REVIEW_LAUNCH_ORIGINAL_AFTER");
    rt.key(Key::Enter.into());
    wait(rt, |s| original_received(s, "REVIEW_LAUNCH_ORIGINAL_AFTER"))?;
    tap(rt, "review-switch-agent")?;
    let id = rt
        .state
        .active_terminal_agent(&new_target)
        .map_or(new_target.block.as_str(), |agent| agent.id.as_str());
    tap(rt, &format!("review-agent/{id}"))?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == new_target)
            && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_LAUNCH")
    })?;
    ensure!(!preview_contains(
        &rt.state.snapshot.review.agent,
        "REVIEW_LAUNCH_ORIGINAL_AFTER"
    ));
    let agent_marker = format!("review-pr/{pr}/agent");
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&agent_marker)
                && node.text.as_deref() == Some("Codex")
                && node.visible[2] > 0.0),
        "The selected Review row should name the Codex terminal being shown"
    );
    screenshot(rt, &dir.join("review-delayed-agent-opened-manually.png"))?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((1280.0, 800.0), 1.0);
    for _ in 0..4 {
        step(rt);
    }
    ensure!(super::sizing::width(&rt.state) < 290.0 && (rt.zoom() - 1.25).abs() < 0.01);
    let reason = format!("review-status/review-pr/{pr}/0");
    crate::proof::visible_controls(rt, &[&agent_marker, &reason])
        .context("At 125%, keep the selected provider visible beside the PR's review status")?;
    tap(rt, "review-agent-input")?;
    step(rt);
    ensure!(
        rt.find("review-key-hints").is_none(),
        "Review queue hints should leave space for PRs while an agent has the keyboard"
    );
    screenshot(rt, &dir.join("review-provider-badge-125.png"))?;
    tap(rt, &format!("review-pr/{pr}"))?;
    step(rt);
    crate::proof::visible_controls(rt, &["review-key-hints/escape"])
        .context("Review queue hints return with keyboard focus")?;
    tap(rt, "review-switch-agent")?;
    let claude = rt
        .state
        .active_terminal_agent(&origin.target)
        .context("Original Claude review task")?;
    tap(rt, &format!("review-agent/{}", claude.id))?;
    wait(rt, |s| original_received(s, "REVIEW_LAUNCH_ORIGINAL_AFTER"))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&agent_marker)
                && node.text.as_deref() == Some("Claude")
                && node.visible[2] > 0.0),
        "Switching back at 125% should label the selected Review row Claude"
    );
    println!(
        "PASS the selected Review row identifies the displayed provider before and after switching"
    );
    println!(
        "PASS arriving Codex Review agent keeps Claude input and is still available from the agent picker"
    );
    Ok(())
}

fn prove_review_launch(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    for (provider, filter, item, pr) in [
        ("claude", "team", TEAM, "sample/alpha#1"),
        ("codex", "mine", MINE, "sample/alpha#2"),
    ] {
        let marker = format!("{}_REVIEW_LAUNCH", provider.to_uppercase());
        let command = rt.state.snapshot.selected.clone();
        select_scope(rt, &format!("review-filter/{filter}"))?;
        tap(rt, item)?;
        if provider == "claude" {
            crate::proof::return_on(rt, "review-start-agent")?;
        } else {
            rt.key(rune::KeyEvent {
                key: Key::Text("R".into()),
                mods: rune::Mods {
                    shift: true,
                    ..Default::default()
                },
            });
            step(rt);
            ensure!(
                rt.state.launch.review_depth == collie::hq::ReviewDepth::Detailed,
                "Shift-R in the rail did not choose the detailed review",
            );
        }
        ensure!(
            rt.state.review.open
                && rt.state.review.selection_key() == Some(pr)
                && rt.state.launch.review.as_deref() == Some(pr),
            "The launch editor should keep the current Review behind it"
        );
        if provider == "claude" {
            crate::proof::return_on(rt, "launch-cancel")?;
            ensure!(
                !rt.state.launch.open
                    && rt.state.review.open
                    && rt.state.review.selection_key() == Some(pr),
                "Cancel did not restore the selected review"
            );
            tap(rt, "review-start-agent")?;
        }
        crate::proof::return_on(rt, &format!("choose-{provider}"))?;
        ensure!(
            rt.state
                .launch
                .provider
                .name()
                .eq_ignore_ascii_case(provider)
        );
        if provider == "claude" {
            crate::proof::return_on(rt, "review-quick")?;
            ensure!(
                rt.state.launch.review_depth == collie::hq::ReviewDepth::Quick
                    && !rt.state.launch.pending
            );
            crate::proof::return_on(rt, "review-walkthrough")?;
            ensure!(rt.state.launch.review_depth == collie::hq::ReviewDepth::Walkthrough);
            let checked = |rt: &Runtime<State>, key: &str| -> Result<bool> {
                let tree = rt.accessibility_json();
                let control = crate::proof::accessibility_node(&tree, key)
                    .with_context(|| format!("Missing accessible launch control {key}"))?;
                Ok(control["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|state| state == "checked")))
            };
            ensure!(checked(rt, "choose-claude")? && !checked(rt, "choose-codex")?);
            ensure!(checked(rt, "review-walkthrough")? && !checked(rt, "review-quick")?);
            crate::proof::return_on(rt, "launch-another-review")?;
            ensure!(checked(rt, "launch-another-review")? && !rt.state.launch.reuse_review);
            crate::proof::return_on(rt, "launch-another-review")?;
            ensure!(!checked(rt, "launch-another-review")? && rt.state.launch.reuse_review);
            crate::proof::prove_long_launch_prompt(
                rt,
                &dir.join("review-agent-long-prompt-125.png"),
            )?;
        }
        crate::proof::return_on(rt, "launch-start")?;
        wait(rt, |s| {
            s.review.open
                && s.review.selection_key() == Some(pr)
                && preview_contains(&s.snapshot.review.agent, &marker)
                && s.attention.agents.iter().any(|agent| {
                    s.review_agent_route()
                        .is_some_and(|visit| visit.target == agent.target)
                        && agent.provider_name().eq_ignore_ascii_case(provider)
                        && s.attention
                            .review_links
                            .iter()
                            .any(|link| link.agent == agent.id && link.key == pr)
                })
        })
        .with_context(|| format!("launch and automatic PR link for {provider}"))?;
        let origin = rt
            .state
            .review_agent_route()
            .context("Missing review agent terminal")?
            .clone();
        let input = super::agent::input_key(&origin);
        ensure!(
            rt.state.snapshot.selected == command
                && rt
                    .elements()
                    .iter()
                    .any(|item| item.key.as_deref() == Some(&input) && item.focused),
            "Starting a review must focus the new agent and preserve the terminal in Command",
        );
        rt.paste("first review message");
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            preview_contains(
                &s.snapshot.review.agent,
                "REVIEW_AGENT_INPUT: first review message",
            )
        })
        .with_context(|| format!("Typing into the new {provider} agent without another click"))?;
        if provider == "claude" {
            tap(rt, "review-start-agent")?;
        } else {
            tap(rt, item)?;
            rt.key(rune::KeyEvent {
                key: Key::Text("R".into()),
                mods: rune::Mods {
                    shift: true,
                    ..Default::default()
                },
            });
            step(rt);
        }
        ensure!(
            rt.state.launch.reuse_review && rt.find("launch-another-review").is_some(),
            "Review should reuse by default and offer a separate agent"
        );
        tap(rt, "launch-start")?;
        wait(rt, |s| {
            !s.launch.open
                && s.review.message.as_deref() == Some("Reopened the existing review agent.")
                && s.review_agent_route()
                    .is_some_and(|visit| visit.target == origin.target)
                && preview_contains(
                    &s.snapshot.review.agent,
                    "REVIEW_AGENT_INPUT: first review message",
                )
        })
        .with_context(|| {
            format!("Reopening must preserve the same live {provider} review terminal")
        })?;
        tap(rt, "review-open-agent")?;
        wait(rt, |s| {
            !s.review.open && s.snapshot.selected.as_ref() == Some(&origin.target)
        })?;
        if provider == "claude" {
            screenshot(rt, &dir.join("command-review-task-chip.png"))?;
        }
        tap(rt, &format!("task-review/{}", origin.target.block))?;
        wait(rt, |s| {
            s.review.selection_key() == Some(pr)
                && s.review_agent_route()
                    .is_some_and(|route| route.target == origin.target)
        })
        .context("Command's Review chip did not select the original PR and exact agent")?;
        tap(rt, "review-open-agent")?;
        wait(rt, |s| {
            !s.review.open && s.snapshot.selected.as_ref() == Some(&origin.target)
        })?;
        let sidebar = format!("block/{}", origin.target.block);
        rt.update(|_, tx| tx.focus(&sidebar, true));
        rt.frame(0.0);
        rt.key(Key::Text("p".into()).into());
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, &marker))
            .context("Command link did not show its own agent when the PR had two")?;
        let other = command
            .as_ref()
            .filter(|target| **target != origin.target)
            .context("Missing an unrelated Command terminal")?;
        rt.update(|s, tx| s.show_task(other, tx));
        wait(rt, |s| {
            !s.review.open && s.snapshot.selected.as_ref() == Some(other)
        })?;
        rt.update(|_, tx| {
            tx.focus(&sidebar, true);
            tx.scroll_into_view_in("command-agents-scroll", &sidebar);
        });
        step(rt);
        rt.key(rune::KeyEvent {
            key: Key::Text("R".into()),
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        wait(rt, |s| {
            s.review.open
                && s.review.selection_key() == Some(pr)
                && s.review_agent_route()
                    .is_some_and(|route| route.target == origin.target)
                && preview_contains(&s.snapshot.review.agent, &marker)
        })
        .with_context(|| format!("Shift-R from Command should open the exact {provider} review"))?;
        ensure!(
            rt.state.snapshot.selected.as_ref() == Some(other),
            "Opening the focused agent's review changed the live Command terminal"
        );
    }
    screenshot(rt, &dir.join("08-review-launched-agent.png"))?;
    println!(
        "PASS Claude and Codex launch, reuse the same review terminal and keep input focus without replacing Command"
    );
    Ok(())
}

fn prove_launch_checkout(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    select_scope(rt, "review-filter/team")?;
    tap(rt, BETA)?;
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.launch.review.as_deref() == Some("sample/beta#3")
            && rt.state.launch.review_depth == collie::hq::ReviewDepth::Walkthrough,
        "Return did not offer a walkthrough for the first-time Team PR"
    );
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        s.launch
            .error
            .as_deref()
            .is_some_and(|error| error.contains("isn't cloned"))
    })?;
    ensure!(
        rt.find("launch-open-review-github").is_some(),
        "A PR without a matching checkout should offer the exact GitHub fallback"
    );
    screenshot(rt, &dir.join("review-missing-checkout-fallback.png"))?;
    tap(rt, "launch-cancel")?;

    tap(rt, "review-pr/sample/alpha#7")?;
    rt.key(Key::Text("r".into()).into());
    step(rt);
    ensure!(
        rt.state.launch.cwd.text.is_empty()
            && rt.state.launch.review_depth == collie::hq::ReviewDepth::Quick,
        "R must offer a quick review and resolve the checkout for the exact PR"
    );
    tap(rt, "choose-codex")?;
    screenshot(rt, &dir.join("review-agent-launch.png"))?;
    tap(rt, "launch-start")?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CODEX_WAITING_FOR_HOOK_TRUST")
    })
    .context("A new Codex terminal must appear in Review before its hooks are trusted")?;
    let provisional = rt
        .state
        .review_agent_route()
        .context("Provisional Codex review target")?
        .clone();
    ensure!(
        rt.find("review-tracking-pending").is_some(),
        "Review should explain how to enable Codex tracking"
    );
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(16) {
        rt.update_if(|s, tx| crate::poll(s, 0.0, tx));
        rt.frame(0.1);
        std::thread::sleep(Duration::from_millis(100));
    }
    ensure!(
        rt.state.review_agent_route() == Some(&provisional),
        "Leaving hooks untrusted changed the live Rex terminal"
    );
    screenshot(rt, &dir.join("review-codex-pending-hooks.png"))?;
    rt.paste("type before trust");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(
            &s.snapshot.review.agent,
            "REVIEW_AGENT_INPUT: type before trust",
        )
    })?;
    rt.paste("register fixture hooks");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.open
            && s.review.selection_key() == Some("sample/alpha#7")
            && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_LAUNCH")
            && s.attention.agents.iter().any(|agent| {
                s.review_agent_route()
                    .is_some_and(|visit| visit.target == agent.target)
                    && s.attention
                        .review_links
                        .iter()
                        .any(|link| link.agent == agent.id && link.key == "sample/alpha#7")
            })
    })
    .context("Starting a new Codex review in the matching checkout")?;
    ensure!(
        rt.state.review_agent_route() == Some(&provisional),
        "Hook registration changed the Rex terminal or input route"
    );
    ensure!(
        rt.find("review-tracking-pending").is_none(),
        "The tracking hint stayed visible after the hook registered"
    );
    println!(
        "PASS the first Codex review accepts input with hooks untrusted, then registers in place"
    );
    Ok(())
}

pub(crate) fn reopen_pending_agent(rt: &mut Runtime<State>, dir: &Path, raw: &str) -> Result<()> {
    let target: collie::backend::Target = serde_json::from_str(raw)?;
    wait(rt, |s| {
        s.attention
            .review_launches
            .iter()
            .any(|entry| entry.target == target)
            && crate::ui::terminal_for(s, &target).is_some()
    })
    .context("A fresh client should receive the exact pending launch from HQ")?;
    let pr = "sample/alpha#1";
    let claude = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.title == "Claude fixture")
        .cloned()
        .context("The pending companion fixture needs the Claude checkout")?;
    rt.update(|s, tx| s.open_review_pr(pr.into(), tx));
    step(rt);
    ensure!(
        rt.state.review.launch_receipt.is_none(),
        "The fresh client must use HQ’s receipt"
    );
    tap(rt, &format!("review-agent/{}", target.block))?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|visit| visit.target == target)
            && preview_contains(&s.snapshot.review.agent, "CODEX_WAITING_FOR_HOOK_TRUST")
    })?;
    ensure!(
        rt.find("review-tracking-pending").is_some(),
        "Lost the pending hook hint"
    );
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| matches!(s.review.detail, Detail::Diff(_)))?;
    ensure!(
        rt.find("review-agent-questions").is_none(),
        "The pending Codex companion showed the linked Claude question",
    );
    rt.update(super::queue::focus);
    step(rt);
    rt.key(Key::Text("r".into()).into());
    step(rt);
    ensure!(
        rt.state.launch.open && rt.state.launch.cwd.text.is_empty(),
        "Pending Codex should resolve the checkout for this PR without borrowing Claude’s path",
    );
    tap(rt, "launch-cancel")?;
    tap(rt, "review-agent-input")?;
    screenshot(rt, &dir.join("review-pending-after-restart.png"))?;
    rt.paste("pending after restart");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(
            &s.snapshot.review.agent,
            "REVIEW_AGENT_INPUT: pending after restart",
        )
    })?;
    rt.paste("register fixture hooks");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|visit| visit.target == target)
            && s.attention
                .agents
                .iter()
                .any(|agent| agent.target == target)
            && !s
                .attention
                .review_launches
                .iter()
                .any(|entry| entry.target == target)
    })?;
    wait(rt, |s| {
        s.attention.questions.iter().any(|question| {
            question.target == target && question.body == "Codex asks about its own checkout."
        })
    })?;
    ensure!(
        rt.find("review-agent-questions").is_none(),
        "Registering a new companion should preserve the collapsed questions layout"
    );
    rt.update(|_, tx| tx.focus(super::diff::SCROLL, true));
    rt.key(Key::Text("q".into()).into());
    step(rt);
    let question = |rt: &Runtime<State>, body: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(body) && node.visible[2] > 0.0)
    };
    ensure!(
        question(rt, "Codex asks about its own checkout.")
            && !question(rt, "Review the addition at the end?"),
        "The tracked Codex pane should show the Codex question exclusively",
    );
    let codex = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.target == target)
        .cloned()
        .context("The pending Codex terminal should now be tracked")?;
    ensure!(
        codex.cwd != claude.cwd,
        "The companions need different fixture checkouts"
    );
    for (provider, body, other) in [
        (
            &claude,
            "Review the addition at the end?",
            "Codex asks about its own checkout.",
        ),
        (
            &codex,
            "Codex asks about its own checkout.",
            "Review the addition at the end?",
        ),
    ] {
        tap(rt, "review-switch-agent")?;
        tap(rt, &format!("review-agent/{}", provider.id))?;
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| route.target == provider.target)
        })?;
        ensure!(
            question(rt, body) && !question(rt, other),
            "Questions should follow the exact selected companion"
        );
        rt.update(super::queue::focus);
        step(rt);
        rt.key(Key::Text("r".into()).into());
        step(rt);
        ensure!(
            rt.state.launch.open && rt.state.launch.cwd.text == provider.cwd,
            "The launch form should use the selected companion’s checkout",
        );
        tap(rt, "launch-cancel")?;
    }
    screenshot(rt, &dir.join("review-exact-companion-question.png"))?;
    println!(
        "PASS a fresh Collie client resumes typing in the same untrusted Codex terminal after HQ restarts"
    );
    Ok(())
}

fn prove_switch_agents(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use crate::proof::focused;

    let candidate = |title| {
        rt.state
            .attention
            .agents
            .iter()
            .find(|agent| agent.title == title)
            .cloned()
            .with_context(|| format!("Missing {title}"))
    };
    let claude = candidate("Claude fixture")?;
    let codex = candidate("Codex fixture")?;
    let pr = "sample/alpha#1";
    let set_link = |rt: &Runtime<State>, remove| {
        rt.state
            .hq_worker
            .as_ref()
            .context("Review link worker")?
            .link_review(&codex.id, pr.to_owned(), remove)
    };
    let linked = |s: &State| {
        s.attention
            .review_links
            .iter()
            .any(|link| link.key == pr && link.agent == codex.id)
    };
    set_link(rt, false)?;
    wait(rt, linked)?;
    let command = rt.state.snapshot.selected.clone();
    select_scope(rt, "review-filter/team")?;
    tap(rt, TEAM)?;
    let claude_key = format!("review-agent/{}", claude.id);
    let codex_key = format!("review-agent/{}", codex.id);
    if rt.find(&claude_key).is_none() {
        tap(rt, "review-switch-agent")?;
    }
    tap(rt, &claude_key)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    if std::env::var_os("COLLIE_TEST_REVIEW_COMPOSER_DRAFTS").is_some() {
        rt.update(|s, _| {
            crate::command_ui::CommandView::restore_connection_state(s, "phone-review-test".into(), false);
        });
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        rt.update(|s, tx| {
            s.focus_review_agent(tx);
        });
        step(rt);
        let switch = |rt: &mut Runtime<State>, choice: &str, target: &Target| -> Result<()> {
            tap(rt, "review-switch-agent")?;
            tap(rt, choice)?;
            wait(rt, |s| {
                s.review_agent_route()
                    .is_some_and(|route| &route.target == target)
            })
        };
        let enter = |rt: &mut Runtime<State>, text: &str| -> Result<()> {
            tap(rt, "compact-terminal-input")?;
            rt.ime(rune::Ime::Commit(text.into()));
            step(rt);
            Ok(())
        };
        let draft = |s: &State, target: &Target| {
            s.compact_review_drafts
                .get(target)
                .map(|edit| edit.text.clone())
        };
        let claude_draft = "Draft for the Claude review";
        enter(rt, claude_draft)?;
        ensure!(draft(&rt.state, &claude.target).as_deref() == Some(claude_draft));
        tap(rt, "review-switch-agent")?;
        screenshot(rt, &dir.join("review-phone-linked-agents.png"))?;
        let controls = [
            "review-switch-agent",
            "review-open-agent",
            claude_key.as_str(),
            codex_key.as_str(),
        ];
        crate::proof::visible_controls(rt, &controls)?;
        let outcomes = controls.map(|key| rt.presented(key).map(|(bounds, _)| bounds));
        rt.update(|_, tx| tx.focus_when_shown("compact-terminal-input", false));
        step(rt);
        ensure!(focused(rt, "compact-terminal-input") && rt.find("review-agent-choices").is_some());
        crate::proof::android_back(rt);
        ensure!(
            rt.state.compact_review_pane == super::CompactPane::Agent
                && rt.find("review-agent-choices").is_none()
                && focused(rt, "compact-terminal-input")
                && rt.state.review_agent_route().is_some_and(|route| route.target == claude.target)
                && draft(&rt.state, &claude.target).as_deref() == Some(claude_draft),
            "Android Back should dismiss the linked-agent picker and keep the active terminal and draft"
        );
        for (key, bounds) in controls.into_iter().zip(outcomes) {
            let bounds = bounds.with_context(|| format!("Missing linked-agent action {key}"))?;
            ensure!(
                bounds[2] >= 44.0 && bounds[3] >= 44.0,
                "{key} needs a full touch target: {bounds:?}"
            );
        }
        rt.set_viewport((680.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        step(rt);
        tap(rt, "compact-terminal-keys")?;
        screenshot(rt, &dir.join("review-landscape-agent-keyboard.png"))?;
        crate::proof::visible_controls(rt, &[
            "compact-review-queue",
            "compact-review-detail",
            "compact-review-agent",
            "compact-terminal-input-viewport",
            "compact-terminal-send",
            "compact-special-key/c",
            "review-detail-title",
        ])?;
        let ([_, _, _, height], _) = rt.presented("review-agent-grid-viewport")
            .context("Landscape linked agent terminal above the keyboard")?;
        ensure!(
            height >= 2.0 * crate::terminal::CELL_H,
            "The linked terminal has only {height} points for output in landscape"
        );
        let ([_, _, width, _], _) = rt.presented("compact-terminal-input-viewport")
            .context("Landscape linked agent composer")?;
        ensure!(
            width >= 150.0,
            "The linked agent composer has only {width} points for the draft with Keys open"
        );
        ensure!(focused(rt, "compact-terminal-input") && draft(&rt.state, &claude.target).as_deref() == Some(claude_draft));
        rt.set_viewport((840.0, 360.0), 1.0);
        step(rt);
        crate::proof::visible_controls(rt, &["compact-review-agent", "compact-terminal-send"])?;
        ensure!(
            focused(rt, "compact-terminal-input")
                && draft(&rt.state, &claude.target).as_deref() == Some(claude_draft)
                && rt.state.review_agent_route().is_some_and(|route| route.target == claude.target)
        );
        screenshot(rt, &dir.join("review-unfolded-landscape-keyboard.png"))?;
        for pane_width in [390.0, 320.0] {
            rt.set_viewport((2.0 * pane_width + 24.0, 800.0), 1.0);
            rt.set_display_features([rune::DisplayFeature::hinge(
                [pane_width, 0.0, 24.0, 800.0],
                rune::DisplayFeatureOrientation::Vertical,
                rune::DisplayFeatureState::Flat,
            )]);
            rt.set_keyboard_inset(620.0);
            step(rt);
            let controls = [
                "compact-review-agent", "compact-terminal-input-viewport",
                "compact-terminal-send", "compact-keys-scroll",
            ];
            for key in controls {
                let ([x, y, width, height], _) = rt.presented(key)
                    .with_context(|| format!("Missing folded Review control {key}"))?;
                ensure!(
                    width >= 44.0 && x >= 0.0 && x + width <= pane_width + 0.5
                        && y >= 0.0 && y + height <= 180.5,
                    "{key} clips in the {pane_width}-point Review pane: [{x}, {y}, {width}, {height}]"
                );
            }
            ensure!(
                focused(rt, "compact-terminal-input")
                    && draft(&rt.state, &claude.target).as_deref() == Some(claude_draft)
                    && rt.state.review_agent_route().is_some_and(|route| route.target == claude.target),
                "Folding above the keyboard should keep the exact Review terminal and its draft"
            );
            screenshot(rt, &dir.join(format!("review-agent-fold-keyboard-{pane_width}.png")))?;
        }
        rt.set_display_features([]);
        rt.set_viewport((390.0, 800.0), 1.0);
        rt.set_keyboard_inset(0.0);
        step(rt);
        tap(rt, "compact-terminal-keys")?;
        crate::proof::laptop_scale(rt, true);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        tap(rt, "compact-terminal-input")?;
        rt.set_viewport((256.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        screenshot(rt, &dir.join("review-agent-fold-keyboard-125.png"))?;
        let input = rt.presented("compact-terminal-input-viewport")
            .context("Folded Review composer at 125%")?.0;
        ensure!(
            input[2] >= 72.0 && (input[0] + input[2]) * rt.zoom() <= 256.5
                && (input[1] + input[3]) * rt.zoom() <= 180.5
                && focused(rt, "compact-terminal-input")
                && draft(&rt.state, &claude.target).as_deref() == Some(claude_draft)
                && rt.state.review_agent_route().is_some_and(|route| route.target == claude.target),
            "The folded, scaled Review composer should fit and retain its linked draft: {input:?}"
        );
        rt.set_keyboard_inset(0.0);
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        tap(rt, "compact-terminal-keys")?;
        wait(rt, |s| s.review.agent_size.is_some_and(|(_, rows)| rows > 4))
            .context("A usable grid in the tall linked terminal")?;
        let visible_size = rt.state.review.agent_size.context("Visible linked terminal grid")?;
        rt.set_keyboard_inset(710.0);
        step(rt);
        let ([_, _, _, hidden_height], _) = rt.presented("review-agent-grid-viewport")
            .context("Obscured linked terminal grid")?;
        ensure!(
            hidden_height < crate::terminal::CELL_H,
            "The fixture must obscure the linked terminal, but it has {hidden_height} points"
        );
        ensure!(
            rt.state.review.agent_size == Some(visible_size),
            "Obscuring the linked terminal changed its usable grid from {visible_size:?} to {:?}",
            rt.state.review.agent_size
        );
        rt.set_viewport((840.0, 360.0), 1.0);
        rt.set_keyboard_inset(180.0);
        step(rt);
        tap(rt, "compact-terminal-keys")?;
        tap(rt, "compact-review-queue")?;
        crate::proof::visible_controls(rt, &["review-queue-heading"])?;
        rt.update(|_, tx| tx.focus("compact-review-queue", true));
        step(rt);
        rt.key(Key::Down.into());
        step(rt);
        ensure!(focused(rt, "compact-review-detail"));
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(rt.find("review-detail").is_some());
        tap(rt, "compact-review-agent")?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT"))?;
        ensure!(draft(&rt.state, &claude.target).as_deref() == Some(claude_draft));
        rt.set_keyboard_inset(0.0);
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        let original_font = rt.state.command.terminal_font_size();
        let route = rt.state.review_agent_route().context("Claude's review terminal")?;
        let (x, y) = rt.find(&super::agent::input_key(route)).context("Pinch location")?;
        for (phase, delta) in [
            (rune::GesturePhase::Began, 0.0),
            (rune::GesturePhase::Moved, 0.3),
            (rune::GesturePhase::Ended, 0.0),
        ] {
            rt.magnify_event(rune::MagnifyEvent::new(delta).at(x, y).phase(phase));
            step(rt);
        }
        ensure!(rt.state.command.terminal_font_size() > original_font);
        crate::proof::visible_controls(rt, &["terminal-font-confirmation"])?;
        screenshot(rt, &dir.join("review-compact-agent-font-confirmation.png"))?;
        switch(rt, &codex_key, &codex.target)?;
        wait(rt, |s| preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT"))?;
        ensure!(
            rt.elements().iter().all(|node| node.key.as_deref() != Some("terminal-font-confirmation")),
            "The Claude terminal's font confirmation carried over to Codex"
        );
        rt.update(|s, _| crate::command_ui::CommandView::save_terminal_font_size(s, original_font));
        step(rt);
        let codex_draft = "Draft for the Codex review\n\nPlease explain the error check.";
        enter(rt, codex_draft)?;
        ensure!(draft(&rt.state, &codex.target).as_deref() == Some(codex_draft));
        switch(rt, &claude_key, &claude.target)?;
        ensure!(draft(&rt.state, &claude.target).as_deref() == Some(claude_draft));
        ensure!(
            !preview_contains(&rt.state.snapshot.review.agent, claude_draft)
                && !preview_contains(&rt.state.snapshot.review.agent, codex_draft),
            "Switching review agents must keep both drafts unsent"
        );
        screenshot(rt, &dir.join("review-compact-agent-draft-restored.png"))?;
        println!("PASS each linked Review agent keeps its own unsent composer draft");
        return Ok(());
    }
    if std::env::var_os("COLLIE_TEST_REVIEW_COMPACT_AGENT_BAR").is_some() {
        tap_review_tool(rt, "review-native")?;
        wait(rt, |s| s.review.file().is_some())?;
        crate::proof::laptop_scale(rt, true);
        crate::proof::return_on(rt, "review-switch-agent")?;
        crate::proof::visible_controls(rt, &[&claude_key, &codex_key])?;
        screenshot(rt, &dir.join("review-agent-switcher-laptop-125.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        rt.set_viewport((510.0, 430.0), 1.0);
        for _ in 0..8 {
            step(rt);
        }
        let header = |rt: &Runtime<State>, title: &str, caption: &str| -> Result<()> {
            crate::proof::visible_controls(rt, &["review-switch-agent", "review-open-agent"])?;
            let label = format!("Switch linked agent. Current agent is {title}");
            ensure!(
                rt.elements().iter().any(|node| {
                    node.text.as_deref() == Some(caption) && node.visible[2] >= 41.0
                }) && rt.elements().iter().any(|node| {
                    node.key.as_deref() == Some("review-switch-agent")
                        && node.label.as_deref() == Some(&label)
                }),
                "The compact agent header should identify {title} alongside the actions"
            );
            Ok(())
        };
        header(rt, "Claude fixture", "Claude fixture")?;
        crate::proof::visible_controls(rt, &[super::agent::QUESTIONS_TOGGLE])?;
        screenshot(rt, &dir.join("review-compact-agent-bar-125.png"))?;
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("review-detail-title")
                    && node.text.as_deref()
                        == rt
                            .state
                            .review
                            .selected_pull()
                            .map(|pull| pull.title.as_str())
                    && node.visible[2] > 116.0
            }) && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("review-detail-pr-reference")
                    && node.text.as_deref() == Some("#1")
                    && node.label.as_deref() == Some(pr)
            }),
            "The compact Agent pane should keep the selected pull request title and reference visible"
        );
        let reading = (rt.state.review.file, rt.state.review.highlight);
        crate::proof::return_on(rt, super::agent::QUESTIONS_TOGGLE)?;
        screenshot(rt, &dir.join("review-compact-questions-125.png"))?;
        header(rt, "Claude fixture", "Claude fixture")?;
        crate::proof::visible_controls(
            rt,
            &[
                super::agent::QUESTIONS_TOGGLE,
                "review-detail-title",
                "review-detail-pr-reference",
            ],
        )?;
        crate::proof::return_on(rt, "review-switch-agent")?;
        screenshot(rt, &dir.join("review-compact-agent-picker-125.png"))?;
        ensure!(focused(rt, &codex_key));
        crate::proof::visible_controls(rt, &[&claude_key, &codex_key])?;
        rt.key(Key::Enter.into());
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| route.target == codex.target)
                && preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
        })?;
        header(rt, "Codex fixture", "Codex fixture")?;
        ensure!(
            rt.state.review.selection_key() == Some(pr)
                && (rt.state.review.file, rt.state.review.highlight) == reading
                && rt.find("review-agent-questions").is_none(),
            "Switching the compact companion should keep the patch and only show that agent's questions"
        );
        rt.set_viewport((390.0, 780.0), 1.0);
        step(rt);
        crate::proof::visible_controls(
            rt,
            &[
                "compact-review-detail",
                "compact-review-agent",
                "review-detail-title",
                "review-detail-pr-reference",
            ],
        )?;
        screenshot(rt, &dir.join("review-phone-agent-pr-context-125.png"))?;
        println!("PASS the compact review names the exact companion before and after switching");
        println!(
            "PASS the Agent pane keeps the selected pull request beside the pane tabs at phone widths"
        );
        return Ok(());
    }
    if !matches!(rt.state.review.detail, Detail::Tuicr(_)) {
        tap_review_tool(rt, "review-tuicr")?;
    }
    wait(rt, |s| s.review_tuicr_visit().is_some())?;
    let diff = rt.state.review_tuicr_visit();
    let initial_route = rt
        .state
        .review_agent_route()
        .cloned()
        .context("Claude route")?;
    crate::proof::return_on(rt, "review-switch-agent")?;
    ensure!(
        rt.elements().iter().any(|item| item.focused
            && item
                .key
                .as_deref()
                .is_some_and(|key| { key.starts_with("review-agent/") && key != claude_key })),
        "Return must open the switcher on a different agent"
    );
    let focus_choice = |rt: &mut Runtime<State>, key: &str| -> Result<()> {
        let count = rt.state.review_companions().len();
        rt.key(Key::Home.into());
        step(rt);
        for _ in 0..count {
            if focused(rt, key) {
                return Ok(());
            }
            rt.key(Key::Down.into());
            step(rt);
        }
        anyhow::bail!("Arrow navigation did not focus {key}")
    };
    focus_choice(rt, &claude_key)?;
    focus_choice(rt, &codex_key)?;
    ensure!(
        rt.state.review_agent_route() == Some(&initial_route)
            && rt.state.review_tuicr_visit() == diff,
        "Moving focus must keep the same active terminal"
    );
    crate::proof::visible_controls(rt, &[&codex_key])?;
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.find("review-agent-choices").is_none()
            && focused(rt, &super::agent::input_key(&initial_route))
            && rt.state.review_tuicr_visit() == diff,
        "Escape must put typing focus back in the exact companion"
    );
    crate::proof::return_on(rt, "review-switch-agent")?;
    focus_choice(rt, &codex_key)?;
    screenshot(rt, &dir.join("review-switch-agent.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CODEX_REVIEW_AGENT")
    })?;
    rt.paste("REVIEW_SWITCH_CODEX_ONLY");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "REVIEW_SWITCH_CODEX_ONLY")
    })?;
    let (tuicr, old_visit) = diff.clone().context("Open tuicr before changing PRs")?;
    let grid = |s: &State| {
        s.snapshot
            .review
            .tuicr
            .as_ref()?
            .as_ref()
            .ok()
            .map(|frame| (frame.columns, frame.height()))
    };
    let previous_grid = grid(&rt.state).context("Original tuicr grid")?;
    rt.update(super::queue::focus);
    step(rt);
    rt.key(Key::Down.into());
    wait(rt, |s| {
        s.review.selection_key() != Some(pr) && s.snapshot.review.tuicr.is_none()
    })?;
    rt.key(Key::Up.into());
    wait(rt, |s| {
        s.review.selection_key() == Some(pr)
            && s.review_tuicr_visit()
                .is_some_and(|(target, visit)| target == tuicr && visit != old_visit)
            && s.review_agent_route()
                .is_some_and(|route| route.target == codex.target)
    })
    .context("Returning to the PR should restore its exact tuicr and Codex terminals")?;
    ensure!(
        grid(&rt.state) == Some(previous_grid)
            && !rt.state.snapshot.review.tuicr_interactive
            && !rt.state.snapshot.review.tuicr_owns_size
            && rt
                .elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(TEAM) && node.focused),
        "Returning to the PR should leave focus in the queue and preserve the shared grid",
    );
    screenshot(rt, &dir.join("review-revisited-split.png"))?;
    let diff = rt.state.review_tuicr_visit();
    tap(rt, "review-switch-agent")?;
    tap(rt, &claude_key)?;
    wait(rt, |s| {
        preview_contains(&s.snapshot.review.agent, "CLAUDE_REVIEW_AGENT")
    })?;
    ensure!(
        rt.state.review.selection_key() == Some(pr)
            && rt.state.snapshot.selected == command
            && rt.state.review_tuicr_visit() == diff
            && !preview_contains(&rt.state.snapshot.review.agent, "REVIEW_SWITCH_CODEX_ONLY")
            && !preview_contains(&rt.state.snapshot.review.tuicr, "REVIEW_SWITCH_CODEX_ONLY"),
        "Switching agents touched a different terminal or replaced the diff",
    );
    tap(rt, "review-switch-agent")?;
    tap(rt, &codex_key)?;
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == codex.target)
    })?;
    let previous = rt
        .state
        .review_agent_route()
        .context("Codex route before unlink")?
        .clone();
    let one_remaining = rt.state.review_companions().len() == 2;
    if one_remaining {
        crate::proof::return_on(rt, "review-switch-agent")?;
        ensure!(
            focused(rt, &claude_key),
            "The chooser should focus the other provider"
        );
    }
    set_link(rt, true)?;
    wait(rt, |s| !linked(s))?;
    ensure!(
        rt.state.review.selection_key() == Some(pr)
            && rt
                .state
                .review
                .requested_agent
                .as_ref()
                .is_none_or(|request| request.target != codex.target)
            && rt
                .state
                .review_companions()
                .iter()
                .all(|agent| agent.target() != &codex.target),
        "Unlinking the visible agent must immediately remove its Review terminal",
    );
    if one_remaining {
        wait(rt, |s| {
            s.review_agent_route()
                .is_some_and(|route| route.target == claude.target)
        })?;
        let current = rt
            .state
            .review_agent_route()
            .context("Remaining Claude route")?;
        ensure!(
            !rt.state.review.show_agent_picker
                && rt.find("review-agent-choices").is_none()
                && focused(rt, &super::agent::input_key(current)),
            "Closing a chooser whose other agent was unlinked should restore the remaining terminal"
        );
    }
    rt.update(|s, _| {
        s.send(collie::worker::Command::ReviewAgentInput(
            previous.clone(),
            serde_json::json!({"type":"paste","payload":{"text":"REVIEW_INPUT_AFTER_UNLINK"}})
                .into(),
        ));
    });
    set_link(rt, false)?;
    wait(rt, linked)?;
    if rt
        .state
        .review
        .requested_agent
        .as_ref()
        .is_none_or(|request| request.target != codex.target)
    {
        if rt.find(&codex_key).is_none() {
            tap(rt, "review-switch-agent")?;
        }
        tap(rt, &codex_key)?;
    }
    wait(rt, |s| {
        s.review_agent_route()
            .is_some_and(|route| route.target == codex.target && route.serial != previous.serial)
    })?;
    ensure!(
        !preview_contains(&rt.state.snapshot.review.agent, "REVIEW_INPUT_AFTER_UNLINK"),
        "An input event from the unlinked visit reached a terminal after its route was revoked",
    );
    println!("PASS Review fences input to an agent whose PR link is removed while displayed");
    rt.update(super::queue::focus);
    step(rt);
    rt.key(Key::Down.into());
    wait(rt, |s| s.review.selection_key() != Some(pr))?;
    set_link(rt, true)?;
    wait(rt, |s| !linked(s))?;
    rt.key(Key::Up.into());
    wait(rt, |s| s.review.selection_key() == Some(pr))?;
    ensure!(
        rt.state
            .review
            .requested_agent
            .as_ref()
            .is_none_or(|request| request.target != codex.target)
            && rt
                .state
                .review_companions()
                .iter()
                .all(|candidate| candidate.target() != &codex.target),
        "Returning to a PR must not reattach a companion unlinked while away",
    );
    println!(
        "PASS arrow navigation restores exact live Review companions, preserves the shared grid, and ignores an unlinked agent"
    );
    println!(
        "PASS Review switches between Claude and Codex on one PR without rebuilding tuicr or redirecting input"
    );
    Ok(())
}

fn preview_contains(
    result: &Option<Result<collie::terminal_screen::TerminalFrame, String>>,
    sample: &str,
) -> bool {
    preview_contents(result).is_some_and(|contents| contents.contains(sample))
}

fn preview_contents(
    result: &Option<Result<collie::terminal_screen::TerminalFrame, String>>,
) -> Option<String> {
    result
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|frame| frame.contents())
}
