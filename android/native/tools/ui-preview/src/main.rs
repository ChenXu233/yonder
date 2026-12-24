//! Renders the Android controller's screens to PNG without a device.
//!
//! The APK's screens are plain egui, so the same modules can be laid out in a
//! headless `egui::Context` and the resulting meshes rasterised in software.
//! Usage: `ui-preview <output-directory>`.

use std::collections::HashMap;
use std::path::PathBuf;

use egui::epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, TextureId, Vertex};
use egui::{Color32, ColorImage, Pos2, Rect, Vec2};

#[path = "../../../src/ui/mod.rs"]
mod ui;

// Keep the standalone renderer independent of protocol and app dependencies.
mod prefs {
    pub const MAX_CUSTOM_MBPS: u32 = 500;
    pub const FOLLOW_SCREEN_FPS: u32 = 240;
}

#[path = "../../../src/field_overlay.rs"]
mod field_overlay;

#[path = "../../../src/native_fields.rs"]
mod native_fields;

#[path = "../../../src/lifecycle_core.rs"]
mod lifecycle_core;

mod input_router {
    pub fn cancel_release_pos(pos: egui::Pos2) -> egui::Pos2 {
        pos
    }
}

#[path = "../../../src/login_strings.rs"]
mod login_strings;

#[path = "../../../src/i18n/mod.rs"]
mod i18n;

#[path = "../../../src/a11y_core.rs"]
mod a11y_core;

#[path = "../../../src/contrast.rs"]
mod contrast;

#[path = "../../../src/metrics.rs"]
mod metrics;

/// How many frames a shot is laid out over. More than the two a static page
/// needs, so a state that animates in or out settles before it is saved.
const PASSES: usize = 6;

/// A phone-sized viewport in points, and its device pixel ratio.
const SCREEN: Vec2 = Vec2::new(411.0, 891.0);
const SCALE: f32 = 2.0;

