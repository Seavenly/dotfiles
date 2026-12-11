use collie::{
    hq::ReviewDepth,
    review::{Labels, Snooze},
};
use rune::{El, Key, KeyEvent, Tx, col, el, row, text};

use super::{
    Filter, Selection, Sort, clear_filter, cycle_sort, move_focus, open_scope, refresh, set_author,
    show_filter, toggle_author,
};
use crate::{
    State,
    review_ui::status::PullStatus,
    theme,
    ui::{chrome_button, color, font, relative_age, terminal_for, unix_time},
};

#[derive(Clone)]
pub(super) enum QueueSelection {
    Pull(String),
    Worktree(String),
    Saved { slug: String, key: String },
}

impl QueueSelection {
    pub(super) fn matches(&self, selection: &Selection) -> bool {
        match (self, selection) {
            (Self::Pull(key), Selection::Pull(other))
            | (Self::Worktree(key), Selection::Worktree(other)) => key == other,
            (
                Self::Saved { slug, key },
                Selection::Saved {
                    slug: other_slug,
                    key: other_key,
                },
            ) => slug == other_slug && key == other_key,
            _ => false,
        }
    }

    fn key(&self) -> Option<&str> {
        match self {
            Self::Pull(key) | Self::Saved { key, .. } => Some(key),
            Self::Worktree(_) => None,
        }
    }
}

impl From<QueueSelection> for Selection {
    fn from(selection: QueueSelection) -> Self {
        match selection {
            QueueSelection::Pull(key) => Self::Pull(key),
            QueueSelection::Worktree(slug) => Self::Worktree(slug),
            QueueSelection::Saved { slug, key } => Self::Saved { slug, key },
        }
    }
}

