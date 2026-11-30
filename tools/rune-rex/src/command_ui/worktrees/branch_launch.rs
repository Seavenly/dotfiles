use std::time::{Duration, Instant};

use rune::Tx;
use rune_rex_prototype::{backend::Target, worktree::BranchReview};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::State;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(16);

pub(super) fn start(s: &mut State, tx: &mut Tx, review: BranchReview) {
    let Some(worker) = s.hq_worker.as_ref() else {
        return;
    };
    let view = &mut s.command.worktree;
    if view.branch_launch.is_some() {
        return;
    }
    let origin = review.terminal.clone();
    let (reply, receive) = oneshot::channel();
    match worker.review_branch(review, reply) {
        Ok(()) => {
            view.branch_error = None;
            view.compare = None;
            view.branch_launch = Some(Launch {
                state: LaunchState::Hq(receive),
                origin,
                epoch: s.snapshot.connection_epoch,
                selection: s.selection_request,
                until: Instant::now() + LAUNCH_TIMEOUT,
            });
            tx.focus("inspector-git", false);
            tx.wake_after(LAUNCH_TIMEOUT);
        }
        Err(error) => view.branch_error = Some(error.to_string()),
    }
}

enum LaunchState {
    Hq(oneshot::Receiver<Result<Target, String>>),
    Rex(Target),
}

pub(super) struct Launch {
    state: LaunchState,
    origin: Target,
    epoch: u64,
    selection: u64,
    until: Instant,
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut launch) = s.command.worktree.branch_launch.take() else {
        return false;
    };
    let same_visit = launch.epoch == s.snapshot.connection_epoch
        && launch.selection == s.selection_request
        && s.snapshot.selected.as_ref() == Some(&launch.origin)
        && super::inspector::showing_git(s);
    let result = if let LaunchState::Hq(reply) = &mut launch.state {
        match reply.try_recv() {
            Ok(Ok(target)) => {
                launch.state = LaunchState::Rex(target);
                None
            }
            Ok(Err(error)) => Some(error),
            Err(TryRecvError::Closed) => {
                Some("Lost the HQ reply. Check the Rex tabs for the review.".into())
            }
            Err(TryRecvError::Empty) => None,
        }
    } else {
        None
    };
    if let Some(error) = result {
        if same_visit {
            s.command.worktree.branch_error = Some(error);
        }
        return true;
    }
    if let LaunchState::Rex(target) = &launch.state {
        if !same_visit || tx.focused() != Some("inspector-git") {
            return true;
        }
        if crate::ui::terminal_for(s, target).is_some() {
            s.open_terminal(target, tx);
            return true;
        }
    }
    let remaining = launch.until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        if same_visit {
            s.command.worktree.branch_error =
                Some("The review terminal has not appeared in Rex yet.".into());
        }
        true
    } else {
        tx.wake_after(remaining);
        s.command.worktree.branch_launch = Some(launch);
        false
    }
}
