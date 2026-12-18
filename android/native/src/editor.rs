//! The system IME needs a real Android editor. NativeActivity has no editable
//! view; open a separate, bottom-aligned window only on the user’s request.
//!
//! That window comes in the two styles the controller offers (see
//! [`crate::ui::panels::Typing`]): a field that collects a whole string and
//! sends it, and a connection with no field at all, where what the keyboard
//! commits goes straight to the host.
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
}

#[cfg(target_os = "android")]
impl Editor {
    fn start(native: Native, clipboard: bool, direct: bool, local: bool) -> Option<Self> {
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
                    jni_sig!("(Landroid/app/Activity;ZZZ)V"),
                    &[
                        JValue::Object(&activity),
                        JValue::Bool(clipboard.into()),
                        JValue::Bool(direct.into()),
                        JValue::Bool(local.into()),
                    ],
                )?;
                env.new_global_ref(editor)
            })
            .map_err(|e| log::warn!("open Android editor: {e}"))
            .ok()?;
        Some(Self { vm, object })
    }

    /// The remote controller's direct or whole-string editor.
    pub fn open(native: Native, clipboard: bool, direct: bool) -> Option<Self> {
        Self::start(native, clipboard, direct, false)
    }

    /// A keyboard connection for an egui text field: the NativeActivity
    /// window has no InputConnection of its own, so the field's text comes
    /// from the dialog's editor.
    pub fn open_local(native: Native) -> Option<Self> {
        Self::start(native, false, true, true)
    }

    /// None: idle, empty: dismissed, otherwise text for the host. A whole
    /// submission in the segment style, one committed character at a time in
    /// the direct style.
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
            .unwrap_or_else(|_| Some(String::new()))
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
    pub fn open_local(_: Native) -> Option<Self> {
        None
    }
    pub fn poll(&self) -> Option<String> {
        None
    }
}
