//! Connection progress, display tabs and viewer window controls.
use crate::controls::{ACCENT, paint_close, quiet_button};
use crate::theme::{self, HOVER, LINE, MUTED, SURFACE, TEXT};
use egui::{Color32, RichText, Stroke, vec2};

pub mod fullscreen;
mod icons;
pub use icons::{AnnotationIcon, paint_annotation_icon, paint_plugin_icon};
mod caption;
pub use caption::{
    ViewerCaptionIcon, viewer_caption_button, viewer_fullscreen_handle, viewer_participants_button,
};

pub fn connection_wallpaper(ui: &egui::Ui, texture: &egui::TextureHandle, details: bool) {
    let rect = ui.available_rect_before_wrap();
    let size = texture.size_vec2();
    if rect.width() <= 0.0 || rect.height() <= 0.0 || size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), rect.size() / (size * scale));
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
    let dim = if details {
        theme::CONNECTION_WALLPAPER_DETAIL_DIM
    } else {
        theme::CONNECTION_WALLPAPER_DIM
    };
    ui.painter().rect_filled(
        rect,
        0.0,
        Color32::from_rgba_unmultiplied(theme::BG.r(), theme::BG.g(), theme::BG.b(), dim),
    );
}

pub fn connection_indicator(ui: &mut egui::Ui, failed: bool, ready: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), egui::Sense::hover());
    if failed {
        ui.painter()
            .circle_stroke(rect.center(), 17.0, Stroke::new(1.5, theme::RED));
        paint_close(ui.painter(), rect.shrink(8.0), theme::RED);
    } else if ready {
        let center = rect.center();
        ui.painter()
            .circle_stroke(center, 17.0, Stroke::new(1.5, theme::GREEN));
        ui.painter().add(egui::Shape::line(
            vec![
                center + vec2(-7.0, 0.0),
                center + vec2(-2.0, 5.0),
                center + vec2(8.0, -6.0),
            ],
            Stroke::new(2.0, theme::GREEN),
        ));
    } else {
        ui.put(rect, egui::Spinner::new().size(32.0).color(ACCENT));
    }
}

pub fn connection_details_header(
    ui: &mut egui::Ui,
    elapsed: &str,
    title: &str,
    hide: &str,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::hover());
    ui.painter().text(
        rect.left_center() + vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(theme::COMPACT_TEXT),
        TEXT,
    );
    ui.painter().text(
        rect.right_center() - vec2(106.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        elapsed,
        egui::FontId::proportional(theme::SMALL),
        MUTED,
    );
    let close_rect =
        egui::Rect::from_min_max(egui::pos2(rect.right() - 94.0, rect.top()), rect.max);
    ui.put(close_rect, quiet_button(hide)).clicked()
}

pub fn connection_stage_row(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    complete: bool,
    failed: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), egui::Sense::hover());
    if active {
        ui.painter()
            .rect_filled(rect, theme::CONTROL_RADIUS, SURFACE);
    }
    let color = if failed {
        theme::RED
    } else if active {
        ACCENT
    } else {
        MUTED
    };
    let center = rect.left_center() + vec2(16.0, 0.0);
    if complete {
        ui.painter().add(egui::Shape::line(
            vec![
                center + vec2(-4.0, 0.0),
                center + vec2(-1.0, 3.0),
                center + vec2(5.0, -4.0),
            ],
            Stroke::new(1.3, color),
        ));
    } else {
        ui.painter()
            .circle_stroke(center, 4.0, Stroke::new(1.3, color));
    }
    ui.painter().text(
        rect.left_center() + vec2(34.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(theme::COMPACT_TEXT),
        if active { TEXT } else { MUTED },
    );
}

