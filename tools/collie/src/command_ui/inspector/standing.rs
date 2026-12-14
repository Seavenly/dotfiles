use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use collie::{
    backend::Target,
    hq::{Agent, AgentPhase, Question, StandingSource},
};
use rune::{El, GrowthSpec, Key, Tx, col, row, text};

use super::attention::{CARD_RING, OUTER_SCROLL, card, move_focus};
use crate::{
    State,
    command_ui::navigation,
    theme,
    ui::{color, dot, font, label, relative_age, terminal_for},
};

pub(super) const ACTIVE: &str = "task-standing";
const ROW_HEIGHT: f32 = 44.0;

fn changed(agent: &Agent) -> u64 {
    let standing = agent.standing.as_ref().map_or(0, |item| item.updated);
    if agent.phase == AgentPhase::Done {
        return agent.phase_changed_at.unwrap_or_default().max(standing);
    }
    standing
}

fn updated(agent: &Agent, now: u64) -> Option<El> {
    relative_age(changed(agent), now).map(|age| {
        text(age)
            .font(font(10.0, 500.0).mono())
            .color(color(theme::MUTED))
    })
}

pub(super) fn active(s: &State, now: u64) -> Option<El> {
    let target = s.snapshot.selected.as_ref()?;
    let agent = s
        .attention
        .agents
        .iter()
        .find(|agent| &agent.target == target && agent.archived_at.is_none())?;
    let standing = agent.standing.as_ref()?;
    let title = if standing.source == StandingSource::Reply {
        "Last reply"
    } else {
        "Where it stands"
    };
    let heading = |title: &str| {
        text(title)
            .font(font(11.0, 500.0))
            .color(color(theme::MUTED))
    };
    let mut contents = col()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .child(heading(title).key("standing-heading").shrink().truncate())
                .children(
                    relative_age(standing.updated, now)
                        .map(|age| heading(&format!(" · {age}")).key("standing-updated")),
                ),
        )
        .child(
            text(&standing.summary)
                .key("standing-summary")
                .font(font(12.0, 400.0))
                .color(color(theme::TEXT))
                .wrap(),
        );
    if !standing.decisions.is_empty() {
        // Each decision is its own item: more space between them than between the lines
        // of one, so a list of wrapped sentences doesn't read as one paragraph.
        let decisions = standing
            .decisions
            .iter()
            .enumerate()
            .map(|(index, decision)| {
                text(decision)
                    .key(format!("standing-decision/{index}"))
                    .font(font(12.0, 400.0))
                    .color(color(theme::TEXT))
                    .wrap()
            });
        contents = contents.child(heading("Decided on its own").pt(8.0)).child(
            col()
                .key("standing-decisions")
                .w_full()
                .min_w(0.0)
                .gap(10.0)
                .children(decisions),
        );
    }
    Some(
        card(contents)
            .key(ACTIVE)
            .role("group")
            .label(title)
            .focusable(true)
            .focus_ring(1.0, CARD_RING, color(theme::LINK))
            .on_key(|s, event, tx| move_focus(s, event, tx, None)),
    )
}

fn open(s: &mut State, tx: &mut Tx, id: &str) {
    let target = s
        .attention
        .agents
        .iter()
        .find(|agent| {
            agent.id == id
                && agent.archived_at.is_none()
                && (agent.standing.is_some() || agent.phase == AgentPhase::Done)
        })
        .map(|agent| (agent.target.clone(), agent.standing.is_some()));
    if let Some((target, has_summary)) = target
        && terminal_for(s, &target).is_some()
    {
        let drawer = s.compact_drawer.is_some();
        s.open_terminal(&target, tx);
        if has_summary && !drawer && s.snapshot.selected.as_ref() == Some(&target) {
            tx.focus_when_shown(ACTIVE, true);
            tx.scroll_into_view_in(OUTER_SCROLL, ACTIVE);
        }
    }
}

pub(super) fn entry_key(id: &str) -> String {
    format!("standing-agent/{id}")
}

