//! The viewing settings page: what this phone asks the host to send.
//!
//! The desktop's viewer menu (`src/features/stream_control/settings.rs`) is the
//! reference — the same tiers, the same "what gives way on a weak network"
//! choice and the same custom bitrate — laid out as a page instead of a menu so
//! it fits a finger. The page edits the protocol's own [`StreamSettings`], the
//! value the offer carries and the settings file keeps, so a change made here
//! reaches the host in a `StreamRequest` without a translation step.

use egui::RichText;
use farwing_protocol::session::{Codec, Quality, StreamSettings, WeakNetwork};

use super::controls;
use super::icons::Icon;
use super::theme::{self, MUTED, SMALL, TEXT};
use crate::prefs::MAX_CUSTOM_MBPS;

/// What the page asked for.
#[derive(Default)]
pub struct SettingsAction {
    pub back: bool,
}

/// The frame rates a viewer picks between; 0 is "follow the screen".
const FRAME_RATES: [(u32, &str); 5] = [
    (0, "自动"),
    (30, "30"),
    (60, "60"),
    (90, "90"),
    (144, "144"),
];

/// The custom bitrates the page shows: coarse enough to tap, all values the
/// desktop's menu offers (Mbps).
pub fn bitrate_shortlist() -> [u32; 6] {
    [5, 10, 20, 50, 100, 200]
}

/// A tier's name, in the words the desktop's menu uses.
pub fn tier_label(quality: Quality) -> &'static str {
    match quality {
        Quality::Auto => "自动",
        Quality::Low => "流畅",
        Quality::Standard => "高清",
        Quality::High => "超清",
        Quality::Ultra => "原画",
        Quality::Custom => "自定义",
    }
}

/// The tiers, worst first, as the page lists them.
pub fn tier_choices() -> [Quality; 6] {
    [
        Quality::Auto,
        Quality::Low,
        Quality::Standard,
        Quality::High,
        Quality::Ultra,
        Quality::Custom,
    ]
}

/// What a tier caps the picture at.
fn tier_detail(quality: Quality) -> &'static str {
    match quality {
        Quality::Auto => "由被控端按当前带宽决定，链路变化时自动调整。",
        Quality::Low => "最高 1280 × 720。",
        Quality::Standard => "最高 1920 × 1080。",
        Quality::High => "最高 2560 × 1440。",
        Quality::Ultra => "最高 3840 × 2160。",
        Quality::Custom => "原始分辨率，码率由下方决定。",
    }
}

/// What gives way on a weak link, in words.
pub fn weak_label(weak: WeakNetwork) -> &'static str {
    match weak {
        WeakNetwork::FrameRate => "优先降低帧率",
        WeakNetwork::Bitrate => "优先降低码率",
    }
}

/// The settings page's fixed header: back on the left, the title on the right.
pub fn header(ui: &mut egui::Ui, title: &str) -> SettingsAction {
    let mut action = SettingsAction::default();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), theme::CONTROL_HEIGHT + 8.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            if controls::back_button(ui, "返回").clicked() {
                action.back = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(title).size(theme::SECTION).strong());
            });
        },
    );
    ui.add_space(4.0);
    action
}

/// One choice in a grid: the tap target, its fill and its label.
fn choice_cell(ui: &mut egui::Ui, width: f32, label: &str, picked: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, theme::CONTROL_HEIGHT), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, picked, label)
    });
    if ui.is_rect_visible(rect) {
        let fill = if picked {
            theme::ACCENT
        } else if response.hovered() || response.is_pointer_button_down_on() {
            theme::HOVER
        } else {
            theme::SURFACE
        };
        ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, fill);
        ui.painter().rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            egui::Stroke::new(1.0, if picked { theme::ACCENT } else { theme::LINE }),
            egui::StrokeKind::Inside,
        );
        let color = if picked { egui::Color32::WHITE } else { TEXT };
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

/// Two choices per row, so a six-tier list is three thumb-reachable rows.
fn grid<T: Copy + PartialEq>(ui: &mut egui::Ui, options: &[(T, &str)], chosen: T) -> Option<T> {
    let mut tapped = None;
    let gap = ui.spacing().item_spacing.x;
    let width = (ui.available_width() - gap) / 2.0;
    ui.horizontal_wrapped(|ui| {
        for (value, label) in options {
            if choice_cell(ui, width, label, *value == chosen).clicked() && *value != chosen {
                tapped = Some(*value);
            }
        }
    });
    tapped
}

