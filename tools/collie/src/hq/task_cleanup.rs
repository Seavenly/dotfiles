use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::servers::local_id;
use super::{Client, Worker, decode};
use crate::{
    backend::Target,
    server_id::{local, qualify, server_of},
};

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
    fn cleanup_owner(&self, address: &mut Address) -> Result<Client> {
        let client = self.client_for(server_of(&address.target.session))?;
        address.target = client.local_target(&address.target)?;
        if let Some(id) = &mut address.agent {
            *id = local_id(&client.server, id)?;
        }
        Ok(client)
    }

    pub fn cleanup_preview(&self, mut address: Address) -> Result<Pending<Plan>> {
        request(self.cleanup_owner(&mut address)?, move |client| {
            client.post_json_with_timeout(
                &format!("{ROOT}/preview"),
                Some(serde_json::to_value(address)?),
                Duration::from_secs(28),
            )
        })
    }

    pub fn cleanup_start(&self, mut confirmation: Confirmation) -> Result<Pending<Run>> {
        request(
            self.cleanup_owner(&mut confirmation.address)?,
            move |client| {
                let mut run: Run = client.post_json_with_timeout(
                    &format!("{ROOT}/start"),
                    Some(serde_json::to_value(confirmation)?),
                    Duration::from_secs(28),
                )?;
                run.id = qualify(&client.server, &run.id);
                Ok(run)
            },
        )
    }

    pub fn recovery_status(&self, agent: &str) -> Result<Pending<String>> {
        #[derive(Deserialize)]
        struct Check {
            status: String,
        }
        let client = self.client_for(server_of(agent))?;
        let agent = local(agent);
        identifier(agent)?;
        let path = format!("/v1/agents/{agent}/recovery");
        request(client, move |client| {
            let check: Check = get(client, &path, 1024)?;
            Ok(check.status)
        })
    }

    pub fn cleanup_progress(&self, run: String) -> Result<Pending<Progress>> {
        let client = self.client_for(server_of(&run))?;
        let run = local(&run).to_owned();
        identifier(&run)?;
        request(client, move |client| {
            get(client, &format!("{ROOT}/runs/{run}"), 64 * 1024)
        })
    }

    pub fn archive_cleanup_record(
        &self,
        agent: String,
        at: u64,
        attempt: Option<&str>,
    ) -> Result<Pending<ArchiveRecord>> {
        let client = self.client_for(server_of(&agent))?;
        let agent = local(&agent);
        identifier(agent)?;
        let mut path = format!("/v1/agents/{agent}/cleanup-result?at={at}");
        if let Some(attempt) = attempt {
            let attempt = local_id(&client.server, attempt)?;
            identifier(&attempt)?;
            path.push_str(&format!("&attempt={attempt}"));
        }
        request(client, move |client| {
            let server = client.server.clone();
            let mut record: ArchiveRecord = get(client, &path, 256 * 1024)?;
            for history in record.older.iter_mut().chain(record.newer.iter_mut()) {
                history.attempt = qualify(&server, &history.attempt);
            }
            Ok(record)
        })
    }

    pub fn hide_old_archive(&self, entries: Vec<ArchiveEntry>) -> Result<Pending<HiddenArchive>> {
        let mut groups = std::collections::BTreeMap::<String, Vec<ArchiveEntry>>::new();
        for mut entry in entries {
            let server = server_of(&entry.id).to_owned();
            entry.id = local(&entry.id).to_owned();
            groups.entry(server).or_default().push(entry);
        }
        let groups = groups
            .into_iter()
            .map(|(server, entries)| Ok((self.client_for(&server)?, entries)))
            .collect::<Result<Vec<_>>>()?;
        request(groups, move |groups| {
            let mut hidden = 0;
            for (client, entries) in groups {
                hidden += client
                    .post_json::<HiddenArchive>(
                        "/v1/archive/hide-old",
                        Some(serde_json::json!({ "entries": entries })),
                    )?
                    .hidden;
            }
            Ok(HiddenArchive { hidden })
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

fn request<C: Send + 'static, T: Send + 'static>(
    client: C,
    read: impl FnOnce(C) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .name("hq-task-cleanup".into())
        .spawn(move || {
            let _ = send.send(read(client).map_err(|error| format!("{error:#}")));
        })?;
    Ok(receive)
}
