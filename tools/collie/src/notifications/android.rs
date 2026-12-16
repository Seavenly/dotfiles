//! Android system alerts for Rex and Collie HQ.
#![allow(unsafe_code)]

use super::background_lease::{Access, Lease};
use crate::{
    State,
    android_host::{alerts_enabled, set_alerts},
    android_ssh::{HqForward, Identity, SshProfile},
    backend::{
        Backend, Session,
        catalog::{Read, Reader},
    },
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
    collections::{BTreeMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub(crate) struct View {
    permission: bool,
}

#[derive(Default)]
struct Inbox {
    permission: Option<(bool, Option<&'static str>)>,
    activation: Option<(String, Option<String>, Option<String>)>,
    reply: Option<(String, String, String)>,
    error: Option<String>,
    wake: Option<Waker>,
}

static INBOX: Mutex<Option<Inbox>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static BACKGROUND: Mutex<Option<Background>> = Mutex::new(None);

pub(crate) type Connections = BTreeMap<String, Arc<BackgroundConnection>>;

pub(crate) struct BackgroundConnection {
    generation: u64,
    scope: String,
    _hq: Option<(Worker, HqForward)>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

type Catalog = tokio::sync::watch::Receiver<Arc<[Session]>>;

type ManagedAgents = Arc<Mutex<HashSet<String>>>;

impl BackgroundConnection {
    pub(crate) fn start(
        hq: Option<(Worker, HqForward)>,
        profile: SshProfile,
        identity: Identity,
        generation: u64,
        managed: ManagedAgents,
        catalog: Catalog,
        scope: String,
    ) -> anyhow::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("collie-rex-alerts".into())
            .spawn(move || {
                runtime.block_on(async {
                    tokio::select! {
                        _ = stopped => {}
                        _ = rex_feed(profile, identity, generation, managed, catalog) => {}
                    }
                });
            })?;
        Ok(Self {
            generation,
            scope,
            _hq: hq,
            _stop: stop,
        })
    }
}

async fn rex_feed(
    profile: SshProfile,
    identity: Identity,
    generation: u64,
    managed: ManagedAgents,
    mut catalog: Catalog,
) {
    let mut tracker = super::rex_completion::Tracker::default();
    let mut fallback: Option<Reader> = None;
    loop {
        let interval = crate::polling::current().catalog();
        if !alerts_enabled() {
            fallback = None;
            tracker = super::rex_completion::Tracker::default();
            catalog.mark_unchanged();
            tokio::time::sleep(interval).await;
            continue;
        }
        // The UI already polls the catalog. If it goes away or stalls,
        // keep completion alerts alive through a service-owned connection.
        let shared = super::rex_completion::next_catalog(&mut catalog, fallback.is_some()).await;
        // Permission, preference or endpoint may have changed during the wait.
        // Do not open a fallback connection for a superseded subscription.
        if !background(|state| state.feeds.contains_key(&generation)) || !alerts_enabled() {
            tokio::time::sleep(interval).await;
            continue;
        }
        let sessions = if let Some(shared) = shared {
            fallback = None;
            shared
        } else {
            if fallback.is_none()
                && let Ok(endpoint) = crate::android_ssh::connect(&profile, &identity).await
            {
                fallback = Backend::connect_endpoint(&endpoint)
                    .await
                    .ok()
                    .map(Reader::new);
            }
            let Some(reader) = &mut fallback else {
                tokio::time::sleep(interval).await;
                continue;
            };
            let Ok(sessions) = reader.read(Read::Alerts).await else {
                fallback = None;
                tokio::time::sleep(interval).await;
                continue;
            };
            // Never replay an earlier foreground sample after a fallback read.
            catalog.mark_unchanged();
            sessions
        };
        let completions = tracker.observe(&sessions, &managed.lock().unwrap());
        if alerts_enabled()
            && let Some((id, title)) = completions.into_iter().last()
        {
            deliver(json!({ "op": "post", "id": id, "title": title,
                "generation": generation }));
        }
        if fallback.is_some() {
            tokio::time::sleep(interval).await;
        }
    }
}

#[derive(Default)]
struct Background {
    access: Access,
    service: Option<(Arc<JavaVM>, GlobalRef)>,
    connection: Lease<Connections>,
    // Feed generation -> server ID and private connection fingerprint.
    feeds: BTreeMap<u64, (String, String)>,
    starting: bool,
    push: bool,
    connections: std::sync::Weak<Connections>,
}

impl Background {
    // Apply the gate and the service lease together. The Activity may still
    // own a live worker after the service stops, including while offscreen.
    fn sync_access(&mut self) {
        let enabled = self.access.enabled() && !self.push;
        set_alerts(enabled);
        if !enabled {
            self.starting = false;
        }
        self.connection.retain(
            self.access
                .keep_service(self.starting, self.service.is_some()),
        );
    }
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

fn deliver(mut data: Value) {
    // Both activity and background delivery use the same local feed IDs.
    // Reject callbacks from dropped readers before crossing JNI.
    let Some(generation) = data["generation"].as_u64() else {
        return;
    };
    let Some((server, service)) = background(|state| {
        let (server, _) = state.feeds.get(&generation)?;
        Some((
            server.clone(),
            if state.connection.is_held() {
                state.service.clone()
            } else {
                None
            },
        ))
    }) else {
        return;
    };
    let Some(id) = data["id"].as_str() else {
        return;
    };
    data["id"] = crate::server_id::qualify(&server, id).into();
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
        if alerts_enabled() && state.connection.retain(true) {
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
            && alerts_enabled()
            && state.connection.retain(true)
        {
            state.service = Some(host);
            JNI_TRUE
        } else {
            state
                .connection
                .retain(state.service.is_some() && alerts_enabled());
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
    activity: JObject<'_>,
    event: JString<'_>,
) {
    let Ok(event) = env.get_string(&event) else {
        return;
    };
    let event: String = event.into();
    let Ok(event) = serde_json::from_str::<Value>(&event) else {
        return;
    };
    if let Some(push) = event["push"].as_bool() {
        crate::android_host::update_current(env, activity, |_| {
            background(|state| {
                state.push = push;
                state.sync_access();
            });
        });
        return;
    }
    if let Some(registrations) = event["register"].as_object() {
        crate::android_host::update_current(env, activity, |_| {
            let active = background(|state| state.connections.clone());
            let registrations = registrations.clone();
            let request = event["request"].clone();
            std::thread::spawn(move || {
                let ok = active.upgrade().is_some_and(|connections| {
                    let mut ok = !registrations.is_empty();
                    for (id, item) in registrations {
                        ok &= connections.get(&id).is_some_and(|connection| {
                            item["scope"] == connection.scope
                                && connection._hq.as_ref().is_some_and(|(worker, _)| {
                                    worker
                                        .register_push(item["registration"].clone())
                                        .unwrap_or(false)
                                })
                        });
                    }
                    ok
                });
                dispatch(json!({"op":"pushResult","request":request,"ok":ok}));
            });
        });
        return;
    }
    if let Some(permitted) = event["permission"].as_bool() {
        // Update synchronously. Kotlin can request a service lease as soon
        // as this call returns, before Rune next polls its UI inbox.
        crate::android_host::update_current(env, activity, |_| {
            background(|state| {
                state.access.permitted = permitted;
                state.sync_access();
            });
            let blocked = match event["blockedChannel"].as_str() {
                Some("collie-completions") => Some("Completions off"),
                Some("collie-attention") => Some("Activity alerts off"),
                _ => None,
            };
            inbox(|inbox| inbox.permission = Some((permitted, blocked)));
        });
    }
    let wake = inbox(|inbox| {
        if let Some(id) = event["id"].as_str().filter(|id| {
            super::valid_event_id(id)
                || super::completion::agent_id(id).is_some()
                || super::rex_completion::block_id(id).is_some()
        }) {
            let reply = event["reply"].as_str().filter(|text| {
                super::completion::agent_id(id).is_some()
                    && !text.trim().is_empty()
                    && text.len() <= 16_384
                    && !text.chars().any(|c| c.is_control() && c != '\n')
            });
            inbox.reply = None;
            inbox.activation = Some((
                id.to_owned(),
                event["scope"].as_str().map(str::to_owned),
                reply.map(str::to_owned),
            ));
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

pub(super) fn channel_settings() {
    dispatch(json!({"op":"channelSettings"}));
}

pub(crate) fn controls(s: &State) -> Option<El> {
    let enabled = s.command.desktop_alerts() && s.desktop_alerts.permission;
    Some(
        chrome_button("desktop-alerts", "Phone alerts", enabled, |s, _| {
            let allowed = s.desktop_alerts.permission;
            let enabled = !allowed || !s.command.desktop_alerts();
            CommandView::save_desktop_alerts(s, enabled);
            background(|state| {
                state.access.requested = enabled;
                state.sync_access();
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
pub(crate) fn attention_feed() -> (u64, ManagedAgents, impl FnMut(&Attention) + Send + 'static) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let mut previous: Option<HashSet<String>> = None;
    let mut completions = super::completion::Tracker::default();
    let managed = ManagedAgents::default();
    let hq_agents = managed.clone();
    let observe = move |attention: &Attention| {
        *hq_agents.lock().unwrap() = attention
            .agents
            .iter()
            .filter(|agent| agent.archived_at.is_none() && agent.phase_revision != 0)
            .map(|agent| agent.target.block.clone())
            .collect();
        let live: HashSet<_> = attention
            .notifications
            .iter()
            .filter(|event| super::system_alert(event))
            .map(|event| event.id.clone())
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let completed = completions.observe(&attention.agents, now);
        if let Some(previous) = &previous {
            for id in previous.difference(&live) {
                deliver(json!({ "op": "remove", "id": id, "generation": generation }));
            }
            if alerts_enabled() {
                for event in attention
                    .notifications
                    .iter()
                    .filter(|event| live.contains(&event.id) && !previous.contains(&event.id))
                {
                    let title: String = event.title.chars().take(120).collect();
                    deliver(json!({ "op": "post", "id": event.id, "title": title,
                        "generation": generation }));
                }
                if let Some((agent, id)) = completed
                    .into_iter()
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

pub(crate) fn configure(s: &State, connections: &Arc<Connections>) {
    let enabled = s.command.desktop_alerts();
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let available = !connections.is_empty();
    background(|state| {
        state.connections = Arc::downgrade(connections);
        state.access.requested = enabled;
        state.sync_access();
        if !available {
            state.starting = false;
        }
        state.feeds = connections
            .iter()
            .map(|(id, c)| (c.generation, (id.clone(), c.scope.clone())))
            .collect();
        state.connection.offer(
            available.then_some(connections),
            state
                .access
                .keep_service(state.starting, state.service.is_some()),
        );
    });
    let feeds: BTreeMap<_, _> = connections
        .iter()
        .map(|(id, c)| {
            (
                id,
                json!({"generation":c.generation,"scope":c.scope,"hq":c._hq.is_some(),
                    "label":crate::servers::alert_label(s, id)}),
            )
        })
        .collect();
    dispatch(json!({
        "op":"reset","generation":generation,"feeds":feeds,"enabled":enabled,"available":available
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
    let changed = permission.is_some_and(|(allowed, blocked)| {
        let previous = std::mem::replace(&mut s.blocked_alert_channel, blocked);
        std::mem::replace(&mut s.desktop_alerts.permission, allowed) != allowed || previous != blocked
    });
    if let Some((id, scope, reply)) = activation {
        let server = crate::server_id::server_of(&id);
        // New intents carry the endpoint fingerprint. Legacy intents were
        // only ever produced for the original, unqualified connection.
        if background(|state| {
            state.feeds.values().any(|(owner, current)| {
                owner == server
                    && scope
                        .as_ref()
                        .map_or(server.is_empty(), |sent| sent == current)
            })
        }) {
            if let (Some(text), Some(scope)) = (reply, scope) {
                inbox(|inbox| inbox.reply = Some((id.clone(), scope, text)));
            }
            super::queue_activation(s, tx, id);
        }
    }
    if let Some(error) = error {
        crate::command_ui::navigation::set_feedback(s, error, tx);
        return true;
    }
    changed
}

// Never pass notification text straight to a PTY. The agent could have
// finished a different turn, returned to a shell, or requested approval.
pub(super) fn reply_draft(s: &mut State, tx: &mut Tx, id: &str, target: &crate::backend::Target) {
    let Some((event, scope, text)) = inbox(|inbox| inbox.reply.take()) else {
        return;
    };
    let same_profile = background(|state| {
        state
            .feeds
            .values()
            .any(|(owner, current)| owner == crate::server_id::server_of(id) && current == &scope)
    });
    if event != id || !same_profile {
        return;
    }
    if s.compact_drafts
        .get(target)
        .is_some_and(|draft| !draft.text.is_empty() || draft.is_composing())
        || crate::terminal::composer::sending(s, false, target)
        || crate::command_ui::navigation::command_handoff_pending(s)
    {
        crate::command_ui::navigation::set_feedback(
            s,
            "Reply not inserted. Finish the current draft or prompt first.".into(),
            tx,
        );
        return;
    }
    s.compact_drafts
        .insert(target.clone(), rune::TextEdit::new(&text));
    crate::terminal::composer::draft_changed(s, false, target);
    tx.focus_when_shown("compact-terminal-input", false);
    crate::command_ui::navigation::set_feedback(
        s,
        "Reply ready. Review it and tap Send.".into(),
        tx,
    );
}
