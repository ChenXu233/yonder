//! Light touch haptics for gesture and control feedback on the phone.
//!
//! Uses `View.performHapticFeedback(int, int)` with `flags = 0` (never an
//! ignore-settings flag) so the view's haptic setting and the system
//! `haptic_feedback_enabled` switch are honored.
//! Needs no `VIBRATE` permission and is a no-op off Android.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::ui::gesture::Haptic;

// android.view.HapticFeedbackConstants (verified via javap on android-35.jar).
pub const HAPTIC_VIRTUAL_KEY: i32 = 1;
pub const HAPTIC_CLOCK_TICK: i32 = 4;
pub const HAPTIC_CONTEXT_CLICK: i32 = 6;
pub const HAPTIC_VIRTUAL_KEY_RELEASE: i32 = 8;
pub const HAPTIC_CONFIRM: i32 = 16;
pub const HAPTIC_REJECT: i32 = 17;
pub const HAPTIC_TOGGLE_ON: i32 = 21;
pub const HAPTIC_TOGGLE_OFF: i32 = 22;

/// Minimum API level for each `HapticFeedbackConstants` value (api-versions.xml).
pub const fn haptic_constant_min_api(code: i32) -> i32 {
    match code {
        HAPTIC_VIRTUAL_KEY => 5,
        HAPTIC_CLOCK_TICK => 21,
        HAPTIC_CONTEXT_CLICK => 23,
        HAPTIC_VIRTUAL_KEY_RELEASE => 27,
        HAPTIC_CONFIRM | HAPTIC_REJECT => 30,
        HAPTIC_TOGGLE_ON | HAPTIC_TOGGLE_OFF => 34,
        _ => i32::MAX,
    }
}

