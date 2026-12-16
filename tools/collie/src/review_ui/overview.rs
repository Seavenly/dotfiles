use super::{ReviewState, labels, subhead};
use crate::{
    State, theme,
    ui::{chrome_button, color, controls::target_size, divider, font, label, primary_button},
};
use collie::review_diff::escaped_path;
use collie::{
    hq::ReviewDepth,
    review::{Checks, Discussion, Lane, Note, Overview, Pull, Thread},
};
use rune::{El, Key, ScrollSpec, Tx, col, row, text};

const FACT_LABEL_WIDTH: f32 = 52.0;
const FACT_GAP: f32 = 8.0;
const INITIAL_THREADS: usize = 6;
const INITIAL_NOTES: usize = 4;

#[derive(Clone, Copy, Default)]
pub(super) struct Exposure {
    threads: bool,
    conversation: bool,
}

pub(super) fn view(r: &ReviewState, key: &str, launch_available: bool, touch: bool) -> El {
    let mut content = col()
        .w_full()
        .min_w(0.0)
        .gap(14.0)
        .padding(16.0)
        .children(overview_actions(r, key, launch_available, touch).map(|bar| bar.key("review-overview-actions")));
    match r.overview.as_ref() {
        Some(Ok(data)) => {
            content = content.child(review_summary(data, r.selected_pull()));
            if let Some(discussion) = &data.discussion {
                content = content.child(review_discussion(
                    discussion,
                    DiscussionPane::Review(r.discussion_exposure, touch),
                    r.selected_pull(),
                    r.overview_columns,
                ).key("review-overview-discussion"));
            } else if let Some(error) = &data.discussion_error {
                content = content
                    .child(label(error).key("review-overview-discussion-error").wrap())
                    .child(row().key("review-discussion-error-actions").child(retry("review-discussion-retry", touch)));
            }
        }
        Some(Err(error)) => {
            content = content
                .child(
                    text(error)
                        .key("review-overview-error")
                        .font(crate::ui::type_scale::control())
                        .color(color(theme::WORKING))
                        .wrap(),
                )
                .child(row().key("review-overview-error-actions").child(retry("review-overview-retry", touch)));
        }
        None => content = content.child(label("Reading GitHub details…").key("review-overview-loading")),
    }
    col()
        .key("review-overview")
        .role("region")
        .label("Pull request details")
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_key(|_: &mut State, event, tx| {
            if event.mods != Default::default() {
                return false;
            }
            match event.key {
                Key::Home => tx.scroll_to_y("review-overview", 0.0),
                Key::End => tx.scroll_to_bottom("review-overview"),
                Key::PageUp => tx.scroll_page("review-overview", -1),
                Key::PageDown => tx.scroll_page("review-overview", 1),
                _ => return false,
            }
            tx.live_only();
            true
        })
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            let columns = width >= 690.0;
            if s.review.overview_columns == columns {
                tx.live_only();
            } else {
                s.review.overview_columns = columns;
            }
        })
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
}

fn retry(key: &str, touch: bool) -> El {
    chrome_button(key, "Retry details", false, |s, _| s.request_overview(true))
        .press_on_return()
        .h(target_size(touch, 28.0))
}

fn overview_actions(r: &ReviewState, key: &str, launch_available: bool, touch: bool) -> Option<El> {
    let launch = launch_available.then(|| {
        let (key, caption, depth) = if r.has_new_feedback(key) {
            (
                "review-feedback-agent",
                "Draft replies",
                ReviewDepth::Feedback,
            )
        } else {
            (
                "review-start-agent",
                "Start review agent",
                ReviewDepth::Walkthrough,
            )
        };
        primary_button(key, caption, move |s, tx| {
            s.begin_review_launch(depth, tx);
        })
        .h(target_size(touch, 30.0))
    });
    let status = r.selected_pull().and_then(|pull| {
        if pull.lane == Lane::Team {
            pull.snoozed_until
                .as_ref()
                .map(|until| format!("Snoozed until {until}"))
        } else {
            pull.unanswered.map(|count| match count {
                0 => "No new feedback".into(),
                1 => "1 new comment or review".into(),
                _ => format!("{count} new comments or reviews"),
            })
        }
    });
    (launch.is_some() || status.is_some())
        .then(|| action_row().children(launch).children(status.map(label)))
}

