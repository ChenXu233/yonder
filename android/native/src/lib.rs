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

use eframe::egui;
use farwing_protocol::session::StreamSettings;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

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
mod control;
mod deeplink;
mod display_tools;
mod display_ui;
mod editor;
#[allow(dead_code)]
mod field_ime;
mod field_overlay;
mod file_saf;
mod file_transfer;
mod files_page;
mod haptics;
mod ime;
mod input_router;
mod insets;
mod intent;
mod keyboard;
mod latched;
mod login_strings;
#[cfg(test)]
mod login_tls_tests;
#[cfg(target_os = "android")]
mod media_codec;
mod native_fields;
mod net;
mod overlay_bridge;
mod pages;
mod picture_tools;
mod prefs;
mod secret_store;
mod session;
mod session_actions;
mod settings_extra;
mod software_decode;
mod ui;
mod video_output;
mod video_receive;
mod video_tracks;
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
    input_error: String,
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
    /// The launch link, applied once the device list can honour it.
    pending_link: Option<String>,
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
    session_device_id: Option<String>,
    session_generation: u64,
    all_files_access: bool,
    last_all_files_check: std::time::Instant,
    videos: Option<crate::video_tracks::VideoTrackManager>,
    pip_texture: Option<egui::TextureHandle>,
    pip_size: egui::Vec2,
    clipboard_note: String,
    clipboard_dismissed: bool,
    last_clipboard_offer: u32,
    settings_category: crate::ui::settings::Category,
    settings_subpage: Option<crate::ui::settings::Subpage>,
    settings_notice: String,
    pub(crate) back_override: Option<back::BackAction>,
    #[allow(dead_code)]
    pub(crate) last_back_action: Option<back::BackAction>,
    leave_confirm: Option<back::LeaveTarget>,
    leave_confirm_opened_at_frame: u64,
    back_preview: back::BackPreview,
    pending_back_invokes: usize,
    window_focused: bool,
    #[cfg(target_os = "android")]
    back_bridge: Option<back::AndroidBackBridge>,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: Option<PathBuf>) -> Self {
        install_cjk_font(&cc.egui_ctx);
        ui::theme::configure(&cc.egui_ctx);
        Self::load(data_dir)
    }

    fn load(data_dir: Option<PathBuf>) -> Self {
        let store = data_dir.as_deref().map(prefs::Store::new);
        let preferences = store.as_ref().map(prefs::Store::load).unwrap_or_default();
        let audio =
            crate::audio::AudioDevices::new(preferences.audio_volume, preferences.audio_muted);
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
            input_error: String::new(),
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
            session_device_id: None,
            session_generation: 0,
            all_files_access: crate::file_saf::is_all_files_access(),
            last_all_files_check: std::time::Instant::now(),
            videos: None,
            pip_texture: None,
            pip_size: egui::Vec2::ZERO,
            clipboard_note: String::new(),
            clipboard_dismissed: false,
            last_clipboard_offer: u32::MAX,
            settings_category: crate::ui::settings::Category::default(),
            settings_subpage: None,
            settings_notice: String::new(),
            back_override: None,
            last_back_action: None,
            leave_confirm: None,
            leave_confirm_opened_at_frame: 0,
            back_preview: back::BackPreview::default(),
            pending_back_invokes: 0,
            window_focused: true,
            #[cfg(target_os = "android")]
            back_bridge: None,
        }
    }

    /// The saved preferences, written back after a change. A write that fails
    /// is reported where the user is looking instead of being swallowed.
    fn save_preferences(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        if let Err(error) = store.save(&self.preferences) {
            log::warn!("save Android preferences: {error:#}");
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
    }

    /// Abort the session and forget everything it owned.
    fn close_session(&mut self) {
        self.release_remote_inputs();
        self.remote_input_gate = control::InputGateState::default();
        self.viewer_overlay_blocked = false;
        if let Some(control) = self.control.as_ref() {
            control.set_input_blocked(false);
        }
        self.editor = None;
        self.typing.take();
        self.input_error.clear();
        self.session_result = None;
        self.annotation = None;
        self.annotation_open = false;
        self.annotation_restore_control = false;
        self.pending_open_files = false;
        self.current_screen_override = None;
        self.pip_screen = None;
        self.audio.suspend_playback();
        self.audio.release_audio();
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
        self.clipboard_note.clear();
        self.clipboard_dismissed = false;
        self.settings_subpage = None;
        self.settings_notice.clear();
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
            self.connection_notice = Some("设备状态未知，请刷新后重试。");
            self.session_status = "设备状态未知，请刷新后重试。".to_owned();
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
        self.session_status = "正在连接…".to_owned();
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
        self.status = format!("已同步 {} 台设备", self.devices.len());
        self.screen = Screen::Devices;
        // A link that started this launch is applied now, when the device it
        // names can be looked up.
        if let Some(link) = self.pending_link.take() {
            self.apply_link(&link);
        }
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
                                self.status = format!("已同步 {} 台设备", self.devices.len());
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
                    if was_refreshing {
                        self.list_error = strings_for(lang).task_interrupted.to_owned();
                    }
                }
            }
        }
    }

    /// Collect the results of the background work started earlier.
    fn poll(&mut self) {
        self.poll_login_results();
        if let Some(result) = self
            .session_result
            .as_ref()
            .and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("连接在收到被控端应答前结束".to_owned()))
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
                    self.session_status = format!("连接失败：{error}");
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
        if self.screen == Screen::Device
            && self.online.load(Ordering::Relaxed)
            && let Some(link) = self.pending_link.take()
        {
            self.apply_link(&link);
        }
    }

    fn refresh_connection_notice(&mut self) {
        let Some(reason) = self.connection_notice else {
            return;
        };
        let current = self.open_device().map_or(
            Some("设备状态未知，请刷新后重试。"),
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

    /// Choose the device and stream named by the launch link.
    ///
    /// A link is applied like a tap would be — the stream it states is saved
    /// for the device, and the viewer opens when it asked to watch — so the
    /// link and the settings page have the same effect. A link starts a
    /// watch-only session: taking control is an explicit choice on the device
    /// page, not something a link does on its own.
    fn apply_link(&mut self, text: &str) {
        let link = match deeplink::parse(text) {
            Ok(link) => link,
            Err(error) => {
                // Link failures go to their own overlay variable, never to
                // `login_error` (which only holds sign-in/session errors).
                self.link_error = format!("链接无法使用：{error}");
                log::warn!("refused Yonder link: {error}");
                return;
            }
        };
        log::info!(
            "opening link: device={} watch={} settings={}",
            link.device_id,
            link.watch,
            link.stream.is_some()
        );
        self.pending_link = None;
        if link.device_id.is_empty() {
            // No device: the link only changes the default every device
            // starts at.
            if let Some(stream) = link.stream {
                if stream.quality == farwing_protocol::session::Quality::Lossless {
                    self.preferences.lossless444 = true;
                }
                self.preferences.stream = self.preferences.clean_stream(stream);
                self.save_preferences();
            }
            return;
        }
        if let Some(stream) = link.stream {
            if stream.quality == farwing_protocol::session::Quality::Lossless {
                self.preferences.lossless444 = true;
            }
            self.preferences.set_stream_for(&link.device_id, stream);
            self.save_preferences();
        }
        self.open = Some(link.device_id.clone());
        // A link that names a device the list has not loaded yet still opens
        // its page: the row comes from the list once it refreshes.
        let known = self
            .devices
            .iter()
            .any(|device| device.device_id == link.device_id);
        if !known {
            self.start_refresh();
        }
        self.screen = Screen::Device;
        if link.watch && known {
            if self.online.load(Ordering::Relaxed) {
                self.start_connect(SessionMode::Watch);
            } else {
                self.pending_link = Some(deeplink::watch_link(&link.device_id));
            }
        }
    }

    /// Remember the launch link until the device list confirms the target.
    fn start_with_link(&mut self, link: Option<String>) {
        self.pending_link = link;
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

/// The screen in physical pixels: the host scores its tiers against this, so
/// a phone asks for the size it actually shows instead of a fixed 720p.
fn display_pixels(ctx: &egui::Context) -> (u32, u32) {
    // The viewport rect is in points; `pixels_per_point` carries the density,
    // so the product is the panel's pixel grid.
    let scale = ctx.pixels_per_point();
    let rect = ctx.viewport_rect();
    let width = (rect.width() * scale).round().max(1.0);
    let height = (rect.height() * scale).round().max(1.0);
    (
        width.clamp(320.0, 7680.0) as u32,
        height.clamp(240.0, 4320.0) as u32,
    )
}

/// NativeActivity can read the platform CJK collection. Load it instead of
/// shipping a ~18 MB font in the APK; a bundled subset comes with the release
/// packaging work.
#[cfg(target_os = "android")]
fn install_cjk_font(ctx: &egui::Context) {
    let Ok(bytes) = std::fs::read("/system/fonts/NotoSansCJK-Regular.ttc") else {
        log::warn!("Android CJK font not found");
        return;
    };

    let mut fonts = egui::FontDefinitions::default();
    let mut data = egui::FontData::from_owned(bytes);
    data.index = 0;
    fonts
        .font_data
        .insert("android-cjk".to_owned(), data.into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        if let Some(fonts) = fonts.families.get_mut(&family) {
            if family == egui::FontFamily::Monospace {
                fonts.push("android-cjk".to_owned());
            } else {
                fonts.insert(0, "android-cjk".to_owned());
            }
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(not(target_os = "android"))]
fn install_cjk_font(_ctx: &egui::Context) {}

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

    fn needs_display_update(&self) -> bool {
        self.screen == Screen::Viewer
            && self.video.is_some()
            && !self.connecting
            && self.connection_notice.is_none()
            && turned_over(self.session_display, self.display)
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
            self.session_status = "画面已结束".to_owned();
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
        crate::native_fields::begin_frame(&ctx);
        let display = display_pixels(&ctx);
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

        // The offer states the size once, when the session starts, and the
        // host keeps encoding for it. With ADJUST_NOTHING the keyboard never
        // resizes the window, so rotation detection works even with IME open.
        if self.needs_display_update() {
            log::info!("the panel turned; asking the host for the new shape");
            let mode = self.session_mode;
            self.start_connect(mode);
        }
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
        self.handle_back(&ctx);
        if ui.input(|i| i.pointer.any_down()) {
            self.chrome.hold();
        }
        self.chrome.settle(std::time::Instant::now());
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(false))) {
            self.window_focused = false;
            self.on_window_focus_lost();
        }
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.window_focused = true;
            self.audio.focus_audio();
        }

        // HUD safe margins: bottom avoids IME/navigation (and viewer bar/strip
        // refines it further before `picture`), sides avoid back-gesture bands.
        let (gesture_l, gesture_r) = self.overlay_bridge.insets.back_gesture_margins();
        let bottom_margin = self
            .overlay_bridge
            .insets
            .bottom_chrome_margin(self.editor.is_some());
        crate::native_fields::set_hud_margins(&ctx, bottom_margin, gesture_l, gesture_r);

        self.draw_pages_with_preview(ui);

        // Selectable full-link fallback when system clipboard write failed.
        if let Some(link_text) = self.selectable_link_fallback.clone() {
            let mut close_clicked = false;
            let mut recopy = false;
            egui::Window::new(if language_en { "Copy link" } else { "复制链接" })
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    let w = (ctx.viewport_rect().width() - 48.0).clamp(260.0, 380.0);
                    ui.set_width(w);
                    ui.add(egui::Label::new(
                        egui::RichText::new(if language_en {
                            "System clipboard is unavailable. Long-press the full link below to select and copy:"
                        } else {
                            "系统剪贴板暂不可写。请长按下方完整链接进行选择复制："
                        })
                        .size(ui::theme::SMALL)
                        .color(ui::theme::TEXT),
                    )
                    .wrap());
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
                                egui::Button::new(if language_en { "Retry copy" } else { "重试复制" }),
                            )
                            .clicked()
                        {
                            recopy = true;
                        }
                        if ui
                            .add_sized(
                                [120.0, 48.0],
                                egui::Button::new(if language_en { "Close" } else { "关闭" }),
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
                    self.copy_note = "链接已复制。".to_owned();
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
        self.sync_back_bridge(&ctx);
        self.handle_auth_ui_tail(&ctx);

        let suppressed = self.cert_dialog_open
            || self.confirm_reset_identity
            || self.confirm_sign_out
            || !self.link_error.is_empty()
            || self.leave_confirm.is_some()
            || self.selectable_link_fallback.is_some()
            || self.back_preview.active;
        self.overlay_bridge.finish_frame(
            &ctx,
            &mut self.form,
            &mut self.files_page_state,
            suppressed,
            self.editor.is_some(),
        );

        #[cfg(target_os = "android")]
        {
            let mut route = self.viewer_input.borrow_mut();
            // Remote keyboard open never blocks canvas input (`viewer_route_gate`).
            let (active, input_blocked) = crate::overlay_bridge::viewer_route_gate(
                self.screen == Screen::Viewer,
                ui.input(|i| i.focused),
                self.editor.is_some(),
                self.viewer_overlay_blocked,
                self.viewer.sheet_open(),
            );
            route.window = winit_window_id.filter(|_| active);
            route.input_blocked = input_blocked;
            route.pixels_per_point = ctx.pixels_per_point();
            route.control = self
                .control
                .as_ref()
                .filter(|_| active && self.video_texture.is_some() && !self.annotation_open)
                .map(Arc::downgrade)
                .unwrap_or_default();
            if !active {
                route.raw_touch.clear();
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = winit_window_id;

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

        // Single-IME invariant: egui never drives winit's IME (`PlatformOutput::ime`).
        ctx.output_mut(|o| o.ime = None);
    }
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
    use winit::platform::android::activity::WindowManagerFlags;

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

    // Watching a stream does not require periodic touches to stay awake.
    app.set_window_flags(
        WindowManagerFlags::KEEP_SCREEN_ON,
        WindowManagerFlags::empty(),
    );

    // A launch link says which device and stream to use.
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
        assert_eq!(
            app.pending_link.as_deref(),
            Some("yonder://watch/a2b3c4d5e6f7g2h3")
        );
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
    fn rotation_waits_for_settings_and_uses_the_last_offered_shape() {
        let mut app = app_with_device("online", true);
        let (_sender, receiver) = video_output::channel();
        app.video = Some(receiver);
        app.session_display = (1080, 2400);
        app.display = (2400, 1080);
        app.screen = Screen::ViewingSettings;
        assert!(!app.needs_display_update());
        app.screen = Screen::Viewer;
        assert!(app.needs_display_update());
        app.connecting = true;
        assert!(!app.needs_display_update());
        app.connecting = false;
        app.connection_notice = Some("已断线");
        assert!(!app.needs_display_update());
        app.connection_notice = None;
        app.session_display = app.display;
        assert!(!app.needs_display_update());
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
