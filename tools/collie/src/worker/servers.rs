//! One independent Rex connection and catalog per configured server. Only the
//! focused server has terminal streams. Never reuse a command epoch, including
//! after a quick switch back or removing and re-adding the same server.
use super::*;
use crate::server_id::server_of;
use anyhow::ensure;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::watch;

pub(super) fn fresh_epoch() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServerStatus {
    pub id: String,
    pub connection: Connection,
    pub catalog_loaded: bool,
    pub catalog_error: Option<String>,
    pub native_window_ops: bool,
}

struct Server {
    motion: Mutex<motion::Tail>,
    // Record failed enqueue attempts separately from transport failures.
    // No input, targets or per-event log survives the attempt.
    queue_full: Mutex<Option<(std::time::Instant, u32)>>,
    id: String,
    tx: mpsc::Sender<Envelope>,
    shared: Arc<Mutex<Published>>,
    focus: watch::Sender<bool>,
    // Dropping a server must cancel a pending connect or clipboard operation
    // even when a reserved command still holds a sender.
    _shutdown: oneshot::Sender<()>,
    seen: u64,
    seen_epoch: u64,
    sessions: Arc<[Session]>,
}

impl Server {
    fn start(id: &str, source: Source, selected: Option<Target>, active: bool, wake: Wake) -> Self {
        let (tx, rx) = mpsc::channel(COMMAND_CAPACITY);
        let (focus, changes) = watch::channel(active);
        let (shutdown, mut stopped) = oneshot::channel();
        let shared = Arc::new(Mutex::new(Published {
            snapshot: Snapshot {
                selected,
                connection_epoch: fresh_epoch(),
                ..Snapshot::default()
            },
            ..Published::default()
        }));
        let output = shared.clone();
        let server = id.to_owned();
        std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => run_local(&rt, async {
                    tokio::select! {
                        biased;
                        _ = &mut stopped => {},
                        _ = run(source, rx, output, wake, &server, changes) => {},
                    }
                }),
                Err(e) => {
                    let mut value = output.lock().unwrap();
                    value.snapshot.connection = Connection::Offline(e.to_string());
                    value.changed(Change::Full);
                    drop(value);
                    wake();
                }
            }
        });
        Self {
            id: id.into(),
            tx,
            motion: Mutex::default(),
            queue_full: Mutex::default(),
            shared,
            focus,
            _shutdown: shutdown,
            seen: 0,
            seen_epoch: 0,
            sessions: Arc::default(),
        }
    }

    fn status(&self) -> ServerStatus {
        let value = self.shared.lock().unwrap();
        ServerStatus {
            id: self.id.clone(),
            connection: value.snapshot.connection.clone(),
            catalog_loaded: value.snapshot.catalog_loaded,
            native_window_ops: value.snapshot.native_window_ops,
            catalog_error: value.snapshot.catalog_error.clone(),
        }
    }

    fn epoch(&self) -> u64 {
        self.shared.lock().unwrap().snapshot.connection_epoch
    }

    fn set_focus(&self, active: bool, selection: Option<(Target, u64)>) {
        let mut value = self.shared.lock().unwrap();
        let snapshot = &mut value.snapshot;
        snapshot.clear_views();
        snapshot.connection_epoch = fresh_epoch();
        if let Some((target, ack)) = selection {
            snapshot.selected = Some(target);
            snapshot.selection_ack = ack;
        }
        value.changed(Change::Full);
        self.focus.send_replace(active);
    }

    fn send(&self, epoch: u64, command: Command) -> Result<()> {
        let mut tail = self.motion.lock().unwrap();
        let Some(command) = tail.enqueue(epoch, command) else {
            return Ok(());
        };
        self.tx
            .try_send(Envelope { epoch, command })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => {
                    let mut last = self.queue_full.lock().unwrap();
                    let count = last.map_or(1, |(_, count)| count.saturating_add(1));
                    *last = Some((std::time::Instant::now(), count));
                    anyhow::anyhow!(
                        "Action was not sent. Collie’s queue is full. Try again in a moment."
                    )
                }
                mpsc::error::TrySendError::Closed(_) => {
                    anyhow::anyhow!("Action was not sent. Reconnect to Rex and try again.")
                }
            })
    }
}

