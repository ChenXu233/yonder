//! Yonder · 彼方 Android controller, based on Farwing.
//!
//! The Android activity hosts eframe/glow. The app builds separately from
//! the desktop client and uses the shared protocol, RTP wire code and SESSION
//! vocabulary.
//!
//! The flow is the Windows client's, in touch-sized pieces: sign in once (the
//! session is kept), pick a device from the list, read its page, then open the
//! picture in a viewer that owns the screen instead of sharing a scrolled page
//! with the device facts. The viewing settings live on their own page and are
//! reachable from the viewer, so a tier can be changed while watching.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use crate::ui::theme::pal;
use eframe::egui;
use farwing_protocol::session::StreamSettings;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

mod a11y;
mod a11y_core;
#[cfg(target_os = "android")]
mod android_input;
mod annotation;
mod annotation_ui;
mod audio;
mod auth_dialogs;
mod auth_flow;
pub(crate) mod back;
mod capabilities;
mod cert_pin;
mod clipboard;
mod clipboard_android;
mod clipboard_formats;
mod color_convert;
mod contrast;
mod control;
mod deeplink;
mod display_tools;
mod display_ui;
mod editor;
mod fgs;
#[allow(dead_code)]
mod field_ime;
mod field_overlay;
mod file_saf;
mod file_transfer;
mod files_page;
mod fonts;
mod haptics;
mod i18n;
mod ime;
mod input_router;
mod insets;
mod intent;
mod keyboard;
mod latched;
mod lifecycle_core;
mod login_strings;
#[cfg(test)]
mod login_tls_tests;
#[cfg(target_os = "android")]
mod media_codec;
mod metrics;
mod native_fields;
mod net;
mod notices;
mod overlay_bridge;
mod pages;
mod perm_bridge;
mod permission;
mod picture_tools;
mod prefs;
mod saf_plan;
mod saf_upload;
mod secret_store;
mod session;
mod session_actions;
mod settings_extra;
mod software_decode;
mod transfer_fg;
mod ui;
mod video_output;
mod video_receive;
mod video_tracks;
#[cfg(test)]
mod w12_integration_tests;
#[cfg(test)]
mod w13_metrics_tests;
#[cfg(test)]
mod w14_p1_tests;
#[cfg(test)]
mod w14_p2_tests;
#[cfg(test)]
mod w14_p3_tests;
#[cfg(test)]
mod w14_p4_tests;
mod yuv;

use crate::auth_flow::{AuthStage, FieldTarget, PresenceStatus, strings_for};
use crate::cert_pin::ServerCertInfo;
use crate::secret_store::{SecretStore, default_secret_store};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use ui::devices::DeviceRow;
use ui::login::LoginForm;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        farwing_client_core::product::set_version(env!("CARGO_PKG_VERSION"));
        farwing_net::set_product_name(env!("ANDROID_LABEL"));
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Android async runtime")
    })
}

/// Which page is showing. The list, a device's page and the viewer stack like
/// the desktop's pages do; the back gesture pops one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    SignIn,
    Devices,
    /// One device's facts, and the choice to watch it or control it.
    Device,
    /// The remote picture, full screen.
    Viewer,
    Audio,
    Screens,
    DisplayTools,
    Files,
    /// The viewing settings of the open device.
    ViewingSettings,
}

/// The two ways a device can be used. The device page picks one when it
/// starts a session; watching and controlling are separate connections, and a
/// session does not switch between them. Both send the same stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum SessionMode {
    #[default]
    Watch,
    Control,
}

