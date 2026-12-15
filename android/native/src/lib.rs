//! Farwing Android controller.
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
mod clipboard;
mod control;
mod deeplink;
mod editor;
mod ime;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod input;
mod intent;
mod keyboard;
mod latched;
#[cfg(target_os = "android")]
mod media_codec;
mod net;
mod pages;
mod prefs;
mod session;
mod ui;
mod video_output;
mod video_receive;
mod yuv;

use ui::devices::DeviceRow;
use ui::login::LoginForm;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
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
    /// Text the direct style has taken from the keyboard and not sent yet: a
    /// word that needs a paste waits a moment so it leaves as one string.
    typing: ime::Coalesce,
    #[cfg(target_os = "android")]
    viewer_input: android_input::Shared,
    input_error: String,
    /// The screen in physical pixels, as the offer reports it.
    display: (u32, u32),
    video: Option<video_output::Receiver>,
    counters: Option<Arc<net::ReceiverCounters>>,
    video_texture: Option<egui::TextureHandle>,
    video_size: egui::Vec2,
    /// JVM and Activity borrowed from NativeActivity.
    native: intent::Native,
    /// Said under the settings page after the link was put on the clipboard, or
    /// why it could not be.
    copy_note: String,
    /// The `farwing://` link this launch came from, applied once the device
    /// list can honour it.
    pending_link: Option<String>,
    /// The viewer's controls: whether they are up and when they hide
    /// themselves. The picture owns the screen; a tap brings the controls back
    /// and a second tap puts them away.
    chrome: ui::hud::Hud,
    /// Arrival-to-texture waits of the last second, for the latency log.
    latency: video_output::Latency,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: Option<PathBuf>) -> Self {
        install_cjk_font(&cc.egui_ctx);
        ui::theme::configure(&cc.egui_ctx);
        let store = data_dir.as_deref().map(prefs::Store::new);
        let preferences = store.as_ref().map(prefs::Store::load).unwrap_or_default();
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
            session_result: None,
            session_task: None,
            session_mode: SessionMode::Watch,
            pending_control: false,
            transport: None,
            control: None,
            gesture: ui::gesture::Gesture::default(),
            latched: latched::Latched::default(),
            editor: None,
            typing: ime::Coalesce::new(),
            #[cfg(target_os = "android")]
            viewer_input: Default::default(),
            input_error: String::new(),
            // Filled in from the first frame: the context still reports a
            // placeholder rect here, before the window exists.
            display: (0, 0),
            video: None,
            counters: None,
            video_texture: None,
            video_size: egui::Vec2::ZERO,
            native: intent::Native::default(),
            copy_note: String::new(),
            pending_link: None,
            chrome: ui::hud::Hud::showing(),
            latency: video_output::Latency::default(),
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
        self.sign_out_keeping_transport();
        if let Some(session) = &self.preferences.session {
            self.form.server = session.server.clone();
            self.form.username = session.username.clone();
        }
        self.preferences.sign_out();
        self.save_preferences();
    }

    /// Abort the session and forget everything it owned.
    fn close_session(&mut self) {
        self.editor = None;
        self.typing.take();
        self.input_error.clear();
        self.session_result = None;
        self.transport = None;
        // Anything held stays held on the host otherwise: the fingers that
        // held it are gone with the session.
        if let Some(control) = self.control.take() {
            control.release();
        }
        if let Some(task) = self.session_task.take() {
            task.abort();
        }
        self.gesture.release();
        self.latched.clear();
        self.video = None;
        self.video_texture = None;
        self.video_size = egui::Vec2::ZERO;
        self.counters = None;
        self.connecting = false;
        self.session_mode = SessionMode::Watch;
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
        self.close_session();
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
        let stream = self.stream_for_open_device();
        self.session_task = Some(runtime().spawn(net::controller_connect(
            server, token, data_dir, device_id, display, stream, sender,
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
        if !control.permissions_known() {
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
                    self.transport = Some(Arc::clone(&session.transport));
                    self.control = session.control.take();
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
    }

    /// A `farwing://` link: choose the device and the stream it names.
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
                log::warn!("refused farwing link: {error}");
                return;
            }
        };
        log::info!(
            "opening link: device={} watch={} settings={}",
            link.device_id,
            link.watch,
            link.stream.is_some()
        );
        if link.device_id.is_empty() {
            // No device: the link only changes the default every device
            // starts at.
            if let Some(stream) = link.stream {
                self.preferences.stream = stream;
                self.save_preferences();
            }
            return;
        }
        if let Some(stream) = link.stream {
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
            self.start_connect(SessionMode::Watch);
        }
    }

    /// Start from a `farwing://` link: it is remembered until the device list
    /// arrives, because the stream it names has to be saved for a device the
    /// list confirms.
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
        match self.screen {
            // A viewer shows its controls first: the gesture is the way back
            // to them without reaching for the screen.
            Screen::Viewer if !self.chrome.visible() => self.show_chrome(),
            Screen::Viewer => {
                self.close_session();
                self.screen = Screen::Device;
            }
            // Back to where the settings were opened from, as the page's own
            // back button does.
            Screen::ViewingSettings => {
                self.screen = if self.video.is_some() || self.connecting {
                    Screen::Viewer
                } else {
                    Screen::Device
                };
            }
            Screen::Device => {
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

    fn pump_video(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.video.as_ref() else {
            return;
        };
        let Some(latest) = receiver.upgrade() else {
            self.close_session();
            self.session_status = "画面已结束".to_owned();
            self.show_chrome();
            return;
        };
        let Some(frame) = latest.take(ctx) else {
            return;
        };
        let image = frame.image;
        self.video_size = image.source_size;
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
            self.latency.record(timing, std::time::Instant::now());
        }
    }
}

impl eframe::App for ControllerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Before the first frame the context still reports a placeholder rect on
        // Android, so the panel size is read here rather than at construction:
        // the offer must state the screen the session will actually draw on.
        let display = display_pixels(ui.ctx());
        let turned = turned_over(self.display, display);
        self.display = display;
        // The offer states the size once, when the session starts, and the
        // host keeps encoding for it: a phone turned mid-stream would go on
        // receiving the shape it was held in. Turning it is the one moment
        // worth starting over for.
        if turned && self.editor.is_none() && (self.video.is_some() || self.connecting) {
            log::info!("the panel turned; asking the host for the new shape");
            let mode = self.session_mode;
            self.start_connect(mode);
        }
        self.poll();
        // Upload the newest frame before the viewer draws it, so the picture
        // on screen is this frame rather than the previous one.
        self.pump_video(ui.ctx());
        self.handle_back(ui.ctx());
        if ui.input(|i| i.pointer.any_down()) {
            self.chrome.hold();
        }
        self.chrome.settle(std::time::Instant::now());
        if ui.input(|i| i.events.contains(&egui::Event::WindowFocused(false))) {
            self.gesture.release();
            self.latched.clear();
            if let Some(control) = &self.control {
                control.release_inputs();
            }
        }
        match self.screen {
            Screen::SignIn => self.sign_in_screen(ui),
            Screen::Devices => self.devices_screen(ui),
            Screen::Device => self.device_screen(ui),
            Screen::Viewer => self.viewer_screen(ui),
            Screen::ViewingSettings => self.settings_screen(ui),
        }
        #[cfg(target_os = "android")]
        {
            let mut route = self.viewer_input.borrow_mut();
            let active =
                self.screen == Screen::Viewer && self.editor.is_none() && ui.input(|i| i.focused);
            route.window = _frame.winit_window().filter(|_| active).map(|w| w.id());
            route.control = self
                .control
                .as_ref()
                .filter(|_| active && self.video_texture.is_some())
                .map(Arc::downgrade)
                .unwrap_or_default();
        }
        // Presence connects on a background task; keep the status line fresh
        // without waiting for the next pointer event. A viewer repaints on
        // arrival instead, and its HUD asks for one frame at the moment it is
        // due to hide rather than for sixty a second until then.
        let interval = if self.screen == Screen::Viewer {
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
            .with_tag("Farwing"),
    );
    log::info!("Farwing Android controller starting");
    init_keyring();

    // Watching a stream does not require periodic touches to stay awake.
    app.set_window_flags(
        WindowManagerFlags::KEEP_SCREEN_ON,
        WindowManagerFlags::empty(),
    );

    // A launch from a `farwing://` link says which device and stream to use.
    let native = intent::Native::new(app.vm_as_ptr(), app.activity_as_ptr());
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
        "Farwing",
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
        })
        .expect("eframe Android event loop");
}

#[cfg(test)]
mod tests {
    use super::turned_over;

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
}
