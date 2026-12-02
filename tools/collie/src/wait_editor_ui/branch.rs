use collie::hq::{BranchPulls, PrCondition};
use rune::{El, Tx, col};
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::{
    State, WaitMode,
    ui::{chrome_button, label, with_availability},
};

#[derive(Default)]
pub(crate) struct BranchLookup {
    pending: Option<oneshot::Receiver<Result<BranchPulls, String>>>,
    result: Option<Result<BranchPulls, String>>,
}

impl BranchLookup {
    pub(crate) fn interrupted(&mut self) {
        if self.pending.take().is_some() {
            self.result = Some(Err("HQ disconnected while reading the branch.".into()));
        }
    }
}

fn owned(s: &State) -> bool {
    s.wait_target
        .as_ref()
        .filter(|target| s.snapshot.selected.as_ref() == Some(*target))
        .and_then(|target| s.active_terminal_agent(target))
        .is_some_and(|agent| s.wait_agent.as_deref() == Some(agent.id.as_str()))
}

fn find(s: &mut State, _: &mut Tx) {
    if !owned(s)
        || s.wait_mode != WaitMode::Pull
        || s.wait_pending.is_some()
        || s.wait_branch.pending.is_some()
    {
        return;
    }
    let (Some(worker), Some(agent)) = (&s.hq_worker, &s.wait_agent) else {
        return;
    };
    let (sender, response) = oneshot::channel();
    s.wait_branch.result = None;
    match worker.find_branch_pulls(agent, sender) {
        Ok(()) => s.wait_branch.pending = Some(response),
        Err(error) => s.wait_branch.result = Some(Err(error.to_string())),
    }
}

pub(crate) fn poll(s: &mut State) -> bool {
    let Some(pending) = &mut s.wait_branch.pending else {
        return false;
    };
    let result = match pending.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Closed) => Err("HQ disconnected while reading the branch.".into()),
    };
    s.wait_branch.pending = None;
    if owned(s) {
        s.wait_branch.result = Some(result);
    }
    true
}

pub(super) fn view(s: &State) -> Option<El> {
    if !owned(s) {
        return None;
    }
    let pending = s.wait_branch.pending.is_some();
    let editable = s.wait_pending.is_none();
    let mut content = col()
        .w_full()
        .gap(4.0)
        .child(rune::row().child(with_availability(
            super::chip(
                s,
                "wait-find-branch",
                if pending {
                    "Finding branch PRs…"
                } else {
                    "Find by branch"
                },
                false,
                find,
            ),
            editable && !pending && s.hq_worker.is_some(),
        )));
    match &s.wait_branch.result {
        Some(Ok(result)) => {
            if !result.pulls.is_empty() {
                content = content
                    .child(label(format!("Open pull requests for {}", result.branch)).wrap());
            } else if !result.partial {
                content = content
                    .child(label(format!("No open pull requests for {}", result.branch)).wrap());
            }
            if result.partial {
                content = content.child(label("Some repositories could not be read.").wrap());
            }
            for entry in &result.pulls {
                let pr = entry.key.clone();
                let caption = format!("{} · {}", entry.key, entry.title);
                content = content.child(
                    chrome_button(
                        &format!("wait-branch-pr/{pr}"),
                        &caption,
                        s.wait_pr.text == pr,
                        move |s, tx| {
                            if owned(s) && s.wait_pending.is_none() && s.wait_mode == WaitMode::Pull
                            {
                                s.wait_pr.replace_text(pr.clone());
                                s.wait_condition = PrCondition::Change;
                                s.wait_error = None;
                                tx.focus(super::PULL, false);
                            }
                        },
                    )
                    .press_on_return()
                    .min_w(0.0)
                    .justify_start()
                    .help(caption)
                    .disabled(!editable),
                );
            }
        }
        Some(Err(error)) => content = content.child(label(error).wrap()),
        None => {}
    }
    Some(content)
}