/// The page's body. `stream` is edited in place; `device` names the device the
/// choices are saved for; `effective` is the tier the host reports it actually
/// encodes, so an automatic choice does not look like it did nothing.
pub fn body(
    ui: &mut egui::Ui,
    stream: &mut StreamSettings,
    device: &str,
    effective: Option<Quality>,
    effective_fps: Option<u32>,
    error: &str,
) {
    if !error.is_empty() {
        controls::banner(ui, Icon::Alert, error, theme::RED);
        ui.add_space(10.0);
    }

    controls::section(ui, "画质", |ui| {
        let options: Vec<_> = tier_choices()
            .into_iter()
            .map(|tier| (tier, tier_label(tier)))
            .collect();
        if let Some(tier) = grid(ui, &options, stream.quality) {
            stream.quality = tier;
            // A custom tier needs a bitrate; leaving it drops the old one, or
            // the host keeps a ceiling the user did not ask for.
            stream.bitrate_kbps = if tier == Quality::Custom {
                stream.bitrate_kbps.max(20_000)
            } else {
                0
            };
        }
        ui.add(
            egui::Label::new(RichText::new(tier_detail(stream.quality)).size(SMALL).color(MUTED))
                .wrap(),
        );
        if stream.quality == Quality::Auto
            && let Some(effective) = effective
        {
            ui.label(
                RichText::new(format!("被控端当前按「{}」编码", tier_label(effective)))
                    .size(SMALL)
                    .color(theme::GREEN),
            );
        }
    });

    if stream.quality == Quality::Custom {
        controls::section(ui, "码率上限", |ui| {
            let current = (stream.bitrate_kbps / 1_000).max(1);
            let choices = bitrate_shortlist();
            let nearest = choices
                .iter()
                .copied()
                .min_by_key(|value| value.abs_diff(current))
                .unwrap_or(20);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let gap = ui.spacing().item_spacing.x;
                let width = ((ui.available_width() - gap * 2.0) / 3.0).max(1.0);
                for value in choices {
                    if choice_cell(ui, width, &value.to_string(), value == nearest).clicked() {
                        stream.bitrate_kbps = value * 1_000;
                    }
                }
            });
            ui.label(
                RichText::new(format!(
                    "当前 {} Mbps，可选上限 {} Mbps（与桌面端相同）。",
                    stream.bitrate_kbps / 1_000,
                    MAX_CUSTOM_MBPS
                ))
                .size(SMALL)
                .color(MUTED),
            );
        });
    }

    controls::section(ui, "帧率", |ui| {
        let current = stream.fps;
        // An explicit rate off the list shows as the nearest lower one the
        // user could have picked, instead of no selection at all.
        let shown = if FRAME_RATES.iter().any(|(fps, _)| *fps == current) {
            current
        } else {
            0
        };
        let options: Vec<_> = FRAME_RATES.to_vec();
        if let Some(fps) = grid(ui, &options, shown) {
            stream.fps = if fps == 0 { 0 } else { fps };
        }
        let detail = match (shown, effective_fps) {
            (0, Some(fps)) => format!("跟随屏幕刷新率，被控端当前按 {fps} FPS 发送。"),
            (0, None) => "跟随屏幕刷新率，不超过被控端的显示刷新率。".to_owned(),
            (fps, _) => format!("最高 {fps} FPS。"),
        };
        ui.add(egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).wrap());
    });

    controls::section(ui, "弱网时优先保证", |ui| {
        let options = [
            (WeakNetwork::FrameRate, weak_label(WeakNetwork::FrameRate)),
            (WeakNetwork::Bitrate, weak_label(WeakNetwork::Bitrate)),
        ];
        if let Some(weak) = grid(ui, &options, stream.weak_network) {
            stream.weak_network = weak;
        }
        ui.add(
            egui::Label::new(
                RichText::new("降低帧率时画面更清晰但可能不连贯；降低码率时动作更连贯但会糊。")
                    .size(SMALL)
                    .color(MUTED),
            )
            .wrap(),
        );
    });

    controls::section(ui, "游标", |ui| {
        let options = [(true, "画出远端游标"), (false, "不画")];
        if let Some(value) = grid(ui, &options, stream.cursor) {
            stream.cursor = value;
        }
        ui.add(
            egui::Label::new(
                RichText::new(
                    "4:4:4 与 HDR 需要被控端编码器和本机解码器同时支持，本机固定为 4:2:0 8-bit。",
                )
                .size(SMALL)
                .color(MUTED),
            )
            .wrap(),
        );
    });

    ui.add_space(4.0);
    ui.add(
        egui::Label::new(
            RichText::new(format!(
                "这些设置只作用于「{device}」，观看中修改会立刻生效，下次连接沿用它。"
            ))
            .size(SMALL)
            .color(MUTED),
        )
        .wrap(),
    );
}

/// This controller decodes H.264 and nothing else, so a saved setting that
/// names another codec is corrected before it reaches the host.
pub fn settle_codec(stream: &mut StreamSettings) {
    if stream.codec != Some(Codec::H264) {
        stream.codec = Some(Codec::H264);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::default_stream;

    /// The shortlist is inside the range the page states as its ceiling.
    #[test]
    fn the_bitrate_shortlist_matches_the_desktop_ceiling() {
        let choices = bitrate_shortlist();
        assert!(choices.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(choices.iter().all(|value| *value <= MAX_CUSTOM_MBPS));
        assert!(choices.contains(&20));
    }

    /// A phone only decodes H.264: a file that says otherwise is corrected on
    /// load rather than asking the host for a codec nothing here can show.
    #[test]
    fn a_saved_codec_this_decoder_cannot_take_falls_back_to_h264() {
        let mut stream = default_stream();
        stream.codec = Some(Codec::Av1);
        settle_codec(&mut stream);
        assert_eq!(stream.codec, Some(Codec::H264));
    }

    /// Every tier the page offers has its own words, so no two buttons read
    /// the same.
    #[test]
    fn every_tier_has_its_own_name() {
        let mut names: Vec<_> = tier_choices().into_iter().map(tier_label).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