/// The viewport actually rendered. Both can be overridden to check a page
/// below the fold (`FARWING_PREVIEW_HEIGHT=1800`) or at another density.
fn screen() -> Vec2 {
    let dimension = |name: &str, fallback: f32| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| *value > 1.0)
            .unwrap_or(fallback)
    };
    Vec2::new(
        dimension("FARWING_PREVIEW_WIDTH", SCREEN.x),
        dimension("FARWING_PREVIEW_HEIGHT", SCREEN.y),
    )
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("preview"));
    std::fs::create_dir_all(&out).expect("create output directory");

    let ctx = egui::Context::default();
    install_cjk_font(&ctx);
    ui::theme::configure(&ctx);
    let desktop = fake_desktop(&ctx);

    let mut textures: HashMap<TextureId, ColorImage> = HashMap::new();
    type Shot = (&'static str, fn(&mut State));
    let shots: &[Shot] = &[
        ("1-sign-in", |s| {
            s.form.server = "yonder.example.com:8443".into()
        }),
        ("2-sign-in-busy", |s| {
            s.form.server = "yonder.example.com:8443".into();
            s.form.username = "alice".into();
            s.form.password = "hunter2".into();
            s.busy = true;
        }),
        ("3-sign-in-error", |s| {
            s.form.server = "yonder.example.com:8443".into();
            s.form.username = "alice".into();
            s.form.password = "wrong".into();
            s.error = "登录失败：HTTP 401: invalid credentials".into();
        }),
        ("4-devices", |s| {
            s.screen = Screen::Devices;
            s.online = true;
            s.status = "已同步 5 台设备".into();
        }),
        ("5-device-detail", |s| {
            s.screen = Screen::Device;
            s.online = true;
            s.status = "已同步 5 台设备".into();
            s.open = Some("m4rf7w2qk6dt5nxe".into());
        }),
        ("6-devices-offline", |s| {
            s.screen = Screen::Devices;
            s.online = false;
            s.status = "正在连接服务器…".into();
            s.list_error = "刷新设备列表失败：connection refused".into();
        }),
        ("7-viewer", |s| {
            s.screen = Screen::Viewer;
            s.online = true;
            s.open = Some("m4rf7w2qk6dt5nxe".into());
        }),
        // The HUD put away: what the viewer looks like the rest of the time.
        ("9-viewer-clean", |s| {
            s.screen = Screen::Viewer;
            s.online = true;
            s.open = Some("m4rf7w2qk6dt5nxe".into());
            s.chrome = false;
        }),
        // Exercise the actual edge buttons, not a separate preview layout.
        ("10-viewer-control", |s| s.control_shot(None)),
        ("11-viewer-operations", |s| s.control_shot(Some("操作"))),
        ("12-viewer-shortcuts", |s| s.control_shot(Some("快捷键"))),
        ("13-viewer-control-clean", |s| {
            s.control_shot(None);
            s.chrome = false;
        }),
        ("8-viewing-settings", |s| {
            s.screen = Screen::ViewingSettings;
            s.open = Some("m4rf7w2qk6dt5nxe".into());
            s.stream.tier = ui::transport::Tier::Custom;
            s.stream.mbps = 35;
            s.stream.fps = 75;
        }),
        ("15-device-offline", |s| {
            s.screen = Screen::Device;
            s.online = true;
            s.open = Some("qk6b2xr4tz7nm5wd".into());
        }),
        ("16-device-disconnected", |s| {
            s.screen = Screen::Device;
            s.open = Some("m4rf7w2qk6dt5nxe".into());
        }),
        // A watch-only session exposes display and connection controls.
        ("17-viewer-zoomed", |s| {
            s.control_shot(None);
            let area = egui::Rect::from_min_size(egui::Pos2::ZERO, screen());
            s.viewer
                .viewport
                .set_zoom(2.5, area.center(), area, egui::vec2(1920.0, 1080.0));
            s.viewer.trigger_zoom_hint();
        }),
        ("18-viewer-gesture-options", |s| {
            s.control_shot(Some("操作"));
        }),
        ("14-viewer-watch-operations", |s| {
            s.screen = Screen::Viewer;
            s.online = true;
            s.open = Some("m4rf7w2qk6dt5nxe".into());
            s.click_tool = Some("操作");
        }),
    ];

    for (name, setup) in shots {
        let mut state = State::default();
        setup(&mut state);
        if state.screen != Screen::Viewer
            && std::env::var_os("FARWING_PREVIEW_VIEWER_ONLY").is_some()
        {
            continue;
        }
        if state.screen == Screen::Viewer {
            ctx.data_mut(|data| data.clear());
            state.desktop = Some(desktop.clone());
        }
        let image = render(&ctx, &mut state, &mut textures);
        let path = out.join(format!("{name}.png"));
        image
            .save(&path)
            .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
        println!("wrote {}", path.display());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    SignIn,
    Devices,
    Device,
    Viewer,
    ViewingSettings,
}

struct State {
    screen: Screen,
    form: ui::login::LoginForm,
    busy: bool,
    error: String,
    online: bool,
    status: String,
    list_error: String,
    open: Option<String>,
    stream: ui::transport::Model,
    /// The remote frame the viewer letterboxes, when there is one.
    desktop: Option<egui::TextureHandle>,
    /// Whether the viewer's HUD is up. It hides itself after a few seconds, so
    /// both states are worth a look.
    chrome: bool,
    viewer: ui::viewer::ViewerState,
    controlling: bool,
    click_tool: Option<&'static str>,
    click_at: Option<Pos2>,
}

impl State {
    fn control_shot(&mut self, tool: Option<&'static str>) {
        self.screen = Screen::Viewer;
        self.online = true;
        self.open = Some("m4rf7w2qk6dt5nxe".into());
        self.controlling = true;
        self.click_tool = tool;
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            screen: Screen::default(),
            form: ui::login::LoginForm::default(),
            busy: false,
            error: String::new(),
            online: false,
            status: String::new(),
            list_error: String::new(),
            open: None,
            stream: ui::transport::Model::default(),
            desktop: None,
            chrome: true,
            viewer: Default::default(),
            controlling: false,
            click_tool: None,
            click_at: None,
        }
    }
}

impl Default for Screen {
    fn default() -> Self {
        Screen::SignIn
    }
}

fn sample_devices() -> Vec<ui::devices::DeviceRow> {
    let row = |alias: &str,
               platform: &str,
               status: &str,
               id: &str,
               current: bool,
               owner: &str,
               version: &str| {
        ui::devices::DeviceRow {
            alias: alias.to_owned(),
            platform: platform.to_owned(),
            status: status.to_owned(),
            device_id: id.to_owned(),
            current,
            shared: !owner.is_empty(),
            version: version.to_owned(),
            owner: owner.to_owned(),
        }
    };
    vec![
        row(
            "Pixel 8",
            "Android",
            "online",
            "lztcza37enak3u76",
            true,
            "",
            "0.1.0",
        ),
        row(
            "Workstation",
            "Windows",
            "online",
            "m4rf7w2qk6dt5nxe",
            false,
            "",
            "0.1.0",
        ),
        row(
            "MacBook Pro",
            "macOS",
            "online",
            "onv4xk2qmw7d3jpe",
            false,
            "",
            "0.1.0",
        ),
        row(
            "Living room",
            "Linux",
            "offline",
            "qk6b2xr4tz7nm5wd",
            false,
            "",
            "0.1.0",
        ),
        row(
            "ChenXu 的电脑",
            "Windows",
            "online",
            "yz7px3kf2wb6rtqe",
            false,
            "ChenXu",
            "0.1.0",
        ),
    ]
}

