//! Shared controls: the fields, buttons, cards and badges every page uses.
//! The desktop's `src/ui/controls.rs` sets the appearance; this file is the
//! Android counterpart with touch-sized metrics.

use egui::{Align, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use super::icons::{Icon, paint_icon};
use super::theme::{
    self, ACCENT, BG, CONTROL_HEIGHT, CONTROL_RADIUS, DISABLED, GREEN, LINE, MUTED, PANEL_RADIUS,
    RED, SIDEBAR, SMALL, SURFACE, TEXT, TINY,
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

pub fn password_field<'a>(value: &'a mut String, hint: &'a str) -> egui::TextEdit<'a> {
    field(value, hint).password(true)
}

/// A field that fills the row, with the label above it.
pub fn labeled_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    hint: &str,
) -> egui::Response {
    ui.label(RichText::new(label).size(SMALL).color(MUTED));
    ui.add_sized(
        [ui.available_width(), CONTROL_HEIGHT],
        field(value, hint),
    )
}

/// The window-style primary action: the accent fill, white text.
pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .min_size(vec2(96.0, CONTROL_HEIGHT))
}

/// The secondary action: the surface fill and a hairline border.
pub fn secondary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(TEXT))
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, LINE))
        .min_size(vec2(96.0, CONTROL_HEIGHT))
}

/// A primary button that fills the row. While `busy` it shows a spinner on
/// the accent fill and does not react; otherwise it is the enabled state that
/// decides whether it can be pressed.
pub fn submit_row(ui: &mut egui::Ui, label: &str, busy: bool, enabled: bool) -> egui::Response {
    let width = ui.available_width();
    let height = CONTROL_HEIGHT;
    if busy {
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, height), Sense::hover());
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
            ui.painter()
                .rect_filled(rect, CONTROL_RADIUS, theme::HOVER);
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
    let galley = ui.painter().layout_no_wrap(
        text.into(),
        FontId::proportional(TINY),
        color,
    );
    let (rect, response) =
        ui.allocate_exact_size(galley.size() + vec2(16.0, 8.0), Sense::hover());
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
                ui.add(
                    egui::Label::new(RichText::new(text).size(SMALL).color(color)).wrap(),
                );
            });
        });
}

/// A section title with an optional count, like the desktop's group heading.
pub fn section_heading(ui: &mut egui::Ui, title: &str, count: Option<usize>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(theme::SECTION).strong());
        if let Some(count) = count {
            ui.label(
                RichText::new(count.to_string())
                    .size(SMALL)
                    .color(MUTED),
            );
        }
    });
}

/// A thin line with a word in the middle, as the sign-in card uses.
pub fn divider(ui: &mut egui::Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let galley = ui.painter().layout_no_wrap(
        text.into(),
        FontId::proportional(SMALL),
        MUTED,
    );
    let half = galley.size().x / 2.0 + 12.0;
    let y = rect.center().y;
    for (from, to) in [
        (rect.left(), rect.center().x - half),
        (rect.center().x + half, rect.right()),
    ] {
        ui.painter().hline(from..=to, y, Stroke::new(1.0, LINE));
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, MUTED);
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
                ui.add(
                    egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).wrap(),
                );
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

/// The frame of a floating surface (dialogs, menus).
pub fn dialog_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(PANEL_RADIUS)
        .inner_margin(egui::Margin::same(20))
}

/// A key/value line in a detail sheet.
pub fn detail_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(SMALL).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value).size(SMALL)).truncate())
                .on_hover_text(value);
        });
    });
    ui.painter().hline(
        ui.min_rect().x_range(),
        ui.min_rect().bottom() + 4.0,
        Stroke::new(0.5, LINE),
    );
    ui.add_space(8.0);
}

/// A hairline separator between rows.
pub fn row_separator(ui: &mut egui::Ui, rect: egui::Rect) {
    ui.painter().line_segment(
        [
            rect.left_bottom() + vec2(16.0, 0.0),
            rect.right_bottom() - vec2(16.0, 0.0),
        ],
        Stroke::new(0.5, LINE),
    );
}

/// A borderless clickable area with a hover fill; returns the response.
pub fn hover_area(ui: &mut egui::Ui, rect: egui::Rect, id: impl egui::AsIdSalt) -> egui::Response {
    let response = ui.interact(rect, ui.id().with(id), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CONTROL_RADIUS, theme::HOVER);
    }
    response
}

/// The stroke of a row's border, brighter when it is selected.
pub fn row_stroke(selected: bool) -> Stroke {
    Stroke::new(
        1.0,
        if selected {
            theme::BORDER_FOCUS
        } else {
            LINE
        },
    )
}

/// Draw a filled rounded rect with an inside stroke.
pub fn framed_rect(p: &egui::Painter, rect: egui::Rect, radius: f32, fill: Color32, stroke: Stroke) {
    p.rect_filled(rect, radius, fill);
    p.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
}

/// The desktop's device status badge: a tinted pill with a dot and a word.
pub fn status_badge(ui: &mut egui::Ui, rect: egui::Rect, label: &str, color: Color32) {
    ui.painter()
        .rect_filled(rect, CONTROL_RADIUS, color.gamma_multiply(0.10));
    ui.painter()
        .circle_filled(rect.left_center() + vec2(12.0, 0.0), 3.0, color);
    let mut badge = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                rect.min + vec2(22.0, 2.0),
                rect.max - vec2(6.0, 2.0),
            ))
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    badge.add(
        egui::Label::new(RichText::new(label).size(SMALL).color(color)).truncate(),
    );
}

/// An error line, in the palette's warning colors.
pub fn error_text(ui: &mut egui::Ui, text: &str) {
    if text.is_empty() {
        return;
    }
    banner(ui, Icon::Alert, text, RED);
}