pub(super) struct Entry {
    pub(super) key: String,
    pub(super) title: String,
    pub(super) reference: String,
    pub(super) status: String,
    pub(super) split_status: Option<PullStatus>,
    pub(super) labels: Labels,
    // One-based index into labels.names.
    pub(super) review_gate_label: Option<NonZeroUsize>,
    pub(super) byline: Option<String>,
    pub(super) updated: Option<u64>,
    pub(super) lane: Filter,
    pub(super) tone: RowTone,
    pub(super) selection: QueueSelection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowTone {
    Muted,
    Dimmed,
    Team,
    Blocked,
    Done,
}

impl RowTone {
    fn ink(self) -> theme::Role {
        match self {
            Self::Muted => theme::MUTED,
            Self::Dimmed => theme::QUIET,
            Self::Team => theme::ACCENT,
            Self::Blocked => theme::BLOCKED,
            Self::Done => theme::DONE,
        }
    }
}

pub(super) const COMPACT_WIDTH: f32 = 290.0;
pub(super) const AUTHOR_WIDTH: f32 = 350.0;

type RowAction = fn(&mut State, &mut Tx) -> bool;

fn row_action(event: &KeyEvent) -> Option<RowAction> {
    let plain = event.mods == Default::default();
    if plain && event.key == Key::Enter {
        return Some(State::activate_review_row);
    }
    let Key::Text(key) = &event.key else {
        return None;
    };
    let shift = rune::Mods {
        shift: true,
        ..Default::default()
    };
    match key.as_str() {
        "t" if plain => Some(State::open_review_tuicr),
        "a" if plain => Some(|s, tx| s.focus_review_agent(tx)),
        "r" if plain => Some(|s, tx| s.begin_review_launch(ReviewDepth::Quick, tx)),
        "d" if plain => Some(|s, _| s.mark_new_review_feedback_seen()),
        "c" | "y" if plain => Some(State::copy_review_reference),
        "o" if plain => Some(State::open_review_github),
        "s" if plain => Some(|s, _| s.snooze_team_review(Snooze::NextWorkday)),
        "u" if plain => Some(toggle_author),
        "R" if plain || event.mods == shift => {
            Some(|s, tx| s.begin_review_launch(ReviewDepth::Detailed, tx))
        }
        "D" if plain || event.mods == shift => Some(|s, _| s.open_native_review()),
        "S" if plain || event.mods == shift => Some(|s, _| s.snooze_team_review(Snooze::Week)),
        _ => None,
    }
}

impl Entry {
    pub(super) fn view(&self, s: &State) -> El {
        let selection = Selection::from(self.selection.clone());
        let click_selection = selection.clone();
        let double_click_selection = selection.clone();
        let chosen = Some(&selection) == s.review.selection.as_ref();
        let secondary = theme::secondary_text(chosen);
        let byline = self.byline.as_ref().map(|author| format!("@{author}"));
        let team = self.lane == Filter::Team;
        let worktree = self.lane == Filter::Agents;
        let age = self
            .updated
            .and_then(|updated| relative_age(updated, unix_time()));
        let agent = self.linked_agent_label(s, chosen);
        let diff = self.has_diff_terminal(s, chosen);
        let width = crate::review_ui::sizing::width(s);
        let author = byline.as_deref().filter(|_| s.review.sort != Sort::Author);
        let compact = width < COMPACT_WIDTH;
        let dimmed = self.tone == RowTone::Dimmed;
        let signal_parts = self
            .split_status
            .as_ref()
            .filter(|_| !dimmed)
            .map_or([None, None], PullStatus::parts);
        let prioritize_reason =
            compact && (!self.status.is_empty() || signal_parts.iter().any(Option::is_some));
        let preferred_label = self
            .review_gate_label
            .and_then(|index| self.labels.names.get(index.get() - 1))
            .map(String::as_str);
        let gate = preferred_label.filter(|_| compact);
        let author_below = author.is_some() && width < AUTHOR_WIDTH;
        let labels_shown = match (prioritize_reason, author_below, compact) {
            (true, _, _) | (false, true, true) => 0,
            (false, true, false) => 1,
            (false, false, _) => 2,
        };
        let markers = |below: bool| {
            let show = below == compact && (!prioritize_reason || chosen);
            [
                agent
                    .as_deref()
                    .filter(|_| show)
                    .map(|label| self.marker("agent", label, theme::ACCENT_TEXT)),
                (diff && show).then(|| self.marker("diff", "Diff", theme::DONE)),
            ]
        };
        let age_label = |below| {
            age.as_deref()
                .filter(|_| below == compact && !prioritize_reason)
                .map(|age| {
                    text(age)
                        .key("review-updated")
                        .font(font(10.0, 500.0).mono())
                        .color(color(secondary))
                })
        };
        let badge = |name: &str, width: f32| {
            crate::review_ui::labels::badge(
                name,
                self.labels.colors.get(name).map(String::as_str),
                true,
            )
            .key(format!("review-queue-label/{}/{name}", self.key))
            .max_w(width)
        };
        let updated = age.as_ref().map(|age| format!("Updated {age}"));
        let description = [
            Some(self.title.as_str()),
            Some(self.selection.key().unwrap_or(&self.reference)),
            byline.as_deref(),
            (!self.status.is_empty())
                .then_some(self.status.as_str())
                .or((self.lane == Filter::Saved).then_some("Saved review")),
            agent.as_deref(),
            diff.then_some("Open diff terminal"),
            updated.as_deref(),
        ]
        .into_iter()
        .flatten()
        .chain(signal_parts.iter().flatten().map(|part| part.text.as_ref()))
        .chain(self.labels.names.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(", ");
        let mark = self.split_status.as_ref().map_or_else(
            || el().size(6.0, 6.0).radius(3.0).fill(color(self.tone.ink())),
            |status| status.mark(&self.key, dimmed),
        );
        let mut status = row().grow(1.0).min_w(0.0).gap(4.0).items_center();
        for (index, (caption, tone)) in signal_parts
            .iter()
            .flatten()
            .map(|part| {
                let tone = if part.tone == theme::MUTED {
                    secondary
                } else {
                    part.tone
                };
                (part.text.as_ref(), tone)
            })
            .chain((!self.status.is_empty()).then(|| {
                let tone = match self.tone {
                    RowTone::Muted | RowTone::Dimmed => secondary,
                    RowTone::Team => theme::ACCENT_TEXT,
                    RowTone::Blocked => theme::ERROR_TEXT,
                    RowTone::Done => theme::DONE,
                };
                (self.status.as_str(), tone)
            }))
            .enumerate()
        {
            if index > 0 {
                if compact {
                    break;
                }
                status = status.child(text("·").font(font(11.0, 500.0)).color(color(theme::QUIET)));
            }
            status = status.child(
                text(caption)
                    .key(format!("review-status/{}/{index}", self.key))
                    .font(font(11.0, 500.0))
                    .color(color(tone))
                    .min_w(0.0)
                    .truncate(),
            );
        }
        row()
            .focusable(true)
            .focus_ring(1.0, 0.0, color(theme::LINK))
            .role("button")
            .label(&description)
            .help(description)
            .on_press_tx(crate::journal::press(
                "review-queue-pr",
                move |s: &mut State, tx| {
                    s.review.query_open = false;
                    s.select_review(click_selection.clone());
                    if crate::ui::Drawer::dismiss_sidebar(s) {
                        tx.focus_when_shown("compact-review-detail", tx.by_keys());
                    }
                },
            ))
            .on_double_press_tx(move |s: &mut State, tx| {
                crate::ui::Drawer::dismiss_sidebar(s);
                s.select_review(double_click_selection.clone());
                s.activate_review_row(tx);
            })
            .on_key(move |s: &mut State, event, tx| {
                if event.mods == Default::default() {
                    match &event.key {
                        Key::Escape => {
                            return crate::review_ui::authoring::cancel(s)
                                || crate::review_ui::worktree_actions::cancel(s)
                                || clear_filter(s, event, tx)
                                || crate::review_ui::focus_next(s, tx);
                        }
                        Key::Text(key) if key == "g" => return tx.key_repeat() || refresh(s),
                        Key::Text(key) if key == "f" => {
                            if !tx.key_repeat() {
                                open_scope(s, tx);
                            }
                            return true;
                        }
                        Key::Text(key) if key == "b" && team => {
                            if !tx.key_repeat() {
                                cycle_sort(s, tx);
                            }
                            return true;
                        }
                        Key::Text(key) if key == "/" => {
                            show_filter(s, tx);
                            return true;
                        }
                        _ => {}
                    }
                }
                if worktree
                    && let Some(action) = crate::review_ui::worktree_actions::shortcut(event)
                {
                    if !tx.key_repeat() {
                        s.select_review(selection.clone());
                        action(s, tx);
                    }
                    return true;
                }
                if let Some(action) = row_action(event) {
                    if tx.key_repeat() {
                        return true;
                    }
                    s.select_review(selection.clone());
                    crate::ui::Drawer::dismiss_sidebar(s);
                    return action(s, tx);
                }
                move_focus(s, event, tx, false)
            })
            .w_full()
            .min_w(0.0)
            .h(if gate.is_some() { 66.0 } else { 48.0 })
            .items_center()
            .gap(8.0)
            .radius(4.0)
            .fill(color(if chosen { theme::CHROME } else { theme::PANEL }))
            .hover(color(if chosen {
                theme::SELECTED
            } else {
                theme::CHROME
            }))
            .child(el().w(2.0).h(32.0).radius(1.0).fill(color(if chosen {
                theme::ACCENT
            } else {
                theme::PANEL
            })))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .pr(8.0)
                    .gap(2.0)
                    .child(
                        row()
                            .min_w(0.0)
                            .items_center()
                            .gap(6.0)
                            .child(mark)
                            .child(
                                text(&self.title)
                                    .key(format!("review-title/{}", self.key))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .font(font(13.0, 600.0))
                                    .color(color(if dimmed { secondary } else { theme::TEXT }))
                                    .truncate()
                                    .help_when_truncated(&self.title),
                            )
                            .children(markers(false).into_iter().flatten())
                            .children(self.author(s, author.filter(|_| !author_below)))
                            .children(age_label(false)),
                    )
                    .child(
                        row()
                            .min_w(0.0)
                            .items_center()
                            .gap(5.0)
                            .child(
                                el().w(1.0)
                                    .h(12.0)
                                    .ml(2.0)
                                    .mr(4.0)
                                    .fill(color(theme::BORDER)),
                            )
                            .child(self.reference(
                                if prioritize_reason {
                                    width / 3.0
                                } else {
                                    132.0
                                },
                                secondary,
                            ))
                            .child(status)
                            .children(markers(true).into_iter().flatten())
                            .children(
                                preferred_label
                                    .filter(|_| !compact)
                                    .into_iter()
                                    .chain(
                                        self.labels
                                            .names
                                            .iter()
                                            .map(String::as_str)
                                            .filter(|name| Some(*name) != preferred_label),
                                    )
                                    .take(labels_shown)
                                    .map(|name| badge(name, 68.0)),
                            )
                            .children(
                                self.author(
                                    s,
                                    author.filter(|_| author_below && !prioritize_reason),
                                ),
                            )
                            .children(age_label(true)),
                    )
                    .children(gate.map(|name| row().child(badge(name, 185.0)))),
            )
    }

