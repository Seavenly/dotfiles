use std::collections::HashSet;

use collie::{
    backend::Target,
    review_diff::escaped_path,
    worktree::{
        BranchReview, Branches, DiffScope, Repository, branch_kind, branch_name,
        qualified_branch_name,
    },
};
use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text, text_input};

use super::WorktreeView;
use crate::{
    State,
    command_ui::finder::match_words,
    theme,
    ui::{chrome_button, color, font, label},
};

const INPUT: &str = "git-base-input";
const LIST: &str = "git-base-options";
const VISIBLE_CHOICES: usize = 80;
const PAGE_ROWS: usize = 6;

enum Mode {
    Compare,
    Topic,
    Base { topic: String, topic_query: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Native,
    Tuicr,
}

pub(super) struct Picker {
    pub root: String,
    mode: Mode,
    destination: Destination,
    query: TextEdit,
    cursor: Option<String>,
    cursor_query: String,
}

impl Picker {
    fn new(root: String, mode: Mode, destination: Destination) -> Self {
        Self {
            root,
            mode,
            destination,
            query: TextEdit::new(""),
            cursor: None,
            cursor_query: String::new(),
        }
    }

    fn active(&self, choices: &[Choice<'_>]) -> Option<usize> {
        if self.cursor_query == self.query.text
            && let Some(reference) = &self.cursor
        {
            return choices
                .iter()
                .position(|choice| choice.reference == reference);
        }
        (!choices.is_empty()).then_some(0)
    }

    fn select(&mut self, reference: String) {
        self.cursor = Some(reference);
        self.cursor_query.clone_from(&self.query.text);
    }
}

fn current(git: &WorktreeView) -> Option<(&Picker, &Target, &Repository)> {
    let picker = git.compare.as_ref()?;
    let (_, target) = git.target.as_ref()?;
    let repo = git.value.as_ref()?.repository.as_ref()?;
    (repo.root == picker.root).then_some((picker, target, repo))
}

struct Choice<'a> {
    reference: &'a str,
    badge: &'static str,
    kind: Option<&'static str>,
}

fn references(branches: &Branches) -> impl Iterator<Item = (&str, bool)> + Clone {
    branches
        .options
        .iter()
        .map(|branch| (branch.reference.as_str(), branch.suggested))
        .chain(
            branches
                .current
                .as_deref()
                .map(|reference| (reference, true)),
        )
}

fn options<'a>(repo: &'a Repository, picker: &Picker) -> Vec<Choice<'a>> {
    let Some(branches) = &repo.branches else {
        return Vec::new();
    };
    let query = picker.query.text.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let refs = references(branches);
    let mut seen = HashSet::new();
    let duplicates: HashSet<_> = refs
        .clone()
        .map(|(reference, _)| branch_name(reference))
        .filter(|name| !seen.insert(*name))
        .collect();
    let mut choices: Vec<_> = refs
        .filter_map(|(reference, suggested)| {
            let is_current = branches.current.as_deref() == Some(reference);
            let is_default = branches.default.as_deref() == Some(reference);
            let (preferred, badge) = match &picker.mode {
                Mode::Compare if !is_current => (suggested, ""),
                Mode::Topic if picker.destination == Destination::Native || !is_default => (
                    is_current,
                    if is_current {
                        "current"
                    } else if is_default {
                        "default"
                    } else {
                        ""
                    },
                ),
                Mode::Base { topic, .. } if topic != reference => {
                    (is_default, if is_default { "default" } else { "" })
                }
                _ => return None,
            };
            let branch = branch_name(reference);
            let name = branch.to_lowercase();
            let leaf = name.rsplit('/').next().unwrap_or(&name);
            let kind = branch_kind(reference);
            match_words(
                &words,
                &[
                    (leaf, 0, true),
                    (&name, 7, true),
                    (kind.unwrap_or_default(), 14, false),
                ],
            )
            .map(|score| {
                (
                    score,
                    !preferred,
                    name,
                    Choice {
                        reference,
                        badge,
                        kind: kind.filter(|_| duplicates.contains(branch)),
                    },
                )
            })
        })
        .collect();
    choices.sort_unstable_by(|a, b| {
        (a.0, a.1, &a.2, a.3.reference).cmp(&(b.0, b.1, &b.2, b.3.reference))
    });
    choices
        .into_iter()
        .take(VISIBLE_CHOICES)
        .map(|(_, _, _, branch)| branch)
        .collect()
}

fn option_key(reference: &str) -> String {
    format!("git-base/{reference}")
}

fn close(s: &mut State, tx: &mut Tx) {
    if let Some(picker) = &mut s.command.worktree.compare {
        match &picker.mode {
            Mode::Base { topic, topic_query } => {
                let topic = topic.clone();
                let topic_query = TextEdit::new(topic_query);
                *picker = Picker::new(picker.root.clone(), Mode::Topic, picker.destination);
                picker.query = topic_query;
                tx.scroll_into_view_in(LIST, option_key(&topic));
                picker.select(topic);
                tx.focus(INPUT, false);
                return;
            }
            Mode::Compare => tx.focus("git-compare", false),
            Mode::Topic => tx.focus("git-review-branch", false),
        }
    }
    s.command.worktree.compare = None;
}

