use crate::protocol::{API_REVISION, Control, Endpoint, request_status, target_missing};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::{Instant, timeout_at};

pub mod catalog;
mod window;
pub use window::{Axis, Layout, Split, SplitBoundary, Window};

const TERMINAL: &str = "com.superlogical.terminal";
pub(crate) const MAX_SCROLL_BATCH: usize = 24;
const MAX_SNAPSHOT: usize = 4 * 1024 * 1024;
// Rex 1.0.1 is the first stable build on which we verify keyed creation.
const KEYED_CREATION_REVISION: u64 = 31;
const CREATION_REPLAY_WINDOW: Duration = Duration::from_secs(3);
static CREATION_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub enum PanePlacement {
    Float,
    Beside(String),
    Dock {
        anchor: String,
        axis: Axis,
        after: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Session {
    pub session_id: String,
    pub label: String,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub windows: Vec<Window>,
    #[serde(default)]
    pub layout_revision: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Block {
    pub block_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub creator_name: String,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub statuses: Vec<ProgramStatus>,
    #[serde(default)]
    pub warning: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ProgramStatus {
    pub state: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub effective_app: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub msg: String,
    pub progress: Option<u8>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl ProgramStatus {
    pub fn application(&self) -> &str {
        if self.effective_app.is_empty() {
            &self.app
        } else {
            &self.effective_app
        }
    }
}

impl Block {
    pub fn terminal(&self) -> bool {
        self.creator_name == TERMINAL
    }
    pub fn display_name(&self) -> &str {
        if self.title.is_empty() {
            &self.label
        } else {
            &self.title
        }
    }
    pub fn activity(&self) -> &str {
        self.activity_matching(|_| true)
    }

    pub fn activity_matching(&self, accept: impl Fn(&ProgramStatus) -> bool) -> &str {
        // Attention takes priority; never imply an uninstrumented shell is a working agent.
        ["error", "blocked", "working", "done", "idle"]
            .into_iter()
            .find(|state| self.statuses.iter().any(|s| s.state == *state && accept(s)))
            .unwrap_or("unreported")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
pub struct Target {
    pub session: String,
    pub block: String,
}

#[derive(Clone, Debug)]
pub enum LabelTarget {
    Session(String),
    Window { session: String, window: String },
    Block(Target),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub target: Target,
    pub columns: u16,
    pub rows: u16,
    pub vt: String,
}

impl Frame {
    pub fn parse(&self) -> vt100::Parser {
        let mut parser = vt100::Parser::new(self.rows, self.columns, 0);
        parser.process(self.vt.as_bytes());
        parser
    }
}

pub struct Backend {
    pub control: Control,
    endpoint: Endpoint,
    attached: HashSet<String>,
    owned: Option<Target>,
}

impl Backend {
    pub async fn connect(path: &str) -> Result<Self> {
        Self::connect_endpoint(&Endpoint::Unix(path.to_owned())).await
    }

    pub(crate) async fn connect_endpoint(endpoint: &Endpoint) -> Result<Self> {
        Ok(Self::with_control(
            endpoint,
            Control::connect_endpoint(endpoint, API_REVISION).await?,
        ))
    }

    pub(crate) async fn connect_reader(endpoint: &Endpoint) -> Result<Self> {
        Ok(Self::with_control(
            endpoint,
            Control::handshake(endpoint, API_REVISION).await?,
        ))
    }

    pub(crate) async fn connect_for_shell_creation(endpoint: &Endpoint) -> Result<Self> {
        let control = Control::connect_endpoint(endpoint, KEYED_CREATION_REVISION).await?;
        Ok(Self::with_control(endpoint, control))
    }

    fn with_control(endpoint: &Endpoint, control: Control) -> Self {
        Self {
            control,
            endpoint: endpoint.clone(),
            attached: HashSet::new(),
            owned: None,
        }
    }

    pub async fn attach(&mut self, session: &str) -> Result<()> {
        if !self.attached.contains(session) {
            self.control
                .call("session.attach", json!({"session_id":session}))
                .await?;
            self.attached.insert(session.to_owned());
        }
        Ok(())
    }

    async fn server_instance(&mut self) -> Result<String> {
        let status = self.control.call("server.status", json!({})).await?;
        status["instance_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .context("Missing Rex server instance ID")
    }

    async fn create_layout(&mut self, method: &str, mut payload: Value) -> Result<Value> {
        if self.control.api_revision < KEYED_CREATION_REVISION {
            return self.control.call(method, payload).await;
        }

        let session = payload["session_id"].as_str().map(str::to_owned);
        let instance = self.server_instance().await?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let sequence = CREATION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        payload["idempotency_key"] = json!(format!(
            "collie-{}-{timestamp:x}-{sequence:x}",
            std::process::id()
        ));

        let deadline = Instant::now() + CREATION_REPLAY_WINDOW;
        let error = match self.control.call(method, payload.clone()).await {
            Ok(reply) => return Ok(reply),
            Err(error) if self.control.ensure_usable().is_err() && Instant::now() < deadline => {
                error
            }
            Err(error) => return Err(error),
        };
        // A dead connection can mean Rex already created the layout. Only replay a fresh
        // request on the same server instance, where its key is still meaningful.
        let reconnect = timeout_at(deadline, async {
            let mut backend = Self::connect_for_shell_creation(&self.endpoint).await?;
            ensure!(
                backend.control.api_revision >= KEYED_CREATION_REVISION
                    && backend.server_instance().await? == instance,
                "The Rex server changed while opening the terminal"
            );
            if let Some(session) = session {
                backend.attach(&session).await?;
            }
            Ok::<_, anyhow::Error>(backend)
        })
        .await;
        let Ok(Ok(mut backend)) = reconnect else {
            return Err(error);
        };
        let result = backend.control.call(method, payload).await;
        *self = backend;
        result
    }

    pub async fn terminal_call(&mut self, t: &Target, method: &str, args: Value) -> Result<Value> {
        self.control
            .call(
                &format!("{TERMINAL}.{method}"),
                json!({"session_id":t.session, "block_id":t.block, "args":args}),
            )
            .await
    }

    pub async fn catalog(&mut self) -> Result<Vec<Session>> {
        self.read_catalog(true).await
    }

    /// The Android alert service needs status and display names only. The
    /// resulting sessions have no window layout or working-directory data.
    pub async fn alert_catalog(&mut self) -> Result<Vec<Session>> {
        self.read_catalog(false).await
    }

    async fn read_catalog(&mut self, include_workspace: bool) -> Result<Vec<Session>> {
        let listed = self.list_sessions().await?;
        self.read_listed(listed, include_workspace).await
    }

    async fn list_sessions(&mut self) -> Result<Vec<Session>> {
        let mut reply = self.control.call("session.list", json!({})).await?;
        let listed: Option<Vec<Session>> =
            serde_json::from_value(reply["sessions"].take()).context("Invalid session list")?;
        Ok(listed.unwrap_or_default())
    }

    async fn read_listed(
        &mut self,
        listed: Vec<Session>,
        include_workspace: bool,
    ) -> Result<Vec<Session>> {
        let visible: HashSet<_> = listed
            .iter()
            .map(|session| session.session_id.as_str())
            .collect();
        self.attached.retain(|id| visible.contains(id.as_str()));
        let new: Vec<_> = listed
            .iter()
            .filter(|session| !self.attached.contains(&session.session_id))
            .map(|session| &session.session_id)
            .collect();
        let replies = self
            .control
            .independent_batch(
                new.iter()
                    .map(|id| ("session.attach", json!({"session_id":id})))
                    .collect(),
            )
            .await?;
        for (id, reply) in new.into_iter().zip(replies) {
            match reply {
                Ok(_) => {
                    self.attached.insert(id.clone());
                }
                Err(error) if target_missing(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let listed: Vec<_> = listed
            .into_iter()
            .filter(|session| self.attached.contains(&session.session_id))
            .collect();
        self.read_details(listed, include_workspace).await
    }

    async fn read_details(
        &mut self,
        listed: Vec<Session>,
        include_workspace: bool,
    ) -> Result<Vec<Session>> {
        let replies = self
            .control
            .independent_batch(
                listed
                    .iter()
                    .flat_map(|session| {
                        let address = json!({"session_id":session.session_id});
                        std::iter::once(("session.list_blocks", address.clone()))
                            .chain(include_workspace.then_some(("session.view", address)))
                    })
                    .collect(),
            )
            .await?;
        let mut sessions = Vec::with_capacity(listed.len());
        let mut replies = replies.into_iter();
        for mut session in listed {
            let blocks = replies.next().expect("Rex session blocks reply");
            let view = include_workspace.then(|| replies.next().expect("Rex session layout reply"));
            let reply = match blocks {
                Ok(reply) => reply,
                Err(error) if target_missing(&error) => {
                    self.attached.remove(&session.session_id);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let blocks: Option<Vec<Block>> =
                serde_json::from_value(reply["blocks"].clone()).context("Invalid block list")?;
            session.blocks = blocks.unwrap_or_default();
            match view {
                None => {}
                Some(Ok(mut layout)) => {
                    session.layout_revision = layout["revision"].as_u64().unwrap_or_default();
                    session.windows = window_layout(&mut layout)?;
                }
                Some(Err(error)) if target_missing(&error) => {
                    self.attached.remove(&session.session_id);
                    continue;
                }
                Some(Err(error)) => return Err(error),
            }
            sessions.push(session);
        }
        self.read_terminal_metadata(&mut sessions, include_workspace)
            .await?;
        Ok(sessions)
    }

    async fn read_terminal_metadata(
        &mut self,
        sessions: &mut [Session],
        include_workspace: bool,
    ) -> Result<()> {
        let terminals: Vec<_> = sessions
            .iter_mut()
            .flat_map(|session| {
                let id = session.session_id.as_str();
                session
                    .blocks
                    .iter_mut()
                    .filter(|block| block.terminal())
                    .map(move |block| (id, block))
            })
            .collect();
        let mut replies = self
            .control
            .independent_batch(
                terminals
                    .iter()
                    .flat_map(|(session, block)| {
                        let payload = terminal_payload(session, &block.block_id);
                        [
                            ("com.superlogical.terminal.program_status", payload.clone()),
                            ("com.superlogical.terminal.title", payload.clone()),
                        ]
                        .into_iter()
                        .chain(
                            include_workspace.then_some(("com.superlogical.terminal.pwd", payload)),
                        )
                    })
                    .collect(),
            )
            .await?
            .into_iter();
        let mut missing_paths = Vec::new();
        for (session, block) in terminals {
            let status = replies.next().expect("Terminal status reply");
            let title = replies.next().expect("Terminal title reply");
            let pwd = include_workspace.then(|| replies.next().expect("Terminal directory reply"));
            let result: Result<()> = (|| {
                block.statuses = serde_json::from_value(status?["records"].take())?;
                block.title = title?["title"].as_str().unwrap_or_default().to_owned();
                if let Some(pwd) = pwd {
                    block.cwd = pwd?["pwd"].as_str().unwrap_or_default().to_owned();
                }
                Ok(())
            })();
            if let Err(error) = result {
                block.warning = error.to_string();
            }
            if include_workspace && block.cwd.is_empty() {
                missing_paths.push((session, block));
            }
        }
        if missing_paths.is_empty() {
            return Ok(());
        }
        let processes = self
            .control
            .independent_batch(
                missing_paths
                    .iter()
                    .map(|(session, block)| {
                        (
                            "com.superlogical.terminal.process",
                            terminal_payload(session, &block.block_id),
                        )
                    })
                    .collect(),
            )
            .await?;
        for ((_, block), process) in missing_paths.into_iter().zip(processes) {
            block.cwd = process
                .ok()
                .and_then(|reply| reported_process_directory(&reply))
                .unwrap_or_default();
        }
        Ok(())
    }

    pub async fn capture(&mut self, target: &Target) -> Result<Frame> {
        let size = self.terminal_call(target, "size", json!({})).await?;
        let columns = size["columns"]
            .as_u64()
            .context("Missing terminal columns")?;
        let rows = size["rows"].as_u64().context("Missing terminal rows")?;
        ensure!(
            (1..=500).contains(&columns) && (1..=250).contains(&rows),
            "Terminal size must be between 1 × 1 and 500 × 250"
        );
        let reply = self
            .terminal_call(
                target,
                "format",
                json!({
                    "format":"vt", "extra_cursor":true, "extra_modes":true, "extra_style":true,
                    "extra_palette":true, "max_bytes":131072
                }),
            )
            .await?;
        let mut vt = reply["content"]
            .as_str()
            .context("Missing terminal content")?
            .to_owned();
        if let Some(id) = reply["id"].as_u64() {
            loop {
                ensure!(
                    vt.len() < MAX_SNAPSHOT,
                    "Terminal snapshot exceeds Collie’s 4 MiB limit"
                );
                let chunk = self
                    .terminal_call(
                        target,
                        "blob_read",
                        json!({"id":id, "offset":vt.len(), "max_bytes":131072}),
                    )
                    .await?;
                let data = chunk["data"].as_str().context("Missing snapshot chunk")?;
                ensure!(
                    !data.is_empty() || chunk["eof"] == true,
                    "Snapshot made no progress"
                );
                vt.push_str(data);
                ensure!(
                    vt.len() <= MAX_SNAPSHOT,
                    "Terminal snapshot exceeds Collie’s 4 MiB limit"
                );
                if chunk["eof"] == true {
                    break;
                }
            }
        }
        Ok(Frame {
            target: target.clone(),
            columns: columns as u16,
            rows: rows as u16,
            vt,
        })
    }

    pub async fn event(&mut self, target: &Target, event: Value) -> Result<()> {
        self.attach(&target.session).await?;
        self.control
            .call(
                "block.event",
                json!({"session_id":target.session, "block_id":target.block, "event":event}),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn wheel_notches(
        &mut self,
        target: &Target,
        cell: (u16, u16),
        lines: isize,
    ) -> Result<()> {
        self.attach(&target.session).await?;
        let payload = json!({
            "session_id": target.session,
            "block_id": target.block,
            "event": {"type": "wheel", "payload": {
                "x": cell.0, "y": cell.1, "delta_x": 0, "delta_y": lines.signum(),
            }},
        });
        // Rex reports one mouse wheel notch to the program per event. These
        // events are identical, so their replies can share one transport round trip.
        let events = (0..lines.unsigned_abs().min(MAX_SCROLL_BATCH))
            .map(|_| ("block.event", payload.clone()))
            .collect();
        for result in self.control.independent_batch(events).await? {
            result?;
        }
        Ok(())
    }

    pub async fn resize(&mut self, target: &Target, columns: u16, rows: u16) -> Result<()> {
        self.attach(&target.session).await?;
        if self.owned.as_ref() != Some(target) {
            ensure!(
                self.claim(target, "take").await?,
                "Rex did not transfer terminal size"
            );
        }
        self.resize_owned(target, columns, rows).await
    }

    pub async fn request_size(&mut self, target: &Target, cols: u16, rows: u16) -> Result<bool> {
        self.attach(&target.session).await?;
        if !self.claim(target, "request").await? {
            return Ok(false);
        }
        self.resize_owned(target, cols, rows).await?;
        Ok(true)
    }

    pub async fn take_size(&mut self, target: &Target, cols: u16, rows: u16) -> Result<()> {
        self.attach(&target.session).await?;
        ensure!(
            self.claim(target, "take").await?,
            "Rex did not transfer terminal size"
        );
        self.resize_owned(target, cols, rows).await
    }

    async fn claim(&mut self, target: &Target, mode: &str) -> Result<bool> {
        if self.owned.as_ref() != Some(target) {
            self.release().await?;
        }
        let claims = self
            .control
            .call(
                "session.own_block",
                json!({
                    "session_id": target.session, "block_ids": [target.block], "mode": mode,
                }),
            )
            .await?;
        let owner = claims["blocks"]
            .as_array()
            .and_then(|blocks| {
                blocks
                    .iter()
                    .find(|block| block["block_id"].as_str() == Some(&target.block))
            })
            .context("Rex omitted the terminal size claim")?;
        self.owned = Some(target.clone());
        if owner["owner"].as_str() == Some(&self.control.client_id) {
            return Ok(true);
        }
        // A non-stealing request registers a queued claim even when another client owns it.
        self.release().await?;
        Ok(false)
    }

    async fn resize_owned(&mut self, target: &Target, columns: u16, rows: u16) -> Result<()> {
        self.terminal_call(
            target,
            "resize",
            json!({"columns":columns.clamp(20,500),"rows":rows.clamp(4,250)}),
        )
        .await?;
        Ok(())
    }

    pub async fn release(&mut self) -> Result<()> {
        if let Some(old) = self.owned.take()
            && let Err(error) = self
                .control
                .call(
                    "session.disown_block",
                    json!({"session_id":old.session,"block_ids":[old.block]}),
                )
                .await
            && !target_missing(&error)
        {
            // Rex can reject disowning a block already removed from its session with 400.
            // Confirm the removal before treating the failed release as complete.
            if !request_status(&error, 400) || self.block_exists(&old).await? {
                return Err(error);
            }
        }
        Ok(())
    }

    async fn block_exists(&mut self, target: &Target) -> Result<bool> {
        let result = self
            .control
            .call("session.list_blocks", json!({"session_id":target.session}))
            .await;
        match result {
            Ok(reply) => {
                let blocks: Option<Vec<Block>> = serde_json::from_value(reply["blocks"].clone())?;
                Ok(blocks.is_some_and(|blocks| blocks.iter().any(|b| b.block_id == target.block)))
            }
            Err(error) if target_missing(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn create_session(&mut self, label: Option<&str>) -> Result<Target> {
        self.create_session_in(label, None).await
    }

    pub async fn create_session_in(
        &mut self,
        label: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<Target> {
        let reply = self
            .create_layout(
                "session.create",
                json!({
                    "label": label.unwrap_or_default(),
                    "initial_windows": [{"layout": {"block": shell_block(cwd)}}]
                }),
            )
            .await?;
        Ok(Target {
            session: reply["session_id"]
                .as_str()
                .context("Missing created session ID")?
                .to_owned(),
            block: reply["initial_windows"][0]["block_ids"][0]
                .as_str()
                .context("Missing created block ID")?
                .to_owned(),
        })
    }

    pub async fn verify_directory(&mut self, target: &Target, path: &str) -> Result<()> {
        self.attach(&target.session).await?;
        let reply = self
            .terminal_call(target, "list_dir", json!({"path": path, "limit": 1}))
            .await?;
        match reply["status"].as_str() {
            Some("ok") => Ok(()),
            Some("missing" | "not_dir") => {
                anyhow::bail!("That folder does not exist on the Rex host.")
            }
            Some("denied") => anyhow::bail!("Rex could not read that folder."),
            _ => anyhow::bail!("Rex did not report whether the folder is available."),
        }
    }

    pub async fn process_directory(&mut self, target: &Target) -> Result<Option<String>> {
        self.attach(&target.session).await?;
        let reply = self.terminal_call(target, "process", json!({})).await?;
        Ok(reported_process_directory(&reply))
    }

    pub async fn set_label(&mut self, target: &LabelTarget, label: &str) -> Result<()> {
        let (session, method, params) = match target {
            LabelTarget::Session(session) => (
                session,
                "session.set_label",
                json!({"session_id":session, "label":label}),
            ),
            LabelTarget::Window { session, window } => (
                session,
                "session.set_window_label",
                json!({"session_id":session, "window_id":window, "label":label}),
            ),
            LabelTarget::Block(target) => (
                &target.session,
                "session.set_block_label",
                json!({"session_id":target.session, "block_id":target.block, "label":label}),
            ),
        };
        self.attach(session).await?;
        self.control.call(method, params).await?;
        Ok(())
    }

    pub async fn move_session(&mut self, session: &str, neighbor: &str, after: bool) -> Result<()> {
        self.attach(session).await?;
        let ordered;
        let before = if after {
            ordered = self.control.call("session.list", json!({})).await?;
            let mut ids = ordered["sessions"]
                .as_array()
                .context("Rex did not report the shared space order")?
                .iter()
                .filter_map(|entry| entry["session_id"].as_str());
            ensure!(
                ids.by_ref().any(|id| id == neighbor),
                "The neighboring Rex space has closed."
            );
            ids.find(|id| *id != session)
        } else {
            Some(neighbor)
        };
        self.control
            .call(
                "session.move",
                json!({"session_id": session, "before_session_id": before}),
            )
            .await?;
        Ok(())
    }

    pub async fn move_window(
        &mut self,
        session: &str,
        window: &str,
        before: Option<&str>,
    ) -> Result<u64> {
        self.attach(session).await?;
        let response = self
            .control
            .call(
                "session.move_window",
                json!({
                    "session_id":session, "window_id":window, "before_window_id":before,
                }),
            )
            .await?;
        response["revision"]
            .as_u64()
            .context("Rex did not report the updated tab order revision")
    }

    pub async fn new_terminal(&mut self, session: &str) -> Result<Target> {
        self.new_terminal_in(session, None).await
    }

    pub async fn new_terminal_in(&mut self, session: &str, cwd: Option<&str>) -> Result<Target> {
        self.attach(session).await?;
        let reply = self
            .create_layout(
                "session.new_window",
                json!({
                    "session_id": session,
                    "layout": {"block": shell_block(cwd)}
                }),
            )
            .await?;
        Ok(Target {
            session: session.to_owned(),
            block: reply["block_ids"][0]
                .as_str()
                .context("Missing created block ID")?
                .to_owned(),
        })
    }

    pub async fn split_terminal(
        &mut self,
        anchor: &Target,
        axis: Axis,
        cwd: Option<&str>,
    ) -> Result<Target> {
        self.attach(&anchor.session).await?;
        let reply = self
            .create_layout(
                "session.new_split",
                json!({
                    "session_id": anchor.session,
                    "anchor_id": anchor.block,
                    "direction": axis.rpc(),
                    "side": "after",
                    "focus": false,
                    "layout": {"block":shell_block(cwd)},
                }),
            )
            .await?;
        Ok(Target {
            session: anchor.session.clone(),
            block: reply["block_ids"][0]
                .as_str()
                .context("Missing new pane ID")?
                .to_owned(),
        })
    }

    pub async fn resize_split(&mut self, boundary: &SplitBoundary, ratio: f32) -> Result<u64> {
        self.attach(&boundary.session).await?;
        let mut view = self
            .control
            .call("session.view", json!({"session_id":boundary.session}))
            .await?;
        let windows = window_layout(&mut view)?;
        let split = windows
            .iter()
            .flat_map(Window::visible_layouts)
            .find_map(|layout| layout.find_split(&boundary.id))
            .context("The Rex layout changed while resizing this divider.")?;
        ensure!(
            split.direction == boundary.direction
                && split.before.contains(&boundary.before)
                && split.after.contains(&boundary.after),
            "The Rex layout changed while resizing this divider."
        );
        let response = self.control.call("session.resize_pane", json!({
            "session_id":boundary.session, "direction":boundary.direction.rpc(),
            "before_block_id":boundary.before, "after_block_id":boundary.after, "ratio":ratio,
        })).await?;
        response["revision"]
            .as_u64()
            .context("Rex did not report the updated layout revision")
    }

    pub async fn resize_floating(
        &mut self,
        session: &str,
        window: &str,
        layer: &str,
        previous: [f32; 4],
        bounds: [f32; 4],
    ) -> Result<u64> {
        self.attach(session).await?;
        let mut view = self
            .control
            .call("session.view", json!({"session_id": session}))
            .await?;
        let windows = window_layout(&mut view)?;
        let current = windows
            .iter()
            .find(|candidate| candidate.window_id == window)
            .and_then(|window| window.floating().find(|(id, _)| *id == layer));
        ensure!(
            current.is_some_and(|(_, layout)| layout.rect == previous),
            "The Rex floating layer changed while adjusting its bounds."
        );
        self.control
            .call(
                "session.resize_layer",
                json!({"session_id": session, "layer_id": layer, "bounds": bounds}),
            )
            .await?["revision"]
            .as_u64()
            .context("Rex did not report the updated layer revision")
    }

    pub async fn set_floating_minimized(
        &mut self,
        session: &str,
        layer: &str,
        minimized: bool,
    ) -> Result<u64> {
        self.attach(session).await?;
        let response = self
            .control
            .call(
                "session.set_layer_state",
                json!({
                    "session_id": session,
                    "layer_id": layer,
                    "state": if minimized { "minimized" } else { "normal" },
                    "focus": !minimized,
                }),
            )
            .await?;
        response["revision"]
            .as_u64()
            .context("Rex did not report the updated layer revision")
    }

    async fn pane_window(&mut self, target: &Target, window: &str) -> Result<Window> {
        self.attach(&target.session).await?;
        let mut view = self
            .control
            .call("session.view", json!({"session_id": target.session}))
            .await?;
        window_layout(&mut view)?
            .into_iter()
            .find(|current| current.window_id == window)
            .context("The Rex tab changed before moving the pane.")
    }

    pub async fn swap_panes(&mut self, target: &Target, window: &str, other: &str) -> Result<u64> {
        let window = self.pane_window(target, window).await?;
        ensure!(
            target.block != other
                && window.visible_layout_for(&target.block).is_some()
                && window.visible_layout_for(other).is_some(),
            "The selected pane or its neighbor changed before swapping."
        );
        self.control
            .call(
                "session.swap_blocks",
                json!({
                    "session_id": target.session, "block_id": target.block, "other_block_id": other,
                }),
            )
            .await?["revision"]
            .as_u64()
            .context("Rex did not report the updated pane revision")
    }

    pub async fn move_pane(
        &mut self,
        target: &Target,
        window: &str,
        placement: PanePlacement,
    ) -> Result<u64> {
        let window = self.pane_window(target, window).await?;
        let tiled = window.tiled();
        let (method, request) = match placement {
            PanePlacement::Float => {
                ensure!(
                    tiled.is_some_and(
                        |layout| layout.split.is_some() && layout.contains(&target.block)
                    ),
                    "The selected pane no longer has a tiled neighbor."
                );
                (
                    "session.float_block",
                    json!({
                        "session_id": target.session, "block_id": target.block,
                        "bounds": [0.16, 0.14, 0.68, 0.68],
                    }),
                )
            }
            PanePlacement::Beside(anchor) => {
                ensure!(
                    tiled.is_some_and(|layout| layout.contains(&anchor))
                        && window
                            .floating()
                            .any(|(_, layout)| layout.contains(&target.block)),
                    "The selected pane or its tiled neighbor changed before moving it."
                );
                (
                    "session.move_block",
                    tiled_pane_request(target, &anchor, Axis::Horizontal, true),
                )
            }
            PanePlacement::Dock {
                anchor,
                axis,
                after,
            } => {
                ensure!(
                    target.block != anchor
                        && tiled.is_some_and(
                            |layout| layout.contains(&target.block) && layout.contains(&anchor)
                        )
                        && window.floating().next().is_none(),
                    "The tiled pane or its destination changed before docking."
                );
                (
                    "session.move_block",
                    tiled_pane_request(target, &anchor, axis, after),
                )
            }
        };
        self.control.call(method, request).await?["revision"]
            .as_u64()
            .context("Rex did not report the updated pane revision")
    }

    pub async fn close(&mut self, target: &Target) -> Result<()> {
        self.close_terminal(target, false).await
    }

    pub async fn close_terminal(&mut self, target: &Target, undoable: bool) -> Result<()> {
        let result = async {
            self.attach(&target.session).await?;
            let mut request = json!({"session_id":target.session,"block_id":target.block});
            if undoable {
                request["undoable"] = json!(true);
            }
            self.control.call("block.close", request).await
        }
        .await;
        if let Err(error) = result
            && !target_missing(&error)
        {
            return Err(error);
        }
        if self.owned.as_ref() == Some(target) {
            self.owned = None;
        }
        Ok(())
    }

    pub async fn undo_close(&mut self) -> Result<Target> {
        let reply = self.control.call("client.undo_close", json!({})).await?;
        Ok(Target {
            session: reply["session_id"]
                .as_str()
                .context("Reopened Rex session")?
                .into(),
            block: reply["block_id"]
                .as_str()
                .context("Reopened Rex terminal")?
                .into(),
        })
    }

    pub async fn transfer_window(
        &mut self,
        source: &Target,
        window: &str,
        to: String,
    ) -> Result<Target> {
        self.attach(&source.session).await?;
        self.attach(&to).await?;
        self.control
            .call(
                "session.transfer_window",
                json!({
                    "session_id": source.session, "window_id": window, "to_session_id": to,
                }),
            )
            .await?;
        if self.owned.as_ref() == Some(source) {
            self.owned = None;
        }
        Ok(Target {
            session: to,
            block: source.block.clone(),
        })
    }
}

fn tiled_pane_request(target: &Target, anchor: &str, axis: Axis, after: bool) -> Value {
    json!({
        "session_id": target.session, "block_id": target.block, "anchor_block_id": anchor,
        "direction": axis.rpc(), "side": if after { "after" } else { "before" }, "ratio": 0.5,
    })
}

fn window_layout(reply: &mut Value) -> Result<Vec<Window>> {
    Ok(
        serde_json::from_value::<Option<Vec<Window>>>(reply["windows"].take())
            .context("Invalid Rex window layout")?
            .unwrap_or_default(),
    )
}

fn terminal_payload(session: &str, block: &str) -> Value {
    json!({"session_id":session,"block_id":block,"args":{}})
}

fn reported_process_directory(reply: &Value) -> Option<String> {
    ["foreground", "child"]
        .into_iter()
        .find_map(|process| {
            reply[process]["cwd"]
                .as_str()
                .filter(|path| std::path::Path::new(path).is_absolute())
        })
        .map(str::to_owned)
}

fn shell_block(cwd: Option<&str>) -> Value {
    let mut block = json!({"flavor": "com.superlogical.terminal.shell"});
    if let Some(cwd) = cwd {
        block["options"] = json!({"cwd": cwd});
    }
    block
}