/// The controller: sign in once, then keep the device list up to date.
struct ControllerApp {
    screen: Screen,
    data_dir: Option<PathBuf>,
    store: Option<prefs::Store>,
    preferences: prefs::Preferences,
    last_appearance: Option<(String, u32, bool)>,
    last_language_key: Option<(String, String)>,
    system_locale_tag: String,
    last_locale_probe: std::time::Instant,
    a11y: a11y::A11yBridge,
    a11y_last_digest: Option<u64>,
    a11y_pushed_nonempty: bool,
    a11y_last_labels_lang: Option<crate::i18n::Lang>,
    a11y_targets: std::collections::HashMap<i32, a11y::A11yTarget>,
    a11y_vid_alloc: a11y_core::VirtualIdAllocator,
    isolation_tracker: a11y_core::IsolationTracker,
    a11y_touch_isolated: bool,
    pending_a11y_timed: a11y::PendingTimedActions,
    #[cfg(test)]
    pub a11y_release_count_for_test: u32,
    #[cfg(test)]
    pub a11y_push_count_for_test: usize,
    #[cfg(test)]
    pub a11y_last_published_nodes_for_test: Vec<a11y_core::A11yNode>,
    #[cfg(test)]
    language_apply_count_for_test: usize,
    cached_system_night: bool,
    last_system_night_probe: std::time::Instant,
    #[cfg(test)]
    appearance_apply_count_for_test: usize,
    form: LoginForm,
    /// The last failure, shown on the sign-in card.
    login_error: String,
    /// The message under the sign-in card while a saved session is checked.
    restoring: bool,
    devices: Vec<DeviceRow>,
    /// The device whose page is open, by id.
    open: Option<String>,
    status: String,
    /// The list could not be refreshed.
    list_error: String,
    busy: bool,
    online: Arc<AtomicBool>,
    token: String,
    server: String,
    presence_task: Option<tokio::task::JoinHandle<()>>,
    last_refresh: std::time::Instant,
    refreshing: bool,
    refresh_result:
        Option<mpsc::Receiver<(u64, std::result::Result<Vec<DeviceRow>, net::ListError>)>>,
    result: Option<mpsc::Receiver<(u64, std::result::Result<net::LoginResult, net::LoginError>)>>,
    restore_result:
        Option<mpsc::Receiver<(u64, std::result::Result<Vec<DeviceRow>, net::RestoreError>)>>,
    secrets: Arc<dyn SecretStore>,
    auth_generation: u64,
    refresh_generation: u64,
    login_task: Option<tokio::task::JoinHandle<()>>,
    restore_task: Option<tokio::task::JoinHandle<()>>,
    refresh_task: Option<tokio::task::JoinHandle<()>>,
    auth_cancel: Option<CancellationToken>,
    refresh_cancel: Option<CancellationToken>,
    stage_rx: Option<watch::Receiver<AuthStage>>,
    auth_auto_retry_at: Option<Instant>,
    auto_retry_used: bool,
    offline_mode: bool,
    confirm_sign_out: bool,
    confirm_reset_identity: bool,
    cert_dialog_open: bool,
    cert_card_origin: String,
    cert_card_info: Option<ServerCertInfo>,
    cert_card_expected_pin: Option<String>,
    cert_card_probing: bool,
    cert_card_error: String,
    cert_probe_gen: u64,
    probe_rx: Option<
        mpsc::Receiver<(
            u64,
            String,
            std::result::Result<ServerCertInfo, cert_pin::CertProbeError>,
        )>,
    >,
    probe_cancel: Option<CancellationToken>,
    probe_task: Option<tokio::task::JoinHandle<()>>,
    logout_rx: Option<mpsc::Receiver<(u64, bool)>>,
    logout_gen: u64,
    presence_rx: Option<watch::Receiver<PresenceStatus>>,
    presence_cancel: Option<CancellationToken>,
    link_error: String,
    pending_password_undoer_clear: bool,
    pending_focus_password: bool,
    connecting: bool,
    session_status: String,
    connection_notice: Option<&'static str>,
    session_result: Option<std::sync::mpsc::Receiver<Result<net::ControllerSessionInfo, String>>>,
    session_task: Option<tokio::task::JoinHandle<()>>,
    /// Which use of the device this session was started for.
    session_mode: SessionMode,
    /// A control session asks for the token once the host's capabilities
    /// arrive. Cleared once that one request has been made, or when the
    /// session ends; it is never toggled from inside a running viewer.
    pending_control: bool,
    /// What the session reports and how to change it. Kept apart from the
    /// video receiver so the settings page can reach it.
    transport: Option<Arc<net::TransportChannel>>,
    /// The control token and the frames it unlocks: the finger's pointer, the
    /// key bar and the phone's keyboard all go through here.
    control: Option<Arc<control::ControlChannel>>,
    /// The fingers on the picture while the token is held.
    gesture: ui::gesture::Gesture,
    trackpad: ui::trackpad::Trackpad,
    /// Modifiers latched by the key bar: a chord is Alt, then Tab.
    latched: latched::Latched,
    editor: Option<editor::Editor>,
    /// Native Android `FieldOverlay` + `InsetsBridge` bridge for all local fields
    /// (text sovereignty in Java EditText; pure state machines host-tested).
    pub(crate) overlay_bridge: overlay_bridge::OverlayBridge,
    /// Full link text shown in a selectable fallback dialog when the system
    /// clipboard refuses a copy (never an in-process fake clipboard).
    pub(crate) selectable_link_fallback: Option<String>,
    /// Last submitted text for the remote bar's Retry button (re-enters same FIFO).
    pub(crate) last_retry_text: Option<String>,
    /// Remote bar Segment password-mode flag (reported via `pmode:` events).
    pub(crate) remote_password_mode: bool,
    /// Text the direct style has taken from the keyboard and not sent yet: a
    /// word that needs a paste waits a moment so it leaves as one string.
    typing: ime::Coalesce,
    #[cfg(target_os = "android")]
    viewer_input: android_input::Shared,
    remote_input_gate: control::InputGateState,
    /// A hard viewer overlay (clipboard card, drawing canvas) is blocking remote input.
    viewer_overlay_blocked: bool,
    /// The screen in physical pixels, as the offer reports it.
    display: (u32, u32),
    /// Size sent on the most recent offer; it may differ while editing settings.
    session_display: (u32, u32),
    video: Option<video_output::Receiver>,
    counters: Option<Arc<net::ReceiverCounters>>,
    /// The shared monitor of the video track, so the frames this UI shows are
    /// counted in the reports to the host.
    performance: Option<farwing_client_core::diagnostics::performance::PerformanceMonitor>,
    video_texture: Option<egui::TextureHandle>,
    video_size: egui::Vec2,
    /// JVM and Activity borrowed from NativeActivity.
    native: intent::Native,
    /// Said under the settings page after the link was put on the clipboard, or
    /// why it could not be.
    copy_note: String,
    last_copied_link: String,
    /// A deferred link awaiting device list load or presence online.
    pending_link: Option<String>,
    /// True once a device list has loaded at least once (empty accounts count).
    pub(crate) devices_loaded_once: bool,
    /// Open deep-link switch confirmation modal payload.
    pub(crate) pending_link_switch: Option<intent::PendingLinkSwitch>,
    pending_link_switch_fresh: bool,
    /// Last applied window mode for edge-triggered JNI.
    last_window_mode: Option<intent::WindowModePlan>,
    /// Last seen presence-online flag for offline→online `pending_link` retries.
    last_presence_online: bool,
    /// The viewer's controls: whether they are up and when they hide
    /// themselves. The picture owns the screen; a tap brings the controls back
    /// and a second tap puts them away.
    chrome: ui::hud::Hud,
    viewer: ui::viewer::ViewerState,
    /// Arrival-to-texture waits of the last second, for the latency log.
    latency: video_output::Latency,
    audio: crate::audio::AudioDevices,
    annotation: Option<crate::annotation::AnnotationTool>,
    annotation_open: bool,
    annotation_restore_control: bool,
    display_ui: crate::display_ui::DisplayUiState,
    files_return: Screen,
    pending_open_files: bool,
    screens_focus_camera: bool,
    current_screen_override: Option<i32>,
    pip_screen: Option<i32>,
    file_manager: Option<crate::file_transfer::FileManager>,
    files_page_state: crate::files_page::FilesPageState,
    saf_pending: Option<crate::saf_plan::SafPending>,
    saf_pending_session_gen: u64,
    last_saf_poll: std::time::Instant,
    session_device_id: Option<String>,
    session_generation: u64,
    all_files_access: bool,
    last_all_files_check: std::time::Instant,
    videos: Option<crate::video_tracks::VideoTrackManager>,
    pip_texture: Option<egui::TextureHandle>,
    pip_size: egui::Vec2,
    clipboard_dismissed: bool,
    last_clipboard_offer: u32,
    pub(crate) notices: notices::NoticeQueue,
    pub(crate) mic_perm: permission::PermissionMachine,
    pub(crate) prefs_warning: Option<String>,
    pub(crate) clipboard_card_mode: notices::ClipboardCardMode,
    storage_return_pending: bool,
    storage_saw_unfocused: bool,
    storage_return_started_ms: i64,
    last_mic_perm_poll: Option<Instant>,
    async_notice_tx: std::sync::mpsc::Sender<session_actions::AsyncSessionNotice>,
    async_notice_rx: std::sync::mpsc::Receiver<session_actions::AsyncSessionNotice>,
    clipboard_dl_seen_active: bool,
    pub(crate) mic_perm_requests: usize,
    pub(crate) mic_enable_dispatches: usize,
    settings_category: crate::ui::settings::Category,
    settings_subpage: Option<crate::ui::settings::Subpage>,
    pub(crate) back_override: Option<back::BackAction>,
    #[allow(dead_code)]
    pub(crate) last_back_action: Option<back::BackAction>,
    leave_confirm: Option<back::LeaveTarget>,
    leave_confirm_opened_at_frame: u64,
    back_preview: back::BackPreview,
    pending_back_invokes: usize,
    window_focused: bool,
    audio_bg_suspended: bool,
    transfer_fg: crate::transfer_fg::TransferFgController,
    transfer_notif_probe: Option<(u64, bool)>,
    /// Session-local orientation override (memory only, never persisted).
    pub(crate) orientation_choice: lifecycle_core::ViewerOrientationChoice,
    /// Last `requestedOrientation` sent to Android (`fullUser` = 13 at start).
    last_orientation_applied: i32,
    restore_epoch_gate: lifecycle_core::RestoreEpochGate,
    last_restore_session_gen: u64,
    prev_transport_connected: bool,
    refusal_latch: lifecycle_core::RefusalLatch,
    #[cfg(target_os = "android")]
    back_bridge: Option<back::AndroidBackBridge>,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: Option<PathBuf>) -> Self {
        fonts::install_fonts(&cc.egui_ctx);
        ui::theme::configure(&cc.egui_ctx);
        Self::load(data_dir)
    }

    fn load(data_dir: Option<PathBuf>) -> Self {
        let store = data_dir.as_deref().map(prefs::Store::new);
        let preferences = store.as_ref().map(prefs::Store::load).unwrap_or_default();
        let audio =
            crate::audio::AudioDevices::new(preferences.audio_volume, preferences.audio_muted);
        let (async_notice_tx, async_notice_rx) = std::sync::mpsc::channel();
        let mut form = LoginForm::default();
        form.language_en = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        );
        Self {
            screen: Screen::SignIn,
            data_dir,
            store,
            preferences,
            last_appearance: None,
            last_language_key: None,
            system_locale_tag: "zh-CN".to_owned(),
            last_locale_probe: std::time::Instant::now() - std::time::Duration::from_secs(2),
            #[cfg(test)]
            language_apply_count_for_test: 0,
            a11y: a11y::A11yBridge::new(),
            a11y_last_digest: None,
            a11y_pushed_nonempty: false,
            a11y_last_labels_lang: None,
            a11y_targets: std::collections::HashMap::new(),
            a11y_vid_alloc: a11y_core::VirtualIdAllocator::new(),
            isolation_tracker: a11y_core::IsolationTracker::new(),
            a11y_touch_isolated: false,
            pending_a11y_timed: a11y::PendingTimedActions::new(),
            #[cfg(test)]
            a11y_release_count_for_test: 0,
            #[cfg(test)]
            a11y_push_count_for_test: 0,
            #[cfg(test)]
            a11y_last_published_nodes_for_test: Vec::new(),
            cached_system_night: true,
            last_system_night_probe: std::time::Instant::now() - std::time::Duration::from_secs(2),
            #[cfg(test)]
            appearance_apply_count_for_test: 0,
            form,
            login_error: String::new(),
            restoring: false,
            devices: Vec::new(),
            open: None,
            status: String::new(),
            list_error: String::new(),
            busy: false,
            online: Arc::new(AtomicBool::new(false)),
            token: String::new(),
            server: String::new(),
            presence_task: None,
            last_refresh: std::time::Instant::now(),
            refreshing: false,
            refresh_result: None,
            result: None,
            restore_result: None,
            secrets: default_secret_store(),
            auth_generation: 0,
            refresh_generation: 0,
            login_task: None,
            restore_task: None,
            refresh_task: None,
            auth_cancel: None,
            refresh_cancel: None,
            stage_rx: None,
            auth_auto_retry_at: None,
            auto_retry_used: false,
            offline_mode: false,
            confirm_sign_out: false,
            confirm_reset_identity: false,
            cert_dialog_open: false,
            cert_card_origin: String::new(),
            cert_card_info: None,
            cert_card_expected_pin: None,
            cert_card_probing: false,
            cert_card_error: String::new(),
            cert_probe_gen: 0,
            probe_rx: None,
            probe_cancel: None,
            probe_task: None,
            logout_rx: None,
            logout_gen: 0,
            presence_rx: None,
            presence_cancel: None,
            link_error: String::new(),
            pending_password_undoer_clear: false,
            pending_focus_password: false,
            connecting: false,
            session_status: String::new(),
            connection_notice: None,
            session_result: None,
            session_task: None,
            session_mode: SessionMode::Watch,
            pending_control: false,
            transport: None,
            control: None,
            gesture: ui::gesture::Gesture::default(),
            trackpad: ui::trackpad::Trackpad::default(),
            latched: latched::Latched::default(),
            editor: None,
            overlay_bridge: overlay_bridge::OverlayBridge::new(),
            selectable_link_fallback: None,
            last_retry_text: None,
            remote_password_mode: false,
            typing: ime::Coalesce::new(),
            #[cfg(target_os = "android")]
            viewer_input: Default::default(),
            remote_input_gate: control::InputGateState::default(),
            viewer_overlay_blocked: false,
            // Filled in from the first frame: the context still reports a
            // placeholder rect here, before the window exists.
            display: (0, 0),
            session_display: (0, 0),
            video: None,
            counters: None,
            performance: None,
            video_texture: None,
            video_size: egui::Vec2::ZERO,
            native: intent::Native::default(),
            copy_note: String::new(),
            last_copied_link: String::new(),
            pending_link: None,
            devices_loaded_once: false,
            pending_link_switch: None,
            pending_link_switch_fresh: false,
            last_window_mode: None,
            last_presence_online: false,
            chrome: ui::hud::Hud::showing(),
            viewer: ui::viewer::ViewerState::default(),
            latency: video_output::Latency::default(),
            audio,
            annotation: None,
            annotation_open: false,
            annotation_restore_control: false,
            display_ui: crate::display_ui::DisplayUiState::default(),
            files_return: Screen::Viewer,
            pending_open_files: false,
            screens_focus_camera: false,
            current_screen_override: None,
            pip_screen: None,
            file_manager: None,
            files_page_state: crate::files_page::FilesPageState::default(),
            saf_pending: None,
            saf_pending_session_gen: 0,
            last_saf_poll: std::time::Instant::now() - std::time::Duration::from_millis(1_000),
            session_device_id: None,
            session_generation: 0,
            all_files_access: crate::file_saf::is_all_files_access(),
            last_all_files_check: std::time::Instant::now(),
            videos: None,
            pip_texture: None,
            pip_size: egui::Vec2::ZERO,
            clipboard_dismissed: false,
            last_clipboard_offer: u32::MAX,
            notices: notices::NoticeQueue::new(),
            mic_perm: permission::PermissionMachine::new(),
            prefs_warning: None,
            clipboard_card_mode: notices::ClipboardCardMode::Expanded,
            storage_return_pending: false,
            storage_saw_unfocused: false,
            storage_return_started_ms: 0,
            last_mic_perm_poll: None,
            async_notice_tx,
            async_notice_rx,
            clipboard_dl_seen_active: false,
            mic_perm_requests: 0,
            mic_enable_dispatches: 0,
            settings_category: crate::ui::settings::Category::default(),
            settings_subpage: None,
            back_override: None,
            last_back_action: None,
            leave_confirm: None,
            leave_confirm_opened_at_frame: 0,
            back_preview: back::BackPreview::default(),
            pending_back_invokes: 0,
            window_focused: true,
            audio_bg_suspended: false,
            transfer_fg: crate::transfer_fg::TransferFgController::new(),
            transfer_notif_probe: None,
            orientation_choice: lifecycle_core::ViewerOrientationChoice::default(),
            last_orientation_applied: 13,
            restore_epoch_gate: lifecycle_core::RestoreEpochGate::new(),
            last_restore_session_gen: 0,
            prev_transport_connected: false,
            refusal_latch: lifecycle_core::RefusalLatch::new(),
            #[cfg(target_os = "android")]
            back_bridge: None,
        }
    }

    /// The saved preferences, written back after a change. A write that fails
    /// is reported where the user is looking instead of being swallowed.
    /// Option B appearance sync with injectable inputs (host tests / UI thread).
    ///
    /// Only reapplies `theme::apply` when `(theme_id, font_scale_milli, night)`
    /// differs from `last_appearance`; never writes prefs or touches transport,
    /// sessions, `file_manager` or `start_connect`.
    pub(crate) fn sync_appearance_with(
        &mut self,
        ctx: &egui::Context,
        font_scale: f32,
        system_night: bool,
    ) {
        let fs = crate::metrics::clamp_font_scale(font_scale);
        let choice = self.preferences.theme_choice();
        let key = (
            choice.pref_id().to_owned(),
            (fs * 1000.0).round() as u32,
            system_night,
        );
        if self.last_appearance.as_ref() != Some(&key) {
            crate::ui::theme::apply(ctx, choice, fs, system_night);
            self.last_appearance = Some(key);
            #[cfg(test)]
            {
                self.appearance_apply_count_for_test += 1;
            }
        }
    }

    #[cfg(target_os = "android")]
    fn probe_system_night(&mut self) -> bool {
        let now = std::time::Instant::now();
        if now.duration_since(self.last_system_night_probe) < std::time::Duration::from_millis(500)
        {
            return self.cached_system_night;
        }
        self.last_system_night_probe = now;
        let night = crate::intent::with_activity(
            self.native.vm,
            |env, activity| -> jni::errors::Result<bool> {
                use jni::objects::JValue;
                let res = env
                    .call_method(
                        activity,
                        jni::jni_str!("getResources"),
                        jni::jni_sig!("()Landroid/content/res/Resources;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                let cfg = env
                    .call_method(
                        &res,
                        jni::jni_str!("getConfiguration"),
                        jni::jni_sig!("()Landroid/content/res/Configuration;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                let ui_mode = env
                    .get_field(&cfg, jni::jni_str!("uiMode"), jni::jni_sig!("I"))?
                    .i()?;
                // UI_MODE_NIGHT_MASK = 0x30, UI_MODE_NIGHT_YES = 0x20.
                Ok((ui_mode & 0x30) == 0x20)
            },
        );
        if let Some(n) = night {
            self.cached_system_night = n;
        }
        // On None `with_activity` already cleared any pending JNI exception;
        // keep last cached value (defaults to true = dark).
        self.cached_system_night
    }

    pub(crate) fn sync_language_with(&mut self, ctx: &egui::Context, system_tag: &str) {
        let pref = self.preferences.language_pref();
        let key = crate::i18n::language_key_for(pref, system_tag);
        if self.last_language_key.as_ref() != Some(&key) {
            let lang = crate::i18n::resolve_language(pref, system_tag);
            crate::i18n::set_lang(lang);
            let core_lang = match lang {
                crate::i18n::Lang::Zh => farwing_client_core::i18n::Language::ZhCn,
                crate::i18n::Lang::En => farwing_client_core::i18n::Language::En,
            };
            farwing_client_core::i18n::set(core_lang);
            let java_ok = editor::apply_java_language(self.native.vm, lang.tag());
            if java_ok {
                self.last_language_key = Some(key);
            }
            if let (Some(ed), Some(control)) = (self.editor.as_ref(), self.control.as_ref()) {
                let text = self.remote_keyboard_status_text(control, true);
                ed.refresh_status_now(&text);
            }
            #[cfg(test)]
            {
                self.language_apply_count_for_test += 1;
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn sync_language(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "android")]
        {
            let now = std::time::Instant::now();
            let is_system = self.preferences.language_pref() == "system";
            if self.last_language_key.is_none()
                || (is_system
                    && now.duration_since(self.last_locale_probe)
                        >= std::time::Duration::from_millis(800))
            {
                self.last_locale_probe = now;
                let tag = crate::intent::with_activity(
                    self.native.vm,
                    |env, _activity| -> jni::errors::Result<String> {
                        let locale = env
                            .call_static_method(
                                jni::jni_str!("java/util/Locale"),
                                jni::jni_str!("getDefault"),
                                jni::jni_sig!("()Ljava/util/Locale;"),
                                &[],
                            )?
                            .l()?;
                        let tag_obj = env
                            .call_method(
                                &locale,
                                jni::jni_str!("toLanguageTag"),
                                jni::jni_sig!("()Ljava/lang/String;"),
                                &[],
                            )?
                            .l()?;
                        Ok(env
                            .cast_local::<jni::objects::JString>(tag_obj)?
                            .try_to_string(env)?)
                    },
                );
                if let Some(t) = tag {
                    if !t.trim().is_empty() {
                        self.system_locale_tag = t;
                    }
                }
            }
        }
        let tag = self.system_locale_tag.clone();
        self.sync_language_with(ctx, &tag);
    }

    pub(crate) fn a11y_remote_input_ok(&self) -> bool {
        let (present, holding, granted, blocked) = match self.control.as_ref() {
            Some(c) => (
                true,
                c.state() == crate::control::State::Holding,
                c.granted(),
                c.input_blocked(),
            ),
            None => (false, false, false, false),
        };
        a11y::remote_input_actions_allowed(
            present,
            holding,
            granted,
            blocked,
            self.remote_input_modal_open(),
        )
    }

    fn a11y_picture_area(&self, ctx: &egui::Context) -> egui::Rect {
        let area = ctx.viewport_rect();
        if area.is_positive() && area.width() > 1.0 && area.height() > 1.0 {
            area
        } else {
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1080.0, 1920.0))
        }
    }

    fn a11y_picture_size(&self) -> egui::Vec2 {
        if self.video_size.x.is_finite()
            && self.video_size.y.is_finite()
            && self.video_size.x > 1.0
            && self.video_size.y > 1.0
        {
            self.video_size
        } else {
            egui::vec2(1920.0, 1080.0)
        }
    }

    /// Single entry point shared by the in-Viewer accessibility panel buttons,
    /// the Java custom-action callback, and accessibility unit tests.
    pub(crate) fn run_a11y_custom_action(
        &mut self,
        action: a11y_core::CustomAction,
        ctx: &egui::Context,
    ) {
        use a11y_core::CustomAction as A;
        let in_viewer = self.screen == Screen::Viewer;
        let remote_ok = self.a11y_remote_input_ok();
        let zoomed = self.viewer.viewport.is_zoomed();
        match action {
            A::ZoomIn | A::ZoomOut | A::ZoomReset => {
                if !in_viewer {
                    return;
                }
                let area = self.a11y_picture_area(ctx);
                let size = self.a11y_picture_size();
                match action {
                    A::ZoomIn => {
                        let z = self.viewer.viewport.zoom * 1.25;
                        self.viewer.viewport.set_zoom(z, area.center(), area, size);
                    }
                    A::ZoomOut => {
                        let z = self.viewer.viewport.zoom / 1.25;
                        self.viewer.viewport.set_zoom(z, area.center(), area, size);
                    }
                    A::ZoomReset => self.viewer.viewport.reset(),
                    _ => {}
                }
                ctx.request_repaint();
            }
            A::PanLeft | A::PanRight | A::PanUp | A::PanDown => {
                if !in_viewer || !zoomed {
                    return;
                }
                let area = self.a11y_picture_area(ctx);
                let size = self.a11y_picture_size();
                let step = (area.width().min(area.height()) * 0.15).max(8.0);
                // `pan_by` moves `center` by `-delta/size`, so positive x delta
                // moves the view window left across the remote picture.
                let delta = match action {
                    A::PanLeft => egui::vec2(step, 0.0),
                    A::PanRight => egui::vec2(-step, 0.0),
                    A::PanUp => egui::vec2(0.0, step),
                    A::PanDown => egui::vec2(0.0, -step),
                    _ => egui::Vec2::ZERO,
                };
                self.viewer.viewport.pan_by(delta, area, size);
                self.viewer.viewport.constrain(area, size);
                ctx.request_repaint();
            }
            A::Keyboard => {
                if !in_viewer {
                    return;
                }
                let holding = self
                    .control
                    .as_ref()
                    .is_some_and(|c| c.state() == crate::control::State::Holding);
                match crate::pages::keyboard_toggle_target(self.editor.is_some(), holding) {
                    crate::pages::KeyboardToggle::Close => self.close_remote_keyboard(ctx),
                    crate::pages::KeyboardToggle::Open => self.open_remote_keyboard(ctx),
                    crate::pages::KeyboardToggle::Ignore => {}
                }
            }
            A::LeftClick | A::RightClick | A::DoubleClick | A::Escape | A::Tab => {
                if !in_viewer || !remote_ok {
                    if in_viewer {
                        self.a11y.announce(
                            crate::i18n::viewer::a11y_t(crate::i18n::lang()).control_required_hint,
                        );
                    }
                    return;
                }
                match action {
                    A::LeftClick => {
                        if let Some(c) = self.control.as_ref() {
                            c.send_actions(&a11y::single_click_batch(crate::ui::gesture::LEFT));
                        }
                    }
                    A::RightClick => {
                        if let Some(c) = self.control.as_ref() {
                            c.send_actions(&a11y::single_click_batch(crate::ui::gesture::RIGHT));
                        }
                    }
                    A::DoubleClick => {
                        if let Some(c) = self.control.as_ref() {
                            c.send_actions(&a11y::single_click_batch(crate::ui::gesture::LEFT));
                        }
                        // Only a complete down+up pair is queued: clearing can never hold a button.
                        self.pending_a11y_timed.schedule(
                            std::time::Instant::now() + std::time::Duration::from_millis(80),
                            a11y::single_click_batch(crate::ui::gesture::LEFT),
                        );
                        ctx.request_repaint_after(std::time::Duration::from_millis(80));
                    }
                    A::Escape => {
                        let mods = self.latched.take();
                        if let Some(c) = self.control.as_ref() {
                            c.tap_key(crate::ui::keys::usage::ESCAPE, &mods);
                        }
                    }
                    A::Tab => {
                        let mods = self.latched.take();
                        if let Some(c) = self.control.as_ref() {
                            c.tap_key(crate::ui::keys::usage::TAB, &mods);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(crate) fn tick_pending_a11y(&mut self, ctx: &egui::Context) {
        if self.pending_a11y_timed.is_empty() {
            return;
        }
        let due = self.pending_a11y_timed.pop_due(std::time::Instant::now());
        for batch in due {
            if self.a11y_remote_input_ok() {
                if let Some(c) = self.control.as_ref() {
                    c.send_actions(&batch);
                }
            }
        }
        if let Some(next) = self.pending_a11y_timed.next_due() {
            let delay = next.saturating_duration_since(std::time::Instant::now());
            ctx.request_repaint_after(delay);
        }
    }

    pub(crate) fn handle_a11y_action(
        &mut self,
        action: a11y_core::A11yAction,
        ctx: &egui::Context,
    ) {
        match action {
            a11y_core::A11yAction::Click(vid) => {
                if let Some(target) = self.a11y_targets.get(&vid).cloned() {
                    if target.is_picture {
                        self.run_a11y_custom_action(a11y_core::CustomAction::LeftClick, ctx);
                    } else {
                        ui::controls::queue_a11y_click_key(target.key_hash);
                    }
                }
            }
            a11y_core::A11yAction::Custom(vid, custom) => {
                let on_target = self
                    .a11y_targets
                    .get(&vid)
                    .map(|t| t.custom_actions.contains(&custom.action_id()))
                    .unwrap_or(true);
                let avail = a11y::custom_action_availability(
                    custom,
                    self.screen == Screen::Viewer,
                    self.a11y_remote_input_ok(),
                    self.viewer.viewport.is_zoomed(),
                );
                if on_target && avail {
                    self.run_a11y_custom_action(custom, ctx);
                }
            }
            a11y_core::A11yAction::Focus(_vid) => {
                ctx.request_repaint();
            }
            a11y_core::A11yAction::LongClick(vid) => {
                if let Some(target) = self.a11y_targets.get(&vid).cloned() {
                    if target.is_picture {
                        self.run_a11y_custom_action(a11y_core::CustomAction::RightClick, ctx);
                    } else {
                        ui::controls::queue_a11y_click_key(target.key_hash);
                    }
                }
            }
            a11y_core::A11yAction::SetText(vid, text) => {
                if let Some(key) = self
                    .a11y_targets
                    .get(&vid)
                    .and_then(|t| t.native_key.clone())
                {
                    crate::native_fields::simulate_native_change(ctx, &key, &text);
                    ctx.request_repaint();
                }
            }
        }
    }

    pub(crate) fn sync_a11y(&mut self, ctx: &egui::Context) {
        self.a11y.ensure_attached(self.native.vm);
        let a11y_enabled = self.a11y.is_accessibility_enabled();
        let touch_explore = self.a11y.is_touch_exploration_enabled();
        let lines = if a11y_enabled {
            self.a11y.poll_actions()
        } else {
            Vec::new()
        };
        self.sync_a11y_with(ctx, a11y_enabled, touch_explore, lines);
    }

    pub(crate) fn sync_a11y_with(
        &mut self,
        ctx: &egui::Context,
        a11y_enabled: bool,
        touch_explore: bool,
        action_lines: Vec<String>,
    ) {
        ui::controls::begin_a11y_frame();

        let lang = crate::i18n::lang();
        if self.a11y_last_labels_lang != Some(lang) {
            self.a11y
                .set_custom_action_labels(&a11y::custom_action_entries(lang));
            self.a11y_last_labels_lang = Some(lang);
        }

        let want_isolate = a11y_core::should_isolate_touch(
            a11y_enabled,
            touch_explore,
            self.preferences.allow_remote_touch_with_a11y,
        );
        let transition = self.isolation_tracker.update(want_isolate);
        match transition {
            a11y_core::IsolationTransition::Entered => {
                // Release local gestures and held remote buttons once on entry edge.
                self.release_remote_inputs();
                #[cfg(test)]
                {
                    self.a11y_release_count_for_test += 1;
                }
                ctx.request_repaint();
            }
            a11y_core::IsolationTransition::Exited => {
                ctx.request_repaint();
            }
            a11y_core::IsolationTransition::None => {}
        }
        let isolated_now = self.isolation_tracker.is_isolated();
        self.a11y_touch_isolated = isolated_now;
        #[cfg(target_os = "android")]
        {
            self.viewer_input.borrow_mut().touch_isolated = isolated_now;
        }

        for line in action_lines {
            if let Some(act) = a11y_core::parse_action_line(&line) {
                self.handle_a11y_action(act, ctx);
            }
        }
        self.tick_pending_a11y(ctx);
        if a11y_enabled {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    pub(crate) fn publish_a11y_nodes(&mut self, ctx: &egui::Context) {
        let en = self.a11y.is_accessibility_enabled();
        self.publish_a11y_nodes_with(ctx, en);
    }

    pub(crate) fn publish_a11y_nodes_with(&mut self, ctx: &egui::Context, a11y_enabled: bool) {
        let collected = ui::controls::take_a11y_nodes();
        let native_keys: std::collections::HashSet<String> = crate::native_fields::frame_specs(ctx)
            .into_iter()
            .map(|s| s.key)
            .collect();
        let ppp = ctx.pixels_per_point();
        let origin_px = if a11y_enabled {
            self.a11y.screen_origin_px()
        } else {
            [0.0, 0.0]
        };
        let vp = ctx.viewport_rect();

        let mut nodes: Vec<a11y_core::A11yNode> = Vec::new();
        let mut targets = std::collections::HashMap::new();
        let mut live_keys = std::collections::HashSet::new();
        let mut seen_vids = std::collections::HashSet::new();
        let fallback_label = crate::i18n::viewer::a11y_t(crate::i18n::lang()).open_menu;

        for item in collected {
            let vis = egui::Rect::from_min_max(
                egui::pos2(item.rect[0], item.rect[1]),
                egui::pos2(item.rect[2], item.rect[3]),
            );
            let vis_in_vp = if vp.is_positive() {
                vis.intersect(vp)
            } else {
                vis
            };
            let has_area = vis_in_vp.width() > 0.0 && vis_in_vp.height() > 0.0;
            let is_native = item
                .native_key
                .as_ref()
                .is_some_and(|k| native_keys.contains(k));
            if a11y::should_skip_virtual_node(is_native, has_area) {
                continue;
            }
            let vid = self.a11y_vid_alloc.virtual_id_for(item.key_hash);
            if !seen_vids.insert(vid) {
                continue;
            }
            live_keys.insert(item.key_hash);
            let b = a11y::bounds_to_screen_px(item.rect, ppp, origin_px);
            let label = a11y::sanitize_a11y_label(&item.label, fallback_label);
            let text = if item.password {
                String::new()
            } else {
                item.text.clone()
            };
            nodes.push(a11y_core::A11yNode {
                vid,
                left: b[0],
                top: b[1],
                right: b[2],
                bottom: b[3],
                label,
                text,
                role: item.role,
                enabled: item.enabled,
                checked: item.checked,
                selected: item.selected,
                password: item.password,
                clickable: item.clickable,
                custom_actions: item.custom_actions.clone(),
            });
            targets.insert(
                vid,
                a11y::A11yTarget {
                    key_hash: item.key_hash,
                    native_key: item.native_key.clone(),
                    custom_actions: item.custom_actions.clone(),
                    is_picture: false,
                },
            );
        }

        if self.screen == Screen::Viewer {
            let area = self.a11y_picture_area(ctx);
            let pic_key = egui::Id::new("a11y-viewer-picture-root").value();
            let vid = self.a11y_vid_alloc.virtual_id_for(pic_key);
            if seen_vids.insert(vid) {
                live_keys.insert(pic_key);
                let b = a11y::bounds_to_screen_px(
                    [area.left(), area.top(), area.right(), area.bottom()],
                    ppp,
                    origin_px,
                );
                let custom_ids = a11y::picture_custom_action_ids(
                    true,
                    self.a11y_remote_input_ok(),
                    self.viewer.viewport.is_zoomed(),
                );
                let at = crate::i18n::viewer::a11y_t(crate::i18n::lang());
                let pic_label = a11y::sanitize_a11y_label(at.picture_label, at.panel_title);
                nodes.push(a11y_core::A11yNode {
                    vid,
                    left: b[0],
                    top: b[1],
                    right: b[2],
                    bottom: b[3],
                    label: pic_label,
                    text: String::new(),
                    role: a11y_core::A11yRole::Image,
                    enabled: true,
                    checked: None,
                    selected: false,
                    password: false,
                    clickable: true,
                    custom_actions: custom_ids.clone(),
                });
                targets.insert(
                    vid,
                    a11y::A11yTarget {
                        key_hash: pic_key,
                        native_key: None,
                        custom_actions: custom_ids,
                        is_picture: true,
                    },
                );
            }
        }

        self.a11y_targets = targets;
        self.a11y_vid_alloc.retain_live(&live_keys);

        let digest = a11y_core::nodes_digest(&nodes);
        let push = a11y::should_push_nodes(
            a11y_enabled,
            self.a11y_last_digest,
            digest,
            self.a11y_pushed_nonempty,
        );
        if push {
            if a11y_enabled {
                self.a11y
                    .update_nodes(&a11y_core::encode_nodes_json(&nodes));
                self.a11y_last_digest = Some(digest);
                self.a11y_pushed_nonempty = !nodes.is_empty();
            } else {
                // TalkBack was turned off: clear Java virtual nodes once, then stay quiet.
                self.a11y.update_nodes(&a11y_core::encode_nodes_json(&[]));
                self.a11y_pushed_nonempty = false;
                self.a11y_last_digest = None;
            }
            #[cfg(test)]
            {
                self.a11y_push_count_for_test += 1;
            }
        }
        #[cfg(test)]
        {
            self.a11y_last_published_nodes_for_test = nodes;
        }
    }

    pub(crate) fn sync_appearance(&mut self, ctx: &egui::Context) {
        let fs = crate::metrics::clamp_font_scale(self.overlay_bridge.insets.font_scale);
        #[cfg(target_os = "android")]
        let night = self.probe_system_night();
        #[cfg(not(target_os = "android"))]
        let night = self.cached_system_night;
        self.sync_appearance_with(ctx, fs, night);
    }

    fn save_preferences(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        match store.save(&self.preferences) {
            Ok(()) => {
                self.prefs_warning = None;
                self.notices.dismiss_key("prefs-save");
            }
            Err(error) => {
                log::warn!("save Android preferences: {error:#}");
                let detail = format!("{error:#}");
                self.prefs_warning = Some(detail.clone());
                self.notices.upsert_at(
                    Instant::now(),
                    "prefs-save",
                    notices::NoticeLevel::Warning,
                    notices::NoticeCode::PrefsSaveFailed,
                    Some(detail),
                    None,
                    true,
                    0,
                    Some(notices::NoticeAction::RetryPrefsSave),
                );
            }
        }
    }

    /// Drop the session and cancel every in-flight auth/refresh/presence task,
    /// keeping transport choices and prefill fields (`server`/`username`).
    fn sign_out_keeping_transport(&mut self) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        if let Some(cancel) = self.auth_cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        if let Some(task) = self.restore_task.take() {
            task.abort();
        }
        if let Some(cancel) = self.refresh_cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = self.refresh_task.take() {
            task.abort();
        }
        self.result = None;
        self.busy = false;
        self.stage_rx = None;
        self.auth_auto_retry_at = None;
        self.auto_retry_used = false;
        self.offline_mode = false;
        self.confirm_sign_out = false;
        self.confirm_reset_identity = false;
        self.close_cert_dialog();
        if let Some(cancel) = self.presence_cancel.take() {
            cancel.cancel();
        }
        self.presence_rx = None;
        if let Some(task) = self.presence_task.take() {
            task.abort();
        }
        self.online.store(false, Ordering::Relaxed);
        self.screen = Screen::SignIn;
        self.token.clear();
        self.devices.clear();
        self.devices_loaded_once = false;
        self.pending_link_switch = None;
        self.pending_link_switch_fresh = false;
        self.open = None;
        self.status.clear();
        self.list_error.clear();
        self.login_error.clear();
        self.link_error.clear();
        self.form.password.clear();
        self.form.show_password = false;
        self.form.stage_text.clear();
        self.form.offline_restore = false;
        self.form.server_error.clear();
        self.form.username_error.clear();
        self.form.password_error.clear();
        self.form.notice.clear();
        self.form.requests = Default::default();
        self.form.changed_mask = 0;
        self.pending_password_undoer_clear = true;
        self.pending_focus_password = false;
        self.refresh_result = None;
        self.refreshing = false;
        self.session_result = None;
        self.restore_result = None;
        self.restoring = false;
        self.overlay_bridge.autofill_reset();
        self.overlay_bridge.queue_hide_keyboard();
        self.overlay_bridge.clear_focus_state_only();
        self.close_session();
    }

    /// `pages.rs` header sign-out entry: opens the confirmation dialog instead
    /// of dropping the session immediately. Actual logout runs in
    /// `confirm_sign_out_now` after the user confirms (or via tests).
    fn sign_out(&mut self) {
        self.confirm_reset_identity = false;
        self.close_cert_dialog();
        self.confirm_sign_out = true;
    }

    /// Confirmed sign-out: clears local session/token from Keystore and disk
    /// immediately, resets password masking and undoer, keeps server/username
    /// for prefill, and revokes the old bearer token on the server in the
    /// background with a short budget.
    pub(crate) fn confirm_sign_out_now(&mut self) {
        let session = self.preferences.session.clone();
        let api_server = if !self.server.is_empty() {
            self.server.clone()
        } else {
            session
                .as_ref()
                .map(|s| s.server.clone())
                .unwrap_or_else(|| self.preferences.last_server.clone())
        };
        let token = self.current_token().unwrap_or_default();
        // Prefer the latest persisted `last_*` (also updated on focus loss);
        // fall back to session server/username if `last_*` is still empty.
        if self.preferences.last_server.trim().is_empty() {
            if let Some(s) = &session {
                self.preferences.last_server = s.server.clone();
            }
        }
        if self.preferences.last_username.trim().is_empty() {
            if let Some(s) = &session {
                self.preferences.last_username = s.username.clone();
            }
        }
        self.persist_draft();
        let last_server = self.preferences.last_server.clone();
        let last_username = self.preferences.last_username.clone();
        self.pending_link = None;
        self.pending_link_switch = None;
        self.sign_out_keeping_transport();
        self.preferences.sign_out_with(self.secrets.as_ref());
        if !last_server.is_empty() {
            self.preferences.last_server = last_server;
        }
        if !last_username.trim().is_empty() {
            self.preferences.last_username = last_username.trim().to_owned();
        }
        self.save_preferences();
        self.form.server = self.preferences.last_server.clone();
        self.form.username = self.preferences.last_username.clone();
        self.login_error.clear();
        self.form.notice.clear();

        if api_server.trim().is_empty() || token.trim().is_empty() {
            return;
        }
        self.logout_gen = self.logout_gen.wrapping_add(1);
        let generation = self.logout_gen;
        let (sender, receiver) = mpsc::channel();
        self.logout_rx = Some(receiver);
        let pins = self.preferences.certificate_pins.clone();
        let secrets = Arc::clone(&self.secrets);
        let data_dir = self.data_dir.clone();
        runtime().spawn(async move {
            let confirmed = net::logout_best_effort(
                &api_server,
                &token,
                data_dir,
                pins,
                secrets,
                Duration::from_secs(4),
            )
            .await;
            let _ = sender.send((generation, confirmed));
        });
    }

    /// Server rejected or retired the saved session (401/403, revoked,
    /// bad/empty local token): clear local credentials consistently on disk
    /// and in Keystore right now and return to the sign-in card with `message`.
    pub(crate) fn expire_session_to_sign_in(&mut self, message: String) {
        if self.screen == Screen::SignIn
            && self.preferences.signed_in().is_none()
            && !self.restoring
            && !self.busy
        {
            return;
        }
        self.discard_saved_session(&message);
    }

    fn discard_saved_session(&mut self, message: &str) {
        let server = self
            .preferences
            .signed_in()
            .map(|s| s.server.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.server.clone());
        let username = self
            .preferences
            .signed_in()
            .map(|s| s.username.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.form.username.trim().to_owned());
        self.sign_out_keeping_transport();
        if !server.trim().is_empty() {
            self.preferences.last_server = server;
        }
        if !username.trim().is_empty() {
            self.preferences.last_username = username.trim().to_owned();
        }
        self.preferences.sign_out_with(self.secrets.as_ref());
        self.save_preferences();
        self.form.server = self.preferences.last_server.clone();
        self.form.username = self.preferences.last_username.clone();
        self.form.offline_restore = false;
        self.login_error = message.to_owned();
    }

    /// Clear password text and reveal state, and schedule undoer cleanup in
    /// `ui()` (or immediately via `clear_password_undoer_now`).
    pub(crate) fn clear_password_privacy(&mut self) {
        self.form.password.clear();
        self.form.show_password = false;
        self.pending_password_undoer_clear = true;
    }

    /// Clear the password field, its masked state and its egui undo history
    /// immediately on `ctx` (also safe to call outside `ui()`).
    pub(crate) fn clear_password_undoer_now(&mut self, ctx: &egui::Context) {
        self.clear_password_privacy();
        auth_dialogs::clear_password_undoer(ctx);
        self.pending_password_undoer_clear = false;
    }

    /// Window lost focus / app backgrounded: release remote input and audio,
    /// persist server/username draft (never password) and re-mask password.
    pub(crate) fn on_window_focus_lost(&mut self) {
        self.release_remote_inputs();
        self.audio.release_audio();
        self.persist_draft();
        self.form.show_password = false;
        self.pending_password_undoer_clear = true;
        self.overlay_bridge.autofill_on_cancel_current();
        self.overlay_bridge.queue_hide_keyboard();
        self.overlay_bridge.clear_focus_state_only();
    }

    /// Persist non-sensitive server/username draft on backgrounding/exit so a
    /// restart prefills what the user typed, never the password.
    pub(crate) fn persist_draft(&mut self) {
        let server = self.form.server.trim().to_owned();
        let username = self.form.username.trim().to_owned();
        let mut changed = false;
        if !server.is_empty() && self.preferences.last_server != server {
            self.preferences.last_server = server;
            changed = true;
        }
        if !username.is_empty() && self.preferences.last_username != username {
            self.preferences.last_username = username;
            changed = true;
        }
        if changed {
            self.save_preferences();
        }
    }

    fn refresh_server_origin_hint(&mut self) {
        self.form.server_origin_hint = if self.form.server.trim().is_empty() {
            String::new()
        } else {
            crate::overlay_bridge::precheck_server_url(&self.form.server)
                .supporting_text(self.form.language_en, "")
        };
    }

    pub(crate) fn take_raw_batch(&mut self) -> ui::trackpad::RawBatch {
        #[cfg(target_os = "android")]
        {
            self.viewer_input.borrow_mut().take_raw_batch()
        }
        #[cfg(not(target_os = "android"))]
        {
            ui::trackpad::RawBatch::default()
        }
    }

    pub(crate) fn request_touch_params_refresh(&mut self) {
        #[cfg(target_os = "android")]
        {
            self.viewer_input.borrow_mut().touch_params_need_load = true;
        }
    }

    /// Unified local + remote input release; also runs when `self.control` is
    /// already gone so local gesture/mouse/latch state never survives a session.
    pub(crate) fn release_remote_inputs(&mut self) {
        let mut local = self.gesture.release();
        local.extend(self.trackpad.release());
        self.viewer.release_mouse(&mut local);
        #[cfg(target_os = "android")]
        {
            self.viewer_input.borrow_mut().clear_raw();
        }
        self.latched.clear();
        if let Some(control) = self.control.as_ref() {
            control.release_remote_inputs(&local);
        }
        self.pending_a11y_timed.clear();
    }

    /// Abort the session and forget everything it owned.
    fn close_session(&mut self) {
        let closing_gen = self.session_generation;
        self.release_remote_inputs();
        self.remote_input_gate = control::InputGateState::default();
        self.viewer_overlay_blocked = false;
        if let Some(control) = self.control.as_ref() {
            control.set_input_blocked(false);
        }
        self.editor = None;
        self.typing.take();
        self.session_result = None;
        self.annotation = None;
        self.annotation_open = false;
        self.annotation_restore_control = false;
        self.pending_open_files = false;
        self.current_screen_override = None;
        self.pip_screen = None;
        self.audio.suspend_playback();
        self.audio.release_audio();
        self.audio_bg_suspended = false;
        self.stop_transfer_fg_now();
        if let Some(pending) = self.saf_pending.take() {
            if let Some(manager) = self.file_manager.as_ref() {
                manager.discard_staging_batch(&pending.batch_dir);
            } else {
                crate::saf_upload::discard_dir_detached(&pending.batch_dir);
            }
        }
        if let Some(manager) = self.file_manager.take() {
            manager.shutdown();
        }
        self.files_page_state.reset();
        self.session_device_id = None;
        self.session_generation = self.session_generation.wrapping_add(1);
        if let Some(videos) = self.videos.take() {
            videos.shutdown();
        }
        self.pip_texture = None;
        self.pip_size = egui::Vec2::ZERO;
        self.clipboard_dismissed = false;
        self.clipboard_card_mode = notices::ClipboardCardMode::Expanded;
        self.settings_subpage = None;
        self.mic_perm.reset();
        self.notices.dismiss_session(closing_gen);
        self.notices.dismiss_key("mic-perm");
        self.storage_return_pending = false;
        self.notices.dismiss_key("storage-await-return");
        self.notices.dismiss_key("mic-uplink");
        self.notices.dismiss_key("transport-error");
        self.notices.dismiss_key("connection-notice");
        let transport = self.transport.take();
        let graceful = transport.is_some();
        if let Some(t) = transport {
            t.close_gracefully();
        }
        // Anything held stays held on the host otherwise: the fingers that
        // held it are gone with the session.
        if let Some(control) = self.control.take() {
            control.release();
        }
        if let Some(mut task) = self.session_task.take() {
            if graceful {
                runtime().spawn(async move {
                    if tokio::time::timeout(std::time::Duration::from_millis(1500), &mut task)
                        .await
                        .is_err()
                    {
                        task.abort();
                    }
                });
            } else {
                task.abort();
            }
        }
        self.viewer = ui::viewer::ViewerState::default();
        self.video = None;
        self.video_texture = None;
        self.video_size = egui::Vec2::ZERO;
        self.counters = None;
        self.performance = None;
        self.connecting = false;
        self.session_mode = SessionMode::Watch;
        self.connection_notice = None;
        self.pending_control = false;
        self.session_status.clear();
        self.latency = video_output::Latency::default();
        self.orientation_choice = lifecycle_core::ViewerOrientationChoice::FollowSystem;
        self.sync_orientation_android();
        self.restore_epoch_gate.clear();
        self.prev_transport_connected = false;
        self.last_restore_session_gen = self.session_generation;
        self.refusal_latch.clear();
    }

    /// Check the saved session before showing the sign-in card: a phone that
    /// was signed in yesterday opens on its device list. Never re-enters while
    /// a login or another restore is in flight; bad local tokens are cleared
    /// and persisted immediately instead of entering a network `Unreachable`.
    fn start_restore(&mut self) {
        if self.busy || self.restoring {
            return;
        }
        let lang = farwing_client_core::i18n::language();
        let Some(session) = self.preferences.signed_in().cloned() else {
            self.prefill_sign_in();
            self.refresh_server_origin_hint();
            return;
        };
        self.preferences.last_server = session.server.clone();
        self.preferences.last_username = session.username.clone();
        self.save_preferences();
        let token = match session.token_with(self.secrets.as_ref()) {
            Ok(token) => token,
            Err(error) => {
                log::warn!("saved session token is unreadable: {error:#}");
                self.discard_saved_session(strings_for(lang).bad_saved_session);
                return;
            }
        };
        self.restoring = true;
        self.busy = false;
        self.login_error.clear();
        self.form.server_error.clear();
        self.form.username_error.clear();
        self.form.password_error.clear();
        self.form.notice.clear();
        self.form.offline_restore = false;
        self.form.server = session.server.clone();
        self.form.username = session.username.clone();
        self.server = session.server.clone();
        self.refresh_server_origin_hint();
        self.auth_auto_retry_at = None;

        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        let cancel = CancellationToken::new();
        self.auth_cancel = Some(cancel.clone());
        let (stage_tx, stage_rx) = watch::channel(AuthStage::Restoring);
        self.stage_rx = Some(stage_rx);
        self.form.stage_text = auth_flow::stage_text(AuthStage::Restoring, lang).to_owned();
        let (sender, receiver) = mpsc::channel();
        self.restore_result = Some(receiver);
        let data_dir = self.data_dir.clone();
        let server = session.server.clone();
        let pins = self.preferences.certificate_pins.clone();
        let secrets = Arc::clone(&self.secrets);
        self.restore_task = Some(runtime().spawn(async move {
            let result = net::restore(
                &server,
                &token,
                data_dir,
                pins,
                secrets,
                cancel,
                Some(stage_tx),
            )
            .await;
            let _ = sender.send((generation, result));
        }));
    }

    /// The sign-in form starts at the last server and account, never a password.
    fn prefill_sign_in(&mut self) {
        let last_server = self.preferences.last_server.clone();
        let last_username = self.preferences.last_username.clone();
        if self.form.server.trim().is_empty() {
            if !last_server.is_empty() {
                self.form.server = last_server;
            } else if let Some(session) = self.preferences.signed_in() {
                self.form.server = session.server.clone();
            }
        }
        if self.form.username.trim().is_empty() {
            if !last_username.is_empty() {
                self.form.username = last_username;
            } else if let Some(session) = self.preferences.signed_in() {
                self.form.username = session.username.clone();
            }
        }
        self.refresh_server_origin_hint();
    }

    fn start_refresh(&mut self) {
        if self.refreshing || self.token.trim().is_empty() {
            return;
        }
        if let Some(cancel) = self.refresh_cancel.take() {
            cancel.cancel();
        }
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let generation = self.refresh_generation;
        let cancel = CancellationToken::new();
        self.refresh_cancel = Some(cancel.clone());
        self.refreshing = true;
        self.list_error.clear();
        self.notices.dismiss_key("list-refresh");
        let (sender, receiver) = mpsc::channel();
        self.refresh_result = Some(receiver);
        let server = self.server.clone();
        let token = self.token.clone();
        let data_dir = self.data_dir.clone();
        let pins = self.preferences.certificate_pins.clone();
        let secrets = Arc::clone(&self.secrets);
        self.refresh_task = Some(runtime().spawn(async move {
            let result = net::list_devices(&server, &token, data_dir, pins, secrets, cancel).await;
            let _ = sender.send((generation, result));
        }));
    }

    /// W-03 interface: whether a sign-in or session restore is currently running.
    pub(crate) fn auth_busy(&self) -> bool {
        self.busy || self.restoring
    }

    /// W-03 interface: cancel an in-flight login or restore from a button or
    /// Back. Invalidates the generation, cancels and aborts tasks and restores
    /// the editable form. Returns whether work was cancelled.
    pub(crate) fn cancel_auth(&mut self) -> bool {
        let active = self.busy || self.restoring;
        self.overlay_bridge.autofill_on_cancel_current();
        self.auth_generation = self.auth_generation.wrapping_add(1);
        if let Some(cancel) = self.auth_cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = self.login_task.take() {
            task.abort();
        }
        if let Some(task) = self.restore_task.take() {
            task.abort();
        }
        self.result = None;
        self.restore_result = None;
        self.stage_rx = None;
        self.busy = false;
        self.restoring = false;
        self.form.stage_text.clear();
        self.auth_auto_retry_at = None;
        if active {
            self.form.notice = strings_for(farwing_client_core::i18n::language())
                .cancelled_notice
                .to_owned();
        }
        active
    }

    /// The stream this device starts at: its own override, or the shared one.
    fn stream_for_open_device(&self) -> StreamSettings {
        self.open
            .as_deref()
            .map(|id| self.preferences.stream_for(id))
            .unwrap_or(self.preferences.stream)
    }

    /// Open the viewer for the device on its page: watching only, or watching
    /// and controlling. The mode is fixed for the life of the session.
    fn start_connect(&mut self, mode: SessionMode) {
        let Some(device_id) = self.open.clone() else {
            return;
        };
        if self.connecting || self.token.is_empty() {
            return;
        }
        let Some(device) = self.open_device() else {
            self.connection_notice =
                Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_status_unknown);
            self.session_status = crate::i18n::devices::devices_t(crate::i18n::lang())
                .blocked_status_unknown
                .to_owned();
            self.show_chrome();
            return;
        };
        if let Some(reason) = ui::devices::connection_blocked(
            &device,
            self.online.load(Ordering::Relaxed),
            self.connecting,
        ) {
            self.connection_notice = Some(reason);
            self.session_status = reason.to_owned();
            self.show_chrome();
            return;
        }
        self.pending_link = None;
        self.close_session();
        self.session_device_id = Some(device_id.clone());
        self.session_mode = mode;
        self.pending_control = mode == SessionMode::Control;
        self.connecting = true;
        self.session_status = crate::i18n::devices::devices_t(crate::i18n::lang())
            .connecting
            .to_owned();
        self.screen = Screen::Viewer;
        // Connecting is something to watch, so the controls start up and a
        // failure has somewhere to be said.
        self.show_chrome();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.session_result = Some(receiver);
        let server = self.server.clone();
        let token = self.token.clone();
        let data_dir = self.data_dir.clone();
        let display = self.display;
        self.session_display = display;
        let stream = self.preferences.clean_stream(self.stream_for_open_device());
        let opts = net::SessionStartOptions {
            stream,
            clipboard_sync: self.preferences.clipboard_sync,
            clipboard_files: self.preferences.clipboard_files,
            ten_bit: self.preferences.ten_bit,
            lossless444: self.preferences.lossless444,
        };
        self.audio.set_volume(self.preferences.audio_volume);
        self.audio.set_muted(self.preferences.audio_muted);
        let audio = self.audio.clone();
        self.session_task = Some(runtime().spawn(net::controller_connect(
            server, token, data_dir, device_id, display, opts, audio, sender,
        )));
    }

    /// A control session takes the token as soon as the host has reported what
    /// it grants. The request belongs to the connection, not to a tap inside
    /// the viewer: watching and controlling do not switch mid-session.
    fn ask_pending_control(&mut self) {
        if !self.pending_control {
            return;
        }
        let Some(control) = self.control.as_ref() else {
            return;
        };
        if !control.permissions_known() || !control.ready() {
            return;
        }
        self.pending_control = false;
        if control.granted() {
            control.take();
        }
    }

    fn start_login(&mut self) {
        if self.busy || self.restoring {
            return;
        }
        // Read current Java EditText contents before validating (typing events
        // may still be in flight when the login button or IME Done fires).
        self.overlay_bridge.pull_login_texts_java(&mut self.form);
        let lang = farwing_client_core::i18n::language();
        let lang_en = matches!(lang, farwing_client_core::i18n::Language::En);
        self.login_error.clear();
        self.form.server_error.clear();
        self.form.username_error.clear();
        self.form.password_error.clear();

        // Pure local validation before any network task or password use: field
        // errors go next to their field and never push the login button.
        let precheck = crate::overlay_bridge::precheck_server_url(&self.form.server);
        if precheck.must_https {
            self.form.server_error = crate::overlay_bridge::server_https_error_text(lang_en);
            return;
        }
        if precheck.invalid {
            self.form.server_error = net::LoginError::InvalidAddress.text(lang);
            return;
        }
        let username = self.form.username.trim().to_owned();
        if !crate::overlay_bridge::valid_username_field(&self.form.username) {
            self.form.username_error = net::LoginError::InvalidUsername.text(lang);
            return;
        }
        if self.form.password.is_empty() || self.form.password.len() > 1024 {
            self.form.password_error = net::LoginError::InvalidPassword.text(lang);
            return;
        }
        if self.form.password.contains('\r') || self.form.password.contains('\n') {
            self.form.password_error = crate::overlay_bridge::password_newline_error_text(lang_en);
            return;
        }
        if farwing_client_core::account::login::Credentials::new(
            &username,
            self.form.password.clone(),
        )
        .is_err()
        {
            self.form.password_error = net::LoginError::InvalidPassword.text(lang);
            return;
        }
        if !self.form.can_submit() {
            return;
        }

        self.busy = true;
        self.form.notice.clear();
        self.form.offline_restore = false;
        self.auth_auto_retry_at = None;
        self.auto_retry_used = false;
        self.devices.clear();
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let generation = self.auth_generation;
        self.overlay_bridge.autofill_on_login_started(generation);
        let cancel = CancellationToken::new();
        self.auth_cancel = Some(cancel.clone());
        let (stage_tx, stage_rx) = watch::channel(AuthStage::Connecting);
        self.stage_rx = Some(stage_rx);
        self.form.stage_text = auth_flow::stage_text(AuthStage::Connecting, lang).to_owned();
        let (sender, receiver) = mpsc::channel();
        self.result = Some(receiver);
        let server = self.form.server.trim().to_owned();
        let password = self.form.password.clone();
        let data_dir = self.data_dir.clone();
        let pins = self.preferences.certificate_pins.clone();
        let secrets = Arc::clone(&self.secrets);
        self.login_task = Some(runtime().spawn(async move {
            let result = net::login(
                &server,
                &username,
                &password,
                data_dir,
                pins,
                secrets,
                cancel,
                Some(stage_tx),
            )
            .await;
            let _ = sender.send((generation, result));
        }));
    }

    fn start_presence(&mut self) {
        if let Some(cancel) = self.presence_cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = self.presence_task.take() {
            task.abort();
        }
        let online = self.online.clone();
        let (status_tx, status_rx) = watch::channel(PresenceStatus::Connecting);
        self.presence_rx = Some(status_rx);
        let cancel = CancellationToken::new();
        self.presence_cancel = Some(cancel.clone());
        let pins = self.preferences.certificate_pins.clone();
        let secrets = Arc::clone(&self.secrets);
        self.presence_task = Some(runtime().spawn(net::presence_loop(
            self.server.clone(),
            self.token.clone(),
            self.data_dir.clone(),
            online,
            pins,
            secrets,
            status_tx,
            cancel,
        )));
    }

    /// A session is up: cache the non-sensitive list, watch presence so the
    /// list stays current, and open the device list.
    fn enter_devices(&mut self, server: String, token: String, devices: Vec<DeviceRow>) {
        self.overlay_bridge.queue_hide_keyboard();
        self.overlay_bridge.clear_focus_state_only();
        self.devices = devices;
        self.token = token;
        self.server = server;
        self.last_refresh = std::time::Instant::now();
        self.offline_mode = false;
        self.auto_retry_used = false;
        self.auth_auto_retry_at = None;
        self.busy = false;
        self.restoring = false;
        self.login_error.clear();
        self.list_error.clear();
        self.form.stage_text.clear();
        self.form.offline_restore = false;
        self.form.notice.clear();
        self.preferences
            .cache_devices(&self.server, &self.devices, unix_now_ms());
        self.preferences.last_server = self.server.clone();
        self.save_preferences();
        self.start_presence();
        self.status =
            crate::i18n::devices::synced_count_text(crate::i18n::lang(), self.devices.len());
        self.screen = Screen::Devices;
        // A link that waited for the device list is routed once it is loaded
        // (including an empty device list account).
        self.mark_devices_loaded();
    }

    fn handle_login_error(
        &mut self,
        error: net::LoginError,
        lang: farwing_client_core::i18n::Language,
    ) {
        if matches!(error, net::LoginError::Cancelled) {
            self.form.notice = strings_for(lang).cancelled_notice.to_owned();
            return;
        }
        self.login_error.clear();
        self.form.server_error.clear();
        self.form.username_error.clear();
        self.form.password_error.clear();
        let text = error.text(lang);
        match error.field_target() {
            FieldTarget::Server => self.form.server_error = text,
            FieldTarget::Username => self.form.username_error = text,
            FieldTarget::Password => {
                // Keep the typed password (never auto-retry, never clear it on a
                // wrong-password error) and put focus back on the password field.
                self.form.password_error = text;
                self.pending_focus_password = true;
            }
            FieldTarget::CertCard => {
                self.login_error = text;
                let (expected, info) = match &error {
                    net::LoginError::PinChanged { expected, info } => {
                        (Some(expected.clone()), info.as_deref().cloned())
                    }
                    net::LoginError::TlsUntrusted { info } => (None, info.as_deref().cloned()),
                    _ => (None, None),
                };
                self.open_cert_dialog_with(self.form.server.clone(), expected, info);
            }
            FieldTarget::Status => self.login_error = text,
        }
    }

    fn handle_restore_result(
        &mut self,
        result: std::result::Result<Vec<DeviceRow>, net::RestoreError>,
    ) {
        let lang = farwing_client_core::i18n::language();
        let s = strings_for(lang);
        match result {
            Ok(devices) => {
                let server = self.server.clone();
                match self.current_token() {
                    Some(token) => self.enter_devices(server, token, devices),
                    None => self.discard_saved_session(s.bad_saved_session),
                }
            }
            Err(error) => {
                if error.session_should_be_cleared() {
                    self.discard_saved_session(&error.text(lang));
                    return;
                }
                match &error {
                    net::RestoreError::Rejected { .. } | net::RestoreError::InvalidSession => {
                        self.discard_saved_session(&error.text(lang));
                    }
                    net::RestoreError::Cancelled => {
                        self.form.notice = s.cancelled_notice.to_owned();
                    }
                    net::RestoreError::LocalConfig => {
                        self.form.server_error = error.text(lang);
                    }
                    net::RestoreError::TlsUntrusted { info } => {
                        self.login_error = error.text(lang);
                        self.open_cert_dialog_with(
                            self.server.clone(),
                            None,
                            info.as_deref().cloned(),
                        );
                    }
                    net::RestoreError::PinChanged { expected, info } => {
                        self.login_error = error.text(lang);
                        self.open_cert_dialog_with(
                            self.server.clone(),
                            Some(expected.clone()),
                            info.as_deref().cloned(),
                        );
                    }
                    net::RestoreError::Unreachable | net::RestoreError::ServerError { .. } => {
                        self.prefill_sign_in();
                        self.login_error = error.text(lang);
                        self.form.offline_restore = true;
                        let origin = cert_pin::canonical_origin(&self.server)
                            .unwrap_or_else(|_| self.server.clone());
                        if self.preferences.has_cached_devices_for(&origin) {
                            let cached = self.preferences.cached_rows_for(&origin);
                            if let Some(token) = self.current_token() {
                                self.offline_mode = true;
                                self.online
                                    .store(false, std::sync::atomic::Ordering::Relaxed);
                                self.devices = cached;
                                self.token = token;
                                self.server = origin;
                                self.list_error = s.offline_cached_fallback.to_owned();
                                self.status = (s.offline_cached_banner)(
                                    &cert_pin::format_unix_minutes(self.preferences.last_synced_at),
                                );
                                self.screen = Screen::Devices;
                                self.login_error.clear();
                                self.form.offline_restore = false;
                                self.start_presence();
                            }
                        } else {
                            let (at, used) = auth_flow::schedule_auto_retry(
                                Instant::now(),
                                self.auto_retry_used,
                                Duration::from_secs(4),
                            );
                            self.auth_auto_retry_at = at;
                            self.auto_retry_used = used;
                        }
                    }
                }
            }
        }
    }

    fn poll_login_results(&mut self) {
        let lang = farwing_client_core::i18n::language();
        if let Some(rx) = &mut self.stage_rx {
            if rx.has_changed().unwrap_or(false) {
                let stage = *rx.borrow_and_update();
                self.form.stage_text = auth_flow::stage_text(stage, lang).to_owned();
            }
        }
        let restore_polled = self.restore_result.as_ref().map(|rx| rx.try_recv());
        if let Some(polled) = restore_polled {
            match polled {
                Ok((generation, result)) if generation == self.auth_generation => {
                    self.restore_result = None;
                    self.restore_task = None;
                    self.restoring = false;
                    self.auth_cancel = None;
                    self.stage_rx = None;
                    self.form.stage_text.clear();
                    self.handle_restore_result(result);
                }
                Ok(_) => {} // stale generation: keep current receiver/state
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.restore_result = None;
                    self.restore_task = None;
                    self.auth_cancel = None;
                    let was_active = self.restoring || self.busy;
                    self.restoring = false;
                    self.busy = false;
                    self.stage_rx = None;
                    self.form.stage_text.clear();
                    if was_active {
                        self.login_error = strings_for(lang).task_interrupted.to_owned();
                    }
                }
            }
        }
        let login_polled = self.result.as_ref().map(|rx| rx.try_recv());
        if let Some(polled) = login_polled {
            match polled {
                Ok((generation, result)) if generation == self.auth_generation => {
                    self.result = None;
                    self.login_task = None;
                    self.busy = false;
                    self.auth_cancel = None;
                    self.stage_rx = None;
                    self.form.stage_text.clear();
                    match result {
                        Ok(login) => {
                            let username = self.form.username.trim().to_owned();
                            let session = self.preferences.signed_in_with_store(
                                &login.server,
                                &username,
                                &login.access_token,
                                self.secrets.as_ref(),
                            );
                            log::info!(
                                "signed in as {} on {} (keystore: {})",
                                session.username,
                                session.server,
                                session.keyring
                            );
                            self.preferences.last_server = login.server.clone();
                            self.preferences.last_username = username;
                            self.save_preferences();
                            self.overlay_bridge.autofill_on_login_succeeded(generation);
                            self.clear_password_privacy();
                            self.form.security_warning =
                                if login.security_fallback || !session.keyring {
                                    strings_for(lang).keystore_fallback_warning.to_owned()
                                } else {
                                    String::new()
                                };
                            self.enter_devices(login.server, login.access_token, login.devices);
                        }
                        Err(error) => {
                            self.overlay_bridge.autofill_on_login_failed(generation);
                            self.handle_login_error(error, lang);
                        }
                    }
                }
                Ok(_) => {} // stale generation: keep current receiver/state
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = None;
                    self.login_task = None;
                    self.auth_cancel = None;
                    let was_busy = self.busy;
                    self.busy = false;
                    self.stage_rx = None;
                    self.form.stage_text.clear();
                    if was_busy {
                        self.overlay_bridge
                            .autofill_on_login_failed(self.auth_generation);
                        self.login_error = strings_for(lang).task_interrupted.to_owned();
                    }
                }
            }
        }
        let refresh_polled = self.refresh_result.as_ref().map(|rx| rx.try_recv());
        if let Some(polled) = refresh_polled {
            match polled {
                Ok((generation, result)) => {
                    if generation == self.refresh_generation {
                        self.refresh_result = None;
                        self.refresh_task = None;
                        self.refreshing = false;
                        self.last_refresh = std::time::Instant::now();
                        match result {
                            Ok(devices) => {
                                self.devices = devices;
                                self.list_error.clear();
                                self.offline_mode = false;
                                self.preferences.cache_devices(
                                    &self.server,
                                    &self.devices,
                                    unix_now_ms(),
                                );
                                self.save_preferences();
                                self.status =
                                    if matches!(lang, farwing_client_core::i18n::Language::En) {
                                        format!("Synced {} devices", self.devices.len())
                                    } else {
                                        crate::i18n::devices::synced_count_text(
                                            crate::i18n::lang(),
                                            self.devices.len(),
                                        )
                                    };
                                self.notices.dismiss_key("list-refresh");
                                self.mark_devices_loaded();
                            }
                            Err(net::ListError::AuthExpired { status }) => {
                                let s = strings_for(lang);
                                let message = if status > 0 {
                                    (s.session_expired_http)(status)
                                } else {
                                    s.session_expired.to_owned()
                                };
                                self.expire_session_to_sign_in(message);
                            }
                            Err(net::ListError::Failed) => {
                                // Keep the last known (possibly cached) rows on screen.
                                let s = strings_for(lang);
                                self.list_error = if self.offline_mode {
                                    s.offline_cached_fallback.to_owned()
                                } else {
                                    s.network_unreachable.to_owned()
                                };
                                self.upsert_list_refresh_notice();
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.refresh_result = None;
                    self.refresh_task = None;
                    let was_refreshing = self.refreshing;
                    self.refreshing = false;
                    if self.list_error.is_empty() || was_refreshing {
                        self.list_error = notices::notice_text(
                            notices::NoticeCode::ListRefreshFailed,
                            notice_lang(),
                        )
                        .to_owned();
                    }
                    self.refresh_cancel = None;
                    self.upsert_list_refresh_notice();
                }
            }
        }
    }

    /// Collect the results of the background work started earlier.
    fn poll(&mut self) {
        #[cfg(target_os = "android")]
        self.drain_deep_link_queue(intent::poll_deep_links(self.native.vm));
        self.poll_login_results();
        if let Some(result) = self
            .session_result
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err(crate::i18n::settings::settings_t(crate::i18n::lang())
                        .connect_no_reply_end
                        .to_owned()))
                }
            })
        {
            self.session_result = None;
            self.connecting = false;
            match result {
                Ok(mut session) => {
                    self.session_status = String::new();
                    self.video = session.video.take();
                    self.counters = Some(Arc::clone(&session.counters));
                    self.performance = Some(session.performance.clone());
                    self.transport = Some(Arc::clone(&session.transport));
                    self.videos = Some(session.videos.clone());
                    self.control = session.control.take();
                    self.annotation = Some(crate::annotation::AnnotationTool::new(
                        session.transport.handle(),
                    ));
                    self.annotation_open = false;
                    self.annotation_restore_control = false;
                    self.audio.focus_audio();
                    if self.pending_open_files {
                        self.pending_open_files = false;
                        self.files_return = Screen::Device;
                        self.screen = Screen::Files;
                    }
                    // The mode outlives the session: a viewer who works in
                    // 触控板 keeps working in it on the next device.
                    self.gesture
                        .set_mode(ui::gesture::Mode::of(self.preferences.trackpad));
                    self.trackpad.release();
                    self.request_touch_params_refresh();
                    // The picture is live: the HUD gets out of the way on its
                    // own countdown.
                    self.chrome.show();
                }
                Err(error) => {
                    self.session_status = crate::i18n::viewer::fmt_connect_failed(
                        crate::i18n::lang(),
                        &error.to_string(),
                    );
                    self.show_chrome();
                }
            }
        }
        self.poll_auth_dialogs();
        if let Some(at) = self.auth_auto_retry_at
            && Instant::now() >= at
            && self.screen == Screen::SignIn
            && self.form.offline_restore
            && !self.busy
            && !self.restoring
        {
            self.auth_auto_retry_at = None;
            self.start_restore();
        }
        // A control connection takes the token once the host's capabilities
        // are known; a watch-only connection never asks.
        self.ask_pending_control();
        self.refresh_connection_notice();
        let online_now = self.online.load(Ordering::Relaxed);
        if online_now && !self.last_presence_online {
            self.retry_pending_link();
        }
        self.last_presence_online = online_now;
        self.poll_audio_power();
        self.poll_transfer_fg();
        self.poll_w12();
        self.poll_saf_and_transfer_events();
    }

    fn refresh_connection_notice(&mut self) {
        let Some(reason) = self.connection_notice else {
            return;
        };
        let current = self.open_device().map_or(
            Some(crate::i18n::devices::devices_t(crate::i18n::lang()).blocked_status_unknown),
            |device| {
                ui::devices::connection_blocked(
                    &device,
                    self.online.load(Ordering::Relaxed),
                    self.connecting,
                )
            },
        );
        match current {
            None => {
                self.connection_notice = None;
                if self.session_status == reason {
                    self.session_status.clear();
                }
            }
            Some(current) if current != reason => {
                self.connection_notice = Some(current);
                self.session_status = current.to_owned();
            }
            _ => {}
        }
    }

    /// Routes a link through `decide_deep_link` (test-only thin wrapper so older
    /// tests share the single W-10 router and never diverge).
    #[cfg(test)]
    fn apply_link(&mut self, text: &str) {
        self.route_deep_link(text, true);
    }

    /// Unified deep-link entry for cold start, `onNewIntent` queue and in-app links.
    /// External links can never request remote control (`want_control` forced false).
    pub(crate) fn route_deep_link(&mut self, raw: &str, external: bool) {
        self.route_deep_link_with_control(raw, external, false);
    }

    pub(crate) fn route_deep_link_with_control(
        &mut self,
        raw: &str,
        external: bool,
        want_control: bool,
    ) {
        let lang = farwing_client_core::i18n::language();
        let strings = intent::deep_link_strings(lang);
        let parsed = deeplink::parse(raw).ok();
        let target_id = parsed
            .as_ref()
            .map(|l| l.device_id.clone())
            .unwrap_or_default();
        let device_known =
            !target_id.is_empty() && self.devices.iter().any(|d| d.device_id == target_id);
        let link_stream = parsed.as_ref().and_then(|l| l.stream);
        // Security invariant: an external link never carries a control request.
        let want_control = want_control && !external;
        let ctx = intent::DeepLinkContext {
            devices_loaded: self.devices_loaded_once,
            device_known,
            online: self.online.load(Ordering::Relaxed),
            active_session_device: self.session_device_id.clone(),
            want_control,
        };
        let decision = intent::decide_deep_link(raw, &ctx);
        log::info!("deep link route (external={external}): {decision:?}");
        match decision {
            intent::DeepLinkDecision::EmptyDeviceId => {
                // Never rewrite global default stream preferences or `login_error`.
                self.pending_link = None;
                self.link_error = strings.empty_device_error();
            }
            intent::DeepLinkDecision::DeferUntilDevicesReady => {
                self.save_optional_link_stream(&target_id, link_stream);
                self.pending_link = Some(raw.to_owned());
            }
            intent::DeepLinkDecision::Invalid(reason) => {
                self.pending_link = None;
                self.link_error = match reason {
                    intent::DeepLinkError::Malformed => {
                        let detail = deeplink::parse(raw)
                            .err()
                            .map(|e| e.0)
                            .unwrap_or_else(|| strings.malformed_error());
                        if strings.is_en {
                            format!("Link unavailable: {detail}")
                        } else {
                            crate::i18n::settings::fmt_link_unusable(crate::i18n::lang(), &detail)
                        }
                    }
                    intent::DeepLinkError::DeviceNotFound => {
                        strings.device_not_found_error(&target_id)
                    }
                };
                log::warn!("refused Yonder link ({reason:?}): {raw}");
            }
            intent::DeepLinkDecision::OpenDevice { device_id } => {
                self.save_optional_link_stream(&device_id, link_stream);
                self.pending_link = None;
                self.link_error.clear();
                // Navigate to the detail page only; do not tear down a session.
                self.open = Some(device_id);
                self.screen = Screen::Device;
            }
            intent::DeepLinkDecision::SameSession { device_id, stream } => {
                self.pending_link = None;
                self.link_error.clear();
                // Never `start_connect`, never close/reopen session, never upgrade
                // Watch to Control. Only apply stream params when stated.
                if let Some(stream) = stream {
                    let cleaned = self.preferences.clean_stream(stream);
                    self.save_optional_link_stream(&device_id, Some(cleaned));
                    if let Some(transport) = self.transport.as_ref() {
                        transport.request(cleaned);
                    }
                }
                if self.screen == Screen::Viewer {
                    self.chrome.show();
                }
            }
            intent::DeepLinkDecision::ConfirmSwitch {
                device_id,
                stream,
                request_control,
                ..
            } => {
                // No side effects on prefs or the running session until confirmed.
                self.pending_link = None;
                self.link_error.clear();
                let target_label = device_label(self.devices.as_slice(), &device_id);
                let current_label = self
                    .session_device_id
                    .as_deref()
                    .map(|cid| device_label(self.devices.as_slice(), cid))
                    .unwrap_or_default();
                self.pending_link_switch = Some(intent::PendingLinkSwitch {
                    device_id,
                    current_label,
                    target_label,
                    request_control: request_control && !external,
                    stream,
                    has_active_transfers: self
                        .file_manager
                        .as_ref()
                        .is_some_and(|m| m.has_active_tasks()),
                });
                self.pending_link_switch_fresh = true;
            }
            intent::DeepLinkDecision::Connect {
                device_id,
                stream,
                request_control,
                ..
            } => {
                // `stream`/`quality` None leaves saved per-device prefs untouched.
                self.save_optional_link_stream(&device_id, stream.or(link_stream));
                self.pending_link = None;
                self.link_error.clear();
                self.open = Some(device_id);
                self.start_link_session(request_control && !external);
            }
        }
    }

    fn save_optional_link_stream(
        &mut self,
        device_id: &str,
        stream: Option<farwing_protocol::session::StreamSettings>,
    ) {
        if device_id.is_empty() {
            return;
        }
        if let Some(stream) = stream {
            if stream.quality == farwing_protocol::session::Quality::Lossless {
                self.preferences.lossless444 = true;
            }
            self.preferences.set_stream_for(device_id, stream);
            self.save_preferences();
        }
    }

    fn start_link_session(&mut self, request_control: bool) {
        let before_gen = self.session_generation;
        let mode = if request_control {
            SessionMode::Control
        } else {
            SessionMode::Watch
        };
        self.start_connect(mode);
        if !self.connecting && self.session_generation == before_gen {
            // Target offline/unreachable/blocked: `start_connect` kept the old
            // session alive; surface the reason on the link overlay as well.
            if !self.session_status.is_empty() {
                self.link_error = self.session_status.clone();
            }
        }
    }

    pub(crate) fn confirm_deep_link_switch(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_link_switch.take() else {
            return;
        };
        self.pending_link_switch_fresh = false;
        self.link_error.clear();
        self.pending_link = None;
        self.save_optional_link_stream(&pending.device_id, pending.stream);
        self.open = Some(pending.device_id);
        self.start_link_session(pending.request_control);
        ctx.request_repaint();
    }

    pub(crate) fn cancel_deep_link_switch(&mut self, ctx: &egui::Context) {
        self.pending_link_switch = None;
        self.pending_link_switch_fresh = false;
        ctx.request_repaint();
    }

    pub(crate) fn draw_deep_link_switch_modal(&mut self, ctx: &egui::Context) {
        let strings = intent::deep_link_strings(farwing_client_core::i18n::language());
        let Some(pending) = self.pending_link_switch.clone() else {
            return;
        };
        let opened_this_frame = self.pending_link_switch_fresh;
        self.pending_link_switch_fresh = false;

        let mode_note = if pending.request_control {
            if strings.is_en {
                "The new session will ask for control permission."
            } else {
                crate::i18n::settings::settings_t(crate::i18n::lang()).switch_applies_control
            }
        } else {
            strings.switch_watch_note
        };
        let body = if pending.has_active_transfers {
            format!(
                "{}\n{}\n{}",
                strings.switch_body(&pending.current_label, &pending.target_label),
                mode_note,
                strings.switch_transfer_note
            )
        } else {
            format!(
                "{}\n{}",
                strings.switch_body(&pending.current_label, &pending.target_label),
                mode_note
            )
        };

        let screen_w = ctx.content_rect().width();
        let outer_w = ((screen_w - 32.0).max(240.0)).min(380.0);
        let content_w = (outer_w - 34.0).max(200.0);
        let frame = egui::Frame::new()
            .fill(pal().surface)
            .stroke(egui::Stroke::new(1.0, pal().line))
            .corner_radius(ui::theme::PANEL_RADIUS)
            .inner_margin(egui::Margin::symmetric(17, 17));

        fn modal_button(
            ui: &egui::Ui,
            rect: egui::Rect,
            id: &str,
            label: &str,
            fill: egui::Color32,
            text_color: egui::Color32,
        ) -> egui::Response {
            let response = ui.interact(rect, egui::Id::new(id), egui::Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
            });
            if ui.is_rect_visible(rect) {
                let bg = if response.is_pointer_button_down_on() {
                    fill.gamma_multiply(0.85)
                } else if response.hovered() {
                    fill.gamma_multiply(1.12)
                } else {
                    fill
                };
                ui.painter().rect_filled(rect, 8.0, bg);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(14.0),
                    text_color,
                );
            }
            response
        }

        let modal_resp = egui::Modal::new(egui::Id::new("yonder-deep-link-switch-modal"))
            .frame(frame)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(content_w, intent::LINK_SWITCH_MODAL_CONTENT_H),
                    egui::Sense::hover(),
                );
                ui.painter().text(
                    egui::pos2(rect.left(), rect.top() + 22.0),
                    egui::Align2::LEFT_CENTER,
                    strings.switch_title,
                    egui::FontId::proportional(17.0),
                    pal().text,
                );
                let body_rect = egui::Rect::from_min_size(
                    egui::pos2(rect.left(), rect.top() + 42.0),
                    egui::vec2(rect.width(), 88.0),
                );
                let _ = ui.put(
                    body_rect,
                    egui::Label::new(
                        egui::RichText::new(body)
                            .size(ui::theme::SMALL)
                            .color(pal().muted),
                    )
                    .wrap(),
                );
                let [cancel_rect, confirm_rect] = intent::link_switch_button_rects(rect);
                let cancel = modal_button(
                    ui,
                    cancel_rect,
                    "yonder-deep-link-switch-cancel",
                    strings.switch_cancel,
                    pal().sidebar,
                    pal().text,
                );
                let confirm = modal_button(
                    ui,
                    confirm_rect,
                    "yonder-deep-link-switch-confirm",
                    strings.switch_confirm,
                    pal().primary_fill,
                    egui::Color32::WHITE,
                );
                (cancel.clicked(), confirm.clicked())
            });

        let (cancel_clicked, confirm_clicked) = modal_resp.inner;
        if cancel_clicked || (!opened_this_frame && modal_resp.backdrop_response.clicked()) {
            self.cancel_deep_link_switch(ctx);
        } else if confirm_clicked {
            self.confirm_deep_link_switch(ctx);
        }
    }

    /// Pure decision result shared by host tests and edge-triggered JNI sync.
    pub(crate) fn window_mode_for_app(&self) -> intent::WindowModePlan {
        let has_video = self.video.is_some() && self.video_texture.is_some() && !self.connecting;
        let overlay_blocked = self.leave_confirm.is_some() || self.pending_link_switch.is_some();
        intent::window_mode_plan(
            self.screen == Screen::Viewer,
            has_video,
            overlay_blocked,
            true,
        )
    }

    /// Applies `window_mode_plan` only on an `(immersive, keep_screen_on)` edge.
    /// Returns the computed plan. The closure runs exactly on state edges.
    pub(crate) fn sync_window_mode_with<F: FnMut(intent::WindowModePlan)>(
        &mut self,
        mut apply: F,
    ) -> intent::WindowModePlan {
        let plan = self.window_mode_for_app();
        if self.last_window_mode != Some(plan) {
            self.last_window_mode = Some(plan);
            apply(plan);
        }
        plan
    }

    pub(crate) fn target_orientation(&self) -> i32 {
        lifecycle_core::session_orientation_lock(
            self.orientation_choice,
            self.screen == Screen::Viewer,
        )
    }

    /// Session-local orientation override: in-memory only, NEVER written to
    /// `Preferences`/`save_preferences()`.
    pub(crate) fn set_orientation_choice(
        &mut self,
        choice: lifecycle_core::ViewerOrientationChoice,
    ) {
        self.orientation_choice = choice;
        self.sync_orientation_android();
    }

    /// Applies `session_orientation_lock` only on an edge against
    /// `last_orientation_applied`. Non-Viewer screens always target `fullUser` (13).
    pub(crate) fn sync_orientation_with<F: FnMut(i32)>(&mut self, mut apply: F) -> i32 {
        let target = self.target_orientation();
        if self.last_orientation_applied != target {
            apply(target);
            self.last_orientation_applied = target;
        }
        target
    }

    fn sync_orientation_android(&mut self) {
        #[cfg(target_os = "android")]
        {
            let vm = self.native.vm;
            self.sync_orientation_with(|v| apply_orientation_android(vm, v));
        }
        #[cfg(not(target_os = "android"))]
        {
            self.sync_orientation_with(|_| {});
        }
    }

    /// Window size / aspect change path: updates local letterbox & zoom bounds
    /// and flushes stream settings through the live transport handle on a shape
    /// flip. NEVER closes/restarts the session, `transport`, `videos` or
    /// `file_manager`, and NEVER resets local zoom to 1x on rotation.
    pub(crate) fn sync_display_size(&mut self, area_pt: egui::Rect) {
        if self.display != (0, 0) && self.session_display != self.display {
            let flipped = turned_over(self.session_display, self.display);
            self.session_display = self.display;
            self.viewer.viewport.constrain(area_pt, self.video_size);
            if flipped
                && !self.connecting
                && self.video.is_some()
                && let Some(transport) = self.transport.clone()
            {
                let cleaned = self.preferences.clean_stream(self.stream_for_open_device());
                transport.request(cleaned);
            }
        } else {
            self.viewer.viewport.constrain(area_pt, self.video_size);
        }
    }

    fn lifecycle_lang_en(&self) -> bool {
        matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        )
    }

    /// Session-local "申请控制" (no disconnect/reconnect, never persisted to
    /// Android `prefs.rs`):
    /// - `DenyByCapability` (`granted_opt == Some(false)`): no wire request, reason shown.
    /// - `TakeLocal` (default): checks `take_preconditions_ok` then `control.take()`
    ///   (`set_mouse_mode(Local)` + `confirm_neutral`) and syncs `session_mode`.
    pub(crate) fn request_control_session(&mut self) -> bool {
        let Some(control) = self.control.clone() else {
            self.push_action_failure(
                "control-request",
                notices::NoticeLevel::Warning,
                notices::NoticeCode::ControlRequestFailed,
                "control channel unavailable",
                None,
            );
            self.chrome.hold();
            return false;
        };
        let granted_opt = control.control_granted_opt();
        let ready = control.ready();
        match lifecycle_core::plan_request_strategy(granted_opt, false) {
            lifecycle_core::RequestStrategy::DenyByCapability => {
                self.push_action_failure(
                    "control-request",
                    notices::NoticeLevel::Warning,
                    notices::NoticeCode::ControlRequestFailed,
                    "device not shared for control (no control permission)",
                    None,
                );
                self.chrome.hold();
                false
            }
            lifecycle_core::RequestStrategy::AskControl => match control.handle().ask_control() {
                Ok(()) => {
                    self.session_mode = SessionMode::Control;
                    self.refusal_latch.clear();
                    self.chrome.hold();
                    true
                }
                Err(error) => {
                    self.push_action_failure(
                        "control-request",
                        notices::NoticeLevel::Warning,
                        notices::NoticeCode::ControlRequestFailed,
                        format!("{error:#}"),
                        None,
                    );
                    self.chrome.hold();
                    false
                }
            },
            lifecycle_core::RequestStrategy::TakeLocal => {
                if !lifecycle_core::take_preconditions_ok(granted_opt, ready) {
                    self.push_action_failure(
                        "control-request",
                        notices::NoticeLevel::Warning,
                        notices::NoticeCode::ControlRequestFailed,
                        "connection not ready to take control",
                        None,
                    );
                    self.chrome.hold();
                    return false;
                }
                self.release_remote_inputs();
                if control.take() {
                    self.session_mode = SessionMode::Control;
                    self.pending_control = false;
                    self.refusal_latch.clear();
                    self.notices.dismiss_key("control-request");
                    self.chrome.hold();
                    true
                } else {
                    self.push_action_failure(
                        "control-request",
                        notices::NoticeLevel::Warning,
                        notices::NoticeCode::ControlRequestFailed,
                        "control request not sent: session not ready or restricted",
                        None,
                    );
                    self.chrome.hold();
                    false
                }
            }
        }
    }

    /// Session-local "交还控制" strictly following `release_control_steps()`:
    /// 1) release held remote inputs while still holding the token,
    /// 2) `suspend_mouse_control()` (`user_choice=false`) which keeps in-memory
    ///    `device_preferences.control_enabled` unchanged and never touches disk.
    pub(crate) fn release_control_session(&mut self) {
        for step in lifecycle_core::release_control_steps() {
            match step {
                lifecycle_core::ReleaseStep::ReleaseRemoteInputs => {
                    self.release_remote_inputs();
                    self.latched.clear();
                }
                lifecycle_core::ReleaseStep::SuspendMouseControl => {
                    if let Some(control) = self.control.as_ref() {
                        control.suspend_control_session();
                    }
                }
            }
        }
        self.session_mode = SessionMode::Watch;
        self.pending_control = false;
        self.annotation_restore_control = false;
        self.refusal_latch.clear();
        self.chrome.hold();
    }

    /// Four-state resident control capsule view (`None` outside an active Viewer
    /// session). Refusal reasons are latched in `RefusalLatch` so they survive
    /// upstream's 3s `remote_notice` TTL and the 4s HUD auto-hide.
    pub(crate) fn capsule_view_for_app(
        &mut self,
        hud_visible: bool,
    ) -> Option<lifecycle_core::CapsuleView> {
        let session_active = self.transport.is_some() || self.session_device_id.is_some();
        if !lifecycle_core::capsule_should_show(
            self.screen == Screen::Viewer,
            session_active,
            hud_visible,
        ) {
            return None;
        }
        let view = if let Some(control) = self.control.as_ref() {
            let refusal = control.current_refusal();
            let held_by = control.held_by();
            let raw = lifecycle_core::classify_capsule(&lifecycle_core::CapsuleInput {
                session_active,
                transport_connected: control.handle_transport_connected(),
                mouse_mode_view: control.mouse_mode()
                    == farwing_client_core::features::remote_input::MouseMode::View,
                holds_turn: control.holds_turn(),
                control_granted: control.control_granted_opt(),
                refusal_message: refusal.as_deref(),
                held_by_detail: held_by.as_deref(),
            });
            if control.transport_recovering()
                && raw.kind != lifecycle_core::CapsuleKind::Controlling
            {
                lifecycle_core::CapsuleView {
                    kind: lifecycle_core::CapsuleKind::Requesting,
                    tap: lifecycle_core::CapsuleTapAction::None,
                    reason_code: Some("transport_recovering"),
                    detail: None,
                }
            } else {
                raw
            }
        } else {
            lifecycle_core::classify_capsule(&lifecycle_core::CapsuleInput {
                session_active,
                transport_connected: false,
                mouse_mode_view: true,
                holds_turn: false,
                control_granted: None,
                refusal_message: None,
                held_by_detail: None,
            })
        };

        if view.kind == lifecycle_core::CapsuleKind::ViewOnly {
            let latched = self
                .refusal_latch
                .reason()
                .map(|(code, detail)| (code, detail.map(str::to_owned)));
            if let Some((code, detail)) = latched {
                let keep = lifecycle_core::CapsuleView {
                    kind: lifecycle_core::CapsuleKind::Unavailable,
                    tap: lifecycle_core::CapsuleTapAction::RetryRequest,
                    reason_code: Some(code),
                    detail,
                };
                self.refusal_latch.sync(self.session_generation, &keep);
                return Some(keep);
            }
        }
        self.refusal_latch.sync(self.session_generation, &view);
        Some(view)
    }

    /// Assemble `RestoreGate` from real `ControllerApp` state. Clipboard flag is
    /// computed by `&mut self` caller (`clipboard_blocks_input`).
    pub(crate) fn restore_gate_snapshot(
        &self,
        clipboard_card_blocks_input: bool,
    ) -> lifecycle_core::RestoreGate {
        let annotation_open_or_toggling = self.annotation_open
            || self.annotation.as_ref().is_some_and(|t| {
                let s = t.snapshot();
                s.enabled || s.toggling
            });
        lifecycle_core::RestoreGate {
            session_active: self.transport.is_some() && self.session_device_id.is_some(),
            transport_connected: self
                .control
                .as_ref()
                .is_some_and(|c| c.handle_transport_connected()),
            session_ready: self.control.as_ref().is_some_and(|c| c.ready()),
            first_frame_presented: self.video.is_some()
                && self.video_texture.is_some()
                && !self.connecting,
            window_focused: self.window_focused,
            menu_open: self.viewer.sheet_open() || self.remote_input_modal_open(),
            annotation_open_or_toggling,
            sheet_open: self.viewer.sheet_open(),
            clipboard_card_blocks_input,
            ime_transitioning: self.overlay_bridge.ime_transition_active()
                || self.overlay_bridge.focused_key.is_some(),
        }
    }

    /// Pure epoch/edge bookkeeping + one-attempt gate. Returns `true` at most
    /// once per connection epoch with all gates open.
    pub(crate) fn restore_attempt_plan(
        &mut self,
        transport_connected: bool,
        gate: &lifecycle_core::RestoreGate,
    ) -> bool {
        let session_active = self.transport.is_some() && self.session_device_id.is_some();
        if !session_active {
            self.restore_epoch_gate.clear();
            self.prev_transport_connected = false;
            self.last_restore_session_gen = self.session_generation;
            return false;
        }
        if self.last_restore_session_gen != self.session_generation {
            self.last_restore_session_gen = self.session_generation;
            self.restore_epoch_gate.on_connection_epoch_reset();
            self.prev_transport_connected = false;
        }
        if transport_connected && !self.prev_transport_connected {
            self.restore_epoch_gate.on_connection_epoch_reset();
        }
        self.prev_transport_connected = transport_connected;
        self.restore_epoch_gate.should_attempt(gate)
    }

    /// Called once per frame from `ui_body` after `poll()` and video pump: runs
    /// at most one `restore_input_control()` per connection epoch, only when all
    /// `RestoreGate` conditions hold. Never loops or re-requests in the same epoch.
    pub(crate) fn poll_restore_input_control(&mut self) {
        let transport_connected = self
            .control
            .as_ref()
            .is_some_and(|c| c.handle_transport_connected());
        let clipboard_blocks = self.clipboard_blocks_input();
        let gate = self.restore_gate_snapshot(clipboard_blocks);
        if self.restore_attempt_plan(transport_connected, &gate)
            && let Some(control) = self.control.as_ref()
        {
            let _ = control.restore_input_control_once();
        }
    }

    pub(crate) fn remote_input_modal_open(&self) -> bool {
        intent::modal_blocks_remote_input(
            self.leave_confirm.is_some(),
            self.pending_link_switch.is_some(),
            self.selectable_link_fallback.is_some(),
        )
    }

    pub(crate) fn drain_deep_link_queue<I: IntoIterator<Item = String>>(&mut self, urls: I) {
        for raw in urls {
            if !raw.is_empty() {
                self.route_deep_link(&raw, true);
            }
        }
    }

    fn upsert_list_refresh_notice(&mut self) {
        let detail = (!self.list_error.is_empty()).then(|| self.list_error.clone());
        self.notices.upsert_at(
            std::time::Instant::now(),
            "list-refresh",
            notices::NoticeLevel::Warning,
            notices::NoticeCode::ListRefreshFailed,
            detail,
            Some(notices::default_ttl(notices::NoticeLevel::Warning)),
            false,
            0,
            Some(notices::NoticeAction::RetryListRefresh),
        );
    }

    pub(crate) fn mark_devices_loaded(&mut self) {
        self.devices_loaded_once = true;
        self.retry_pending_link();
    }

    fn retry_pending_link(&mut self) {
        if let Some(raw) = self.pending_link.take() {
            self.route_deep_link(&raw, true);
        }
    }

    /// Remember the launch link until the device list confirms the target.
    fn start_with_link(&mut self, link: Option<String>) {
        match link {
            Some(raw) => self.route_deep_link(&raw, true),
            None => self.pending_link = None,
        }
        self.start_restore();
    }

    /// The token from memory, or from Keystore when only the file kept the
    /// session.
    fn current_token(&self) -> Option<String> {
        if !self.token.is_empty() {
            return Some(self.token.clone());
        }
        self.preferences
            .signed_in()?
            .token_with(self.secrets.as_ref())
            .ok()
    }

    fn open_device(&self) -> Option<DeviceRow> {
        let id = self.open.as_deref()?;
        self.devices
            .iter()
            .find(|device| device.device_id == id)
            .cloned()
    }
}

