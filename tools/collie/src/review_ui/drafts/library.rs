use std::path::Path;

use rune::Tx;

use super::{
    Anchor, Excerpt, LIST, Note, Page, SourcePosition, current_source, finish_source, jump,
    matches_draft,
};
use crate::{
    State,
    command_ui::navigation,
    review_ui::{Detail, GitPatch, Selection, drafts},
};

pub(super) fn context(anchor: &Anchor) -> String {
    if anchor
        .excerpt
        .as_ref()
        .and_then(Excerpt::report_id)
        .is_some()
    {
        return "Task report".into();
    }
    if let Some(worktree) = anchor
        .pr
        .strip_prefix("worktree-agent:")
        .and_then(|key| key.split_once(':').map(|(_, root)| root))
        .or_else(|| anchor.pr.strip_prefix("worktree:")?.splitn(3, ':').nth(2))
    {
        let directory = Path::new(worktree)
            .file_name()
            .and_then(|name| name.to_str());
        return directory.map_or_else(
            || "Working tree".into(),
            |name| format!("Working tree · {name}"),
        );
    }
    if let Some((slug, base, head)) = pinned_fields(&anchor.pr) {
        let range = |sha: &str| sha.chars().take(8).collect::<String>();
        return format!("Review worktree · {slug} · {}…{}", range(base), range(head));
    }
    anchor.pr.clone()
}

pub(super) fn export(note: &Note) -> String {
    let anchor = &note.anchor;
    let source = if let Some(id) = anchor.excerpt.as_ref().and_then(Excerpt::report_id) {
        let page = (anchor.path != "index.html").then_some(anchor.path.as_str());
        collie::report_link::ReportLink::new(id, page)
            .or_else(|| collie::report_link::ReportLink::new(id, None))
            .map_or_else(
                || "Task report".to_owned(),
                |link| format!("Task report · {}", link.address()),
            )
    } else {
        let context = context(anchor);
        collie::review::pull_url(&anchor.pr)
            .map_or_else(|| context.clone(), |url| format!("{context} · {url}"))
    };
    format!(
        "{} · {}\n\n{}",
        source,
        note.heading(),
        note.body_with_source()
    )
}

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    let has_review = s.review.open && s.review.draft_scope().is_some();
    let Some(panel) = &mut s.review.draft_panel else {
        return;
    };
    if !matches!(panel.page, Page::List) || !has_review || panel.paused_editor.is_some() {
        return;
    }
    panel.library = !panel.library;
    panel.selected = 0;
    panel.marked.clear();
    tx.scroll_to_y(LIST, 0.0);
    tx.focus_when_shown(LIST, tx.by_keys());
}

fn recovering_capacity(s: &State) -> bool {
    s.review
        .draft_panel
        .as_ref()
        .is_some_and(|panel| panel.paused_editor.is_some())
}

fn local_source<'a>(
    s: &'a State,
    anchor: &Anchor,
) -> Option<(&'a GitPatch, &'a collie::backend::Target)> {
    let patch = s
        .command
        .review_drafts()
        .get(anchor)?
        .local_patch
        .as_ref()?;
    Some((patch, patch.live_target(s)?))
}

fn pinned_fields(scope: &str) -> Option<(&str, &str, &str)> {
    let (prefix, head) = scope.strip_prefix("review-worktree:")?.rsplit_once(':')?;
    let (slug, base) = prefix.rsplit_once(':')?;
    Some((slug, base, head))
}

fn hosted_source(s: &State, anchor: &Anchor) -> Option<Selection> {
    if collie::review::pull_url(&anchor.pr).is_some() {
        return Some(Selection::Pull(anchor.pr.clone()));
    }
    let (slug, base, head) = pinned_fields(&anchor.pr)?;
    s.review
        .feed
        .agent_reviews
        .iter()
        .find(|entry| {
            entry.slug == slug
                && entry.health == "current"
                && entry
                    .pinned_range
                    .as_ref()
                    .is_some_and(|range| range.base == base && range.head == head)
        })
        .map(|entry| Selection::Worktree(entry.slug.clone()))
}

