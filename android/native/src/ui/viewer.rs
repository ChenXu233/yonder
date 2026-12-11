//! The viewer: the remote picture on the whole panel, and the controls that
//! float over it.
//!
//! The previous layout drew the picture inside the device's page, below the
//! facts, so watching meant scrolling and the picture competed with the rest of
//! the page. Here the picture owns the screen and is letterboxed into it; the
//! title, the tier and the actions come back on a tap.

use egui::{Color32, Rect, RichText, Stroke, StrokeKind, pos2, vec2};

use super::controls;
use super::icons::Icon;
use super::theme::{self, BODY, LINE, MUTED, PANEL_RADIUS, SMALL, TEXT};
use super::transport::Tier;

/// What the viewer's controls asked for.
#[derive(Default)]
pub struct ViewerAction {
    pub close: bool,
    pub settings: bool,
    pub reconnect: bool,
    /// A tier picked from the strip.
    pub quality: Option<Tier>,
    pub toggle_cursor: bool,
}

/// Everything the viewer draws from.
pub struct Picture<'a> {
    pub texture: Option<&'a egui::TextureHandle>,
    pub size: egui::Vec2,
    pub connecting: bool,
    pub status: &'a str,
    /// What the stream is, as the app words it ("高清 · 60 FPS").
    pub summary: &'a str,
    /// The best tier the host offers, already named; empty when unknown.
    pub limit: &'a str,
    /// The tier the viewer's strip marks as chosen.
    pub held: Tier,
    pub error: &'a str,
    /// The controls are showing (the rest of the time only the picture is).
    pub chrome: bool,
    pub alias: String,
}

/// The picture, letterboxed into `area` at its own aspect ratio: the picture
/// is never stretched, because a stretched remote desktop misplaces the
/// cursor and makes text unreadable.
pub fn picture_rect(area: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let drawn = size * scale;
    Rect::from_center_size(area.center(), drawn)
}

/// Draws the viewer. `tapped` says the picture itself was tapped, which is how
/// the controls come back.
pub fn picture(ui: &mut egui::Ui, view: Picture<'_>, action: &mut ViewerAction, tapped: &mut bool) {
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, Color32::BLACK);

    // The picture area is a tap target of its own: a tap anywhere shows the
    // controls, and the controls then take the taps they cover.
    let response = ui.allocate_rect(area, egui::Sense::click());
    if response.clicked() {
        *tapped = true;
    }

    let target = picture_rect(area, view.size);
    match view.texture {
        Some(texture) if view.size.x > 0.0 => {
            ui.painter().image(
                texture.id(),
                target,
                Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        _ => {
            let message = if !view.status.is_empty() {
                view.status
            } else if view.connecting {
                "正在连接…"
            } else {
                "等待远端画面…"
            };
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area).layout(
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
            ));
            child.spacing_mut().item_spacing.y = 10.0;
            if view.connecting {
                child.add(egui::Spinner::new().size(26.0).color(MUTED));
            }
            child.add(egui::Label::new(RichText::new(message).size(BODY).color(MUTED)).wrap());
        }
    }

    if !view.chrome {
        return;
    }

    top_bar(ui, area, &view, action);
    bottom_bar(ui, area, &view, action);
}

/// The title bar: back, the device's name, and the settings action.
fn top_bar(ui: &mut egui::Ui, area: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    let height = theme::CONTROL_HEIGHT + 16.0;
    let bar = Rect::from_min_size(area.min, vec2(area.width(), height));
    scrim(ui, bar);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar.shrink2(vec2(8.0, 8.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if controls::icon_button(&mut child, Icon::ArrowLeft, "返回设备页").clicked() {
        action.close = true;
    }
    child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if controls::icon_button(ui, Icon::Sliders, "观看设置").clicked() {
            action.settings = true;
        }
        ui.add(
            egui::Label::new(
                RichText::new(if view.alias.is_empty() {
                    "远端画面"
                } else {
                    view.alias.as_str()
                })
                .size(BODY)
                .color(TEXT),
            )
            .truncate(),
        );
    });
}

/// Whether the strip fits its readout beside the tiers instead of above them.
/// A panel at least as wide as a page's column is a phone lying down, where
/// height is the scarce side.
fn strip_is_one_row(area: Rect) -> bool {
    area.width() >= theme::COLUMN_WIDTH
}

/// The strip's height: one control tall when the readout shares the row, two
/// when it sits above it.
fn strip_height(area: Rect) -> f32 {
    if strip_is_one_row(area) {
        theme::CONTROL_HEIGHT + 16.0
    } else {
        theme::CONTROL_HEIGHT * 2.0 + 30.0
    }
}