/// Lays the screen out in a headless context and rasterises the meshes.
/// `textures` is kept across screens: an artwork uploaded for one screen is
/// reused by the next, and its delta is only sent once.
fn render(
    ctx: &egui::Context,
    state: &mut State,
    textures: &mut HashMap<TextureId, ColorImage>,
) -> image::RgbaImage {
    let screen = screen();
    let size = (screen * SCALE).round();
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
        ..Default::default()
    };
    input.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            inner_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
            native_pixels_per_point: Some(SCALE),
            ..Default::default()
        },
    );

    // A few passes: the first measures the content, the rest lay it out. The
    // clock advances between them, leaving time to press and release an edge tool.
    let mut output = None;
    for pass in 0..PASSES {
        input.time = Some(pass as f64 * 0.1);
        input.events.clear();
        if let Some(pos) = state.click_at {
            if pass == 1 || pass == 2 {
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: pass == 1,
                    modifiers: egui::Modifiers::NONE,
                });
            } else if pass == 3 {
                input.events.push(egui::Event::PointerGone);
            }
        }
        let mut frame = ctx.run_ui(input.clone(), |ui| draw(ui, state));
        for (id, deltas) in &frame.textures_delta.set {
            for delta in deltas {
                let ImageData::Color(patch) = &delta.image;
                apply_delta(textures, *id, patch, delta.pos);
            }
        }
        frame.textures_delta.clear();
        output = Some(frame);
    }
    let output = output.expect("a frame");

    // The context's own atlas has every glyph laid out so far; a delta may be
    // only a patch of it.
    textures.insert(TextureId::default(), ctx.fonts(|fonts| fonts.image()));

    let primitives = ctx.tessellate(output.shapes, SCALE);
    rasterize(
        &primitives,
        textures,
        size.x as usize,
        size.y as usize,
        SCALE,
    )
}

/// Applies one texture delta: a whole image, or a patch at `pos`.
fn apply_delta(
    textures: &mut HashMap<TextureId, ColorImage>,
    id: TextureId,
    patch: &ColorImage,
    pos: Option<[usize; 2]>,
) {
    let Some(pos) = pos else {
        textures.insert(id, patch.clone());
        return;
    };
    let target = textures.entry(id).or_insert_with(|| {
        ColorImage::filled(
            [pos[0] + patch.width(), pos[1] + patch.height()],
            Color32::TRANSPARENT,
        )
    });
    let width = target.width();
    let height = target.height();
    for y in 0..patch.height() {
        for x in 0..patch.width() {
            let (tx, ty) = (pos[0] + x, pos[1] + y);
            if tx < width && ty < height {
                target.pixels[ty * width + x] = patch.pixels[y * patch.width() + x];
            }
        }
    }
}

