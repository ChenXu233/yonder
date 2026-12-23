//! Thin Android JNI permission adapter + pure storage-return state machine.
//!
//! Root-only module (never imported by `src/ui/*`). All JNI calls run inside
//! `intent::with_activity` (WeakGlobalRef + isDestroyed/isFinishing guard) and
//! clear any Java exception on failure. Host builds never touch JNI.

use crate::permission::{MIC_PERMISSION_REQUEST_CODE, PermissionProbe};

pub const RECORD_AUDIO_PERMISSION: &str = "android.permission.RECORD_AUDIO";
pub const POST_NOTIFICATIONS_PERMISSION: &str = "android.permission.POST_NOTIFICATIONS";
pub const NOTIF_PERMISSION_REQUEST_CODE: i32 = 7002;

/// Monotonic milliseconds since first call (for `PermissionMachine` `now_ms`).
pub fn mono_ms() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

/// Pure probe constructor (also used by host tests to inject three branches).
pub const fn mic_permission_probe_with(
    granted: bool,
    rationale: bool,
    window_focused: bool,
) -> PermissionProbe {
    PermissionProbe {
        granted,
        rationale,
        window_focused,
    }
}

pub fn record_audio_probe(vm: *mut std::ffi::c_void, window_focused: bool) -> PermissionProbe {
    #[cfg(target_os = "android")]
    {
        if let Some((granted, rationale)) = crate::intent::with_activity(vm, |env, activity| {
            let res = (|| -> jni::errors::Result<(bool, bool)> {
                let granted = check_perm_in(env, activity, RECORD_AUDIO_PERMISSION)?;
                let rationale = if granted {
                    false
                } else {
                    should_show_rationale_in(env, activity, RECORD_AUDIO_PERMISSION)?
                };
                Ok((granted, rationale))
            })();
            if res.is_err() && env.exception_check() {
                env.exception_clear();
            }
            res
        }) {
            return mic_permission_probe_with(granted, rationale, window_focused);
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = vm;
    mic_permission_probe_with(false, false, window_focused)
}

pub fn request_record_audio(vm: *mut std::ffi::c_void) -> bool {
    request_permission(vm, RECORD_AUDIO_PERMISSION, MIC_PERMISSION_REQUEST_CODE)
}

/// Whether `POST_NOTIFICATIONS` is required (SDK >= 33) and NOT granted.
/// Pure probe: never launches a permission request dialog. Host returns false.
pub fn post_notifications_permission_needed(vm: *mut std::ffi::c_void) -> bool {
    #[cfg(target_os = "android")]
    {
        let res = crate::intent::with_activity(vm, |env, activity| {
            let r = (|| -> jni::errors::Result<bool> {
                if sdk_int_in(env)? < 33 {
                    return Ok(false);
                }
                Ok(!check_perm_in(
                    env,
                    activity,
                    POST_NOTIFICATIONS_PERMISSION,
                )?)
            })();
            if r.is_err() && env.exception_check() {
                env.exception_clear();
            }
            r
        });
        return res.unwrap_or(false);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = vm;
        false
    }
}

pub fn request_post_notifications(vm: *mut std::ffi::c_void) -> bool {
    #[cfg(target_os = "android")]
    {
        let granted = crate::intent::with_activity(vm, |env, activity| {
            let res = (|| -> jni::errors::Result<bool> {
                if sdk_int_in(env)? < 33 {
                    return Ok(true);
                }
                check_perm_in(env, activity, POST_NOTIFICATIONS_PERMISSION)
            })();
            if res.is_err() && env.exception_check() {
                env.exception_clear();
            }
            res
        });
        if granted == Some(true) {
            return true;
        }
        return request_permission(
            vm,
            POST_NOTIFICATIONS_PERMISSION,
            NOTIF_PERMISSION_REQUEST_CODE,
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = vm;
        false
    }
}

fn request_permission(vm: *mut std::ffi::c_void, perm: &str, code: i32) -> bool {
    #[cfg(target_os = "android")]
    {
        return crate::intent::with_activity(vm, |env, activity| {
            let res = request_perm_in(env, activity, perm, code);
            if res.is_err() && env.exception_check() {
                env.exception_clear();
            }
            res.map(|()| true)
        })
        .unwrap_or(false);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (vm, perm, code);
        false
    }
}

pub fn open_app_details_settings(vm: *mut std::ffi::c_void) -> bool {
    #[cfg(target_os = "android")]
    {
        use jni::objects::{JObject, JString, JValue};
        use jni::{jni_sig, jni_str};

        return crate::intent::with_activity(vm, |env, activity| {
            let res = (|| -> jni::errors::Result<bool> {
                let pkg_obj = env
                    .call_method(
                        activity,
                        jni_str!("getPackageName"),
                        jni_sig!("()Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                if pkg_obj.is_null() {
                    return Ok(false);
                }
                let pkg_jstr = env.cast_local::<JString>(pkg_obj)?;
                let pkg = pkg_jstr.try_to_string(env)?;
                let uri_text = env.new_string(format!("package:{pkg}"))?;
                let uri = env
                    .call_static_method(
                        jni_str!("android/net/Uri"),
                        jni_str!("parse"),
                        jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                        &[JValue::Object(&uri_text)],
                    )?
                    .l()?;
                if uri.is_null() {
                    return Ok(false);
                }
                let action_str = env.new_string("android.settings.APPLICATION_DETAILS_SETTINGS")?;
                let intent = env.new_object(
                    jni_str!("android/content/Intent"),
                    jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                    &[JValue::Object(&action_str), JValue::Object(&uri)],
                )?;
                env.call_method(
                    activity,
                    jni_str!("startActivity"),
                    jni_sig!("(Landroid/content/Intent;)V"),
                    &[JValue::Object(&intent)],
                )?;
                let _ = JObject::null();
                Ok(true)
            })();
            if res.is_err() && env.exception_check() {
                env.exception_clear();
            }
            res
        })
        .unwrap_or(false);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = vm;
        false
    }
}

#[cfg(target_os = "android")]
fn sdk_int_in(env: &mut jni::Env<'_>) -> jni::errors::Result<i32> {
    env.get_static_field(
        jni::jni_str!("android/os/Build$VERSION"),
        jni::jni_str!("SDK_INT"),
        jni::jni_sig!("I"),
    )?
    .i()
}

#[cfg(target_os = "android")]
fn check_perm_in(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
    perm: &str,
) -> jni::errors::Result<bool> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};
    let perm_s = env.new_string(perm)?;
    let perm_obj: &JObject<'_> = &perm_s;
    Ok(env
        .call_method(
            activity,
            jni_str!("checkSelfPermission"),
            jni_sig!("(Ljava/lang/String;)I"),
            &[JValue::Object(perm_obj)],
        )?
        .i()?
        == 0)
}

#[cfg(target_os = "android")]
fn should_show_rationale_in(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
    perm: &str,
) -> jni::errors::Result<bool> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};
    let perm_s = env.new_string(perm)?;
    let perm_obj: &JObject<'_> = &perm_s;
    env.call_method(
        activity,
        jni_str!("shouldShowRequestPermissionRationale"),
        jni_sig!("(Ljava/lang/String;)Z"),
        &[JValue::Object(perm_obj)],
    )?
    .z()
}