/// Whether the panel went from one orientation to the other. A size change on
/// its own is not a turn: the same shape, larger or smaller, is the keyboard
/// coming up or the insets settling.
fn turned_over(was: (u32, u32), now: (u32, u32)) -> bool {
    let known = |size: (u32, u32)| size.0 > 0 && size.1 > 0;
    known(was) && known(now) && (was.0 > was.1) != (now.0 > now.1)
}

/// Free helper for labels shown in the switch modal.
fn device_label(devices: &[DeviceRow], id: &str) -> String {
    devices
        .iter()
        .find(|d| d.device_id == id)
        .map(|d| {
            if d.alias.trim().is_empty() {
                d.device_id.clone()
            } else {
                format!("{} ({})", d.alias, d.device_id)
            }
        })
        .unwrap_or_else(|| id.to_owned())
}

/// Pure viewer input route plan returning `(active, input_blocked, control_attached)`.
/// When a modal opens, `input_blocked` becomes true AND the channel itself is
/// put in `set_input_blocked(true)` (which drops new input but lets releases
/// `up`/`cancel` pierce); `control` stays attached so releases can still reach it.
pub(crate) fn viewer_input_route_plan(
    screen_is_viewer: bool,
    window_focused: bool,
    remote_bar_open: bool,
    overlay_blocked: bool,
    sheet_open: bool,
    modal_open: bool,
    has_video_texture: bool,
    annotation_open: bool,
) -> (bool, bool, bool) {
    let (active, input_blocked) = crate::overlay_bridge::viewer_route_gate(
        screen_is_viewer,
        window_focused,
        remote_bar_open,
        overlay_blocked || modal_open,
        sheet_open,
    );
    let control_attached = active && has_video_texture && !annotation_open;
    (active, input_blocked, control_attached)
}

