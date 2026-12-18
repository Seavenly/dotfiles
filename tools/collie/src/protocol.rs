use anyhow::{Context, Result, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

pub(crate) const API_REVISION: u64 = 24;

#[cfg(feature = "android-client")]
use crate::android_ssh::SshConnection;

#[cfg(feature = "android-client")]
pub(crate) trait RexIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}

#[cfg(feature = "android-client")]
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> RexIo for T {}

#[cfg(feature = "android-client")]
type Transport = Box<dyn RexIo>;
#[cfg(not(feature = "android-client"))]
type Transport = UnixStream;

pub(crate) type Socket = WebSocketStream<Transport>;

#[derive(Clone)]
pub(crate) enum Endpoint {
    Unix(String),
    #[cfg(feature = "android-client")]
    Ssh(SshConnection),
}

#[derive(Debug)]
struct Rejected {
    method: String,
    detail: Value,
}

impl fmt::Display for Rejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.method, self.detail)
    }
}

impl std::error::Error for Rejected {}

pub(crate) fn target_missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<Rejected>()
        .is_some_and(|error| error.detail["code"] == "not_found" || error.detail["status"] == 404)
}

pub(crate) fn request_status(error: &anyhow::Error, status: u64) -> bool {
    error
        .downcast_ref::<Rejected>()
        .is_some_and(|error| error.detail["status"] == status)
}

pub(crate) async fn connect_socket(
    endpoint: &Endpoint,
    route: &str,
    protocol: &str,
) -> Result<Socket> {
    let stream: Transport = match endpoint {
        Endpoint::Unix(path) => {
            let stream = UnixStream::connect(path)
                .await
                .with_context(|| format!("Connect to {path}"))?;
            #[cfg(feature = "android-client")]
            let stream = Box::new(stream);
            stream
        }
        #[cfg(feature = "android-client")]
        Endpoint::Ssh(ssh) => Box::new(ssh.open().await?),
    };
    let mut request = format!("ws://localhost{route}").into_client_request()?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", protocol.parse()?);
    let (socket, response) = tokio_tungstenite::client_async(request, stream).await?;
    ensure!(
        response
            .headers()
            .get("Sec-WebSocket-Protocol")
            .is_some_and(|value| value == protocol),
        "Rex WebSocket protocol {protocol} was not negotiated"
    );
    Ok(socket)
}

// Bound bookkeeping even on control sockets that never consume a catalog.
const MAX_DIRTY_TERMINALS: usize = 16;

/// Keep only the identities of changed terminals, never event payloads.
#[derive(Default)]
pub(crate) enum CatalogEvents {
    #[default]
    Quiet,
    Terminals(Vec<(String, String)>),
    Other,
}

// Rex numbers events per control connection. A gap, duplicate, or missing
// sequence makes the scope of the changes unknown until a fresh catalog.
// Keep the expected sequence across reads, even when taking the changes.
#[derive(Default)]
struct EventStream {
    next: Option<u64>,
    changes: CatalogEvents,
}

impl EventStream {
    fn observe(&mut self, frame: &Value) {
        let seq = frame["seq"].as_u64();
        if seq.is_none() || seq != self.next {
            self.changes = CatalogEvents::Other;
        } else {
            self.changes.observe(&frame["payload"]);
        }
        self.next = seq.and_then(|n| n.checked_add(1));
    }
}

impl CatalogEvents {
    fn observe(&mut self, message: &Value) {
        if matches!(self, Self::Other) {
            return;
        }
        let session = &message["payload"];
        let event = &session["event"];
        let terminal = &event["payload"];
        if message["type"] == "session_event"
            && event["type"] == "block_event"
            && terminal["creator_name"] == "com.superlogical.terminal"
            && matches!(
                terminal["name"].as_str(),
                Some(
                    "title_changed" | "pwd_changed" | "process_changed" | "program_status_changed"
                )
            )
            && let Some(id) = session["session_id"].as_str()
            && let Some(key) = terminal["block_id"].as_str()
        {
            match self {
                Self::Quiet => {
                    *self = Self::Terminals(vec![(id.into(), key.into())]);
                    return;
                }
                Self::Terminals(dirty) => {
                    if dirty.iter().any(|(s, b)| s == id && b == key) {
                        return;
                    }
                    if dirty.len() < MAX_DIRTY_TERMINALS {
                        dirty.push((id.into(), key.into()));
                        return;
                    }
                }
                Self::Other => return,
            }
        }
        *self = Self::Other;
    }
}

/// Mutations and input wait for one reply at a time. The background catalog
/// has a separate connection and batches only independent requests.
pub struct Control {
    socket: Socket,
    next_id: u64,
    events: EventStream,
    failure: Option<String>,
    pub version: String,
    pub api_revision: u64,
    pub client_id: String,
}

