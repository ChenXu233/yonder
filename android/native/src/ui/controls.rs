//! Shared controls: the fields, buttons, cards and badges every page uses.
//! The desktop's `src/ui/controls.rs` sets the appearance; this file is the
//! Android counterpart with touch-sized metrics.

use egui::{Align, Color32, FontId, Rect, RichText, Sense, Stroke, vec2};

use super::icons::{Icon, paint_icon};
use super::theme::{
    self, ACCENT, CONTROL_HEIGHT, CONTROL_RADIUS, DISABLED, GREEN, LINE, MUTED, PANEL_RADIUS,
    SIDEBAR, SMALL, SURFACE, TEXT, TINY,
};

/// A single-line field with the shared colors and a fixed height. An empty
/// field keeps its height, so a form does not jump while it is filled in.
pub fn field<'a>(value: &'a mut String, hint: &'a str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .font(FontId::proportional(theme::BODY))
        .background_color(SIDEBAR)
        .text_color(TEXT)
        .hint_text(RichText::new(hint).color(MUTED))
        .vertical_align(Align::Center)
        .margin(theme::INPUT_MARGIN)
}

pub fn password_field<'a>(
    value: &'a mut String,
    hint: &'a str,
    reveal: bool,
) -> egui::TextEdit<'a> {
    field(value, hint).password(!reveal)
}

/// The field/eye pair of the password row: the eye is a real button that
/// switches the field between masked and clear, drawn inside its own frame.
/// Returns whether the row asked to sign in (Enter in the field).
pub fn password_row(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    reveal: &mut bool,
    width: f32,
) -> bool {
    let mut submitted = false;
    ui.horizontal(|ui| {
        let field_width = width - CONTROL_HEIGHT - ui.spacing().item_spacing.x;
        let response = ui.add_sized(
            [field_width, CONTROL_HEIGHT],
            password_field(value, hint, *reveal),
        );
        let (rect, toggle) =
            ui.allocate_exact_size(vec2(CONTROL_HEIGHT, CONTROL_HEIGHT), Sense::click());
        toggle.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                if *reveal {
                    "隐藏密码"
                } else {
                    "显示密码"
                },
            )
        });
        if ui.is_rect_visible(rect) {
            let fill = if toggle.is_pointer_button_down_on() {
                theme::ACTIVE
            } else if toggle.hovered() {
                theme::HOVER
            } else {
                SURFACE
            };
            ui.painter().rect_filled(rect, CONTROL_RADIUS, fill);
            ui.painter().rect_stroke(
                rect,
                CONTROL_RADIUS,
                Stroke::new(1.0, LINE),
                egui::StrokeKind::Inside,
            );
            paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), vec2(22.0, 22.0)),
                if *reveal { Icon::EyeOff } else { Icon::Eye },
                if toggle.hovered() { TEXT } else { MUTED },
            );
        }
        if toggle.clicked() {
            *reveal = !*reveal;
        }
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submitted = true;
        }
    });
    submitted
}

/// The primary action: the accent fill with white text, filling the row.
/// While `busy` it shows a spinner and does not react; otherwise `enabled`
/// decides whether it can be pressed.
pub fn submit_row(ui: &mut egui::Ui, label: &str, busy: bool, enabled: bool) -> egui::Response {
    let width = ui.available_width();
    let height = CONTROL_HEIGHT;
    if busy {
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter()
            .rect_filled(rect, CONTROL_RADIUS, ACCENT.gamma_multiply(0.55));
        ui.painter().circle_stroke(
            rect.center(),
            9.0,
            Stroke::new(2.0, Color32::from_white_alpha(90)),
        );
        // A quarter arc: the spinner `egui::Spinner` draws, in white.
        let points = (0..=12)
            .map(|i| {
                let angle = std::f32::consts::TAU * (i as f32 / 12.0) * 0.35;
                rect.center() + vec2(angle.cos(), angle.sin()) * 9.0
            })
            .collect::<Vec<_>>();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(2.0, Color32::WHITE)));
        return response;
    }
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            [width, height],
            egui::Button::new((
                egui::Atom::grow(),
                RichText::new(label).color(Color32::WHITE).strong(),
                egui::Atom::grow(),
            ))
            .gap(0.0)
            .fill(ACCENT)
            .stroke(Stroke::NONE),
        )
    })
    .inner
}