fn action_row() -> El {
    row().min_w(0.0).flex_wrap().gap(8.0).items_center()
}

pub(crate) fn inspector_view(
    pr: &Overview,
    pull: Option<&Pull>,
    key: &str,
    expanded_thread: Option<&str>,
    touch: bool,
) -> El {
    let (state, decision, _) = review_state(pr, pull);
    let mut card = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(fact("State", &format!("{state}  ·  {decision}")))
        .child(check_status(&pr.checks));
    if pr.mergeable == "CONFLICTING" {
        card = card.child(fact("Merge", "Conflicts with the base branch"));
    }
    if let Some(discussion) = &pr.discussion {
        card = card.child(review_discussion(
            discussion,
            DiscussionPane::Inspector(InspectorDiscussion {
                pr: key,
                expanded_thread,
                touch,
            }),
            pull,
            false,
        ));
    } else if let Some(error) = &pr.discussion_error {
        card = card.child(label(error).wrap());
    }
    card = card
        .child(divider())
        .child(fact("Branch", &format!("{} → {}", pr.head, pr.base)))
        .child(fact(
            "Patch",
            &format!("+{} −{} across {} files", pr.added, pr.removed, pr.files),
        ));
    if !pr.labels.names.is_empty() {
        card = card.child(
            row()
                .w_full()
                .items_start()
                .gap(FACT_GAP)
                .child(label("Labels").w(FACT_LABEL_WIDTH))
                .child(label_badges(pr).grow(1.0)),
        );
    }
    card
}

#[derive(Clone, Copy)]
enum DiscussionPane<'a> {
    Review(Exposure, bool),
    Inspector(InspectorDiscussion<'a>),
}

#[derive(Clone, Copy)]
struct InspectorDiscussion<'a> {
    pr: &'a str,
    expanded_thread: Option<&'a str>,
    touch: bool,
}

impl DiscussionPane<'_> {
    fn touch(self) -> bool {
        match self {
            Self::Review(_, touch) => touch,
            Self::Inspector(panel) => panel.touch,
        }
    }
}

fn review_discussion(
    discussion: &Discussion,
    pane: DiscussionPane<'_>,
    pull: Option<&Pull>,
    columns: bool,
) -> El {
    let seen = pull.map(|pull| pull.feedback_seen_at.as_deref().unwrap_or(""));
    let ordered_threads = ordered_threads(discussion, seen);
    let (threads, notes) = match pane {
        DiscussionPane::Review(exposure, _) => (
            if exposure.threads {
                discussion.threads.len()
            } else {
                discussion.threads.len().min(INITIAL_THREADS)
            },
            if exposure.conversation {
                discussion.conversation.len()
            } else {
                discussion.conversation.len().min(INITIAL_NOTES)
            },
        ),
        DiscussionPane::Inspector(_) => (discussion.threads.len().min(8), 6),
    };
    let loaded = discussion.threads.len();
    let heading = if discussion.older_threads {
        format!("Open threads · {loaded} loaded")
    } else if discussion.open_threads > loaded {
        format!(
            "Open threads · {loaded} of {} loaded",
            discussion.open_threads
        )
    } else {
        format!("Open threads · {}", discussion.open_threads)
    };
    let threads_panel = col()
        .key("review-thread-list")
        .min_w(0.0)
        .gap(8.0)
        .child(discussion_heading(
            &heading,
            pane,
            discussion.threads.len().saturating_sub(INITIAL_THREADS),
            true,
        ))
        .children(discussion.feedback_incomplete.then(|| {
            label("Some replies could not be loaded. Refresh to check for unread feedback.").wrap()
        }))
        .children(
            ordered_threads
                .into_iter()
                .take(threads)
                .map(|(thread, unseen)| {
                    thread_card(thread, thread.displayed_note(seen), pane, unseen)
                }),
        );
    if discussion.conversation.is_empty() {
        return threads_panel;
    }
    let conversation =
        col()
            .key("review-conversation-list")
            .min_w(0.0)
            .gap(8.0)
            .child(discussion_heading(
                "Recent conversation",
                pane,
                discussion.conversation.len().saturating_sub(INITIAL_NOTES),
                false,
            ))
            .children(discussion.conversation.iter().take(notes).enumerate().map(
                |(index, note)| {
                    let compact = matches!(pane, DiscussionPane::Review(..));
                    let browser = browser_action(
                        &format!("review-conversation/{index}"),
                        note,
                        pane,
                        compact,
                    );
                    let (header, footer) = if compact {
                        (browser, None)
                    } else {
                        (None, browser)
                    };
                    note_view(note, None, header, usize::from(note.is_new(seen)))
                        .children(footer.map(|action| action_row().child(action)))
                        .fill(color(theme::CHROME))
                        .radius(5.0)
                        .padding(8.0)
                },
            ));
    if columns && threads != 0 {
        row()
            .key("review-discussion-columns")
            .min_w(0.0)
            .gap(16.0)
            .items_start()
            .child(threads_panel.w(0.0).grow(1.2))
            .child(conversation.w(0.0).grow(1.0))
    } else {
        col()
            .key("review-discussion-stacked")
            .min_w(0.0)
            .gap(12.0)
            .child(threads_panel)
            .child(conversation)
    }
}

