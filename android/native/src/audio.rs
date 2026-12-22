//! Audio endpoints and device controls for Android (owned by audio workstream).
//!
//! On Android wraps `farwing-audio`'s playback and microphone devices so they
//! can be handed to `StreamControlHandle` as `endpoints::Playback` and
//! `endpoints::Microphone`. On other hosts (for `host-preview` builds) the
//! endpoints are `NoDevice` and volume/mute/cinema live in a local mirror.
//!
//! Hardware is not opened by `new`: playback starts when the shared session
//! (or `Playback::add_voice` for host microphone) starts it, and microphone
//! capture only starts after permission, policy and host confirmation.

use farwing_client_core::features::stream_control::controller::handle::{
    StreamControlHandle, endpoints,
};
use farwing_client_core::media::audio::{AudioSettings, MAX_VOLUME};
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(target_os = "android")]
const RECORD_AUDIO_PERMISSION: &str = "android.permission.RECORD_AUDIO";
#[cfg(target_os = "android")]
const RECORD_AUDIO_REQUEST_CODE: i32 = 7001;

/// Local mirror of volume, mute and cinema mode so UI state is identical on
/// host-preview and Android even before a session is open.
#[derive(Clone, Copy, Debug)]
struct AudioMirror {
    settings: AudioSettings,
    cinema: bool,
}

#[cfg(target_os = "android")]
#[derive(Clone)]
struct AndroidAudioInner {
    playback: farwing_audio::playback::AudioPlayback,
    microphone: farwing_audio::microphone::Microphone,
}

/// Cloneable handles to the phone's audio endpoints and volume/mute controls.
///
/// Clones share the same mirror and (on Android) the same underlying audio
/// devices, so the UI and `ControlEndpoints` each hold their own handle.
#[derive(Clone)]
pub struct AudioDevices {
    mirror: Arc<Mutex<AudioMirror>>,
    #[cfg(target_os = "android")]
    inner: AndroidAudioInner,
}