fn entry(agent: &Agent, now: u64, asks: usize, number: Option<usize>) -> El {
    let summary = agent
        .standing
        .as_ref()
        .map_or("New reply in terminal", |item| item.summary.as_str());
    let id = agent.id.clone();
    let keyboard = id.clone();
    let key = entry_key(&id);
    let focus = key.clone();
    let dot_state = match agent.phase {
        AgentPhase::Working => "working",
        AgentPhase::Done => "done",
        AgentPhase::Idle => "idle",
    };
    col()
        .w_full()
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(5.0)
                .items_center()
                .children(number.map(|number| {
                    navigation::agent_number(number, &agent.title)
                        .key(format!("standing-agent-number/{id}"))
                }))
                .child(dot(dot_state))
                .child(
                    text(&agent.title)
                        .font(font(12.0, 600.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .children((asks > 0).then(|| {
                    text(if asks == 1 {
                        "?".into()
                    } else {
                        format!("?{asks}")
                    })
                    .key(format!("standing-asks/{id}"))
                    .font(font(10.5, 650.0).mono())
                    .color(color(theme::BLOCKED))
                    .help(format!(
                        "{asks} open {}",
                        if asks == 1 { "request" } else { "requests" }
                    ))
                }))
                .children(updated(agent, now)),
        )
        .child(label(summary.lines().next().unwrap_or_default()).truncate())
        .fill(color(theme::PANEL))
        .radius(4.0)
        .padding(5.0)
        .key(key)
        .h(ROW_HEIGHT)
        .role("button")
        .label(format!("Read task update for {}", agent.title))
        .help(summary)
        .hover(color(theme::SELECTED))
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press(
            "standing-agent",
            move |s: &mut State, tx| open(s, tx, &id),
        ))
        .on_key(move |s: &mut State, event, tx| {
            if event.key == Key::Enter && event.mods == Default::default() {
                if !tx.key_repeat() {
                    open(s, tx, &keyboard);
                }
                true
            } else {
                move_focus(s, event, tx, Some(&focus))
            }
        })
}

pub(super) fn entries(s: &State) -> Vec<(usize, &Agent)> {
    let live: HashSet<_> = s
        .snapshot
        .sessions
        .iter()
        .flat_map(|session| {
            session
                .blocks
                .iter()
                .filter(|block| block.terminal())
                .map(|block| (session.session_id.as_str(), block.block_id.as_str()))
        })
        .collect();
    let mut items: Vec<_> = s
        .attention
        .agents
        .iter()
        .enumerate()
        .filter(|(_, agent)| {
            agent.archived_at.is_none()
                && s.snapshot.selected.as_ref() != Some(&agent.target)
                && live.contains(&(agent.target.session.as_str(), agent.target.block.as_str()))
        })
        .filter(|(_, agent)| agent.phase == AgentPhase::Done || agent.standing.is_some())
        .collect();
    items.sort_by_key(|(_, agent)| {
        (
            agent.phase != AgentPhase::Done,
            std::cmp::Reverse(changed(agent)),
            agent.title.as_str(),
        )
    });
    items
}

pub(super) fn other_tasks(
    s: &State,
    now: u64,
    questions: &[&Question],
    numbers: &HashMap<Target, usize>,
) -> Option<El> {
    let items = entries(s);
    if items.is_empty() {
        return None;
    }
    let mut asks = HashMap::new();
    for question in questions {
        *asks.entry(&question.target).or_insert(0) += 1;
    }
    struct Row {
        position: usize,
        asks: usize,
        number: Option<usize>,
    }
    let rows: Rc<[Row]> = items
        .into_iter()
        .map(|(position, agent)| Row {
            position,
            asks: asks.get(&agent.target).copied().unwrap_or(0),
            number: numbers.get(&agent.target).copied(),
        })
        .collect();
    let keys = Rc::clone(&rows);
    let list = col()
        .key("standing-list")
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(super::section_heading(
            "Catch up",
            rows.len(),
            theme::MUTED,
            "Unread replies first, then recent task updates",
        ))
        .child(
            col()
                .key("standing-rows")
                .w_full()
                .gap(2.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    rows.len(),
                    ROW_HEIGHT,
                    move |s: &State, row| {
                        entry_key(&s.attention.agents[keys[row].position].id).into()
                    },
                    move |s: &State, row| {
                        let row = &rows[row];
                        let agent = &s.attention.agents[row.position];
                        entry(agent, now, row.asks, row.number)
                    },
                )
                .virtual_overscan(1.0, 0.6),
        );
    Some(list)
}