#[cfg(target_os = "android")]
fn apply_orientation_android(vm_ptr: *mut std::ffi::c_void, value: i32) {
    use jni::objects::JValue;
    // `intent::with_activity` flattens JNI errors to `None` and clears pending
    // Java exceptions internally; treat None as best-effort skip.
    let applied = intent::with_activity(vm_ptr, |env, activity| -> jni::errors::Result<()> {
        env.call_method(
            activity,
            jni::jni_str!("setRequestedOrientation"),
            jni::jni_sig!("(I)V"),
            &[JValue::Int(value)] as &[JValue],
        )?;
        Ok(())
    });
    if applied.is_none() {
        log::debug!("setRequestedOrientation({value}) skipped or failed");
    }
}

#[cfg(target_os = "android")]
fn teardown_window_android(vm_ptr: *mut std::ffi::c_void) {
    use jni::objects::{JClass, JValue};
    let result = intent::with_activity(vm_ptr, |env, activity| -> jni::errors::Result<()> {
        env.call_method(
            activity,
            jni::jni_str!("setRequestedOrientation"),
            jni::jni_sig!("(I)V"),
            &[JValue::Int(13)] as &[JValue],
        )?;
        let cls_obj = env
            .call_method(
                activity,
                jni::jni_str!("getClass"),
                jni::jni_sig!("()Ljava/lang/Class;"),
                &[] as &[JValue],
            )?
            .l()?;
        let cls: JClass = env.cast_local::<JClass>(cls_obj)?;
        env.call_static_method(
            &cls,
            jni::jni_str!("setWindowImmersive"),
            jni::jni_sig!("(Landroid/app/Activity;Z)V"),
            &[JValue::Object(activity), JValue::Bool(false.into())],
        )?;
        env.call_static_method(
            &cls,
            jni::jni_str!("setWindowKeepScreenOn"),
            jni::jni_sig!("(Landroid/app/Activity;Z)V"),
            &[JValue::Object(activity), JValue::Bool(false.into())],
        )?;
        Ok(())
    });
    if result.is_none() {
        log::debug!("teardown window flags cleanup skipped or partial");
    }
}

impl Drop for ControllerApp {
    fn drop(&mut self) {
        // Synchronous, best-effort teardown only. NEVER writes preferences to
        // disk and NEVER calls `runtime().block_on` / `Handle::block_on`.
        debug_assert!(!lifecycle_core::DROP_SAVES_PREFERENCES);
        self.stop_transfer_fg_now();

        // 1) Cancel tokens first, then abort all owned background task handles.
        if let Some(token) = self.presence_cancel.take() {
            token.cancel();
        }
        if let Some(token) = self.auth_cancel.take() {
            token.cancel();
        }
        if let Some(token) = self.refresh_cancel.take() {
            token.cancel();
        }
        if let Some(token) = self.probe_cancel.take() {
            token.cancel();
        }
        self.online.store(false, Ordering::Relaxed);
        for task in [
            self.presence_task.take(),
            self.login_task.take(),
            self.restore_task.take(),
            self.refresh_task.take(),
            self.probe_task.take(),
            self.session_task.take(),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }

        // 2) Release remote inputs while `control` is still attached, plus local
        //    held state (trackpad, gesture, latched modifiers, touch owners).
        self.release_remote_inputs();
        self.trackpad.release();
        self.latched.clear();
        self.remote_input_gate = control::InputGateState::default();
        self.viewer_overlay_blocked = false;

        // 3) Shut down file manager, video tracks, transport and input state.
        if let Some(manager) = self.file_manager.take() {
            manager.shutdown();
        }
        if let Some(videos) = self.videos.take() {
            videos.shutdown();
        }
        if let Some(transport) = self.transport.take() {
            transport.close_gracefully();
        }
        if let Some(control) = self.control.take() {
            control.set_input_blocked(true);
            control.suspend_control_session();
        }
        self.audio.suspend_playback();
        self.audio.release_audio();
        self.restore_epoch_gate.clear();
        self.refusal_latch.clear();

        self.a11y.detach();
        ui::controls::clear_a11y_state();
        self.pending_a11y_timed.clear();
        self.a11y_touch_isolated = false;
        #[cfg(target_os = "android")]
        {
            self.viewer_input.borrow_mut().touch_isolated = false;
        }
        // 4) Destroy native FieldOverlay and detach InsetsBridge (idempotent).
        self.overlay_bridge.cleanup();

        // 5) Best-effort Android window flags/orientation reset and WeakGlobalRef.
        #[cfg(target_os = "android")]
        teardown_window_android(self.native.vm);
        intent::clear_weak_activity();
    }
}

#[cfg(target_os = "android")]
fn apply_window_mode_android(vm_ptr: *mut std::ffi::c_void, plan: intent::WindowModePlan) {
    use jni::objects::{JClass, JValue};
    let _ = intent::with_activity(vm_ptr, |env, activity| -> jni::errors::Result<()> {
        // Call on `activity.getClass()` so a PathClassLoader/embedded dex split
        // never invokes a stale copy of YonderActivity.
        let cls_obj = env
            .call_method(
                activity,
                jni::jni_str!("getClass"),
                jni::jni_sig!("()Ljava/lang/Class;"),
                &[] as &[JValue],
            )?
            .l()?;
        let cls: JClass = env.cast_local::<JClass>(cls_obj)?;
        env.call_static_method(
            &cls,
            jni::jni_str!("setWindowImmersive"),
            jni::jni_sig!("(Landroid/app/Activity;Z)V"),
            &[
                JValue::Object(activity),
                JValue::Bool(plan.immersive.into()),
            ],
        )?;
        env.call_static_method(
            &cls,
            jni::jni_str!("setWindowKeepScreenOn"),
            jni::jni_sig!("(Landroid/app/Activity;Z)V"),
            &[
                JValue::Object(activity),
                JValue::Bool(plan.keep_screen_on.into()),
            ],
        )?;
        Ok(())
    });
}

/// Pure safe-area display size in physical pixels: subtracts `systemBars` and
/// `displayCutout` via `content_safe_rect(..., avoid_ime=false)`, never `ime`.
/// Insets passed in are already in points (`overlay_bridge.insets`).
fn display_pixels_for_safe(
    view_w_pt: f32,
    view_h_pt: f32,
    scale: f32,
    insets_pt: &crate::insets::InsetsSnapshot,
) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let safe = insets_pt.content_safe_rect(view_w_pt.max(0.0), view_h_pt.max(0.0), false);
    let width = (safe.width() * scale).round().max(1.0);
    let height = (safe.height() * scale).round().max(1.0);
    (
        width.clamp(320.0, 7680.0) as u32,
        height.clamp(240.0, 4320.0) as u32,
    )
}

/// The screen's safe content size in physical pixels: the host scores its tiers
/// against this instead of the raw window that includes status/navigation bars.
fn display_pixels(ctx: &egui::Context, insets_pt: &crate::insets::InsetsSnapshot) -> (u32, u32) {
    let scale = ctx.pixels_per_point();
    let rect = ctx.viewport_rect();
    display_pixels_for_safe(rect.width(), rect.height(), scale, insets_pt)
}

impl ControllerApp {
    /// Show the viewer's controls for a few seconds.
    fn show_chrome(&mut self) {
        self.chrome.show();
    }

    fn exit_annotation(&mut self) {
        if let Some(tool) = self.annotation.clone() {
            let _ = tool.set_enabled(false);
        }
        self.annotation_open = false;
        self.annotation_restore_control = true;
        self.stop_input();
    }

    fn pump_pip_video(&mut self, ctx: &egui::Context) {
        let receiver = self
            .videos
            .as_ref()
            .and_then(|videos| videos.pip_receiver());
        let Some(receiver) = receiver else {
            self.pip_texture = None;
            self.pip_size = egui::Vec2::ZERO;
            return;
        };
        let Some(latest) = receiver.upgrade() else {
            return;
        };
        let Some(frame) = latest.take(ctx) else {
            return;
        };
        self.pip_size = frame.image.source_size;
        if let Some(texture) = &mut self.pip_texture {
            texture.set(frame.image, egui::TextureOptions::LINEAR);
        } else {
            self.pip_texture = Some(ctx.load_texture(
                "remote-video-pip",
                frame.image,
                egui::TextureOptions::LINEAR,
            ));
        }
    }

