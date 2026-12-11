//! The Intent the activity was launched with, for `farwing://` links.
//!
//! Nothing above this file knows about JNI: it hands over the activity's
//! pointer and the JVM's, and gets back the link text (or nothing). The link
//! itself is parsed in [`crate::deeplink`].

/// The `farwing://` URL this launch came from, if it came from one.
///
/// Reads `Activity.getIntent()`, then `Intent.getDataString()`. Both are
/// nullable: a launch from the launcher has no data, which is not an error.
#[cfg(target_os = "android")]
pub fn launch_link(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Option<String> {
    use jni::objects::{JObject, JValue};

    // SAFETY: both pointers come from `AndroidApp`, which holds them valid for
    // as long as the app lives.
    let vm = unsafe { jni::JavaVM::from_raw(vm.cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    // SAFETY: an unowned global reference; it must not be deleted here, so it
    // stays a borrowed `JObject`.
    let activity = unsafe { JObject::from_raw(activity.cast()) };
    let intent = env
        .call_method(&activity, "getIntent", "()Landroid/content/Intent;", &[])
        .ok()?
        .l()?;
    if intent.is_null() {
        return None;
    }
    let data = env
        .call_method(&intent, "getDataString", "()Ljava/lang/String;", &[])
        .ok()?
        .l()?;
    if data.is_null() {
        return None;
    }
    let text: String = env.get_string(&data.into()).ok()?.into();
    (!text.is_empty()).then_some(text)
}

#[cfg(not(target_os = "android"))]
pub fn launch_link(
    _vm: *mut std::ffi::c_void,
    _activity: *mut std::ffi::c_void,
) -> Option<String> {
    None
}
