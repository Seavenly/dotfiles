use std::{collections::HashSet, path::Path, time::Duration};

use collie::{
    backend::Target,
    review_diff::escaped_path,
    worker::Connection,
    worktree::{self, Change, ConflictSide, DiffScope, Kind, LineCount, Listing, Repository},
};
use rune::{El, Tx, col, el, row, text};
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{inspector, navigation};
use crate::{
    State, theme,
    ui::{chrome_button, color, divider, font, label, terminal_for},
};

const REFRESH: Duration = Duration::from_secs(15);
/// How soon to ask again when the terminal has no folder yet. On macOS a new pane reports
/// the root `login` process until its shell holds the terminal, which slow startup files
/// can stretch past a second.
const UNSETTLED: Duration = Duration::from_secs(2);
mod branch_launch;
mod branches;
mod checkouts;
mod files;
pub(crate) use files::return_to_search;

#[derive(Default)]
pub(super) struct WorktreeView {
    pub worker: Option<worktree::Worker>,
    target: Option<(u64, Target)>,
    serial: u64,
    next: Option<f64>,
    scheduled_wake: Option<f64>,
    pending: bool,
    value: Option<Box<worktree::Worktree>>,
    error: Option<String>,
    compare: Option<branches::Picker>,
    branch_picker: Option<(u64, u64, Target)>,
    branch_launch: Option<branch_launch::Launch>,
    branch_error: Option<String>,
    lazygit: Option<GitTerminal>,
    checkout_root: Option<String>,
    show_lines: bool,
    files: files::Search,
    assess_close: bool,
    assessed: bool,
}

struct GitTerminal {
    reply: oneshot::Receiver<Result<Target, String>>,
    origin: navigation::FocusOrigin,
    focus: Option<String>,
}

impl WorktreeView {
    fn is_current(&self, s: &State) -> bool {
        self.target.as_ref().is_some_and(|(epoch, target)| {
            *epoch == s.snapshot.connection_epoch && s.snapshot.selected.as_ref() == Some(target)
        })
    }

    pub(super) fn set_reader(&mut self, worker: Option<worktree::Worker>) {
        self.worker = worker;
        self.next = None;
        self.pending = false;
        self.assessed = false;
    }

    fn listing(&self) -> Listing {
        Listing {
            branches: self.compare.is_some(),
            checkouts: self.checkout_root.is_some(),
            lines: self.show_lines,
            assess_close: self.assess_close,
        }
    }

    pub(super) fn listing_root(&self) -> Option<&str> {
        self.checkout_root.as_deref()
    }

    pub(super) fn has_checkout(&self, epoch: u64, target: &Target, root: &str, path: &str) -> bool {
        self.listing_root() == Some(root)
            && self
                .target
                .as_ref()
                .is_some_and(|(live_epoch, live_target)| {
                    *live_epoch == epoch && live_target == target
                })
            && self
                .value
                .as_ref()
                .and_then(|value| value.repository.as_ref())
                .filter(|repo| repo.root == root)
                .and_then(|repo| repo.checkouts.as_ref())
                .is_some_and(|checkouts| {
                    checkouts
                        .options
                        .iter()
                        .any(|checkout| checkout.path == path && checkout.available)
                })
    }
}

pub(super) fn review_branch(s: &mut State, tx: &mut Tx) {
    let view = &s.command.worktree;
    if view.worker.is_none() {
        navigation::set_feedback(s, "Local branch review requires HQ".into(), tx);
    } else if view.branch_launch.is_some() {
        navigation::set_feedback(s, "A branch review is opening".into(), tx);
    } else if let Some(target) = s.snapshot.selected.clone() {
        super::pane_sizes::show(s, super::pane_sizes::Pane::Inspector);
        s.command.inspector.panel = inspector::Panel::Git;
        s.command.worktree.branch_picker =
            Some((s.snapshot.connection_epoch, s.selection_request, target));
        tx.focus_when_shown("inspector-git", false);
        tx.wake_after(Duration::ZERO);
    }
}

