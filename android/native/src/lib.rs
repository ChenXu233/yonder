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
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::default();
        app.status = "Phase 0：egui + glow 已启动".to_owned();
        app
    }
}

impl eframe::App for ControllerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // NativeActivity has no safe-area API yet; leave room for the status
        // bar and navigation bar until the GameActivity phase.
        egui::Panel::top("android_safe_area").show(ui, |ui| {
            ui.set_height(28.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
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
        });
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