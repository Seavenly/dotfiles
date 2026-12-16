//! Sample the actual touch route, starting with the first frame after release.
use super::*;
use crate::ui::Drawer;

fn touch(rt: &mut Runtime<State>, key: &str, time: &mut f64) -> Result<()> {
    let (x, y) = rt
        .find(key)
        .with_context(|| format!("Missing touch target {key}"))?;
    rt.touch(1, rune::TouchPhase::Started, x, y, *time);
    rt.frame(1.0 / 60.0);
    *time += 0.05;
    rt.touch(1, rune::TouchPhase::Ended, x, y, *time);
    *time += 0.5;
    rt.frame(1.0 / 60.0);
    Ok(())
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

pub(super) fn run(mut state: State, dir: &Path) -> Result<()> {
    state.last_hq_read = Some(0);
    // Avoid GPU-only rotation in the sample frames, while keeping real drawer motion.
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    let size = (412.0, 800.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        // The real same-frame poll merges focus changes with the tap.
        poll: Some(poll),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie drawer motion", size, crate::init, |s, cx| {
            ui::view_for_device(s, cx, true)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);
    let mut time = 0.0;
    let mut failures = Vec::new();
    for reduced in [false, true] {
        rt.set_system_reduced_motion(reduced);
        settle(&mut rt);
        for side in [Drawer::Sessions, Drawer::Details] {
            for (route, page) in [
                ("show-today", "today"),
                ("show-review", "review"),
                ("show-epic", "epic"),
                ("workspace-command", "command"),
            ] {
                touch(&mut rt, "mobile-sessions", &mut time)?;
                settle(&mut rt);
                touch(&mut rt, route, &mut time)?;
                settle(&mut rt);
                visible_controls(&rt, &["mobile-sessions", "mobile-details"])?;
                ensure!(rt.state.compact_drawer.is_none());
                for round in 1..=2 {
                    touch(&mut rt, side.trigger(), &mut time)?;
                    let ([left, _, width, _], _) = rt
                        .presented("compact-drawer-overlay")
                        .context("Missing workspace overlay")?;
                    let mut trace = Vec::new();
                    for n in 0..18 {
                        let ([x, _, w, _], opacity) = rt
                            .presented("compact-drawer")
                            .context("Drawer not mounted")?;
                        let amount = if side == Drawer::Sessions {
                            x + w - left
                        } else {
                            left + width - x
                        };
                        trace.push(amount.round() as i32);
                        if !reduced && round == 1 && page == "today" && matches!(n, 0 | 3 | 15) {
                            capture_presented(
                                &mut rt,
                                &dir.join(format!("{page}-{}-{n}.png", side.trigger())),
                            )?;
                        }
                        ensure!(opacity > 0.0, "Drawer invisible");
                        let (_, heading) = rt.presented("compact-drawer-header").context("Drawer heading")?;
                        ensure!(heading + 0.01 >= opacity, "{page} drawer heading faded to {heading} inside panel at {opacity} on frame {n}, reduced={reduced}");
                        if reduced {
                            ensure!(opacity >= 0.99, "Reduced motion faded {page} drawer frame {n} to {opacity}");
                        }
                        rt.frame(1.0 / 60.0);
                    }
                    let label =
                        format!("{page} {} reduced={reduced} round={round}", side.trigger());
                    println!("{label}: {trace:?}");
                    let first_frame_ok = if reduced {
                        trace[0] == 320
                    } else {
                        0 < trace[0] && trace[0] < trace[3] && trace[3] < 320
                    };
                    if !first_frame_ok
                        || trace[17] != 320
                        || !trace.windows(2).all(|w| w[1] >= w[0])
                    {
                        failures.push(label);
                    }
                    visible_controls(&rt, &["close-compact-drawer"])?;
                    touch(&mut rt, "close-compact-drawer", &mut time)?;
                    settle(&mut rt);
                }
            }
        }
    }
    ensure!(
        failures.is_empty(),
        "Unexpected opening motion: {failures:?}"
    );
    Ok(())
}
