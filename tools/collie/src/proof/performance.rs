//! Isolated Rune layout stress test. Does not start an SSH or Rex connection.
use super::*;

fn rss_kib() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, start: Instant) -> Result<()> {
    let count = std::env::var("COLLIE_STRESS_ROUNDS")
        .ok()
        .map(|v| v.parse::<usize>())
        .transpose()?
        .unwrap_or(25);
    ensure!((1..=10_000).contains(&count), "Expected 1 to 10000 rounds");
    step(rt);
    let first = start.elapsed().as_secs_f64() * 1000.0;
    ensure!(rt.find("terminal").is_some(), "Missing initial terminal");
    let original = rt.state.snapshot.selected.clone();
    let mut costs = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut rss = vec![];
    for cycle in 0..count + 4 {
        for size in [(390., 800.), (800., 390.), (1360., 840.)] {
            rt.set_viewport(size, 1.0);
            for pane in [1, 2, 3, 0] {
                let before = Instant::now();
                rt.update(|s, _| {
                    s.today.open = pane == 1;
                    s.review.open = pane == 2;
                    s.epic.open = pane == 3;
                });
                rt.invalidate();
                step(rt);
                let cost = before.elapsed().as_secs_f64() * 1000.0;
                if cycle >= 4 {
                    costs[pane].push(cost);
                }
                ensure!(
                    rt.state.snapshot.selected == original,
                    "Viewport changed terminal"
                );
                if cycle == 0 && size.0 == 1360. {
                    screenshot(rt, &dir.join(format!("desktop-{pane}.png")))?;
                }
            }
        }
        if cycle >= 3
            && let Some(value) = rss_kib()
        {
            rss.push(value);
        }
    }
    let mut frames = vec![];
    for (pane, mut samples) in ["Command", "Today", "Review", "Epic"]
        .into_iter()
        .zip(costs)
    {
        samples.sort_by(f64::total_cmp);
        frames.push(json!({
            "pane": pane,
            "samples": samples.len(),
            "median_ms": samples[samples.len() / 2],
            "p95_ms": samples[samples.len() * 95 / 100],
            "over_16ms": samples.iter().filter(|ms| **ms > 1000. / 60.).count(),
        }));
    }
    let result = json!({"first_layout_ms": first, "frames": frames, "rss_kib": rss});
    std::fs::write(dir.join("performance.json"), result.to_string())?;
    println!("PASS {count} layout stress rounds across four workspaces and three sizes");
    Ok(())
}

pub(super) fn states(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let saved = rt.state.snapshot.clone();
    rt.set_viewport((390., 800.), 1.);
    let mut servers_position = None;
    for (key, connection) in [
        ("connecting", Connection::Connecting),
        ("offline", Connection::Offline("Network unavailable".into())),
        ("empty", Connection::Online("Fixture".into())),
    ] {
        rt.update(|s, _| {
            s.snapshot = Snapshot {
                connection,
                catalog_loaded: key == "empty",
                ..Default::default()
            };
        });
        screenshot(rt, &dir.join(format!("phone-{key}.png")))?;
        if key != "empty" {
            visible_controls(rt, &["terminal-connection-details"])?;
            let position = rt.find("terminal-connection-details");
            if key == "connecting" {
                servers_position = position;
            } else {
                ensure!(position == servers_position, "Servers moved between retry attempts");
                visible_controls(rt, &["terminal-retry"])?;
            }
            tap(rt, "terminal-connection-details")?;
            visible_controls(rt, &["connection-close"])?;
            android_back(rt);
            ensure!(rt.find("connection-dialog").is_none());
        }
        if key == "offline" {
            rt.set_viewport((195., 640.), 1.);
            rt.set_keyboard_inset(390.);
            screenshot(rt, &dir.join("offline-195.png"))?;
            visible_controls(rt, &["terminal-recovery-heading", "terminal-retry", "terminal-connection-details"])?;
            rt.set_viewport((272., 640.), 1.);
            rt.set_keyboard_inset(390.);
            rt.update(|s, _| {
                s.snapshot.connection = Connection::Offline(
                    format!("Temporary relay error {}", "unbroken".repeat(40)),
                );
            });
            screenshot(rt, &dir.join("phone-offline-short.png"))?;
            visible_controls(rt, &["terminal-connection-details"])?;
            ensure!(!rt.accessibility_json().to_string().contains("unbroken"));
            tap(rt, "terminal-connection-details")?;
            tap(rt, "server-settings/")?;
            tap(rt, "server-diagnostics")?;
            ensure!(rt.accessibility_json().to_string().contains("unbroken"));
            tap(rt, "connection-close")?;
            rt.set_keyboard_inset(0.);
            rt.set_viewport((390., 800.), 1.);
            step(rt);
        }
    }
    rt.update(|s, _| {
        s.snapshot = saved;
        s.last_hq_read = Some(0);
    });
    rt.set_viewport((1360., 840.), 1.);
    // Follow normal entry points. Flipping workspace flags directly skipped
    // loading, focus transfer and the no-HQ explanation in Today.
    for name in ["command", "today", "review", "epic"] {
        rt.update(|s, tx| match name {
            "today" => s.show_today(tx),
            "review" => s.show_review(tx),
            "epic" => s.show_epic(tx),
            _ => s.show_command(tx),
        });
        for _ in 0..16 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("wide-{name}.png")))?;
        match name {
            "today" => visible_controls(rt, &["today-brief-error", "today-triage-unavailable"])?,
            "review" => visible_controls(rt, &["review-queue-offline"])?,
            "epic" => visible_controls(rt, &["epic-index-offline", "epic-graph-offline"])?,
            _ => {}
        }
    }
    Ok(())
}
