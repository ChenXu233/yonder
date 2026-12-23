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
mod field_ime;
mod file_saf;
mod file_transfer;
mod files_page;
mod haptics;
mod ime;
mod input_router;
mod intent;
mod keyboard;
mod latched;
mod login_strings;
#[cfg(test)]
mod login_tls_tests;
#[cfg(target_os = "android")]
mod media_codec;
mod net;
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
    /// Local text fields talk to the system IME through field_ime (no dialog).
    field_ime: field_ime::LocalIme,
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
            field_ime: field_ime::LocalIme::default(),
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
        self.form.server_origin_hint =
            cert_pin::canonical_origin(&self.form.server).unwrap_or_default();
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
        let lang = farwing_client_core::i18n::language();
        self.login_error.clear();
        self.form.server_error.clear();
        self.form.username_error.clear();
        self.form.password_error.clear();

        // Pure local validation before any network task or password use: field
        // errors go next to their field and never push the login button.
        if cert_pin::canonical_origin(&self.form.server).is_err() {
            self.form.server_error = net::LoginError::InvalidAddress.text(lang);
            return;
        }
        let username = self.form.username.trim().to_owned();
        if username.is_empty() || username.chars().any(char::is_control) || username.len() > 128 {
            self.form.username_error = net::LoginError::InvalidUsername.text(lang);
            return;
        }
        if self.form.password.is_empty() || self.form.password.len() > 1024 {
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
                            self.clear_password_privacy();
                            self.form.security_warning =
                                if login.security_fallback || !session.keyring {
                                    strings_for(lang).keystore_fallback_warning.to_owned()
                                } else {
                                    String::new()
                                };
                            self.enter_devices(login.server, login.access_token, login.devices);
                        }
                        Err(error) => self.handle_login_error(error, lang),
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
    let rect = ctx.content_rect();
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
            && self.editor.is_none()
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
    /// Draw the active screen into the supplied UI area.
    fn draw_active_screen(&mut self, ui: &mut egui::Ui) {
        // When the soft keyboard overlays instead of resizing the window,
        // keep the layout above it; field_ime reports 0 once window is resized.
        let bottom_inset = self.field_ime.occlusion_points(ui.ctx());
        let max_rect = field_ime::inset_bottom_rect(ui.max_rect(), bottom_inset);
        ui.scope_builder(egui::UiBuilder::new().max_rect(max_rect), |ui| {
            self.draw_active_screen(ui);
        });
    }

    /// Draw active pages with predictive Back preview translation and scrim
    /// when a gesture is in progress; never mutates navigation/session state.
    fn draw_pages_with_preview(&mut self, ui: &mut egui::Ui) {
        if self.back_preview.active && self.back_preview.progress > 0.0 {
            let full = ui.max_rect();
            let p = self.back_preview.progress.clamp(0.0, 1.0);
            let dir = if self.back_preview.edge == 1 {
                -1.0
            } else {
                1.0
            };
            let rect = full.translate(egui::vec2(dir * p * full.width() * 0.15, 0.0));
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
            self.draw_screen_pages(ui);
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
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Before the first frame the context still reports a placeholder rect on
        // Android, so the panel size is read here rather than at construction:
        // the offer must state the screen the session will actually draw on.
        let display = display_pixels(ui.ctx());
        self.display = display;
        let language_en = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        );
        self.form.language_en = language_en;
        ui::devices::set_ui_english(language_en);
        // The offer states the size once, when the session starts, and the
        // host keeps encoding for it: a phone turned mid-stream would go on
        // receiving the shape it was held in. Turning it is the one moment
        // worth starting over for.
        if self.needs_display_update() {
            log::info!("the panel turned; asking the host for the new shape");
            let mode = self.session_mode;
            self.start_connect(mode);
        }
        self.poll();
        if self.pending_password_undoer_clear {
            auth_dialogs::clear_password_undoer(ui.ctx());
            self.pending_password_undoer_clear = false;
        }
        if self.pending_focus_password {
            let password_id = ui::login::password_field_id();
            ui.ctx().memory_mut(|m| m.request_focus(password_id));
            self.pending_focus_password = false;
        }
        self.field_ime
            .poll_input(ui.ctx(), self.native, self.editor.is_some());
        // Upload the newest frame before the viewer draws it, so the picture
        // on screen is this frame rather than the previous one.
        self.pump_video(ui.ctx());
        self.pump_pip_video(ui.ctx());
        self.handle_back(ui.ctx());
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
        self.draw_pages_with_preview(ui);
        if self.leave_confirm.is_some() {
            let opened_this_frame =
                self.leave_confirm_opened_at_frame == ui.ctx().cumulative_frame_nr();
            let action = back::draw_leave_confirm_modal(ui.ctx(), opened_this_frame);
            self.handle_leave_modal_action(action, ui.ctx());
        }
        self.sync_back_bridge(ui.ctx());
        self.handle_auth_ui_tail(ui.ctx());
        self.field_ime
            .finish_frame(ui.ctx(), self.native, self.editor.is_some());
        #[cfg(target_os = "android")]
        {
            let mut route = self.viewer_input.borrow_mut();
            let active =
                self.screen == Screen::Viewer && self.editor.is_none() && ui.input(|i| i.focused);
            route.window = _frame.winit_window().filter(|_| active).map(|w| w.id());
            route.input_blocked =
                active && (self.viewer_overlay_blocked || self.viewer.sheet_open());
            route.pixels_per_point = ui.ctx().pixels_per_point();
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
        // Presence connects on a background task; keep the status line fresh
        // without waiting for the next pointer event. A viewer repaints on
        // arrival instead, and its HUD asks for one frame at the moment it is
        // due to hide rather than for sixty a second until then.
        let typing_a_field = self.field_ime.is_active();
        let interval = if typing_a_field {
            std::time::Duration::from_millis(25)
        } else if self.busy || self.restoring || self.cert_card_probing {
            std::time::Duration::from_millis(80)
        } else if self.auth_auto_retry_at.is_some() {
            std::time::Duration::from_millis(200)
        } else if self.screen == Screen::Viewer {
            let idle = std::time::Duration::from_millis(if self.connecting { 50 } else { 250 });
            self.chrome.hides_at().map_or(idle, |at| {
                at.saturating_duration_since(std::time::Instant::now())
                    .min(idle)
            })
        } else if self.video.is_some() {
            std::time::Duration::from_millis(16)
        } else {
            std::time::Duration::from_millis(500)
        };
        ui.ctx().request_repaint_after(interval);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_draft();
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
            app.handle_back(ui.ctx());
            if app.screen == Screen::ViewingSettings {
                app.settings_screen(ui);
            }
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
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "75 FPS"));
        settings_frame(&mut app, &ctx, vec![egui::Event::Text("30".into())]);
        assert_eq!(app.stream_for_open_device().fps, 75);
        let back = egui::Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        settings_frame(&mut app, &ctx, vec![back.clone()]);
        assert_eq!(app.screen, Screen::ViewingSettings);
        assert_eq!(app.stream_for_open_device().fps, 30);
        settings_frame(&mut app, &ctx, vec![back]);
        assert_eq!(app.screen, Screen::Device);
    }

    #[test]
    fn copying_a_link_commits_the_current_draft_and_clears_stale_feedback() {
        let (mut app, ctx) = editable_settings();
        let frame = settings_frame(&mut app, &ctx, vec![]);
        settings_tap(&mut app, &ctx, text_center(&frame, "75 FPS"));
        let frame = settings_frame(&mut app, &ctx, vec![egui::Event::Text("30".into())]);
        let frame = settings_tap(&mut app, &ctx, text_center(&frame, "复制链接"));
        assert_eq!(app.stream_for_open_device().fps, 30);
        let copied = frame
            .platform_output
            .commands
            .iter()
            .find_map(|command| {
                if let egui::OutputCommand::CopyText(text) = command {
                    Some(text)
                } else {
                    None
                }
            })
            .expect("queued link");
        assert!(
            copied.starts_with("yonder://watch/a2b3c4d5e6f7g2h3?"),
            "{copied}"
        );
        assert!(copied.contains("fps=30"), "{copied}");
        assert_eq!(&app.last_copied_link, copied);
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
            app.handle_back(ui.ctx());
            if app.screen == Screen::Files {
                app.files_screen(ui);
            }
            app.field_ime
                .finish_frame(ui.ctx(), app.native, app.editor.is_some());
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

        // Focus the real rename TextEdit and let finish_frame mark LocalIme active.
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("file-transfer-rename")));
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(
            app.field_ime.is_active(),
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
        assert!(!app.field_ime.is_active(), "IME cancelled with form layer");
        let _ = files_w06_app_frame(&mut app, &ctx, vec![]);
        assert!(!app.field_ime.is_active(), "focus was surrendered too");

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
        assert!(app.field_ime.is_active());
        app.files_page_state.show_new_folder = false;
        assert!(!app.files_page_state.has_open_layer());
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Files);
        assert!(!app.field_ime.is_active());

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
