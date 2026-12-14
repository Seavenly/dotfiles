use std::{path::Path, time::Instant};

use anyhow::{Context, Result, ensure};
use collie::epic::Status;
use rune::{Key, Runtime};

use super::selected_story;
use crate::{
    State,
    proof::{discover_shortcut, screenshot, step, tap, wait},
};

fn return_from_epic(rt: &mut Runtime<State>) -> Result<()> {
    rt.update(|_, tx| tx.focus(super::FOCUS, true));
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(!rt.state.epic.open, "Return should close Epic");
    Ok(())
}

fn index_width(rt: &Runtime<State>) -> Result<f32> {
    rt.elements()
        .into_iter()
        .find(|item| item.key.as_deref() == Some("epic-index"))
        .map(|item| item.rect[2])
        .context("Epic list bounds")
}

fn tap_panel_action(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    if rt.find("epic-panels-menu").is_none() {
        tap(rt, super::PANELS)?;
    }
    tap(rt, key)
}

fn prove_failure_cues(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
    })?;
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| {
            !model.sources_pending
                && model
                    .stories
                    .get("EPIC-4")
                    .and_then(|story| story.pr.as_ref())
                    .is_some_and(|pull| pull.checks.as_deref() == Some("FAILURE"))
        })
    })?;
    crate::proof::laptop_scale(rt, true);
    tap_panel_action(rt, "epic-index-hide")?;
    let red = crate::ui::color(crate::theme::ERROR_TEXT);
    for (key, status, evidence, file) in [
        (
            "EPIC-3",
            Status::Building,
            "Gate failing · Slice 3/3",
            "epic-run-gate-failure-125.png",
        ),
        (
            "EPIC-4",
            Status::Pr,
            "Checks failing · #72",
            "epic-pr-check-failure-125.png",
        ),
    ] {
        rt.update(|s, tx| s.choose_story(key, tx));
        for _ in 0..18 {
            step(rt);
        }
        let progress_key = format!("epic-story-progress/{key}");
        let story_line = format!("{} · {evidence}", status.label());
        let elements = rt.elements();
        let cue = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(progress_key.as_str()))
            .context("Missing graph evidence line")?;
        ensure!(
            cue.text_color == Some(red)
                && cue
                    .text
                    .as_ref()
                    .is_some_and(|text| text.starts_with(evidence)),
            "{key} should lead with {evidence} in the attention color. Got {:?} in {:?}",
            cue.text,
            cue.text_color
        );
        crate::proof::visible_controls(rt, &[&progress_key])?;
        ensure!(
            elements.iter().any(|el| el
                .text
                .as_ref()
                .is_some_and(|text| text.starts_with(&story_line))
                && el.text_color == Some(red)),
            "Story should use the same failure cue"
        );
        ensure!(
            selected_story(&rt.state).is_some_and(|story| story.status == status)
                && rt
                    .state
                    .epic
                    .model()
                    .is_some_and(|model| model.counts.get(&status) == Some(&1)),
            "A failure cue changed the story lifecycle or its count"
        );
        screenshot(rt, &dir.join(file))?;
    }
    println!("PASS Epic shows failing gates and PR checks in the graph and Story at laptop scale");
    Ok(())
}

fn prove_driver_owner(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::backend::Target;

    #[derive(serde::Deserialize)]
    struct Fixture {
        original: Target,
        relocated: Target,
        gate: std::path::PathBuf,
    }
    let fixture: Fixture = serde_json::from_str(&std::env::var("COLLIE_EPIC_OWNER_FIXTURE")?)?;
    let original = &fixture.original;
    wait(rt, |s| {
        s.attention
            .agents
            .iter()
            .any(|agent| &agent.target == original && agent.archived_at.is_none())
    })?;
    let owner = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == original && agent.archived_at.is_none())
        .context("Missing initial Epic driver")?
        .id
        .clone();
    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
    })?;
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| {
            !model.sources_pending
                && model
                    .entry
                    .holder
                    .as_ref()
                    .is_some_and(|holder| &holder.target == original)
        })
    })?;
    ensure!(
        rt.find("epic-graph-driver").is_none(),
        "Story already shows the driver"
    );
    tap_panel_action(rt, "epic-toggle-story")?;
    crate::proof::laptop_scale(rt, true);
    crate::proof::visible_controls(rt, &["epic-graph-driver", super::PANELS])?;
    screenshot(rt, &dir.join("epic-hidden-story-driver-125.png"))?;
    // Keep the displayed Epic model while testing the faster attention refresh.
    rt.update(|s, tx| {
        s.epic
            .schedule_refresh(std::time::Duration::from_secs(30), tx)
    });
    std::fs::write(fixture.gate.with_extension("opened"), b"")?;
    wait(rt, |s| {
        s.tracked_agent(&owner)
            .is_some_and(|agent| agent.archived_at.is_some())
            && s.attention.agents.iter().any(|agent| {
                &agent.target == original && agent.id != owner && agent.archived_at.is_none()
            })
    })?;
    rt.key(Key::Text("a".into()).into());
    step(rt);
    ensure!(
        rt.state.epic.open && rt.find("epic-graph-driver").is_none(),
        "The stale Epic model offered or opened a replacement conversation"
    );
    screenshot(rt, &dir.join("epic-driver-replaced.png"))?;
    std::fs::write(fixture.gate.with_extension("detached"), b"")?;
    wait(rt, |s| {
        s.attention.agents.iter().any(|agent| {
            agent.id == owner && agent.archived_at.is_none() && agent.target == fixture.relocated
        })
    })?;
    crate::proof::return_on(rt, "epic-graph-driver")?;
    wait(rt, |s| {
        !s.epic.open && s.snapshot.selected.as_ref() == Some(&fixture.relocated)
    })
    .context("Epic should follow its original conversation to the new Rex block")?;
    tap(rt, "show-epic")?;
    wait(rt, |s| s.epic.open && s.epic.model().is_some())?;
    rt.key(Key::Text("a".into()).into());
    wait(rt, |s| {
        !s.epic.open && s.snapshot.selected.as_ref() == Some(&fixture.relocated)
    })
    .context("A should open the same Epic driver after relocation")?;
    println!("PASS Epic revalidates the exact driver through replacement and relocation");
    Ok(())
}

fn prove_outside_dependency(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
    })?;
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        !s.epic.pending && s.epic.model().is_some_and(|model| !model.sources_pending)
    })?;
    tap(rt, "epic-story/EPIC-8")?;
    let key = "epic-dependency/Outside/OTHER-9";
    ensure!(
        rt.find(key).is_none(),
        "An outside ticket requires a configured tracker"
    );
    let tracker_origin = |rt: &mut Runtime<State>, origin: &str| {
        rt.update(|s, tx| {
            s.epic
                .schedule_refresh(std::time::Duration::from_secs(30), tx);
            s.epic
                .models
                .get_mut("EPIC-1")
                .expect("Loaded epic")
                .tracker_origin = Some(origin.to_owned());
        });
        step(rt);
    };
    tracker_origin(rt, "https://elsewhere.example");
    ensure!(
        rt.find(key).is_none(),
        "An unrecognized tracker cannot supply an issue link"
    );
    tracker_origin(rt, "https://fixture.atlassian.net");
    crate::proof::laptop_scale(rt, true);
    rt.update(|_, tx| tx.scroll_into_view_in("epic-story-scroll", key));
    step(rt);
    crate::proof::visible_controls(rt, &[key])?;
    screenshot(rt, &dir.join("epic-outside-tracker-link-125.png"))?;
    tap(rt, key)?;
    let url = "https://fixture.atlassian.net/browse/OTHER-9";
    ensure!(
        rt.take_url_requests() == [url],
        "The dependency should open its exact tracker ticket"
    );
    rt.update(|_, tx| tx.focus_when_shown(key, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.take_url_requests() == [url]
            && rt.state.epic.open
            && rt.state.epic.selected.as_deref() == Some("EPIC-8"),
        "Return should open the same ticket and retain the selected Epic story"
    );
    let jira = "epic-open-tracker";
    rt.update(|_, tx| tx.scroll_into_view_in("epic-story-scroll", jira));
    step(rt);
    crate::proof::return_on(rt, jira)?;
    ensure!(
        rt.take_url_requests() == ["https://fixture.atlassian.net/browse/EPIC-8"]
            && rt.state.epic.selected.as_deref() == Some("EPIC-8"),
        "Return on Jira should open the selected story’s ticket"
    );
    rt.update(|_, tx| tx.focus_when_shown(super::FOCUS, true));
    step(rt);
    let tracker: rune::KeyEvent = Key::Text("o".into()).into();
    rt.key(tracker.clone());
    for _ in 0..3 {
        rt.repeat_key(tracker.clone());
        step(rt);
    }
    ensure!(
        rt.take_url_requests() == ["https://fixture.atlassian.net/browse/EPIC-8"],
        "Holding O should open exactly one ticket for the focused story"
    );
    println!("PASS Epic opens an outside dependency in Jira while keeping its current story");
    Ok(())
}

