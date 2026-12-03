use std::time::{Duration, Instant};

use collie::backend::Target;
use rune::Tx;
use tokio::sync::oneshot::{Receiver, error::TryRecvError};

use crate::{
    State,
    command_ui::navigation::{self, FocusOrigin},
    review_ui::PatchVisit,
    ui::terminal_for,
};

type Reply = Receiver<Result<Target, String>>;

pub(super) struct PendingResume {
    visit: FocusOrigin,
    destination: Destination,
    stage: Stage,
}

enum Destination {
    Command { from_archive: bool },
    Review { owner: String, visit: PatchVisit },
}

impl Destination {
    fn is_current(&self, s: &State, tx: &Tx) -> bool {
        match self {
            Self::Command { from_archive } => {
                !from_archive || crate::command_ui::inspector::browsing_archive(s)
            }
            Self::Review { visit, .. } => s.can_focus_review_visit(visit, tx),
        }
    }

    fn ready(&self, s: &State, target: &Target) -> bool {
        match self {
            Self::Command { .. } => terminal_for(s, target).is_some(),
            Self::Review { owner, .. } => s
                .live_review_conversation(owner)
                .is_some_and(|agent| &agent.target == target),
        }
    }

    fn focus(&self, s: &mut State, target: &Target, tx: &mut Tx) {
        match self {
            Self::Command { .. } => s.reveal_terminal(target, tx),
            Self::Review { owner, .. } => {
                s.rebind_local_review_conversation(owner, target);
                if s.select_review_conversation(owner) {
                    s.focus_review_agent(tx);
                    let message = "Conversation resumed";
                    navigation::set_feedback(s, message.into(), tx);
                    tx.announce(message, rune::LiveRegion::Polite);
                }
            }
        }
    }
}

enum Stage {
    Requesting(Reply),
    Attaching { target: Target, until: Instant },
}

impl State {
    pub(super) fn resume_agent(&mut self, id: &str, archived_at: u64) {
        if let Some(worker) = &self.hq_worker {
            match worker.resume(id, archived_at) {
                Ok(reply) => self.follow_archive_resume(reply),
                Err(error) => self.notice = error.to_string(),
            }
        }
    }

    /// Starts the task's session again with HQ's current hooks, then shows its new terminal.
    pub(crate) fn restart_agent(&mut self, id: &str, tx: &mut Tx) {
        let Some(worker) = &self.hq_worker else {
            navigation::set_feedback(
                self,
                "Reconnect HQ before restarting the session.".into(),
                tx,
            );
            return;
        };
        match worker.restart(id) {
            Ok(reply) => {
                self.pending_resume = Some(PendingResume {
                    visit: FocusOrigin::capture(self),
                    destination: Destination::Command {
                        from_archive: false,
                    },
                    stage: Stage::Requesting(reply),
                });
                let message = "Restarting the session…";
                navigation::set_feedback(self, message.into(), tx);
                tx.announce(message, rune::LiveRegion::Polite);
            }
            Err(error) => navigation::set_feedback(self, error.to_string(), tx),
        }
    }

    pub(super) fn follow_archive_resume(&mut self, reply: Reply) {
        self.pending_resume = Some(PendingResume {
            visit: FocusOrigin::capture(self),
            destination: Destination::Command {
                from_archive: crate::command_ui::inspector::browsing_archive(self),
            },
            stage: Stage::Requesting(reply),
        });
    }

    pub(super) fn resume_review_agent(
        &mut self,
        owner: &str,
        archived_at: u64,
        tx: &mut Tx,
    ) -> bool {
        let Some(worker) = &self.hq_worker else {
            navigation::set_feedback(
                self,
                "Reconnect HQ before resuming the conversation.".into(),
                tx,
            );
            return false;
        };
        match worker.resume(owner, archived_at) {
            Ok(reply) => {
                self.pending_resume = Some(PendingResume {
                    visit: FocusOrigin::capture(self),
                    destination: Destination::Review {
                        owner: owner.to_owned(),
                        visit: self.review.patch_visit(),
                    },
                    stage: Stage::Requesting(reply),
                });
                navigation::set_feedback(self, "Resuming conversation…".into(), tx);
                true
            }
            Err(error) => {
                navigation::set_feedback(self, error.to_string(), tx);
                false
            }
        }
    }

    pub(super) fn poll_archive_resume(&mut self, tx: &mut Tx) -> bool {
        const TIMEOUT: Duration = Duration::from_secs(15);
        let Some(mut pending) = self.pending_resume.take() else {
            return false;
        };
        if !pending.visit.is_current(self)
            || crate::command_ui::workspace_overlay_open(self)
            || !pending.destination.is_current(self, tx)
        {
            // HQ may finish reopening the conversation. The user has moved on.
            return false;
        }
        if let Stage::Requesting(reply) = &mut pending.stage {
            let target = match reply.try_recv() {
                Ok(Ok(target)) => target,
                Ok(Err(error)) => {
                    navigation::set_feedback(self, error, tx);
                    return true;
                }
                Err(TryRecvError::Closed) => {
                    navigation::set_feedback(
                        self,
                        "HQ disconnected while resuming the conversation.".into(),
                        tx,
                    );
                    return true;
                }
                Err(TryRecvError::Empty) => {
                    self.pending_resume = Some(pending);
                    return false;
                }
            };
            pending.stage = Stage::Attaching {
                target,
                until: Instant::now() + TIMEOUT,
            };
            tx.wake_after(TIMEOUT);
        }
        match &pending.stage {
            Stage::Attaching { target, .. } if pending.destination.ready(self, target) => {
                pending.destination.focus(self, target, tx);
                true
            }
            Stage::Attaching { until, .. } if Instant::now() >= *until => {
                let message = match pending.destination {
                    Destination::Command { .. } => "The resumed terminal did not appear in Rex.",
                    Destination::Review { .. } => {
                        "The resumed conversation did not become available in Review."
                    }
                };
                navigation::set_feedback(self, message.into(), tx);
                true
            }
            _ => {
                self.pending_resume = Some(pending);
                false
            }
        }
    }
}
