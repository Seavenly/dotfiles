//! Thread-safe access to the activity that owns Android's native surfaces.
#![allow(unsafe_code)]
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JValue},
};
use std::sync::{Arc, Mutex};

use std::sync::atomic::{AtomicBool, Ordering};

use crate::polling::Interest;
use tokio::sync::watch;

static INTEREST: std::sync::LazyLock<watch::Sender<Interest>> =
    std::sync::LazyLock::new(|| watch::Sender::new(Interest::default()));

pub(crate) fn catalog_interest() -> watch::Receiver<Interest> {
    INTEREST.subscribe()
}

static REFRESH_ON_RESUME: AtomicBool = AtomicBool::new(false);

fn set_visible(visible: bool) {
    if INTEREST.send_if_modified(|state| std::mem::replace(&mut state.visible, visible) != visible) {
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
pub(crate) fn network_bytes() -> Option<u64> {
    with_activity(|env, host| env.call_method(host, "collieNetworkBytes", "()J", &[])?.j())
        .ok()
        .flatten()
        .and_then(|bytes| bytes.try_into().ok())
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
