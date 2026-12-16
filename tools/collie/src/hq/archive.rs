use super::{Agent, ArchivedWait, Client, Provider, check_status};
use crate::backend::Target;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
use ureq::http::HeaderValue;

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
        self.filter_with_servers(query, provider, hidden, &BTreeMap::new())
    }

    /// Names are lowercased once per server by the caller.
    pub fn filter_with_servers(
        &self,
        query: &str,
        provider: Option<Provider>,
        hidden: bool,
        names: &BTreeMap<String, String>,
    ) -> Vec<usize> {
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
                        let server = names.get(crate::server_id::server_of(&self.agents[index].id));
                        words.iter().rev().all(|word| {
                            text[index].contains(*word)
                                || server.is_some_and(|name| name.contains(*word))
                        })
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

#[derive(Clone)]
pub struct Update {
    pub version: String,
    pub result: Result<Arc<Archive>, String>,
}

#[derive(Deserialize)]
struct Page {
    // Legacy hosts put the archive version in each body. pages-v1 puts
    // the verified revision in a header, outside the per-page validator.
    version: Option<String>,
    agents: Vec<Agent>,
    waits: HashMap<String, ArchivedWait>,
    next: Option<i64>,
}

// One cache per authenticated worker. Bound serialized pages so a large
// archive cannot retain a second, unbounded set of decoded Agent values.
#[derive(Default)]
struct PageCache {
    entries: HashMap<Option<i64>, CachedPage>,
    bytes: usize,
}

struct CachedPage {
    version: String,
    tag: HeaderValue,
    body: Box<[u8]>,
    terminal: bool,
}

impl PageCache {
    const LIMIT: usize = 8 * 1024 * 1024;

    fn take(&mut self, before: Option<i64>) -> Option<CachedPage> {
        let page = self.entries.remove(&before)?;
        self.bytes -= page.body.len();
        Some(page)
    }

    fn remember(&mut self, before: Option<i64>, page: CachedPage) {
        if self.bytes + page.body.len() <= Self::LIMIT {
            self.bytes += page.body.len();
            self.entries.insert(before, page);
        }
    }

    fn finish(&mut self, version: &str) {
        self.entries.retain(|_, page| page.version == version);
        self.bytes = self.entries.values().map(|page| page.body.len()).sum();
    }
}

fn archive_visible() -> bool {
    #[cfg(all(target_os = "android", collie_webview))]
    return crate::android_host::interest().visible;
    #[cfg(not(all(target_os = "android", collie_webview)))]
    true
}

type Updates = Arc<Mutex<Option<Update>>>;

pub(super) fn start(
    client: Client,
    retry: Arc<AtomicBool>,
    wake: impl Fn() + Send + 'static,
) -> Result<(mpsc::SyncSender<String>, Updates)> {
    let updates = Updates::default();
    let output = updates.clone();
    let (requests, wanted) = mpsc::sync_channel::<String>(1);
    std::thread::Builder::new()
        .name("hq-archive".into())
        .spawn(move || {
            let mut cache = PageCache::default();
            let mut loaded = None;
            let mut previous_error = None;
            let mut misses = 0u8;
            let mut retry_at = Instant::now();
            let mut pending = None;
            while let Some(version) = pending.take().or_else(|| wanted.recv().ok()) {
                let manual = retry.swap(false, Ordering::Relaxed);
                if loaded.as_ref() == Some(&version) {
                    continue;
                }
                // Heartbeats queued during a failed read should not immediately
                // retry the same transfer. A changed revision never waits.
                if let Some((failed, _)) = &previous_error {
                    if failed != &version {
                        previous_error = None;
                        misses = 0;
                    } else if !manual && Instant::now() < retry_at {
                        continue;
                    }
                }
                // Keep at most one follow-up request. Heartbeats for the current
                // revision must not interrupt a slow transfer, but a new revision
                // or a disconnected worker should stop it at the next boundary.
                let mut current = || match wanted.try_recv() {
                    Ok(newer) if newer != version => {
                        pending = Some(newer);
                        false
                    }
                    Err(mpsc::TryRecvError::Disconnected) => false,
                    _ => archive_visible(),
                };
                let result = match client.archive(&version, &mut cache, &mut current) {
                    Ok(Some(archive)) => {
                        // Normalize once on the paging worker, including entries hidden by default.
                        if !current() {
                            continue;
                        }
                        archive.search_text();
                        loaded = Some(version.clone());
                        previous_error = None;
                        misses = 0;
                        Ok(archive)
                    }
                    Ok(None) => continue,
                    Err(error) => {
                        let error = error.to_string();
                        misses = misses.saturating_add(1);
                        retry_at =
                            Instant::now() + crate::polling::current().attention_retry(misses).0;
                        let failure = (version.clone(), error.clone());
                        if previous_error.as_ref() == Some(&failure) {
                            continue;
                        }
                        previous_error = Some(failure);
                        Err(error)
                    }
                };
                *output.lock().expect("HQ archive update lock") = Some(Update {
                    version,
                    result: result.map(Arc::new),
                });
                wake();
            }
        })?;
    Ok((requests, updates))
}

impl Client {
    fn archive_page(
        &self,
        version: &str,
        before: Option<i64>,
        cached: Option<CachedPage>,
    ) -> Result<Option<(Page, Option<CachedPage>)>> {
        // A retry may reuse the verified prefix of this exact revision.
        // Always authenticate and confirm the final page before publishing.
        if let Some(prefix) = &cached
            && prefix.version == version
            && !prefix.terminal
        {
            return Ok(Some((serde_json::from_slice(&prefix.body)?, cached)));
        }

        let mut request = self
            .workspace_request("/v1/archive")
            .query("version", version)
            .query("format", "pages-v1");
        if let Some(cursor) = before {
            request = request.query("before", cursor.to_string());
        }
        if let Some(previous) = &cached {
            request = request.header("If-None-Match", &previous.tag);
        }
        let mut response = request.call().context("Could not reach the HQ archive")?;
        if response.status() == 409 {
            return Ok(None);
        }
        let revision = response.headers().get("X-Collie-Archive-Version");
        let tag = response.headers().get("ETag").cloned();
        if response.status() == 304 {
            let mut previous = cached.context("HQ returned an uncached archive page")?;
            ensure!(
                revision.is_some_and(|value| value == version)
                    && tag.as_ref() == Some(&previous.tag),
                "HQ returned an unmatched archive validator"
            );
            previous.version = version.to_owned();
            return Ok(Some((
                serde_json::from_slice(&previous.body)?,
                Some(previous),
            )));
        }
        let paged = revision.is_some();
        ensure!(
            revision.is_none_or(|value| value == version),
            "HQ returned an unexpected archive revision"
        );
        check_status(&mut response)?;
        let body = response
            .body_mut()
            .with_config()
            .limit(3 * 1024 * 1024)
            .read_to_vec()?
            .into_boxed_slice();
        let page: Page = serde_json::from_slice(&body)?;
        let expected_body_version = if paged { None } else { Some(version) };
        ensure!(
            page.version.as_deref() == expected_body_version,
            "HQ returned an archive page for the wrong version"
        );
        let entry = tag.filter(|_| paged).map(|tag| CachedPage {
            version: version.to_owned(),
            tag,
            body,
            terminal: page.next.is_none(),
        });
        Ok(Some((page, entry)))
    }

    fn archive(
        &self,
        version: &str,
        cache: &mut PageCache,
        mut current: impl FnMut() -> bool,
    ) -> Result<Option<Archive>> {
        let mut agents = Vec::new();
        let mut waits = HashMap::new();
        let mut before: Option<i64> = None;
        loop {
            // Alerts only need live attention. Stop between pages when Android
            // hides the Activity. The next foreground heartbeat retries the load.
            if !current() {
                return Ok(None);
            }
            let Some((page, entry)) = self.archive_page(version, before, cache.take(before))?
            else {
                return Ok(None);
            };
            ensure!(
                page.agents.iter().all(|agent| agent.archived_at.is_some()),
                "HQ returned a live task in the archive"
            );
            ensure!(
                page.next.is_none_or(|next| {
                    !page.agents.is_empty() && before.is_none_or(|current| next < current)
                }),
                "HQ did not advance the archive position"
            );
            if let Some(entry) = entry {
                cache.remember(before, entry);
            }
            agents.extend(page.agents);
            waits.extend(page.waits);
            before = page.next;
            if before.is_none() {
                cache.finish(version);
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

    #[test]
    fn archive_retry_resumes_a_verified_prefix_and_rechecks_it_after_a_change() {
        use crate::hq::attention_tests::{receive, server};
        use std::io::Write;
        let (client, listener) = server();
        let mut cache = PageCache::default();
        let first = r#"{"agents":[{"id":"a","provider":"codex","title":"One","session":"s","block":"a","starting":false,"archived_at":1}],"waits":{"a":{"note":"Check","ready":false}},"next":42}"#;
        let last = r#"{"agents":[{"id":"b","provider":"codex","title":"Two","session":"s","block":"b","starting":false,"archived_at":2,"archive_hidden":true}],"waits":{},"next":null}"#;
        let page = |version: &str, cursor: &str, expected, status, tag, body: &str| {
            let path = format!("GET /v1/archive?version={version}&format=pages-v1{cursor}");
            let mut stream = receive(&listener, &path, expected);
            write!(stream, "HTTP/1.0 {status}\r\nX-Collie-Archive-Version: {version}\r\nETag: \"{tag}\"\r\n\r\n{body}").unwrap();
        };
        let load = |version: &str, cache: &mut PageCache, reply: &dyn Fn()| {
            std::thread::scope(|scope| {
                let read = scope.spawn(|| client.archive(version, cache, || true));
                reply();
                read.join().unwrap()
            })
        };
        let tail = "&before=42";
        let first_tag = Some("\"one\"");
        let last_tag = Some("\"two\"");
        // No archive traffic while only alert monitoring is active.
        assert!(
            client
                .archive("v1", &mut cache, || false)
                .unwrap()
                .is_none()
        );
        assert!(
            load("v1", &mut cache, &|| {
                page("v1", "", None, "200 OK", "one", first);
                page("v1", tail, None, "503 Unavailable", "ignored", "");
            })
            .is_err()
        );
        let initial = load("v1", &mut cache, &|| {
            page("v1", tail, None, "200 OK", "two", last);
        })
        .unwrap()
        .unwrap();
        assert_eq!(initial.agents.len(), 2);
        assert_eq!(initial.visible.len(), 1);
        let newer = load("v2", &mut cache, &|| {
            page("v2", "", first_tag, "304 Not Modified", "one", "");
            page(
                "v2",
                tail,
                last_tag,
                "200 OK",
                "three",
                &last.replace("Two", "Three"),
            );
        })
        .unwrap()
        .unwrap();
        assert_eq!(newer.waits["a"].note, "Check");
        assert_eq!(newer.find_agent("b").unwrap().title, "Three");
        assert!(
            load("v3", &mut cache, &|| {
                page("v3", "", first_tag, "304 Not Modified", "one", "");
                page("v3", tail, Some("\"three\""), "409 Conflict", "ignored", "");
            })
            .unwrap()
            .is_none()
        );
        assert!(
            load("v4", &mut cache, &|| {
                page("v4", "", first_tag, "304 Not Modified", "wrong", "");
            })
            .is_err()
        );
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn archive_legacy_hosts_and_malformed_versions_do_not_seed_the_cache() {
        use crate::hq::attention_tests::{receive, respond, server};
        let (client, listener) = server();
        let mut cache = PageCache::default();
        let mut read = |status, tag, body| {
            std::thread::scope(|scope| {
                let read = scope.spawn(|| client.archive("v", &mut cache, || true));
                let stream = receive(&listener, "GET /v1/archive?version=v&format=pages-v1", None);
                respond(stream, status, tag, body);
                read.join().unwrap()
            })
        };
        let legacy = r#"{"version":"v","agents":[],"waits":{}}"#;
        assert!(read("200 OK", None, legacy).unwrap().is_some());
        assert!(read("304 Not Modified", Some("\"empty\""), "").is_err());
        assert!(
            read(
                "200 OK",
                Some("\"stale\""),
                r#"{"version":"x","agents":[],"waits":{}}"#
            )
            .is_err()
        );
        assert!(read("200 OK", None, r#"{"agents":[],"waits":{}}"#).is_err());
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn failed_archive_ignores_duplicate_heartbeats_but_accepts_a_new_revision() {
        use crate::hq::attention_tests::{receive, respond, server};
        let (client, listener) = server();
        let (wake, pulses) = mpsc::channel();
        let (requests, updates) = start(client, Default::default(), move || {
            let _ = wake.send(());
        })
        .unwrap();
        let first = "GET /v1/archive?version=old&format=pages-v1";
        requests.send("old".to_owned()).unwrap();
        let pending = receive(&listener, first, None);
        requests.send("old".to_owned()).unwrap();
        respond(pending, "503 Service Unavailable", None, "{}");
        pulses
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(updates.lock().unwrap().take().unwrap().result.is_err());
        requests.send("new".to_owned()).unwrap();
        let next = receive(
            &listener,
            "GET /v1/archive?version=new&format=pages-v1",
            None,
        );
        respond(
            next,
            "200 OK",
            None,
            r#"{"version":"new","agents":[],"waits":{}}"#,
        );
        pulses
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(updates.lock().unwrap().take().unwrap().result.is_ok());
    }

    #[test]
    fn a_new_revision_and_shutdown_stop_old_requests_between_pages() {
        use crate::hq::attention_tests::{receive, respond, server};
        let (client, listener) = server();
        let (wake, pulses) = mpsc::channel();
        let (requests, updates) = start(client, Default::default(), move || {
            let _ = wake.send(());
        })
        .unwrap();
        let page = r#"{"version":"old","agents":[{"id":"a","provider":"codex","title":"One","session":"s","block":"a","starting":false,"archived_at":1}],"waits":{},"next":42}"#;
        requests.send("old".to_owned()).unwrap();
        let pending = receive(
            &listener,
            "GET /v1/archive?version=old&format=pages-v1",
            None,
        );
        requests.send("new".to_owned()).unwrap();
        respond(pending, "200 OK", None, page);
        let pending = receive(
            &listener,
            "GET /v1/archive?version=new&format=pages-v1",
            None,
        );
        drop(requests);
        respond(pending, "200 OK", None, &page.replace("old", "new"));
        assert_eq!(
            pulses.recv_timeout(std::time::Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(updates.lock().unwrap().is_none());
    }
}
