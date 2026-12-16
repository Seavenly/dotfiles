//! Passive network reads only. Input, user requests and terminal output are never paced here.
use std::time::Duration;

/// Terminal traffic is independent of catalog reads and phone alerts.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PreviewInterest {
    pub visible: bool,
    pub command_hidden: bool,
    pub saver: bool,
}

impl PreviewInterest {
    pub fn live(self, command: bool) -> bool {
        !self.saver || (self.visible && !(command && self.command_hidden))
    }
}

/// What the Android host still needs while the app window is stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Interest {
    pub visible: bool,
    pub alerts: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Polling {
    pub saver: bool,
}

/// Consecutive failed reads of one visible workspace. Keep the first retry
/// fast and forget the outage on any success (including HTTP 304).
#[derive(Default)]
pub(crate) struct WorkspaceRetry(u8);

impl WorkspaceRetry {
    pub(crate) fn record(&mut self, healthy: bool) {
        self.0 = if healthy { 0 } else { self.0.saturating_add(1) };
    }

    pub(crate) fn delay(&self, base: Duration) -> Duration {
        let factor = 1 << self.0.saturating_sub(1).min(3);
        base.saturating_mul(factor)
            .min(Duration::from_secs(30).max(base))
    }
}

impl Polling {
    pub(crate) fn catalog(self) -> Duration {
        Duration::from_secs(if self.saver { 6 } else { 2 })
    }

    pub(crate) fn attention(self) -> Duration {
        Duration::from_secs(if self.saver { 3 } else { 1 })
    }

    // Slow frequent reads more than quiet ones. Even a large queue or
    // brief on a legacy HQ host gets a check at least every 30 seconds
    // while visible. Never accelerate an interval that was already longer.
    pub(crate) fn workspace(self, normal: Duration) -> Duration {
        if self.saver {
            normal
                .saturating_mul(3)
                .min(Duration::from_secs(30).max(normal))
        } else {
            normal
        }
    }

    // Keep a single miss invisible and retry at the normal cadence. Only
    // repeated failures back off. Explicit requests still wake the receiver.
    pub(crate) fn attention_retry(self, misses: u8) -> (Duration, Duration) {
        let factor = 1 << misses.saturating_sub(1).min(3);
        (
            (self.attention() * factor).min(Duration::from_secs(12)),
            (self.background_attention() * factor).min(Duration::from_secs(30)),
        )
    }

    pub(crate) fn background_attention(self) -> Duration {
        self.attention() * 4
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn fallback_deadline(self) -> Duration {
        // Allow the foreground reader a complete interval plus transport jitter.
        self.catalog() + Duration::from_secs(3)
    }
}

#[cfg(any(all(target_os = "android", collie_webview), test))]
mod policy {
    use std::sync::atomic::{AtomicU8, Ordering};

    const OFF: u8 = 0;
    const ALL_NETWORKS: u8 = 1;
    const METERED_ONLY: u8 = 2;

    #[derive(Default)]
    pub(super) struct Saver(AtomicU8);

    impl Saver {
        pub(super) fn set(&self, enabled: bool, metered_only: bool) {
            let mode = match (enabled, metered_only) {
                (false, _) => OFF,
                (true, false) => ALL_NETWORKS,
                (true, true) => METERED_ONLY,
            };
            self.0.store(mode, Ordering::Relaxed);
        }

        pub(super) fn active(&self, metered: bool) -> bool {
            match self.0.load(Ordering::Relaxed) {
                ALL_NETWORKS => true,
                METERED_ONLY => metered,
                _ => false,
            }
        }
    }

    #[test]
    fn metering_only_changes_the_conditional_policy() {
        let saver = Saver::default();
        for metered in [true, false] {
            saver.set(false, true);
            assert!(!saver.active(metered));
            saver.set(true, false);
            assert!(saver.active(metered));
            saver.set(true, true);
            assert_eq!(saver.active(metered), metered);
        }
    }
}

#[cfg(all(target_os = "android", collie_webview))]
static SAVER: std::sync::LazyLock<policy::Saver> = std::sync::LazyLock::new(Default::default);

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) fn set_saver(enabled: bool, metered_only: bool) {
    SAVER.set(enabled, metered_only);
    crate::android_host::refresh_preview_policy();
}

pub(crate) fn current() -> Polling {
    #[cfg(all(target_os = "android", collie_webview))]
    return Polling {
        saver: SAVER.active(crate::android_host::metered()),
    };
    #[cfg(not(all(target_os = "android", collie_webview)))]
    Polling::default()
}

#[test]
fn saver_reduces_reads_without_triggering_duplicate_fallback_polls() {
    let normal = Polling::default();
    let saver = Polling { saver: true };
    assert_eq!(normal.attention().as_secs(), 1);
    assert_eq!(normal.catalog().as_secs(), 2);
    assert_eq!(normal.background_attention().as_secs(), 4);
    assert_eq!(saver.catalog().as_secs(), 6);
    assert_eq!(saver.attention().as_secs(), 3);
    assert_eq!(saver.background_attention().as_secs(), 12);
    for (base, slower) in [(2, 6), (12, 30), (15, 30), (60, 60)] {
        let interval = Duration::from_secs(base);
        assert_eq!(normal.workspace(interval), interval);
        assert_eq!(saver.workspace(interval).as_secs(), slower);
    }
    for policy in [normal, saver] {
        assert!(policy.fallback_deadline() > policy.catalog());
    }
}

#[test]
fn repeated_attention_failures_back_off_with_a_cap() {
    for (saver, expected) in [
        (false, [(1, 4), (1, 4), (2, 8), (4, 16), (8, 30), (8, 30)]),
        (
            true,
            [(3, 12), (3, 12), (6, 24), (12, 30), (12, 30), (12, 30)],
        ),
    ] {
        let actual = [0, 1, 2, 3, 4, u8::MAX].map(|misses| {
            let (foreground, background) = Polling { saver }.attention_retry(misses);
            (foreground.as_secs(), background.as_secs())
        });
        assert_eq!(actual, expected);
    }
}

#[test]
fn workspace_recovery_restores_normal_and_metered_cadence() {
    for (base, expected) in [
        (2, [2, 2, 4, 8, 16, 16]),
        (6, [6, 6, 12, 24, 30, 30]),
        (15, [15, 15, 30, 30, 30, 30]),
        (60, [60; 6]),
    ] {
        let base = Duration::from_secs(base);
        let mut retry = WorkspaceRetry::default();
        for seconds in expected {
            assert_eq!(retry.delay(base).as_secs(), seconds);
            retry.record(false);
        }
        retry.record(true);
        assert_eq!(retry.delay(base), base);
    }
}

#[test]
fn reading_review_keeps_its_own_terminal_live() {
    let review = PreviewInterest {
        visible: true,
        command_hidden: true,
        saver: true,
    };
    assert!(!review.live(true));
    assert!(review.live(false));
    let unmetered = PreviewInterest {
        saver: false,
        ..review
    };
    assert!(unmetered.live(true));
    let stopped = PreviewInterest {
        visible: false,
        ..review
    };
    assert!(!stopped.live(true));
    assert!(!stopped.live(false));
}
