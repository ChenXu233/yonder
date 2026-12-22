//! Light touch haptics for gesture feedback on the phone.
//!
//! Uses `View.performHapticFeedback`, which needs no `VIBRATE` permission and
//! respects the system's touch-feedback settings. A no-op off Android so
//! host tests and preview builds never touch JNI.

use crate::ui::gesture::Haptic;

pub fn perform(kind: Haptic) {
    imp::perform(kind);
}

#[cfg(target_os = "android")]
mod imp {
    use super::Haptic;
    use jni::objects::{JObject, JValue};

    // android.view.HapticFeedbackConstants
    const CLOCK_TICK: i32 = 4;
    const CONTEXT_CLICK: i32 = 6;

    pub fn perform(kind: Haptic) {
        let native = crate::intent::installed();
        if native.vm.is_null() || native.activity.is_null() {
            return;
        }
        // SAFETY: pointers come from the live NativeActivity and stay valid
        // for the process lifetime (same source as `intent.rs`).
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let activity = unsafe { JObject::from_raw(env, native.activity.cast()) };
            let window = env
                .call_method(
                    &activity,
                    jni::jni_str!("getWindow"),
                    jni::jni_sig!("()Landroid/view/Window;"),
                    &[],
                )?
                .l()?;
            if window.is_null() {
                return Ok(());
            }
            let decor = env
                .call_method(
                    &window,
                    jni::jni_str!("getDecorView"),
                    jni::jni_sig!("()Landroid/view/View;"),
                    &[],
                )?
                .l()?;
            if decor.is_null() {
                return Ok(());
            }
            let code = match kind {
                Haptic::Tick => CLOCK_TICK,
                Haptic::Click => CONTEXT_CLICK,
            };
            env.call_method(
                &decor,
                jni::jni_str!("performHapticFeedback"),
                jni::jni_sig!("(I)Z"),
                &[JValue::Int(code)],
            )?;
            Ok(())
        });
        if result.is_err() {
            // Never leave a pending JNI exception behind on the UI thread.
            let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                env.exception_clear();
                Ok(())
            });
        }
    }
}

#[cfg(not(target_os = "android"))]
mod imp {
    use super::Haptic;

    pub fn perform(_kind: Haptic) {}
}
