use std::time::{Duration, Instant};

use rune::{El, Tx, col, row};
use rune_rex_prototype::{
    backend::Target,
    today::{self, Format, RunStatus},
};

use super::{TodayVisit, warning};
use crate::{
    State,
    ui::{button, label, terminal_for},
};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct View {
    request: u64,
    starting: Option<TodayVisit>,
    pending: Option<PendingStandup>,
    error: Option<String>,
}

struct PendingStandup {
    target: Target,
    origin: TodayVisit,
    started: Instant,
}

impl View {
    pub(super) fn hide(&mut self) {
        self.starting = None;
        self.pending = None;
    }

    pub(super) fn feedback(&self) -> impl Iterator<Item = El> + '_ {
        self.error.as_deref().map(warning).into_iter().chain(
            self.starting
                .as_ref()
                .map(|_| label("Starting the standup agent…")),
        )
    }

    pub(super) fn in_progress(&self, snapshot: &today::Snapshot) -> bool {
        self.starting.is_some()
            || snapshot.day == snapshot.today && snapshot.brief_run.as_ref().is_some_and(is_running)
    }
}

fn is_running(run: &today::BriefRun) -> bool {
    matches!(run.status, RunStatus::Writing | RunStatus::Blocked)
}

impl State {
    pub(super) fn poll_standup(&mut self, tx: &mut Tx) -> bool {
        let launches: Vec<_> = self
            .today
            .worker
            .as_ref()
            .map_or_else(Vec::new, |worker| worker.run_updates().collect());
        let mut changed = false;
        for update in launches {
            if update.request != self.today.standup.request || !self.today.open {
                continue;
            }
            let Some(start) = self.today.standup.starting.take() else {
                continue;
            };
            match update.result {
                Ok(target) => {
                    if let Some(target) = target
                        && start.is_current(self)
                    {
                        self.open_standup(target, start, tx);
                    } else {
                        self.today.read(self.today.day.clone());
                    }
                }
                Err(error) if start.focus.matches_view(self) => {
                    self.today.standup.error = Some(error)
                }
                Err(_) => {}
            }
            changed = true;
        }
        if let Some(standup) = self.today.standup.pending.take()
            && self.today.open
            && standup.origin.is_current(self)
        {
            if terminal_for(self, &standup.target).is_some() {
                self.view_standup(&standup.target, tx);
                changed = true;
            } else if standup.started.elapsed() >= TIMEOUT {
                self.today.standup.error =
                    Some("The standup terminal did not appear in Rex.".into());
                changed = true;
            } else {
                tx.wake_after(TIMEOUT.saturating_sub(standup.started.elapsed()));
                self.today.standup.pending = Some(standup);
            }
        }
        changed
    }

    fn view_standup(&mut self, target: &Target, tx: &mut Tx) {
        self.today.read(None);
        self.open_terminal(target, tx);
    }

    fn open_standup(&mut self, target: Target, origin: TodayVisit, tx: &mut Tx) {
        if terminal_for(self, &target).is_some() {
            self.view_standup(&target, tx);
        } else {
            self.today.read(self.today.day.clone());
            self.today.standup.pending = Some(PendingStandup {
                target,
                origin,
                started: Instant::now(),
            });
            tx.wake_after(TIMEOUT);
        }
    }

    pub(super) fn generate_brief(&mut self, tx: &mut Tx) -> bool {
        let (Some(worker), Some(snapshot)) = (&self.today.worker, &self.today.snapshot) else {
            return false;
        };
        let Some(run) = &snapshot.brief_run else {
            return false;
        };
        if is_running(run) {
            if let Some(target) = run.target.clone() {
                tx.scroll_to_y("today-brief-scroll", 0.0);
                self.open_standup(target, TodayVisit::capture(self), tx);
            }
            return true;
        }
        let Some(scope) = snapshot.scope.as_ref().filter(|_| run.enabled) else {
            return false;
        };
        if self.today.standup.starting.is_some() {
            return true;
        }
        let request = self.today.standup.request.wrapping_add(1);
        match worker.generate(request, scope.clone()) {
            Ok(()) => {
                self.today.standup.request = request;
                self.today.standup.error = None;
                self.today.standup.starting = Some(TodayVisit::capture(self));
                tx.scroll_to_y("today-brief-scroll", 0.0);
            }
            Err(error) => self.today.standup.error = Some(error.to_string()),
        }
        true
    }
}

pub(super) fn panel(s: &State, snapshot: &today::Snapshot, run: &today::BriefRun) -> Option<El> {
    let writing = is_running(run);
    let current = snapshot.day == snapshot.today;
    let has_file = snapshot
        .brief
        .as_ref()
        .is_some_and(|brief| brief.format != Format::Missing);
    if !run.enabled && !writing && run.issue.is_none() {
        return None;
    }
    let mut panel = col().w_full().gap(5.0);
    if current {
        let status = match run.status {
            RunStatus::Writing => Some(label("Writing this morning’s brief…")),
            RunStatus::Blocked => Some(warning("The standup agent is waiting on you.")),
            _ => None,
        };
        panel = panel.children(status);
        if let Some(issue) = &run.issue
            && (run.status == RunStatus::Failed || !has_file)
        {
            panel = panel.child(
                if matches!(run.status, RunStatus::Failed | RunStatus::Disabled) {
                    warning(issue)
                } else {
                    label(issue).wrap()
                },
            );
        }
    }
    let action = if writing {
        run.target.as_ref().map(|_| "Show standup terminal")
    } else if !run.enabled || s.today.standup.starting.is_some() {
        None
    } else if !current {
        Some("Write today’s brief")
    } else if has_file {
        Some("Write brief again")
    } else {
        Some("Write brief")
    };
    if let Some(action) = action {
        panel = panel.child(
            row().child(
                button("today-generate", action, |s, tx| {
                    s.generate_brief(tx);
                })
                .h(27.0),
            ),
        );
    }
    Some(panel)
}
