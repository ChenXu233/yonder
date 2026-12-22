//! Additional viewing settings: codec preference, clipboard switches, audio
//! volume/mute, lossless/10-bit/HDR decoding options, storage access and the
//! built-in picture effects. Kept separate from `ui::settings` so the shared
//! viewer form and its off-device preview stay untouched.

use crate::prefs::Preferences;
use eframe::egui;
use farwing_protocol::session::{Codec, Quality, StreamSettings};

use crate::ui::theme;

const FILTERS: [(u8, &str); 5] = [
    (0, "原色"),
    (1, "鲜艳"),
    (2, "夜间"),
    (3, "黑白"),
    (4, "暖色"),
];

/// Plain settings draft edited by the extra settings page.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtraSettings {
    pub codec: Option<Codec>,
    pub lossless444: bool,
    pub quality_lossless: bool,
    pub chroma444: bool,
    pub ten_bit: bool,
    pub hdr: bool,
    pub clipboard_sync: bool,
    pub clipboard_files: bool,
    pub audio_volume: u8,
    pub audio_muted: bool,
    pub storage_all: bool,
    pub sharpen: bool,
    pub color_filter: u8,
    pub crosshair: bool,
    pub grid: bool,
}

impl ExtraSettings {
    pub fn from_preferences(prefs: &Preferences, stream: StreamSettings) -> Self {
        Self {
            codec: stream.codec,
            lossless444: prefs.lossless444,
            quality_lossless: stream.quality == Quality::Lossless,
            chroma444: stream.chroma444,
            ten_bit: prefs.ten_bit,
            hdr: stream.hdr,
            clipboard_sync: prefs.clipboard_sync,
            clipboard_files: prefs.clipboard_files,
            audio_volume: prefs.audio_volume,
            audio_muted: prefs.audio_muted,
            storage_all: prefs.storage_all,
            sharpen: prefs.sharpen,
            color_filter: prefs.color_filter,
            crosshair: prefs.crosshair,
            grid: prefs.grid,
        }
    }

    /// Write back into preferences and the device's stream settings.
    pub fn apply_to(&self, prefs: &mut Preferences, stream: &mut StreamSettings) {
        prefs.lossless444 = self.lossless444;
        prefs.ten_bit = self.ten_bit;
        prefs.clipboard_sync = self.clipboard_sync;
        prefs.clipboard_files = self.clipboard_files;
        prefs.audio_volume = self.audio_volume.min(200);
        prefs.audio_muted = self.audio_muted;
        prefs.storage_all = self.storage_all;
        prefs.sharpen = self.sharpen;
        prefs.color_filter = self.color_filter.min(4);
        prefs.crosshair = self.crosshair;
        prefs.grid = self.grid;

        stream.codec = self.codec;
        stream.hdr = self.hdr;
        if self.quality_lossless && self.lossless444 {
            stream.quality = Quality::Lossless;
            stream.chroma444 = true;
        } else {
            if stream.quality == Quality::Lossless {
                stream.quality = Quality::Ultra;
                stream.bitrate_kbps = 0;
            }
            stream.chroma444 = self.chroma444 && self.lossless444;
        }
        *stream = prefs.clean_stream(*stream);
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ExtraContext {
    pub in_session: bool,
    pub all_files_access: bool,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ExtraSettingsAction {
    pub audio_changed: bool,
    pub clipboard_changed: bool,
    pub quality_format_changed: bool,
    pub codec_changed: bool,
    pub open_all_files_settings: bool,
    pub pull_clipboard: bool,
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .fill(theme::SURFACE)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(title)
                    .size(theme::SECTION)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(6.0);
            body(ui);
        });
    ui.add_space(10.0);
}

fn chip(ui: &mut egui::Ui, width: f32, label: &str, picked: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, theme::CONTROL_HEIGHT),
        egui::Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let fill = if picked {
            theme::ACCENT
        } else if response.hovered() {
            theme::HOVER
        } else {
            theme::BG
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
        let color = if picked {
            egui::Color32::WHITE
        } else {
            theme::TEXT
        };
        let galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(theme::BODY),
            color,
        );
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

fn chip_grid<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    options: &[(T, &str)],
    chosen: T,
) -> Option<T> {
    let mut picked = None;
    let gap = 6.0;
    let width = ((ui.available_width() - gap) / 2.0).max(80.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (value, label) in options {
            if chip(ui, width, label, *value == chosen).clicked() && *value != chosen {
                picked = Some(*value);
            }
        }
    });
    picked
}