/// Snapshot of the audio state shown on the Android settings / HUD controls.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioUiState {
    pub volume: u8,
    pub muted: bool,
    pub receiving: bool,
    pub mic_enabled: bool,
    pub mic_capturing: bool,
    pub mic_pending: bool,
    pub mic_remote_active: bool,
    /// Whether the session negotiated a microphone encoding for uplink.
    pub mic_configured: bool,
    pub mic_device: String,
    pub mic_error: Option<String>,
    pub mic_level: f32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl AudioDevices {
    /// Create fresh devices with `volume` (clamped to `MAX_VOLUME`) and `muted`.
    /// Does not open audio hardware.
    pub fn new(volume: u8, muted: bool) -> Self {
        let settings = AudioSettings {
            volume: volume.min(MAX_VOLUME),
            muted,
        };
        #[cfg(target_os = "android")]
        {
            let playback = farwing_audio::playback::AudioPlayback::new();
            playback.set_settings(settings);
            return Self {
                mirror: Arc::new(Mutex::new(AudioMirror {
                    settings,
                    cinema: false,
                })),
                inner: AndroidAudioInner {
                    playback,
                    microphone: farwing_audio::microphone::Microphone::new(),
                },
            };
        }
        #[cfg(not(target_os = "android"))]
        Self {
            mirror: Arc::new(Mutex::new(AudioMirror {
                settings,
                cinema: false,
            })),
        }
    }

    /// Playback endpoint for `ControlEndpoints::audio`.
    pub fn playback_endpoint(&self) -> Arc<dyn endpoints::Playback> {
        #[cfg(target_os = "android")]
        {
            Arc::new(self.inner.playback.clone())
        }
        #[cfg(not(target_os = "android"))]
        {
            Arc::new(endpoints::NoDevice)
        }
    }

    /// Microphone endpoint for `ControlEndpoints::microphone`.
    pub fn microphone_endpoint(&self) -> Arc<dyn endpoints::Microphone> {
        #[cfg(target_os = "android")]
        {
            Arc::new(self.inner.microphone.clone())
        }
        #[cfg(not(target_os = "android"))]
        {
            Arc::new(endpoints::NoDevice)
        }
    }

    /// Current output volume (0..=200) and mute flag.
    pub fn settings(&self) -> AudioSettings {
        #[cfg(target_os = "android")]
        {
            // `StreamControlHandle::new` / `restore_preferences` may write
            // settings directly through `Playback::set_settings`; keep the
            // mirror in step with the playback device.
            let settings = self.inner.playback.settings();
            lock(&self.mirror).settings = settings;
            settings
        }
        #[cfg(not(target_os = "android"))]
        {
            lock(&self.mirror).settings
        }
    }

    /// Set output volume, clamped to `0..=MAX_VOLUME`.
    pub fn set_volume(&self, volume: u8) {
        let settings = {
            let mut mirror = lock(&self.mirror);
            mirror.settings.volume = volume.min(MAX_VOLUME);
            mirror.settings
        };
        #[cfg(target_os = "android")]
        self.inner.playback.set_settings(settings);
        #[cfg(not(target_os = "android"))]
        let _ = settings;
    }

    /// Mute or unmute remote sound output.
    pub fn set_muted(&self, muted: bool) {
        let settings = {
            let mut mirror = lock(&self.mirror);
            mirror.settings.muted = muted;
            mirror.settings
        };
        #[cfg(target_os = "android")]
        self.inner.playback.set_settings(settings);
        #[cfg(not(target_os = "android"))]
        let _ = settings;
    }

    /// Toggle cinema mode (extra playout buffering for A/V sync).
    pub fn set_cinema(&self, cinema: bool) {
        lock(&self.mirror).cinema = cinema;
        #[cfg(target_os = "android")]
        self.inner.playback.set_cinema(cinema);
    }

    /// Current audio state for the UI.
    pub fn state(&self) -> AudioUiState {
        let settings = self.settings();
        #[cfg(target_os = "android")]
        {
            let playback = self.inner.playback.snapshot();
            let mic = self.inner.microphone.snapshot();
            return AudioUiState {
                volume: settings.volume,
                muted: settings.muted,
                receiving: playback.receiving,
                mic_enabled: mic.enabled,
                mic_capturing: mic.capturing,
                mic_pending: mic.pending,
                mic_remote_active: mic.remote_active,
                mic_configured: self.inner.microphone.configured(),
                mic_device: mic.device,
                mic_error: mic.error,
                mic_level: mic.level,
            };
        }
        #[cfg(not(target_os = "android"))]
        AudioUiState {
            volume: settings.volume,
            muted: settings.muted,
            receiving: false,
            mic_enabled: false,
            mic_capturing: false,
            mic_pending: false,
            mic_remote_active: false,
            mic_configured: false,
            mic_device: String::new(),
            mic_error: None,
            mic_level: 0.0,
        }
    }

    /// Request Android media audio focus through `AudioBridge`. No-op off
    /// Android or when the JVM / Activity pointers are not installed.
    pub fn focus_audio(&self) {
        #[cfg(target_os = "android")]
        call_audio_bridge(true);
    }

    /// Abandon Android media audio focus only. Does not suspend playback;
    /// pair with [`Self::suspend_playback`] on lifecycle pause if desired.
    pub fn release_audio(&self) {
        #[cfg(target_os = "android")]
        call_audio_bridge(false);
    }

    /// Stop making sound audible without closing the playback worker.
    pub fn suspend_playback(&self) {
        #[cfg(target_os = "android")]
        self.inner.playback.suspend();
    }

    /// Ask the host to start or stop sending its microphone (`audio_1`).
    /// Host microphone packets are routed into `Playback::add_voice` by the
    /// shared `PlaybackOutput`.
    pub fn set_listening(&self, handle: &StreamControlHandle, enabled: bool) -> Result<(), String> {
        handle.set_listening(enabled).map_err(|e| format!("{e:#}"))
    }

    /// Enable or disable sending this phone's microphone to the host.
    ///
    /// On Android, enabling first verifies `RECORD_AUDIO` and asks the system
    /// to show the permission dialog when it is not granted yet. Turning the
    /// microphone off never requires permission so a live uplink can always
    /// be stopped locally.
    pub fn set_microphone(
        &self,
        handle: &StreamControlHandle,
        enabled: bool,
    ) -> Result<(), String> {
        #[cfg(target_os = "android")]
        if enabled {
            ensure_record_permission()?;
            if !handle.microphone_available() {
                return Err("被控端未开放麦克风接收能力或当前会话不支持".to_string());
            }
        }
        handle
            .set_microphone_enabled(enabled)
            .map_err(|e| format!("{e:#}"))
    }
}

