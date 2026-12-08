use std::time::Instant;

use collie::{
    backend::Target,
    review::TuicrSource,
    worker::{Command, Connection, TerminalInput},
};
use rune::{El, Key, TextEdit, Tx, col, row};

use super::{Detail, TUICR_INPUT, preview_card, terminal_content};
use crate::{
    State, terminal, theme,
    ui::{
        button, chrome_button, color, label, terminal_composer_field, terminal_composer_row,
        terminal_for,
    },
};

impl State {
    pub(super) fn restore_parked_tuicr(&mut self) {
        let r = &self.review;
        if let Some(range) = &r.parked_tuicr_pin {
            let (Some(entry), Some(expected)) = (r.worktree(), r.parked_tuicr.as_ref()) else {
                return;
            };
            if entry.pinned_range.as_ref() == Some(range) && entry.health == "current" {
                if !r.pending && r.worker.is_some() {
                    let range = range.clone();
                    let expected = expected.clone();
                    if self.start_tuicr(TuicrSource::RestorePinned {
                        slug: entry.slug.clone(),
                        range: range.clone(),
                        expected: expected.clone(),
                    }) {
                        // The exact passive route can be retried when the worker is replaced.
                        self.review.parked_tuicr = Some(expected);
                        self.review.parked_tuicr_pin = Some(range);
                    }
                }
            } else {
                self.review.parked_tuicr = None;
                self.review.parked_tuicr_pin = None;
                self.review.message =
                    Some("The recorded review changed. Open tuicr for the current range.".into());
            }
            return;
        }
        if let (Some(key), Some(target)) = (r.selection_key(), r.parked_tuicr.as_ref())
            && r.feed
                .open_diffs
                .iter()
                .any(|diff| diff.key == key && &diff.target == target)
            && terminal_for(self, target).is_some()
            && let Some(target) = self.review.parked_tuicr.take()
        {
            self.review.detail = Detail::Tuicr(target);
        }
    }

    pub(crate) fn review_tuicr_target(&self) -> Option<Target> {
        self.review_tuicr_visit_ref()
            .map(|(target, _)| target.clone())
    }

    pub(crate) fn review_tuicr_visit_ref(&self) -> Option<(&Target, u64)> {
        if !self.review.open
            || self.show_notifications
            || !matches!(self.snapshot.connection, Connection::Online(_))
        {
            return None;
        }
        let target = self.review.requested_tuicr.as_ref()?;
        self.snapshot
            .review
            .tuicr
            .as_ref()?
            .as_ref()
            .ok()
            .filter(|frame| &frame.target == target)
            .map(|_| (target, self.review.tuicr_serial))
    }

    pub(crate) fn review_tuicr_visit(&self) -> Option<(Target, u64)> {
        self.review_tuicr_visit_ref()
            .map(|(target, serial)| (target.clone(), serial))
    }

    fn request_tuicr_size(&mut self, target: Target, take: bool) -> bool {
        if self.review.taking_tuicr {
            return true;
        }
        let size = self.review.tuicr_size;
        if self.send(Command::ReviewTuicrControl { target, size, take }) {
            self.review.taking_tuicr = true;
            self.review.sent_tuicr_size = Some(size);
            self.review.tuicr_resize_retry = None;
            true
        } else {
            false
        }
    }

    pub(crate) fn focus_tuicr(&mut self, tx: &mut Tx) {
        if let Some(target) = self.review_tuicr_target() {
            tx.focus(TUICR_INPUT, false);
            if !self.snapshot.review.tuicr_owns_size {
                self.request_tuicr_size(target, false);
            }
        }
    }

    pub(crate) fn input_tuicr(&mut self, input: TerminalInput) -> bool {
        let Some(target) = self.review_tuicr_target() else {
            return false;
        };
        // The worker handles setup and the first key in the order they came in.
        (self.snapshot.review.tuicr_interactive || self.request_tuicr_size(target.clone(), false))
            && self.send(Command::ReviewTuicrInput(target, input))
    }

    fn take_tuicr_size(&mut self, tx: &mut Tx) {
        if let Some(target) = self.review_tuicr_target() {
            tx.focus(TUICR_INPUT, false);
            self.request_tuicr_size(target, true);
        }
    }

    fn release_tuicr(&mut self, tx: &mut Tx) {
        if let Some(target) = self.review_tuicr_target()
            && self.send(Command::ReviewTuicrRelease(target))
        {
            self.snapshot.review.tuicr_interactive = false;
            self.snapshot.review.tuicr_owns_size = false;
            self.review.sent_tuicr_size = None;
            self.review.tuicr_resize_retry = None;
            tx.focus(super::detail_tools::BUTTON, false);
        }
    }

    pub(crate) fn fit_tuicr(&mut self, size: (u16, u16), tx: &mut Tx) {
        self.review.tuicr_size = size;
        if self
            .review
            .tuicr_resize_retry
            .is_some_and(|retry| Instant::now() < retry)
        {
            return;
        }
        self.review.tuicr_resize_retry = None;
        if self.snapshot.review.tuicr_owns_size
            && self.review.sent_tuicr_size != Some(size)
            && let Some(target) = self.review_tuicr_target()
        {
            if self.send(Command::ReviewTuicrResize(target, size.0, size.1)) {
                self.review.sent_tuicr_size = Some(size);
            } else {
                self.review.tuicr_resize_retry = self.schedule_rex_retry(tx);
            }
        }
    }

    pub(crate) fn poll_review_tuicr_size(&mut self, tx: &mut Tx) -> bool {
        if self
            .review
            .tuicr_resize_retry
            .is_none_or(|retry| Instant::now() < retry)
        {
            return false;
        }
        let previous = self.notice.clone();
        self.fit_tuicr(self.review.tuicr_size, tx);
        self.notice != previous
    }
}

