//! Passive network reads only. Input, user requests and terminal output are never paced here.
use std::time::Duration;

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

    pub(crate) fn background_attention(self) -> Duration {
        self.attention() * 4
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn fallback_deadline(self) -> Duration {
        // Allow the foreground reader a complete interval plus transport jitter.
        self.catalog() + Duration::from_secs(3)
    }
}

#[cfg(all(target_os = "android", collie_webview))]
static SAVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) fn set_saver(enabled: bool) {
    SAVER.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn current() -> Polling {
    #[cfg(all(target_os = "android", collie_webview))]
    return Polling {
        saver: SAVER.load(std::sync::atomic::Ordering::Relaxed),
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