impl Control {
    pub async fn connect(path: &str) -> Result<Self> {
        Self::connect_endpoint(&Endpoint::Unix(path.to_owned()), API_REVISION).await
    }

    pub(crate) async fn connect_endpoint(endpoint: &Endpoint, max_revision: u64) -> Result<Self> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut client = Self::handshake(endpoint, max_revision).await?;
            let version = client.call("server.version", json!({})).await?;
            client.version = version["rex_version"]
                .as_str()
                .context("Missing Rex version")?
                .to_owned();
            Ok(client)
        })
        .await
        .context("Rex connection timed out")?
    }

    // Reader sockets use the negotiated revision. Only the primary connection
    // needs to fetch the human-readable server version for Connection details.
    pub(crate) async fn handshake(endpoint: &Endpoint, max_revision: u64) -> Result<Self> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let socket = connect_socket(endpoint, "/api/control", "rex.control.v1").await?;
            let mut client = Self { socket, next_id: 0, events: EventStream::default(), failure: None, version: String::new(), api_revision: 0, client_id: String::new() };
            client.socket.send(Message::text(json!({
                "type":"hello", "api_revision":max_revision, "api_min_revision":19,
                "client":{"kind":"app", "name":"Collie", "version":crate::CLIENT_VERSION, "platform":std::env::consts::OS}
            }).to_string())).await?;
            let welcome = client.read().await?;
            let revision = welcome["api_revision"].as_u64().unwrap_or_default();
            ensure!(
                welcome["type"] == "welcome" && (19..=max_revision).contains(&revision),
                "Rex API revisions 19 through {max_revision} are supported: {welcome}"
            );
            client.api_revision = revision;
            client.client_id = welcome["client"]["id"].as_str().context("Missing Rex client identity")?.to_owned();
            Ok(client)
        }).await.context("Rex connection timed out")?
    }

    async fn read(&mut self) -> Result<Value> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(s))) => {
                    let value: Value = serde_json::from_str(&s)?;
                    if value["type"] == "event" {
                        self.events.observe(&value);
                    }
                    return Ok(value);
                }
                Some(Ok(Message::Ping(_))) => self.socket.flush().await?,
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => bail!("Rex connection closed"),
                Some(Ok(_)) => bail!("Unexpected Rex control frame"),
                Some(Err(e)) => return Err(e.into()),
            }
        }
    }

    #[cfg(all(test, feature = "client"))]
    pub(crate) fn request_count(&self) -> u64 {
        self.next_id
    }

    pub(crate) fn take_events(&mut self) -> CatalogEvents {
        std::mem::take(&mut self.events.changes)
    }

    /// Service WebSocket pings and unsolicited events between RPCs.
    pub(crate) async fn service_idle(&mut self) -> Result<()> {
        self.ensure_usable()?;
        let message = self.read().await?;
        ensure!(
            message["type"] == "event",
            "Unexpected message on idle Rex control"
        );
        Ok(())
    }

    pub async fn call(&mut self, method: &str, payload: Value) -> Result<Value> {
        self.ensure_usable()?;
        let (id, request) = self.request(method, payload);
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            self.socket.send(request).await?;
            let reply = self.response().await?;
            ensure!(reply["id"] == id, "Unexpected Rex response: {reply}");
            response_value(method, reply)
        })
        .await
        .with_context(|| format!("Rex {method} did not reply before timeout"))
        .and_then(std::convert::identity);
        self.record_outcome(result)
    }

    pub(crate) async fn independent_batch(
        &mut self,
        requests: Vec<(&str, Value)>,
    ) -> Result<Vec<Result<Value>>> {
        self.ensure_usable()?;
        // Keep in-flight reads bounded while fitting a typical catalog pass
        // into fewer round trips. Wheel batches keep their own 24-event cap.
        const WINDOW: usize = 64;
        let mut requests = requests.into_iter();
        let mut results = Vec::with_capacity(requests.len());
        while requests.len() > 0 {
            let window = requests.by_ref().take(WINDOW);
            let result = tokio::time::timeout(Duration::from_secs(10), async {
                let count = window.len();
                let mut pending = HashMap::with_capacity(count);
                for (index, (method, payload)) in window.enumerate() {
                    let (id, frame) = self.request(method, payload);
                    pending.insert(id, (index, method));
                    self.socket.feed(frame).await?;
                }
                self.socket.flush().await?;
                let mut answers: Vec<Option<Result<Value>>> = (0..count).map(|_| None).collect();
                while !pending.is_empty() {
                    let reply = self.response().await?;
                    let id = reply["id"].as_str().context("Missing Rex response ID")?;
                    let (index, method) = pending
                        .remove(id)
                        .context("Unexpected Rex catalog response ID")?;
                    answers[index] = Some(response_value(method, reply));
                }
                results.extend(
                    answers
                        .into_iter()
                        .map(|answer| answer.expect("Catalog response received")),
                );
                Ok::<_, anyhow::Error>(())
            })
            .await
            .context("Rex catalog read timed out")
            .and_then(std::convert::identity);
            self.record_outcome(result)?;
        }
        Ok(results)
    }

    pub(crate) fn ensure_usable(&self) -> Result<()> {
        if let Some(error) = &self.failure {
            bail!("Rex control is reconnecting after an incomplete exchange: {error}");
        }
        Ok(())
    }

    fn record_outcome<T>(&mut self, result: Result<T>) -> Result<T> {
        if let Err(error) = &result
            && !error.is::<Rejected>()
        {
            // A request may have reached Rex or its reply may still be in flight.
            self.failure = Some(format!("{error:#}"));
        }
        result
    }

    fn request(&mut self, method: &str, payload: Value) -> (String, Message) {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let request = Message::text(
            json!({"type":"request", "id":id, "method":method, "payload":payload}).to_string(),
        );
        (id, request)
    }

    async fn response(&mut self) -> Result<Value> {
        loop {
            let reply = self.read().await?;
            if reply["type"] != "event" {
                ensure!(
                    reply["type"] == "response",
                    "Unexpected Rex response: {reply}"
                );
                return Ok(reply);
            }
        }
    }
}