pub(super) fn open_lazygit(s: &mut State, tx: &mut Tx) {
    if !super::showing_shell_workspace(s) || !super::split::has_controls(s) {
        return;
    }
    if s.command.worktree.lazygit.is_some() {
        return;
    }
    let Some(worker) = s.hq_worker.as_ref() else {
        navigation::set_terminal_feedback(s, "Opening lazygit requires HQ", tx);
        return;
    };
    let Some(anchor) = s.snapshot.selected.clone() else {
        return;
    };
    let (reply, response) = oneshot::channel();
    match worker.open_lazygit(anchor, reply) {
        Ok(()) => {
            s.command.worktree.lazygit = Some(GitTerminal {
                reply: response,
                origin: navigation::FocusOrigin::capture(s),
                focus: tx.focused().map(str::to_owned),
            });
            navigation::set_terminal_feedback(s, "Opening lazygit…", tx);
        }
        Err(error) => navigation::set_feedback(s, error.to_string(), tx),
    }
}

fn poll_lazygit(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = &mut s.command.worktree.lazygit else {
        return false;
    };
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Closed) => Err("Lost the HQ reply. Check the split for lazygit.".into()),
    };
    let pending = s
        .command
        .worktree
        .lazygit
        .take()
        .expect("lazygit reply completed");
    match result {
        Ok(target)
            if pending.origin.is_current(s)
                && pending.focus.as_deref() == tx.focused()
                && super::showing_shell_workspace(s) =>
        {
            s.open_terminal(&target, tx);
            navigation::set_terminal_feedback(s, "Opened lazygit", tx);
        }
        Ok(_) if pending.origin.matches_view(s) => {
            navigation::set_terminal_feedback(s, "lazygit opened in the split", tx);
        }
        Err(error) if pending.origin.matches_view(s) => {
            navigation::set_terminal_feedback(s, &error, tx);
        }
        _ => (),
    }
    true
}

