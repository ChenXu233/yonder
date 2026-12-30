//! The launch Intent for `yonder://` links and compatible `farwing://` shortcuts.
//!
//! The link itself is parsed in [`crate::deeplink`]. The system text editor
//! also borrows these activity references (see [`crate::editor`]).

use std::sync::atomic::{AtomicUsize, Ordering};

static INSTALLED_VM: AtomicUsize = AtomicUsize::new(0);
static INSTALLED_ACTIVITY: AtomicUsize = AtomicUsize::new(0);

#[cfg(target_os = "android")]
type WeakActivity = jni::refs::Weak<jni::objects::JObject<'static>>;

#[cfg(target_os = "android")]
static WEAK_ACTIVITY: std::sync::OnceLock<std::sync::Mutex<Option<WeakActivity>>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn weak_activity_slot() -> &'static std::sync::Mutex<Option<WeakActivity>> {
    WEAK_ACTIVITY.get_or_init(|| std::sync::Mutex::new(None))
}

/// The JVM and Activity this app runs in, for the platform calls that need
/// them (the launch Intent, the clipboard). Empty off device.
#[derive(Clone, Copy, Default)]
pub struct Native {
    pub(crate) vm: *mut std::ffi::c_void,
    pub(crate) activity: *mut std::ffi::c_void,
}

/// Keep the JVM and Activity pointers for the modules that run on their own
/// threads (the clipboard device), after `android_main` has them.
///
/// On Android this also installs a weak global reference to the Activity so
/// later JNI calls go through [`with_activity`] and never touch an Activity
/// that has already been destroyed or is finishing. The legacy raw-pointer
/// slots are still written so [`installed()`] callers keep working.
pub fn install(native: Native) {
    INSTALLED_VM.store(native.vm as usize, Ordering::Release);
    INSTALLED_ACTIVITY.store(native.activity as usize, Ordering::Release);
    #[cfg(target_os = "android")]
    install_weak_from_raw(native.vm, native.activity);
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

/// Store a weak global reference to `activity` in the process-wide slot.
///
/// Only weak references are kept: a strong global reference here would keep a
/// destroyed Activity (and its window/decor view) alive across rotation or
/// activity recreation. Passing a null `activity` returns
/// `Err(jni::errors::Error::ObjectFreed)` and leaves any existing slot unchanged.
/// An Activity replaced in the slot has its previous weak reference deleted
/// after the mutex is released.
#[cfg(target_os = "android")]
pub fn install_weak_activity(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<()> {
    let weak = env.new_weak_ref(activity)?;
    let old = {
        let mut slot = weak_activity_slot()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.replace(weak)
    };
    // Drop outside the lock; `Weak::drop` calls `DeleteWeakGlobalRef`. This runs
    // with an `Env`, so the current thread is attached to the JVM.
    drop(old);
    Ok(())
}

#[cfg(target_os = "android")]
fn install_weak_from_raw(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) {
    if vm.is_null() || activity.is_null() {
        return;
    }
    // SAFETY: `install` receives a non-null `JavaVM*` owned by `AndroidApp`, which
    // lives for the whole process. `JavaVM::from_raw` also initialises the jni
    // crate's VM singleton used by `Weak::drop`.
    let vm = unsafe { jni::JavaVM::from_raw(vm.cast::<jni::sys::JavaVM>()) };
    let activity_raw = activity.cast::<jni::sys::_jobject>();
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // Borrowed view of the AndroidApp-owned global reference. `JObject` in
        // jni 0.22 is a transparent wrapper with no Drop side effects, so the
        // original reference is never deleted here.
        let borrowed = unsafe { jni::objects::JObject::from_raw(env, activity_raw) };
        install_weak_activity(env, &borrowed)
    });
    if let Err(error) = result {
        log::warn!("could not install weak Activity reference: {error}");
    }
}

/// Remove and release the weak Activity reference, if one is installed.
///
/// Call from activity teardown / native loop shutdown when appropriate; best
/// effort and safe to call when nothing is installed. Off Android this is a
/// no-op.
#[allow(dead_code)] // Wired into activity teardown by W-10; kept cross-platform.
pub fn clear_weak_activity() {
    #[cfg(target_os = "android")]
    {
        let old = {
            let mut slot = weak_activity_slot()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        drop(old);
    }
}

#[cfg(target_os = "android")]
fn has_weak_activity() -> bool {
    weak_activity_slot()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some()
}

/// Run `f` with a strong local reference to the live installed Activity.
///
/// Safety and lifetime contract:
/// - `vm_ptr` must be null or a valid `JavaVM*` (from `AndroidApp`). A null
///   `vm_ptr` or an empty weak slot returns `None` without running `f`.
/// - The weak reference is upgraded to a strong **local** reference while the
///   slot mutex is held, and the mutex is **released before any Java method or
///   `f` runs**. The local reference keeps the Activity alive for the whole
///   callback, and its local frame is popped when the attachment scope exits.
/// - Before running `f`, `Activity.isDestroyed()` and `Activity.isFinishing()`
///   are checked. If either is true, the slot is cleared **only if it still
///   points at that same Activity** (`IsSameObject` check, so a newer Activity
///   installed concurrently is never evicted) and `None` is returned. `f` is
///   never called with a dead activity.
/// - Any JNI error from `isDestroyed`/`isFinishing`/`f` (including a thrown Java
///   exception) is caught by the attachment guard, which catches/clears the
///   pending exception so none is left pending for native code; this function
///   then returns `None`.
#[cfg(target_os = "android")]
pub fn with_activity<R>(
    vm_ptr: *mut std::ffi::c_void,
    f: impl FnOnce(&mut jni::Env<'_>, &jni::objects::JObject<'_>) -> jni::errors::Result<R>,
) -> Option<R> {
    if vm_ptr.is_null() {
        return None;
    }
    let vm_raw = vm_ptr.cast::<jni::sys::JavaVM>();
    // SAFETY: non-null check above; callers pass `AndroidApp::vm_as_ptr()` (or
    // `Native::vm` installed from it), which is valid for the process lifetime.
    let vm = unsafe { jni::JavaVM::from_raw(vm_raw) };
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<R>> {
        use jni::objects::JValue;

        // Hold the mutex ONLY for `upgrade_local` (`NewLocalRef`, a VM call that
        // never invokes Java code). Never hold it across `f`.
        let upgraded = {
            let guard = weak_activity_slot()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                Some(weak) => weak.upgrade_local(env)?,
                None => None,
            }
        };
        let Some(activity) = upgraded else {
            return Ok(None);
        };

        let destroyed = env
            .call_method(
                &activity,
                jni::jni_str!("isDestroyed"),
                jni::jni_sig!("()Z"),
                &[] as &[JValue],
            )?
            .z()?;
        let finishing = if destroyed {
            false
        } else {
            env.call_method(
                &activity,
                jni::jni_str!("isFinishing"),
                jni::jni_sig!("()Z"),
                &[] as &[JValue],
            )?
            .z()?
        };
        if destroyed || finishing {
            let stale = {
                let mut slot = weak_activity_slot()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let same = slot
                    .as_ref()
                    .and_then(|weak| env.is_same_object(weak, &activity).ok())
                    .unwrap_or(false);
                if same { slot.take() } else { None }
            };
            drop(stale);
            return Ok(None);
        }

        f(env, &activity).map(Some)
    })
    .ok()
    .flatten()
}