#[derive(Default)]
struct Servers {
    entries: Vec<Server>,
    active: String,
    restored: Option<Target>,
    revision: u64,
    last_full_revision: u64,
    sessions: Arc<[Session]>,
    membership_changed: bool,
}

impl Servers {
    fn find(&self, id: &str) -> Result<&Server> {
        self.entries
            .iter()
            .find(|s| s.id == id)
            .context("This Rex server is disconnected.")
    }

    fn focus(&mut self, id: &str, selection: Option<(Target, u64)>) -> Result<()> {
        let next = self.find(id)?;
        if self.active != id {
            if let Ok(previous) = self.find(&self.active) {
                previous.set_focus(false, None);
            }
            next.set_focus(true, selection);
            self.active = id.to_owned();
            self.restored = None;
        }
        Ok(())
    }

    fn update(&mut self, last: u64) -> Option<Update> {
        let mut catalog_changed = std::mem::take(&mut self.membership_changed);
        let mut full = catalog_changed;
        let mut changed = full;
        let mut active = None;
        for server in &mut self.entries {
            let value = server.shared.lock().unwrap();
            if value.revision != server.seen {
                changed = true;
                full |= value.last_full_revision > server.seen;
                server.seen = value.revision;
                server.seen_epoch = value.snapshot.connection_epoch;
                if !Arc::ptr_eq(&value.snapshot.sessions, &server.sessions) {
                    server.sessions = value.snapshot.sessions.clone();
                    catalog_changed = true;
                }
            }
            if server.id == self.active {
                active = Some(value);
            }
        }
        if changed {
            self.revision += 1;
            if full {
                self.last_full_revision = self.revision;
            }
        }
        if self.revision == last {
            return None;
        }
        let mut snapshot = active
            .map(|value| value.snapshot.clone())
            .unwrap_or_else(|| Snapshot {
                connection: Connection::Offline("No active Rex server.".into()),
                ..Snapshot::default()
            });
        if catalog_changed {
            self.sessions = match self.entries.as_slice() {
                [only] if only.id.is_empty() => only.sessions.clone(),
                entries => {
                    let mut all = Vec::new();
                    for server in entries {
                        let start = all.len();
                        all.extend_from_slice(&server.sessions);
                        routing::tag_sessions(&server.id, &mut all[start..]);
                    }
                    all.into()
                }
            };
        }
        snapshot.sessions = self.sessions.clone();
        routing::tag_views(&self.active, &mut snapshot);
        Some(Update {
            revision: self.revision,
            only_terminal_output: self.last_full_revision <= last,
            snapshot,
        })
    }
}

pub struct Worker {
    wake: Wake,
    servers: Mutex<Servers>,
}

impl Worker {
    pub fn empty(wake: impl Fn() + Send + Sync + 'static, selected: Option<Target>) -> Self {
        let active = selected
            .as_ref()
            .map(|s| server_of(&s.session))
            .unwrap_or_default()
            .to_owned();
        Self {
            wake: Arc::new(wake),
            servers: Mutex::new(Servers {
                active,
                restored: selected,
                membership_changed: true,
                ..Servers::default()
            }),
        }
    }

    pub fn start(socket: String, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::start_for(socket, None, wake)
    }

    pub fn start_for(
        socket: String,
        selected: Option<Target>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let worker = Self::empty(wake, selected);
        worker
            .add(Source::Unix(socket), "", None)
            .expect("initial Rex server");
        worker
    }

    pub fn add_unix(&self, id: &str, socket: String, selected: Option<Target>) -> Result<()> {
        self.add(Source::Unix(socket), id, selected)
    }

    #[cfg(feature = "android-client")]
    pub(crate) fn attach_ssh(
        &self,
        id: &str,
        profile: crate::android_ssh::SshProfile,
        identity: crate::android_ssh::Identity,
    ) -> Result<watch::Receiver<Arc<[Session]>>> {
        self.add(Source::Ssh(profile, identity), id, None)?;
        self.alert_catalog_for(id).context("Rex server was disconnected")
    }

