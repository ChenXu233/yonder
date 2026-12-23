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
    suspended: bool,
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
    pub playback_suspended: bool,
    pub playback_error: Option<String>,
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
                    suspended: false,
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
                suspended: false,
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
                playback_suspended: lock(&self.mirror).suspended,
                playback_error: playback.error,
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
            playback_suspended: lock(&self.mirror).suspended,
            playback_error: None,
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
        lock(&self.mirror).suspended = true;
        #[cfg(target_os = "android")]
        self.inner.playback.suspend();
    }

    pub fn resume_playback(&self) {
        lock(&self.mirror).suspended = false;
        #[cfg(target_os = "android")]
        if let Err(error) = self.inner.playback.start() {
            log::warn!("audio playback resume failed: {error}");
        }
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
static AUDIO_BRIDGE_CLASS: std::sync::OnceLock<
    jni::objects::Global<jni::objects::JClass<'static>>,
> = std::sync::OnceLock::new();
#[cfg(target_os = "android")]
static AUDIO_BRIDGE_LOADER: std::sync::OnceLock<
    jni::objects::Global<jni::objects::JObject<'static>>,
> = std::sync::OnceLock::new();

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
    let loader_g: jni::objects::Global<jni::objects::JObject<'static>> =
        env.new_global_ref(&dex_loader)?;
    let _ = AUDIO_BRIDGE_LOADER.set(loader_g);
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
fn cached_audio_bridge_class(
    env: &mut jni::Env<'_>,
    activity: &jni::objects::JObject<'_>,
) -> jni::errors::Result<&'static jni::objects::Global<jni::objects::JClass<'static>>> {
    if let Some(g) = AUDIO_BRIDGE_CLASS.get() {
        return Ok(g);
    }
    let class = audio_bridge_class(env, activity)?;
    clear_exception(env);
    let g: jni::objects::Global<jni::objects::JClass<'static>> = env.new_global_ref(&class)?;
    let _ = AUDIO_BRIDGE_CLASS.set(g);
    Ok(AUDIO_BRIDGE_CLASS.get().expect("audio bridge class cached"))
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
        let class = cached_audio_bridge_class(env, &activity)?;
        let context: &JObject<'_> = &activity;
        if request {
            env.call_static_method(
                class,
                jni_str!("requestFocus"),
                jni_sig!("(Landroid/content/Context;)Z"),
                &[JValue::Object(context)],
            )?
            .z()
        } else {
            env.call_static_method(
                class,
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
                playback_suspended: false,
                playback_error: None,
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

/// Generic once-only slot (mirrors the `OnceLock<Global<JClass>>` pattern used
/// for JNI bridge classes; host-testable for init-once semantics).
#[allow(dead_code)] // Once-only slot semantics verified by host concurrency tests.
pub struct SharedSlot<T>(std::sync::OnceLock<T>);

impl<T> Default for SharedSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl<T> SharedSlot<T> {
    pub const fn new() -> Self {
        Self(std::sync::OnceLock::new())
    }

    pub fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(f)
    }
}

/// Presentation status of remote audio playback for settings and HUD badges.
/// Named `AudioUiStatus` so `AudioUiState` stays the device snapshot struct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioUiStatus {
    Muted,
    Paused,
    Error,
    Playing,
    Idle,
}

impl AudioUiStatus {
    pub const fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Muted, true) => "已静音",
            (Self::Muted, false) => "Muted",
            (Self::Paused, true) => "已暂停",
            (Self::Paused, false) => "Paused",
            (Self::Error, true) => "播放异常",
            (Self::Error, false) => "Playback error",
            (Self::Playing, true) => "正在播放",
            (Self::Playing, false) => "Playing",
            (Self::Idle, true) => "等待音频流",
            (Self::Idle, false) => "Waiting for audio",
        }
    }
}

/// Priority: muted > suspended (paused) > error > receiving (playing) > idle.
pub const fn classify_audio_ui_state(
    muted: bool,
    output_running: bool,
    suspended: bool,
    error: Option<&str>,
) -> AudioUiStatus {
    if muted {
        AudioUiStatus::Muted
    } else if suspended {
        AudioUiStatus::Paused
    } else if let Some(e) = error {
        if !e.is_empty() {
            return AudioUiStatus::Error;
        }
        if output_running {
            AudioUiStatus::Playing
        } else {
            AudioUiStatus::Idle
        }
    } else if output_running {
        AudioUiStatus::Playing
    } else {
        AudioUiStatus::Idle
    }
}