fn draw(ui: &mut egui::Ui, state: &mut State) {
    let bounds = ui.available_rect_before_wrap();
    ui.painter().rect_filled(bounds, 0.0, ui::theme::BG);
    match state.screen {
        Screen::SignIn => {
            ui::login::card(ui, |ui| {
                ui::login::form(ui, &mut state.form, state.busy, &state.error);
            });
        }
        Screen::Devices => devices_page(ui, state),
        Screen::Device => {
            let devices = sample_devices();
            let Some(device) = open_device(&devices, state) else {
                return;
            };
            page(ui, |ui| {
                egui::Panel::top("device-detail-header")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui::devices::detail_header(ui, false);
                    });
                ui::controls::page_scroll("device-detail").show(ui, |ui| {
                    ui::devices::detail_body(
                        ui,
                        &device,
                        state.online,
                        &state.list_error,
                        "",
                        false,
                    );
                });
            });
        }
        Screen::Viewer => {
            let devices = sample_devices();
            let alias = open_device(&devices, state)
                .map(|device| device.alias)
                .unwrap_or_default();
            let mut action = ui::viewer::ViewerAction::default();
            let mut tapped = false;
            let mut gesture = ui::gesture::Gesture::default();
            let latched: Vec<u32> = if state.click_tool == Some("快捷键") {
                vec![ui::keys::usage::ALT_LEFT]
            } else {
                Vec::new()
            };
            let control = ui::viewer::Control {
                state: if state.controlling {
                    ui::viewer::ControlState::Holding
                } else {
                    ui::viewer::ControlState::Viewing
                },
                granted: true,
                held_by: None,
                mode: ui::gesture::Mode::Trackpad,
            };
            let preview_capsule = if state.controlling {
                lifecycle_core::CapsuleView {
                    kind: lifecycle_core::CapsuleKind::Controlling,
                    tap: lifecycle_core::CapsuleTapAction::SuspendControl,
                    reason_code: None,
                    detail: None,
                }
            } else {
                lifecycle_core::CapsuleView {
                    kind: lifecycle_core::CapsuleKind::ViewOnly,
                    tap: lifecycle_core::CapsuleTapAction::RequestControl,
                    reason_code: None,
                    detail: None,
                }
            };
            ui::viewer::set_capsule_overlay(ui.ctx(), Some(preview_capsule));
            ui::viewer::set_orientation_choice_for_ui(
                ui.ctx(),
                lifecycle_core::ViewerOrientationChoice::FollowSystem,
            );
            let preview_zoom = state.viewer.viewport.zoom;
            ui::viewer::picture(
                ui,
                &mut state.viewer,
                ui::viewer::Picture {
                    texture: state.desktop.as_ref(),
                    size: match state.desktop {
                        Some(_) => egui::Vec2::new(1920.0, 1080.0),
                        None => egui::Vec2::ZERO,
                    },
                    connecting: false,
                    status: "远端画面独占面板、等比留边，点一下调出控制条。",
                    stats: "P2P · UDP\nRTT 12 ms\n显示 50 fps\n本机 24 ms",
                    summary: "超清 · 60 FPS",
                    limit: "上限 原画",
                    held: ui::transport::Tier::High,
                    typing: ui::panels::Typing::Direct,
                    error: "",
                    chrome: state.chrome,
                    alias,
                    control,
                    zoom: preview_zoom,
                    smart_gestures: true,
                    two_finger_right: true,
                    haptics: true,
                    trackpad_sensitivity: 1.0,
                    trackpad_natural_scroll: false,
                    trackpad_accel: 1,
                    latched: &latched,
                },
                &mut action,
                &mut tapped,
                Some(&mut gesture),
                None,
                &[],
                &mut |_| {},
            );
            if let Some(label) = state.click_tool {
                let response = ui
                    .ctx()
                    .read_response(ui.id().with(("tool", label)))
                    .expect("viewer tool");
                state.click_at = Some(response.rect.center());
            }
        }
        Screen::ViewingSettings => {
            let devices = sample_devices();
            let device = open_device(&devices, state)
                .map(|device| device.alias)
                .unwrap_or_default();
            page(ui, |ui| {
                ui::settings::header(ui, "观看设置");
                let mut category = ui::settings::Category::Quality;
                ui::settings::category_bar(ui, &mut category);
                ui::controls::page_scroll("viewing-settings").show(ui, |ui| {
                    let mut stream = state.stream;
                    let _ = ui::settings::body(
                        ui,
                        &mut stream,
                        &ui::settings::Context {
                            device: &device,
                            effective: Some(ui::transport::Tier::High),
                            effective_fps: Some(60),
                            max_mbps: prefs::MAX_CUSTOM_MBPS,
                            error: String::new(),
                            link: format!("yonder://watch/m4rf7w2qk6dt5nxe?quality=custom&fps={}&weak=frame&cursor=1&bitrate={}", state.stream.fps, state.stream.mbps),
                            copy_note: String::new(),
                            lossless_available: true,
                            lossless_active: false,
                        },
                    );
                });
            });
        }
    }
}

/// The list page: its fixed header and the scrolling rows.
fn devices_page(ui: &mut egui::Ui, state: &mut State) {
    let devices = sample_devices();
    page(ui, |ui| {
        egui::Panel::top("devices-header")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                let h = ui::devices::header(ui, devices.len(), state.online, false, &state.status);
                let _ = (h.refresh_rect, h.logout_rect);
            });
        ui::controls::page_scroll("devices").show(ui, |ui| {
            let l = ui::devices::list(ui, &devices, state.online, &state.list_error);
            let _ = (l.refresh_rect, l.logout_rect);
        });
    });
    w12_preview_overlays(ui);
    w13_preview_overlays(ui);
}

