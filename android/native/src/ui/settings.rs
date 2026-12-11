//! The viewing settings page: what this phone asks the host to send.
//!
//! The desktop's viewer menu (`src/features/stream_control/settings.rs`) is the
//! reference — the same tiers, the same "what gives way on a weak network"
//! choice and the same custom bitrate — laid out as a page instead of a menu so
//! it fits a finger. The page edits the protocol's own [`StreamSettings`], the
//! value the offer carries and the settings file keeps, so a change made here
//! reaches the host in a `StreamRequest` without a translation step.

use egui::RichText;

use super::controls;
use super::icons::Icon;
use super::theme::{self, MUTED, SMALL, TEXT};
use super::transport::{Model, Tier, Weak};

/// What the page asked for.
#[derive(Default, PartialEq, Eq)]
pub struct SettingsAction {
    pub back: bool,
    /// The link was asked for: the caller puts it on the clipboard.
    pub copy_link: bool,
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
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, theme::CONTROL_HEIGHT),
        egui::Sense::click(),
    );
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

/// What the page shows that it does not edit: the device the choices are saved
/// for, what the host reports it is actually sending, and the link this setup
/// becomes.
#[derive(Default)]
pub struct Context<'a> {
    pub device: &'a str,
    /// The tier the host reports it encodes, so an automatic choice does not
    /// look like it did nothing.
    pub effective: Option<Tier>,
    pub effective_fps: Option<u32>,
    /// The protocol's custom-bitrate ceiling, Mbps.
    pub max_mbps: u32,
    /// Why the last change was refused; empty when it went through.
    pub error: String,
    /// `farwing://` link equivalent to the choices on screen.
    pub link: String,
    /// What the last copy did, or why it could not; empty before the first.
    pub copy_note: String,
}

/// The page's body. `model` is edited in place.
pub fn body(ui: &mut egui::Ui, model: &mut Model, view: &Context<'_>) -> SettingsAction {
    let mut action = SettingsAction::default();
    let Context {
        device,
        effective,
        effective_fps,
        max_mbps,
        error,
        link,
        copy_note,
    } = view;
    let (effective, effective_fps, max_mbps) = (*effective, *effective_fps, *max_mbps);
    if !error.is_empty() {
        controls::banner(ui, Icon::Alert, error, theme::RED);
        ui.add_space(10.0);
    }

    controls::section(ui, "画质", |ui| {
        let options: Vec<_> = Tier::ALL
            .into_iter()
            .map(|tier| (tier, tier.label()))
            .collect();
        if let Some(tier) = grid(ui, &options, model.tier) {
            model.tier = tier;
            // A custom tier needs a bitrate; leaving it drops the old one, or
            // the host keeps a ceiling the user did not ask for.
            model.mbps = if tier == Tier::Custom {
                model.mbps.max(20)
            } else {
                0
            };
        }
        ui.add(
            egui::Label::new(RichText::new(model.tier.detail()).size(SMALL).color(MUTED)).wrap(),
        );
        if model.tier == Tier::Auto
            && let Some(effective) = effective
        {
            ui.label(
                RichText::new(format!("被控端当前按「{}」编码", effective.label()))
                    .size(SMALL)
                    .color(theme::GREEN),
            );
        }
    });

    if model.tier == Tier::Custom {
        controls::section(ui, "码率上限", |ui| {
            let current = model.mbps.max(1);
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
                        model.mbps = value;
                    }
                }
            });
            ui.label(
                RichText::new(format!(
                    "当前 {} Mbps，可选上限 {} Mbps（与桌面端相同）。",
                    model.mbps, max_mbps
                ))
                .size(SMALL)
                .color(MUTED),
            );
        });
    }

    controls::section(ui, "帧率", |ui| {
        let current = model.fps;
        // A rate off the list reads as 自动: 0 is the only stored value that
        // means "follow the screen", and a saved 144 on a 90 Hz phone is not
        // one of the levels the page offers.
        let shown = if FRAME_RATES.iter().any(|(fps, _)| *fps == current) {
            current
        } else {
            0
        };
        let options: Vec<_> = FRAME_RATES.to_vec();
        if let Some(fps) = grid(ui, &options, shown) {
            model.fps = fps;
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
            (Weak::FrameRate, Weak::FrameRate.label()),
            (Weak::Bitrate, Weak::Bitrate.label()),
        ];
        if let Some(weak) = grid(ui, &options, model.weak) {
            model.weak = weak;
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
        if let Some(value) = grid(ui, &options, model.cursor) {
            model.cursor = value;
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

    controls::section(ui, "链接", |ui| {
        ui.add(
            egui::Label::new(
                RichText::new("这组设置也是一条链接：随时可以贴到别处，打开时按它连接。")
                    .size(SMALL)
                    .color(MUTED),
            )
            .wrap(),
        );
        ui.add(egui::Label::new(RichText::new(link).size(SMALL).monospace().color(TEXT)).wrap());
        if controls::secondary_row(ui, "复制链接").clicked() {
            action.copy_link = true;
        }
        if !copy_note.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(copy_note.as_str()).size(SMALL).color(MUTED)).wrap(),
            );
        }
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
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::MAX_CUSTOM_MBPS;

    /// The shortlist is inside the range the page states as its ceiling.
    #[test]
    fn the_bitrate_shortlist_matches_the_desktop_ceiling() {
        let choices = bitrate_shortlist();
        assert!(choices.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(choices.iter().all(|value| *value <= MAX_CUSTOM_MBPS));
        assert!(choices.contains(&20));
    }

    /// The page starts where a phone wants to be: automatic, 60 fps, frames
    /// shed before pixels.
    #[test]
    fn the_page_starts_at_the_phone_defaults() {
        let model = Model::default();
        assert_eq!(model.tier, Tier::Auto);
        assert_eq!(model.fps, 60);
        assert_eq!(model.weak, Weak::FrameRate);
        assert!(model.cursor);
    }

    /// The frame rates the page offers are the levels the protocol takes, and
    /// "自动" is 0, not a made-up number.
    #[test]
    fn the_frame_rates_include_following_the_screen() {
        assert_eq!(FRAME_RATES[0], (0, "自动"));
        assert!(FRAME_RATES.iter().any(|(fps, _)| *fps == 60));
        assert!(FRAME_RATES.windows(2).all(|pair| pair[0].0 < pair[1].0));
    }
}
