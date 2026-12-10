//! Marks the Escape Rune dispatches synchronously for Android system Back.
use rune::{Key, KeyEvent};
use std::cell::Cell;

thread_local! {
    static DISPATCHING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn dispatching(active: bool) {
    DISPATCHING.set(active);
}

pub(crate) fn in_progress() -> bool {
    DISPATCHING.get()
}

pub(crate) fn is_back(event: &KeyEvent) -> bool {
    event.key == Key::Escape && event.mods == Default::default() && in_progress()
}

pub(crate) fn navigate(s: &mut crate::State, event: &KeyEvent, tx: &mut rune::Tx) -> bool {
    if !is_back(event) {
        return false;
    }
    #[cfg(all(target_os = "android", feature = "android-client"))]
    if !s.demo && s.android.editing {
        return crate::android_connection::cancel_edit(s, tx);
    }
    if crate::ui::close_expanded_terminal_draft(s, tx) {
        return true;
    }
    if crate::command_ui::workspace_overlay_open(s)
        || crate::review_ui::drafts::open(s)
        || crate::review_ui::files::open(s)
    {
        return false;
    }
    if crate::review_ui::patch_toolbar::android_back(s, event, tx)
        || crate::review_ui::agent_picker_back(s, event, tx)
        || (s.review.open && s.back_in_review(tx))
    {
        return true;
    }
    if s.epic.open {
        s.back_in_epic(tx);
        return true;
    }
    if s.today.open && s.back_in_today(tx) {
        return true;
    }
    if s.review.open || s.today.open {
        s.show_command(tx);
        tx.focus_when_shown("terminal", false);
        return true;
    }
    // Let the Android host handle Back at the root of Command.
    false
}