/// Offscreen W-12 preview sanity calls so notice cards, clipboard cards and all
/// action/level variants compile into the preview binary without altering shots.
fn w12_preview_overlays(ui: &mut egui::Ui) {
    use crate::ui::notices_ui as nu;
    ui::devices::set_ui_english(false);
    let actions = [
        nu::UiNoticeAction::RetryScreen(1),
        nu::UiNoticeAction::RetryPip(Some(2)),
        nu::UiNoticeAction::RetryCamera(0),
        nu::UiNoticeAction::RetryMic,
        nu::UiNoticeAction::RetryMicPermission,
        nu::UiNoticeAction::OpenSettings,
        nu::UiNoticeAction::RetryStorageSettings,
        nu::UiNoticeAction::RetryPullClipboard,
        nu::UiNoticeAction::OpenClipboardCard,
        nu::UiNoticeAction::RetryListRefresh,
        nu::UiNoticeAction::RetryPrefsSave,
        nu::UiNoticeAction::OpenDeviceList,
        nu::UiNoticeAction::Relogin,
        nu::UiNoticeAction::RequestNotifications,
        nu::UiNoticeAction::OpenTransferList,
    ];
    let levels = [
        nu::UiNoticeLevel::Info,
        nu::UiNoticeLevel::Warning,
        nu::UiNoticeLevel::Error,
    ];
    let mut items = Vec::new();
    for (i, action) in actions.into_iter().enumerate() {
        items.push(nu::UiNoticeItem {
            id: (i + 1) as u64,
            level: levels[i % 3],
            text: format!("W-12 preview notice {i}"),
            detail: Some("preview detail".to_owned()),
            expanded: i == 0,
            action: Some(action),
            action_label: "重试",
            details_label: "详情",
            collapse_label: "收起",
            close_label: "关闭",
            level_label: "提示",
        });
    }
    nu::set_notice_overlay_items(ui.ctx(), items.clone());
    let _ = nu::notice_overlay_items(ui.ctx());
    let off = Rect::from_min_size(egui::pos2(-4000.0, -4000.0), egui::vec2(420.0, 900.0));
    let mut out_events = Vec::new();
    let mut clip_events = Vec::new();
    let _ = ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(off)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            let rects = nu::nonviewer_notice_rects(off, &items);
            for (it, r) in items.iter().zip(rects.iter()) {
                out_events.extend(nu::paint_notice_card(ui, *r, it));
            }
            let cmodel = nu::ClipboardOverlayModel {
                capsule: true,
                title: "剪贴板".to_owned(),
                capsule_text: "正在下载 45%".to_owned(),
                offer_summary: None,
                offer_lines: Vec::new(),
                show_progress: true,
                progress_frac: 0.45,
                progress_text: "45%".to_owned(),
                message_text: None,
                error_text: None,
                can_download: false,
                active_download: true,
                download_label: "下载",
                dismiss_offer_label: "忽略",
                pull_label: "拉取",
                minimize_label: "最小化",
                cancel_download_label: "取消下载",
                close_label: "关闭",
                expand_label: "展开",
                hint_text: "提示",
            };
            let emodel = nu::ClipboardOverlayModel {
                capsule: false,
                offer_summary: Some("2 files".to_owned()),
                offer_lines: vec!["a.bin".to_owned()],
                message_text: Some("ok".to_owned()),
                error_text: Some("err".to_owned()),
                can_download: true,
                ..cmodel.clone()
            };
            clip_events.extend(nu::paint_clipboard_overlay(
                ui,
                Rect::from_min_size(
                    egui::pos2(off.left(), off.top() + 500.0),
                    egui::vec2(320.0, 48.0),
                ),
                &cmodel,
            ));
            clip_events.extend(nu::paint_clipboard_overlay(
                ui,
                Rect::from_min_size(
                    egui::pos2(off.left(), off.top() + 560.0),
                    egui::vec2(380.0, 300.0),
                ),
                &emodel,
            ));
            nu::set_clipboard_overlay_model(ui.ctx(), Some(cmodel));
        },
    );
    for pair in out_events.windows(2) {
        let _ = pair[0] == pair[1];
    }
    let nr = nu::nonviewer_notice_rects(off, &items);
    if let (Some(a), Some(b)) = (nr.first().copied(), nr.get(1).copied()) {
        let _ = nu::rects_have_min_gap(a, b, nu::GAP);
    }
    let _ = clip_events;
    nu::set_clipboard_overlay_model(ui.ctx(), None);
    nu::set_notice_overlay_items(ui.ctx(), Vec::new());
}

