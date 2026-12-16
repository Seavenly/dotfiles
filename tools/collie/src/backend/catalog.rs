//! One read-only Rex connection. Its event stream and snapshot never move
//! independently, even when a read is cancelled or a server reconnects.
use super::{Backend, Session};
use crate::protocol::CatalogEvents;
use anyhow::Result;
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// Initial attach, explicit request, or resume.
    Workspace,
    /// Foreground timer on any client.
    Poll,
    /// Background alerts only. Never publish this as layout or selection.
    Alerts,
}

struct Snapshot {
    alerts_only: bool,
    refreshed: Instant,
    sessions: Arc<[Session]>,
}

impl Snapshot {
    fn reusable(&self, read: Read, listed: &[Session], max_age: Duration) -> bool {
        read != Read::Workspace
            && self.alerts_only == (read == Read::Alerts)
            && self.refreshed.elapsed() < max_age
            && self.sessions.len() == listed.len()
            && self
                .sessions
                .iter()
                .zip(listed)
                .all(|(old, new)| old.session_id == new.session_id && old.label == new.label)
    }

    // Never extend the full-refresh deadline here. Other rows could have
    // changed silently while one terminal was active.
    async fn update(
        &mut self,
        backend: &mut Backend,
        listed: &[Session],
        events: CatalogEvents,
    ) -> Result<bool> {
        let dirty = match events {
            CatalogEvents::Quiet => return Ok(true),
            CatalogEvents::Other => return Ok(false),
            CatalogEvents::Terminals(dirty) => dirty,
        };
        let has_terminal = |s: &Session, (session, block): &(String, String)| {
            s.session_id == *session
                && s.blocks
                    .iter()
                    .any(|b| b.terminal() && b.block_id == *block)
        };
        let mut indices = Vec::new();
        for target in &dirty {
            let Some(index) = self.sessions.iter().position(|s| has_terminal(s, target)) else {
                return Ok(false);
            };
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
        // All sessions in a reusable snapshot are attached. Passing only a
        // subset to read_listed would forget the other attachments.
        let subset = indices.iter().map(|&i| listed[i].clone()).collect();
        let details = backend.read_details(subset, !self.alerts_only).await?;
        // A terminal may disappear between list and details. Validate the
        // entire batch before publishing any replacement.
        if details.len() != indices.len()
            || details
                .iter()
                .zip(&indices)
                .any(|(s, &i)| s.session_id != listed[i].session_id)
            || details
                .iter()
                .flat_map(|s| &s.blocks)
                .any(|b| !b.warning.is_empty())
            || dirty
                .iter()
                .any(|target| !details.iter().any(|s| has_terminal(s, target)))
        {
            return Ok(false);
        }
        let sessions = Arc::make_mut(&mut self.sessions);
        for (index, session) in indices.into_iter().zip(details) {
            sessions[index] = session;
        }
        Ok(true)
    }
}

pub struct Reader {
    backend: Backend,
    last: Option<Snapshot>,
}

impl Reader {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            last: None,
        }
    }

    pub async fn read(&mut self, read: Read) -> Result<Arc<[Session]>> {
        // A failed or interrupted read must not leave a reusable result.
        let previous = self.last.take();
        let listed = self.backend.list_sessions().await?;
        // session.attach supplies events for each known session, including
        // ownership and program status. session.list covers new sessions and
        // drains earlier events on the same ordered socket. Take the events
        // BEFORE reading details so a racing event dirties the next pass.
        let changed = self.backend.control.take_events();
        // Bound the age even without events (e.g. the fallback process cwd).
        let max_age = crate::polling::current().catalog() * 5;
        let alerts_only = read == Read::Alerts;
        if let Some(mut snapshot) = previous
            && snapshot.reusable(read, &listed, max_age)
            && snapshot.update(&mut self.backend, &listed, changed).await?
        {
            let sessions = snapshot.sessions.clone();
            self.last = Some(snapshot);
            return Ok(sessions);
        }
        let sessions: Arc<[Session]> = self.backend.read_listed(listed, !alerts_only).await?.into();
        if self.backend.control.api_revision >= 24
            && sessions
                .iter()
                .flat_map(|s| &s.blocks)
                .all(|b| b.warning.is_empty())
        {
            self.last = Some(Snapshot {
                alerts_only,
                refreshed: Instant::now(),
                sessions: sessions.clone(),
            });
        }
        Ok(sessions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(session: &str) -> Session {
        Session {
            session_id: session.to_owned(),
            label: "Same label".into(),
            blocks: vec![],
            windows: vec![],
            layout_revision: 0,
        }
    }

    #[test]
    fn reuse_respects_scope_identity_order_labels_and_age() {
        let a = sample("a");
        let b = sample("b");
        let listed = [a.clone(), b.clone()];
        let snapshot = Snapshot {
            alerts_only: false,
            refreshed: Instant::now(),
            sessions: Arc::from(listed.clone()),
        };
        let age = Duration::from_secs(10);
        assert!(snapshot.reusable(Read::Poll, &listed, age));
        assert!(!snapshot.reusable(Read::Workspace, &listed, age));
        assert!(!snapshot.reusable(Read::Alerts, &listed, age));
        assert!(!snapshot.reusable(Read::Poll, &listed, Duration::ZERO));
        assert!(!snapshot.reusable(Read::Poll, &listed[..1], age));
        assert!(!snapshot.reusable(Read::Poll, &[b.clone(), a.clone()], age));
        assert!(!snapshot.reusable(Read::Poll, &[sample("c"), b.clone()], age));
        let mut renamed = a;
        renamed.label = "Renamed".into();
        assert!(!snapshot.reusable(Read::Poll, &[renamed, b], age));
        let alerts = Snapshot {
            alerts_only: true,
            ..snapshot
        };
        assert!(alerts.reusable(Read::Alerts, &listed, age));
        assert!(!alerts.reusable(Read::Poll, &listed, age));
    }
}

#[cfg(all(test, feature = "client"))]
mod live;
