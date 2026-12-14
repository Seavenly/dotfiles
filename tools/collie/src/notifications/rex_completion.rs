//! Completion alerts for agent terminals that do not have HQ turn hooks.
use crate::backend::{Session, Target};
#[cfg(any(target_os = "android", test))]
use std::collections::{HashMap, HashSet};

#[cfg(any(target_os = "android", test))]
use std::sync::Arc;

#[cfg(any(target_os = "android", test))]
pub(super) async fn next_catalog(
    catalog: &mut tokio::sync::watch::Receiver<Arc<[Session]>>,
    fallback_active: bool,
) -> Option<Arc<[Session]>> {
    if fallback_active {
        if !catalog.has_changed().ok()? {
            return None;
        }
    } else {
        tokio::time::timeout(
            crate::polling::current().fallback_deadline(),
            catalog.changed(),
        )
        .await
        .ok()?
        .ok()?;
    }
    Some(catalog.borrow_and_update().clone())
}

pub(super) fn block_id(id: &str) -> Option<&str> {
    let (block, revision) = crate::server_id::local(id)
        .strip_prefix("rex-done-")?
        .rsplit_once('-')?;
    (is_uuid(block) && revision.len() == 16 && revision.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(block)
}

fn is_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub(super) fn target(sessions: &[Session], id: &str) -> Option<Target> {
    let block = crate::server_id::qualify(
        crate::server_id::server_of(id),
        &format!("block:{}", block_id(id)?),
    );
    let session = sessions.iter().find(|session| {
        session
            .blocks
            .iter()
            .any(|item| item.block_id == block && item.terminal())
    })?;
    Some(Target {
        session: session.session_id.clone(),
        block,
    })
}

#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub(super) struct Tracker {
    previous: HashMap<(String, &'static str), (String, Option<String>)>,
}

#[cfg(any(target_os = "android", test))]
impl Tracker {
    pub(super) fn observe(
        &mut self,
        sessions: &[Session],
        managed: &HashSet<String>,
    ) -> Vec<(String, String)> {
        let mut current = HashMap::new();
        let mut completions = Vec::new();
        for block in sessions.iter().flat_map(|session| &session.blocks) {
            let Some(id) = block
                .block_id
                .strip_prefix("block:")
                .filter(|id| is_uuid(id))
            else {
                continue;
            };
            if !block.terminal() {
                continue;
            }
            for (provider, apps) in [
                ("Codex", &["codex"][..]),
                ("Claude", &["claude", "claude-code"][..]),
            ] {
                let Some(status) = block
                    .statuses
                    .iter()
                    .filter(|status| apps.contains(&status.application()))
                    .max_by_key(|status| status.updated_at.as_deref())
                else {
                    continue;
                };
                let key = (block.block_id.clone(), provider);
                if status.state == "done"
                    && !managed.contains(&block.block_id)
                    && let Some((prior, timestamp)) = self.previous.get(&key)
                    && (prior != "done"
                        || (status.updated_at.is_some() && timestamp != &status.updated_at))
                {
                    let stamp = status.updated_at.as_deref().unwrap_or(&status.id);
                    let fingerprint =
                        blake3::hash(format!("{provider}:{stamp}").as_bytes()).to_hex();
                    let task: String = block.display_name().chars().take(90).collect();
                    let title = if task.is_empty() {
                        format!("{provider} finished")
                    } else {
                        format!("{provider} finished · {task}")
                    };
                    completions.push((
                        status.updated_at.as_deref(),
                        format!("rex-done-{id}-{}", &fingerprint[..16]),
                        title,
                    ));
                }
                current.insert(key, (status.state.clone(), status.updated_at.clone()));
            }
        }
        self.previous = current;
        completions.sort_by_key(|(updated_at, _, _)| *updated_at);
        completions
            .into_iter()
            .map(|(_, id, title)| (id, title))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(app: &str, status: &str, revision: &str) -> Vec<Session> {
        serde_json::from_value(serde_json::json!([{
            "session_id": "session:fixture", "label": "Fixture",
            "blocks": [{
                "block_id": "block:1f07a259-39d5-48a4-abdd-730d599a1c80",
                "creator_name": "com.superlogical.terminal",
                "label": "Build",
                "statuses": [{"state": status, "app": app, "updated_at": revision}]
            }]
        }]))
        .unwrap()
    }

    #[test]
    fn matching_rex_ids_on_two_servers_route_to_distinct_terminals() {
        use crate::server_id::qualify;
        let mut sessions = catalog("codex", "done", "01");
        let mut remote = sessions[0].clone();
        remote.session_id = qualify("work", &remote.session_id);
        remote.blocks[0].block_id = qualify("work", &remote.blocks[0].block_id);
        let id = "rex-done-1f07a259-39d5-48a4-abdd-730d599a1c80-aabbccddeeff0011";
        let remote_id = qualify("work", id);
        assert!(target(&sessions, &remote_id).is_none());
        sessions.push(remote);
        assert_eq!(
            target(&sessions, &remote_id).unwrap().session,
            sessions[1].session_id
        );
        assert_eq!(
            target(&sessions, id).unwrap().session,
            sessions[0].session_id
        );
    }

    #[tokio::test]
    async fn alerts_share_fresh_foreground_reads_and_fall_back_after_teardown() {
        let (tx, mut rx) = tokio::sync::watch::channel(Arc::default());
        let sessions: Arc<[Session]> = catalog("codex", "working", "01").into();
        tx.send(sessions.clone()).unwrap();
        assert!(Arc::ptr_eq(
            &next_catalog(&mut rx, false).await.unwrap(),
            &sessions
        ));
        assert!(next_catalog(&mut rx, true).await.is_none());
        tx.send(sessions.clone()).unwrap();
        assert!(Arc::ptr_eq(
            &next_catalog(&mut rx, true).await.unwrap(),
            &sessions
        ));
        drop(tx);
        assert!(next_catalog(&mut rx, false).await.is_none());
    }

    #[test]
    fn rex_completions_use_real_agent_status_and_skip_hq_duplicates() {
        for (app, title) in [("codex", "Codex"), ("claude-code", "Claude")] {
            let mut tracker = Tracker::default();
            let no_hq = HashSet::new();
            assert!(
                tracker
                    .observe(&catalog(app, "done", "01"), &no_hq)
                    .is_empty()
            );
            assert!(
                tracker
                    .observe(&catalog(app, "working", "02"), &no_hq)
                    .is_empty()
            );
            let done = catalog(app, "done", "03");
            let alerts = tracker.observe(&done, &no_hq);
            assert_eq!(alerts.len(), 1);
            assert_eq!(alerts[0].1, format!("{title} finished · Build"));
            assert_eq!(
                target(&done, &alerts[0].0).unwrap().session,
                "session:fixture"
            );
            assert!(tracker.observe(&done, &no_hq).is_empty());
            let managed = HashSet::from([done[0].blocks[0].block_id.clone()]);
            assert!(
                tracker
                    .observe(&catalog(app, "done", "04"), &managed)
                    .is_empty()
            );
            assert!(
                tracker
                    .observe(&catalog(app, "idle", "05"), &no_hq)
                    .is_empty()
            );
        }
    }
}
