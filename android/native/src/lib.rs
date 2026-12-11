//! Farwing Android controller.
//!
//! The Android activity hosts eframe/glow. The app builds separately from
//! the desktop client and uses the shared protocol and RTP wire code.
//!
//! The screens live in [`ui`]: the Windows client's visual language in
//! touch-sized pieces (see `android/native/src/ui/theme.rs`).
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg(target_os = "android")]
mod media_codec;
mod net;
mod prefs;
mod session;
mod ui;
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

/// Which screen is showing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    SignIn,
    Devices,
}

/// The controller: sign in once, then keep the device list up to date.
struct ControllerApp {
    screen: Screen,
    data_dir: Option<PathBuf>,
    form: LoginForm,
    /// The last failure, shown on the sign-in card.
    login_error: String,
    devices: Vec<DeviceRow>,
    /// The device whose sheet is open.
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
    connecting: bool,
    session_status: String,
    session_result: Option<std::sync::mpsc::Receiver<Result<net::ControllerSessionInfo, String>>>,
    session_task: Option<tokio::task::JoinHandle<()>>,
    /// The screen in physical pixels, as the offer reports it.
    display: (u32, u32),
    video: Option<std::sync::mpsc::Receiver<net::VideoFrame>>,
    counters: Option<std::sync::Arc<net::ReceiverCounters>>,
    /// The picture is drawn under the device facts; scroll it into view once,
    /// when the session starts, instead of leaving it below the fold.
    scroll_to_video: bool,
    video_texture: Option<egui::TextureHandle>,
    video_size: egui::Vec2,
    /// Arrival-to-texture waits of the last second, for the latency log.
    latency: Vec<std::time::Duration>,
    latency_at: std::time::Instant,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: Option<PathBuf>) -> Self {
        install_cjk_font(&cc.egui_ctx);
        ui::theme::configure(&cc.egui_ctx);
        Self {
            screen: Screen::SignIn,
            data_dir,
            form: LoginForm::default(),
            login_error: String::new(),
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
            connecting: false,
            session_status: String::new(),
            session_result: None,
            session_task: None,
            // Filled in from the first frame: the context still reports a
            // placeholder rect here, before the window exists.
            display: (0, 0),
            video: None,
            counters: None,
            scroll_to_video: false,
            video_texture: None,
            video_size: egui::Vec2::ZERO,
            latency: Vec::new(),
            latency_at: std::time::Instant::now(),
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

    fn start_connect(&mut self, device_id: &str) {
        if self.connecting || self.token.is_empty() {
            return;
        }
        self.video = None;
        self.video_texture = None;
        self.video_size = egui::Vec2::ZERO;
        self.counters = None;
        self.latency.clear();
        self.latency_at = std::time::Instant::now();
        self.connecting = true;
        self.session_status = "正在连接 controller 会话…".to_owned();
        if let Some(task) = self.session_task.take() {
            task.abort();
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.session_result = Some(receiver);
        let server = self.server.clone();
        let token = self.token.clone();
        let data_dir = self.data_dir.clone();
        let device_id = device_id.to_owned();
        let display = self.display;
        self.session_task = Some(runtime().spawn(net::controller_connect(
            server, token, data_dir, device_id, display, sender,
        )));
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

    /// Drop the session and return to the sign-in card.
    fn sign_out(&mut self) {
        if let Some(task) = self.presence_task.take() {
            task.abort();
        }
        self.online.store(false, Ordering::Relaxed);
        self.screen = Screen::SignIn;
        self.token.clear();
        self.server.clear();
        self.devices.clear();
        self.open = None;
        self.status.clear();
        self.list_error.clear();
        self.login_error.clear();
        self.form.password.clear();
        self.refresh_result = None;
        self.refreshing = false;
        self.session_result = None;
        if let Some(task) = self.session_task.take() {
            task.abort();
        }
        self.video = None;
        self.video_texture = None;
        self.video_size = egui::Vec2::ZERO;
        self.connecting = false;
        self.session_status.clear();
    }

    /// Collect the results of the background work started earlier.
    fn poll(&mut self) {
        if let Some(result) = self.result.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.result = None;
            self.busy = false;
            match result {
                Ok(login) => {
                    self.devices = login.devices;
                    self.token = login.access_token.clone();
                    self.server = login.server.clone();
                    self.last_refresh = std::time::Instant::now();
                    if let Some(task) = self.presence_task.take() {
                        task.abort();
                    }
                    let online = self.online.clone();
                    self.presence_task = Some(runtime().spawn(net::presence_loop(
                        login.server,
                        login.access_token,
                        self.data_dir.clone(),
                        online,
                    )));
                    self.status = format!("已同步 {} 台设备", self.devices.len());
                    self.screen = Screen::Devices;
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
                    self.session_status =
                        format!("已收到 {} 的应答，等待画面…", session.target_alias);
                    self.video = session.video.take();
                    self.counters = Some(std::sync::Arc::clone(&session.counters));
                    self.scroll_to_video = true;
                }
                Err(error) => self.session_status = format!("连接失败：{error}"),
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
    }

    fn sign_in_screen(&mut self, ui: &mut egui::Ui) {
        let bounds = ui.available_rect_before_wrap();
        ui.painter().rect_filled(bounds, 0.0, ui::theme::BG);
        ui::login::card(ui, |ui| {
            let action = ui::login::form(ui, &mut self.form, self.busy, &self.login_error);
            if action.submit {
                self.start_login();
            }
        });
    }

    fn devices_screen(&mut self, ui: &mut egui::Ui) {
        let online = self.online.load(Ordering::Relaxed);
        if online && self.last_refresh.elapsed() > std::time::Duration::from_secs(5) {
            self.start_refresh();
        }
        let detail = self
            .open
            .clone()
            .and_then(|id| self.devices.iter().find(|d| d.device_id == id).cloned());
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ui::theme::BG)
                    .inner_margin(egui::Margin {
                        left: ui::theme::PAGE_MARGIN as i8,
                        right: ui::theme::PAGE_MARGIN as i8,
                        top: 20,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| match detail {
                // A device's page replaces the list, and keeps its own header:
                // a long list used to push the facts, and the back control,
                // off the top of the screen.
                Some(device) => {
                    let mut action = ui::devices::DetailAction::default();
                    egui::Panel::top("device-detail-header")
                        .frame(egui::Frame::NONE)
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            action = ui::devices::detail_header(ui, self.refreshing);
                        });
                    ui::controls::page_scroll("device-detail").show(ui, |ui| {
                        let connect = ui::devices::detail_body(
                            ui,
                            &device,
                            online,
                            &self.list_error,
                            &self.session_status,
                            self.connecting,
                        );
                        if connect {
                            self.start_connect(&device.device_id);
                        }
                        if let (Some(texture), size) = (&self.video_texture, self.video_size) {
                            if size.x > 0.0 {
                                ui.add_space(12.0);
                                ui.label("远端画面");
                                let width = ui.available_width().max(1.0);
                                let scale = (width / size.x).min(2.0);
                                let picture = ui.add(
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        texture.id(),
                                        size * scale,
                                    ))
                                    .max_width(width),
                                );
                                if self.scroll_to_video {
                                    self.scroll_to_video = false;
                                    picture.scroll_to_me(Some(egui::Align::Center));
                                }
                            }
                        }
                    });
                    if action.back {
                        self.open = None;
                    }
                    if action.refresh {
                        self.start_refresh();
                    }
                }
                None => {
                    self.open = None;
                    let mut header = ui::devices::ListAction::default();
                    egui::Panel::top("devices-header")
                        .frame(egui::Frame::NONE)
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            header = ui::devices::header(
                                ui,
                                self.devices.len(),
                                online,
                                self.refreshing,
                                &self.status,
                            );
                        });
                    let mut list = ui::devices::ListAction::default();
                    ui::controls::page_scroll("devices").show(ui, |ui| {
                        list = ui::devices::list(ui, &self.devices, online, &self.list_error);
                    });
                    if let Some(id) = list.open {
                        self.open = Some(id);
                    }
                    if header.sign_out {
                        self.sign_out();
                    }
                    if header.refresh || list.refresh {
                        self.start_refresh();
                    }
                }
            });
    }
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
            fonts.insert(0, "android-cjk".to_owned());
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
        let pressed = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)
                || input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
        });
        if !pressed {
            return;
        }
        // A device's page closes; anywhere else the platform may take the
        // gesture as "leave the app".
        self.open = None;
    }
}