pub fn connection_detail_row(
    ui: &mut egui::Ui,
    elapsed: &str,
    title: &str,
    detail: &str,
    current: bool,
    failed: bool,
) -> egui::Rect {
    let width = ui.available_width();
    let title_left = theme::CONNECTION_DETAIL_TIME_WIDTH + 24.0;
    let detail_left = title_left + theme::CONNECTION_DETAIL_TITLE_WIDTH + 16.0;
    let title = ui.painter().layout(
        title.into(),
        egui::FontId::proportional(theme::SMALL),
        if failed { theme::RED } else { TEXT },
        theme::CONNECTION_DETAIL_TITLE_WIDTH,
    );
    let detail = ui.painter().layout(
        detail.into(),
        egui::FontId::proportional(theme::SMALL),
        MUTED,
        (width - detail_left - 16.0).max(1.0),
    );
    let height = title.size().y.max(detail.size().y).max(20.0) + 16.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    if current {
        ui.painter()
            .rect_filled(rect, theme::CONTROL_RADIUS, SURFACE);
    }
    ui.painter().text(
        rect.min + vec2(theme::CONNECTION_DETAIL_TIME_WIDTH, 10.0),
        egui::Align2::RIGHT_TOP,
        elapsed,
        egui::FontId::monospace(theme::SMALL),
        MUTED,
    );
    if current || failed {
        ui.painter().circle_filled(
            rect.min + vec2(10.0, 16.0),
            2.5,
            if failed { theme::RED } else { ACCENT },
        );
    }
    ui.painter()
        .galley(rect.min + vec2(title_left, 8.0), title, TEXT);
    ui.painter()
        .galley(rect.min + vec2(detail_left, 8.0), detail, MUTED);
    rect
}

pub fn viewer_device_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let label_width = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(theme::COMPACT_TEXT),
            TEXT,
        )
        .size()
        .x;
    label_width + 30.0
}

/// The caption action background fits the label.
pub fn viewer_device_button(ui: &mut egui::Ui, label: &str, hint: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        vec2(
            viewer_device_button_width(ui, label)
                .min(ui.available_width())
                .max(24.0),
            theme::COMPACT_HEIGHT,
        ),
        egui::Sense::click(),
    );
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    if response.hovered() || response.is_pointer_button_down_on() || open {
        ui.painter()
            .rect_filled(rect, theme::CONTROL_RADIUS, SURFACE);
    }
    let text_rect = rect.shrink2(vec2(6.0, 0.0));
    let mut text_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                text_rect.min,
                egui::pos2(text_rect.right() - 16.0, text_rect.bottom()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    text_ui.add(
        egui::Label::new(RichText::new(label).size(theme::COMPACT_TEXT).color(TEXT)).truncate(),
    );
    let center = egui::pos2(rect.right() - 12.0, rect.center().y);
    ui.painter().add(egui::Shape::line(
        vec![
            center + vec2(-3.0, -1.5),
            center + vec2(0.0, 1.5),
            center + vec2(3.0, -1.5),
        ],
        Stroke::new(1.0, MUTED),
    ));
    response.on_hover_text(hint)
}

pub fn viewer_caption_separator(ui: &egui::Ui, center: egui::Pos2) {
    ui.painter().line_segment(
        [center - vec2(0.0, 8.0), center + vec2(0.0, 8.0)],
        Stroke::new(1.0, LINE),
    );
}

pub fn device_menu_header(ui: &mut egui::Ui, busy: bool, title: &str, refresh: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::MENU_HEIGHT),
        egui::Sense::hover(),
    );
    ui.painter().text(
        rect.left_center() + vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(theme::SMALL),
        MUTED,
    );
    let button =
        egui::Rect::from_center_size(rect.right_center() - vec2(14.0, 0.0), vec2(26.0, 26.0));
    if busy {
        ui.put(button, egui::Spinner::new().size(14.0));
        return false;
    }
    let response = ui.interact(
        button,
        ui.id().with("refresh-devices"),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter()
            .rect_filled(button, theme::CONTROL_RADIUS, HOVER);
    }
    let center = button.center();
    let points = (0..=20)
        .map(|i| {
            let angle = 0.3 + i as f32 / 20.0 * std::f32::consts::TAU * 0.8;
            center + vec2(angle.cos(), angle.sin()) * 5.5
        })
        .collect::<Vec<_>>();
    let end = *points.last().unwrap();
    let stroke = Stroke::new(1.3, if response.hovered() { TEXT } else { MUTED });
    ui.painter().add(egui::Shape::line(points, stroke));
    ui.painter().add(egui::Shape::line(
        vec![end + vec2(-3.0, -1.0), end, end + vec2(-1.0, 3.0)],
        stroke,
    ));
    response.on_hover_text(refresh).clicked()
}

