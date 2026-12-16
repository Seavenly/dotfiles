use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use collie::backend::Target;
use rune::{Key, KeyEvent, Mods, Runtime};
use serde::Deserialize;

use crate::{
    State,
    proof::{screenshot, step, tap, visible_controls, wait},
};

const CLAUDE: &str = "sample/alpha#1";
const CODEX: &str = "sample/alpha#2";
const SHARED: &str = "sample/alpha#4";

#[derive(Deserialize)]
struct Fixture {
    claude: Target,
    codex: Target,
    unlinked: Target,
}

fn row(key: &str) -> String {
    format!("inspector-pr/{key}")
}

fn has_text(rt: &Runtime<State>, value: &str) -> bool {
    rt.elements().iter().any(|node| {
        node.text
            .as_deref()
            .is_some_and(|text| text.contains(value))
    })
}

fn details(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    wait(rt, |s| {
        s.command
            .inspector
            .pulls
            .saved(key)
            .is_some_and(|details| details.data.is_some())
    })
    .with_context(|| format!("GitHub details for {key}"))
}

fn prove_sidebar_age_alignment(
    rt: &mut Runtime<State>,
    dir: &Path,
    claude: &Target,
    codex: &Target,
) -> Result<()> {
    let mut snapshots = Vec::new();
    rt.update(|s, _| {
        for agent in &mut s.attention.agents {
            if &agent.target == claude || &agent.target == codex {
                snapshots.push(agent.clone());
                agent.phase = collie::hq::AgentPhase::Working;
                agent.phase_changed_at = Some(crate::ui::unix_time().saturating_sub(120));
                agent.review_pr = (&agent.target == claude).then(|| CLAUDE.to_owned());
            }
        }
    });
    rt.frame(1.0 / 60.0);
    let elements = rt.elements();
    ensure!(
        rt.find(&format!("task-review/{}", claude.block)).is_some()
            && rt.find(&format!("task-review/{}", codex.block)).is_none()
            && !elements.iter().any(|el| el
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("task-age/"))),
        "Agent rows should mark the review and leave out how long they have been working"
    );
    screenshot(rt, &dir.join("command-sidebar-age-alignment.png"))?;
    rt.update(|s, _| {
        for snapshot in snapshots {
            if let Some(agent) = s
                .attention
                .agents
                .iter_mut()
                .find(|agent| agent.id == snapshot.id)
            {
                *agent = snapshot;
            }
        }
    });
    step(rt);
    println!("PASS sidebar task ages stay aligned when only one agent has a Review marker");
    Ok(())
}

fn prove_forced_refresh(rt: &mut Runtime<State>) -> Result<()> {
    let fixture =
        PathBuf::from(std::env::var_os("REVIEW_FIXTURE").context("GitHub fixture folder")?);
    let fixed = fixture.join("overview-refresh-fixed");
    let failed = fixture.join("overview-refresh-fails");
    let checks = |s: &State| {
        s.command.inspector.pulls.saved(CLAUDE).and_then(|entry| {
            entry
                .data
                .as_ref()
                .map(|data| (data.checks.failed, entry.error.is_some()))
        })
    };
    std::fs::write(&fixed, "")?;
    rt.key(Key::Text("g".into()).into());
    wait(rt, |s| checks(s) == Some((0, false)))
        .context("The PR rail Refresh key should bypass HQ’s details cache")?;

    std::fs::write(&failed, "")?;
    rt.key(Key::Text("g".into()).into());
    wait(rt, |s| checks(s) == Some((0, true)))
        .context("A failed refresh must keep the last known checks")?;
    ensure!(
        has_text(rt, "Last read failed"),
        "A failed refresh needs an inline message"
    );
    std::fs::remove_file(failed)?;
    std::fs::remove_file(fixed)?;
    rt.key(Key::Text("g".into()).into());
    wait(rt, |s| checks(s) == Some((1, false)))?;
    rt.update(|s, tx| {
        super::poll(s, tx);
    });
    rt.window_focus(false);
    rt.frame(super::DETAIL_AGE.as_secs_f64() + 1.0);
    let mut requested = false;
    rt.update(|s, tx| {
        requested = super::poll(s, tx);
    });
    ensure!(
        !requested,
        "A background window should leave PR details cached past the refresh deadline"
    );
    rt.window_focus(true);
    rt.frame(0.0);
    rt.update(|s, tx| {
        requested = super::poll(s, tx);
    });
    ensure!(
        requested,
        "Refocusing an overdue PR inspector should refresh its details"
    );
    wait(rt, |s| s.command.inspector.pulls.requested.is_none())?;
    println!(
        "PASS Command pauses automatic PR reads in the background, refreshes on return or by key, and retains details through errors"
    );
    Ok(())
}

