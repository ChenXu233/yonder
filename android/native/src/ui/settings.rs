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
///
/// Every section is a heading, an optional one-line readout beside it, and the
/// choices. Nothing explains itself in a paragraph: on a phone the words under
/// a card cost more room than the controls above them, and the same facts are
/// either evident from the label or live from the host.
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
    ui.add(egui::Label::new(RichText::new(*device).size(SMALL).color(MUTED)).truncate());
    ui.add_space(10.0);

    // What the host reports it is encoding, when it is not the plain choice:
    // that is the one thing a tier's name cannot say for itself.
    let quality_note = match (model.tier, effective) {
        (Tier::Auto, Some(effective)) => format!("被控端在做「{}」", effective.label()),
        _ => String::new(),
    };
    controls::section(ui, "画质", &quality_note, |ui| {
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
    });

    if model.tier == Tier::Custom {
        // The chosen rate is the button that is lit; the ceiling is the one
        // number the card cannot show, so it goes beside the heading.
        let bitrate_note = format!("上限 {max_mbps} Mbps");
        controls::section(ui, "码率上限", &bitrate_note, |ui| {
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
        });
    }

    // A rate off the list reads as 自动: 0 is the only stored value that means
    // "follow the screen", and a saved 144 on a 90 Hz phone is not one of the
    // levels the page offers.
    let shown = if FRAME_RATES.iter().any(|(fps, _)| *fps == model.fps) {
        model.fps
    } else {
        0
    };
    let fps_note = effective_fps
        .map(|fps| format!("被控端在发 {fps} FPS"))
        .unwrap_or_default();
    controls::section(ui, "帧率", &fps_note, |ui| {
        let options: Vec<_> = FRAME_RATES.to_vec();
        if let Some(fps) = grid(ui, &options, shown) {
            model.fps = fps;
        }
    });

    controls::section(ui, "弱网时优先保证", "", |ui| {
        let options = [
            (Weak::FrameRate, Weak::FrameRate.label()),
            (Weak::Bitrate, Weak::Bitrate.label()),
        ];
        if let Some(weak) = grid(ui, &options, model.weak) {
            model.weak = weak;
        }
    });

    controls::section(ui, "游标", "", |ui| {
        let options = [(true, "画出远端游标"), (false, "不画")];
        if let Some(value) = grid(ui, &options, model.cursor) {
            model.cursor = value;
        }
    });

    controls::section(ui, "链接", "", |ui| {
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

#[cfg(test)]
mod height_tests {
    use super::*;

    /// Lays the page out at phone width and reports how tall it came out.
    fn page_height(model: &mut Model, view: &Context<'_>) -> f32 {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411.0, 2400.0),
            )),
            ..Default::default()
        };
        let mut height = f32::NAN;
        // Two passes: the fonts come back on the first, the sizes on the second.
        for _ in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                        left: theme::PAGE_MARGIN as i8,
                        right: theme::PAGE_MARGIN as i8,
                        top: 20,
                        bottom: 0,
                    }))
                    .show(ui, |ui| {
                        let before = ui.cursor().top();
                        body(ui, model, view);
                        height = ui.cursor().top() - before;
                    });
            });
            // A test uploads no textures, and epaint panics on a dropped delta.
            frame.textures_delta.clear();
        }
        height
    }

    /// The page stays the height of its choices.
    ///
    /// Every card used to carry a paragraph under it explaining what the
    /// choices above it meant, and six of them made the page half again as tall
    /// as the controls it holds: on a phone the reader scrolled through prose to
    /// reach the next setting. This is the budget that keeps it that way — the
    /// six sections, their cards and the page's own margins.
    #[test]
    fn the_page_is_no_taller_than_its_choices() {
        // The tallest arrangement: a custom bitrate adds the one section the
        // other tiers leave out.
        let mut model = Model {
            tier: Tier::Custom,
            ..Model::default()
        };
        let view = Context {
            device: "Workstation",
            effective: Some(Tier::High),
            effective_fps: Some(60),
            max_mbps: 500,
            ..Context::default()
        };
        let height = page_height(&mut model, &view);
        // The same page, with a paragraph under each card, came to 1419 pt in
        // the preview: the sentences cost more than the controls they explain.
        // The readouts beside the headings bring it under 1150; this keeps it
        // there.
        assert!(
            height <= 1150.0,
            "the settings page came out {height} pt tall at phone width: \
             a sentence under a card costs more room than the card's own controls"
        );
    }

    /// A section with no readout is a heading and its card, nothing more: the
    /// heading row must not inherit the height of a control a finger hits.
    #[test]
    fn a_section_is_a_heading_and_its_choices() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(411.0, 891.0),
            )),
            ..Default::default()
        };
        let mut height = f32::NAN;
        for _ in 0..2 {
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let before = ui.cursor().top();
                        controls::section_header(ui, "游标", "");
                        height = ui.cursor().top() - before;
                    });
            });
            frame.textures_delta.clear();
        }
        // A line of 13 pt text and the gaps around it. A heading that
        // inherited the theme's interact size would be 46 pt on its own, and
        // six of those put the page a screen further down.
        assert!(
            height < theme::CONTROL_HEIGHT,
            "the heading row came out {height} pt tall: it grew to a control's height"
        );
    }
}
