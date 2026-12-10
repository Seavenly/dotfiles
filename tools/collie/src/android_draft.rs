//! Uses Android's text editor and IME while keeping the shared terminal draft and send path.
#![allow(unsafe_code)]

use crate::{State, terminal::composer};
use collie::backend::Target;
use jni::{
    JNIEnv,
    objects::{JObject, JString},
};
use rune::{Tx, Waker};
use serde::Deserialize;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
struct Inbox {
    wake: Option<Waker>,
    event: Option<DraftEvent>,
}

#[derive(Deserialize)]
struct DraftEvent {
    token: u64,
    action: String,
    text: String,
    anchor: usize,
    focus: usize,
}

pub(crate) struct Editor {
    token: u64,
    epoch: u64,
    review: bool,
    target: Target,
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(0);
static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    wake: None,
    event: None,
});

pub(crate) fn setup(wake: Waker) {
    INBOX.lock().unwrap().wake = Some(wake);
}

pub(crate) fn open(s: &mut State, review: bool, target: &Target, tx: &mut Tx) -> bool {
    if s.demo {
        return false;
    }
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed) + 1;
    let draft = composer::drafts_mut(s, review).get(target);
    let text = draft.map_or("", |draft| draft.text.as_str());
    let position = |byte| text[..byte].encode_utf16().count();
    let request = serde_json::json!({
        "op": "open", "token": token, "text": text,
        "anchor": draft.map_or(0, |draft| position(draft.anchor)),
        "focus": draft.map_or(0, |draft| position(draft.focus)),
    });
    if !crate::android_host::dispatch("dispatchCollieDraft", &request.to_string()).unwrap_or(false)
    {
        return false;
    }
    s.android_draft = Some(Editor {
        token,
        epoch: s.snapshot.connection_epoch,
        review,
        target: target.clone(),
    });
    tx.blur();
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(event) = INBOX.lock().unwrap().event.take() else {
        return false;
    };
    let Some(editor) = s
        .android_draft
        .as_ref()
        .filter(|editor| event.token == editor.token)
    else {
        return false;
    };
    let target = editor.target.clone();
    let review = editor.review;
    if editor.epoch == s.snapshot.connection_epoch {
        let draft = composer::drafts_mut(s, review)
            .entry(target.clone())
            .or_default();
        let changed = draft.text != event.text;
        if changed {
            *draft = rune::TextEdit::new(&event.text);
        }
        draft.anchor = byte_at_utf16(&event.text, event.anchor);
        draft.focus = byte_at_utf16(&event.text, event.focus);
        if changed {
            composer::draft_changed(s, review, &target);
        }
        let active = if review {
            s.review_agent_route()
                .is_some_and(|route| route.target == target)
        } else {
            s.snapshot.selected.as_ref() == Some(&target)
        };
        if event.action == "send" && active && !event.text.is_empty() {
            composer::submit(s, review, &target, tx);
        }
    }
    if event.action != "edit" {
        s.android_draft = None;
        tx.focus_when_shown("compact-terminal-input", false);
    }
    true
}

fn byte_at_utf16(text: &str, mut offset: usize) -> usize {
    for (byte, ch) in text.char_indices() {
        if offset < ch.len_utf16() {
            return byte;
        }
        offset -= ch.len_utf16();
    }
    text.len()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieDraftEvent(
    mut env: JNIEnv<'_>,
    _activity: JObject<'_>,
    raw: JString<'_>,
) {
    let Ok(raw) = env.get_string(&raw) else {
        return;
    };
    let text: String = raw.into();
    let Ok(event) = serde_json::from_str::<DraftEvent>(&text) else {
        return;
    };
    let wake = {
        let mut inbox = INBOX.lock().unwrap();
        inbox.event = Some(event);
        inbox.wake.clone()
    };
    if let Some(wake) = wake {
        wake();
    }
}
