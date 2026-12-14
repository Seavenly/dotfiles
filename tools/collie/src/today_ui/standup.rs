use std::time::{Duration, Instant};

use collie::{
    backend::Target,
    today::{self, Format, RunStatus},
};
use rune::{El, Tx, col, row};

use super::{TodayVisit, warning};
use crate::{
    State,
    ui::{chrome_button, label, terminal_for},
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
        self.error
            .as_deref()
            .map(|error| crate::ui::controls::Feedback::Error.row(error).key("today-standup-error"))
            .into_iter()
            .chain(
                self.starting
                    .as_ref()
                    .map(|_| crate::ui::controls::Feedback::Loading.row("Starting the standup agent…").key("today-standup-starting")),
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

pub(super) fn panel(snapshot: &today::Snapshot, run: &today::BriefRun, touch: bool) -> Option<El> {
    let writing = is_running(run);
    let has_file = snapshot
        .brief
        .as_ref()
        .is_some_and(|brief| brief.format != Format::Missing);
    let mut lines: Vec<El> = Vec::new();
    if snapshot.day == snapshot.today {
        lines.extend(match run.status {
            RunStatus::Writing => Some(label(writing_label(run.ingest)).key("today-standup-writing")),
            RunStatus::Blocked => {
                Some(warning("The standup agent is waiting on you.").key("today-standup-blocked"))
            }
            _ => None,
        });
        if let Some(issue) = &run.issue
            && (run.status == RunStatus::Failed || !has_file)
        {
            lines.push(
                (if matches!(run.status, RunStatus::Failed | RunStatus::Disabled) {
                    warning(issue)
                } else {
                    label(issue).wrap()
                }).key("today-standup-issue"),
            );
        }
    }
    // Writing a brief is the `g` key, listed in the Brief's key hints (`write_hint`), so it
    // takes no room above the brief. Only a run in progress keeps a button, to its terminal.
    if writing && run.target.is_some() {
        lines.push(
            row().key("today-standup-terminal").child(
                chrome_button("today-generate", "Show standup terminal", false, |s, tx| {
                    s.generate_brief(tx);
                })
                .press_on_return()
                .h(crate::ui::controls::target_size(touch, 27.0)),
            ),
        );
    }
    (!lines.is_empty()).then(|| col().key("today-standup-state").w_full().gap(5.0).children(lines))
}

/// The running brief's status line, which names the notes it ingests first.
fn writing_label(ingest: u32) -> String {
    match ingest {
        0 => "Writing this morning’s brief…".to_owned(),
        1 => "Ingesting 1 new note, then writing this morning’s brief…".to_owned(),
        n => format!("Ingesting {n} new notes, then writing this morning’s brief…"),
    }
}

/// What `g` does in the Brief, for its key hints: nothing while a brief is being written.
pub(super) fn write_hint(s: &State, snapshot: &today::Snapshot) -> Option<&'static str> {
    let run = snapshot.brief_run.as_ref()?;
    if is_running(run) || !run.enabled || s.today.standup.starting.is_some() {
        return None;
    }
    let has_file = snapshot
        .brief
        .as_ref()
        .is_some_and(|brief| brief.format != Format::Missing);
    Some(if snapshot.day != snapshot.today {
        "Write today’s brief"
    } else if has_file {
        "Write again"
    } else {
        "Write brief"
    })
}
