//! Farwing Android controller: Phase 0 shell.
//!
//! The Android activity hosts eframe/glow and the Phase 1 account path. Transport
//! and MediaCodec integration arrive in later phases; this crate stays independent
//! of the desktop workspace so the Windows build is untouched.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

mod net;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Android async runtime")
    })
}

/// Phase 1 controller screen: device registration, sign-in and the device list.
struct ControllerApp {
    data_dir: Option<PathBuf>,
    server: String,
    username: String,
    password: String,
    status: String,
    devices: Vec<net::DeviceRow>,
    busy: bool,
    online: Arc<AtomicBool>,
    token: String,
    presence_task: Option<tokio::task::JoinHandle<()>>,
    last_refresh: std::time::Instant,
    refreshing: bool,
    refresh_result: Option<std::sync::mpsc::Receiver<Result<Vec<net::DeviceRow>, String>>>,
    result: Option<std::sync::mpsc::Receiver<Result<net::LoginResult, String>>>,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>, data_dir: Option<PathBuf>) -> Self {
        install_cjk_font(&cc.egui_ctx);
        Self {
            data_dir,
            server: String::new(),
            username: String::new(),
            password: String::new(),
            status: "Phase 1：登录并读取设备列表".to_owned(),
            devices: Vec::new(),
            busy: false,
            online: Arc::new(AtomicBool::new(false)),
            token: String::new(),
            presence_task: None,
            last_refresh: std::time::Instant::now(),
            refreshing: false,
            refresh_result: None,
            result: None,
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

    fn start_login(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "正在注册设备并登录…".to_owned();
        self.devices.clear();
        let (sender, receiver) = std::sync::mpsc::channel();
        self.result = Some(receiver);
        let server = self.server.clone();
        let username = self.username.clone();
        let password = self.password.clone();
        let data_dir = self.data_dir.clone();
        runtime().spawn(async move {
            let result = net::login(&server, &username, &password, data_dir)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
    }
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

impl eframe::App for ControllerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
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
                    self.status = format!("登录成功，发现 {} 台设备", self.devices.len());
                }
                Err(error) => self.status = format!("登录失败：{error}"),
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
                Ok(devices) => self.devices = devices,
                Err(error) => self.status = format!("刷新设备列表失败：{error}"),
            }
        }

        ui.add_space(28.0);
        ui.heading("Farwing");
        ui.label("Android controller · Phase 1");
        ui.separator();

        ui.label("服务器地址");
        ui.text_edit_singleline(&mut self.server);
        ui.label("用户名");
        ui.text_edit_singleline(&mut self.username);
        ui.label("密码");
        ui.add(egui::TextEdit::singleline(&mut self.password).password(true));

        if ui
            .add_enabled(!self.busy, egui::Button::new("登录"))
            .clicked()
        {
            self.start_login();
        }
        if self.busy {
            ui.spinner();
        }

        ui.separator();
        let presence = if self.online.load(Ordering::Relaxed) {
            "在线"
        } else {
            "离线"
        };
        ui.label(format!("Presence：{presence}"));
        if self.online.load(Ordering::Relaxed)
            && self.last_refresh.elapsed() > std::time::Duration::from_secs(5)
        {
            self.start_refresh();
        }
        ui.label(&self.status);
        for device in &self.devices {
            ui.label(format!(
                "{}\n{} · {} · {}",
                device.alias, device.platform, device.status, device.device_id
            ));
        }
        // Presence connects on a background task; keep the status line fresh
        // without waiting for the next pointer event.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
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
    log::info!("Farwing Android Phase 1 starting");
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