    fn reference(&self, max_width: f32, tone: theme::Role) -> El {
        let styled = |value: &str| {
            text(value)
                .font(font(11.0, 500.0).mono())
                .color(color(tone))
        };
        if let Some(full) = self.selection.key()
            && let Some((repository, number)) = self.reference.rsplit_once('#')
        {
            return row()
                .items_center()
                .min_w(0.0)
                .max_w(max_width)
                .children(
                    (!repository.is_empty())
                        .then(|| styled(repository).shrink().truncate().help(full)),
                )
                .child(
                    styled(&format!("#{number}"))
                        .key(format!("{}/pr-number", self.key))
                        .help(full),
                );
        }
        styled(&self.reference)
            .max_w(max_width)
            .truncate()
            .help_when_truncated(&self.reference)
    }

    fn marker(&self, kind: &str, label: &str, tone: theme::Role) -> El {
        text(label)
            .key(format!("{}/{}", self.key, kind))
            .font(font(10.0, 600.0))
            .color(color(tone))
            .px(4.0)
            .py(1.0)
    }

    fn linked_agent_label(&self, s: &State, chosen: bool) -> Option<String> {
        let key = self.selection.key()?;
        if chosen
            && s.review.show_agent
            && let Some(companion) = s.review_companion()
        {
            return Some(companion.provider().name().to_owned());
        }
        let mut agents = s
            .attention
            .review_links
            .iter()
            .filter(|link| link.key == key)
            .filter_map(|link| {
                s.attention
                    .agents
                    .iter()
                    .find(|agent| {
                        agent.id == link.agent
                            && agent.archived_at.is_none()
                            && terminal_for(s, &agent.target).is_some()
                    })
                    .map(|agent| agent.provider)
            })
            .chain(s.attention.review_launches.iter().filter_map(|launch| {
                (launch.key == key && terminal_for(s, &launch.target).is_some())
                    .then_some(launch.provider)
            }));
        let first = agents.next()?;
        let remaining = agents.count();
        Some(if remaining == 0 {
            first.name().to_owned()
        } else {
            format!("{} agents", remaining + 1)
        })
    }

    fn has_diff_terminal(&self, s: &State, chosen: bool) -> bool {
        if chosen && s.review_tuicr_target().is_some() {
            return true;
        }
        let Some(key) = self.selection.key() else {
            return false;
        };
        s.review
            .feed
            .open_diffs
            .iter()
            .any(|diff| diff.key == key && terminal_for(s, &diff.target).is_some())
    }

    fn author(&self, s: &State, byline: Option<&str>) -> Option<El> {
        let author = self.byline.as_ref()?;
        let byline = byline?;
        let selected = s
            .review
            .author_filter
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(author));
        let key = self.selection.key()?;
        let author = author.clone();
        Some(
            chrome_button(
                &format!("review-author/{key}"),
                byline,
                selected,
                move |s, tx| {
                    set_author(s, (!selected).then_some(author.as_str()), tx);
                },
            )
            .label(format!("Filter Team PRs by {byline}"))
            .help_when_truncated(byline)
            .h(17.0)
            .px(3.0)
            .max_w(78.0),
        )
    }
}
use std::num::NonZeroUsize;
