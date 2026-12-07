//! Android system alerts for Collie HQ requests and waits.
#![allow(unsafe_code)]

use crate::{State, command_ui::CommandView, hq::Attention, ui::chrome_button};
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
};

#[derive(Default)]
pub(crate) struct View {
    permission: bool,
}

#[derive(Default)]
struct Inbox {
    permission: Option<bool>,
    activation: Option<String>,
    error: Option<String>,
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
        if let Some(error) = event["error"].as_str() {
            inbox.error = Some(error.to_owned());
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
            dispatch(json!({ "op": "enabled", "value": enabled }));
            if enabled && !allowed {
                dispatch(json!({ "op": "request" }));
            }
        })
        .h(44.0)
        .press_on_return()
        .checked(enabled)
        .help("Keep agent requests and waits available while Collie is in the background"),
    )
}

/// Run from the HQ reader, which keeps polling while Rune has no drawing surface.
pub(crate) fn attention_feed(enabled: bool) -> (u64, impl FnMut(&Attention) + Send + 'static) {
    ENABLED.store(enabled, Ordering::Relaxed);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let mut previous: Option<HashSet<String>> = None;
    let observe = move |attention: &Attention| {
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
    };
    (generation, observe)
}

pub(crate) fn configure(generation: u64, enabled: bool, available: bool) {
    dispatch(json!({
        "op": "reset", "generation": generation, "enabled": enabled,
        "available": available
    }));
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let (permission, activation, error) = inbox(|inbox| {
        (
            inbox.permission.take(),
            inbox.activation.take(),
            inbox.error.take(),
        )
    });
    let changed = permission.is_some_and(|allowed| {
        std::mem::replace(&mut s.desktop_alerts.permission, allowed) != allowed
    });
    if let Some(id) = activation {
        super::queue_activation(s, tx, id);
    }
    if let Some(error) = error {
        crate::command_ui::navigation::set_feedback(s, error, tx);
        return true;
    }
    changed
}