pub fn device_menu_row(
    ui: &mut egui::Ui,
    label: &str,
    device_id: &str,
    status: &str,
    status_color: Color32,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let enabled = enabled && ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::DEVICE_MENU_ROW_HEIGHT),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if selected || (enabled && response.hovered()) {
        ui.painter().rect_filled(
            rect,
            theme::CONTROL_RADIUS,
            if selected { SURFACE } else { HOVER },
        );
    }
    let color = if selected || enabled { TEXT } else { MUTED };
    let center = rect.left_center() + vec2(19.0, -1.0);
    let stroke = Stroke::new(1.2, if selected { ACCENT } else { MUTED });
    ui.painter().rect_stroke(
        egui::Rect::from_center_size(center, vec2(16.0, 11.0)),
        2.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .line_segment([center + vec2(0.0, 5.5), center + vec2(0.0, 8.5)], stroke);
    ui.painter()
        .line_segment([center + vec2(-4.0, 8.5), center + vec2(4.0, 8.5)], stroke);
    let status_width = if selected {
        16.0
    } else {
        ui.painter()
            .layout_no_wrap(
                status.into(),
                egui::FontId::proportional(theme::TINY),
                status_color,
            )
            .size()
            .x
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.into(),
        egui::FontId::proportional(theme::COMPACT_TEXT),
        color,
    );
    job.wrap.max_width = (rect.width() - 52.0 - status_width).max(0.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = ui.painter().layout_job(job);
    ui.painter().galley(
        rect.left_center() + vec2(38.0, -text.size().y - 1.0),
        text,
        color,
    );
    ui.painter().text(
        rect.left_center() + vec2(38.0, 2.0),
        egui::Align2::LEFT_TOP,
        format!("ID {device_id}"),
        egui::FontId::proportional(theme::TINY),
        MUTED,
    );
    if selected {
        let center = rect.right_center() - vec2(17.0, 0.0);
        ui.painter().add(egui::Shape::line(
            vec![
                center + vec2(-3.5, 0.0),
                center + vec2(-0.5, 3.0),
                center + vec2(4.5, -3.0),
            ],
            Stroke::new(1.5, ACCENT),
        ));
    } else {
        ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            status,
            egui::FontId::proportional(theme::TINY),
            status_color,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

/// Compact display tabs for the viewer caption.
pub fn screen_tab(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    pending: bool,
    draggable: bool,
    close_hint: Option<&str>,
    camera: bool,
) -> (egui::Response, bool) {
    let font = egui::FontId::proportional(theme::SMALL);
    let color = if selected { TEXT } else { MUTED };
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), color);
    let width =
        (text.size().x + 48.0).clamp(theme::SCREEN_TAB_MIN_WIDTH, theme::SCREEN_TAB_MAX_WIDTH);
    let (rect, layout) =
        ui.allocate_exact_size(vec2(width, theme::SCREEN_TAB_HEIGHT), egui::Sense::hover());
    let close_rect =
        egui::Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), vec2(24.0, 24.0));
    let body = if close_hint.is_some() {
        egui::Rect::from_min_max(rect.min + vec2(28.0, 0.0), rect.max)
    } else {
        rect
    };
    let response = ui.interact(
        body,
        layout.id.with("body"),
        if draggable {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        },
    );
    let close =
        close_hint.map(|_| ui.interact(close_rect, layout.id.with("close"), egui::Sense::click()));
    let hovered = layout.contains_pointer()
        || response.hovered()
        || close.as_ref().is_some_and(|r| r.hovered());
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            theme::CONTROL_RADIUS,
            if selected { theme::SELECTED } else { HOVER },
        );
    }
    if let Some(close) = close
        .as_ref()
        .filter(|r| hovered || r.has_focus() || r.is_pointer_button_down_on())
    {
        if close.hovered() || close.has_focus() {
            ui.painter()
                .rect_filled(close_rect, theme::CONTROL_RADIUS, HOVER);
        }
        paint_close(
            ui.painter(),
            close_rect,
            if close.hovered() { TEXT } else { MUTED },
        );
    } else if camera {
        let center = rect.left_center() + vec2(15.0, 0.0);
        let stroke = Stroke::new(1.1, if selected { ACCENT } else { MUTED });
        let body = egui::Rect::from_center_size(center - vec2(1.5, 0.0), vec2(10.0, 8.0));
        ui.painter()
            .rect_stroke(body, 2.0, stroke, egui::StrokeKind::Inside);
        ui.painter().add(egui::Shape::line(
            vec![
                center + vec2(3.5, -1.5),
                center + vec2(7.0, -3.5),
                center + vec2(7.0, 3.5),
                center + vec2(3.5, 1.5),
            ],
            stroke,
        ));
    } else {
        let center = rect.left_center() + vec2(16.0, -1.0);
        let icon = egui::Rect::from_center_size(center, vec2(13.0, 9.0));
        let stroke = Stroke::new(1.1, if selected { ACCENT } else { MUTED });
        ui.painter()
            .rect_stroke(icon, 2.0, stroke, egui::StrokeKind::Inside);
        ui.painter()
            .line_segment([center + vec2(0.0, 4.0), center + vec2(0.0, 7.0)], stroke);
        ui.painter()
            .line_segment([center + vec2(-3.5, 7.0), center + vec2(3.5, 7.0)], stroke);
    }
    let mut job = egui::text::LayoutJob::simple(label.to_owned(), font, color, width - 48.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter().galley(
        rect.left_center() + vec2(30.0, -text.size().y / 2.0),
        text,
        color,
    );
    if selected {
        let line = egui::Rect::from_min_max(
            rect.left_bottom() + vec2(10.0, -2.0),
            rect.right_bottom() - vec2(10.0, 0.0),
        );
        ui.painter().rect_filled(line, 1.0, ACCENT);
    }
    if pending {
        let center = rect.right_center() - vec2(10.0, 0.0);
        let angle = ui.input(|i| i.time) as f32 * 5.0;
        ui.painter()
            .circle_stroke(center, 3.5, Stroke::new(1.0, LINE));
        ui.painter()
            .circle_filled(center + vec2(angle.cos(), angle.sin()) * 3.5, 1.3, ACCENT);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label)
    });
    let mut response = response.union(layout);
    let mut closed = false;
    if let Some((close, hint)) = close.zip(close_hint) {
        closed = close.clicked();
        close.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), hint)
        });
        response = response.union(close.on_hover_text(hint));
    }
    (response, closed)
}

pub fn screen_add(ui: &mut egui::Ui, enabled: bool, label: &str) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(
            vec2(28.0, theme::SCREEN_TAB_HEIGHT),
            if enabled {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        if response.hovered() && enabled {
            ui.painter().rect_filled(rect, theme::CONTROL_RADIUS, HOVER);
        }
        let stroke = Stroke::new(1.3, if enabled { MUTED } else { theme::DISABLED });
        let center = rect.center();
        ui.painter()
            .line_segment([center - vec2(4.5, 0.0), center + vec2(4.5, 0.0)], stroke);
        ui.painter()
            .line_segment([center - vec2(0.0, 4.5), center + vec2(0.0, 4.5)], stroke);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
        response
    })
    .inner
}