fn toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool, note: &str) -> bool {
    let before = *value;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(
            value,
            egui::RichText::new(label)
                .size(theme::BODY)
                .color(theme::TEXT),
        );
    });
    if !note.is_empty() {
        ui.label(
            egui::RichText::new(note)
                .size(theme::SMALL)
                .color(theme::MUTED),
        );
    }
    *value != before
}

pub fn show(ui: &mut egui::Ui, s: &mut ExtraSettings, ctx: &ExtraContext) -> ExtraSettingsAction {
    let mut out = ExtraSettingsAction::default();

    card(ui, "视频编码", |ui| {
        let options = [
            (0u8, "自动"),
            (1u8, "优先 H.264"),
            (2u8, "优先 H.265"),
            (3u8, "优先 AV1"),
        ];
        let current = match s.codec {
            None => 0,
            Some(Codec::H264) => 1,
            Some(Codec::Hevc) => 2,
            Some(Codec::Av1) => 3,
        };
        if let Some(picked) = chip_grid(ui, &options, current) {
            s.codec = match picked {
                1 => Some(Codec::H264),
                2 => Some(Codec::Hevc),
                3 => Some(Codec::Av1),
                _ => None,
            };
            out.codec_changed = true;
        }
        ui.label(
            egui::RichText::new(
                "自动由被控端挑选双方都支持的编码；修改编码偏好会在观看中重连生效。",
            )
            .size(theme::SMALL)
            .color(theme::MUTED),
        );
        ui.add_space(6.0);
        if toggle_row(
            ui,
            "允许 10-bit 解码（H.265 Main10）",
            &mut s.ten_bit,
            "需要手机硬解支持 10-bit；10-bit 画面会按 BT.2020/PQ 正确映射到屏幕。",
        ) {
            out.quality_format_changed = true;
        }
        if toggle_row(
            ui,
            "软件无损 / 4:4:4 真彩解码（H.264 软解）",
            &mut s.lossless444,
            "开启后可请求 4:4:4 真彩与无损画质；纯 CPU 软解功耗较高。",
        ) {
            if !s.lossless444 {
                s.quality_lossless = false;
                s.chroma444 = false;
            }
            out.quality_format_changed = true;
        }
        if s.lossless444 {
            let mut lc = s.quality_lossless;
            if toggle_row(ui, "无损画质（同时开启 4:4:4）", &mut lc, "") {
                s.quality_lossless = lc;
                out.quality_format_changed = true;
            }
            let mut cc = s.chroma444;
            if toggle_row(ui, "仅 4:4:4 真彩（原画质档位）", &mut cc, "") {
                s.chroma444 = cc;
                out.quality_format_changed = true;
            }
        }
        let mut hdr = s.hdr;
        if toggle_row(
            ui,
            "请求 HDR 流（需被控端与片源支持）",
            &mut hdr,
            "当前画面路径将 HDR 高亮映射到 SDR 屏显示；未开启时保持 SDR。",
        ) {
            s.hdr = hdr;
            out.quality_format_changed = true;
        }
    });

    card(ui, "声音与麦克风", |ui| {
        let before_vol = s.audio_volume;
        let vol_label = format!("{}%", s.audio_volume);
        ui.add(egui::Slider::new(&mut s.audio_volume, 0..=200u8).text(vol_label));
        if s.audio_volume != before_vol {
            out.audio_changed = true;
        }
        if ui
            .checkbox(
                &mut s.audio_muted,
                egui::RichText::new("静音被控端声音")
                    .size(theme::BODY)
                    .color(theme::TEXT),
            )
            .changed()
        {
            out.audio_changed = true;
        }
        if !ctx.in_session {
            ui.label(
                egui::RichText::new("连接后可在观看面板里随时静音、开关麦克风。")
                    .size(theme::SMALL)
                    .color(theme::MUTED),
            );
        }
    });

    card(ui, "剪贴板", |ui| {
        if toggle_row(
            ui,
            "自动同步剪贴板（文字与图片）",
            &mut s.clipboard_sync,
            "关闭后仍可在观看面板手动拉取被控端剪贴板。",
        ) {
            out.clipboard_changed = true;
        }
        if toggle_row(
            ui,
            "同步剪贴板文件列表",
            &mut s.clipboard_files,
            "需被控端协商 clipboard.files 并授予文件权限。",
        ) {
            out.clipboard_changed = true;
        }
        if ui
            .add_enabled(ctx.in_session, egui::Button::new("立即拉取被控端剪贴板"))
            .clicked()
        {
            out.pull_clipboard = true;
        }
    });

    card(ui, "内置画面模块", |ui| {
        toggle_row(ui, "画面锐化（文字更清晰，略增 CPU）", &mut s.sharpen, "");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("色彩滤镜")
                .size(theme::SMALL)
                .color(theme::MUTED),
        );
        if let Some(p) = chip_grid(ui, &FILTERS, s.color_filter.min(4)) {
            s.color_filter = p;
        }
        ui.add_space(4.0);
        toggle_row(ui, "中心准星", &mut s.crosshair, "");
        toggle_row(ui, "三分构图网格", &mut s.grid, "");
    });

    card(ui, "文件存储", |ui| {
        toggle_row(
            ui,
            "直接浏览公共存储目录（Download 等）",
            &mut s.storage_all,
            if ctx.all_files_access {
                "已授予所有文件访问权限。"
            } else {
                "未授予所有文件权限时仍使用应用专属目录；可点下方按钮去系统设置授权。"
            },
        );
        if !ctx.all_files_access
            && ui
                .add_sized(
                    [ui.available_width(), theme::CONTROL_HEIGHT],
                    egui::Button::new("打开系统所有文件访问权限设置"),
                )
                .clicked()
        {
            out.open_all_files_settings = true;
        }
    });

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_settings_round_trip_and_respect_444_gate() {
        let mut prefs = Preferences::default();
        let mut stream = crate::prefs::default_stream();
        let mut draft = ExtraSettings::from_preferences(&prefs, stream);
        draft.codec = Some(Codec::Hevc);
        draft.ten_bit = false;
        draft.hdr = true;
        draft.clipboard_sync = false;
        draft.clipboard_files = false;
        draft.audio_volume = 150;
        draft.audio_muted = true;
        draft.color_filter = 2;
        draft.crosshair = true;
        // Lossless stays off while lossless444 switch is off.
        draft.quality_lossless = true;
        draft.apply_to(&mut prefs, &mut stream);
        assert_eq!(prefs.audio_volume, 150);
        assert!(prefs.audio_muted);
        assert_eq!(stream.codec, Some(Codec::Hevc));
        assert!(!prefs.clipboard_sync && !prefs.clipboard_files);
        assert!(stream.hdr && !stream.chroma444);
        assert_eq!(stream.quality, Quality::Auto);

        draft.lossless444 = true;
        draft.quality_lossless = true;
        draft.apply_to(&mut prefs, &mut stream);
        assert_eq!(stream.quality, Quality::Lossless);
        assert!(stream.chroma444);
        draft.chroma444 = true;
        let reloaded = ExtraSettings::from_preferences(&prefs, stream);
        assert_eq!(reloaded.quality_lossless, true);
        assert_eq!(reloaded.color_filter, 2);
        assert_eq!(reloaded, draft);
    }

    #[test]
    fn extra_settings_page_renders_cleanly() {
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut s = ExtraSettings::from_preferences(
            &Preferences::default(),
            crate::prefs::default_stream(),
        );
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(
                ui,
                &mut s,
                &ExtraContext {
                    in_session: false,
                    all_files_access: false,
                },
            );
        });
        frame.textures_delta.clear();
        assert!(!frame.shapes.is_empty());
    }
}