/// The page frame the app uses: background, side margins, no bottom margin.
/// It is the app's own frame, so a shot shows the column the pages keep on a
/// screen wider than the one they were drawn for.
fn page(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    egui::CentralPanel::default()
        .frame(ui::controls::page_frame(width))
        .show(ui, content);
}

fn open_device(
    devices: &[ui::devices::DeviceRow],
    state: &State,
) -> Option<ui::devices::DeviceRow> {
    let id = state.open.as_deref()?;
    devices
        .iter()
        .find(|device| device.device_id == id)
        .cloned()
}

/// A minimal software rasteriser for egui's triangle meshes. The meshes are in
/// points; `scale` is the device pixel ratio they are drawn at.
fn rasterize(
    primitives: &[ClippedPrimitive],
    textures: &HashMap<TextureId, ColorImage>,
    width: usize,
    height: usize,
    scale: f32,
) -> image::RgbaImage {
    let mut target = image::RgbaImage::from_pixel(
        width as u32,
        height as u32,
        image::Rgba([ui::theme::BG.r(), ui::theme::BG.g(), ui::theme::BG.b(), 255]),
    );
    let debug = std::env::var_os("FARWING_PREVIEW_DEBUG").is_some();
    for ClippedPrimitive {
        clip_rect,
        primitive,
    } in primitives
    {
        let Primitive::Mesh(mesh) = primitive else {
            continue;
        };
        if debug {
            let bad = mesh
                .vertices
                .iter()
                .filter(|v| !v.pos.x.is_finite() || !v.pos.y.is_finite())
                .count();
            let (mut min, mut max) = (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN));
            for v in &mesh.vertices {
                min = Pos2::new(min.x.min(v.pos.x), min.y.min(v.pos.y));
                max = Pos2::new(max.x.max(v.pos.x), max.y.max(v.pos.y));
            }
            println!(
                "mesh verts={} idx={} tex={:?} bad={} bbox=({:.1},{:.1})..({:.1},{:.1}) clip=({:.1},{:.1})..({:.1},{:.1})",
                mesh.vertices.len(),
                mesh.indices.len(),
                mesh.texture_id,
                bad,
                min.x,
                min.y,
                max.x,
                max.y,
                clip_rect.min.x,
                clip_rect.min.y,
                clip_rect.max.x,
                clip_rect.max.y,
            );
        }
        draw_mesh(&mut target, mesh, textures, *clip_rect, scale);
    }
    target
}

fn draw_mesh(
    target: &mut image::RgbaImage,
    mesh: &Mesh,
    textures: &HashMap<TextureId, ColorImage>,
    clip: Rect,
    scale: f32,
) {
    let texture = textures.get(&mesh.texture_id);
    let clip_min = clip.min * scale;
    let clip_max = clip.max * scale;
    let debug = std::env::var_os("FARWING_PREVIEW_DEBUG").is_some();
    let (mut drawn, mut degenerate, mut clipped, mut pixels) = (0usize, 0usize, 0usize, 0usize);
    let mut notes: Vec<String> = Vec::new();
    for triangle in mesh.indices.chunks_exact(3) {
        // Work in device pixels: the meshes are in points.
        let vertex = |index: u32| {
            let v = mesh.vertices[index as usize];
            Vertex {
                pos: v.pos * scale,
                ..v
            }
        };
        let [a, b, c] = [
            vertex(triangle[0]),
            vertex(triangle[1]),
            vertex(triangle[2]),
        ];
        let min = Pos2::new(
            a.pos.x.min(b.pos.x).min(c.pos.x),
            a.pos.y.min(b.pos.y).min(c.pos.y),
        );
        let max = Pos2::new(
            a.pos.x.max(b.pos.x).max(c.pos.x),
            a.pos.y.max(b.pos.y).max(c.pos.y),
        );
        let x0 = min.x.max(clip_min.x).floor().max(0.0) as u32;
        let y0 = min.y.max(clip_min.y).floor().max(0.0) as u32;
        let x1 = (max.x.min(clip_max.x).ceil() as u32).min(target.width());
        let y1 = (max.y.min(clip_max.y).ceil() as u32).min(target.height());
        if x0 >= x1 || y0 >= y1 {
            clipped += 1;
            continue;
        }
        let area = edge(a.pos, b.pos, c.pos);
        if area.abs() < f32::EPSILON {
            degenerate += 1;
            continue;
        }
        if debug && notes.len() < 4 && (max.x - min.x) > 200.0 {
            notes.push(format!(
                "tri ({:.1},{:.1})({:.1},{:.1})({:.1},{:.1}) area={:.1} col={:?} uv=({:.2},{:.2})",
                a.pos.x, a.pos.y, b.pos.x, b.pos.y, c.pos.x, c.pos.y, area, a.color, a.uv.x, a.uv.y
            ));
        }
        drawn += 1;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let w0 = edge(b.pos, c.pos, p) / area;
                let w1 = edge(c.pos, a.pos, p) / area;
                let w2 = edge(a.pos, b.pos, p) / area;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let uv = a.uv.to_vec2() * w0 + b.uv.to_vec2() * w1 + c.uv.to_vec2() * w2;
                let color = lerp_color(a.color, b.color, c.color, w0, w1, w2);
                let source = match texture {
                    Some(image) => sample(image, uv),
                    None => Color32::WHITE,
                };
                blend(target, x, y, multiply(source, color));
                pixels += 1;
            }
        }
    }
    if debug {
        println!(
            "  draw: tris={} degenerate={} clipped={} pixels={}",
            drawn, degenerate, clipped, pixels
        );
        for line in notes {
            println!("  {line}");
        }
    }
}

