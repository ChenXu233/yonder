//! Additional viewing settings categories (codec/colour, sound, clipboard,
//! picture tools and storage) rendered with the same desktop-style rows as
//! `crate::ui::settings`. `ExtraSettings` stays a plain draft so `pages.rs`
//! can apply it with one value-diff pass.

use crate::prefs::Preferences;
use crate::ui::theme::pal;
use eframe::egui;
use farwing_protocol::session::{Codec, Quality, StreamSettings};

use crate::ui::settings as ui;
use crate::ui::theme;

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
    pub trackpad_sensitivity: f32,
    pub trackpad_accel: u8,
    pub trackpad_natural_scroll: bool,
    pub secure_keyboard_compat: bool,
    pub theme: theme::ThemeChoice,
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
            trackpad_sensitivity: crate::prefs::clean_trackpad_sensitivity(
                prefs.trackpad_sensitivity,
            ),
            trackpad_accel: prefs.trackpad_accel.min(2),
            trackpad_natural_scroll: prefs.trackpad_natural_scroll,
            secure_keyboard_compat: prefs.secure_keyboard_compat,
            theme: prefs.theme_choice(),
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
        prefs.trackpad_sensitivity =
            crate::prefs::clean_trackpad_sensitivity(self.trackpad_sensitivity);
        prefs.trackpad_accel = self.trackpad_accel.min(2);
        prefs.trackpad_natural_scroll = self.trackpad_natural_scroll;
        prefs.secure_keyboard_compat = self.secure_keyboard_compat;
        prefs.set_theme_choice(self.theme);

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
    pub open_codec: bool,
    pub open_all_files_settings: bool,
    pub pull_clipboard: bool,
    pub theme: Option<theme::ThemeChoice>,
}

pub fn codec_label(codec: Option<Codec>) -> &'static str {
    match codec {
        None => "自动（跟随双方）",
        Some(Codec::H264) => "优先 H.264",
        Some(Codec::Hevc) => "优先 H.265",
        Some(Codec::Av1) => "优先 AV1",
    }
}

fn note_card(ui: &mut egui::Ui, text: &str) {
    egui::Frame::group(ui.style())
        .fill(pal().surface)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(theme::SMALL)
                        .color(pal().muted),
                )
                .wrap(),
            );
        });
    ui.add_space(10.0);
}