/// Drain URLs queued by `YonderActivity.onNewIntent`, oldest first.
///
/// Only runs when the current Activity's class is exactly
/// `<ANDROID_PACKAGE>.YonderActivity` (`cool.cnb.yonder.YonderActivity`); on a
/// plain `NativeActivity` host (e.g. before manifest integration) it returns an
/// empty `Vec` without throwing `ClassNotFoundException`/`NoSuchMethodError`.
/// Also checks `isDestroyed`/`isFinishing` through [`with_activity`], so a dead
/// Activity's queue is never touched. Off Android this returns an empty `Vec`.
#[allow(dead_code)] // Wired into `ControllerApp::poll` by W-10.
pub fn poll_deep_links(vm_ptr: *mut std::ffi::c_void) -> Vec<String> {
    #[cfg(target_os = "android")]
    {
        with_activity(vm_ptr, drain_deep_links).unwrap_or_default()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = vm_ptr;
        Vec::new()
    }
}

/// Load a Java bridge class through `activity.getClassLoader()` (the app's
/// `PathClassLoader` over the APK root `classes.dex`). `libfarwing_android.so` is
/// loaded under this loader, so JNI `native*` wake symbols resolve directly and
/// every bridge shares one copy of static fields (`UiStrings`, etc.). Returns
/// `None` and clears any Java exception when root `classes.dex` is absent (raw
/// `cargo apk` output before manifest post-processing).
#[cfg(target_os = "android")]
pub(crate) fn load_app_class<'local>(
    env: &mut jni::Env<'local>,
    activity: &jni::objects::JObject<'_>,
    fqcn: &str,
) -> Option<(jni::objects::JClass<'local>, jni::objects::JObject<'local>)> {
    let loader = env
        .call_method(
            activity,
            jni::jni_str!("getClassLoader"),
            jni::jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )
        .ok()?
        .l()
        .ok()?;
    if loader.is_null() {
        return None;
    }
    let cls = load_class_via(env, &loader, fqcn)?;
    Some((cls, loader))
}

/// Call `ClassLoader.loadClass(fqcn)` on an explicit `ClassLoader` object.
#[cfg(target_os = "android")]
pub(crate) fn load_class_via<'local>(
    env: &mut jni::Env<'local>,
    loader: &jni::objects::JObject<'_>,
    fqcn: &str,
) -> Option<jni::objects::JClass<'local>> {
    let name_j = env.new_string(fqcn).ok()?;
    let cls_obj = match env.call_method(
        loader,
        jni::jni_str!("loadClass"),
        jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
        &[jni::objects::JValue::Object(&name_j)],
    ) {
        Ok(v) => match v.l() {
            Ok(o) => o,
            Err(_) => {
                if env.exception_check() {
                    let _ = env.exception_clear();
                }
                return None;
            }
        },
        Err(_) => {
            if env.exception_check() {
                let _ = env.exception_clear();
            }
            return None;
        }
    };
    if cls_obj.is_null() {
        return None;
    }
    env.cast_local::<jni::objects::JClass>(cls_obj).ok()
}