/// Resolve `kind` to an API-safe `HapticFeedbackConstants` value for `sdk_int`,
/// falling back along API-safe equivalents down to `VIRTUAL_KEY` (API 5+).
/// Returns `None` below API 5 so no unknown constant is ever passed to Android.
pub const fn resolve_haptic_constant(kind: Haptic, sdk_int: i32) -> Option<i32> {
    match kind {
        Haptic::Tick => {
            if sdk_int >= 21 {
                Some(HAPTIC_CLOCK_TICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::KeyRelease => {
            if sdk_int >= 27 {
                Some(HAPTIC_VIRTUAL_KEY_RELEASE)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::Click => {
            if sdk_int >= 23 {
                Some(HAPTIC_CONTEXT_CLICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::Confirm => {
            if sdk_int >= 30 {
                Some(HAPTIC_CONFIRM)
            } else if sdk_int >= 23 {
                Some(HAPTIC_CONTEXT_CLICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::Reject => {
            if sdk_int >= 30 {
                Some(HAPTIC_REJECT)
            } else if sdk_int >= 23 {
                Some(HAPTIC_CONTEXT_CLICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::ToggleOn => {
            if sdk_int >= 34 {
                Some(HAPTIC_TOGGLE_ON)
            } else if sdk_int >= 23 {
                Some(HAPTIC_CONTEXT_CLICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
        Haptic::ToggleOff => {
            if sdk_int >= 34 {
                Some(HAPTIC_TOGGLE_OFF)
            } else if sdk_int >= 23 {
                Some(HAPTIC_CONTEXT_CLICK)
            } else if sdk_int >= 5 {
                Some(HAPTIC_VIRTUAL_KEY)
            } else {
                None
            }
        }
    }
}

/// All three gates must hold: our in-app preference (`gesture_haptics`),
/// the view's `isHapticFeedbackEnabled`, and the system `haptic_feedback_enabled`.
pub const fn haptic_feedback_allowed(
    app_enabled: bool,
    view_enabled: bool,
    system_enabled: bool,
) -> bool {
    app_enabled && view_enabled && system_enabled
}

static APP_ENABLED: AtomicBool = AtomicBool::new(true);

/// Sync the user's `gesture_haptics` preference into the process-wide gate.
pub fn set_app_enabled(enabled: bool) {
    APP_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn app_enabled() -> bool {
    APP_ENABLED.load(Ordering::Relaxed)
}

pub fn perform(kind: Haptic) {
    if !app_enabled() {
        return;
    }
    imp::perform(kind);
}

#[cfg(target_os = "android")]
mod imp {
    use super::{
        Haptic, app_enabled, haptic_constant_min_api, haptic_feedback_allowed,
        resolve_haptic_constant,
    };
    use jni::objects::{JObject, JValue};
    use std::sync::OnceLock;

    fn sdk_int(env: &mut jni::Env<'_>) -> jni::errors::Result<i32> {
        static SDK: OnceLock<i32> = OnceLock::new();
        if let Some(v) = SDK.get() {
            return Ok(*v);
        }
        let v = env
            .get_static_field(
                jni::jni_str!("android/os/Build$VERSION"),
                jni::jni_str!("SDK_INT"),
                jni::jni_sig!("I"),
            )?
            .i()?;
        let _ = SDK.set(v);
        Ok(v)
    }

    pub fn perform(kind: Haptic) {
        if !app_enabled() {
            return;
        }
        let native = crate::intent::installed();
        if native.vm.is_null() || native.activity.is_null() {
            return;
        }
        // SAFETY: pointers come from the live NativeActivity and stay valid
        // for the process lifetime (same source as `intent.rs`).
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast()) };
        let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let sdk = sdk_int(env)?;
            let Some(code) = resolve_haptic_constant(kind, sdk) else {
                return Ok(());
            };
            debug_assert!(haptic_constant_min_api(code) <= sdk);
            // SAFETY: borrowed from NativeActivity, never deleted here.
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
            let view_enabled = env
                .call_method(
                    &decor,
                    jni::jni_str!("isHapticFeedbackEnabled"),
                    jni::jni_sig!("()Z"),
                    &[],
                )?
                .z()?;
            let cr = env
                .call_method(
                    &activity,
                    jni::jni_str!("getContentResolver"),
                    jni::jni_sig!("()Landroid/content/ContentResolver;"),
                    &[],
                )?
                .l()?;
            if cr.is_null() {
                return Ok(());
            }
            let key = env.new_string("haptic_feedback_enabled")?;
            let sys_int = env
                .call_static_method(
                    jni::jni_str!("android/provider/Settings$System"),
                    jni::jni_str!("getInt"),
                    jni::jni_sig!("(Landroid/content/ContentResolver;Ljava/lang/String;I)I"),
                    &[JValue::Object(&cr), JValue::Object(&key), JValue::Int(1)],
                )?
                .i()?;
            if !haptic_feedback_allowed(true, view_enabled, sys_int != 0) {
                return Ok(());
            }
            env.call_method(
                &decor,
                jni::jni_str!("performHapticFeedback"),
                jni::jni_sig!("(II)Z"),
                &[JValue::Int(code), JValue::Int(0)],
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

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [Haptic; 7] = [
        Haptic::Tick,
        Haptic::Click,
        Haptic::Confirm,
        Haptic::Reject,
        Haptic::ToggleOn,
        Haptic::ToggleOff,
        Haptic::KeyRelease,
    ];

    #[test]
    fn haptic_constants_match_javap_values_and_min_api() {
        assert_eq!(HAPTIC_VIRTUAL_KEY, 1);
        assert_eq!(HAPTIC_CLOCK_TICK, 4);
        assert_eq!(HAPTIC_CONTEXT_CLICK, 6);
        assert_eq!(HAPTIC_VIRTUAL_KEY_RELEASE, 8);
        assert_eq!(HAPTIC_CONFIRM, 16);
        assert_eq!(HAPTIC_REJECT, 17);
        assert_eq!(HAPTIC_TOGGLE_ON, 21);
        assert_eq!(HAPTIC_TOGGLE_OFF, 22);
        assert_eq!(haptic_constant_min_api(1), 5);
        assert_eq!(haptic_constant_min_api(4), 21);
        assert_eq!(haptic_constant_min_api(6), 23);
        assert_eq!(haptic_constant_min_api(8), 27);
        assert_eq!(haptic_constant_min_api(16), 30);
        assert_eq!(haptic_constant_min_api(17), 30);
        assert_eq!(haptic_constant_min_api(21), 34);
        assert_eq!(haptic_constant_min_api(22), 34);
    }

    #[test]
    fn haptic_fallback_boundary_matrix_never_uses_newer_constant() {
        let sdks = [4, 5, 20, 21, 22, 23, 26, 27, 29, 30, 33, 34, 35];
        for kind in ALL_KINDS {
            for sdk in sdks {
                let got = resolve_haptic_constant(kind, sdk);
                if sdk < 5 {
                    assert_eq!(got, None);
                    continue;
                }
                let code = got.expect("SDK >= 5 has fallback constant");
                assert!(
                    haptic_constant_min_api(code) <= sdk,
                    "{kind:?} on SDK {sdk} resolved to {code} needing API {}",
                    haptic_constant_min_api(code)
                );
            }
        }
        assert_eq!(resolve_haptic_constant(Haptic::Tick, 20), Some(1));
        assert_eq!(resolve_haptic_constant(Haptic::Tick, 21), Some(4));
        assert_eq!(resolve_haptic_constant(Haptic::KeyRelease, 26), Some(1));
        assert_eq!(resolve_haptic_constant(Haptic::KeyRelease, 27), Some(8));
        assert_eq!(resolve_haptic_constant(Haptic::Confirm, 29), Some(6));
        assert_eq!(resolve_haptic_constant(Haptic::Confirm, 30), Some(16));
        assert_eq!(resolve_haptic_constant(Haptic::ToggleOn, 33), Some(6));
        assert_eq!(resolve_haptic_constant(Haptic::ToggleOn, 34), Some(21));
        assert_eq!(resolve_haptic_constant(Haptic::ToggleOff, 34), Some(22));
    }

    #[test]
    fn haptic_feedback_system_and_view_switches_respected() {
        for app in [false, true] {
            for view in [false, true] {
                for sys in [false, true] {
                    assert_eq!(haptic_feedback_allowed(app, view, sys), app && view && sys);
                }
            }
        }
    }

    #[test]
    fn host_perform_is_safe_and_app_gate_blocks() {
        set_app_enabled(false);
        assert!(!app_enabled());
        for kind in ALL_KINDS {
            perform(kind);
        }
        set_app_enabled(true);
        assert!(app_enabled());
        for kind in ALL_KINDS {
            perform(kind);
        }
    }

    #[test]
    fn jni_source_uses_two_arg_perform_and_no_ignore_flags() {
        let src = include_str!("haptics.rs");
        assert!(src.contains("jni_sig!(\"(II)Z\")"));
        assert!(!src.contains("jni_sig!(\"(I)Z\")"));
        assert!(src.contains("&[JValue::Int(code), JValue::Int(0)]"));
        let code_only = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(!code_only.contains("FLAG_IGNORE"));
        assert!(code_only.contains("isHapticFeedbackEnabled"));
        assert!(code_only.contains("haptic_feedback_enabled"));
    }
}
