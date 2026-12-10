//! Android system alerts for Collie HQ requests and waits.
#![allow(unsafe_code)]

use super::background_lease::Lease;
use crate::{
    State,
    android_ssh::HqForward,
    command_ui::CommandView,
    hq::{Attention, Worker},
    ui::chrome_button,
};
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JString},
    sys::{JNI_FALSE, JNI_TRUE, jboolean},
};
use rune::{El, Tx, Waker};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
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
static BACKGROUND: Mutex<Option<Background>> = Mutex::new(None);

pub(crate) struct BackgroundConnection {
    _worker: Worker,
    _forward: HqForward,
}

impl BackgroundConnection {
    pub(crate) fn new(worker: Worker, forward: HqForward) -> Self {
        Self {
            _worker: worker,
            _forward: forward,
        }
    }
}

#[derive(Default)]
struct Background {
    service: Option<(Arc<JavaVM>, GlobalRef)>,
    connection: Lease<BackgroundConnection>,
    starting: bool,
}

fn background<R>(f: impl FnOnce(&mut Background) -> R) -> R {
    f(BACKGROUND
        .lock()
        .unwrap()
        .get_or_insert_with(Background::default))
}

fn inbox<R>(f: impl FnOnce(&mut Inbox) -> R) -> R {
    f(INBOX.lock().unwrap().get_or_insert_with(Inbox::default))
}

fn dispatch(data: Value) {
    let _ = crate::android_host::dispatch("dispatchCollieAlerts", &data.to_string());
}

fn deliver(data: Value) {
    let service = background(|state| {
        if state.connection.is_held() {
            state.service.clone()
        } else {
            None
        }
    });
    if let Some((vm, host)) = service
        && let Ok(mut env) = vm.attach_current_thread()
        && crate::android_host::dispatch_to(
            &mut env,
            host.as_obj(),
            "dispatchCollieBackgroundAlert",
            &data.to_string(),
        )
        .is_ok()
    {
        return;
    }
    dispatch(data);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_prepareCollieAlertService(
    _env: JNIEnv<'_>,
    _activity: JObject<'_>,
) -> jboolean {
    background(|state| {
        if ENABLED.load(Ordering::Relaxed) && state.connection.retain(true) {
            state.starting = state.service.is_none();
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_cancelCollieAlertServiceStart(
    _env: JNIEnv<'_>,
    _activity: JObject<'_>,
) {
    background(|state| {
        if state.starting {
            state.starting = false;
            state.connection.retain(state.service.is_some());
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieAlertService_attachCollieAlertService(
    env: JNIEnv<'_>,
    service: JObject<'_>,
) -> jboolean {
    let host = env.get_java_vm().and_then(|vm| {
        env.new_global_ref(&service)
            .map(|service| (Arc::new(vm), service))
    });
    background(|state| {
        state.starting = false;
        if let Ok(host) = host
            && ENABLED.load(Ordering::Relaxed)
            && state.connection.retain(true)
        {
            state.service = Some(host);
            JNI_TRUE
        } else {
            state
                .connection
                .retain(state.service.is_some() && ENABLED.load(Ordering::Relaxed));
            JNI_FALSE
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieAlertService_detachCollieAlertService(
    env: JNIEnv<'_>,
    service: JObject<'_>,
) {
    background(|state| {
        if state
            .service
            .as_ref()
            .is_some_and(|(_, host)| env.is_same_object(host.as_obj(), &service).unwrap_or(false))
        {
            state.service = None;
            state.connection.retain(state.starting);
        }
    });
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
            background(|state| {
                if !enabled {
                    state.starting = false;
                }
                state
                    .connection
                    .retain(enabled && (state.starting || state.service.is_some()));
            });
            dispatch(json!({ "op": "enabled", "value": enabled }));
            if enabled && !allowed {
                dispatch(json!({ "op": "request" }));
            }
        })
        .h(44.0)
        .press_on_return()
        .checked(enabled)
        .help("Get agent completions, requests, and ready waits while Collie is in the background"),
    )
}

/// Run from the HQ reader, which keeps polling while Rune has no drawing surface.
pub(crate) fn attention_feed(enabled: bool) -> (u64, impl FnMut(&Attention) + Send + 'static) {
    ENABLED.store(enabled, Ordering::Relaxed);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let mut previous: Option<HashSet<String>> = None;
    let mut completions = super::completion::Tracker::default();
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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let completed = completions.observe(&attention.agents, now);
        if let Some(previous) = &previous {
            for id in previous.difference(&live) {
                deliver(json!({ "op": "remove", "id": id, "generation": generation }));
            }
            if ENABLED.load(Ordering::Relaxed) {
                for event in attention
                    .notifications
                    .iter()
                    .filter(|event| live.contains(&event.id) && !previous.contains(&event.id))
                {
                    let title: String = event.title.chars().take(120).collect();
                    deliver(json!({ "op": "post", "id": event.id, "title": title,
                        "generation": generation }));
                }
                for (agent, id) in completed {
                    let task: String = agent.title.chars().take(90).collect();
                    deliver(json!({ "op": "post", "id": id,
                        "title": format!("{} finished · {task}", agent.provider.name()),
                        "generation": generation }));
                }
            }
        }
        previous = Some(live);
    };
    (generation, observe)
}

pub(crate) fn configure(
    generation: u64,
    enabled: bool,
    scope: &str,
    connection: Option<&Arc<BackgroundConnection>>,
) {
    background(|state| {
        if !enabled || connection.is_none() {
            state.starting = false;
        }
        state.connection.offer(
            connection,
            enabled && (state.starting || state.service.is_some()),
        );
    });
    dispatch(json!({
        "op": "reset", "generation": generation, "scope": scope, "enabled": enabled,
        "available": connection.is_some()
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