    fn add(&self, source: Source, id: &str, mut selected: Option<Target>) -> Result<()> {
        let mut pool = self.servers.lock().unwrap();
        ensure!(!id.contains('~'), "Invalid Rex server ID.");
        ensure!(
            pool.find(id).is_err(),
            "This Rex server is already connected."
        );
        if let Some(target) = &mut selected {
            routing::strip_target(id, target)?;
        }
        if pool.entries.is_empty() && pool.restored.is_none() {
            pool.active = id.into();
        }
        let active = id == pool.active;
        if active
            && let Some(mut restored) = pool.restored.take()
            && routing::strip_target(id, &mut restored).is_ok()
        {
            selected = Some(restored);
        }
        pool.entries.push(Server::start(
            id,
            source,
            selected,
            active,
            self.wake.clone(),
        ));
        pool.membership_changed = true;
        drop(pool);
        (self.wake)();
        Ok(())
    }

    pub fn remove_server(&self, id: &str) -> Result<()> {
        let mut pool = self.servers.lock().unwrap();
        let index = pool
            .entries
            .iter()
            .position(|s| s.id == id)
            .context("This Rex server is disconnected.")?;
        pool.entries.remove(index);
        if pool.active == id {
            pool.active = if let Some(next) = pool.entries.first() {
                next.set_focus(true, None);
                next.id.clone()
            } else {
                String::new()
            };
        }
        pool.membership_changed = true;
        drop(pool);
        (self.wake)();
        Ok(())
    }

    pub fn focus_server(&self, id: &str) -> Result<()> {
        self.servers.lock().unwrap().focus(id, None)?;
        (self.wake)();
        Ok(())
    }

    pub fn retry_server(&self, id: &str) -> Result<()> {
        let pool = self.servers.lock().unwrap();
        pool.find(id)?.shared.lock().unwrap().retry.notify_waiters();
        Ok(())
    }

    pub fn reconnect_server(&self, id: &str) -> Result<()> {
        let pool = self.servers.lock().unwrap();
        let server = pool.find(id)?;
        server.send(server.epoch(), Command::Reconnect)
    }

    pub fn active_server(&self) -> String {
        self.servers.lock().unwrap().active.clone()
    }

    pub fn server_status(&self, id: &str) -> Option<ServerStatus> {
        self.servers
            .lock()
            .unwrap()
            .find(id)
            .ok()
            .map(Server::status)
    }

    pub fn last_drop(&self, id: &str) -> Option<(&'static str, Duration, u32)> {
        let pool = self.servers.lock().unwrap();
        let server = pool.find(id).ok()?;
        let (at, reason, count) = server.shared.lock().unwrap().last_drop?;
        Some((reason, at.elapsed(), count))
    }

    pub fn last_queue_full(&self, id: &str) -> Option<(Duration, u32)> {
        let pool = self.servers.lock().unwrap();
        let server = pool.find(id).ok()?;
        let (at, count) = (*server.queue_full.lock().unwrap())?;
        Some((at.elapsed(), count))
    }

    pub fn server_statuses(&self) -> Vec<ServerStatus> {
        self.servers
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(Server::status)
            .collect()
    }

    // The Android service consumes raw IDs with a separate server identity.
    #[cfg(feature = "android-client")]
    pub(crate) fn alert_catalog_for(&self, id: &str) -> Option<watch::Receiver<Arc<[Session]>>> {
        let pool = self.servers.lock().unwrap();
        Some(
            pool.find(id)
                .ok()?
                .shared
                .lock()
                .unwrap()
                .alert_catalog
                .subscribe(),
        )
    }

    pub fn send(&self, command: Command) -> Result<()> {
        self.route(None, command)
    }

    pub fn send_for(&self, epoch: u64, command: Command) -> Result<()> {
        self.route(Some(epoch), command)
    }

