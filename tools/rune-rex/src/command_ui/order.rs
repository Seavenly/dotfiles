use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use rune::{Drag, Key, KeyEvent, Phase, Tx};

use super::{Catalog, CommandView, Tab};
use crate::State;

pub(super) const ROW_HEIGHT: f32 = 36.0;
pub(super) const ROW_GAP: f32 = 2.0;

pub(super) fn manually_ordered(s: &State, tab: &Tab<'_>) -> bool {
    s.command.preferences.by_space || !tab.scheduled_hold()
}

pub(super) fn peers(s: &State, tabs: &[&Tab<'_>]) -> Rc<[String]> {
    tabs.iter()
        .filter(|tab| manually_ordered(s, tab))
        .map(|tab| tab.block.block_id.clone())
        .collect()
}

pub(super) struct Reordering {
    source: String,
    peers: Rc<[String]>,
    destination: Option<(String, bool)>,
    inline: Option<InlinePulls>,
}

struct InlinePulls {
    after: usize,
    extent: f32,
}

impl Reordering {
    fn steps(&self, dy: f32) -> isize {
        let pitch = ROW_HEIGHT + ROW_GAP;
        let Some(inline) = &self.inline else {
            return (dy / pitch).round() as isize;
        };
        let Some(source) = self.peers.iter().position(|peer| peer == &self.source) else {
            return 0;
        };
        let center = |index| {
            index as f32 * pitch
                + if index > inline.after {
                    inline.extent
                } else {
                    0.0
                }
        };
        let pointer = center(source) + dy;
        let nearest = (0..self.peers.len())
            .min_by(|&a, &b| {
                (center(a) - pointer)
                    .abs()
                    .total_cmp(&(center(b) - pointer).abs())
                    .then_with(|| source.abs_diff(b).cmp(&source.abs_diff(a)))
            })
            .unwrap_or(source);
        nearest as isize - source as isize
    }
}

pub(crate) fn reconcile(s: &mut State) {
    if s.snapshot.sessions.is_empty()
        || !matches!(
            s.snapshot.connection,
            rune_rex_prototype::worker::Connection::Online(_)
        )
    {
        return;
    }
    let mut known: HashSet<_> = s
        .snapshot
        .sessions
        .iter()
        .flat_map(|space| space.blocks.iter().map(|block| block.block_id.as_str()))
        .collect();
    let mut aliases = HashMap::new();
    for agent in &s.attention.agents {
        aliases.insert(agent.target.block.as_str(), agent.id.as_str());
    }
    known.extend(s.attention.agents.iter().map(|agent| agent.id.as_str()));

    let prior = &s.command.preferences.task_order;
    for key in prior {
        if s.archive.find_agent(key).is_some() {
            known.insert(key);
        } else if !known.contains(key.as_str())
            && let Some(agent) = s.archive.with_block(key).next()
        {
            aliases.entry(key).or_insert(&agent.id);
            known.insert(&agent.id);
        }
    }
    let catalog = Catalog::new(s);
    let next = ordered_tasks(
        prior,
        &aliases,
        &known,
        catalog
            .all()
            .filter(|tab| tab.group.is_some())
            .map(|tab| tab.order_id()),
        s.hq_expected() && (!s.attention_loaded || s.archive_loading()),
    );
    if next != *prior {
        CommandView::change(s, move |prefs| prefs.task_order = next.clone());
    }
}

fn ordered_tasks<'a>(
    prior: &'a [String],
    aliases: &HashMap<&'a str, &'a str>,
    known: &HashSet<&str>,
    active: impl Iterator<Item = &'a str>,
    keep_unknown: bool,
) -> Vec<String> {
    let prior_keys: HashSet<_> = prior.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let kept: Vec<_> = prior
        .iter()
        .map(String::as_str)
        .filter_map(|old| {
            let key = aliases.get(old).copied().unwrap_or(old);
            // A freshly opened terminal can briefly appear before HQ identifies
            // its conversation. Its provisional slot must not replace a saved one.
            if key != old && prior_keys.contains(key) {
                return None;
            }
            ((keep_unknown || known.contains(key)) && seen.insert(key)).then_some(key)
        })
        .collect();
    active
        .filter(|id| seen.insert(*id))
        .chain(kept)
        .map(str::to_owned)
        .collect()
}

