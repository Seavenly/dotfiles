use super::{Worker, decode};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{sync::mpsc, time::Duration};

#[derive(Deserialize, Default)]
pub struct Snapshot {
    pub accounts: Vec<Account>,
    pub message: Option<String>,
}

#[derive(Deserialize)]
pub struct Account {
    pub provider: Provider,
    pub label: String,
    pub captured_at: Option<u64>,
    pub windows: Vec<Window>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Claude,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
        }
    }
}

#[derive(Deserialize)]
pub struct Window {
    pub label: String,
    pub used: f32,
    pub resets_at: Option<u64>,
    pub duration_seconds: Option<u64>,
}

impl Worker {
    pub fn read_usage(&self) -> Result<mpsc::Receiver<Result<Snapshot, String>>> {
        self.read_usage_for(&self.primary)
    }

    pub fn read_usage_for(&self, server: &str) -> Result<mpsc::Receiver<Result<Snapshot, String>>> {
        let client = self.client_for(server)?;
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("collie-usage".into())
            .spawn(move || {
                let fetch = || {
                    let response = client
                        .agent
                        .get(format!("{}/v1/usage", client.origin))
                        .config()
                        .http_status_as_error(false)
                        .timeout_global(Some(Duration::from_secs(12)))
                        .build()
                        .header("Authorization", &client.authorization)
                        .call()
                        .context("Could not load usage from this Rex host.")?;
                    if response.status() == 404 {
                        bail!("Update Collie HQ on this host to see account usage.");
                    }
                    decode(response, 256 * 1024)
                };
                let _ = send.send(fetch().map_err(|error| error.to_string()));
            })?;
        Ok(reply)
    }
}