fn choose(s: &mut State, reference: &str, tx: &mut Tx) {
    let Some((picker, target, _)) = current(&s.command.worktree) else {
        return;
    };
    if s.snapshot.selected.as_ref() != Some(target) {
        return;
    }
    let target = target.clone();
    let root = picker.root.clone();
    match &picker.mode {
        Mode::Compare => {
            s.command.worktree.compare = None;
            s.open_local_diff(
                target,
                root,
                DiffScope::Branch(reference.to_owned()),
                None,
                tx,
            );
        }
        Mode::Topic => {
            s.command.worktree.compare = Some(Picker::new(
                root,
                Mode::Base {
                    topic: reference.into(),
                    topic_query: picker.query.text.clone(),
                },
                picker.destination,
            ));
            tx.focus(INPUT, false);
        }
        Mode::Base { topic, .. } if picker.destination == Destination::Native => {
            let scope = DiffScope::BranchPair {
                base: reference.into(),
                topic: topic.clone(),
            };
            s.command.worktree.compare = None;
            s.open_local_diff(target, root, scope, None, tx);
        }
        Mode::Base { topic, .. } => super::branch_launch::start(
            s,
            tx,
            BranchReview {
                terminal: target,
                root,
                base: reference.into(),
                topic: topic.clone(),
            },
        ),
    }
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        close(s, tx);
        return true;
    }
    if !matches!(
        event.key,
        Key::Down | Key::Up | Key::PageDown | Key::PageUp | Key::Enter
    ) {
        return false;
    }
    let Some((picker, _, repo)) = current(&s.command.worktree) else {
        return true;
    };
    let choices = options(repo, picker);
    if choices.is_empty() {
        return true;
    }
    let cursor = picker.active(&choices);
    if event.key == Key::Enter {
        if let Some(cursor) = cursor
            && !tx.key_repeat()
        {
            let base = choices[cursor].reference.to_owned();
            choose(s, &base, tx);
        }
    } else {
        let delta = match event.key {
            Key::Up => -1,
            Key::PageUp => -(PAGE_ROWS as isize),
            Key::PageDown => PAGE_ROWS as isize,
            _ => 1,
        };
        let index = cursor.map_or(0, |index| {
            index.saturating_add_signed(delta).min(choices.len() - 1)
        });
        let reference = choices[index].reference.to_owned();
        tx.scroll_into_view_in(LIST, option_key(&reference));
        let picker = s
            .command
            .worktree
            .compare
            .as_mut()
            .expect("branch picker is open");
        picker.select(reference);
    }
    true
}

fn start(s: &mut State, tx: &mut Tx, target: &Target, root: &str, mode: Mode) {
    if s.snapshot.selected.as_ref() != Some(target) {
        return;
    }
    let git = &mut s.command.worktree;
    git.compare = Some(Picker::new(root.to_owned(), mode, Destination::Tuicr));
    git.branch_error = None;
    git.next = None;
    tx.focus_when_shown(INPUT, false);
}

pub(super) fn start_review(s: &mut State, tx: &mut Tx, target: &Target, root: &str) {
    start(s, tx, target, root, Mode::Topic);
}

fn destination_button(picker: &Picker, dest: Destination, key: &str, title: &str) -> El {
    let active = picker.destination == dest;
    chrome_button(key, title, active, move |s, tx| {
        if let Some(picker) = s.command.worktree.compare.as_mut()
            && matches!(picker.mode, Mode::Topic)
        {
            picker.destination = dest;
            picker.cursor = None;
            tx.scroll_to_y(LIST, 0.0);
            tx.focus(INPUT, false);
        }
    })
    .checked(active)
}

