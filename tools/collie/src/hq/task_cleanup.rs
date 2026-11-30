use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{Client, Worker, decode};
use crate::backend::Target;

const ROOT: &str = "/v1/task-cleanup";

#[derive(Clone, Debug, Serialize)]
pub struct Address {
    #[serde(flatten)]
    pub target: Target,
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Plan {
    pub title: String,
    pub space: String,
    pub steps: Vec<Step>,
    pub notes: Vec<String>,
    #[serde(default)]
    pub receipt: String,
}

#[derive(Deserialize)]
pub struct ArchiveRecord {
    #[serde(flatten)]
    pub plan: Plan,
    pub progress: Progress,
    #[serde(default)]
    pub verified_holders: Vec<String>,
    pub older: Option<HistoryEntry>,
    pub newer: Option<HistoryEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub attempt: String,
    pub archived_at: u64,
}

#[derive(Clone, Serialize)]
pub struct ArchiveEntry {
    pub id: String,
    pub archived_at: u64,
}

#[derive(Deserialize)]
pub struct HiddenArchive {
    pub hidden: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Step {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub reasons: Vec<String>,
    pub selected: bool,
    pub available: bool,
    pub confirmation: bool,
    pub worktree_folder: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Wait,
    Stop,
    Review,
    Worktree,
    Archive,
}

impl Kind {
    pub fn required(self) -> bool {
        matches!(self, Self::Stop | Self::Archive)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Confirmation {
    #[serde(flatten)]
    pub address: Address,
    pub receipt: String,
    pub steps: Vec<String>,
    pub confirmed: Vec<String>,
}

#[derive(Deserialize)]
pub struct Run {
    pub id: String,
}

#[derive(Deserialize)]
pub struct Progress {
    pub finished: bool,
    pub error: Option<String>,
    pub steps: Vec<Outcome>,
}

impl Progress {
    pub fn failed(&self) -> bool {
        self.error.is_some() || self.steps.iter().any(|step| step.status == Status::Failed)
    }
}

#[derive(Deserialize)]
pub struct Outcome {
    pub id: String,
    pub status: Status,
    pub detail: Option<String>,
    pub holding_folder: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

pub type Pending<T> = mpsc::Receiver<std::result::Result<T, String>>;

impl Worker {
    pub fn cleanup_preview(&self, address: Address) -> Result<Pending<Plan>> {
        request(self.client.clone(), move |client| {
            client.post_json_with_timeout(
                &format!("{ROOT}/preview"),
                Some(serde_json::to_value(address)?),
                Duration::from_secs(28),
            )
        })
    }

    pub fn cleanup_start(&self, confirmation: Confirmation) -> Result<Pending<Run>> {
        request(self.client.clone(), move |client| {
            client.post_json_with_timeout(
                &format!("{ROOT}/start"),
                Some(serde_json::to_value(confirmation)?),
                Duration::from_secs(28),
            )
        })
    }

    pub fn cleanup_progress(&self, run: String) -> Result<Pending<Progress>> {
        identifier(&run)?;
        request(self.client.clone(), move |client| {
            get(client, &format!("{ROOT}/runs/{run}"), 64 * 1024)
        })
    }

    pub fn archive_cleanup_record(
        &self,
        agent: String,
        at: u64,
        attempt: Option<&str>,
    ) -> Result<Pending<ArchiveRecord>> {
        identifier(&agent)?;
        let mut path = format!("/v1/agents/{agent}/cleanup-result?at={at}");
        if let Some(attempt) = attempt {
            identifier(attempt)?;
            path.push_str(&format!("&attempt={attempt}"));
        }
        request(self.client.clone(), move |client| {
            get(client, &path, 256 * 1024)
        })
    }

    pub fn hide_old_archive(&self, entries: Vec<ArchiveEntry>) -> Result<Pending<HiddenArchive>> {
        request(self.client.clone(), move |client| {
            client.post_json(
                "/v1/archive/hide-old",
                Some(serde_json::json!({ "entries": entries })),
            )
        })
    }
}

fn identifier(value: &str) -> Result<()> {
    ensure!(
        value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid cleanup ID"
    );
    Ok(())
}

fn get<T: serde::de::DeserializeOwned>(client: Client, path: &str, limit: u64) -> Result<T> {
    let response = client
        .agent
        .get(format!("{}{path}", client.origin))
        .config()
        .timeout_global(Some(Duration::from_secs(4)))
        .http_status_as_error(false)
        .build()
        .header("Authorization", &client.authorization)
        .call()
        .context("Could not reach cleanup results on the Rex host")?;
    decode(response, limit)
}

fn request<T: Send + 'static>(
    client: Client,
    read: impl FnOnce(Client) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("hq-task-cleanup".into())
        .spawn(move || {
            let _ = send.send(read(client).map_err(|error| format!("{error:#}")));
        })?;
    Ok(receive)
}