impl ControllerApp {
    fn pump_video(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.video.as_ref() else {
            return;
        };
        let mut latest = None;
        loop {
            match receiver.try_recv() {
                Ok(frame) => latest = Some(frame),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.video = None;
                    self.video_texture = None;
                    self.video_size = egui::Vec2::ZERO;
                    self.counters = None;
                    self.session_status = "视频连接已结束".to_owned();
                    return;
                }
            }
        }
        let Some(frame) = latest else {
            return;
        };
        let image =
            egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        self.video_size = egui::vec2(frame.width as f32, frame.height as f32);
        if let Some(texture) = &mut self.video_texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.session_status = "正在接收远端画面".to_owned();
            self.video_texture =
                Some(ctx.load_texture("remote-video", image, egui::TextureOptions::LINEAR));
        }
        if let Some(counters) = self.counters.as_ref() {
            counters.rendered();
        }
        // Measure from access-unit assembly to texture upload, not network RTT.
        if let Some(arrived) = frame.arrived {
            self.latency.push(arrived.elapsed());
        }
        if self.latency_at.elapsed() >= std::time::Duration::from_secs(1) {
            let samples = &mut self.latency;
            samples.sort_unstable();
            if let Some(middle) = samples.get(samples.len() / 2) {
                log::info!(
                    "video latency: {} ms (worst {} ms, {} frames)",
                    middle.as_millis(),
                    samples.last().map_or(0, |last| last.as_millis()),
                    samples.len()
                );
            }
            self.latency.clear();
            self.latency_at = std::time::Instant::now();
        }
        ctx.request_repaint();
    }
}

impl eframe::App for ControllerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Before the first frame the context still reports a placeholder rect on
        // Android, so the panel size is read here rather than at construction:
        // the offer must state the screen the session will actually draw on.
        self.display = display_pixels(ui.ctx());
        self.poll();
        self.pump_video(ui.ctx());
        self.handle_back(ui.ctx());
        match self.screen {
            Screen::SignIn => self.sign_in_screen(ui),
            Screen::Devices => self.devices_screen(ui),
        }
        // Presence connects on a background task; keep the status line fresh
        // without waiting for the next pointer event.
        let interval = if self.video.is_some() {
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
    let data_dir = app.internal_data_path();
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("Farwing"),
    );
    log::info!("Farwing Android controller starting");
    init_keyring();

    let options = eframe::NativeOptions {
        android_app: Some(app),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Farwing",
        options,
        Box::new(move |cc| Ok(Box::new(ControllerApp::new(cc, data_dir.clone())))),
    )
    .expect("eframe Android event loop");
}
