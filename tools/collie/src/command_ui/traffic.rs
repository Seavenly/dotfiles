//! Manual measurements of the Android app's byte counters. Nothing is written
//! to preferences or sent to a server. A mark survives closing the dialog.
use crate::{
    State,
    ui::{chrome_button, label},
};
use rune::{El, col, row};

#[derive(Clone, Copy)]
struct Sample {
    bytes: u64,
    at: u64,
}

#[derive(Default)]
pub(crate) struct Meter {
    mark: Option<Sample>,
    latest: Option<Sample>,
}

impl Meter {
    fn record(&mut self, bytes: u64, at: u64) {
        if self
            .mark
            .is_some_and(|start| bytes < start.bytes || at < start.at)
        {
            self.mark = None;
        }
        self.latest = Some(Sample { bytes, at });
    }

    pub(super) fn refresh(&mut self) {
        #[cfg(all(target_os = "android", collie_webview))]
        {
            if let Some(bytes) = crate::android_host::network_bytes() {
                self.record(bytes, crate::ui::unix_time());
            } else {
                self.latest = None;
            }
        }
    }

    fn toggle(&mut self) {
        if self.mark.take().is_none() {
            self.refresh();
            self.mark = self.latest;
        }
    }

    fn change(&self) -> Option<String> {
        let start = self.mark?;
        let now = self.latest?;
        let elapsed = now.at.checked_sub(start.at)?;
        let delta = now.bytes.checked_sub(start.bytes)?;
        let time = match elapsed {
            0..60 => format!("{elapsed}s"),
            60..3600 => format!("{}m {}s", elapsed / 60, elapsed % 60),
            _ => format!("{}h {}m", elapsed / 3600, elapsed / 60 % 60),
        };
        Some(format!("{} in {time}", amount(delta)))
    }

    pub(super) fn view(&self) -> Option<El> {
        if self.latest.is_none() && self.mark.is_none() {
            return None;
        }
        let summary = match self.latest {
            Some(now) => format!("{} since device restart", amount(now.bytes)),
            None => "Counters unavailable".into(),
        };
        let measuring = self.mark.is_some();
        let detail = self.change().unwrap_or_else(|| {
            if measuring {
                "Refresh to try again".into()
            } else {
                "Measure usage".into()
            }
        });
        Some(
            col()
                .w_full()
                .gap(4.0)
                .child(crate::ui::divider())
                .child(label(format!("Collie · all networks · {summary}")).wrap())
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .flex_wrap()
                        .gap(6.0)
                        .child(
                            label(detail)
                                .key("data-change")
                                .role("status")
                                .w(94.0)
                                .min_w(94.0)
                                .grow(1.0)
                                .wrap(),
                        )
                        .child(actions(measuring)),
                ),
        )
    }
}

fn actions(measuring: bool) -> El {
    row()
        .gap(6.0)
        .child(
            chrome_button(
                "data-measure",
                if measuring { "Clear" } else { "Start" },
                false,
                |s: &mut State, _| {
                    s.command.traffic.toggle();
                },
            )
            .h(44.0)
            .min_w(56.0)
            .label(if measuring {
                "Clear traffic measurement"
            } else {
                "Start measuring Collie network usage"
            }),
        )
        .child(
            chrome_button("data-refresh", "Refresh", false, |s: &mut State, _| {
                s.command.traffic.refresh();
            })
            .h(44.0)
            .label("Refresh Collie network usage"),
        )
}

fn amount(bytes: u64) -> String {
    let (divisor, unit) = match bytes {
        0..1000 => return format!("{bytes} B"),
        1000..1_000_000 => (1_000.0, "KB"),
        1_000_000..1_000_000_000 => (1_000_000.0, "MB"),
        _ => (1_000_000_000.0, "GB"),
    };
    format!("{:.1} {unit}", bytes as f64 / divisor)
}

#[cfg(not(target_os = "android"))]
pub(crate) fn fixture(s: &mut State, bytes: u64, at: u64) {
    assert!(s.demo);
    s.command.traffic.record(bytes, at);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_counters_recover_from_missing_read_and_reject_resets() {
        let mut meter = Meter::default();
        meter.record(2_100_000_000, 12);
        meter.mark = meter.latest;
        meter.record(2_100_000_108, 42);
        assert_eq!(meter.change().as_deref(), Some("108 B in 30s"));
        meter.latest = None;
        assert_eq!(meter.change(), None);
        meter.record(2_100_002_500, 132);
        assert_eq!(meter.change().as_deref(), Some("2.5 KB in 2m 0s"));
        meter.record(2_100_002_500, 1);
        assert!(meter.mark.is_none());
        meter.mark = meter.latest;
        meter.record(1, 180);
        assert!(meter.mark.is_none());
    }
}
