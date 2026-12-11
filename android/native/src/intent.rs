//! The Intent the activity was launched with, for `farwing://` links.
//!
//! Nothing above this file knows about JNI: it hands over the activity's
//! pointer and the JVM's, and gets back the link text (or nothing). The link
//! itself is parsed in [`crate::deeplink`].

/// The JVM and Activity this app runs in, for the platform calls that need
/// them (the launch Intent, the clipboard). Empty off device.
#[derive(Clone, Copy, Default)]
pub struct Native {
    vm: *mut std::ffi::c_void,
    activity: *mut std::ffi::c_void,
}

impl Native {
    pub fn new(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Self {
        Self { vm, activity }
    }

    /// The `farwing://` URL this launch came from, if it came from one.
    pub fn launch_link(self) -> Option<String> {
        launch_link(self.vm, self.activity)
    }

    /// Put `text` on the system clipboard; false when the platform refused or
    /// this is not Android.
    pub fn copy_text(self, text: &str) -> bool {
        copy_text(self.vm, self.activity, text)
    }
}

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

/// Put `text` on the system clipboard.
///
/// eframe's clipboard is the fallback one on Android: `egui-winit` disables
/// `arboard` there, so `Context::copy_text` writes to a string inside the app
/// that no other app can paste. A link is meant to leave the app, so it goes to
/// the platform's own `ClipboardManager`.
#[cfg(target_os = "android")]
pub fn copy_text(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void, text: &str) -> bool {
    use jni::objects::{JObject, JValue};

    let vm = vm.cast::<jni::sys::JavaVM>();
    let activity = activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return false;
    }

    // SAFETY: both pointers come from `AndroidApp`, which holds them valid for
    // as long as the app lives, and neither is null.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    let copied = vm
        .attach_current_thread(|env| -> jni::errors::Result<bool> {
            // SAFETY: the activity is an unowned global reference; only borrowed.
            let activity = unsafe { JObject::from_raw(env, activity) };
            let context = env
                .call_method(
                    &activity,
                    jni::jni_str!("getApplicationContext"),
                    jni::jni_sig!("()Landroid/content/Context;"),
                    &[] as &[JValue],
                )?
                .l()?;
            let service = env.new_string("clipboard")?;
            let manager = env
                .call_method(
                    &context,
                    jni::jni_str!("getSystemService"),
                    jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                    &[JValue::Object(&service)],
                )?
                .l()?;
            if manager.is_null() {
                return Ok(false);
            }
            let label = env.new_string("Farwing")?;
            let value = env.new_string(text)?;
            let clip_class = env.find_class(jni::jni_str!("android/content/ClipData"))?;
            let clip = env
                .call_static_method(
                    clip_class,
                    jni::jni_str!("newPlainText"),
                    jni::jni_sig!(
                        "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;"
                    ),
                    &[JValue::Object(&label), JValue::Object(&value)],
                )?
                .l()?;
            env.call_method(
                &manager,
                jni::jni_str!("setPrimaryClip"),
                jni::jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
        .unwrap_or(false);
    copied
}

#[cfg(not(target_os = "android"))]
pub fn copy_text(
    _vm: *mut std::ffi::c_void,
    _activity: *mut std::ffi::c_void,
    _text: &str,
) -> bool {
    false
}