/// The control strip: what the stream actually is, the tier, and the actions
/// that are worth a tap while watching.
///
/// Two rows on a phone held upright, where the strip is a small share of the
/// picture. On a phone held sideways there is width to spare and very little
/// height, so the readout moves into the tier row and the strip stays one
/// control tall: two rows there would cover a third of the desktop being
/// watched.
fn bottom_bar(ui: &mut egui::Ui, area: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    let single_row = strip_is_one_row(area);
    let height = strip_height(area);
    let bar = Rect::from_min_size(
        pos2(area.left(), area.bottom() - height),
        vec2(area.width(), height),
    );
    scrim(ui, bar);

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(bar.shrink2(vec2(12.0, 8.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 6.0;

    if !single_row {
        // Upright, the readout is a line of its own above the tiers.
        child.horizontal(|ui| summary(ui, view));
    }

    // The tiers in one row: changing quality while watching is the whole
    // point of a transport that is not hard-coded.
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                pos2(
                    child.min_rect().left(),
                    if single_row {
                        child.min_rect().top()
                    } else {
                        child.min_rect().bottom() + 2.0
                    },
                ),
                vec2(child.available_width(), theme::CONTROL_HEIGHT),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 6.0;
    let tiers = Tier::STRIP;
    // Five tiers and the reconnect control share the strip: the tier width is
    // what is left after the gaps and the icon button, so nothing overflows.
    // Beside them, when the strip is one row tall, the readout takes whatever
    // the tiers do not need.
    let gap = row.spacing().item_spacing.x;
    let reserved = theme::CONTROL_HEIGHT + gap;
    let room = row.available_width() - reserved - gap * tiers.len() as f32;
    let width = if single_row {
        (room / 2.0 / tiers.len() as f32).clamp(44.0, 140.0)
    } else {
        (room / tiers.len() as f32).max(44.0)
    };
    for tier in tiers {
        let picked = tier == view.held;
        let (rect, response) =
            row.allocate_exact_size(vec2(width, theme::CONTROL_HEIGHT), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, picked, tier.label())
        });
        if row.is_rect_visible(rect) {
            ui.painter().rect_filled(
                rect,
                theme::CONTROL_RADIUS,
                if picked {
                    theme::ACCENT
                } else {
                    Color32::from_black_alpha(140)
                },
            );
            ui.painter().rect_stroke(
                rect,
                theme::CONTROL_RADIUS,
                Stroke::new(1.0, if picked { theme::ACCENT } else { LINE }),
                StrokeKind::Inside,
            );
            let color = if picked { Color32::WHITE } else { TEXT };
            let galley = ui.painter().layout_no_wrap(
                tier.label().to_owned(),
                egui::FontId::proportional(SMALL),
                color,
            );
            ui.painter()
                .galley(rect.center() - galley.size() / 2.0, galley, color);
        }
        if response.clicked() && !picked {
            action.quality = Some(tier);
        }
    }
    if single_row {
        let spare = row.available_width() - theme::CONTROL_HEIGHT - gap;
        row.allocate_ui_with_layout(
            vec2(spare.max(0.0), theme::CONTROL_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            // `right_to_left` puts the strip's spare room on the right; the
            // readout inside it still reads left to right.
            |ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    summary(ui, view)
                });
            },
        );
    }
    if controls::icon_button(&mut row, Icon::Refresh, "重新连接").clicked() {
        action.reconnect = true;
    }
}

/// What the stream is, in one line: the tier and frame rate the host reports,
/// the limit it set, and why the last change was refused.
fn summary(ui: &mut egui::Ui, view: &Picture<'_>) {
    ui.spacing_mut().item_spacing.x = 8.0;
    ui.label(RichText::new(view.summary).size(SMALL).color(MUTED));
    if !view.limit.is_empty() {
        ui.label(RichText::new(view.limit).size(SMALL).color(MUTED));
    }
    if !view.error.is_empty() {
        ui.label(RichText::new(view.error).size(SMALL).color(theme::RED));
    }
}

/// The dark wash behind the bars: the picture stays readable only if the
/// controls are not competing with it.
fn scrim(ui: &mut egui::Ui, bar: Rect) {
    ui.painter()
        .rect_filled(bar, PANEL_RADIUS, Color32::from_black_alpha(170));
    ui.painter().rect_stroke(
        bar,
        PANEL_RADIUS,
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picture keeps its aspect ratio inside the panel: a phone is not
    /// always the shape of the remote desktop.
    #[test]
    fn the_picture_is_letterboxed_not_stretched() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 800.0));
        // A 16:9 stream in a tall panel fits the width, and is centred.
        let drawn = picture_rect(area, vec2(1920.0, 1080.0));
        assert!((drawn.width() - 400.0).abs() < 0.01);
        assert!((drawn.height() - 225.0).abs() < 0.01);
        assert!((drawn.center().y - 400.0).abs() < 0.01);
    }

    /// A 4:3 stream in a wide panel fits the height instead.
    #[test]
    fn a_taller_picture_fits_the_height() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 600.0));
        let drawn = picture_rect(area, vec2(1024.0, 768.0));
        assert!((drawn.height() - 600.0).abs() < 0.01);
        assert!((drawn.width() - 800.0).abs() < 0.01);
        assert!((drawn.center().x - 800.0).abs() < 0.01);
    }

    /// Before the first frame there is no size to keep; the panel is used.
    #[test]
    fn an_unknown_picture_size_fills_the_panel() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 800.0));
        assert_eq!(picture_rect(area, egui::Vec2::ZERO), area);
    }

    /// Phone upright, the strip stacks the readout over the tiers; phone lying
    /// down, it keeps them on one line. Two rows on a landscape panel cover a
    /// third of the desktop being watched.
    #[test]
    fn the_strip_takes_one_row_when_the_panel_is_wide() {
        let upright = Rect::from_min_size(pos2(0.0, 0.0), vec2(411.0, 891.0));
        let sideways = Rect::from_min_size(pos2(0.0, 0.0), vec2(891.0, 411.0));
        assert!(!strip_is_one_row(upright));
        assert!(strip_is_one_row(sideways));
        assert!(strip_height(sideways) < strip_height(upright));
        // Even one row tall, the strip is a whole control plus its margins:
        // a finger still has to hit the tiers.
        assert!(strip_height(sideways) >= theme::CONTROL_HEIGHT + 16.0);
    }
}
