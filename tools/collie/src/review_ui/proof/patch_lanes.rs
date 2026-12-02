use super::{
    BETA, Context, Detail, Key, MINE, Path, Result, Runtime, State, TEAM, ensure, screenshot, step,
    tap, tap_review_tool, wait,
};
use collie::{review::Action, worktree::DiffScope};

pub(super) fn prove(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("REVIEW_FIXTURE")?);
    let hold = root.join("hold-patch-refresh");
    let started = root.join("patch-refresh-started");
    let finished = root.join("patch-refresh-finished");
    let log = root.join("patch-requests");
    tap(rt, "show-review")?;
    wait(rt, |s| !s.review.feed().pulls.is_empty())?;
    tap(rt, TEAM)?;
    std::fs::write(&hold, "")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.pending && started.exists())?;
    tap_review_tool(rt, "review-tuicr")?;
    wait(rt, |s| matches!(s.review.detail, Detail::Tuicr(_)))?;
    ensure!(
        !finished.exists(),
        "tuicr waited for the blocked native patch"
    );
    screenshot(rt, &dir.join("review-tuicr-during-patch-load.png"))?;
    std::fs::remove_file(&hold)?;
    wait(rt, |_| finished.exists())?;
    std::fs::remove_file(&finished)?;
    std::fs::remove_file(&started)?;

    // On the same slow checkout, leave an in-flight request while moving
    // through two other reviews. Only the latest waiting read should run.
    std::fs::write(root.join("track-patch-requests"), "")?;
    std::fs::write(&hold, "")?;
    tap_review_tool(rt, "review-native")?;
    wait(rt, |s| s.review.pending && started.exists())?;
    tap(rt, MINE)?;
    tap_review_tool(rt, "review-native")?;
    ensure!(rt.state.review.pending);
    tap(rt, BETA)?;
    tap_review_tool(rt, "review-native")?;
    ensure!(rt.state.review.pending);
    std::fs::remove_file(&hold)?;
    wait(rt, |s| {
        s.review.selection_key() == Some("sample/beta#3")
            && matches!(s.review.detail, Detail::Diff(_))
    })?;
    let requests = std::fs::read_to_string(log)?;
    ensure!(
        requests.lines().collect::<Vec<_>>() == ["1", "3"],
        "Unexpected GitHub patch reads: {requests}"
    );
    println!(
        "PASS tuicr opens while native patch is held and only the newest waiting patch is fetched"
    );

    let target = serde_json::from_str(&std::env::var("COLLIE_PATCH_LANES_TARGET")?)?;
    let path = "src/a small b test.rs";
    rt.update(|s, tx| {
        s.open_local_diff(
            target,
            root.join("git").to_string_lossy().into_owned(),
            DiffScope::Unstaged,
            Some(path.into()),
            tx,
        );
    });
    wait(rt, |s| {
        s.review.file().is_some_and(|file| file.path == path) && !s.review.pending
    })
    .with_context(|| {
        format!(
            "Open the local fixture patch: {:?}",
            rt.state.review.message
        )
    })?;
    let line = rt
        .state
        .review
        .file()
        .context("Local patch")?
        .lines
        .iter()
        .position(|line| line.new.is_some() && line.source_text().contains("43"))
        .context("Changed local code for the editor")?;
    std::fs::remove_file(&started)?;
    std::fs::remove_file(&finished)?;
    std::fs::write(&hold, "")?;
    rt.state
        .review
        .worker
        .as_ref()
        .context("Review worker")?
        .send(Action::Diff {
            request: u64::MAX,
            key: "sample/alpha#1".into(),
        })?;
    wait(rt, |_| started.exists()).context("Queue the separate blocked native patch")?;
    rt.update(|s, tx| {
        s.refresh_patch();
        s.review.highlight = Some(line);
        tx.focus(crate::review_ui::diff::SCROLL, true);
    });
    ensure!(rt.state.review.pending);
    rt.key(Key::Text("e".into()).into());
    step(rt);
    ensure!(
        rt.state.review.editor.opening()
            || !rt.state.review.open
            || rt.find("review-open-ready-editor").is_some(),
        "E did not request the editor: {:?}",
        rt.state.review.message
    );
    if rt.find("review-open-ready-editor").is_some() {
        tap(rt, "review-open-ready-editor")?;
    }
    wait(rt, |s| {
        !s.review.open
            && s.snapshot
                .frame
                .as_ref()
                .is_some_and(|frame| frame.contents().contains("COLLIE_EDITOR_FIXTURE"))
    })
    .with_context(|| format!("Open the editor fixture: {:?}", rt.state.review.message))?;
    ensure!(
        !finished.exists(),
        "The editor waited for the blocked native patch"
    );
    std::fs::remove_file(&hold)?;
    println!("PASS the working-copy editor opens while an older patch blocks a local refresh");
    Ok(())
}