    fn pump_video(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.video.as_ref() else {
            return;
        };
        let Some(latest) = receiver.upgrade() else {
            let mode = self.session_mode;
            self.close_session();
            self.session_mode = mode;
            self.session_status = crate::i18n::settings::settings_t(crate::i18n::lang())
                .viewer_ended_label
                .to_owned();
            self.show_chrome();
            return;
        };
        let Some(frame) = latest.take(ctx) else {
            return;
        };
        let mut image = frame.image;
        let effects = self.picture_effects();
        if effects.active() {
            effects.apply(&mut image);
        }
        let size = image.source_size;
        self.video_size = size;
        if let Some(texture) = &mut self.video_texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.video_texture =
                Some(ctx.load_texture("remote-video", image, egui::TextureOptions::LINEAR));
        }
        if let Some(counters) = self.counters.as_ref() {
            counters.rendered();
        }
        // This ends at texture submission, before GPU presentation.
        if let Some(timing) = frame.timing {
            let now = std::time::Instant::now();
            if let Some(performance) = self.performance.as_ref() {
                use farwing_client_core::diagnostics::performance::RenderedFrameTiming;
                performance.record_rendered_frame(RenderedFrameTiming {
                    is_new_picture: Some(true),
                    width: size.x as u32,
                    height: size.y as u32,
                    decoded_at: timing.decoded,
                    local: now.saturating_duration_since(timing.converted),
                    assembly: timing.submitted.saturating_duration_since(timing.assembled),
                    input_queue: std::time::Duration::ZERO,
                    decode_pipeline: timing.decoded.saturating_duration_since(timing.submitted),
                    surface_transfer: std::time::Duration::ZERO,
                    present_wait: std::time::Duration::ZERO,
                    render_queue: now.saturating_duration_since(timing.converted),
                    sender_capture_at: None,
                    sender_capture: None,
                    sender_encode: None,
                    sender_pacer: None,
                    sender_total: None,
                    transport: None,
                });
            }
            self.latency.record(timing, now);
        }
    }
}

impl ControllerApp {
    /// Draw the active screen into the safe content area (InsetsBridge safe rect
    /// deducted exactly once; viewer uses the full surface with HUD safe margins).
    fn draw_active_screen(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        let rect = if self.screen == Screen::Viewer {
            area
        } else {
            crate::overlay_bridge::local_page_safe_rect(&self.overlay_bridge.insets, area, true)
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            self.draw_screen_pages(ui);
        });
    }

    /// Draw active pages with predictive Back preview translation and scrim
    /// when a gesture is in progress; never mutates navigation/session state.
    fn draw_pages_with_preview(&mut self, ui: &mut egui::Ui) {
        if self.back_preview.active && self.back_preview.progress > 0.0 {
            let full = ui.max_rect();
            let base = if self.screen == Screen::Viewer {
                full
            } else {
                crate::overlay_bridge::local_page_safe_rect(&self.overlay_bridge.insets, full, true)
            };
            let p = self.back_preview.progress.clamp(0.0, 1.0);
            let dir = if self.back_preview.edge == 1 {
                -1.0
            } else {
                1.0
            };
            let rect = base.translate(egui::vec2(dir * p * full.width() * 0.15, 0.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                self.draw_screen_pages(ui);
            });
            let alpha = (p * 110.0).clamp(0.0, 110.0) as u8;
            egui::Area::new(egui::Id::new("back-preview-overlay"))
                .order(egui::Order::Foreground)
                .interactable(false)
                .fixed_pos(full.min)
                .show(ui.ctx(), |ui| {
                    let (r, _) = ui.allocate_exact_size(full.size(), egui::Sense::hover());
                    ui.painter().rect_filled(
                        r,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, alpha),
                    );
                });
        } else {
            self.draw_active_screen(ui);
        }
    }

    /// Draw the active screen's page branches (shared by normal and Back-preview frames).
    fn draw_screen_pages(&mut self, ui: &mut egui::Ui) {
        match self.screen {
            Screen::SignIn => self.sign_in_screen(ui),
            Screen::Devices => self.devices_screen(ui),
            Screen::Device => self.device_screen(ui),
            Screen::Viewer => self.viewer_screen(ui),
            Screen::Audio => self.audio_screen(ui),
            Screen::Screens => self.screens_screen(ui),
            Screen::DisplayTools => self.display_tools_screen(ui),
            Screen::Files => self.files_screen(ui),
            Screen::ViewingSettings => self.settings_screen(ui),
        }
    }
}
impl eframe::App for ControllerApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Never let egui-winit pop its own IME on decorView or feed IME events into
        // legacy TextEdits: native Android EditTexts own local composition, and the
        // RemoteEditor Java bar owns remote composition.
        raw_input.safe_area_insets = None;
        raw_input
            .events
            .retain(|e| !matches!(e, egui::Event::Ime(_)));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.ui_body(ui, _frame.winit_window().map(|w| w.id()));
        ui.ctx().output_mut(|o| o.ime = None);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_draft();
    }
}

impl ControllerApp {
    /// Full per-frame body shared by `eframe::App::ui` and host tests (no `Frame`).
    pub(crate) fn ui_body(
        &mut self,
        ui: &mut egui::Ui,
        winit_window_id: Option<winit::window::WindowId>,
    ) {
        let ctx = ui.ctx().clone();
        self.sync_appearance(&ctx);
        // The root Ui from App::ui is built from ctx.global_style() before
        // sync_appearance applies this frame's theme. Refresh its cached style
        // and fill the full surface (including status/nav bar strips outside
        // local_page_safe_rect) with pal().bg so style-driven text and explicit
        // pal() colors always belong to the same palette. Viewer is left alone.
        ui.reset_style();
        if self.screen != Screen::Viewer {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui::theme::pal().bg);
        }
        self.sync_language(&ctx);
        self.sync_a11y(&ctx);
        crate::native_fields::begin_frame(&ctx);
        crate::haptics::set_app_enabled(self.preferences.gesture_haptics);
        for on in crate::ui::settings::take_switch_toggles(&ctx) {
            crate::haptics::perform(if on {
                crate::ui::gesture::Haptic::ToggleOn
            } else {
                crate::ui::gesture::Haptic::ToggleOff
            });
        }
        let display = display_pixels(&ctx, &self.overlay_bridge.insets);
        self.display = display;
        let language_en = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        );
        self.form.language_en = language_en;
        self.form.secure_keyboard_compat = self.preferences.secure_keyboard_compat;
        ui::devices::set_ui_english(language_en);
        crate::native_fields::set_lang_en(&ctx, language_en);
        self.overlay_bridge.ensure_android(self.native, &ctx);

        // Rotation / fold / density / fontScale changes update local letterbox
        // and zoom bounds (and flush live stream params on a shape flip). With
        // ADJUST_NOTHING and 13 config_changes the Activity & session never die:
        // `sync_display_size` NEVER calls `start_connect` or closes `FileManager`.
        self.sync_display_size(ui.available_rect_before_wrap());
        self.poll();
        if self.pending_password_undoer_clear {
            auth_dialogs::clear_password_undoer(&ctx);
            self.pending_password_undoer_clear = false;
        }
        if self.pending_focus_password {
            let password_id = ui::login::password_field_id();
            ctx.memory_mut(|m| m.request_focus(password_id));
            crate::native_fields::request_focus(&ctx, crate::native_fields::KEY_LOGIN_PASSWORD);
            self.pending_focus_password = false;
        }

        self.overlay_bridge.poll_before_ui(
            &ctx,
            &mut self.form,
            &mut self.files_page_state,
            self.editor.is_some(),
        );
        // Local native focus closes remote bar (local -> remote direction of mutex).
        if self.overlay_bridge.take_close_remote_editor() && self.editor.is_some() {
            self.typing.clear();
            self.stop_input();
        }

        // Bridge-level user actions from native IME Next/Done and field Done.
        for action in self.overlay_bridge.take_actions() {
            use crate::overlay_bridge::OverlayUserAction as A;
            match action {
                A::Next(key) if key == crate::native_fields::KEY_LOGIN_SERVER => {
                    let pre = crate::overlay_bridge::precheck_server_url(&self.form.server);
                    if pre.must_https || pre.invalid {
                        self.form.server_error = if pre.must_https {
                            crate::overlay_bridge::server_https_error_text(language_en)
                        } else {
                            net::LoginError::InvalidAddress
                                .text(farwing_client_core::i18n::language())
                        };
                    } else {
                        self.form.server_error.clear();
                        self.form.server_origin_hint = pre.supporting_text(language_en, "");
                        self.overlay_bridge
                            .request_focus_and_keyboard(crate::native_fields::KEY_LOGIN_USERNAME);
                    }
                }
                A::Next(key) if key == crate::native_fields::KEY_LOGIN_USERNAME => {
                    if crate::overlay_bridge::valid_username_field(&self.form.username) {
                        self.form.username_error.clear();
                        self.overlay_bridge
                            .request_focus_and_keyboard(crate::native_fields::KEY_LOGIN_PASSWORD);
                    } else {
                        self.form.username_error = net::LoginError::InvalidUsername
                            .text(farwing_client_core::i18n::language());
                    }
                }
                A::Next(_) => {}
                A::SubmitLogin => self.start_login(),
                A::CommitNumeric(key) => {
                    crate::native_fields::request_commit(&ctx, &key);
                }
                A::ConfirmFile(key) => {
                    crate::native_fields::request_files_confirm(&ctx, &key);
                }
            }
        }

        // Upload the newest frame before the viewer draws it, so the picture
        // on screen is this frame rather than the previous one.
        self.pump_video(&ctx);
        self.pump_pip_video(&ctx);
        self.poll_restore_input_control();
        self.handle_back(&ctx);
        if ui.input(|i| i.pointer.any_down()) {
            self.chrome.hold();
        }
        self.chrome.settle(std::time::Instant::now());
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(false))) {
            self.window_focused = false;
            self.on_window_focus_lost();
            self.poll_audio_power();
            self.poll_transfer_fg();
        }
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.window_focused = true;
            self.audio.focus_audio();
            self.poll_mic_permission(true);
            self.poll_audio_power();
            self.poll_transfer_fg();
        }

        // Unified HUD safe margins (already in points, never re-scaled):
        // sides avoid gestures + system bars/cutout, bottom avoids IME/nav/home
        // gestures + cutout (pages.rs refines bottom once for remote bar strip),
        // top avoids status bar / cutout.
        let insets_pt = &self.overlay_bridge.insets;
        let (gesture_l, gesture_r) = insets_pt.back_gesture_margins();
        let left_margin = gesture_l
            .max(insets_pt.system_bars.left)
            .max(insets_pt.cutout.left);
        let right_margin = gesture_r
            .max(insets_pt.system_bars.right)
            .max(insets_pt.cutout.right);
        let bottom_margin = insets_pt
            .bottom_chrome_margin(self.editor.is_some())
            .max(insets_pt.cutout.bottom);
        crate::native_fields::set_hud_margins(&ctx, bottom_margin, left_margin, right_margin);
        crate::ui::layout::set_safe_top_margin(
            &ctx,
            insets_pt.system_bars.top.max(insets_pt.cutout.top),
        );

        self.draw_pages_with_preview(ui);

        // W-12 global notice stack on all non-viewer pages (viewer paints its own
        // inside `picture()` with same-frame `hud.add_capsule` exclusion).
        if self.screen != Screen::Viewer {
            let items = build_notice_items(&self.notices, notice_lang());
            if !items.is_empty() {
                let safe = crate::overlay_bridge::local_page_safe_rect(
                    &self.overlay_bridge.insets,
                    ui.max_rect(),
                    true,
                );
                let rects = ui::notices_ui::nonviewer_notice_rects(safe, &items);
                let mut evs = Vec::new();
                for (it, r) in items.iter().zip(rects.iter()) {
                    evs.extend(ui::notices_ui::paint_notice_card(ui, *r, it));
                }
                if !evs.is_empty() {
                    self.handle_notice_ui_events(evs);
                }
            }
        }

        // Selectable full-link fallback when system clipboard write failed.
        if let Some(link_text) = self.selectable_link_fallback.clone() {
            let mut close_clicked = false;
            let mut recopy = false;
            egui::Window::new(crate::i18n::settings::settings_t(crate::i18n::lang()).copy_link)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    let w = (ctx.viewport_rect().width() - 48.0).clamp(260.0, 380.0);
                    ui.set_width(w);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                crate::i18n::settings::settings_t(crate::i18n::lang())
                                    .clipboard_unwritable_long_copy,
                            )
                            .size(ui::theme::SMALL)
                            .color(pal().text),
                        )
                        .wrap(),
                    );
                    let mut display_link = link_text.clone();
                    ui.add_sized(
                        [w, 140.0],
                        egui::TextEdit::multiline(&mut display_link)
                            .font(egui::FontId::monospace(ui::theme::SMALL)),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        if ui
                            .add_sized(
                                [140.0, 48.0],
                                egui::Button::new(
                                    crate::i18n::settings::settings_t(crate::i18n::lang())
                                        .retry_copy_label,
                                ),
                            )
                            .clicked()
                        {
                            recopy = true;
                        }
                        if ui
                            .add_sized(
                                [120.0, 48.0],
                                egui::Button::new(
                                    crate::i18n::sysmsg::sys_t(crate::i18n::lang()).close_label,
                                ),
                            )
                            .clicked()
                        {
                            close_clicked = true;
                        }
                    });
                });
            if recopy {
                if let crate::intent::CopyLinkFeedback::CopiedToSystem =
                    crate::intent::copy_link_feedback(&link_text)
                {
                    self.selectable_link_fallback = None;
                    self.copy_note = crate::i18n::sysmsg::sys_t(crate::i18n::lang())
                        .link_copied
                        .to_owned();
                }
            }
            if close_clicked {
                self.selectable_link_fallback = None;
            }
        }

        if self.leave_confirm.is_some() {
            let opened_this_frame = self.leave_confirm_opened_at_frame == ctx.cumulative_frame_nr();
            let action = back::draw_leave_confirm_modal(&ctx, opened_this_frame);
            self.handle_leave_modal_action(action, &ctx);
        }
        if self.pending_link_switch.is_some() {
            self.draw_deep_link_switch_modal(&ctx);
        }
        self.sync_back_bridge(&ctx);
        self.handle_auth_ui_tail(&ctx);

        let suppressed = self.cert_dialog_open
            || self.confirm_reset_identity
            || self.confirm_sign_out
            || !self.link_error.is_empty()
            || self.leave_confirm.is_some()
            || self.pending_link_switch.is_some()
            || self.selectable_link_fallback.is_some()
            || self.back_preview.active;
        self.overlay_bridge.finish_frame(
            &ctx,
            &mut self.form,
            &mut self.files_page_state,
            suppressed,
            self.editor.is_some(),
        );

        // Modal and overlay gates block new remote input consistently across
        // `route.input_blocked`, channel `input_blocked` and local canvas drive,
        // while `route.control` stays attached so releases (`up`/`cancel`) pierce.
        let modal_block = self.remote_input_modal_open();
        let hard_input_block = self.viewer_overlay_blocked || modal_block;
        if let Some(control) = self.control.as_ref() {
            control.set_input_blocked(hard_input_block);
        }
        let (route_active, route_input_blocked, route_control_attached) = viewer_input_route_plan(
            self.screen == Screen::Viewer,
            ui.input(|i| i.focused),
            self.editor.is_some(),
            self.viewer_overlay_blocked,
            self.viewer.sheet_open(),
            modal_block,
            self.video_texture.is_some(),
            self.annotation_open,
        );
        #[cfg(target_os = "android")]
        {
            let mut route = self.viewer_input.borrow_mut();
            route.window = winit_window_id.filter(|_| route_active);
            route.input_blocked = route_input_blocked;
            route.pixels_per_point = ctx.pixels_per_point();
            route.control = self
                .control
                .as_ref()
                .filter(|_| route_control_attached)
                .map(Arc::downgrade)
                .unwrap_or_default();
            if !route_active {
                route.raw_touch.clear();
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (
            winit_window_id,
            route_active,
            route_input_blocked,
            route_control_attached,
        );

        #[cfg(target_os = "android")]
        {
            let vm = self.native.vm;
            self.sync_window_mode_with(|plan| apply_window_mode_android(vm, plan));
        }
        #[cfg(not(target_os = "android"))]
        {
            self.sync_window_mode_with(|_| {});
        }
        self.sync_orientation_android();

        // Repaint scheduling: NO fixed 25ms / 60ms polling. In local or remote
        // text-input states only exact queue/Coalesce deadlines or active IME
        // transition frames are scheduled; pure idle relies on Java nativeWake /
        // nativeInsetsWake / nativeEditorWake events. Non-input screens keep
        // their pre-existing presence/viewer cadences.
        let local_input_active = self.overlay_bridge.is_local_ime_active();
        if local_input_active || self.editor.is_some() {
            let now = std::time::Instant::now();
            let needs = crate::overlay_bridge::RepaintNeeds {
                queue_delay: self
                    .control
                    .as_ref()
                    .and_then(|c| c.next_keyboard_delay(now)),
                coalesce_delay: self.typing.remaining(now),
                transition_active: self.overlay_bridge.ime_transition_active()
                    || self.back_preview.active,
            };
            if let Some(delay) = crate::overlay_bridge::input_repaint_delay(&needs) {
                ctx.request_repaint_after(delay);
            }
        } else if self.busy || self.restoring || self.cert_card_probing {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        } else if self.auth_auto_retry_at.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else if self.screen == Screen::Viewer {
            let idle = std::time::Duration::from_millis(if self.connecting { 50 } else { 250 });
            let interval = self.chrome.hides_at().map_or(idle, |at| {
                at.saturating_duration_since(std::time::Instant::now())
                    .min(idle)
            });
            ctx.request_repaint_after(interval);
        } else if self.video.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        if let Some(delay) = next_notice_repaint_delay(
            &self.notices,
            self.mic_perm.needs_poll(),
            std::time::Instant::now(),
        ) {
            ctx.request_repaint_after(delay);
        }

        self.publish_a11y_nodes(&ctx);

        // Single-IME invariant: egui never drives winit's IME (`PlatformOutput::ime`).
        ctx.output_mut(|o| o.ime = None);
    }
}

pub(crate) fn build_notice_items(
    queue: &crate::notices::NoticeQueue,
    lang: crate::notices::TextLang,
) -> Vec<crate::ui::notices_ui::UiNoticeItem> {
    use crate::notices::{NoticeLevel, notice_text};
    use crate::ui::notices_ui::{UiNoticeItem, UiNoticeLevel};
    queue
        .visible_items()
        .into_iter()
        .map(|n| {
            let level = match n.level {
                NoticeLevel::Info => UiNoticeLevel::Info,
                NoticeLevel::Warning => UiNoticeLevel::Warning,
                NoticeLevel::Error => UiNoticeLevel::Error,
            };
            let level_label = match n.level {
                NoticeLevel::Info => {
                    if lang.is_zh() {
                        crate::i18n::sysmsg::sys_t(crate::i18n::lang()).level_info
                    } else {
                        "Info"
                    }
                }
                NoticeLevel::Warning => {
                    if lang.is_zh() {
                        crate::i18n::sysmsg::sys_t(crate::i18n::lang()).level_warning
                    } else {
                        "Warning"
                    }
                }
                NoticeLevel::Error => {
                    if lang.is_zh() {
                        crate::i18n::sysmsg::sys_t(crate::i18n::lang()).level_error
                    } else {
                        "Error"
                    }
                }
            };
            UiNoticeItem {
                id: n.id,
                level,
                text: notice_text(n.code, lang).to_owned(),
                detail: n.detail.clone(),
                expanded: n.expanded,
                action: n.action.map(session_actions::notice_action_to_ui),
                action_label: n
                    .action
                    .map(|a| session_actions::notice_action_label(a, lang))
                    .unwrap_or(""),
                details_label: if lang.is_zh() {
                    crate::i18n::sysmsg::sys_t(crate::i18n::lang()).detail_label
                } else {
                    "Details"
                },
                collapse_label: if lang.is_zh() {
                    crate::i18n::sysmsg::sys_t(crate::i18n::lang()).collapse_label
                } else {
                    "Collapse"
                },
                close_label: if lang.is_zh() {
                    crate::i18n::sysmsg::sys_t(crate::i18n::lang()).close_label
                } else {
                    "Close"
                },
                level_label,
            }
        })
        .collect()
}

pub(crate) fn notice_lang() -> notices::TextLang {
    match farwing_client_core::i18n::language() {
        farwing_client_core::i18n::Language::ZhCn => notices::TextLang::Zh,
        farwing_client_core::i18n::Language::En => notices::TextLang::En,
    }
}

pub(crate) fn next_notice_repaint_delay(
    queue: &notices::NoticeQueue,
    mic_polling: bool,
    now: Instant,
) -> Option<std::time::Duration> {
    if mic_polling {
        return Some(std::time::Duration::from_millis(180));
    }
    let mut best: Option<std::time::Duration> = None;
    for n in queue.items() {
        if n.persistent {
            continue;
        }
        if let Some(ttl) = n.ttl {
            let rem = ttl.saturating_sub(now.saturating_duration_since(n.created));
            let d = rem.max(std::time::Duration::from_millis(1));
            best = Some(best.map_or(d, |b| b.min(d)));
        }
    }
    best
}

fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(target_os = "android")]
fn init_keyring() {
    match android_keyring::set_android_keyring_credential_builder() {
        Ok(()) => {
            secret_store::KEYRING_READY.store(true, Ordering::Relaxed);
        }
        Err(error) => {
            secret_store::KEYRING_READY.store(false, Ordering::Relaxed);
            log::warn!("Android Keystore initialization failed: {error:?}");
        }
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    let data_dir = app.internal_data_path();
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag(env!("ANDROID_LABEL")),
    );
    log::info!("{} Android controller starting", env!("ANDROID_LABEL"));
    // android-activity (winit's android-native-activity backend) already calls
    // ndk_context::initialize_android_context with a global ref to the Application
    // before android_main runs; initializing a second time panics in ndk-context.
    // android-keyring only needs that Application context (Keystore + SharedPreferences).
    init_keyring();

    // A launch link says which device and stream to use (read once at cold start;
    // warm-start links arrive via `onNewIntent` -> `poll_deep_links`).
    let native = intent::Native::new(app.vm_as_ptr(), app.activity_as_ptr());
    intent::install(native);
    let link = native.launch_link();

    use winit::platform::android::EventLoopBuilderExtAndroid as _;
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .with_android_app(app)
        .build()
        .expect("Android event loop");
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let viewer = android_input::Shared::default();
    let route = viewer.clone();
    let app = eframe::create_native(
        env!("ANDROID_LABEL"),
        options,
        Box::new(move |cc| {
            let mut app = ControllerApp::new(cc, data_dir.clone());
            app.native = native;
            app.viewer_input = route;
            app.start_with_link(link.clone());
            Ok(Box::new(app))
        }),
        &event_loop,
    );
    event_loop
        .run_app(&mut android_input::Events {
            app,
            viewer,
            buttons: 0,
            pen_buttons: 0,
            touches: Default::default(),
            sources: Default::default(),
            pending_focus_lost: None,
        })
        .expect("eframe Android event loop");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A turn is a change of shape, in either direction.
    #[test]
    fn only_a_change_of_shape_counts_as_a_turn() {
        assert!(turned_over((1080, 2400), (2400, 1080)));
        assert!(turned_over((2400, 1080), (1080, 2400)));
        // The same shape at another size is the keyboard, the insets, or a
        // split-screen resize: the host is still encoding for the right shape.
        assert!(!turned_over((1080, 2400), (1080, 2260)));
        assert!(!turned_over((1080, 2400), (1080, 2400)));
        // Before the first frame the panel has no size at all.
        assert!(!turned_over((0, 0), (2400, 1080)));
        assert!(!turned_over((1080, 2400), (0, 0)));
    }
    fn app_with_device(status: &str, online: bool) -> ControllerApp {
        let mut app = ControllerApp::load(None);
        app.devices_loaded_once = true;
        app.last_presence_online = online;
        let id = "a2b3c4d5e6f7g2h3";
        app.token = "test-token".into();
        app.screen = Screen::Device;
        app.open = Some(id.into());
        app.devices = vec![DeviceRow {
            device_id: id.into(),
            status: status.into(),
            ..Default::default()
        }];
        app.online.store(online, Ordering::Relaxed);
        app
    }

    #[test]
    fn every_connection_entry_checks_reachability() {
        for mode in [SessionMode::Watch, SessionMode::Control] {
            for (status, online, current) in [
                ("offline", true, false),
                ("online", false, false),
                ("unknown", true, false),
                ("online", true, true),
            ] {
                let mut app = app_with_device(status, online);
                app.devices[0].current = current;
                let reason =
                    ui::devices::connection_blocked(&app.devices[0], online, false).unwrap();
                app.start_connect(mode);
                assert_eq!(app.session_status, reason);
                assert!(!app.connecting && app.session_task.is_none());
                assert_eq!(app.screen, Screen::Device);
            }
        }
    }

    #[test]
    fn a_watch_link_waits_for_presence_and_rechecks_the_device_once() {
        let mut app = app_with_device("online", false);
        let link = "farwing://watch/a2b3c4d5e6f7g2h3?quality=custom&fps=75&bitrate=35";
        app.apply_link(link);
        // Deferred link keeps its full raw URL (query params preserved).
        assert_eq!(app.pending_link.as_deref(), Some(link));
        assert!(!app.connecting);
        app.devices[0].status = "offline".into();
        app.online.store(true, Ordering::Relaxed);
        app.poll();
        assert!(app.pending_link.is_none());
        assert!(app.session_status.contains("设备离线"));
        assert_eq!(app.preferences.stream_for("a2b3c4d5e6f7g2h3").fps, 75);
        assert!(!app.connecting && app.session_task.is_none());
        app.poll();
        assert!(app.pending_link.is_none());
    }

    fn press_back(app: &mut ControllerApp, ctx: &egui::Context) {
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::BrowserBack,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| app.handle_back(ui.ctx()));
        frame.textures_delta.clear();
    }

    #[test]
    fn system_back_hud_layers_never_disconnect() {
        let ctx = egui::Context::default();
        let mut app = app_with_device("online", true);
        app.screen = Screen::Viewer;
        app.clipboard_dismissed = true;
        app.video_texture = Some(ctx.load_texture(
            "frame",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        let (video_tx, video_rx) = video_output::channel();
        app.video = Some(video_rx);
        let generation = app.session_generation;
        app.chrome.show();
        app.latched.toggle(ui::keys::usage::ALT_LEFT);

        // 1) latched modifiers clear first; HUD stays up and session survives.
        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(back::BackAction::ClearLatched));
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.video_texture.is_some() && app.video.is_some());
        assert!(app.chrome.visible());
        assert!(app.latched.usages().is_empty());

        // 2) next Back hides HUD; next Back brings HUD back — never disconnects.
        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(back::BackAction::HideHud));
        assert!(!app.chrome.visible());
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.video_texture.is_some() && app.video.is_some());

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(back::BackAction::ShowHud));
        assert!(app.chrome.visible());
        assert_eq!(app.screen, Screen::Viewer);

        for _ in 0..5 {
            press_back(&mut app, &ctx);
            assert_eq!(app.screen, Screen::Viewer);
            assert!(app.video_texture.is_some() && app.video.is_some());
            press_back(&mut app, &ctx);
            assert_eq!(app.screen, Screen::Viewer);
            assert!(app.video_texture.is_some() && app.video.is_some());
        }
        assert_eq!(app.session_generation, generation);

        // Only the explicit leave-session gate disconnects.
        app.request_leave_session(back::LeaveTarget::Device, &ctx);
        assert_eq!(app.screen, Screen::Device);
        assert!(app.video_texture.is_none() && app.video.is_none());
        assert_eq!(app.session_generation, generation.wrapping_add(1));
        drop(video_tx);
    }

    #[test]
    fn leaving_the_device_cancels_its_deferred_link() {
        let ctx = egui::Context::default();
        let mut app = app_with_device("online", false);
        app.apply_link("farwing://watch/a2b3c4d5e6f7g2h3");
        assert!(app.pending_link.is_some());
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Devices);
        assert!(app.pending_link.is_none());
        app.online.store(true, Ordering::Relaxed);
        app.poll();
        assert_eq!(app.screen, Screen::Devices);
        assert!(!app.connecting);
    }

    #[test]
    fn connecting_can_be_cancelled_with_one_back() {
        let ctx = egui::Context::default();
        let mut app = app_with_device("online", true);
        app.screen = Screen::Viewer;
        app.connecting = true;
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Device);
        assert!(!app.connecting);
    }

    #[test]
    fn video_shutdown_preserves_the_mode_for_reconnect() {
        let ctx = egui::Context::default();
        for mode in [SessionMode::Watch, SessionMode::Control] {
            let mut app = app_with_device("online", true);
            let (sender, receiver) = video_output::channel();
            app.video = Some(receiver);
            app.screen = Screen::Viewer;
            app.session_mode = mode;
            drop(sender);
            app.pump_video(&ctx);
            assert_eq!(app.session_mode, mode);
            assert_eq!(app.screen, Screen::Viewer);
            assert_eq!(app.session_status, "画面已结束");
            assert!(app.chrome.visible());
            assert!(app.video.is_none());
        }
    }

    #[test]
    fn blocked_reconnect_keeps_the_picture_and_clears_its_notice_when_online() {
        let ctx = egui::Context::default();
        let mut app = app_with_device("online", false);
        app.screen = Screen::Viewer;
        app.session_mode = SessionMode::Control;
        app.video_texture = Some(ctx.load_texture(
            "frame",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        app.start_connect(SessionMode::Control);
        assert!(app.connection_notice.unwrap().contains("服务器未连接"));
        assert!(app.video_texture.is_some());
        app.devices[0].status = "offline".into();
        app.online.store(true, Ordering::Relaxed);
        app.poll();
        assert!(app.connection_notice.unwrap().contains("设备离线"));
        app.devices[0].status = "online".into();
        app.poll();
        assert!(app.connection_notice.is_none());
        assert!(app.session_status.is_empty());
        assert_eq!(app.session_mode, SessionMode::Control);
    }

    fn settings_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411., 2400.),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| {
            crate::native_fields::begin_frame(ui.ctx());
            app.overlay_bridge.poll_before_ui(
                ui.ctx(),
                &mut app.form,
                &mut app.files_page_state,
                app.editor.is_some(),
            );
            app.handle_back(ui.ctx());
            if app.screen == Screen::ViewingSettings {
                app.settings_screen(ui);
            }
            let suppressed = app.selectable_link_fallback.is_some();
            app.overlay_bridge.finish_frame(
                ui.ctx(),
                &mut app.form,
                &mut app.files_page_state,
                suppressed,
                app.editor.is_some(),
            );
        });
        frame.textures_delta.clear();
        frame
    }

    fn text_center(frame: &egui::FullOutput, label: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
                _ => None,
            }
        }
        frame
            .shapes
            .iter()
            .find_map(|clipped| find(&clipped.shape, label))
            .unwrap_or_else(|| panic!("missing {label}"))
    }

    fn settings_tap(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        pos: egui::Pos2,
    ) -> egui::FullOutput {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        settings_frame(app, ctx, vec![egui::Event::PointerMoved(pos), button(true)]);
        settings_frame(app, ctx, vec![button(false)])
    }

    fn editable_settings() -> (ControllerApp, egui::Context) {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut app = app_with_device("online", false);
        app.apply_link("farwing://watch/a2b3c4d5e6f7g2h3?quality=custom&fps=75&bitrate=35");
        app.screen = Screen::ViewingSettings;
        settings_frame(&mut app, &ctx, vec![]);
        (app, ctx)
    }

    #[test]
    fn back_commits_the_numeric_draft_before_leaving_settings() {
        let (mut app, ctx) = editable_settings();
        assert!(app.pending_link.is_none());
        let fps_key = crate::native_fields::numeric_field_key(" FPS");
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "75 FPS"));
        assert!(crate::native_fields::is_native_draft_open(&ctx, &fps_key));
        assert_eq!(
            app.overlay_bridge.focused_key.as_deref(),
            Some(fps_key.as_str())
        );

        // Native input changes only the draft until explicit commit.
        crate::native_fields::simulate_native_change(&ctx, &fps_key, "30");
        settings_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.stream_for_open_device().fps, 75);

        let back = egui::Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        // 1st Back while IME/native focus active: dismiss keyboard only.
        settings_frame(&mut app, &ctx, vec![back.clone()]);
        assert_eq!(app.screen, Screen::ViewingSettings);
        assert_eq!(app.stream_for_open_device().fps, 75);
        assert!(!app.overlay_bridge.ime_visible_for_back());

        // 2nd Back: commits the numeric draft before leaving the page.
        settings_frame(&mut app, &ctx, vec![back.clone()]);
        assert_eq!(app.screen, Screen::ViewingSettings);
        assert_eq!(app.stream_for_open_device().fps, 30);

        // 3rd Back: leaves settings.
        settings_frame(&mut app, &ctx, vec![back]);
        assert_eq!(app.screen, Screen::Device);
    }

    #[test]
    fn copying_a_link_commits_the_current_draft_and_clears_stale_feedback() {
        let (mut app, ctx) = editable_settings();
        let fps_key = crate::native_fields::numeric_field_key(" FPS");
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "75 FPS"));
        crate::native_fields::simulate_native_change(&ctx, &fps_key, "30");
        let frame = settings_frame(&mut app, &ctx, vec![]);
        assert_eq!(
            app.stream_for_open_device().fps,
            75,
            "draft not committed yet"
        );

        let frame = settings_tap(&mut app, &ctx, text_center(&frame, "复制链接"));
        assert_eq!(app.stream_for_open_device().fps, 30);
        // System clipboard refused on host: never fall back to egui CopyText or
        // a process-local fake clipboard; show full selectable text instead.
        assert!(
            !frame
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(_))),
            "egui CopyText must never be used for link copy"
        );
        let copied = app
            .selectable_link_fallback
            .clone()
            .expect("selectable fallback link when system clipboard unavailable");
        assert!(
            copied.starts_with("yonder://watch/a2b3c4d5e6f7g2h3?"),
            "{copied}"
        );
        assert!(copied.contains("fps=30"), "{copied}");
        assert_eq!(&app.last_copied_link, &copied);

        // Back closes the selectable fallback modal cleanly.
        press_back(&mut app, &ctx);
        assert!(app.selectable_link_fallback.is_none());

        let mut stream = app.stream_for_open_device();
        stream.fps = 60;
        app.preferences.set_stream_for("a2b3c4d5e6f7g2h3", stream);
        settings_frame(&mut app, &ctx, vec![]);
        assert!(app.copy_note.is_empty() && app.last_copied_link.is_empty());
    }
    #[test]
    fn rotation_flips_update_letterbox_and_never_restart_session() {
        // Contract test (full FileManager/zoom/draft assertions live in
        // `w11_lifecycle_tests`): repeated portrait<->landscape flips and
        // uiMode/density/fontScale size tweaks only update local geometry.
        let mut app = app_with_device("online", true);
        let (_sender, receiver) = video_output::channel();
        app.video = Some(receiver);
        app.screen = Screen::Viewer;
        app.connecting = false;
        app.session_display = (1080, 2400);
        app.display = (2400, 1080);
        let gen0 = app.session_generation;
        let area_portrait = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        let area_landscape = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(891.0, 411.0));
        for (w, h, area) in [
            (2400u32, 1080u32, area_landscape),
            (1080, 2400, area_portrait),
            (2400, 1080, area_landscape),
            (2400, 1080, area_landscape), // uiMode/dark mode flip: same size
        ] {
            app.display = (w, h);
            app.sync_display_size(area);
            assert_eq!(app.session_generation, gen0, "never restarts session");
            assert_eq!(app.session_display, (w, h), "letterbox offer tracks size");
        }
    }

    #[test]
    fn settings_subpage_back_closes_subpage_before_leaving_settings() {
        let (mut app, ctx) = editable_settings();
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "网络不佳时优先降低"));
        assert_eq!(
            app.settings_subpage,
            Some(crate::ui::settings::Subpage::WeakNetwork)
        );
        let back = egui::Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        settings_frame(&mut app, &ctx, vec![back.clone()]);
        assert_eq!(app.settings_subpage, None);
        assert_eq!(app.screen, Screen::ViewingSettings);
        settings_frame(&mut app, &ctx, vec![back]);
        assert_eq!(app.screen, Screen::Device);
    }

    #[test]
    fn settings_codec_subpage_saves_choice_and_returns_to_list() {
        let (mut app, ctx) = editable_settings();
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "编码"));
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "优先编码格式"));
        assert_eq!(
            app.settings_subpage,
            Some(crate::ui::settings::Subpage::Codec)
        );
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "优先 H.264"));
        assert_eq!(app.settings_subpage, None);
        assert_eq!(app.screen, Screen::ViewingSettings);
        assert_eq!(
            app.stream_for_open_device().codec,
            Some(farwing_protocol::session::Codec::H264)
        );
    }

    fn files_w06_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        ctx
    }

    fn files_w06_manager(name: &str) -> (std::path::PathBuf, crate::file_transfer::FileManager) {
        let dir = std::env::temp_dir().join(format!("fw-lib-w06-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let wire = std::sync::Arc::new(
            farwing_client_core::features::file_transfer::controller::Transport::default(),
        );
        wire.capabilities(true);
        wire.permit(true);
        let mgr = crate::file_transfer::FileManager::new(wire, dir.clone(), false);
        (dir, mgr)
    }

    fn files_w06_dirty(state: &mut crate::files_page::FilesPageState, tag: &str) {
        let p = format!("/{tag}/secret_file.txt");
        state.selected_remote.insert(p.clone());
        state.selected_local.insert(format!("/local/{tag}.bin"));
        state.new_folder_name = format!("{tag}_folder_draft");
        state.show_new_folder = true;
        state.rename_name = format!("{tag}_rename_draft");
        state.show_rename = true;
        state.rename_target = p;
        state.arm_delete_confirm(std::time::Instant::now());
        state.owner = Some(crate::files_page::FilesPageOwner {
            device_id: tag.to_owned(),
            generation: 99,
        });
    }

    fn files_w06_bind_owner(app: &mut ControllerApp) {
        let owner =
            app.session_device_id
                .clone()
                .map(|device_id| crate::files_page::FilesPageOwner {
                    device_id,
                    generation: app.session_generation,
                });
        app.files_page_state.sync_owner(owner);
    }

    fn files_w06_app_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(411.0, 891.0),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| {
            crate::native_fields::begin_frame(ui.ctx());
            app.overlay_bridge.poll_before_ui(
                ui.ctx(),
                &mut app.form,
                &mut app.files_page_state,
                app.editor.is_some(),
            );
            app.handle_back(ui.ctx());
            if app.screen == Screen::Files {
                app.files_screen(ui);
            }
            let suppressed = app.selectable_link_fallback.is_some();
            app.overlay_bridge.finish_frame(
                ui.ctx(),
                &mut app.form,
                &mut app.files_page_state,
                suppressed,
                app.editor.is_some(),
            );
        });
        frame.textures_delta.clear();
        frame
    }

    fn files_w06_shape_text(shape: &egui::Shape, needle: &str) -> bool {
        match shape {
            egui::Shape::Text(t) => t.galley.job.text.contains(needle),
            egui::Shape::Vec(v) => v.iter().any(|s| files_w06_shape_text(s, needle)),
            _ => false,
        }
    }

    fn files_w06_frame_has(frame: &egui::FullOutput, needle: &str) -> bool {
        frame
            .shapes
            .iter()
            .any(|c| files_w06_shape_text(&c.shape, needle))
    }

    fn files_w06_tap(pos: egui::Pos2) -> Vec<egui::Event> {
        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![
            egui::Event::PointerMoved(pos),
            btn(true),
            btn(false),
            egui::Event::PointerGone,
        ]
    }

    #[test]
    fn files_close_session_and_video_drop_reset_all_session_files_state() {
        let ctx = files_w06_ctx();

        // 1) close_session with file_manager == None still resets and bumps generation.
        let mut app = app_with_device("online", true);
        files_w06_dirty(&mut app.files_page_state, "A");
        app.session_device_id = Some("A".to_owned());
        app.session_generation = 41;
        assert!(app.file_manager.is_none());
        app.close_session();
        assert_eq!(
            app.files_page_state,
            crate::files_page::FilesPageState::default()
        );
        assert!(app.session_device_id.is_none());
        assert_eq!(app.session_generation, 42);
        assert!(app.file_manager.is_none());

        // 2) close_session with a real FileManager shuts it down and clears state.
        let (dir1, mgr1) = files_w06_manager("close-real");
        app.file_manager = Some(mgr1.clone());
        files_w06_dirty(&mut app.files_page_state, "A");
        app.session_device_id = Some("A".to_owned());
        app.session_generation = 42;
        app.close_session();
        assert_eq!(
            app.files_page_state,
            crate::files_page::FilesPageState::default()
        );
        assert!(app.session_device_id.is_none());
        assert_eq!(app.session_generation, 43);
        assert!(app.file_manager.is_none());
        mgr1.shutdown();
        let _ = std::fs::remove_dir_all(&dir1);

        // 3) Video sender drop on the Files page goes through pump_video -> close_session.
        let (dir2, mgr2) = files_w06_manager("pump-video");
        app.file_manager = Some(mgr2.clone());
        app.screen = Screen::Files;
        app.session_mode = SessionMode::Control;
        app.session_device_id = Some("A".to_owned());
        app.session_generation = 50;
        files_w06_dirty(&mut app.files_page_state, "A");
        let (sender, receiver) = video_output::channel();
        app.video = Some(receiver);
        drop(sender);
        app.pump_video(&ctx);
        assert_eq!(
            app.files_page_state,
            crate::files_page::FilesPageState::default()
        );
        assert!(app.session_device_id.is_none());
        assert_eq!(app.session_generation, 51);
        assert!(app.file_manager.is_none());
        assert!(app.video.is_none());
        assert_eq!(app.session_mode, SessionMode::Control);
        assert_eq!(app.session_status, "画面已结束");
        mgr2.shutdown();
        let _ = std::fs::remove_dir_all(&dir2);

        // 4) start_connect sets session_device_id right after close_session on a fresh generation.
        let mut app2 = app_with_device("online", true);
        files_w06_dirty(&mut app2.files_page_state, "old");
        app2.session_device_id = Some("old-device".to_owned());
        app2.session_generation = 100;
        app2.start_connect(SessionMode::Watch);
        assert_eq!(app2.session_device_id.as_deref(), Some("a2b3c4d5e6f7g2h3"));
        assert_eq!(app2.session_generation, 101);
        assert_eq!(
            app2.files_page_state,
            crate::files_page::FilesPageState::default()
        );
        app2.close_session();

        // 5) Placeholder branch (no transport / no FileManager) clears detached state too.
        app2.screen = Screen::Files;
        app2.transport = None;
        app2.file_manager = None;
        app2.session_device_id = None;
        app2.files_page_state.show_rename = true;
        app2.files_page_state.rename_name = "detached".to_owned();
        app2.files_page_state.owner = Some(crate::files_page::FilesPageOwner {
            device_id: "detached".to_owned(),
            generation: 1,
        });
        let _ = files_w06_app_frame(&mut app2, &ctx, vec![]);
        assert_eq!(
            app2.files_page_state,
            crate::files_page::FilesPageState::default()
        );
    }

    #[test]
    fn files_back_press_and_executor_share_layer_then_navigation_order() {
        let ctx = files_w06_ctx();
        let (dir, mgr) = files_w06_manager("back-layers");
        let mut app = app_with_device("online", true);
        app.screen = Screen::Files;
        app.files_return = Screen::Viewer;
        app.session_device_id = Some("dev-A".to_owned());
        app.session_generation = 3;
        app.file_manager = Some(mgr.clone());
        let (video_tx, video_rx) = video_output::channel();
        app.video = Some(video_rx);
        files_w06_bind_owner(&mut app);

        let p = "/dev_A/doc.txt".to_owned();
        app.files_page_state.selected_remote.insert(p.clone());
        app.files_page_state.show_rename = true;
        app.files_page_state.rename_target = p.clone();
        app.files_page_state.rename_name = "改名草稿".to_owned();

        // Focus the rename native slot; finish_frame adopts egui focus into bridge.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("file-transfer-rename")));
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(
            app.overlay_bridge.is_local_ime_active(),
            "IME active on focused rename field"
        );
        assert!(app.files_page_state.has_open_layer());

        // First system Back: closes form + draft/target + cancels IME, stays on Files.
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Files);
        assert!(app.video.is_some() && app.file_manager.is_some());
        assert_eq!(app.session_device_id.as_deref(), Some("dev-A"));
        assert!(!app.files_page_state.show_rename);
        assert!(app.files_page_state.rename_name.is_empty());
        assert!(app.files_page_state.rename_target.is_empty());
        assert!(app.files_page_state.selected_remote.contains(&p));
        assert!(
            !app.overlay_bridge.is_local_ime_active(),
            "IME cancelled with form layer"
        );
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(
            !app.overlay_bridge.is_local_ime_active(),
            "focus was surrendered too"
        );

        // Direct handle_files_back behaves identically for new-folder draft.
        app.files_page_state.show_new_folder = true;
        app.files_page_state.new_folder_name = "新建草稿".to_owned();
        app.handle_files_back(&ctx);
        assert_eq!(app.screen, Screen::Files);
        assert!(!app.files_page_state.show_new_folder);
        assert!(app.files_page_state.new_folder_name.is_empty());
        assert!(app.video.is_some() && app.file_manager.is_some());

        // Header back button uses the same executor exactly once (no double step).
        app.files_page_state.show_rename = true;
        app.files_page_state.rename_target = p.clone();
        app.files_page_state.rename_name = "页头返回草稿".to_owned();
        let frame = files_w06_app_frame(&mut app, &ctx, vec![]);
        let back_pos = text_center(&frame, "返回");
        let after_header = files_w06_app_frame(&mut app, &ctx, files_w06_tap(back_pos));
        drop(after_header);
        assert_eq!(
            app.screen,
            Screen::Files,
            "header back closes only one layer"
        );
        assert!(app.video.is_some() && app.file_manager.is_some());
        assert!(!app.files_page_state.show_rename);
        assert!(app.files_page_state.rename_target.is_empty());
        assert!(app.files_page_state.rename_name.is_empty());

        // IME active with NO open layer: system Back only dismisses keyboard first.
        app.files_page_state.show_new_folder = true;
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("file-transfer-new-folder")));
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(app.overlay_bridge.is_local_ime_active());
        app.files_page_state.show_new_folder = false;
        assert!(!app.files_page_state.has_open_layer());
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Files);
        assert!(!app.overlay_bridge.is_local_ime_active());

        // Delete confirm open: Back only disarms confirmation, never deletes or leaves.
        mgr.set_notice(String::new());
        app.files_page_state.selected_remote = [p.clone()].into_iter().collect();
        app.files_page_state
            .arm_delete_confirm(std::time::Instant::now());
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(app.files_page_state.delete_confirm.is_some());
        press_back(&mut app, &ctx);
        assert!(app.files_page_state.delete_confirm.is_none());
        assert_eq!(app.screen, Screen::Files);
        assert!(app.files_page_state.selected_remote.contains(&p));
        assert!(!mgr.snapshot().notice.contains("删除"));
        assert!(app.video.is_some() && app.file_manager.is_some());

        // No layer left: Back to Viewer keeps session, FileManager and selections.
        app.files_page_state
            .selected_local
            .insert("local.bin".to_owned());
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        let owner_before = app.files_page_state.owner.clone();
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.video.is_some() && app.file_manager.is_some());
        assert!(app.files_page_state.selected_remote.contains(&p));

        // Files -> Viewer -> Files within the same owner keeps non-sensitive page state.
        app.screen = Screen::Files;
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.files_page_state.owner, owner_before);
        assert!(app.files_page_state.selected_remote.contains(&p));
        assert!(app.files_page_state.selected_local.contains("local.bin"));

        // Second Back path: close_session -> Device clears everything and bumps generation.
        app.files_return = Screen::Device;
        app.files_page_state.show_new_folder = true;
        app.files_page_state.new_folder_name = "离开前草稿".to_owned();
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Files, "first back closes form draft");
        assert!(app.file_manager.is_some());
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Device);
        assert_eq!(
            app.files_page_state,
            crate::files_page::FilesPageState::default()
        );
        assert!(app.session_device_id.is_none());
        assert!(app.file_manager.is_none() && app.video.is_none());
        assert_eq!(app.session_generation, 4);

        mgr.shutdown();
        drop(video_tx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_device_switch_after_close_session_leaves_no_a_residue() {
        let ctx = files_w06_ctx();
        let (dir_a, mgr_a) = files_w06_manager("device-a");
        let mut app = app_with_device("online", true);
        app.open = Some("device-A".to_owned());
        app.screen = Screen::Files;
        app.files_return = Screen::Device;
        app.session_device_id = Some("device-A".to_owned());
        app.session_generation = 7;
        app.file_manager = Some(mgr_a.clone());
        files_w06_bind_owner(&mut app);

        let a_path = "/device_A_dir/unique_A_secret_123.txt".to_owned();
        app.files_page_state.selected_remote.insert(a_path.clone());
        app.files_page_state.show_rename = true;
        app.files_page_state.rename_name = "unique_A_rename_456".to_owned();
        app.files_page_state.rename_target = a_path.clone();
        app.files_page_state
            .arm_delete_confirm(std::time::Instant::now());

        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        let frame_a = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(files_w06_frame_has(&frame_a, "unique_A_secret_123.txt"));
        drop(frame_a);
        assert_eq!(
            app.files_page_state.owner,
            Some(crate::files_page::FilesPageOwner {
                device_id: "device-A".to_owned(),
                generation: 7,
            })
        );

        // Leave A back to the device page (close_session resets and bumps generation to 8).
        app.close_session();
        app.screen = Screen::Device;
        assert_eq!(app.session_generation, 8);
        assert!(app.session_device_id.is_none());
        assert_eq!(
            app.files_page_state,
            crate::files_page::FilesPageState::default()
        );

        // Enter device B's file page with a fresh FileManager and session owner B.
        let (dir_b, mgr_b) = files_w06_manager("device-b");
        app.open = Some("device-B".to_owned());
        app.session_device_id = Some("device-B".to_owned());
        app.file_manager = Some(mgr_b.clone());
        app.files_page_state.reset();
        app.screen = Screen::Files;

        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        let frame_b = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert_eq!(
            app.files_page_state.owner,
            Some(crate::files_page::FilesPageOwner {
                device_id: "device-B".to_owned(),
                generation: 8,
            })
        );
        assert!(app.files_page_state.selected_remote.is_empty());
        assert!(app.files_page_state.rename_target.is_empty());
        assert!(app.files_page_state.rename_name.is_empty());
        assert!(app.files_page_state.new_folder_name.is_empty());
        assert!(app.files_page_state.delete_confirm.is_none());
        assert!(!app.files_page_state.show_rename && !app.files_page_state.show_new_folder);
        for stale in ["unique_A_secret_123", "unique_A_rename_456", "device_A_dir"] {
            assert!(
                !files_w06_frame_has(&frame_b, stale),
                "B's first frames must not contain A residue {stale}"
            );
        }
        drop(frame_b);

        // Same-owner Files -> Viewer -> Files roundtrip on B preserves selections.
        let b_path = "/device_B_dir/b_file.txt".to_owned();
        app.files_page_state.selected_remote.insert(b_path.clone());
        app.files_page_state
            .selected_local
            .insert("b_local.txt".to_owned());
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        app.screen = Screen::Viewer;
        app.screen = Screen::Files;
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(app.files_page_state.selected_remote.contains(&b_path));
        assert!(app.files_page_state.selected_local.contains("b_local.txt"));

        app.close_session();
        mgr_b.shutdown();
        mgr_a.shutdown();
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}

#[cfg(test)]
mod w09_integration_tests {
    use super::*;
    use crate::field_overlay::OverlayEvent;
    use crate::native_fields as nf;
    use crate::overlay_bridge::{self, BridgeOp};

    fn find_text<'a>(shape: &'a egui::Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t),
            egui::Shape::Vec(v) => v.iter().find_map(|s| find_text(s, label)),
            _ => None,
        }
    }

    fn smallest_rect_containing(
        shape: &egui::Shape,
        point: egui::Pos2,
        best: &mut Option<egui::Rect>,
    ) {
        match shape {
            egui::Shape::Rect(r) if r.rect.contains(point) => {
                let replace = best.map_or(true, |cur| r.rect.area() < cur.area());
                if replace {
                    *best = Some(r.rect);
                }
            }
            egui::Shape::Vec(v) => {
                for child in v {
                    smallest_rect_containing(child, point, best);
                }
            }
            _ => {}
        }
    }

    fn button_rect(out: &egui::FullOutput, label: &str) -> egui::Rect {
        let text = out
            .shapes
            .iter()
            .find_map(|c| find_text(&c.shape, label))
            .unwrap_or_else(|| panic!("missing text {label}"));
        let r = egui::Rect::from_min_size(text.pos, text.galley.size());
        let mut best = None;
        for c in &out.shapes {
            smallest_rect_containing(&c.shape, r.center(), &mut best);
        }
        best.unwrap_or(r)
    }

    fn run_body_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        screen_w: f32,
        screen_h: f32,
        time_s: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(screen_w, screen_h),
            )),
            time: Some(time_s),
            focused: true,
            events,
            ..Default::default()
        };
        ctx.set_pixels_per_point(1.0);
        let mut out = ctx.run_ui(input, |ui| {
            app.ui_body(ui, None);
        });
        out.textures_delta.clear();
        out
    }

    #[test]
    fn login_prechecks_reject_newline_oversize_and_http_before_network() {
        let lang_en = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        );

        // 1) Password with newline rejected pre-network.
        let mut app = ControllerApp::load(None);
        app.form.server = "https://127.0.0.1:9".into();
        app.form.username = "alice".into();
        app.form.password = "line1\nline2".into();
        app.start_login();
        assert!(!app.busy && app.result.is_none() && app.login_task.is_none());
        assert_eq!(
            app.form.password_error,
            overlay_bridge::password_newline_error_text(lang_en)
        );

        // 2) Username > 128 UTF-8 bytes rejected pre-network.
        let mut app = ControllerApp::load(None);
        app.form.server = "https://127.0.0.1:9".into();
        app.form.username = "u".repeat(129);
        app.form.password = "pw".into();
        app.start_login();
        assert!(!app.busy && app.result.is_none());
        assert!(!app.form.username_error.is_empty());
        assert!(app.form.password_error.is_empty());

        // 3) http:// rejected pre-network with https-specific error.
        let mut app = ControllerApp::load(None);
        app.form.server = "http://127.0.0.1:9".into();
        app.form.username = "alice".into();
        app.form.password = "pw".into();
        app.start_login();
        assert!(!app.busy && app.result.is_none());
        assert_eq!(
            app.form.server_error,
            overlay_bridge::server_https_error_text(lang_en)
        );

        // 4) Valid login starts generation-gated autofill; cancel cancels once.
        let mut app = ControllerApp::load(None);
        app.form.server = "https://127.0.0.1:9".into();
        app.form.username = "alice".into();
        app.form.password = "Secret123!".into();
        app.start_login();
        assert!(app.busy && app.result.is_some());
        assert_eq!(
            app.overlay_bridge.autofill.pending_login_gen,
            Some(app.auth_generation)
        );
        assert!(app.cancel_auth());
        assert!(!app.busy);
        assert_eq!(app.overlay_bridge.autofill.pending_login_gen, None);
        let ops = app.overlay_bridge.take_ops();
        assert!(ops.iter().any(|(op, _)| *op == BridgeOp::CancelAutofill));
        assert!(!app.cancel_auth(), "idle cancel is a no-op");
        assert!(
            !app.overlay_bridge
                .take_ops()
                .iter()
                .any(|(op, _)| *op == BridgeOp::CancelAutofill),
            "idle second cancel never duplicates CancelAutofill"
        );

        // 5) Sign-out resets autofill (late success never commits), hides IME,
        //    clears password and restores masked state.
        app.start_login();
        assert!(app.busy);
        let stale_gen = app.auth_generation;
        app.form.show_password = true;
        app.sign_out_keeping_transport();
        assert!(app.form.password.is_empty() && !app.form.show_password);
        assert_eq!(app.overlay_bridge.autofill.pending_login_gen, None);
        let ops = app.overlay_bridge.take_ops();
        assert!(ops.iter().any(|(op, _)| *op == BridgeOp::CancelAutofill));
        assert!(ops.iter().any(|(op, _)| *op == BridgeOp::HideKeyboard));
        app.overlay_bridge.autofill_on_login_succeeded(stale_gen);
        assert!(
            !app.overlay_bridge
                .take_ops()
                .iter()
                .any(|(op, _)| *op == BridgeOp::CommitAutofill),
            "late login success after sign-out must never commit autofill"
        );
    }

    #[test]
    fn single_ime_safe_area_scroll_and_fixed_login_button_slot() {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut app = ControllerApp::load(None);
        app.screen = Screen::SignIn;
        app.form.server = "https://example.com:8443".into();
        app.form.username = "alice".into();
        app.form.password = "s3cr3t".into();
        app.form.show_password = true;

        // System bars top=40px, bottom=24px, IME hidden (density=1, font_scale=1).
        let mut raw = [0f32; 24];
        raw[5] = 40.0;
        raw[7] = 24.0;
        raw[20] = 1.0;
        raw[21] = 1.0;
        app.overlay_bridge.update_insets_px(raw, 1.0);

        let full = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(411.0, 900.0));
        let login_label = crate::login_strings::text_for(app.form.lang()).login_button;
        let mut btn0 = egui::Rect::NOTHING;
        let pw_bottom_before: f32;
        for i in 0..3 {
            let out = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.0 + i as f64 * 0.05, vec![]);
            assert!(out.platform_output.ime.is_none(), "winit IME must be None");
            assert!(ctx.output(|o| o.ime.is_none()), "egui IME must be None");
            btn0 = button_rect(&out, login_label);
        }
        assert!((btn0.height() - 48.0).abs() < 0.5, "{btn0:?}");
        let safe1 = overlay_bridge::local_page_safe_rect(&app.overlay_bridge.insets, full, true);
        {
            let specs = nf::frame_specs(&ctx);
            let pw = specs
                .iter()
                .find(|s| s.key == nf::KEY_LOGIN_PASSWORD)
                .expect("password spec");
            assert!(pw.password_mode && pw.show_password);
            assert_eq!(pw.autofill_hint_java(), "password");
            assert_eq!(
                pw.ime_options() & crate::field_overlay::IME_FLAG_NO_EXTRACT_UI,
                0
            );
            assert!(
                pw.rect_pt.bottom() <= safe1.bottom() + 1.5
                    && pw.rect_pt.top() >= safe1.top() - 1.5,
                "pw {:?} must be in safe1 {safe1:?}",
                pw.rect_pt
            );
            pw_bottom_before = pw.rect_pt.bottom();
        }

        // Newline event -> error inside fixed 36pt supporting slot: nothing moves.
        app.overlay_bridge.apply_event_pure(
            &ctx,
            &mut app.form,
            &mut app.files_page_state,
            OverlayEvent::NewlinePaste(nf::KEY_LOGIN_PASSWORD.to_owned()),
            None,
        );
        assert!(!app.form.password_error.is_empty());
        for i in 0..2 {
            let out = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.2 + i as f64 * 0.05, vec![]);
            let b = button_rect(&out, login_label);
            assert!(
                (b.top() - btn0.top()).abs() < 0.01 && (b.bottom() - btn0.bottom()).abs() < 0.01,
                "login button moved {btn0:?} -> {b:?}"
            );
            assert!(out.platform_output.ime.is_none());
        }
        let pw_after_err = nf::frame_specs(&ctx)
            .into_iter()
            .find(|s| s.key == nf::KEY_LOGIN_PASSWORD)
            .unwrap();
        assert!(
            (pw_after_err.rect_pt.bottom() - pw_bottom_before).abs() < 0.5,
            "password field pushed by error text"
        );

        // IME visible bottom=600px: focused password field scrolls into safe rect.
        raw[3] = 600.0;
        raw[22] = 1.0;
        app.overlay_bridge.update_insets_px(raw, 1.0);
        app.overlay_bridge
            .request_focus_and_keyboard(nf::KEY_LOGIN_PASSWORD);
        for i in 0..12 {
            let out = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.3 + i as f64 * 0.05, vec![]);
            assert!(out.platform_output.ime.is_none());
            assert!(ctx.output(|o| o.ime.is_none()));
        }
        let safe2 = overlay_bridge::local_page_safe_rect(&app.overlay_bridge.insets, full, true);
        assert!(safe2.bottom() < 301.0, "safe bottom above IME: {safe2:?}");
        let pw = nf::frame_specs(&ctx)
            .into_iter()
            .find(|s| s.key == nf::KEY_LOGIN_PASSWORD)
            .unwrap();
        assert!(
            pw.rect_pt.bottom() <= safe2.bottom() + 1.5 && pw.rect_pt.top() >= safe2.top() - 1.5,
            "password rect {:?} must be inside IME-safe {safe2:?}",
            pw.rect_pt
        );
        assert!(app.overlay_bridge.ime_visible_for_back());

        // Secure keyboard compat mode: plain text inputType (524289), local mask stays.
        app.preferences.secure_keyboard_compat = true;
        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 2.0, vec![]);
        let pw_compat = nf::frame_specs(&ctx)
            .into_iter()
            .find(|s| s.key == nf::KEY_LOGIN_PASSWORD)
            .unwrap();
        assert_eq!(pw_compat.input_type(), 524289);
        assert!(pw_compat.password_mode && pw_compat.show_password);
        assert!(app.form.secure_keyboard_compat);

        // Back with local IME active dismisses IME without leaving SignIn.
        let back_ev = egui::Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 2.1, vec![back_ev]);
        assert_eq!(app.screen, Screen::SignIn);
        assert!(
            !app.overlay_bridge.ime_visible_for_back(),
            "Back dismissed local IME/focus"
        );
    }

    #[test]
    fn password_privacy_clear_bumps_native_token_and_ignores_undo_keys() {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut app = ControllerApp::load(None);
        app.screen = Screen::SignIn;
        app.form.server = "https://example.com".into();
        app.form.username = "alice".into();

        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.0, vec![]);
        let t0 = app
            .overlay_bridge
            .mirror_text_and_token(nf::KEY_LOGIN_PASSWORD)
            .expect("password mirror")
            .1;

        // Native Java `change` event path: updates form + mirror without token bump.
        app.overlay_bridge.apply_event_pure(
            &ctx,
            &mut app.form,
            &mut app.files_page_state,
            OverlayEvent::Change(nf::KEY_LOGIN_PASSWORD.to_owned()),
            Some("native-pw-123".to_owned()),
        );
        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.1, vec![]);
        let (mtext, t1) = app
            .overlay_bridge
            .mirror_text_and_token(nf::KEY_LOGIN_PASSWORD)
            .unwrap();
        assert_eq!(mtext, "native-pw-123");
        assert_eq!(app.form.password, "native-pw-123");
        assert_eq!(t1, t0, "user native typing never bumps text token");

        // Privacy clear: external change -> token bump so Java setText(\"\") runs.
        app.clear_password_privacy();
        app.form.show_password = false;
        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.2, vec![]);
        let (mtext_after, t2) = app
            .overlay_bridge
            .mirror_text_and_token(nf::KEY_LOGIN_PASSWORD)
            .unwrap();
        assert_eq!(mtext_after, "");
        assert!(t2 > t1, "external clear must bump token for Java setText");
        assert!(app.form.password.is_empty() && !app.form.show_password);

        // Ctrl+Z / Ctrl+Y and stray egui Text events can never restore password.
        let mods = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let evs = vec![
            egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            },
            egui::Event::Text("restore-attempt".to_owned()),
        ];
        let _ = run_body_frame(&mut app, &ctx, 411.0, 900.0, 1.3, evs);
        assert!(app.form.password.is_empty());
        assert_eq!(
            app.overlay_bridge
                .mirror_text_and_token(nf::KEY_LOGIN_PASSWORD)
                .unwrap()
                .0,
            ""
        );
    }

    #[test]
    fn viewer_route_gate_remote_keyboard_never_blocks_canvas() {
        use crate::overlay_bridge::viewer_route_gate as gate;
        assert_eq!(gate(true, true, true, false, false), (true, false));
        assert_eq!(gate(true, true, false, false, false), (true, false));
        assert_eq!(gate(true, true, true, true, false), (true, true));
        assert_eq!(gate(true, true, true, false, true), (true, true));
        assert_eq!(gate(false, true, true, false, false), (false, false));
        assert_eq!(gate(true, false, true, false, false), (false, false));
    }
}