#[cfg(target_os = "android")]
fn request_perm_in(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
    perm: &str,
    code: i32,
) -> jni::errors::Result<()> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};
    let perm_s = env.new_string(perm)?;
    let perm_obj: &JObject<'_> = &perm_s;
    let array = env.new_object_array(1, jni_str!("java/lang/String"), JObject::null())?;
    array.set_element(env, 0, perm_obj)?;
    let array_obj: &JObject<'_> = &array;
    env.call_method(
        activity,
        jni_str!("requestPermissions"),
        jni_sig!("([Ljava/lang/String;I)V"),
        &[JValue::Object(array_obj), JValue::Int(code)],
    )?;
    Ok(())
}

// ---------------- Storage permission return state machine (pure) ----------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageReturnEvent {
    None,
    Granted,
    StillDeniedReturned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageReturnInput {
    pub pending: bool,
    pub granted: bool,
    pub window_focused: bool,
    pub saw_unfocused: bool,
    pub elapsed_ms: i64,
}

/// Pure transition for `MANAGE_EXTERNAL_STORAGE` settings round-trip.
/// - `!pending` -> stays false, no event.
/// - `granted` -> immediately clears pending and emits `Granted` (regardless of focus).
/// - While pending and unfocused -> marks `saw_unfocused`, stays pending (no fake done).
/// - Back to `window_focused` after observing settings page (`saw_unfocused`) OR after
///   `1500ms` grace when activity never lost focus -> stops pending and emits
///   `StillDeniedReturned` once (caller swaps persistent Info for Warning + settings action).
pub fn storage_return_step(input: StorageReturnInput) -> (bool, bool, StorageReturnEvent) {
    if !input.pending {
        return (false, input.saw_unfocused, StorageReturnEvent::None);
    }
    if input.granted {
        return (false, false, StorageReturnEvent::Granted);
    }
    let saw = input.saw_unfocused || !input.window_focused;
    if input.window_focused && (input.saw_unfocused || input.elapsed_ms >= 1_500) {
        return (false, saw, StorageReturnEvent::StillDeniedReturned);
    }
    (true, saw, StorageReturnEvent::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_return_pure_transitions() {
        // Already pending granted wins even before focus returns.
        let (p, saw, ev) = storage_return_step(StorageReturnInput {
            pending: true,
            granted: true,
            window_focused: false,
            saw_unfocused: true,
            elapsed_ms: 50,
        });
        assert!(!p && !saw && ev == StorageReturnEvent::Granted);

        // Unfocused while settings open: stays pending.
        let (p, saw, ev) = storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: false,
            saw_unfocused: false,
            elapsed_ms: 200,
        });
        assert!(p && saw && ev == StorageReturnEvent::None);

        // Returned focused without granting after seeing unfocused: one-shot warning event.
        let (p, _, ev) = storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: true,
            saw_unfocused: true,
            elapsed_ms: 400,
        });
        assert!(!p && ev == StorageReturnEvent::StillDeniedReturned);

        // Never saw unfocused: grace 1500ms prevents immediate false denial on click frame.
        let (p, _, ev) = storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: true,
            saw_unfocused: false,
            elapsed_ms: 100,
        });
        assert!(p && ev == StorageReturnEvent::None);
        let (p, _, ev) = storage_return_step(StorageReturnInput {
            pending: true,
            granted: false,
            window_focused: true,
            saw_unfocused: false,
            elapsed_ms: 1_500,
        });
        assert!(!p && ev == StorageReturnEvent::StillDeniedReturned);
    }

    #[test]
    fn host_probe_injection_and_jni_stubs_are_safe() {
        let p = mic_permission_probe_with(true, false, true);
        assert!(p.granted && !p.rationale && p.window_focused);
        let mut m = crate::permission::PermissionMachine::new();
        let _ = m.on_enable_click(0, p, crate::permission::MicCapGate::Ready);
        assert_eq!(m.phase, crate::permission::PermPhase::Granted);

        assert!(!request_record_audio(std::ptr::null_mut()));
        assert!(!open_app_details_settings(std::ptr::null_mut()));
        let rp = record_audio_probe(std::ptr::null_mut(), true);
        assert!(!rp.granted && rp.window_focused);
        let _ = NOTIF_PERMISSION_REQUEST_CODE;
    }
}
