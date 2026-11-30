use super::{Agent, ArchivedWait, Client, Provider, decode};
use crate::backend::Target;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock, mpsc},
};

#[derive(Default)]
pub struct Archive {
    pub agents: Vec<Agent>,
    pub waits: HashMap<String, ArchivedWait>,
    pub visible: Arc<[usize]>,
    pub resumable: Arc<[usize]>,
    hidden: Vec<usize>,
    search_text: OnceLock<Vec<Box<str>>>,
    by_id: Vec<usize>,
    by_block: Vec<usize>,
}

impl Archive {
    pub(super) fn new(mut agents: Vec<Agent>, waits: HashMap<String, ArchivedWait>) -> Self {
        agents.sort_by(|left, right| {
            right
                .archived_at
                .cmp(&left.archived_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        let (visible, hidden): (Vec<_>, Vec<_>) = agents
            .iter()
            .enumerate()
            .filter_map(|(index, agent)| agent.archived_at.is_some().then_some(index))
            .partition(|&index| agents[index].visible_in_archive());
        let visible: Arc<[usize]> = visible.into();
        let resumable = visible
            .iter()
            .copied()
            .filter(|&index| agents[index].archive_ready())
            .collect();
        let mut by_id: Vec<_> = (0..agents.len()).collect();
        by_id.sort_unstable_by_key(|&index| &agents[index].id);
        let mut by_block: Vec<_> = (0..agents.len()).collect();
        by_block.sort_unstable_by_key(|&index| (&agents[index].target.block, index));
        Self {
            agents,
            waits,
            visible,
            resumable,
            hidden,
            search_text: OnceLock::new(),
            by_id,
            by_block,
        }
    }

    fn search_text(&self) -> &[Box<str>] {
        self.search_text.get_or_init(|| {
            self.agents
                .iter()
                .map(|agent| {
                    let mut search = String::new();
                    for field in [
                        agent.title.as_str(),
                        agent.cwd.as_str(),
                        agent.provider_name(),
                        agent
                            .standing
                            .as_ref()
                            .map_or("", |standing| standing.summary.as_str()),
                        self.waits
                            .get(&agent.id)
                            .map_or("", |wait| wait.note.as_str()),
                    ] {
                        // Query terms contain no whitespace, so they cannot cross field boundaries.
                        search.push('\n');
                        search.push_str(&field.to_lowercase());
                    }
                    search.into_boxed_str()
                })
                .collect()
        })
    }

    pub fn filter(&self, query: &str, provider: Option<Provider>, hidden: bool) -> Vec<usize> {
        let candidates = if hidden {
            &self.hidden[..]
        } else {
            &self.visible
        };
        let query = query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let text = (!words.is_empty()).then(|| self.search_text());
        candidates
            .iter()
            .copied()
            .filter(|&index| {
                provider.is_none_or(|provider| self.agents[index].provider == provider)
                    && text.is_none_or(|text| {
                        words.iter().rev().all(|word| text[index].contains(*word))
                    })
            })
            .collect()
    }

    pub fn contains_target(&self, target: &Target) -> bool {
        self.with_block(&target.block)
            .any(|agent| agent.target == *target)
    }

    pub fn with_block<'a>(&'a self, block: &'a str) -> impl Iterator<Item = &'a Agent> {
        let start = self
            .by_block
            .partition_point(|&index| self.agents[index].target.block.as_str() < block);
        self.by_block[start..]
            .iter()
            .map(|&index| &self.agents[index])
            .take_while(move |agent| agent.target.block == block)
    }

    pub fn find_agent(&self, id: &str) -> Option<&Agent> {
        let position = self
            .by_id
            .binary_search_by(|&index| self.agents[index].id.as_str().cmp(id))
            .ok()?;
        self.agents.get(self.by_id[position])
    }

    pub fn without_live_agents(&self, live: &[Agent]) -> Option<Self> {
        let resumed: HashSet<_> = live
            .iter()
            .filter(|agent| agent.archived_at.is_none() && self.find_agent(&agent.id).is_some())
            .map(|agent| agent.id.as_str())
            .collect();
        if resumed.is_empty() {
            return None;
        }
        Some(Self::new(
            self.agents
                .iter()
                .filter(|agent| !resumed.contains(agent.id.as_str()))
                .cloned()
                .collect(),
            self.waits
                .iter()
                .filter(|(id, _)| !resumed.contains(id.as_str()))
                .map(|(id, wait)| (id.clone(), wait.clone()))
                .collect(),
        ))
    }
}

pub struct Update {
    pub version: String,
    pub result: Result<Archive, String>,
}

#[derive(Deserialize)]
struct Page {
    version: String,
    agents: Vec<Agent>,
    waits: HashMap<String, ArchivedWait>,
    next: Option<i64>,
}

type Updates = Arc<Mutex<Option<Update>>>;

pub(super) fn start(
    client: Client,
    wake: impl Fn() + Send + 'static,
) -> Result<(mpsc::SyncSender<String>, Updates)> {
    let updates = Updates::default();
    let output = updates.clone();
    let (requests, wanted) = mpsc::sync_channel::<String>(1);
    std::thread::Builder::new()
        .name("hq-archive".into())
        .spawn(move || {
            let mut loaded = None;
            let mut previous_error = None;
            while let Ok(version) = wanted.recv() {
                let version = wanted.try_iter().last().unwrap_or(version);
                if loaded.as_ref() == Some(&version) {
                    continue;
                }
                let result = match client.archive(&version) {
                    Ok(Some(archive)) => {
                        // Normalize once on the paging worker, including entries hidden by default.
                        archive.search_text();
                        loaded = Some(version.clone());
                        previous_error = None;
                        Ok(archive)
                    }
                    Ok(None) => continue,
                    Err(error) => {
                        let error = error.to_string();
                        let failure = (version.clone(), error.clone());
                        if previous_error.as_ref() == Some(&failure) {
                            continue;
                        }
                        previous_error = Some(failure);
                        Err(error)
                    }
                };
                *output.lock().expect("HQ archive update lock") = Some(Update { version, result });
                wake();
            }
        })?;
    Ok((requests, updates))
}

impl Client {
    fn archive(&self, version: &str) -> Result<Option<Archive>> {
        let mut agents = Vec::new();
        let mut waits = HashMap::new();
        let mut before: Option<i64> = None;
        loop {
            let url = format!("{}/v1/archive", self.origin);
            let mut request = self
                .agent
                .get(url)
                .config()
                .http_status_as_error(false)
                .build()
                .header("Authorization", &self.authorization)
                .query("version", version);
            if let Some(cursor) = before {
                request = request.query("before", cursor.to_string());
            }
            let response = request.call().context("Could not reach the HQ archive")?;
            if response.status() == 409 {
                return Ok(None);
            }
            let page: Page = decode(response, 3 * 1024 * 1024)?;
            ensure!(
                page.version == version
                    && page.agents.iter().all(|agent| agent.archived_at.is_some()),
                "HQ returned an archive page for the wrong version"
            );
            ensure!(
                page.next.is_none_or(|next| {
                    !page.agents.is_empty() && before.is_none_or(|current| next < current)
                }),
                "HQ did not advance the archive position"
            );
            agents.extend(page.agents);
            waits.extend(page.waits);
            before = page.next;
            if before.is_none() {
                return Ok(Some(Archive::new(agents, waits)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, block: &str, archived_at: Option<u64>) -> Agent {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "title": id,
            "provider": "codex",
            "session": "test",
            "block": block,
            "starting": false,
            "archived_at": archived_at,
        }))
        .unwrap()
    }

    #[test]
    fn live_attention_takes_precedence_over_an_older_archive_page() {
        let old = agent("resumed", "closed", Some(10));
        let other = agent("archived", "other", Some(12));
        let wait = ArchivedWait {
            note: "Pending checks".to_owned(),
            ready: false,
        };
        let cached = Archive::new(
            vec![old.clone(), other.clone()],
            HashMap::from([(old.id.clone(), wait.clone()), (other.id.clone(), wait)]),
        );

        let resume = agent(&old.id, "reopened", None);
        let reconciled = cached
            .without_live_agents(std::slice::from_ref(&resume))
            .unwrap();
        assert!(cached.find_agent(&old.id).is_some());
        assert!(reconciled.find_agent(&old.id).is_none());
        assert!(!reconciled.waits.contains_key(&old.id));
        assert_eq!(reconciled.visible.len(), 1);
        assert_eq!(reconciled.find_agent(&other.id), Some(&other));
        assert!(reconciled.without_live_agents(&[resume]).is_none());
    }
}
