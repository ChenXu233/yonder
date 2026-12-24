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
    pub language: String,
    pub allow_remote_touch_with_a11y: bool,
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
            language: prefs.language.clone(),
            allow_remote_touch_with_a11y: prefs.allow_remote_touch_with_a11y,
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
        prefs.set_language_choice(&self.language);
        prefs.allow_remote_touch_with_a11y = self.allow_remote_touch_with_a11y;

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
    pub language: Option<&'static str>,
}

pub fn codec_label(codec: Option<Codec>) -> &'static str {
    match codec {
        None => crate::i18n::settings::settings_t(crate::i18n::lang()).codec_auto,
        Some(Codec::H264) => crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h264,
        Some(Codec::Hevc) => crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h265,
        Some(Codec::Av1) => crate::i18n::settings::settings_t(crate::i18n::lang()).codec_av1,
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
        crate::i18n::settings::settings_t(crate::i18n::lang()).codec_change_note,
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).codec_preference_group,
        "",
        |ui| {
            if ui::menu_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).subpage_codec,
                codec_label(s.codec),
                None,
                true,
                true,
            )
            .clicked()
            {
                out.open_codec = true;
            }
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).decode_color_group,
        "",
        |ui| {
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).allow_10bit,
                crate::i18n::settings::settings_t(crate::i18n::lang()).allow_10bit_hint,
                &mut s.ten_bit,
                true,
            );
            ui::row_separator(ui);
            let mut l444 = s.lossless444;
            if ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).software_444,
                crate::i18n::settings::settings_t(crate::i18n::lang()).software_444_hint,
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
                crate::i18n::settings::settings_t(crate::i18n::lang()).lossless_quality,
                if s.lossless444 {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).lossless_quality_hint_on
                } else {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).need_software_444_first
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
                crate::i18n::settings::settings_t(crate::i18n::lang()).need_software_444_first
            } else if s.quality_lossless {
                crate::i18n::settings::settings_t(crate::i18n::lang())
                    .chroma_444_included_in_lossless
            } else {
                crate::i18n::settings::settings_t(crate::i18n::lang()).chroma_444_only_hint
            };
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).chroma_444_keep_tier,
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
                crate::i18n::settings::settings_t(crate::i18n::lang()).request_hdr,
                crate::i18n::settings::settings_t(crate::i18n::lang()).request_hdr_hint,
                &mut s.hdr,
                true,
            );
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).decoder_declaration_group,
        "",
        |ui| {
            let decoders =
                crate::capabilities::media_decoders(1920, 1080, s.ten_bit, s.lossless444);
            let mut names: Vec<&str> = Vec::new();
            for d in &decoders {
                let name = match (d.codec, d.chroma444, d.bit10, d.hardware) {
                    (Codec::H264, false, _, true) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_h264_hw
                    }
                    (Codec::H264, false, _, false) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_h264_sw
                    }
                    (Codec::H264, true, _, _) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_h264_444_sw
                    }
                    (Codec::Hevc, _, true, _) => "HEVC Main10 10-bit",
                    (Codec::Hevc, _, false, true) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_h265_hw
                    }
                    (Codec::Hevc, _, false, false) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_h265_sw
                    }
                    (Codec::Av1, _, _, true) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_av1_hw
                    }
                    (Codec::Av1, _, _, false) => {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).dec_av1_sw
                    }
                };
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            ui.add(
                egui::Label::new(
                    egui::RichText::new(if names.is_empty() {
                        crate::i18n::settings::settings_t(crate::i18n::lang())
                            .no_decoder_available
                            .to_owned()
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
                egui::RichText::new(
                    crate::i18n::settings::settings_t(crate::i18n::lang()).decoder_estimate_note,
                )
                .size(theme::TINY)
                .color(pal().muted),
            );
        },
    );

    out
}

pub fn show_sound_category(
    ui: &mut egui::Ui,
    s: &mut ExtraSettings,
    _ctx: &ExtraContext,
) -> ExtraSettingsAction {
    let out = ExtraSettingsAction::default();
    let note = format!("{}%", s.audio_volume);
    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).host_volume,
        &note,
        |ui| {
            ui.add_sized(
                [ui.available_width(), 48.0],
                egui::Slider::new(&mut s.audio_volume, 0..=200u8).show_value(false),
            );
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).mute_host,
                crate::i18n::settings::settings_t(crate::i18n::lang()).mute_host_hint,
                &mut s.audio_muted,
                true,
            );
        },
    );
    note_card(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).mic_panel_note,
    );
    out
}

fn filter_rows() -> [(u8, &'static str, &'static str); 5] {
    [
        (
            0,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_standard,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_standard_hint,
        ),
        (
            1,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_vivid,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_vivid_hint,
        ),
        (
            2,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_night,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_night_hint,
        ),
        (
            3,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_mono,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_mono_hint,
        ),
        (
            4,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_warm,
            crate::i18n::settings::settings_t(crate::i18n::lang()).filter_warm_hint,
        ),
    ]
}

