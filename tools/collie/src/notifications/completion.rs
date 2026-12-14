use collie::hq::Agent;
#[cfg(any(target_os = "android", test))]
use collie::hq::AgentPhase;

pub(super) fn agent_id(id: &str) -> Option<&str> {
    let (agent, revision) = crate::server_id::local(id)
        .strip_prefix("done-")?
        .split_once('-')?;
    (agent.len() == 32
        && agent.bytes().all(|byte| byte.is_ascii_hexdigit())
        && revision.parse::<u64>().is_ok_and(|revision| revision > 0))
    .then_some(agent)
}

#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub(super) struct Tracker {
    previous: Option<std::collections::HashMap<String, u64>>,
    last_observed: u64,
}

#[cfg(any(target_os = "android", test))]
impl Tracker {
    pub(super) fn observe<'a>(
        &mut self,
        agents: &'a [Agent],
        now: u64,
    ) -> Vec<(&'a Agent, String)> {
        let previous = self.previous.take();
        let mut current = std::collections::HashMap::with_capacity(agents.len());
        let mut completed = Vec::new();
        for agent in agents.iter().filter(|agent| {
            agent.archived_at.is_none() && !agent.background_viewer && !agent.starting
        }) {
            let revision = agent.phase_revision;
            current.insert(agent.id.clone(), revision);
            let Some(previous) = previous.as_ref() else {
                continue;
            };
            let changed = previous.get(&agent.id).map_or_else(
                || {
                    agent
                        .phase_changed_at
                        .is_some_and(|at| at > self.last_observed)
                },
                |previous| revision > *previous,
            );
            if agent.phase == AgentPhase::Done && changed {
                let id = format!("done-{}-{revision}", agent.id);
                if agent_id(&id).is_some() {
                    completed.push((agent, id));
                }
            }
        }
        self.previous = Some(current);
        self.last_observed = now;
        completed
    }
}

pub(super) fn matches(id: &str, agent: &Agent) -> bool {
    agent.archived_at.is_none()
        && !agent.background_viewer
        && agent_id(id).is_some_and(|local| {
            crate::server_id::qualify(crate::server_id::server_of(id), local) == agent.id
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, provider: &str, phase: &str, revision: u64) -> Agent {
        serde_json::from_value(serde_json::json!({
            "id": id.repeat(32), "provider": provider, "phase": phase,
            "phase_revision": revision, "phase_changed_at": 10 + revision,
            "title": provider, "session": "s", "block": "b", "starting": false
        }))
        .unwrap()
    }

    #[test]
    fn completion_opens_only_on_the_originating_server() {
        use crate::server_id::qualify;
        let primary = agent("a", "codex", "done", 1);
        let mut secondary = primary.clone();
        secondary.id = qualify("work", &primary.id);
        let id = format!("done-{}-1", primary.id);
        let remote = qualify("work", &id);
        assert!(matches(&remote, &secondary));
        assert!(!matches(&remote, &primary));
        assert!(!matches(&id, &secondary));
    }

    #[test]
    fn completion_alerts_seed_history_and_fire_once_per_turn_for_each_provider() {
        let mut tracker = Tracker::default();
        let mut agents = [
            agent("a", "claude", "done", 1),
            agent("b", "codex", "working", 1),
        ];
        assert!(tracker.observe(&agents, 12).is_empty());
        agents[0].phase = AgentPhase::Working;
        agents[0].phase_revision = 2;
        assert!(tracker.observe(&agents, 13).is_empty());
        agents[0].phase = AgentPhase::Done;
        agents[0].phase_revision = 3;
        agents[1].phase = AgentPhase::Done;
        agents[1].phase_revision = 2;
        let completed = tracker.observe(&agents, 14);
        assert_eq!(completed.len(), 2);
        assert!(matches(&completed[1].1, &agents[1]));
        assert!(!matches(&completed[1].1, &agents[0]));
        assert!(tracker.observe(&agents, 15).is_empty());
        agents[1].phase = AgentPhase::Idle;
        agents[1].phase_revision = 3;
        assert!(tracker.observe(&agents, 16).is_empty());
    }
}