mod phone;

pub(crate) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("phone") {
        return phone::run(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("scale") {
        return prove_graph_scale(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("index-scale") {
        return prove_index_scale(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("transport") {
        return prove_independent_reads(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("outside-link") {
        return prove_outside_dependency(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("holder-owner") {
        return prove_driver_owner(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("failure-cues") {
        return prove_failure_cues(rt, dir);
    }
    if std::env::var("COLLIE_EPIC_PROOF").as_deref() == Ok("evidence") {
        tap(rt, "show-epic")?;
        wait(rt, |s| {
            s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
        })?;
        tap(rt, "epic-entry/EPIC-1")?;
        wait(rt, |s| {
            s.epic.chosen.as_deref() == Some("EPIC-1") && s.epic.model().is_some()
        })?;
        tap(rt, "epic-story/EPIC-3")?;
        ensure!(
            selected_story(&rt.state).is_some_and(|story| {
                story.status == Status::Building
                    && story.run.as_ref().is_some_and(|run| run.unavailable)
            }),
            "Epic must keep a running story in Building when the ledger is damaged"
        );
        screenshot(rt, &dir.join("epic-progress-unavailable.png"))?;
        println!("PASS Epic renders unavailable progress while the story stays in Building");
        return Ok(());
    }
    if matches!(std::env::var("COLLIE_EPIC_PROOF").as_deref(), Ok("reopen")) {
        tap(rt, "show-epic")?;
        wait(rt, |s| selected_story(s).is_some())?;
        let story = rt.state.epic.selected.clone();
        ensure!(
            story.as_deref() == Some("EPIC-3"),
            "Epic reopened on a different story"
        );
        ensure!(
            rt.find("epic-story-detail").is_none(),
            "Epic reopened the hidden story pane"
        );
        ensure!(
            rt.find("epic-index").is_none(),
            "A fresh Collie window should restore the collapsed Epic list"
        );
        screenshot(rt, &dir.join("epic-reopened-quiet.png"))?;
        tap_panel_action(rt, "epic-index-show")?;
        ensure!(
            rt.state.command.epic_index_width() == Some(276) && index_width(rt)? == 276.0,
            "Reopening the list should restore its saved Epic list width"
        );
        tap_panel_action(rt, "epic-toggle-story")?;
        ensure!(
            rt.find("epic-story-detail").is_some() && rt.state.epic.selected == story,
            "Restoring the story pane changed the selected story",
        );
        println!("PASS Epic remembers the story pane across a client restart");
        return Ok(());
    }
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("EPIC_HOLDER_READY"))
    })?;
    let holder = rt.state.snapshot.selected.clone().expect("Holder terminal");
    wait(rt, |s| {
        s.attention.agents.iter().any(|agent| {
            agent.target == holder
                && agent.archived_at.is_none()
                && s.epic.held_by(&agent.id).is_some()
        })
    })?;
    let link = format!("task-epic/{}", holder.block);
    let help = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some(&link))
            .and_then(|node| node.help)
            .unwrap_or_default()
    };
    ensure!(
        help(rt).starts_with("Epic EPIC-1 · ") && help(rt).ends_with(" stories"),
        "An unopened Epic link should show its exact issue and discovered story count"
    );
    tap(rt, "new-terminal")?;
    wait(rt, |s| {
        s.snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target != &holder)
    })?;
    let previous = rt.state.snapshot.selected.clone();
    if std::env::var_os("COLLIE_TEST_EPIC_LEADER_REVIEW").is_some() {
        tap(rt, "show-epic")?;
        tap(rt, "epic-entry/BETA-1")?;
        wait(rt, |s| {
            s.epic.chosen.as_deref() == Some("BETA-1") && s.epic.model().is_some()
        })?;
        return_from_epic(rt)?;
        wait(rt, |s| !s.epic.open && s.snapshot.selected == previous)?;
        rt.update(|s, tx| s.open_review_for("fixture/app#72".into(), holder.clone(), tx));
        let same_agent = |s: &State| {
            s.review.open
                && s.snapshot.selected == previous
                && s.review_agent_route()
                    .is_some_and(|route| route.target == holder)
        };
        wait(rt, same_agent).context(
            "Open Review with its linked Epic driver and an independent Command terminal",
        )?;
        tap(rt, "show-shortcuts")?;
        crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
        tap(rt, "close-shortcuts")?;
        let cold = std::env::var_os("COLLIE_TEST_EPIC_LEADER_COLD").is_some();
        if cold {
            rt.update(|s, _| s.epic.index = None);
            step(rt);
        }
        tap(rt, "review-agent-input")?;
        rt.key(crate::proof::terminal_prefix_chord());
        rt.key(Key::Text("e".into()).into());
        rt.frame(0.0);
        if cold {
            ensure!(
                rt.state.epic.open && rt.state.epic.chosen.is_none(),
                "A pending linked Epic should wait for an index before choosing a run"
            );
        }
        wait(rt, |s| {
            s.epic.open
                && s.epic.chosen.as_deref() == Some("EPIC-1")
                && s.epic.model().is_some()
                && s.snapshot.selected == previous
        })
        .context("Ctrl-A E should open the linked Review agent's Epic")?;
        return_from_epic(rt)?;
        wait(rt, same_agent).context("Returning should reopen the same linked Review terminal")?;
        println!(
            "PASS Ctrl-A E opens the linked Review agent's Epic and returns to the same live PR terminal"
        );
        return Ok(());
    }
    let holder_row = format!("block/{}", holder.block);
    for narrow in [false, true] {
        if narrow {
            let sidebar = rt
                .find("resize-sidebar")
                .context("Command sidebar divider")?;
            crate::proof::drag_terminal(rt, sidebar, (sidebar.0 - 180.0, sidebar.1));
            ensure!(
                rt.find("expand-sidebar").is_some(),
                "Command sidebar did not narrow"
            );
        }
        rt.update(|_, tx| tx.focus(&holder_row, true));
        step(rt);
        rt.key(Key::Text("e".into()).into());
        step(rt);
        ensure!(
            rt.state.epic.open,
            "E on a focused agent should open its linked Epic (narrow sidebar: {narrow})."
        );
        wait(rt, |s| {
            s.epic.chosen.as_deref() == Some("EPIC-1")
                && s.epic.model().is_some()
                && s.snapshot.selected == previous
        })?;
        ensure!(
            rt.find("navigation-feedback").is_none(),
            "A linked agent should open its Epic without the fallback notice."
        );
        if narrow {
            screenshot(rt, &dir.join("epic-opened-from-agent-rail.png"))?;
        }
        return_from_epic(rt)?;
        wait(rt, |s| !s.epic.open && s.snapshot.selected == previous)?;
    }
    tap(rt, "expand-sidebar")?;
    println!(
        "PASS both Command sidebar widths open the focused agent's exact Epic without switching terminals"
    );
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "terminal")?;
    rt.key(crate::proof::terminal_prefix_chord());
    rt.key(Key::Text("e".into()).into());
    step(rt);
    ensure!(rt.state.epic.open, "Ctrl-A E should open Epic from a shell");
    ensure!(
        rt.state.epic.chosen.as_deref() == Some("EPIC-1")
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("navigation-feedback")
                    && node.text.as_deref() == Some("No linked epic. Showing EPIC-1")
            }),
        "An unlinked shell should explain why Epic reopened the last viewed run."
    );
    screenshot(rt, &dir.join("epic-unlinked-terminal-fallback.png"))?;
    return_from_epic(rt)?;
    wait(rt, |s| !s.epic.open && s.snapshot.selected == previous)?;
    ensure!(
        rt.find("navigation-feedback").is_none(),
        "The Epic notice should stay on the Epic workspace."
    );
    tap(rt, &link)?;
    wait(rt, |s| {
        s.epic.open && s.epic.chosen.as_deref() == Some("EPIC-1") && s.epic.model().is_some()
    })?;
    ensure!(
        rt.state.snapshot.selected == previous,
        "Opening the task's Epic switched terminals"
    );
    ensure!(
        rt.find("epic-holder-question").is_some(),
        "Epic hid the driving agent's open question"
    );
    ensure!(
        rt.find("epic-run-progress/EPIC-1").is_some(),
        "The loaded epic should show a progress meter in the run list",
    );
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| !model.sources_pending)
    })?;
    return_from_epic(rt)?;
    wait(rt, |s| !s.epic.open && s.snapshot.selected == previous)?;
    ensure!(
        help(rt).contains("1/") && help(rt).contains("done"),
        "The Command mark lost the verified Epic progress summary"
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    step(rt);
    screenshot(rt, &dir.join("command-epic-mark-laptop.png"))?;
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    tap(rt, &link)?;
    wait(rt, |s| s.epic.open && s.epic.model().is_some())?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.status == Status::You),
        "The graph didn't select its attention-first story"
    );
    ensure!(
        rt.find("epic-key-hints").is_some(),
        "Default graph key hints are missing"
    );
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| !model.sources_pending)
    })?;
    let titles = [
        "Story".to_owned(),
        format!("Epics · {}", rt.state.epic.entries().len()),
        rt.state
            .epic
            .model()
            .context("Epic heading model")?
            .entry
            .key
            .clone(),
    ];
    for (active, key) in ["epic-story-scroll", "epic-index-search", "epic-graph"]
        .into_iter()
        .enumerate()
    {
        rt.key(crate::proof::app_chord('\\'));
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(key)),
            "Epic focus cycle did not reach {key}"
        );
        ensure!(
            rt.state.epic.selected.as_deref() == Some("EPIC-5")
                && rt.state.snapshot.selected == previous,
            "Epic focus changed the selected story or Rex terminal"
        );
        step(rt);
        ensure!(
            titles
                .iter()
                .enumerate()
                .all(|(index, title)| crate::proof::heading_tone(rt, title, active == index)),
            "Only the Epic pane that owns {key} should have an accent heading"
        );
        ensure!(
            rt.find("epic-key-hints").is_some() == (key == "epic-graph"),
            "The graph should only show keyboard hints when it has focus"
        );
    }
    screenshot(rt, &dir.join("epic-graph-keyboard-heading.png"))?;
    println!("PASS Epic cycles graph, selected story, and run list with one shortcut");
    rt.key(crate::proof::app_chord('\\'));
    step(rt);
    rt.set_viewport((390.0, 800.0), 1.0);
    screenshot(rt, &dir.join("epic-refolded-story.png"))?;
    ensure!(
        crate::proof::focused(rt, "epic-story-scroll")
            && rt.state.epic.selected.as_deref() == Some("EPIC-5")
            && rt.find("epic-graph").is_none(),
        "Refolding should keep the same story details focused"
    );
    tap(rt, "compact-epic-graph")?;
    rt.update(|_, tx| tx.focus_when_shown(super::FOCUS, true));
    step(rt);
    let (key, next) = [
        (Key::Right, 1, 0),
        (Key::Down, 0, 1),
        (Key::Left, -1, 0),
        (Key::Up, 0, -1),
    ]
    .into_iter()
    .find_map(|(key, x, y)| {
        rt.state
            .epic
            .move_story(rt.state.command.epic_hide_done(), x, y)
            .map(|story| (key, story))
    })
    .context("Adjacent story")?;
    rt.key(key.into());
    step(rt);
    ensure!(
        rt.state.epic.selected.as_deref() == Some(&next)
            && crate::proof::focused(rt, super::FOCUS)
            && rt.find("epic-story-detail").is_none(),
        "Arrow navigation on a phone must stay in the graph"
    );
    let docked = (
        rt.state.command.epic_hide_index(),
        rt.state.command.epic_hide_story(),
    );
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(crate::proof::focused(rt, "epic-index-search"));
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(crate::proof::focused(rt, super::FOCUS));
    rt.key(Key::Text("e".into()).into());
    step(rt);
    ensure!(crate::proof::focused(rt, "epic-index-search"));
    rt.paste("EPIC-1");
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(crate::proof::focused(rt, super::FOCUS));
    rt.key(Key::Text("i".into()).into());
    step(rt);
    ensure!(crate::proof::focused(rt, "epic-story-scroll"));
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(crate::proof::focused(rt, super::FOCUS));
    let story = selected_story(&rt.state).context("Selected graph story")?;
    let (x, y) = rt
        .find(&format!("epic-story/{}", story.key))
        .context("Visible story after returning to the graph")?;
    rt.touch(4, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(4, rune::TouchPhase::Ended, x, y, 0.1);
    step(rt);
    ensure!(crate::proof::focused(rt, "epic-story-scroll"));
    screenshot(rt, &dir.join("epic-phone-story-navigation.png"))?;
    for key in ["epic-open-agent", "epic-open-older-request"] {
        let (bounds, _) = rt.presented(key).with_context(|| format!("Story action {key}"))?;
        ensure!(bounds[2] >= 44.0 && bounds[3] >= 44.0, "{key}: {bounds:?}");
    }
    ensure!(
        rt.find("epic-panels").is_none()
            && docked
                == (
                    rt.state.command.epic_hide_index(),
                    rt.state.command.epic_hide_story()
                ),
        "Phone pane navigation must preserve desktop pane preferences"
    );
    println!("PASS phone Epic navigates the graph, run search, and Story by touch and keyboard");
    let active_story = rt.state.epic.selected.clone();
    rt.key(Key::Escape.into());
    step(rt);
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(crate::proof::focused(rt, super::index::INPUT));
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(180.0);
    step(rt);
    rt.ime(rune::Ime::Commit(" ".into()));
    step(rt);
    screenshot(rt, &dir.join("epic-landscape-search-above-keyboard.png"))?;
    let (tabs, _) = rt.presented("compact-epic-tabs").context("Landscape Epic panes")?;
    let (input, _) = rt.presented(super::index::INPUT).context("Landscape Epic search")?;
    ensure!(
        tabs[0] + tabs[2] <= input[0] && input[1] <= tabs[1] + 24.0
            && input[1] + input[3] <= 180.5
            && crate::proof::focused(rt, super::index::INPUT),
        "Epic pane tabs should keep space for the focused search above the keyboard. Tabs {tabs:?}, search {input:?}"
    );
    crate::proof::visible_controls(rt, &[super::index::INPUT, super::GRAPH_TAB])?;
    let controls = rt.elements();
    ensure!(
        controls.iter().any(|node| {
            node.key.as_deref() == Some(super::index::INPUT)
                && node.text.as_deref() == Some("EPIC-1 ")
        }) && controls.iter().any(|node| {
                node.key.as_deref().is_some_and(|key| key.starts_with("epic-entry/"))
                    && node.visible[3] >= node.rect[3] - 1.0 && node.rect[3] > 0.0
            }),
        "The typed query and a matching Epic should both be visible"
    );
    rt.set_viewport((664.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [320.0, 0.0, 24.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    screenshot(rt, &dir.join("epic-folded-search-keyboard.png"))?;
    let folded_input = rt.presented(super::index::INPUT).context("Folded Epic search")?.0;
    ensure!(
        folded_input[0] + folded_input[2] <= 320.5 && folded_input[1] + folded_input[3] <= 180.5
            && crate::proof::focused(rt, super::index::INPUT)
            && rt.elements().iter().any(|node| {
                node.key.as_deref().is_some_and(|key| key.starts_with("epic-entry/"))
                    && node.visible[3] >= node.rect[3] - 1.0 && node.rect[3] > 0.0
            }),
        "The folded Epic search should keep its field and matching entry above the keyboard: {folded_input:?}"
    );
    rt.set_display_features([]);
    rt.set_viewport((680.0, 360.0), 1.0);
    rt.set_keyboard_inset(0.0);
    rt.update(|_, tx| tx.focus(super::INDEX_TAB, false));
    step(rt);
    crate::proof::android_back(rt);
    ensure!(
        rt.state.epic.open
            && rt.state.compact_epic_pane == super::CompactPane::Index
            && rt.elements().iter().any(|node| {
                node.key.as_deref() == Some(super::index::INPUT)
                    && node.text.as_deref().unwrap_or_default().is_empty()
            })
            && rt.state.epic.selected == active_story
            && crate::proof::focused(rt, super::INDEX_TAB),
        "Android Back should clear the visible Epic filter without leaving the Index when focus moved to its tab"
    );
    rt.set_touch_controls(true);
    for (tab, pane) in [
        (super::STORY_TAB, super::STORY_SCROLL),
        (super::INDEX_TAB, super::index::INPUT),
        (super::GRAPH_TAB, super::FOCUS),
    ] {
        rt.set_viewport((390.0, 800.0), 1.0);
        step(rt);
        rt.update(|_, tx| tx.focus(tab, true));
        step(rt);
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(crate::proof::focused(rt, tab));
        rt.set_viewport((840.0, 720.0), 1.0);
        step(rt);
        if tab == super::INDEX_TAB {
            let (bounds, _) = rt.presented(super::index::INPUT).context("Unfolded Epic search")?;
            ensure!(bounds[3] >= 44.0, "Epic search needs a full touch target after unfolding: {bounds:?}");
        }
        ensure!(
            crate::proof::focused(rt, pane)
                && rt.state.epic.selected == active_story
                && rt.state.snapshot.selected == previous,
            "Unfolding from {tab} should focus {pane} and preserve the story and Rex terminal. Focus: {:?}, story: {:?}",
            rt.elements().into_iter().find(|node| node.focused).and_then(|node| node.key),
            rt.state.epic.selected
        );
        if pane == super::STORY_SCROLL {
            screenshot(rt, &dir.join("epic-unfolded-story-focus.png"))?;
        }
    }
    rt.set_touch_controls(false);
    println!("PASS Epic hands focused phone tabs to their docked panes when unfolding");
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    rt.update(|s, tx| {
        s.epic.search = super::index::Search::default();
        s.choose_story("EPIC-5", tx);
    });
    step(rt);
    rt.frame(0.25);
    let attention_story = rt.find("epic-story/EPIC-5").expect("Attention story");
    let provider =
        std::path::PathBuf::from(std::env::var_os("EPIC_PROOF_MODE").expect("Provider fixture"));
    std::fs::write(&provider, "slow")?;
    rt.key(Key::Text("g".into()).into());
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| model.sources_pending)
    })?;
    rt.frame(0.25);
    ensure!(
        rt.find("epic-story/EPIC-5") == Some(attention_story),
        "Refreshing a source moved the active story card",
    );
    std::fs::write(&provider, "ready")?;
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| !model.sources_pending)
    })?;
    rt.key(Key::Text("t".into()).into());
    step(rt);
    ensure!(
        rt.state.epic.open
            && !rt.state.review.open
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("No local review for EPIC-5"))
            && rt.find("epic-story/EPIC-5") == Some(attention_story),
        "The review shortcut must explain an unavailable review and leave the graph in place",
    );
    screenshot(rt, &dir.join("epic-local-review-unavailable.png"))?;
    println!(
        "PASS Epic retains story geometry during a background refresh and explains an unavailable review"
    );
    screenshot(rt, &dir.join("01-epic-graph.png"))?;
    if std::env::var_os("COLLIE_LAPTOP_SCALE_PROOF").is_some() {
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("epic-laptop-125.png"))?;
        let elements = rt.elements();
        let node = |key| {
            elements
                .iter()
                .find(|item| item.key.as_deref() == Some(key))
                .with_context(|| format!("Missing {key}"))
        };
        let card = node("epic-story/EPIC-3")?;
        let title = node("epic-story-title/EPIC-3")?;
        let detail = node("epic-story-progress/EPIC-3")?;
        ensure!(
            title.rect[3] >= 25.0
                && title.visible[3] == title.rect[3]
                && detail.rect[1] >= title.rect[1] + title.rect[3]
                && detail.rect[1] + detail.rect[3] <= card.rect[1] + card.rect[3] - 4.0,
            "The full two-line title and its progress should fit inside the laptop card. Title {:?}, progress {:?}, card {:?}",
            title.rect,
            detail.rect,
            card.rect,
        );
        ensure!(
            rt.state.snapshot.selected == previous,
            "Reflowing graph titles must preserve the live Rex target",
        );
        crate::proof::visible_controls(
            rt,
            &[
                "epic-index-search",
                super::PANELS,
                "epic-story/EPIC-5",
                "epic-story/EPIC-3",
            ],
        )?;
        let legend = node("epic-edge-legend")?;
        if let Ok(hints) = node("epic-key-hints/group")
            && rt.state.epic.graph_width >= 370.0
        {
            ensure!(
                legend.rect[0] + legend.rect[2] <= hints.rect[0]
                    && ((legend.rect[1] + legend.rect[3] / 2.0)
                        - (hints.rect[1] + hints.rect[3] / 2.0))
                        .abs()
                        <= 2.0
                    && hints.visible[2] + 0.5 >= hints.rect[2],
                "The compact graph should keep the legend and keyboard hints on the same row, legend {:?}, hints {:?} visible {:?}",
                legend.rect,
                hints.rect,
                hints.visible
            );
        }
        ensure!(
            rt.state.epic.selected.as_deref() == Some("EPIC-5"),
            "The narrower Epic layout changed the selected story"
        );
        ensure!(
            rt.find("epic-index-hide").is_none() && rt.find("epic-toggle-story").is_none(),
            "Epic should keep panel toggles inside the toolbar menu"
        );
        crate::proof::return_on(rt, super::PANELS)?;
        crate::proof::visible_controls(rt, &["epic-index-hide", "epic-toggle-story"])?;
        ensure!(
            rt.elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some("epic-index-hide") }),
            "Opening Panels from the keyboard should focus its first action"
        );
        screenshot(rt, &dir.join("epic-panels-laptop-125.png"))?;
        rt.key(Key::Escape.into());
        step(rt);
        ensure!(
            rt.find("epic-panels-menu").is_none()
                && rt
                    .elements()
                    .iter()
                    .any(|node| { node.focused && node.key.as_deref() == Some(super::PANELS) }),
            "Escape should dismiss Epic Panels and return focus to its trigger"
        );
        crate::proof::prove_notifications_from_menu(
            rt,
            super::PANELS,
            "epic-index-hide",
            "epic-panels-menu",
        )?;
        crate::proof::return_on(rt, super::PANELS)?;
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(
            rt.find("epic-panels-menu").is_none()
                && rt.state.command.epic_hide_index()
                && rt.state.epic.selected.as_deref() == Some("EPIC-5"),
            "Return on the focused list action should collapse that panel without changing stories"
        );
        crate::proof::return_on(rt, super::PANELS)?;
        rt.key(Key::Enter.into());
        step(rt);
        ensure!(!rt.state.command.epic_hide_index());
        rt.update(|_, tx| tx.focus(super::FOCUS, true));
        step(rt);
        for (caption, hidden) in [("Hide story details", true), ("Show story details", false)] {
            rt.key(crate::proof::palette_chord());
            step(rt);
            rt.paste(caption);
            step(rt);
            ensure!(rt.find("palette-command/epic-story").is_some());
            rt.key(Key::Enter.into());
            wait(rt, |s| s.command.epic_hide_story() == hidden)?;
            ensure!(rt.state.epic.selected.as_deref() == Some("EPIC-5"));
        }
        println!("PASS Epic palette toggles the Story pane and preserves the selected story");
        for expected in ["EPIC-3", "EPIC-4"] {
            rt.key(Key::Right.into());
            for _ in 0..18 {
                step(rt);
            }
            ensure!(rt.state.epic.selected.as_deref() == Some(expected));
        }
        crate::proof::visible_controls(rt, &["epic-story/EPIC-4"])?;
        let last = "epic-story/EPIC-4";
        let followed = rt.find(last).context("Visible story in the last wave")?;
        let (x, y) = rt.find("epic-graph").context("Graph viewport")?;
        rt.wheel_xy(x, y, 340.0, 0.0);
        step(rt);
        let panned = rt.find(last).context("Panned story in the last wave")?;
        ensure!(
            panned.0 > followed.0 + 80.0,
            "Horizontal trackpad input did not pan the graph"
        );
        rt.key(Key::Right.into());
        for _ in 0..18 {
            step(rt);
        }
        ensure!(
            rt.find(last) == Some(panned) && rt.state.epic.selected.as_deref() == Some("EPIC-4"),
            "Right at the final wave must leave a manually panned graph where it is"
        );
        screenshot(rt, &dir.join("epic-laptop-panned-125.png"))?;
        println!(
            "PASS Epic follows changing stories and preserves a manually panned graph at the last wave"
        );
        tap_panel_action(rt, "epic-index-hide")?;
        rt.key(Key::Left.into());
        step(rt);
        rt.key(Key::Right.into());
        step(rt);
        for (width, height) in [(1040.0, 640.0), (1280.0, 760.0)] {
            rt.set_viewport((width, height), 1.0);
            step(rt);
            let nodes = rt.elements();
            for key in ["epic-story/EPIC-3", "epic-story/EPIC-4"] {
                ensure!(
                    nodes.iter().any(|node| {
                        node.key.as_deref() == Some(key) && node.visible[2] >= node.rect[2] - 0.5
                    }),
                    "Collapsing the Epic list should show both connected cards at width {width}"
                );
            }
            ensure!(
                rt.find("epic-index").is_none()
                    && rt.find("epic-story-detail").is_some()
                    && rt.state.epic.selected.as_deref() == Some("EPIC-4")
                    && rt.state.snapshot.selected == previous,
                "The compact Epic graph should retain its story and exact Rex selection"
            );
            screenshot(
                rt,
                &dir.join(format!("epic-collapsed-index-{width}-125.png")),
            )?;
        }
        rt.key(Key::Text("/".into()).into());
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some("epic-index-search") })
                && rt.state.epic.selected.as_deref() == Some("EPIC-4"),
            "Slash should restore the Epic list and focus search without choosing a different story"
        );
        rt.key(Key::Escape.into());
        step(rt);
        rt.set_viewport((1040.0, 640.0), 1.0);
        step(rt);
        println!(
            "PASS Epic collapses the list with both connected stories and Story visible at laptop scale"
        );
        for _ in 0..2 {
            rt.key(Key::Left.into());
            step(rt);
        }
        ensure!(rt.state.epic.selected.as_deref() == Some("EPIC-5"));
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
    }
    rt.key(Key::Right.into());
    step(rt);
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-3"),
        "Graph keyboard focus did not move across waves"
    );
    discover_shortcut(rt, "tuicr", "Open the story’s local tuicr review")?;
    ensure!(
        rt.find("epic-edge-legend").is_some()
            && rt.find("epic-dependency/Stacked on/EPIC-2").is_some()
            && rt.find("epic-dependency/Blocks/EPIC-4").is_some(),
        "Epic should explain both edge types and label the selected story’s dependencies",
    );
    screenshot(rt, &dir.join("02-epic-run-detail.png"))?;
    crate::proof::return_on(rt, "epic-dependency/Stacked on/EPIC-2")?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-2")
            && rt.find("epic-dependency/Base for/EPIC-3").is_some(),
        "Following a stacked edge should select its base and show the reverse relationship",
    );
    tap(rt, "epic-dependency/Base for/EPIC-3")?;
    rt.key(Key::Right.into());
    for _ in 0..18 {
        step(rt);
    }
    ensure!(
        rt.find("epic-open-pr").is_some(),
        "The built story's PR link did not surface"
    );
    let elements = rt.elements();
    let story_node = |key| {
        elements
            .iter()
            .find(|item| item.key.as_deref() == Some(key))
            .with_context(|| format!("Missing {key}"))
    };
    let evidence = story_node("epic-story-evidence")?;
    let summary = story_node("epic-pr-summary")?;
    let files = story_node("epic-pr-files")?;
    let question = story_node("epic-holder-question")?;
    ensure!(
        evidence.rect[1] < summary.rect[1]
            && summary.rect[1] + summary.rect[3] <= question.rect[1]
            && question.rect[1] + question.rect[3] <= files.rect[1],
        "Story should show PR status and the driver’s question before changed files",
    );
    ensure!(
        selected_story(&rt.state)
            .and_then(|story| story.pr.as_ref())
            .is_some_and(|pull| {
                pull.checks.as_deref() == Some("SUCCESS") && pull.unresolved == Some(1)
            }),
        "The selected story lost provider check and review status"
    );
    let shows = |expected| {
        elements
            .iter()
            .any(|element| element.text.as_deref() == Some(expected))
    };
    ensure!(
        shows("Blocked on GitHub") && shows("Approved · ≥1 unresolved") && !shows("Ready to merge"),
        "Epic presented a blocked PR or its sampled threads as complete",
    );
    let blocked = crate::ui::color(crate::theme::ERROR_TEXT);
    screenshot(rt, &dir.join("04-epic-pr-detail.png"))?;
    let selected = "epic-story/EPIC-4";
    let other = "epic-story/EPIC-5";
    let (x, y) = rt.find(other).context("Neighboring story card")?;
    rt.pointer_move(x, y);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let nodes = rt.elements();
    let card = |key| nodes.iter().find(|node| node.key.as_deref() == Some(key));
    let hovered = card(other).context("Hovered story card")?;
    let selected = card(selected).context("Selected story card")?;
    ensure!(
        hovered.hover > 0.9
            && (hovered.fill.luminance() - selected.fill.luminance()).abs() > 0.01
            && rt.state.epic.selected.as_deref() == Some("EPIC-4"),
        "Hovering another story should keep the selected card distinct"
    );
    screenshot(rt, &dir.join("epic-hover-and-selection.png"))?;
    rt.pointer_move(0.0, 0.0);
    step(rt);
    for (key, expected) in [
        ("epic-story-progress/EPIC-4", "Merge blocked · #72"),
        ("epic-story-evidence", "PR open · Merge blocked · #72"),
    ] {
        let evidence = elements
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .with_context(|| format!("Missing PR merge evidence in {key}"))?;
        ensure!(
            evidence.text.as_deref() == Some(expected) && evidence.text_color == Some(blocked),
            "{key} should lead with {expected} in the attention color, got {:?} in {:?}",
            evidence.text,
            evidence.text_color
        );
    }
    println!("PASS Epic leads with a known merge blocker even when a PR already has approval");
    crate::proof::return_on(rt, "epic-open-github")?;
    ensure!(
        rt.take_url_requests() == ["https://github.com/fixture/app/pull/72"]
            && rt.state.epic.selected.as_deref() == Some("EPIC-4"),
        "Return on GitHub should open the selected story’s pull request"
    );
    rt.update(|_, tx| tx.focus_when_shown(super::FOCUS, true));
    step(rt);
    rt.key(Key::Enter.into());
    for _ in 0..3 {
        rt.repeat_key(Key::Enter.into());
        step(rt);
    }
    ensure!(
        rt.take_url_requests() == ["https://github.com/fixture/app/pull/72"],
        "Holding Return on the graph should open the selected pull request once"
    );
    let file = "src/terminal/metrics.rs";
    let file_key = format!("epic-patch-file/{file}");
    let connected = (rt.find(&file_key), rt.find("epic-open-pr"));
    let hq = rt.state.review.worker.take();
    rt.update(|_, tx| tx.instant());
    step(rt);
    ensure!(
        connected.0.is_some()
            && connected.1.is_some()
            && connected == (rt.find(&file_key), rt.find("epic-open-pr")),
        "An HQ interruption should keep the story's file and PR controls in place",
    );
    rt.state.review.worker = hq;
    rt.update(|_, tx| tx.instant());
    step(rt);
    let more = super::story::MORE_FILES;
    tap(rt, more)?;
    wait(rt, |s| s.review.open && s.review.file().is_some())
        .context("Load the Epic PR's native patch for the file picker")?;
    ensure!(
        rt.find("diff-file-picker-dialog").is_some()
            && rt
                .state
                .review
                .file()
                .is_some_and(|selected| selected.path == file)
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("5 of 5 files")),
        "Epic should open the changed-file picker after the patch loads"
    );
    screenshot(rt, &dir.join("epic-pr-file-picker.png"))?;
    rt.paste("main.rs");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review
            .file()
            .is_some_and(|file| file.path == "src/main.rs")
    })?;
    ensure!(rt.find("diff-file-picker-dialog").is_none());
    crate::proof::return_on(rt, "review-back-to-epic")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(more))
            && selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-4")
            && rt.state.snapshot.selected == previous,
        "Return on Back to Epic should focus Browse files on the exact story"
    );
    screenshot(rt, &dir.join("epic-return-from-pr-file-picker.png"))?;
    println!(
        "PASS Epic browses a file outside the Story preview and returns to the same action and terminal"
    );
    let focused_file = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(file_key.as_str()))
    };
    rt.update(|_, tx| {
        tx.scroll_into_view_in("epic-story-scroll", &file_key);
        tx.focus_when_shown(&file_key, true);
    });
    step(rt);
    ensure!(
        focused_file(rt),
        "The Epic changed-file row must take keyboard focus"
    );
    for keyboard in [true, false] {
        if keyboard {
            rt.key(Key::Enter.into());
        } else {
            tap(rt, &file_key)?;
        }
        wait(rt, |s| {
            s.review.open
                && s.review
                    .file()
                    .is_some_and(|selected| selected.path == file)
        })
        .context("Open the exact Epic file by click or Return")?;
        screenshot(rt, &dir.join("06-epic-file-in-review.png"))?;
        tap(rt, "review-back-to-epic")?;
        ensure!(
            selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-4")
                && rt.state.snapshot.selected == previous
                && focused_file(rt),
            "Opening a story file should keep the original story, file row and terminal on return",
        );
    }
    screenshot(rt, &dir.join("epic-return-to-file-row.png"))?;
    println!(
        "PASS Epic opens its exact changed file by click or Return and restores that row after Review"
    );
    let pr = super::story::PR_REVIEW;
    for keyboard in [false, true] {
        if keyboard {
            rt.key(Key::Enter.into());
        } else {
            tap(rt, pr)?;
        }
        wait(rt, |s| s.review.open).context("Open the whole Epic PR by click or Return")?;
        ensure!(rt.elements().iter().any(|node| {
            node.text
                .as_deref()
                .is_some_and(|label| label.contains("fixture/app#72"))
        }));
        tap(rt, "review-back-to-epic")?;
        ensure!(
            selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-4")
                && rt.state.snapshot.selected == previous
                && rt
                    .elements()
                    .iter()
                    .any(|node| { node.focused && node.key.as_deref() == Some(pr) }),
            "Reviewing the whole PR should return focus to the exact Story action"
        );
    }
    screenshot(rt, &dir.join("epic-return-to-pr-action.png"))?;
    println!("PASS Epic returns to the whole PR action on the exact story");
    rt.key(Key::Escape.into());
    wait(rt, |s| {
        !s.epic.open && !s.review.open && s.snapshot.selected == previous
    })?;
    tap(rt, "show-epic")?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-4"),
        "Returning from Review should preserve Epic's original exit and story",
    );

    tap(rt, "epic-story/EPIC-7")?;
    step(rt);
    ensure!(
        selected_story(&rt.state).is_some_and(|story| {
            story.status == Status::Built && story.words == "Changes requested locally"
        }) && rt.elements().iter().any(|node| {
            node.key.as_deref() == Some("epic-story-progress/EPIC-7")
                && node.text.as_deref() == Some("Changes requested locally")
        }),
        "A local change request should retain Built and describe the work still needed",
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.path.contains("epic-key-hints")
                && node.text.as_deref() == Some("Local review")
                && node.visible[2] > 0.0),
        "The graph should advertise the selected story's available local review"
    );
    screenshot(rt, &dir.join("epic-local-changes-requested.png"))?;
    let local_action = rt
        .find("epic-open-local-review")
        .context("Registered local review")?;
    let hq = rt.state.review.worker.take();
    rt.update(|_, tx| tx.instant());
    step(rt);
    ensure!(
        rt.find("epic-open-local-review") == Some(local_action),
        "Losing the Review connection moved the registered local review action",
    );
    rt.key(Key::Text("t".into()).into());
    step(rt);
    ensure!(
        rt.state.epic.open
            && rt
                .elements()
                .iter()
                .any(|node| node.text.as_deref() == Some("HQ is reconnecting")),
        "The local review shortcut left Epic during a reconnect",
    );
    rt.state.review.worker = hq;
    rt.update(|_, tx| tx.instant());
    step(rt);
    crate::proof::return_on(rt, "epic-open-local-review")?;
    wait(rt, |s| s.review_tuicr_target().is_some())?;
    let local_review = rt.state.review_tuicr_target().expect("Local review target");
    tap(rt, "review-back-to-epic")?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-7")
            && rt.state.snapshot.selected == previous,
        "Returning from a registered local review changed the story or terminal",
    );
    rt.key(Key::Text("t".into()).into());
    wait(rt, |s| {
        s.review_tuicr_target().as_ref() == Some(&local_review)
    })?;
    tap(rt, "review-back-to-epic")?;
    println!(
        "PASS Epic's focused action and keyboard shortcut open the same registered local review"
    );

    let completion = |rt: &Runtime<State>| -> Result<f32> {
        let (track, _) = rt
            .presented("epic-completion")
            .context("Epic completion track")?;
        let (fill, _) = rt
            .presented("epic-completion-fill")
            .context("Epic completion fill")?;
        let tree = rt.accessibility_json();
        let meter = crate::proof::accessibility_node(&tree, "epic-completion")
            .context("Epic completion should be exposed to accessibility")?;
        ensure!(
            meter["role"] == "progress-indicator"
                && meter["range"][0].as_f64() == Some(1.0)
                && meter["range"][2].as_f64() == Some(7.0),
            "Completion should announce one of seven stories: {meter}"
        );
        Ok(fill[2] / track[2])
    };
    let ratio = completion(rt)?;
    ensure!(
        (ratio - 1.0 / 7.0).abs() < 0.01,
        "Only completed stories should fill the progress meter"
    );
    let before_completed_filter = rt.window_viewport();
    crate::proof::laptop_scale(rt, true);
    rt.update(|_, tx| tx.scroll_into_view("epic-story/EPIC-2"));
    step(rt);
    tap(rt, "epic-story/EPIC-2")?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.status == Status::Done),
        "Click didn't select completed story"
    );
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        rt.find("epic-story/EPIC-2").is_none(),
        "Completed story still shows"
    );
    ensure!(
        rt.state
            .epic
            .model()
            .is_some_and(|model| model.counts.get(&Status::Done) == Some(&1)),
        "Hide Done changed the full progress counts"
    );
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.status != Status::Done),
        "Hidden story remained selected"
    );
    ensure!(
        (completion(rt)? - ratio).abs() < 0.01 && crate::proof::focused(rt, super::FOCUS),
        "Hiding completed cards should preserve the progress scale and graph keyboard focus"
    );
    let selected = rt.state.epic.selected.clone();
    let completed: rune::KeyEvent = Key::Text("d".into()).into();
    for _ in 0..3 {
        rt.repeat_key(completed.clone());
        step(rt);
    }
    ensure!(
        rt.state.command.epic_hide_done()
            && rt.state.epic.selected == selected
            && rt.find("epic-story/EPIC-2").is_none(),
        "Holding D should keep the same filter and selected story"
    );
    rt.key(completed.clone());
    step(rt);
    ensure!(!rt.state.command.epic_hide_done() && rt.find("epic-story/EPIC-2").is_some());
    rt.key(completed);
    step(rt);
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport(before_completed_filter, 1.0);
    step(rt);
    tap(rt, "epic-story/EPIC-7")?;
    rt.key(Key::Text("/".into()).into());
    step(rt);
    let highlighted = |rt: &Runtime<State>| {
        crate::proof::search_highlight(rt, "epic-index-search", "epic-index-list")
    };
    rt.paste("e");
    step(rt);
    let first = highlighted(rt)?;
    rt.key(Key::Down.into());
    step(rt);
    let next = highlighted(rt)?;
    ensure!(
        first.is_some()
            && next.is_some()
            && first != next
            && rt.state.epic.chosen.as_deref() == Some("EPIC-1"),
        "Epic search should browse past the first match without opening a different graph"
    );
    rt.key(Key::Command('a').into());
    rt.paste("no matching runs");
    step(rt);
    ensure!(highlighted(rt)?.is_none());
    rt.key(Key::Command('a').into());
    rt.paste("background idx");
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        rt.find("epic-entry/BETA-1").is_some()
            && rt.find("epic-entry/EPIC-1").is_none()
            && rt.state.epic.chosen.as_deref() == Some("EPIC-1")
            && rt.state.snapshot.selected == previous,
        "Filtering the run list switched the graph or failed to find the title"
    );
    let beta_progress = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("epic-run-progress/BETA-1"))
            .map(|node| (node.rect, node.label))
            .context("An unread epic should reserve its progress bar")
    };
    let (unread_bar, pending_label) = beta_progress(rt)?;
    ensure!(
        pending_label.as_deref() == Some("Progress pending for 1 story"),
        "An unread run should keep its discovered total without showing zero done"
    );
    screenshot(rt, &dir.join("epic-find-run.png"))?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.focused && node.key.as_deref() == Some("epic-entry/BETA-1") }),
        "Tab from Epic search should focus the matching run"
    );
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        selected_story(s).is_some_and(|story| story.key == "BETA-2")
            && s.snapshot.selected == previous
    })
    .context(
        "Return on the focused Epic search result should open its story and keep the terminal",
    )?;
    let (loaded_bar, loaded_label) = beta_progress(rt)?;
    ensure!(
        loaded_bar == unread_bar && loaded_label.as_deref() == Some("0 of 1 stories done"),
        "Loading a run should fill the same progress bar without moving the index row"
    );
    rt.key(Key::Text("/".into()).into());
    step(rt);
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.epic.open && rt.find("epic-entry/EPIC-1").is_some(),
        "Escape in epic search did not return to the graph and restore the list"
    );
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        s.epic
            .model()
            .is_some_and(|model| model.entry.key == "EPIC-1")
    })?;
    ensure!(
        selected_story(&rt.state).is_some_and(|story| story.key == "EPIC-7"),
        "Returning to an epic should restore its last visible story",
    );
    rt.set_viewport((1040.0, 640.0), 1.0);
    screenshot(rt, &dir.join("03-epic-narrow.png"))?;
    let previous_story = rt.state.epic.selected.clone();
    let narrow_width = rt.state.epic.graph_width;
    tap_panel_action(rt, "epic-toggle-story")?;
    wait(rt, |s| s.epic.graph_width > narrow_width + 200.0)?;
    let tree = rt.elements();
    let positioned = |key| {
        tree.iter()
            .find(|node| node.key.as_deref() == Some(key))
            .map(|node| node.rect)
    };
    let [x, _, width, _] = positioned("epic-graph").expect("Story graph");
    let [card_x, _, card_width, _] = positioned("epic-story/EPIC-4").expect("Third wave");
    ensure!(
        positioned("epic-story-detail").is_none()
            && rt.state.epic.selected == previous_story
            && width > 800.0
            && card_x + card_width <= x + width
            && positioned("epic-wave/3").is_some(),
        "Hiding details should keep the selection and fit the third wave within the wider graph",
    );
    screenshot(rt, &dir.join("05-epic-narrow-graph.png"))?;
    rt.key(Key::Text("i".into()).into());
    wait(rt, |s| s.epic.graph_width == narrow_width)?;
    ensure!(
        rt.find("epic-story-detail").is_some() && rt.state.epic.selected == previous_story,
        "The keyboard should restore details for the same story",
    );
    crate::proof::return_on(rt, "epic-open-agent")?;
    wait(rt, |s| {
        !s.epic.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("EPIC_HOLDER_READY"))
    })?;
    rt.paste("EPIC_FOCUS_RESTORED");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|frame| frame.contents().contains("EPIC_FOCUS_RESTORED"))
    })?;
    rt.key(crate::proof::app_chord('e'));
    wait(rt, |s| s.epic.open && selected_story(s).is_some())?;
    tap(rt, "epic-story/EPIC-5")?;
    let question = "be".repeat(16);
    let older = "ad".repeat(16);
    let middle = "ac".repeat(16);
    let request = format!("epic-open-request/{question}");
    let card = format!("question-card/{question}");
    let provider = std::env::var("COLLIE_EPIC_HOLDER_PROVIDER").unwrap_or_else(|_| "claude".into());
    let provider_label = if provider == "codex" {
        "Codex"
    } else {
        "Claude"
    };
    let label = format!("Open {provider_label} agent Runtime rollout");
    let nodes = rt.elements();
    ensure!(
        [
            "epic-index-driver-status/EPIC-1",
            "epic-story-driver-status"
        ]
        .into_iter()
        .all(|key| nodes.iter().any(|node| {
            node.key.as_deref() == Some(key)
                && node.text.as_deref() == Some("◆")
                && node.label.as_deref() == Some("Needs you")
        })) && nodes.iter().any(|node| {
            node.key.as_deref() == Some("epic-story-driver-number")
                && node.text.as_deref() == Some("1")
        }) && nodes.iter().any(|node| {
            node.key.as_deref() == Some("epic-story-driver-provider")
                && node.text.as_deref() == Some(provider_label)
        }) && nodes.iter().any(|node| {
            node.key.as_deref() == Some("epic-open-agent") && node.label.as_deref() == Some(&label)
        }),
        "Epic should show the same action state and shortcut as the exact {provider} sidebar agent"
    );
    ensure!(
        rt.find(&request).is_some() && rt.find(&format!("epic-open-request/{older}")).is_none(),
        "Epic should offer to open the exact newest request shown in the story"
    );
    crate::proof::laptop_scale(rt, true);
    let older_request = "epic-open-older-request";
    crate::proof::visible_controls(rt, &[&request, older_request])?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(older_request)
                && node.label.as_deref() == Some("Open the oldest of 3 driver requests in Command")
        }) && rt.elements().iter().any(|node| {
            node.text.as_deref() == Some("Oldest of 3") && node.visible[3] >= node.rect[3] - 1.0
        }),
        "The compact shortcut should identify the oldest request and show the total"
    );
    screenshot(rt, &dir.join("epic-laptop-request-125.png"))?;
    tap(rt, &request)?;
    wait(rt, |s| {
        !s.epic.open && s.snapshot.selected.as_ref() == Some(&holder)
    })?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&card))
            && rt.find(&format!("question-resolve/{question}")).is_some()
            && rt.find(&format!("question-resolve/{older}")).is_none()
            && rt.find(&format!("question-resolve/{middle}")).is_none(),
        "The story request should open the linked terminal and focus only that request in Activity"
    );
    screenshot(rt, &dir.join("epic-request-in-command-125.png"))?;
    tap(rt, "show-epic")?;
    wait(rt, |s| selected_story(s).is_some())?;
    rt.update(|_, tx| tx.focus_when_shown(&request, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&request)),
        "The Epic request heading should accept keyboard focus"
    );
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        !rt.state.epic.open
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(&card)),
        "Return on the Epic request must open that exact request in Command"
    );
    tap(rt, "show-epic")?;
    wait(rt, |s| selected_story(s).is_some())?;
    rt.update(|_, tx| tx.focus_when_shown(older_request, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    let older_card = format!("question-card/{older}");
    ensure!(
        !rt.state.epic.open
            && rt.state.snapshot.selected.as_ref() == Some(&holder)
            && rt
                .elements()
                .iter()
                .any(|node| { node.focused && node.key.as_deref() == Some(&older_card) })
            && rt.find(&format!("question-resolve/{older}")).is_some()
            && rt.find(&format!("question-resolve/{middle}")).is_none(),
        "Oldest of 3 should open the oldest exact request in Command"
    );
    crate::proof::laptop_scale(rt, false);
    println!(
        "PASS Epic opens its latest request and offers the exact oldest request at laptop scale"
    );
    if rt.state.profile.is_some() {
        tap(rt, "show-epic")?;
        wait(rt, |s| selected_story(s).is_some())?;
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
        tap(rt, "epic-story/EPIC-3")?;
        let divider = "resize-epic-index";
        let width = index_width(rt)?;
        ensure!(
            width == 212.0,
            "The new profile lost the automatic Epic list width"
        );
        ensure!(
            rt.elements().iter().any(|node| {
                node.key.as_deref() == Some("epic-list-key/EPIC-1") && node.visible[2] >= 37.0
            }),
            "The Epic list should show the issue key beside the title at its default width"
        );
        let (x, y) = rt.find(divider).context("Epic list divider")?;
        crate::proof::drag_terminal(rt, (x, y), (x + 64.0, y));
        ensure!(
            index_width(rt)? == 276.0
                && rt.state.command.epic_index_width() == Some(276)
                && rt.state.epic.selected.as_deref() == Some("EPIC-3"),
            "Dragging the Epic list divider did not save its width or keep the story"
        );
        rt.update(|_, tx| tx.focus(divider, true));
        step(rt);
        rt.key(Key::Left.into());
        step(rt);
        ensure!(
            index_width(rt)? == 264.0,
            "The Epic divider did not accept Left"
        );
        rt.key(Key::Home.into());
        step(rt);
        ensure!(index_width(rt)? == width && rt.state.command.epic_index_width().is_none());
        let (x, y) = rt.find(divider).context("Reset Epic list divider")?;
        crate::proof::drag_terminal(rt, (x, y), (x + 64.0, y));
        crate::proof::laptop_scale(rt, true);
        screenshot(rt, &dir.join("epic-resized-laptop-125.png"))?;
        let elements = rt.elements();
        for summary in ["1/7 done", "1 needs you", "1 stuck"] {
            ensure!(
                elements.iter().any(|node| {
                    node.text.as_deref() == Some(summary)
                        && node.visible[2] >= node.rect[2] - 0.5
                        && node.visible[3] >= node.rect[3] - 0.5
                }),
                "The Epic graph status should keep {summary} in view at laptop scale"
            );
        }
        ensure!(
            elements.iter().any(|node| {
                node.key.as_deref() == Some("epic-progress-summary")
                    && node.help.as_deref()
                        == Some(
                            "1 pr open · 1 built · 1 building · 1 stuck · 1 needs you · 1 blocked",
                        )
            }),
            "The compact summary should still provide all remaining status counts"
        );
        let rail = index_width(rt)?;
        let graph = rt.state.epic.graph_width;
        let saved = rt.state.command.epic_index_width();
        ensure!(
            rail < 276.0 && graph >= 357.0 && saved == Some(276),
            "The larger saved rail should leave room for the graph on a laptop. Rail {rail}, graph {graph}, saved {saved:?}"
        );
        crate::proof::laptop_scale(rt, false);
        rt.set_viewport((1360.0, 840.0), 1.0);
        step(rt);
        ensure!(index_width(rt)? == 276.0);
        tap_panel_action(rt, "epic-toggle-story")?;
        rt.key(Key::Text("e".into()).into());
        step(rt);
        ensure!(
            rt.find("epic-index").is_none(),
            "E should collapse the Epic list"
        );
        rt.state.command.close_settings();
        println!(
            "PASS Epic list resize, keyboard reset, and laptop clamp preserve the selected story"
        );
    }
    println!(
        "PASS Epic fits waves around the story pane, preserves selection, filters Done, and returns to the live terminal"
    );
    Ok(())
}

fn prove_index_scale(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    tap(rt, "show-epic")?;
    wait(rt, |s| s.epic.entries().len() == 322)?;
    tap(rt, "epic-index-search")?;
    rt.paste("workspace");
    step(rt);
    let shown = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("epic-entry/INDEX-"))
        })
        .count();
    let mut samples: Vec<_> = (0..20)
        .map(|_| {
            let start = Instant::now();
            rt.update(|_, tx| tx.instant());
            rt.frame(0.0);
            start.elapsed().as_micros()
        })
        .collect();
    samples.sort_unstable();
    println!(
        "Epic picker with 320 runs: {shown} mounted, median {} us, p95 {} us",
        samples[10], samples[18]
    );
    ensure!(shown <= 40, "Mounted too many offscreen Epic runs");
    rt.key(Key::Up.into());
    for _ in 0..8 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["epic-entry/INDEX-320"])?;
    rt.paste(" browser");
    for _ in 0..8 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["epic-entry/INDEX-1"])
        .context("Refining the Epic filter should reveal its first result")?;
    screenshot(rt, &dir.join("epic-index-scale.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.epic.chosen.as_deref() == Some("INDEX-1")
            && selected_story(s).is_some_and(|story| story.title == "Review workspace 1")
    })?;
    Ok(())
}

