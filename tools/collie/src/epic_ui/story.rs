use std::collections::HashMap;

use super::{
    STORY_SCROLL, StoryReviewAction, graph, holder_questions, live_driver, pane_title,
    selected_story,
};
use crate::{
    State,
    command_ui::AgentBadge,
    theme,
    ui::{chrome_button, color, controls::target_size, divider, font, label},
};
use collie::{
    backend::Target,
    epic::{ChangedFile, Model, Pull, Status, Story},
    hq::Question,
    review::pull_url,
    review_diff::escaped_path,
};
use rune::{El, Key, ScrollSpec, Tx, col, el, row, text};

pub(super) const MORE_FILES: &str = "epic-open-more-files";
pub(super) const PR_REVIEW: &str = "epic-open-pr";

pub(super) fn owns_focus(key: &str) -> bool {
    key == STORY_SCROLL
        || key.starts_with("epic-open-request/")
        || key.starts_with("epic-dependency/")
        || key.starts_with("epic-open-")
        || key.starts_with("epic-patch-file/")
}

pub(super) fn view(
    s: &State,
    model: &Model,
    story: &Story,
    badges: &HashMap<Target, AgentBadge>,
    touch: bool,
) -> El {
    let heading = row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            text(&story.key)
                .font(crate::ui::type_scale::caption().mono())
                .color(color(theme::LINK)),
        )
        .child(
            text(&story.title)
                .font(crate::ui::type_scale::title())
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        );
    let mut evidence = format!("{} · {}", story.status.label(), story.words);
    if story.status == Status::Building
        && let Some(base) = story.stacked_on.first()
    {
        evidence.push_str(&format!(" · stacked on {base}"));
    }
    let mut body = col().w_full().gap(7.0).padding(11.0).child(
        col()
            .key("epic-story-summary")
            .w_full()
            .gap(4.0)
            .child(heading)
            .child(
                text(evidence)
                    .key("epic-story-evidence")
                    .font(font(11.5, 550.0))
                    .color(graph::evidence_tone(story))
                    .wrap(),
            ),
    );
    if let Some(key) = &story.pr_key {
        body = body.child(pull_card(s, key, story.pr.as_ref(), &story.key, touch));
    }
    if let Some(agent) = live_driver(s, &model.entry) {
        let provider = agent.provider.name();
        let title = &agent.title;
        let id = agent.id.clone();
        let badge = badges.get(&agent.target).copied();
        let driver = row()
            .w_full()
            .items_center()
            .gap(6.0)
            .child(
                label(provider)
                    .key("epic-story-driver-provider")
                    .help("Epic driver"),
            )
            .children(badge.and_then(|badge| badge.shortcut).map(|number| {
                text(number.to_string())
                    .key("epic-story-driver-number")
                    .font(font(11.0, 550.0).mono())
                    .color(color(theme::MUTED))
                    .help(format!("Agent {number}"))
            }))
            .children(badge.map(|badge| badge.glyph("epic-story-driver-status")))
            .child(
                chrome_button("epic-open-agent", title, false, move |s, tx| {
                    s.open_holder(&id, tx)
                })
                .press_on_return()
                .grow(1.0)
                .min_w(0.0)
                .h(target_size(touch, 27.0))
                .px(5.0)
                .justify_start()
                .label(format!("Open {provider} agent {title}"))
                .help(format!("Open {title} in Command (A)")),
            );
        let requests: Vec<_> = holder_questions(s, agent).collect();
        let mut agent_block = col()
            .key("epic-story-agent")
            .w_full()
            .gap(4.0)
            .child(label("Epic driver").font(font(11.0, 600.0)))
            .child(driver);
        if let Some((latest, earlier)) = requests.split_first() {
            agent_block = agent_block.child(driver_question(latest, earlier, &agent.id, touch));
        }
        body = body
            .child(agent_block)
            .child(divider().key("epic-story-agent-divider"));
    }
    if let Some((key, pull)) = story.pr_key.as_deref().zip(story.pr.as_ref()) {
        body = body.children(pull_files(s, key, pull, touch));
    }
    if !story.tracker_status.is_empty() {
        body = body.child(field("Jira", &story.tracker_status));
    }
    if let Some(url) = tracker_url(model, &story.key) {
        body = body.child(
            row().key("epic-story-tracker").child(
                chrome_button("epic-open-tracker", "Open in Jira", false, move |s, tx| {
                    open(s, tx, &url)
                })
                .press_on_return()
                .h(target_size(touch, 27.0)),
            ),
        );
    }
    if let Some(label) = &story.label {
        body = body.child(field("Assignment", label));
    }
    body = body.children(dependencies(model, story, touch));
    if let Some(run) = &story.run {
        let total = if run.slices == 0 {
            "?".into()
        } else {
            run.slices.to_string()
        };
        let finished = if run.finished { " · finished" } else { "" };
        let failing = if run.failing { " · gate failing" } else { "" };
        let progress = if run.unavailable {
            format!("Progress unavailable{finished}")
        } else {
            format!("{} / {total} slices complete{finished}{failing}", run.done)
        };
        body = body
            .child(field("Run", &progress))
            .child(label(&run.id).key("epic-story-run").truncate());
    }
    if let Some(slug) = &story.review_slug {
        let status = story
            .review
            .as_ref()
            .map_or("Status unavailable", |review| {
                match review.status.as_str() {
                    "review_ready" | "waiting" => "Waiting for review",
                    "reviewing" => "In review",
                    "changes_requested" => "Changes requested",
                    "approved" => "Approved",
                    _ => "Status unavailable",
                }
            });
        body = body.child(field("Local review", &format!("{status} · {slug}")));
        if let Some((slug, range)) = story.local_review_target() {
            body = body.child(
                row().key("epic-story-review").child(
                    chrome_button(
                        "epic-open-local-review",
                        "Open local review",
                        false,
                        move |s, tx| {
                            if s.review.worker.is_some() {
                                s.open_epic_local_review(slug.clone(), range.clone(), tx);
                            }
                        },
                    )
                    .press_on_return()
                    .h(target_size(touch, 27.0))
                    .disabled(s.review.worker.is_none()),
                ),
            );
        }
    }
    if !story.needs.is_empty() && story.needs != story.words {
        body = body.child(field("Needs you", &story.needs));
    }
    if !story.tracked {
        body = body.child(
            label("No epic-flow run recorded for this story")
                .key("epic-story-untracked")
                .wrap(),
        );
    }
    col()
        .key("epic-story-detail")
        .h_full()
        .min_h(0.0)
        .fill(color(theme::PANEL))
        .child(
            pane_title(s, "Story", crate::journal::Panel::Story)
                .child(el().grow(1.0))
                .children(
                    (s.heading_focus == Some(crate::journal::Panel::Graph)
                        && story.pr_key.as_deref().and_then(pull_url).is_some())
                    .then(|| {
                        label("↵ GitHub")
                            .font(crate::ui::type_scale::metadata())
                            .help("Return opens the selected pull request on GitHub")
                    }),
                ),
        )
        .child(divider())
        .child(
            col()
                .key(STORY_SCROLL)
                .focus_return(STORY_SCROLL)
                .focusable(true)
                .label("Story details")
                .on_key(|s: &mut State, event, tx| {
                    if event.key == Key::Escape && event.mods == Default::default() {
                        if !tx.key_repeat() {
                            if s.compact_layout {
                                s.focus_compact_epic_pane(super::CompactPane::Graph, tx);
                            } else {
                                s.hide_epic(tx);
                            }
                        }
                        true
                    } else {
                        false
                    }
                })
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
}