fn open_branch_picker(s: &mut State, tx: &mut Tx) -> bool {
    let view = &s.command.worktree;
    let Some((epoch, selection, target)) = &view.branch_picker else {
        return false;
    };
    if *epoch != s.snapshot.connection_epoch
        || *selection != s.selection_request
        || s.snapshot.selected.as_ref() != Some(target)
        || !inspector::showing_git(s)
    {
        s.command.worktree.branch_picker = None;
        return false;
    }
    if view
        .target
        .as_ref()
        .is_none_or(|(read_epoch, read_target)| *read_epoch != *epoch || read_target != target)
    {
        return false;
    }
    if let Some(value) = &view.value {
        let target = target.clone();
        let root = value
            .repository
            .as_ref()
            .filter(|repo| repo.revision.is_some())
            .map(|repo| repo.root.clone());
        s.command.worktree.branch_picker = None;
        if let Some(root) = root {
            branches::start_review(s, tx, &target, &root);
        } else {
            navigation::set_feedback(s, "No committed Git checkout for this terminal".into(), tx);
        }
        return true;
    }
    if view.error.is_some() {
        s.command.worktree.branch_picker = None;
    }
    false
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = branch_launch::poll(s, tx) | poll_lazygit(s, tx);
    let assess_close = s.confirm_close.as_ref().is_some_and(|confirm| {
        confirm.assess && s.snapshot.selected.as_ref() == Some(&confirm.target)
    });
    let active = (inspector::showing_git(s) || assess_close)
        && matches!(s.snapshot.connection, Connection::Online(_));
    let selection = s
        .snapshot
        .selected
        .as_ref()
        .filter(|target| terminal_for(s, target).is_some())
        .map(|target| (s.snapshot.connection_epoch, target.clone()));
    let view = &mut s.command.worktree;
    if active && selection != view.target {
        view.target = selection;
        view.serial = view.serial.wrapping_add(1);
        view.pending = false;
        view.value = None;
        view.error = None;
        view.next = None;
        view.compare = None;
        view.branch_error = None;
        view.checkout_root = None;
        view.show_lines = false;
        view.files = files::Search::default();
        view.assessed = false;
        changed = true;
    }
    if view.assess_close != assess_close {
        view.assess_close = assess_close;
        view.assessed = false;
        if assess_close {
            view.serial = view.serial.wrapping_add(1);
            view.pending = false;
            view.next = None;
        }
        changed = true;
    }
    let Some(worker) = &view.worker else {
        return changed;
    };
    let now = tx.clock();
    if active && view.files.update_query() {
        view.serial = view.serial.wrapping_add(1);
        view.pending = false;
        view.error = None;
        view.next = Some(now + files::DEBOUNCE.as_secs_f64());
        changed = true;
    }
    for update in worker.drain() {
        if view.serial != update.serial {
            continue;
        }
        view.pending = false;
        view.assessed = update.listing.assess_close;
        let requested = view.listing();
        view.next = if (requested.branches && !update.listing.branches)
            || (requested.checkouts && !update.listing.checkouts)
            || (requested.lines && !update.listing.lines)
        {
            None
        } else {
            Some(now + REFRESH.as_secs_f64())
        };
        match update.value {
            Ok(value) => {
                if view.compare.as_ref().is_some_and(|picker| {
                    value
                        .repository
                        .as_ref()
                        .is_none_or(|repo| repo.root != picker.root)
                }) {
                    view.compare = None;
                }
                if view.checkout_root.as_ref().is_some_and(|root| {
                    value
                        .repository
                        .as_ref()
                        .is_none_or(|repo| &repo.root != root)
                }) {
                    view.checkout_root = None;
                }
                if value.directory.is_none() && view.next.is_some() {
                    view.next = Some(now + UNSETTLED.as_secs_f64());
                }
                view.files.loaded = update.find;
                if view
                    .files
                    .clear_on_checkout_change(value.repository.as_ref())
                {
                    view.next = None;
                }
                view.value = Some(value);
                view.error = None;
            }
            Err(error) => view.error = Some(error),
        }
        changed = true;
    }
    if active
        && !view.pending
        && let Some((_, target)) = &view.target
    {
        if view.next.is_none_or(|next| next <= now) {
            view.serial = view.serial.wrapping_add(1);
            match worker.read(
                view.serial,
                target.clone(),
                view.listing(),
                view.files.requested.clone(),
            ) {
                Ok(()) => view.pending = true,
                Err(error) => {
                    view.error = Some(error.to_string());
                    view.next = Some(now + REFRESH.as_secs_f64());
                }
            }
            changed = true;
        }
        if let Some(next) = view.next
            && !view.pending
            && view
                .scheduled_wake
                .is_none_or(|wake| wake <= now || next < wake)
        {
            view.scheduled_wake = Some(next);
            tx.wake_at(next);
        }
    }
    open_branch_picker(s, tx) || changed
}

