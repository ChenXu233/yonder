//! The launch Intent for `yonder://` links and compatible `farwing://` shortcuts.
//!
//! The link itself is parsed in [`crate::deeplink`]. The system text editor
//! also borrows these activity references (see [`crate::editor`]).

use std::sync::atomic::{AtomicUsize, Ordering};

static INSTALLED_VM: AtomicUsize = AtomicUsize::new(0);
static INSTALLED_ACTIVITY: AtomicUsize = AtomicUsize::new(0);

/// The JVM and Activity this app runs in, for the platform calls that need
/// them (the launch Intent, the clipboard). Empty off device.
#[derive(Clone, Copy, Default)]
pub struct Native {
    pub(crate) vm: *mut std::ffi::c_void,
    pub(crate) activity: *mut std::ffi::c_void,
}

/// Keep the JVM and Activity pointers for the modules that run on their own
/// threads (the clipboard device), after `android_main` has them.
pub fn install(native: Native) {
    INSTALLED_VM.store(native.vm as usize, Ordering::Release);
    INSTALLED_ACTIVITY.store(native.activity as usize, Ordering::Release);
}

/// The pointers given to [`install`]; null before that.
pub fn installed() -> Native {
    Native {
        vm: INSTALLED_VM.load(Ordering::Acquire) as *mut std::ffi::c_void,
        activity: INSTALLED_ACTIVITY.load(Ordering::Acquire) as *mut std::ffi::c_void,
    }
}

/// Put `text` on the system clipboard through the installed pointers.
pub fn set_clipboard_text(text: &str) -> bool {
    installed().copy_text(text)
}

impl Native {
    pub fn new(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Self {
        Self { vm, activity }
    }

    /// The URL this launch came from, if it came from one.
    pub fn launch_link(self) -> Option<String> {
        launch_link(self.vm, self.activity)
    }

    /// Put `text` on the system clipboard; false when the platform refused or
    /// this is not Android.
    pub fn copy_text(self, text: &str) -> bool {
        copy_text(self.vm, self.activity, text)
    }
}

/// The URL this launch came from, if it came from one.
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
            let label = env.new_string(env!("ANDROID_LABEL"))?;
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

/// The text on the system clipboard: `None` when it holds no text or when
/// Android does not let this app read it (a background app on Android 10+).
#[cfg(target_os = "android")]
pub fn clipboard_text() -> Option<String> {
    use jni::objects::{JObject, JString, JValue};
    let native = installed();
    let vm = native.vm.cast::<jni::sys::JavaVM>();
    let activity = native.activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return None;
    }
    // SAFETY: both pointers come from `AndroidApp`, which holds them valid for
    // as long as the app lives, and neither is null.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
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
            return Ok(None);
        }
        let clip = env
            .call_method(
                &manager,
                jni::jni_str!("getPrimaryClip"),
                jni::jni_sig!("()Landroid/content/ClipData;"),
                &[] as &[JValue],
            )?
            .l()?;
        if clip.is_null() {
            return Ok(None);
        }
        let count = env
            .call_method(
                &clip,
                jni::jni_str!("getItemCount"),
                jni::jni_sig!("()I"),
                &[] as &[JValue],
            )?
            .i()?;
        if count <= 0 {
            return Ok(None);
        }
        let item = env
            .call_method(
                &clip,
                jni::jni_str!("getItemAt"),
                jni::jni_sig!("(I)Landroid/content/ClipData$Item;"),
                &[JValue::Int(0)],
            )?
            .l()?;
        if item.is_null() {
            return Ok(None);
        }
        let text = env
            .call_method(
                &item,
                jni::jni_str!("getText"),
                jni::jni_sig!("()Ljava/lang/CharSequence;"),
                &[] as &[JValue],
            )?
            .l()?;
        if text.is_null() {
            return Ok(None);
        }
        let string = env
            .call_method(
                &text,
                jni::jni_str!("toString"),
                jni::jni_sig!("()Ljava/lang/String;"),
                &[] as &[JValue],
            )?
            .l()?;
        let string: JString = env.cast_local::<JString>(string)?;
        let text = string.try_to_string(env)?;
        Ok((!text.is_empty()).then_some(text))
    })
    .ok()
    .flatten()
}

#[cfg(not(target_os = "android"))]
pub fn clipboard_text() -> Option<String> {
    None
}
