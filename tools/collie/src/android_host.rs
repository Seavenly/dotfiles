//! Thread-safe access to the activity that owns Android's native surfaces.
#![allow(unsafe_code)]
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JValue},
};
use std::sync::{Arc, Mutex};

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::polling::{Interest, PreviewInterest};
use tokio::sync::watch;

static INTEREST: std::sync::LazyLock<watch::Sender<Interest>> =
    std::sync::LazyLock::new(|| watch::Sender::new(Interest::default()));

pub(crate) fn catalog_interest() -> watch::Receiver<Interest> {
    INTEREST.subscribe()
}

// Keep changes of workspace out of the catalog and phone alert channels.
static PREVIEW: std::sync::LazyLock<watch::Sender<PreviewInterest>> =
    std::sync::LazyLock::new(|| watch::Sender::new(PreviewInterest::default()));

pub(crate) fn preview_interest() -> watch::Receiver<PreviewInterest> {
    PREVIEW.subscribe()
}

pub(crate) fn set_command_hidden(hidden: bool) {
    if PREVIEW.borrow().command_hidden != hidden {
        PREVIEW.send_modify(|state| state.command_hidden = hidden);
    }
}

pub(crate) fn refresh_preview_policy() {
    PREVIEW.send_if_modified(|state| {
        let next = PreviewInterest {
            visible: interest().visible,
            saver: crate::polling::current().saver,
            ..*state
        };
        std::mem::replace(state, next) != next
    });
}

static REFRESH_ON_RESUME: AtomicBool = AtomicBool::new(false);

fn set_visible(visible: bool) {
    if INTEREST.send_if_modified(|state| std::mem::replace(&mut state.visible, visible) != visible)
    {
        if !visible {
            set_metered(None);
        }
        refresh_preview_policy();
        if visible {
            crate::worker::resume_connections();
        } else {
            // Cold startup already starts the HQ reader. Only arm a refresh
            // after a visible Activity actually entered the background.
            REFRESH_ON_RESUME.store(true, Ordering::Release);
        }
    }
}

pub(crate) fn take_resume() -> bool {
    REFRESH_ON_RESUME.load(Ordering::Acquire)
        && INTEREST.borrow().visible
        && REFRESH_ON_RESUME.swap(false, Ordering::AcqRel)
}

pub(crate) fn set_alerts(enabled: bool) {
    INTEREST.send_if_modified(|state| std::mem::replace(&mut state.alerts, enabled) != enabled);
}