#[cfg(target_os = "android")]
fn drain_deep_links(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<Vec<String>> {
    use jni::objects::{JClass, JString, JValue};

    // Call `pollDeepLink` on `activity.getClass()`, never on a separately
    // loaded `YonderActivity` class: `DEEP_LINKS` is a static field, so it must
    // be the exact Class object that Android instantiated (loaded by the app
    // PathClassLoader from the APK's root `classes.dex`).
    let class_obj = env
        .call_method(
            activity,
            jni::jni_str!("getClass"),
            jni::jni_sig!("()Ljava/lang/Class;"),
            &[] as &[JValue],
        )?
        .l()?;
    if class_obj.is_null() {
        return Ok(Vec::new());
    }
    let name_obj = env
        .call_method(
            &class_obj,
            jni::jni_str!("getName"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[] as &[JValue],
        )?
        .l()?;
    if name_obj.is_null() {
        return Ok(Vec::new());
    }
    let name_jstring: JString = env.cast_local::<JString>(name_obj)?;
    let name = name_jstring.try_to_string(env)?;
    let expected_class = concat!(env!("ANDROID_PACKAGE"), ".YonderActivity");
    if name != expected_class {
        return Ok(Vec::new());
    }
    let activity_class: JClass = env.cast_local::<JClass>(class_obj)?;

    let mut links = Vec::new();
    loop {
        // One small local frame per item keeps local-reference usage bounded
        // even if many intents arrived between two frames.
        let next: Option<String> =
            env.with_local_frame(16, |env| -> jni::errors::Result<Option<String>> {
                let value = env
                    .call_static_method(
                        &activity_class,
                        jni::jni_str!("pollDeepLink"),
                        jni::jni_sig!("()Ljava/lang/String;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                if value.is_null() {
                    return Ok(None);
                }
                let string: JString = env.cast_local::<JString>(value)?;
                Ok(Some(string.try_to_string(env)?))
            })?;
        match next {
            Some(text) => {
                if !text.is_empty() {
                    links.push(text);
                }
            }
            None => break,
        }
    }
    Ok(links)
}

/// The URL this launch came from, if it came from one.
///
/// Reads `Activity.getIntent()`, then `Intent.getDataString()`. Both are
/// nullable: a launch from the launcher has no data, which is not an error. Any
/// JNI failure reads as "no link": a missing link is never a reason to fail a
/// launch.
///
/// Call once at cold start. Once [`install`] has recorded a weak Activity,
/// this prefers that live Activity over the raw `activity` pointer and never
/// touches a destroyed raw pointer.
#[cfg(target_os = "android")]
pub fn launch_link(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Option<String> {
    if has_weak_activity() {
        return with_activity(vm, launch_link_with).flatten();
    }
    launch_link_raw(vm, activity)
}

#[cfg(not(target_os = "android"))]
pub fn launch_link(_vm: *mut std::ffi::c_void, _activity: *mut std::ffi::c_void) -> Option<String> {
    None
}

#[cfg(target_os = "android")]
fn launch_link_with(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<Option<String>> {
    use jni::objects::{JString, JValue};

    let intent = env
        .call_method(
            activity,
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
}

#[cfg(target_os = "android")]
fn launch_link_raw(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void) -> Option<String> {
    use jni::objects::JObject;

    let vm = vm.cast::<jni::sys::JavaVM>();
    let activity = activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return None;
    }

    // SAFETY: both pointers come from `AndroidApp` when weak slot is not used.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
        // SAFETY: borrowed view only; `JObject` has no Drop side effects.
        let activity = unsafe { JObject::from_raw(env, activity) };
        launch_link_with(env, &activity)
    })
    .ok()
    .flatten()
}

/// Put `text` on the system clipboard.
///
/// eframe's clipboard is the fallback one on Android: `egui-winit` disables
/// `arboard` there, so `Context::copy_text` writes to a string inside the app
/// that no other app can paste. A link is meant to leave the app, so it goes to
/// the platform's own `ClipboardManager`.
///
/// Once a weak Activity is installed via [`install`] / [`install_weak_activity`],
/// a destroyed or finishing Activity returns `false` (never falls back to the
/// raw pointer). Direct callers that never installed a weak Activity keep the
/// legacy raw-pointer behaviour.
#[cfg(target_os = "android")]
pub fn copy_text(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void, text: &str) -> bool {
    if has_weak_activity() {
        return with_activity(vm, |env, current| copy_text_with(env, current, text))
            .unwrap_or(false);
    }
    copy_text_raw(vm, activity, text)
}

#[cfg(not(target_os = "android"))]
pub fn copy_text(
    _vm: *mut std::ffi::c_void,
    _activity: *mut std::ffi::c_void,
    _text: &str,
) -> bool {
    false
}

#[cfg(target_os = "android")]
fn copy_text_with(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
    text: &str,
) -> jni::errors::Result<bool> {
    use jni::objects::JValue;

    let context = env
        .call_method(
            activity,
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
}

#[cfg(target_os = "android")]
fn copy_text_raw(vm: *mut std::ffi::c_void, activity: *mut std::ffi::c_void, text: &str) -> bool {
    use jni::objects::JObject;

    let vm = vm.cast::<jni::sys::JavaVM>();
    let activity = activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return false;
    }

    // SAFETY: both pointers come from `AndroidApp` when weak slot is not used.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        // SAFETY: borrowed view only; `JObject` has no Drop side effects.
        let activity = unsafe { JObject::from_raw(env, activity) };
        copy_text_with(env, &activity, text)
    })
    .unwrap_or(false)
}

/// The text on the system clipboard: `None` when it holds no text or when
/// Android does not let this app read it (a background app on Android 10+).
#[cfg(target_os = "android")]
pub fn clipboard_text() -> Option<String> {
    let native = installed();
    if has_weak_activity() {
        return with_activity(native.vm, clipboard_text_with).flatten();
    }
    clipboard_text_raw(native.vm, native.activity)
}

#[cfg(not(target_os = "android"))]
pub fn clipboard_text() -> Option<String> {
    None
}

#[cfg(target_os = "android")]
fn clipboard_text_with(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<Option<String>> {
    use jni::objects::{JString, JValue};

    let context = env
        .call_method(
            activity,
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
}

#[cfg(target_os = "android")]
fn clipboard_text_raw(
    vm: *mut std::ffi::c_void,
    activity: *mut std::ffi::c_void,
) -> Option<String> {
    use jni::objects::JObject;

    let vm = vm.cast::<jni::sys::JavaVM>();
    let activity = activity.cast::<jni::sys::_jobject>();
    if vm.is_null() || activity.is_null() {
        return None;
    }
    // SAFETY: both pointers come from `AndroidApp` when weak slot is not used.
    let vm = unsafe { jni::JavaVM::from_raw(vm) };
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
        // SAFETY: borrowed view only; `JObject` has no Drop side effects.
        let activity = unsafe { JObject::from_raw(env, activity) };
        clipboard_text_with(env, &activity)
    })
    .ok()
    .flatten()
}

// ---------------------------------------------------------------------------
// Pure W-10 policy: link routing, window mode and orientation lock.
// No JNI, no platform types; unit-tested on the host and wired into `lib.rs`.
// ---------------------------------------------------------------------------

/// Why a deep link could not be routed.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeepLinkError {
    /// Not a supported scheme, or a bad device id / query parameter
    /// (`crate::deeplink::parse` returned `Err`).
    Malformed,
    /// Device list is loaded and does not contain the named device id.
    DeviceNotFound,
}