fn ordered_threads<'a>(discussion: &'a Discussion, seen: Option<&str>) -> Vec<(&'a Thread, usize)> {
    let mut threads: Vec<_> = discussion
        .threads
        .iter()
        .map(|thread| (thread, thread.new_feedback(seen)))
        .collect();
    threads.sort_by(|(left, left_new), (right, right_new)| {
        (*right_new != 0, right.last_activity()).cmp(&(*left_new != 0, left.last_activity()))
    });
    threads
}

fn discussion_heading(title: &str, pane: DiscussionPane<'_>, extra: usize, threads: bool) -> El {
    let DiscussionPane::Review(exposure, touch) = pane else {
        return subhead(title);
    };
    if extra == 0 {
        return subhead(title);
    }
    let open = if threads {
        exposure.threads
    } else {
        exposure.conversation
    };
    let key = if threads {
        "review-more-threads"
    } else {
        "review-more-conversation"
    };
    let caption = if open {
        "Show fewer".into()
    } else {
        format!("Show {extra} more")
    };
    let detail = if threads {
        "open threads"
    } else {
        "conversation entries"
    };
    row()
        .min_w(0.0)
        .flex_wrap()
        .gap(6.0)
        .items_center()
        .child(subhead(title).grow(1.0).wrap())
        .child(
            chrome_button(key, &caption, false, move |s, _| {
                let state = &mut s.review.discussion_exposure;
                let selected = if threads {
                    &mut state.threads
                } else {
                    &mut state.conversation
                };
                *selected = !*selected;
            })
            .h(target_size(touch, 23.0))
            .px(6.0)
            .label(format!("{caption} {detail}"))
            .press_on_return()
            .expanded(open),
        )
}

fn thread_card(thread: &Thread, note: &Note, pane: DiscussionPane<'_>, unseen: usize) -> El {
    let mut location = escaped_path(&thread.path).into_owned();
    if let Some(line) = thread.line {
        location.push_str(&format!(":{line}"));
    }
    if thread.outdated {
        location.push_str(" · Outdated");
    }
    if thread.replies > 0 {
        location.push_str(&format!(
            " · {} {}",
            thread.replies,
            if thread.replies == 1 {
                "reply"
            } else {
                "replies"
            }
        ));
    }
    if let DiscussionPane::Inspector(inspector) = pane {
        return inspector_thread_card(thread, note, &location, unseen, inspector);
    }
    let location = if thread.outdated {
        label(&location)
            .truncate_head()
            .help_when_truncated(&location)
    } else {
        thread_location(thread, &location, pane.touch())
    };
    let browser = browser_action(
        &format!("review-thread-browser/{}", thread.id),
        note,
        pane,
        true,
    );
    note_view(note, Some(location), browser, unseen)
        .key(format!("review-thread-card/{}", thread.id))
        .fill(color(theme::CHROME))
        .radius(5.0)
        .px(8.0)
        .py(6.0)
}

