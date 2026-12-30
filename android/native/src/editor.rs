//! The system IME needs a real Android editor. NativeActivity has no editable
//! view; attach a non-modal bottom input bar to the main window content only on
//! the user's request (never a separate Dialog window).
//!
//! That window comes in the two styles the controller offers (see
//! [`crate::ui::panels::Typing`]): a field that collects a whole string and
//! sends it, and a connection that commits straight to the host.
use crate::intent::Native;

#[cfg(target_os = "android")]
use jni::{
    JavaVM, jni_sig, jni_str,
    objects::{JClass, JObject, JString, JValue},
    refs::{Global, Reference as _},
};

#[cfg(target_os = "android")]
static REMOTE_CLASS: std::sync::OnceLock<Global<JClass<'static>>> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
static UI_STRINGS_CLASS: std::sync::OnceLock<Global<JClass<'static>>> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
static PENDING_LANG_TAG: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Return the single process-wide `RemoteEditor` class loaded from embedded
/// `classes.dex` by one `InMemoryDexClassLoader` (so static fields and linked
/// `UiStrings` are never split across classloaders).
#[cfg(target_os = "android")]
fn ensure_remote_class(
    env: &mut jni::Env<'_>,
    activity: &JObject<'_>,
) -> jni::errors::Result<&'static Global<JClass<'static>>> {
    if REMOTE_CLASS.get().is_none() {
        // Prefer the app PathClassLoader (APK root classes.dex) so
        // RemoteEditor.nativeEditorWake resolves and RemoteEditor and every other
        // bridge share the exact same UiStrings Class object. Fall back to an
        // InMemoryDexClassLoader only when root classes.dex is absent.
        let fqcn = concat!(env!("ANDROID_PACKAGE"), ".RemoteEditor");
        if let Some((app_cls, _loader)) = crate::intent::load_app_class(env, activity, fqcn) {
            let class_g = env.new_global_ref(app_cls)?;
            let _ = REMOTE_CLASS.set(class_g);
        } else {
            let dex = env
                .byte_array_from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/classes.dex")))?;
            let bytes = env
                .call_static_method(
                    jni_str!("java/nio/ByteBuffer"),
                    jni_str!("wrap"),
                    jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                    &[JValue::Object(&dex)],
                )?
                .l()?;
            let parent = env
                .call_method(
                    activity,
                    jni_str!("getClassLoader"),
                    jni_sig!("()Ljava/lang/ClassLoader;"),
                    &[],
                )?
                .l()?;
            let loader = env.new_object(
                jni_str!("dalvik/system/InMemoryDexClassLoader"),
                jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
                &[JValue::Object(&bytes), JValue::Object(&parent)],
            )?;
            let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".RemoteEditor"))?;
            let class_obj = env
                .call_method(
                    &loader,
                    jni_str!("loadClass"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                    &[JValue::Object(&name)],
                )?
                .l()?;
            let class = env.cast_local::<JClass>(class_obj)?;
            let class_g = env.new_global_ref(class)?;
            let _ = REMOTE_CLASS.set(class_g);
        }
    }
    let cls_ref = REMOTE_CLASS.get().expect("remote class cached");
    static REMOTE_NATIVES_REGISTERED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    if !REMOTE_NATIVES_REGISTERED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let _ = unsafe {
            env.register_native_methods(
                cls_ref,
                &[jni::NativeMethod::from_raw_parts(
                    jni_str!("nativeEditorWake"),
                    jni_str!("()V"),
                    crate::overlay_bridge::remote_editor_native_wake as *mut std::ffi::c_void,
                )],
            )
        };
    }
    Ok(cls_ref)
}

/// Apply `tag` to `UiStrings` loaded by `REMOTE_CLASS`'s own `ClassLoader`, then
/// call `RemoteEditor.refreshOpenDialogs()`. Order is strict: `setLanguageTag`
/// first, `refreshOpenDialogs` second.
#[cfg(target_os = "android")]
fn apply_lang_tag_on_env(
    env: &mut jni::Env<'_>,
    activity: &JObject<'_>,
    tag: &str,
) -> jni::errors::Result<()> {
    let remote = ensure_remote_class(env, activity)?;
    // `Class.getClassLoader()` on the loaded `java.lang.Class` object yields the
    // exact `InMemoryDexClassLoader` that loaded `RemoteEditor`.
    let loader = env
        .call_method(
            remote.as_obj(),
            jni_str!("getClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    let ui_global: &Global<JClass<'static>> = match UI_STRINGS_CLASS.get() {
        Some(g) => g,
        None => {
            let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".UiStrings"))?;
            let cls_obj = env
                .call_method(
                    &loader,
                    jni_str!("loadClass"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                    &[JValue::Object(&name)],
                )?
                .l()?;
            let cls_local = env.cast_local::<JClass>(cls_obj)?;
            let g = env.new_global_ref(cls_local)?;
            let _ = UI_STRINGS_CLASS.set(g);
            UI_STRINGS_CLASS.get().expect("ui strings class cached")
        }
    };
    let tag_j = env.new_string(tag)?;
    env.call_static_method(
        ui_global,
        jni_str!("setLanguageTag"),
        jni_sig!("(Ljava/lang/String;)V"),
        &[JValue::Object(&tag_j)],
    )?;
    env.call_static_method(remote, jni_str!("refreshOpenDialogs"), jni_sig!("()V"), &[])?;
    Ok(())
}