    fn route(&self, epoch: Option<u64>, mut command: Command) -> Result<()> {
        let mut pool = self.servers.lock().unwrap();
        let current = pool.find(&pool.active).ok();
        let live = current.map_or(0, Server::epoch);
        let epoch = epoch.unwrap_or(live);
        if let Command::Select(target, ack) = &mut command {
            let id = server_of(&target.session).to_owned();
            if id != pool.active {
                ensure!(epoch == live, "The active Rex server changed. Try again.");
                routing::strip_target(&id, target)?;
                pool.focus(&id, Some((target.clone(), *ack)))?;
                drop(pool);
                (self.wake)();
                return Ok(());
            }
        }
        // Sidebar actions may intentionally address another server without
        // moving keyboard focus. Bind them to both the caller's visit and
        // the catalog incarnation the user actually saw.
        if let Some(owner) = routing::catalog_owner(&command)
            && (owner != pool.active || matches!(command, Command::TransferWindow { .. }))
        {
            ensure!(epoch == live, "The active Rex server changed. Try again.");
            let server = pool.find(owner)?;
            let owner_epoch = {
                let value = server.shared.lock().unwrap();
                let state = &value.snapshot;
                ensure!(
                    state.connection_epoch == server.seen_epoch
                        && matches!(state.connection, Connection::Online(_))
                        && state.catalog_loaded
                        && state.catalog_error.is_none(),
                    "Wait for this server to reconnect before changing the workspace."
                );
                ensure!(
                    !matches!(
                        command,
                        Command::CloseWithUndo(_) | Command::TransferWindow { .. }
                    ) || state.native_window_ops,
                    "This Rex server does not support this window action."
                );
                state.connection_epoch
            };
            if let Command::SetLabel { epoch: visit, .. } = &mut command {
                ensure!(*visit == epoch, "The workspace changed. Try again.");
                *visit = owner_epoch;
            }
            routing::localize(&server.id, &mut command)?;
            return server.send(owner_epoch, command);
        }
        let server = current.context("No active Rex server.")?;
        routing::localize(&server.id, &mut command)?;
        server.send(epoch, command)
    }

    pub fn reserve_for(&self, epoch: u64) -> Option<ReservedCommand> {
        let pool = self.servers.lock().unwrap();
        let server = pool.find(&pool.active).ok()?;
        if epoch != server.epoch() {
            return None;
        }
        let slot = server.tx.clone().try_reserve_owned().ok()?;
        *server.motion.lock().unwrap() = motion::Tail::default();
        Some(ReservedCommand {
            epoch,
            slot,
            server: server.id.clone(),
        })
    }

    pub fn accepting_commands(&self) -> bool {
        let pool = self.servers.lock().unwrap();
        pool.find(&pool.active).is_ok_and(|s| !s.tx.is_closed())
    }

    pub fn snapshot(&self, last: u64) -> Option<(u64, Snapshot)> {
        self.next_update(last)
            .map(|update| (update.revision, update.snapshot))
    }

    pub fn next_update(&self, last: u64) -> Option<Update> {
        self.servers.lock().unwrap().update(last)
    }
}

#[cfg(all(test, feature = "client"))]
mod live;

#[cfg(all(test, feature = "android-client", not(target_os = "android")))]
#[test]
fn ssh_alerts_reuse_attached_rex() -> Result<()> {
    use crate::android_ssh::{Identity, SshProfile};
    let worker = Worker::empty(|| {}, None);
    let identity = Identity::generate()?;
    let profile = SshProfile {
        host: "127.0.0.1".into(),
        port: 0,
        user: "fixture".into(),
        socket: "/unused".into(),
        fingerprint: String::new(),
    };
    for id in ["", "other"] {
        let catalog = worker.attach_ssh(id, profile.clone(), identity.clone())?;
        // HQ retries must subscribe to the original Rex catalog, even when repeated.
        for _ in 0..2 {
            let retry = worker.alert_catalog_for(id).context("Missing alert catalog")?;
            assert!(catalog.same_channel(&retry));
        }
        assert!(worker.attach_ssh(id, profile.clone(), identity.clone()).is_err());
    }
    assert_eq!(worker.server_statuses().len(), 2);
    worker.remove_server("other")?;
    assert!(worker.alert_catalog_for("other").is_none());
    assert!(worker.alert_catalog_for("").is_some());
    Ok(())
}