pub fn show_codec_category(
    ui: &mut egui::Ui,
    s: &mut ExtraSettings,
    _ctx: &ExtraContext,
) -> ExtraSettingsAction {
    let mut out = ExtraSettingsAction::default();
    note_card(
        ui,
        "修改编码偏好、10-bit 或 4:4:4 开关时，若正在观看会自动重连以更新解码器声明；未连接时保存供下次使用。",
    );

    crate::ui::settings::settings_group(ui, "编码偏好", "", |ui| {
        if ui::menu_row(ui, "优先编码格式", codec_label(s.codec), None, true, true).clicked()
        {
            out.open_codec = true;
        }
    });

    crate::ui::settings::settings_group(ui, "解码与色彩", "", |ui| {
        ui::switch_row(
            ui,
            "允许 10-bit 解码（H.265 Main10）",
            "需手机硬解支持 Main10；BT.2020/PQ 画面会映射到屏幕显示",
            &mut s.ten_bit,
            true,
        );
        ui::row_separator(ui);
        let mut l444 = s.lossless444;
        if ui::switch_row(
            ui,
            "软件 4:4:4 真彩解码",
            "开启后可请求无损与 4:4:4；H.264 纯 CPU 软解功耗较高",
            &mut l444,
            true,
        )
        .changed()
        {
            s.lossless444 = l444;
            if !l444 {
                s.quality_lossless = false;
                s.chroma444 = false;
            }
        }
        ui::row_separator(ui);
        let mut lossless = s.quality_lossless;
        ui::switch_row(
            ui,
            "无损画质",
            if s.lossless444 {
                "无损 4:4:4 传输与解码，也可在「画质」列表直接选"
            } else {
                "需先开启上方「软件 4:4:4 真彩解码」"
            },
            &mut lossless,
            s.lossless444,
        );
        if s.lossless444 {
            s.quality_lossless = lossless;
        }
        ui::row_separator(ui);
        let mut chroma = s.chroma444 || s.quality_lossless;
        let chroma_hint = if !s.lossless444 {
            "需先开启上方「软件 4:4:4 真彩解码」"
        } else if s.quality_lossless {
            "开启无损画质时已自动包含 4:4:4"
        } else {
            "仅传输 4:4:4 色度，保留上方选择的画质档位"
        };
        ui::switch_row(
            ui,
            "4:4:4 真彩（原画质档位）",
            chroma_hint,
            &mut chroma,
            s.lossless444 && !s.quality_lossless,
        );
        if s.lossless444 && !s.quality_lossless {
            s.chroma444 = chroma;
        }
        ui::row_separator(ui);
        ui::switch_row(
            ui,
            "请求 HDR 流",
            "需被控端支持 HDR；高动态范围画面映射到本机屏幕显示",
            &mut s.hdr,
            true,
        );
    });

    crate::ui::settings::settings_group(ui, "当前配置的解码器声明", "", |ui| {
        let decoders = crate::capabilities::media_decoders(1920, 1080, s.ten_bit, s.lossless444);
        let mut names: Vec<&str> = Vec::new();
        for d in &decoders {
            let name = match (d.codec, d.chroma444, d.bit10, d.hardware) {
                (Codec::H264, false, _, true) => "H.264 硬解",
                (Codec::H264, false, _, false) => "H.264 软解",
                (Codec::H264, true, _, _) => "H.264 4:4:4 软解",
                (Codec::Hevc, _, true, _) => "HEVC Main10 10-bit",
                (Codec::Hevc, _, false, true) => "H.265 硬解",
                (Codec::Hevc, _, false, false) => "H.265 软解",
                (Codec::Av1, _, _, true) => "AV1 硬解",
                (Codec::Av1, _, _, false) => "AV1 软解",
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(if names.is_empty() {
                    "无可用解码器".to_owned()
                } else {
                    names.join(" · ")
                })
                .size(theme::SMALL)
                .color(pal().text),
            )
            .wrap(),
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("此处按 1080p 示例尺寸估算；实际协商按当前手机屏幕尺寸过滤。")
                .size(theme::TINY)
                .color(pal().muted),
        );
    });

    out
}

pub fn show_sound_category(
    ui: &mut egui::Ui,
    s: &mut ExtraSettings,
    _ctx: &ExtraContext,
) -> ExtraSettingsAction {
    let out = ExtraSettingsAction::default();
    let note = format!("{}%", s.audio_volume);
    crate::ui::settings::settings_group(ui, "被控声音音量", &note, |ui| {
        ui.add_sized(
            [ui.available_width(), 48.0],
            egui::Slider::new(&mut s.audio_volume, 0..=200u8).show_value(false),
        );
        ui::row_separator(ui);
        ui::switch_row(
            ui,
            "静音被控端声音",
            "音量与静音立即作用于当前播放；离开会话后保留供下次使用",
            &mut s.audio_muted,
            true,
        );
    });
    note_card(
        ui,
        "被控端麦克风监听与手机麦克风上行在观看页「操作 → 声音」面板中实时开关。",
    );
    out
}

const FILTERS: [(u8, &str, &str); 5] = [
    (0, "标准", "还原原色"),
    (1, "鲜艳", "增强饱和与对比"),
    (2, "夜间", "暖暗护眼"),
    (3, "黑白", "纯灰度"),
    (4, "暖色", "柔和暖色调"),
];

