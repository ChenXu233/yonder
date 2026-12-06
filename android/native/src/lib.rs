//! Farwing Android controller: Phase 0 shell.
//!
//! The Android activity only hosts eframe/glow for now. Account, transport and
//! MediaCodec integration arrive in later phases; this crate stays independent
//! of the desktop workspace so the Windows build is untouched.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use eframe::egui;

/// Minimal Phase 0 screen: confirms the native activity, GL surface and egui
/// input loop are alive before any protocol work starts.
#[derive(Default)]
struct ControllerApp {
    server: String,
    status: String,
}

impl ControllerApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_cjk_font(&cc.egui_ctx);
        log::info!("ControllerApp::new");
        let mut app = Self::default();
        app.status = "Phase 0：egui + glow 已启动".to_owned();
        app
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
    fonts.font_data.insert("android-cjk".to_owned(), data.into());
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
        // NativeActivity has no safe-area API yet; leave room for the status
        // bar and navigation bar until the GameActivity phase.
        ui.add_space(28.0);
        ui.heading("Farwing");
        ui.label("Android controller · Phase 0");
        ui.separator();

        ui.label("服务器地址");
        ui.text_edit_singleline(&mut self.server);

        if ui.button("测试输入").clicked() {
            self.status = format!(
                "输入正常：{}",
                if self.server.is_empty() {
                    "（空）"
                } else {
                    &self.server
                }
            );
            log::info!("android phase0 button: {}", self.status);
        }

        ui.separator();
        ui.label(&self.status);
        ui.label("下一步：账号/设备列表，再接 MediaCodec 视频。");
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("Farwing"),
    );
    log::info!("Farwing Android Phase 0 starting");

    let options = eframe::NativeOptions {
        android_app: Some(app),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Farwing",
        options,
        Box::new(|cc| Ok(Box::new(ControllerApp::new(cc)))),
    )
    .expect("eframe Android event loop");
}