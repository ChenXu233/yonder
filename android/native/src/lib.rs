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
mod capabilities;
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
#[cfg(target_os = "android")]
mod media_codec;
mod net;
mod pages;
mod picture_tools;
mod prefs;
mod session;
mod session_actions;
mod settings_extra;
mod software_decode;
mod ui;
mod video_output;
mod video_receive;
mod video_tracks;
mod yuv;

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

/// The results of the background work the app started, and the state a
/// `TryRecvError` fills in.
enum Restored {
    Ok(Vec<DeviceRow>),
    Rejected(String),
    Unreachable(String),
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
    refresh_result: Option<std::sync::mpsc::Receiver<Result<Vec<DeviceRow>, String>>>,
    result: Option<std::sync::mpsc::Receiver<Result<net::LoginResult, String>>>,
    restore_result: Option<std::sync::mpsc::Receiver<Restored>>,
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
        Self {
            screen: Screen::SignIn,
            data_dir,
            store,
            preferences,
            form: LoginForm::default(),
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

    /// Put the app back at the sign-in card with a reason, after the saved
    /// session turned out to be worth nothing.
    fn back_to_sign_in(&mut self, message: impl Into<String>) {
        self.sign_out_keeping_transport();
        self.login_error = message.into();
    }

    /// Drop the session but keep the transport choices and the server
    /// address, so signing in again is one tap and one password.
    fn sign_out_keeping_transport(&mut self) {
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
        self.form.password.clear();
        self.refresh_result = None;
        self.refreshing = false;
        self.session_result = None;
        self.restore_result = None;
        self.restoring = false;
        self.close_session();
    }

    /// Sign out for real: the saved session goes too, the transport stays.
    fn sign_out(&mut self) {
        self.pending_link = None;
        self.sign_out_keeping_transport();
        if let Some(session) = &self.preferences.session {
            self.form.server = session.server.clone();
            self.form.username = session.username.clone();
        }
        self.preferences.sign_out();
        self.save_preferences();
    }

    /// Unified local + remote input release; also runs when `self.control` is
    /// already gone so local gesture/mouse/latch state never survives a session.
    pub(crate) fn release_remote_inputs(&mut self) {
        let mut local = self.gesture.release();
        self.viewer.release_mouse(&mut local);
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
    /// was signed in yesterday opens on its device list.
    fn start_restore(&mut self) {
        let Some(session) = self.preferences.signed_in().cloned() else {
            self.prefill_sign_in();
            return;
        };
        let token = match session.token() {
            Ok(token) => token,
            Err(error) => {
                log::warn!("saved session token is unreadable: {error:#}");
                self.preferences.clear_token();
                self.prefill_sign_in();
                return;
            }
        };
        self.restoring = true;
        self.form.server = session.server.clone();
        self.form.username = session.username.clone();
        self.server = session.server.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.restore_result = Some(receiver);
        let data_dir = self.data_dir.clone();
        let server = session.server.clone();
        runtime().spawn(async move {
            let result = match net::restore(&server, &token, data_dir).await {
                Ok(devices) => Restored::Ok(devices),
                Err(net::RestoreError::Rejected(text)) => Restored::Rejected(text),
                Err(net::RestoreError::Unreachable(text)) => Restored::Unreachable(text),
            };
            let _ = sender.send(result);
        });
    }

    /// The sign-in form starts at the last server and account.
    fn prefill_sign_in(&mut self) {
        if let Some(session) = &self.preferences.session {
            if self.form.server.is_empty() {
                self.form.server = session.server.clone();
            }
            if self.form.username.is_empty() {
                self.form.username = session.username.clone();
            }
        }
    }

    fn start_refresh(&mut self) {
        if self.refreshing || self.token.is_empty() {
            return;
        }
        self.refreshing = true;
        let (sender, receiver) = std::sync::mpsc::channel();
        self.refresh_result = Some(receiver);
        let server = self.server.clone();
        let token = self.token.clone();
        let data_dir = self.data_dir.clone();
        runtime().spawn(async move {
            let result = net::list_devices(&server, &token, data_dir)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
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
        if self.busy || !self.form.can_submit() {
            return;
        }
        self.busy = true;
        self.login_error.clear();
        self.devices.clear();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.result = Some(receiver);
        let server = self.form.server.clone();
        let username = self.form.username.clone();
        let password = self.form.password.clone();
        let data_dir = self.data_dir.clone();
        runtime().spawn(async move {
            let result = net::login(&server, &username, &password, data_dir)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
    }

    /// A session is up: watch presence so the list stays current.
    fn enter_devices(&mut self, server: String, token: String, devices: Vec<DeviceRow>) {
        self.devices = devices;
        self.token = token;
        self.server = server;
        self.last_refresh = std::time::Instant::now();
        if let Some(task) = self.presence_task.take() {
            task.abort();
        }
        let online = self.online.clone();
        self.presence_task = Some(runtime().spawn(net::presence_loop(
            self.server.clone(),
            self.token.clone(),
            self.data_dir.clone(),
            online,
        )));
        self.status = format!("已同步 {} 台设备", self.devices.len());
        self.screen = Screen::Devices;
        // A link that started this launch is applied now, when the device it
        // names can be looked up.
        if let Some(link) = self.pending_link.take() {
            self.apply_link(&link);
        }
    }

    /// Collect the results of the background work started earlier.
    fn poll(&mut self) {
        if let Some(restored) = self
            .restore_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.restore_result = None;
            self.restoring = false;
            match restored {
                Restored::Ok(devices) => {
                    let (server, token) = (self.server.clone(), self.current_token());
                    match token {
                        Some(token) => self.enter_devices(server, token, devices),
                        None => self.back_to_sign_in("保存的登录信息不可用，请重新登录。"),
                    }
                }
                Restored::Rejected(text) => {
                    // The token is gone: forget it, keep everything else.
                    self.preferences.sign_out();
                    self.save_preferences();
                    self.prefill_sign_in();
                    self.login_error = text;
                }
                Restored::Unreachable(text) => {
                    // The session may be fine. Keep it, say why the list is
                    // not here yet, and let the user retry.
                    self.prefill_sign_in();
                    self.login_error = format!("无法恢复登录：{text}");
                }
            }
        }
        if let Some(result) = self.result.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.result = None;
            self.busy = false;
            match result {
                Ok(login) => {
                    let session = self.preferences.signed_in_with(
                        &login.server,
                        self.form.username.trim(),
                        &login.access_token,
                    );
                    log::info!(
                        "signed in as {} on {} (keystore: {})",
                        session.username,
                        session.server,
                        session.keyring
                    );
                    self.save_preferences();
                    self.form.password.clear();
                    self.enter_devices(login.server, login.access_token, login.devices);
                }
                Err(error) => self.login_error = format!("登录失败：{error}"),
            }
        }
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
        if let Some(result) = self
            .refresh_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.refresh_result = None;
            self.refreshing = false;
            self.last_refresh = std::time::Instant::now();
            match result {
                Ok(devices) => {
                    self.devices = devices;
                    self.list_error.clear();
                }
                Err(error) => self.list_error = format!("刷新设备列表失败：{error}"),
            }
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
                // The link is read once the device list is up, so the reason has
                // to appear there; the sign-in card is no longer on screen.
                self.login_error = format!("链接无法使用：{error}");
                self.list_error = format!("链接无法使用：{error}");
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
        self.preferences.signed_in()?.token().ok()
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
    /// The system back gesture, and Escape on a desktop host. winit maps
    /// Android's KEYCODE_BACK to `Key::BrowserBack`. It closes the page that is
    /// on top; with nothing open it does nothing, so the platform decides
    /// whether the gesture leaves the app.
    fn handle_back(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "android")]
        let back = std::mem::take(&mut self.viewer_input.borrow_mut().back);
        #[cfg(not(target_os = "android"))]
        let back = false;
        let pressed = back
            || ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)
                    || input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
            });
        if !pressed || self.editor.is_some() {
            return;
        }
        if self.field_ime.is_active()
            && !(self.screen == Screen::Files && self.files_page_state.has_open_layer())
        {
            self.field_ime.cancel(self.native, ctx);
            return;
        }
        match self.screen {
            Screen::Viewer => {
                if self.clipboard_overlay_active() {
                    self.clipboard_dismissed = true;
                    self.release_remote_inputs();
                    ctx.request_repaint();
                    return;
                }
                if self.annotation_open {
                    self.exit_annotation();
                    ctx.request_repaint();
                    return;
                }
                if self.video_texture.is_some() && self.viewer.back(&mut self.chrome) {
                    self.release_remote_inputs();
                    ctx.request_repaint();
                } else {
                    self.close_session();
                    self.screen = Screen::Device;
                }
            }
            // Back to where the settings were opened from, as the page's own
            // back button does.
            Screen::ViewingSettings => {
                if let Some(id) = ctx.memory(|memory| memory.focused()) {
                    ctx.memory_mut(|memory| memory.surrender_focus(id));
                    ctx.request_repaint();
                    return;
                }
                if self.settings_subpage.take().is_some() {
                    ctx.request_repaint();
                    return;
                }
                self.screen = if self.video.is_some() || self.connecting {
                    Screen::Viewer
                } else {
                    Screen::Device
                };
            }
            Screen::Audio | Screen::Screens | Screen::DisplayTools => {
                if let Some(id) = ctx.memory(|memory| memory.focused()) {
                    ctx.memory_mut(|memory| memory.surrender_focus(id));
                    ctx.request_repaint();
                    return;
                }
                self.stop_input();
                self.screen = if self.video.is_some() || self.connecting {
                    Screen::Viewer
                } else {
                    Screen::Device
                };
            }
            Screen::Files => {
                self.handle_files_back(ctx);
            }
            Screen::Device => {
                self.pending_link = None;
                self.open = None;
                self.screen = Screen::Devices;
            }
            Screen::Devices | Screen::SignIn => {}
        }
    }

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
}
impl eframe::App for ControllerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Before the first frame the context still reports a placeholder rect on
        // Android, so the panel size is read here rather than at construction:
        // the offer must state the screen the session will actually draw on.
        let display = display_pixels(ui.ctx());
        self.display = display;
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
            self.release_remote_inputs();
            self.audio.release_audio();
        }
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true))) {
            self.audio.focus_audio();
        }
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
        }
        // Presence connects on a background task; keep the status line fresh
        // without waiting for the next pointer event. A viewer repaints on
        // arrival instead, and its HUD asks for one frame at the moment it is
        // due to hide rather than for sixty a second until then.
        let typing_a_field = self.field_ime.is_active();
        let interval = if typing_a_field {
            std::time::Duration::from_millis(25)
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
}

#[cfg(target_os = "android")]
fn init_keyring() {
    if let Err(error) = android_keyring::set_android_keyring_credential_builder() {
        log::warn!("Android Keystore initialization failed: {error:?}");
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
            touches: Default::default(),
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
    fn system_back_hides_tools_before_it_disconnects() {
        let ctx = egui::Context::default();
        let mut app = app_with_device("online", true);
        app.screen = Screen::Viewer;
        app.video_texture = Some(ctx.load_texture(
            "frame",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        app.latched.toggle(ui::keys::usage::ALT_LEFT);
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.video_texture.is_some());
        assert!(!app.chrome.visible());
        assert!(app.latched.usages().is_empty());
        press_back(&mut app, &ctx);
        assert_eq!(app.screen, Screen::Device);
        assert!(app.video_texture.is_none());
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
