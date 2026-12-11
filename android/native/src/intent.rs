//! The Intent the activity was launched with, for `farwing://` links.
//!
//! Nothing above this file knows about JNI: it hands over the activity's
//! pointer and the JVM's, and gets back the link text (or nothing). The link
//! itself is parsed in [`crate::deeplink`].

/// The `farwing://` URL this launch came from, if it came from one.
///
/// Reads `Activity.getIntent()`, then `Intent.getDataString()`. Both are
/// nullable: a launch from the launcher has no data, which is not an error. Any
/// JNI failure reads as "no link": a missing link is never a reason to fail a
/// launch.
#[cfg(target_os = "android")]
pub fn launch_link(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Option<String> {
    use jni::objects::{JObject, JString, JValue};
    use jni::refs::Reference as _;

    let vm = vm.cast::<jni::sys::JavaVM>();
    let activity = activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return None;
    }

    // SAFETY: both pointers come from `AndroidApp`, which holds them valid for
    // as long as the app lives, and neither is null.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
        // SAFETY: an unowned global reference. It must not be deleted here, so
        // it is only ever borrowed.
        let activity = unsafe { JObject::from_raw(env, activity) };
        let intent = env
            .call_method(
                &activity,
                jni::jni_str!("getIntent"),
                jni::jni_sig!("()Landroid/content/Intent;"),
                &[] as &[JValue],
            )?
            .l()?;
        if intent.is_null() {
            return Ok(None);
        }
        let data = env
            .call_method(
                &intent,
                jni::jni_str!("getDataString"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[] as &[JValue],
            )?
            .l()?;
        if data.is_null() {
            return Ok(None);
        }
        let data: JString = env.cast_local::<JString>(data)?;
        let text = data.try_to_string(env)?;
        Ok((!text.is_empty()).then_some(text))
    })
    .ok()
    .flatten()
}

#[cfg(not(target_os = "android"))]
pub fn launch_link(_vm: *mut std::ffi::c_void, _activity: *mut std::ffi::c_void) -> Option<String> {
    None
}
