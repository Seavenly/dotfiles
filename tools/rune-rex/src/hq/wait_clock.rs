//! Preview a deadline on the same host that will run the wait.
use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{Client, WaitUntil, decode};

#[derive(Deserialize)]
pub struct Preview {
    pub deadline_label: Option<String>,
    pub host_time: Option<WallTime>,
    pub deadline_time: Option<WallTime>,
    pub message: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
pub struct WallTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

pub struct Update {
    pub request: u64,
    pub result: std::result::Result<Option<Preview>, String>,
}

pub struct Worker {
    requests: mpsc::Sender<(u64, Option<WaitUntil>)>,
    updates: mpsc::Receiver<Update>,
}

impl Worker {
    pub(super) fn start(client: Client, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let (requests, incoming) = mpsc::channel();
        let (send, updates) = mpsc::channel();
        std::thread::Builder::new()
            .name("hq-wait-clock".into())
            .spawn(move || {
                while let Ok(mut request) = incoming.recv() {
                    for latest in incoming.try_iter() {
                        request = latest;
                    }
                    let (request, until) = request;
                    let result = client
                        .preview_wait(until)
                        .map_err(|error| error.to_string());
                    if send.send(Update { request, result }).is_err() {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self { requests, updates })
    }

    pub fn preview(&self, request: u64, until: Option<WaitUntil>) -> Result<()> {
        self.requests
            .send((request, until))
            .context("The Rex clock reader stopped")
    }

    pub fn updates(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.try_iter()
    }
}

impl Client {
    fn preview_wait(&self, until: Option<WaitUntil>) -> Result<Option<Preview>> {
        let body = until.map_or_else(
            || serde_json::json!({"clock_only": true}),
            |until| until.wire(),
        );
        let mut response = self
            .agent
            .post(format!("{}/v1/waits/preview", self.origin))
            .config()
            .timeout_global(Some(Duration::from_secs(3)))
            .http_status_as_error(false)
            .build()
            .header("Authorization", &self.authorization)
            .send_json(body)
            .context("Could not check the Rex host's clock")?;
        // A desktop can connect to an HQ version that accepts waits without previews.
        match response.status().as_u16() {
            404 => Ok(None),
            409 => {
                let value: Preview = response
                    .body_mut()
                    .with_config()
                    .limit(64 * 1024)
                    .read_json()?;
                anyhow::ensure!(value.message.is_some(), "HQ rejected the deadline");
                Ok(Some(value))
            }
            _ => decode(response, 64 * 1024).map(Some),
        }
    }
}
