//! The system IME needs a real Android editor. NativeActivity has no editable
//! view; open a separate, bottom-aligned window only on the user’s request.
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
                // Only the editor compiled into this signed library, never an
                // external dex path. No additional application class or Gradle.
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
                let class = env
                    .call_method(
                        &loader,
                        jni_str!("loadClass"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                        &[JValue::Object(&name)],
                    )?
                    .l()?;
                let class = env.cast_local::<JClass>(class)?;
                let editor = env.new_object(
                    &class,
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
}