fn edge(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// Barycentric blend of three premultiplied colors.
fn lerp_color(a: Color32, b: Color32, c: Color32, w0: f32, w1: f32, w2: f32) -> Color32 {
    let channel = |x: u8, y: u8, z: u8| {
        (f32::from(x) * w0 + f32::from(y) * w1 + f32::from(z) * w2)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r(), c.r()),
        channel(a.g(), b.g(), c.g()),
        channel(a.b(), b.b(), c.b()),
        channel(a.a(), b.a(), c.a()),
    )
}

fn sample(image: &ColorImage, uv: Vec2) -> Color32 {
    let x = ((uv.x * image.width() as f32).floor() as i64).clamp(0, image.width() as i64 - 1);
    let y = ((uv.y * image.height() as f32).floor() as i64).clamp(0, image.height() as i64 - 1);
    image.pixels[(y * image.width() as i64 + x) as usize]
}

fn multiply(a: Color32, b: Color32) -> Color32 {
    let channel = |x: u8, y: u8| ((u16::from(x) * u16::from(y) + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
        channel(a.a(), b.a()),
    )
}

/// Source-over of a premultiplied color onto the target pixel.
fn blend(target: &mut image::RgbaImage, x: u32, y: u32, color: Color32) {
    let dst = target.get_pixel_mut(x, y);
    let alpha = u16::from(color.a());
    let inv = 255 - alpha;
    let mix = |s: u8, d: u8| (u16::from(s) + (u16::from(d) * inv + 127) / 255).min(255) as u8;
    dst[0] = mix(color.r(), dst[0]);
    dst[1] = mix(color.g(), dst[1]);
    dst[2] = mix(color.b(), dst[2]);
    dst[3] = 255;
}

/// A stand-in for the remote desktop: a 16:9 frame, so the viewer's
/// letterboxing is visible for what it is. Drawn with plain rectangles —
/// the point is the shape and the aspect ratio, not the content.
fn fake_desktop(ctx: &egui::Context) -> egui::TextureHandle {
    const W: usize = 960;
    const H: usize = 540;
    let mut pixels = vec![Color32::BLACK; W * H];
    // Wallpaper: a diagonal gradient, so the frame is obviously not black.
    for row in 0..H {
        for col in 0..W {
            let shade = ((col + row) % 180) as u8;
            pixels[row * W + col] =
                Color32::from_rgb(20 + shade / 6, 44 + shade / 5, 82 + shade / 4);
        }
    }
    // The remote window.
    fill(
        &mut pixels,
        W,
        H,
        120,
        90,
        720,
        380,
        Color32::from_rgb(30, 34, 42),
    );
    fill(
        &mut pixels,
        W,
        H,
        120,
        90,
        720,
        34,
        Color32::from_rgb(46, 52, 62),
    );
    fill(&mut pixels, W, H, 150, 98, 26, 18, ui::theme::ACCENT);
    fill(
        &mut pixels,
        W,
        H,
        186,
        104,
        120,
        7,
        Color32::from_rgb(198, 206, 218),
    );
    for (i, top) in [150usize, 200, 250, 300, 350, 400].into_iter().enumerate() {
        fill(
            &mut pixels,
            W,
            H,
            150,
            top,
            300 + (i * 37) % 160,
            8,
            Color32::from_rgb(120, 130, 146),
        );
        fill(
            &mut pixels,
            W,
            H,
            150,
            top + 16,
            180 + (i * 53) % 120,
            6,
            Color32::from_rgb(78, 86, 100),
        );
    }
    fill(
        &mut pixels,
        W,
        H,
        520,
        150,
        290,
        300,
        Color32::from_rgb(24, 28, 35),
    );
    fill(&mut pixels, W, H, 540, 170, 250, 10, ui::theme::GREEN);
    fill(
        &mut pixels,
        W,
        H,
        540,
        196,
        200,
        7,
        Color32::from_rgb(96, 104, 118),
    );
    // The remote taskbar.
    fill(&mut pixels, W, H, 0, H - 28, W, 28, ui::theme::BG);
    for i in 0..6 {
        fill(
            &mut pixels,
            W,
            H,
            20 + i * 40,
            H - 22,
            24,
            16,
            Color32::from_rgb(60, 72, 90),
        );
    }
    fill(
        &mut pixels,
        W,
        H,
        W - 90,
        H - 26,
        80,
        22,
        Color32::from_rgb(40, 47, 58),
    );
    ctx.load_texture(
        "preview-desktop",
        egui::ColorImage::new([W, H], pixels),
        egui::TextureOptions::LINEAR,
    )
}

/// One solid rectangle in a `width` x `height` pixel buffer, clipped.
fn fill(
    pixels: &mut [Color32],
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    color: Color32,
) {
    for row in y..(y + h).min(height) {
        for col in x..(x + w).min(width) {
            pixels[row * width + col] = color;
        }
    }
}

/// The same CJK font the APK loads from the platform, when the host has one.
fn install_cjk_font(ctx: &egui::Context) {
    let path = std::env::var("FARWING_PREVIEW_FONT").unwrap_or_else(|_| {
        if cfg!(windows) {
            "C:/Windows/Fonts/msyh.ttc".to_owned()
        } else {
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc".to_owned()
        }
    });
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("no CJK font at {path}; Chinese text will render as boxes");
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    let mut data = egui::FontData::from_owned(bytes);
    data.index = 0;
    fonts
        .font_data
        .insert("preview-cjk".to_owned(), data.into());
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        if let Some(families) = fonts.families.get_mut(&family) {
            if family == egui::FontFamily::Monospace {
                families.push("preview-cjk".to_owned());
            } else {
                families.insert(0, "preview-cjk".to_owned());
            }
        }
    }
    ctx.set_fonts(fonts);
}

