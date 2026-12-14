use super::{ReviewState, Selection};
use crate::{
    State, theme,
    ui::{chrome_button, color, danger_button, label},
};
use collie::review::{Action, AgentReview, AgentReviewAction, Feed};
use rune::{El, Key, KeyEvent, Tx, col, row};

#[derive(Default)]
pub(super) struct Controls {
    expanded: bool,
    remove: Option<(String, String)>,
    changing: Option<Change>,
}

struct Change {
    slug: String,
    token: String,
    operation: AgentReviewAction,
}

impl Controls {
    pub(super) fn dismiss(&mut self) {
        self.expanded = false;
        self.remove = None;
    }

    fn confirms(&self, entry: &AgentReview) -> bool {
        self.remove.as_ref().is_some_and(|(slug, revision)| {
            slug == &entry.slug && entry.revision.as_ref() == Some(revision)
        })
    }
}

fn change(s: &mut State, operation: AgentReviewAction) {
    let primary = crate::servers::primary(s);
    if s.review.worker.as_ref().is_none_or(|worker| worker.primary_server() != primary)
        || s.hq_worker.as_ref().is_none_or(|worker| !worker.has_server(primary) || worker.error_for(primary).is_some())
    {
        s.review.message = Some("Reconnect the primary HQ server before changing this review.".into());
        return;
    }
    let r = &mut s.review;
    if r.worktree_actions.changing.is_some() {
        return;
    }
    let Some(entry) = r.worktree() else {
        return;
    };
    let Some(revision) = &entry.revision else {
        r.message = Some("Local review actions need a newer HQ service.".into());
        return;
    };
    let Some(worker) = &r.worker else {
        return;
    };
    let slug = entry.slug.clone();
    let token = entry.token.as_ref().unwrap_or(&entry.branch).clone();
    match worker.send(Action::AgentReview {
        slug: slug.clone(),
        revision: revision.clone(),
        operation,
    }) {
        Ok(()) => {
            r.message = None;
            r.worktree_actions.dismiss();
            r.worktree_actions.changing = Some(Change {
                slug,
                token,
                operation,
            });
        }
        Err(error) => r.message = Some(error.to_string()),
    }
}

fn toggle_approval(s: &mut State, _: &mut Tx) {
    let Some(entry) = s.review.worktree() else {
        return;
    };
    match entry.kind.as_deref() {
        Some("legacy") if entry.status == "approved" => change(s, AgentReviewAction::Unapprove),
        Some("legacy") if entry.health == "current" => change(s, AgentReviewAction::Approve),
        Some("legacy") => s.review.message = Some("The review worktree is unavailable.".into()),
        Some("manifest") => {
            s.review.message = Some("Pipeline reviews are approved through agent-flow.".into());
        }
        _ => s.review.message = Some("Local review actions need a newer HQ service.".into()),
    }
}

fn prepare_remove(s: &mut State) {
    let primary = crate::servers::primary(s);
    if s.review.worker.as_ref().is_none_or(|worker| worker.primary_server() != primary)
        || s.hq_worker.as_ref().is_none_or(|worker| !worker.has_server(primary) || worker.error_for(primary).is_some())
    {
        s.review.message = Some("Reconnect the primary HQ server before changing this review.".into());
        return;
    }
    let r = &mut s.review;
    if r.worktree_actions.changing.is_some() {
        return;
    }
    let Some(entry) = r.worktree() else {
        return;
    };
    let Some(revision) = &entry.revision else {
        r.message = Some("Local review actions need a newer HQ service.".into());
        return;
    };
    r.worktree_actions.remove = Some((entry.slug.clone(), revision.clone()));
    r.message = None;
}

fn confirm_remove(s: &mut State) {
    if s.review
        .worktree()
        .is_some_and(|entry| s.review.worktree_actions.confirms(entry))
    {
        change(s, AgentReviewAction::Remove);
    }
}

fn remove_shortcut(s: &mut State, _: &mut Tx) {
    if s.review
        .worktree()
        .is_some_and(|entry| s.review.worktree_actions.confirms(entry))
    {
        confirm_remove(s);
    } else {
        prepare_remove(s);
    }
}