pub(super) fn pane(s: &State, target: &Target) -> El {
    let preview = &s.snapshot.review;
    let mut bar = row().gap(6.0).items_center();
    if s.review.taking_tuicr {
        bar = bar.child(label("Connecting input…"));
    } else if preview.tuicr_owns_size {
        bar = bar.child(
            chrome_button(
                "review-release-tuicr",
                "Release size",
                false,
                State::release_tuicr,
            )
            .h(27.0),
        );
    } else if preview.tuicr_interactive {
        bar = bar.child(label("Shared size")).child(
            chrome_button(
                "review-fit-tuicr",
                "Take size",
                false,
                State::take_tuicr_size,
            )
            .h(27.0),
        );
    }
    let mut content = col().w_full().grow(1.0).min_h(0.0);
    if let Some(error) = &preview.tuicr_error {
        content = content.child(label(error).wrap().padding(8.0));
    }
    let terminal = terminal_content(preview.tuicr.as_ref(), target, |frame| {
        terminal::tuicr(s, frame)
    });
    let touch_controls = terminal::selection::touch_bar(s, Some(terminal::ReviewTerminal::Tuicr))
        .or_else(|| {
            if !s.compact_layout && !cfg!(target_os = "android") {
                return None;
            }
            let visit = terminal::tuicr_touch_visit(s, target)?;
            let composing = s.review.tuicr_composer.as_ref() == Some(target);
            Some(
                col()
                    .key(format!(
                        "review-tuicr-touch/{}/{}",
                        target.session, target.block
                    ))
                    .w_full()
                    .child(touch_keys(target, &visit, composing))
                    .children(composing.then(|| touch_composer(s, target, visit))),
            )
        });
    preview_card(
        "review-tuicr-preview",
        super::subhead("tuicr").color(color(theme::TEXT)),
        Some(theme::DONE),
        bar,
        content.child(terminal).children(touch_controls),
        false,
        false,
    )
}

fn touch_keys(target: &Target, visit: &terminal::ReviewVisit, composing: bool) -> El {
    let keys = [
        ("escape", "Esc", "Escape", Key::Escape),
        ("tab", "Tab", "Tab", Key::Tab),
        ("up", "↑", "Up arrow", Key::Up),
        ("down", "↓", "Down arrow", Key::Down),
        ("left", "←", "Left arrow", Key::Left),
        ("right", "→", "Right arrow", Key::Right),
        ("enter", "↵", "Enter", Key::Enter),
    ];
    row()
        .key("review-tuicr-touch-keys")
        .w_full()
        .px(4.0)
        .items_center()
        .gap(3.0)
        .children(keys.into_iter().map(|(id, caption, label, key)| {
            let visit = visit.clone();
            chrome_button(&format!("tuicr-key/{id}"), caption, false, move |s, tx| {
                terminal::tuicr_touch_key(s, &visit, key.clone(), tx);
            })
            .label(label)
            .preserve_focus_on_press(true)
            .px(3.0)
            .h(44.0)
            .min_w(0.0)
            .grow(1.0)
        }))
        .child({
            let target = target.clone();
            let visit = visit.clone();
            chrome_button("review-tuicr-compose", "Aa", composing, move |s, tx| {
                if !terminal::tuicr_touch_current(s, &visit) {
                    return;
                }
                let open = s.review.tuicr_composer.as_ref() != Some(&target);
                s.review.tuicr_composer = open.then(|| target.clone());
                tx.focus_when_shown(
                    if open {
                        "review-tuicr-draft"
                    } else {
                        "review-tuicr-compose"
                    },
                    false,
                );
            })
            .label("Compose text for tuicr")
            .expanded(composing)
            .px(3.0)
            .h(44.0)
            .min_w(0.0)
            .grow(1.0)
        })
}

fn touch_composer(s: &State, target: &Target, visit: terminal::ReviewVisit) -> El {
    let empty = TextEdit::default();
    let draft = s.compact_review_drafts.get(target).unwrap_or(&empty);
    let owner = target.clone();
    let input_target = target.clone();
    let changed_target = target.clone();
    let paste = move |s: &mut State, tx: &mut Tx| {
        if s.review.tuicr_composer.as_ref() != Some(&owner) || s.review_overlay_open(tx) {
            return;
        }
        let Some(text) = s
            .compact_review_drafts
            .get(&owner)
            .map(|draft| draft.text.clone())
        else {
            return;
        };
        if terminal::paste_tuicr_text(s, &visit, &text) {
            if let Some(draft) = s.compact_review_drafts.get_mut(&owner) {
                draft.clear();
            }
            crate::command_ui::CommandView::save_terminal_draft(s, true, &owner);
            tx.focus_when_shown("review-tuicr-draft", false);
        }
    };
    terminal_composer_row("review-tuicr-composer")
        .child(
            terminal_composer_field(
                "review-tuicr-draft",
                "Text to paste",
                draft,
                move |s| {
                    s.compact_review_drafts
                        .entry(input_target.clone())
                        .or_default()
                },
                paste.clone(),
            )
            .on_input_change(move |s: &mut State, _| {
                crate::command_ui::CommandView::save_terminal_draft(s, true, &changed_target);
            }),
        )
        .child(
            button("review-tuicr-paste", "Paste", paste)
                .press_on_return()
                .preserve_focus_on_press(!draft.is_composing())
                .disabled(draft.text.is_empty() && !draft.is_composing())
                .h(44.0),
        )
}
