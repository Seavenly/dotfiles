use rune::{El, Tx};
use rune_rex_prototype::{
    backend::Target,
    review::{Action, WorktreeLine},
};

use crate::{
    State,
    command_ui::navigation::{self, FocusOrigin},
    ui::{button, terminal_for},
};

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<Pending>,
    ready: Option<Target>,
}

struct Pending {
    request: u64,
    origin: FocusOrigin,
}

pub(super) fn request(s: &mut State, file: String, line: u32, text: String) -> bool {
    if s.review.pending {
        return false;
    }
    let Some((target, root)) = s.review.worktree_editor_target() else {
        return false;
    };
    let request = s.review.request.wrapping_add(1);
    let line = WorktreeLine {
        target: target.clone(),
        root: root.to_owned(),
        file,
        line,
        text,
    };
    let origin = FocusOrigin::capture(s);
    if s.send_review_request(Action::WorktreeEditor(request, line), request, true) {
        s.review.editor = Editor {
            pending: Some(Pending { request, origin }),
            ready: None,
        };
        true
    } else {
        false
    }
}

pub(super) fn receive(s: &mut State, request: u64, result: Result<Target, String>, tx: &mut Tx) {
    let Some(pending) = s
        .review
        .editor
        .pending
        .take_if(|pending| pending.request == request)
    else {
        return;
    };
    if request != s.review.request {
        return;
    }
    s.review.pending = false;
    if !s.review.open {
        return;
    }
    match result {
        Ok(target) if pending.origin.is_current(s) && !s.review_overlay_open(tx) => {
            open(s, &target, tx)
        }
        Ok(target) => s.review.editor.ready = Some(target),
        Err(error) => s.review.message = Some(error),
    }
}

pub(super) fn view(s: &State) -> Option<El> {
    let target = s.review.editor.ready.clone()?;
    terminal_for(s, &target)?;
    Some(
        button(
            "review-open-ready-editor",
            "Open editor tab",
            move |s, tx| {
                if s.review.editor.ready.as_ref() == Some(&target) {
                    if terminal_for(s, &target).is_some() {
                        open(s, &target, tx);
                    } else {
                        s.review.editor.ready = None;
                        navigation::set_feedback(s, "The editor tab is no longer open.".into(), tx);
                    }
                }
            },
        )
        .h(27.0)
        .help("Open the working-copy editor in Command"),
    )
}

fn open(s: &mut State, target: &Target, tx: &mut Tx) {
    s.review.editor.ready = None;
    s.hide_review(tx);
    s.open_terminal(target, tx);
}
