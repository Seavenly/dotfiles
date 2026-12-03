use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rune::{Key, Runtime};
use serde::Deserialize;

use super::{screenshot, step, tap, terminal_prefix_chord, wait};
use crate::State;

#[derive(Deserialize)]
pub(super) struct Fixture {
    source: String,
    branch_review: String,
    revisions: String,
    real_tuicr: bool,
    pub(super) checkout: PathBuf,
    initial_topic: String,
    advanced_topic: String,
    initial_head: String,
    advanced_head: String,
}

fn expect(rt: &mut Runtime<State>, key: &str) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(7);
    while Instant::now() < until {
        step(rt);
        if rt.find(key).is_some() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("The branch picker did not show {key}");
}

pub(super) fn prove_head_refresh(
    rt: &mut Runtime<State>,
    dir: &Path,
    fixture: &Fixture,
) -> Result<()> {
    crate::review_ui::proof::head_comparison_refresh(
        rt,
        dir,
        &fixture.checkout,
        &fixture.initial_head,
        &fixture.advanced_head,
    )
}

pub(super) fn prove(rt: &mut Runtime<State>, dir: &Path, fixture: &Fixture) -> Result<()> {
    let origin = rt.state.snapshot.selected.clone();
    tap(rt, "git-review-branch")?;
    tap(rt, "git-review-native")?;
    expect(rt, "git-base/refs/remotes/origin/main")?;
    let branch_label = |rt: &Runtime<State>, key, language: &str| {
        rt.elements().iter().any(|node| {
            node.key.as_deref() == Some(key)
                && node
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(language))
        })
    };
    ensure!(
        branch_label(rt, "git-base/refs/heads/origin/main", "local branch")
            && branch_label(rt, "git-base/refs/remotes/origin/main", "remote branch"),
        "The picker must distinguish local and remote branches with the same visible name"
    );
    screenshot(rt, &dir.join("command-native-branch-pair-topic.png"))?;
    rt.paste("remote origin main");
    step(rt);
    ensure!(
        rt.find("git-base/refs/heads/origin/main").is_none()
            && rt.find("git-base/refs/remotes/origin/main").is_some(),
        "Filtering by remote should select only the matching remote-tracking ref"
    );
    let active = super::search_highlight(rt, "git-base-input", "git-base-options")?;
    ensure!(active.as_deref() == Some("git-base/refs/remotes/origin/main"));
    for _ in 0.."remote origin main".len() {
        rt.key(Key::Backspace.into());
    }
    rt.paste("origin main");
    step(rt);
    expect(rt, "git-base/refs/heads/origin/main")?;
    super::return_on(rt, "git-base/refs/remotes/origin/main")?;
    expect(rt, "git-base/refs/heads/feature/command")?;
    rt.key(Key::Escape.into());
    step(rt);
    expect(rt, "git-base/refs/remotes/origin/main")?;
    ensure!(rt.find("git-base/refs/heads/origin/main").is_some());
    screenshot(rt, &dir.join("command-restored-exact-branch-topic.png"))?;
    rt.key(Key::Enter.into());
    expect(rt, "git-base/refs/heads/feature/command")?;
    ensure!(
        rt.find("git-base/refs/remotes/origin/main").is_none()
            && rt.find("git-base/refs/heads/origin/main").is_some(),
        "Escape and Return should keep the exact remote topic selected"
    );
    tap(rt, "git-base/refs/heads/feature/command")?;
    expect(rt, "diff-scroll")?;
    let has_text = |expected: &str| {
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some(expected))
    };
    ensure!(
        rt.state.snapshot.selected == origin
            && has_text("origin/main from feature/command")
            && has_text("base-only.txt")
            && !has_text("committed-only.txt"),
        "Native Review should open the selected remote topic and preserve the living terminal"
    );
    ensure!(rt.find("local-diff-staged").is_none() && rt.find("local-diff-unstaged").is_none());
    screenshot(rt, &dir.join("review-native-branch-pair.png"))?;
    crate::review_ui::proof::branch_pair_refresh(
        rt,
        dir,
        &fixture.checkout,
        &fixture.initial_topic,
        &fixture.advanced_topic,
    )?;
    tap(rt, "review-back-to-git")?;
    expect(rt, "git-review-branch")?;
    ensure!(
        rt.state.snapshot.selected == origin,
        "Returning from a branch diff changed terminals"
    );
    println!(
        "PASS the native branch picker restores the exact remote topic and keeps the selected terminal"
    );

    tap(rt, "git-review-branch")?;
    tap(rt, "git-review-native")?;
    expect(rt, "git-base/refs/heads/origin/main")?;
    tap(rt, "git-base/refs/heads/origin/main")?;
    expect(rt, "git-base/refs/remotes/origin/main")?;
    tap(rt, "git-base/refs/remotes/origin/main")?;
    expect(rt, "diff-scroll")?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref()
                == Some("origin/main (local) from origin/main (remote)")),
        "Review must name both exact branch sources when their captions collide"
    );
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("committed-only.txt"))
    );
    screenshot(rt, &dir.join("review-same-named-branches.png"))?;
    tap(rt, "review-back-to-git")?;
    expect(rt, "git-review-branch")?;
    println!(
        "PASS local and remote branches with the same name have distinct picker labels and patch ancestry"
    );

    tap(rt, "git-review-branch")?;
    expect(rt, "git-base/refs/heads/feature/command")?;
    ensure!(
        rt.find("git-base/refs/remotes/origin/main").is_none(),
        "Default branch appeared in the topic list"
    );
    screenshot(rt, &dir.join("command-branch-review-topic.png"))?;
    rt.key(Key::Enter.into());
    step(rt);
    expect(rt, "git-base/refs/remotes/origin/main")?;
    ensure!(
        rt.find("git-base/refs/heads/feature/command").is_none(),
        "The topic branch appeared in its own base list"
    );
    screenshot(rt, &dir.join("command-branch-review-base.png"))?;
    rt.key(Key::Escape.into());
    step(rt);
    expect(rt, "git-base/refs/heads/feature/command")?;
    rt.key(Key::Enter.into());
    step(rt);
    expect(rt, "git-base/refs/remotes/origin/main")?;
    rt.key(Key::Enter.into());
    let revisions = format!("--revisions={}", fixture.revisions);
    wait(rt, |s| {
        s.snapshot.frame.as_ref().is_some_and(|f| {
            let visible = f.contents();
            f.target.block == fixture.branch_review
                && if fixture.real_tuicr {
                    visible.contains("committed-only.txt") && !visible.contains("base-only.txt")
                } else {
                    visible.contains("BRANCH_REVIEW_READY")
                        && visible.replace('\n', "").contains(&revisions)
                }
        })
    })
    .context("The exact branch pair should open in the existing Rex review tab")?;
    tap(rt, &format!("block/{}", fixture.source))?;
    wait(rt, |s| {
        s.snapshot
            .frame
            .as_ref()
            .is_some_and(|f| f.target.block == fixture.source)
    })?;
    expect(rt, "git-review-branch")?;
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "toggle-inspector")?;
    tap(rt, "terminal")?;
    rt.key(terminal_prefix_chord());
    rt.key(Key::Text("b".into()).into());
    expect(rt, "git-base/refs/heads/feature/delayed-review")?;
    tap(rt, "git-base/refs/heads/feature/delayed-review")?;
    expect(rt, "git-base/refs/remotes/origin/main")?;
    rt.key(Key::Enter.into());
    step(rt);
    tap(rt, "terminal")?;
    wait(rt, |s| {
        s.snapshot.sessions.iter().any(|item| {
            item.blocks
                .iter()
                .any(|block| block.label == "Review · feature/delayed-review")
        })
    })?;
    expect(rt, "git-review-branch")?;
    ensure!(
        rt.state
            .snapshot
            .selected
            .as_ref()
            .is_some_and(|target| target.block == fixture.source),
        "A late branch review took keyboard focus away from the shell"
    );
    println!(
        "PASS keyboard selects the topic and base, Escape returns to the topic, and an open tuicr tab is reused"
    );
    Ok(())
}
