//! Review a patch via keyboard and touch while the fold and IME resize its viewport.
use super::*;
use crate::proof::{android_back, focused, visible_controls};
use crate::review_ui::diff::{FIND, MATCH_MARK, SCROLL};

fn touch(rt: &mut Runtime<State>, key: &str, time: f64) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Touch target {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, time);
    rt.touch(1, rune::TouchPhase::Ended, x, y, time + 0.05);
    step(rt);
    Ok(())
}

fn require_target(rt: &Runtime<State>, key: &str) -> Result<()> {
    let node = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
        .with_context(|| format!("Missing touch target {key}"))?;
    ensure!(
        node.visible[2] >= 44.0 && node.visible[3] >= 44.0,
        "Clipped touch target {key}: {:?}",
        node.visible
    );
    Ok(())
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    screenshot(rt, &dir.join("review-reading-desktop.png"))?;
    visible_controls(
        rt,
        &["diff-find-toggle", "diff-wrap-toggle", "diff-options"],
    )?;
    rt.update(|_, tx| tx.focus(SCROLL, true));
    step(rt);
    ensure!(focused(rt, SCROLL));
    let wrapped = rt.state.review.display.wrap_lines;
    rt.key(Key::Text("w".into()).into());
    step(rt);
    ensure!(
        rt.state.review.display.wrap_lines != wrapped,
        "W on the patch should toggle wrap"
    );
    tap(rt, "diff-wrap-toggle")?;
    ensure!(rt.state.review.display.wrap_lines == wrapped);
    rt.key(app_chord('f'));
    step(rt);
    ensure!(focused(rt, FIND));
    screenshot(rt, &dir.join("review-reading-find-desktop.png"))?;
    rt.key(Key::Tab.into());
    step(rt);
    ensure!(
        focused(rt, "diff-find-scope"),
        "Tab should reach search scope"
    );
    rt.key(Key::Escape.into());
    step(rt);
    ensure!(
        !rt.state.review.finder.open && focused(rt, SCROLL),
        "Escape from the scope should restore the patch"
    );
    rt.set_viewport((390.0, 800.0), 1.0);
    screenshot(rt, &dir.join("review-reading-phone.png"))?;
    visible_controls(rt, &["mobile-sessions", "mobile-details"])?;
    for key in ["diff-find-toggle", "diff-wrap-toggle", "diff-file-viewed/0"] {
        require_target(rt, key)?;
    }
    touch(rt, "diff-file-viewed/0", 0.0)?;
    ensure!(
        rt.elements()
            .iter()
            .any(|item| item.key.as_deref() == Some("diff-viewed-count")
                && item.text.as_deref() == Some("1/5 viewed"))
    );
    touch(rt, "diff-wrap-toggle", 0.5)?;
    screenshot(rt, &dir.join("review-reading-wrap-phone.png"))?;
    ensure!(rt.state.review.display.wrap_lines != wrapped);
    touch(rt, "diff-wrap-toggle", 1.0)?;
    touch(rt, "diff-find-toggle", 1.5)?;
    ensure!(focused(rt, FIND));
    rt.ime(rune::Ime::Commit("unchanged".into()));
    rt.key(Key::Enter.into());
    step(rt);
    rt.set_keyboard_inset(420.0);
    screenshot(rt, &dir.join("review-reading-find-phone.png"))?;
    let first = rt.state.review.highlight.context("First matching line")?;
    for (i, width) in [320.0, 256.0].into_iter().enumerate() {
        rt.set_viewport((width * 2.0 + 24.0, 800.0), 1.0);
        rt.set_display_features([rune::DisplayFeature::hinge(
            [width, 0.0, 24.0, 800.0],
            rune::DisplayFeatureOrientation::Vertical,
            rune::DisplayFeatureState::Flat,
        )]);
        rt.set_keyboard_inset(620.0);
        screenshot(rt, &dir.join(format!("review-reading-find-{width}.png")))?;
        for key in [
            FIND,
            "diff-find-scope",
            "diff-find-previous",
            "diff-find-next",
            "diff-find-close",
        ] {
            require_target(rt, key)?;
        }
        let field = rt.presented(FIND).context("Patch search")?.0;
        let code = rt.presented(SCROLL).context("Patch viewport")?.0;
        ensure!(
            field[2] >= 135.0 && code[3] >= 40.0 && code[1] + code[3] <= 180.5,
            "Keep query and code above keyboard: {field:?} {code:?}"
        );
        visible_controls(rt, &[MATCH_MARK])?;
        let time = 2.0 + i as f64;
        touch(rt, "diff-find-next", time)?;
        ensure!(
            rt.state.review.highlight.is_some_and(|line| line > first) && focused(rt, FIND),
            "Next must retain search focus and move forward"
        );
        visible_controls(rt, &[MATCH_MARK])?;
        touch(rt, "diff-find-previous", time + 0.5)?;
        ensure!(rt.state.review.highlight == Some(first) && focused(rt, FIND));
        println!(
            "PASS {width}pt pane keeps {:.0}pt editor and {:.0}pt of source above keyboard",
            field[2], code[3]
        );
    }
    touch(rt, "diff-find-close", 4.0)?;
    ensure!(!rt.state.review.finder.open && rt.state.review.highlight == Some(first));
    visible_controls(
        rt,
        &[
            "mobile-sessions",
            "mobile-details",
            "compact-review-detail",
            "diff-options",
        ],
    )?;
    ensure!(rt.presented(SCROLL).context("Patch after Close")?.0[3] >= 21.0);
    rt.set_display_features([]);
    rt.set_keyboard_inset(0.0);
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((390.0, 800.0), 1.0);
    step(rt);
    ensure!((rt.zoom() - 1.25).abs() < 0.01);
    touch(rt, "diff-find-toggle", 5.0)?;
    ensure!(focused(rt, FIND));
    rt.key(Key::Enter.into());
    step(rt);
    rt.set_viewport((536.0, 800.0), 1.0);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [256.0, 0.0, 24.0, 800.0],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    rt.set_keyboard_inset(620.0);
    screenshot(rt, &dir.join("review-reading-find-125.png"))?;
    for key in [
        FIND,
        "diff-find-close",
        "diff-find-previous",
        "diff-find-next",
        "diff-find-scope",
    ] {
        require_target(rt, key)?;
    }
    visible_controls(rt, &[MATCH_MARK])?;
    let selected = rt.state.review.highlight;
    android_back(rt);
    ensure!(!rt.state.review.finder.open && rt.state.review.highlight == selected);
    screenshot(rt, &dir.join("review-reading-back-125.png"))?;
    visible_controls(
        rt,
        &[
            "mobile-sessions",
            "mobile-details",
            "compact-review-detail",
            "diff-options",
        ],
    )?;
    ensure!(rt.presented(SCROLL).context("Patch after Back")?.0[3] >= 21.0);
    rt.set_keyboard_inset(0.0);
    step(rt);
    visible_controls(
        rt,
        &["mobile-sessions", "mobile-details", "compact-review-detail"],
    )?;
    println!(
        "PASS direct Review actions, keyboard shortcuts, folded match navigation, closure and Android Back"
    );
    Ok(())
}
