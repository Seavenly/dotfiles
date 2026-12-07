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

pub(crate) fn dispatch(method: &str, data: &str) -> jni::errors::Result<bool> {
    let Some((vm, activity)) = ACTIVITY.lock().unwrap().clone() else {
        return Ok(false);
    };
    let mut env = vm.attach_current_thread()?;
    let input = JObject::from(env.new_string(data)?);
    env.call_method(
        activity.as_obj(),
        method,
        "(Ljava/lang/String;)V",
        &[JValue::Object(&input)],
    )?;
    Ok(true)
}