fn restore_loaded_anchor(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if s.review.pending && !s.review.pending_tuicr {
        s.review.pending_draft_source = Some((s.review.request, anchor.clone()));
    } else if matches!(s.review.detail, Detail::Diff(_)) {
        finish_source(s, anchor, tx);
    }
}

pub(super) fn source_action(s: &State, anchor: &Anchor) -> Option<&'static str> {
    if recovering_capacity(s) {
        return None;
    }
    if s.review.open && matches_draft(s, anchor) && current_source(s, anchor) {
        return Some("Go to source");
    }
    #[cfg(target_os = "macos")]
    if anchor
        .excerpt
        .as_ref()
        .and_then(Excerpt::report_id)
        .and_then(|id| crate::reports::live_report_target(s, id))
        .is_some()
    {
        return Some("Open report");
    }
    (s.review.worker.is_some()
        && (hosted_source(s, anchor).is_some() || local_source(s, anchor).is_some()))
    .then_some("Open in patch")
}

pub(super) fn open_source(s: &mut State, anchor: &Anchor, tx: &mut Tx) {
    if recovering_capacity(s) {
        return;
    }
    if s.review.open && matches_draft(s, anchor) && current_source(s, anchor) && jump(s, anchor, tx)
    {
        return;
    }
    let position = SourcePosition::capture(s, anchor);
    #[cfg(target_os = "macos")]
    if let Some(excerpt) = &anchor.excerpt
        && let Some(id) = excerpt.report_id()
        && let Some(target) = crate::reports::live_report_target(s, id).cloned()
    {
        let owner = crate::reports::report_agent(s, &target).map(str::to_owned);
        let linked_review = s.review.worker.as_ref().and_then(|_| {
            crate::reports::sole_linked_review(s, owner.as_deref()?).map(str::to_owned)
        });
        let binding = crate::reports::Binding {
            target,
            id: id.into(),
        };
        SourcePosition::close_panel(s, position);
        if s.open_report_for_comment(&binding, linked_review, owner.as_deref(), tx)
            && (excerpt.report_binding(s, &anchor.path).as_ref() != Some(&binding)
                || !excerpt.reveal(s, &anchor.path))
            && crate::local_html::visit_review_report_page(s, &anchor.path)
        {
            let message = "The report changed. Your draft keeps the original quote.";
            navigation::set_feedback(s, message.into(), tx);
            tx.announce(message, rune::LiveRegion::Polite);
        }
        return;
    }
    if s.review.worker.is_some()
        && let Some((patch, target)) = local_source(s, anchor)
    {
        let (patch, target) = (patch.clone(), target.clone());
        SourcePosition::close_panel(s, position);
        s.reopen_git_patch(&patch, target, None, tx);
        restore_loaded_anchor(s, anchor, tx);
        return;
    }
    if s.review.worker.is_some()
        && let Some(selection) = hosted_source(s, anchor)
    {
        SourcePosition::close_panel(s, position);
        s.enter_review(tx);
        s.select_review(selection);
        if !matches!(s.review.detail, Detail::Diff(_))
            && (!s.review.pending || s.review.pending_tuicr)
        {
            s.request_review();
        }
        restore_loaded_anchor(s, anchor, tx);
        return;
    }
    let message = "The source is unavailable. You can still edit or copy the draft.";
    navigation::set_feedback(s, message.into(), tx);
    tx.announce(message, rune::LiveRegion::Polite);
}

pub(super) fn copy_all(s: &mut State, tx: &mut Tx) {
    if !drafts::library_open(s) {
        return;
    }
    let mut markdown = "# All review drafts".to_owned();
    for note in &s.command.review_drafts().0 {
        markdown.push_str("\n\n## ");
        markdown.push_str(&export(note));
    }
    tx.copy(markdown);
    tx.announce("Copied all review drafts", rune::LiveRegion::Polite);
}