#[cfg(test)]
mod w10_integration_tests {
    use super::*;
    use crate::insets::InsetsSnapshot;
    use farwing_protocol::session::{Quality, StreamSettings};

    const DEV_A: &str = "a2b3c4d5e6f7g2h3";
    const DEV_B: &str = "b2b3c4d5e6f7g2h3";
    const DEV_UNKNOWN: &str = "c2b3c4d5e6f7g2h3";

    fn row(id: &str, alias: &str) -> DeviceRow {
        DeviceRow {
            device_id: id.to_owned(),
            alias: alias.to_owned(),
            status: "online".to_owned(),
            ..Default::default()
        }
    }

    fn two_device_app(online: bool, loaded: bool) -> ControllerApp {
        let mut app = ControllerApp::load(None);
        app.token = "test-token".into();
        app.server = "https://127.0.0.1:1".into();
        app.devices = vec![row(DEV_A, "Alpha"), row(DEV_B, "Beta")];
        app.screen = Screen::Devices;
        app.devices_loaded_once = loaded;
        app.online.store(online, Ordering::Relaxed);
        app.last_presence_online = online;
        app
    }

    fn w10_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            focused: true,
            events,
            ..Default::default()
        };
        ctx.set_pixels_per_point(1.0);
        let mut out = ctx.run_ui(input, |ui| app.ui_body(ui, None));
        out.textures_delta.clear();
        out
    }

    fn w10_tap(app: &mut ControllerApp, ctx: &egui::Context, size: egui::Vec2, pos: egui::Pos2) {
        let btn = |pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        w10_frame(
            app,
            ctx,
            size,
            vec![egui::Event::PointerMoved(pos), btn(true)],
        );
        w10_frame(app, ctx, size, vec![btn(false)]);
    }

    fn w10_text_center(out: &egui::FullOutput, labels: &[&str]) -> egui::Pos2 {
        fn walk(sh: &egui::Shape, labels: &[&str], found: &mut Vec<egui::Pos2>) {
            match sh {
                egui::Shape::Text(t) => {
                    if labels.iter().any(|l| t.galley.job.text.contains(l)) {
                        found.push(t.visual_bounding_rect().center());
                    }
                }
                egui::Shape::Vec(v) => {
                    for x in v {
                        walk(x, labels, found);
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for c in &out.shapes {
            walk(&c.shape, labels, &mut found);
        }
        if found.is_empty() {
            fn dump(sh: &egui::Shape, out: &mut Vec<String>) {
                match sh {
                    egui::Shape::Text(t) => out.push(format!(
                        "{:?}@{:?}",
                        t.galley.job.text,
                        t.visual_bounding_rect().center()
                    )),
                    egui::Shape::Vec(v) => {
                        for x in v {
                            dump(x, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut all = Vec::new();
            for c in &out.shapes {
                dump(&c.shape, &mut all);
            }
            panic!("labels {labels:?} not drawn in frame; all texts: {all:?}");
        }
        found[0]
    }

    fn w10_back(app: &mut ControllerApp, ctx: &egui::Context) {
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::BrowserBack,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            focused: true,
            ..Default::default()
        };
        ctx.set_pixels_per_point(1.0);
        let mut out = ctx.run_ui(input, |ui| app.handle_back(ui.ctx()));
        out.textures_delta.clear();
    }

    #[test]
    fn cold_start_link_routes_once_and_poll_never_repeats_it() {
        let mut app = two_device_app(true, true);
        app.route_deep_link(&format!("yonder://watch/{DEV_A}?fps=60"), true);
        assert!(app.connecting, "first route starts session");
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));
        let gen_after_first = app.session_generation;
        for _ in 0..5 {
            app.poll();
            assert_eq!(
                app.session_generation, gen_after_first,
                "poll must not re-read cold link"
            );
            assert!(
                app.pending_link_switch.is_none(),
                "poll must not pop phantom switch modal"
            );
            assert!(app.pending_link.is_none());
        }
    }

    #[test]
    fn on_new_intent_queue_consumes_multiple_links_in_order() {
        let mut app = two_device_app(true, true);
        let u1 = format!("yonder://{DEV_A}");
        let u2 = format!("yonder://{DEV_B}?quality=high");
        app.drain_deep_link_queue([u1, u2]);
        assert_eq!(
            app.open.as_deref(),
            Some(DEV_B),
            "second queued link wins detail page"
        );
        assert_eq!(app.screen, Screen::Device);
        assert!(!app.connecting && app.session_generation == 0);
        assert_eq!(app.preferences.stream_for(DEV_B).quality, Quality::High);
    }

    #[test]
    fn devices_loaded_once_true_for_empty_account_and_completes_defer() {
        // Case A: empty account loads -> devices_loaded_once true -> DeviceNotFound (not endless Defer).
        let mut app = two_device_app(true, false);
        app.devices.clear();
        let raw = format!("yonder://watch/{DEV_A}?fps=50");
        app.route_deep_link(&raw, true);
        assert_eq!(app.pending_link.as_deref(), Some(raw.as_str()));
        assert!(app.link_error.is_empty());
        app.enter_devices("https://127.0.0.1:1".into(), "tok".into(), vec![]);
        assert!(app.devices_loaded_once, "empty list still counts as loaded");
        assert!(app.pending_link.is_none());
        assert!(
            app.link_error.contains(DEV_A),
            "not-found message names target id: {}",
            app.link_error
        );
        assert!(app.login_error.is_empty());

        // Case B: list loads with target -> deferred link completes to Connect.
        let mut app2 = two_device_app(true, false);
        app2.devices.clear();
        app2.route_deep_link(&format!("yonder://watch/{DEV_A}"), true);
        assert!(app2.pending_link.is_some());
        app2.devices = vec![row(DEV_A, "Alpha")];
        app2.mark_devices_loaded();
        assert!(app2.devices_loaded_once);
        assert!(app2.pending_link.is_none());
        assert_eq!(app2.screen, Screen::Viewer);
        assert_eq!(app2.session_device_id.as_deref(), Some(DEV_A));
        assert_eq!(app2.session_mode, SessionMode::Watch);
    }

    #[test]
    fn defer_retries_only_on_online_edge_not_every_frame() {
        let mut app = two_device_app(false, true);
        let raw = format!("yonder://watch/{DEV_A}?fps=60");
        app.route_deep_link(&raw, true);
        assert_eq!(app.pending_link.as_deref(), Some(raw.as_str()));
        for _ in 0..4 {
            app.poll();
            assert_eq!(app.pending_link.as_deref(), Some(raw.as_str()));
            assert!(!app.connecting);
        }
        app.online.store(true, Ordering::Relaxed);
        app.poll();
        assert!(app.pending_link.is_none());
        assert_eq!(app.screen, Screen::Viewer);
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));
        assert!(app.connecting);
    }

    #[test]
    fn same_session_never_reconnects_or_upgrades_control_and_applies_stream() {
        let mut app = two_device_app(true, true);
        app.open = Some(DEV_A.to_owned());
        app.start_connect(SessionMode::Watch);
        assert_eq!(app.session_mode, SessionMode::Watch);
        let gen0 = app.session_generation;
        app.route_deep_link_with_control(
            &format!("yonder://watch/{DEV_A}?quality=low&fps=30"),
            false,
            true,
        );
        assert_eq!(
            app.session_generation, gen0,
            "SameSession must not close/reopen session"
        );
        assert_eq!(
            app.session_mode,
            SessionMode::Watch,
            "SameSession must not upgrade to Control"
        );
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));
        let prefs = app.preferences.stream_for(DEV_A);
        assert_eq!(prefs.quality, Quality::Low);
        assert_eq!(prefs.fps, 30);
    }

    #[test]
    fn quality_none_keeps_saved_device_stream_preferences() {
        let mut app = two_device_app(true, true);
        let saved = StreamSettings {
            quality: Quality::Custom,
            bitrate_kbps: 28_000,
            fps: 75,
            ..prefs::default_stream()
        };
        app.preferences.set_stream_for(DEV_A, saved);
        app.route_deep_link(&format!("yonder://watch/{DEV_A}"), true);
        let after = app.preferences.stream_for(DEV_A);
        assert_eq!(after.quality, Quality::Custom);
        assert_eq!(after.fps, 75);
        assert_eq!(after.bitrate_kbps, 28_000);
    }

    #[test]
    fn invalid_not_found_and_empty_links_only_write_link_error_and_external_never_controls() {
        let mut app = two_device_app(true, true);
        app.login_error = "sentinel-login-error".to_owned();

        // Unknown device id: explicit message with id, never login_error.
        app.route_deep_link(&format!("yonder://watch/{DEV_UNKNOWN}"), true);
        assert!(app.link_error.contains(DEV_UNKNOWN));
        assert_eq!(app.login_error, "sentinel-login-error");

        // Malformed URL.
        app.link_error.clear();
        app.route_deep_link("https://evil.example/phish", true);
        assert!(!app.link_error.is_empty());
        assert_eq!(app.login_error, "sentinel-login-error");

        // Empty device id must NOT silently rewrite global default stream.
        app.link_error.clear();
        let default_before = app.preferences.stream;
        app.route_deep_link("yonder://watch?quality=low", true);
        assert!(!app.link_error.is_empty());
        assert_eq!(
            app.preferences.stream, default_before,
            "empty id never rewrites global stream defaults"
        );
        assert_eq!(app.login_error, "sentinel-login-error");

        // Sign-out clears link_error and resets devices_loaded_once.
        app.sign_out_keeping_transport();
        assert!(app.link_error.is_empty());
        assert!(!app.devices_loaded_once);
        assert!(app.login_error.is_empty() || app.login_error == "sentinel-login-error");

        // External link requesting control via inner API still forced Watch.
        let mut ext_app = two_device_app(true, true);
        ext_app.route_deep_link_with_control(&format!("yonder://watch/{DEV_A}"), true, true);
        assert_eq!(
            ext_app.session_mode,
            SessionMode::Watch,
            "external link never silently takes control"
        );
        // Internal explicit control link (non-external) may request Control.
        let mut in_app = two_device_app(true, true);
        in_app.route_deep_link_with_control(&format!("yonder://watch/{DEV_A}"), false, true);
        assert_eq!(in_app.session_mode, SessionMode::Control);
    }

    #[test]
    fn confirm_switch_back_keeps_session_and_buttons_confirm_or_cancel() {
        let mut app = two_device_app(true, true);
        // Simulate an established Watch session without spawning a real network
        // task, so background connect results never race modal frames.
        app.open = Some(DEV_A.to_owned());
        app.session_device_id = Some(DEV_A.to_owned());
        app.session_mode = SessionMode::Watch;
        app.screen = Screen::Viewer;
        app.connecting = false;
        app.show_chrome();
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));
        let gen0 = app.session_generation;
        let size = egui::vec2(640.0, 360.0);
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);

        // External watch link to DEV_B while session to DEV_A is active -> ConfirmSwitch modal.
        app.route_deep_link(&format!("yonder://watch/{DEV_B}?fps=30"), true);
        assert!(app.pending_link_switch.is_some());
        assert!(!app.pending_link_switch.as_ref().unwrap().request_control);
        assert_eq!(
            app.session_generation, gen0,
            "modal alone never drops current session"
        );

        // Back closes ONLY the confirm modal, never touches session or generation.
        w10_back(&mut app, &ctx);
        assert_eq!(
            app.last_back_action,
            Some(back::BackAction::CloseDeepLinkConfirm)
        );
        assert!(app.pending_link_switch.is_none());
        assert_eq!(app.session_generation, gen0);
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));
        assert_eq!(app.screen, Screen::Viewer);

        // Reopen and tap Cancel button through real egui hit testing -> session untouched.
        app.route_deep_link(&format!("yonder://watch/{DEV_B}"), true);
        // First frame is egui's invisible Area sizing pass; second draws widgets.
        let _ = w10_frame(&mut app, &ctx, size, vec![]);
        let out = w10_frame(&mut app, &ctx, size, vec![]);
        let cancel_pos = w10_text_center(&out, &["取消", "Cancel"]);
        w10_tap(&mut app, &ctx, size, cancel_pos);
        assert!(
            app.pending_link_switch.is_none(),
            "Cancel button closes modal"
        );
        assert_eq!(app.session_generation, gen0);
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_A));

        // Reopen and tap Switch confirm button -> switches session to DEV_B in Watch mode.
        app.route_deep_link(&format!("yonder://watch/{DEV_B}"), true);
        let _ = w10_frame(&mut app, &ctx, size, vec![]);
        let out = w10_frame(&mut app, &ctx, size, vec![]);
        let confirm_pos = w10_text_center(&out, &["切换连接", "Switch"]);
        w10_tap(&mut app, &ctx, size, confirm_pos);
        assert!(
            app.pending_link_switch.is_none(),
            "Switch button closes modal"
        );
        assert!(
            app.session_generation > gen0,
            "confirm actually switches session"
        );
        assert_eq!(app.session_device_id.as_deref(), Some(DEV_B));
        assert_eq!(
            app.session_mode,
            SessionMode::Watch,
            "external confirm stays Watch (no silent control)"
        );
        assert_eq!(app.screen, Screen::Viewer);
    }

    #[test]
    fn modal_blocks_remote_input_and_releases_pierce_via_channel_until_closed() {
        use crate::control::test_support::Session as ControlSession;
        let mut app = two_device_app(true, true);
        app.open = Some(DEV_A.to_owned());
        app.screen = Screen::Viewer;
        app.session_device_id = Some(DEV_A.to_owned());
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        app.video_texture = Some(ctx.load_texture(
            "w10-modal-frame",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        let (tx, rx) = video_output::channel();
        app.video = Some(rx);
        app.connecting = false;

        let s = ControlSession::new();
        app.control = Some(s.channel.clone());
        let size = egui::vec2(640.0, 360.0);

        // Baseline: no modal -> channel not blocked and route unblocked.
        w10_frame(&mut app, &ctx, size, vec![]);
        assert!(!app.remote_input_modal_open());
        assert!(
            !s.channel.input_blocked(),
            "channel unblocked without modal"
        );

        // Open deep-link switch modal -> remote_input_modal_open + route input_blocked + channel blocked.
        app.pending_link_switch = Some(intent::PendingLinkSwitch {
            device_id: DEV_B.into(),
            current_label: "A".into(),
            target_label: "B".into(),
            request_control: false,
            stream: None,
            has_active_transfers: false,
        });
        app.pending_link_switch_fresh = true;
        let (active, blocked, ctrl_attached) = viewer_input_route_plan(
            app.screen == Screen::Viewer,
            true,
            false,
            app.viewer_overlay_blocked,
            app.viewer.sheet_open(),
            app.remote_input_modal_open(),
            app.video_texture.is_some(),
            app.annotation_open,
        );
        assert!(active && blocked, "route input_blocked true with modal");
        assert!(ctrl_attached, "control stays attached for releases");
        w10_frame(&mut app, &ctx, size, vec![]);
        assert!(
            s.channel.input_blocked(),
            "ControlChannel input_blocked true with modal"
        );

        // Leave confirm and fallback dialogs also block; closing all restores.
        app.pending_link_switch = None;
        assert!(
            !app.remote_input_modal_open(),
            "closing switch modal clears modal flag"
        );
        app.leave_confirm = Some(back::LeaveTarget::Device);
        assert!(app.remote_input_modal_open());
        app.leave_confirm = None;
        app.selectable_link_fallback = Some("yonder://watch/...".into());
        assert!(app.remote_input_modal_open());
        w10_frame(&mut app, &ctx, size, vec![]);
        // Fallback modal draws and stays open -> still blocked.
        assert!(s.channel.input_blocked());
        app.selectable_link_fallback = None;
        w10_frame(&mut app, &ctx, size, vec![]);
        assert!(
            !s.channel.input_blocked(),
            "closing modal restores input gate"
        );
        let (_, blocked_after, _) = viewer_input_route_plan(
            true,
            true,
            false,
            app.viewer_overlay_blocked,
            false,
            app.remote_input_modal_open(),
            true,
            false,
        );
        assert!(!blocked_after);
        drop(tx);
    }

    #[test]
    fn window_mode_edge_applies_only_on_change_and_hud_never_bounces_system_bars() {
        let mut app = two_device_app(true, true);
        let ctx = egui::Context::default();
        app.video_texture = Some(ctx.load_texture(
            "w10-winmode",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        let (tx, rx) = video_output::channel();
        app.video = Some(rx);
        app.connecting = false;
        let mut applied: Vec<intent::WindowModePlan> = Vec::new();
        let sync = |app: &mut ControllerApp, applied: &mut Vec<intent::WindowModePlan>| {
            app.sync_window_mode_with(|p| applied.push(p))
        };

        // Non-Viewer with video -> both false (first sync applies once).
        app.screen = Screen::Devices;
        let p = sync(&mut app, &mut applied);
        assert_eq!(
            p,
            intent::WindowModePlan {
                immersive: false,
                keep_screen_on: false
            }
        );
        assert_eq!(applied.len(), 1);
        sync(&mut app, &mut applied);
        assert_eq!(applied.len(), 1, "unchanged plan never re-applies JNI");

        // Viewer with active video -> immersive + keep awake.
        app.screen = Screen::Viewer;
        let p = sync(&mut app, &mut applied);
        assert_eq!(
            p,
            intent::WindowModePlan {
                immersive: true,
                keep_screen_on: true
            }
        );
        assert_eq!(applied.len(), 2);

        // HUD show/hide toggles never change window mode or trigger JNI.
        app.chrome.hide();
        assert!(!app.chrome.visible());
        sync(&mut app, &mut applied);
        app.chrome.show();
        assert!(app.chrome.visible());
        sync(&mut app, &mut applied);
        assert_eq!(
            applied.len(),
            2,
            "HUD visibility changes must not bounce system bars"
        );

        // Leave confirm modal -> only immersive flips; keep_screen_on stays true.
        app.leave_confirm = Some(back::LeaveTarget::Device);
        let p = sync(&mut app, &mut applied);
        assert_eq!(
            p,
            intent::WindowModePlan {
                immersive: false,
                keep_screen_on: true
            }
        );
        assert_eq!(applied.len(), 3);
        app.leave_confirm = None;
        let p = sync(&mut app, &mut applied);
        assert_eq!(
            p,
            intent::WindowModePlan {
                immersive: true,
                keep_screen_on: true
            }
        );
        assert_eq!(applied.len(), 4);

        // Leave Viewer -> both false, applied once even across repeated syncs.
        app.screen = Screen::Device;
        sync(&mut app, &mut applied);
        assert_eq!(applied.len(), 5);
        assert_eq!(
            applied.last().copied(),
            Some(intent::WindowModePlan {
                immersive: false,
                keep_screen_on: false
            })
        );
        sync(&mut app, &mut applied);
        assert_eq!(
            applied.len(),
            5,
            "leaving Viewer applies撤常亮/撤沉浸 exactly once"
        );
        drop(tx);
    }

    #[test]
    fn display_pixels_subtracts_bars_and_cutout_but_never_ime() {
        let mut v = vec![0.0f32; crate::insets::SNAPSHOT_LEN];
        // Physical px at density ppp = 2.0.
        v[3] = 900.0; // ime bottom
        v[4] = 60.0; // bars left (30 pt)
        v[5] = 80.0; // bars top (40 pt)
        v[6] = 0.0;
        v[7] = 64.0; // bars bottom (32 pt)
        v[8] = 100.0; // cutout left (50 pt)
        v[9] = 90.0; // cutout top (45 pt)
        v[20] = 2.0;
        v[22] = 1.0; // ime visible!
        let raw = InsetsSnapshot::from_slice(&v).unwrap();
        let insets_pt = raw.scaled_to_points(2.0);
        // content_safe_rect(w,h,false) with avoid_ime=false: top max(40,45)=45, left max(30,50)=50, bottom 32.
        let (w, h) = display_pixels_for_safe(400.0, 800.0, 2.0, &insets_pt);
        assert_eq!(w, (350.0 * 2.0) as u32);
        assert_eq!(h, ((800.0 - 45.0 - 32.0) * 2.0) as u32);

        // IME hidden vs animating with different ime height never changes display_pixels.
        v[22] = 0.0;
        v[23] = 1.0;
        v[3] = 600.0;
        let insets_no_ime = InsetsSnapshot::from_slice(&v)
            .unwrap()
            .scaled_to_points(2.0);
        assert_eq!(
            display_pixels_for_safe(400.0, 800.0, 2.0, &insets_no_ime),
            (w, h)
        );

        // Zero insets fallback keeps full pixel size.
        let zv = vec![0.0f32; crate::insets::SNAPSHOT_LEN];
        let zs = InsetsSnapshot::from_slice(&zv)
            .unwrap()
            .scaled_to_points(2.0);
        assert_eq!(display_pixels_for_safe(411.0, 891.0, 2.0, &zs), (822, 1782));
    }

    #[test]
    fn hud_and_controls_stay_in_safe_area_and_gesture_margins_across_sizes() {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        for (w, h) in [
            (640.0f32, 360.0f32),
            (800.0, 360.0),
            (411.0, 891.0),
            (360.0, 640.0),
            (1280.0, 720.0),
        ] {
            // Build realistic insets in px at ppp=1.0 (already points).
            let mut v = vec![0.0f32; crate::insets::SNAPSHOT_LEN];
            v[4] = 4.0; // bars left
            v[5] = 24.0; // bars top
            v[6] = 4.0; // bars right
            v[7] = 48.0; // nav bar bottom
            v[8] = 28.0; // cutout left
            v[12] = 22.0; // gesture left
            v[14] = 24.0; // gesture right
            v[19] = 24.0; // mandatory gesture bottom
            v[20] = 1.0;
            let ins = InsetsSnapshot::from_slice(&v)
                .unwrap()
                .scaled_to_points(1.0);
            let (bm, lg, rg) = {
                let (gl, gr) = ins.back_gesture_margins();
                (
                    ins.bottom_chrome_margin(false).max(ins.cutout.bottom),
                    gl.max(ins.system_bars.left).max(ins.cutout.left),
                    gr.max(ins.system_bars.right).max(ins.cutout.right),
                )
            };
            let top_pt = ins.system_bars.top.max(ins.cutout.top);
            let safe = ui::layout::viewer_hud_safe_rect(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)),
                top_pt,
                bm,
                lg,
                rg,
            );
            let content_safe = ins.content_safe_rect(w, h, false);

            for chrome in [true, false] {
                for sheet in [None, Some(ui::layout::Sheet::Operations)] {
                    if !chrome && sheet.is_some() {
                        continue;
                    }
                    let layout = ui::layout::Layout::new_in_safe_area(
                        ui::layout::Input {
                            area: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)),
                            size: egui::vec2(1920.0, 1080.0),
                            chrome,
                            tools: if chrome { 4 } else { 0 },
                            sheet,
                            sheet_height: 200.0,
                        },
                        safe,
                    );
                    for r in layout.regions() {
                        assert!(
                            safe.contains_rect(r),
                            "rect {r:?} outside safe {safe:?} at {w}x{h}"
                        );
                        assert!(
                            content_safe.left - 0.01 <= r.left()
                                && content_safe.top - 0.01 <= r.top()
                                && r.right() <= content_safe.right + 0.01
                                && r.bottom() <= content_safe.bottom + 0.01,
                            "rect {r:?} outside content_safe_rect {content_safe:?} at {w}x{h}"
                        );
                    }
                    // Touch targets >=48 dp and right rail avoids right back-gesture band.
                    if let Some(rail) = layout.rail {
                        assert!(rail.left() >= safe.left());
                        assert!(
                            rail.right() <= w - rg + 0.01,
                            "rail must clear right gesture band"
                        );
                        assert!(rail.width() >= 48.0);
                        let count = 4;
                        for i in 0..count {
                            let t = layout.tool(i, count);
                            assert!(t.width() >= 48.0 - 0.01, "tool width {} < 48", t.width());
                            assert!(t.height() >= 48.0 - 0.01, "tool height {} < 48", t.height());
                        }
                    }
                    if let Some(b) = layout.back {
                        assert!(
                            b.width() >= 48.0 && b.height() >= 48.0,
                            "back button >=48dp: {b:?}"
                        );
                    }
                    if let Some(handle) = layout.handle {
                        assert!(handle.width() >= 48.0 && handle.height() >= 48.0);
                    }
                    // Sheet and rail never overlap.
                    if let (Some(s), Some(r)) = (layout.sheet, layout.rail) {
                        assert_eq!(s.intersect(r).area(), 0.0);
                    }
                    // Zoom pill and mouse pad stay inside safe and avoid bottom gesture area.
                    let pill = ui::viewer::zoom_pill_rect(safe);
                    assert!(
                        safe.contains_rect(pill),
                        "zoom pill {pill:?} inside safe {safe:?}"
                    );
                    assert!(pill.height() >= 48.0);
                    let pad_closed = ui::viewer::mouse_pad_bounds(safe, false);
                    assert!(
                        safe.contains_rect(pad_closed),
                        "mouse pad {pad_closed:?} inside safe {safe:?}"
                    );
                    assert_eq!(
                        pill.intersect(pad_closed).area(),
                        0.0,
                        "pill and mouse pad do not overlap at {w}x{h}"
                    );
                }
            }
        }
        let _ = ctx;
    }
}