/// A square icon button; the frame appears on hover and when pressed.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(CONTROL_HEIGHT, CONTROL_HEIGHT), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, CONTROL_RADIUS, theme::HOVER);
        }
        let color = if !ui.is_enabled() {
            DISABLED
        } else if response.hovered() {
            TEXT
        } else {
            MUTED
        };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(rect.center(), vec2(22.0, 22.0)),
            icon,
            color,
        );
    }
    response.on_hover_text(tooltip)
}

/// The shared card: the controls' section frame with room inside.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(16, 14))
}

/// A small rounded label, as the desktop's device rows use it.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), FontId::proportional(TINY), color);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, rect.height() / 2.0, color.gamma_multiply(0.16));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

/// A status dot with its word: the online/offline marker of a device row.
pub fn status_dot(ui: &mut egui::Ui, label: &str, color: Color32) {
    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(dot.center(), 4.0, color);
    ui.label(RichText::new(label).size(SMALL).color(color));
}

/// A message strip: an icon and a line of text on a tinted surface.
pub fn banner(ui: &mut egui::Ui, icon: Icon, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CONTROL_RADIUS)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                paint_icon(ui.painter(), rect, icon, color);
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(text).size(SMALL).color(color)).wrap());
            });
        });
}

/// A page's scrolling body. The end of its contents keeps a margin.
pub fn page_scroll(id: impl egui::AsIdSalt) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .content_margin(egui::Margin {
            bottom: 28,
            ..egui::Margin::ZERO
        })
}

/// The empty state of a list: a centered muted line in a card.
pub fn empty_state(ui: &mut egui::Ui, icon: Icon, title: &str, detail: &str) {
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add_space(18.0);
        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            paint_icon(ui.painter(), rect, icon, MUTED);
            ui.add_space(4.0);
            ui.label(RichText::new(title).color(TEXT));
            if !detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).wrap());
            }
        });
        ui.add_space(18.0);
    });
}

/// Whether a device's status string means it is online.
pub fn is_online(status: &str) -> bool {
    status == "online" || status == "在线"
}

/// The color of a device status: green online, muted offline, amber otherwise.
pub fn status_color(status: &str) -> Color32 {
    if is_online(status) {
        GREEN
    } else if status == "offline" || status == "离线" {
        MUTED
    } else {
        theme::AMBER
    }
}

/// A key/value line in a detail sheet, with a hairline under it.
pub fn detail_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(SMALL).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value).size(SMALL)).truncate())
                .on_hover_text(value);
        });
    });
    let rect = ui.min_rect();
    ui.painter()
        .hline(rect.x_range(), rect.bottom() + 5.0, Stroke::new(0.5, LINE));
    ui.add_space(9.0);
}

/// The back control at the head of a detail page: an arrow and the name of
/// the page it returns to, in the same place a thumb rests. It replaces a
/// chrome-less arrow in the top-right corner, which was both hard to reach and
/// ambiguous next to the page title.
pub fn back_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), FontId::proportional(theme::BODY), TEXT);
    let height = CONTROL_HEIGHT;
    let width = galley.size().x + height + 8.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let lit = response.hovered() || response.is_pointer_button_down_on();
        if lit {
            ui.painter().rect_filled(rect, CONTROL_RADIUS, theme::HOVER);
        }
        let color = if lit { TEXT } else { MUTED };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                egui::pos2(rect.left() + height / 2.0, rect.center().y),
                vec2(22.0, 22.0),
            ),
            Icon::ArrowLeft,
            color,
        );
        ui.painter().galley(
            egui::pos2(
                rect.left() + height,
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
    }
    response
}

/// A value line that keeps every character: the device id is copied and read
/// back character by character, so it gets a monospace face that wraps instead
/// of an ellipsis that hides which machine this is.
pub fn id_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.label(RichText::new(label).size(SMALL).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
            let mut text = RichText::new(value).size(SMALL).monospace().color(TEXT);
            if value.is_empty() {
                text = text.color(MUTED);
            }
            ui.add(egui::Label::new(text).wrap());
        });
    });
    let rect = ui.min_rect();
    ui.painter()
        .hline(rect.x_range(), rect.bottom() + 5.0, Stroke::new(0.5, LINE));
    ui.add_space(9.0);
}