/// Snapshot of app state relevant to routing one deep link.
///
/// `device_known` is per link: whether `devices` currently contains the device
/// id named by `raw_url` (`self.devices.iter().any(|d| d.device_id == link.device_id)`).
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeepLinkContext {
    /// The device list has completed at least one load (e.g. `!self.devices.is_empty()`
    /// after a successful refresh, or an explicit "first list loaded" flag).
    pub devices_loaded: bool,
    /// The target device id is present in the currently known device list.
    pub device_known: bool,
    /// The presence/server connection is online (`self.online.load(Ordering::Relaxed)`).
    pub online: bool,
    /// Device id of the currently active session (`self.session_device_id`), if any.
    pub active_session_device: Option<String>,
    /// Whether control is requested. External links should pass `false` so a
    /// shared URL never silently escalates into remote control; only an explicit
    /// in-app choice sets this to `true`.
    pub want_control: bool,
}

/// What to do with a deep link. Pure data so the UI layer decides how prompts
/// and navigation look.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLinkDecision {
    /// Link parsed (`deeplink::parse` allows device-less URLs) but names no
    /// device (`yonder://` or `yonder://watch`). Caller may show a hint or
    /// delegate to `apply_link` for default-stream-only changes.
    EmptyDeviceId,
    /// Device list has not loaded yet (or presence is offline for a new watch
    /// session). Keep the link (e.g. in `self.pending_link`) and re-decide once
    /// the list or presence becomes ready. Nothing is shown as an error yet.
    DeferUntilDevicesReady,
    /// Start a new session to `device_id`. `quality` is `link.stream.map(|s| s.quality)`
    /// (`None` when the link states no stream override; keep device prefs then).
    Connect {
        device_id: String,
        quality: Option<farwing_protocol::session::Quality>,
        stream: Option<farwing_protocol::session::StreamSettings>,
        request_control: bool,
    },
    /// Target equals the active session's device. Deliberately has **no**
    /// `request_control` field: `lib.rs` must NOT reconnect or upgrade
    /// `SessionMode::Watch` to `Control`. `stream`, if present, may be applied
    /// as stream settings to the running session.
    SameSession {
        device_id: String,
        stream: Option<farwing_protocol::session::StreamSettings>,
    },
    /// A session to a *different* device is active; switching drops it, so the
    /// caller must ask the user first. Only on explicit confirmation should it
    /// connect with these fields.
    ConfirmSwitch {
        device_id: String,
        quality: Option<farwing_protocol::session::Quality>,
        stream: Option<farwing_protocol::session::StreamSettings>,
        request_control: bool,
    },
    /// Short link `yonder://<device-id>` (`link.watch == false`): open the device
    /// detail page without connecting, matching `deeplink.rs`'s documented
    /// contract and existing `apply_link` behaviour. Never switches an active session.
    OpenDevice { device_id: String },
    /// Malformed URL or target device not in the loaded list.
    Invalid(DeepLinkError),
}

/// Decide what to do with `raw_url` given `ctx`. Pure, never panics, no side effects.
///
/// Branch order (pinned by unit tests):
/// 1. Parse via `crate::deeplink::parse` → `Invalid(Malformed)` on error.
/// 2. Empty `device_id` → `EmptyDeviceId` (even before device list loads).
/// 3. `!devices_loaded && !device_known` → `DeferUntilDevicesReady` (never flash
///    "device not found" while the list is still loading).
/// 4. `devices_loaded && !device_known` → `Invalid(DeviceNotFound)`.
/// 5. `!link.watch` (short link, or `?watch=0`) → `OpenDevice`. Note `link.watch`
///    is read *after* `deeplink::parse`, so `?watch=1` on a short link correctly
///    takes the watch branch.
/// 6. Watch link with `active_session_device == device_id` (ASCII case-insensitive)
///    → `SameSession` (works even offline; never touches `session_mode`).
/// 7. Watch link with a *different* `active_session_device` → `ConfirmSwitch`
///    (before the `online` check: the user confirms first, and the connect
///    executed after confirmation applies normal offline deferral).
/// 8. Watch link with no active session and `!online` → `DeferUntilDevicesReady`
///    (same defer semantics as `apply_link`'s offline `pending_link` path).
/// 9. Otherwise → `Connect`.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
pub fn decide_deep_link(raw_url: &str, ctx: &DeepLinkContext) -> DeepLinkDecision {
    let link = match crate::deeplink::parse(raw_url) {
        Ok(link) => link,
        Err(_) => return DeepLinkDecision::Invalid(DeepLinkError::Malformed),
    };
    if link.device_id.is_empty() {
        return DeepLinkDecision::EmptyDeviceId;
    }
    if !ctx.devices_loaded && !ctx.device_known {
        return DeepLinkDecision::DeferUntilDevicesReady;
    }
    if ctx.devices_loaded && !ctx.device_known {
        return DeepLinkDecision::Invalid(DeepLinkError::DeviceNotFound);
    }

    if !link.watch {
        return DeepLinkDecision::OpenDevice {
            device_id: link.device_id,
        };
    }

    if let Some(active) = ctx.active_session_device.as_deref()
        && active.eq_ignore_ascii_case(&link.device_id)
    {
        return DeepLinkDecision::SameSession {
            device_id: link.device_id,
            stream: link.stream,
        };
    }

    let quality = link.stream.map(|s| s.quality);
    if ctx.active_session_device.is_some() {
        return DeepLinkDecision::ConfirmSwitch {
            device_id: link.device_id,
            quality,
            stream: link.stream,
            request_control: ctx.want_control,
        };
    }

    if !ctx.online {
        return DeepLinkDecision::DeferUntilDevicesReady;
    }

    DeepLinkDecision::Connect {
        device_id: link.device_id,
        quality,
        stream: link.stream,
        request_control: ctx.want_control,
    }
}

/// Window flags for immersive playback and screen wakefulness.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowModePlan {
    /// Hide status/navigation bars (`YonderActivity.setWindowImmersive`).
    pub immersive: bool,
    /// Hold `FLAG_KEEP_SCREEN_ON` (`YonderActivity.setWindowKeepScreenOn`).
    pub keep_screen_on: bool,
}

