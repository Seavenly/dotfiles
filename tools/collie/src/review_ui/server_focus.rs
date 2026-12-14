//! Only one Rex connection streams live terminal surfaces. A Review visit
//! temporarily borrows it without changing the user's primary configuration.
use super::{Detail, ReviewState, Selection};
use crate::State;
use collie::{backend::Target, server_id::server_of};

pub(super) struct Visit {
    previous: String,
    owner: String,
}

impl Visit {
    fn restore_to(self, active: &str) -> Option<String> {
        (self.owner == active && self.previous != active).then_some(self.previous)
    }
}

pub(super) fn matches(target: &Target, server: &str) -> bool {
    server_of(&target.session) == server && server_of(&target.block) == server
}

impl ReviewState {
    pub(super) fn preview_owner(&self) -> &str {
        match &self.selection {
            Some(Selection::Local { target, .. }) => server_of(&target.session),
            #[cfg(collie_webview)]
            Some(Selection::Report(id)) => server_of(id),
            _ if !matches!(self.detail, Detail::Tuicr(_)) => self
                .question_agent
                .as_deref()
                .map(server_of)
                .unwrap_or(&self.primary),
            _ => &self.primary,
        }
    }
}

impl State {
    // Wait for the final selection in a UI action. Entering Review and then
    // selecting a local patch must not briefly activate an unrelated server.
    pub(super) fn follow_review_server(&mut self) -> bool {
        if !self.review.open || self.review.worker.is_none() || !crate::servers::multiple(self) {
            return false;
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let owner = self.review.preview_owner();
        if self
            .review
            .server_visit
            .as_ref()
            .is_some_and(|visit| visit.owner == owner)
        {
            return false;
        }
        let active = worker.active_server();
        let changed = active != owner;
        if changed && worker.focus_server(owner).is_err() {
            return false;
        }
        let owner = owner.to_owned();
        let previous = self
            .review
            .server_visit
            .take()
            .map_or(active, |v| v.previous);
        self.review.server_visit = Some(Visit { previous, owner });
        if changed {
            self.reset_review_routes();
        }
        changed
    }

    pub(super) fn release_review_server(&mut self) {
        if let Some(visit) = self.review.server_visit.take()
            && let Some(worker) = &self.worker
            && let Some(previous) = visit.restore_to(&worker.active_server())
        {
            let _ = worker.focus_server(&previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie::{server_id::qualify, worktree::DiffScope};

    #[test]
    fn hosted_review_uses_primary_and_local_diff_stays_with_its_terminal() {
        let mut review = ReviewState {
            primary: "office".into(),
            selection: Some(Selection::Pull("org/repo#3".into())),
            ..Default::default()
        };
        let mut target = Target {
            session: qualify("lab", "s"),
            block: qualify("lab", "b"),
        };
        assert_eq!(review.preview_owner(), "office");
        assert!(!matches(&target, review.preview_owner()));
        review.selection = Some(Selection::Local {
            target: target.clone(),
            root: "/src".into(),
            scope: DiffScope::Unstaged,
        });
        assert!(matches(&target, review.preview_owner()));
        target.block = "b".into();
        assert!(!matches(&target, review.preview_owner()));
    }

    #[test]
    fn leaving_restores_only_a_focus_change_owned_by_review() {
        let visit = || Visit {
            previous: "".into(),
            owner: "lab".into(),
        };
        assert_eq!(visit().restore_to("lab").as_deref(), Some(""));
        assert_eq!(visit().restore_to("other"), None);
    }
}
