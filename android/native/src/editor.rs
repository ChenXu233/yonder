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
                static REMOTE_CLASS: std::sync::OnceLock<
                    jni::objects::Global<jni::objects::JClass<'static>>,
                > = std::sync::OnceLock::new();
                if REMOTE_CLASS.get().is_none() {
                    let dex = env.byte_array_from_slice(include_bytes!(concat!(
                        env!("OUT_DIR"),
                        "/classes.dex"
                    )))?;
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
                            &activity,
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
                    let class_g: jni::objects::Global<jni::objects::JClass<'static>> =
                        env.new_global_ref(class)?;
                    let _ = REMOTE_CLASS.set(class_g);
                }
                let class_g = REMOTE_CLASS.get().expect("remote class cached");
                let editor = env.new_object(
                    class_g,
                    jni_sig!("(Landroid/app/Activity;ZZ)V"),
                    &[
                        JValue::Object(&activity),
                        JValue::Bool(clipboard.into()),
                        JValue::Bool(direct.into()),
                    ],
                )?;
                env.new_global_ref(editor)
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
    pub fn bar_bounds_px(&self) -> Option<[i32; 4]> {
        None
    }
}