/// Push language tag to Java `UiStrings.overrideTag` on the shared loader and
/// refresh open keyboard strings. Safe before keyboard is ever opened (pending
/// tag is also cached and reapplied in `Editor::start`). Returns true on apply.
pub(crate) fn apply_java_language(vm_ptr: *mut std::ffi::c_void, lang_tag: &str) -> bool {
    #[cfg(target_os = "android")]
    {
        *PENDING_LANG_TAG.lock().unwrap_or_else(|e| e.into_inner()) = Some(lang_tag.to_owned());
        crate::intent::with_activity(vm_ptr, |env, activity| {
            apply_lang_tag_on_env(env, activity, lang_tag)
        })
        .is_some()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (vm_ptr, lang_tag);
        true
    }
}

pub struct Editor {
    #[cfg(target_os = "android")]
    vm: JavaVM,
    #[cfg(target_os = "android")]
    object: Global<JObject<'static>>,
    #[cfg(target_os = "android")]
    status_cache: std::sync::Mutex<String>,
}

#[cfg(target_os = "android")]
impl Editor {
    fn start(native: Native, clipboard: bool, direct: bool) -> Option<Self> {
        if native.vm.is_null() || native.activity.is_null() {
            return None;
        }
        // SAFETY: both pointers are borrowed from this live AndroidApp.
        let vm = unsafe { JavaVM::from_raw(native.vm.cast()) };
        let object = vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                let activity = unsafe { JObject::from_raw(env, native.activity.cast()) };
                // Share ONE RemoteEditor Class object per process (loaded from
                // embedded OUT_DIR/classes.dex because raw cargo-apk NativeActivity
                // builds have no root classes.dex). Static fields such as
                // `savedSegmentDraft` and `openInstance` therefore survive
                // close/reopen cycles, and every instance shares one loader.
                let class_g = ensure_remote_class(env, &activity)?;
                let editor = env.new_object(
                    class_g,
                    jni_sig!("(Landroid/app/Activity;ZZ)V"),
                    &[
                        JValue::Object(&activity),
                        JValue::Bool(clipboard.into()),
                        JValue::Bool(direct.into()),
                    ],
                )?;
                let editor_global = env.new_global_ref(editor)?;
                let pending = PENDING_LANG_TAG
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(tag) = pending {
                    apply_lang_tag_on_env(env, &activity, &tag)?;
                }
                Ok(editor_global)
            })
            .map_err(|e| log::warn!("open Android editor: {e}"))
            .ok()?;
        Some(Self {
            vm,
            object,
            status_cache: std::sync::Mutex::new(String::new()),
        })
    }

    /// The remote controller's direct or whole-string editor.
    pub fn open(native: Native, clipboard: bool, direct: bool) -> Option<Self> {
        Self::start(native, clipboard, direct)
    }

    /// Next queued editor event line (`""` means dismissed, `None` means idle).
    /// A JNI failure is transient and must NOT be fabricated into `Closed`
    /// (`""`), which would cancel the keyboard and drop drafts.
    pub fn poll(&self) -> Option<String> {
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                let text = env
                    .call_method(
                        self.object.as_obj(),
                        jni_str!("poll"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                if text.is_null() {
                    return Ok(None);
                }
                Ok(Some(env.cast_local::<JString>(text)?.try_to_string(env)?))
            })
            .unwrap_or_else(|e| {
                log::warn!("poll Android editor failed: {e}");
                None
            })
    }

    /// Window-px bounds `{l, t, r, b}` of the non-modal bar (egui viewport px origin).
    pub fn bar_bounds_px(&self) -> Option<[i32; 4]> {
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<[i32; 4]> {
                let obj = env
                    .call_method(
                        self.object.as_obj(),
                        jni_str!("barBounds"),
                        jni_sig!("()[I"),
                        &[],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok([0; 4]);
                }
                let arr = env.cast_local::<jni::objects::JIntArray>(obj)?;
                let mut out = [0i32; 4];
                if arr.len(env)? >= 4 {
                    arr.get_region(env, 0, &mut out)?;
                }
                Ok(out)
            })
            .ok()
            .filter(|r| r[2] > r[0] && r[3] > r[1])
    }

    /// Push queue count / status notice to the Java bar's independent status
    /// line. Only crosses JNI when the text actually changes.
    pub fn update_status(&self, text: &str) {
        #[cfg(target_os = "android")]
        {
            let mut cache = self.status_cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.as_str() == text {
                return;
            }
            let result = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    let value = env.new_string(text)?;
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("updateStatus"),
                        jni_sig!("(Ljava/lang/String;)V"),
                        &[JValue::Object(&value)],
                    )?;
                    Ok(())
                });
            match result {
                Ok(()) => *cache = text.to_owned(),
                Err(e) => log::warn!("update editor status failed: {e}"),
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = text;
    }

    /// Force-push status text to `updateStatus` bypassing `status_cache` equality
    /// (used when language changes but underlying status text template applies).
    pub fn refresh_status_now(&self, text: &str) {
        #[cfg(target_os = "android")]
        {
            let result = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    let value = env.new_string(text)?;
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("updateStatus"),
                        jni_sig!("(Ljava/lang/String;)V"),
                        &[JValue::Object(&value)],
                    )?;
                    Ok(())
                });
            match result {
                Ok(()) => {
                    let mut cache = self.status_cache.lock().unwrap_or_else(|e| e.into_inner());
                    *cache = text.to_owned();
                }
                Err(e) => log::warn!("refresh editor status failed: {e}"),
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = text;
    }
}

#[cfg(target_os = "android")]
impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.object.as_obj(),
                    jni_str!("close"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }
}

#[cfg(not(target_os = "android"))]
impl Editor {
    pub fn open(_: Native, _: bool, _: bool) -> Option<Self> {
        None
    }
    pub fn poll(&self) -> Option<String> {
        None
    }
    pub fn update_status(&self, _text: &str) {}
    pub fn refresh_status_now(&self, _text: &str) {}
    pub fn bar_bounds_px(&self) -> Option<[i32; 4]> {
        None
    }
}