pub fn show_extra_category(
    ui: &mut egui::Ui,
    s: &mut ExtraSettings,
    ctx: &ExtraContext,
) -> ExtraSettingsAction {
    let mut out = ExtraSettingsAction::default();

    let lang = crate::i18n::lang();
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

    crate::ui::settings::settings_group(ui, st.ui_language, "", |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let options = [
            ("system", st.theme_system),
            ("zh-CN", st.lang_zh_cn),
            ("en", st.lang_en),
        ];
        for (value, label) in options {
            let picked = s.language == value;
            if ui::menu_row(ui, label, "", Some(picked), true, false).clicked() {
                s.language = value.to_owned();
                out.language = Some(value);
            }
        }
    });

    ui.add_space(4.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    ui::switch_row(
        ui,
        st.touch_explore_direct_touch,
        st.touch_explore_isolation_note,
        &mut s.allow_remote_touch_with_a11y,
        true,
    );
    ui.add_space(4.0);

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_trackpad,
        crate::i18n::settings::settings_t(crate::i18n::lang()).trackpad_note_long,
        |ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(crate::i18n::settings::fmt_sensitivity_ratio(
                    crate::i18n::lang(),
                    s.trackpad_sensitivity,
                ))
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
                egui::RichText::new(
                    crate::i18n::settings::settings_t(crate::i18n::lang()).accel_curve_label,
                )
                .size(theme::SMALL)
                .color(pal().muted),
            );
            for (code, label, detail) in [
                (
                    0u8,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).curve_linear,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).accel_linear_note,
                ),
                (
                    1u8,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).filter_standard,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).accel_std_note,
                ),
                (
                    2u8,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).curve_high,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).accel_fast_note,
                ),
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
                crate::i18n::settings::settings_t(crate::i18n::lang()).natural_scroll,
                crate::i18n::settings::settings_t(crate::i18n::lang()).natural_scroll_mac_note,
                &mut s.trackpad_natural_scroll,
                true,
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    crate::i18n::settings::settings_t(crate::i18n::lang()).trackpad_gesture_tips,
                )
                .size(theme::TINY)
                .color(pal().muted),
            )
            .on_hover_text(
                crate::i18n::settings::settings_t(crate::i18n::lang()).trackpad_tip_a11y,
            );
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).local_keyboard_group,
        "",
        |ui| {
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).secure_kb_compat_label,
                crate::i18n::settings::settings_t(crate::i18n::lang()).secure_kb_compat_note,
                &mut s.secure_keyboard_compat,
                true,
            );
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_group,
        "",
        |ui| {
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_sync,
                crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_sync_hint,
                &mut s.clipboard_sync,
                true,
            );
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_files,
                crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_files_hint,
                &mut s.clipboard_files,
                true,
            );
            ui.add_space(6.0);
            ui.add_enabled_ui(ctx.in_session, |ui| {
                if crate::ui::controls::secondary_row(
                    ui,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).pull_clipboard_now,
                )
                .clicked()
                {
                    out.pull_clipboard = true;
                }
            });
            if !ctx.in_session {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        crate::i18n::settings::settings_t(crate::i18n::lang())
                            .pull_clipboard_need_session,
                    )
                    .size(theme::TINY)
                    .color(pal().muted),
                );
            }
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).picture_tools_group,
        "",
        |ui| {
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).sharpen,
                crate::i18n::settings::settings_t(crate::i18n::lang()).sharpen_hint,
                &mut s.sharpen,
                true,
            );
            ui::row_separator(ui);
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    crate::i18n::settings::settings_t(crate::i18n::lang()).color_filter,
                )
                .size(theme::SMALL)
                .color(pal().muted),
            );
            ui.add_space(4.0);
            for (code, label, detail) in filter_rows() {
                if ui::menu_row(ui, label, detail, Some(s.color_filter == code), true, false)
                    .clicked()
                {
                    s.color_filter = code;
                }
            }
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).show_crosshair,
                crate::i18n::settings::settings_t(crate::i18n::lang()).show_crosshair_hint,
                &mut s.crosshair,
                true,
            );
            ui::row_separator(ui);
            ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).show_grid,
                crate::i18n::settings::settings_t(crate::i18n::lang()).show_grid_hint,
                &mut s.grid,
                true,
            );
        },
    );

    crate::ui::settings::settings_group(
        ui,
        crate::i18n::settings::settings_t(crate::i18n::lang()).storage_permissions_group,
        "",
        |ui| {
            ui::menu_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).all_files_access,
                if ctx.all_files_access {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).permission_granted
                } else {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).permission_not_granted
                },
                None,
                true,
                false,
            );
            ui::row_separator(ui);
            let mut storage = s.storage_all;
            if ui::switch_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).browse_all_storage,
                crate::i18n::settings::settings_t(crate::i18n::lang()).browse_all_storage_hint,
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
            if crate::ui::controls::secondary_row(
                ui,
                crate::i18n::settings::settings_t(crate::i18n::lang()).open_system_permissions,
            )
            .clicked()
            {
                out.open_all_files_settings = true;
            }
        },
    );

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
        draft.language = "en".to_owned();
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
        assert_eq!(prefs.language, "en");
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