pub(super) fn shortcut(event: &KeyEvent) -> Option<fn(&mut State, &mut Tx)> {
    let Key::Text(key) = &event.key else {
        return None;
    };
    let shift = rune::Mods {
        shift: true,
        ..Default::default()
    };
    match key.as_str() {
        "A" if event.mods == Default::default() || event.mods == shift => Some(toggle_approval),
        "x" if event.mods == Default::default() => Some(remove_shortcut),
        _ => None,
    }
}

pub(super) fn cancel(s: &mut State) -> bool {
    let controls = &mut s.review.worktree_actions;
    if controls.remove.take().is_some() {
        return true;
    }
    std::mem::take(&mut controls.expanded)
}

pub(super) fn complete(
    r: &mut ReviewState,
    slug: &str,
    result: &Result<Feed, String>,
) -> Option<String> {
    let change = r.worktree_actions.changing.take()?;
    if change.slug != slug || r.selection.as_ref() != Some(&Selection::Worktree(change.slug)) {
        return None;
    }
    if let Err(error) = result {
        return Some(error.clone());
    }
    let caption = match change.operation {
        AgentReviewAction::Approve => "Approved",
        AgentReviewAction::Unapprove => "Unapproved",
        AgentReviewAction::Remove => "Removed from Agent reviews",
    };
    Some(format!("{caption} · {}", change.token))
}

pub(super) fn button(r: &ReviewState, entry: &AgentReview) -> Option<El> {
    entry.revision.as_ref()?;
    if r.worktree_actions.changing.is_some() {
        return Some(label("Updating local review…"));
    }
    let expanded = r.worktree_actions.expanded || r.worktree_actions.confirms(entry);
    Some(
        chrome_button(
            "review-worktree-actions",
            "Queue entry",
            expanded,
            |s, _| {
                let controls = &mut s.review.worktree_actions;
                controls.expanded = !(controls.expanded || controls.remove.is_some());
                controls.remove = None;
            },
        )
        .label("Queue entry actions")
        .help("Manage this entry in Agent reviews")
        .expanded(expanded),
    )
}

pub(super) fn panel(r: &ReviewState, entry: &AgentReview) -> Option<El> {
    let controls = &r.worktree_actions;
    if controls.confirms(entry) {
        return Some(
            col()
                .key("review-remove-worktree-panel")
                .gap(6.0)
                .padding(8.0)
                .radius(4.0)
                .fill(color(theme::PANEL))
                .on_key(|s: &mut State, event, tx| {
                    if event.key == Key::Escape && event.mods == Default::default() && cancel(s) {
                        tx.focus("review-worktree-actions", true);
                        return true;
                    }
                    false
                })
                .child(label("Remove this entry from Agent reviews?").wrap())
                .child(label("The worktree and review files stay on the Rex host.").wrap())
                .child(
                    row()
                        .gap(6.0)
                        .flex_wrap()
                        .child(
                            danger_button(
                                "review-remove-worktree-confirm",
                                "Remove entry",
                                |s, _| {
                                    confirm_remove(s);
                                },
                            )
                            .h(28.0),
                        )
                        .child(chrome_button(
                            "review-remove-worktree-cancel",
                            "Cancel",
                            false,
                            |s, tx| {
                                cancel(s);
                                tx.focus("review-worktree-actions", tx.by_keys());
                            },
                        )),
                ),
        );
    }
    if !controls.expanded || controls.changing.is_some() {
        return None;
    }
    let mut actions = row().gap(6.0).items_center().flex_wrap();
    if entry.kind.as_deref() == Some("legacy")
        && (entry.health == "current" || entry.status == "approved")
    {
        actions = actions.child(chrome_button(
            "review-approve-worktree",
            if entry.status == "approved" {
                "Unapprove"
            } else {
                "Approve"
            },
            false,
            toggle_approval,
        ));
    } else if entry.kind.as_deref() == Some("manifest") {
        actions = actions.child(label("Pipeline approval is managed by agent-flow."));
    }
    Some(
        actions
            .child(chrome_button(
                "review-copy-worktree",
                "Copy token",
                false,
                |s, tx| {
                    s.copy_review_reference(tx);
                },
            ))
            .child(chrome_button(
                "review-remove-worktree",
                "Remove from queue…",
                false,
                |s, tx| {
                    prepare_remove(s);
                    tx.focus_when_shown("review-remove-worktree-cancel", true);
                },
            )),
    )
}