fn prove_wait_by_branch(rt: &mut Runtime<State>, dir: &Path, target: &Target) -> Result<()> {
    let original_wait = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .map(|wait| wait.id.clone());
    rt.update(|_, tx| tx.focus(format!("block/{}", target.block), true));
    step(rt);
    rt.key(Key::Text("w".into()).into());
    step(rt);
    tap(rt, "wait-mode-pr")?;
    rt.key(Key::Command('a').into());
    rt.paste("sample/alpha#99");
    step(rt);
    tap(rt, "wait-find-branch")?;
    let key = "wait-branch-pr/sample/alpha#7";
    let end = std::time::Instant::now() + std::time::Duration::from_secs(7);
    while rt.find(key).is_none() && std::time::Instant::now() < end {
        step(rt);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    ensure!(
        rt.find(key).is_some()
            && rt.find("wait-branch-pr/example/fork#9").is_some()
            && rt.find("wait-branch-pr/sample/alpha#18").is_none()
            && rt.state.wait_pr.text == "sample/alpha#99",
        "Parking should show exact branch matches and preserve manually entered references"
    );
    tap(rt, key)?;
    ensure!(
        rt.state.wait_pr.text == "sample/alpha#7"
            && rt.state.wait_condition == crate::hq::PrCondition::Change,
        "A branch suggestion should select the exact PR and an any-change wait"
    );
    screenshot(rt, &dir.join("park-by-branch.png"))?;
    tap(rt, "wait-cancel")?;
    let current_wait = rt
        .state
        .attention
        .waits
        .iter()
        .find(|wait| &wait.target == target)
        .map(|wait| wait.id.clone());
    ensure!(current_wait == original_wait && rt.state.snapshot.selected.as_ref() == Some(target));
    println!(
        "PASS the park dialog suggests exact open PRs for its branch and leaves saving to the user"
    );
    Ok(())
}

fn prove_branch_link(rt: &mut Runtime<State>, dir: &Path, codex: &Target) -> Result<()> {
    prove_wait_by_branch(rt, dir, codex)?;
    let linked = |s: &State| {
        s.attention.review_links.iter().any(|link| {
            link.key == "sample/alpha#7"
                && s.attention
                    .agents
                    .iter()
                    .any(|agent| agent.id == link.agent && &agent.target == codex)
        })
    };
    let typed = |s: &State| {
        s.link_draft
            .as_ref()
            .is_some_and(|draft| draft.value.text == "invalid pull request")
    };
    tap(rt, "terminal-link-pr")?;
    rt.paste("invalid pull request");
    rt.key(Key::Enter.into());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rt.find("terminal-pr-error").is_none() && std::time::Instant::now() < deadline {
        step(rt);
    }
    ensure!(
        rt.find("terminal-pr-error").is_some(),
        "A rejected link should keep the editor and explain the error"
    );
    ensure!(typed(&rt.state), "A rejected link cleared the entered text");
    tap(rt, "toggle-inspector")?;
    wait(rt, |s| s.snapshot.frame.is_some())?;
    rt.key(crate::proof::app_chord('f'));
    step(rt);
    ensure!(
        rt.find("terminal-search-input").is_some(),
        "A hidden PR link editor blocked terminal Find"
    );
    rt.key(Key::Escape.into());
    step(rt);
    tap(rt, "toggle-inspector")?;
    ensure!(
        typed(&rt.state) && rt.find("terminal-pr-url").is_some(),
        "Hiding the inspector should preserve the exact PR draft"
    );
    tap(rt, "terminal-pr-branch")?;
    let candidate = "terminal-pr-candidate/sample/alpha#7";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while rt.find(candidate).is_none() && std::time::Instant::now() < deadline {
        step(rt);
    }
    ensure!(
        has_text(rt, "Open PRs for collie/branch-lookup") && typed(&rt.state),
        "Lookup should display exact branch results and preserve manual text"
    );
    ensure!(
        rt.find("terminal-pr-candidate/example/fork#9").is_some()
            && rt.find("terminal-pr-candidate/sample/alpha#18").is_none(),
        "The exact checkout should show both base repositories and exclude other forks"
    );
    screenshot(rt, &dir.join("command-prs-branch-lookup.png"))?;
    rt.update(|_, tx| tx.focus(candidate, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        !linked(&rt.state)
            && rt
                .state
                .link_draft
                .as_ref()
                .is_some_and(|draft| draft.value.text == "sample/alpha#7")
            && crate::proof::focused(rt, "terminal-pr-url"),
        "Choosing a suggestion by keyboard must fill the exact PR and wait for explicit Link"
    );
    tap(rt, "terminal-pr-save")?;
    wait(rt, linked)?;
    ensure!(
        rt.state.link_draft.is_none() && rt.state.snapshot.selected.as_ref() == Some(codex),
        "Linking a PR should close the editor and preserve the active agent"
    );
    tap(rt, "terminal-link-pr")?;
    rt.paste("https://GitHub.com/Sample/Alpha/pull/13/files#diff-example");
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.attention.review_links.iter().any(|link| {
            link.key == "sample/alpha#13"
                && s.attention
                    .agents
                    .iter()
                    .any(|agent| agent.id == link.agent && &agent.target == codex)
        })
    })?;
    ensure!(
        rt.state.link_draft.is_none(),
        "A GitHub files URL should save as its canonical PR"
    );
    println!(
        "PASS hiding a link editor preserves its draft and terminal Find, and a GitHub files URL links the exact PR"
    );
    println!(
        "PASS Command can find open PRs by the exact agent branch and link a suggestion explicitly"
    );
    Ok(())
}

