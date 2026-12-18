//! A lost receipt can mean Rex already accepted the paste. Resolve it only
//! for the exact draft, connection and terminal that opened this dialog.
use super::{Destination, drafts_mut, retry_needed};
use crate::{State, theme, ui};
use rune::{El, Tx, row};

pub(crate) struct Retry {
    dest: Destination,
    text: String,
    epoch: u64,
}

impl Retry {
    pub(super) fn ask(s: &mut State, dest: Destination, text: String, tx: &mut Tx) {
        s.retry_send = Some(Self {
            dest,
            text,
            epoch: s.snapshot.connection_epoch,
        });
        tx.focus_when_shown("retry-keep", tx.by_keys());
    }

    fn current(&self, s: &State) -> bool {
        let drafts = if self.dest.review {
            &s.compact_review_drafts
        } else {
            &s.compact_drafts
        };
        self.epoch == s.snapshot.connection_epoch
            && !super::attaching(s, &self.dest.target)
            && (self.dest.valid)(s, &self.dest.target)
            && (self.dest.review
                || (super::super::can_input(s)
                    && s.snapshot
                        .frame
                        .as_ref()
                        .is_some_and(|frame| frame.live_for(&self.dest.target))))
            && retry_needed(s, self.dest.review, &self.dest.target)
            && drafts
                .get(&self.dest.target)
                .is_some_and(|d| !d.is_composing() && d.text == self.text)
    }
}

pub(crate) fn keep(s: &mut State, tx: &mut Tx) {
    if let Some(retry) = s.retry_send.take() {
        tx.focus_when_shown(retry.dest.focus, tx.by_keys());
    }
}

fn resolve(s: &mut State, tx: &mut Tx, resend: bool) {
    let Some(retry) = s.retry_send.take() else {
        return;
    };
    tx.focus_when_shown(retry.dest.focus, tx.by_keys());
    if !retry.current(s) {
        return;
    }
    if resend {
        super::send_text(s, retry.dest.review, &retry.dest.target, retry.text, tx);
        if super::sending(s, retry.dest.review, &retry.dest.target) {
            ui::close_expanded_terminal_draft(s, tx);
        }
    } else if let Some(draft) = drafts_mut(s, retry.dest.review).get_mut(&retry.dest.target) {
        draft.clear();
        super::draft_changed(s, retry.dest.review, &retry.dest.target);
    }
}

pub(crate) fn dialog(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    let retry = s.retry_send.as_ref()?;
    let current = retry.current(s);
    let narrow = bounds[2] < 290.;
    let message = if !current {
        "The terminal or draft changed. Review it before retrying."
    } else if narrow {
        "Rex may have received this already."
    } else {
        "Rex didn’t confirm delivery. Sending again could run the same command twice."
    };
    let height = ui::controls::target_size(touch, 32.);
    let actions = row()
        .w_full()
        .items_center()
        .gap(4.)
        .child(
            ui::chrome_button(
                "retry-keep",
                if narrow { "Keep" } else { "Keep draft" },
                false,
                keep,
            )
            .label("Keep draft")
            .px(3.)
            .h(height)
            .min_w(44.),
        )
        .child(
            ui::chrome_button(
                "retry-clear",
                if narrow { "Clear" } else { "Clear draft" },
                false,
                |s, tx| resolve(s, tx, false),
            )
            .label("Clear draft")
            .px(3.)
            .h(height)
            .min_w(44.)
            .disabled(!current),
        )
        .child(rune::el().grow(1.))
        .child(
            ui::button(
                "retry-send",
                if narrow { "Resend" } else { "Send again" },
                |s, tx| resolve(s, tx, true),
            )
            .label("Send again")
            .press_on_return()
            .px(5.)
            .h(height)
            .disabled(!current),
        );
    Some(
        ui::form_overlay("retry-overlay", bounds).padding(4.).child(
            ui::controls::dialog("retry-dialog", "Send unconfirmed", theme::CHROME)
                .modal_tx(true, keep)
                .w_full()
                .max_w(380.)
                .max_h(bounds[3] - 8.)
                .padding(if narrow { 5. } else { 10. })
                .gap(6.)
                .child(ui::label(message).wrap().color(ui::color(theme::TEXT)))
                .child(actions),
        ),
    )
}
