//! Delegation is scoped to the current root turn. A child has no independent
//! terminal in Rex, so the individual rows are deliberately read-only.
use collie::hq::Provider;
use rune::{El, col, row, text};

use crate::{
    State,
    command_ui::{Delegated, Tab, delegated_task},
    theme,
    ui::{color, font, label},
};

pub(super) fn team(tab: &Tab<'_>) -> Option<El> {
    let agent = tab.agent?;
    let mut rows = Vec::new();
    let (total, returned) = match agent.provider {
        Provider::Codex => {
            let team = agent.delegation.as_ref().filter(|d| d.started > 0)?;
            for child in &team.children {
                let tag = child
                    .id
                    .get(child.id.len().saturating_sub(6)..)
                    .unwrap_or(&child.id);
                rows.push((
                    format!("Agent · {tag}"),
                    child.id.as_str(),
                    child.returned == 1,
                ));
            }
            (team.started, team.returned)
        }
        Provider::Claude => {
            for status in &tab.block.statuses {
                if status.state != "working" || !status.application().starts_with("claude") {
                    continue;
                }
                let Some(kind) = delegated_task(&status.id) else {
                    continue;
                };
                let name = if !status.title.is_empty() {
                    status.title.as_str()
                } else if kind == Delegated::Workflow {
                    "Workflow"
                } else {
                    "Subagent"
                };
                rows.push((name.to_owned(), status.id.as_str(), false));
            }
            if rows.is_empty() {
                return None;
            }
            (rows.len() as u32, 0)
        }
    };
    let heading = if agent.provider == Provider::Codex {
        format!("{returned} of {total} returned")
    } else {
        format!("{total} running")
    };
    Some(
        col()
            .key("attention-team")
            .gap(5.0)
            .w_full()
            .min_w(0.0)
            .child(
                text(&agent.title)
                    .font(font(12.0, 600.0))
                    .color(color(theme::TEXT))
                    .truncate(),
            )
            .child(label(format!("Delegated · {heading}")).wrap())
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, (name, id, done))| {
                        row()
                            .key(format!("attention-child/{index}"))
                            .w_full()
                            .min_w(0.0)
                            .items_center()
                            .gap(6.0)
                            .pl(9.0)
                            .child(
                                text(name)
                                    .help(id)
                                    .font(font(11.5, 450.0))
                                    .color(color(theme::TEXT))
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(
                                text(if done { "Returned" } else { "Running" })
                                    .font(font(10.5, 500.0))
                                    .color(color(if done { theme::DONE } else { theme::WORKING })),
                            )
                    }),
            ),
    )
}

pub(super) fn active(s: &State, catalog: &crate::command_ui::Catalog<'_>) -> Option<El> {
    catalog.all().find(|tab| tab.is_current(s)).and_then(team)
}