/// Compute window flags from viewer state.
///
/// - `keep_screen_on` is true whenever the viewer is showing video, regardless
///   of overlays or immersive setting: watching must not sleep mid-stream.
/// - `immersive` requires the viewer screen, video on screen, the user's
///   immersive preference on, and no overlay (`overlay_blocked`) covering the
///   picture. Passing HUD/sheet visibility into `overlay_blocked` temporarily
///   reveals system bars while controls are up and re-immerses automatically
///   when the HUD hides.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
pub fn window_mode_plan(
    screen_is_viewer: bool,
    has_video: bool,
    overlay_blocked: bool,
    immersive_enabled: bool,
) -> WindowModePlan {
    WindowModePlan {
        immersive: screen_is_viewer && has_video && immersive_enabled && !overlay_blocked,
        keep_screen_on: screen_is_viewer && has_video,
    }
}

/// `ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE` — deterministic landscape lock.
pub const SCREEN_ORIENTATION_LANDSCAPE: i32 = 0;
/// `ActivityInfo.SCREEN_ORIENTATION_PORTRAIT` — deterministic portrait lock.
pub const SCREEN_ORIENTATION_PORTRAIT: i32 = 1;
/// `ActivityInfo.SCREEN_ORIENTATION_FULL_USER` — respects all four positions
/// AND the user's system rotation-lock setting (unlike `fullSensor` = 10).
pub const SCREEN_ORIENTATION_FULL_USER: i32 = 13;

/// User's orientation lock preference for watching.
#[allow(dead_code)] // Wired into `lib.rs` preferences by W-10.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OrientationLock {
    /// `fullUser`: follow device rotation unless the system rotation lock is on.
    #[default]
    System,
    /// Lock landscape while on the viewer screen.
    Landscape,
    /// Lock portrait while on the viewer screen.
    Portrait,
}