pub(crate) fn run(rt: &mut Runtime<State>, dir: &Path, raw: &str) -> Result<()> {
    let Fixture {
        claude,
        codex,
        unlinked,
    } = serde_json::from_str(raw)?;
    wait(rt, |s| {
        s.attention
            .review_links
            .iter()
            .filter(|link| {
                s.attention
                    .agents
                    .iter()
                    .any(|agent| agent.id == link.agent && agent.target.session == claude.session)
            })
            .count()
            == 4
    })?;
    rt.update(|s, tx| s.show_task(&claude, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&claude))?;
    let task = format!("block/{}", claude.block);
    wait(rt, |s| {
        s.review.feed().pulls.iter().any(|pull| pull.key == CLAUDE)
            && s.review.feed().pulls.iter().any(|pull| pull.key == SHARED)
    })?;
    let mut signals = rt
        .state
        .review
        .feed()
        .pulls
        .iter()
        .find(|pull| pull.key == CLAUDE)
        .context("Conflict fixture PR")?
        .clone();
    signals.signals.conflicts = false;
    signals.signals.checks = Some(collie::review::PullChecks::Failing);
    signals.unanswered = Some(3);
    let cue = |pull: &_| crate::review_ui::PullStatus::new(pull).command_attention();
    ensure!(cue(&signals) == Some(("Checks failing", 2)));
    signals.signals.checks = None;
    ensure!(cue(&signals) == Some(("New PR feedback", 1)));
    signals.unanswered = Some(0);
    ensure!(cue(&signals).is_none());
    let inline = format!("sidebar-pr/{}/{CLAUDE}", claude.block);
    for width in [880.0, 1280.0] {
        rt.set_viewport((width, 640.0), 1.0);
        step(rt);
        ensure!(
            rt.elements()
                .iter()
                .any(|node| node.key.as_deref() == Some(&inline)
                    && node
                        .help
                        .as_deref()
                        .is_some_and(|help| help.contains("Merge conflict"))
                    && node.visible[2] > 0.0),
            "The idle task's visible PR row should describe its merge conflict at {width}px",
        );
        visible_controls(rt, &[&format!("sidebar-pr-mark/{CLAUDE}/news")])?;
    }
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    prove_sidebar_age_alignment(rt, dir, &claude, &codex)?;
    let shared = format!("sidebar-pr/{}/{SHARED}", claude.block);
    visible_controls(rt, &[&inline, &shared])
        .context("The shown task should list its verified open PRs")?;
    ensure!(
        rt.find(&format!("sidebar-pr/{}/{CODEX}", codex.block))
            .is_none()
            && rt.find(&format!("task-pulls/{}", codex.block)).is_some(),
        "The other agent should show its compact PR cue"
    );
    for key in [CODEX, SHARED] {
        let mark = format!("task-pull-mark/{}/{key}", codex.block);
        visible_controls(rt, &[&format!("{mark}/news"), &format!("{mark}/verdict")])
            .context("Each background PR needs separate news and review marks")?;
    }
    screenshot(rt, &dir.join("command-background-pr-marks.png"))?;
    let next = format!("block/{}", codex.block);
    let (_, y) = rt.find(&task).context("Active task row")?;
    let (_, within) = rt.find(&inline).context("First sidebar PR")?;
    let (_, next_y) = rt.find(&next).context("Next task row")?;
    ensure!(
        next_y > within && within > y,
        "The fixture must put the selected task's PRs between the task rows"
    );
    let before = rt.state.command.preferences.task_order.clone();
    rt.update(|_, tx| tx.focus(&task, true));
    step(rt);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods {
            alt: true,
            ..Default::default()
        },
    });
    step(rt);
    ensure!(
        rt.state.command.preferences.task_order != before
            && rt
                .find(&task)
                .zip(rt.find(&next))
                .zip(rt.find(&inline))
                .is_some_and(|(((_, task), (_, next)), (_, pr))| pr > task && task > next)
            && crate::proof::focused(rt, &task)
            && rt.state.snapshot.selected.as_ref() == Some(&claude),
        "Alt-Down should move the selected task with its PRs, keyboard focus, and terminal"
    );
    println!("PASS inline PRs stay attached to the exact task during keyboard reordering");
    println!("PASS Command shows and describes conflict marks for idle tasks with open PRs");
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(task.as_str())
                && node
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("Waiting on"))
        }),
        "An idle task with a confirmed open PR should stay visible in Waiting on"
    );
    rt.update(|_, tx| tx.focus(&task, true));
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    let focused = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(key))
    };
    let showing = |rt: &Runtime<State>, key: &str| {
        rt.state.inspecting_pulls()
            && rt.state.command.inspector.pulls.selected
                == Some((super::Scope::Task(claude.clone()), key.to_owned()))
            && rt.find(&row(key)).is_some()
            && !focused(rt, &row(key))
    };
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&claude)
            && !rt.state.review.open
            && focused(rt, &inline)
            && showing(rt, CLAUDE),
        "Right from a Command task should preview the first PR while keeping focus in the sidebar",
    );
    rt.key(Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, &shared) && showing(rt, SHARED),
        "Down should preview the exact second PR without giving focus to the rail",
    );
    rt.key(Key::Text("x".into()).into());
    step(rt);
    ensure!(
        rt.state.confirm_close.is_none() && rt.state.task_cleanup.is_none() && focused(rt, &shared),
        "The task close key should have no effect on a sidebar PR"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt, &inline) && showing(rt, CLAUDE),
        "Up should restore the exact first PR preview"
    );
    rt.key(Key::Up.into());
    step(rt);
    ensure!(
        focused(rt, &task) && rt.find("attention-heading").is_some(),
        "Up from the first PR should restore the prior inspector and parent task"
    );
    for back in [Key::Left, Key::Escape, Key::Text("h".into())] {
        rt.key(Key::Right.into());
        step(rt);
        ensure!(focused(rt, &inline) && showing(rt, CLAUDE));
        rt.key(back.into());
        step(rt);
        ensure!(
            focused(rt, &task) && rt.find("attention-heading").is_some(),
            "Leaving an inline PR should restore the prior inspector and parent task"
        );
    }
    rt.key(Key::Right.into());
    step(rt);
    ensure!(focused(rt, &inline) && showing(rt, CLAUDE));
    let nodes = rt.elements();
    let top = |key: &str| {
        nodes
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .map(|node| node.rect[1])
    };
    ensure!(
        top(&row(CLAUDE))
            .zip(top("inspector-pr-open"))
            .zip(top(&row(SHARED)))
            .is_some_and(|((open, action), next)| open < action && action < next),
        "The selected PR should contain its actions before the next PR begins"
    );
    screenshot(rt, &dir.join("command-sidebar-pr-preview.png"))?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        rt.elements().iter().any(|node| {
            node.focused
                && node
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("space/"))
        }) && rt.find("attention-heading").is_some(),
        "Tab should return the inspector and move from an inline PR to Spaces"
    );
    rt.update(|_, tx| tx.focus(&task, true));
    step(rt);
    rt.key(Key::Right.into());
    step(rt);
    ensure!(focused(rt, &inline) && showing(rt, CLAUDE));
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt, &row(CLAUDE)),
        "Return should focus the exact PR in the inspector"
    );
    rt.update(|_, tx| tx.focus("terminal-link-pr", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        focused(rt, "terminal-pr-url"),
        "Link editor should take focus inside the rail"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.link_draft.is_none()
            && focused(rt, "terminal-link-pr")
            && rt.state.inspecting_pulls(),
        "Escape should cancel the link field and keep the PR rail open"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        focused(rt, &task)
            && rt.find("attention-heading").is_some()
            && rt.state.snapshot.selected.as_ref() == Some(&claude),
        "Escape from a PR rail action should restore the exact task and prior inspector tab"
    );
    rt.key(Key::Right.into());
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(focused(rt, &row(CLAUDE)));
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(task.as_str()) && node.focused)
            && rt.find("attention-heading").is_some(),
        "Left from the temporary PR rail should return to the originating task and restore Activity",
    );
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&row(CLAUDE)) && node.focused),
        "P on a task with several links should focus its PR rail",
    );
    tap(rt, &shared)?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&claude)
            && !rt.state.review.open
            && rt
                .elements()
                .iter()
                .any(|node| node.focused && node.key.as_deref() == Some(&row(SHARED))),
        "Clicking a sidebar PR should show that exact PR beside the same terminal"
    );
    screenshot(rt, &dir.join("command-sidebar-linked-pulls.png"))?;
    rt.update(|_, tx| tx.focus(&inline, true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.focused && node.key.as_deref() == Some(&row(CLAUDE))),
        "Return on the sidebar PR should show its exact inspector row"
    );
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    rt.update(|_, tx| tx.focus(row(CLAUDE), true));
    step(rt);
    rt.key(Key::Left.into());
    step(rt);
    ensure!(
        focused(rt, &task) && rt.state.inspecting_pulls(),
        "Leaving the explicitly selected PRs tab should keep it open"
    );
    rt.key(Key::Text("p".into()).into());
    step(rt);
    println!(
        "PASS the shown agent lists both verified open PRs; mouse and keyboard open their exact rail"
    );
    details(rt, CLAUDE)?;
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    ensure!(rt.state.review_feed_interval().is_none(), "Hidden phone drawers still watch PRs");
    ensure!(rt.state.epic_feed_interval().is_none(), "Hidden phone drawers still query Epic");
    tap(rt, "mobile-sessions")?;
    ensure!(rt.state.epic_feed_interval() == Some(std::time::Duration::from_secs(60)),
        "Visible Sessions must refresh Epic badges");
    ensure!(rt.state.review_feed_interval() == Some(std::time::Duration::from_secs(12)),
        "Visible Sessions must refresh linked PR badges");
    tap(rt, "close-compact-drawer")?;
    tap(rt, "mobile-details")?;
    ensure!(rt.state.review_feed_interval() == Some(std::time::Duration::from_secs(2)),
        "Visible phone PR inspector must watch the active feed");
    ensure!(rt.find(&row(CLAUDE)).is_some());
    screenshot(rt, &dir.join("command-prs-phone.png"))?;
    let touch_targets = |rt: &Runtime<State>, keys: &[&str]| -> Result<()> {
        for key in keys {
            let ([_, _, width, height], _) = rt.presented(key).with_context(|| key.to_string())?;
            ensure!(width >= 43.5 && height >= 43.5, "{key} touch target is {width} × {height}");
        }
        Ok(())
    };
    touch_targets(rt, &[
        "inspector-pr-scope-task", "inspector-pr-scope-space", "terminal-link-pr",
        "inspector-pr-open", "inspector-pr-github", &format!("inspector-pr-unlink/{CLAUDE}"),
        "inspector-pr-thread-toggle/new-thread",
    ])?;
    tap(rt, "inspector-pr-thread-toggle/new-thread")?;
    touch_targets(rt, &[
        "inspector-pr-thread-toggle/new-thread", "inspector-pr-thread/new-thread",
        "review-thread-browser/new-thread",
    ])?;
    screenshot(rt, &dir.join("command-prs-phone-thread.png"))?;
    tap(rt, "inspector-pr-thread-toggle/new-thread")?;
    tap(rt, "terminal-link-pr")?;
    touch_targets(rt, &["terminal-pr-url", "terminal-pr-save", "terminal-pr-branch"])?;
    rt.set_viewport((280.0, 730.0), 1.0);
    screenshot(rt, &dir.join("command-prs-phone-link.png"))?;
    tap(rt, "terminal-link-pr")?;
    tap(rt, "close-compact-drawer")?;
    ensure!(rt.state.review_feed_interval().is_none());
    rt.set_viewport((1360.0, 840.0), 1.0);
    step(rt);
    println!("PASS linked PRs follow visible mobile drawers and stop refreshing on close");
    let header_fits = |rt: &Runtime<State>| -> Result<()> {
        let nodes = rt.elements();
        let rect = |key: &str| {
            nodes
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .map(|node| node.rect)
                .with_context(|| format!("Missing inspector control {key}"))
        };
        let pane = rect("agent-inspector")?;
        let content = rect(super::SCROLL)?;
        ensure!(
            content[1] - pane[1] < 40.0,
            "The inspector needs one row of chrome"
        );
        let mut next = pane[0];
        ensure!(
            ["inspector-activity", "inspector-archive", "inspector-git"]
                .iter()
                .all(|key| rt.find(key).is_none()),
            "Closed inspector picker must leave only the current panel visible"
        );
        for key in ["inspector-pulls", "inspector-panel-picker"] {
            let control = rect(key)?;
            let min_width = match key {
                "inspector-pulls" => 26.0,
                _ => 18.0,
            };
            ensure!(
                control[0] >= next
                    && control[0] + control[2] <= pane[0] + pane[2]
                    && control[1] >= pane[1]
                    && control[1] + control[3] < content[1]
                    && control[2] >= min_width,
                "Inspector control {key} falls outside the tab strip: {control:?}"
            );
            next = control[0] + control[2];
        }
        Ok(())
    };
    header_fits(rt)?;
    let resize_with_inspector = |rt: &mut Runtime<State>, size| -> Result<()> {
        rt.set_viewport(size, 1.0);
        for _ in 0..5 {
            step(rt);
        }
        if !rt.state.command.inspector() {
            tap(rt, "toggle-inspector")?;
        }
        wait(rt, |s| s.command.inspector())
    };
    resize_with_inspector(rt, (880.0, 640.0))?;
    header_fits(rt)?;
    let narrow = rt.elements();
    let feedback = narrow
        .iter()
        .find(|node| node.text.as_deref() == Some("Discuss new-thread."));
    let branch = narrow
        .iter()
        .find(|node| node.text.as_deref() == Some("fixture-feature → fixture-base"));
    ensure!(
        feedback
            .zip(branch)
            .is_some_and(|(excerpt, metadata)| excerpt.visible[3] > 0.0
                && excerpt.rect[1] < metadata.rect[1]),
        "The narrow PR inspector should show the first discussion before branch metadata",
    );
    let first_thread = "inspector-pr-thread-toggle/new-thread";
    rt.update(|_, tx| tx.focus(first_thread, true));
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| { node.key.as_deref() == Some(first_thread) && node.focused }),
        "Keyboard focus should reach the first thread"
    );
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    let opened = rt.elements();
    let action_top = |key: &str| {
        opened
            .iter()
            .find(|node| node.key.as_deref() == Some(key))
            .map(|node| node.rect[1])
    };
    ensure!(
        action_top("inspector-pr-thread/new-thread")
            .zip(action_top("review-thread-browser/new-thread"))
            .is_some_and(|(patch, browser)| (patch - browser).abs() < 1.0),
        "The first discussion's actions should fit side by side at the minimum inspector width (patch {:?}, browser {:?})",
        action_top("inspector-pr-thread/new-thread"),
        action_top("review-thread-browser/new-thread"),
    );
    screenshot(rt, &dir.join("command-inspector-narrow.png"))?;
    rt.key(Key::Text(" ".into()).into());
    step(rt);
    ensure!(
        rt.find("inspector-pr-thread/new-thread").is_none(),
        "Keyboard activation should close the expanded discussion"
    );
    resize_with_inspector(rt, (1360.0, 840.0))?;
    ensure!(
        rt.find(&row(CLAUDE)).is_some()
            && rt.find(&row(SHARED)).is_some()
            && rt.find(&row(CODEX)).is_none(),
        "The default PR scope must follow the active Claude task",
    );
    ensure!(
        has_text(rt, "1 failing")
            && has_text(rt, "Open threads · 3")
            && has_text(rt, "Discuss new-thread.")
            && has_text(rt, "Conflicts with the base branch"),
        "The first PR should show checks, conflicts and discussion in Command",
    );
    ensure!(
        rt.elements().iter().any(|node| {
            node.text.as_deref() == Some("Discuss outdated-thread.")
                && node.visible[3] >= node.rect[3] - 0.5
        }),
        "A long comment hid the third open thread at the default inspector width"
    );
    screenshot(rt, &dir.join("command-prs-task.png"))?;
    tap(rt, "inspector-pr-thread-toggle/new-thread")?;
    ensure!(rt.find("inspector-pr-thread/new-thread").is_some());
    tap(rt, "inspector-pr-thread-toggle/removed-thread")?;
    ensure!(
        rt.find("inspector-pr-thread/new-thread").is_none()
            && rt.find("inspector-pr-thread/removed-thread").is_some(),
        "Expanding another discussion should collapse the previous discussion"
    );
    screenshot(rt, &dir.join("command-prs-expanded-thread.png"))?;
    tap(rt, "inspector-pr-thread-toggle/removed-thread")?;
    crate::review_ui::proof::prove_inspector_anchors(rt, dir, &claude)?;
    prove_forced_refresh(rt)?;

    tap(rt, &format!("task-pulls/{}", codex.block))?;
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&codex))?;
    ensure!(
        !rt.state.review.open
            && rt
                .elements()
                .iter()
                .any(|node| { node.key.as_deref() == Some(&row(CODEX)) && node.focused }),
        "Clicking an unselected agent's PR cue should focus its own PR rail",
    );
    details(rt, CODEX)?;
    wait(rt, |s| {
        s.review
            .feed()
            .pulls
            .iter()
            .any(|pull| pull.key == CODEX && pull.unanswered == Some(2))
    })?;
    ensure!(
        rt.find(&row(CLAUDE)).is_none()
            && rt.find(&row(CODEX)).is_some()
            && rt.find(&row(SHARED)).is_some()
            && has_text(rt, "Checks failing")
            && has_text(rt, "Changes requested")
            && has_text(rt, "Waiting"),
        "The current Codex task must keep its PR review flags beside its wait",
    );
    let feed = rt.state.review.feed();
    let mut approval = feed
        .pulls
        .iter()
        .find(|pull| pull.key == CODEX)
        .context("The linked PR must be known to Review")?
        .clone();
    approval.draft = false;
    approval.decision = "APPROVED".into();
    let verdict = |pull: &_| crate::review_ui::PullStatus::new(pull).compact_verdict();
    approval.signals.human_approval = Some(false);
    ensure!(
        verdict(&approval).0 == "Approved",
        "An approval counted by GitHub should read as approved with or without a human reviewer"
    );
    approval.signals.human_approval = Some(true);
    ensure!(
        verdict(&approval).1 == "✓ ",
        "A confirmed human approval needs the check mark"
    );
    let task = format!("block/{}", codex.block);
    let compact_mark = format!("task-pull-mark/{}/{CODEX}/verdict", codex.block);
    let inline_mark = format!("sidebar-pr-mark/{CODEX}/verdict");
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(task.as_str())
                && node
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("sample/alpha#2, Changes requested"))
        }) && (rt.find(&compact_mark).is_some() || rt.find(&inline_mark).is_some()),
        "A draft's changes requested must appear on the linked task as well as the PR rail"
    );
    ensure!(
        has_text(rt, "2 new")
            && has_text(rt, "First new reply")
            && !has_text(rt, "New replies on this thread")
            && has_text(rt, "Please clarify final status")
            && !has_text(rt, "Ignore this bot reply")
            && !has_text(rt, "Ignore configured author"),
        "New human replies should stand out in the exact PR’s discussion",
    );
    screenshot(rt, &dir.join("command-prs-new-feedback.png"))?;
    let toggle = "inspector-pr-thread-toggle/has-replies";
    rt.update(|_, tx| tx.scroll_into_view_in(super::SCROLL, toggle));
    step(rt);
    tap(rt, toggle)?;
    let thread = "review-thread-browser/has-replies";
    rt.update(|_, tx| tx.scroll_into_view_in(super::SCROLL, thread));
    tap(rt, thread)?;
    ensure!(
        rt.take_url_requests() == ["https://github.com/sample/alpha/pull/2#discussion_first"],
        "A thread with new feedback must open the same unread reply shown in its excerpt"
    );
    tap(rt, &row(CODEX))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.open
            && s.review_agent_route()
                .is_some_and(|route| route.target == codex)
    })?;
    crate::review_ui::proof::tap_review_tool(rt, "review-context-toggle")?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rt.find(thread).is_none() && std::time::Instant::now() < until {
        step(rt);
    }
    ensure!(
        has_text(rt, "First new reply") && !has_text(rt, "New replies on this thread"),
        "Review's PR details should show the first unread reply too"
    );
    rt.update(|_, tx| tx.scroll_into_view_in("review-overview", thread));
    tap(rt, thread)?;
    ensure!(
        rt.take_url_requests() == ["https://github.com/sample/alpha/pull/2#discussion_first"],
        "The Review thread card should open the exact unread reply on GitHub"
    );
    rt.update(|s, tx| s.show_command(tx));
    step(rt);
    tap(rt, &row(CODEX))?;
    rt.key(Key::Text("d".into()).into());
    wait(rt, |s| {
        s.review
            .feed()
            .pulls
            .iter()
            .any(|pull| pull.key == CODEX && pull.unanswered == Some(0))
    })?;
    ensure!(
        !rt.state.review.open && rt.state.snapshot.selected.as_ref() == Some(&codex),
        "Marking feedback seen must preserve the current terminal",
    );
    ensure!(
        !has_text(rt, "2 new")
            && has_text(rt, "New replies on this thread")
            && !has_text(rt, "First new reply")
            && has_text(rt, "Please clarify final status"),
        "Marking seen should clear the new markers while keeping discussion visible",
    );
    println!(
        "PASS Command and Review open the first unread human reply and Mark seen restores the thread excerpt"
    );

    let codex_id = rt
        .state
        .attention
        .agents
        .iter()
        .find(|agent| agent.target == codex)
        .context("The selected Codex task must be tracked")?
        .id
        .clone();
    tap(rt, "terminal-link-pr")?;
    rt.paste(CLAUDE);
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.attention
            .review_links
            .iter()
            .any(|link| link.agent == codex_id && link.key == CLAUDE)
    })?;
    ensure!(
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(task.as_str())
                && node.help.as_deref().is_some_and(|help| {
                    help.contains("sample/alpha#2, Changes requested")
                        && help.contains("3 linked pull requests")
                })
        }),
        "An agent row should keep the actionable PR visible when linked to multiple open PRs"
    );
    crate::proof::select_inspector_panel(rt, "inspector-activity")?;
    rt.update(|s, _| s.command.inspector.pulls.selected = None);
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    let ordering = rt.elements();
    let position = |key: &str| {
        ordering
            .iter()
            .position(|node| node.key.as_deref() == Some(row(key).as_str()))
    };
    ensure!(
        position(CODEX)
            .zip(position(CLAUDE))
            .is_some_and(|(first, second)| first < second)
            && has_text(rt, "Changes requested")
            && has_text(rt, "Please clarify final status"),
        "Opening the PR inspector must show the actionable request first and expand its discussion",
    );
    tap(rt, &row(CLAUDE))?;
    details(rt, CLAUDE)?;
    ensure!(
        has_text(rt, "Conflicts with the base branch"),
        "A manual selection must keep that PR's own details",
    );
    rt.update(|s, tx| {
        s.command.inspector.pulls.selected = None;
        tx.focus(&task, true);
    });
    step(rt);
    rt.key(Key::Text("p".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(row(CODEX).as_str()) && node.focused),
        "Command's PR shortcut should start on the actionable PR when no prior choice exists"
    );
    println!("PASS Command prioritizes actionable PRs in the task row, shortcut, and PR inspector");

    tap(rt, "inspector-pr-scope-space")?;
    ensure!(
        [CLAUDE, CODEX, SHARED]
            .iter()
            .all(|key| rt.find(&row(key)).is_some()),
        "Space scope should show the three distinct PRs",
    );
    tap(rt, &row(CODEX))?;
    rt.key(Key::Text("j".into()).into());
    step(rt);
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&row(CLAUDE)) && node.focused),
        "Keyboard navigation should follow the PR rail's visible order",
    );
    rt.key(Key::Text("j".into()).into());
    details(rt, SHARED)?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some(&row(SHARED)) && node.focused)
            && has_text(rt, "Rail Claude")
            && has_text(rt, "Rail Codex"),
        "A shared PR must retain both owners and accept queue navigation",
    );
    screenshot(rt, &dir.join("command-prs-space.png"))?;
    rt.key(Key::Enter.into());
    wait(rt, |s| {
        s.review.open
            && s.review_agent_route()
                .is_some_and(|route| route.target == codex)
    })?;
    ensure!(
        rt.state.snapshot.selected.as_ref() == Some(&codex),
        "The shared PR should open beside the current owner without reselecting Command",
    );
    rt.update(|s, tx| s.show_command(tx));
    step(rt);
    tap(rt, "inspector-pr-scope-task")?;
    prove_branch_link(rt, dir, &codex)?;
    rt.update(|s, tx| s.show_task(&claude, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&claude))?;
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    let root = PathBuf::from(std::env::var_os("REVIEW_FIXTURE").context("GitHub fixture folder")?);
    let markers = [(1, CLAUDE), (4, SHARED)];
    for (number, key) in markers {
        tap(rt, &row(key))?;
        details(rt, key)?;
        std::fs::write(root.join(format!("closed-pull-{number}")), "")?;
        rt.key(Key::Text("g".into()).into());
        wait(rt, |s| {
            s.command.inspector.pulls.known_open(key) == Some(false)
        })?;
    }
    let task_group = |target: &Target| {
        super::super::Catalog::new(&rt.state)
            .all()
            .find(|tab| tab.id() == *target)
            .and_then(|tab| tab.group)
    };
    use super::super::Group;
    ensure!(
        task_group(&claude) == Some(Group::Settled)
            && task_group(&codex) == Some(Group::Waiting)
            && rt.state.snapshot.selected.as_ref() == Some(&claude),
        "Closing all of one task's PRs should settle just that task and retain the selected terminal"
    );
    for (number, _) in markers {
        std::fs::remove_file(root.join(format!("closed-pull-{number}")))?;
    }
    println!(
        "PASS Command keeps idle agents with open linked PRs in Waiting on and settles them after closure"
    );
    rt.update(|s, tx| s.show_task(&unlinked, tx));
    wait(rt, |s| s.snapshot.selected.as_ref() == Some(&unlinked))?;
    crate::proof::select_inspector_panel(rt, "inspector-pulls")?;
    tap(rt, "find-unlinked-pr")?;
    let candidate = "terminal-pr-candidate/sample/alpha#7";
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rt.find(candidate).is_none() && std::time::Instant::now() < until {
        step(rt);
    }
    ensure!(
        rt.state
            .link_draft
            .as_ref()
            .is_some_and(|draft| draft.value.text.is_empty())
            && rt.find(candidate).is_some()
            && rt.state.snapshot.selected.as_ref() == Some(&unlinked)
            && rt.state.attention.review_links.iter().all(|link| {
                !rt.state
                    .attention
                    .agents
                    .iter()
                    .any(|agent| agent.id == link.agent && agent.target == unlinked)
            }),
        "Looking up the unlinked task's branch should show suggestions and preserve its terminal",
    );
    screenshot(rt, &dir.join("command-prs-unlinked-branch.png"))?;
    println!("PASS an unlinked task can find its branch's open pull requests in one action");
    println!(
        "PASS Command PRs follow each agent, show waiting and review facts, and keep both owners in space scope"
    );
    Ok(())
}
