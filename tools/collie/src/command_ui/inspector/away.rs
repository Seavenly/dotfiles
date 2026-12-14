//! A foreground transition can arrive before the next HQ snapshot. Compare both
//! the latest cached state and the first refresh with the same pre-blur baseline.
//! Keep event identities, never a second copy of task bodies or conversation history.
use std::collections::HashSet;

use collie::hq::{AgentPhase, Attention};
use rune::{El, col, row, text};

use crate::{
    State, theme,
    ui::{chrome_button, color, controls::target_size, font, label},
};

#[derive(Clone, Eq, Hash, PartialEq)]
enum Signal {
    Request(String),
    Ready(String),
    Reply(String, u64),
    Update(String, u64),
    Report(String, Option<u64>, Option<String>),
    Returned(String, u32),
}

fn signals(data: &Attention) -> HashSet<Signal> {
    let mut items = HashSet::new();
    for request in &data.questions {
        items.insert(Signal::Request(request.id.clone()));
    }
    for wait in &data.waits {
        if wait.ready && !wait.id.is_empty() {
            items.insert(Signal::Ready(wait.id.clone()));
        }
    }
    for agent in data
        .agents
        .iter()
        .filter(|agent| agent.archived_at.is_none())
    {
        if agent.phase == AgentPhase::Done {
            items.insert(Signal::Reply(agent.id.clone(), agent.phase_revision));
        } else if let Some(update) = &agent.standing {
            items.insert(Signal::Update(agent.id.clone(), update.updated));
        }
        if let Some(team) = &agent.delegation
            && team.returned > 0
        {
            items.insert(Signal::Returned(agent.id.clone(), team.returned));
        }
    }
    for report in &data.reports {
        items.insert(Signal::Report(
            report.id.clone(),
            report.modified,
            report.revision.clone(),
        ));
    }
    items
}

#[derive(Default)]
pub(super) struct Away {
    before: Option<HashSet<Signal>>,
    changes: HashSet<Signal>,
}

impl Away {
    fn refresh(&mut self, data: &Attention, complete: bool) {
        if self.before.is_none() && self.changes.is_empty() {
            return;
        }
        let now = signals(data);
        self.changes.retain(|change| now.contains(change));
        if let Some(before) = &self.before {
            self.changes.extend(now.difference(before).cloned());
        }
        if complete {
            self.before = None;
        }
    }

    fn summary(&self) -> String {
        let mut counts = [0; 6];
        for item in &self.changes {
            counts[match item {
                Signal::Request(_) => 0,
                Signal::Ready(_) => 1,
                Signal::Reply(..) => 2,
                Signal::Update(..) => 3,
                Signal::Report(..) => 4,
                Signal::Returned(..) => 5,
            }] += 1;
        }
        counts
            .into_iter()
            .zip([
                ("request", "requests"),
                ("ready wait", "ready waits"),
                ("reply", "replies"),
                ("task update", "task updates"),
                ("report", "reports"),
                ("team update", "team updates"),
            ])
            .filter(|(n, _)| *n != 0)
            .map(|(n, (one, many))| format!("{n} {}", if n == 1 { one } else { many }))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

pub(crate) fn window_focus(s: &mut State, focused: bool) {
    if !s.attention_loaded || s.window_focused == Some(focused) {
        return;
    }
    let away = &mut s.command.inspector.away;
    if focused {
        away.refresh(&s.attention, false);
    } else {
        away.before = Some(signals(&s.attention));
    }
}

pub(crate) fn refreshed(s: &mut State) {
    if s.window_focused != Some(false) {
        s.command.inspector.away.refresh(&s.attention, true);
    }
}

pub(super) fn view(s: &State, touch: bool) -> Option<El> {
    let away = &s.command.inspector.away;
    if away.changes.is_empty() || s.window_focused == Some(false) {
        return None;
    }
    Some(
        col()
            .key("attention-away")
            .w_full()
            .min_w(0.0)
            .gap(2.0)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(4.0)
                    .child(
                        text("While away")
                            .font(font(12.0, 600.0))
                            .color(color(theme::TEXT))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(
                        chrome_button("attention-away-clear", "Clear", false, |s, tx| {
                            s.command.inspector.away = Away::default();
                            tx.focus_when_shown("attention-all", tx.by_keys());
                        })
                        .h(target_size(touch, 23.0))
                        .px(6.0)
                        .press_on_return()
                        .label("Clear summary only")
                        .help("Keep all requests and notifications open"),
                    ),
            )
            .child(label(away.summary()).key("attention-away-summary").wrap()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_refresh_after_resume_counts_new_open_requests_once_and_drops_resolved_items() {
        let mut data = Attention::default();
        let question = |id: &str| {
            serde_json::from_value(serde_json::json!({
                "id": id, "body": "Draft?", "session": "s", "block": "b"
            }))
            .unwrap()
        };
        data.questions.push(question("old"));
        let mut away = Away {
            before: Some(signals(&data)),
            ..Default::default()
        };
        data.questions.push(question("during"));
        away.refresh(&data, false);
        assert_eq!(away.summary(), "1 request");
        data.questions.push(question("late"));
        away.refresh(&data, true);
        assert_eq!(away.summary(), "2 requests");
        data.questions.retain(|item| item.id != "during");
        data.questions.push(question("foreground"));
        away.refresh(&data, true);
        assert_eq!(away.summary(), "1 request");
    }
}
