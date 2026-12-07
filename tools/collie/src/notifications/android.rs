//! Android system alerts for Collie HQ requests and waits.
#![allow(unsafe_code)]

use crate::{State, command_ui::CommandView, hq::Attention, ui::chrome_button, worker::Connection};
use jni::{
    JNIEnv,
    objects::{JObject, JString},
};
use rune::{El, Tx, Waker};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct View {
    permission: bool,
    activation: Option<(String, Instant)>,
}

#[derive(Default)]
struct Inbox {
    permission: Option<bool>,
    activation: Option<String>,
    wake: Option<Waker>,
}

static INBOX: Mutex<Option<Inbox>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn inbox<R>(f: impl FnOnce(&mut Inbox) -> R) -> R {
    f(INBOX.lock().unwrap().get_or_insert_with(Inbox::default))
}

fn dispatch(data: Value) {
    let _ = crate::android_host::dispatch("dispatchCollieAlerts", &data.to_string());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_onCollieAlertEvent(
    mut env: JNIEnv<'_>,
    _activity: JObject<'_>,
    event: JString<'_>,
) {
    let Ok(event) = env.get_string(&event) else {
        return;
    };
    let event: String = event.into();
    let Ok(event) = serde_json::from_str::<Value>(&event) else {
        return;
    };
    let wake = inbox(|inbox| {
        if let Some(permission) = event["permission"].as_bool() {
            inbox.permission = Some(permission);
        }
        if let Some(id) = event["id"]
            .as_str()
            .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            inbox.activation = Some(id.to_owned());
        }
        inbox.wake.clone()
    });
    if let Some(wake) = wake {
        wake();
    }
}

pub(crate) fn setup(wake: Waker) {
    inbox(|inbox| inbox.wake = Some(wake));
    dispatch(json!({ "op": "status" }));
}

pub(super) fn controls(s: &State) -> Option<El> {
    let enabled = s.command.desktop_alerts() && s.desktop_alerts.permission;
    Some(
        chrome_button("desktop-alerts", "Phone alerts", enabled, |s, _| {
            let allowed = s.desktop_alerts.permission;
            let enabled = !allowed || !s.command.desktop_alerts();
            CommandView::save_desktop_alerts(s, enabled);
            ENABLED.store(enabled, Ordering::Relaxed);
            if enabled && !allowed {
                dispatch(json!({ "op": "request" }));
            } else if !enabled {
                dispatch(json!({ "op": "clear" }));
            }
        })
        .h(44.0)
        .press_on_return()
        .checked(enabled)
        .help("Show phone notifications for agent requests and waits"),
    )
}

/// Run from the HQ reader, which keeps polling while Rune has no drawing surface.
pub(crate) fn attention_feed(enabled: bool) -> impl FnMut(&Attention) + Send + 'static {
    ENABLED.store(enabled, Ordering::Relaxed);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    dispatch(json!({ "op": "reset", "generation": generation }));
    let mut previous: Option<HashSet<String>> = None;
    move |attention| {
        if generation != GENERATION.load(Ordering::Relaxed) {
            return;
        }
        let live: HashSet<_> = attention
            .notifications
            .iter()
            .filter(|event| super::system_alert(event))
            .map(|event| event.id.clone())
            .collect();
        if let Some(previous) = &previous {
            for id in previous.difference(&live) {
                dispatch(json!({ "op": "remove", "id": id, "generation": generation }));
            }
            if ENABLED.load(Ordering::Relaxed) {
                for event in attention
                    .notifications
                    .iter()
                    .filter(|event| live.contains(&event.id) && !previous.contains(&event.id))
                {
                    let title: String = event.title.chars().take(120).collect();
                    dispatch(json!({ "op": "post", "id": event.id, "title": title,
                        "generation": generation }));
                }
            }
        }
        previous = Some(live);
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let (permission, activation) =
        inbox(|inbox| (inbox.permission.take(), inbox.activation.take()));
    let changed = permission.is_some_and(|allowed| {
        std::mem::replace(&mut s.desktop_alerts.permission, allowed) != allowed
    });
    if let Some(id) = activation {
        s.desktop_alerts.activation = Some((id, Instant::now() + Duration::from_secs(15)));
        tx.wake_after(Duration::from_secs(15));
    }
    if let Some((id, expires)) = s.desktop_alerts.activation.take() {
        if s.attention_loaded
            && matches!(s.snapshot.connection, Connection::Online(_))
            && !s.launch.open
            && s.wait_target.is_none()
            && s.link_draft.is_none()
            && s.confirm_close.is_none()
        {
            s.notification_needs_you = false;
            super::open_toast(s, tx, &id);
            return true;
        }
        if Instant::now() < expires {
            s.desktop_alerts.activation = Some((id, expires));
        }
    }
    changed
}