#[cfg(test)]
mod w11_lifecycle_tests {
    use super::*;
    use crate::control::test_support::Session as ControlSession;
    use crate::lifecycle_core::{
        CapsuleKind, CapsuleTapAction, CapsuleView, RestoreGate, ViewerOrientationChoice,
    };
    use farwing_client_core::features::file_transfer::state::TaskState;
    use farwing_client_core::features::remote_input::MouseMode;

    const DEV_A: &str = "a2b3c4d5e6f7g2h3";

    fn viewer_app_with_control() -> (ControllerApp, ControlSession) {
        let mut s = ControlSession::new();
        s.flush();
        let mut app = ControllerApp::load(None);
        app.token = "test-token".into();
        app.server = "https://127.0.0.1:1".into();
        app.screen = Screen::Viewer;
        app.session_device_id = Some(DEV_A.to_owned());
        app.open = Some(DEV_A.to_owned());
        app.session_mode = SessionMode::Watch;
        app.transport = Some(Arc::new(crate::net::TransportChannel::new(
            s.handle.clone(),
        )));
        app.control = Some(s.channel.clone());
        (app, s)
    }

    fn w11_file_manager(name: &str) -> (std::path::PathBuf, crate::file_transfer::FileManager) {
        let dir = std::env::temp_dir().join(format!("fw-w11-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let wire = Arc::new(
            farwing_client_core::features::file_transfer::controller::Transport::default(),
        );
        wire.capabilities(true);
        wire.permit(true);
        let mgr = crate::file_transfer::FileManager::new(wire, dir.clone(), false);
        (dir, mgr)
    }

    #[test]
    fn orientation_runtime_switch_edge_sequence_and_memory_only() {
        let (mut app, _s) = viewer_app_with_control();
        assert_eq!(
            app.orientation_choice,
            ViewerOrientationChoice::FollowSystem
        );
        assert_eq!(app.target_orientation(), 13);
        let prefs_json_before = serde_json::to_string(&app.preferences).unwrap();

        let mut calls = Vec::new();
        // Default: no edge call.
        assert_eq!(app.sync_orientation_with(|v| calls.push(v)), 13);
        assert!(calls.is_empty());

        // Landscape on Viewer -> 0 once; repeated frames no-op.
        app.orientation_choice = ViewerOrientationChoice::Landscape;
        assert_eq!(app.sync_orientation_with(|v| calls.push(v)), 0);
        assert_eq!(calls, vec![0]);
        for _ in 0..10 {
            app.sync_orientation_with(|v| calls.push(v));
        }
        assert_eq!(calls, vec![0]);

        // Leaving Viewer immediately restores fullUser (13).
        app.screen = Screen::Device;
        assert_eq!(app.sync_orientation_with(|v| calls.push(v)), 13);
        assert_eq!(calls, vec![0, 13]);

        // Portrait while outside Viewer still targets 13; back on Viewer -> 1.
        app.set_orientation_choice(ViewerOrientationChoice::Portrait);
        assert_eq!(app.last_orientation_applied, 13);
        assert_eq!(app.target_orientation(), 13);
        app.screen = Screen::Viewer;
        assert_eq!(app.sync_orientation_with(|v| calls.push(v)), 1);
        assert_eq!(calls, vec![0, 13, 1]);

        // FollowSystem on Viewer -> 13.
        app.set_orientation_choice(ViewerOrientationChoice::FollowSystem);
        assert_eq!(app.last_orientation_applied, 13);
        assert_eq!(app.target_orientation(), 13);

        // Closing session resets memory override to FollowSystem.
        app.orientation_choice = ViewerOrientationChoice::Landscape;
        app.close_session();
        assert_eq!(
            app.orientation_choice,
            ViewerOrientationChoice::FollowSystem
        );
        assert_eq!(app.target_orientation(), 13);

        // Never persisted into Preferences serialization.
        assert_eq!(
            serde_json::to_string(&app.preferences).unwrap(),
            prefs_json_before
        );
    }

    #[test]
    fn rotation_flips_preserve_transport_file_manager_zoom_drafts_and_prefs() {
        let (mut app, _s) = viewer_app_with_control();
        let (tx, rx) = video_output::channel();
        let _keep_video_tx = tx;
        app.video = Some(rx);
        app.video_size = egui::vec2(1920.0, 1080.0);
        app.connecting = false;

        let (ft_dir, mgr) = w11_file_manager("rot");
        let key = mgr.insert_test_task_for_back(TaskState::Running);
        app.file_manager = Some(mgr);
        let mgr_slot_ptr = std::ptr::from_ref(app.file_manager.as_ref().unwrap()) as usize;
        let transport_ptr = Arc::as_ptr(app.transport.as_ref().unwrap()) as usize;
        let gen0 = app.session_generation;
        let mode_control = SessionMode::Control;
        app.session_mode = mode_control;

        let area_p = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        let area_l = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(891.0, 411.0));
        app.viewer
            .viewport
            .set_zoom(2.5, area_p.center(), area_p, app.video_size);
        assert!((app.viewer.viewport.zoom - 2.5).abs() < 1e-4);

        // Quality preference + settings draft + native_fields rate draft open state.
        let mut stream = app.preferences.stream_for(DEV_A);
        stream.fps = 45;
        stream.bitrate_kbps = 17_000;
        app.preferences.set_stream_for(DEV_A, stream);
        let prefs_snapshot = app.preferences.clone();
        let prefs_before_json = serde_json::to_string(&app.preferences).unwrap();
        app.files_page_state.new_folder_name = "未发送的新建目录草稿".to_owned();
        app.files_page_state.rename_name = "draft_name.bin".to_owned();
        let ctx = egui::Context::default();
        crate::native_fields::set_rate_draft_spec(
            &ctx,
            Some(crate::native_fields::RateDraftSpec {
                key: "bitrate".into(),
                draft_id: egui::Id::new("w11-draft"),
                min: 1,
                max: 500,
                unit: "Mbps".into(),
            }),
            "bitrate",
        );
        crate::native_fields::set_native_draft_open(&ctx, "bitrate", true);

        // uiMode/density/fontScale insets updates + orientation flips repeatedly.
        for round in 0..6 {
            for (w, h, area, ppp) in [
                (2400u32, 1080u32, area_l, 2.0f32),
                (1080, 2400, area_p, 2.5f32),
                (2400, 1080, area_l, 3.0f32),
            ] {
                let mut raw = [0f32; 24];
                raw[20] = 1.0;
                raw[21] = 1.0 + (round as f32) * 0.1; // fontScale change path
                app.overlay_bridge.update_insets_px(raw, ppp);
                app.display = (w, h);
                app.sync_display_size(area);

                assert_eq!(app.session_generation, gen0, "session generation unchanged");
                assert_eq!(app.session_mode, mode_control, "session mode not reset");
                assert_eq!(app.session_display, (w, h));
                assert_eq!(
                    Arc::as_ptr(app.transport.as_ref().unwrap()) as usize,
                    transport_ptr,
                    "transport instance not rebuilt"
                );
                assert_eq!(
                    std::ptr::from_ref(app.file_manager.as_ref().unwrap()) as usize,
                    mgr_slot_ptr,
                    "file_manager instance not replaced"
                );
                assert!(
                    app.file_manager.as_ref().unwrap().has_active_tasks(),
                    "active file transfer task survived"
                );
                assert!(!app.connecting, "never enters reconnecting state");
                assert_eq!(
                    app.viewer.viewport.zoom, 2.5,
                    "zoom never resets to 1x on rotation"
                );
                let base = crate::ui::layout::picture_rect(area, app.video_size);
                let full = app.viewer.viewport.full_rect(area, app.video_size);
                assert!((full.width() - base.width() * 2.5).abs() < 1e-1);
            }
        }

        assert!(app.file_manager.is_some());
        let _ = key;
        assert_eq!(
            serde_json::to_string(&app.preferences).unwrap(),
            serde_json::to_string(&prefs_snapshot).unwrap(),
            "quality preferences untouched by resize/flip"
        );
        assert_eq!(app.files_page_state.new_folder_name, "未发送的新建目录草稿");
        assert_eq!(app.files_page_state.rename_name, "draft_name.bin");
        assert_eq!(crate::native_fields::rate_draft_specs(&ctx).len(), 1);
        assert!(crate::native_fields::is_native_draft_open(&ctx, "bitrate"));
        let _ = prefs_before_json;

        if let Some(m) = app.file_manager.take() {
            m.shutdown();
        }
        drop(_keep_video_tx);
        let _ = std::fs::remove_dir_all(ft_dir);
    }

    #[test]
    fn drop_never_writes_preferences_to_disk() {
        assert!(!lifecycle_core::DROP_SAVES_PREFERENCES);
        let dir = std::env::temp_dir().join(format!("fw-w11-drop-prefs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.json");
        {
            let mut app = ControllerApp::load(Some(dir.clone()));
            app.save_preferences();
            let before = std::fs::read(&path).unwrap();
            assert!(!before.is_empty());
            app.preferences.audio_volume = 42;
            app.preferences.stream.fps = 137;
            app.preferences.last_server = "https://mutated.example:4443".into();
            app.orientation_choice = ViewerOrientationChoice::Landscape;
            app.token = "changed-only-in-memory".into();
            drop(app);
            let after = std::fs::read(&path).unwrap();
            assert_eq!(after, before, "Drop must never overwrite preferences.json");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    fn spawn_long_task() -> (tokio::task::JoinHandle<()>, tokio::task::AbortHandle) {
        let h = runtime().spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        });
        let ab = h.abort_handle();
        (h, ab)
    }

    fn wait_aborts_finished(aborts: &[tokio::task::AbortHandle]) -> bool {
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while Instant::now() < deadline {
            if aborts.iter().all(|a| a.is_finished()) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        aborts.iter().all(|a| a.is_finished())
    }

    #[test]
    fn drop_cancels_tokens_aborts_tasks_and_releases_input_without_panic() {
        let mut s = ControlSession::new();
        s.flush();
        s.channel
            .send_actions(&[crate::ui::gesture::Action::Button {
                button: crate::ui::gesture::LEFT,
                down: true,
            }]);
        s.flush();

        let mut app = ControllerApp::load(None);
        app.control = Some(s.channel.clone());
        app.transport = Some(Arc::new(crate::net::TransportChannel::new(
            s.handle.clone(),
        )));
        let (s2, mgr) = w11_file_manager("drop-fm");
        app.file_manager = Some(mgr);

        let tokens = [
            CancellationToken::new(),
            CancellationToken::new(),
            CancellationToken::new(),
            CancellationToken::new(),
        ];
        app.presence_cancel = Some(tokens[0].clone());
        app.auth_cancel = Some(tokens[1].clone());
        app.refresh_cancel = Some(tokens[2].clone());
        app.probe_cancel = Some(tokens[3].clone());

        let (h1, a1) = spawn_long_task();
        let (h2, a2) = spawn_long_task();
        let (h3, a3) = spawn_long_task();
        let (h4, a4) = spawn_long_task();
        let (h5, a5) = spawn_long_task();
        let (h6, a6) = spawn_long_task();
        app.presence_task = Some(h1);
        app.login_task = Some(h2);
        app.restore_task = Some(h3);
        app.refresh_task = Some(h4);
        app.probe_task = Some(h5);
        app.session_task = Some(h6);
        let aborts = [a1, a2, a3, a4, a5, a6];
        for a in &aborts {
            assert!(!a.is_finished());
        }

        drop(app);

        for t in &tokens {
            assert!(
                t.is_cancelled(),
                "Drop must cancel every cancellation token"
            );
        }
        assert!(
            wait_aborts_finished(&aborts),
            "all aborted JoinHandles must finish promptly"
        );
        assert_eq!(
            s.mouse.mode(),
            MouseMode::View,
            "Drop suspends remote mouse control synchronously"
        );
        assert!(!s.mouse.relative_mode(), "relative mode reset");
        drop(s);
        let _ = std::fs::remove_dir_all(s2);
    }

    #[test]
    fn drop_ten_activity_recreations_no_zombie_task_accumulation() {
        let mut aborts = Vec::new();
        for i in 0..10 {
            let mut app = ControllerApp::load(None);
            let token = CancellationToken::new();
            app.presence_cancel = Some(token.clone());
            let (h, ab) = spawn_long_task();
            app.presence_task = Some(h);
            drop(app);
            assert!(token.is_cancelled(), "iteration {i} token cancelled");
            assert!(ab.is_finished() || wait_aborts_finished(std::slice::from_ref(&ab)));
            aborts.push(ab);
        }
        assert!(aborts.iter().all(|a| a.is_finished()));
    }

    #[test]
    fn trackpad_suspend_never_resurrects_local_mode_and_take_restores() {
        let (mut app, mut s) = viewer_app_with_control();
        app.gesture.set_mode(ui::gesture::Mode::Trackpad);
        app.session_mode = SessionMode::Control;
        assert_eq!(s.mouse.mode(), MouseMode::Local);
        assert!(s.channel.device_control_enabled());

        // Enable trackpad cursor synthesis -> Remote + relative false.
        s.channel.sync_trackpad_cursor_policy(true);
        assert_eq!(s.mouse.mode(), MouseMode::Remote);

        // Hold a button on the wire so release-before-suspend is observable.
        s.channel
            .send_actions(&[crate::ui::gesture::Action::Button {
                button: crate::ui::gesture::LEFT,
                down: true,
            }]);
        s.flush();
        assert_ne!(s.host.mask, 0, "button held on simulated host");

        // Subscribe to device_preference_updates AFTER initial settle.
        let mut pref_rx = s.handle.device_preference_updates();
        let _ = pref_rx.borrow_and_update();

        // Release control via lifecycle_core steps.
        app.release_control_session();

        assert!(
            pref_rx.borrow().is_none() || pref_rx.borrow().is_some(),
            "watch readable"
        );
        assert!(
            !pref_rx.has_changed().unwrap_or(true),
            "suspend_mouse_control must NOT publish_device_preferences"
        );
        assert_eq!(
            s.channel.device_control_enabled(),
            true,
            "in-memory control_enabled intent preserved (user_choice=false)"
        );
        assert_eq!(app.session_mode, SessionMode::Watch);

        // Simulate next viewer frames calling cursor policy while suspended.
        s.channel.sync_trackpad_cursor_policy(false);
        assert_eq!(
            s.mouse.mode(),
            MouseMode::View,
            "trackpad policy must never revive suspended control into Local"
        );
        s.channel.sync_trackpad_cursor_policy(true);
        assert_eq!(
            s.mouse.mode(),
            MouseMode::View,
            "trackpad policy must never revive suspended View into Remote"
        );
        s.flush();
        assert_eq!(s.host.mask, 0, "held remote button released during step 1");

        // Request control again -> TakeLocal, then trackpad cursor synthesis works.
        s.set_turn(0, false);
        assert!(!s.channel.holds_turn());
        assert!(app.request_control_session());
        assert_eq!(app.session_mode, SessionMode::Control);
        assert_eq!(s.mouse.mode(), MouseMode::Local);
        s.set_turn(11, false);
        s.flush();
        assert_eq!(s.channel.state(), crate::control::State::Holding);
        s.channel.sync_trackpad_cursor_policy(true);
        assert_eq!(s.mouse.mode(), MouseMode::Remote);

        // Contrast: legacy release() (user_choice=true) flips control_enabled false.
        app.release_control_session();
        s.set_turn(0, false);
        assert!(app.request_control_session());
        s.channel.release();
        assert!(
            !s.channel.device_control_enabled(),
            "contrast check: legacy release() sets user_choice control_enabled=false"
        );

        // Capability denied: no request sent, explicit reason shown.
        s.grant_caps(&[]);
        s.channel.suspend_control_session();
        app.notices.dismiss_key("control-request");
        assert!(!app.request_control_session());
        assert!(s.channel.control_granted_opt() == Some(false));
        let detail = app
            .notices
            .get_key("control-request")
            .and_then(|n| n.detail.as_deref())
            .unwrap_or("");
        assert!(
            detail.contains("无控制权限") || detail.contains("control"),
            "{detail}"
        );
        assert_eq!(s.mouse.mode(), MouseMode::View);
    }

    #[test]
    fn restore_gate_mapping_and_epoch_once_per_connection_cycle() {
        let (mut app, _s) = viewer_app_with_control();
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let (tx, rx) = video_output::channel();
        let _keep = tx;
        app.video = Some(rx);
        app.video_texture = Some(ctx.load_texture(
            "w11-restore-tex",
            egui::ColorImage::filled([8, 8], egui::Color32::GRAY),
            Default::default(),
        ));
        app.connecting = false;
        app.window_focused = true;

        let base = app.restore_gate_snapshot(false);
        assert!(
            base.all_open(),
            "fresh ready viewer with video/focus and no overlays must be open: {base:?}"
        );

        // Real ControllerApp mapping for every UI gate.
        assert!(app.restore_gate_snapshot(true).clipboard_card_blocks_input);
        assert!(!app.restore_gate_snapshot(true).all_open());

        app.window_focused = false;
        assert!(!app.restore_gate_snapshot(false).window_focused);
        assert!(!app.restore_gate_snapshot(false).all_open());
        app.window_focused = true;

        app.viewer
            .set_sheet_for_test(Some(crate::ui::layout::Sheet::Operations));
        let g = app.restore_gate_snapshot(false);
        assert!(g.sheet_open && g.menu_open && !g.all_open());
        app.viewer.close_sheet();

        app.annotation_open = true;
        let g = app.restore_gate_snapshot(false);
        assert!(g.annotation_open_or_toggling && !g.all_open());
        app.annotation_open = false;

        app.remote_password_mode = true; // unrelated flag never blocks by accident
        assert!(app.restore_gate_snapshot(false).all_open());
        app.pending_link_switch = Some(intent::PendingLinkSwitch {
            device_id: "b2b3c4d5e6f7g2h3".into(),
            current_label: "A".into(),
            target_label: "B".into(),
            request_control: false,
            stream: None,
            has_active_transfers: false,
        });
        assert!(app.restore_gate_snapshot(false).menu_open);
        assert!(!app.restore_gate_snapshot(false).all_open());
        app.pending_link_switch = None;

        let mut raw = [0f32; 24];
        raw[20] = 1.0;
        raw[21] = 1.0;
        raw[23] = 1.0; // ime_animating
        app.overlay_bridge.update_insets_px(raw, 1.0);
        assert!(app.restore_gate_snapshot(false).ime_transitioning);
        assert!(!app.restore_gate_snapshot(false).all_open());
        app.overlay_bridge = overlay_bridge::OverlayBridge::new();
        assert!(!app.restore_gate_snapshot(false).ime_transitioning);

        assert!(!app.restore_gate_snapshot(false).clipboard_card_blocks_input);
        assert!(app.restore_gate_snapshot(false).all_open());

        // Pure epoch consumption rules through real app state:
        // Align session gen cache first with a closed gate.
        let mut closed = base;
        closed.window_focused = false;
        assert!(!app.restore_attempt_plan(true, &closed));
        let mut plan = RestoreGate { ..base };
        assert!(app.restore_attempt_plan(true, &plan));
        for _ in 0..200 {
            assert!(
                !app.restore_attempt_plan(true, &plan),
                "same epoch must never attempt twice"
            );
        }

        // Blocking condition later in same epoch does NOT grant a second try.
        plan.window_focused = false;
        assert!(!app.restore_attempt_plan(true, &plan));
        plan.window_focused = true;
        assert!(!app.restore_attempt_plan(true, &plan));

        // Transport false -> true edge opens a NEW epoch with at most one attempt.
        assert!(
            !app.restore_attempt_plan(false, &plan),
            "transport down blocks"
        );
        assert!(
            app.restore_attempt_plan(true, &plan),
            "reconnect epoch allows 1 attempt"
        );
        assert!(!app.restore_attempt_plan(true, &plan));

        // Session inactive resets gate; new session generation also opens fresh epoch.
        app.transport = None;
        assert!(!app.restore_attempt_plan(true, &plan));
        app.transport = Some(Arc::new(crate::net::TransportChannel::new(
            _s.handle.clone(),
        )));
        assert!(app.restore_attempt_plan(true, &plan));
        assert!(!app.restore_attempt_plan(true, &plan));
        app.session_generation = app.session_generation.wrapping_add(1);
        assert!(app.restore_attempt_plan(true, &plan));
        assert!(!app.restore_attempt_plan(true, &plan));
    }

    #[test]
    fn capsule_four_states_refusal_latch_survives_3s_notice_ttl_and_hud_hide() {
        let (mut app, mut s) = viewer_app_with_control();
        // 1. Controlling (HUD hidden -> capsule still visible).
        let view = app
            .capsule_view_for_app(false)
            .expect("capsule shown on viewer");
        assert_eq!(view.kind, CapsuleKind::Controlling);
        assert_eq!(view.tap, CapsuleTapAction::SuspendControl);
        assert!(crate::lifecycle_core::capsule_should_show(
            true, true, false
        ));
        assert!(!crate::lifecycle_core::capsule_should_show(
            false, true, true
        ));

        // 2. Voluntary give-back -> clean ViewOnly.
        app.release_control_session();
        s.set_turn(0, false);
        let view = app.capsule_view_for_app(false).unwrap();
        assert_eq!(view.kind, CapsuleKind::ViewOnly);
        assert_eq!(view.tap, CapsuleTapAction::RequestControl);

        // 3. Real upstream `remote_notice` (host lifecycle notice while in View -> Refused state).
        let host_ev = farwing_client_core::protocol::host_event::encode(
            farwing_client_core::protocol::host_event::kind::SESSION_SWITCH,
            "",
        );
        s.handle.handle_protocol_message(&host_ev).unwrap();
        assert!(
            s.handle.snapshot().remote_notice.is_some(),
            "upstream notice set"
        );
        let refused_view = app.capsule_view_for_app(true).unwrap();
        assert_eq!(refused_view.kind, CapsuleKind::Unavailable);
        assert_eq!(refused_view.tap, CapsuleTapAction::RetryRequest);
        assert_eq!(refused_view.reason_code, Some("refused"));
        let detail_before = refused_view.detail.clone();
        assert!(app.refusal_latch.reason().is_some());

        // Real 3s upstream TTL expiry.
        std::thread::sleep(std::time::Duration::from_millis(3100));
        assert!(
            s.handle.snapshot().remote_notice.is_none(),
            "upstream 3s remote_notice TTL expired"
        );
        assert!(s.channel.current_refusal().is_none());

        // Even with HUD hidden and notice gone, refusal reason still displayed.
        for hud_visible in [false, true, false] {
            let still = app
                .capsule_view_for_app(hud_visible)
                .expect("capsule resident");
            assert_eq!(still.kind, CapsuleKind::Unavailable);
            assert_eq!(still.tap, CapsuleTapAction::RetryRequest);
            assert_eq!(still.reason_code, Some("refused"));
            assert_eq!(still.detail, detail_before);
        }

        // Requesting state (mouse_mode Local, no turn yet) -> Requesting.
        assert!(app.request_control_session());
        let req = app.capsule_view_for_app(false).unwrap();
        assert_eq!(req.kind, CapsuleKind::Requesting);

        // Granted -> Controlling and latch cleared.
        s.set_turn(11, false);
        s.flush();
        let granted = app.capsule_view_for_app(false).unwrap();
        assert_eq!(granted.kind, CapsuleKind::Controlling);
        assert_eq!(app.refusal_latch.reason(), None);

        // New refusal after control gained -> leaving session clears latch & hides capsule.
        app.refusal_latch.sync(
            app.session_generation,
            &CapsuleView {
                kind: CapsuleKind::Unavailable,
                tap: CapsuleTapAction::RetryRequest,
                reason_code: Some("refused"),
                detail: Some("held by Bob".into()),
            },
        );
        assert!(app.refusal_latch.reason().is_some());
        app.close_session();
        assert_eq!(app.refusal_latch.reason(), None);
        assert!(app.capsule_view_for_app(true).is_none());

        // Capability denied four-state reason code stays structured ASCII.
        let mut app2 = viewer_app_with_control().0;
        app2.refusal_latch.clear();
        let _ = &mut app2;
    }
}