fn inspector_thread_card(
    thread: &Thread,
    note: &Note,
    location: &str,
    unseen: usize,
    inspector: InspectorDiscussion<'_>,
) -> El {
    let id = thread.id.clone();
    let pr = inspector.pr.to_owned();
    let expanded = inspector.expanded_thread == Some(id.as_str());
    let heading = row()
        .gap(5.0)
        .min_w(0.0)
        .items_center()
        .child(
            label(location)
                .grow(1.0)
                .min_w(0.0)
                .truncate_head()
                .help_when_truncated(location),
        )
        .children((unseen > 0).then(|| {
            text(format!("{unseen} new"))
                .font(font(10.0, 650.0))
                .color(color(theme::WORKING))
        }))
        .child(label(if expanded { "⌄" } else { "›" }));
    let toggle = col()
        .key(format!("inspector-pr-thread-toggle/{id}"))
        .role("button")
        .label(format!("Discussion by {} on {location}", note.author))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press("review-thread", move |s, tx| {
            crate::command_ui::pulls::toggle_thread(s, &pr, &id, tx)
        }))
        .w_full()
        .min_w(0.0)
        .min_h(target_size(inspector.touch, 0.0))
        .justify_center()
        .gap(3.0)
        .child(heading)
        .children((!expanded && !note.body.is_empty()).then(|| {
            let snippet = note.body.split_whitespace().collect::<Vec<_>>().join(" ");
            text(snippet)
                .font(font(12.0, 400.0))
                .color(color(theme::TEXT))
                .wrap()
                .max_lines(2)
        }));
    col()
        .w_full()
        .min_w(0.0)
        .gap(7.0)
        .padding(8.0)
        .radius(5.0)
        .fill(color(theme::CHROME))
        .child(toggle)
        .children(expanded.then(|| {
            let actions = action_row()
                .children((!thread.outdated).then(|| inspector_patch_action(thread, inspector)))
                .children(browser_action(
                    &format!("review-thread-browser/{}", thread.id),
                    note,
                    DiscussionPane::Inspector(inspector),
                    false,
                ));
            note_view(note, None, None, 0).child(actions)
        }))
}

fn thread_location(thread: &Thread, location: &str, touch: bool) -> El {
    let id = thread.id.clone();
    let anchor = super::Anchor::for_thread(thread);
    chrome_button(&thread_key(&id), "", false, move |s, tx| {
        s.open_review_thread(&id, anchor.clone(), tx);
    })
    .role("link")
    .label(format!("Open thread in diff · {location}"))
    .press_on_return()
    .justify_start()
    .h(target_size(touch, 23.0))
    .px(4.0)
    .gap(5.0)
    .child(
        label(location)
            .min_w(0.0)
            .shrink()
            .color(color(theme::LINK))
            .truncate_head()
            .help_when_truncated(location),
    )
    .child(label("›").color(color(theme::LINK)).a11y_hidden())
}

fn inspector_patch_action(thread: &Thread, inspector: InspectorDiscussion<'_>) -> El {
    let key = inspector.pr.to_owned();
    let id = thread.id.clone();
    chrome_button(
        &format!("inspector-pr-thread/{id}"),
        "View in diff",
        false,
        move |s, tx| crate::command_ui::pulls::open_thread_patch(s, &key, &id, tx),
    )
    .role("link")
    .press_on_return()
    .h(target_size(inspector.touch, 27.0))
    .px(8.0)
}

fn thread_key(id: &str) -> String {
    format!("review-thread/{id}")
}

pub(super) fn reveal_thread(r: &mut ReviewState, id: &str, tx: &mut Tx) {
    let discussion = r
        .overview
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .filter(|pull| Some(pull.key.as_str()) == r.selection_key())
        .and_then(|pull| pull.discussion.as_ref());
    if let Some(discussion) = discussion
        && discussion
            .threads
            .iter()
            .any(|thread| thread.id == id && !thread.outdated)
    {
        if !r.discussion_exposure.threads {
            let seen = r
                .selected_pull()
                .map(|pull| pull.feedback_seen_at.as_deref().unwrap_or(""));
            r.discussion_exposure.threads = !ordered_threads(discussion, seen)
                .into_iter()
                .take(INITIAL_THREADS)
                .any(|(thread, _)| thread.id == id);
        }
        let key = thread_key(id);
        tx.scroll_center_in_instant("review-overview", &key);
        tx.focus_when_shown(key, true);
    } else {
        tx.focus_when_shown("review-overview", true);
    }
}