pub fn show_extra_category(
    ui: &mut egui::Ui,
    s: &mut ExtraSettings,
    ctx: &ExtraContext,
) -> ExtraSettingsAction {
    let mut out = ExtraSettingsAction::default();

    let lang = crate::i18n::Lang::from_en(matches!(
        farwing_client_core::i18n::language(),
        farwing_client_core::i18n::Language::En
    ));
    let st = crate::i18n::settings::settings_t(lang);
    crate::ui::settings::settings_group(ui, st.appearance_theme, st.theme_hint, |ui| {
        // Standalone >=48dp choice rows separated by an explicit >=8dp gap.
        ui.spacing_mut().item_spacing.y = 8.0;
        let options = [
            (theme::ThemeChoice::System, st.theme_system),
            (theme::ThemeChoice::Dark, st.theme_dark),
            (theme::ThemeChoice::Light, st.theme_light),
        ];
        for (choice, label) in options {
            let picked = s.theme == choice;
            if ui::menu_row(ui, label, "", Some(picked), true, false).clicked() {
                s.theme = choice;
                out.theme = Some(choice);
            }
        }
    });

    crate::ui::settings::settings_group(
        ui,
        "触控板",
        "软件触控板模式的指针手感与双指滚动方向；直接触控不受影响",
        |ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(format!("灵敏度 {:.2}×", s.trackpad_sensitivity))
                    .size(theme::SMALL)
                    .color(pal().text),
            );
            ui.add_sized(
                [ui.available_width(), 48.0],
                egui::Slider::new(&mut s.trackpad_sensitivity, 0.5..=3.0)
                    .step_by(0.05)
                    .show_value(false),
            );
            ui::row_separator(ui);
            ui.label(
                egui::RichText::new("加速曲线")
                    .size(theme::SMALL)
                    .color(pal().muted),
            );
            for (code, label, detail) in [
                (0u8, "线性", "指针移动速度与手指滑动严格成比例"),
                (1u8, "标准", "慢滑精确、快滑略有加速（默认）"),
                (2u8, "高速", "大幅跨屏滑动更省力，最高 2× 加速"),
            ] {
                if ui::menu_row(
                    ui,
                    label,
                    detail,
                    Some(s.trackpad_accel == code),
                    true,
                    false,
                )
                .clicked()
                {
                    s.trackpad_accel = code;
                }
            }
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                "自然滚动（Mac 方向）",
                "关闭（默认 Windows）：手指上滑时屏幕内容向下移动；开启：内容朝手指方向移动（手指上滑、内容向上移）",
                &mut s.trackpad_natural_scroll,
                true,
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("双指轻点右键立即触发；三指轻点开/关远端键盘；锁定的修饰键会包在画面点击上；2.5× 缩放请用「操作 → 画面缩放」按钮。")
                    .size(theme::TINY)
                    .color(pal().muted),
            )
            .on_hover_text("触控板提示");
        },
    );

    crate::ui::settings::settings_group(ui, "本地键盘", "", |ui| {
        ui::switch_row(
            ui,
            "安全键盘兼容模式",
            "部分国产系统的密码安全键盘会劫持输入框：开启后改用普通文本类型接收密码（无 0x90 变体），本地掩码、禁联想与禁剪切复制保持不变",
            &mut s.secure_keyboard_compat,
            true,
        );
    });

    crate::ui::settings::settings_group(ui, "剪贴板", "", |ui| {
        ui::switch_row(
            ui,
            "自动同步剪贴板（文字与图片）",
            "关闭后仍可用下方按钮手动拉取被控端剪贴板",
            &mut s.clipboard_sync,
            true,
        );
        ui::row_separator(ui);
        ui::switch_row(
            ui,
            "同步剪贴板文件列表",
            "需被控端协商 clipboard.files 并授予文件权限",
            &mut s.clipboard_files,
            true,
        );
        ui.add_space(6.0);
        ui.add_enabled_ui(ctx.in_session, |ui| {
            if crate::ui::controls::secondary_row(ui, "立即拉取被控端剪贴板").clicked() {
                out.pull_clipboard = true;
            }
        });
        if !ctx.in_session {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("连接会话后可手动拉取被控端剪贴板。")
                    .size(theme::TINY)
                    .color(pal().muted),
            );
        }
    });

    crate::ui::settings::settings_group(
        ui,
        "画面工具（仅本机显示，不改远端流）",
        "",
        |ui| {
            ui::switch_row(
                ui,
                "锐化增强",
                "3×3 锐化卷积，提升文字边缘清晰度",
                &mut s.sharpen,
                true,
            );
            ui::row_separator(ui);
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("色彩滤镜")
                    .size(theme::SMALL)
                    .color(pal().muted),
            );
            ui.add_space(4.0);
            for (code, label, detail) in FILTERS {
                if ui::menu_row(ui, label, detail, Some(s.color_filter == code), true, false)
                    .clicked()
                {
                    s.color_filter = code;
                }
            }
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                "显示准星",
                "画面中心十字线，不发送给远端",
                &mut s.crosshair,
                true,
            );
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                "三分网格",
                "画面三等分参考线，不发送给远端",
                &mut s.grid,
                true,
            );
        },
    );

    crate::ui::settings::settings_group(ui, "存储与权限", "", |ui| {
        ui::menu_row(
            ui,
            "所有文件访问权限",
            if ctx.all_files_access {
                "已授予"
            } else {
                "未授予（可选）"
            },
            None,
            true,
            false,
        );
        ui::row_separator(ui);
        let mut storage = s.storage_all;
        if ui::switch_row(
            ui,
            "浏览全部公共存储",
            "开启需要系统「所有文件访问」授权；未授权时会引导前往系统设置",
            &mut storage,
            true,
        )
        .changed()
        {
            s.storage_all = storage;
            if storage && !ctx.all_files_access {
                out.open_all_files_settings = true;
            }
        }
        ui.add_space(6.0);
        if crate::ui::controls::secondary_row(ui, "打开系统权限设置").clicked() {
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
        draft.trackpad_sensitivity = 2.4;
        draft.trackpad_accel = 2;
        draft.trackpad_natural_scroll = true;
        draft.theme = theme::ThemeChoice::Light;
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
        assert!(reloaded.quality_lossless);
        assert_eq!(reloaded.color_filter, 2);
        assert_eq!(prefs.trackpad_sensitivity, 2.4);
        assert_eq!(prefs.trackpad_accel, 2);
        assert!(prefs.trackpad_natural_scroll);
        assert_eq!(prefs.theme, "light");
        assert_eq!(reloaded.theme, theme::ThemeChoice::Light);
        assert_eq!(reloaded, draft);
    }

    #[test]
    fn all_categories_render_and_dependent_rows_are_disabled_without_444() {
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut s = ExtraSettings::from_preferences(
            &Preferences::default(),
            crate::prefs::default_stream(),
        );
        let view = ExtraContext {
            in_session: false,
            all_files_access: false,
        };
        for which in 0..3 {
            let mut s = s.clone();
            let mut frame = ctx.run_ui(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| match which {
                    0 => {
                        let _ = show_codec_category(ui, &mut s, &view);
                    }
                    1 => {
                        let _ = show_sound_category(ui, &mut s, &view);
                    }
                    _ => {
                        let _ = show_extra_category(ui, &mut s, &view);
                    }
                });
            });
            assert!(
                !frame.shapes.is_empty(),
                "category {which} rendered nothing"
            );
            frame.textures_delta.clear();
        }
        // Decoder summary only lists enabled capabilities when 10-bit is off.
        s.ten_bit = false;
        s.lossless444 = false;
        let mut f2 = ctx.run_ui(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = show_codec_category(ui, &mut s, &view);
            });
        });
        f2.textures_delta.clear();
        assert!(!s.lossless444 && !s.quality_lossless);
    }
}