pub(crate) fn close_checkout(s: &State, target: &Target) -> Option<El> {
    let view = &s.command.worktree;
    let summary = |text: &str| label(text).key("close-checkout-status").wrap();
    if view.worker.is_none() || !matches!(s.snapshot.connection, Connection::Online(_)) {
        return Some(summary("Checkout inspection needs the HQ connection."));
    }
    if !view.assessed
        || !view
            .target
            .as_ref()
            .is_some_and(|(epoch, live)| *epoch == s.snapshot.connection_epoch && live == target)
    {
        return Some(summary("Checking the checkout…"));
    }
    if let Some(error) = &view.error {
        return Some(summary(&format!("Could not inspect the checkout. {error}")));
    }
    let value = view.value.as_ref()?;
    let Some(repo) = value.repository.as_ref() else {
        return Some(summary("No Git checkout for this terminal."));
    };
    let mut result = col().key("close-checkout-status").w_full().gap(4.0);
    let branch = repo.branch.as_deref().unwrap_or("Detached HEAD");
    let label_text = format!(
        "{} · {branch}",
        if repo.linked {
            "Linked worktree"
        } else {
            "Main checkout"
        },
    );
    result = result.child(label(label_text).wrap()).child(
        text(&repo.root)
            .key("close-checkout-path")
            .font(font(11.0, 450.0).mono())
            .color(color(theme::MUTED))
            .wrap(),
    );
    if repo.total > 0 {
        result = result.child(label(format!(
            "{} {} with uncommitted changes",
            repo.total,
            if repo.total == 1 { "file" } else { "files" },
        )));
    }
    if let Some(assessment) = &repo.close_assessment {
        if assessment.locked == Some(true) {
            result = result.child(label("Git worktree lock is set"));
        }
        if let Some((base, merged)) = assessment.base.as_deref().zip(assessment.merged) {
            let base = worktree::branch_name(base);
            let status = if merged {
                format!("Current commit is in {base}")
            } else {
                format!("Current commit is outside {base} in local history")
            };
            result = result.child(label(status).wrap());
        } else {
            result = result.child(label("Default branch ancestry is unavailable"));
        }
    } else if repo.linked {
        result = result.child(
            label(
                repo.close_error
                    .as_deref()
                    .unwrap_or("Default branch ancestry is unavailable"),
            )
            .wrap(),
        );
    }
    if repo.linked {
        let other = other_checkout_tabs(s, target, Path::new(&repo.root));
        if other > 0 {
            result = result.child(label(format!(
                "Also open in {other} other Rex {}",
                if other == 1 { "tab" } else { "tabs" },
            )));
        }
    }
    Some(result)
}

fn other_checkout_tabs(s: &State, target: &Target, root: &Path) -> usize {
    let window = terminal_for(s, target).and_then(|block| block.window_id.as_deref());
    s.snapshot
        .sessions
        .iter()
        .flat_map(|space| {
            space
                .blocks
                .iter()
                .filter(|block| block.terminal())
                .filter_map(move |block| {
                    let tab = block.window_id.as_deref()?;
                    ((space.session_id != target.session || Some(tab) != window)
                        && Path::new(&block.cwd).starts_with(root))
                    .then_some((space.session_id.as_str(), tab))
                })
        })
        .collect::<HashSet<_>>()
        .len()
}

fn title(content: &str) -> El {
    text(content)
        .font(font(11.0, 650.0))
        .color(color(theme::MUTED))
}

fn count_row(scope: &str, count: &LineCount) -> El {
    row()
        .gap(6.0)
        .items_center()
        .child(label(scope).color(color(theme::PROSE)))
        .children(
            [
                (count.added, "+", theme::DONE),
                (count.removed, "−", theme::ERROR_TEXT),
            ]
            .into_iter()
            .filter(|(count, _, _)| *count > 0)
            .map(|(count, sign, tone)| {
                text(format!("{sign}{count}"))
                    .font(font(10.5, 550.0).mono())
                    .color(color(tone))
            }),
        )
        .children(
            (count.binary > 0)
                .then(|| label(format!("{} binary", count.binary)).color(color(theme::PROSE))),
        )
        .children(
            (count.added == 0 && count.removed == 0 && count.binary == 0)
                .then(|| label("No line changes").color(color(theme::PROSE))),
        )
}

pub(super) const SCROLL: &str = "inspector-git-scroll";

fn control_size(touch: bool, size: f32) -> f32 {
    if touch { size.max(44.0) } else { size }
}

fn file_row_key(file: &Change) -> String {
    if file.kind == Kind::Untracked {
        format!("git-untracked/{}", file.path)
    } else {
        format!("git-change/{}", file.path)
    }
}

