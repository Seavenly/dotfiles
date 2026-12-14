use std::sync::{Arc, Weak};

/// Android permission is independent from the user's saved preference.
/// Unknown permission on process startup must not authorize network reads.
#[derive(Default)]
pub(super) struct Access {
    pub requested: bool,
    pub permitted: bool,
}

impl Access {
    pub fn enabled(&self) -> bool {
        self.requested && self.permitted
    }

    pub fn keep_service(&self, starting: bool, attached: bool) -> bool {
        self.enabled() && (starting || attached)
    }
}

pub(super) struct Lease<T> {
    available: Weak<T>,
    held: Option<Arc<T>>,
}

impl<T> Default for Lease<T> {
    fn default() -> Self {
        Self {
            available: Weak::new(),
            held: None,
        }
    }
}

impl<T> Lease<T> {
    pub(super) fn offer(&mut self, connection: Option<&Arc<T>>, keep: bool) {
        self.available = connection.map(Arc::downgrade).unwrap_or_default();
        self.retain(keep);
    }

    pub(super) fn retain(&mut self, keep: bool) -> bool {
        if keep {
            self.held = self.available.upgrade();
        } else {
            self.held = None;
        }
        self.is_held()
    }

    pub(super) fn is_held(&self) -> bool {
        self.held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_changes_gate_reads_and_the_lease_without_rewriting_the_preference() {
        let mut access = Access {
            requested: true,
            ..Access::default()
        };
        assert!(!access.enabled(), "Permission is unknown during startup");
        let activity = Arc::new(());
        let mut lease = Lease::default();
        lease.offer(Some(&activity), access.keep_service(false, true));
        assert!(!lease.is_held());

        access.permitted = true;
        assert!(access.enabled());
        assert!(!access.keep_service(false, false));
        assert!(lease.retain(access.keep_service(true, false)));
        assert!(lease.retain(access.keep_service(false, true)));

        access.permitted = false;
        assert!(!access.enabled());
        assert!(!access.keep_service(true, false));
        assert!(!lease.retain(access.keep_service(false, true)));
        assert!(
            access.requested,
            "A revoked grant must not overwrite opt-in"
        );

        access.permitted = true;
        assert!(access.enabled());
        access.requested = false;
        assert!(!access.enabled(), "Permission alone must not start polling");
        assert!(!access.keep_service(true, true));
    }

    #[test]
    fn the_pending_service_can_claim_its_connection_after_the_activity_is_destroyed() {
        let mut lease = Lease::default();
        let activity = Arc::new(());
        let connection = Arc::downgrade(&activity);
        lease.offer(Some(&activity), false);
        assert!(lease.retain(true)); // Before startForegroundService returns.
        drop(activity);
        assert!(lease.retain(true)); // onStartCommand can claim the pending connection.
        assert!(connection.upgrade().is_some());
        assert!(!lease.retain(false)); // The service stopped.
        assert!(connection.upgrade().is_none());
    }

    #[test]
    fn replacement_and_cancellation_release_the_old_connection() {
        let mut lease = Lease::default();
        let first = Arc::new(());
        let second = Arc::new(());
        let old = Arc::downgrade(&first);
        let current = Arc::downgrade(&second);
        lease.offer(Some(&first), true);
        drop(first);
        lease.offer(Some(&second), true);
        drop(second);
        assert!(old.upgrade().is_none());
        assert!(current.upgrade().is_some());
        lease.offer(None, true);
        assert!(!lease.is_held());
        assert!(current.upgrade().is_none());
    }
}
