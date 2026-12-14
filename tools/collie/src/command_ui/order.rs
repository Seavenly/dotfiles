use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use rune::{Key, KeyEvent, Tx};

use super::{Catalog, CommandView, Tab};
use crate::State;

/// An agent row with its second line (an approval, a wait, a background view). Agent rows
/// move with Alt-Up and Alt-Down (`key`); there is no pointer reordering.
pub(super) const ROW_HEIGHT: f32 = super::sidebar::pt(34.0);
/// An agent row with only its title line, as most are.
pub(super) const LINE_HEIGHT: f32 = super::sidebar::pt(22.0);
/// Between rows of a group: tight, so a group reads as one block.
pub(super) const ROW_GAP: f32 = 1.0;
/// Above every group's heading but the first: wider than `ROW_GAP`, so the groups
/// stand apart.
pub(super) const GROUP_GAP: f32 = super::sidebar::pt(8.0);

/// Whether a task row keeps the order you give it. By status, a timed hold follows its
/// deadline instead, unless it is pinned: Pinned keeps your order whatever each task's state.
pub(super) fn manually_ordered(s: &State, tab: &Tab<'_>) -> bool {
    s.command.preferences.by_space || tab.pinned(s) || !tab.scheduled_hold()
}

/// The rows of one section a task moves among with Alt-Up and Alt-Down. A space lists
/// its pinned tasks first, so a task moves only among those on its side of the pins.
pub(super) struct Peers {
    pinned: Rc<[String]>,
    rest: Rc<[String]>,
}

impl Peers {
    pub(super) fn new(s: &State, tabs: &[&Tab<'_>]) -> Self {
        let side = |pinned: bool| {
            tabs.iter()
                .filter(|tab| tab.pinned(s) == pinned && manually_ordered(s, tab))
                .map(|tab| tab.block.block_id.clone())
                .collect()
        };
        Self {
            pinned: side(true),
            rest: side(false),
        }
    }

    /// The rows `tab` can move among, or none when it has no row to pass.
    pub(super) fn of(&self, s: &State, tab: &Tab<'_>) -> Option<Rc<[String]>> {
        let peers = if tab.pinned(s) {
            &self.pinned
        } else {
            &self.rest
        };
        (peers.len() > 1 && manually_ordered(s, tab)).then(|| peers.clone())
    }
}

/// Pins the task in `block`'s terminal, or unpins it if it is pinned.
pub(super) fn toggle_pinned(s: &mut State, block: &str, tx: &mut Tx) {
    let pinned = s
        .command
        .preferences
        .pinned_tasks
        .iter()
        .any(|id| id == active_order_id(s, block));
    set_pinned(s, block, !pinned, tx);
}

/// Pins or unpins the task in `block`'s terminal, keeping the keyboard cursor on its row
/// as the row moves into or out of Pinned.
pub(crate) fn set_pinned(s: &mut State, block: &str, pinned: bool, tx: &mut Tx) {
    reconcile(s);
    let id = active_order_id(s, block).to_owned();
    if s.command.preferences.pinned_tasks.contains(&id) == pinned {
        return;
    }
    CommandView::change(s, move |prefs| {
        prefs.pinned_tasks.retain(|pin| *pin != id);
        if pinned {
            prefs.pinned_tasks.push(id.clone());
        }
    });
    tx.scroll_into_view_in(super::sidebar::AGENTS, format!("block/{block}"));
    tx.announce(
        if pinned {
            "Task pinned"
        } else {
            "Task unpinned"
        },
        rune::LiveRegion::Polite,
    );
}

pub(crate) fn reconcile(s: &mut State) {
    if s.snapshot.sessions.is_empty()
        || !matches!(s.snapshot.connection, collie::worker::Connection::Online(_))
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
    // Only a complete catalog and HQ read can prove that an owner's task is gone.
    // Keep inactive keys in their existing positions until that host returns.
    if crate::servers::multiple(s) {
        let statuses = s
            .worker
            .as_ref()
            .map(|w| w.server_statuses())
            .unwrap_or_default();
        for server in crate::servers::list(s) {
            let ready = statuses.iter().any(|m| {
                m.id == server.id
                    && m.catalog_loaded
                    && m.catalog_error.is_none()
                    && matches!(m.connection, collie::worker::Connection::Online(_))
            });
            let hq_ready = !server.hq
                || s.hq_worker.as_ref().is_some_and(|h| {
                    h.last_read_for(&server.id).is_some()
                        && h.error_for(&server.id).is_none()
                        && h.archive_ready_for(&server.id)
                });
            if !ready || !hq_ready {
                known.extend(
                    prior
                        .iter()
                        .map(String::as_str)
                        .filter(|key| crate::server_id::server_of(key) == server.id),
                );
            }
        }
    }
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
    let pins = kept_pins(&s.command.preferences.pinned_tasks, &aliases, &next);
    let reordered = next != *prior;
    if pins != s.command.preferences.pinned_tasks {
        CommandView::change(s, move |prefs| prefs.pinned_tasks = pins.clone());
    }
    if reordered {
        CommandView::change(s, move |prefs| prefs.task_order = next.clone());
    }
}

/// Pins follow a terminal once HQ names its conversation, as its place in the order
/// does, and go when the order forgets the task.
fn kept_pins(pins: &[String], aliases: &HashMap<&str, &str>, order: &[String]) -> Vec<String> {
    let order: HashSet<_> = order.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    pins.iter()
        .map(|pin| aliases.get(pin.as_str()).copied().unwrap_or(pin))
        .filter(|pin| order.contains(pin) && seen.insert(*pin))
        .map(str::to_owned)
        .collect()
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
    fn pins_follow_a_named_conversation_and_drop_with_a_forgotten_task() {
        let pins = ["block:new", "closed", "codex", "claude"].map(str::to_owned);
        let aliases = HashMap::from([("block:new", "claude")]);
        let order = ["claude", "codex", "other"].map(str::to_owned);
        assert_eq!(kept_pins(&pins, &aliases, &order), ["claude", "codex"]);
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

#[cfg(feature = "desktop")]
pub(crate) fn saved_pin(s: &State, id: &str) -> bool {
    s.command
        .preferences
        .pinned_tasks
        .iter()
        .any(|key| key == id)
}