fn file_row(
    file: &Change,
    open: Option<(&Target, &str)>,
    show_lines: bool,
    highlighted: bool,
    searching: bool,
    touch: bool,
) -> El {
    let (activity, tone) = match file.kind {
        Kind::Conflict => ("Conflict".to_owned(), theme::ERROR_TEXT),
        Kind::Untracked => ("Untracked".to_owned(), theme::PROSE),
        Kind::Tracked if file.index != '.' && file.worktree != '.' => {
            ("Staged + edited".to_owned(), theme::WORKING)
        }
        Kind::Tracked if file.index != '.' => ("Staged".to_owned(), theme::DONE),
        Kind::Tracked => ("Unstaged".to_owned(), theme::WORKING),
    };
    let displayed = escaped_path(&file.path);
    let mut path = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(displayed.as_ref())
            .font(font(11.0, 550.0).mono())
            .color(color(theme::TEXT))
            .truncate_head()
            .help_when_truncated(displayed.as_ref()),
    );
    if let Some(previous) = &file.original {
        let title = format!("from {}", escaped_path(previous));
        path = path.child(
            text(&title)
                .font(font(10.0, 450.0))
                .color(color(theme::PROSE))
                .truncate_head()
                .help_when_truncated(&title),
        );
    }
    if show_lines {
        for (scope, count) in [
            ("Staged", &file.staged_lines),
            ("Unstaged", &file.unstaged_lines),
        ] {
            if let Some(count) = count {
                path = path.child(count_row(scope, count));
            }
        }
    }
    let mut card = row()
        .key(file_row_key(file))
        .w_full()
        .min_h(control_size(touch, 0.0))
        .padding(7.0)
        .gap(7.0)
        .items_center()
        .radius(4.0)
        .fill(color(if highlighted {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .focus_selected(highlighted)
        .label(format!("{displayed} · {activity}"))
        .children(highlighted.then(crate::ui::selection_edge))
        .child(path)
        .child(text(activity).font(font(10.0, 550.0)).color(color(tone)));
    if let Some((target, root)) = open {
        let target = target.clone();
        let root = root.to_owned();
        let path = file.path.clone();
        let diff = file_diff(file);
        card = card
            .role(if searching { "option" } else { "button" })
            .focusable(true)
            .hover(color(theme::option_hover(highlighted)))
            .on_press_tx(crate::journal::press(
                "git-file",
                move |s: &mut State, tx| {
                    files::open_file(s, &target, &root, diff.clone(), &path, tx);
                },
            ));
    }
    card
}

fn file_diff(file: &Change) -> DiffScope {
    match file.kind {
        Kind::Conflict => {
            let side = match file.missing_stages.as_slice() {
                [] => ConflictSide::Ours,
                [ConflictSide::Ours, ConflictSide::Theirs] => ConflictSide::Base,
                [side, ..] => *side,
            };
            DiffScope::Conflict {
                path: file.path.clone(),
                side,
                missing_stages: file.missing_stages.clone(),
            }
        }
        Kind::Untracked => DiffScope::Untracked(file.path.clone()),
        Kind::Tracked => DiffScope::Tracked {
            path: file.path.clone(),
            original: file.original.clone(),
            staged: file.index != '.',
        },
    }
}

fn repository(repo: &Repository, s: &State, touch: bool) -> El {
    let git = &s.command.worktree;
    let selected = s.snapshot.selected.as_ref();
    let target = selected.filter(|_| s.review.worker.is_some());
    let mut details = col().key("git-repository-details").w_full().gap(9.0);
    let branch = repo.branch.as_deref().unwrap_or(if repo.detached {
        "Detached HEAD"
    } else {
        "Branch unavailable"
    });
    let search = files::search_field(git, repo, touch);
    if super::pane_sizes::compact_tools(s)
        && let Some(search) = search
    {
        return col()
            .key("git-compact-find")
            .w_full()
            .gap(6.0)
            .child(
                text(branch)
                    .key("git-branch")
                    .font(font(12.0, 550.0))
                    .color(color(theme::PROSE))
                    .truncate()
                    .help_when_truncated(branch),
            )
            .child(search)
            .child(changed_files(repo, git, target, touch));
    }
    details = details.child(
        col()
            .key("git-checkout-heading")
            .w_full()
            .gap(4.0)
            .child(title(if repo.linked {
                "LINKED WORKTREE"
            } else {
                "CHECKOUT"
            }))
            .child(
                text(branch)
                    .key("git-branch")
                    .font(font(15.0, 650.0))
                    .color(color(theme::TEXT))
                    .wrap(),
            )
            .child(
                text(&repo.root)
                    .font(font(10.0, 500.0).mono())
                    .color(color(theme::MUTED))
                    .wrap(),
            ),
    );
    if let Some(short) = repo
        .revision
        .as_deref()
        .and_then(|revision| revision.get(..10))
    {
        details = details.child(label(short).key("git-short-revision"));
    }
    if let Some(upstream) = &repo.upstream {
        let tracking = match (repo.ahead, repo.behind) {
            (Some(0), Some(0)) => upstream.clone(),
            (Some(ahead), Some(behind)) => format!("{upstream} · ↑{ahead} ↓{behind}"),
            _ => upstream.clone(),
        };
        details = details.child(label(tracking).key("git-upstream").wrap());
    }
    if let Some(target) = target
        && let Some(bookmark) =
            s.command
                .git_patch(target, &repo.root, s.git_bookmark_owner(target))
    {
        let tooltip = bookmark.caption();
        let bookmark = bookmark.clone();
        let root = repo.root.clone();
        details = details.child(
            row().key("git-resume-actions").child(
                chrome_button("git-resume-patch", "Resume patch", false, move |s, tx| {
                    let view = &s.command.worktree;
                    if view.is_current(s)
                        && view
                            .value
                            .as_ref()
                            .and_then(|value| value.repository.as_ref())
                            .is_some_and(|repo| repo.root == root)
                    {
                        s.resume_git_patch(&bookmark, &root, tx);
                    }
                })
                .press_on_return()
                .h(control_size(touch, 26.0))
                .px(7.0)
                .help(tooltip),
            ),
        );
    }
    if let Some(target) = target
        && repo.revision.is_some()
    {
        details = details.child(branches::view(git, target, repo, touch).key("git-branch-controls"));
    }
    if let Some(error) = &git.branch_error {
        details = details.child(label(error).key("git-review-branch-error").wrap());
    }
    if let Some(target) = selected {
        details = details.child(checkouts::view(s, target, repo, touch).key("git-worktree-controls"));
    }
    details = details.child(divider().key("git-local-changes-divider"));
    if repo.total == 0 {
        return details
            .child(title("LOCAL CHANGES").key("git-local-changes-title"))
            .children(search)
            .child(changed_files(repo, git, target, touch));
    }
    details = details.child(
        row()
            .key("git-local-changes-header")
            .w_full()
            .gap(4.0)
            .items_center()
            .child(title("LOCAL CHANGES"))
            .child(el().grow(1.0))
            .child(
                chrome_button("git-line-counts", "Line counts", git.show_lines, |s, _| {
                    let view = &mut s.command.worktree;
                    view.show_lines = !view.show_lines;
                    view.next = None;
                })
                .checked(git.show_lines)
                .press_on_return()
                .h(control_size(touch, 24.0))
                .px(6.0),
            ),
    );
    if git.show_lines {
        if let Some(totals) = &repo.lines {
            details = details.child(
                col()
                    .key("git-line-totals")
                    .w_full()
                    .gap(4.0)
                    .children((repo.staged > 0).then(|| count_row("Staged", &totals.staged)))
                    .children((repo.unstaged > 0).then(|| count_row("Unstaged", &totals.unstaged))),
            );
        } else if let Some(error) = &repo.line_error {
            details = details.child(label(error).key("git-line-count-error").wrap());
        } else if repo.staged > 0 || repo.unstaged > 0 {
            details = details.child(label(if git.pending || git.next.is_none() {
                "Reading line counts…"
            } else {
                "Line counts unavailable"
            }).key("git-line-count-status"));
        }
    }
    let counts = [
        (repo.staged, "staged"),
        (repo.unstaged, "unstaged"),
        (repo.untracked, "untracked"),
        (
            repo.conflicts,
            if repo.conflicts == 1 {
                "conflict"
            } else {
                "conflicts"
            },
        ),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, name)| format!("{count} {name}"))
    .collect::<Vec<_>>();
    details = details.child(label(counts.join(" · ")).key("git-change-summary").wrap());
    let find = files::open_button(git, repo, touch);
    let mut actions = row().w_full().items_center().gap(5.0).flex_wrap();
    let diffs = target.filter(|_| repo.staged > 0 || repo.unstaged > 0);
    if let Some(target) = diffs {
        for (count, scope, key, title) in [
            (repo.staged, DiffScope::Staged, "git-staged-diff", "Staged"),
            (
                repo.unstaged,
                DiffScope::Unstaged,
                "git-unstaged-diff",
                "Unstaged",
            ),
        ] {
            if count > 0 {
                let target = target.clone();
                let root = repo.root.clone();
                actions = actions.child(
                    chrome_button(key, title, false, move |s, tx| {
                        s.open_local_diff(target.clone(), root.clone(), scope.clone(), None, tx);
                    })
                    .label(format!("Open {title} diff"))
                    .help(format!("Open the {} diff in Review", title.to_lowercase()))
                    .press_on_return()
                    .h(control_size(touch, 26.0))
                    .px(7.0),
                );
            }
        }
    }
    if diffs.is_some() || find.is_some() {
        details = details.child(actions.key("git-diff-actions").child(el().grow(1.0)).children(find));
    }
    details
        .children(search)
        .child(changed_files(repo, git, target, touch))
}

fn changed_files(repo: &Repository, git: &WorktreeView, target: Option<&Target>, touch: bool) -> El {
    if repo.total == 0 {
        return label("Working tree clean").key("git-clean");
    }
    if let Some(state) = git.files.message(repo, git.error.is_some()) {
        return label(state).key("git-file-search-status").wrap();
    }
    let searching = git.files.open_in(repo);
    let mut files = col()
        .key(files::RESULTS)
        .role(if searching { "listbox" } else { "list" })
        .label("Changed files")
        .focus_group()
        .w_full()
        .gap(3.0);
    for file in &repo.files {
        files = files.child(file_row(
            file,
            target.map(|target| (target, repo.root.as_str())),
            git.show_lines,
            git.files.highlighted.as_deref() == Some(file.path.as_str()),
            searching,
            touch,
        ));
    }
    let limit = repo.file_matches.unwrap_or(repo.total);
    if limit > repo.files.len() {
        files = files.child(label(format!(
            "Showing {} of {} changes",
            repo.files.len(),
            limit
        )));
    }
    files
}

pub(super) fn view(s: &State, touch: bool) -> El {
    let git = &s.command.worktree;
    let mut panel = col().w_full().padding(12.0).gap(10.0).child(
        row()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(title("WORKING TREE"))
            .child(el().grow(1.0))
            .child(
                chrome_button(
                    "git-refresh",
                    if git.pending { "Reading…" } else { "Refresh" },
                    false,
                    |s, _| {
                        s.command.worktree.next = None;
                    },
                )
                .press_on_return()
                .h(control_size(touch, 25.0))
                .px(8.0),
            ),
    );
    let current = git.is_current(s);
    if current && let Some(error) = &git.error {
        panel = panel.child(
            text(error)
                .font(font(11.0, 500.0))
                .color(color(theme::BLOCKED))
                .wrap(),
        );
    }
    match (current, &git.value) {
        (true, Some(value)) => {
            if let Some(repo) = &value.repository {
                panel.child(repository(repo, s, touch))
            } else if let Some(directory) = &value.directory {
                panel
                    .child(label(directory).wrap())
                    .child(label("No Git checkout in this directory").key("git-no-checkout"))
            } else {
                panel.child(label("The terminal has no reported working directory"))
            }
        }
        _ if s.snapshot.selected.is_none() => {
            panel.child(label("Select a terminal to inspect its checkout"))
        }
        _ if git.error.is_none() => panel.child(label("Reading the terminal’s checkout…")),
        _ => panel,
    }
}