fn prove_graph_scale(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_viewport((1360.0, 840.0), 1.0);
    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "SCALE-1")
    })?;
    tap(rt, "epic-entry/SCALE-1")?;
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| {
            model.entry.key == "SCALE-1" && model.waves.len() == 10 && model.stories.len() == 500
        }) && s.epic.selected.as_deref() == Some("SCALE-2")
    })?;
    let mounted = rt
        .elements()
        .iter()
        .filter(|node| {
            node.key
                .as_deref()
                .is_some_and(|key| key.starts_with("epic-story/"))
        })
        .count();
    let mut samples: Vec<_> = (0..20)
        .map(|_| {
            let start = Instant::now();
            rt.update(|_, tx| tx.instant());
            rt.frame(0.0);
            start.elapsed().as_micros()
        })
        .collect();
    samples.sort_unstable();
    println!(
        "Epic with 500 stories: {mounted} mounted, median {} us, p95 {} us",
        samples[10], samples[18]
    );
    ensure!(mounted <= 160, "Mounted too many offscreen stories");
    rt.update(|_, tx| tx.scroll_to_instant(super::FOCUS, 530.0, 1150.0));
    for _ in 0..4 {
        step(rt);
    }
    crate::proof::visible_controls(rt, &["epic-story/SCALE-217"])?;
    ensure!(
        rt.state.epic.selected.as_deref() == Some("SCALE-2")
            && crate::proof::fractional_wheel_commits(rt, super::FOCUS)? == 0,
        "Panning should reveal nearby cards without selecting a story or redrawing within a tile"
    );
    screenshot(rt, &dir.join("epic-scale-panned.png"))?;
    for key in std::iter::repeat_n(Key::Down, 49).chain(std::iter::repeat_n(Key::Right, 9)) {
        rt.key(key.into());
        rt.frame(0.0);
    }
    ensure!(rt.state.epic.selected.as_deref() == Some("SCALE-501"));
    crate::proof::visible_controls(rt, &["epic-story/SCALE-501"])?;
    screenshot(rt, &dir.join("epic-scale-last-story.png"))?;
    Ok(())
}