pub(super) fn patch_thread(thread: &Thread, seen: Option<&str>, touch: bool) -> El {
    let note = thread.displayed_note(seen);
    let id = thread.id.clone();
    let actions = action_row()
        .child(
            chrome_button(
                &format!("diff-thread-copy/{id}"),
                "Copy for agent",
                false,
                move |s, tx| {
                    super::thread_marks::copy_feedback(s, &id, tx);
                },
            )
            .press_on_return()
            .h(target_size(touch, 27.0))
            .px(8.0),
        )
        .children(browser_action(
            &format!("diff-thread-browser/{}", thread.id),
            note,
            DiscussionPane::Review(Exposure::default(), touch),
            false,
        ));
    note_view(note, None, None, thread.new_feedback(seen))
        .child(actions)
        .fill(color(theme::FIELD))
        .radius(5.0)
        .padding(8.0)
}

fn browser_action(key: &str, note: &Note, pane: DiscussionPane<'_>, compact: bool) -> Option<El> {
    let url = note.url.clone()?;
    let in_review = matches!(pane, DiscussionPane::Review(..));
    let open = move |s: &mut State, tx: &mut Tx| {
        if let Err(error) = tx.open_url(&url) {
            if in_review {
                s.review.message = Some(error.to_string());
            } else {
                s.notice = error.to_string();
            }
        }
    };
    let button = chrome_button(key, if compact { "↗" } else { "GitHub" }, false, open)
        .role("link")
        .press_on_return()
        .label("Open discussion on GitHub")
        .help("Open discussion on GitHub");
    let touch = pane.touch();
    Some(if compact {
        button.size(target_size(touch, 24.0), target_size(touch, 22.0)).px(4.0)
    } else {
        button.h(target_size(touch, 27.0)).px(8.0)
    })
}

fn note_view(note: &Note, location: Option<El>, header_action: Option<El>, unseen: usize) -> El {
    let mut caption = note.author.clone();
    if let Some(verdict) = note.verdict.as_deref()
        && let Some(label) = match verdict {
            "APPROVED" => Some("Approved"),
            "CHANGES_REQUESTED" => Some("Requested changes"),
            "DISMISSED" => Some("Dismissed review"),
            _ => None,
        }
    {
        caption.push_str(&format!(" · {label}"));
    }
    let author = subhead(&caption).min_w(0.0);
    let author = if location.is_some() {
        author.max_w(164.0).truncate().help_when_truncated(&caption)
    } else {
        author.grow(1.0).wrap()
    };
    let mut heading = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(author)
        .children(location.map(|location| location.grow(1.0).min_w(0.0)));
    if unseen > 0 {
        let badge = if unseen == 1 {
            "New".into()
        } else {
            format!("{unseen} new")
        };
        heading = heading.child(
            text(badge)
                .font(crate::ui::type_scale::caption())
                .color(color(theme::WORKING)),
        );
    }
    let mut panel = col()
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .child(heading.children(header_action));
    if !note.body.is_empty() {
        panel = panel.child(
            text(&note.body)
                .font(font(12.0, 400.0))
                .color(color(theme::TEXT))
                .wrap()
                .selectable(true),
        );
    }
    panel
}

fn review_state(pr: &Overview, pull: Option<&Pull>) -> (&'static str, &'static str, theme::Role) {
    let state = match (pr.draft, pr.state.as_str()) {
        (true, "OPEN") => "Draft",
        (_, "MERGED") => "Merged",
        (_, "CLOSED") => "Closed",
        _ => "Open",
    };
    let (decision, tone) = match pr.decision.as_str() {
        "APPROVED" if pull.is_some_and(|pull| pull.signals.human_approval == Some(false)) => {
            ("Approved · no human approval", theme::WORKING)
        }
        "APPROVED" => ("Approved", theme::DONE),
        "CHANGES_REQUESTED" => ("Changes requested", theme::BLOCKED),
        "REVIEW_REQUIRED" => ("Review required", theme::TEXT),
        _ => ("Awaiting a review decision", theme::MUTED),
    };
    (state, decision, tone)
}

