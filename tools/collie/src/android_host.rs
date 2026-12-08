//! Thread-safe access to the activity that owns Android's native surfaces.
#![allow(unsafe_code)]
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JValue},
};
use std::sync::{Arc, Mutex};

type Activity = (Arc<JavaVM>, GlobalRef);
static ACTIVITY: Mutex<Option<Activity>> = Mutex::new(None);

pub(crate) fn install(env: &mut JNIEnv<'_>, activity: &JObject<'_>) -> jni::errors::Result<()> {
    let vm = Arc::new(env.get_java_vm()?);
    let activity = env.new_global_ref(activity)?;
    *ACTIVITY.lock().unwrap() = Some((vm, activity));
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_detachCollieHost(
    env: JNIEnv<'_>,
    activity: JObject<'_>,
) {
    let mut current = ACTIVITY.lock().unwrap();
    if current.as_ref().is_some_and(|(_, installed)| {
        env.is_same_object(installed.as_obj(), &activity)
            .unwrap_or(false)
    }) {
        *current = None;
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
        env.call_method(host, method, "(Ljava/lang/String;)V", &[JValue::Object(&input)])?;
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