/// Requested `Activity.setRequestedOrientation(int)` value.
///
/// Outside the viewer screen (`screen_is_viewer == false`) always returns
/// [`SCREEN_ORIENTATION_FULL_USER`] (13), so leaving the viewer restores
/// rotation without forcing landscape on settings/chat pages and still
/// respects the system's rotation lock. Inside the viewer, `Landscape` returns
/// `0` (deterministic temporary landscape lock) and `Portrait` returns `1`.
#[allow(dead_code)] // Wired into `lib.rs` by W-10.
pub fn requested_orientation(lock: OrientationLock, screen_is_viewer: bool) -> i32 {
    if !screen_is_viewer {
        return SCREEN_ORIENTATION_FULL_USER;
    }
    match lock {
        OrientationLock::System => SCREEN_ORIENTATION_FULL_USER,
        OrientationLock::Landscape => SCREEN_ORIENTATION_LANDSCAPE,
        OrientationLock::Portrait => SCREEN_ORIENTATION_PORTRAIT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_protocol::session::{Quality, StreamSettings};

    const DEV_A: &str = "a2b3c4d5e6f7g2h3";
    const DEV_B: &str = "b2b3c4d5e6f7g2h3";

    fn ready_ctx() -> DeepLinkContext {
        DeepLinkContext {
            devices_loaded: true,
            device_known: true,
            online: true,
            active_session_device: None,
            want_control: false,
        }
    }

    #[test]
    fn device_id_fixtures_are_valid() {
        assert!(farwing_protocol::ids::is_device_id(DEV_A));
        assert!(farwing_protocol::ids::is_device_id(DEV_B));
        assert_ne!(DEV_A, DEV_B);
    }

    #[test]
    fn malformed_urls_return_invalid_malformed() {
        let ctx = ready_ctx();
        for url in [
            "",
            "   ",
            "https://example.com/watch/a2b3c4d5e6f7g2h3",
            "https://yonder/watch/a2b3c4d5e6f7g2h3",
            "ftp://farwing/watch/a2b3c4d5e6f7g2h3",
            "yonder://watch/not-an-id",
            "yonder://watch/a2b3c4d5e6f7g2h3?fps=9999",
            "yonder://watch/a2b3c4d5e6f7g2h3?quality=bogus",
            "yonder://watch/a2b3c4d5e6f7g2h3?bitrate=0",
        ] {
            assert_eq!(
                decide_deep_link(url, &ctx),
                DeepLinkDecision::Invalid(DeepLinkError::Malformed),
                "url: {url:?}"
            );
        }
    }

    #[test]
    fn empty_device_id_is_reported_before_list_loading() {
        for loaded in [false, true] {
            let ctx = DeepLinkContext {
                devices_loaded: loaded,
                device_known: false,
                ..ready_ctx()
            };
            for url in [
                "yonder://",
                "yonder://watch",
                "yonder://watch/",
                "farwing://watch",
            ] {
                assert_eq!(
                    decide_deep_link(url, &ctx),
                    DeepLinkDecision::EmptyDeviceId,
                    "url: {url:?}, loaded: {loaded}"
                );
            }
        }
    }

    #[test]
    fn unloaded_unknown_device_defers_instead_of_not_found() {
        for online in [false, true] {
            let ctx = DeepLinkContext {
                devices_loaded: false,
                device_known: false,
                online,
                ..ready_ctx()
            };
            for url in [
                format!("yonder://watch/{DEV_A}"),
                format!("yonder://{DEV_A}"),
                format!("yonder://{DEV_A}?watch=1"),
            ] {
                assert_eq!(
                    decide_deep_link(&url, &ctx),
                    DeepLinkDecision::DeferUntilDevicesReady,
                    "url: {url}, online: {online}"
                );
            }
        }
    }

    #[test]
    fn loaded_unknown_device_is_not_found() {
        for active in [None, Some(DEV_A.to_owned()), Some(DEV_B.to_owned())] {
            let ctx = DeepLinkContext {
                devices_loaded: true,
                device_known: false,
                online: false,
                active_session_device: active.clone(),
                want_control: true,
            };
            for url in [
                format!("yonder://watch/{DEV_A}"),
                format!("yonder://{DEV_A}"),
            ] {
                assert_eq!(
                    decide_deep_link(&url, &ctx),
                    DeepLinkDecision::Invalid(DeepLinkError::DeviceNotFound),
                    "url: {url}"
                );
            }
        }
    }

    #[test]
    fn short_link_opens_device_page_without_connecting_or_switching() {
        for online in [false, true] {
            for active in [None, Some(DEV_A.to_owned()), Some(DEV_B.to_owned())] {
                for want_control in [false, true] {
                    let ctx = DeepLinkContext {
                        online,
                        active_session_device: active.clone(),
                        want_control,
                        ..ready_ctx()
                    };
                    for url in [
                        format!("yonder://{DEV_A}"),
                        format!("yonder://{DEV_A}?quality=high"),
                        format!("yonder://{DEV_A}?watch=0"),
                        format!("yonder://view/{DEV_A}?watch=false"),
                    ] {
                        assert_eq!(
                            decide_deep_link(&url, &ctx),
                            DeepLinkDecision::OpenDevice {
                                device_id: DEV_A.to_owned()
                            },
                            "url: {url}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn watch_query_parameter_overrides_short_link_into_watch() {
        let ctx = ready_ctx();
        assert_eq!(
            decide_deep_link(&format!("yonder://{DEV_A}?watch=1"), &ctx),
            DeepLinkDecision::Connect {
                device_id: DEV_A.to_owned(),
                quality: None,
                stream: None,
                request_control: false,
            }
        );
    }

    #[test]
    fn watch_connect_with_and_without_stream_overrides() {
        for want_control in [false, true] {
            let ctx = DeepLinkContext {
                want_control,
                ..ready_ctx()
            };
            assert_eq!(
                decide_deep_link(&format!("yonder://watch/{DEV_A}"), &ctx),
                DeepLinkDecision::Connect {
                    device_id: DEV_A.to_owned(),
                    quality: None,
                    stream: None,
                    request_control: want_control,
                }
            );

            let decision =
                decide_deep_link(&format!("yonder://watch/{DEV_A}?quality=high&fps=30"), &ctx);
            match decision {
                DeepLinkDecision::Connect {
                    device_id,
                    quality,
                    stream,
                    request_control,
                } => {
                    assert_eq!(device_id, DEV_A);
                    assert_eq!(quality, Some(Quality::High));
                    let stream: StreamSettings = stream.expect("link stated stream settings");
                    assert_eq!(stream.quality, Quality::High);
                    assert_eq!(stream.fps, 30);
                    assert_eq!(request_control, want_control);
                }
                other => panic!("expected Connect, got {other:?}"),
            }
        }
    }

    #[test]
    fn uppercase_device_id_is_normalised_to_lowercase() {
        let ctx = ready_ctx();
        assert_eq!(
            decide_deep_link("yonder://watch/A2B3C4D5E6F7G2H3", &ctx),
            DeepLinkDecision::Connect {
                device_id: DEV_A.to_owned(),
                quality: None,
                stream: None,
                request_control: false,
            }
        );
        assert_eq!(
            decide_deep_link("yonder://A2B3C4D5E6F7G2H3", &ctx),
            DeepLinkDecision::OpenDevice {
                device_id: DEV_A.to_owned()
            }
        );
    }

    #[test]
    fn legacy_farwing_and_https_prefixes_route_like_yonder() {
        let ctx = ready_ctx();
        for url in [
            format!("farwing://watch/{DEV_A}?quality=standard"),
            format!("https://farwing/watch/{DEV_A}?quality=standard"),
        ] {
            match decide_deep_link(&url, &ctx) {
                DeepLinkDecision::Connect {
                    device_id, quality, ..
                } => {
                    assert_eq!(device_id, DEV_A);
                    assert_eq!(quality, Some(Quality::Standard));
                }
                other => panic!("expected Connect for {url}, got {other:?}"),
            }
        }
    }

    #[test]
    fn same_session_never_escalates_to_control_and_keeps_stream() {
        for active in [DEV_A.to_owned(), DEV_A.to_ascii_uppercase()] {
            for online in [false, true] {
                for want_control in [false, true] {
                    let ctx = DeepLinkContext {
                        online,
                        active_session_device: Some(active.clone()),
                        want_control,
                        ..ready_ctx()
                    };
                    // No request_control field exists to assert on: its absence is
                    // the structural guarantee that SameSession cannot upgrade mode.
                    assert_eq!(
                        decide_deep_link(&format!("yonder://watch/{DEV_A}"), &ctx),
                        DeepLinkDecision::SameSession {
                            device_id: DEV_A.to_owned(),
                            stream: None,
                        }
                    );
                    match decide_deep_link(&format!("yonder://watch/{DEV_A}?quality=low"), &ctx) {
                        DeepLinkDecision::SameSession { device_id, stream } => {
                            assert_eq!(device_id, DEV_A);
                            assert_eq!(stream.map(|s| s.quality), Some(Quality::Low));
                        }
                        other => panic!("expected SameSession, got {other:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn different_active_session_asks_confirmation_with_control_flag() {
        for online in [false, true] {
            for want_control in [false, true] {
                let ctx = DeepLinkContext {
                    online,
                    active_session_device: Some(DEV_B.to_owned()),
                    want_control,
                    ..ready_ctx()
                };
                match decide_deep_link(&format!("yonder://watch/{DEV_A}?quality=ultra"), &ctx) {
                    DeepLinkDecision::ConfirmSwitch {
                        device_id,
                        quality,
                        stream,
                        request_control,
                    } => {
                        assert_eq!(device_id, DEV_A);
                        assert_eq!(quality, Some(Quality::Ultra));
                        assert_eq!(stream.map(|s| s.quality), Some(Quality::Ultra));
                        assert_eq!(request_control, want_control);
                    }
                    other => panic!("expected ConfirmSwitch, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn offline_known_device_without_session_defers_until_online() {
        let mut ctx = DeepLinkContext {
            online: false,
            ..ready_ctx()
        };
        let url = format!("yonder://watch/{DEV_A}?fps=60");
        assert_eq!(
            decide_deep_link(&url, &ctx),
            DeepLinkDecision::DeferUntilDevicesReady
        );
        ctx.online = true;
        match decide_deep_link(&url, &ctx) {
            DeepLinkDecision::Connect {
                device_id,
                stream,
                quality,
                request_control,
            } => {
                assert_eq!(device_id, DEV_A);
                assert_eq!(stream.map(|s| s.fps), Some(60));
                assert_eq!(quality, stream.map(|s| s.quality));
                assert!(!request_control);
            }
            other => panic!("expected Connect once online, got {other:?}"),
        }
    }

    #[test]
    fn known_cached_device_before_full_list_load_can_connect() {
        let ctx = DeepLinkContext {
            devices_loaded: false,
            device_known: true,
            ..ready_ctx()
        };
        assert!(matches!(
            decide_deep_link(&format!("yonder://watch/{DEV_A}"), &ctx),
            DeepLinkDecision::Connect { .. }
        ));
    }

    #[test]
    fn window_mode_plan_exhaustive_sixteen_combinations() {
        for screen_is_viewer in [false, true] {
            for has_video in [false, true] {
                for overlay_blocked in [false, true] {
                    for immersive_enabled in [false, true] {
                        let plan = window_mode_plan(
                            screen_is_viewer,
                            has_video,
                            overlay_blocked,
                            immersive_enabled,
                        );
                        assert_eq!(
                            plan.keep_screen_on,
                            screen_is_viewer && has_video,
                            "keep_screen_on mismatch"
                        );
                        assert_eq!(
                            plan.immersive,
                            screen_is_viewer && has_video && immersive_enabled && !overlay_blocked,
                            "immersive mismatch"
                        );
                    }
                }
            }
        }
        assert_eq!(
            window_mode_plan(true, true, false, true),
            WindowModePlan {
                immersive: true,
                keep_screen_on: true
            }
        );
        assert_eq!(
            window_mode_plan(true, true, true, true),
            WindowModePlan {
                immersive: false,
                keep_screen_on: true
            }
        );
        assert_eq!(
            window_mode_plan(false, false, false, true),
            WindowModePlan {
                immersive: false,
                keep_screen_on: false
            }
        );
    }

    #[test]
    fn requested_orientation_matrix() {
        assert_eq!(OrientationLock::default(), OrientationLock::System);
        assert_eq!(SCREEN_ORIENTATION_LANDSCAPE, 0);
        assert_eq!(SCREEN_ORIENTATION_PORTRAIT, 1);
        assert_eq!(SCREEN_ORIENTATION_FULL_USER, 13);
        for (lock, viewer_value) in [
            (OrientationLock::System, SCREEN_ORIENTATION_FULL_USER),
            (OrientationLock::Landscape, SCREEN_ORIENTATION_LANDSCAPE),
            (OrientationLock::Portrait, SCREEN_ORIENTATION_PORTRAIT),
        ] {
            assert_eq!(requested_orientation(lock, true), viewer_value);
            // Outside the viewer always restores fullUser (respects rotation lock).
            assert_eq!(
                requested_orientation(lock, false),
                SCREEN_ORIENTATION_FULL_USER
            );
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn non_android_stubs_and_native_struct_are_inert() {
        clear_weak_activity();
        assert!(poll_deep_links(std::ptr::null_mut()).is_empty());
        assert!(poll_deep_links(1usize as *mut std::ffi::c_void).is_empty());
        assert!(launch_link(std::ptr::null_mut(), std::ptr::null_mut()).is_none());
        assert!(!copy_text(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            "hello"
        ));
        assert!(clipboard_text().is_none());

        let default_native = Native::default();
        assert!(default_native.vm.is_null() && default_native.activity.is_null());
        let vm = 0x1234usize as *mut std::ffi::c_void;
        let activity = 0x5678usize as *mut std::ffi::c_void;
        let native = Native::new(vm, activity);
        assert_eq!(native.vm, vm);
        assert_eq!(native.activity, activity);
        assert!(native.launch_link().is_none());
        assert!(!native.copy_text("hello"));
        assert!(!set_clipboard_text("hello"));
    }
}

/// Result of copying a share/invite link through the real Android system clipboard.
/// Never falls back to `egui::Context::copy_text` (process-local fake clipboard).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyLinkFeedback {
    CopiedToSystem,
    ShowSelectableFallback(String),
}

/// Pure closure-injected helper so host tests can simulate system clipboard refusal.
pub fn copy_link_feedback_with<F>(mut write_system: F, text: &str) -> CopyLinkFeedback
where
    F: FnMut(&str) -> bool,
{
    if write_system(text) {
        CopyLinkFeedback::CopiedToSystem
    } else {
        CopyLinkFeedback::ShowSelectableFallback(text.to_owned())
    }
}

/// Writes via `set_clipboard_text` (Android `ClipboardManager` JNI).
pub fn copy_link_feedback(text: &str) -> CopyLinkFeedback {
    copy_link_feedback_with(set_clipboard_text, text)
}

#[cfg(test)]
mod w09_copy_link_tests {
    use super::*;

    #[test]
    fn system_clipboard_success_returns_copied_without_fallback() {
        let mut calls = Vec::new();
        let fb = copy_link_feedback_with(
            |t| {
                calls.push(t.to_owned());
                true
            },
            "yonder://watch/dev?fps=30",
        );
        assert_eq!(fb, CopyLinkFeedback::CopiedToSystem);
        assert_eq!(calls, vec!["yonder://watch/dev?fps=30".to_owned()]);
    }

    #[test]
    fn refused_clipboard_returns_full_selectable_text_and_never_egui_copy() {
        let fb = copy_link_feedback_with(|_| false, "yonder://watch/dev?fps=30");
        assert_eq!(
            fb,
            CopyLinkFeedback::ShowSelectableFallback("yonder://watch/dev?fps=30".to_owned())
        );
        // Host environment (no Android Activity) also refuses via real channel only.
        assert!(matches!(
            copy_link_feedback("yonder://watch/x"),
            CopyLinkFeedback::ShowSelectableFallback(_)
        ));
    }
}

// ---------------------------------------------------------------------------
// W-10 deep-link modal payload, localized strings and pure modal input gate.
// ---------------------------------------------------------------------------

/// Payload of the deep-link switch confirmation modal. External links always
/// carry `request_control: false` (enforced in `route_deep_link`).
#[derive(Clone, Debug)]
pub(crate) struct PendingLinkSwitch {
    pub device_id: String,
    pub current_label: String,
    pub target_label: String,
    pub request_control: bool,
    pub stream: Option<farwing_protocol::session::StreamSettings>,
    pub has_active_transfers: bool,
}

/// Pure modal gate for remote canvas input: deep-link switch confirm, leave
/// confirm and selectable-link fallback modal block new remote input while
/// open; releases (`up`/`cancel`) still pass through `ControlChannel`.
pub fn modal_blocks_remote_input(
    leave_confirm_open: bool,
    link_switch_open: bool,
    link_fallback_open: bool,
) -> bool {
    leave_confirm_open || link_switch_open || link_fallback_open
}

pub(crate) struct DeepLinkStrings {
    pub is_en: bool,
    pub switch_title: &'static str,
    pub switch_cancel: &'static str,
    pub switch_confirm: &'static str,
    pub switch_watch_note: &'static str,
    pub switch_transfer_note: &'static str,
}

const DL_ZH: DeepLinkStrings = DeepLinkStrings {
    is_en: false,
    switch_title: "切换远控会话？",
    switch_cancel: "取消",
    switch_confirm: "切换连接",
    switch_watch_note: "外部链接以仅观看方式连接，不会自动取得控制权。",
    switch_transfer_note: "注意：当前会话有文件正在传输，切换会中断这些任务。",
};

const DL_EN: DeepLinkStrings = DeepLinkStrings {
    is_en: true,
    switch_title: "Switch session?",
    switch_cancel: "Cancel",
    switch_confirm: "Switch",
    switch_watch_note: "External links connect watch-only and never gain control automatically.",
    switch_transfer_note: "Warning: active file transfers on the current session will be interrupted.",
};

impl DeepLinkStrings {
    pub(crate) fn switch_body(&self, current_label: &str, target_label: &str) -> String {
        if self.is_en {
            format!(
                "Connecting to {target_label} disconnects the current session ({current_label})."
            )
        } else {
            format!("连接 {target_label} 将断开当前会话（{current_label}）。")
        }
    }

    pub(crate) fn malformed_error(&self) -> String {
        if self.is_en {
            "Link unavailable: invalid link format or parameters".to_owned()
        } else {
            "链接无法使用：链接格式或参数不正确".to_owned()
        }
    }

    pub(crate) fn empty_device_error(&self) -> String {
        if self.is_en {
            "Link has no target device; settings were left unchanged".to_owned()
        } else {
            "链接未指定目标设备，未修改任何默认设置".to_owned()
        }
    }

    pub(crate) fn device_not_found_error(&self, device_id: &str) -> String {
        if self.is_en {
            format!("Link unavailable: device {device_id} is not in the device list")
        } else {
            format!("链接无法使用：设备列表中不存在目标设备 {device_id}")
        }
    }
}

pub(crate) fn deep_link_strings(
    lang: farwing_client_core::i18n::Language,
) -> &'static DeepLinkStrings {
    if matches!(lang, farwing_client_core::i18n::Language::En) {
        &DL_EN
    } else {
        &DL_ZH
    }
}

/// Content height of the deep-link switch modal.
pub(crate) const LINK_SWITCH_MODAL_CONTENT_H: f32 = 256.0;

/// Fixed vertical button slots `[cancel, confirm]` inside the modal content
/// rectangle: both 52 dp tall (≥48), 12 dp gap (≥8), fixed positions.
pub(crate) fn link_switch_button_rects(content_rect: egui::Rect) -> [egui::Rect; 2] {
    const H: f32 = 52.0;
    const GAP: f32 = 12.0;
    const TOP: f32 = 136.0;
    std::array::from_fn(|i| {
        egui::Rect::from_min_size(
            egui::pos2(
                content_rect.left(),
                content_rect.top() + TOP + i as f32 * (H + GAP),
            ),
            egui::vec2(content_rect.width(), H),
        )
    })
}

#[cfg(test)]
mod w10_deeplink_text_tests {
    use super::*;
    use farwing_client_core::i18n::Language;

    #[test]
    fn modal_button_geometry_is_fixed_and_touch_sized() {
        let content = egui::Rect::from_min_size(
            egui::pos2(10.0, 20.0),
            egui::vec2(340.0, LINK_SWITCH_MODAL_CONTENT_H),
        );
        let [cancel, confirm] = link_switch_button_rects(content);
        for r in [cancel, confirm] {
            assert!(r.height() >= 48.0);
            assert!(r.width() >= 48.0);
            assert!(content.contains_rect(r));
        }
        let gap = confirm.top() - cancel.bottom();
        assert!(gap >= 8.0);
        assert_eq!(cancel.intersect(confirm).area(), 0.0);
        // Fixed slots do not move when text content length changes.
        let again = link_switch_button_rects(content);
        assert_eq!(cancel, again[0]);
        assert_eq!(confirm, again[1]);
    }

    #[test]
    fn modal_strings_localize_and_include_target_id() {
        let zh = deep_link_strings(Language::ZhCn);
        let en = deep_link_strings(Language::En);
        assert!(!zh.is_en && en.is_en);
        assert_eq!(zh.switch_cancel, "取消");
        assert_eq!(zh.switch_confirm, "切换连接");
        assert_ne!(zh.switch_confirm, en.switch_confirm);
        let missing = zh.device_not_found_error("a2b3c4d5e6f7g2h3");
        assert!(missing.contains("a2b3c4d5e6f7g2h3"));
        let missing_en = en.device_not_found_error("a2b3c4d5e6f7g2h3");
        assert!(missing_en.contains("a2b3c4d5e6f7g2h3"));
        assert_ne!(zh.malformed_error(), en.malformed_error());
        assert_ne!(zh.empty_device_error(), en.empty_device_error());
        assert!(zh.switch_body("A", "B").contains("A") && zh.switch_body("A", "B").contains("B"));
        assert!(en.switch_body("A", "B").contains("A") && en.switch_body("A", "B").contains("B"));
    }

    #[test]
    fn modal_input_gate_truth_table() {
        for l in [false, true] {
            for s in [false, true] {
                for f in [false, true] {
                    assert_eq!(modal_blocks_remote_input(l, s, f), l || s || f);
                }
            }
        }
        assert!(!modal_blocks_remote_input(false, false, false));
        assert!(modal_blocks_remote_input(false, true, false));
    }
}