fn review_summary(pr: &Overview, pull: Option<&Pull>) -> El {
    let (state, decision, tone) = review_state(pr, pull);
    let mut summary = action_row()
        .key("review-overview-summary")
        .child(text(decision).font(crate::ui::type_scale::section()).color(color(tone)))
        .child(label(format!("· {state}")))
        .child(label(format!(
            "· +{} −{} across {} files",
            pr.added, pr.removed, pr.files
        )));
    if pr.mergeable == "CONFLICTING" {
        summary = summary.child(
            text("Conflicts with the base branch")
                .font(crate::ui::type_scale::control())
                .color(color(theme::BLOCKED))
                .wrap(),
        );
    }

    let mut card = col().min_w(0.0).gap(8.0).child(summary).child(
        label(format!(
            "{} → {}",
            escaped_path(&pr.head),
            escaped_path(&pr.base)
        ))
        .wrap(),
    );
    if pr.checks.failed + pr.checks.pending + pr.checks.passing > 0 {
        card = card.child(check_status(&pr.checks));
    }
    if !pr.labels.names.is_empty() {
        card = card.child(label_badges(pr));
    }
    card.children(description(pr))
}

/// The PR's description rendered as Markdown (headings, lists, task boxes, tables, quotes,
/// highlighted code), in Collie's colours; its links open in the browser.
fn description(pr: &Overview) -> Option<El> {
    let source = if pr.description.trim().is_empty() {
        &pr.excerpt
    } else {
        &pr.description
    };
    if source.trim().is_empty() {
        return None;
    }
    let style = rune_kit::MarkdownStyle::neutral(theme::active().is_dark())
        .text(color(theme::TEXT))
        .muted(color(theme::MUTED))
        .heading_color(color(theme::TEXT))
        .link(color(theme::LINK))
        .link_hover(color(theme::INFO))
        .inline_code_bg(color(theme::FIELD))
        .code_block(color(theme::FIELD), color(theme::BORDER))
        .quote(color(theme::BORDER), 2.0, 10.0, color(theme::MUTED))
        .rule(color(theme::BORDER))
        .body_font(font(13.0, 400.0).lh(19.0));
    Some(
        col()
            .key("review-description")
            .max_w(720.0)
            .min_w(0.0)
            .child(
                rune_kit::Markdown::new(source.as_str())
                    .selectable(true)
                    .on_link_tx(|s: &mut State, url: &str, tx: &mut Tx| {
                        if let Err(error) = tx.open_url(url) {
                            s.review.message = Some(error.to_string());
                        }
                    })
                    .render(&style),
            ),
    )
}

fn label_badges(pr: &Overview) -> El {
    row()
        .min_w(0.0)
        .flex_wrap()
        .gap(4.0)
        .children(pr.labels.names.iter().map(|name| {
            labels::badge(name, pr.labels.colors.get(name).map(String::as_str), false)
                .key(format!("review-detail-label/{name}"))
                .max_w(180.0)
        }))
}

fn fact(name: &str, value: &str) -> El {
    row()
        .items_start()
        .w_full()
        .gap(FACT_GAP)
        .child(label(name).w(FACT_LABEL_WIDTH))
        .child(
            text(value)
                .font(crate::ui::type_scale::body())
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

fn check_status(checks: &Checks) -> El {
    let mut status = Vec::new();
    if checks.failed > 0 {
        status.push(format!("{} failing", checks.failed));
    }
    if checks.pending > 0 {
        status.push(format!("{} running", checks.pending));
    }
    if checks.passing > 0 {
        status.push(format!("{} passing", checks.passing));
    }

    let value = if status.is_empty() {
        "No checks reported".into()
    } else {
        status.join("  ·  ")
    };
    let mut checks_view = col().gap(3.0).child(fact("Checks", &value));
    if !checks.failures.is_empty() {
        checks_view = checks_view.child(
            text(checks.failures.join(", "))
                .font(crate::ui::type_scale::control())
                .color(color(theme::BLOCKED))
                .pl(FACT_LABEL_WIDTH + FACT_GAP)
                .wrap(),
        );
    }
    checks_view
}