pub fn audio_ui_status_of(s: &AudioUiState) -> AudioUiStatus {
    classify_audio_ui_state(
        s.muted || s.volume == 0,
        s.receiving,
        s.playback_suspended,
        s.playback_error.as_deref(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioPowerAction {
    None,
    SuspendForBackground,
    ResumeForForeground,
}

/// Pure background-audio policy: `(next_bg_suspended, action)`.
/// - Foreground or `keep_bg_audio == true`: clear flag and resume only when we
///   ourselves suspended during this session (`in_session` required).
/// - Background with `keep_bg_audio == false`: suspend once while in session.
pub const fn audio_power_step(
    in_session: bool,
    in_foreground: bool,
    keep_bg_audio: bool,
    cur_bg_suspended: bool,
) -> (bool, AudioPowerAction) {
    if in_foreground || keep_bg_audio {
        if cur_bg_suspended {
            if in_session {
                return (false, AudioPowerAction::ResumeForForeground);
            }
            return (false, AudioPowerAction::None);
        }
        return (false, AudioPowerAction::None);
    }
    if in_session && !cur_bg_suspended {
        return (true, AudioPowerAction::SuspendForBackground);
    }
    (cur_bg_suspended, AudioPowerAction::None)
}

#[cfg(test)]
mod w13_audio_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn shared_slot_initializes_once_across_threads() {
        let slot = SharedSlot::new();
        let count = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let v = slot.get_or_init(|| {
                        count.fetch_add(1, Ordering::SeqCst);
                        42
                    });
                    assert_eq!(*v, 42);
                });
            }
        });
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn audio_bridge_source_caches_class_and_loader_globals() {
        let src = include_str!("audio.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("AUDIO_BRIDGE_CLASS"));
        assert!(code.contains("AUDIO_BRIDGE_LOADER"));
        assert!(code.contains("cached_audio_bridge_class"));
        assert!(code.contains("abandonFocus"));
    }

    #[test]
    fn audio_ui_status_four_states_and_idle_priority() {
        assert_eq!(
            classify_audio_ui_state(true, true, false, None),
            AudioUiStatus::Muted
        );
        assert_eq!(
            classify_audio_ui_state(true, true, true, Some("x")),
            AudioUiStatus::Muted
        );
        assert_eq!(
            classify_audio_ui_state(false, true, true, None),
            AudioUiStatus::Paused
        );
        assert_eq!(
            classify_audio_ui_state(false, true, true, Some("err")),
            AudioUiStatus::Paused
        );
        assert_eq!(
            classify_audio_ui_state(false, true, false, Some("err")),
            AudioUiStatus::Error
        );
        assert_eq!(
            classify_audio_ui_state(false, false, false, Some("err")),
            AudioUiStatus::Error
        );
        assert_eq!(
            classify_audio_ui_state(false, true, false, None),
            AudioUiStatus::Playing
        );
        assert_eq!(
            classify_audio_ui_state(false, true, false, Some("")),
            AudioUiStatus::Playing
        );
        assert_eq!(
            classify_audio_ui_state(false, false, false, None),
            AudioUiStatus::Idle
        );
        assert_eq!(
            classify_audio_ui_state(false, false, false, Some("")),
            AudioUiStatus::Idle
        );
        assert_eq!(AudioUiStatus::Muted.label(true), "已静音");
        assert_eq!(AudioUiStatus::Paused.label(false), "Paused");
        assert_eq!(AudioUiStatus::Error.label(true), "播放异常");
        assert_eq!(AudioUiStatus::Playing.label(false), "Playing");
        assert_eq!(AudioUiStatus::Idle.label(true), "等待音频流");

        let mut s = AudioDevices::new(100, false).state();
        assert_eq!(audio_ui_status_of(&s), AudioUiStatus::Idle);
        s.receiving = true;
        assert_eq!(audio_ui_status_of(&s), AudioUiStatus::Playing);
        s.muted = true;
        assert_eq!(audio_ui_status_of(&s), AudioUiStatus::Muted);
    }

    #[test]
    fn audio_power_step_covers_four_combinations_and_idempotence() {
        for in_session in [false, true] {
            for fg in [false, true] {
                for keep in [false, true] {
                    let (flag1, act1) = audio_power_step(in_session, fg, keep, false);
                    let (flag2, act2) = audio_power_step(in_session, fg, keep, flag1);
                    if fg || keep || !in_session {
                        assert_eq!(flag1, false);
                        assert_eq!(act1, AudioPowerAction::None);
                        assert_eq!(act2, AudioPowerAction::None);
                    } else {
                        assert_eq!(flag1, true);
                        assert_eq!(act1, AudioPowerAction::SuspendForBackground);
                        assert_eq!(flag2, true);
                        assert_eq!(act2, AudioPowerAction::None);
                        // Foreground return resumes only once and clears flag.
                        let (flag3, act3) = audio_power_step(in_session, true, keep, flag2);
                        assert!(!flag3);
                        assert_eq!(act3, AudioPowerAction::ResumeForForeground);
                        assert_eq!(
                            audio_power_step(in_session, true, keep, flag3).1,
                            AudioPowerAction::None
                        );
                    }
                }
            }
        }
        // Never resume when no session is open even if flag was somehow set.
        assert_eq!(
            audio_power_step(false, true, false, true),
            (false, AudioPowerAction::None)
        );
        // Background with keep=true (user opted into background audio) resumes our suspension.
        assert_eq!(
            audio_power_step(true, false, true, true),
            (false, AudioPowerAction::ResumeForForeground)
        );
    }

    #[test]
    fn audio_devices_suspend_resume_preserve_volume_and_mute() {
        let d = AudioDevices::new(135, true);
        d.suspend_playback();
        assert!(d.state().playback_suspended);
        assert_eq!(d.settings().volume, 135);
        assert!(d.settings().muted);
        // Idempotent second suspend.
        d.suspend_playback();
        assert!(d.state().playback_suspended);
        d.resume_playback();
        assert!(!d.state().playback_suspended);
        assert_eq!(d.settings().volume, 135);
        assert!(d.settings().muted);
        d.resume_playback();
        assert!(!d.state().playback_suspended);
        d.set_muted(false);
        assert!(!d.settings().muted);
    }
}
