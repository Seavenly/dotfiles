//! Android system alerts for Rex and Collie HQ.
#![allow(unsafe_code)]

use super::background_lease::Lease;
use crate::{
    State,
    android_ssh::{HqForward, Identity, SshProfile},
    backend::Backend,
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
    time::Duration,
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
    _hq: Option<(Worker, HqForward)>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

type ManagedAgents = Arc<Mutex<HashSet<String>>>;

impl BackgroundConnection {
    pub(crate) fn start(
        hq: Option<(Worker, HqForward)>,
        profile: SshProfile,
        identity: Identity,
        generation: u64,
        managed: ManagedAgents,
    ) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        std::thread::Builder::new().name("collie-rex-alerts".into()).spawn(move || {
            runtime.block_on(async {
                tokio::select! {
                    _ = stopped => {}
                    _ = rex_feed(profile, identity, generation, managed) => {}
                }
            });
        })?;
        Ok(Self { _hq: hq, _stop: stop })
    }
}

async fn rex_feed(profile: SshProfile, identity: Identity, generation: u64, managed: ManagedAgents) {
    let mut tracker = super::rex_completion::Tracker::default();
    let mut backend: Option<Backend> = None;
    while generation == GENERATION.load(Ordering::Relaxed) {
        if ENABLED.load(Ordering::Relaxed) {
            if backend.is_none()
                && let Ok(endpoint) = crate::android_ssh::connect(&profile, &identity).await
            {
                backend = Backend::connect_endpoint(&endpoint).await.ok();
            }
            if let Some(rex) = &mut backend {
                match rex.catalog().await {
                    Ok(sessions) => {
                        let completions = tracker.observe(&sessions, &managed.lock().unwrap());
                        if generation == GENERATION.load(Ordering::Relaxed) && ENABLED.load(Ordering::Relaxed) {
                            if let Some((id, title)) = completions.into_iter().last() {
                                deliver(json!({ "op": "post", "id": id, "title": title,
                                    "generation": generation }));
                            }
                        }
                    }
                    Err(_) => backend = None,
                }
            }
        } else {
            backend = None;
            tracker = super::rex_completion::Tracker::default();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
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
            .filter(|id| {
                (id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    || super::completion::agent_id(id).is_some()
                    || super::rex_completion::block_id(id).is_some()
            })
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
        .help("Get completion alerts and keep listening while Collie is in the background"),
    )
}

/// Run from the HQ reader, which keeps polling while Rune has no drawing surface.
pub(crate) fn attention_feed(
    enabled: bool,
) -> (u64, ManagedAgents, impl FnMut(&Attention) + Send + 'static) {
    ENABLED.store(enabled, Ordering::Relaxed);
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let mut previous: Option<HashSet<String>> = None;
    let mut completions = super::completion::Tracker::default();
    let managed = ManagedAgents::default();
    let hq_agents = managed.clone();
    let observe = move |attention: &Attention| {
        if generation != GENERATION.load(Ordering::Relaxed) {
            return;
        }
        *hq_agents.lock().unwrap() = attention.agents.iter()
            .filter(|agent| agent.archived_at.is_none() && agent.phase_revision != 0)
            .map(|agent| agent.target.block.clone()).collect();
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
                if let Some((agent, id)) = completed.into_iter()
                    .max_by_key(|(agent, _)| agent.phase_changed_at.unwrap_or(now))
                {
                    let task: String = agent.title.chars().take(90).collect();
                    deliver(json!({ "op": "post", "id": id,
                        "title": format!("{} finished · {task}", agent.provider.name()),
                        "generation": generation }));
                }
            }
        }
        previous = Some(live);
    };
    (generation, managed, observe)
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