fn response_value(method: &str, mut reply: Value) -> Result<Value> {
    if let Some(detail) = reply.get_mut("error").filter(|detail| !detail.is_null()) {
        return Err(Rejected {
            method: method.into(),
            detail: detail.take(),
        }
        .into());
    }
    Ok(reply
        .get_mut("payload")
        .map(Value::take)
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(session: &str, block: &str, name: &str) -> Value {
        json!({"type":"session_event", "payload":{
            "session_id":session, "event":{"type":"block_event", "payload":{
                "creator_name":"com.superlogical.terminal", "block_id":block, "name":name
            }}
        }})
    }

    #[test]
    fn a_missing_event_forces_a_full_read_even_after_taking_the_previous_changes() {
        let event = terminal("a", "x", "program_status_changed");
        let mut stream = EventStream::default();
        stream.observe(&json!({"seq":1, "payload":event}));
        assert!(matches!(
            std::mem::take(&mut stream.changes),
            CatalogEvents::Other
        ));
        stream.observe(&json!({"seq":2, "payload":event}));
        assert!(matches!(
            std::mem::take(&mut stream.changes),
            CatalogEvents::Terminals(_)
        ));
        // A different terminal may have changed in the missing frame.
        stream.observe(&json!({"seq":4, "payload":event}));
        stream.observe(&json!({"seq":5, "payload":event}));
        assert!(matches!(
            std::mem::take(&mut stream.changes),
            CatalogEvents::Other
        ));
        stream.observe(&json!({"seq":6, "payload":event}));
        assert!(matches!(
            std::mem::take(&mut stream.changes),
            CatalogEvents::Terminals(_)
        ));
        stream.observe(&json!({"payload":event}));
        assert!(matches!(stream.changes, CatalogEvents::Other));
    }

    #[test]
    fn terminal_bursts_are_deduplicated_and_bounded() {
        let mut events = CatalogEvents::default();
        for i in 0..MAX_DIRTY_TERMINALS {
            for name in [
                "title_changed",
                "pwd_changed",
                "process_changed",
                "program_status_changed",
            ] {
                events.observe(&terminal("a", &i.to_string(), name));
            }
        }
        assert!(matches!(&events, CatalogEvents::Terminals(v) if v.len() == MAX_DIRTY_TERMINALS));
        events.observe(&terminal("b", "0", "title_changed"));
        assert!(matches!(events, CatalogEvents::Other));
    }

    #[test]
    fn unknown_changes_always_force_a_full_read() {
        let status = terminal("a", "x", "program_status_changed");
        for other in [
            terminal("a", "x", "unknown"),
            json!({"type":"session_event","payload":{"event":{"type":"ownership_changed"}}}),
            json!({}),
        ] {
            let mut events = CatalogEvents::default();
            events.observe(&status);
            events.observe(&terminal("a", "x", "pwd_changed"));
            events.observe(&terminal("a", "x", "title_changed"));
            assert!(matches!(events, CatalogEvents::Terminals(_)));
            events.observe(&other);
            events.observe(&status);
            assert!(matches!(events, CatalogEvents::Other));
        }
    }
}