/// Load `cool.cnb.yonder.AudioBridge` from whichever class loader owns it.
///
/// Native threads attached to the JVM only see the system class loader, and
/// cargo-apk may not package a `classes.dex` in the APK. First try the
/// Activity's class loader (covers an APK-packaged dex); fall back to the
/// `classes.dex` compiled into this native library by `build.rs` through
/// `InMemoryDexClassLoader`, the same way `editor.rs` loads `RemoteEditor`.
#[cfg(target_os = "android")]
fn audio_bridge_class<'local>(
    env: &mut jni::Env<'local>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<jni::objects::JClass<'local>> {
    use jni::objects::{JClass, JValue};
    use jni::{jni_sig, jni_str};

    let name = env.new_string(concat!(env!("ANDROID_PACKAGE"), ".AudioBridge"))?;
    let loader = env.call_method(
        activity,
        jni_str!("getClassLoader"),
        jni_sig!("()Ljava/lang/ClassLoader;"),
        &[] as &[JValue],
    );
    match loader {
        Ok(value) => {
            if let Ok(loader_obj) = value.l() {
                if !loader_obj.is_null() {
                    let found = env.call_method(
                        &loader_obj,
                        jni_str!("loadClass"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                        &[JValue::Object(&name)],
                    );
                    if let Ok(found_value) = found {
                        if let Ok(class_obj) = found_value.l() {
                            if !class_obj.is_null() {
                                if let Ok(class) = env.cast_local::<JClass>(class_obj) {
                                    return Ok(class);
                                }
                            }
                        }
                    }
                }
            }
        }
        Err(_) => {}
    }
    clear_exception(env);

    let dex =
        env.byte_array_from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/classes.dex")))?;
    let buffer = env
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
            &[] as &[JValue],
        )?
        .l()?;
    let dex_loader = env.new_object(
        jni_str!("dalvik/system/InMemoryDexClassLoader"),
        jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
        &[JValue::Object(&buffer), JValue::Object(&parent)],
    )?;
    let class = env
        .call_method(
            &dex_loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(&name)],
        )?
        .l()?;
    env.cast_local::<JClass>(class)
}

#[cfg(target_os = "android")]
fn clear_exception(env: &mut jni::Env<'_>) {
    if env.exception_check() {
        env.exception_clear();
    }
}

/// Call `AudioBridge.requestFocus` or `AudioBridge.abandonFocus` with the
/// Activity as `Context`. Never panics; logs and clears JNI failures.
#[cfg(target_os = "android")]
fn call_audio_bridge(request: bool) {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    let native = crate::intent::installed();
    let vm_ptr = native.vm.cast::<jni::sys::JavaVM>();
    let activity_ptr = native.activity.cast::<jni::sys::_jobject>();
    if vm_ptr.is_null() || activity_ptr.is_null() {
        return;
    }
    // SAFETY: both pointers come from AndroidApp via `intent::install` and
    // stay valid for the life of the process; neither is null.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ptr) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        // SAFETY: borrowed global reference owned by NativeActivity; only
        // borrowed, never deleted here.
        let activity = unsafe { JObject::from_raw(env, activity_ptr) };
        if activity.is_null() {
            return Ok(false);
        }
        let class = audio_bridge_class(env, &activity)?;
        let context: &JObject<'_> = &activity;
        if request {
            env.call_static_method(
                &class,
                jni_str!("requestFocus"),
                jni_sig!("(Landroid/content/Context;)Z"),
                &[JValue::Object(context)],
            )?
            .z()
        } else {
            env.call_static_method(
                &class,
                jni_str!("abandonFocus"),
                jni_sig!("(Landroid/content/Context;)V"),
                &[JValue::Object(context)],
            )?;
            Ok(true)
        }
    });
    match result {
        Ok(true) => {}
        Ok(false) => {
            if request {
                log::debug!("AudioBridge.requestFocus was not granted");
            }
        }
        Err(error) => {
            log::warn!("AudioBridge JNI call failed: {error}");
            let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                clear_exception(env);
                Ok(())
            });
        }
    }
}