fn active_order_id<'a>(s: &'a State, block: &'a str) -> &'a str {
    s.attention
        .agents
        .iter()
        .find(|agent| agent.archived_at.is_none() && agent.target.block == block)
        .map_or(block, |agent| agent.id.as_str())
}

pub(super) fn marker(s: &State, block: &str) -> Option<bool> {
    let (destination, after) = s.command.reordering.as_ref()?.destination.as_ref()?;
    (destination == block).then_some(*after)
}

fn destination(source: &str, peers: &[String], direction: isize) -> Option<(String, bool)> {
    let start = peers.iter().position(|peer| peer == source)?;
    let end = start
        .saturating_add_signed(direction)
        .min(peers.len().saturating_sub(1));
    (end != start).then(|| (peers[end].clone(), end > start))
}

fn apply(s: &mut State, source: &str, target: &str, after: bool, tx: &mut Tx) {
    reconcile(s);
    let mut order = s.command.preferences.task_order.clone();
    let source_id = active_order_id(s, source);
    let target_id = active_order_id(s, target);
    let Some(from) = order.iter().position(|id| id == source_id) else {
        return;
    };
    let moved = order.remove(from);
    let Some(to) = order.iter().position(|id| id == target_id) else {
        return;
    };
    order.insert(to + usize::from(after), moved);
    if order != s.command.preferences.task_order {
        CommandView::change(s, move |prefs| prefs.task_order = order.clone());
        tx.scroll_into_view_in(super::sidebar::AGENTS, format!("block/{source}"));
        tx.announce("Task moved", rune::LiveRegion::Polite);
    }
}

pub(super) fn drag(s: &mut State, source: &str, peers: &Rc<[String]>, event: &Drag, tx: &mut Tx) {
    match event.phase {
        Phase::Down => {
            let inline = s.snapshot.selected.as_ref().and_then(|target| {
                let after = peers.iter().position(|peer| peer == &target.block)?;
                let extent = super::pulls::sidebar_height(s, target)? + ROW_GAP;
                Some(InlinePulls { after, extent })
            });
            s.command.reordering = Some(Reordering {
                source: source.to_owned(),
                peers: peers.clone(),
                destination: None,
                inline,
            });
        }
        Phase::Move => {
            if let Some(held) = &mut s.command.reordering {
                held.destination = destination(&held.source, &held.peers, held.steps(event.dy));
            }
        }
        Phase::Up => {
            let Some(held) = s.command.reordering.take() else {
                return;
            };
            if !event.cancelled()
                && event.dx.abs() < 220.0
                && let Some((target, after)) = held.destination
                && peers.iter().any(|peer| peer == &target)
            {
                apply(s, &held.source, &target, after, tx);
            }
        }
    }
}

pub(super) fn key(
    s: &mut State,
    source: &str,
    peers: &[String],
    key: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if key.mods.alt == key.mods.shift || key.mods.cmd || key.mods.ctrl || key.mods.logo {
        return false;
    }
    let direction = match key.key {
        Key::Up => -1,
        Key::Down => 1,
        _ => return false,
    };
    if let Some((target, after)) = destination(source, peers, direction) {
        apply(s, source, &target, after, tx);
        tx.focus(format!("block/{source}"), true);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_position_precedes_a_resumed_panes_provisional_position() {
        let previous = [
            "block:new",
            "block:legacy",
            "codex",
            "claude",
            "block:closed",
        ]
        .map(str::to_owned);
        let aliases = HashMap::from([("block:new", "claude"), ("block:legacy", "existing")]);
        let known = HashSet::from(["existing", "claude", "codex"]);
        let order = ordered_tasks(
            &previous,
            &aliases,
            &known,
            ["claude", "existing", "new"].into_iter(),
            false,
        );
        assert_eq!(order, ["new", "existing", "codex", "claude"]);
    }

    #[test]
    fn starting_before_hq_preserves_orders_it_hasnt_verified_yet() {
        let previous = ["block:legacy", "claude", "codex"].map(str::to_owned);
        let order = ordered_tasks(
            &previous,
            &HashMap::new(),
            &HashSet::new(),
            ["block:new"].into_iter(),
            true,
        );
        assert_eq!(order, ["block:new", "block:legacy", "claude", "codex"]);
    }
}