fn driver_question(question: &Question, earlier: &[&Question], agent: &str, touch: bool) -> El {
    let (title, tone) = if question.kind == "approval" {
        ("Approval requested", theme::WORKING)
    } else {
        ("Agent asks", theme::BLOCKED)
    };
    let more = earlier
        .iter()
        .min_by(|left, right| (left.created, &left.id).cmp(&(right.created, &right.id)))
        .map(|oldest| {
            let agent = agent.to_owned();
            let id = oldest.id.clone();
            let count = earlier.len() + 1;
            chrome_button(
                "epic-open-older-request",
                &format!("Oldest of {count}"),
                false,
                move |s, tx| s.open_holder_question(&agent, &id, tx),
            )
            .press_on_return()
            .h(target_size(touch, 21.0))
            .px(5.0)
            .label(format!(
                "Open the oldest of {count} driver requests in Command"
            ))
            .help("Open the oldest driver request in Command.")
        });
    let agent = agent.to_owned();
    let id = question.id.clone();
    let key = format!("epic-open-request/{id}");
    let request = row()
        .min_h(target_size(touch, 0.0))
        .items_center()
        .key(key)
        .role("button")
        .label(format!("Open request in Command: {}", question.body))
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .radius(3.0)
        .hover(color(theme::BORDER))
        .press_on_return()
        .on_press_tx(crate::journal::press("story-open", move |s, tx| {
            s.open_holder_question(&agent, &id, tx)
        }))
        .child(
            text(format!("{title} ›"))
                .font(crate::ui::type_scale::caption())
                .color(color(tone))
                .truncate(),
        );
    row()
        .key("epic-holder-question")
        .w_full()
        .child(el().w(1.0).h_full().fill(color(tone)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .px(8.0)
                .py(3.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(4.0)
                        .child(request.grow(1.0).min_w(0.0))
                        .children(more),
                )
                .child(
                    text(&question.body)
                        .font(crate::ui::type_scale::control())
                        .color(color(theme::TEXT))
                        .wrap()
                        .max_lines(4)
                        .selectable(true)
                        .help_when_truncated(&question.body),
                ),
        )
}

fn dependencies(model: &Model, story: &Story, touch: bool) -> Option<El> {
    if story.blockers.is_empty() && story.blocks.is_empty() {
        return None;
    }
    let mut items = col().w_full().gap(4.0).child(label("Dependencies"));
    for (incoming, keys) in [(true, &story.blockers), (false, &story.blocks)] {
        for key in keys {
            let target = model.stories.get(key);
            let relation = if incoming && story.stacked_on.contains(key) {
                "Stacked on"
            } else if incoming {
                "Waits for"
            } else if target.is_some_and(|target| target.stacked_on.contains(&story.key)) {
                "Base for"
            } else {
                "Blocks"
            };
            if let Some(target) = target {
                let action = format!("{relation} {key} · {}", target.status.label());
                let id = format!("epic-dependency/{relation}/{key}");
                let key = key.clone();
                items = items.child(
                    dependency_link(&id, &action, touch, move |s, tx| s.choose_story(&key, tx))
                        .help(&target.title),
                );
            } else if let Some(other) = model.outside.iter().find(|outside| &outside.key == key) {
                let status = if other.done {
                    "Done"
                } else if other.status.is_empty() {
                    "Unknown"
                } else {
                    &other.status
                };
                let caption = format!("{relation} {key} · {status}");
                items = items.child(if tracker_url(model, key).is_some() {
                    outside_link(&story.key, key, &caption, &other.title, touch)
                } else {
                    label(format!("{caption} · outside this epic")).wrap()
                });
            }
        }
    }
    Some(items.key("epic-story-dependencies"))
}

fn outside_link(story: &str, dependency: &str, caption: &str, title: &str, touch: bool) -> El {
    let key = format!("epic-dependency/Outside/{dependency}");
    let action_label = format!("Open {dependency} in Jira");
    let help = if title.is_empty() {
        action_label.clone()
    } else {
        format!("{action_label} · {title}")
    };
    let story = story.to_owned();
    let dependency = dependency.to_owned();
    let open_issue = move |s: &mut State, tx: &mut Tx| {
        let related = selected_story(s).is_some_and(|current| {
            current.key == story
                && (current.blockers.contains(&dependency) || current.blocks.contains(&dependency))
        });
        if s.epic.open
            && related
            && let Some(model) = s.epic.model()
            && model
                .outside
                .iter()
                .any(|outside| outside.key == dependency)
            && let Some(url) = tracker_url(model, &dependency)
        {
            open(s, tx, &url);
        }
    };
    dependency_link(&key, caption, touch, open_issue)
        .label(action_label)
        .help(help)
}

fn dependency_link(key: &str, caption: &str, touch: bool, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    chrome_button(key, caption, false, action)
        .role("link")
        .press_on_return()
        .justify_start()
        .h(target_size(touch, 25.0))
        .px(5.0)
}

fn field(name: &str, value: &str) -> El {
    row()
        .key(format!("epic-story-field/{name}"))
        .w_full()
        .gap(7.0)
        .child(label(name).w(76.0).truncate())
        .child(
            text(value)
                .font(crate::ui::type_scale::metadata())
                .color(color(theme::TEXT))
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

fn issue_key(key: &str) -> bool {
    let Some((project, number)) = key.split_once('-') else {
        return false;
    };
    !project.is_empty()
        && project.len() <= 32
        && project
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && number.parse::<u64>().is_ok_and(|number| number > 0)
}

pub(super) fn tracker_url(model: &Model, key: &str) -> Option<String> {
    let origin = model.tracker_origin.as_ref()?;
    let uri = origin.parse::<ureq::http::Uri>().ok()?;
    let host = uri.host()?;
    (issue_key(key)
        && uri.scheme_str() == Some("https")
        && host.ends_with(".atlassian.net")
        && uri.authority()?.as_str() == host
        && uri.path() == "/"
        && uri.query().is_none())
    .then(|| format!("https://{host}/browse/{key}"))
}

pub(super) fn open(s: &mut State, tx: &mut Tx, url: &str) {
    if let Err(error) = tx.open_url(url) {
        s.epic.flash(error.to_string(), tx);
    }
}

fn fact(name: &str, value: &str, tone: theme::Role) -> El {
    let mark = match tone {
        theme::DONE => "✓",
        theme::BLOCKED => "!",
        theme::WORKING => "◐",
        _ => "○",
    };
    row()
        .w_full()
        .min_h(25.0)
        .px(8.0)
        .py(4.0)
        .gap(5.0)
        .items_center()
        .child(
            text(mark)
                .w(12.0)
                .font(crate::ui::type_scale::caption().mono())
                .color(color(tone)),
        )
        .child(
            label(name)
                .w(42.0)
                .font(font(11.0, 550.0))
                .color(color(theme::TEXT)),
        )
        .child(
            text(value)
                .font(font(11.0, 550.0))
                .color(color(tone))
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
}

pub(super) fn patch_file_key(path: &str) -> String {
    format!("epic-patch-file/{path}")
}

pub(super) fn more_files(pull: &Pull) -> Option<usize> {
    let remaining = pull.file_count?.saturating_sub(pull.changed.len());
    (remaining > 0).then_some(remaining)
}

fn patch_action(s: &State, pr: &str, action: StoryReviewAction, control: El) -> El {
    let pr = pr.to_owned();
    control
        .role("button")
        .focusable(true)
        .press_on_return()
        .disabled(s.review.worker.is_none())
        .on_press_tx(crate::journal::press("story-open", move |s, tx| {
            s.open_epic_pull(&pr, &action, tx)
        }))
}

fn changed_file(s: &State, key: &str, file: &ChangedFile, touch: bool) -> El {
    let path = file.path.clone();
    let short = path
        .rsplitn(3, '/')
        .nth(2)
        .and_then(|prefix| path.get(prefix.len() + 1..))
        .unwrap_or(&path);
    let id = patch_file_key(&path);
    let title = format!("Open {} in Review", escaped_path(&path));
    let short = escaped_path(short).into_owned();
    let control = row()
        .key(id)
        .w_full()
        .min_w(0.0)
        .h(target_size(touch, 20.0))
        .px(4.0)
        .gap(5.0)
        .items_center()
        .radius(4.0)
        .hover(color(theme::SELECTED))
        .label(&title)
        .help(&title)
        .child(
            text(short)
                .grow(1.0)
                .font(font(11.0, 450.0).mono())
                .color(color(theme::PROSE))
                .truncate_head(),
        )
        .child(
            text(format!("+{}", file.added))
                .font(font(10.0, 550.0).mono())
                .color(color(theme::DONE)),
        )
        .child(
            text(format!("−{}", file.removed))
                .font(font(10.0, 550.0).mono())
                .color(color(theme::ERROR_TEXT)),
        );
    patch_action(s, key, StoryReviewAction::File(path), control)
}

fn merge_fact(pull: &Pull) -> (&'static str, theme::Role) {
    match pull.state.as_str() {
        "MERGED" => return ("Merged", theme::DONE),
        "CLOSED" => return ("Closed", theme::MUTED),
        _ if pull.draft => return ("Draft", theme::MUTED),
        _ if pull.mergeable.as_deref() == Some("CONFLICTING") => {
            return ("Conflicts with base", theme::BLOCKED);
        }
        _ => {}
    }
    match pull.merge_state.as_deref() {
        Some("BLOCKED") => ("Blocked on GitHub", theme::BLOCKED),
        Some("BEHIND") => ("Base update required", theme::WORKING),
        Some("DIRTY") => ("Conflicts with base", theme::BLOCKED),
        Some("UNSTABLE") => ("Checks unstable", theme::WORKING),
        Some("HAS_HOOKS") => ("Merge hooks required", theme::MUTED),
        Some("DRAFT") => ("Draft", theme::MUTED),
        Some("CLEAN")
            if pull.decision == "APPROVED"
                && pull.checks.as_deref() == Some("SUCCESS")
                && pull.unresolved == Some(0)
                && pull.unresolved_partial == Some(false) =>
        {
            ("Ready to merge", theme::DONE)
        }
        Some("CLEAN") => ("GitHub reports clean", theme::MUTED),
        _ => ("Status unavailable", theme::MUTED),
    }
}

fn pull_card(s: &State, key: &str, pull: Option<&Pull>, story: &str, touch: bool) -> El {
    let reference = key.to_owned();
    let mut card = col()
        .key("epic-pr-summary")
        .w_full()
        .radius(6.0)
        .border(1.0, color(theme::BORDER))
        .fill(color(theme::CHROME));
    if let Some(pull) = pull {
        let title = pull
            .title
            .strip_prefix(story)
            .map(|title| title.trim_start_matches([':', ' ', '-']))
            .filter(|title| !title.is_empty())
            .unwrap_or(&pull.title);
        let mut heading = row()
            .w_full()
            .gap(5.0)
            .items_center()
            .child(
                text(format!("#{}", pull.number))
                    .font(crate::ui::type_scale::caption().mono())
                    .color(color(theme::INFO)),
            )
            .child(
                text(title)
                    .font(font(12.0, 600.0))
                    .color(color(theme::TEXT))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate()
                    .help_when_truncated(title),
            );
        if let (Some(added), Some(removed)) = (pull.added, pull.removed) {
            heading = heading
                .child(
                    text(format!("+{added}"))
                        .font(font(10.0, 600.0).mono())
                        .color(color(theme::DONE)),
                )
                .child(
                    text(format!("−{removed}"))
                        .font(font(10.0, 600.0).mono())
                        .color(color(theme::BLOCKED)),
                );
        }
        let mut scope = Vec::new();
        if let Some(base) = &pull.base {
            scope.push(format!("into {base}"));
        }
        if let Some(files) = pull.file_count {
            scope.push(format!(
                "{files} {}",
                if files == 1 { "file" } else { "files" }
            ));
        }
        let scope = scope.join(" · ");
        card = card.child(
            col()
                .w_full()
                .px(8.0)
                .py(7.0)
                .gap(3.0)
                .child(heading)
                .children((!scope.is_empty()).then(|| {
                    label(&scope)
                        .font(font(10.5, 500.0).mono())
                        .truncate()
                        .help_when_truncated(&scope)
                })),
        );
        let (review, review_tone) = match pull.decision.as_str() {
            "APPROVED" => ("Approved", theme::DONE),
            "CHANGES_REQUESTED" => ("Changes requested", theme::BLOCKED),
            _ if pull.draft => ("Draft", theme::MUTED),
            _ => ("Review pending", theme::MUTED),
        };
        let incomplete = pull.unresolved_partial == Some(true)
            || (pull.unresolved.is_some() && pull.unresolved_partial.is_none());
        let (review, review_tone) = match pull.unresolved {
            Some(count @ 1..) => {
                let prefix = if incomplete { "≥" } else { "" };
                (
                    format!("{review} · {prefix}{count} unresolved"),
                    theme::BLOCKED,
                )
            }
            _ if incomplete => (format!("{review} · threads incomplete"), theme::MUTED),
            _ => (review.to_owned(), review_tone),
        };
        let (checks, check_tone) = match pull.checks.as_deref() {
            Some("SUCCESS") => ("Passing", theme::DONE),
            Some("FAILURE" | "ERROR") => ("Failing", theme::BLOCKED),
            Some("PENDING" | "EXPECTED") => ("Running", theme::WORKING),
            _ => ("Unavailable", theme::MUTED),
        };
        let (merge, merge_tone) = merge_fact(pull);
        card = card
            .child(divider())
            .child(fact("Review", &review, review_tone))
            .child(divider())
            .child(fact("Checks", checks, check_tone))
            .child(divider())
            .child(fact("Merge", merge, merge_tone));
    } else {
        card = card.child(
            text(key)
                .font(crate::ui::type_scale::caption().mono())
                .color(color(theme::INFO))
                .px(8.0)
                .py(7.0)
                .truncate(),
        );
    }
    let mut actions = row()
        .w_full()
        .flex_wrap()
        .gap(3.0)
        .px(3.0)
        .py(2.0)
        .items_center()
        .child(
            chrome_button(PR_REVIEW, "Open review", false, move |s, tx| {
                s.open_epic_pull(&reference, &StoryReviewAction::Pull, tx);
            })
            .press_on_return()
            .h(target_size(touch, 24.0))
            .disabled(s.review.worker.is_none()),
        );
    if let Some(url) = pull_url(key) {
        actions = actions.child(
            chrome_button("epic-open-github", "GitHub", false, move |s, tx| {
                open(s, tx, &url)
            })
            .press_on_return()
            .label("Open this pull request on GitHub")
            .h(target_size(touch, 24.0)),
        );
    }
    card.child(divider()).child(actions)
}

fn pull_files(s: &State, key: &str, pull: &Pull, touch: bool) -> Option<El> {
    let more = more_files(pull);
    if pull.changed.is_empty() && more.is_none() {
        return None;
    }
    Some(
        col()
            .key("epic-pr-files")
            .w_full()
            .children(pull.changed.iter().map(|file| changed_file(s, key, file, touch)))
            .children(more.map(|more| {
                let noun = if more == 1 { "file" } else { "files" };
                let caption = format!("Browse {more} more {noun}");
                patch_action(
                    s,
                    key,
                    StoryReviewAction::MoreFiles,
                    row()
                        .key(MORE_FILES)
                        .label(&caption)
                        .h(target_size(touch, 22.0))
                        .px(4.0)
                        .items_center()
                        .radius(4.0)
                        .hover(color(theme::SELECTED))
                        .child(
                            label(&caption)
                                .font(crate::ui::type_scale::metadata())
                                .color(color(theme::LINK))
                                .truncate(),
                        ),
                )
            })),
    )
}