/// Keeps the vertex type in scope for readers of the rasteriser.
#[allow(dead_code)]
fn _vertex_type(_: &Vertex) {}

/// Offscreen W-13 preview sanity calls so audio badges and palette helpers are
/// compiled and exercised into the preview binary without altering shots.
fn w13_preview_overlays(ui: &mut egui::Ui) {
    ui::viewer::set_audio_badges_input(
        ui.ctx(),
        ui::viewer::AudioBadgesInput {
            mic_on: true,
            mic_starting: false,
            mic_waiting_perm: false,
            muted: true,
            zh: true,
        },
    );
    let input = ui::viewer::audio_badges_input(ui.ctx());
    let items = ui::viewer::viewer_audio_badges(&input);
    let hud = ui::layout::Layout::new(ui::layout::Input {
        area: Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 600.0)),
        size: Vec2::new(1920.0, 1080.0),
        chrome: true,
        tools: 4,
        sheet: None,
        sheet_height: 300.0,
    });
    let rects = ui::viewer::viewer_audio_badge_rects(&hud, None, None, &[], &items);
    let mut off = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        Pos2::new(-4000.0, -4000.0),
        Vec2::new(500.0, 500.0),
    )));
    off.set_clip_rect(Rect::from_min_size(
        Pos2::new(-4000.0, -4000.0),
        Vec2::new(500.0, 500.0),
    ));
    for (it, r) in items.iter().zip(rects.iter()) {
        let shifted = r.translate(egui::vec2(-4000.0, -4000.0));
        let _ = ui::viewer::paint_audio_badge(&mut off, shifted, it);
    }
    let p = ui::theme::pal();
    let _ = p.primary_button_text();
    let _ = ui::settings::take_switch_toggles(ui.ctx());
    use ui::gesture::Haptic;
    let _ = [
        Haptic::Confirm,
        Haptic::Reject,
        Haptic::ToggleOn,
        Haptic::ToggleOff,
        Haptic::KeyRelease,
    ];
}