/// Check `RECORD_AUDIO` on the Activity; if denied, launch the runtime
/// permission dialog (request code 7001) and tell the user to tap again.
#[cfg(target_os = "android")]
fn ensure_record_permission() -> Result<(), String> {
    use jni::objects::{JObject, JValue};
    use jni::{jni_sig, jni_str};

    let native = crate::intent::installed();
    let vm_ptr = native.vm.cast::<jni::sys::JavaVM>();
    let activity_ptr = native.activity.cast::<jni::sys::_jobject>();
    if vm_ptr.is_null() || activity_ptr.is_null() {
        return Err("无法访问 Android Activity，无法检查录音权限".to_string());
    }
    // SAFETY: borrowed pointers from `intent::install`, both non-null.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ptr) };
    let outcome = vm.attach_current_thread(|env| -> jni::errors::Result<Result<(), String>> {
        // SAFETY: borrowed global Activity reference; not owned by this call.
        let activity = unsafe { JObject::from_raw(env, activity_ptr) };
        if activity.is_null() {
            return Ok(Err(
                "无法访问 Android Activity，无法检查录音权限".to_string()
            ));
        }
        let perm = env.new_string(RECORD_AUDIO_PERMISSION)?;
        let perm_obj: &JObject<'_> = &perm;
        // PackageManager.PERMISSION_GRANTED == 0.
        let granted = env
            .call_method(
                &activity,
                jni_str!("checkSelfPermission"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(perm_obj)],
            )?
            .i()?
            == 0;
        if granted {
            return Ok(Ok(()));
        }

        let array = env.new_object_array(1, jni_str!("java/lang/String"), JObject::null())?;
        array.set_element(env, 0, perm_obj)?;
        let array_obj: &JObject<'_> = &array;
        env.call_method(
            &activity,
            jni_str!("requestPermissions"),
            jni_sig!("([Ljava/lang/String;I)V"),
            &[
                JValue::Object(array_obj),
                JValue::Int(RECORD_AUDIO_REQUEST_CODE),
            ],
        )?;
        Ok(Err("已请求录音权限，请在系统弹窗允许后再点一次".to_string()))
    });
    match outcome {
        Ok(inner) => inner,
        Err(error) => {
            log::warn!("RECORD_AUDIO permission check/request failed: {error}");
            let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
                clear_exception(env);
                Ok(())
            });
            Err("录音权限检查失败，请在系统设置中允许录音权限".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_applies_initial_volume_and_mute_without_opening_hardware() {
        let audio = AudioDevices::new(80, true);
        let settings = audio.settings();
        assert_eq!(settings.volume, 80);
        assert!(settings.muted);

        let clamped = AudioDevices::new(250, false);
        assert_eq!(clamped.settings().volume, MAX_VOLUME);
        assert!(!clamped.settings().muted);
        assert!(!clamped.state().receiving);
    }

    #[test]
    fn set_volume_clamps_to_max_volume_and_preserves_mute() {
        let audio = AudioDevices::new(100, true);
        audio.set_volume(0);
        assert_eq!(audio.settings().volume, 0);
        assert!(audio.settings().muted);

        audio.set_volume(200);
        assert_eq!(audio.settings().volume, 200);

        audio.set_volume(201);
        assert_eq!(audio.settings().volume, MAX_VOLUME);

        audio.set_volume(u8::MAX);
        assert_eq!(audio.settings().volume, MAX_VOLUME);

        audio.set_volume(42);
        assert_eq!(audio.settings().volume, 42);
        assert!(audio.settings().muted);
    }

    #[test]
    fn set_muted_toggles_and_preserves_volume() {
        let audio = AudioDevices::new(135, false);
        audio.set_muted(true);
        assert_eq!(audio.settings().volume, 135);
        assert!(audio.settings().muted);
        audio.set_muted(false);
        assert_eq!(audio.settings().volume, 135);
        assert!(!audio.settings().muted);
    }

    #[test]
    fn clones_share_mirror_and_endpoints_are_constructible() {
        let audio = AudioDevices::new(90, false);
        let cloned = audio.clone();
        cloned.set_volume(150);
        cloned.set_muted(true);
        assert_eq!(audio.settings().volume, 150);
        assert!(audio.settings().muted);

        // The exact endpoint getters `rtc.rs` puts into `ControlEndpoints`.
        let playback = audio.playback_endpoint();
        let microphone = audio.microphone_endpoint();
        #[cfg(not(target_os = "android"))]
        {
            assert!(!playback.receiving());
            assert!(!microphone.configured());
        }
    }

    #[test]
    fn audio_ui_state_maps_device_fields() {
        let audio = AudioDevices::new(110, false);
        let state = audio.state();
        assert_eq!(
            state,
            AudioUiState {
                volume: 110,
                muted: false,
                receiving: false,
                mic_enabled: false,
                mic_capturing: false,
                mic_pending: false,
                mic_remote_active: false,
                mic_configured: false,
                mic_device: String::new(),
                mic_error: None,
                mic_level: 0.0,
            }
        );

        audio.set_volume(60);
        audio.set_muted(true);
        let updated = audio.state();
        assert_eq!(updated.volume, 60);
        assert!(updated.muted);
        assert_ne!(updated, state);
        let cloned = updated.clone();
        assert_eq!(cloned, updated);
        assert!(!format!("{updated:?}").is_empty());
    }

    #[test]
    fn non_audio_session_controls_are_safe_noops_before_start() {
        let audio = AudioDevices::new(100, false);
        audio.set_cinema(true);
        assert!(lock(&audio.mirror).cinema);
        audio.set_cinema(false);
        assert!(!lock(&audio.mirror).cinema);

        audio.focus_audio();
        audio.release_audio();
        audio.suspend_playback();
        assert_eq!(audio.settings().volume, 100);
        assert!(!audio.state().receiving);
    }
}