pub(super) fn view(git: &WorktreeView, target: &Target, repo: &Repository, touch: bool) -> El {
    let Some(picker) = git
        .compare
        .as_ref()
        .filter(|picker| picker.root == repo.root)
    else {
        let mut actions = row().w_full().flex_wrap().items_center().gap(2.0);
        actions = actions.child({
            let root = repo.root.clone();
            let target = target.clone();
            chrome_button("git-compare", "Compare branch…", false, move |s, tx| {
                start(s, tx, &target, &root, Mode::Compare);
            })
            .h(super::control_size(touch, 24.0))
            .px(5.0)
        });
        if git.branch_launch.is_some() {
            actions = actions.child(label("Opening branch review…").key("git-branch-opening"));
        } else {
            let root = repo.root.clone();
            let target = target.clone();
            actions = actions.child(
                chrome_button(
                    "git-review-branch",
                    "Review two branches…",
                    false,
                    move |s, tx| {
                        start_review(s, tx, &target, &root);
                    },
                )
                .h(super::control_size(touch, 24.0))
                .px(5.0),
            );
        }
        return actions;
    };
    let choices = options(repo, picker);
    let active = picker.active(&choices);
    let mut list = col().w_full().gap(3.0);
    for (index, choice) in choices.iter().enumerate() {
        let reference = choice.reference.to_owned();
        let name = escaped_path(branch_name(&reference));
        let description = choice
            .kind
            .map_or_else(|| name.to_string(), |kind| format!("{name}, {kind} branch"));
        let mut item = row()
            .key(option_key(&reference))
            .role("option")
            .focusable(true)
            .focus_selected(active == Some(index))
            .press_on_return()
            .label(description)
            .help(escaped_path(&reference))
            .w_full()
            .h(25.0)
            .px(7.0)
            .gap(6.0)
            .items_center()
            .radius(4.0)
            .fill(color(if active == Some(index) {
                theme::SELECTED
            } else {
                theme::CHROME
            }))
            .hover(color(theme::option_hover(active == Some(index))))
            .child(
                text(name)
                    .font(font(11.0, 500.0).mono())
                    .color(color(theme::TEXT))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        let metadata = [
            choice.kind,
            (!choice.badge.is_empty()).then_some(choice.badge),
        ];
        for caption in metadata.into_iter().flatten() {
            item = item.child(label(caption));
        }
        list = list.child(
            item.on_press_tx(crate::journal::press("branch-choice", move |s, tx| {
                choose(s, &reference, tx)
            })),
        );
    }
    if choices.is_empty() {
        list = list.child(
            label(if let Some(error) = &repo.branch_error {
                error.as_str()
            } else if git.pending || git.next.is_none() {
                "Reading branches…"
            } else if repo
                .branches
                .as_ref()
                .is_some_and(|data| data.options.is_empty())
            {
                "No other branches in this checkout"
            } else if repo.branches.is_none() {
                "Branch list unavailable"
            } else {
                "No matching branches"
            })
            .wrap(),
        );
    }
    let (heading, placeholder, leave) = match &picker.mode {
        Mode::Compare => (None, "Find a base branch", "Close"),
        Mode::Topic => (
            Some("Branch to review".to_owned()),
            "Find the topic branch",
            "Cancel",
        ),
        Mode::Base { topic, .. } => (
            Some(format!(
                "Base for {}",
                if repo.branches.as_ref().is_some_and(|branches| {
                    references(branches).any(|(other, _)| {
                        other != topic && branch_name(other) == branch_name(topic)
                    })
                }) {
                    qualified_branch_name(topic)
                } else {
                    escaped_path(branch_name(topic)).into_owned()
                }
            )),
            "Find a base branch",
            "Back",
        ),
    };
    let mut search = text_input(&picker.query, font(12.0, 500.0))
        .key(INPUT)
        .role("searchbox")
        .label(placeholder)
        .controls(LIST)
        .help("Use Up, Down, Page Up, or Page Down to browse the matching branches")
        .single_line()
        .h(28.0)
        .grow(1.0)
        .min_w(0.0)
        .px(6.0)
        .fill(color(theme::CHROME))
        .color(color(theme::TEXT))
        .placeholder(format!("{placeholder}…"), color(theme::MUTED))
        .on_edit(|s: &mut State| {
            &mut s
                .command
                .worktree
                .compare
                .as_mut()
                .expect("branch picker is open")
                .query
        })
        .on_input_change(|s: &mut State, tx| {
            if let Some(picker) = &mut s.command.worktree.compare {
                picker.cursor = None;
            }
            tx.scroll_to_instant(LIST, 0.0, 0.0);
        })
        .on_input_key(input_key);
    if let Some(active) = active {
        search = search.active_descendant(option_key(choices[active].reference));
    }
    let mut panel = col().key("git-branch-picker").w_full().gap(6.0);
    if matches!(picker.mode, Mode::Topic) {
        panel = panel.child(
            row()
                .items_center()
                .gap(4.0)
                .child(destination_button(
                    picker,
                    Destination::Native,
                    "git-review-native",
                    "Native diff",
                ))
                .child(destination_button(
                    picker,
                    Destination::Tuicr,
                    "git-review-tuicr",
                    "tuicr",
                )),
        );
    }
    if let Some(heading) = heading {
        panel = panel.child(label(heading.as_str()).key("git-branch-step").wrap());
    }
    let panel = panel
        .child(
            row().w_full().items_center().gap(4.0).child(search).child(
                chrome_button("git-compare-close", leave, false, close)
                    .press_on_return()
                    .h(26.0)
                    .px(7.0),
            ),
        )
        .child(
            col()
                .key(LIST)
                .role("listbox")
                .label("Matching branches")
                .w_full()
                .h((choices.len().clamp(1, PAGE_ROWS) as f32) * 28.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        );
    if repo
        .branches
        .as_ref()
        .is_some_and(|branches| branches.limited)
    {
        panel.child(label("Branch list limited to the first 4,000 refs").wrap())
    } else if choices.len() == VISIBLE_CHOICES {
        panel.child(label("Type to find more branches").wrap())
    } else {
        panel
    }
}