pub(crate) fn alerts_enabled() -> bool {
    INTEREST.borrow().alerts
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setActivityVisible(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
    visible: jni::sys::jboolean,
) {
    update_current(env, activity, |_| {
        set_visible(visible != jni::sys::JNI_FALSE);
    });
}

// When Android has not reported capabilities yet, err on the side of
// saving data for users who opted into metered-only polling.
// Keep uncertainty distinct for the usage meter. A hidden activity does
// not observe network changes, so never bill that traffic to either class.
const UNKNOWN: u8 = 0;
const METERED: u8 = 1;
const UNMETERED: u8 = 2;
static NETWORK: AtomicU8 = AtomicU8::new(UNKNOWN);
static METER_CHANGED: AtomicBool = AtomicBool::new(false);

fn set_metered(metered: Option<bool>) {
    let next = match metered {
        None => UNKNOWN,
        Some(true) => METERED,
        Some(false) => UNMETERED,
    };
    let previous = NETWORK.swap(next, Ordering::Relaxed);
    if (previous == UNMETERED) != (next == UNMETERED) {
        METER_CHANGED.store(true, Ordering::Release);
        refresh_preview_policy();
    }
}

pub(crate) fn take_meter_change() -> bool {
    METER_CHANGED.swap(false, Ordering::Acquire)
}

pub(crate) fn metered() -> bool {
    network_metering().unwrap_or(true)
}

pub(crate) fn network_metering() -> Option<bool> {
    match NETWORK.load(Ordering::Relaxed) {
        METERED => Some(true),
        UNMETERED => Some(false),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setMetered(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
    value: jni::sys::jboolean,
    known: jni::sys::jboolean,
) {
    update_current(env, activity, |_| {
        if interest().visible {
            set_metered((known != 0).then_some(value != 0));
        }
    });
}

// A restored network can also wake a backed-off HQ reader. The UI
// consumes the same coalesced flag as a foreground transition.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_networkAvailable(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
) {
    update_current(env, activity, |_| {
        if interest().visible {
            REFRESH_ON_RESUME.store(true, Ordering::Release);
            crate::worker::resume_connections();
        }
    });
}

pub(crate) fn interest() -> Interest {
    *INTEREST.borrow()
}

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setReducedMotion(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
    reduced: jni::sys::jboolean,
) {
    update_current(env, activity, |_| {
        REDUCE_MOTION.store(reduced != jni::sys::JNI_FALSE, Ordering::Relaxed);
    });
}

pub(crate) fn reduced_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

type Activity = (Arc<JavaVM>, GlobalRef);
static ACTIVITY: Mutex<Option<Activity>> = Mutex::new(None);

pub(crate) fn install(env: &mut JNIEnv<'_>, activity: &JObject<'_>) -> jni::errors::Result<()> {
    let vm = Arc::new(env.get_java_vm()?);
    let activity = env.new_global_ref(activity)?;
    let mut current = ACTIVITY.lock().unwrap();
    set_visible(false);
    *current = Some((vm, activity));
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_detachCollieHost(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
) {
    update_current(env, activity, |current| {
        set_visible(false);
        *current = None;
    });
}

// A replacement can start before the previous Activity has stopped. Check
// identity and apply each lifecycle update under the same lock as install.
pub(crate) fn update_current(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
    update: impl FnOnce(&mut Option<Activity>),
) {
    let mut current = ACTIVITY.lock().unwrap();
    if current.as_ref().is_some_and(|(_, installed)| {
        env.is_same_object(installed.as_obj(), &activity)
            .unwrap_or(false)
    }) {
        update(&mut current);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_setSystemBackDispatching(
    _env: JNIEnv<'_>,
    _activity: JObject<'_>,
    active: jni::sys::jboolean,
) {
    crate::system_back::dispatching(active != jni::sys::JNI_FALSE);
}

pub(crate) fn with_activity<T>(
    f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> jni::errors::Result<Option<T>> {
    let Some((vm, activity)) = ACTIVITY.lock().unwrap().clone() else {
        return Ok(None);
    };
    let mut env = vm.attach_current_thread()?;
    f(&mut env, activity.as_obj()).map(Some)
}

/// TrafficStats returns a negative sentinel if Android cannot supply
/// counters for this UID. A detached Activity is also unavailable.
/// Pair both readings from the same host. Elapsed realtime includes deep
/// sleep and stays monotonic across wall-clock corrections and folds.
pub(crate) fn network_sample() -> Option<(u64, u64)> {
    let (bytes, seconds) = with_activity(|env, host| {
        let bytes = env
            .call_method(host, "collieNetworkBytes", "()J", &[])?
            .j()?;
        let seconds = env
            .call_method(host, "collieElapsedSeconds", "()J", &[])?
            .j()?;
        Ok((bytes, seconds))
    })
    .ok()??;
    Some((bytes.try_into().ok()?, seconds.try_into().ok()?))
}

pub(crate) fn dispatch(method: &str, data: &str) -> jni::errors::Result<bool> {
    let result = with_activity(|env, activity| dispatch_to(env, activity, method, data))?;
    Ok(result.is_some())
}

pub(crate) fn dispatch_to(
    env: &mut JNIEnv<'_>,
    host: &JObject<'_>,
    method: &str,
    data: &str,
) -> jni::errors::Result<()> {
    env.with_local_frame(4, |env| {
        let input = JObject::from(env.new_string(data)?);
        env.call_method(
            host,
            method,
            "(Ljava/lang/String;)V",
            &[JValue::Object(&input)],
        )?;
        Ok(())
    })
}

// Rune reports logical viewport bounds. The activity maps them to view pixels.
pub(crate) fn drawer_gesture_region(bounds: Option<[f32; 5]>) {
    let _ = dispatch(
        "dispatchDrawerGestureRegion",
        &serde_json::json!(bounds).to_string(),
    );
}
