use std::collections::VecDeque;

use collie::{
    backend::{Session, Target},
    worker::Connection,
};
use rune::Tx;

use crate::{State, command_ui::Catalog};

const LIMIT: usize = 20;
const WORKSPACES: [Layout; 4] = [Layout::Command, Layout::Today, Layout::Review, Layout::Epic];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Command,
    Today,
    Review,
    Epic,
}

impl Layout {
    pub(crate) fn shown(s: &State) -> Self {
        if s.epic.open {
            Self::Epic
        } else if s.today.open {
            Self::Today
        } else if s.review.open {
            Self::Review
        } else {
            Self::Command
        }
    }

    fn available(self, s: &State) -> bool {
        match self {
            Self::Command => true,
            Self::Today => s.today.worker.is_some(),
            Self::Review => s.review.worker.is_some(),
            Self::Epic => s.epic.worker.is_some(),
        }
    }

    fn open(self, s: &mut State, tx: &mut Tx) {
        match self {
            Self::Command => super::command(s, tx),
            Self::Today => s.show_today(tx),
            Self::Review => s.show_review(tx),
            Self::Epic => s.show_epic(tx),
        }
    }
}

pub(super) fn cycle_workspace(s: &mut State, tx: &mut Tx) -> bool {
    let current = Layout::shown(s);
    let next = WORKSPACES
        .into_iter()
        .cycle()
        .skip_while(|layout| *layout != current)
        .skip(1)
        .take(WORKSPACES.len() - 1)
        .find(|layout| layout.available(s));
    if let Some(layout) = next {
        if !tx.key_repeat() {
            layout.open(s, tx);
        }
        true
    } else {
        false
    }
}

struct Visit {
    layout: Layout,
    target: Option<Target>,
    window: Option<String>,
}

impl Visit {
    fn matches(&self, layout: Layout, target: Option<&Target>, window: Option<&str>) -> bool {
        self.layout == layout
            && match (self.target.as_ref(), target, self.window.as_deref(), window) {
                (Some(saved), Some(current), Some(saved_window), Some(current_window)) => {
                    saved.session == current.session && saved_window == current_window
                }
                _ => self.target.as_ref() == target,
            }
    }

    fn terminal(&self, sessions: &[Session]) -> Option<Target> {
        let target = self.target.as_ref()?;
        let session = sessions
            .iter()
            .find(|space| space.session_id == target.session)?;
        let window_id = self.window.as_deref();
        let window = session
            .windows
            .iter()
            .find(|window| Some(window.window_id.as_str()) == window_id);
        let blocks = session.blocks.iter().filter(|block| {
            block.terminal()
                && window_id.is_none_or(|id| block.window_id.as_deref() == Some(id))
                && window.is_none_or(|window| !window.minimized(&block.block_id))
        });
        let find = |id: &str| blocks.clone().find(|block| block.block_id == id);
        let block = find(&target.block).or_else(|| {
            let window = window?;
            window
                .focused_block_id
                .as_deref()
                .and_then(find)
                .or_else(|| blocks.clone().next())
        })?;
        Some(Target {
            session: target.session.clone(),
            block: block.block_id.clone(),
        })
    }
}

fn window_id<'a>(sessions: &'a [Session], target: Option<&Target>) -> Option<&'a str> {
    let target = target?;
    sessions
        .iter()
        .find(|space| space.session_id == target.session)?
        .blocks
        .iter()
        .find(|block| block.block_id == target.block)?
        .window_id
        .as_deref()
}

#[derive(Default)]
pub(crate) struct History {
    views: VecDeque<Visit>,
    spaces: VecDeque<String>,
}

impl History {
    fn remember(&mut self, layout: Layout, target: Option<&Target>, window: Option<&str>) {
        if let Some(head) = self
            .views
            .front_mut()
            .filter(|visit| visit.matches(layout, target, window))
            .filter(|visit| visit.window.is_some() || window.is_none())
        {
            if head.target.as_ref() != target {
                head.target = target.cloned();
            }
        } else {
            self.views
                .retain(|visit| !visit.matches(layout, target, window));
            self.views.push_front(Visit {
                layout,
                target: target.cloned(),
                window: window.map(str::to_owned),
            });
            self.views.truncate(LIMIT);
        }
        if let Some(session) = target.map(|target| &target.session)
            && self.spaces.front() != Some(session)
        {
            self.spaces.retain(|space| space != session);
            self.spaces.push_front(session.clone());
            self.spaces.truncate(LIMIT);
        }
    }
}

pub(crate) fn observe(s: &mut State) {
    if !matches!(s.snapshot.connection, Connection::Online(_)) || s.show_notifications {
        return;
    }
    let layout = Layout::shown(s);
    let target = s.snapshot.selected.as_ref();
    s.command
        .history
        .remember(layout, target, window_id(&s.snapshot.sessions, target));
}

/// Finder labels an exact terminal, so unlike Last view it may never
/// substitute a different pane for a closed or minimized terminal.
pub(in crate::command_ui) fn previous_terminal(s: &State) -> Option<Target> {
    s.command.history.views.iter().find_map(|visit| {
        if visit.layout != Layout::Command || visit.target == s.snapshot.selected {
            return None;
        }
        let live = visit.terminal(&s.snapshot.sessions)?;
        (visit.target.as_ref() == Some(&live)).then_some(live)
    })
}

pub(in crate::command_ui) fn previous_view(s: &mut State, tx: &mut Tx) {
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return;
    }
    observe(s);
    let current = Layout::shown(s);
    let target = s.snapshot.selected.as_ref();
    let window = window_id(&s.snapshot.sessions, target);
    let Some((layout, target)) = s
        .command
        .history
        .views
        .iter()
        .filter(|visit| !visit.matches(current, target, window) && visit.layout.available(s))
        .find_map(|visit| {
            let target = if visit.target.is_some() {
                Some(visit.terminal(&s.snapshot.sessions)?)
            } else if visit.layout != current {
                // A view recorded before a terminal existed can restore its layout.
                None
            } else {
                return None;
            };
            Some((visit.layout, target))
        })
    else {
        return;
    };
    s.set_notification_center_open(false);
    crate::ui::Drawer::dismiss(s);
    match (layout, target) {
        (Layout::Command, Some(target)) => s.show_task(&target, tx),
        (layout, target) => {
            if let Some(target) = target
                && Some(&target) != s.snapshot.selected.as_ref()
            {
                s.select(target, tx);
            }
            if current != layout {
                layout.open(s, tx);
            }
        }
    }
    observe(s);
}

pub(in crate::command_ui) fn previous_space(s: &mut State, tx: &mut Tx) {
    if !matches!(s.snapshot.connection, Connection::Online(_)) {
        return;
    }
    observe(s);
    let current = s.snapshot.selected.as_ref().map(|target| &target.session);
    let catalog = Catalog::new(s);
    if let Some(target) = s
        .command
        .history
        .spaces
        .iter()
        .filter(|space| Some(*space) != current)
        .find_map(|id| {
            let (space, tabs) = catalog
                .spaces
                .iter()
                .find(|(space, _)| &space.session_id == id)?;
            catalog.space_target(s, space, tabs)
        })
    {
        s.show_task(&target, tx);
        observe(s);
    }
}