fn prove_independent_reads(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use std::time::{Duration, Instant};

    let root = std::path::PathBuf::from(std::env::var("EPIC_TRANSPORT_FIXTURE")?);
    let index = root.join("epic-index-response");
    let detail = root.join("epic-detail-response");
    let refresh_index = |rt: &mut Runtime<State>| {
        rt.update(|s, _| s.epic.next_refresh = None);
        step(rt);
    };
    let shows = |rt: &Runtime<State>, key: &str, caption: &str| {
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(key) && node.text.as_deref() == Some(caption))
    };
    let observe = |rt: &mut Runtime<State>, key: &str, caption: &str, present| -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            step(rt);
            if shows(rt, key, caption) == present {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        anyhow::bail!("Unexpected Epic status visibility for {caption}")
    };

    tap(rt, "show-epic")?;
    wait(rt, |s| {
        s.epic.entries().iter().any(|entry| entry.key == "EPIC-1")
    })?;
    tap(rt, "epic-entry/EPIC-1")?;
    wait(rt, |s| {
        s.epic.model().is_some_and(|model| !model.sources_pending)
    })?;
    let selected = rt.state.epic.selected.clone();
    std::fs::write(&detail, "fail")?;
    rt.key(Key::Text("g".into()).into());
    step(rt);
    observe(rt, "epic-graph-status", "Refresh failed", true)?;
    ensure!(rt.state.epic.selected == selected && rt.state.epic.model().is_some());

    std::fs::write(&detail, "hold")?;
    refresh_index(rt);
    wait(rt, |_| root.join("epic-detail-held").is_file())?;
    ensure!(
        shows(rt, "epic-graph-status", "Refresh failed"),
        "A successful list refresh erased the graph's detail failure before its own retry"
    );
    std::fs::write(&index, "fail")?;
    refresh_index(rt);
    observe(rt, "epic-index-status", "Run list delayed", true)?;
    screenshot(rt, &dir.join("epic-independent-read-failures.png"))?;

    std::fs::remove_file(&detail)?;
    observe(rt, "epic-graph-status", "Refresh failed", false)?;
    ensure!(
        shows(rt, "epic-index-status", "Run list delayed") && rt.state.epic.selected == selected,
        "Refreshing the story should retain the list failure and the selected story"
    );
    std::fs::remove_file(&index)?;
    refresh_index(rt);
    observe(rt, "epic-index-status", "Run list delayed", false)?;
    println!(
        "PASS Epic keeps its story and reports independent list and detail failures until each recovers"
    );
    Ok(())
}
